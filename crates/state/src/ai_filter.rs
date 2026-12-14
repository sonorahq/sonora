use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Context, Entity, Task};
use music::features::AiMarks;
use music::{Track, TrackId};

use crate::{AppSettings, Io, Network, Playback, Queue, Session, SessionEvent, Shelf, join};

/// How many of the songs coming up are checked at a time. The rest are checked as the queue
/// moves toward them, so a long playlist costs no more than the stretch about to play.
const LOOKAHEAD: usize = 100;
/// How long the service may take to say which songs are made by AI. A station waits for the
/// answer before it starts, so a stalled lookup gives up and the music plays unfiltered.
const ASK_TIMEOUT: Duration = Duration::from_secs(30);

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
    verdicts: HashMap<Asked, bool>,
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
            let key = Asked::of(track, id);
            match self.verdicts.get(&key) {
                Some(true) => known.push(id.clone()),
                Some(false) => {}
                None if asked.insert(key) => unknown.push(track.clone()),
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
            let answer = join(io.spawn(async move { ask(&*marks, &unknown).await })).await;
            this.update(cx, |this, cx| {
                this.asking = None;
                match answer {
                    Ok(made_by_ai) => {
                        for key in asked {
                            let marked = made_by_ai.contains(&key.id);
                            this.verdicts.insert(key, marked);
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

/// A song asked about, with what the services judge it by beside its id. A copy restored
/// from an older saved queue may lack its date or its AI flag, so a fresh copy that has them is
/// asked about again.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Asked {
    id: TrackId,
    dated: bool,
    flagged: bool,
}

impl Asked {
    fn of(track: &Track, id: &TrackId) -> Self {
        Self {
            id: id.clone(),
            dated: track.release_date.is_some(),
            flagged: track.meta.ai,
        }
    }
}

/// The ids of those `tracks` that `marks` says are made by AI, failing when the service takes
/// longer than [`ASK_TIMEOUT`] to answer.
async fn ask(marks: &dyn AiMarks, tracks: &[Track]) -> anyhow::Result<Vec<TrackId>> {
    tokio::time::timeout(ASK_TIMEOUT, marks.made_by_ai(tracks))
        .await
        .map_err(|_| anyhow::anyhow!("the service took too long to mark songs made by ai"))?
}

/// Leaves out of `tracks` the ones `marks` says are made by AI, for a batch that may start playing
/// before the queue is looked at. Without marks it leaves them all, and so it does when the
/// service cannot answer, since a failed ask is no reason to stop the music.
pub(crate) async fn drop_marked(marks: Option<Arc<dyn AiMarks>>, tracks: &mut Vec<Track>) {
    let Some(marks) = marks else {
        return;
    };
    match ask(&*marks, tracks).await {
        Ok(made_by_ai) => {
            tracks.retain(|track| track.id.as_ref().is_none_or(|id| !made_by_ai.contains(id)))
        }
        Err(error) => log::warn!("ai filter: cannot read the service's marks: {error:#}"),
    }
}
