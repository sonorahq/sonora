//! Listener state the web server keeps between visits: pinned targets, recent plays, and
//! playlists. It lives in the server's SQLite file beside the saved queue.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use music::RadioStation;
use ring::rand::{SecureRandom as _, SystemRandom};
use rusqlite::{Connection, OptionalExtension as _, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use server_core::Entry;
use storage::Database;

/// The `app_state` keys the server keeps its own JSON under.
const PINS_KEY: &str = "server.pins";
const HISTORY_KEY: &str = "server.history";
const SETTINGS_KEY: &str = "server.settings";
const ROOT_KEY: &str = "server.library_root";
const EQUALIZER_KEY: &str = "server.equalizer";
const PLAYBACK_KEY: &str = "server.playback";
const DESKTOP_KEY: &str = "server.desktop";
const BACKGROUND_KEY: &str = "server.background";
const STATIONS_KEY: &str = "server.radio_stations";
/// The largest background image data URL the store accepts.
const BACKGROUND_LIMIT: usize = 4_500_000;
/// How many recently played tracks the page can remember.
const HISTORY_LIMIT: usize = 50;
/// The longest playlist name the server stores.
const NAME_LIMIT: usize = 120;

/// What a pin points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PinKind {
    Track,
    Album,
    Artist,
    Playlist,
}

/// A pinned track, album, artist or playlist.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub kind: PinKind,
    pub id: String,
}

/// A stored playlist with its tracks in order.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub track_ids: Vec<String>,
}

/// One saved equalizer curve.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqualizerProfile {
    pub name: String,
    pub preamp_db: f64,
    pub bands: Vec<f64>,
}

impl Default for EqualizerProfile {
    fn default() -> Self {
        Self {
            name: String::new(),
            preamp_db: 0.0,
            bands: vec![0.0; 10],
        }
    }
}

/// The equalizer's enabled state, curve and saved profiles.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqualizerSettings {
    pub enabled: bool,
    pub preamp_db: f64,
    pub bands: Vec<f64>,
    pub profiles: Vec<EqualizerProfile>,
}

impl Default for EqualizerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            preamp_db: 0.0,
            bands: vec![0.0; 10],
            profiles: Vec::new(),
        }
    }
}

impl EqualizerSettings {
    /// Clamps the curve and stored profiles into the ranges the audio equalizer accepts.
    pub fn sanitized(mut self) -> Self {
        let clean_bands = |bands: Vec<f64>| -> Vec<f64> {
            let mut bands: Vec<f64> = bands
                .into_iter()
                .take(10)
                .map(|gain| {
                    if gain.is_finite() {
                        gain.clamp(-24.0, 24.0)
                    } else {
                        0.0
                    }
                })
                .collect();
            bands.resize(10, 0.0);
            bands
        };
        self.preamp_db = if self.preamp_db.is_finite() {
            self.preamp_db.clamp(-30.0, 12.0)
        } else {
            0.0
        };
        self.bands = clean_bands(self.bands);
        self.profiles = self
            .profiles
            .into_iter()
            .filter_map(|profile| {
                let name = profile.name.trim().chars().take(60).collect::<String>();
                (!name.is_empty()).then(|| EqualizerProfile {
                    name,
                    preamp_db: if profile.preamp_db.is_finite() {
                        profile.preamp_db.clamp(-30.0, 12.0)
                    } else {
                        0.0
                    },
                    bands: clean_bands(profile.bands),
                })
            })
            .collect();
        self
    }
}

/// Loudness normalisation and gapless playback preferences.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaybackSettings {
    pub normalisation: bool,
    pub gapless: bool,
    #[serde(default)]
    pub crossfade_ms: u32,
}

impl Default for PlaybackSettings {
    fn default() -> Self {
        Self {
            normalisation: false,
            gapless: true,
            crossfade_ms: 0,
        }
    }
}

/// Desktop-side integrations the server can still offer to a web client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopSettings {
    pub discord_presence: bool,
    pub discord_show_paused: bool,
    pub discord_show_album: bool,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            discord_presence: false,
            discord_show_paused: false,
            discord_show_album: true,
        }
    }
}

/// The web shell's preferences, stored as one JSON value in the server's database.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebSettings {
    pub language: String,
    pub theme: String,
    pub font: String,
    pub rounding: String,
    pub density: String,
    pub background_opacity: u8,
    pub background_blur: u8,
    pub sidebar_order: Vec<String>,
    pub sidebar_hidden: Vec<String>,
    pub sidebar_pins: bool,
}

