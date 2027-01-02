use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::{PoisonError, RwLock};

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource};
use gpui::SharedString;

use crate::Language;

/// One message or term of an FTL file.
struct Entry {
    /// With the leading `-` of a term.
    name: &'static str,
    /// The whole entry as the file spells it, its name included.
    text: &'static str,
}

/// The messages of one language. Text with nothing to fill in is shared straight from the embedded
/// file, and any other message is parsed when it is first drawn, so what never shows costs nothing.
pub(crate) struct Locale {
    language: Language,
    /// Sorted by name.
    entries: Box<[Entry]>,
    /// The messages parsed so far, with every message and term they refer to.
    parsed: RwLock<FluentBundle<FluentResource>>,
}

impl Locale {
    pub(crate) fn new(language: Language) -> Self {
        Self::read(language, language.sources())
    }

    fn read(language: Language, sources: &'static [(&'static str, &'static str)]) -> Self {
        let mut entries: Vec<Entry> = sources
            .iter()
            .flat_map(|(_, source)| entries(source))
            .collect();
        entries.sort_by_key(|entry| entry.name);
        entries.dedup_by_key(|entry| entry.name);

        let mut parsed = FluentBundle::new_concurrent(vec![language.tag()]);
        parsed.set_use_isolating(false);
        // `PLATFORM()` in a message names the system, `linux`, `macos` or `windows`, for wording
        // that differs between them.
        if let Err(error) = parsed.add_function("PLATFORM", |_, _| std::env::consts::OS.into()) {
            log::error!("i18n: cannot add the PLATFORM function: {error}");
        }
        Self {
            language,
            entries: entries.into(),
            parsed: RwLock::new(parsed),
        }
    }

    /// The name of every message, without the terms.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &'static str> {
        self.entries
            .iter()
            .map(|entry| entry.name)
            .filter(|name| !name.starts_with('-'))
    }

    pub(crate) fn contains(&self, key: &str) -> bool {
        self.find(key).is_some()
    }

    /// The text of `key` with `args` filled in, or nothing when the locale lacks it.
    pub(crate) fn format(&self, key: &str, args: Option<&FluentArgs>) -> Option<SharedString> {
        let entry = self.find(key)?;
        if let Some(text) = plain(entry.value()) {
            return Some(SharedString::new_static(text));
        }

        let parsed = self.parsed.read().unwrap_or_else(PoisonError::into_inner);
        if parsed.has_message(key) {
            return self.fill(&parsed, key, args);
        }
        drop(parsed);
        let mut parsed = self.parsed.write().unwrap_or_else(PoisonError::into_inner);
        self.parse(entry, &mut parsed);
        self.fill(&parsed, key, args)
    }

    fn fill(
        &self,
        parsed: &FluentBundle<FluentResource>,
        key: &str,
        args: Option<&FluentArgs>,
    ) -> Option<SharedString> {
        let pattern = parsed.get_message(key)?.value()?;
        let mut errors = Vec::new();
        let text = parsed.format_pattern(pattern, args, &mut errors);
        for error in &errors {
            log::warn!("i18n: cannot format {key}: {error}");
        }
        Some(match text {
            Cow::Borrowed(text) => SharedString::from(text.to_owned()),
            Cow::Owned(text) => SharedString::from(text),
        })
    }

    /// Parses `entry` and whatever it refers to into `parsed`, each of them once, so entries that
    /// refer to each other or to themselves end. Of a malformed one goes in what could be read.
    fn parse(&self, entry: &Entry, parsed: &mut FluentBundle<FluentResource>) {
        let mut seen = HashSet::new();
        let mut waiting = vec![entry];
        while let Some(entry) = waiting.pop() {
            if !seen.insert(entry.name) {
                continue;
            }
            let resource = match FluentResource::try_new(entry.text.to_owned()) {
                Ok(resource) => resource,
                Err((resource, errors)) => {
                    for error in errors {
                        let (language, name) = (self.language.id(), entry.name);
                        log::error!("i18n: cannot parse {name} of {language}: {error}");
                    }
                    resource
                }
            };
            // refused when it is in already, and then so is all it refers to
            if parsed.add_resource(resource).is_ok() {
                waiting.extend(words(entry.value()).filter_map(|name| self.find(name)));
            }
        }
    }

    fn find(&self, name: &str) -> Option<&Entry> {
        let at = self.entries.binary_search_by(|entry| entry.name.cmp(name));
        at.ok().map(|at| &self.entries[at])
    }
}

