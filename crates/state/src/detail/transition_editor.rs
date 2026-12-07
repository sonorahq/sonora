use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Context, Task};
use music::features::TransitionEditing;
use music::mixing::{
    Bars, DraftPreset, Transition, TransitionAnalysis, TransitionDraft, TransitionPair,
};
use music::{ItemId, Playlist, Track};
use tokio::task::AbortHandle;

use crate::{Io, Origin, Outcome, Shelf, Sonora, Toasts, join};

use super::{Collection, Detail};

/// The selected pair and the editable state of its temporary right panel.
pub struct TransitionEditor {
    pair: TransitionPair,
    tracks: [Track; 2],
    analysis: Option<Arc<TransitionAnalysis>>,
    saved: Option<TransitionDraft>,
    draft: Option<TransitionDraft>,
    expanded: bool,
    /// Set while this editor's save runs; the save itself is held by `Detail`.
    saving: bool,
    busy: Option<Task<()>>,
    request: Option<AbortHandle>,
}

impl Drop for TransitionEditor {
    fn drop(&mut self) {
        if let Some(request) = self.request.take() {
            request.abort();
        }
    }
}

impl TransitionEditor {
    pub fn tracks(&self) -> &[Track; 2] {
        &self.tracks
    }

    pub fn analysis(&self) -> Option<&TransitionAnalysis> {
        self.analysis.as_deref()
    }

    pub fn draft(&self) -> Option<TransitionDraft> {
        self.draft
    }

    pub fn expanded(&self) -> bool {
        self.expanded
    }

    pub fn busy(&self) -> bool {
        self.busy.is_some() || self.saving
    }

    /// A preview plays the saved recipe, so an edited draft must be saved first.
    pub fn can_try(&self) -> bool {
        !self.busy() && self.draft.is_some() && self.draft == self.saved
    }

    /// Automatic only changes anything if a custom recipe exists.
    pub fn can_save(&self) -> bool {
        if self.busy() || self.draft == self.saved {
            return false;
        }
        match (self.draft, self.saved, self.analysis()) {
            (Some(draft), Some(saved), Some(analysis)) => match draft.preset {
                DraftPreset::Auto => saved.preset != DraftPreset::Auto,
                _ => draft.fits(&analysis.tracks),
            },
            _ => false,
        }
    }
}

impl Detail {
    pub fn transition_editor(&self) -> Option<&TransitionEditor> {
        self.transition_editor.as_ref()
    }

    /// Saving and trying require the editor and the playlist page to agree on the revision.
    pub fn transition_current(&self) -> bool {
        self.transition_editor().is_some_and(|editor| {
            self.mix_transition(editor.pair.outgoing).is_some()
                && self.playlist_mix().and_then(|mix| mix.revision.as_ref())
                    == Some(&editor.pair.revision)
        })
    }

    /// Only a current mix on an editable playlist can expose an editor.
    pub fn can_edit_transition(&self, outgoing: u32, cx: &App) -> bool {
        self.playlist().is_some_and(Playlist::takes_tracks)
            && self.playlist_mix().is_some_and(|mix| mix.allows_custom)
            && matches!(
                self.mix_transition(outgoing),
                Some(Transition::Auto(_) | Transition::Custom { .. })
            )
            && self.id().is_some_and(|id| {
                self.session
                    .read(cx)
                    .features_of(Shelf::of(id))
                    .has::<dyn TransitionEditing>()
            })
    }

    /// Opens the adjacent pair by playlist occurrence, never by a song ID.
    pub fn open_transition(&mut self, outgoing: u32, cx: &mut Context<Self>) {
        if !self.can_edit_transition(outgoing, cx)
            || self.transition_editor().is_some_and(|editor| {
                editor.pair.outgoing == outgoing || (editor.busy() && editor.analysis().is_some())
            })
        {
            return;
        }
        self.analyze_transition(outgoing, false, None, cx);
    }

    /// Reads the pair again when the loaded mix has moved past the editor's revision, keeping
    /// an unsaved draft, or closes the editor when the pair can no longer be edited.
    pub(super) fn refresh_transition(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.playlist_mix().and_then(|mix| mix.revision.clone()) else {
            return;
        };
        let Some(editor) = self
            .transition_editor()
            .filter(|editor| !editor.busy() && editor.pair.revision != current)
        else {
            return;
        };
        let (outgoing, expanded) = (editor.pair.outgoing, editor.expanded);
        let songs = editor.tracks.clone().map(|track| track.id);
        // A draft belongs to its two songs, not to the position a reorder gives others.
        let pending = editor
            .draft
            .filter(|draft| Some(*draft) != editor.saved)
            .filter(|_| {
                self.transition_target(outgoing)
                    .is_some_and(|(_, _, index)| {
                        self.tracks[index].id == songs[0] && self.tracks[index + 1].id == songs[1]
                    })
            });
        self.transition_editor = None;
        if self.can_edit_transition(outgoing, cx) {
            self.analyze_transition(outgoing, expanded, pending, cx);
        } else {
            cx.notify();
        }
    }

