//! Persisted interface language and negotiation of catalog-ready locales.
//! Dynamic Telegram content and protocol codes do not pass through this layer.

use std::sync::atomic::{AtomicU8, Ordering};
#[cfg(windows)]
use std::sync::{Arc, RwLock};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Language {
    #[default]
    Russian,
    Ukrainian,
    Belarusian,
    German,
    Spanish,
    English,
    French,
    Polish,
}

// Source strings provide fallback for entries missing from a catalog.
pub(crate) const RELEASE_LANGUAGES: &[Language] = &[
    Language::Russian, Language::English, Language::Ukrainian, Language::Belarusian,
    Language::German, Language::Spanish, Language::French, Language::Polish,
];

/// Last language successfully applied by the app UI, independent of the stored preference.
struct EffectiveLanguage(AtomicU8);

impl EffectiveLanguage {
    const fn new() -> Self {
        Self(AtomicU8::new(Language::Russian as u8))
    }

    fn load(&self) -> Language {
        let code = self.0.load(Ordering::Acquire);
        match code {
            n if n == Language::Ukrainian as u8 => Language::Ukrainian,
            n if n == Language::Belarusian as u8 => Language::Belarusian,
            n if n == Language::German as u8 => Language::German,
            n if n == Language::Spanish as u8 => Language::Spanish,
            n if n == Language::English as u8 => Language::English,
            n if n == Language::French as u8 => Language::French,
            n if n == Language::Polish as u8 => Language::Polish,
            _ => Language::Russian,
        }
    }

    fn store(&self, language: Language) {
        self.0.store(language as u8, Ordering::Release);
    }
}

static EFFECTIVE_LANGUAGE: EffectiveLanguage = EffectiveLanguage::new();

pub(crate) fn effective_language() -> Language {
    EFFECTIVE_LANGUAGE.load()
}

/// Call on the UI thread after applying the selected translation.
pub(crate) fn publish_effective_language(language: Language) {
    EFFECTIVE_LANGUAGE.store(language);
}

/// One owned set of shell labels captured together on the GUI thread.
#[cfg(windows)]
pub(crate) struct WindowsShellLabels {
    pub(crate) new_message: String,
    pub(crate) open_app: String,
    pub(crate) quit_app: String,
}

#[cfg(windows)]
static WINDOWS_SHELL_LABELS: RwLock<Option<Arc<WindowsShellLabels>>> = RwLock::new(None);

#[cfg(windows)]
pub(crate) fn windows_shell_labels() -> Option<Arc<WindowsShellLabels>> {
    WINDOWS_SHELL_LABELS.read().ok()?.as_ref().cloned()
}

#[cfg(windows)]
pub(crate) fn publish_windows_shell_labels(labels: WindowsShellLabels) {
    let labels = Arc::new(labels);
    if let Ok(mut snapshot) = WINDOWS_SHELL_LABELS.write() {
        *snapshot = Some(labels);
    }
}