impl Entry {
    /// Everything behind the `=`.
    fn value(&self) -> &'static str {
        self.text.split_once('=').map_or("", |(_, value)| value)
    }
}

/// Every message and term of an FTL file. Each starts at the beginning of a line with its name
/// followed by `=`, and lasts until the next line that starts one or a comment.
fn entries(source: &'static str) -> Vec<Entry> {
    let mut found = Vec::new();
    let mut open: Option<(&'static str, usize)> = None;
    let mut at = 0;
    for line in source.split_inclusive('\n') {
        let named = name(line);
        if (named.is_some() || line.starts_with('#'))
            && let Some((name, start)) = open.take()
        {
            let text = &source[start..at];
            found.push(Entry { name, text });
        }
        if let Some(name) = named {
            open = Some((name, at));
        }
        at += line.len();
    }
    if let Some((name, start)) = open {
        let text = &source[start..];
        found.push(Entry { name, text });
    }
    found
}

/// The name `line` starts with, if it starts a message or a term.
fn name(line: &str) -> Option<&str> {
    let bare = line.strip_prefix('-').unwrap_or(line);
    if !bare.starts_with(|letter: char| letter.is_ascii_alphabetic()) {
        return None;
    }
    let end = line.len() - bare.len() + bare.find(|letter| !in_name(letter))?;
    let (name, rest) = line.split_at(end);
    rest.trim_start_matches(' ')
        .starts_with('=')
        .then_some(name)
}

fn in_name(letter: char) -> bool {
    letter.is_ascii_alphanumeric() || letter == '-' || letter == '_'
}

/// Every run of letters in `value` that could name a message or a term. It takes ordinary words
/// too, which at worst parses a message early.
fn words(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(|letter| !in_name(letter))
        .filter(|word| !word.is_empty())
}

/// The text of a message that stands on one line and has nothing to fill in. Fluent trims plain
/// spaces alone, so a no-break space at either end stays.
fn plain(value: &'static str) -> Option<&'static str> {
    let (line, rest) = value.split_once('\n').unwrap_or((value, ""));
    let blank = [' ', '\r', '\n'];
    let text = line.trim_matches(blank);
    let whole =
        rest.trim_matches(blank).is_empty() && !text.is_empty() && !text.contains(['{', '}']);
    whole.then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_malformed_message_that_names_itself_is_missing_rather_than_endless() {
        let locale = Locale::read(Language::ALL[0], &[("broken.ftl", "looped = { looped\n")]);
        assert_eq!(locale.format("looped", None), None);
    }

    #[test]
    fn a_message_before_a_malformed_line_is_still_read() {
        const SOURCES: &[(&str, &str)] =
            &[("broken.ftl", "greeting = Hello { $name }\nstray words\n")];
        let locale = Locale::read(Language::ALL[0], SOURCES);
        let mut args = FluentArgs::new();
        args.set("name", "Ada");
        let text = locale.format("greeting", Some(&args));
        assert_eq!(text.as_deref(), Some("Hello Ada"));
    }

    #[test]
    fn a_no_break_space_at_the_end_of_a_message_stays() {
        const SOURCES: &[(&str, &str)] = &[("spaces.ftl", "unit = kbps\u{a0} \nother = x\n")];
        let locale = Locale::read(Language::ALL[0], SOURCES);
        assert_eq!(locale.format("unit", None).as_deref(), Some("kbps\u{a0}"));
    }

    /// Every locale answers each key as a bundle of its whole files does.
    #[test]
    fn messages_read_alone_match_the_whole_files() {
        for language in Language::ALL {
            let locale = Locale::new(language);
            let mut whole = FluentBundle::new_concurrent(vec![language.tag()]);
            whole.set_use_isolating(false);
            whole
                .add_function("PLATFORM", |_, _| std::env::consts::OS.into())
                .unwrap();
            for (_, source) in language.sources() {
                let resource = FluentResource::try_new((*source).to_owned()).unwrap();
                whole.add_resource(resource).unwrap();
            }

            for key in locale.keys() {
                let mut args = FluentArgs::new();
                for name in ["count", "name", "year", "first"] {
                    args.set(name, 3);
                }
                let pattern = whole.get_message(key).unwrap().value().unwrap();
                let expected = whole.format_pattern(pattern, Some(&args), &mut Vec::new());
                let text = locale.format(key, Some(&args)).unwrap();
                assert_eq!(text.as_ref(), expected.as_ref(), "{key}");
            }
        }
    }
}
