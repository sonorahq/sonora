//! A Jam guest's queue additions, which go to the shared queue rather than this device's.

use std::time::Duration;

use tokio::time::Instant;

use super::Worker;
use music::connect::{Event, Mode};
use spotifyapis::id::{track_id as uri_id, track_uri};
use spotifyapis::proto::connect_state::TransferState;

/// How long a sent guest addition waits to appear in a Jam playback transfer.
const JAM_QUEUE_WAIT: Duration = Duration::from_secs(15);
/// An occurrence marker that can survive a host assigning its own queue uid.
const JAM_ADD_MARKER: &str = "sonora_queue_request";

/// An addition the Jam accepted but that has not been seen in the shared queue yet.
pub(super) struct JamAdd {
    /// The Jam the addition went to. A different or ended Jam drops it.
    jam: String,
    uid: String,
    id: String,
    /// Some hosts replace the uid. In that case the shared queue must hold one more copy.
    copies: usize,
    deadline: Instant,
}

impl Worker {
    /// Sends guest additions to the Jam's command service. A successful request is not proof
    /// that the host queued the song; that waits for its occurrence in a playback transfer.
    pub(super) async fn jam_enqueue(&mut self, ids: Vec<String>) {
        let jam = self
            .jam
            .as_ref()
            .and_then(Option::as_ref)
            .filter(|read| !read.jam.owner && super::jam::is_path_id(&read.id, "_-"))
            .map(|read| read.id.clone());
        let Some(jam) = jam.filter(|_| self.mode == Mode::Publish && self.dealer_ready()) else {
            self.out
                .send(Event::JamQueueFailed { unconfirmed: false })
                .ok();
            return;
        };
        let device = self.session.device_id().to_owned();
        for id in ids {
            let uid = format!("sonora-{:016x}", fastrand::u64(..));
            let present = self.now.as_ref().map_or(0, |now| {
                now.track
                    .iter()
                    .chain(&now.upcoming)
                    .filter(|track| track.queued && track.id == id)
                    .count()
            });
            let sent = self
                .jam_adds
                .iter()
                .filter(|add| add.id == id)
                .map(|add| add.copies)
                .max()
                .unwrap_or(0);
            let uri = track_uri(&id);
            let added = self
                .session
                .api()
                .add_to_jam_queue(&jam, &device, &uri, &uid, JAM_ADD_MARKER)
                .await;
            match added {
                Ok(()) => self.jam_adds.push(JamAdd {
                    jam: jam.clone(),
                    uid,
                    id,
                    copies: present.max(sent) + 1,
                    deadline: Instant::now() + JAM_QUEUE_WAIT,
                }),
                Err(error) => {
                    log::warn!("connect: cannot add to the jam queue: {error}");
                    self.out
                        .send(Event::JamQueueFailed { unconfirmed: false })
                        .ok();
                    break;
                }
            }
        }
    }

    /// Drops the additions sent to any Jam but `current`, so a Jam this device left neither
    /// reports them as unconfirmed nor counts them against a later addition.
    pub(super) fn forget_jam_adds(&mut self, current: Option<&str>) {
        self.jam_adds
            .retain(|add| Some(add.jam.as_str()) == current);
    }

    /// When the oldest unconfirmed addition gives up waiting.
    pub(super) fn jam_add_deadline(&self) -> Option<Instant> {
        self.jam_adds.iter().map(|add| add.deadline).min()
    }

    /// Drops the additions that waited too long and says the Jam did not confirm them.
    pub(super) fn jam_adds_expired(&mut self) {
        let now = Instant::now();
        self.jam_adds.retain(|add| add.deadline > now);
        self.out
            .send(Event::JamQueueFailed { unconfirmed: true })
            .ok();
    }

    /// Confirms guest additions from the shared queue, even if the host renumbered the entry.
    pub(super) fn confirm_jam_adds(&mut self, state: &TransferState) {
        let Some(queue) = &state.queue else {
            return;
        };
        self.jam_adds.retain(|add| {
            let mut copies = 0;
            for track in &queue.tracks {
                if track.uid.as_ref() == Some(&add.uid)
                    || track.metadata.get(JAM_ADD_MARKER) == Some(&add.uid)
                {
                    return false;
                }
                let id = track.uri.as_deref().and_then(uri_id);
                if id == Some(add.id.as_str()) {
                    copies += 1;
                }
            }
            copies < add.copies
        });
    }
}
