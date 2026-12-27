//! What someone wrote about a song or about themselves, as its page shows where the provider
//! keeps that.

use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, ElementId, HighlightStyle, InteractiveText, Pixels, SharedString, StyledText,
    UnderlineStyle, Window, div, px,
};
use ui::{ActiveTheme as _, SMALL_INSET};

use crate::shared::unfold::unfold;

/// How many lines of a description show until all of it is asked for, unless its page says
/// otherwise.
const LINES: usize = 6;
/// How many characters a line holds in a usual column, which tells a description that wraps past
/// its lines without any line breaks and so folds too.
const CHARS: usize = 80;
/// How thick the line under a link is.
const UNDERLINE: Pixels = px(1.);
/// What an address on the web starts with, the only kinds a description opens.
const SCHEMES: [&str; 2] = ["https://", "http://"];

/// What pressing a moment of the song named in a description does with it.
type OnMoment = Rc<dyn Fn(Duration, &mut App)>;

/// A description, folded to its first lines while it runs long, until the listener asks for all
/// of it. It stands without a heading, as the first thing said about what its page shows. Whether
/// it is unfolded is kept per song or account.
/// A web address in it opens in the browser, and a time such as `1:23` plays the song from
/// there once `moments` says how.
#[derive(IntoElement)]
pub(crate) struct Description {
    /// What the fold's own state is kept under, which names what it describes.
    key: ElementId,
    /// What screen readers call the section, which shows no heading.
    name: SharedString,
    text: SharedString,
    /// How many lines show while it is folded.
    lines: usize,
    /// How long the song runs and what a pressed moment of it does.
    moments: Option<(Duration, OnMoment)>,
}

impl Description {
    /// The description `text` of what `key` names, which screen readers reach as `name`.
    /// `None` when it is blank.
    pub(crate) fn new(
        key: impl Into<ElementId>,
        name: impl Into<SharedString>,
        text: &str,
    ) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        Some(Self {
            key: key.into(),
            name: name.into(),
            text: SharedString::from(text.to_owned()),
            lines: LINES,
            moments: None,
        })
    }

    /// Folds the description to its first `lines` lines.
    pub(crate) fn lines(mut self, lines: usize) -> Self {
        self.lines = lines;
        self
    }

    /// Makes the times the description names within a song `length` long play it from there,
    /// through `on_moment`.
    pub(crate) fn moments(
        mut self,
        length: Duration,
        on_moment: impl Fn(Duration, &mut App) + 'static,
    ) -> Self {
        self.moments = Some((length, Rc::new(on_moment)));
        self
    }
}

impl RenderOnce for Description {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let unfolded = window.use_keyed_state(self.key, cx, |_, _| false);
        let expanded = *unfolded.read(cx);
        let lines = self.lines;
        let long = self.text.lines().count() > lines || self.text.chars().count() > lines * CHARS;
        let open = expanded || !long;
        let shown = match open {
            true => self.text.clone(),
            false => {
                SharedString::from(self.text.lines().take(lines).collect::<Vec<_>>().join("\n"))
            }
        };

        div()
            .id("description")
            .role(Role::Group)
            .aria_label(self.name)
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                div()
                    .id("description-text")
                    .role(Role::Paragraph)
                    .aria_label(self.text)
                    .min_w_0()
                    .text_color(theme.muted_foreground)
                    .when(!open, |this| this.line_clamp(lines).text_ellipsis())
                    .child(rich(shown, self.moments, cx)),
            )
            .when(long, |this| {
                this.child(
                    div().flex().pt_2().child(
                        unfold("description-more", expanded)
                            // the label lines up with the text above rather than the button's edge
                            .ml(-SMALL_INSET)
                            .on_click(move |_, _, cx| {
                                unfolded.update(cx, |unfolded, cx| {
                                    *unfolded = !*unfolded;
                                    cx.notify();
                                });
                            }),
                    ),
                )
            })
    }
}

/// Something in a description the listener can press.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pressed {
    /// A web address, which opens in the browser.
    Link(String),
    /// A moment of the song, which plays from there.
    Moment(Duration),
}

/// The description's `text` with its web addresses and, given `moments`, the times it names
/// standing out and answering a press.
fn rich(text: SharedString, moments: Option<(Duration, OnMoment)>, cx: &App) -> InteractiveText {
    let theme = cx.theme();
    let parts = pressable(&text, moments.as_ref().map(|(length, _)| *length));
    let ranges: Vec<Range<usize>> = parts.iter().map(|(range, _)| range.clone()).collect();
    let highlights = parts.iter().map(|(range, pressed)| {
        let look = HighlightStyle {
            color: Some(theme.foreground),
            underline: matches!(pressed, Pressed::Link(_)).then_some(UnderlineStyle {
                thickness: UNDERLINE,
                ..UnderlineStyle::default()
            }),
            ..HighlightStyle::default()
        };
        (range.clone(), look)
    });
    let styled = StyledText::new(text).with_highlights(highlights);
    let on_moment = moments.map(|(_, on_moment)| on_moment);
    InteractiveText::new("description-rich", styled).on_click(ranges, move |index, _, cx| {
        match parts.get(index) {
            Some((_, Pressed::Link(address))) => cx.open_url(address),
            Some((_, Pressed::Moment(at))) => {
                if let Some(on_moment) = &on_moment {
                    on_moment(*at, cx);
                }
            }
            None => {}
        }
    })
}

