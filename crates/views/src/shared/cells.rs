use std::cell::RefCell;
use std::panic::Location;
use std::rc::Rc;
use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, HighlightStyle, Hsla, MouseButton,
    MouseDownEvent, Pixels, SharedString, Stateful, Task, Window, div, px, relative, rems, svg,
};
use i18n::t;
use music::{ArtistRef, Contributor, SavedArtist};
use router::{Destination, Link as _, navigate};
use state::{Playback, Sonora};
use ui::{
    ActiveTheme as _, Artwork, Avatar, Badge, Cell, ClippedText, InlineLink, InlineLinks, Pin,
    PinKind, Pinnable, ROW_GROUP, STACKED_LEADING, Tails as _, Text, Theme, clock, tabular,
};

use crate::chrome::Chrome;
use crate::shared::hero::release_date_label;
use crate::shared::menus::{CardMenu, Item};
use crate::shared::shelved::routed;

const PLAY: &str = "icons/play.svg";
const PLAYING: &str = "icons/music-2.svg";
const PAUSE: &str = "icons/pause.svg";
const UNAVAILABLE: &str = "icons/play-off.svg";
const HOVER_PRELOAD_DELAY: Duration = Duration::from_millis(200);
const PERSON: &str = "icons/user.svg";

pub(crate) type Tap = Box<dyn Fn(&mut App)>;

pub(crate) const NUMBER: Pixels = px(44.);
pub(crate) const TRAILING: Pixels = px(72.);
pub(crate) const DATE: Pixels = px(112.);
pub(crate) const YEAR: Pixels = px(64.);
pub(crate) const HIT: Pixels = px(18.);
pub(crate) const FACE: Pixels = px(20.);

pub(crate) fn glyph(theme: &Theme) -> Pixels {
    px((theme.metrics.row / px(1.) * 0.23).round())
}

#[derive(IntoElement)]
struct Glyph {
    icon: &'static str,
    color: Hsla,
}

impl RenderOnce for Glyph {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        svg()
            .path(icons::path(self.icon))
            .size(glyph(cx.theme()))
            .text_color(self.color)
    }
}

#[derive(IntoElement)]
struct Thumb {
    row: usize,
    url: Option<String>,
    /// The glyph shown without a picture, or the artwork's own placeholder.
    fallback: Option<&'static str>,
}

impl RenderOnce for Thumb {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();

        Artwork::new(self.url)
            .id(("artwork", self.row))
            .size(theme.metrics.table_thumb)
            .when_some(self.fallback, Artwork::fallback)
    }
}

#[derive(IntoElement)]
struct Face {
    url: Option<String>,
}

impl RenderOnce for Face {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();

        Avatar::new(self.url).size(theme.metrics.table_thumb)
    }
}

/// The transport cell at the head of a row. `number` is the label the row rests at; `None`
/// counts the rows, which is what a list with no numbering of its own wants. `playing` is the
/// row's `Playback::control`, `None` for a row that is not the current one.
pub(crate) fn index<F>(
    cell: &Cell<F>,
    playing: Option<bool>,
    playable: bool,
    number: Option<SharedString>,
    preload: Option<Tap>,
    press: Option<Tap>,
    cx: &App,
) -> AnyElement {
    let theme = *cx.theme();
    let faded = theme.muted_foreground.opacity(0.5);

    let dimmed = |icon, color| {
        svg()
            .path(icons::path(icon))
            .id(("index-glyph", cell.row))
            .size(glyph(&theme))
            .flex_none()
            .text_color(color)
            .group_hover(ROW_GROUP, |style| style.invisible())
            .into_any_element()
    };
    let resting = match playing {
        Some(true) => dimmed(PLAYING, theme.foreground),
        Some(false) => dimmed(PAUSE, theme.muted_foreground),
        None => div()
            .id(("index-number", cell.row))
            .text_color(match playable {
                true => theme.muted_foreground,
                false => faded,
            })
            .group_hover(ROW_GROUP, |style| style.invisible())
            .child(number.unwrap_or_else(|| SharedString::from((cell.place + 1).to_string())))
            .into_any_element(),
    };

    let icon = match (playing == Some(true), playable) {
        (true, _) => PAUSE,
        (false, true) => PLAY,
        (false, false) => UNAVAILABLE,
    };
    let color = match playable {
        true => theme.foreground,
        false => theme.muted_foreground,
    };
    let action = match playing {
        Some(true) => t!("play-pause"),
        Some(false) => t!("play-resume"),
        None => t!("common-play"),
    };

    transport(
        cell,
        resting,
        Transport {
            icon,
            color,
            preload,
            press,
            label: action,
        },
    )
}

