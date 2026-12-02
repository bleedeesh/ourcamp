//! The interface language (ADR-0104): Russian or English, one per process.
//!
//! Every text the user may see is written in both languages where it is used:
//! `tr!("Открыть", "Open")`, `trf!("Канал «{name}»", "Channel “{name}”")`. No tables
//! keyed by ids: the two versions sit side by side, and the compiler checks the
//! arguments of both.

use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

/// The two languages of the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    /// Русский.
    Ru,
    /// English.
    En,
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// The language texts are made in now.
#[must_use]
pub fn current() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::En,
        _ => Lang::Ru,
    }
}

/// Switches the whole process: texts made from now on are in `lang`.
pub fn set(lang: Lang) {
    CURRENT.store(
        match lang {
            Lang::Ru => 0,
            Lang::En => 1,
        },
        Ordering::Relaxed,
    );
}

/// Picks the text for the current language; both are plain `&str` literals.
#[macro_export]
macro_rules! tr {
    ($ru:expr, $en:expr $(,)?) => {
        match $crate::current() {
            $crate::Lang::Ru => $ru,
            $crate::Lang::En => $en,
        }
    };
}

/// Like `format!`, with a template for each language; returns `String`.
#[macro_export]
macro_rules! trf {
    ($ru:literal, $en:literal $(, $($arg:tt)*)?) => {
        match $crate::current() {
            $crate::Lang::Ru => format!($ru $(, $($arg)*)?),
            $crate::Lang::En => format!($en $(, $($arg)*)?),
        }
    };
}

/// Russian plural form: 1 стрим, 2 стрима, 5 стримов; English: 1 stream, 2 streams.
#[must_use]
pub fn plural<'a>(n: u64, ru: [&'a str; 3], en: [&'a str; 2]) -> &'a str {
    match current() {
        Lang::Ru => {
            let (tens, units) = (n % 100, n % 10);
            if (11..=14).contains(&tens) {
                ru[2]
            } else if units == 1 {
                ru[0]
            } else if (2..=4).contains(&units) {
                ru[1]
            } else {
                ru[2]
            }
        }
        Lang::En => {
            if n == 1 {
                en[0]
            } else {
                en[1]
            }
        }
    }
}

/// The language of the system's interface: Russian on a Russian system, English otherwise.
#[must_use]
pub fn system() -> Lang {
    #[cfg(windows)]
    {
        // SAFETY: no arguments, no state; returns the user's UI language id.
        let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
        from_primary(id & 0x3ff)
    }
    #[cfg(not(windows))]
    {
        let env = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|k| std::env::var(k).ok())
            .find(|v| !v.is_empty());
        from_tag(env.as_deref().unwrap_or(""))
    }
}

/// `LANG_RUSSIAN` is primary language 0x19.
#[cfg(any(windows, test))]
fn from_primary(primary: u16) -> Lang {
    if primary == 0x19 {
        Lang::Ru
    } else {
        Lang::En
    }
}

/// A locale tag such as `ru_RU.UTF-8` or `en-US`.
#[cfg_attr(windows, allow(dead_code, reason = "used off Windows and in tests"))]
fn from_tag(tag: &str) -> Lang {
    if tag.to_ascii_lowercase().starts_with("ru") {
        Lang::Ru
    } else {
        Lang::En
    }
}

/// Where the choice is kept, in the app's data folder.
pub const FILE: &str = "language.json";

#[derive(Serialize, Deserialize)]
struct Stored {
    language: Lang,
}

/// The language chosen earlier, or `None` when the user never chose (or the file is bad).
#[must_use]
pub fn load(dir: &Path) -> Option<Lang> {
    let text = std::fs::read(dir.join(FILE)).ok()?;
    serde_json::from_slice::<Stored>(&text)
        .ok()
        .map(|s| s.language)
}

/// The chosen language, or the system's when there is no choice yet.
#[must_use]
pub fn load_or_system(dir: Option<&Path>) -> Lang {
    dir.and_then(load).unwrap_or_else(system)
}

/// Keeps the choice; written beside and renamed, so a crash leaves the old file whole.
///
/// # Errors
/// If the folder cannot be written.
pub fn save(dir: &Path, language: Lang) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{FILE}.tmp"));
    let body = serde_json::to_vec_pretty(&Stored { language }).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, body)?;
    std::fs::rename(tmp, dir.join(FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test touches the global: tests run in parallel threads.
    #[test]
    fn texts_follow_the_language_and_plurals_its_rules() {
        set(Lang::Ru);
        assert_eq!(tr!("Открыть", "Open"), "Открыть");
        let n = 5;
        assert_eq!(trf!("{n} стримов", "{n} streams"), "5 стримов");
        let forms = (["стрим", "стрима", "стримов"], ["stream", "streams"]);
        let ru: Vec<_> = [1, 2, 5, 11, 21, 22, 112]
            .map(|n| plural(n, forms.0, forms.1))
            .into();
        assert_eq!(
            ru,
            [
                "стрим",
                "стрима",
                "стримов",
                "стримов",
                "стрим",
                "стрима",
                "стримов"
            ]
        );
        set(Lang::En);
        assert_eq!(tr!("Открыть", "Open"), "Open");
        assert_eq!(trf!("{n} стримов", "{n} streams"), "5 streams");
        assert_eq!(trf!("Готово", "Done"), "Done");
        assert_eq!(plural(1, forms.0, forms.1), "stream");
        assert_eq!(plural(21, forms.0, forms.1), "streams");
        set(Lang::Ru);
    }

    #[test]
    fn russian_systems_get_russian_and_the_rest_english() {
        assert_eq!(from_primary(0x19), Lang::Ru);
        assert_eq!(from_primary(0x09), Lang::En);
        assert_eq!(from_tag("ru_RU.UTF-8"), Lang::Ru);
        assert_eq!(from_tag("en_US.UTF-8"), Lang::En);
        assert_eq!(from_tag(""), Lang::En);
    }

    #[test]
    fn the_choice_survives_a_restart_and_a_bad_file_is_no_choice() {
        let dir = std::env::temp_dir().join(format!("oc-i18n-{}", std::process::id()));
        assert_eq!(load(&dir), None);
        save(&dir, Lang::En).unwrap();
        assert_eq!(load(&dir), Some(Lang::En));
        assert_eq!(load_or_system(Some(&dir)), Lang::En);
        std::fs::write(dir.join(FILE), b"{oops").unwrap();
        assert_eq!(load(&dir), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
