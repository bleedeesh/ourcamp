//! Updates of the client and the server window (ADR-0082), without a service of our own.
//!
//! ```text
//! GitHub Releases ── latest.json ──► check: newer? signed by our key? ──► "Доступна версия"
//!                ── setup.exe ─────► download: its size and SHA-256 as signed ──► NSIS /P /UPDATE /R
//!                ── .app.tar.gz ───► (macOS) the same checks ──► takes the running app's place
//! ```
//!
//! The list says, for each app, where its installer is, its size and its SHA-256, and signs
//! that with Ed25519. The public key is built in (`update-key.pub`); the private one lives only
//! with whoever makes releases. GitHub, or anyone between, can withhold an update but cannot
//! give one of their own, an older one, or one app's installer for the other.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use oc_web::{parse, Fetcher, Url, WebError};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

mod macos;
mod service;

pub use service::{Offer, Service, Status};

/// Where the latest release keeps its list: GitHub redirects to the newest one.
pub const MANIFEST_URL: &str =
    "https://github.com/bleedeesh/ourcamp/releases/latest/download/latest.json";
/// The built-in public key, in hex; empty until one is made (`pnpm update-key`).
const PUBLIC_KEY: &str = include_str!("../update-key.pub");
/// What the requests say they are.
const AGENT: &str = "OurCamp updater";
/// The list is a few lines.
const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(15);
/// An installer: the server's with LiveKit is the larger, tens of megabytes.
const MAX_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;
/// A download that stands still this long is given up.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Which of the two apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum App {
    /// The client.
    Desktop,
    /// The server window, with its LiveKit.
    Server,
}

impl App {
    /// Its name in the list and in the signed message.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Server => "server",
        }
    }
}

/// Which build of the apps a release carries for a system, and how it is put in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// An NSIS installer.
    Windows,
    /// The app itself, `OurCamp.app` packed with tar (ADR-0124).
    MacOs,
}

impl Platform {
    /// The system this is built for; anything but macOS looks for the Windows builds, as
    /// before there were others.
    pub const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::MacOs
    } else {
        Self::Windows
    };

    /// The package's name in the list and in the signed message: one system's build cannot be
    /// passed off as another's. Windows keeps the bare names it had from the start.
    #[must_use]
    pub const fn package(self, app: App) -> &'static str {
        match (self, app) {
            (Self::Windows, App::Desktop) => "desktop",
            (Self::Windows, App::Server) => "server",
            (Self::MacOs, App::Desktop) => "desktop-macos",
            (Self::MacOs, App::Server) => "server-macos",
        }
    }

    fn file_name(self, package: &str, version: Version) -> String {
        match self {
            Self::Windows => format!("ourcamp-{package}-{version}-setup.exe"),
            Self::MacOs => format!("ourcamp-{package}-{version}.app.tar.gz"),
        }
    }
}

/// `major.minor.patch`, as in `tauri.conf.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// `"0.2.0"`; anything else, pre-releases included, is `None`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.trim().split('.').map(|p| {
            let plain = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
            plain.then(|| p.parse().ok()).flatten()
        });
        let version = Self(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// What the key signs for one installer. The package ([`Platform::package`]) and the version
/// are in it, so a signed installer cannot be passed off as the other app's, another system's
/// or another version.
#[must_use]
pub fn signed_message(package: &str, version: Version, size: u64, sha256: &str) -> String {
    format!("ourcamp-update/1\n{package}\n{version}\n{size}\n{sha256}\n")
}

/// The list in a release.
#[derive(Debug, Deserialize)]
struct Manifest {
    version: String,
    #[serde(default)]
    notes: String,
    apps: HashMap<String, Package>,
}

/// One installer in the list.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Package {
    url: String,
    size: u64,
    /// Lowercase hex.
    sha256: String,
    /// Ed25519 of [`signed_message`], hex.
    signature: String,
}

/// A newer version whose signature holds: only [`Updater::check`] makes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    package: &'static str,
    platform: Platform,
    version: Version,
    notes: String,
    url: Url,
    size: u64,
    sha256: String,
}

impl Update {
    /// The version it brings.
    #[must_use]
    pub const fn version(&self) -> Version {
        self.version
    }

    /// What is new, as the release says; may be empty.
    #[must_use]
    pub fn notes(&self) -> &str {
        &self.notes
    }

    /// Bytes to download.
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }
}

