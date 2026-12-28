//! Plex's smart playlists, spelled in Sonora's rule model. Plex keeps a smart playlist's rules
//! as a library filter url such as `/library/sections/1/all?type=10&push=1&artist.title=a&or=1&
//! artist.title=b&pop=1`, so this reads that url into a rule tree and writes a tree back.
//!
//! A condition's operator rides on its key: `artist.title!=x` is "does not contain" because the
//! key reads `artist.title!`. Plex mistakes a bare `==` for a value starting with `=`, so every
//! key is percent-encoded, which turns "is" into `track.title%3D=x`. A filter this module has
//! no field for reads into [`Rule::Unknown`] and goes back as it came.

use anyhow::{Context as _, Result};
use music::{Condition, Operand, Operator, Rule, RuleGroup, RuleVocabulary, SmartRules, escape};
use percent_encoding::percent_decode_str;
use serde_json::{Map, Number, Value};

/// The rules Plex takes: its music fields under Sonora's names, and only rules on smart
/// playlists, since an ordinary Plex playlist never becomes one.
pub const VOCABULARY: RuleVocabulary = RuleVocabulary {
    fields: NAMES,
    operators,
    converts: false,
    custom_fields: false,
};

/// What a smart playlist lists. Plex builds an audio one from tracks only.
pub const TRACKS: &str = "10";

/// How a playlist's `content` starts when it holds a filter url. The library's own id or an `x`
/// follows, then [`DIRECTORY`] and the url.
const LIBRARY: &str = "library://";
const DIRECTORY: &str = "/directory/";
/// The query parameters that shape a listing rather than filter it, kept beside the rules.
const OPTIONS: &[&str] = &["type", "includeGuids", "includeExternalMedia", "group"];

/// The fields in the order an editor lists them, the names of [`FIELDS`].
const NAMES: &[&str] = &[
    "title",
    "artist",
    "album",
    "genre",
    "mood",
    "style",
    "year",
    "rating",
    "playcount",
    "skipcount",
    "dateadded",
    "lastplayed",
    "bitrate",
    "size",
];

/// Each field Sonora offers and the Plex filter it stands for. Genres, moods and styles are
/// the album's, which is where Plex puts a scanned file's genre tag.
const FIELDS: &[Field] = &[
    Field::new("title", "track.title", Kind::Text),
    Field::new("artist", "artist.title", Kind::Text),
    Field::new("album", "album.title", Kind::Text),
    Field::new("genre", "album.genre", Kind::Tag),
    Field::new("mood", "album.mood", Kind::Tag),
    Field::new("style", "album.style", Kind::Tag),
    Field::new("year", "album.year", Kind::Number),
    Field::new("rating", "track.userRating", Kind::Rating),
    Field::new("playcount", "track.viewCount", Kind::Number),
    Field::new("skipcount", "track.skipCount", Kind::Number),
    Field::new("dateadded", "track.addedAt", Kind::Date),
    Field::new("lastplayed", "track.lastViewedAt", Kind::Date),
    Field::new("bitrate", "track.mediaBitrate", Kind::Number),
    Field::new("size", "track.mediaSize", Kind::Number),
];

const TEXT_OPERATORS: &[Operator] = &[
    Operator::Is,
    Operator::IsNot,
    Operator::Contains,
    Operator::NotContains,
    Operator::StartsWith,
    Operator::EndsWith,
];
const NUMBER_OPERATORS: &[Operator] = &[
    Operator::Is,
    Operator::IsNot,
    Operator::GreaterThan,
    Operator::LessThan,
];
const TAG_OPERATORS: &[Operator] = &[Operator::Is, Operator::IsNot];
const DATE_OPERATORS: &[Operator] = &[
    Operator::InTheLast,
    Operator::NotInTheLast,
    Operator::Before,
    Operator::After,
];

/// Sonora's sort names and the Plex sort keys they stand for. Any other sort goes to Plex as
/// written.
const SORTS: &[(&str, &str)] = &[
    ("title", "titleSort"),
    ("rating", "userRating"),
    ("playcount", "viewCount"),
    ("dateadded", "addedAt"),
    ("lastplayed", "lastViewedAt"),
    ("bitrate", "mediaBitrate"),
    ("random", "random"),
];

/// How Plex compares a field, which decides its operators.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Number,
    /// A rating Plex keeps out of ten, which Sonora's rules count in stars out of five.
    Rating,
    /// A tag such as a genre, matched whole by its name or its id.
    Tag,
    Date,
}

struct Field {
    name: &'static str,
    key: &'static str,
    kind: Kind,
}