/// The press of a row's transport cell. It pauses or resumes the current row and calls `start`
/// for any other.
pub(crate) fn toggle<F>(playback: &Entity<Playback>, playing: Option<bool>, start: F) -> Option<Tap>
where
    F: Fn(&mut Playback, &mut Context<Playback>) + 'static,
{
    let playback = playback.clone();

    Some(Box::new(move |cx: &mut App| {
        playback.update(cx, |playback, cx| match playing {
            Some(_) => playback.toggle_play(cx),
            None => start(playback, cx),
        });
    }))
}

pub(crate) struct Transport {
    pub(crate) icon: &'static str,
    pub(crate) color: Hsla,
    pub(crate) preload: Option<Tap>,
    pub(crate) press: Option<Tap>,
    pub(crate) label: SharedString,
}

pub(crate) fn transport<F>(cell: &Cell<F>, resting: AnyElement, hover: Transport) -> AnyElement {
    let Transport {
        icon,
        color,
        preload,
        press,
        label,
    } = hover;
    let enabled = press.is_some();
    let preload = preload.map(Rc::<dyn Fn(&mut App)>::from);
    let hover_task = Rc::new(RefCell::new(None::<Task<()>>));

    cell.frame()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .id(("transport-hit", cell.row))
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size(HIT)
                .when_some(preload.clone(), |this, preload| {
                    let hover_task = hover_task.clone();
                    this.on_hover(move |hovered: &bool, _, cx| {
                        let mut task = hover_task.borrow_mut();
                        *task = if *hovered {
                            let preload = preload.clone();
                            Some(cx.spawn(async move |cx| {
                                cx.background_executor().timer(HOVER_PRELOAD_DELAY).await;
                                cx.update(|cx| preload(cx));
                            }))
                        } else {
                            None
                        };
                    })
                })
                .child(resting)
                .child(
                    div()
                        .id(("transport", cell.row))
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .invisible()
                        .group_hover(ROW_GROUP, |style| style.visible())
                        .child(Glyph { icon, color })
                        .when_else(
                            enabled,
                            |this| this.role(Role::Button).aria_label(label).cursor_pointer(),
                            |this| this.cursor_not_allowed(),
                        )
                        .when_some(press, |this, press| {
                            let hover_task = hover_task.clone();
                            this.on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                cx.stop_propagation();
                                hover_task.borrow_mut().take();
                                if let Some(preload) = preload.as_ref() {
                                    preload(cx);
                                }
                            })
                            .on_click(move |_, _, cx| press(cx))
                        }),
                ),
        )
        .into_any_element()
}

/// A cell whose text opens `to` when clicked. With a `menu` item the text hauls that item when
/// dragged and opens the item's menu when right-clicked, in place of the row's. The rest of the
/// cell stays the row's.
pub(crate) fn link<F>(
    cell: &Cell<F>,
    id: &'static str,
    value: impl Into<SharedString>,
    color: Hsla,
    to: Destination,
    menu: Option<Item>,
) -> AnyElement {
    let value = value.into();
    let text = div()
        .id((id, cell.row))
        .min_w_0()
        .truncate()
        .role(Role::Link)
        .aria_label(value.clone())
        .hover(|style| style.underline())
        .link(to)
        .when_some(menu.as_ref().and_then(Item::pin), Pinnable::pin)
        .when_some(menu, |this, item| {
            this.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                cx.stop_propagation();
                window.prevent_default();
                let playback = Sonora::global(cx).playback.clone();
                CardMenu::opener(item.clone(), playback)(event, window, cx);
            })
        })
        .child(ClippedText::new("text", value).quiet(cell.tipped));

    line(cell, Some(color))
        .flex()
        .items_center()
        .child(text)
        .into_any_element()
}

