use std::cell::RefCell;
use std::panic::Location;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, HighlightStyle, Hsla, MouseButton, Pixels,
    SharedString, Stateful, StyleRefinement, Task, Window, div, px, relative, rems, svg,
};
use i18n::t;
use music::{ArtistRef, Contributor};
use router::{Destination, Link};
use state::{Origin, Playback, Sonora};
use ui::{
    ActiveTheme as _, Artwork, Avatar, Badge, Cell, ClippedText, InlineLinks, Pinnable, ROW_GROUP,
    STACKED_LEADING, Text, Theme, clock,
};

use crate::shared::account::{PERSON, contributor_page};
use crate::shared::ahead::LinkAhead as _;
use crate::shared::artist_links::ArtistLinks as _;
use crate::shared::menus::{CardMenu, Item};

const PLAY: &str = "icons/play.svg";
const PLAYING: &str = "icons/music-2.svg";
const PAUSE: &str = "icons/pause.svg";
const UNAVAILABLE: &str = "icons/play-off.svg";
const HOVER_PRELOAD_DELAY: Duration = Duration::from_millis(200);

pub(crate) type Tap = Box<dyn Fn(&mut App)>;

/// The column of row numbers, before the table fits it to its digits.
pub(crate) const NUMBER: Pixels = px(36.);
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
            .flex_none()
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

/// The transport cell at the head of a row. It rests at the row's number, or at the playing or
/// paused glyph on the current row, and shows the play or pause button while the row is hovered.
#[derive(IntoElement)]
pub(crate) struct IndexCell {
    base: Div,
    row: usize,
    place: usize,
    playing: Option<bool>,
    playable: bool,
    number: Option<SharedString>,
    preload: Option<Tap>,
    toggle: Option<(Entity<Playback>, Start)>,
}

/// What starts a row playing, run inside an update of the playback.
type Start = Box<dyn Fn(&mut Playback, &mut Context<Playback>)>;

impl IndexCell {
    pub(crate) fn new<F>(cell: &Cell<F>) -> Self {
        Self {
            // not clipped, since the column is only as wide as its digits and the button is wider
            base: cell.middle().whitespace_nowrap(),
            row: cell.row,
            place: cell.place,
            playing: None,
            playable: true,
            number: None,
            preload: None,
            toggle: None,
        }
    }

    /// The row's `Playback::control`, `None` for a row that is not the current one.
    pub(crate) fn playing(mut self, playing: Option<bool>) -> Self {
        self.playing = playing;
        self
    }

    /// Whether the row can start playing now. One that cannot draws faded and takes no press.
    pub(crate) fn playable(mut self, playable: bool) -> Self {
        self.playable = playable;
        self
    }

    /// The label the row rests at. Without one the cell counts the rows, which is what a list
    /// with no numbering of its own wants.
    pub(crate) fn number(mut self, number: SharedString) -> Self {
        self.number = Some(number);
        self
    }

    /// Readies the row's track once the pointer has rested on the button a moment, and again as
    /// the button is pressed.
    pub(crate) fn preload(mut self, preload: Tap) -> Self {
        self.preload = Some(preload);
        self
    }

    /// Makes the button pause or resume the current row and call `start` for any other.
    pub(crate) fn toggles(
        mut self,
        playback: &Entity<Playback>,
        start: impl Fn(&mut Playback, &mut Context<Playback>) + 'static,
    ) -> Self {
        self.toggle = Some((playback.clone(), Box::new(start)));
        self
    }

    /// Makes the row the head of `origin`, marked while playback runs from there and starting
    /// it when pressed.
    pub(crate) fn origin(self, origin: Origin, playback: &Entity<Playback>, cx: &App) -> Self {
        let playing = playback.read(cx).playing_from(&origin, cx);
        self.playing(playing)
            .toggles(playback, move |playback, cx| {
                playback.play_origin(origin.clone(), cx)
            })
    }
}

impl RenderOnce for IndexCell {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let Self {
            base,
            row,
            place,
            playing,
            playable,
            number,
            preload,
            toggle,
        } = self;
        let faded = theme.muted_foreground.opacity(0.5);

