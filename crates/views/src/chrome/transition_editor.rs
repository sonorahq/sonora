use gpui::prelude::*;
use gpui::{
    App, Context, Div, ElementId, Entity, Hsla, ScrollHandle, SharedString, Window, div, rgb,
};
use i18n::t;
use music::Track;
use music::mixing::{Bars, DraftPreset, TrackAnalysis, TransitionDraft};
use state::Detail;
use ui::{
    ActiveTheme as _, Badge, Button, Label, Scrollbar, Scroller, Switch, Text, WaveEdit, WaveLane,
    WavePlot, WavePlotState,
};

/// The same transition editor view in the sidebar and in the full workspace sheet.
pub(crate) struct TransitionEditorView {
    detail: Entity<Detail>,
    plot: WavePlotState,
    scrollbar: Entity<Scrollbar>,
}

impl TransitionEditorView {
    pub(crate) fn new(detail: Entity<Detail>, cx: &mut Context<Self>) -> Self {
        cx.observe(&detail, |_, _, cx| cx.notify()).detach();
        let id = cx.entity_id();
        Self {
            detail,
            plot: WavePlotState::new(cx),
            scrollbar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id)),
        }
    }

    pub(crate) fn opened(&self, cx: &App) -> bool {
        self.detail.read(cx).transition_editor().is_some()
    }

    pub(crate) fn close(&self, cx: &mut App) {
        self.detail.update(cx, Detail::close_transition);
    }

    pub(crate) fn expanded(&self, cx: &App) -> bool {
        self.detail
            .read(cx)
            .transition_editor()
            .is_some_and(|editor| editor.expanded())
    }
}