impl Field {
    const fn new(name: &'static str, key: &'static str, kind: Kind) -> Self {
        Self { name, key, kind }
    }
}

/// A group still being read, before its closing `pop`.
#[derive(Default)]
struct Open {
    /// `Some(true)` once an `or` joined two of its rules, `Some(false)` after an `and`.
    any: Option<bool>,
    rules: Vec<Rule>,
    /// The last rule has not been joined to the next one yet. Two rules with no join between
    /// them are joined by `and`, as Plex reads them.
    unjoined: bool,
}

impl Open {
    /// Records how the group joins two of its rules. One group never mixes `and` with `or`,
    /// since Sonora's groups cannot spell that.
    fn join(&mut self, any: bool) -> Result<()> {
        anyhow::ensure!(
            self.any.is_none_or(|joined| joined == any),
            "one group of the filter joins its rules with both and and or"
        );
        self.any = Some(any);
        self.unjoined = false;
        Ok(())
    }

    /// Adds a rule, joining it to the one before by `and` when the filter named no join.
    fn add(&mut self, rule: Rule) -> Result<()> {
        if self.unjoined {
            self.join(false)?;
        }
        self.rules.push(rule);
        self.unjoined = true;
        Ok(())
    }
}

/// A smart playlist's rules read from its `content`, with the library path they filter, such as
/// `/library/sections/1/all`. `None` marks a playlist without a filter url, one filled by hand.
pub fn read(content: &str) -> Result<Option<(String, SmartRules)>> {
    let Some((_, encoded)) = content
        .strip_prefix(LIBRARY)
        .and_then(|rest| rest.split_once(DIRECTORY))
    else {
        return Ok(None);
    };
    let url = percent_decode_str(encoded)
        .decode_utf8()
        .context("the playlist's filter is not text")?;
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    Ok(Some((path.to_owned(), rules_of(query)?)))
}

/// The library filter `rules` stand for, the query of the url a smart playlist is made from.
/// It fails on a rule Plex has no filter for, which an editor that follows [`VOCABULARY`]
/// never builds.
pub fn query(rules: &SmartRules) -> Result<String> {
    let mut pairs = vec![(
        "type".to_owned(),
        rules
            .extra
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or(TRACKS)
            .to_owned(),
    )];
    let (any, group) = match &rules.group {
        RuleGroup::All(group) => (false, group),
        RuleGroup::Any(group) => (true, group),
    };
    anyhow::ensure!(!group.is_empty(), "the rules hold no condition");
    write_group(any, group, &mut pairs)?;
    if let Some(sort) = rules.sort.as_deref().filter(|sort| !sort.is_empty()) {
        pairs.push(("sort".to_owned(), sort_key(sort, rules.order.as_deref())));
    }
    if let Some(limit) = rules.limit.filter(|limit| *limit > 0) {
        pairs.push(("limit".to_owned(), limit.to_string()));
    }
    for (key, value) in &rules.extra {
        if key != "type"
            && let Some(value) = value.as_str()
        {
            pairs.push((key.clone(), value.to_owned()));
        }
    }
    Ok(pairs
        .iter()
        .map(|(key, value)| format!("{}={}", escape::component(key), escape::component(value)))
        .collect::<Vec<_>>()
        .join("&"))
}

/// The listing a tag field's names come from, such as `genre`, for a field that tests a tag.
pub fn tag_listing(field: &str) -> Option<&'static str> {
    let field = field_named(field).filter(|field| field.kind == Kind::Tag)?;
    field.key.rsplit('.').next()
}

fn operators(field: &str) -> &'static [Operator] {
    match field_named(field).map(|field| field.kind) {
        Some(Kind::Text) => TEXT_OPERATORS,
        Some(Kind::Number | Kind::Rating) => NUMBER_OPERATORS,
        Some(Kind::Tag) => TAG_OPERATORS,
        Some(Kind::Date) => DATE_OPERATORS,
        None => &[],
    }
}

fn field_named(name: &str) -> Option<&'static Field> {
    FIELDS.iter().find(|field| field.name == name)
}

/// How many groups a filter may open inside each other. The rules are read and dropped by recursion.
const DEEPEST: usize = 32;