        let dimmed = |icon, color| {
            svg()
                .path(icons::path(icon))
                .id(("index-glyph", row))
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
                .id(("index-number", row))
                .text_size(theme.text(Text::Small))
                .text_color(match playable {
                    true => theme.muted_foreground,
                    false => faded,
                })
                .group_hover(ROW_GROUP, |style| style.invisible())
                .child(number.unwrap_or_else(|| SharedString::from((place + 1).to_string())))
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
        let label = match playing {
            Some(true) => t!("play-pause"),
            Some(false) => t!("play-resume"),
            None => t!("common-play"),
        };
        let press = toggle.map(|(playback, start)| {
            move |cx: &mut App| {
                playback.update(cx, |playback, cx| match playing {
                    Some(_) => playback.toggle_play(cx),
                    None => start(playback, cx),
                })
            }
        });
        let enabled = press.is_some();
        let preload = preload.map(Rc::<dyn Fn(&mut App)>::from);
        let hover_task = Rc::new(RefCell::new(None::<Task<()>>));

        // The number, the glyph and the button all start at the left of the column, under the edge
        // the page's covers and titles stand on.
        base.child(
            div()
                .id(("transport-hit", row))
                .relative()
                .flex()
                .items_center()
                // keeps its size in a column narrower than it, as a single digit leaves
                .flex_none()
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
                        .id(("transport", row))
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .flex()
                        .items_center()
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
    }
}

/// A cell whose text opens `to` when clicked, or is plain text without a page to open. With a
/// `menu` item the text hauls that item when dragged and opens the item's menu when
/// right-clicked, in place of the row's. The rest of the cell stays the row's.
#[derive(IntoElement)]
pub(crate) struct LinkCell {
    base: Div,
    row: usize,
    tipped: bool,
    id: &'static str,
    value: SharedString,
    to: Option<Destination>,
    menu: Option<Item>,
    credit: Option<Arc<Contributor>>,
}

impl LinkCell {
    pub(crate) fn new<F>(
        cell: &Cell<F>,
        id: &'static str,
        value: impl Into<SharedString>,
        to: impl Into<Option<Destination>>,
    ) -> Self {
        Self {
            base: cell.frame(),
            row: cell.row,
            tipped: cell.tipped,
            id,
            value: value.into(),
            to: to.into(),
            menu: None,
            credit: None,
        }
    }

    pub(crate) fn menu(mut self, item: Item) -> Self {
        self.menu = Some(item);
        self
    }

    /// Puts the face of whoever added the row before the text, linked to their page where they
    /// have one.
    pub(crate) fn credit(mut self, added: Arc<Contributor>) -> Self {
        self.credit = Some(added);
        self
    }
}

impl Styled for LinkCell {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for LinkCell {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let value = self.value;
        let menu = self.menu;
        let text = div()
            .id((self.id, self.row))
            .min_w_0()
            .map(|this| match self.to {
                Some(to) => this
                    .role(Role::Link)
                    .aria_label(value.clone())
                    .hover(|style| style.underline())
                    .link_ahead(to),
                // a cell without text stays out of the tree
                None => this.when(!value.is_empty(), |this| {
                    this.role(Role::Label).aria_value(value.clone())
                }),
            })
            .when_some(menu.as_ref().and_then(Item::pin), Pinnable::pin)
            .when_some(menu, |this, item| {
                this.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    let playback = Sonora::global(cx).playback.clone();
                    CardMenu::opener(item.clone(), playback)(event, window, cx);
                })
            })
            .child(ClippedText::new("text", value).quiet(self.tipped));

        self.base
            .flex()
            .items_center()
            .when_some(self.credit, |this, added| {
                this.gap_2().child(portrait(&added, self.row, cx))
            })
            .child(text)
    }
}

/// The artists of a row as links, each opening its artist's page.
#[derive(IntoElement)]
pub(crate) struct ArtistsCell {
    base: Div,
    tipped: bool,
    links: InlineLinks,
}

impl ArtistsCell {
    pub(crate) fn new<F>(
        cell: &Cell<F>,
        artists: &[ArtistRef],
        fallback: impl Into<SharedString>,
        color: Hsla,
    ) -> Self {
        Self {
            base: cell.frame(),
            tipped: cell.tipped,
            links: InlineLinks::artists(
                SharedString::new_static("artist"),
                artists,
                fallback,
                color,
            ),
        }
    }
}

impl RenderOnce for ArtistsCell {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.base.child(self.links.truncate().quiet(self.tipped))
    }
}

/// A line of plain text, which screen readers reach by its value. Empty text stays out of the
/// tree. The node is keyed to the call site, so each column that makes one from a line of its
/// own gets its own node.
#[derive(IntoElement)]
pub(crate) struct TextCell {
    base: Div,
    row: usize,
    tipped: bool,
    id: ElementId,
    value: SharedString,
    tabular: bool,
    local: bool,
    credit: Option<Arc<Contributor>>,
}

