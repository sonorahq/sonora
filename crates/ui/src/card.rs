use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, Hsla, Interactivity, MouseButton, MouseDownEvent,
    Pixels, SharedString, Stateful, StyleRefinement, Window, div, px, relative, rems, svg,
};

use crate::artwork::cover_palette;
use crate::artwork::{Artwork, Avatar, prefetching};
use crate::button::Button;
use crate::clipped_text::ClippedText;
use crate::emphasis::{Emphasis, Emphasized as _};
use crate::glass::{Glass, blurring};
use crate::label::{TAILS, Tails as _};
use crate::metrics::{Text, snapped};
use crate::motion::{
    Glowing as _, PRESS_SCALE, PRESS_SCALE_CARD, Pressing as _, glow_fill, solid_fill,
};
use crate::plate::{Plate, plate_thumb};
use crate::skeleton::Skeleton;
use crate::smooth::Smooth as _;
use crate::table::STACKED_LEADING;
use crate::theme::ActiveTheme as _;
use crate::time::tabular;
use crate::tooltip::{Perch, Tipped as _};
use crate::{Badge, Sparkle};

const BAR_TITLE: (Pixels, Pixels) = (px(140.), px(11.));
const BAR_META: (Pixels, Pixels) = (px(90.), px(9.));
const PLAY_RATIO: f32 = 0.24;
const PLAY_MIN: Pixels = px(20.);
const PLAY_MAX: Pixels = px(40.);
const PLAY_INSET: Pixels = px(8.);
/// How much of the accent colour the play button keeps over the artwork it blurs.
const PLAY_FILL: f32 = 0.55;
const SCRIM_RATIO: f32 = 0.45;
const SCRIM_MIN: Pixels = px(14.);
/// The mark a glance card lays over its cover while what it names is playing.
const PLAYING_GLYPH: &str = "icons/audio-lines.svg";
/// How thick `border_2` draws the ring round the cover of a chosen tile.
const RING: Pixels = px(2.);
/// The room between a card's title and its caption in rems, the `gap_1p5` of a track row.
const TEXT_GAP: f32 = 0.375;

pub const CARD_GROUP: &str = "card";

