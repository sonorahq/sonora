use std::sync::Arc;

use gpui::{App, Context, Entity, Task};
use logic::ai::{Verdicts, ask};
use music::features::AiMarks;

use crate::{AppSettings, Io, Network, Playback, Queue, Session, SessionEvent, Shelf, join};

/// Whose the songs are to [`Verdicts`]. Only one streaming account is signed in at a time.
const OWNER: &str = "";

/// Takes songs the streaming service marks as made by AI out of what is still to come in the
/// queue while the listener asks for that. The song playing stays, so a song started on purpose
/// plays to its end. A batch that starts playing by itself, as a station's next stretch does, is
/// sifted by [`logic::ai::drop_marked`] before it reaches the queue.
pub struct AiFilter {
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    session: Entity<Session>,
    settings: Entity<AppSettings>,
    /// What the service answered for each song asked about, true when it is made by AI.
    verdicts: Verdicts,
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
            verdicts: Verdicts::default(),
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
        let coming = queue.upcoming_uids().zip(queue.upcoming());
        let sifted = self
            .verdicts
            .sift(coming.map(|(uid, track)| (OWNER, uid, track)));
        if !sifted.known.is_empty() {
            log::info!(
                "ai filter: taking {} songs out of the queue",
                sifted.known.len()
            );
            self.playback
                .update(cx, |playback, cx| playback.leave_out(&sifted.known, cx));
        }
        let Some(question) = sifted.unknown.into_iter().next() else {
            return;
        };
        if self.asking.is_some() {
            return;
        }
        let io = Io::global(cx);
        self.asking = Some(cx.spawn(async move |this, cx| {
            let tracks = question.tracks.clone();
            let answer = join(io.spawn(async move { ask(&*marks, &tracks).await })).await;
            this.update(cx, |this, cx| {
                this.asking = None;
                match answer {
                    Ok(made_by_ai) => {
                        this.verdicts.settle(question, &made_by_ai);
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
