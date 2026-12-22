use std::time::Duration;

use gpui::{App, Context, Entity, Task};
use logic::sections::Sections;
use moka::sync::Cache;
use music::features::SkipSegments;
use music::{SkipSegment, TrackId};

use crate::playback::PlaybackEvent;
use crate::{
    AppSettings, Io, Network, Playback, PlaybackState, Session, SessionEvent, Shelf, join,
};

const CACHE_CAPACITY: u64 = 32;
const CACHE_TTL: Duration = Duration::from_secs(15 * 60);

/// Follows local YouTube playback and seeks over sections marked by SponsorBlock.
pub struct SponsorBlock {
    playback: Entity<Playback>,
    session: Entity<Session>,
    settings: Entity<AppSettings>,
    video: Option<String>,
    sections: Sections,
    cache: Cache<String, Vec<SkipSegment>>,
    lookup: Option<Task<()>>,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
}

impl SponsorBlock {
    pub fn new(
        playback: Entity<Playback>,
        session: Entity<Session>,
        settings: Entity<AppSettings>,
        network: &Entity<Network>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playback, |this, _, cx| this.follow(cx))
            .detach();
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| this.follow(cx)).detach();
        cx.observe(&settings, |this, _, cx| this.follow(cx))
            .detach();
        cx.observe(&session, |this, _, cx| this.follow(cx)).detach();
        cx.observe(network, |this, _, cx| this.follow(cx)).detach();
        cx.subscribe(&session, |this, _, event, cx| {
            if matches!(event, SessionEvent::SignedOut) {
                this.cache.invalidate_all();
            }
            if matches!(event, SessionEvent::SignedOut | SessionEvent::WentOffline) {
                this.clear();
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&playback, |this, playback, event, cx| match event {
            PlaybackEvent::EndedPlayback => {
                this.clear();
                cx.notify();
            }
            PlaybackEvent::Seeked => {
                this.sections.seeked(playback.read(cx).position());
            }
            _ => {}
        })
        .detach();
        Self {
            playback,
            session,
            settings,
            video: None,
            sections: Sections::default(),
            cache: Cache::builder()
                .max_capacity(CACHE_CAPACITY)
                .time_to_live(CACHE_TTL)
                .build(),
            lookup: None,
            cancel: None,
        }
    }

    fn clear(&mut self) {
        self.cancel = None;
        self.lookup = None;
        self.video = None;
        self.sections.clear();
    }

    /// Whether the provider holding `id` knows sections to skip in its tracks.
    fn skips(&self, id: &TrackId, cx: &App) -> bool {
        self.session
            .read(cx)
            .features_of(Shelf::of_track(id))
            .has::<dyn SkipSegments>()
    }

    /// The current track's length while its sections apply to it, the one gate shared by the
    /// seek bar and the previous button.
    fn applied(&self, cx: &App) -> Option<Duration> {
        let playback = self.playback.read(cx);
        let track = playback.track()?;
        let duration = track.duration;
        (!duration.is_zero()
            && self.settings.read(cx).sponsorblock()
            && !Network::lost(cx)
            && playback.steered(cx).is_none()
            && track.provider_id() == self.video.as_deref()
            && track.id.as_ref().is_some_and(|id| self.skips(id, cx)))
        .then_some(duration)
    }

    /// The current local track's skip ranges, merged and normalized for a seek bar.
    pub fn ranges(&self, cx: &App) -> Vec<(f32, f32)> {
        let Some(duration) = self.applied(cx) else {
            return Vec::new();
        };
        self.sections.ranges(duration)
    }

    /// A lookup never holds up playback; changing tracks or disabling the setting drops it.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let video = self.playback.read(cx).track().and_then(|track| {
            let id = track.id.as_ref()?;
            (self.settings.read(cx).sponsorblock() && !Network::lost(cx) && self.skips(id, cx))
                .then(|| id.provider().map(str::to_owned))
                .flatten()
        });
        if video != self.video {
            self.clear();
            self.video = video;
            cx.notify();
            let skips = self
                .session
                .read(cx)
                .features_of(Shelf::Streaming)
                .get::<dyn SkipSegments>();
            if let Some(video) = self.video.clone()
                && let Some(skips) = skips
            {
                if let Some(segments) = self.cache.get(&video) {
                    self.sections.put(segments);
                    self.mark_lead_in(cx);
                    self.skip(cx);
                    return;
                }
                let io = Io::global(cx);
                let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
                self.cancel = Some(cancel);
                self.lookup = Some(cx.spawn(async move |this, cx| {
                    let requested = video.clone();
                    let found = join(io.spawn(async move {
                        tokio::select! {
                            found = skips.skip_segments(&requested) => found,
                            _ = cancelled => Ok(Vec::new()),
                        }
                    }))
                    .await;
                    this.update(cx, |this, cx| {
                        if this.video.as_deref() != Some(video.as_str()) {
                            return;
                        }
                        match found {
                            Ok(segments) => {
                                this.cache.insert(video.clone(), segments.clone());
                                this.sections.put(segments);
                            }
                            Err(error) => log::warn!("sponsorblock: {error:#}"),
                        }
                        this.follow(cx);
                        cx.notify();
                    })
                    .ok();
                }));
            }
        }
        self.mark_lead_in(cx);
        self.skip(cx);
    }

    /// Tells playback where the music starts when a skipped section opens the current track,
    /// so the previous button goes back right after that skip instead of restarting.
    fn mark_lead_in(&mut self, cx: &mut Context<Self>) {
        let end = self
            .applied(cx)
            .and_then(|duration| self.sections.lead_in(duration));
        let stored = self
            .playback
            .read(cx)
            .lead_in()
            .map(|(id, at)| (id.as_str(), *at));
        if stored != self.video.as_deref().zip(end) {
            let lead_in = self.video.clone().zip(end);
            self.playback
                .update(cx, |playback, _| playback.set_lead_in(lead_in));
        }
    }

    /// Retains sections for replay, but attempts each skip once until its seek lands.
    fn skip(&mut self, cx: &mut Context<Self>) {
        let playback = self.playback.read(cx);
        if playback.state() != &PlaybackState::Playing {
            return;
        }
        let at = playback.live_position();
        let duration = playback
            .track()
            .map(|track| track.duration)
            .unwrap_or_default();
        if let Some(end) = self.sections.skip(at, duration) {
            self.playback.update(cx, |playback, cx| {
                playback.locally(cx, |playback, cx| playback.seek(end, cx));
            });
        }
    }
}
