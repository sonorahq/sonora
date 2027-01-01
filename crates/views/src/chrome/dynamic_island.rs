use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, DispatchPhase, Entity, FontWeight, Hsla, MouseButton, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Render, SharedString, Size, TextRun, WeakEntity, Window,
    WindowTextSystem, canvas, div, point, px, relative, size, svg,
};
use i18n::t;
use state::{
    DynamicIslandAnchor, DynamicIslandPlace, History, Playback, PlaybackState, Sonora, StatsRange,
    listening_stats,
};
use ui::{
    ActiveTheme as _, Artwork, Button, ClippedText, Label, Smooth as _, Springs, Sprung, Text,
    clock, mix, runtime, smoothstep, tabular,
};

use super::island_window::Desktop;
use crate::root::ui_font;

/// How far the pointer must move before a press becomes a drag.
const DRAG: Pixels = px(4.);
const EDGE: Pixels = px(1.);
const REST: f32 = 0.001;

/// A compact now-playing capsule that opens into transport, progress and today's listening.
pub struct DynamicIsland {
    playback: Entity<Playback>,
    history: Entity<History>,
    desktop: Option<Desktop>,
    open: bool,
    prefer_open: bool,
    /// The header, silhouette, controls and desktop bounds all follow this one spring.
    expansion: Sprung,
    compact_width: Option<Sprung>,
    /// Keep the history scan off the animation and playback tick paths.
    today: Option<(jiff::civil::Date, Duration, usize)>,
    drag: Option<Drag>,
}

struct Drag {
    start: Point<Pixels>,
    origin: Point<Pixels>,
    moved: bool,
}

/// Both end poses, measured before layout so the native window and its contents move together.
struct Layout {
    compact_width: Pixels,
    open_width: Pixels,
    cover: Pixels,
    open_cover: Pixels,
    header: Pixels,
    inset: Pixels,
    open_inset: Pixels,
    trail: Pixels,
    gap: Pixels,
    body: Pixels,
}

impl DynamicIsland {
    pub(super) fn initial_size(cx: &App) -> Size<Pixels> {
        let sonora = Sonora::global(cx);
        let track = sonora.playback.read(cx).track();
        let (title, artist) = track.map_or_else(Default::default, metadata);
        let text = WindowTextSystem::new(cx.text_system().clone());
        let layout = Layout::new(&title, &artist, &text, cx);
        layout.size(u8::from(sonora.settings.read(cx).dynamic_island_open()) as f32)
    }

    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        Self::build(None, cx)
    }

    pub(super) fn desktop(desktop: Desktop, cx: &mut Context<Self>) -> Self {
        Self::build(Some(desktop), cx)
    }

    fn build(desktop: Option<Desktop>, cx: &mut Context<Self>) -> Self {
        let playback = Sonora::global(cx).playback.clone();
        let history = Sonora::global(cx).history.clone();
        let settings = Sonora::global(cx).settings.clone();
        let ticks = playback.read(cx).ticks().clone();
        let prefer_open = settings.read(cx).dynamic_island_open();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        cx.observe(&ticks, |_, _, cx| cx.notify()).detach();
        cx.observe(&history, |this, _, cx| {
            this.today = None;
            cx.notify();
        })
        .detach();
        cx.observe(&settings, |this, settings, cx| {
            let prefer = settings.read(cx).dynamic_island_open();
            if prefer != this.prefer_open {
                this.prefer_open = prefer;
                this.open = prefer;
            }
            cx.notify();
        })
        .detach();
        Self {
            playback,
            history,
            desktop,
            open: prefer_open,
            prefer_open,
            expansion: Sprung::at(u8::from(prefer_open) as f32),
            compact_width: None,
            today: None,
            drag: None,
        }
    }

    fn dragging(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.moved)
    }

    fn listening_today(&mut self, cx: &App) -> SharedString {
        let now = jiff::Timestamp::now();
        let zone = jiff::tz::TimeZone::system();
        let date = now.to_zoned_datetime(zone.clone()).date();
        let (listened, plays) = match self.today {
            Some((day, listened, plays)) if day == date => (listened, plays),
            _ => {
                let stats =
                    listening_stats(self.history.read(cx).tracks(), StatsRange::All, now, &zone);
                self.today = Some((date, stats.today_listened, stats.today_plays));
                (stats.today_listened, stats.today_plays)
            }
        };
        match listened.is_zero() {
            true => t!("stats-plays", count = plays as i64),
            false => runtime(listened),
        }
    }

    fn press(&mut self, position: Point<Pixels>, origin: Point<Pixels>) {
        self.drag = Some(Drag {
            start: position,
            origin,
            moved: false,
        });
    }

    fn drag_to(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        let dx = position.x - drag.start.x;
        let dy = position.y - drag.start.y;
        if !drag.moved && dx.abs() < DRAG && dy.abs() < DRAG {
            return;
        }
        drag.moved = true;
        if self.desktop.is_some() {
            // Mouse events are local to the moving window; only apply the remaining delta.
            let bounds = window.bounds();
            // The mouse may be released before the compositor confirms the move.
            drag.origin = bounds.origin + point(dx, dy) * window.zoom();
            window.set_bounds(
                Bounds {
                    origin: drag.origin,
                    size: bounds.size,
                },
                None,
            );
        } else {
            let settings = Sonora::global(cx).settings.clone();
            let x = (drag.origin.x + dx).as_f32();
            let y = (drag.origin.y + dy).as_f32();
            settings.update(cx, |settings, cx| {
                settings.set_dynamic_island_spot(x, y, cx)
            });
        }
        cx.notify();
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if drag.moved {
            if self.desktop.is_some() {
                let origin = drag.origin;
                let settings = Sonora::global(cx).settings.clone();
                settings.update(cx, |settings, cx| {
                    settings.set_dynamic_island_spot(origin.x.as_f32(), origin.y.as_f32(), cx);
                });
            }
        } else {
            self.open = !self.open;
        }
        cx.notify();
    }
}

