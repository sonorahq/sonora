use gpui::{Context, Entity};
use music::ItemId;

use crate::library::Library;
use crate::playback::{Origin, Playback, PlaybackEvent, Whence};

/// A playlist chosen by a playlist tree's Shuffle, opened once its tracks are ready to play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaylistShuffleEvent {
    Opened(ItemId),
}

/// What a playback request waiting on the shuffling playlist settles to.
enum Settled {
    Collection {
        origin: Origin,
        played: bool,
        shuffled: bool,
    },
    Started {
        origin: Option<Origin>,
    },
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
    /// Candidates in the order to try them, with the next one last.
    choices: Vec<(ItemId, String)>,
    /// The playlist whose tracks are loading now.
    waiting: Option<ItemId>,
}

impl gpui::EventEmitter<PlaylistShuffleEvent> for PlaylistShuffle {}

impl PlaylistShuffle {
    pub fn new(
        library: Entity<Library>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&playback, |_, playback, event, cx| {
            let settled = match event {
                PlaybackEvent::CollectionSettled {
                    origin,
                    played,
                    shuffled,
                } => Settled::Collection {
                    origin: origin.clone(),
                    played: *played,
                    shuffled: *shuffled,
                },
                PlaybackEvent::StartedPlayback => Settled::Started {
                    origin: playback.read(cx).shown_origin(cx),
                },
                PlaybackEvent::EndedPlayback | PlaybackEvent::Paused | PlaybackEvent::Seeked => {
                    return;
                }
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
        self.attempt = (!choices.is_empty()).then_some(Attempt {
            press,
            choices,
            waiting: None,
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
            let accepted = self
                .playback
                .update(cx, |playback, cx| playback.shuffle_origin(origin, cx));
            if accepted {
                if let Some(attempt) = self.attempt.as_mut() {
                    attempt.waiting = Some(id);
                }
                return;
            }
        }
    }

    /// Handles a playback event after the update that emitted it has finished.
    fn settled(&mut self, event: Settled, cx: &mut Context<Self>) {
        let Some(attempt) = self.attempt.as_ref() else {
            return;
        };
        let Some(waiting) = attempt.waiting.clone() else {
            return;
        };
        match event {
            Settled::Collection {
                origin,
                played,
                shuffled,
            } => {
                if origin.whence == Whence::Playlist && origin.id == waiting {
                    if !shuffled {
                        // A newer ordinary press took the same collection over.
                        self.attempt = None;
                    } else if played {
                        self.attempt = None;
                        cx.emit(PlaylistShuffleEvent::Opened(waiting));
                    } else {
                        if let Some(attempt) = self.attempt.as_mut() {
                            attempt.waiting = None;
                        }
                        self.next(cx);
                    }
                } else {
                    self.attempt = None;
                }
            }
            Settled::Started { origin } => {
                let current = origin.as_ref().is_some_and(|origin| {
                    origin.whence == Whence::Playlist && origin.id == waiting
                });
                if !current {
                    self.attempt = None;
                }
            }
        }
    }
}
