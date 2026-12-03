use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

/// Paths and what they answer, changeable while the site runs.
type Pages = Arc<Mutex<HashMap<String, Vec<u8>>>>;

async fn site(pages: Pages) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let pages = Arc::clone(&pages);
            tokio::spawn(async move {
                let mut request = vec![0; 4096];
                let n = tcp.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..n]).into_owned();
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let body = pages.lock().unwrap().get(&path).cloned();
                let answer = match body {
                    Some(body) => [
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .into_bytes(),
                        body,
                    ]
                    .concat(),
                    None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
                };
                let _ = tcp.write_all(&answer).await;
                let _ = tcp.shutdown().await;
            });
        }
    });
    port
}

/// A release, signed by a key of the test's own.
struct Release {
    pages: Pages,
    port: u16,
    key: Ed25519KeyPair,
}

const INSTALLER: &[u8] = b"MZ pretend this is an installer";

impl Release {
    async fn new() -> Self {
        let pages = Pages::default();
        let port = site(Arc::clone(&pages)).await;
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        Self {
            pages,
            port,
            key: Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap(),
        }
    }

    /// Looks for the Windows builds, as every release so far had them.
    fn updater(&self) -> Updater {
        self.updater_on(Platform::Windows)
    }

    fn updater_on(&self, platform: Platform) -> Updater {
        Updater {
            web: Fetcher {
                allowed: |ip| ip == IpAddr::from([127, 0, 0, 1]),
                trust: oc_tls::Trust::of(None),
                agent: AGENT,
            },
            key: self.key.public_key().as_ref().to_vec(),
            manifest: parse(&format!("http://127.0.0.1:{}/latest.json", self.port)).unwrap(),
            https_only: false,
            platform,
        }
    }

    fn put(&self, path: &str, body: &[u8]) {
        self.pages
            .lock()
            .unwrap()
            .insert(path.to_owned(), body.to_vec());
    }

    /// Publishes `version` with `installer` for the Windows desktop, signed as `signed_as`'s.
    fn publish(&self, version: &str, installer: &[u8], signed_as: App) {
        self.publish_as(
            version,
            installer,
            "desktop",
            Platform::Windows.package(signed_as),
        );
    }

    /// Publishes `installer` listed as package `listed` and signed as package `signed_as`.
    fn publish_as(&self, version: &str, installer: &[u8], listed: &str, signed_as: &str) {
        self.put("/setup.exe", installer);
        let sha256 = hex(ring::digest::digest(&ring::digest::SHA256, installer).as_ref());
        let size = installer.len() as u64;
        let message = signed_message(signed_as, Version::parse(version).unwrap(), size, &sha256);
        let signature = hex(self.key.sign(message.as_bytes()).as_ref());
        let manifest = serde_json::json!({
            "version": version,
            "notes": "Что нового",
            "apps": { listed: {
                "url": format!("http://127.0.0.1:{}/setup.exe", self.port),
                "size": size,
                "sha256": sha256,
                "signature": signature,
            }},
        });
        self.put("/latest.json", manifest.to_string().as_bytes());
    }
}

const CURRENT: Version = Version(0, 1, 0);

#[test]
fn versions_are_three_numbers_in_order() {
    assert_eq!(Version::parse("0.2.0"), Some(Version(0, 2, 0)));
    assert_eq!(Version::parse(" 1.10.3\n"), Some(Version(1, 10, 3)));
    assert!(Version(0, 10, 0) > Version(0, 9, 9));
    assert!(Version(1, 0, 0) > Version(0, 99, 99));
    for text in [
        "0.2",
        "0.2.0.1",
        "0.2.0-beta",
        "v0.2.0",
        "0..1",
        "+1.0.0",
        "",
    ] {
        assert_eq!(Version::parse(text), None, "{text}");
    }
    assert_eq!(Version(0, 2, 0).to_string(), "0.2.0");
}

#[test]
fn hex_goes_both_ways() {
    assert_eq!(hex(&[0, 15, 255]), "000fff");
    assert_eq!(from_hex("000fff"), Some(vec![0, 15, 255]));
    assert_eq!(from_hex("abc"), None);
    assert_eq!(from_hex("zz"), None);
    assert_eq!(from_hex("+a"), None);
    assert_eq!(from_hex("-1"), None);
}