impl Render for DynamicIsland {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = Sonora::global(cx).settings.read(cx);
        if !settings.dynamic_island()
            || self.desktop.is_some()
                != (settings.dynamic_island_place() == DynamicIslandPlace::Desktop)
        {
            return div().into_any_element();
        }
        let playback = self.playback.read(cx);
        let Some(track) = playback.track() else {
            self.open = self.prefer_open;
            self.expansion.jump(u8::from(self.open) as f32);
            self.compact_width = None;
            return div().into_any_element();
        };
        let theme = *cx.theme();
        let pad = theme.metrics.pad;
        let small = theme.text(Text::Small);
        let ink = theme.popover_foreground;
        let muted = mix(theme.muted_foreground, ink, 0.22);
        let playing = matches!(playback.state(), PlaybackState::Playing);
        let (title, artist) = metadata(track);
        let cover = track.cover.as_ref().map(ToString::to_string);
        let position = playback.shown_place(cx).at;
        let (_, duration) = playback.shown_live_time(cx);
        let today = settings
            .dynamic_island_today()
            .then(|| self.listening_today(cx));
        let open = self.open;
        let expansion =
            self.expansion
                .follow(u8::from(open) as f32, Springs::shell(), REST, window, cx);
        let mut layout = Layout::new(&title, &artist, window.text_system(), cx);
        let width = layout.compact_width.as_f32();
        layout.compact_width = px(self
            .compact_width
            .get_or_insert_with(|| Sprung::at(width))
            .follow(width, Springs::RESIZE, REST, window, cx));
        let slot = layout.size(expansion);
        let radius = tween(
            layout.compact_height() / 2.,
            layout.open_cover * 0.25 + layout.open_inset,
            expansion,
        );
        let dragging = self.dragging();
        let native_clip = cfg!(windows) && self.desktop.is_some();
        let origin = match &mut self.desktop {
            Some(desktop) => desktop.fit(slot, radius, dragging, window, cx),
            None => in_window_origin(
                settings.dynamic_island_anchor(),
                settings.dynamic_island_spot(),
                slot,
                window,
                cx,
            ),
        };
        let name = t!("island-label", title = &title);
        let side = tween(layout.cover, layout.open_cover, expansion);
        let inset = tween(layout.inset, layout.open_inset, expansion);

        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(layout.gap)
            .w_full()
            .h(tween(layout.header, layout.open_cover, expansion))
            .child(sleeve(cover, side, radius - inset, layout.open_cover, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .line_height(relative(ui::STACKED_LEADING))
                    .gap(pad * 0.375)
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .min_w_0()
                            .text_size(theme.text(Text::Body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink)
                            .child(ClippedText::new("island-title", title)),
                    )
                    .when(!artist.is_empty(), |this| {
                        this.child(
                            div()
                                .min_w_0()
                                .text_size(small)
                                .text_color(muted)
                                .child(ClippedText::new("island-artist", artist)),
                        )
                    }),
            )
            .when_some(today, |this, label| {
                let spoken = t!("island-today", time = label.as_ref());
                this.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(pad * 0.625)
                        .child(
                            svg()
                                .path(icons::path("icons/headphones.svg"))
                                .size(theme.text(Text::Body))
                                .text_color(muted),
                        )
                        .child(
                            Label::new(label)
                                .text_size(small)
                                .font_weight(FontWeight::MEDIUM)
                                .font_features(tabular())
                                .text_color(mix(muted, ink, 0.55))
                                .spoken("island-listening-today")
                                .said(spoken),
                        ),
                )
            });