    fn analyze_transition(
        &mut self,
        outgoing: u32,
        expanded: bool,
        pending: Option<TransitionDraft>,
        cx: &mut Context<Self>,
    ) {
        let Some((id, revision, index)) = self.transition_target(outgoing) else {
            return;
        };
        let Some(editing) = self.transition_feature(&id, cx) else {
            return;
        };
        let pair = TransitionPair { outgoing, revision };
        let request = Io::global(cx).spawn({
            let pair = pair.clone();
            async move { editing.analysis(id.as_str(), &pair).await }
        });
        let abort = request.abort_handle();
        let busy = cx.spawn(async move |this, cx| {
            let loaded = join(request).await;
            this.update(cx, |this, cx| {
                let Some(editor) = this.transition_editor.as_mut() else {
                    return;
                };
                editor.busy = None;
                editor.request = None;
                match loaded {
                    Ok(analysis) => {
                        editor.saved = Some(analysis.initial);
                        editor.draft = pending
                            .filter(|draft| {
                                draft.preset == DraftPreset::Auto || draft.fits(&analysis.tracks)
                            })
                            .or(editor.saved);
                        editor.analysis = Some(Arc::new(analysis));
                        // The playlist may have moved on while this pair was read.
                        this.refresh_transition(cx);
                    }
                    Err(error) => {
                        this.transition_editor = None;
                        log::warn!("detail: cannot load transition analysis: {error:#}");
                        Toasts::show(Outcome::Failed, "playlist-transition-load-failed", cx);
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.transition_editor = Some(TransitionEditor {
            pair,
            tracks: [self.tracks[index].clone(), self.tracks[index + 1].clone()],
            analysis: None,
            saved: None,
            draft: None,
            expanded,
            // An editor reopened during a save waits for that save before its own.
            saving: self.transition_save.is_some(),
            busy: Some(busy),
            request: Some(abort),
        });
        cx.notify();
    }

    pub fn close_transition(&mut self, cx: &mut Context<Self>) {
        if self.transition_editor.take().is_some() {
            cx.notify();
        }
    }

    pub fn toggle_transition_expanded(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.transition_editor.as_mut() {
            editor.expanded = !editor.expanded;
            cx.notify();
        }
    }

    pub fn transition_preset(&mut self, preset: DraftPreset, cx: &mut Context<Self>) {
        let saved = self.transition_editor().and_then(|editor| editor.saved);
        self.edit_transition(
            |draft, _| {
                if let Some(saved) =
                    saved.filter(|saved| preset == DraftPreset::Auto && saved.preset == preset)
                {
                    *draft = saved;
                } else {
                    draft.preset = preset;
                }
            },
            cx,
        );
    }

    pub fn transition_bars(&mut self, bars: Bars, cx: &mut Context<Self>) {
        self.edit_transition(
            |draft, [a, b]| {
                if draft.bars == bars {
                    return;
                }
                draft.bars = bars;
                let duration = a.bars_ms(bars);
                draft.start_a_ms = a.last_start(duration);
                draft.start_b_ms =
                    b.snap_start(i64::from(draft.start_b_ms), duration, draft.beatmatch);
                customize(draft);
            },
            cx,
        );
    }

    pub fn transition_beatmatch(&mut self, cx: &mut Context<Self>) {
        self.edit_transition(
            |draft, [a, b]| {
                draft.beatmatch = !draft.beatmatch;
                if draft.beatmatch {
                    draft.start_b_ms =
                        b.snap_start(i64::from(draft.start_b_ms), a.bars_ms(draft.bars), true);
                }
                customize(draft);
            },
            cx,
        );
    }

    pub fn drag_transition(&mut self, start_ms: i64, cx: &mut Context<Self>) {
        self.edit_transition(
            |draft, [a, b]| {
                let snapped = b.snap_start(start_ms, a.bars_ms(draft.bars), draft.beatmatch);
                if snapped != draft.start_b_ms {
                    draft.start_b_ms = snapped;
                    customize(draft);
                }
            },
            cx,
        );
    }

    pub fn step_transition(&mut self, forward: bool, bar: bool, cx: &mut Context<Self>) {
        self.edit_transition(
            |draft, [a, b]| {
                let duration = a.bars_ms(draft.bars);
                let next = b.step_start(draft.start_b_ms, duration, forward, bar);
                let next = if draft.beatmatch {
                    next
                } else {
                    b.snap_start(i64::from(next), duration, false)
                };
                if next != draft.start_b_ms {
                    draft.start_b_ms = next;
                    customize(draft);
                }
            },
            cx,
        );
    }

    /// Saves an edited recipe, and refreshes the playlist when Spotify acknowledges it.
    pub fn save_transition(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.transition_editor().filter(|editor| {
            editor.can_save()
                && self.transition_save.is_none()
                && self.transition_current()
                && self.can_edit_transition(editor.pair.outgoing, cx)
        }) else {
            return;
        };
        let (Some(draft), Some(analysis), Some(id)) =
            (editor.draft, editor.analysis.clone(), self.id().cloned())
        else {
            return;
        };
        let Some(editing) = self.transition_feature(&id, cx) else {
            return;
        };
        let pair = editor.pair.clone();
        let saved_pair = pair.clone();
        let request = Io::global(cx).spawn({
            let id = id.clone();
            async move {
                match draft.preset {
                    DraftPreset::Auto => editing.reset_transition(id.as_str(), &pair).await,
                    _ => {
                        editing
                            .set_transition(id.as_str(), &pair, &analysis, draft)
                            .await
                    }
                }
            }
        });
        // The save outlives its editor: once the write may have landed, the playlist must reload.
        self.transition_save = Some(cx.spawn(async move |this, cx| {
            let result = join(request).await;
            this.update(cx, |this, cx| {
                this.transition_save = None;
                let shown = this.id() == Some(&id);
                let editor = this
                    .transition_editor
                    .as_mut()
                    .filter(|editor| editor.saving);
                if let Some(editor) = editor {
                    editor.saving = false;
                    // An editor reopened during the save, on any playlist, only waits for it.
                    // One still reading its pair keeps the old revision, so once its analysis
                    // lands the reload's newer revision has it read again.
                    let same = shown
                        && editor.busy.is_none()
                        && editor.pair.outgoing == saved_pair.outgoing
                        && editor.pair.revision == saved_pair.revision;
                    match &result {
                        _ if !same => {}
                        // Only a custom recipe is known as saved; Automatic is Spotify's to
                        // choose, so the reload's new revision reads it again.
                        Ok(revision) if draft.preset != DraftPreset::Auto => {
                            editor.pair.revision.clone_from(revision);
                            editor.saved = Some(draft);
                            editor.draft = Some(draft);
                        }
                        Ok(_) => editor.draft = editor.saved,
                        // A failed save keeps the draft, and a write that landed before its
                        // read-back failed shows up as a new revision on reload.
                        Err(_) => {}
                    }
                }
                if let Err(error) = result {
                    log::warn!("detail: cannot save the transition: {error:#}");
                    Toasts::show(Outcome::Failed, "playlist-transition-save-failed", cx);
                }
                // A page that moved to another playlist meanwhile keeps showing that one.
                if shown {
                    this.load(Collection::Playlist, id, true, cx);
                }
                cx.notify();
            })
            .ok();
        }));
        if let Some(editor) = self.transition_editor.as_mut() {
            editor.saving = true;
        }
        cx.notify();
    }

    /// Plays the saved mix in its playlist's own order, with time to hear both songs.
    pub fn try_transition(&self, cx: &mut Context<Self>) {
        let Some(editor) = self.transition_editor().filter(|editor| editor.can_try()) else {
            return;
        };
        let Some(draft) = editor.saved else { return };
        let Some((id, revision, index)) = self.transition_target(editor.pair.outgoing) else {
            return;
        };
        if revision != editor.pair.revision
            || !self.tracks[index].playable
            || !self.tracks[index + 1].playable
        {
            return;
        }
        let name = self.playlist().map(|playlist| playlist.name.clone());
        let origin = match name {
            Some(name) => Origin::playlist(id).named(name),
            None => Origin::playlist(id),
        };
        let at = Duration::from_millis(u64::from(draft.start_a_ms.saturating_sub(8_000)));
        let playback = Sonora::global(cx).playback.clone();
        playback.update(cx, |playback, cx| {
            playback.start_in_order(self.tracks.clone(), index, Some(origin), at, cx);
        });
    }

    fn edit_transition(
        &mut self,
        change: impl FnOnce(&mut TransitionDraft, &[music::mixing::TrackAnalysis; 2]),
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self
            .transition_editor
            .as_mut()
            .filter(|editor| !editor.busy())
        else {
            return;
        };
        let (Some(draft), Some(analysis)) = (editor.draft.as_mut(), editor.analysis.as_deref())
        else {
            return;
        };
        change(draft, &analysis.tracks);
        cx.notify();
    }

    fn transition_feature(&self, id: &ItemId, cx: &App) -> Option<Arc<dyn TransitionEditing>> {
        self.session.read(cx).features_of(Shelf::of(id)).get()
    }

    /// Finds A in the displayed snapshot and confirms its actual neighbor is B.
    fn transition_target(&self, outgoing: u32) -> Option<(ItemId, Vec<u8>, usize)> {
        self.mix_transition(outgoing)?;
        let next = outgoing.checked_add(1)?;
        let index = self.tracks.windows(2).position(|pair| {
            pair[0].meta.playlist_position == Some(outgoing)
                && pair[1].meta.playlist_position == Some(next)
        })?;
        Some((
            self.id()?.clone(),
            self.playlist_mix()?.revision.clone()?,
            index,
        ))
    }
}

fn customize(draft: &mut TransitionDraft) {
    if draft.preset == DraftPreset::Auto {
        draft.preset = DraftPreset::Fade;
    }
}
