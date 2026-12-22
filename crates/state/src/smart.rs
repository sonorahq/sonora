use std::sync::Arc;

use gpui::{App, Context, Entity, Task};
use logic::smart::{self, Mixed, Supply};
use logic::station::unheard;
use music::connect::Shuffle;
use music::features::AiMarks;

use crate::{
    AppSettings, Devices, Io, Network, Origin, Playback, Queue, Session, Whence,
    ai_filter::drop_marked,
};

/// Keeps a queue that shuffles smartly supplied with recommendations. It watches the queue and
/// draws more whenever the ones ahead run short, so nothing else has to ask for them.
pub struct SmartShuffle {
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    session: Entity<Session>,
    settings: Entity<AppSettings>,
    devices: Entity<Devices>,
    /// The run being supplied and how far its recommendations have been drawn.
    supply: Option<(Run, Supply)>,
    /// The draw under way. One runs at a time, and dropping it calls it off.
    drawing: Option<Task<()>>,
}

/// One pass through a collection, which starts with no recommendations in it.
#[derive(Clone, PartialEq, Eq)]
struct Run {
    origin: Origin,
    round: u64,
}

impl SmartShuffle {
    pub fn new(
        playback: Entity<Playback>,
        queue: Entity<Queue>,
        session: Entity<Session>,
        settings: Entity<AppSettings>,
        devices: Entity<Devices>,
        network: &Entity<Network>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&queue, |this, _, cx| this.follow(cx)).detach();
        cx.observe(&session, |this, _, cx| this.follow(cx)).detach();
        cx.observe(&devices, |this, _, cx| this.follow(cx)).detach();
        cx.observe(network, |this, _, cx| this.follow(cx)).detach();
        Self {
            playback,
            queue,
            session,
            settings,
            devices,
            supply: None,
            drawing: None,
        }
    }

    /// What there is to supply now, or `None` while the queue does not shuffle smartly, another
    /// device plays in its place or a handover still brings recommendations of its own.
    fn run(&self, cx: &App) -> Option<Run> {
        let queue = self.queue.read(cx);
        if queue.shuffle_mode() != Shuffle::Smart
            || self.playback.read(cx).steered(cx).is_some()
            || self.devices.read(cx).filling()
        {
            return None;
        }
        Some(Run {
            origin: queue.smart_origin(cx)?.clone(),
            round: queue.round(),
        })
    }

    /// Draws more recommendations when the queue wants them, starting over with every new run.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.run(cx) else {
            self.supply = None;
            self.drawing = None;
            return;
        };
        if self.supply.as_ref().is_none_or(|(held, _)| *held != run) {
            self.supply = Some((run, Supply::default()));
            self.drawing = None;
        }
        if self.drawing.is_some()
            || Network::lost(cx)
            || !self.queue.read(cx).wants_recommendations()
        {
            return;
        }
        self.draw(cx);
    }

    /// Fetches the next recommendations and mixes in the ones the queue has not heard. A draw
    /// that fails leaves the supply as it was, so the next change of the queue tries again.
    fn draw(&mut self, cx: &mut Context<Self>) {
        let Some((run, supply)) = &self.supply else {
            return;
        };
        let origin = run.origin.clone();
        let Some(source) = supply.next().cloned() else {
            return;
        };
        let session = self.session.read(cx);
        let Some(client) = session.client_of(origin.shelf()) else {
            return;
        };
        let features = session.features_of(origin.shelf()).clone();
        let marks: Option<Arc<dyn AiMarks>> = match self.settings.read(cx).skip_ai_music() {
            true => features.get(),
            false => None,
        };
        let mixed = mixed(&origin, self.queue.read(cx));
        self.drawing = Some(Io::global(cx).load(
            async move {
                let (mut tracks, next) = smart::draw(&*client, &features, &mixed, source).await?;
                drop_marked(marks, &mut tracks).await;
                anyhow::Ok((tracks, next))
            },
            move |this, drawn, cx| {
                this.drawing = None;
                let (mut tracks, next) = match drawn {
                    Ok(drawn) => drawn,
                    Err(error) => {
                        log::warn!("smart shuffle: cannot draw recommendations: {error:#}");
                        return crate::noted(&error, cx);
                    }
                };
                unheard(&mut tracks, &this.queue.read(cx).ids());
                log::debug!("smart shuffle: drew {} new songs", tracks.len());
                if let Some((_, supply)) = &mut this.supply {
                    supply.landed(tracks.len(), next);
                }
                this.queue
                    .update(cx, |queue, cx| queue.recommend(tracks, origin, cx));
                this.follow(cx);
            },
            cx,
        ));
    }
}

/// What recommendations are drawn for. The saved songs have no id, so the queue's own copy of
/// them stands for the collection.
fn mixed(origin: &Origin, queue: &Queue) -> Mixed {
    match origin.whence {
        Whence::Playlist => Mixed::Playlist(origin.id.to_string()),
        _ => Mixed::Songs(
            queue
                .collection()
                .filter_map(|track| track.provider_id().map(str::to_owned))
                .collect(),
        ),
    }
}
