use std::borrow::Cow;
use std::sync::{PoisonError, RwLock};

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource};
use gpui::SharedString;

use crate::Language;

/// Where one message or term stands in the FTL files of its locale.
struct Entry {
    file: u8,
    /// The name, with the leading `-` of a term.
    name: u8,
    start: u32,
    end: u32,
}

/// The messages of one language. Text with nothing to fill in is shared straight from the embedded
/// file, and any other message is parsed when it is first drawn, so what never shows costs nothing.
pub(crate) struct Locale {
    language: Language,
    sources: &'static [(&'static str, &'static str)],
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
        let mut entries = Vec::new();
        for (file, (_, source)) in sources.iter().enumerate() {
            index(source, file as u8, &mut entries);
        }
        entries.sort_by_key(|entry| entry.name(sources));
        entries.dedup_by_key(|entry| entry.name(sources));

        let mut parsed = FluentBundle::new_concurrent(vec![language.tag()]);
        parsed.set_use_isolating(false);
        // `PLATFORM()` in a message names the system, `linux`, `macos` or `windows`, for wording
        // that differs between them.
        if let Err(error) = parsed.add_function("PLATFORM", |_, _| std::env::consts::OS.into()) {
            log::error!("i18n: cannot add the PLATFORM function: {error}");
        }
        Self {
            language,
            sources,
            entries: entries.into(),
            parsed: RwLock::new(parsed),
        }
    }

    /// The name of every message, without the terms.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &'static str> {
        self.entries
            .iter()
            .map(|entry| entry.name(self.sources))
            .filter(|name| !name.starts_with('-'))
    }

    pub(crate) fn contains(&self, key: &str) -> bool {
        self.find(key).is_some()
    }

    /// The text of `key` with `args` filled in, or nothing when the locale lacks it.
    pub(crate) fn format(&self, key: &str, args: Option<&FluentArgs>) -> Option<SharedString> {
        let entry = self.find(key)?;
        if let Some(text) = plain(entry.value(self.sources)) {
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

    /// Parses `entry` and whatever it refers to into `parsed`. An entry already there is refused
    /// by the bundle, which also ends a circle of references. One that is malformed never gets
    /// there, so nothing it refers to is followed.
    fn parse(&self, entry: &Entry, parsed: &mut FluentBundle<FluentResource>) {
        let text = entry.text(self.sources);
        let resource = match FluentResource::try_new(text.to_owned()) {
            Ok(resource) => resource,
            Err((_, errors)) => {
                for error in errors {
                    let (language, name) = (self.language.id(), entry.name(self.sources));
                    log::error!("i18n: cannot parse {name} of {language}: {error}");
                }
                return;
            }
        };
        if parsed.add_resource(resource).is_err() {
            return;
        }
        for name in words(entry.value(self.sources)) {
            if let Some(entry) = self.find(name) {
                self.parse(entry, parsed);
            }
        }
    }

    fn find(&self, name: &str) -> Option<&Entry> {
        let at = self
            .entries
            .binary_search_by(|entry| entry.name(self.sources).cmp(name));
        at.ok().map(|at| &self.entries[at])
    }
}

impl Entry {
    fn text(&self, sources: &[(&str, &'static str)]) -> &'static str {
        &sources[self.file as usize].1[self.start as usize..self.end as usize]
    }

    fn name(&self, sources: &[(&str, &'static str)]) -> &'static str {
        &self.text(sources)[..self.name as usize]
    }

    /// Everything behind the `=`.
    fn value(&self, sources: &[(&str, &'static str)]) -> &'static str {
        let rest = &self.text(sources)[self.name as usize..];
        rest.split_once('=').map_or("", |(_, value)| value)
    }
}

/// Adds every message and term of an FTL file to `entries`. Each starts at the beginning of a line
/// with its name followed by `=`, and lasts until the next line that starts one or a comment.
fn index(source: &str, file: u8, entries: &mut Vec<Entry>) {
    let mut open = false;
    let mut start = 0;
    for line in source.split_inclusive('\n') {
        let named = name(line);
        if (named.is_some() || line.starts_with('#'))
            && open
            && let Some(last) = entries.last_mut()
        {
            last.end = start;
            open = false;
        }
        if let Some(name) = named {
            open = true;
            entries.push(Entry {
                file,
                name,
                start,
                end: source.len() as u32,
            });
        }
        start += line.len() as u32;
    }
}

/// How long the name is that `line` starts with, if it starts a message or a term.
fn name(line: &str) -> Option<u8> {
    let bare = line.strip_prefix('-').unwrap_or(line);
    if !bare.starts_with(|letter: char| letter.is_ascii_alphabetic()) {
        return None;
    }
    let end = bare.find(|letter| !in_name(letter))?;
    let assigned = bare[end..].trim_start_matches(' ').starts_with('=');
    let length = line.len() - bare.len() + end;
    assigned.then(|| u8::try_from(length).ok()).flatten()
}

fn in_name(letter: char) -> bool {
    letter.is_ascii_alphanumeric() || letter == '-' || letter == '_'
}

/// Every run of letters in `value` that could name a message or a term.
fn words(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(|letter| !in_name(letter))
        .filter(|word| !word.is_empty())
}

/// The text of a message that stands on one line and has nothing to fill in.
fn plain(value: &'static str) -> Option<&'static str> {
    let (line, rest) = value.split_once('\n').unwrap_or((value, ""));
    let text = line.trim_start_matches(' ').trim_end();
    let whole = rest.trim().is_empty() && !text.is_empty() && !text.contains(['{', '}']);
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