/// Reads the filter query into rules. Every `push` opens a group that a `pop` closes, and an
/// `and` or `or` between two rules says how that group joins them.
fn rules_of(query: &str) -> Result<SmartRules> {
    let mut rules = SmartRules::default();
    let mut stack = vec![Open::default()];
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let (key, value) = (decode(key)?, decode(value)?);
        let depth = stack.len();
        let open = stack
            .last_mut()
            .context("the filter closes a group it never opened")?;
        match key.as_str() {
            "push" => {
                anyhow::ensure!(depth <= DEEPEST, "the filter nests its groups too deep");
                stack.push(Open::default());
            }
            "pop" => {
                anyhow::ensure!(depth > 1, "the filter closes a group it never opened");
                let closed = stack.pop().unwrap_or_default();
                let group = match closed.any {
                    Some(true) => Rule::Any(closed.rules),
                    _ => Rule::All(closed.rules),
                };
                if let Some(parent) = stack.last_mut() {
                    parent.add(group)?;
                }
            }
            "and" | "or" => open.join(key == "or")?,
            "sort" if depth == 1 => {
                let (sort, order) = sort_of(&value);
                rules.sort = Some(sort);
                rules.order = order;
            }
            "limit" if depth == 1 => rules.limit = value.parse().ok().filter(|limit| *limit > 0),
            // A parameter that filters nothing, such as the type, stays beside the rules.
            _ if depth == 1 && (OPTIONS.contains(&key.as_str()) || key.starts_with("X-Plex-")) => {
                rules.extra.insert(key, Value::String(value));
            }
            _ => open.add(match condition_of(&key, &value) {
                Some(condition) => Rule::Condition(condition),
                None => Rule::Unknown(Value::Object(Map::from_iter([(key, Value::String(value))]))),
            })?,
        }
    }
    anyhow::ensure!(stack.len() == 1, "the filter leaves a group open");
    let root = stack.pop().unwrap_or_default();
    rules.group = match (root.any, root.rules.as_slice()) {
        // The usual filter wraps every rule in one group, which is the playlist's own.
        (None, [Rule::All(_) | Rule::Any(_)]) => match root.rules.into_iter().next() {
            Some(Rule::Any(inner)) => RuleGroup::Any(inner),
            Some(Rule::All(inner)) => RuleGroup::All(inner),
            _ => RuleGroup::default(),
        },
        (Some(true), _) => RuleGroup::Any(root.rules),
        _ => RuleGroup::All(root.rules),
    };
    Ok(rules)
}

/// One filter as a condition, or `None` for a field or an operator Sonora has no row for.
fn condition_of(key: &str, value: &str) -> Option<Condition> {
    let field = FIELDS
        .iter()
        .filter(|field| key.starts_with(field.key))
        .max_by_key(|field| field.key.len())?;
    let suffix = &key[field.key.len()..];
    let days = days_of(value);
    let operator = match (field.kind, suffix) {
        (Kind::Text, "") => Operator::Contains,
        (Kind::Text, "!") => Operator::NotContains,
        (Kind::Text, "=") => Operator::Is,
        (Kind::Text, "!=") => Operator::IsNot,
        (Kind::Text, "<") => Operator::StartsWith,
        (Kind::Text, ">") => Operator::EndsWith,
        (Kind::Number | Kind::Rating | Kind::Tag, "") => Operator::Is,
        (Kind::Number | Kind::Rating | Kind::Tag, "!") => Operator::IsNot,
        (Kind::Number | Kind::Rating, ">>") => Operator::GreaterThan,
        (Kind::Number | Kind::Rating, "<<") => Operator::LessThan,
        (Kind::Date, ">>") if days.is_some() => Operator::InTheLast,
        (Kind::Date, "<<") if days.is_some() => Operator::NotInTheLast,
        // A date counted back in months or years has no day count to show.
        (Kind::Date, _) if value.starts_with('-') => return None,
        (Kind::Date, ">>") => Operator::After,
        (Kind::Date, "<<") => Operator::Before,
        _ => return None,
    };
    let value = match field.kind {
        Kind::Date if days.is_some() => Operand::Number(days?.into()),
        Kind::Rating => Operand::Number(Number::from_f64(value.parse::<f64>().ok()? / 2.)?),
        Kind::Number => Operand::Number(music::parse_number(value)?),
        _ => Operand::Text(value.to_owned()),
    };
    Some(Condition {
        operator,
        field: field.name.to_owned(),
        value,
    })
}

fn write_group(any: bool, rules: &[Rule], pairs: &mut Vec<(String, String)>) -> Result<()> {
    pairs.push(("push".to_owned(), "1".to_owned()));
    for (index, rule) in rules.iter().enumerate() {
        if index > 0 {
            let join = match any {
                true => "or",
                false => "and",
            };
            pairs.push((join.to_owned(), "1".to_owned()));
        }
        match rule {
            Rule::All(inner) => write_group(false, inner, pairs)?,
            Rule::Any(inner) => write_group(true, inner, pairs)?,
            Rule::Condition(condition) => pairs.push(filter_of(condition)?),
            Rule::Unknown(Value::Object(kept)) if kept.len() == 1 => {
                for (key, value) in kept {
                    let value = value
                        .as_str()
                        .context("plex cannot keep a rule it never sent")?;
                    pairs.push((key.clone(), value.to_owned()));
                }
            }
            Rule::Unknown(other) => anyhow::bail!("plex has no filter for the rule {other}"),
        }
    }
    pairs.push(("pop".to_owned(), "1".to_owned()));
    Ok(())
}

