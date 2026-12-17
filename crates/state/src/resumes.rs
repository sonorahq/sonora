use std::collections::HashMap;
use std::time::Duration;

use gpui::{App, Context, Entity, Task};
use music::EpisodeProgress;
use music::features::ResumePoints as ResumeSource;

use crate::{Io, Playback, PlaybackState, Session, SessionEvent, Shelf, join};

/// How far into an episode playback must be before its point is worth keeping, and how close
/// to the start it must stand for a kept point to move it there.
const LEAD: Duration = Duration::from_secs(5);
/// How near its end an episode counts as heard, so it starts over rather than resuming there.
const TAIL: Duration = Duration::from_secs(30);
/// How many playback updates a starting episode waits for a position left by the track before.
const SETTLE: usize = 20;
/// How many times a failed or partial read of the provider's points is asked again.
const RETRIES: usize = 3;
/// How long a failed or partial read waits before it is asked again.
const RETRY_AFTER: Duration = Duration::from_secs(15);

/// How far the listener got through each podcast episode: the points the provider keeps, read
/// once per sign-in, and the progress made here since. An episode that starts from its
/// beginning moves to its kept point.
pub struct Resumes {
    playback: Entity<Playback>,
    session: Entity<Session>,
    points: HashMap<String, EpisodeProgress>,
    loading: Option<Task<()>>,
    asked: bool,
    /// Whether the provider's points have arrived, or failed to.
    loaded: bool,
    /// Whether the provider's points are all known, or a retry is no longer coming, so a point
    /// it lacks is confirmed missing rather than still on its way.
    settled: bool,
    /// How many times a failed or partial read has been asked again.
    retries: usize,
    /// The wait before a failed or partial read is asked again.
    retry: Option<Task<()>>,
    /// The provider id and queue occurrence of the playback start already moved to its kept
    /// point, so it is moved once and another occurrence of the same episode is decided afresh.
    resumed: Option<(String, Option<String>)>,
    /// How many updates the playing episode has waited for its position to settle.
    waits: usize,
    /// The episode seen playing from its beginning before its point was decided, with the
    /// playback's seek count then, so a slow answer from the provider still moves it unless the
    /// listener moved it themselves meanwhile.
    top: Option<(String, u64)>,
    /// The episode last seen, playing or still loading, with its queue occurrence and the
    /// playback's seek count when it first came up. A seek made while it loads counts against
    /// this.
    seen: Option<(String, Option<String>, u64)>,
}