impl Language {
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Self::Russian => "ru",
            Self::Ukrainian => "uk",
            Self::Belarusian => "be",
            Self::German => "de",
            Self::Spanish => "es",
            Self::English => "en",
            Self::French => "fr",
            Self::Polish => "pl",
        }
    }

    pub(crate) fn endonym(self) -> &'static str {
        match self {
            Self::Russian => "Русский",
            Self::Ukrainian => "Українська",
            Self::Belarusian => "Беларуская",
            Self::German => "Deutsch",
            Self::Spanish => "Español",
            Self::English => "English",
            Self::French => "Français",
            Self::Polish => "Polski",
        }
    }

    fn from_primary_subtag(tag: &str) -> Option<Self> {
        match tag.to_ascii_lowercase().as_str() {
            "ru" => Some(Self::Russian),
            "uk" => Some(Self::Ukrainian),
            "be" => Some(Self::Belarusian),
            "de" => Some(Self::German),
            "es" => Some(Self::Spanish),
            "en" => Some(Self::English),
            "fr" => Some(Self::French),
            "pl" => Some(Self::Polish),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LanguagePreference {
    System,
    Explicit(Language),
}

impl Default for LanguagePreference {
    fn default() -> Self {
        // Older profiles never stored a language: leave the current UI in Russian.
        Self::Explicit(Language::Russian)
    }
}

impl LanguagePreference {
    pub(crate) fn parse(selection: &str, ready: &[Language]) -> Option<Self> {
        if selection == "system" {
            return Some(Self::System);
        }
        let language = Language::from_primary_subtag(selection)?;
        ready.contains(&language).then_some(Self::Explicit(language))
    }

    pub(crate) fn stored(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Explicit(locale) => locale.tag(),
        }
    }

    /// Only System consults the supplied host language list.
    pub(crate) fn resolve_with<T: AsRef<str>, I: IntoIterator<Item = T>>(
        self,
        preferred: impl FnOnce() -> I,
        ready: &[Language],
    ) -> Language {
        match self {
            Self::System => self.resolve(preferred(), ready),
            Self::Explicit(_) => self.resolve(std::iter::empty::<T>(), ready),
        }
    }

    fn resolve<T: AsRef<str>>(
        self,
        preferred: impl IntoIterator<Item = T>,
        ready: &[Language],
    ) -> Language {
        match self {
            Self::Explicit(locale) if ready.contains(&locale) => locale,
            Self::Explicit(_) => Language::Russian,
            Self::System => preferred
                .into_iter()
                .filter_map(|s| {
                    let primary = s.as_ref().split(['-', '_', '.', '@']).next()?;
                    Language::from_primary_subtag(primary)
                })
                .find(|lang| ready.contains(lang))
                .unwrap_or(Language::Russian),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Language::*, *};
    const FIXTURE: &[Language] = &[Russian, Ukrainian, Belarusian, German, Spanish, English];

    #[test]
    fn effective_snapshot_starts_russian_and_round_trips_language_values() {
        let snapshot = EffectiveLanguage::new();
        assert_eq!(snapshot.load(), Russian);
        for lang in [Polish, Ukrainian, Belarusian, German, English, Spanish, French, Russian] {
            snapshot.store(lang);
            assert_eq!(snapshot.load(), lang);
        }
    }

    #[test]
    fn injected_host_order_only_affects_system_and_respects_the_release_gate() {
        let host_tags = || ["ja-JP", "de-DE", "en-US"];
        assert_eq!(LanguagePreference::System.resolve_with(host_tags, FIXTURE), German);
        assert_eq!(
            LanguagePreference::System.resolve_with(host_tags, RELEASE_LANGUAGES),
            German,
        );

        let explicit = LanguagePreference::Explicit(English);
        let unexpected_host_read = || -> [&str; 0] {
            panic!("Explicit language must not consult the host");
        };
        assert_eq!(explicit.resolve_with(unexpected_host_read, FIXTURE), English);
        assert_eq!(
            explicit.resolve_with(unexpected_host_read, RELEASE_LANGUAGES),
            English,
        );
        assert_eq!(LanguagePreference::System.stored(), "system");
        assert_eq!(explicit.stored(), "en");
    }

    #[test]
    fn old_or_invalid_preferences_remain_russian() {
        for v in ["", "broken", "xx", "ru_RU", "xxx"] {
            let mode = LanguagePreference::parse(v, RELEASE_LANGUAGES).unwrap_or_default();
            assert_eq!(mode.stored(), "ru", "{v}");
            assert_eq!(mode.resolve(["en-US"], FIXTURE), Russian);
        }
    }

    #[test]
    fn system_checks_order_and_normalizes_regional_tags() {
        let system = LanguagePreference::parse("system", FIXTURE).unwrap();
        assert_eq!(system.stored(), "system");
        assert_eq!(system.resolve(["ja-JP", "uk-UA", "en-US"], FIXTURE), Ukrainian);
        assert_eq!(system.resolve(["be-Cyrl-BY"], FIXTURE), Belarusian);
        assert_eq!(system.resolve(["DE_de.UTF-8"], FIXTURE), German);
        assert_eq!(system.resolve(["es-419"], FIXTURE), Spanish);
        assert_eq!(system.resolve(["es-MX"], RELEASE_LANGUAGES), Spanish);
        assert_eq!(system.resolve(std::iter::empty::<&str>(), FIXTURE), Russian);
    }

    #[test]
    fn explicit_language_is_stable_and_only_ready_choices_are_accepted() {
        let explicit = LanguagePreference::parse("en", FIXTURE).unwrap();
        assert_eq!(explicit.stored(), "en");
        assert_eq!(explicit.resolve(["ru"], FIXTURE), English);
        assert_eq!(explicit.resolve(["ru"], RELEASE_LANGUAGES), English);
        assert!(LanguagePreference::parse("en", RELEASE_LANGUAGES).is_some());
        assert_eq!(LanguagePreference::parse("RU", FIXTURE).unwrap().stored(), "ru");
    }
}
