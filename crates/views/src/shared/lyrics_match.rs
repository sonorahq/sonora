use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, Context, Entity, FocusHandle, Global, Render, SharedString, Window, div};
use i18n::t;
use music::LyricsHit;
use state::{Lyrics, LyricsSearch, Sonora};
use ui::{
    ActiveTheme as _, Button, Dismiss, FORM_CONTEXT, Form, Input, Modal, NextField, Submit, Text,
};

/// The dialog that searches lyrics under a title and artist the user types, for a song whose
/// own names find nothing, and keeps the result picked as that song's lyrics.
pub(crate) struct LyricsMatcher {
    lyrics: Entity<Lyrics>,
    title: Entity<Input>,
    artist: Entity<Input>,
    /// The track the dialog is open for, `None` while it is closed.
    track: Option<String>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
}

struct Installed(Entity<LyricsMatcher>);

impl Global for Installed {}

impl LyricsMatcher {
    pub fn entity(cx: &mut App) -> Entity<Self> {
        if cx.try_global::<Installed>().is_none() {
            let lyrics = Sonora::global(cx).lyrics.clone();
            let matcher = cx.new(|cx| {
                cx.observe(&lyrics, |this: &mut Self, lyrics, cx| {
                    // The song moved on, so what the dialog would pick no longer fits it.
                    if this.track.is_some() && this.track.as_deref() != lyrics.read(cx).following()
                    {
                        this.track = None;
                    }
                    cx.notify();
                })
                .detach();
                Self {
                    lyrics,
                    title: cx.new(|cx| Input::new("lyrics-match-song", cx)),
                    artist: cx.new(|cx| Input::new("lyrics-match-artist", cx)),
                    track: None,
                    focus: cx.focus_handle(),
                    restore: None,
                }
            });
            cx.set_global(Installed(matcher));
        }
        cx.global::<Installed>().0.clone()
    }

    /// Opens the dialog for the song on show, its fields filled with the song's own names.
    pub fn open(window: &mut Window, cx: &mut App) {
        let matcher = Self::entity(cx);
        matcher.update(cx, |this, cx| this.show(window, cx));
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.lyrics.read(cx).following().map(str::to_owned) else {
            return;
        };
        let playback = Sonora::global(cx).playback.clone();
        let Some(track) = playback.read(cx).shown_track(cx) else {
            return;
        };
        self.title
            .update(cx, |input, cx| input.set_text(track.name.clone(), cx));
        self.artist
            .update(cx, |input, cx| input.set_text(track.artists.clone(), cx));
        self.track = Some(id);
        self.restore = window.focused(cx);
        self.title.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.track = None;
        if let Some(focus) = self.restore.take() {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let title = self.title.read(cx).text().to_owned();
        let artist = self.artist.read(cx).text().to_owned();
        self.lyrics
            .update(cx, |lyrics, cx| lyrics.search(&title, &artist, cx));
    }

    fn adopt(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.lyrics.update(cx, |lyrics, cx| lyrics.adopt(index, cx));
        self.close(window, cx);
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lyrics.update(cx, |lyrics, cx| lyrics.unmatch(cx));
        self.close(window, cx);
    }

    fn form(&self, cx: &Context<Self>) -> Form {
        Form::new("lyrics-match-form").row([
            ui::Field::new(&self.title, cx).label(t!("lyrics-match-song")),
            ui::Field::new(&self.artist, cx).label(t!("lyrics-match-artist")),
        ])
    }

    /// Where the search stands, or the results to pick from once it is back.
    fn results(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let lyrics = self.lyrics.read(cx);
        let note = |id: &'static str, role: Role, text: SharedString| {
            div()
                .id(id)
                .role(role)
                .aria_label(text.clone())
                .text_size(theme.text(Text::Small))
                .text_color(theme.muted_foreground)
                .child(text)
                .into_any_element()
        };
        let found = lyrics.found();
        match lyrics.search_state() {
            LyricsSearch::Idle => div().into_any_element(),
            LyricsSearch::Searching => note(
                "lyrics-match-searching",
                Role::Status,
                t!("lyrics-match-searching"),
            ),
            LyricsSearch::Failed(reason) => {
                let reason = SharedString::from(reason.clone());
                div()
                    .id("lyrics-match-trouble")
                    .role(Role::Alert)
                    .aria_label(reason.clone())
                    .text_size(theme.text(Text::Small))
                    .text_color(theme.danger)
                    .child(reason)
                    .into_any_element()
            }
            LyricsSearch::Done if found.is_empty() => {
                note("lyrics-match-none", Role::Status, t!("lyrics-match-none"))
            }
            LyricsSearch::Done => {
                let size = found.len();
                div()
                    .id("lyrics-match-results")
                    .role(Role::List)
                    .aria_label(t!("lyrics-match-results"))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(found.iter().enumerate().map(|(index, hit)| {
                        let stable = stable_id(hit);
                        div()
                            .id(("lyrics-match-row", stable))
                            .role(Role::ListItem)
                            .aria_position_in_set(index + 1)
                            .aria_size_of_set(size)
                            .child(
                                Button::new(("lyrics-match-pick", stable))
                                    .ghost()
                                    .w_full()
                                    .label(SharedString::from(match hit.artist.is_empty() {
                                        true => hit.title.clone(),
                                        false => format!("{} · {}", hit.title, hit.artist),
                                    }))
                                    .detail(t!(
                                        "lyrics-match-kind",
                                        kind = kind(hit),
                                        source = hit.source
                                    ))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.adopt(index, window, cx)
                                    })),
                            )
                    }))
                    .into_any_element()
            }
        }
    }

    /// Puts the caret in the title field, for a Tab pressed while the dialog itself holds the
    /// focus.
    fn focus_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.title.update(cx, |input, cx| input.focus(window, cx));
    }
}