/// The languages the desktop Fluent catalogs ship, besides the system default.
const LANGUAGES: &[&str] = &[
    "system", "en-US", "de", "es", "ca", "fr", "it", "id", "ja", "ko", "ru", "uk", "pl", "cs",
    "pt-BR", "pt-PT", "zh-CN", "zh-TW", "tr", "sq", "vi", "fa",
];

/// The sidebar rows the web shell can arrange and hide.
const SIDEBAR_ITEMS: &[&str] = &[
    "home",
    "search",
    "recents",
    "radio",
    "picks",
    "releases",
    "sources",
    "songs",
    "folders",
    "albums",
    "artists",
    "playlists",
    "pins",
    "account",
    "settings",
];

impl Default for WebSettings {
    fn default() -> Self {
        Self {
            language: "system".to_owned(),
            theme: "system".to_owned(),
            font: "system".to_owned(),
            rounding: "rounded".to_owned(),
            density: "regular".to_owned(),
            background_opacity: 60,
            background_blur: 0,
            sidebar_order: Vec::new(),
            sidebar_hidden: Vec::new(),
            sidebar_pins: true,
        }
    }
}

impl WebSettings {
    /// Keeps each preference on a value the shell knows, falling back per field.
    pub fn sanitized(self) -> Self {
        let fallback = Self::default();
        let pick = |value: &str, allowed: &[&str], default: &str| {
            if allowed.contains(&value) {
                value.to_owned()
            } else {
                default.to_owned()
            }
        };
        Self {
            language: pick(&self.language, LANGUAGES, &fallback.language),
            theme: pick(&self.theme, &["system", "light", "dark"], &fallback.theme),
            font: pick(&self.font, &["system", "serif", "mono"], &fallback.font),
            rounding: pick(
                &self.rounding,
                &["square", "subtle", "rounded", "round"],
                &fallback.rounding,
            ),
            density: pick(
                &self.density,
                &["compact", "regular", "spacious"],
                &fallback.density,
            ),
            background_opacity: self.background_opacity.min(100),
            background_blur: self.background_blur.min(24),
            sidebar_order: clean_sidebar_list(self.sidebar_order),
            sidebar_hidden: clean_sidebar_list(self.sidebar_hidden),
            sidebar_pins: self.sidebar_pins,
        }
    }
}

fn clean_sidebar_list(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| SIDEBAR_ITEMS.contains(&value.as_str()) && seen.insert(value.clone()))
        .collect()
}

/// One recently played track as the library endpoint returns it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub title: String,
    pub artists: String,
    pub album: String,
    pub duration_ms: u64,
    pub playable: bool,
    pub played_at: i64,
}

/// The persisted side of the web library. Every method is safe to call from concurrent requests.
pub struct LibraryStore {
    path: PathBuf,
    database: Database,
    writes: Mutex<()>,
}

impl LibraryStore {
    /// Opens the server's database at `path`, creating the shared schema when missing.
    pub fn open(path: PathBuf) -> Self {
        Self {
            database: Database::at(path.clone()),
            path,
            writes: Mutex::new(()),
        }
    }

