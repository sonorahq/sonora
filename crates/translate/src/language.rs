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

    /// Whether lyrics a source tags with the language `tag`, such as `es`, `pt-BR` or `zh-Hant`,
    /// are written in this language already. Regions do not count, except that Chinese has to
    /// name its script, or a region that tells it, to match either of the two Chinese. A named
    /// script wins over the region.
    pub fn wrote(self, tag: &str) -> bool {
        let tag = tag.to_ascii_lowercase();
        let mut parts = tag.split(['-', '_']);
        let base = parts.next().unwrap_or_default();
        let own = self.tag.split('-').next().unwrap_or_default();
        if base != own {
            return false;
        }
        if base != "zh" {
            return true;
        }
        let mut parts = parts.peekable();
        for _ in 0..3 {
            if parts
                .next_if(|part| {
                    part.len() == 3 && part.bytes().all(|byte| byte.is_ascii_alphabetic())
                })
                .is_none()
            {
                break;
            }
        }
        let script = parts
            .next_if(|part| part.len() == 4 && part.bytes().all(|byte| byte.is_ascii_alphabetic()));
        let region = parts.next_if(|part| {
            (part.len() == 2 && part.bytes().all(|byte| byte.is_ascii_alphabetic()))
                || (part.len() == 3 && part.bytes().all(|byte| byte.is_ascii_digit()))
        });
        matches!(
            (self.tag, script, region),
            ("zh-TW", Some("hant"), _)
                | ("zh-CN", Some("hans"), _)
                | ("zh-TW", None, Some("tw" | "hk" | "mo"))
                | ("zh-CN", None, Some("cn" | "sg"))
        )
    }

    /// The Sonora locale tag of the language, which names it in stored translations.
    pub fn tag(self) -> &'static str {
        self.tag
    }

    /// The code Google Translate names the language by.
    pub(crate) fn code(self) -> &'static str {
        self.code
    }

    /// The target language code DeepL accepts, or `None` when DeepL does not support the locale.
    pub(crate) fn deepl_code(self) -> Option<&'static str> {
        Some(match self.tag {
            "en-US" => "EN-US",
            "de" => "DE",
            "es" => "ES",
            "fr" => "FR",
            "it" => "IT",
            "id" => "ID",
            "ja" => "JA",
            "ko" => "KO",
            "ru" => "RU",
            "uk" => "UK",
            "pl" => "PL",
            "cs" => "CS",
            "pt-BR" => "PT-BR",
            "pt-PT" => "PT-PT",
            "zh-CN" => "ZH-HANS",
            "zh-TW" => "ZH-HANT",
            "tr" => "TR",
            "vi" => "VI",
            _ => return None,
        })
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
        assert_eq!(
            Language::from_tag("en-US").and_then(Language::deepl_code),
            Some("EN-US")
        );
        assert_eq!(
            Language::from_tag("zh-CN").and_then(Language::deepl_code),
            Some("ZH-HANS")
        );
        assert_eq!(Language::from_tag("xx"), None);
    }

    #[test]
    fn a_source_tag_matches_the_language_whatever_its_region() {
        let spanish = Language::from_tag("es").unwrap();
        assert!(spanish.wrote("es"));
        assert!(spanish.wrote("es-419"));
        assert!(!spanish.wrote("en"));
        assert!(Language::from_tag("pt-BR").unwrap().wrote("pt-PT"));
        assert!(Language::from_tag("en-US").unwrap().wrote("EN"));
    }

    #[test]
    fn chinese_has_to_name_its_script() {
        let simplified = Language::from_tag("zh-CN").unwrap();
        let traditional = Language::from_tag("zh-TW").unwrap();
        assert!(simplified.wrote("zh-Hans"));
        assert!(!simplified.wrote("zh-Hant"));
        assert!(traditional.wrote("zh-Hant-HK"));
        assert!(!traditional.wrote("zh"));
        assert!(!simplified.wrote("zh"));
    }

    #[test]
    fn extensions_and_variants_do_not_name_the_chinese_script() {
        let simplified = Language::from_tag("zh-CN").unwrap();
        let traditional = Language::from_tag("zh-TW").unwrap();
        assert!(simplified.wrote("zh-CN-x-hant"));
        assert!(!traditional.wrote("zh-CN-x-hant"));
        assert!(traditional.wrote("zh-TW-u-ca-hans"));
        assert!(!simplified.wrote("zh-TW-u-ca-hans"));
        assert!(simplified.wrote("zh-CN-1996-hant"));
        assert!(traditional.wrote("zh-cmn-Hant-CN"));
        assert!(!simplified.wrote("zh-Latn-CN"));
    }

    #[test]
    fn a_named_chinese_script_outranks_the_region() {
        let simplified = Language::from_tag("zh-CN").unwrap();
        let traditional = Language::from_tag("zh-TW").unwrap();
        assert!(!simplified.wrote("zh-Hant-CN"));
        assert!(!traditional.wrote("zh-Hans-TW"));
        assert!(simplified.wrote("zh-CN"));
        assert!(traditional.wrote("zh-TW"));
    }
}