/// What `dev/pack-installers.ts` signs with Node's Ed25519, this side accepts: the two
/// spell the message the same.
#[test]
fn a_signature_made_by_the_release_script_holds() {
    let key = from_hex("7a02d1a88fbf83e1d59f2f615a1b05f91f4353c7d810bdfc9259242af0f20ab0").unwrap();
    let signature = from_hex(
        "b743b32d375b2e9f97f75bd0e13f8dd04b109023ad17523f47ead86060b14a7c\
         66a2f6dac96a557775887b43785f0d0dfcb36ee6d7dba4991989a40702cd4f01",
    )
    .unwrap();
    let message = signed_message("desktop", Version(0, 2, 0), 1234, &"ab".repeat(32));
    UnparsedPublicKey::new(&ED25519, &key)
        .verify(message.as_bytes(), &signature)
        .unwrap();
}

#[test]
fn the_built_in_key_is_a_key_or_nothing() {
    let key = PUBLIC_KEY.trim();
    assert!(
        key.is_empty() || from_hex(key).is_some_and(|k| k.len() == 32),
        "update-key.pub: 64 hex digits or empty"
    );
    assert_eq!(Updater::official().is_some(), !key.is_empty());
}

#[tokio::test]
async fn a_newer_signed_version_is_found_and_downloaded() {
    let release = Release::new().await;
    release.publish("0.2.0", INSTALLER, App::Desktop);
    let updater = release.updater();
    let update = updater
        .check(App::Desktop, CURRENT)
        .await
        .unwrap()
        .expect("0.2.0 is newer");
    assert_eq!(update.version(), Version(0, 2, 0));
    assert_eq!(update.notes(), "Что нового");

    let dir = std::env::temp_dir().join(format!("oc-update-{}", std::process::id()));
    let mut heard = Vec::new();
    let path = updater
        .download(&update, &dir, |done, all| heard.push((done, all)))
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), INSTALLER);
    let size = INSTALLER.len() as u64;
    assert_eq!(heard.last(), Some(&(size, size)));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_same_or_an_older_version_is_no_update() {
    let release = Release::new().await;
    for version in ["0.1.0", "0.0.9"] {
        release.publish(version, INSTALLER, App::Desktop);
        assert_eq!(
            release
                .updater()
                .check(App::Desktop, CURRENT)
                .await
                .unwrap(),
            None,
            "{version}"
        );
    }
}

#[tokio::test]
async fn a_list_not_signed_by_our_key_is_refused() {
    let release = Release::new().await;
    release.publish("0.2.0", INSTALLER, App::Server);
    assert!(
        matches!(
            release.updater().check(App::Desktop, CURRENT).await,
            Err(UpdateError::Signature)
        ),
        "the server's signature on the client's installer"
    );

    let other = Release::new().await;
    release.publish("0.2.0", INSTALLER, App::Desktop);
    let mut stranger = release.updater();
    stranger.key = other.key.public_key().as_ref().to_vec();
    assert!(matches!(
        stranger.check(App::Desktop, CURRENT).await,
        Err(UpdateError::Signature)
    ));
}

#[test]
fn each_system_has_its_own_packages() {
    let names = [
        Platform::Windows.package(App::Desktop),
        Platform::Windows.package(App::Server),
        Platform::MacOs.package(App::Desktop),
        Platform::MacOs.package(App::Server),
    ];
    assert_eq!(
        names,
        ["desktop", "server", "desktop-macos", "server-macos"],
        "Windows keeps the names its apps already look for"
    );
}