    /// The SQLite file this store keeps its state in.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.writes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn connection(&self) -> Result<Connection> {
        self.database.open().context("cannot open the server store")
    }

    /// Every pinned target, oldest pin first.
    pub fn pins(&self) -> Result<Vec<Pin>> {
        let _guard = self.lock();
        let connection = self.connection()?;
        read_state(&connection, PINS_KEY)
    }

    /// Pins or unpins one target and answers the pinned set.
    pub fn set_pin(&self, pin: Pin, pinned: bool) -> Result<Vec<Pin>> {
        let _guard = self.lock();
        let connection = self.connection()?;
        let mut pins: Vec<Pin> = read_state(&connection, PINS_KEY)?;
        pins.retain(|known| known != &pin);
        if pinned {
            pins.push(pin);
        }
        write_state(&connection, PINS_KEY, &pins)?;
        Ok(pins)
    }

    /// The saved appearance and language preferences.
    pub fn settings(&self) -> Result<WebSettings> {
        let _guard = self.lock();
        let connection = self.connection()?;
        let settings: WebSettings = read_state(&connection, SETTINGS_KEY)?;
        Ok(settings.sanitized())
    }

    /// Replaces the saved preferences and answers what was kept.
    pub fn set_settings(&self, settings: WebSettings) -> Result<WebSettings> {
        let settings = settings.sanitized();
        let _guard = self.lock();
        let connection = self.connection()?;
        write_state(&connection, SETTINGS_KEY, &settings)?;
        Ok(settings)
    }

    /// The saved loudness normalisation and gapless playback preferences.
    pub fn playback_settings(&self) -> Result<PlaybackSettings> {
        let _guard = self.lock();
        let connection = self.connection()?;
        read_state(&connection, PLAYBACK_KEY)
    }

    /// Replaces the playback tuning preferences.
    pub fn set_playback_settings(&self, settings: PlaybackSettings) -> Result<PlaybackSettings> {
        let settings = PlaybackSettings {
            normalisation: settings.normalisation,
            gapless: settings.gapless,
            crossfade_ms: settings.crossfade_ms.min(12_000),
        };
        let _guard = self.lock();
        let connection = self.connection()?;
        write_state(&connection, PLAYBACK_KEY, &settings)?;
        Ok(settings)
    }

    /// The saved desktop integration preferences.
    pub fn desktop_settings(&self) -> Result<DesktopSettings> {
        let _guard = self.lock();
        let connection = self.connection()?;
        read_state(&connection, DESKTOP_KEY)
    }

    /// Replaces the desktop integration preferences.
    pub fn set_desktop_settings(&self, settings: DesktopSettings) -> Result<DesktopSettings> {
        let _guard = self.lock();
        let connection = self.connection()?;
        write_state(&connection, DESKTOP_KEY, &settings)?;
        Ok(settings)
    }

    /// The saved equalizer curve and profiles.
    pub fn equalizer(&self) -> Result<EqualizerSettings> {
        let _guard = self.lock();
        let connection = self.connection()?;
        let settings: EqualizerSettings = read_state(&connection, EQUALIZER_KEY)?;
        Ok(settings.sanitized())
    }

    /// Replaces the equalizer curve and profiles.
    pub fn set_equalizer(&self, settings: EqualizerSettings) -> Result<EqualizerSettings> {
        let settings = settings.sanitized();
        let _guard = self.lock();
        let connection = self.connection()?;
        write_state(&connection, EQUALIZER_KEY, &settings)?;
        Ok(settings)
    }

    /// The library folder chosen from the web UI, when one was saved.
    pub fn library_root(&self) -> Result<Option<String>> {
        let _guard = self.lock();
        let connection = self.connection()?;
        read_state(&connection, ROOT_KEY)
    }

    /// Remembers the library folder the web UI picked.
    pub fn set_library_root(&self, root: Option<&str>) -> Result<Option<String>> {
        let value = root.map(str::to_owned);
        let _guard = self.lock();
        let connection = self.connection()?;
        write_state(&connection, ROOT_KEY, &value)?;
        Ok(value)
    }

    /// The background image data URL, when one is set.
    pub fn background(&self) -> Result<Option<String>> {
        let _guard = self.lock();
        let connection = self.connection()?;
        let data: Option<String> = read_state(&connection, BACKGROUND_KEY)?;
        Ok(data.filter(|data| valid_background(data)))
    }

    /// Saves or clears the background image, refusing anything but a modest image data URL.
    pub fn set_background(&self, data: Option<String>) -> Result<Option<String>> {
        if let Some(data) = &data
            && !valid_background(data)
        {
            bail!("not a background image");
        }
        let _guard = self.lock();
        let connection = self.connection()?;
        write_state(&connection, BACKGROUND_KEY, &data)?;
        Ok(data)
    }

    /// The listener's saved radio stations, in the order they were added or moved.
    pub fn radio_stations(&self) -> Result<Vec<RadioStation>> {
        let _guard = self.lock();
        let connection = self.connection()?;
        read_state(&connection, STATIONS_KEY)
    }

    /// Replaces the saved radio stations.
    pub fn set_radio_stations(&self, stations: &[RadioStation]) -> Result<()> {
        let _guard = self.lock();
        let connection = self.connection()?;
        write_state(&connection, STATIONS_KEY, &stations)
    }

    /// Recently played tracks, newest first.
    pub fn history(&self) -> Result<Vec<HistoryEntry>> {
        let _guard = self.lock();
        let connection = self.connection()?;
        read_state(&connection, HISTORY_KEY)
    }

    /// Moves the track of `entry` to the front of the recent history.
    pub fn record_play(&self, entry: &Entry) -> Result<()> {
        let Some(id) = entry.id.as_ref().map(ToString::to_string) else {
            return Ok(());
        };
        let _guard = self.lock();
        let connection = self.connection()?;
        let mut history: Vec<HistoryEntry> = read_state(&connection, HISTORY_KEY)?;
        history.retain(|known| known.id != id);
        history.insert(
            0,
            HistoryEntry {
                id,
                title: entry.name.clone(),
                artists: entry.artists.clone(),
                album: entry.album.clone(),
                duration_ms: entry.duration_ms,
                playable: entry.playable,
                played_at: now(),
            },
        );
        history.truncate(HISTORY_LIMIT);
        write_state(&connection, HISTORY_KEY, &history)
    }

    /// Every playlist with its tracks in order, newest change first.
    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        let _guard = self.lock();
        let connection = self.connection()?;
        let mut statement = connection
            .prepare("SELECT id, name FROM playlists ORDER BY modified_at DESC, name")
            .context("cannot read playlists")?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .context("cannot list playlists")?;
        let mut playlists = Vec::new();
        for row in rows {
            let (id, name) = row.context("cannot read a playlist row")?;
            let track_ids = playlist_track_ids(&connection, &id)?;
            playlists.push(Playlist {
                id,
                name,
                track_ids,
            });
        }
        Ok(playlists)
    }

    /// Creates a playlist named `name`, trimmed and non-empty.
    pub fn create_playlist(&self, name: &str) -> Result<Playlist> {
        let name = clean_name(name)?;
        let mut bytes = [0u8; 12];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| anyhow::anyhow!("cannot generate a playlist id"))?;
        let id = format!("playlist-{}", URL_SAFE_NO_PAD.encode(bytes));
        let _guard = self.lock();
        let connection = self.connection()?;
        connection
            .execute(
                "INSERT INTO playlists (id, name, modified_at) VALUES (?1, ?2, ?3)",
                params![id, name, now()],
            )
            .context("cannot create a playlist")?;
        Ok(Playlist {
            id,
            name,
            track_ids: Vec::new(),
        })
    }

    /// Renames playlist `id`, or answers `None` when it does not exist.
    pub fn rename_playlist(&self, id: &str, name: &str) -> Result<Option<Playlist>> {
        let name = clean_name(name)?;
        let _guard = self.lock();
        let connection = self.connection()?;
        let changed = connection
            .execute(
                "UPDATE playlists SET name = ?1, modified_at = ?2 WHERE id = ?3",
                params![name, now(), id],
            )
            .context("cannot rename a playlist")?;
        if changed == 0 {
            return Ok(None);
        }
        let track_ids = playlist_track_ids(&connection, id)?;
        Ok(Some(Playlist {
            id: id.to_owned(),
            name,
            track_ids,
        }))
    }

    /// Deletes playlist `id`, answering whether it existed.
    pub fn delete_playlist(&self, id: &str) -> Result<bool> {
        let _guard = self.lock();
        let mut connection = self.connection()?;
        let transaction = connection
            .transaction()
            .context("cannot begin deleting a playlist")?;
        let changed = transaction
            .execute("DELETE FROM playlists WHERE id = ?1", params![id])
            .context("cannot delete a playlist")?;
        if changed == 0 {
            return Ok(false);
        }
        transaction
            .execute(
                "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
                params![id],
            )
            .context("cannot delete a playlist's tracks")?;
        transaction
            .commit()
            .context("cannot finish deleting a playlist")?;
        Ok(true)
    }

    /// Appends track `track_id` to playlist `playlist_id` once, answering the updated playlist
    /// or `None` when the playlist does not exist.
    pub fn add_playlist_track(
        &self,
        playlist_id: &str,
        track_id: &str,
    ) -> Result<Option<Playlist>> {
        let _guard = self.lock();
        let mut connection = self.connection()?;
        let transaction = connection
            .transaction()
            .context("cannot begin adding a playlist track")?;
        let Some(name) = playlist_name(&transaction, playlist_id)? else {
            return Ok(None);
        };
        let exists: bool = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM playlist_tracks
                 WHERE playlist_id = ?1 AND track_id = ?2)",
                params![playlist_id, track_id],
                |row| row.get(0),
            )
            .context("cannot check a playlist track")?;
        if !exists {
            let next: i64 = transaction
                .query_row(
                    "SELECT COALESCE(MAX(position), -1) + 1 FROM playlist_tracks
                     WHERE playlist_id = ?1",
                    params![playlist_id],
                    |row| row.get(0),
                )
                .context("cannot place a playlist track")?;
            transaction
                .execute(
                    "INSERT INTO playlist_tracks (playlist_id, track_id, position)
                     VALUES (?1, ?2, ?3)",
                    params![playlist_id, track_id, next],
                )
                .context("cannot add a playlist track")?;
            transaction
                .execute(
                    "UPDATE playlists SET modified_at = ?1 WHERE id = ?2",
                    params![now(), playlist_id],
                )
                .context("cannot touch the playlist")?;
        }
        let track_ids = playlist_track_ids(&transaction, playlist_id)?;
        transaction
            .commit()
            .context("cannot finish adding a playlist track")?;
        Ok(Some(Playlist {
            id: playlist_id.to_owned(),
            name,
            track_ids,
        }))
    }

    /// Removes the track at `index` from playlist `playlist_id`.
    pub fn remove_playlist_track(
        &self,
        playlist_id: &str,
        index: usize,
    ) -> Result<Option<Playlist>> {
        let _guard = self.lock();
        let mut connection = self.connection()?;
        let transaction = connection
            .transaction()
            .context("cannot begin removing a playlist track")?;
        let Some(name) = playlist_name(&transaction, playlist_id)? else {
            return Ok(None);
        };
        let mut track_ids = playlist_track_ids(&transaction, playlist_id)?;
        if index >= track_ids.len() {
            bail!("no playlist track at that position");
        }
        track_ids.remove(index);
        rewrite_playlist_tracks(&transaction, playlist_id, &track_ids)?;
        transaction
            .execute(
                "UPDATE playlists SET modified_at = ?1 WHERE id = ?2",
                params![now(), playlist_id],
            )
            .context("cannot touch the playlist")?;
        transaction
            .commit()
            .context("cannot finish removing a playlist track")?;
        Ok(Some(Playlist {
            id: playlist_id.to_owned(),
            name,
            track_ids,
        }))
    }

    /// Moves the track at `from` to `to` inside playlist `playlist_id`.
    pub fn move_playlist_track(
        &self,
        playlist_id: &str,
        from: usize,
        to: usize,
    ) -> Result<Option<Playlist>> {
        let _guard = self.lock();
        let mut connection = self.connection()?;
        let transaction = connection
            .transaction()
            .context("cannot begin moving a playlist track")?;
        let Some(name) = playlist_name(&transaction, playlist_id)? else {
            return Ok(None);
        };
        let mut track_ids = playlist_track_ids(&transaction, playlist_id)?;
        if from >= track_ids.len() || to >= track_ids.len() {
            bail!("no playlist track at that position");
        }
        if from != to {
            let track = track_ids.remove(from);
            track_ids.insert(to, track);
            rewrite_playlist_tracks(&transaction, playlist_id, &track_ids)?;
            transaction
                .execute(
                    "UPDATE playlists SET modified_at = ?1 WHERE id = ?2",
                    params![now(), playlist_id],
                )
                .context("cannot touch the playlist")?;
        }
        transaction
            .commit()
            .context("cannot finish moving a playlist track")?;
        Ok(Some(Playlist {
            id: playlist_id.to_owned(),
            name,
            track_ids,
        }))
    }
}