        let island = div()
            .id("dynamic-island")
            .role(Role::Group)
            .aria_label(name)
            .absolute()
            .left(origin.x)
            .top(origin.y)
            .w(slot.width)
            .h(slot.height)
            .child(
                div()
                    .id("dynamic-island-toggle")
                    .role(Role::Button)
                    .aria_label(t!("island-toggle"))
                    .aria_expanded(open)
                    .flex()
                    .flex_col()
                    .size_full()
                    .pt(inset - EDGE)
                    .pl(inset - EDGE)
                    .pr(layout.trail - EDGE)
                    // The native region uses circular arcs, not smoothed corners.
                    .when_else(
                        native_clip,
                        |this| this.rounded(radius),
                        |this| this.smooth(radius).shadow_md(),
                    )
                    .bg(Hsla {
                        a: 1.,
                        ..theme.popover
                    })
                    .border(EDGE)
                    .border_color(theme.cover_outline())
                    .occlude()
                    .cursor_pointer()
                    .when(dragging, |this| this.cursor_grabbing())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.press(event.position, origin);
                        }),
                    )
                    .child(header)
                    .when(expansion > 0., |this| {
                        let row = controls(&self.playback, playing, position, duration, muted, cx);
                        this.child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_col()
                                .overflow_hidden()
                                .h((layout.body + inset - EDGE) * expansion)
                                .ml(layout.trail - inset)
                                .pt(pad * expansion)
                                .gap(pad * 0.75)
                                .opacity(smoothstep((expansion - 0.1) / 0.65))
                                .child(super::island_seek::island_seek(
                                    self.playback.clone(),
                                    window,
                                    cx,
                                ))
                                .child(row.opacity(smoothstep((expansion - 0.6) / 0.38))),
                        )
                    }),
            )
            .child(drag_tracker(cx.entity().downgrade()));

        island.into_any_element()
    }
}

/// Keeps a drag going after the pointer leaves the capsule.
fn drag_tracker(island: WeakEntity<DynamicIsland>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let moved = island.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    moved
                        .update(cx, |this, cx| this.drag_to(event.position, window, cx))
                        .ok();
                }
            });
            let released = island;
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    released.update(cx, |this, cx| this.release(cx)).ok();
                }
            });
        },
    )
}

/// Two equal clock columns keep the transport centred even when only one clock shows hours.
fn controls(
    playback: &Entity<Playback>,
    playing: bool,
    position: Duration,
    duration: Duration,
    muted: Hsla,
    cx: &App,
) -> gpui::Div {
    let theme = cx.theme();
    let time = |value| {
        Label::new(clock(value))
            .flex_1()
            .text_size(theme.text(Text::Small))
            .font_features(tabular())
            .text_color(muted)
    };
    let (icon, label) = match playing {
        true => ("icons/pause.svg", "play-pause"),
        false => ("icons/play.svg", "common-play"),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(theme.metrics.field)
        .child(time(position).text_left())
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(theme.metrics.pad)
                .child(transport(
                    "island-previous",
                    "icons/skip-back.svg",
                    "player-previous",
                    playback,
                    |player, cx| player.previous(cx),
                ))
                .child(
                    transport("island-toggle-play", icon, label, playback, |player, cx| {
                        player.toggle_play(cx)
                    })
                    .primary()
                    .large()
                    .rounded_full(),
                )
                .child(transport(
                    "island-next",
                    "icons/skip-forward.svg",
                    "player-next",
                    playback,
                    |player, cx| player.next(cx),
                )),
        )
        .child(time(duration).text_right())
}

fn transport(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    playback: &Entity<Playback>,
    press: fn(&mut Playback, &mut Context<Playback>),
) -> Button {
    let playback = playback.clone();
    Button::new(id)
        .icon(icon)
        .tooltip(label)
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            playback.update(cx, press);
        })
}

