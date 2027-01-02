//! Scrobbling from the web server: linked accounts, linking helpers, and the worker that
//! submits earned listens to Last.fm, Libre.fm, ListenBrainz, Maloja and teal.fm.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use music::{Track, TrackId};
use scrobble::{Account, Link, Play, Secret, Service, Threshold};
use serde_json::{Value, json};
use sonora_core::{Entry, Session};

use crate::Config;

/// Every scrobbling service the server can link, in the order settings lists them.
pub fn services() -> Vec<Arc<dyn Service>> {
    scrobble::services()
}

/// Finds one service by its slug.
pub fn find(id: &str) -> Option<Arc<dyn Service>> {
    services().into_iter().find(|service| service.id() == id)
}

/// The web settings list: each service, how it links, and whether an account is stored.
pub fn accounts_json() -> Vec<Value> {
    services()
        .into_iter()
        .map(|service| {
            let account = scrobble::load(service.id());
            let link = match service.link() {
                Link::Browser => "browser",
                Link::Keys => "keys",
                Link::Token => "token",
                Link::Server => "server",
                Link::Password => "password",
            };
            json!({
                "id": service.id(),
                "link": link,
                "signup": service.signup(),
                "linked": account.linked(),
                "name": account.name,
            })
        })
        .collect()
}

/// Turns the web form fields into the secret the service asks for.
pub fn secret_for(link: Link, fields: &Value) -> Secret {
    let text = |key: &str| {
        fields
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    match link {
        Link::Browser => Secret::None,
        Link::Keys => Secret::Keys {
            key: text("key"),
            secret: text("secret"),
        },
        Link::Token => Secret::Token {
            token: text("token"),
            server: text("server"),
        },
        Link::Server => Secret::Server {
            url: text("url"),
            key: text("key"),
        },
        Link::Password => Secret::Password {
            identifier: text("identifier"),
            password: text("password"),
        },
    }
}

/// Spawns the background worker that watches the shared session and submits earned listens.
pub fn spawn_worker(_config: Arc<Config>, session: Arc<Session>) {
    tokio::spawn(async move {
        let services = services();
        let mut current: Option<Active> = None;
        let mut ticker = tokio::time::interval(Duration::from_secs(2));
        loop {
            ticker.tick().await;
            let snapshot = session.snapshot();
            let next = snapshot.current.clone();
            let same = next.as_ref().is_some_and(|entry| {
                current.as_ref().is_some_and(|held| {
                    held.generation == snapshot.generation
                        && held.entry.uid == entry.uid
                        && held.entry.id == entry.id
                })
            });
            if !same {
                if let Some(held) = current.take() {
                    submit(&services, session.library(), held).await;
                }
                if let Some(entry) = next {
                    current = Some(Active {
                        generation: snapshot.generation,
                        entry,
                        started: SystemTime::now(),
                        played_ms: 0,
                        last_position_ms: snapshot.position_ms,
                    });
                }
            }
            if let Some(held) = current.as_mut()
                && snapshot.playing
            {
                let delta = snapshot.position_ms.saturating_sub(held.last_position_ms);
                held.played_ms = held.played_ms.saturating_add(delta.min(4_000));
                held.last_position_ms = snapshot.position_ms;
            } else if let Some(held) = current.as_mut() {
                held.last_position_ms = snapshot.position_ms;
            }
            if let Some(held) = current.as_ref()
                && snapshot.position_ms >= held.entry.duration_ms
                && snapshot.playing
            {
                // The queue advances on the next client report; finish the listen here too.
            }
        }
    });
}

struct Active {
    generation: u64,
    entry: Entry,
    started: SystemTime,
    played_ms: u64,
    last_position_ms: u64,
}

fn play_of(entry: &Entry, library: &[Track], started: SystemTime) -> Play {
    let track = entry
        .id
        .as_ref()
        .and_then(|id| library.iter().find(|track| track.id.as_ref() == Some(id)));
    let artists: Vec<String> = track
        .map(|track| {
            track
                .artist_refs
                .iter()
                .map(|artist| artist.name.clone())
                .filter(|name| !name.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();
    let artist = artists
        .first()
        .cloned()
        .unwrap_or_else(|| entry.artists.clone());
    Play {
        artist,
        title: track.map_or_else(|| entry.name.clone(), |track| track.name.clone()),
        album: track
            .map(|track| track.album.to_string())
            .filter(|album| !album.is_empty()),
        duration: Duration::from_millis(entry.duration_ms),
        at: started,
        isrc: track.and_then(|track| track.meta.isrc.clone()),
        artists,
        track_number: track
            .and_then(|track| (track.track_number > 0).then_some(track.track_number)),
        disc_number: track.and_then(|track| (track.disc_number > 0).then_some(track.disc_number)),
        source: None,
    }
}

async fn submit(services: &[Arc<dyn Service>], library: Vec<Track>, held: Active) {
    let Some(id) = held.entry.id.as_ref() else {
        return;
    };
    if matches!(id, TrackId::Station(_)) {
        return;
    }
    let play = play_of(&held.entry, &library, held.started);
    let played = Duration::from_millis(held.played_ms);
    let threshold = Threshold::default();
    for service in services {
        let account: Account = scrobble::load(service.id());
        if !account.linked() || !service.earned(&play, played, threshold) {
            continue;
        }
        if let Err(error) = service
            .scrobble(&account, std::slice::from_ref(&play))
            .await
        {
            log::warn!("scrobble: {} refused a listen: {error:#}", service.id());
        }
    }
}
