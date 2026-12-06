use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{App, Context, Entity, Task};
use music::features::AiMarks;
use music::{Track, TrackId};

use crate::{AppSettings, Io, Network, Playback, Queue, Session, SessionEvent, Shelf, join};

/// How many of the songs coming up are checked at a time. The rest are checked as the queue
/// moves toward them, so a long playlist costs no more than the stretch about to play.
const LOOKAHEAD: usize = 100;

/// Takes songs the streaming service marks as made by AI out of what is still to come in the
/// queue while the listener asks for that. The song playing stays, so a song started on purpose
/// plays to its end. A batch that starts playing by itself, as a station's next stretch does, is
/// sifted by [`drop_marked`] before it reaches the queue.
pub struct AiFilter {
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    session: Entity<Session>,
    settings: Entity<AppSettings>,
    /// What the service answered for each song asked about, true when it is made by AI.
    verdicts: HashMap<TrackId, bool>,
    asking: Option<Task<()>>,
}

impl AiFilter {
    pub fn new(
        playback: Entity<Playback>,
        queue: Entity<Queue>,
        session: Entity<Session>,
        settings: Entity<AppSettings>,
        network: &Entity<Network>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&queue, |this, _, cx| this.follow(cx)).detach();
        cx.observe(network, |this, _, cx| this.follow(cx)).detach();
        cx.observe(&settings, |this, _, cx| this.follow(cx))
            .detach();
        cx.observe(&session, |this, _, cx| this.follow(cx)).detach();
        cx.subscribe(&session, |this, _, event, _| {
            if matches!(event, SessionEvent::SignedOut) {
                this.verdicts.clear();
                this.asking = None;
            }
        })
        .detach();
        Self {
            playback,
            queue,
            session,
            settings,
            verdicts: HashMap::new(),
            asking: None,
        }
    }

    /// The streaming service's marks, when the listener wants AI music left out and the queue
    /// is this device's own rather than another device's it is steering.
    fn marks(&self, cx: &App) -> Option<Arc<dyn AiMarks>> {
        if !self.settings.read(cx).skip_ai_music()
            || Network::lost(cx)
            || self.playback.read(cx).steered(cx).is_some()
        {
            return None;
        }
        self.session
            .read(cx)
            .features_of(Shelf::Streaming)
            .get::<dyn AiMarks>()
    }

    /// Takes out the coming songs already known to be made by AI and asks the service about the
    /// ones it has not answered for yet. One ask runs at a time, and its answer starts the next.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(marks) = self.marks(cx) else {
            self.asking = None;
            return;
        };
        let queue = self.queue.read(cx);
        let mut known = Vec::new();
        let mut asked = HashSet::new();
        let mut unknown: Vec<Track> = Vec::new();
        for track in queue.upcoming().take(LOOKAHEAD) {
            let Some(id) = track.id.as_ref() else {
                continue;
            };
            // a file or an internet radio station is no song of the provider's
            if id.provider().is_none() {
                continue;
            }
            match self.verdicts.get(id) {
                Some(true) => known.push(id.clone()),
                Some(false) => {}
                None if asked.insert(id.clone()) => unknown.push(track.clone()),
                None => {}
            }
        }
        if !known.is_empty() {
            log::info!("ai filter: taking {} songs out of the queue", known.len());
            self.playback
                .update(cx, |playback, cx| playback.leave_out(&known, cx));
        }
        if unknown.is_empty() || self.asking.is_some() {
            return;
        }
        let io = Io::global(cx);
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = join(io.spawn(async move { marks.made_by_ai(&unknown).await })).await;
            this.update(cx, |this, cx| {
                this.asking = None;
                match answer {
                    Ok(made_by_ai) => {
                        for id in asked {
                            let marked = made_by_ai.contains(&id);
                            this.verdicts.insert(id, marked);
                        }
                        this.follow(cx);
                    }
                    // the next change to the queue, or the network coming back, asks again
                    Err(error) => {
                        log::warn!("ai filter: cannot read the service's marks: {error:#}");
                        crate::noted(&error, cx);
                    }
                }
            })
            .ok();
        }));
    }
}

/// Leaves out of `tracks` the ones `marks` says are made by AI, for a batch that may start playing
/// before the queue is looked at. Without marks it leaves them all, and so it does when the
/// service cannot answer, since a failed ask is no reason to stop the music.
pub(crate) async fn drop_marked(marks: Option<Arc<dyn AiMarks>>, tracks: &mut Vec<Track>) {
    let Some(marks) = marks else {
        return;
    };
    match marks.made_by_ai(tracks).await {
        Ok(made_by_ai) => {
            tracks.retain(|track| track.id.as_ref().is_none_or(|id| !made_by_ai.contains(id)))
        }
        Err(error) => log::warn!("ai filter: cannot read the service's marks: {error:#}"),
    }
}
