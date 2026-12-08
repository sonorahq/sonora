//! The `settings.json` an older Sonora kept, read once into `settings.toml`, the equalizer
//! folder and `state.sqlite`, then renamed out of the way so it is never read again.

use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result};
use serde::Deserialize;
use serde_json::{Map, Value as Json};

use super::equalizer::{self, Profile, ProfileFiles};
use super::{StateStore, StateValues, Values, file, write_settings};
use crate::panels::Panels;

/// The file an older Sonora kept its preferences in, beside `settings.toml`.
pub(super) const LEGACY_FILE: &str = "settings.json";
/// What the legacy file is renamed to once it has been moved over.
const IMPORTED_FILE: &str = "settings.json.old";

/// Where each key of the legacy file lives in `settings.toml`, dotted into tables.
const MOVED: &[(&str, &str)] = &[
    ("language", "general.language"),
    ("font", "general.font"),
    ("startup", "general.startup"),
    ("provider", "general.provider"),
    ("adaptive_menu", "general.adaptive_menu"),
    ("stay_awake", "general.stay_awake"),
    (
        "now_playing_on_file_open",
        "general.now_playing_on_file_open",
    ),
    ("taskbar_progress", "general.taskbar_progress"),
    ("launch_at_login", "general.launch_at_login"),
    ("close_to_tray", "general.close_to_tray"),
    ("tray_icon", "general.tray_icon"),
    ("check_updates", "updates.check"),
    ("auto_update", "updates.install"),
    ("update_channel", "updates.channel"),
    ("appearance.theme", "appearance.theme"),
    ("appearance.adaptive_theme", "appearance.adaptive_theme"),
    ("appearance.ambient", "appearance.ambient"),
    ("appearance.ambient_motion", "appearance.ambient_motion"),
    ("appearance.icons", "appearance.icons"),
    ("appearance.rounding", "appearance.rounding"),
    ("appearance.row_size", "appearance.row_size"),
    ("appearance.page_width", "appearance.page_width"),
    ("appearance.font_size", "appearance.font_size"),
    ("appearance.blur", "appearance.blur"),
    (
        "appearance.fullscreen_controls_autohide",
        "appearance.fullscreen_controls_autohide",
    ),
    ("appearance.transparent", "window.transparent"),
    ("appearance.transparency", "window.transparency"),
    ("appearance.blur_window", "window.blur"),
    (
        "appearance.server_side_decorations",
        "window.server_side_decorations",
    ),
    ("appearance.window_rounding", "window.rounding"),
    ("appearance.window_controls", "window.controls"),
    ("appearance.controls_on_left", "window.controls_on_left"),
    ("appearance.traffic_light_controls", "window.traffic_lights"),
    (
        "appearance.traffic_light_reversed",
        "window.traffic_lights_reversed",
    ),
    ("appearance.os_fullscreen", "window.os_fullscreen"),
    ("appearance.reduce_motion", "motion.reduce"),
    ("appearance.motion_pace", "motion.pace"),
    ("appearance.battery_saver", "motion.battery_saver"),
    ("appearance.frame_cap", "motion.frame_cap"),
    ("appearance.player_bar_layout", "player_bar.layout"),
    ("appearance.player_bar_island", "player_bar.island"),
    (
        "appearance.player_bar_island_page",
        "player_bar.island_page",
    ),
    (
        "appearance.player_bar_transparent",
        "player_bar.transparent",
    ),
    ("appearance.player_bar_time_left", "player_bar.time_left"),
    ("appearance.visualizer", "visualizer.enabled"),
    ("appearance.visualizer_style", "visualizer.style"),
    ("appearance.visualizer_absolute", "visualizer.absolute"),
    ("appearance.visualizer_screens", "visualizer.screens"),
    ("normalisation", "playback.normalisation"),
    ("gapless", "playback.gapless"),
    ("sponsorblock", "playback.sponsorblock"),
    ("skip_ai_music", "playback.skip_ai_music"),
    ("stream_quality", "playback.stream_quality"),
    ("output_device", "output.device"),
    ("output_rate", "output.rate"),
    ("output_buffer", "output.buffer"),
    ("output_match_rate", "output.match_rate"),
    ("equalizer", "equalizer.enabled"),
    ("equalizer_bass", "equalizer.bass"),
    ("equalizer_treble", "equalizer.treble"),
    ("equalizer_rules", "equalizer.rules"),
    ("local_folders", "library.folders"),
    ("offline_mode", "library.offline"),
    ("keep_tracks", "library.keep_tracks"),
    ("cache_gb", "library.cache_gb"),
    ("subsonic_format", "subsonic.format"),
    ("subsonic_bitrate", "subsonic.bitrate"),
    ("lyrics_enabled", "lyrics.enabled"),
    ("lyrics_providers", "lyrics.sources"),
    ("lyrics_provider_priority", "lyrics.priority"),
    ("lyrics_prefer_word_synced", "lyrics.prefer_word_synced"),
    ("lyrics_for_local_files", "lyrics.local_files"),
    ("karaoke_lyrics", "lyrics.karaoke"),
    ("blur_lyrics", "lyrics.blur"),
    ("scroll_plain_lyrics", "lyrics.scroll_plain"),
    ("romanized_lyrics", "lyrics.romanized"),
    ("panel_lyrics_scale", "lyrics.panel_scale"),
    ("fullscreen_lyrics_scale", "lyrics.fullscreen_scale"),
    ("romanization_scripts", "lyrics.romanization"),
    ("spotify_connect", "spotify.connect"),
    ("spotify_connect_name", "spotify.connect_name"),
    ("spotify_connect_custom_name", "spotify.connect_custom_name"),
    ("sessions_official", "sessions.official"),
    ("sessions_server", "sessions.server"),
    ("discord_presence", "discord.presence"),
    ("discord_name", "discord.name"),
    ("discord_show_paused", "discord.show_paused"),
    ("discord_badge", "discord.badge"),
    ("discord_without_details", "discord.without_details"),
    ("discord_show_album", "discord.show_album"),
    ("discord_hide_on_connect", "discord.hide_on_connect"),
    ("discord_sonora_button", "discord.sonora_button"),
    ("discord_provider_button", "discord.provider_button"),
    ("artwork_for_local_files", "discord.local_artwork"),
    ("discord_upload_covers", "discord.upload_covers"),
    ("discord_cover_official", "discord.cover_official"),
    ("discord_cover_server", "discord.cover_server"),
    ("scrobbling_off", "scrobbling.off"),
    ("unscrobbled", "scrobbling.skip_providers"),
    ("scrobble_percent", "scrobbling.percent"),
    ("scrobble_four_minutes", "scrobbling.four_minutes"),
    ("panels", "panels"),
    ("keybinds", "keybinds"),
];

