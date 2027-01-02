//! The browser tabs and devices that are talking to this server right now, kept for the
//! "Play on" picker so playback can be moved between them without another app.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::watch;

/// How long a client that stops checking in is still shown as connected.
const TTL: Duration = Duration::from_secs(45);
/// The longest name or kind a client may send.
const TEXT_LIMIT: usize = 48;
/// The kinds the page uses for its icons.
const KINDS: [&str; 4] = ["desktop", "phone", "tablet", "other"];

/// One live browser client, as the API lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ClientView {
    pub id: String,
    pub name: String,
    pub kind: String,
}

struct Record {
    name: String,
    kind: String,
    last_seen: Instant,
}

/// Live client presence shared by the HTTP handlers and the event stream.
pub struct Clients {
    live: Mutex<HashMap<String, Record>>,
    updates: std::sync::Arc<watch::Sender<u64>>,
}

impl Clients {
    pub fn new(updates: std::sync::Arc<watch::Sender<u64>>) -> Self {
        Self {
            live: Mutex::new(HashMap::new()),
            updates,
        }
    }

    /// Adds or refreshes `id`, announcing a change only when its name or kind changed or it just
    /// appeared, so an ordinary presence ping does not wake every event stream.
    pub fn register(&self, id: &str, name: &str, kind: &str) {
        let name = clean(name, "Sonora device");
        let kind = clean(kind, "other").to_ascii_lowercase();
        let kind = match KINDS.contains(&kind.as_str()) {
            true => kind,
            false => "other".to_owned(),
        };
        let changed = {
            let mut live = self.lock();
            let now = Instant::now();
            match live.get_mut(id) {
                Some(record) => {
                    let changed = record.name != name || record.kind != kind;
                    record.name = name;
                    record.kind = kind;
                    record.last_seen = now;
                    changed
                }
                None => {
                    live.insert(
                        id.to_owned(),
                        Record {
                            name,
                            kind,
                            last_seen: now,
                        },
                    );
                    true
                }
            }
        };
        if changed {
            bump(&self.updates);
        }
    }

    /// Marks a known client as still alive without announcing anything.
    pub fn touch(&self, id: &str) {
        let mut live = self.lock();
        if let Some(record) = live.get_mut(id) {
            record.last_seen = Instant::now();
        }
    }

    /// Drops a client that said it is leaving.
    pub fn remove(&self, id: &str) {
        let removed = self.lock().remove(id).is_some();
        if removed {
            bump(&self.updates);
        }
    }

    /// The live clients, freshest names first, dropping any that stopped checking in.
    pub fn list(&self) -> Vec<ClientView> {
        let mut live = self.lock();
        let before = live.len();
        live.retain(|_, record| record.last_seen.elapsed() < TTL);
        let removed = live.len() != before;
        let mut listed: Vec<ClientView> = live
            .iter()
            .map(|(id, record)| ClientView {
                id: id.clone(),
                name: record.name.clone(),
                kind: record.kind.clone(),
            })
            .collect();
        drop(live);
        listed.sort_by(|one, other| {
            one.name
                .to_lowercase()
                .cmp(&other.name.to_lowercase())
                .then_with(|| one.id.cmp(&other.id))
        });
        if removed {
            bump(&self.updates);
        }
        listed
    }

    /// Whether `id` is currently listed.
    pub fn has(&self, id: &str) -> bool {
        self.list().iter().any(|client| client.id == id)
    }

    /// Drops clients that stopped checking in and wakes the event stream when that changed.
    pub fn prune(&self) {
        let mut live = self.lock();
        let before = live.len();
        live.retain(|_, record| record.last_seen.elapsed() < TTL);
        let removed = live.len() != before;
        drop(live);
        if removed {
            bump(&self.updates);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Record>> {
        self.live
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Wakes everything that watches the server's revision counter.
pub fn bump(updates: &watch::Sender<u64>) {
    updates.send_modify(|value| *value = value.wrapping_add(1));
}

fn clean(text: &str, fallback: &str) -> String {
    let trimmed: String = text
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(TEXT_LIMIT)
        .collect();
    match trimmed.is_empty() {
        true => fallback.to_owned(),
        false => trimmed,
    }
}