/// Where `text` holds something to press: every web address, and with `length`, the length of
/// the song, every time written as `m:ss` or `h:mm:ss` that falls within it.
fn pressable(text: &str, length: Option<Duration>) -> Vec<(Range<usize>, Pressed)> {
    words(text)
        .filter_map(|(at, word)| {
            // the address starts at the first scheme in the word, whichever that is, so one
            // that carries another address inside it stays whole
            let found = SCHEMES
                .iter()
                .filter_map(|scheme| Some((scheme, word.find(scheme)?)))
                .min_by_key(|(_, start)| *start);
            if let Some((scheme, start)) = found {
                let address = bare(&word[start..]);
                return (address.len() > scheme.len()).then(|| {
                    let from = at + start;
                    (
                        from..from + address.len(),
                        Pressed::Link(address.to_owned()),
                    )
                });
            }
            let time = word.trim_matches(|letter: char| !letter.is_ascii_digit());
            let from = at + word.find(time)?;
            // a time stands alone, in brackets or before punctuation at the most, never as part
            // of a word
            let letters = word
                .chars()
                .filter(|letter| letter.is_alphanumeric())
                .count();
            if letters != time.chars().filter(char::is_ascii_digit).count() {
                return None;
            }
            let moment = moment(time)?;
            (moment < length?).then(|| (from..from + time.len(), Pressed::Moment(moment)))
        })
        .collect()
}

/// The words of `text` with where each starts in it.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut read = 0;
    std::iter::from_fn(move || {
        let rest = &text[read..];
        let start = rest.find(|letter: char| !letter.is_whitespace())?;
        let word = &rest[start..];
        let word = &word[..word.find(char::is_whitespace).unwrap_or(word.len())];
        let at = read + start;
        read = at + word.len();
        Some((at, word))
    })
}

/// The moment `time` names as `m:ss`, `mm:ss` or `h:mm:ss`, or `None` for anything else.
fn moment(time: &str) -> Option<Duration> {
    let parts: Vec<&str> = time.split(':').collect();
    let (first, rest) = parts.split_first()?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !matches!(rest.len(), 1 | 2)
        || !digits(first)
        || first.len() > 2
        || !rest.iter().all(|part| part.len() == 2 && digits(part))
    {
        return None;
    }
    let mut seconds = first.parse::<u64>().ok()?;
    for part in rest {
        let part = part.parse::<u64>().ok()?;
        if part >= 60 {
            return None;
        }
        seconds = seconds * 60 + part;
    }
    Some(Duration::from_secs(seconds))
}

/// An address without what closes a sentence or a bracket around it, which is not part of it.
/// A bracket the address opened itself is.
fn bare(mut address: &str) -> &str {
    // how many brackets the address closes without having opened them, counted once since a
    // description can end in thousands of them
    let unopened = |open: char, close: char| {
        let closed = address.matches(close).count();
        closed.saturating_sub(address.matches(open).count())
    };
    let (mut round, mut square) = (unopened('(', ')'), unopened('[', ']'));
    while let Some(last) = address.chars().next_back() {
        let unopened = match last {
            ')' => Some(&mut round),
            ']' => Some(&mut square),
            _ => None,
        };
        let closes = match unopened {
            Some(left) if *left > 0 => {
                *left -= 1;
                true
            }
            Some(_) => false,
            None => matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\''),
        };
        if !closes {
            break;
        }
        address = &address[..address.len() - last.len_utf8()];
    }
    address
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_moments_within_the_song_are_pressable() {
        let text = "Intro (0:00), drop at 1:23. Buy: https://example.com/a?b=1). 9:99 and 7:00";
        // a bracket the address opened itself stays part of it
        assert_eq!(
            bare("https://example.com/a_(live)."),
            "https://example.com/a_(live)"
        );
        let found = pressable(text, Some(Duration::from_secs(240)));
        let pressed: Vec<(&str, Pressed)> = found
            .into_iter()
            .map(|(range, pressed)| (&text[range], pressed))
            .collect();
        assert_eq!(
            pressed,
            [
                ("0:00", Pressed::Moment(Duration::ZERO)),
                ("1:23", Pressed::Moment(Duration::from_secs(83))),
                (
                    "https://example.com/a?b=1",
                    Pressed::Link("https://example.com/a?b=1".to_owned())
                ),
            ]
        );
    }

    #[test]
    fn an_address_that_carries_another_stays_whole() {
        let text = "http://example.com/?next=https://example.org/a";
        let found = pressable(text, None);
        assert_eq!(found, [(0..text.len(), Pressed::Link(text.to_owned()))]);
    }

    #[test]
    fn a_time_is_only_a_moment_where_the_song_plays_from_one() {
        assert!(pressable("at 1:23", None).is_empty());
        assert!(pressable("v1:23 and 12:30pm", Some(Duration::from_secs(3600))).is_empty());
    }
}
