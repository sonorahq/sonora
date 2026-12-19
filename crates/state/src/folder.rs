use gpui::{Context, Entity};
use music::ItemId;

use crate::library::Library;
use crate::playback::{Origin, Playback, PlaybackEvent, Whence};

/// A playlist chosen by a playlist tree's Shuffle, opened once its tracks are ready to play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaylistShuffleEvent {
    Opened(ItemId),
}

/// What a playback event means to a shuffling attempt waiting for its candidate.
enum Settled {
    Requested(u64),
    Collection {
        request: u64,
        origin: Origin,
        played: bool,
        shuffled: bool,
    },
    Cancelled(u64),
}

/// The Shuffle button of a playlist tree: tries a random playlist from the tree's playlists
/// shuffled until one has tracks to play, and only then opens it. Tracks load through
/// [`Playback`] like any other playlist, so nothing waits on reading every playlist first.
pub struct PlaylistShuffle {
    library: Entity<Library>,
    playback: Entity<Playback>,
    /// The playlists left to try and the one being loaded, while a press is under way.
    attempt: Option<Attempt>,
    /// Counts presses so a deferred start from an earlier one never runs on the next.
    press: u64,
}

struct Attempt {
    /// The press this attempt belongs to.
    press: u64,
    /// The latest playback request when the press landed.
    base: u64,
    /// Candidates in the order to try them, with the next one last.
    choices: Vec<(ItemId, String)>,
    /// The playlist whose tracks are loading now.
    waiting: Option<ItemId>,
    /// The playback request loading `waiting`.
    request: Option<u64>,
}

impl gpui::EventEmitter<PlaylistShuffleEvent> for PlaylistShuffle {}

impl PlaylistShuffle {
    pub fn new(
        library: Entity<Library>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&playback, |_, _, event, cx| {
            let settled = match event {
                PlaybackEvent::Requested { request } => Settled::Requested(*request),
                PlaybackEvent::CollectionSettled {
                    request,
                    origin,
                    played,
                    shuffled,
                } => Settled::Collection {
                    request: *request,
                    origin: origin.clone(),
                    played: *played,
                    shuffled: *shuffled,
                },
                PlaybackEvent::CollectionCancelled { request } => Settled::Cancelled(*request),
                PlaybackEvent::StartedPlayback
                | PlaybackEvent::EndedPlayback
                | PlaybackEvent::Paused
                | PlaybackEvent::Seeked => return,
            };
            let shuffle = cx.entity();
            cx.defer(move |cx| {
                shuffle.update(cx, |shuffle, cx| shuffle.settled(settled, cx));
            });
        })
        .detach();
        Self {
            library,
            playback,
            attempt: None,
            press: 0,
        }
    }

    /// Tries a random playlist among `playlists`, shuffled, opening the first one that has tracks
    /// to play. Nothing happens when none of them is in the library.
    pub fn play(&mut self, playlists: Vec<ItemId>, cx: &mut Context<Self>) {
        let mut choices: Vec<(ItemId, String)> = {
            let library = self.library.read(cx);
            playlists
                .into_iter()
                .filter_map(|id| {
                    let playlist = library.playlist(&id)?;
                    Some((id, playlist.name.clone()))
                })
                .collect()
        };
        fastrand::shuffle(&mut choices);
        self.press = self.press.wrapping_add(1);
        let press = self.press;
        let base = self.playback.read(cx).request_id();
        self.attempt = (!choices.is_empty()).then_some(Attempt {
            press,
            base,
            choices,
            waiting: None,
            request: None,
        });
        if self.attempt.is_some() {
            let shuffle = cx.entity();
            cx.defer(move |cx| {
                shuffle.update(cx, |shuffle, cx| shuffle.start(press, cx));
            });
        }
    }

    /// Starts the first candidate of the press `press`, unless a newer press replaced it.
    fn start(&mut self, press: u64, cx: &mut Context<Self>) {
        if self
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.press == press)
        {
            self.next(cx);
        }
    }

    /// Starts loading the next candidate, skipping the ones the playback request refuses.
    fn next(&mut self, cx: &mut Context<Self>) {
        loop {
            let Some((id, name)) = self
                .attempt
                .as_mut()
                .and_then(|attempt| attempt.choices.pop())
            else {
                self.attempt = None;
                return;
            };
            let origin = Origin::playlist(id.clone()).named(name);
            let request = self
                .playback
                .update(cx, |playback, cx| playback.shuffle_origin(origin, cx));
            if let Some(request) = request {
                if let Some(attempt) = self.attempt.as_mut() {
                    attempt.waiting = Some(id);
                    attempt.request = Some(request);
                }
                return;
            }
        }
    }

    /// Handles a playback event after the update that emitted it has finished.
    fn settled(&mut self, event: Settled, cx: &mut Context<Self>) {
        match event {
            Settled::Requested(request) => {
                let superseded =
                    self.attempt
                        .as_ref()
                        .is_some_and(|attempt| match attempt.request {
                            Some(mine) => mine != request,
                            None => request > attempt.base,
                        });
                if superseded {
                    self.attempt = None;
                }
            }
            Settled::Collection {
                request,
                origin,
                played,
                shuffled,
            } => {
                let Some(attempt) = self.attempt.as_ref() else {
                    return;
                };
                let Some(waiting) = attempt.waiting.as_ref().filter(|waiting| {
                    attempt.request == Some(request)
                        && origin.whence == Whence::Playlist
                        && origin.id == **waiting
                }) else {
                    return;
                };
                let waiting = waiting.clone();
                if !shuffled {
                    // A newer ordinary press took the same collection over.
                    self.attempt = None;
                } else if played {
                    self.attempt = None;
                    cx.emit(PlaylistShuffleEvent::Opened(waiting));
                } else {
                    if let Some(attempt) = self.attempt.as_mut() {
                        attempt.waiting = None;
                        attempt.request = None;
                    }
                    self.next(cx);
                }
            }
            Settled::Cancelled(request) => {
                if self
                    .attempt
                    .as_ref()
                    .is_some_and(|attempt| attempt.request == Some(request))
                {
                    self.attempt = None;
                }
            }
        }
    }
}
