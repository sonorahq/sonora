mod language;
mod locale;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use fluent_bundle::FluentValue;
use gpui::SharedString;

pub use fluent_bundle::FluentArgs;
pub use language::{AUTO, Language, resolve};
use locale::Locale;

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
/// The messages of each locale, indexed the first time a lookup needs them. An ordinary run only
/// ever indexes the active language and the English fallback.
static LOCALES: [OnceLock<Locale>; Language::ALL.len()] =
    [const { OnceLock::new() }; Language::ALL.len()];
/// Keys already reported missing from English, so a key that renders every frame warns once.
/// Keys with an English fallback bypass this lock.
static UNKNOWN: Mutex<BTreeSet<Box<str>>> = Mutex::new(BTreeSet::new());

pub trait Value<'a> {
    fn value(self) -> FluentValue<'a>;
}

macro_rules! values {
    ($($type:ty),* $(,)?) => {
        $(
            impl<'a> Value<'a> for $type {
                fn value(self) -> FluentValue<'a> {
                    FluentValue::from(self)
                }
            }
        )*
    };
}

values![i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f32, f64];

impl<'a> Value<'a> for String {
    fn value(self) -> FluentValue<'a> {
        text(Cow::Owned(self))
    }
}

impl<'a> Value<'a> for &'a str {
    fn value(self) -> FluentValue<'a> {
        text(Cow::Borrowed(self))
    }
}

impl<'a> Value<'a> for &'a String {
    fn value(self) -> FluentValue<'a> {
        text(Cow::Borrowed(self.as_str()))
    }
}

impl<'a> Value<'a> for &'a SharedString {
    fn value(self) -> FluentValue<'a> {
        text(Cow::Borrowed(self.as_ref()))
    }
}

/// Opens a stretch of text whose direction is its own, whatever stands around it.
const ISOLATE: char = '\u{2068}';
/// Closes the stretch [`ISOLATE`] opened, and every override left open inside it.
const ISOLATE_END: char = '\u{2069}';

/// Text filled into a message. Text that steers its own direction, as a name written with a
/// right-to-left override is, is closed off from the sentence around it, which it would turn
/// around as well when it leaves the override open.
fn text(text: Cow<'_, str>) -> FluentValue<'_> {
    let steers = |letter: char| matches!(letter, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    match text.contains(steers) {
        true => FluentValue::String(Cow::Owned(format!("{ISOLATE}{text}{ISOLATE_END}"))),
        false => FluentValue::String(text),
    }
}

#[macro_export]
macro_rules! t {
    ($key:literal) => {
        $crate::lookup($key, ::std::option::Option::None)
    };
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {{
        let mut args = $crate::FluentArgs::new();
        $(
            args.set(stringify!($name), $crate::Value::value($value));
        )+
        $crate::lookup($key, ::std::option::Option::Some(&args))
    }};
}

pub fn language() -> Language {
    Language::ALL[ACTIVE.load(Ordering::Relaxed)]
}

pub fn set(language: Language) {
    ACTIVE.store(language as usize, Ordering::Relaxed);
}

pub fn lookup(key: &str, args: Option<&FluentArgs>) -> SharedString {
    let active = language();
    if let Some(text) = format(active, key, args) {
        return text;
    }
    if active != Language::English
        && let Some(text) = format(Language::English, key, args)
    {
        return text;
    }
    warn_unknown(key);
    SharedString::from(key.to_owned())
}

pub fn translate(key: &str) -> SharedString {
    let active = language();
    if let Some(text) = format(active, key, None) {
        return text;
    }
    if active != Language::English
        && let Some(text) = format(Language::English, key, None)
    {
        return text;
    }
    SharedString::from(key.to_owned())
}

/// Logs a key that English lacks the first time it is drawn and stays quiet after.
fn warn_unknown(key: &str) {
    let Ok(mut unknown) = UNKNOWN.lock() else {
        return;
    };
    if unknown.contains(key) {
        return;
    }
    unknown.insert(key.into());
    log::warn!("i18n: {key} is missing from English");
}

fn format(language: Language, key: &str, args: Option<&FluentArgs>) -> Option<SharedString> {
    locale(language).format(key, args)
}

/// The messages of `language`, indexed at the first call.
fn locale(language: Language) -> &'static Locale {
    LOCALES[language as usize].get_or_init(|| open(language))
}

/// Indexes the messages of `language` and logs how many of them are drawn in English.
fn open(language: Language) -> Locale {
    let locale = Locale::new(language);
    if language != Language::English && log::log_enabled!(log::Level::Warn) {
        let untranslated: Vec<&str> = self::locale(Language::English)
            .keys()
            .filter(|key| !locale.contains(key))
            .collect();
        if !untranslated.is_empty() {
            log::warn!(
                "i18n: {} draws {} keys in English",
                language.id(),
                untranslated.len()
            );
            log::debug!(
                "i18n: {} draws these keys in English: {}",
                language.id(),
                untranslated.join(", ")
            );
        }
    }
    locale
}

#[cfg(test)]
fn keys(language: Language) -> Vec<&'static str> {
    Locale::new(language).keys().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_carries_every_key() {
        let english = keys(Language::English);
        assert!(english.len() > 100);
    }

    #[test]
    fn no_locale_invents_a_key() {
        let english = keys(Language::English);

        for language in Language::ALL {
            let extra: Vec<&str> = keys(language)
                .into_iter()
                .filter(|key| !english.contains(key))
                .collect();

            assert!(extra.is_empty(), "{} has extra {extra:?}", language.id());
        }
    }

    #[test]
    fn every_message_resolves() {
        for language in Language::ALL {
            for key in keys(language) {
                assert!(format(language, key, None).is_some(), "{key} has no value");
            }
        }
    }

    #[test]
    fn a_name_that_overrides_direction_is_closed_off() {
        assert_eq!(t!("likers-one", first = "Ada").as_ref(), "Liked by Ada");
        // the override is never closed, so the rest of the sentence would read backwards
        assert_eq!(
            t!("likers-one", first = "\u{202E}adA").as_ref(),
            "Liked by \u{2068}\u{202E}adA\u{2069}"
        );
    }

    #[test]
    fn plurals_pick_the_right_category() {
        let cases = [
            (Language::English, ["1 song", "2 songs", "5 songs"]),
            (Language::Russian, ["1 трек", "2 трека", "5 треков"]),
            (Language::Ukrainian, ["1 трек", "2 треки", "5 треків"]),
            (Language::Polish, ["1 utwór", "2 utwory", "5 utworów"]),
            (Language::Czech, ["1 skladba", "2 skladby", "5 skladeb"]),
            (Language::Persian, ["1 آهنگ", "2 آهنگ", "5 آهنگ"]),
        ];

        for (language, expected) in cases {
            for (count, text) in [1, 2, 5].into_iter().zip(expected) {
                let mut args = FluentArgs::new();
                args.set("count", count);
                assert_eq!(format(language, "count-songs", Some(&args)).unwrap(), text);
            }
        }
    }

    #[test]
    fn translate_resolves_known_key_or_preserves_literal() {
        assert_eq!(translate("home-quick-picks"), "Quick picks");
        assert_eq!(translate("home-recently-added"), "Recently added");
        assert_eq!(translate("Top 50 - Global"), "Top 50 - Global");
    }
}