#[tokio::test]
async fn macos_takes_its_own_build_and_no_other_systems() {
    let release = Release::new().await;
    let mac = release.updater_on(Platform::MacOs);

    release.publish_as("0.2.0", INSTALLER, "desktop-macos", "desktop-macos");
    let update = mac.check(App::Desktop, CURRENT).await.unwrap().unwrap();
    let dir = std::env::temp_dir().join(format!("oc-update-mac-{}", std::process::id()));
    let path = mac.download(&update, &dir, |_, _| {}).await.unwrap();
    assert_eq!(
        path.file_name().unwrap(),
        "ourcamp-desktop-macos-0.2.0.app.tar.gz"
    );
    let _ = std::fs::remove_dir_all(dir);
    assert!(
        matches!(
            release.updater().check(App::Desktop, CURRENT).await,
            Err(UpdateError::Manifest(_))
        ),
        "Windows does not take the macOS build"
    );

    release.publish_as("0.2.0", INSTALLER, "desktop-macos", "desktop");
    assert!(
        matches!(
            mac.check(App::Desktop, CURRENT).await,
            Err(UpdateError::Signature)
        ),
        "the Windows installer listed as the macOS build"
    );
}

#[tokio::test]
async fn a_list_without_the_app_or_unreadable_is_an_error() {
    let release = Release::new().await;
    release.publish("0.2.0", INSTALLER, App::Desktop);
    assert!(matches!(
        release.updater().check(App::Server, CURRENT).await,
        Err(UpdateError::Manifest(_))
    ));
    release.put("/latest.json", b"<html>not json</html>");
    assert!(matches!(
        release.updater().check(App::Desktop, CURRENT).await,
        Err(UpdateError::Manifest(_))
    ));
    release.pages.lock().unwrap().clear();
    assert!(matches!(
        release.updater().check(App::Desktop, CURRENT).await,
        Err(UpdateError::Web(_))
    ));
}

#[tokio::test]
async fn an_installer_changed_after_signing_is_deleted() {
    let release = Release::new().await;
    release.publish("0.2.0", INSTALLER, App::Desktop);
    let updater = release.updater();
    let update = updater.check(App::Desktop, CURRENT).await.unwrap().unwrap();
    let dir = std::env::temp_dir().join(format!("oc-update-bad-{}", std::process::id()));
    for swapped in [
        b"MZ pretend this is AN installer".as_slice(),
        b"MZ short",
        b"MZ pretend this is an installer, and then some more",
    ] {
        release.put("/setup.exe", swapped);
        assert!(matches!(
            updater.download(&update, &dir, |_, _| {}).await,
            Err(UpdateError::Mismatch)
        ));
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "nothing is left behind"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_real_thing_wants_https() {
    let release = Release::new().await;
    release.publish("0.2.0", INSTALLER, App::Desktop);
    let mut updater = release.updater();
    updater.https_only = true;
    assert!(matches!(
        updater.check(App::Desktop, CURRENT).await,
        Err(UpdateError::Manifest(_))
    ));
}

#[tokio::test]
async fn the_service_offers_a_version_and_says_why_it_did_not_install() {
    let release = Release::new().await;
    let dir = std::env::temp_dir().join(format!("oc-update-service-{}", std::process::id()));
    let heard = Arc::new(Mutex::new(Vec::<Status>::new()));
    let service = Service::new(
        Some(release.updater()),
        App::Desktop,
        "0.1.0",
        dir.clone(),
        {
            let heard = Arc::clone(&heard);
            move |status| heard.lock().unwrap().push(status.clone())
        },
    )
    .unwrap();
    service.look().await;
    assert_eq!(service.status(), Status::default(), "nothing published yet");
    assert!(service.install().await.is_err(), "nothing to install");

    release.publish("0.2.0", INSTALLER, App::Desktop);
    service.look().await;
    let offer = service.status().available.expect("offered");
    assert_eq!(
        (offer.version.as_str(), offer.size),
        ("0.2.0", INSTALLER.len() as u64)
    );
    service.look().await;
    let offers = heard.lock().unwrap().len();
    assert_eq!(offers, 1, "the same version is not announced twice");

    // Checked and saved, but not a program: the system refuses to start it.
    let error = service.install().await.unwrap_err();
    assert!(
        error.starts_with("Не удалось запустить установщик"),
        "{error}"
    );
    let status = service.status();
    assert_eq!(status.error.as_deref(), Some(error.as_str()));
    assert_eq!((status.progress, status.installing), (None, false));
    assert!(heard
        .lock()
        .unwrap()
        .iter()
        .any(|s| s.progress == Some(1.0)));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_service_needs_a_key_and_a_plain_version() {
    assert!(Service::new(None, App::Desktop, "0.1.0", PathBuf::new(), |_| {}).is_none());
}