impl Resumes {
    pub fn new(
        playback: Entity<Playback>,
        session: Entity<Session>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playback, |this, _, cx| this.follow(cx))
            .detach();
        // plain position reports notify only the ticks, so listening goes on being kept
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| this.follow(cx)).detach();
        cx.subscribe(&session, |this, _, event, cx| {
            if matches!(event, SessionEvent::SignedOut | SessionEvent::SignedIn) {
                this.points.clear();
                this.loading = None;
                this.asked = false;
                this.loaded = false;
                this.settled = false;
                this.retries = 0;
                this.retry = None;
                this.resumed = None;
                cx.notify();
            }
        })
        .detach();
        Self {
            playback,
            session,
            points: HashMap::new(),
            loading: None,
            asked: false,
            loaded: false,
            settled: false,
            retries: 0,
            retry: None,
            resumed: None,
            waits: 0,
            top: None,
            seen: None,
        }
    }

    /// How far the listener got through the episode `id`, the playing one counted live.
    pub fn progress(&self, id: &str, cx: &App) -> Option<EpisodeProgress> {
        let playback = self.playback.read(cx);
        let playing = playback
            .track()
            .and_then(|track| track.provider_id())
            .is_some_and(|playing| playing == id);
        match playing {
            true => Some(EpisodeProgress::At(playback.live_position())),
            false => self.points.get(id).copied(),
        }
    }

    /// Reads the provider's points the first time something shows them.
    pub fn want(&mut self, cx: &mut Context<Self>) {
        if self.asked {
            return;
        }
        let Some(source) = self
            .session
            .read(cx)
            .features_of(Shelf::Streaming)
            .get::<dyn ResumeSource>()
        else {
            return;
        };
        self.asked = true;
        let io = Io::global(cx);
        self.loading = Some(cx.spawn(async move |this, cx| {
            let found = join(io.spawn(async move { source.resume_points().await })).await;
            this.update(cx, |this, cx| {
                let incomplete = match found {
                    // what was heard here since stays, as it is newer than the provider's copy
                    Ok(listing) => {
                        for (id, progress) in listing.points {
                            this.points.entry(id).or_insert(progress);
                        }
                        !listing.complete
                    }
                    Err(error) => {
                        log::warn!("resumes: {error:#}");
                        true
                    }
                };
                this.loaded = true;
                match incomplete {
                    true => {
                        let retrying = this.retry_later(cx);
                        this.settled = !retrying;
                    }
                    false => {
                        this.retries = 0;
                        this.settled = true;
                    }
                }
                this.follow(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Asks again for points a failed or partial read left out, a few times at most, since the
    /// failure may only be the network. Answers whether a retry was scheduled.
    fn retry_later(&mut self, cx: &mut Context<Self>) -> bool {
        if self.retries >= RETRIES {
            return false;
        }
        self.retries += 1;
        self.retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RETRY_AFTER).await;
            this.update(cx, |this, cx| {
                this.retry = None;
                this.asked = false;
                this.want(cx);
            })
            .ok();
        }));
        true
    }

    /// Keeps the playing episode's point, and moves an episode that starts from its beginning
    /// to the point kept for it. Another track playing forgets which episode was moved, so the
    /// same one moves again when it comes back.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let playback = self.playback.read(cx);
        let Some(track) = playback.track().filter(|track| track.is_episode()) else {
            self.resumed = None;
            self.waits = 0;
            self.top = None;
            self.seen = None;
            return;
        };
        let Some(id) = track.provider_id().map(str::to_owned) else {
            self.resumed = None;
            return;
        };
        let at = playback.live_position();
        let total = track.duration;
        let playing = *playback.state() == PlaybackState::Playing;
        let seeks = playback.seeks();
        // a position handed over from another device is the listener's, like a seek
        let placed = playback.started_where_placed(cx);
        let occurrence = playback.occurrence(cx);
        if self.seen.as_ref().is_none_or(|(seen, seen_occurrence, _)| {
            *seen != id || seen_occurrence.as_deref() != occurrence.as_deref()
        }) {
            self.seen = Some((id.clone(), occurrence.clone(), seeks));
            // another episode or occurrence came up, so the one decided before is decided afresh
            self.resumed = None;
            self.waits = 0;
            self.top = None;
        }
        let since = self.seen.as_ref().map_or(seeks, |(_, _, since)| *since);
        let decided = self
            .resumed
            .as_ref()
            .is_some_and(|(resumed, resumed_occurrence)| {
                *resumed == id && resumed_occurrence.as_deref() == occurrence.as_deref()
            });
        if !decided {
            self.resumed = None;
            if playing && at < LEAD && self.top.as_ref().is_none_or(|(top, _)| *top != id) {
                self.top = Some((id.clone(), since));
            }
            if !self.asked {
                self.want(cx);
            }
            if self.asked && !self.loaded {
                return;
            }
            // a seek sent while the episode loads is dropped when it starts, and the position
            // until then is the track before's, so this waits until it plays
            if !playing {
                return;
            }
            let kept = match self.points.get(&id).copied() {
                Some(EpisodeProgress::At(kept))
                    if kept > LEAD && (total.is_zero() || kept + TAIL < total) =>
                {
                    Some(kept)
                }
                _ => None,
            };
            let top = self
                .top
                .as_ref()
                .is_some_and(|(top, at)| *top == id && *at == seeks);
            // a seek the listener made since this episode started from the top is their choice
            let sought = placed
                || self
                    .top
                    .as_ref()
                    .is_some_and(|(top, at)| *top == id && *at != seeks);
            let top = top && !placed;
            match kept {
                // the player already went back there itself
                Some(kept) if at.abs_diff(kept) <= LEAD => {
                    self.resumed = Some((id.clone(), occurrence.clone()));
                }
                // started from the top, so it moves to where it was left
                Some(kept) if top || (at < LEAD && !sought) => {
                    log::debug!("resumes: moving {id} to {kept:?}");
                    self.resumed = Some((id.clone(), occurrence.clone()));
                    self.waits = 0;
                    self.top = None;
                    // only the engine here, and not as the listener's seek: another device that
                    // took playback meanwhile plays a track of its own
                    self.playback.update(cx, |playback, cx| {
                        if playback.steered(cx).is_none() {
                            playback.locally(cx, |playback, cx| playback.seek(kept, cx));
                        }
                    });
                    return;
                }
                // the position may still belong to the track before, so this waits a few
                // updates for it to settle, and then takes it as where the listener chose
                Some(_) if self.waits < SETTLE => {
                    self.waits += 1;
                    return;
                }
                Some(_) => self.resumed = Some((id.clone(), occurrence.clone())),
                // the provider may still have this episode's point, so keep the start from the
                // top open for a retry unless the listener chose another position
                None if !self.settled && self.asked && top => return,
                None => self.resumed = Some((id.clone(), occurrence.clone())),
            }
            self.waits = 0;
            self.top = None;
        }
        if at < LEAD {
            return;
        }
        let heard = !total.is_zero() && at + TAIL >= total;
        self.points.insert(
            id,
            match heard {
                true => EpisodeProgress::Finished,
                false => EpisodeProgress::At(at),
            },
        );
    }
}