impl Layout {
    fn new(title: &SharedString, artist: &SharedString, text: &WindowTextSystem, cx: &App) -> Self {
        let theme = cx.theme();
        let metrics = theme.metrics;
        let pad = metrics.pad;
        let settings = Sonora::global(cx).settings.read(cx);
        let preset = settings.dynamic_island_size();
        let body = theme.text(Text::Body);
        let small = theme.text(Text::Small);
        let font = ui_font(settings.font(), i18n::language() == i18n::Language::Persian);
        let measure = |label: &SharedString, size, weight| {
            let mut font = font.clone();
            font.weight = weight;
            let run = TextRun {
                len: label.len(),
                font,
                color: theme.popover_foreground,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            text.shape_line(label.clone(), size, &[run], None)
                .width
                .ceil()
        };
        let title_width = measure(title, body, FontWeight::SEMIBOLD)
            .max(measure(artist, small, FontWeight::NORMAL))
            .max(body * 5.);
        let cover = px(preset.cover());
        let header = cover.max(((body + small) * ui::STACKED_LEADING + pad * 0.375).ceil());
        let inset = pad * 0.75;
        let trail = pad * 2.;
        let gap = pad * 1.25;
        // Leave room for the headphones and a short tabular duration, without resizing
        // the capsule whenever the number of digits in today's listening changes.
        let today = match settings.dynamic_island_today() {
            true => gap + body + pad * 0.625 + small * 4.5,
            false => Pixels::ZERO,
        };
        let fixed = inset + cover + gap + trail + today;
        let cap = px(preset.compact_width()).max(fixed + body * 5.);
        let compact_width = (fixed + title_width + pad).min(cap);
        let controls = metrics.control * 2. + metrics.field + pad * 2.;
        let open_width = px(preset.open_width())
            .max(controls + small * 10. + trail * 2.)
            .max(cap + pad * 3.);
        Self {
            compact_width,
            open_width,
            cover,
            open_cover: px(preset.open_cover()).max(header),
            header,
            inset,
            open_inset: pad * 1.75,
            trail,
            gap,
            // Space above the seek line, the seek hit area, the gap, and the transport.
            body: pad * (1. + 1.5 + 0.75) + metrics.field,
        }
    }

    fn compact_height(&self) -> Pixels {
        self.header + self.inset * 2.
    }

    fn size(&self, expansion: f32) -> Size<Pixels> {
        let open_height = self.open_inset * 2. + self.open_cover + self.body;
        size(
            tween(self.compact_width, self.open_width, expansion),
            tween(self.compact_height(), open_height, expansion),
        )
    }
}

fn tween(from: Pixels, to: Pixels, expansion: f32) -> Pixels {
    from + (to - from) * expansion
}

/// The same single-line strings must be measured and drawn, even for multiline file tags.
fn metadata(track: &music::Track) -> (SharedString, SharedString) {
    (
        track.name.replace(['\r', '\n'], " ").into(),
        track.artists.to_string().replace(['\r', '\n'], " ").into(),
    )
}

/// A bare waveform takes the cover's place for a missing, pending or failed image.
fn sleeve(
    url: Option<String>,
    side: Pixels,
    radius: Pixels,
    sample: Pixels,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let tint = theme.primary_of(theme.selection);
    let bar = side / 14.;
    div()
        .relative()
        .flex_none()
        .size(side)
        .flex()
        .items_center()
        .justify_center()
        .gap(bar * 0.75)
        .children(
            [0.18, 0.39, 0.68, 0.48, 0.8, 0.4, 0.22]
                .into_iter()
                .enumerate()
                .map(|(index, height)| {
                    div().w(bar).h(side * height).rounded_full().bg(mix(
                        tint,
                        theme.primary,
                        index as f32 / 9.,
                    ))
                }),
        )
        .when_some(url, |this, url| {
            this.child(
                Artwork::new(Some(url))
                    .size(side)
                    .sampled_at(sample)
                    .corner_radius(radius)
                    .overlay()
                    .bare()
                    .absolute()
                    .inset_0(),
            )
        })
}

fn in_window_origin(
    anchor: DynamicIslandAnchor,
    spot: Option<(f32, f32)>,
    slot: Size<Pixels>,
    window: &Window,
    cx: &Context<DynamicIsland>,
) -> Point<Pixels> {
    let view = window.viewport_size();
    let metrics = cx.theme().metrics;
    let margin = metrics.pad * 1.5;
    let top = ui::snapped(metrics.title_bar, window) + metrics.pad;
    let max_x = (view.width - slot.width - margin).max(margin);
    let max_y = (view.height - slot.height - metrics.player_bar - margin).max(top);
    let origin = match (anchor, spot) {
        (DynamicIslandAnchor::Free, Some((x, y))) => point(px(x), px(y)),
        (DynamicIslandAnchor::TopLeft, _) => point(margin, top),
        (DynamicIslandAnchor::TopRight, _) => point(max_x, top),
        (DynamicIslandAnchor::Bottom, _) => point((view.width - slot.width) / 2., max_y),
        _ => point((view.width - slot.width) / 2., top),
    };
    point(origin.x.clamp(margin, max_x), origin.y.clamp(top, max_y))
}
