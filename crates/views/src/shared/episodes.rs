//! The episodes of a podcast as its page lists them: a row each with the episode's own cover,
//! title, description, date and length, and a button that plays it.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, ElementId, Entity, FontWeight, MouseButton, MouseDownEvent, Pixels, Point, SharedString,
    Window, div,
};
use i18n::t;
use music::{EpisodeProgress, Track};
use state::Sonora;
use ui::{
    ActiveTheme as _, Artwork, Button, Deck, Glowing as _, Label, Metrics, Popup, TableSource,
    TableState, Text, runtime,
};

use crate::shared::hero::release_date_label;
use crate::shared::tracks::{TrackSource, TrackTable as _};

/// How many lines of an episode's description its row shows.
const DESCRIPTION_LINES: usize = 2;
/// How large an episode's cover stands beside it, as a share of a card's cover.
const COVER_SHARE: f32 = 0.6;
/// How a 16:9 picture's width stands to its height.
const WIDE: f32 = 16. / 9.;
/// How wide the bar under an episode left part way stands, as a share of a card's cover.
const BAR_SHARE: f32 = 0.5;
/// How thick that bar is, a local detail that does not scale.
const BAR: Pixels = gpui::px(3.);

type Press = Rc<dyn Fn(&mut App)>;
type MenuPress = Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>;

/// Every episode the table keeps, in its order, drawn only while in view.
#[derive(IntoElement)]
pub(crate) struct EpisodeList {
    table: Entity<TableState<TrackSource>>,
}

impl EpisodeList {
    pub(crate) fn new(table: &Entity<TableState<TrackSource>>) -> Self {
        Self {
            table: table.clone(),
        }
    }

    /// The height every row of the list stands at.
    pub(crate) fn height(metrics: &Metrics) -> Pixels {
        metrics.cover * COVER_SHARE + metrics.pad * 4.
    }

    fn row(cx: &App) -> Pixels {
        Self::height(&cx.theme().metrics)
    }
}

impl RenderOnce for EpisodeList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let resumes = Sonora::global(cx).resumes.clone();
        cx.defer(move |cx| resumes.update(cx, |resumes, cx| resumes.want(cx)));
        let count = self.table.read(cx).delegate().row_count();
        let row = Self::row(cx);
        let table = self.table;
        // where a menu was opened and the episodes it acts on, kept by their ids so a reload
        // that moves the rows leaves the menu on the same episodes
        let menu = window.use_keyed_state("episodes-menu", cx, |_, _| {
            None::<(Point<Pixels>, Vec<music::TrackId>)>
        });
        let popup = menu.read(cx).clone().and_then(|(at, ids)| {
            let source = table.read(cx).delegate().source();
            // Resolve against the full source but keep the selection's displayed order.
            let mut positions = HashMap::with_capacity(ids.len());
            for (at, id) in ids.iter().enumerate() {
                positions.insert(id, at);
            }
            let mut resolved = vec![None; ids.len()];
            for row in 0..source.rows(cx) {
                if let Some(id) = source.peek(row, cx).and_then(|track| track.id.as_ref())
                    && let Some(at) = positions.remove(id)
                {
                    resolved[at] = Some(row);
                    if positions.is_empty() {
                        break;
                    }
                }
            }
            let rows: Vec<_> = resolved.into_iter().flatten().collect();
            if rows.is_empty() {
                return None;
            }
            let open = source.context_menu(&rows, &[], cx)?;
            let closed = menu.clone();
            Some(Popup::new(at, open).on_close(move |_, _, cx| {
                closed.update(cx, |menu, cx| {
                    *menu = None;
                    cx.notify();
                });
            }))
        });

        div()
            .id("episodes")
            .role(Role::List)
            .aria_label(t!("episodes-title"))
            .child(
                Deck::new("episodes-deck")
                    .rows(std::iter::repeat_n(row, count))
                    .draw(move |display, _, cx| {
                        let (track, playing, at, picked, caret) = {
                            let state = table.read(cx);
                            let delegate = state.delegate();
                            let source = delegate.source();
                            let at = delegate.row(display);
                            // every picked episode shows picked, as the table's own rows do,
                            // and the caret alone is what a screen reader follows
                            let picked = delegate.picked();
                            let caret = delegate.selected() == Some(at);
                            let picked = match picked.contains(&at) {
                                true => picked,
                                false => Vec::new(),
                            };
                            (
                                source.at(at, cx),
                                source.now_playing(at, cx),
                                at,
                                picked,
                                caret,
                            )
                        };
                        let Some(track) = track else {
                            return div().into_any_element();
                        };
                        let progress = track
                            .provider_id()
                            .and_then(|id| Sonora::global(cx).resumes.read(cx).progress(id, cx));
                        let pressed = table.clone();
                        let opened = table.clone();
                        let menu = menu.clone();
                        let selected = !picked.is_empty();
                        // a menu on a picked episode acts on the whole pick, as in a table
                        let rows = match selected {
                            true => picked,
                            false => vec![at],
                        };
                        EpisodeRow::new(track, display, count)
                            .playing(playing)
                            .selected(selected)
                            .caret(caret)
                            .progress(progress)
                            .on_play(move |cx| pressed.play_or_toggle(display, cx))
                            .on_menu(move |position, _, cx| {
                                let ids = {
                                    let state = opened.read(cx);
                                    let source = state.delegate().source();
                                    source.context_menu_will_open(&rows, cx);
                                    rows.iter()
                                        .filter_map(|row| source.peek(*row, cx)?.id.clone())
                                        .collect()
                                };
                                menu.update(cx, |menu, cx| {
                                    *menu = Some((position, ids));
                                    cx.notify();
                                });
                            })
                            .into_any_element()
                    }),
            )
            .children(popup)
    }
}