fn clean_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        bail!("the playlist needs a name");
    }
    if name.chars().count() > NAME_LIMIT {
        bail!("the playlist name is too long");
    }
    Ok(name.to_owned())
}

fn playlist_name(connection: &Connection, id: &str) -> Result<Option<String>> {
    connection
        .query_row(
            "SELECT name FROM playlists WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()
        .context("cannot read a playlist")
}

fn playlist_track_ids(connection: &Connection, id: &str) -> Result<Vec<String>> {
    let mut statement = connection
        .prepare(
            "SELECT track_id FROM playlist_tracks WHERE playlist_id = ?1
             ORDER BY position, rowid",
        )
        .context("cannot read playlist tracks")?;
    let rows = statement
        .query_map(params![id], |row| row.get(0))
        .context("cannot list playlist tracks")?;
    rows.collect::<rusqlite::Result<Vec<String>>>()
        .context("cannot read a playlist track")
}

fn rewrite_playlist_tracks(
    connection: &Connection,
    playlist_id: &str,
    track_ids: &[String],
) -> Result<()> {
    connection
        .execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
            params![playlist_id],
        )
        .context("cannot rewrite playlist tracks")?;
    let mut insert = connection
        .prepare(
            "INSERT INTO playlist_tracks (playlist_id, track_id, position)
             VALUES (?1, ?2, ?3)",
        )
        .context("cannot prepare playlist tracks")?;
    for (position, track_id) in track_ids.iter().enumerate() {
        insert
            .execute(params![playlist_id, track_id, position as i64])
            .context("cannot write a playlist track")?;
    }
    Ok(())
}