/// The filter key and value of one condition.
fn filter_of(condition: &Condition) -> Result<(String, String)> {
    let name = &condition.field;
    let field = field_named(name).with_context(|| format!("plex has no rule on {name}"))?;
    let suffix = match (field.kind, condition.operator) {
        (Kind::Text, Operator::Contains) => "",
        (Kind::Text, Operator::NotContains) => "!",
        (Kind::Text, Operator::Is) => "=",
        (Kind::Text, Operator::IsNot) => "!=",
        (Kind::Text, Operator::StartsWith) => "<",
        (Kind::Text, Operator::EndsWith) => ">",
        (Kind::Number | Kind::Rating | Kind::Tag, Operator::Is) => "",
        (Kind::Number | Kind::Rating | Kind::Tag, Operator::IsNot) => "!",
        (Kind::Number | Kind::Rating, Operator::GreaterThan) => ">>",
        (Kind::Number | Kind::Rating, Operator::LessThan) => "<<",
        (Kind::Date, Operator::InTheLast | Operator::After) => ">>",
        (Kind::Date, Operator::NotInTheLast | Operator::Before) => "<<",
        (_, operator) => anyhow::bail!("plex cannot test {name} with {}", operator.label()),
    };
    let text = match &condition.value {
        Operand::Text(text) => text.trim().to_owned(),
        Operand::Number(number) => number.to_string(),
        Operand::Boolean(_) | Operand::Range(..) => {
            anyhow::bail!(
                "plex cannot test {name} against {}",
                condition.value.describe()
            )
        }
    };
    anyhow::ensure!(!text.is_empty(), "the rule on {name} has no value");
    let value = match (field.kind, condition.operator) {
        (Kind::Date, Operator::InTheLast | Operator::NotInTheLast) => {
            let days: u32 = text
                .parse()
                .ok()
                .filter(|days| *days > 0)
                .with_context(|| format!("the rule on {name} needs a whole number of days"))?;
            format!("-{days}d")
        }
        (Kind::Rating, _) => {
            let stars: f64 = text
                .parse()
                .ok()
                .with_context(|| format!("the rule on {name} needs a number of stars"))?;
            ((stars * 2.).round() as i64).to_string()
        }
        _ => text,
    };
    Ok((format!("{}{suffix}", field.key), value))
}

/// Reads a sort such as `titleSort:desc` into Sonora's sort name and order. A sort on several
/// keys, or one with another modifier such as `nullsLast`, stays as Plex wrote it, since one
/// order cannot describe it.
fn sort_of(value: &str) -> (String, Option<String>) {
    let (key, order) = match value.split_once(':') {
        Some((key, order @ ("asc" | "desc"))) => (key, Some(order.to_owned())),
        Some(_) => return (value.to_owned(), None),
        None => (value, None),
    };
    if key.contains(',') {
        return (value.to_owned(), None);
    }
    let name = SORTS
        .iter()
        .find(|(_, plex)| *plex == key)
        .map_or(key, |(name, _)| name);
    (name.to_owned(), order)
}

fn sort_key(sort: &str, order: Option<&str>) -> String {
    if sort.contains([',', ':']) {
        return sort.to_owned();
    }
    let key = SORTS
        .iter()
        .find(|(name, _)| *name == sort)
        .map_or(sort, |(_, plex)| plex);
    match order.map(str::to_ascii_lowercase).as_deref() {
        Some("desc") => format!("{key}:desc"),
        _ => key.to_owned(),
    }
}

/// The days a relative date such as `-30d` or `-2w` counts back, `None` for any other value.
fn days_of(value: &str) -> Option<u32> {
    let count = value.strip_prefix('-')?;
    if let Some(days) = count.strip_suffix('d') {
        return days.parse().ok();
    }
    count.strip_suffix('w')?.parse::<u32>().ok()?.checked_mul(7)
}

/// One query key or value as text. Plex reads a `+` as a space, and so does this.
fn decode(text: &str) -> Result<String> {
    Ok(percent_decode_str(&text.replace('+', " "))
        .decode_utf8()
        .context("the playlist's filter is not text")?
        .into_owned())
}
