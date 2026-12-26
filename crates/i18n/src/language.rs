use unic_langid::{LanguageIdentifier, langid};

mod generated {
    include!(concat!(env!("OUT_DIR"), "/locales.rs"));
}

pub const AUTO: &str = "auto";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Language {
    English,
    German,
    Spanish,
    Catalan,
    French,
    Italian,
    Indonesian,
    Japanese,
    Korean,
    Russian,
    Ukrainian,
    Polish,
    Czech,
    PortugueseBrazilian,
    PortugueseEuropean,
    ChineseSimplified,
    ChineseTraditional,
    Turkish,
    Albanian,
    Vietnamese,
    Persian,
    Arabic,
}

impl Language {
    pub const ALL: [Self; 22] = [
        Self::English,
        Self::German,
        Self::Spanish,
        Self::Catalan,
        Self::French,
        Self::Italian,
        Self::Indonesian,
        Self::Japanese,
        Self::Korean,
        Self::Russian,
        Self::Ukrainian,
        Self::Polish,
        Self::Czech,
        Self::PortugueseBrazilian,
        Self::PortugueseEuropean,
        Self::ChineseSimplified,
        Self::ChineseTraditional,
        Self::Turkish,
        Self::Albanian,
        Self::Vietnamese,
        Self::Persian,
        Self::Arabic,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::English => "en-US",
            Self::German => "de",
            Self::Spanish => "es",
            Self::Catalan => "ca",
            Self::French => "fr",
            Self::Italian => "it",
            Self::Indonesian => "id",
            Self::Japanese => "ja",
            Self::Korean => "ko",
            Self::Russian => "ru",
            Self::Ukrainian => "uk",
            Self::Polish => "pl",
            Self::Czech => "cs",
            Self::PortugueseBrazilian => "pt-BR",
            Self::PortugueseEuropean => "pt-PT",
            Self::ChineseSimplified => "zh-CN",
            Self::ChineseTraditional => "zh-TW",
            Self::Turkish => "tr",
            Self::Albanian => "sq",
            Self::Vietnamese => "vi",
            Self::Persian => "fa",
            Self::Arabic => "ar",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::German => "Deutsch",
            Self::Spanish => "Español",
            Self::Catalan => "Català",
            Self::French => "Français",
            Self::Italian => "Italiano",
            Self::Indonesian => "Bahasa Indonesia",
            Self::Japanese => "日本語",
            Self::Korean => "한국어",
            Self::Russian => "Русский",
            Self::Ukrainian => "Українська",
            Self::Polish => "Polski",
            Self::Czech => "Čeština",
            Self::PortugueseBrazilian => "Português (Brasil)",
            Self::PortugueseEuropean => "Português (Portugal)",
            Self::ChineseSimplified => "简体中文",
            Self::ChineseTraditional => "繁體中文",
            Self::Turkish => "Türkçe",
            Self::Albanian => "Shqip",
            Self::Vietnamese => "Tiếng Việt",
            Self::Persian => "فارسی",
            Self::Arabic => "العربية",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|language| language.id() == id)
    }

    /// Whether it is written right to left, in the Arabic script.
    pub fn right_to_left(self) -> bool {
        matches!(self, Self::Persian | Self::Arabic)
    }

    /// The mark this language puts before the fraction of a decimal number written in Latin
    /// digits: a comma almost everywhere Sonora ships, a full stop in English, Persian and the
    /// East Asian languages.
    pub fn decimal_separator(self) -> char {
        match self {
            Self::English
            | Self::Japanese
            | Self::Korean
            | Self::ChineseSimplified
            | Self::ChineseTraditional
            | Self::Persian
            | Self::Arabic => '.',
            _ => ',',
        }
    }

    pub fn detect() -> Self {
        sys_locale::get_locale().map_or(Self::English, |locale| Self::closest(&locale))
    }

    /// The shipped language nearest to a system locale such as `pt-PT` or `pt_PT.UTF-8`.
    /// Chinese script tags take priority over the region. Languages with several variants
    /// match the region first, then fall back to the first variant in `ALL`.
    fn closest(locale: &str) -> Self {
        let wanted = parts(locale);

        if wanted.0 == "zh" {
            let tag = locale.split(['.', '@']).next().unwrap_or_default();
            let script = tag.split(['-', '_']).find(|subtag| subtag.len() == 4);
            if let Some(script) = script {
                if script.eq_ignore_ascii_case("Hant") {
                    return Self::ChineseTraditional;
                }
                if script.eq_ignore_ascii_case("Hans") {
                    return Self::ChineseSimplified;
                }
            }
            if matches!(wanted.1.as_deref(), Some("TW" | "HK" | "MO")) {
                return Self::ChineseTraditional;
            }
        }

        Self::ALL
            .into_iter()
            .find(|language| parts(language.id()) == wanted)
            .or_else(|| {
                Self::ALL
                    .into_iter()
                    .find(|language| parts(language.id()).0 == wanted.0)
            })
            .unwrap_or(Self::English)
    }

    pub(crate) fn tag(self) -> LanguageIdentifier {
        match self {
            Self::English => langid!("en-US"),
            Self::German => langid!("de"),
            Self::Spanish => langid!("es"),
            Self::Catalan => langid!("ca"),
            Self::French => langid!("fr"),
            Self::Italian => langid!("it"),
            Self::Indonesian => langid!("id"),
            Self::Japanese => langid!("ja"),
            Self::Korean => langid!("ko"),
            Self::Russian => langid!("ru"),
            Self::Ukrainian => langid!("uk"),
            Self::Polish => langid!("pl"),
            Self::Czech => langid!("cs"),
            Self::PortugueseBrazilian => langid!("pt-BR"),
            Self::PortugueseEuropean => langid!("pt-PT"),
            Self::ChineseSimplified => langid!("zh-CN"),
            Self::ChineseTraditional => langid!("zh-TW"),
            Self::Turkish => langid!("tr"),
            Self::Albanian => langid!("sq"),
            Self::Vietnamese => langid!("vi"),
            Self::Persian => langid!("fa"),
            Self::Arabic => langid!("ar"),
        }
    }

    pub(crate) fn sources(self) -> &'static [(&'static str, &'static str)] {
        generated::sources(self.id())
    }
}

