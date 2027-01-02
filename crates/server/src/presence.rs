//! Optional Discord Rich Presence driven by the web server's playback session.

use std::sync::Arc;
use std::time::Duration;

use discord_rich_presence::{DiscordIpc, DiscordIpcClient, activity};
use server_core::{Session, Snapshot};

use crate::Config;
use crate::store::DesktopSettings;

/// Sonora's Discord application id, shared with the desktop app's presence.
const APPLICATION_ID: &str = "1547350467904806923";

/// Starts the background thread that mirrors the shared session into Discord while the
/// desktop preference is enabled.
pub fn spawn_discord(config: Arc<Config>, session: Arc<Session>) {
    std::thread::spawn(move || run(&config, &session));
}

/// One activity change worth sending to Discord.
struct Presence {
    key: String,
    details: String,
    state: Option<String>,
    started_at: Option<i64>,
    ends_at: Option<i64>,
}

fn run(config: &Config, session: &Session) {
    let mut client = DiscordIpcClient::new(APPLICATION_ID);
    let mut connected = false;
    let mut shown: Option<String> = None;
    loop {
        let settings = match config.store.desktop_settings() {
            Ok(settings) => settings,
            Err(error) => {
                log::warn!("discord: cannot read desktop settings: {error:#}");
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
        };
        let snapshot = session.snapshot();
        let wanted = if settings.discord_presence {
            presence_for(&snapshot, &settings)
        } else {
            None
        };

        if !settings.discord_presence {
            if connected {
                let _ = client.clear_activity();
                let _ = client.recv();
                let _ = client.close();
            }
            connected = false;
            shown = None;
            std::thread::sleep(Duration::from_secs(2));
            continue;
        }

        let key = wanted.as_ref().map(|presence| presence.key.clone());
        if key == shown {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        if !connected {
            if let Err(error) = client.connect() {
                log::debug!("discord: waiting for Discord: {error}");
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
            connected = true;
        }
        let answer = match wanted.as_ref() {
            Some(presence) => {
                let mut activity = activity::Activity::new()
                    .activity_type(activity::ActivityType::Listening)
                    .details(&presence.details);
                if let Some(state) = presence.state.as_deref() {
                    activity = activity.state(state);
                }
                if let Some(started_at) = presence.started_at {
                    let mut timestamps = activity::Timestamps::new().start(started_at);
                    if let Some(ends_at) = presence.ends_at {
                        timestamps = timestamps.end(ends_at);
                    }
                    activity = activity.timestamps(timestamps);
                }
                client
                    .set_activity(activity)
                    .and_then(|()| client.recv().map(|_| ()))
            }
            None => client
                .clear_activity()
                .and_then(|()| client.recv().map(|_| ())),
        };
        match answer {
            Ok(()) => shown = key,
            Err(error) => {
                log::debug!("discord: cannot show the presence: {error}");
                let _ = client.close();
                connected = false;
                std::thread::sleep(Duration::from_secs(3));
                continue;
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The presence for the current snapshot, or `None` when nothing should be shown.
fn presence_for(snapshot: &Snapshot, settings: &DesktopSettings) -> Option<Presence> {
    let current = snapshot.current.as_ref()?;
    if !snapshot.playing && !settings.discord_show_paused {
        return None;
    }
    let playing = snapshot.playing;
    let album = settings
        .discord_show_album
        .then_some(current.album.trim())
        .filter(|album| !album.is_empty());
    let state = match (current.artists.trim(), album) {
        ("", Some(album)) => Some(album.to_owned()),
        ("", None) => None,
        (artists, Some(album)) => Some(format!("{artists} — {album}")),
        (artists, None) => Some(artists.to_owned()),
    };
    let key = format!(
        "{}:{}:{}:{}:{}",
        current.uid,
        snapshot.generation,
        playing,
        settings.discord_show_album,
        state.as_deref().unwrap_or_default()
    );
    let now = jiff::Timestamp::now().as_millisecond() / 1000;
    let position = (snapshot.position_ms / 1000) as i64;
    let duration = (current.duration_ms / 1000) as i64;
    let started_at = playing.then_some(now - position);
    let ends_at = playing
        .then_some(now - position + duration)
        .filter(|_| duration > 0);
    Some(Presence {
        key,
        details: current.name.clone(),
        state,
        started_at,
        ends_at,
    })
}