/// What moving the legacy file over produced: the preferences, the text `settings.toml` was
/// written with, and the named equalizer profiles now in their own files.
pub(super) struct Imported {
    pub values: Values,
    pub disk: Vec<u8>,
    pub named: Vec<Profile>,
    pub files: ProfileFiles,
}

/// What the legacy file held that `settings.toml` no longer does: runtime state, the equalizer
/// profiles and keys an older Sonora had already replaced.
#[derive(Deserialize)]
#[serde(default)]
struct Legacy {
    #[serde(deserialize_with = "equalizer::read_gains")]
    equalizer_bands: Vec<f32>,
    #[serde(deserialize_with = "equalizer::Profile::read_all")]
    equalizer_profiles: Vec<Profile>,
    #[serde(deserialize_with = "equalizer::read_index")]
    equalizer_profile: usize,
    equalizer_advanced: bool,
    sessions_button: bool,
    hidden_nav: Vec<String>,
    added_nav: Vec<String>,
    silenced_requirements: Vec<String>,
    subsonic_lyrics_offered: bool,
    jellyfin_lyrics_offered: bool,
    plex_lyrics_offered: bool,
}

impl Default for Legacy {
    fn default() -> Self {
        Self {
            equalizer_bands: Vec::new(),
            equalizer_profiles: Vec::new(),
            equalizer_profile: 0,
            equalizer_advanced: false,
            sessions_button: true,
            hidden_nav: Vec::new(),
            added_nav: Vec::new(),
            silenced_requirements: Vec::new(),
            subsonic_lyrics_offered: false,
            jellyfin_lyrics_offered: false,
            plex_lyrics_offered: false,
        }
    }
}