type Press = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type Summon = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;
type DragStart = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;
type Warm = Rc<dyn Fn(&mut Window, &mut App) + 'static>;
type Ahead = Box<dyn Fn(bool, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct Card {
    id: ElementId,
    base: Stateful<Div>,
    title: SharedString,
    eyebrow: Option<SharedString>,
    /// What a screen reader reads after the title, standing in for the meta line it cannot reach.
    description: Option<SharedString>,
    size: Option<Text>,
    emphasis: Option<Emphasis>,
    meta: Option<AnyElement>,
    bare: bool,
    trailing: Option<AnyElement>,
    cover: Option<String>,
    fallback: Option<SharedString>,
    person: bool,
    /// A glyph laid over the cover under the overlay veil, see [`Card::glyph`].
    glyph: Option<SharedString>,
    /// What stands where the cover would, see [`Card::number`].
    number: Option<SharedString>,
    accent: bool,
    art: Option<Pixels>,
    circle: bool,
    tint: Option<Hsla>,
    explicit: bool,
    recommended: bool,
    /// A badge after the title and the words it is read as, as `(icon, label)`.
    mark: Option<(SharedString, SharedString)>,
    fill: bool,
    hovered: Option<StyleRefinement>,
    /// Whether the card is lit, and the fill it is lit with.
    lit: Option<(bool, Hsla)>,
    press: Option<Press>,
    loading: bool,
    tile: Option<Pixels>,
    play: Option<Press>,
    warm: Option<Warm>,
    /// Told when the pointer comes onto the card and leaves it, see [`Card::ahead`].
    ahead: Option<Ahead>,
    marquee: bool,
    underline: bool,
    playing: bool,
    /// Whether the play control stops rather than pauses, as it does for a live broadcast.
    stops: bool,
    chosen: bool,
    tucked: bool,
    glance: bool,
    action: Option<AnyElement>,
    /// Whether the hover action takes no room until the card is hovered.
    collapsed: bool,
    drag_start: Option<DragStart>,
    menu: Option<Summon>,
    /// Whether the card is a name on a ground of its own, see [`Card::plate`].
    plate: bool,
    centered: bool,
    hugging: bool,
}

impl Card {
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        let id = id.into();
        Self {
            base: div().id(id.clone()),
            id,
            title: title.into(),
            eyebrow: None,
            description: None,
            size: None,
            emphasis: None,
            meta: None,
            bare: false,
            trailing: None,
            cover: None,
            fallback: None,
            person: false,
            glyph: None,
            number: None,
            accent: false,
            art: None,
            circle: false,
            tint: None,
            explicit: false,
            recommended: false,
            mark: None,
            fill: true,
            hovered: None,
            lit: None,
            press: None,
            loading: false,
            tile: None,
            play: None,
            warm: None,
            ahead: None,
            marquee: false,
            underline: false,
            playing: false,
            stops: false,
            chosen: false,
            tucked: false,
            glance: false,
            action: None,
            collapsed: false,
            drag_start: None,
            menu: None,
            plate: false,
            centered: false,
            hugging: false,
        }
    }

    pub fn skeleton(id: impl Into<ElementId>) -> Self {
        Self::new(id, "").loading()
    }

    pub fn drag_start(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.drag_start = Some(Rc::new(handler));
        self
    }

    pub fn tile(mut self, width: Pixels) -> Self {
        self.tile = Some(width);
        self
    }

    pub fn tile_height(art: Pixels, window: &Window, cx: &App) -> Pixels {
        let theme = *cx.theme();
        let rem = window.rem_size();
        let line = |step: Text| px((theme.text(step) / px(1.) * STACKED_LEADING).round());

        // The cover is added unsnapped, so a cover that grows smoothly grows the tile with it
        // instead of in whole steps that move every row under it. The tails of the last line
        // hang below its tight line box, so the tile keeps room for them.
        art + snapped(
            rem * (0.5 + TEXT_GAP + TAILS.0) + line(Text::Body) + line(Text::Small),
            window,
        )
    }

    /// How tall a plate stands as a tile `width` wide.
    pub fn plate_height(width: Pixels) -> Pixels {
        crate::plate::plate_height(width)
    }

    /// Stands the title on a ground of its own instead of under a cover, as a genre does. As a
    /// tile the cover fills the ground and melts into its own light under the title, and without
    /// one the ground is a light behind reeded glass that comes from the title alone. As a row
    /// the light stands in for a cover that is missing.
    pub fn plate(mut self) -> Self {
        self.plate = true;
        self
    }

    /// Rounds a row to run alongside its cover instead of by the theme's radius, for a row that
    /// lights up on its own rather than in step with others that hold no cover.
    pub fn hugging(mut self) -> Self {
        self.hugging = true;
        self
    }

    /// The corner radius of a [hugging](Self::hugging) row.
    pub fn hug_radius(window: &Window, cx: &App) -> Pixels {
        let theme = cx.theme();
        let inset = theme.metrics.pad;
        let height = snapped(theme.metrics.list_row, window);
        theme.cover_ground(snapped(height - inset * 2., window), inset)
    }

    /// Centres the lines of a tile under its cover, as suits a round one.
    pub fn centered(mut self) -> Self {
        self.centered = true;
        self
    }

    /// How much taller a tile stands with an eyebrow over its title: the eyebrow's line and the
    /// gap under it.
    pub fn eyebrow_height(window: &Window, cx: &App) -> Pixels {
        let small = cx.theme().text(Text::Small);
        snapped(
            px((small / px(1.) * STACKED_LEADING).round()) + window.rem_size() * 0.25,
            window,
        )
    }

    /// How tall and wide a glance card stands: its cover with half the usual room round it.
    pub fn glance_size(window: &Window, cx: &App) -> Pixels {
        let theme = cx.theme();
        let height = snapped(theme.metrics.list_row, window);
        snapped(height - theme.metrics.pad * 2., window) + theme.metrics.pad
    }

    pub fn play(
        mut self,
        playing: bool,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.play = Some(Box::new(handler));
        self.playing = playing;
        self
    }

    /// Makes the play control stop what plays rather than pause it, for a live broadcast that
    /// cannot be picked up where it was left.
    pub fn stops(mut self) -> Self {
        self.stops = true;
        self
    }

    /// Runs `handler` when the pointer comes to rest on the play button, so the caller can
    /// fetch ahead what a press would start.
    pub fn warm(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.warm = Some(Rc::new(handler));
        self
    }

    /// Runs `handler` when the pointer comes onto the card and again with `false` when it
    /// leaves, so the caller can read ahead the page a press opens.
    pub fn ahead(mut self, handler: impl Fn(bool, &mut App) + 'static) -> Self {
        self.ahead = Some(Box::new(handler));
        self
    }

    /// Has the title run past on its own where it has no room, as [`ClippedText::marquee`] does,
    /// for the one card of a list that shows what is playing.
    pub fn marquee(mut self) -> Self {
        self.marquee = true;
        self
    }

    pub fn underline(mut self) -> Self {
        self.underline = true;
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }

    /// Shows an action on hover like `action`, but it takes no room until then, so the trailing
    /// content only moves aside while the card is hovered.
    pub fn collapsed_action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self.collapsed = true;
        self
    }

    pub fn cover(mut self, cover: Option<String>) -> Self {
        self.cover = cover;
        self
    }

    pub fn fallback(mut self, icon: impl Into<SharedString>) -> Self {
        self.fallback = Some(icon.into());
        self
    }

    /// A round card for the person its title names, who smiles while they have no picture.
    pub fn person(mut self) -> Self {
        self.person = true;
        self.circle()
    }

    /// Lays `icon` over the cover under a veil, for a card whose picture alone would pass for
    /// something else, as a folder wearing the cover of a playlist inside it does.
    pub fn glyph(mut self, icon: impl Into<SharedString>) -> Self {
        self.glyph = Some(icon.into());
        self
    }

    /// Stands `number` where the cover would, for a row of a list whose rows share one cover, as
    /// the songs of an album do. The play control takes the number's place under the pointer
    /// and while the row plays.
    pub fn number(mut self, number: impl Into<SharedString>) -> Self {
        self.number = Some(number.into());
        self
    }

    pub fn accent(mut self) -> Self {
        self.accent = true;
        self
    }

    pub fn art(mut self, art: Pixels) -> Self {
        self.art = Some(art);
        self
    }

    pub fn circle(mut self) -> Self {
        self.circle = true;
        self
    }

    pub fn eyebrow(mut self, eyebrow: impl Into<SharedString>) -> Self {
        self.eyebrow = Some(eyebrow.into());
        self
    }

    /// What a screen reader reads after the title, such as the artist and year the meta line
    /// shows. The meta line is an element no reader can reach, and the eyebrow stands in when
    /// this is not set.
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn size(mut self, size: Text) -> Self {
        self.size = Some(size);
        self
    }

    /// How heavy the title is, which is plain unless this says otherwise.
    pub fn emphasis(mut self, emphasis: Emphasis) -> Self {
        self.emphasis = Some(emphasis);
        self
    }

    pub fn tint(mut self, tint: Hsla) -> Self {
        self.tint = Some(tint);
        self
    }

    pub fn meta(mut self, meta: impl IntoElement) -> Self {
        self.meta = Some(meta.into_any_element());
        self.bare = false;
        self
    }

    pub fn bare_meta(mut self, meta: impl IntoElement) -> Self {
        self.meta = Some(meta.into_any_element());
        self.bare = true;
        self
    }

    pub fn explicit(mut self) -> Self {
        self.explicit = true;
        self
    }

    /// Puts a sparkle ahead of the title, for a song the provider mixed in as a recommendation.
    pub fn recommended(mut self) -> Self {
        self.recommended = true;
        self
    }

    /// Sets a badge showing `icon` after the title, after the explicit one, which screen readers
    /// hear as `label`.
    pub fn mark(mut self, icon: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        self.mark = Some((icon.into(), label.into()));
        self
    }

    pub fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }

    pub fn flat(mut self) -> Self {
        self.fill = false;
        self
    }

    /// Rounds the card to sit inside a padded panel such as a dropdown, so its corners follow
    /// the panel's instead of bulging past them.
    pub fn tucked(mut self) -> Self {
        self.tucked = true;
        self
    }

    pub fn loading(mut self) -> Self {
        self.loading = true;
        self.fill = false;
        self
    }

    pub fn press(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.press = Some(Box::new(handler));
        self
    }

    pub fn menu(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.menu = Some(Box::new(handler));
        self
    }

    /// Draws only the cover, with the title in a tooltip beside it. The cover takes no play
    /// press, so a click anywhere on the card runs its press, and a playing card marks its cover.
    pub fn glance(mut self) -> Self {
        self.glance = true;
        self
    }

    pub fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
        self
    }

    /// Fills the card with `color` while `lit`, for a row that marks where the app is. Under the
    /// pointer alone it takes the theme's `table_hover`, the hover every row shares. Either comes
    /// on at once and fades out the way a hover does.
    pub fn lit(mut self, lit: bool, color: Hsla) -> Self {
        self.lit = Some((lit, color));
        self
    }
}

