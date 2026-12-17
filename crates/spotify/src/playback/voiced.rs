//! Soloist with the DJ's voice. Spotify's own player plays the songs, but it only takes a
//! song's id, so the DJ's spoken links play through Sonora's engine in between, and the app
//! hears from whichever of the two holds the current track.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use futures::future::{BoxFuture, Either, select};

use music::connect::{Collection, Command, QueueWindow, QueuedTrack, Repeat};
use music::{Fraction, PlaybackEvent, PlaybackEvents, Player, Spectrum, TrackId, Tuning};

use crate::{dj, session::Session};

/// Plays songs on `songs` and the DJ's spoken links on `voice`.
pub(super) struct Voiced {
    songs: Box<dyn Player>,
    voice: Box<dyn Player>,
    session: Session,
    /// Whether the current track is a spoken link, which `voice` holds.
    speaking: Arc<AtomicBool>,
    /// Whether the DJ plays, whose queue Soloist only half knows, since it never hears of the
    /// spoken links.
    dj: Arc<AtomicBool>,
}

/// The events of the player that holds the current track. The other one's are dropped, such
/// as Soloist pausing while the DJ talks.
pub(super) struct VoicedEvents {
    songs: Box<dyn PlaybackEvents>,
    /// The voice engine's events, until its stream closes, which leaves the songs going on.
    voice: Option<Box<dyn PlaybackEvents>>,
    speaking: Arc<AtomicBool>,
    /// Whether the DJ plays, whose queue Soloist only half knows, since it never hears of the
    /// spoken links.
    dj: Arc<AtomicBool>,
}

impl Voiced {
    pub(super) fn pair(
        (songs, song_events): (Box<dyn Player>, Box<dyn PlaybackEvents>),
        (voice, voice_events): (Box<dyn Player>, Box<dyn PlaybackEvents>),
        session: Session,
    ) -> (Box<dyn Player>, Box<dyn PlaybackEvents>) {
        let speaking = Arc::new(AtomicBool::new(false));
        let dj = Arc::new(AtomicBool::new(false));
        let events = VoicedEvents {
            songs: song_events,
            voice: Some(voice_events),
            speaking: speaking.clone(),
            dj: dj.clone(),
        };
        let player = Self {
            songs,
            voice,
            session,
            speaking,
            dj,
        };
        (Box::new(player), Box::new(events))
    }

    fn spoken(&self, id: &TrackId) -> bool {
        id.provider()
            .is_some_and(|id| self.session.dj_speech(id).is_some())
    }

    /// The player that holds the current track.
    fn active(&self) -> &dyn Player {
        match self.speaking.load(Ordering::Relaxed) {
            true => self.voice.as_ref(),
            false => self.songs.as_ref(),
        }
    }

    /// Hands the current track to the player of `id`, quieting the other one.
    fn switch(&self, id: &TrackId) -> &dyn Player {
        let spoken = self.spoken(id);
        let was = self.speaking.swap(spoken, Ordering::Relaxed);
        match (was, spoken) {
            (false, true) => self.songs.pause(),
            (true, false) => self.voice.stop(),
            _ => {}
        }
        self.active()
    }
}

impl Player for Voiced {
    fn load(&self, track_id: &TrackId, at: Duration, seamless: bool) -> Result<()> {
        self.switch(track_id).load(track_id, at, seamless)
    }

    fn load_paused_at(&self, track_id: &TrackId, at: Duration) -> Result<()> {
        self.switch(track_id).load_paused_at(track_id, at)
    }

    fn preload(&self, track_id: &TrackId, segue: bool) -> Result<()> {
        match self.spoken(track_id) {
            true => self.voice.preload(track_id, segue),
            false => self.songs.preload(track_id, segue),
        }
    }

    fn unline(&self) {
        self.songs.unline();
    }

    /// The DJ is left out: Spotify would start a set of its own rather than the one the queue
    /// holds, so its songs reach Spotify through `lineup` instead.
    fn within(&self, collection: Option<&Collection>) {
        let dj = matches!(collection, Some(Collection::Playlist(id)) if id == dj::PLAYLIST);
        self.dj.store(dj, Ordering::Relaxed);
        self.songs.within(collection.filter(|_| !dj));
    }

    /// Soloist only plays songs, so omit spoken links from both sides of its queue.
    fn lineup(&self, mut queue: QueueWindow) {
        let song = |track: &QueuedTrack| self.session.dj_speech(&track.id).is_none();
        queue.previous.retain(song);
        queue.upcoming.retain(song);
        self.songs.lineup(queue);
    }

    fn repeat(&self, mode: Repeat) {
        self.songs.repeat(mode);
    }

    fn play(&self) {
        self.active().play();
    }

    fn pause(&self) {
        self.active().pause();
    }

    fn stop(&self) {
        self.active().stop();
    }

    fn seek(&self, position: Duration) {
        self.active().seek(position);
    }

    fn set_gain(&self, gain: f32) {
        self.songs.set_gain(gain);
        self.voice.set_gain(gain);
    }

    fn retune(&self, tuning: Tuning) -> bool {
        let songs = self.songs.retune(tuning);
        self.voice.retune(tuning) && songs
    }

    fn keeps_device(&self) -> bool {
        self.songs.keeps_device()
    }

    fn spectrum(&self) -> Option<Spectrum> {
        self.active().spectrum()
    }

    fn download(&self, track_id: &TrackId, progress: Fraction) -> BoxFuture<'static, Result<()>> {
        self.songs.download(track_id, progress)
    }

    fn downloaded(&self, track_id: &TrackId) -> bool {
        self.songs.downloaded(track_id)
    }

    fn plays_offline(&self, track_id: &TrackId) -> bool {
        self.songs.plays_offline(track_id)
    }

    fn discard(&self, track_id: &TrackId) {
        self.songs.discard(track_id);
    }

    fn unseal(&self, track_ids: Vec<TrackId>) -> BoxFuture<'static, ()> {
        self.songs.unseal(track_ids)
    }
}

#[async_trait]
impl PlaybackEvents for VoicedEvents {
    async fn next(&mut self) -> Option<PlaybackEvent> {
        loop {
            let heard = match &mut self.voice {
                Some(voice) => match select(self.songs.next(), voice.next()).await {
                    Either::Left((event, _)) => Heard::Song(event?),
                    Either::Right((Some(event), _)) => Heard::Voice(event),
                    Either::Right((None, _)) => Heard::VoiceGone,
                },
                None => Heard::Song(self.songs.next().await?),
            };
            let (event, spoken) = match heard {
                Heard::Song(event) => (event, false),
                Heard::Voice(event) => (event, true),
                Heard::VoiceGone => {
                    self.voice = None;
                    continue;
                }
            };
            // Soloist hands back the queue it was lined up with, songs alone, which would wipe
            // the spoken links and the DJ itself from the app's queue
            let dj = self.dj.load(Ordering::Relaxed) || self.speaking.load(Ordering::Relaxed);
            if !spoken && dj && matches!(event, PlaybackEvent::Commanded(Command::SetQueue { .. }))
            {
                continue;
            }
            // A lost output and a command from another app concern the whole player, whichever
            // of the two engines plays
            let shared = matches!(
                event,
                PlaybackEvent::OutputChanged { .. } | PlaybackEvent::Commanded(_)
            );
            if shared || spoken == self.speaking.load(Ordering::Relaxed) {
                return Some(event);
            }
        }
    }
}

/// What the paired engines last said, or that the voice engine has stopped speaking for good.
enum Heard {
    Song(PlaybackEvent),
    Voice(PlaybackEvent),
    VoiceGone,
}