pub(crate) fn artist_links(
    id: impl Into<SharedString>,
    artists: &[ArtistRef],
    fallback: impl Into<SharedString>,
    color: Hsla,
) -> InlineLinks {
    InlineLinks::new(
        id,
        artists.iter().map(|artist| {
            InlineLink::new(
                artist.name.clone(),
                artist.id.clone().map(|id| id.text().into()),
            )
        }),
        fallback,
        color,
    )
    .on_click(|id, cx| navigate(Destination::Artist(id), cx))
    .on_secondary(artist_menu_at)
    .pin_with(|link, cx| {
        let id = routed(link.value.as_deref()?);
        let library = Sonora::global(cx).library.read(cx);
        let cover = library.artist(&id).and_then(|artist| artist.cover.clone());
        Some(Pin::new(PinKind::Artist, id.to_string(), link.label.as_ref()).cover(cover))
    })
}

/// Opens an artist's menu where the pointer is, for a right click on the artist's name.
fn artist_menu_at(link: &InlineLink, event: &MouseDownEvent, window: &mut Window, cx: &mut App) {
    let Some(id) = link.value.as_deref().map(routed) else {
        return;
    };
    let sonora = Sonora::global(cx);
    let artist = sonora
        .library
        .read(cx)
        .artist(&id)
        .cloned()
        .unwrap_or_else(|| SavedArtist {
            id,
            name: link.label.to_string(),
            ..SavedArtist::default()
        });
    let playback = sonora.playback.clone();
    CardMenu::opener(Item::Artist(artist), playback)(event, window, cx);
}

pub(crate) fn artists<F>(
    cell: &Cell<F>,
    artists: &[ArtistRef],
    fallback: impl Into<SharedString>,
    color: Hsla,
) -> AnyElement {
    cell.frame()
        .child(
            artist_links(SharedString::new_static("artist"), artists, fallback, color)
                .truncate()
                .quiet(cell.tipped),
        )
        .into_any_element()
}

fn line<F>(cell: &Cell<F>, color: Option<Hsla>) -> Div {
    cell.frame()
        .when_some(color, |this, color| this.text_color(color))
}

/// A line of plain text in `muted`, which screen readers reach by its value. The node is keyed
/// to the call site, so each column that calls this from a line of its own gets its own node.
#[track_caller]
pub(crate) fn dim<F>(cell: &Cell<F>, value: impl Into<SharedString>, muted: Hsla) -> AnyElement {
    said(
        cell,
        line(cell, Some(muted)),
        Location::caller(),
        value.into(),
    )
}

/// A track length in tabular digits, so the column reads as a monospace strip.
#[track_caller]
pub(crate) fn length<F>(cell: &Cell<F>, value: Duration, muted: Hsla) -> AnyElement {
    said(
        cell,
        line(cell, Some(muted)).font_features(tabular()),
        Location::caller(),
        clock(value),
    )
}

/// The name of a library row in `color`, followed by the local file badge when `local`. The text
/// node is keyed to the call site like `dim`.
#[track_caller]
pub(crate) fn name<F>(
    cell: &Cell<F>,
    value: impl Into<SharedString>,
    color: Hsla,
    local: bool,
) -> AnyElement {
    let caller = Location::caller();
    if !local {
        return said(cell, line(cell, Some(color)), caller, value.into());
    }
    line(cell, Some(color))
        .flex()
        .items_center()
        .gap_1p5()
        .child(said(cell, div().min_w_0().truncate(), caller, value.into()))
        .child(local_badge(cell.row))
        .into_any_element()
}

/// The badge a local file carries beside its name on a library page that mixes both shelves,
/// announced as a local file.
pub(crate) fn local_badge(row: usize) -> AnyElement {
    div()
        .id(("local-badge", row))
        .role(Role::Image)
        .aria_label(t!("song-local"))
        .flex_none()
        .child(Badge::icon(crate::shared::blend::LOCAL_MARK))
        .into_any_element()
}

/// Puts `value` in `frame` and exposes it to screen readers as a label. Empty text stays out of
/// the tree.
fn said<F>(
    cell: &Cell<F>,
    frame: Div,
    id: impl Into<ElementId>,
    value: SharedString,
) -> AnyElement {
    let frame = frame.child(ClippedText::new("text", value.clone()).quiet(cell.tipped));
    match value.is_empty() {
        true => frame.into_any_element(),
        false => frame
            .id(id)
            .role(Role::Label)
            .aria_value(value)
            .into_any_element(),
    }
}