/// Why there is no update, or it did not come.
#[derive(Debug)]
pub enum UpdateError {
    /// GitHub cannot be reached, or answered with an error.
    Web(WebError),
    /// The list is not one: a release without it, or something else at its address.
    Manifest(String),
    /// The list's signature does not hold: not ours, or changed on the way.
    Signature,
    /// The installer is not what was signed.
    Mismatch,
    /// The file could not be written.
    Io(io::Error),
}

impl From<WebError> for UpdateError {
    fn from(e: WebError) -> Self {
        Self::Web(e)
    }
}

impl From<io::Error> for UpdateError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// For the people: the windows show it as it is.
impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&match self {
            Self::Web(e) => oc_i18n::trf!(
                "Не удалось связаться с GitHub: {e}",
                "Couldn’t reach GitHub: {e}"
            ),
            Self::Manifest(e) => oc_i18n::trf!(
                "Список обновлений не читается: {e}",
                "The list of updates can’t be read: {e}"
            ),
            Self::Signature => oc_i18n::tr!(
                "Подпись обновления не сходится, оно не установлено",
                "The update’s signature doesn’t match, it wasn’t installed"
            )
            .to_owned(),
            Self::Mismatch => oc_i18n::tr!(
                "Скачанный файл не совпал с подписанным, он удалён",
                "The downloaded file didn’t match the signed one, it was deleted"
            )
            .to_owned(),
            Self::Io(e) => oc_i18n::trf!(
                "Не удалось сохранить обновление: {e}",
                "Couldn’t save the update: {e}"
            ),
        })
    }
}

impl std::error::Error for UpdateError {}

/// Asks the list, downloads and checks installers.
pub struct Updater {
    web: Fetcher,
    key: Vec<u8>,
    manifest: Url,
    /// The list and the installers only over `https`; tests talk `http` to loopback.
    https_only: bool,
    /// Whose builds to look for.
    platform: Platform,
}

impl Updater {
    /// The releases on GitHub and the built-in key; `None` while there is no key.
    #[must_use]
    pub fn official() -> Option<Self> {
        let key = from_hex(PUBLIC_KEY.trim()).filter(|k| k.len() == 32)?;
        Some(Self {
            web: Fetcher::internet(AGENT),
            key,
            manifest: parse(MANIFEST_URL).ok()?,
            https_only: true,
            platform: Platform::CURRENT,
        })
    }

    /// A newer version of `app` than `current`, if the latest release has one signed.
    ///
    /// # Errors
    /// See [`UpdateError`]: an unreadable or wrongly signed list is an error, not "no update".
    pub async fn check(&self, app: App, current: Version) -> Result<Option<Update>, UpdateError> {
        let body = tokio::time::timeout(MANIFEST_TIMEOUT, async {
            let answer = self
                .web
                .get(
                    self.manifest.clone(),
                    "application/json, application/octet-stream",
                )
                .await?;
            Ok::<_, UpdateError>(answer.read_up_to(MAX_MANIFEST_BYTES + 1).await?)
        })
        .await
        .map_err(|_| WebError::Unreachable(io::ErrorKind::TimedOut.into()))??;
        if body.len() > MAX_MANIFEST_BYTES {
            return Err(UpdateError::Manifest(
                oc_i18n::tr!("слишком большой", "too large").into(),
            ));
        }
        let manifest: Manifest =
            serde_json::from_slice(&body).map_err(|e| UpdateError::Manifest(e.to_string()))?;
        let version = Version::parse(&manifest.version).ok_or_else(|| {
            UpdateError::Manifest(oc_i18n::trf!(
                "версия «{}»",
                "version “{}”",
                manifest.version
            ))
        })?;
        if version <= current {
            return Ok(None);
        }
        let key = self.platform.package(app);
        let package = manifest
            .apps
            .get(key)
            .ok_or_else(|| UpdateError::Manifest(oc_i18n::trf!("нет «{}»", "no “{}”", key)))?;
        self.verify(key, version, package)?;
        let url = parse(&package.url)
            .map_err(|_| UpdateError::Manifest(oc_i18n::tr!("адрес", "address").into()))?;
        if self.https_only && url.scheme() != "https" {
            return Err(UpdateError::Manifest(
                oc_i18n::tr!("адрес не https", "address isn’t https").into(),
            ));
        }
        Ok(Some(Update {
            package: key,
            platform: self.platform,
            version,
            notes: manifest.notes,
            url,
            size: package.size,
            sha256: package.sha256.clone(),
        }))
    }