impl Render for LyricsMatcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.track.is_none() {
            if let Some(focus) = self.restore.take() {
                window.focus(&focus, cx);
            }
            return div().into_any_element();
        }
        let theme = *cx.theme();
        let lyrics = self.lyrics.read(cx);
        let matched = lyrics.matched();
        let searching = *lyrics.search_state() == LyricsSearch::Searching;
        let detail = Sonora::global(cx)
            .playback
            .read(cx)
            .shown_track(cx)
            .map(|track| SharedString::from(track.name));

        div()
            .absolute()
            .inset_0()
            .key_context(FORM_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                cx.stop_propagation();
                this.close(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Submit, _, cx| {
                cx.stop_propagation();
                this.search(cx);
            }))
            .on_action(cx.listener(|this, _: &NextField, window, cx| {
                cx.stop_propagation();
                this.focus_first(window, cx);
            }))
            .child(
                Modal::new("lyrics-matcher", t!("lyrics-match-title"))
                    .w(theme.metrics.cover * 3.2)
                    .h(theme.metrics.cover * 3.6)
                    .when_some(detail, |modal, detail| modal.detail(detail))
                    .child(self.form(cx))
                    .child(self.results(cx))
                    .when(matched, |modal| {
                        modal.action(
                            Button::new("reset-lyrics-match")
                                .ghost()
                                .label(t!("lyrics-match-reset"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.reset(window, cx)),
                                ),
                        )
                    })
                    .action(
                        Button::new("cancel-lyrics-match")
                            .ghost()
                            .label(t!("common-cancel"))
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    )
                    .action(
                        Button::new("search-lyrics-match")
                            .primary()
                            .label(t!("common-search"))
                            .disabled(searching)
                            .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
                    )
                    .on_dismiss(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .into_any_element()
    }
}

/// What kind of sheet a result is, as the `$kind` selector of `lyrics-match-kind`.
fn kind(hit: &LyricsHit) -> &'static str {
    match (hit.lyrics.worded(), hit.lyrics.synced()) {
        (true, _) => "worded",
        (false, true) => "synced",
        (false, false) => "plain",
    }
}

/// An id for a result that stays the same across frames and searches, from what tells the
/// results apart.
fn stable_id(hit: &LyricsHit) -> usize {
    let mut hasher = DefaultHasher::new();
    hit.source.hash(&mut hasher);
    hit.title.hash(&mut hasher);
    hit.artist.hash(&mut hasher);
    hit.album.hash(&mut hasher);
    hit.duration.hash(&mut hasher);
    hit.lyrics.worded().hash(&mut hasher);
    hit.lyrics.span().hash(&mut hasher);
    hasher.finish() as usize
}