pub fn resolve(id: &str) -> Language {
    Language::from_id(id).unwrap_or_else(Language::detect)
}

/// The language and the region of a locale tag, lowercased and uppercased. The encoding and
/// modifier a POSIX locale carries are dropped, and so is a script such as `Hans`.
fn parts(tag: &str) -> (String, Option<String>) {
    let tag = tag.split(['.', '@']).next().unwrap_or_default();
    let mut subtags = tag.split(['-', '_']);
    let language = subtags.next().unwrap_or_default().to_lowercase();
    let region = subtags
        .find(|subtag| {
            subtag.len() == 2 && subtag.chars().all(|letter| letter.is_ascii_alphabetic())
        })
        .map(str::to_uppercase);
    (language, region)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_picks_its_own_variant() {
        assert_eq!(Language::closest("pt-PT"), Language::PortugueseEuropean);
        assert_eq!(
            Language::closest("pt_PT.UTF-8"),
            Language::PortugueseEuropean
        );
        assert_eq!(Language::closest("pt-BR"), Language::PortugueseBrazilian);
        assert_eq!(Language::closest("zh-Hans-CN"), Language::ChineseSimplified);
    }

    #[test]
    fn chinese_follows_the_script_before_the_region() {
        assert_eq!(Language::closest("zh-TW"), Language::ChineseTraditional);
        assert_eq!(
            Language::closest("zh_HK.UTF-8"),
            Language::ChineseTraditional
        );
        assert_eq!(Language::closest("zh-Hant"), Language::ChineseTraditional);
        assert_eq!(
            Language::closest("zh-Hant-CN"),
            Language::ChineseTraditional
        );
        assert_eq!(Language::closest("zh-Hans-TW"), Language::ChineseSimplified);
        assert_eq!(Language::closest("zh-CN"), Language::ChineseSimplified);
        assert_eq!(Language::closest("zh"), Language::ChineseSimplified);
    }

    #[test]
    fn an_unshipped_region_falls_back_to_the_language() {
        assert_eq!(Language::closest("pt"), Language::PortugueseBrazilian);
        assert_eq!(Language::closest("pt-AO"), Language::PortugueseBrazilian);
        assert_eq!(Language::closest("de-AT"), Language::German);
        assert_eq!(Language::closest("en-GB"), Language::English);
    }

    #[test]
    fn an_unknown_language_falls_back_to_english() {
        assert_eq!(Language::closest("nl-NL"), Language::English);
        assert_eq!(Language::closest(""), Language::English);
    }
}