fn read_state<T: DeserializeOwned + Default>(connection: &Connection, key: &str) -> Result<T> {
    let value: Option<String> = connection
        .query_row(
            "SELECT value FROM app_state WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .context("cannot read the server store")?;
    match value {
        Some(text) => serde_json::from_str(&text).context("cannot parse the server store"),
        None => Ok(T::default()),
    }
}

fn write_state<T: Serialize>(connection: &Connection, key: &str, value: &T) -> Result<()> {
    let text = serde_json::to_string(value).context("cannot encode the server store")?;
    connection
        .execute(
            "INSERT INTO app_state (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, text],
        )
        .context("cannot write the server store")?;
    Ok(())
}

fn valid_background(data: &str) -> bool {
    if data.len() > BACKGROUND_LIMIT {
        return false;
    }
    let Some(rest) = data.strip_prefix("data:image/") else {
        return false;
    };
    let Some((kind, payload)) = rest.split_once(";base64,") else {
        return false;
    };
    matches!(kind, "png" | "jpeg" | "jpg" | "gif" | "webp" | "avif") && !payload.is_empty()
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use music::{Track, TrackId};

    use super::{Entry, LibraryStore, Pin, PinKind};

    fn store() -> (tempfile::TempDir, LibraryStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = LibraryStore::open(dir.path().join("state.sqlite"));
        (dir, store)
    }

    #[test]
    fn pins_round_trip_and_toggle() {
        let (_dir, store) = store();
        let pin = Pin {
            kind: PinKind::Track,
            id: "local:a.mp3".to_owned(),
        };
        let pinned = store.set_pin(pin.clone(), true).unwrap();
        assert_eq!(pinned, std::slice::from_ref(&pin));
        assert_eq!(store.pins().unwrap(), std::slice::from_ref(&pin));
        assert!(store.set_pin(pin, false).unwrap().is_empty());
    }

    #[test]
    fn history_dedupes_to_the_front() {
        let (_dir, store) = store();
        let entry = |name: &str| {
            let track = Track {
                id: Some(TrackId::Local(format!("{name}.mp3").into())),
                name: name.to_owned(),
                playable: true,
                ..Track::default()
            };
            Entry::of(name, &track)
        };
        store.record_play(&entry("a")).unwrap();
        store.record_play(&entry("b")).unwrap();
        store.record_play(&entry("a")).unwrap();
        let history = store.history().unwrap();
        let ids: Vec<_> = history.iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(ids, ["local:a.mp3", "local:b.mp3"]);
    }

    #[test]
    fn playlists_create_edit_reorder_and_delete() {
        let (_dir, store) = store();
        let playlist = store.create_playlist("Road").unwrap();
        assert_eq!(playlist.name, "Road");
        assert!(store.create_playlist("   ").is_err());

        let added = store
            .add_playlist_track(&playlist.id, "local:a.mp3")
            .unwrap()
            .unwrap();
        assert_eq!(added.track_ids, ["local:a.mp3"]);
        let again = store
            .add_playlist_track(&playlist.id, "local:a.mp3")
            .unwrap()
            .unwrap();
        assert_eq!(again.track_ids, ["local:a.mp3"]);
        store
            .add_playlist_track(&playlist.id, "local:b.mp3")
            .unwrap()
            .unwrap();
        store
            .add_playlist_track(&playlist.id, "local:c.mp3")
            .unwrap()
            .unwrap();

        let moved = store
            .move_playlist_track(&playlist.id, 2, 0)
            .unwrap()
            .unwrap();
        assert_eq!(
            moved.track_ids,
            ["local:c.mp3", "local:a.mp3", "local:b.mp3"]
        );
        let removed = store
            .remove_playlist_track(&playlist.id, 1)
            .unwrap()
            .unwrap();
        assert_eq!(removed.track_ids, ["local:c.mp3", "local:b.mp3"]);
        assert!(store.remove_playlist_track(&playlist.id, 9).is_err());

        let renamed = store
            .rename_playlist(&playlist.id, "Highway")
            .unwrap()
            .unwrap();
        assert_eq!(renamed.name, "Highway");
        let listed = store.playlists().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Highway");
        assert!(store.delete_playlist(&playlist.id).unwrap());
        assert!(store.playlists().unwrap().is_empty());
        assert!(!store.delete_playlist(&playlist.id).unwrap());
    }
}