impl TextCell {
    #[track_caller]
    pub(crate) fn new<F>(cell: &Cell<F>, value: impl Into<SharedString>) -> Self {
        Self {
            base: cell.frame(),
            row: cell.row,
            tipped: cell.tipped,
            id: Location::caller().into(),
            value: value.into(),
            tabular: false,
            local: false,
            credit: None,
        }
    }

    /// A track length in tabular digits, so the column reads as a monospace strip.
    #[track_caller]
    pub(crate) fn length<F>(cell: &Cell<F>, value: Duration) -> Self {
        let mut length = Self::new(cell, clock(value));
        length.tabular = true;
        length
    }

    /// Follows the text with the badge of a local file, on a library page that mixes both
    /// shelves.
    pub(crate) fn local(mut self, local: bool) -> Self {
        self.local = local;
        self
    }

    /// Puts the face of whoever added the row before the text, linked to their page where they
    /// have one.
    pub(crate) fn credit(mut self, added: Arc<Contributor>) -> Self {
        self.credit = Some(added);
        self
    }
}

impl Styled for TextCell {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for TextCell {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            base,
            row,
            tipped,
            id,
            value,
            tabular,
            local,
            credit,
        } = self;
        let base = base.when(tabular, |this| this.font_features(ui::tabular()));
        match (credit, local) {
            (Some(added), _) => base
                .flex()
                .items_center()
                .gap_2()
                .child(portrait(&added, row, cx))
                .child(said(div().min_w_0(), ("credited", row), value, tipped))
                .into_any_element(),
            (None, true) => base
                .flex()
                .items_center()
                .gap_1p5()
                .child(said(div().min_w_0(), id, value, tipped))
                .child(LocalBadge::new(row))
                .into_any_element(),
            (None, false) => said(base, id, value, tipped),
        }
    }
}

/// The badge a local file carries beside its name on a page that mixes both shelves, announced
/// as a local file.
#[derive(IntoElement)]
pub(crate) struct LocalBadge {
    row: usize,
}

impl LocalBadge {
    pub(crate) fn new(row: usize) -> Self {
        Self { row }
    }
}

impl RenderOnce for LocalBadge {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .id(("local-badge", self.row))
            .role(Role::Image)
            .aria_label(t!("song-local"))
            .flex_none()
            .child(Badge::icon(crate::shared::blend::LOCAL_MARK))
    }
}

/// A track's title with its badges, and a second, smaller line under it when the table folded a
/// column under the title.
#[derive(IntoElement)]
pub(crate) struct TitleCell {
    cell: Cell<()>,
    value: SharedString,
    subtitle: Option<(usize, HighlightStyle)>,
    color: Option<Hsla>,
    explicit: Option<SharedString>,
    under: Option<AnyElement>,
    status: Option<AnyElement>,
    liked: Option<AnyElement>,
}

impl TitleCell {
    pub(crate) fn new<F>(cell: &Cell<F>, value: impl Into<SharedString>) -> Self {
        Self {
            cell: cell.bare(),
            value: value.into(),
            subtitle: None,
            color: None,
            explicit: None,
            under: None,
            status: None,
            liked: None,
        }
    }

    /// Draws the title from byte `at` on in `style`, as a subtitle.
    pub(crate) fn subtitle(mut self, at: usize, style: HighlightStyle) -> Self {
        self.subtitle = Some((at, style));
        self
    }

    pub(crate) fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// Marks the track explicit, with `label` for screen readers.
    pub(crate) fn explicit(mut self, label: SharedString) -> Self {
        self.explicit = Some(label);
        self
    }

    /// The second line under the title.
    pub(crate) fn under(mut self, under: impl IntoElement) -> Self {
        self.under = Some(under.into_any_element());
        self
    }

    /// The mark after the title that says where the track is kept.
    pub(crate) fn status(mut self, status: impl IntoElement) -> Self {
        self.status = Some(status.into_any_element());
        self
    }

    /// The like button after the title.
    pub(crate) fn liked(mut self, liked: impl IntoElement) -> Self {
        self.liked = Some(liked.into_any_element());
        self
    }
}

impl RenderOnce for TitleCell {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let row = self.cell.row;
        let size = cx.theme().text(Text::Body);
        let value = self.value;
        let shown = ClippedText::new("text", value.clone()).quiet(self.cell.tipped);
        let text = div()
            .id(("track-title", row))
            .role(Role::Paragraph)
            .aria_label(value.clone())
            .min_w_0()
            .child(
                match self.subtitle.filter(|(at, _)| value.is_char_boundary(*at)) {
                    Some((at, faint)) => shown.highlights([(at..value.len(), faint)]),
                    None => shown,
                },
            );