pub(crate) fn stamp(seconds: Option<i64>) -> SharedString {
    seconds
        .and_then(|seconds| jiff::Timestamp::new(seconds, 0).ok())
        .and_then(|stamp| music::ReleaseDate::parse(&stamp.strftime("%Y-%m-%d").to_string()))
        .map(release_date_label)
        .unwrap_or_default()
}

pub(crate) fn relative_stamp(seconds: Option<i64>) -> SharedString {
    let Some(stamp) = seconds.and_then(|seconds| jiff::Timestamp::new(seconds, 0).ok()) else {
        return SharedString::default();
    };
    let zone = jiff::tz::TimeZone::system();
    let now = jiff::Timestamp::now();
    let played = stamp.to_zoned_datetime(zone.clone());
    let today = now.to_zoned_datetime(zone).date();
    let minutes = (now.as_second() - stamp.as_second()) / 60;
    let time = played.strftime("%H:%M").to_string();

    match (minutes, played.date()) {
        (..=0, _) => t!("date-just-now"),
        (1, _) => t!("date-minute-ago"),
        (..=59, _) => t!("date-minutes-ago", count = minutes),
        (_, day) if day == today => t!("date-today", time = &time),
        (_, day) if today.yesterday().is_ok_and(|past| past == day) => {
            t!("date-yesterday", time = &time)
        }
        _ => {
            let stamp = played.strftime("%Y-%m-%d").to_string();
            let date =
                music::ReleaseDate::parse(&stamp).map_or_else(|| stamp.into(), release_date_label);
            t!("date-time", date = &date, time = &time)
        }
    }
}

pub(crate) fn count(value: u64) -> SharedString {
    let group = t!("number-group");
    let digits = value.to_string();
    let first = match digits.len() % 3 {
        0 => 3,
        remainder => remainder,
    };
    let mut grouped = digits[..first].to_owned();
    for chunk in digits.as_bytes()[first..].chunks(3) {
        grouped.push_str(&group);
        grouped.push_str(std::str::from_utf8(chunk).unwrap_or_default());
    }
    SharedString::from(grouped)
}

/// A count in the short form a badge has room for: 109k for 109,637, 1.2M for 1,234,567, and the
/// plain grouped number below ten thousand.
pub(crate) fn compact(value: u64) -> SharedString {
    let short = |value: f64, unit: u64| {
        let scaled = value / unit as f64;
        // One decimal helps while the number is small, and is noise once it has three digits.
        match scaled < 100. {
            true => format!("{:.1}", (scaled * 10.).floor() / 10.)
                .trim_end_matches(".0")
                .to_owned(),
            false => format!("{}", scaled.floor() as u64),
        }
    };
    match value {
        ..10_000 => count(value),
        10_000..1_000_000 => t!("number-thousand", value = short(value as f64, 1_000)),
        _ => t!("number-million", value = short(value as f64, 1_000_000)),
    }
}

/// A track's title with its badges, and `under` on a second, smaller line when the table folded
/// a column under the title. `subtitle` is the byte offset where a subtitle starts in `value`
/// and the style it is drawn in.
#[allow(clippy::too_many_arguments)]
pub(crate) fn title<F>(
    cell: &Cell<F>,
    value: impl Into<SharedString>,
    subtitle: Option<(usize, HighlightStyle)>,
    color: Option<Hsla>,
    explicit: Option<SharedString>,
    under: Option<AnyElement>,
    status: Option<AnyElement>,
    is_liked: Option<AnyElement>,
) -> AnyElement {
    let value = value.into();
    let shown = ClippedText::new("text", value.clone()).quiet(cell.tipped);
    let text = div()
        .id(("track-title", cell.row))
        .role(Role::Paragraph)
        .aria_label(value.clone())
        .min_w_0()
        .truncate()
        .tails()
        .child(
            match subtitle.filter(|(at, _)| value.is_char_boundary(*at)) {
                Some((at, faint)) => shown.highlights([(at..value.len(), faint)]),
                None => shown,
            },
        );

    let top = match under.is_some() {
        // the line is exactly as tall as its text, so a badge or the heart button beside the title
        // overhangs it instead of pushing the artists down
        true => div()
            .w_full()
            .min_w_0()
            .h(rems(STACKED_LEADING))
            .line_height(relative(STACKED_LEADING)),
        false => line(cell, color),
    };
    let top = top
        .flex()
        .items_center()
        .gap_1p5()
        .child(text)
        .when_some(explicit, |this, label| {
            this.child(
                div()
                    .id(("explicit-badge", cell.row))
                    .role(Role::Image)
                    .aria_label(label)
                    .flex_none()
                    .child(Badge::explicit()),
            )
        })
        .when_some(status, |this, status| this.child(status))
        .when_some(is_liked, |this, is_liked| this.child(is_liked));

    let Some(under) = under else {
        return top.into_any_element();
    };
    cell.middle()
        .flex_col()
        .items_start()
        .justify_center()
        .gap_1p5()
        .when_some(color, |this, color| this.text_color(color))
        .child(top)
        .child(under)
        .into_any_element()
}