/// One episode of a podcast's list.
#[derive(IntoElement)]
pub(crate) struct EpisodeRow {
    track: Track,
    position: usize,
    size: usize,
    /// `Some(true)` while the episode plays, `Some(false)` while it is the paused one.
    playing: Option<bool>,
    /// Whether the episode is among those the page has picked.
    selected: bool,
    /// Whether the keyboard caret of the page stands on the episode, which is the one a screen
    /// reader follows.
    caret: bool,
    progress: Option<EpisodeProgress>,
    on_play: Option<Press>,
    on_menu: Option<MenuPress>,
}

impl EpisodeRow {
    pub(crate) fn new(track: Track, position: usize, size: usize) -> Self {
        Self {
            track,
            position,
            size,
            playing: None,
            selected: false,
            caret: false,
            progress: None,
            on_play: None,
            on_menu: None,
        }
    }

    pub(crate) fn playing(mut self, playing: Option<bool>) -> Self {
        self.playing = playing;
        self
    }

    /// How far the listener got, which turns the length into the time left and draws a bar.
    pub(crate) fn progress(mut self, progress: Option<EpisodeProgress>) -> Self {
        self.progress = progress;
        self
    }

    pub(crate) fn on_play(mut self, on_play: impl Fn(&mut App) + 'static) -> Self {
        self.on_play = Some(Rc::new(on_play));
        self
    }

    pub(crate) fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub(crate) fn caret(mut self, caret: bool) -> Self {
        self.caret = caret;
        self
    }

    /// Opens the episode's menu at the pointer on a right click.
    pub(crate) fn on_menu(
        mut self,
        on_menu: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_menu = Some(Rc::new(on_menu));
        self
    }
}

impl RenderOnce for EpisodeRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let track = self.track;
        let current = self.playing.is_some();
        let title = SharedString::from(track.name.clone());
        let description = track.meta.description.clone().unwrap_or_default();
        let mut meta = Vec::new();
        if let Some(date) = track.release_date {
            meta.push(release_date_label(date));
        }
        let total = track.duration;
        let left = match self.progress {
            Some(EpisodeProgress::At(at)) if !total.is_zero() && at < total => Some(at),
            _ => None,
        };
        match (self.progress, left) {
            (_, Some(at)) => {
                let left = runtime(total - at);
                meta.push(t!("episode-left", left = left.as_ref()));
            }
            (Some(EpisodeProgress::Finished), _) => meta.push(t!("episode-heard")),
            _ if !total.is_zero() => meta.push(runtime(total)),
            _ => {}
        }
        let meta = meta.join(" · ");
        let heard = left.map(|at| at.as_secs_f32() / total.as_secs_f32());
        let thumb = theme.metrics.cover * COVER_SHARE;
        let wide = track.meta.wide_cover.clone();
        let key = track
            .id
            .as_ref()
            .map_or_else(|| self.position.to_string(), ToString::to_string);
        let pressed = self.on_play.clone();
        let button = self.on_play.map(|press| {
            Button::new(ElementId::from(SharedString::from(format!(
                "episode-play-{key}"
            ))))
            .ghost()
            .icon(match self.playing {
                Some(true) => "icons/pause.svg",
                _ => "icons/play.svg",
            })
            .tooltip(match self.playing {
                Some(true) => "play-pause",
                _ => "play-resume",
            })
            .on_click(move |_, _, cx| press(cx))
        });

        div()
            .id(ElementId::from(SharedString::from(format!(
                "episode-{key}"
            ))))
            .role(Role::ListItem)
            .aria_label(title.clone())
            .aria_description(SharedString::from(description.clone()))
            .aria_position_in_set(self.position + 1)
            .aria_size_of_set(self.size)
            .flex()
            .items_center()
            .gap_4()
            .h(EpisodeList::row(cx))
            .px_2()
            .py(theme.metrics.pad * 2.)
            .border_b_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .cursor_pointer()
            .glow(theme.secondary, window, cx)
            .when(self.selected, |this| this.bg(theme.secondary))
            .when(self.caret, |this| this.aria_active_descendant())
            .when_some(pressed, |this, press| {
                this.on_click(move |_, _, cx| press(cx))
            })
            .when_some(self.on_menu, |this, open| {
                this.on_mouse_down(
                    MouseButton::Right,
                    move |event: &MouseDownEvent, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        open(event.position, window, cx);
                    },
                )
            })
            .child(match wide {
                Some(wide) => Artwork::new(Some(wide)).size(thumb * WIDE).wide(thumb),
                None => Artwork::new(track.cover.as_deref().map(str::to_owned)).size(thumb),
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        Label::new(title)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(match current {
                                true => theme.primary,
                                false => theme.foreground,
                            })
                            .truncate(),
                    )
                    .when(!description.is_empty(), |this| {
                        this.child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .line_clamp(DESCRIPTION_LINES)
                                .text_ellipsis()
                                .text_size(theme.text(Text::Small))
                                .text_color(theme.muted_foreground)
                                .child(description),
                        )
                    })
                    .when(!meta.is_empty(), |this| {
                        this.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    Label::new(meta)
                                        .text_size(theme.text(Text::Small))
                                        .text_color(theme.muted_foreground),
                                )
                                .when_some(heard, |this, heard| {
                                    this.child(
                                        div()
                                            .w(theme.metrics.cover * BAR_SHARE)
                                            .h(BAR)
                                            .rounded_full()
                                            .bg(theme.muted_foreground.opacity(0.3))
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(gpui::relative(heard.clamp(0., 1.)))
                                                    .rounded_full()
                                                    .bg(theme.foreground),
                                            ),
                                    )
                                }),
                        )
                    }),
            )
            .children(button)
    }
}