        let color = self.color;
        let top = match self.under.is_some() {
            // the line is exactly as tall as its text, so a badge or the heart button beside the
            // title overhangs it instead of pushing the artists down
            true => div()
                .w_full()
                .min_w_0()
                .h(rems(STACKED_LEADING))
                .text_size(size)
                .line_height(relative(STACKED_LEADING)),
            false => self
                .cell
                .frame()
                .text_size(size)
                .when_some(color, |this, color| this.text_color(color)),
        };
        let top = top
            .flex()
            .items_center()
            .gap_1p5()
            .child(text)
            .when_some(self.explicit, |this, label| {
                this.child(
                    div()
                        .id(("explicit-badge", row))
                        .role(Role::Image)
                        .aria_label(label)
                        .flex_none()
                        .child(Badge::explicit()),
                )
            })
            .children(self.status)
            .children(self.liked);

        let Some(under) = self.under else {
            return top.into_any_element();
        };
        self.cell
            .middle()
            .flex_col()
            .items_start()
            .justify_center()
            .gap_1p5()
            .when_some(color, |this, color| this.text_color(color))
            .child(top)
            .child(under)
            .into_any_element()
    }
}

/// The artists of a track as a second, smaller line under its title.
#[derive(IntoElement)]
pub(crate) struct ArtistsUnder {
    links: InlineLinks,
}

impl ArtistsUnder {
    /// `quiet` keeps a cut line's tooltip off, as `Cell::tipped` does.
    pub(crate) fn new(
        artists: &[ArtistRef],
        fallback: impl Into<SharedString>,
        color: Hsla,
        quiet: bool,
    ) -> Self {
        let links =
            InlineLinks::artists(SharedString::new_static("artist"), artists, fallback, color);
        Self {
            links: links.truncate().quiet(quiet),
        }
    }
}

impl RenderOnce for ArtistsUnder {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .w_full()
            .min_w_0()
            // not clipped, since the tight line would cut off the underline of a hovered link,
            // and the links fit their own width
            .flex()
            .text_size(cx.theme().text(Text::Small))
            .line_height(relative(STACKED_LEADING))
            .child(self.links)
    }
}

/// The picture of a row, its artwork or, for a person, their face.
#[derive(IntoElement)]
pub(crate) struct ArtworkCell {
    base: Div,
    row: usize,
    url: Option<String>,
    /// The glyph shown without a picture, or the artwork's own placeholder.
    fallback: Option<&'static str>,
    face: bool,
}

impl ArtworkCell {
    pub(crate) fn new<F>(cell: &Cell<F>, url: Option<String>) -> Self {
        Self {
            base: cell.middle(),
            row: cell.row,
            url,
            fallback: None,
            face: false,
        }
    }

    /// The glyph shown without a picture, when the row's kind should name itself, as a
    /// folder's does.
    pub(crate) fn fallback(mut self, fallback: &'static str) -> Self {
        self.fallback = Some(fallback);
        self
    }

    /// Draws the picture as a person's round face.
    pub(crate) fn face(mut self) -> Self {
        self.face = true;
        self
    }
}

impl RenderOnce for ArtworkCell {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.base.map(|this| match self.face {
            true => this.child(Face { url: self.url }),
            false => this.child(Thumb {
                row: self.row,
                url: self.url,
                fallback: self.fallback,
            }),
        })
    }
}

/// The face of whoever added the track in `row`, which opens their page where they have one.
fn portrait(added: &Contributor, row: usize, cx: &App) -> Stateful<Div> {
    div()
        .id(("added-face", row))
        .role(Role::Image)
        .aria_label(SharedString::from(added.name.clone()))
        .flex_none()
        .when_some(contributor_page(added, cx), Link::link)
        .child(
            Artwork::new(added.avatar.clone())
                .circle()
                .size(FACE)
                .fallback(PERSON),
        )
}

/// Puts `value` in `frame` and exposes it to screen readers as a label. Empty text stays out of
/// the tree.
fn said(frame: Div, id: impl Into<ElementId>, value: SharedString, tipped: bool) -> AnyElement {
    let frame = frame.child(ClippedText::new("text", value.clone()).quiet(tipped));
    match value.is_empty() {
        true => frame.into_any_element(),
        false => frame
            .id(id)
            .role(Role::Label)
            .aria_value(value)
            .into_any_element(),
    }
}