/// Moves the `settings.json` beside `path` over: the preferences into `settings.toml`, named
/// equalizer profiles into `profiles`, and the runtime state it held into `state` and the store.
/// `None` when there is no legacy file. On an error the legacy file stays where it is and
/// nothing reads as moved, so the next launch tries again.
pub(super) fn import(
    path: &Path,
    profiles: &Path,
    state: &mut StateValues,
    store: &StateStore,
) -> Result<Option<Imported>> {
    let old = path.with_file_name(LEGACY_FILE);
    let bytes = match fs::read(&old) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", old.display())),
    };
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let bytes = match bytes.iter().all(u8::is_ascii_whitespace) {
        true => b"{}".as_slice(),
        false => bytes,
    };
    let flat = serde_json::from_slice::<Json>(bytes)
        .with_context(|| format!("cannot read {}", old.display()))?;
    let mut values = serde_json::from_value::<Values>(nest(&flat))
        .with_context(|| format!("cannot read {}", old.display()))?;
    let legacy = serde_json::from_value::<Legacy>(flat).unwrap_or_default();

    offer_new_lyrics(&mut values, &legacy);
    values.lyrics.sources.sort();
    let arranged =
        !legacy.hidden_nav.is_empty() || !legacy.added_nav.is_empty() || !legacy.sessions_button;
    if values.panels.is_none() && arranged {
        let panels = Panels::seeded(
            &legacy.hidden_nav,
            &legacy.added_nav,
            legacy.sessions_button,
        );
        values.panels = Some(panels.stored());
    }
    let every = equalizer::migrate_profiles(
        legacy.equalizer_profiles,
        &legacy.equalizer_bands,
        &mut values.equalizer.rules,
    );
    let playing = legacy.equalizer_profile.min(every.len() - 1);
    values.equalizer.profile = every[playing].name().to_owned();
    let (named, scratch): (Vec<Profile>, Vec<Profile>) =
        every.into_iter().partition(|profile| !profile.is_unnamed());
    let text = file::write(&values, "").context("cannot serialize the settings")?;

    state.equalizer_scratch = scratch.into_iter().next();
    state.equalizer_advanced = legacy.equalizer_advanced;
    state.silenced_requirements = legacy.silenced_requirements;
    store
        .stage(state)
        .and_then(|()| store.write_staged())
        .context("cannot save the state the legacy settings held")?;
    let mut files = ProfileFiles::default();
    files
        .sync(profiles, &named)
        .context("cannot move the equalizer profiles over")?;
    write_settings(path, text.as_bytes())
        .with_context(|| format!("cannot write {}", path.display()))?;

    if let Err(error) = fs::rename(&old, old.with_file_name(IMPORTED_FILE)) {
        log::warn!("settings: cannot rename {}: {error}", old.display());
    }
    log::info!(
        "settings: moved {} over to {}",
        old.display(),
        path.display()
    );
    Ok(Some(Imported {
        values,
        disk: text.into_bytes(),
        named,
        files,
    }))
}

/// The legacy file's flat keys laid out in the tables of `settings.toml`.
fn nest(flat: &Json) -> Json {
    let mut nested = Map::new();
    for (from, to) in MOVED {
        let Some(value) = from.split('.').try_fold(flat, |value, key| value.get(key)) else {
            continue;
        };
        match to.split_once('.') {
            None => _ = nested.insert((*to).to_owned(), value.clone()),
            Some((table, key)) => {
                let table = nested
                    .entry(table.to_owned())
                    .or_insert_with(|| Json::Object(Map::new()));
                if let Json::Object(table) = table {
                    table.insert(key.to_owned(), value.clone());
                }
            }
        }
    }
    Json::Object(nested)
}

/// Adds each server lyrics source an older Sonora had not offered yet to a saved source list,
/// so a list saved before the source existed gains it once.
fn offer_new_lyrics(values: &mut Values, legacy: &Legacy) {
    let sources = [
        (legacy.subsonic_lyrics_offered, "Subsonic"),
        (legacy.jellyfin_lyrics_offered, "Jellyfin"),
        (legacy.plex_lyrics_offered, "Plex"),
    ];
    for (offered, name) in sources {
        if !offered && !values.lyrics.sources.iter().any(|held| held == name) {
            values.lyrics.sources.push(name.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_settings_json_moves_over_once() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.toml");
        let profiles = directory.path().join("equalizer");
        fs::write(
            directory.path().join(LEGACY_FILE),
            r#"{
                "gapless": false,
                "equalizer_profiles": [
                    {"name": "", "preamp": "auto", "filters": []},
                    {"name": "Warm", "preamp": -3.0, "filters": []}
                ],
                "equalizer_profile": 1,
                "equalizer_advanced": true,
                "silenced_requirements": ["web-engine"],
                "subsonic_lyrics_offered": true,
                "jellyfin_lyrics_offered": true,
                "plex_lyrics_offered": true,
                "appearance": {"theme_overrides": {"background": null}}
            }"#,
        )
        .unwrap();
        let store = StateStore::new(storage::Database::at(directory.path().join("state.sqlite")));
        let mut state = StateValues::default();

        let imported = import(&path, &profiles, &mut state, &store)
            .unwrap()
            .expect("moved over");
        assert!(!imported.values.playback.gapless);
        assert_eq!(imported.values.equalizer.profile, "Warm");
        assert!(state.equalizer_advanced);
        assert_eq!(state.silenced_requirements, ["web-engine"]);
        assert!(state.equalizer_scratch.is_some());
        assert!(profiles.join("Warm.json").exists());
        assert!(directory.path().join(IMPORTED_FILE).exists());
        assert!(!directory.path().join(LEGACY_FILE).exists());

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("[playback]\ngapless = false"), "{text}");
        assert!(text.contains("[equalizer]\nprofile = \"Warm\""), "{text}");
        assert!(!text.contains("theme_overrides"), "{text}");
        assert!(
            import(&path, &profiles, &mut state, &store)
                .unwrap()
                .is_none()
        );

        fs::remove_file(&path).unwrap();
        fs::write(directory.path().join(LEGACY_FILE), "{ broken").unwrap();
        assert!(import(&path, &profiles, &mut state, &store).is_err());
        assert!(directory.path().join(LEGACY_FILE).exists());
        assert!(!path.exists());
    }
}
