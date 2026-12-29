//! Host-side view of the Dimo UI language.
//!
//! Text a person reads (errors, labels, notices) is maintained in English and
//! Chinese through [`crate::ui_text!`] or [`UiLocale::pick`]. Agent prompts stay
//! in English and ask for the reply language separately.

use std::sync::atomic::{AtomicU8, Ordering};

/// System locale reported by the desktop shell. GUI launches on macOS and
/// Windows do not inherit `LANG`, so Electron passes it explicitly.
pub const SYSTEM_LOCALE_ENV: &str = "DIMO_SYSTEM_LOCALE";

static CURRENT: AtomicU8 = AtomicU8::new(UiLocale::En as u8);

/// Languages the UI ships. Mirrors `SUPPORTED_LANGUAGES` in
/// `frontend/src/lib/uiLanguage.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum UiLocale {
    En = 0,
    ZhCn = 1,
}

impl UiLocale {
    /// Any Chinese tag selects Chinese; every other language uses English.
    pub fn from_tag(tag: &str) -> Self {
        let primary = tag.trim().split(['-', '_', '.']).next().unwrap_or("");
        if primary.eq_ignore_ascii_case("zh") {
            Self::ZhCn
        } else {
            Self::En
        }
    }

    /// A supported UI preference wins over the system locale.
    pub fn resolve(preference: Option<&str>, system: Option<&str>) -> Self {
        preference
            .filter(|tag| matches!(*tag, "en" | "zh-CN"))
            .or(system)
            .map_or(Self::En, Self::from_tag)
    }

    pub fn current() -> Self {
        if CURRENT.load(Ordering::Relaxed) == Self::ZhCn as u8 {
            Self::ZhCn
        } else {
            Self::En
        }
    }

    pub fn pick<T>(self, en: T, zh: T) -> T {
        match self {
            Self::En => en,
            Self::ZhCn => zh,
        }
    }
}

/// The first non-empty system locale: the desktop shell's, then the POSIX ones.
pub fn system_locale() -> Option<String> {
    first_locale(|key| std::env::var(key).ok())
}

fn first_locale(lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
    [SYSTEM_LOCALE_ENV, "LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(lookup)
        .find(|tag| !tag.trim().is_empty())
}

/// Re-resolves the process locale from the stored `frontend.language`
/// preference, falling back to the system locale.
pub fn refresh(preference: Option<&str>) {
    let locale = UiLocale::resolve(preference, system_locale().as_deref());
    CURRENT.store(locale as u8, Ordering::Relaxed);
}

/// [`refresh`] from the settings document on disk. A missing file counts as "no
/// preference"; one that is locked or half-written keeps the current language.
pub fn refresh_from_settings(path: &std::path::Path) {
    if let Ok(preference) = read_preference(path) {
        refresh(preference.as_deref());
    }
}

fn read_preference(path: &std::path::Path) -> std::io::Result<Option<String>> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let document: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&raw)?;
    Ok(document
        .get("frontend")
        .and_then(|frontend| frontend.get("language"))
        .and_then(|language| language.as_str())
        .map(str::to_owned))
}

/// Formats user-visible text in the current UI language:
/// `ui_text!("Failed to read {path}", "读取 {path} 失败")`.
#[macro_export]
macro_rules! ui_text {
    ($en:literal, $zh:literal $(, $($arg:tt)*)?) => {
        match $crate::ui_locale::UiLocale::current() {
            $crate::ui_locale::UiLocale::En => ::std::format!($en $(, $($arg)*)?),
            $crate::ui_locale::UiLocale::ZhCn => ::std::format!($zh $(, $($arg)*)?),
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_locale_skips_blanks_in_desktop_then_posix_order() {
        for (desktop, all, messages, lang, expected) in [
            ("ja", "fr", "es", "ko", Some("ja")),
            (" \t", "fr", "es", "ko", Some("fr")),
            ("", " ", "es", "ko", Some("es")),
            ("", "", "\n", "ko", Some("ko")),
            ("", "", "", " ", None),
        ] {
            let actual = first_locale(|key| match key {
                "DIMO_SYSTEM_LOCALE" => Some(desktop.into()),
                "LC_ALL" => Some(all.into()),
                "LC_MESSAGES" => Some(messages.into()),
                "LANG" => Some(lang.into()),
                _ => None,
            });
            assert_eq!(actual.as_deref(), expected);
        }
    }

    #[test]
    fn preference_wins_over_system_locale() {
        assert_eq!(
            UiLocale::resolve(Some("en"), Some("zh_CN.UTF-8")),
            UiLocale::En
        );
        assert_eq!(
            UiLocale::resolve(Some("zh-CN"), Some("en-US")),
            UiLocale::ZhCn
        );
    }

    #[test]
    fn settings_preference_is_optional_and_only_accepts_supported_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(read_preference(&path).unwrap(), None);
        for (raw, expected) in [
            (r#"{"frontend":{"language":"en"}}"#, Some("en")),
            (r#"{"frontend":{"language":"zh-CN"}}"#, Some("zh-CN")),
            (r#"{"language":"zh-CN"}"#, None),
            (r#"{"frontend":{"language":null}}"#, None),
            (r#"{"frontend":{"language":42}}"#, None),
        ] {
            std::fs::write(&path, raw).unwrap();
            assert_eq!(read_preference(&path).unwrap().as_deref(), expected);
        }
        for invalid in ["", "bogus", "zh-TW"] {
            let raw = serde_json::json!({"frontend": {"language": invalid}});
            std::fs::write(&path, raw.to_string()).unwrap();
            let preference = read_preference(&path).unwrap();
            for system in ["zh-CN", "en"] {
                assert_eq!(
                    UiLocale::resolve(preference.as_deref(), Some(system)),
                    UiLocale::from_tag(system)
                );
            }
        }
    }

    #[test]
    fn unreadable_settings_are_not_mistaken_for_no_preference() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        for invalid in ["{", "null", "[]"] {
            std::fs::write(&path, invalid).unwrap();
            assert!(read_preference(&path).is_err());
        }
        assert!(read_preference(dir.path()).is_err());
    }

    #[test]
    fn system_locale_applies_without_preference() {
        assert_eq!(UiLocale::resolve(None, Some("zh_TW.UTF-8")), UiLocale::ZhCn);
        assert_eq!(UiLocale::resolve(None, Some("nl-NL")), UiLocale::En);
        assert_eq!(UiLocale::resolve(None, None), UiLocale::En);
    }

    #[test]
    fn ui_text_defaults_to_english_and_captures_arguments() {
        let path = "a.json";
        assert_eq!(ui_text!("read {path}", "读取 {path}"), "read a.json");
        assert_eq!(ui_text!("exit {}", "退出 {}", 3), "exit 3");
    }
}
