//! Updates on macOS (ADR-0124). A release carries the app itself, `OurCamp.app` packed with tar,
//! checked like any download before it gets here. Unpacked beside the running app, it takes that
//! app's place, and starts once this process is gone. No installer and no password: an app the
//! user dragged into Applications is theirs to replace.
//!
//! The file work is plain and tested on every system; only the unpacking and the start again
//! need macOS's own `tar` and `open`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where macOS runs an app that was opened straight from a download, unmoved (App Translocation):
/// a read-only copy at a random path, which nothing can replace.
const TRANSLOCATED: &str = "/AppTranslocation/";

/// Replaces the running app with the one in `archive` and arranges its start; the caller exits.
pub(crate) fn install(archive: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| failed(&e))?;
    let bundle = bundle_of(&exe).ok_or_else(|| {
        oc_i18n::tr!(
            "OurCamp запущен не из OurCamp.app, обновить его нельзя",
            "OurCamp isn’t running from OurCamp.app, it can’t be updated"
        )
        .to_owned()
    })?;
    let parent = bundle.parent().ok_or_else(move_it)?;
    if bundle.to_string_lossy().contains(TRANSLOCATED) {
        return Err(move_it());
    }
    let pid = std::process::id();
    // Beside the app, on the same disk: the new one moves into place by a rename.
    let staging = parent.join(format!(".ourcamp-update-{pid}"));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir(&staging).map_err(|e| {
        if matches!(
            e.kind(),
            io::ErrorKind::ReadOnlyFilesystem | io::ErrorKind::PermissionDenied
        ) {
            move_it()
        } else {
            failed(&e)
        }
    })?;
    let old = parent.join(format!(".ourcamp-old-{pid}.app"));
    let replaced = unpack(archive, &staging)
        .and_then(|()| the_app_in(&staging))
        .and_then(|new| replace(&bundle, &new, &old));
    let _ = fs::remove_dir_all(&staging);
    replaced.map_err(|e| failed(&e))?;
    start_after_exit(&bundle, pid).map_err(|e| {
        oc_i18n::trf!(
            "Обновление установлено, но OurCamp не перезапустился: {e}. Откройте его снова",
            "The update is installed, but OurCamp didn’t restart: {e}. Open it again"
        )
    })
}

/// `…/OurCamp.app` for `…/OurCamp.app/Contents/MacOS/ourcamp-desktop`.
fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let named = |path: &Path, name: &str| path.file_name().is_some_and(|n| n == name);
    let is_app = bundle
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("app"));
    (named(macos, "MacOS") && named(contents, "Contents") && is_app).then(|| bundle.to_owned())
}

/// The one app the archive held.
fn the_app_in(dir: &Path) -> io::Result<PathBuf> {
    let mut apps = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("app"))
        });
    match (apps.next(), apps.next()) {
        (Some(app), None) => Ok(app),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            oc_i18n::tr!(
                "в обновлении нет одного приложения .app",
                "the update doesn’t hold one .app"
            ),
        )),
    }
}

/// Puts `new` where `current` is. `current` waits at `old` until `new` is in place, and comes
/// back if it cannot be: there is always an app to start.
fn replace(current: &Path, new: &Path, old: &Path) -> io::Result<()> {
    fs::rename(current, old)?;
    if let Err(e) = fs::rename(new, current) {
        let _ = fs::rename(old, current);
        return Err(e);
    }
    // The running process keeps its files open: removing them does not stop it.
    let _ = fs::remove_dir_all(old);
    Ok(())
}

fn unpack(archive: &Path, into: &Path) -> io::Result<()> {
    let status = Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(into)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("tar: {status}")))
    }
}

/// Opens the app again once process `pid` has ended: before, `single-instance` would hand the
/// new start to the old process, which is about to go.
fn start_after_exit(bundle: &Path, pid: u32) -> io::Result<()> {
    Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open "$2""#)
        .arg("ourcamp-update")
        .arg(pid.to_string())
        .arg(bundle)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

fn move_it() -> String {
    oc_i18n::tr!(
        "Перетащите OurCamp в папку «Программы» и откройте оттуда: так он сможет обновляться",
        "Drag OurCamp into the Applications folder and open it from there, so it can update itself"
    )
    .to_owned()
}

fn failed(e: &io::Error) -> String {
    oc_i18n::trf!(
        "Не удалось установить обновление: {e}",
        "Couldn’t install the update: {e}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("oc-update-macos-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A pretend app whose program says which version it is.
    fn app(at: &Path, version: &str) {
        fs::create_dir_all(at.join("Contents/MacOS")).unwrap();
        fs::write(at.join("Contents/MacOS/ourcamp-desktop"), version).unwrap();
    }

    fn version_of(app: &Path) -> String {
        fs::read_to_string(app.join("Contents/MacOS/ourcamp-desktop")).unwrap()
    }

    #[test]
    fn the_app_is_found_from_its_program() {
        let exe = Path::new("/Applications/OurCamp.app/Contents/MacOS/ourcamp-desktop");
        assert_eq!(
            bundle_of(exe).as_deref(),
            Some(Path::new("/Applications/OurCamp.app"))
        );
        for exe in [
            "/usr/local/bin/ourcamp-desktop",
            "/Applications/OurCamp/Contents/MacOS/ourcamp-desktop",
            "/Applications/OurCamp.app/MacOS/ourcamp-desktop",
            "ourcamp-desktop",
        ] {
            assert_eq!(bundle_of(Path::new(exe)), None, "{exe}");
        }
    }

    #[test]
    fn the_new_app_takes_the_old_ones_place() {
        let dir = temp("replace");
        let (current, new, old) = (
            dir.join("OurCamp.app"),
            dir.join("new/OurCamp.app"),
            dir.join(".old.app"),
        );
        app(&current, "0.1.0");
        app(&new, "0.2.0");
        replace(&current, &new, &old).unwrap();
        assert_eq!(version_of(&current), "0.2.0");
        assert!(!old.exists(), "the old app is cleared away");
        assert!(!new.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_old_app_comes_back_if_the_new_one_cannot_move_in() {
        let dir = temp("rollback");
        let current = dir.join("OurCamp.app");
        app(&current, "0.1.0");
        let missing = dir.join("new/OurCamp.app");
        assert!(replace(&current, &missing, &dir.join(".old.app")).is_err());
        assert_eq!(version_of(&current), "0.1.0", "still there to start");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_archive_must_hold_one_app() {
        let dir = temp("one-app");
        assert!(the_app_in(&dir).is_err(), "empty");
        app(&dir.join("OurCamp.app"), "0.2.0");
        fs::write(dir.join("notes.txt"), "").unwrap();
        assert_eq!(the_app_in(&dir).unwrap(), dir.join("OurCamp.app"));
        app(&dir.join("Other.app"), "0.2.0");
        assert!(the_app_in(&dir).is_err(), "two");
        let _ = fs::remove_dir_all(dir);
    }
}
