/// A language lyrics are translated into, one for each Sonora locale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Language {
    tag: &'static str,
    /// The code Google Translate names the language by.
    code: &'static str,
}

impl Language {
    /// The language for a Sonora locale tag, such as `pt-BR`.
    pub fn from_tag(tag: &str) -> Option<Self> {
        let (tag, code) = match tag {
            "en-US" => ("en-US", "en"),
            "de" => ("de", "de"),
            "es" => ("es", "es"),
            "ca" => ("ca", "ca"),
            "fr" => ("fr", "fr"),
            "it" => ("it", "it"),
            "id" => ("id", "id"),
            "ja" => ("ja", "ja"),
            "ko" => ("ko", "ko"),
            "ru" => ("ru", "ru"),
            "uk" => ("uk", "uk"),
            "pl" => ("pl", "pl"),
            "cs" => ("cs", "cs"),
            "pt-BR" => ("pt-BR", "pt"),
            "pt-PT" => ("pt-PT", "pt-PT"),
            "zh-CN" => ("zh-CN", "zh-CN"),
            "zh-TW" => ("zh-TW", "zh-TW"),
            "tr" => ("tr", "tr"),
            "sq" => ("sq", "sq"),
            "vi" => ("vi", "vi"),
            "fa" => ("fa", "fa"),
            _ => return None,
        };
        Some(Self { tag, code })
    }

    /// The Sonora locale tag of the language, which names it in stored translations.
    pub fn tag(self) -> &'static str {
        self.tag
    }

    /// The code Google Translate names the language by.
    pub(crate) fn code(self) -> &'static str {
        self.code
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_locale_has_a_language() {
        for tag in [
            "en-US", "de", "es", "ca", "fr", "it", "id", "ja", "ko", "ru", "uk", "pl", "cs",
            "pt-BR", "pt-PT", "zh-CN", "zh-TW", "tr", "sq", "vi", "fa",
        ] {
            assert_eq!(Language::from_tag(tag).map(Language::tag), Some(tag));
        }
        assert_eq!(Language::from_tag("pt-BR").map(Language::code), Some("pt"));
        assert_eq!(Language::from_tag("xx"), None);
    }
}
