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
        let rest: Vec<&str> = parts.collect();
        let named = |script| rest.contains(&script);
        let traditional = match (named("hant"), named("hans")) {
            (true, _) => true,
            (_, true) => false,
            _ => rest.iter().any(|part| ["tw", "hk", "mo"].contains(part)),
        };
        let simplified = match (named("hans"), named("hant")) {
            (true, _) => true,
            (_, true) => false,
            _ => rest.iter().any(|part| ["cn", "sg"].contains(part)),
        };
        match self.tag {
            "zh-TW" => traditional,
            _ => simplified,
        }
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
    fn a_named_chinese_script_outranks_the_region() {
        let simplified = Language::from_tag("zh-CN").unwrap();
        let traditional = Language::from_tag("zh-TW").unwrap();
        assert!(!simplified.wrote("zh-Hant-CN"));
        assert!(!traditional.wrote("zh-Hans-TW"));
        assert!(simplified.wrote("zh-CN"));
        assert!(traditional.wrote("zh-TW"));
    }
}
