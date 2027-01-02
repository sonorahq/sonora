//! Provider Connect devices for the web server: Cast screens discovered by the signed-in
//! YouTube source, and the handoff of the server's current playback to one of them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime};

use music::connect::{
    Connect, Device, DeviceKind, Mode, QueuedTrack, Request, Roster, Snapshot as ConnectSnapshot,
};
use music::{TrackId, connect::Event};
use serde::Deserialize;
use serde_json::{Value, json};
use server_core::Session;

use crate::Config;
use crate::sources::{Sources, unscope};

struct Shared {
    links: HashMap<&'static str, Arc<Connect>>,
    rosters: Mutex<HashMap<&'static str, Roster>>,
    sources: Option<Arc<Sources>>,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// Starts collecting provider device rosters once for this process.
pub fn start(sources: Option<Arc<Sources>>) {
    let handles = sources
        .as_ref()
        .map(|sources| sources.connect_handles())
        .unwrap_or_default();
    let mut links = HashMap::new();
    let mut receivers = Vec::new();
    for (source, connect) in handles {
        if let Some(events) = connect.events() {
            connect.send(Request::Mode(Mode::Observe));
            links.insert(source, connect);
            receivers.push((source, events));
        }
    }
    let shared = Arc::new(Shared {
        links,
        rosters: Mutex::new(HashMap::new()),
        sources,
    });
    if SHARED.set(shared.clone()).is_err() {
        return;
    }
    for (source, mut events) in receivers {
        let shared = shared.clone();
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                if let Event::Roster(roster) = event {
                    shared
                        .rosters
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(source, roster);
                }
            }
        });
    }
}

/// The discovered provider devices, flattened with the source each belongs to.
pub fn devices_json() -> Value {
    let Some(shared) = SHARED.get() else {
        return json!({"devices": []});
    };
    let rosters = shared
        .rosters
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut devices = Vec::new();
    for (source, roster) in rosters.iter() {
        for device in &roster.devices {
            devices.push(device_json(source, device));
        }
    }
    json!({"devices": devices})
}

fn device_json(source: &str, device: &Device) -> Value {
    let kind = match device.kind {
        DeviceKind::Computer => "computer",
        DeviceKind::Phone => "phone",
        DeviceKind::Tablet => "tablet",
        DeviceKind::Speaker => "speaker",
        DeviceKind::Tv => "tv",
        DeviceKind::Console => "console",
        DeviceKind::Car => "car",
        DeviceKind::Other => "other",
    };
    json!({
        "source": source,
        "id": device.id,
        "name": device.name,
        "kind": kind,
        "volume": device.volume,
    })
}

/// What the picker posts to hand playback to a provider device.
#[derive(Deserialize)]
pub struct Transfer {
    pub source: String,
    pub device: String,
}

/// Hands the current server playback to a provider device.
pub fn transfer(wanted: &Transfer, config: &Config, session: &Session) -> Result<(), String> {
    let shared = SHARED
        .get()
        .ok_or_else(|| "no provider devices".to_owned())?;
    let connect = shared
        .links
        .get(wanted.source.as_str())
        .ok_or_else(|| "unknown provider source".to_owned())?;
    let snapshot = session.snapshot();
    if let Some(current) = snapshot.current.as_ref() {
        let raw = current
            .id
            .as_ref()
            .and_then(TrackId::provider)
            .and_then(|text| {
                shared.sources.as_ref().and_then(|sources| {
                    let _ = sources;
                    unscope(&wanted.source, text)
                })
            })
            .map(str::to_owned);
        if let Some(id) = raw {
            let track = QueuedTrack {
                id,
                uid: current.uid.clone(),
                queued: false,
                suggested: false,
                added_by: None,
                recommended: false,
            };
            let published = ConnectSnapshot {
                track: Some(track),
                previous: Vec::new(),
                upcoming: Vec::new(),
                context: None,
                index: None,
                playing: snapshot.playing,
                position: Duration::from_millis(snapshot.position_ms),
                duration: Duration::from_millis(current.duration_ms),
                volume: 1.0,
                shuffle: Some(snapshot.shuffle.into()),
                repeat: None,
                autoplay: None,
                stamp: Some(SystemTime::now()),
            };
            connect.send(Request::Publish(Some(Arc::new(published))));
        }
    }
    let _ = config;
    connect.send(Request::Transfer(wanted.device.clone()));
    Ok(())
}