impl Styled for Card {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Card {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }

    fn hover(mut self, f: impl FnOnce(StyleRefinement) -> StyleRefinement) -> Self {
        self.hovered = Some(f(self.hovered.take().unwrap_or_default()));
        self
    }
}

impl StatefulInteractiveElement for Card {}

impl RenderOnce for Card {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            mut base,
            title,
            eyebrow,
            description,
            size,
            emphasis,
            meta,
            bare,
            trailing,
            cover,
            fallback,
            person,
            glyph,
            number,
            accent,
            art,
            circle,
            tint,
            explicit,
            recommended,
            mark,
            fill,
            hovered,
            lit,
            press,
            loading,
            tile,
            play,
            warm,
            ahead,
            marquee,
            underline,
            playing,
            stops,
            chosen,
            tucked,
            glance,
            action,
            collapsed,
            drag_start,
            menu,
            plate,
            centered,
            hugging,
        } = self;

        if let Some(width) = tile.filter(|_| plate && !loading) {
            let overrides = std::mem::take(base.style());
            let pressable = press.is_some();
            let base = base
                .role(match pressable {
                    true => gpui::accesskit::Role::Button,
                    false => gpui::accesskit::Role::Group,
                })
                .aria_label(title.clone())
                .when_some(description, |this, about| this.aria_description(about))
                .group(CARD_GROUP)
                .when_some(press, |this, press| {
                    this.cursor_pointer()
                        .on_click(move |event, window, cx| press(event, window, cx))
                })
                .when_some(menu, |this, menu| {
                    this.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        menu(event, window, cx);
                    })
                });
            let look = Plate {
                id,
                name: title,
                cover,
                width,
                pressable,
            };
            let mut card = look.dress(base, window, cx);
            card.style().refine(&overrides);
            return card;
        }

        let theme = *cx.theme();
        let inset = theme.metrics.pad;
        let height = snapped(theme.metrics.list_row, window);
        let listed = art.is_none() && tile.is_none();
        // The play button wears the cover's own colours once the cache has the art,
        // and the theme's primary until then.
        let play_fill =
            theme.cover_fill(cover.as_deref().and_then(|cover| cover_palette(cover, cx)));
        let art = art
            .or(tile)
            .unwrap_or_else(|| snapped(height - inset * 2., window));
        // How round the cover is, which the scrim over it and a glance card around it follow.
        let corner = match circle {
            true => art / 2.,
            false => theme.cover_radius(art),
        };
        let mut hovered = match (hovered, fill) {
            (Some(style), _) => Some(style),
            (None, true) => Some(StyleRefinement::default().bg(theme.table_hover)),
            (None, false) => None,
        };
        // The hover's fill fades out, so the glow paints it and gpui applies only what is left
        // of the hover style.
        let hover_fill = hovered.as_mut().and_then(|style| {
            let fill = solid_fill(style)?;
            style.background = None;
            Some(fill)
        });
        let glow_color = match lit {
            Some((true, color)) => Some(color),
            Some((false, _)) => Some(theme.table_hover),
            None => hover_fill,
        }
        .filter(|_| !chosen);
        let overrides = std::mem::take(base.style());

        let leading = match loading {
            true => Skeleton::new()
                .size(art)
                .smooth(corner)
                .when(circle, Skeleton::circle)
                .into_any_element(),
            false if plate && cover.is_none() => {
                plate_thumb(&title, art, corner, window, cx).into_any_element()
            }
            false if person => Avatar::person(title.clone(), cover)
                .size(art)
                .into_any_element(),
            false if circle => Avatar::new(cover)
                .size(art)
                .when_some(fallback, Avatar::fallback)
                .into_any_element(),
            false => Artwork::new(cover)
                .size(art)
                .corner_radius(corner)
                .when_some(fallback, Artwork::fallback)
                .when(accent, Artwork::accent)
                .into_any_element(),
        };
        // A tile whose row is only prefetched is laid out for its cover to load.
        if tile.is_some() && prefetching() {
            return base.w(art).child(leading);
        }
        let leading = match glyph.filter(|_| !loading) {
            None => leading,
            Some(glyph) => crate::artwork::marked(leading, art, corner, glyph, cx),
        };
        let leading = match glance && playing {
            false => leading,
            true => div()
                .relative()
                .flex_none()
                .size(art)
                .child(leading)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .smooth(corner)
                        .bg(theme.overlay)
                        .child(
                            svg()
                                .path(icons::path(PLAYING_GLYPH))
                                .size(px((art / px(1.) * SCRIM_RATIO).round()).max(SCRIM_MIN))
                                .flex_none()
                                .text_color(theme.overlay_foreground),
                        ),
                )
                .into_any_element(),
        };
        // A tile has no ground of its own to light up, so the chosen one is ringed. The ring keeps
        // a line of the page inside it, which sets it off from a cover of its own colour.
        let leading = match chosen && tile.is_some() {
            false => leading,
            true => div()
                .relative()
                .flex_none()
                .size(art)
                .child(leading)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .smooth(corner)
                        .border_2()
                        .border_color(theme.foreground)
                        .child(
                            div()
                                .size_full()
                                .smooth((corner - RING).max(Pixels::ZERO))
                                .border_2()
                                .border_color(theme.background),
                        ),
                )
                .into_any_element(),
        };
        let numbered = number.is_some() && !loading;
        let leading = match number.filter(|_| !loading) {
            None => leading,
            Some(number) => div()
                .flex()
                .flex_none()
                .size(art)
                .items_center()
                .justify_center()
                .text_size(theme.text(Text::Small))
                .text_color(theme.muted_foreground)
                .font_features(tabular())
                // the play control stands here instead while it shows
                .when(play.is_some(), |this| match playing {
                    true => this.invisible(),
                    false => this.group_hover(CARD_GROUP, |style| style.invisible()),
                })
                .child(number)
                .into_any_element(),
        };
        let leading = match play.filter(|_| !glance) {
            None => leading,
            Some(play) => {
                let (glyph, hint) = match (playing, stops) {
                    (true, true) => ("icons/stop-filled.svg", "play-stop"),
                    (true, false) => ("icons/pause-filled.svg", "play-pause"),
                    (false, _) => ("icons/play-filled.svg", "common-play"),
                };
                let control = match tile {
                    Some(_) => {
                        let size =
                            px((art / px(1.) * PLAY_RATIO).round()).clamp(PLAY_MIN, PLAY_MAX);

                        div()
                            .id("card-play")
                            .absolute()
                            .right(PLAY_INSET)
                            .bottom(PLAY_INSET)
                            .when_some(warm.clone(), |this, warm| {
                                this.on_hover(move |hovered, window, cx| {
                                    if *hovered {
                                        warm(window, cx);
                                    }
                                })
                            })
                            .when(!playing, |this| {
                                this.invisible()
                                    .group_hover(CARD_GROUP, |style| style.visible())
                            })
                            .child(
                                Button::new("card-play-button")
                                    .primary()
                                    .icon(glyph)
                                    .tooltip(hint)
                                    .size(size)
                                    .rounded_full()
                                    .fill(play_fill.background.opacity(PLAY_FILL), play_fill.hover)
                                    .tint(play_fill.foreground)
                                    .when(blurring(cx), Glass::frost)
                                    .shadow_sm()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(move |event, window, cx| {
                                        cx.stop_propagation();
                                        play(event, window, cx);
                                    }),
                            )
                            .into_any_element()
                    }
                    None => {
                        let size = px((art / px(1.) * SCRIM_RATIO).round()).max(SCRIM_MIN);

                        div()
                            .id("card-scrim")
                            .absolute()
                            .inset_0()
                            .when(!playing, |this| {
                                this.invisible()
                                    .group_hover(CARD_GROUP, |style| style.visible())
                            })
                            .child(
                                div()
                                    .id("card-play")
                                    .size_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .smooth(corner)
                                    .cursor_pointer()
                                    // a number has no picture for a veil to dim
                                    .when(!numbered, |this| this.bg(theme.overlay))
                                    .role(gpui::accesskit::Role::Button)
                                    .aria_label(i18n::lookup(hint, None))
                                    .tip(hint, Perch::Below)
                                    .child(
                                        svg()
                                            .path(icons::path(glyph))
                                            .size(size)
                                            .flex_none()
                                            .text_color(match numbered {
                                                true => tint.unwrap_or(theme.foreground),
                                                false => theme.overlay_foreground,
                                            }),
                                    )
                                    .on_click(move |event, window, cx| {
                                        play(event, window, cx);
                                    }),
                            )
                            .into_any_element()
                    }
                };

                let cover = div()
                    .relative()
                    .flex_none()
                    .size(art)
                    .child(leading)
                    .child(control);
                match tile {
                    Some(_) => cover.into_any_element(),
                    // The scrim fills the cover, so the cover is what takes the press: it keeps
                    // the press and the click from reaching the card, and shrinks as a whole,
                    // artwork and scrim together, the way a button does. What the click starts
                    // may take a while to load, and nothing else would show the press landed.
                    None => {
                        let held = ElementId::NamedChild(Arc::new(id.clone()), "play".into());
                        let cover = cover
                            .id("card-cover")
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .when_some(warm, |this, warm| {
                                this.on_hover(move |hovered, window, cx| {
                                    if *hovered {
                                        warm(window, cx);
                                    }
                                })
                            });
                        cover
                            .pressing(&held, PRESS_SCALE, window, cx)
                            .into_any_element()
                    }
                }
            }
        };

        // The meta line is an element no reader can reach, so the description or the eyebrow
        // stands in for it, and the explicit badge is read after them.
        let about = [
            description.or_else(|| eyebrow.clone()),
            explicit.then(|| i18n::lookup("song-explicit", None)),
            mark.as_ref().map(|(_, label)| label.clone()),
        ]
        .into_iter()
        .flatten()
        .map(|part| part.to_string())
        .collect::<Vec<_>>()
        .join(", ");
        let name = title.clone();
        let name_tip = title.clone();
        let title = div()
            .id("card-title")
            .min_w_0()
            .max_w_full()
            .when_some(drag_start.clone(), |this, drag_start| {
                this.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    drag_start(event, window, cx)
                })
            })
            .when_some(emphasis, |this, emphasis| this.emphasis(emphasis))
            .when(underline, |this| this.hover(|style| style.underline()))
            .text_color(tint.unwrap_or(theme.foreground))
            .when_some(size, |this, size| this.text_size(theme.text(size)))
            .child(match marquee {
                true => ClippedText::new("text", title).marquee(),
                false => ClippedText::new("text", title),
            });
        let heading = match explicit || recommended || mark.is_some() {
            false => title.into_any_element(),
            true => div()
                .flex()
                .items_center()
                .gap(px(3.))
                .min_w_0()
                .when(recommended, |this| this.child(Sparkle::new()))
                .child(title)
                .when(explicit, |this| {
                    this.child(div().flex_none().child(Badge::explicit()))
                })
                .when_some(mark, |this, (icon, _)| {
                    this.child(div().flex_none().child(Badge::icon(icon)))
                })
                .into_any_element(),
        };
        let caption = meta.map(|meta| match bare {
            true => div().child(meta),
            false => div()
                .min_w_0()
                .text_size(theme.text(Text::Small))
                .text_color(theme.muted_foreground)
                .child(meta),
        });

        let pressable = press.is_some();
        let card = base
            // A card that opens something reads as one button named for its
            // title, while a still card is a group so the title stays reachable.
            .role(match press.is_some() {
                true => gpui::accesskit::Role::Button,
                false => gpui::accesskit::Role::Group,
            })
            .aria_label(name)
            .when(!about.is_empty(), |this| this.aria_description(about))
            .when(chosen, |this| this.aria_selected(true))
            .group(CARD_GROUP)
            .flex()
            .when_else(
                tile.is_some(),
                |this| this.flex_col().gap_2().w(art),
                |this| {
                    this.items_center().gap_3().px(match glance {
                        true => inset / 2.,
                        false => inset,
                    })
                },
            )
            .smooth(match (tucked, glance) {
                _ if hugging => Self::hug_radius(window, cx),
                (true, _) => crate::metrics::tucked(theme.panel_radius(), window),
                // A glance card is its cover with half the inset round it, so its corners run
                // alongside the cover's.
                (false, true) => corner + inset / 2.,
                (false, false) => theme.radius,
            })
            .when(listed && !glance, |this| {
                this.flex_none().h(height).py(inset).w_full().min_w_0()
            })
            .when(listed && glance, |this| {
                this.flex_none()
                    .h(Self::glance_size(window, cx))
                    .py(inset / 2.)
                    .w_full()
                    .min_w_0()
            })
            .when(glance, |this| {
                this.justify_center()
                    .tip_label(name_tip.clone(), Perch::Trailing)
            })
            .when(chosen && tile.is_none(), |this| this.bg(theme.table_active))
            .when_some(hovered.filter(|_| !chosen), |this, style| {
                this.hover(move |_| style)
            })
            .when_some(press, |this, press| {
                this.cursor_pointer()
                    .on_click(move |event, window, cx| press(event, window, cx))
            })
            .when_some(menu, |this, menu| {
                this.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    menu(event, window, cx);
                })
            })
            .child(match drag_start.clone() {
                Some(drag_start) => div()
                    .flex_none()
                    .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                        drag_start(event, window, cx)
                    })
                    .child(leading)
                    .into_any_element(),
                None => leading,
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .tails()
                    .line_height(relative(STACKED_LEADING))
                    .when(tile.is_some(), |this| this.w_full().flex_none())
                    .when(centered, |this| this.items_center().text_center())
                    .when(glance, |this| this.hidden())
                    .when_else(
                        loading,
                        |this| {
                            this.gap_2()
                                .child(Skeleton::new().w(BAR_TITLE.0).h(BAR_TITLE.1))
                                .child(Skeleton::new().w(BAR_META.0).h(BAR_META.1))
                        },
                        |this| match eyebrow {
                            None => this.gap(rems(TEXT_GAP)).child(heading).children(caption),
                            Some(eyebrow) => this
                                .when(tile.is_some(), |this| this.gap_1())
                                .child(
                                    div()
                                        .text_size(theme.text(Text::Small))
                                        .text_color(theme.muted_foreground)
                                        .emphasis(Emphasis::Title)
                                        .child(eyebrow),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .min_w_0()
                                        .gap(rems(TEXT_GAP))
                                        .child(heading)
                                        .children(caption),
                                ),
                        },
                    ),
            )
            .children(
                trailing
                    .filter(|_| !glance)
                    .map(|trailing| div().flex_none().child(trailing)),
            )
            .children(action.filter(|_| !glance).map(|action| {
                div()
                    .id("card-action")
                    .flex_none()
                    .map(|this| match collapsed {
                        true => this
                            .overflow_hidden()
                            .invisible()
                            // Keep the action in prepaint even when it takes no space.
                            .when_else(
                                tile.is_some(),
                                |this| {
                                    this.h_0().mt_neg_2().group_hover(CARD_GROUP, |style| {
                                        style.h_auto().mt_0().visible()
                                    })
                                },
                                |this| {
                                    this.w_0().ml_neg_3().group_hover(CARD_GROUP, |style| {
                                        style.w_auto().ml_0().visible()
                                    })
                                },
                            ),
                        false => this
                            .invisible()
                            .group_hover(CARD_GROUP, |style| style.visible()),
                    })
                    .child(action)
            }));

        let mut card = match pressable {
            true => card.pressing(&id, PRESS_SCALE_CARD, window, cx),
            false => card,
        };
        card.style().refine(&overrides);
        let heard = ahead.map(|ahead| {
            Box::new(move |hovered: &bool, _: &mut Window, cx: &mut App| ahead(*hovered, cx))
                as Box<dyn Fn(&bool, &mut Window, &mut App)>
        });
        let Some(fill) = glow_color else {
            return match heard {
                Some(heard) => card.on_hover(heard),
                None => card,
            };
        };
        let rest = solid_fill(&overrides);
        // A card with a fill of its own tints it under the pointer rather than trading it for
        // the translucent hover colour.
        let fill = rest.map_or(fill, |rest| rest.blend(fill));
        let lit = lit.is_some_and(|(lit, _)| lit);
        let (card, level) = card.glow_level_hearing(&id, lit, 1., heard, window, cx);
        match glow_fill(rest, fill, level) {
            Some(color) => card.bg(color),
            None => card,
        }
    }
}
