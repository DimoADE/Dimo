//! Bilingual text for the static tables in this crate.

use std::{fmt, ops::Deref};

use workspace_utils::ui_locale::UiLocale;

/// English and Chinese variants of one string.
///
/// `Display` and `Deref` resolve [`UiLocale::current`] on every read, so
/// `'static` tables follow a language switch at runtime. Resolve it only when
/// building a view: never cache the result, and compare with [`Self::pick`]
/// or a stable id instead of the resolved text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalizedText {
    en: &'static str,
    zh: &'static str,
}

impl LocalizedText {
    pub const fn new(en: &'static str, zh: &'static str) -> Self {
        Self { en, zh }
    }

    /// Text that reads the same in both languages, such as a product name.
    pub const fn same(text: &'static str) -> Self {
        Self { en: text, zh: text }
    }

    /// The English text, for values that code parses (version bounds): the
    /// result must not depend on the UI language.
    pub const fn en(self) -> &'static str {
        self.en
    }

    /// Whether `text` is either language's variant.
    pub fn matches(self, text: &str) -> bool {
        text == self.en || text == self.zh
    }

    pub fn pick(self, locale: UiLocale) -> &'static str {
        locale.pick(self.en, self.zh)
    }
}

/// Labels Dimo gives to synthesized session controls. They are saved with the
/// capability catalog, so [`crate::normalize_agent_controls_snapshot`]
/// translates them again when a catalog is read.
pub(crate) const EFFORT_LABEL: LocalizedText = LocalizedText::new("Reasoning effort", "推理强度");
pub(crate) const SPEED_LABEL: LocalizedText = LocalizedText::new("Speed", "速度");

impl fmt::Display for LocalizedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.pick(UiLocale::current()))
    }
}

impl Deref for LocalizedText {
    type Target = str;

    fn deref(&self) -> &str {
        self.pick(UiLocale::current())
    }
}