    fn verify(&self, key: &str, version: Version, package: &Package) -> Result<(), UpdateError> {
        let sha_ok = package.sha256.len() == 64
            && package
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !sha_ok || package.size == 0 || package.size > MAX_INSTALLER_BYTES {
            return Err(UpdateError::Manifest(
                oc_i18n::tr!("размер или хеш", "size or hash").into(),
            ));
        }
        let signature = from_hex(&package.signature).ok_or(UpdateError::Signature)?;
        let message = signed_message(key, version, package.size, &package.sha256);
        UnparsedPublicKey::new(&ED25519, &self.key)
            .verify(message.as_bytes(), &signature)
            .map_err(|_| UpdateError::Signature)
    }

    /// Downloads `update` into `dir` and checks it against what was signed; `progress` hears
    /// bytes so far and of all. A file that does not match is deleted.
    ///
    /// # Errors
    /// See [`UpdateError`].
    pub async fn download(
        &self,
        update: &Update,
        dir: &Path,
        mut progress: impl FnMut(u64, u64) + Send,
    ) -> Result<PathBuf, UpdateError> {
        tokio::fs::create_dir_all(dir).await?;
        let name = update.platform.file_name(update.package, update.version);
        let path = dir.join(&name);
        let part = dir.join(format!("{name}.part"));
        // Left by a try that was cut off.
        let _ = tokio::fs::remove_file(&part).await;
        let result = self.fetch_to(update, &part, &mut progress).await;
        match result {
            Ok(()) => {
                tokio::fs::rename(&part, &path).await?;
                // What runs is the file, not the stream: hashed again as it lies on disk.
                if file_sha256(&path).await? != update.sha256 {
                    let _ = tokio::fs::remove_file(&path).await;
                    return Err(UpdateError::Mismatch);
                }
                Ok(path)
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&part).await;
                Err(e)
            }
        }
    }

    async fn fetch_to(
        &self,
        update: &Update,
        part: &Path,
        progress: &mut (impl FnMut(u64, u64) + Send),
    ) -> Result<(), UpdateError> {
        let stalled = |_| UpdateError::Web(WebError::Unreachable(io::ErrorKind::TimedOut.into()));
        let mut answer = tokio::time::timeout(
            STALL_TIMEOUT,
            self.web.get(update.url.clone(), "application/octet-stream"),
        )
        .await
        .map_err(stalled)??;
        if self.https_only && answer.url.scheme() != "https" {
            return Err(UpdateError::Mismatch);
        }
        // A new file only: never one somebody else is still writing.
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(part)
            .await?;
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        let mut done = 0u64;
        while let Some(chunk) = tokio::time::timeout(STALL_TIMEOUT, answer.chunk())
            .await
            .map_err(stalled)?
        {
            let chunk = chunk.map_err(|e| UpdateError::Web(WebError::Unreachable(e)))?;
            done += chunk.len() as u64;
            if done > update.size {
                return Err(UpdateError::Mismatch);
            }
            digest.update(&chunk);
            file.write_all(&chunk).await?;
            progress(done, update.size);
        }
        file.sync_all().await?;
        if done != update.size || hex(digest.finish().as_ref()) != update.sha256 {
            return Err(UpdateError::Mismatch);
        }
        Ok(())
    }
}

/// Puts a checked download in place; the caller exits at once after, and the new version
/// starts by itself.
///
/// # Errors
/// For the window, as text: the installer did not start, or the app could not be replaced.
pub fn install(download: &Path, platform: Platform) -> Result<(), String> {
    match platform {
        Platform::Windows => run_nsis(download).map_err(|e| {
            oc_i18n::trf!(
                "Не удалось запустить установщик: {e}",
                "Couldn’t start the installer: {e}"
            )
        }),
        Platform::MacOs => macos::install(download),
    }
}

/// Runs an installer the way Tauri's NSIS template knows for updates: its progress only
/// (`/P`), over the installed copy (`/UPDATE`), the app started again after (`/R`). It closes
/// the running app itself; the caller should exit first anyway.
fn run_nsis(installer: &Path) -> io::Result<()> {
    std::process::Command::new(installer)
        .args(["/P", "/UPDATE", "/R"])
        .spawn()
        .map(drop)
}

async fn file_sha256(path: &Path) -> io::Result<String> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path).await?;
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            return Ok(hex(digest.finish().as_ref()));
        }
        digest.update(&buffer[..read]);
    }
}

fn hex(bytes: &[u8]) -> String {
    use fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    // `from_str_radix` alone would take "+a" for 0x0a: one value, one spelling.
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests;
