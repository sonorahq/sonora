//! The active queue exposed to consumers, independent of where playback happens.

use gpui::{App, Entity};
use music::Track;

use crate::{Devices, Elsewhere, Origin, Queue, QueueKind, QueuePosition, QueueSections};

/// A cheap handle to the active play order. Only requested tracks are copied from the local
/// queue or remote metadata cache, never the whole playlist.
#[derive(Clone)]
pub struct QueueView {
    source: Source,
    /// Whether the other device lets this one change its queue.
    editable: bool,
    pub sections: QueueSections,
    pub playing: bool,
}

#[derive(Clone)]
enum Source {
    Local(Entity<Queue>),
    Remote(Entity<Devices>),
}

/// A specific occurrence selected from another device's queue.
#[derive(Clone)]
pub struct RemoteQueuePick {
    pub(crate) device: String,
    pub(crate) track: music::connect::QueuedTrack,
    pub(crate) forward: bool,
    pub(crate) context: Option<music::connect::Collection>,
}

impl QueueView {
    pub(crate) fn new(
        queue: Entity<Queue>,
        remote: Option<(Entity<Devices>, Elsewhere)>,
        playing: bool,
        cx: &App,
    ) -> Self {
        let (source, editable, sections, playing) = match remote {
            Some((devices, remote)) => {
                let there = devices.read(cx);
                let (editable, sections) = (there.edits(), there.queue_sections());
                let playing = remote.state.playing;
                (Source::Remote(devices), editable, sections, playing)
            }
            None => {
                let sections = queue.read(cx).sections.clone();
                (Source::Local(queue), true, sections, playing)
            }
        };
        Self {
            source,
            editable,
            sections,
            playing,
        }
    }

    /// Whether songs can be moved, added and removed. Another Sonora app allows it, while the devices of a
    /// provider only play what they hold.
    pub fn editable(&self) -> bool {
        self.editable
    }

    /// Whether the queue is the one of this app, with its history and its suggestions to change as well.
    pub fn is_own(&self) -> bool {
        matches!(self.source, Source::Local(_))
    }

    /// Changes with the order of the songs. The numbers of this queue and of another device's never meet.
    pub fn revision(&self, cx: &App) -> u64 {
        match &self.source {
            Source::Local(queue) => queue.read(cx).revision(),
            Source::Remote(devices) => devices.read(cx).queue_revision(),
        }
    }

    /// Whether Clear has something to drop.
    pub fn can_clear(&self, cx: &App) -> bool {
        match &self.source {
            Source::Local(queue) => queue.read(cx).can_clear(),
            Source::Remote(_) => {
                let mut upcoming = (0..self.sections.upcoming).map(QueuePosition::Upcoming);
                self.editable
                    && upcoming
                        .any(|position| self.sections.kind(position) != Some(QueueKind::Suggested))
            }
        }
    }

    /// The occurrence ids of the upcoming songs, in their order.
    pub fn upcoming_uids(&self, cx: &App) -> Vec<String> {
        match &self.source {
            Source::Local(queue) => {
                let uids = queue.read(cx).upcoming_uids();
                uids.map(str::to_owned).collect()
            }
            Source::Remote(_) => (0..self.sections.upcoming)
                .map_while(|at| self.uid(QueuePosition::Upcoming(at), cx))
                .collect(),
        }
    }

    /// The occurrence ids of the songs played before, in their order.
    pub fn past_uids(&self, cx: &App) -> Vec<String> {
        match &self.source {
            Source::Local(queue) => {
                let uids = queue.read(cx).past_uids();
                uids.map(str::to_owned).collect()
            }
            Source::Remote(_) => (0..self.sections.past)
                .map_while(|at| self.uid(QueuePosition::Past(at), cx))
                .collect(),
        }
    }

    pub fn origin(&self, cx: &App) -> Option<Origin> {
        match &self.source {
            Source::Local(queue) => queue.read(cx).origin().cloned(),
            Source::Remote(devices) => devices.read(cx).origin(cx),
        }
    }

    /// Why the track at `position` is in the queue, when the source knows. A queue steered
    /// on another device only says so for its upcoming tracks.
    pub fn kind(&self, position: QueuePosition, cx: &App) -> Option<QueueKind> {
        match &self.source {
            Source::Local(queue) => queue.read(cx).kind(position),
            Source::Remote(_) => self.sections.kind(position),
        }
    }

    pub fn remote_pick(&self, position: QueuePosition, cx: &App) -> Option<RemoteQueuePick> {
        match &self.source {
            Source::Remote(devices) => devices.read(cx).queue_jump(position),
            Source::Local(_) => None,
        }
    }

    /// Uses the occurrence identity from the queue being shown.
    pub fn uid(&self, position: QueuePosition, cx: &App) -> Option<String> {
        match &self.source {
            Source::Local(queue) => queue.read(cx).uid(position).map(str::to_owned),
            Source::Remote(devices) => devices.read(cx).queue_uid(position),
        }
    }

    /// Whether the provider mixed the song at `position` in as a recommendation.
    pub fn recommended(&self, position: QueuePosition, cx: &App) -> bool {
        match &self.source {
            Source::Local(queue) => queue.read(cx).recommended(position),
            Source::Remote(devices) => devices.read(cx).queue_recommended(position),
        }
    }

    pub fn track(&self, position: QueuePosition, cx: &App) -> Option<Track> {
        match &self.source {
            Source::Local(queue) => {
                let queue = queue.read(cx);
                match position {
                    QueuePosition::Past(at) => queue.past().nth(at),
                    QueuePosition::Current => queue.current(),
                    QueuePosition::Upcoming(at) => queue.upcoming().nth(at),
                }
                .cloned()
            }
            Source::Remote(devices) => devices.read(cx).queue_tracks(position),
        }
    }
}