/// The artists of a track as a second, smaller line under its title. `quiet` keeps a cut line's
/// tooltip off, as `Cell::tipped` does.
pub(crate) fn artists_under(
    quiet: bool,
    artists: &[ArtistRef],
    fallback: impl Into<SharedString>,
    color: Hsla,
    theme: &Theme,
) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        // not clipped, since the tight line would cut off the underline of a hovered link, and the
        // links fit their own width
        .flex()
        .text_size(theme.text(Text::Small))
        .line_height(relative(STACKED_LEADING))
        .child(
            artist_links(SharedString::new_static("artist"), artists, fallback, color)
                .truncate()
                .quiet(quiet),
        )
        .into_any_element()
}

pub(crate) fn artwork<F>(cell: &Cell<F>, url: Option<String>) -> AnyElement {
    cell.middle()
        .child(Thumb {
            row: cell.row,
            url,
            fallback: None,
        })
        .into_any_element()
}

/// The artwork cell of a row whose kind its placeholder should name, as a folder's does.
pub(crate) fn artwork_or<F>(
    cell: &Cell<F>,
    url: Option<String>,
    fallback: &'static str,
) -> AnyElement {
    cell.middle()
        .child(Thumb {
            row: cell.row,
            url,
            fallback: Some(fallback),
        })
        .into_any_element()
}

pub(crate) fn avatar<F>(cell: &Cell<F>, url: Option<String>) -> AnyElement {
    cell.middle().child(Face { url }).into_any_element()
}

fn portrait(added: &Contributor, row: usize) -> Stateful<Div> {
    div()
        .id(("added-face", row))
        .role(Role::Link)
        .aria_label(SharedString::from(added.name.clone()))
        .flex_none()
        .cursor_pointer()
        .link(Destination::User(added.id.clone().into()))
        .child(
            Artwork::new(added.avatar.clone())
                .circle()
                .size(FACE)
                .fallback(PERSON),
        )
}

pub(crate) fn added_by<F>(cell: &Cell<F>, added: &Contributor, color: Hsla) -> AnyElement {
    line(cell, Some(color))
        .flex()
        .items_center()
        .gap_2()
        .child(portrait(added, cell.row))
        .child(
            div()
                .id(("added-name", cell.row))
                .role(Role::Link)
                .aria_label(SharedString::from(added.name.clone()))
                .min_w_0()
                .truncate()
                .hover(|style| style.underline())
                .link(Destination::User(added.id.clone().into()))
                .child(ClippedText::new("text", added.name.clone()).quiet(cell.tipped)),
        )
        .into_any_element()
}

pub(crate) fn credited<F>(
    cell: &Cell<F>,
    added: Option<&Contributor>,
    value: impl Into<SharedString>,
    color: Hsla,
) -> AnyElement {
    let Some(added) = added else {
        return dim(cell, value, color);
    };

    line(cell, Some(color))
        .flex()
        .items_center()
        .gap_2()
        .child(portrait(added, cell.row))
        .child(said(
            cell,
            div().min_w_0().truncate(),
            ("credited", cell.row),
            value.into(),
        ))
        .into_any_element()
}

pub(crate) fn blank<F>(cell: &Cell<F>) -> AnyElement {
    cell.frame().into_any_element()
}

/// The room a page leaves for its content once `inset` is taken off its width. On a wide window
/// this is measured against the centred page, not the whole content area.
pub(crate) fn content_width(window: &Window, inset: Pixels, cx: &App) -> Pixels {
    (Chrome::page(window, cx) - inset).max(ui::MIN_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::count;

    #[test]
    fn groups_count() {
        assert_eq!(count(999), "999");
        assert_eq!(count(1_234), "1,234");
        assert_eq!(count(12_345_678), "12,345,678");
    }
}