impl Render for TransitionEditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let metrics = theme.metrics;
        let Some(editor) = self.detail.read(cx).transition_editor() else {
            return div();
        };
        let busy = editor.busy();
        let current = self.detail.read(cx).transition_current();
        let expanded = editor.expanded();
        let full = !super::SidebarRight::available(window);
        let [a, b] = editor.tracks();
        let heading = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(metrics.pad / 2.)
            .p(metrics.pad)
            .child(
                Label::new(t!("playlist-transition-edit"))
                    .title()
                    .heading("transition-title", 2),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .when(!full, |this| {
                        this.child(
                            Button::new("transition-expand")
                                .icon(if expanded {
                                    "icons/minimize.svg"
                                } else {
                                    "icons/maximize.svg"
                                })
                                .tooltip(if expanded {
                                    "playlist-transition-collapse"
                                } else {
                                    "playlist-transition-expand"
                                })
                                .small()
                                .expanded(expanded)
                                .on_click({
                                    let detail = self.detail.clone();
                                    move |_, _, cx| {
                                        detail.update(cx, Detail::toggle_transition_expanded)
                                    }
                                }),
                        )
                    })
                    .child(
                        Button::new("transition-close")
                            .icon("icons/x.svg")
                            .tooltip("playlist-transition-close")
                            .small()
                            .disabled(busy && editor.analysis().is_some())
                            .on_click({
                                let detail = self.detail.clone();
                                move |_, _, cx| detail.update(cx, Detail::close_transition)
                            }),
                    ),
            );

        let mut content = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(metrics.pad)
            .p(metrics.pad)
            .pb(metrics.control * 2.);
        if let (Some(analysis), Some(draft)) = (editor.analysis(), editor.draft()) {
            let [analysis_a, analysis_b] = &analysis.tracks;
            let duration = analysis_a.bars_ms(draft.bars);
            let edge = duration.clamp(2_000, 8_000);
            let span = edge.saturating_mul(2).saturating_add(duration);
            let plot = WavePlot::new(
                "transition-wave",
                &self.plot,
                t!("playlist-transition-wave"),
            )
            .waves(
                [
                    lane(analysis_a, draft.start_a_ms, edge, span),
                    lane(analysis_b, draft.start_b_ms, edge, span),
                ],
                [
                    edge as f32 / span as f32,
                    edge.saturating_add(duration) as f32 / span as f32,
                ],
                span,
            )
            .at(
                draft.start_b_ms,
                analysis_b.waveform.duration_ms().saturating_sub(duration),
            )
            .when(!busy, |plot| {
                plot.on_edit({
                    let detail = self.detail.clone();
                    move |edit, _, cx| {
                        detail.update(cx, |detail, cx| match edit {
                            WaveEdit::DragTo(at) => detail.drag_transition(at, cx),
                            WaveEdit::Step { forward, bar } => {
                                detail.step_transition(forward, bar, cx)
                            }
                        })
                    }
                })
            });
            content = content
                .child(track_heading(
                    "transition-outgoing",
                    t!("playlist-transition-outgoing"),
                    a,
                    analysis_a,
                    cx,
                ))
                .child(plot)
                .child(
                    controls(
                        "transition-bars",
                        t!("playlist-transition-bars", count = draft.bars as u32),
                        cx,
                    )
                    .children(Bars::ALL.into_iter().map(|bars| {
                        let detail = self.detail.clone();
                        let count = bars as u32;
                        Button::new(("transition-bar", count as usize))
                            .small()
                            .outline()
                            .label(t!("playlist-transition-bar-choice", count = count))
                            .name(t!("playlist-transition-bars", count = count))
                            .toggled(draft.bars == bars)
                            .selected(draft.bars == bars)
                            .disabled(busy)
                            .on_click(move |_, _, cx| {
                                detail.update(cx, |detail, cx| detail.transition_bars(bars, cx))
                            })
                    })),
                )
                .child(track_heading(
                    "transition-incoming",
                    t!("playlist-transition-incoming"),
                    b,
                    analysis_b,
                    cx,
                ))
                .child(presets(&self.detail, draft, busy, cx))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            Label::new(t!("playlist-transition-beatmatch"))
                                .spoken("transition-beatmatch-label"),
                        )
                        .child(
                            Switch::new("transition-beatmatch", draft.beatmatch)
                                .name(t!("playlist-transition-beatmatch"))
                                .disabled(busy)
                                .on_click({
                                    let detail = self.detail.clone();
                                    move |_, _, cx| detail.update(cx, Detail::transition_beatmatch)
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(metrics.pad / 2.)
                        .child(
                            Button::new("transition-try")
                                .outline()
                                .label(t!("playlist-transition-try"))
                                .disabled(!current || !editor.can_try())
                                .on_click({
                                    let detail = self.detail.clone();
                                    move |_, _, cx| {
                                        detail.update(cx, |detail, cx| detail.try_transition(cx))
                                    }
                                }),
                        )
                        .child(
                            Button::new("transition-save")
                                .primary()
                                .label(t!("common-save"))
                                .disabled(!current || !editor.can_save())
                                .on_click({
                                    let detail = self.detail.clone();
                                    move |_, _, cx| detail.update(cx, Detail::save_transition)
                                }),
                        ),
                );
        } else {
            content = content.child(
                Label::new(if busy {
                    t!("playlist-transition-loading")
                } else {
                    t!("playlist-transition-load-failed")
                })
                .status("transition-status"),
            );
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .child(heading)
            .child(
                Scroller::new("transition-scroll", &self.scrollbar)
                    .flex_1()
                    .min_h_0()
                    .child(content),
            )
    }
}

/// Shows the song, its measured tempo and the service's key badge.
fn track_heading(
    id: &'static str,
    lane: SharedString,
    track: &Track,
    analysis: &TrackAnalysis,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(theme.metrics.pad / 3.)
        .child(
            Label::new(lane)
                .spoken((ElementId::from(id), "lane"))
                .text_size(theme.text(Text::Small))
                .text_color(theme.muted_foreground),
        )
        .child(
            Label::new(track.name.clone())
                .title()
                .heading((ElementId::from(id), "title"), 3)
                .truncate(),
        )
        .child(
            Label::new(track.artists.to_string())
                .spoken((ElementId::from(id), "artists"))
                .truncate()
                .text_size(theme.text(Text::Small)),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(theme.metrics.pad / 2.)
                .child(
                    Label::new(t!(
                        "playlist-transition-bpm",
                        bpm = analysis.bpm.round() as u32
                    ))
                    .spoken((ElementId::from(id), "tempo"))
                    .text_size(theme.text(Text::Small)),
                )
                .when_some(
                    analysis
                        .key
                        .as_ref()
                        .filter(|key| !key.name.is_empty() || !key.camelot.is_empty()),
                    |this, key| {
                        let label = if key.camelot.is_empty() {
                            &key.name
                        } else {
                            &key.camelot
                        };
                        let color = key
                            .color
                            .map(|[r, g, b]| Hsla::from(rgb(u32::from_be_bytes([0, r, g, b]))));
                        this.child(
                            div()
                                .id((ElementId::from(id), "key"))
                                .role(gpui::accesskit::Role::Label)
                                .aria_value(label.clone())
                                .child(Badge::text(label.clone()).when_some(
                                    color,
                                    |badge, color| {
                                        let text = if (theme.background.l - color.l).abs()
                                            > (theme.foreground.l - color.l).abs()
                                        {
                                            theme.background
                                        } else {
                                            theme.foreground
                                        };
                                        badge.bg(color).text_color(text)
                                    },
                                )),
                        )
                    },
                ),
        )
}

fn controls(id: &'static str, label: SharedString, cx: &App) -> Div {
    let metrics = cx.theme().metrics;
    div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(metrics.pad / 2.)
        .child(Label::new(label).spoken(id).mr(metrics.pad / 2.))
}

fn presets(detail: &Entity<Detail>, draft: TransitionDraft, busy: bool, cx: &App) -> Div {
    controls("transition-presets", t!("playlist-transition-preset"), cx).children(
        [
            (DraftPreset::Auto, "automatic", t!("playlist-mix-auto")),
            (DraftPreset::Fade, "fade", t!("playlist-mix-preset-fade")),
            (DraftPreset::Cut, "cut", t!("playlist-mix-preset-cut")),
        ]
        .map(|(preset, id, label)| {
            let detail = detail.clone();
            Button::new((ElementId::from("transition-preset"), id))
                .small()
                .outline()
                .label(label)
                .toggled(draft.preset == preset)
                .selected(draft.preset == preset)
                .disabled(busy)
                .on_click(move |_, _, cx| {
                    detail.update(cx, |detail, cx| detail.transition_preset(preset, cx))
                })
        }),
    )
}

/// Resamples only the visible stretch, keeping its largest peak in each band and bin.
fn lane(track: &TrackAnalysis, at: u32, edge: u32, span: u32) -> WaveLane {
    let first = i64::from(at) - i64::from(edge);
    let period = track.waveform.period_ms.max(1);
    let bins = (span / period).clamp(2, 512);
    let sample = |bin| first + i64::from(span) * i64::from(bin) / i64::from(bins - 1);
    let index = |time| (time / i64::from(period)) as usize;
    let peaks = (0..bins)
        .map(|bin| {
            let from = sample(bin);
            let to = sample(bin + 1);
            if to < 0 {
                return [0; 3];
            }
            let start = index(from.max(0)).min(track.waveform.bands[0].len());
            let end = (index(to) + 1).min(track.waveform.bands[0].len());
            std::array::from_fn(|band| {
                track.waveform.bands[band][start..end]
                    .iter()
                    .copied()
                    .max()
                    .unwrap_or(0)
            })
        })
        .collect();
    let downbeats = track
        .beats
        .iter()
        .filter(|beat| beat.downbeat)
        .filter_map(|beat| {
            let offset = i64::from(beat.at_ms) - first;
            (0..=i64::from(span))
                .contains(&offset)
                .then_some(offset as f32 / span as f32)
        })
        .collect();
    WaveLane { peaks, downbeats }
}
