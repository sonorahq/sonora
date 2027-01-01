//! User preferences and runtime state
//!
//! Preferences a user sets on purpose go in `settings.toml` as [`Values`], and each named
//! equalizer profile in a file of its own. Everything the app changes on its own while running,
//! such as the window frame or the volume, goes in `state.sqlite` as [`StateValues`].
//! [`AppSettings`] holds both and saves each on its own debounce, so a sidebar drag never
//! rewrites the preferences file.

mod equalizer;
mod file;
mod legacy;
mod themes;

use self::equalizer::ProfilesReload;
pub use self::equalizer::equalizer_profile_label;
pub use self::themes::{ThemeFamily, ThemeOffer, ThemeVariant};
pub(crate) use self::themes::{is_own_link, read_link as read_theme_link};

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result};
use archive::equalizer::{
    DeviceRule, PROFILES_DIRECTORY, Profile, ProfileFiles, is_profile_path, load_profiles,
    settle_rules,
};
use archive::files::replace;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use gpui::WindowDecorations;
use gpui::{
    App, Bounds, Context, DisplayId, EventEmitter, Hsla, Pixels, Size, Subscription, Task, Window,
    WindowBounds, point, px, size,
};
use logic::lyrics::sources::{
    LYRICS_SOURCES, RomanizationScripts, lyrics_priority, place_lyrics_provider,
};
use logic::queue::gap_target;
use lyrics::Preference;
use lyrics::romanize::{Reading, Scripts};
use music::{Codec, Quality, Transcode, WritingSystem};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use storage::Database;
use ui::{
    Layout, Look, Mode, Pace, Pin, Rounding, RowSize, Sorting, Stillness, ThemeKind, ThemeOverrides,
};

use crate::panels::{Item, Panels, StoredPanels};
use crate::pins::PinSort;
use crate::queue::{KeptQueues, Owner, Resume};
use crate::translate::Provider;
use crate::updates::{Channel, updates_itself};
use crate::{Hit, Outcome, Repeat, Shuffle, Sonora, Toasts};

/// How Sonora is named on the device list of the provider's apps. `Both` is the app's name with
/// the computer's in brackets, so two machines on one account tell apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConnectName {
    Sonora,
    #[default]
    Both,
    Computer,
    Custom,
}

impl ConnectName {
    pub const ALL: [Self; 4] = [Self::Sonora, Self::Both, Self::Computer, Self::Custom];

    pub fn id(self) -> &'static str {
        match self {
            Self::Sonora => "sonora",
            Self::Both => "both",
            Self::Computer => "computer",
            Self::Custom => "custom",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Sonora => "common-sonora",
            Self::Both => "settings-spotify-connect-name-both",
            Self::Computer => "settings-spotify-connect-name-computer",
            Self::Custom => "settings-spotify-connect-name-custom",
        }
    }
}

/// The small picture on the Discord status's cover. `Provider` is the service the track came
/// from, `Artist` the track's first artist's picture and `Sonora` the app's icon. Settings saved
/// before the choice existed read `true` as `Provider` and `false` as `Off`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiscordBadge {
    #[default]
    Off,
    Provider,
    Artist,
    Sonora,
}

impl DiscordBadge {
    pub const ALL: [Self; 4] = [Self::Provider, Self::Artist, Self::Sonora, Self::Off];

    pub fn id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Provider => "provider",
            Self::Artist => "artist",
            Self::Sonora => "sonora",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "settings-discord-badge-off",
            Self::Provider => "settings-discord-badge-provider",
            Self::Artist => "settings-discord-badge-artist",
            Self::Sonora => "common-sonora",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|badge| badge.id() == id)
    }
}

impl<'de> Deserialize<'de> for DiscordBadge {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Toggle(bool),
            Choice(String),
        }
        Ok(match Saved::deserialize(deserializer)? {
            Saved::Toggle(true) => Self::Provider,
            Saved::Toggle(false) => Self::Off,
            Saved::Choice(id) => Self::from_id(&id).unwrap_or_default(),
        })
    }
}

/// What the Discord status calls itself. `Provider` asks the provider the track came from, so
/// local files say Local Music rather than the provider's own name. `AlbumArtist` is who the
/// album is credited to, and `ArtistTitle` shows as "Artist - Title".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiscordName {
    #[default]
    Sonora,
    Provider,
    Music,
    Title,
    Artist,
    AlbumArtist,
    ArtistTitle,
}

impl DiscordName {
    pub const ALL: [Self; 7] = [
        Self::Sonora,
        Self::Provider,
        Self::Music,
        Self::Title,
        Self::Artist,
        Self::AlbumArtist,
        Self::ArtistTitle,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Sonora => "sonora",
            Self::Provider => "provider",
            Self::Music => "music",
            Self::Title => "title",
            Self::Artist => "artist",
            Self::AlbumArtist => "album-artist",
            Self::ArtistTitle => "artist-title",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Sonora => "common-sonora",
            Self::Provider => "settings-discord-name-provider",
            Self::Music => "settings-discord-name-music",
            Self::Title => "settings-discord-name-title",
            Self::Artist => "settings-discord-name-artist",
            Self::AlbumArtist => "settings-discord-name-album-artist",
            Self::ArtistTitle => "settings-discord-name-artist-title",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|name| name.id() == id)
    }

    /// Whether this name says which track is playing.
    fn names_track(self) -> bool {
        match self {
            Self::Sonora | Self::Provider | Self::Music => false,
            Self::Title | Self::Artist | Self::AlbumArtist | Self::ArtistTitle => true,
        }
    }
}

/// What Discord's member list shows of the status: the name set by `DiscordName`, the track's
/// artists or its title. The profile card is the same whichever is picked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiscordDisplay {
    #[default]
    Name,
    Artist,
    Title,
}

impl DiscordDisplay {
    pub const ALL: [Self; 3] = [Self::Name, Self::Artist, Self::Title];

    pub fn id(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Artist => "artist",
            Self::Title => "title",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Name => "settings-discord-name",
            Self::Artist => "settings-discord-name-artist",
            Self::Title => "settings-discord-name-title",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FullscreenControlsAutohide {
    #[default]
    Automatic,
    AlwaysShown,
    AlwaysHidden,
}

impl FullscreenControlsAutohide {
    pub const ALL: [Self; 3] = [Self::Automatic, Self::AlwaysShown, Self::AlwaysHidden];

    pub fn id(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::AlwaysHidden => "always-hidden",
            Self::AlwaysShown => "always-shown",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "automatic" => Self::Automatic,
            "always-hidden" => Self::AlwaysHidden,
            "always-shown" => Self::AlwaysShown,
            _ => Self::Automatic,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Automatic => "settings-fullscreen-controls-autohide-automatic",
            Self::AlwaysHidden => "settings-fullscreen-controls-autohide-always-hidden",
            Self::AlwaysShown => "settings-fullscreen-controls-autohide-always-shown",
        }
    }
}

/// Which panel the right sidebar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SideTab {
    #[default]
    Queue,
    Lyrics,
    /// The people in the Sonora Session or Spotify Jam the listener is in.
    Members,
    /// The listeners' comments on the song playing, on a provider that keeps them.
    Comments,
    /// The friends of the listener's Sonora account and what they play.
    Friends,
}

/// The views of the fullscreen player the visualizer is drawn in. Only the cover has it by
/// default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VisualizerScreens {
    cover: bool,
    lyrics: bool,
    queue: bool,
}

impl VisualizerScreens {
    /// Whether the visualizer is drawn while the fullscreen player shows `panel`, which is the
    /// cover alone when there is none. The members, comments and friends panels
    /// never show there.
    pub fn contains(self, panel: Option<SideTab>) -> bool {
        match panel {
            None => self.cover,
            Some(SideTab::Lyrics) => self.lyrics,
            Some(SideTab::Queue) => self.queue,
            Some(SideTab::Members | SideTab::Comments | SideTab::Friends) => false,
        }
    }

    fn set(&mut self, panel: Option<SideTab>, shown: bool) {
        match panel {
            None => self.cover = shown,
            Some(SideTab::Lyrics) => self.lyrics = shown,
            Some(SideTab::Queue) => self.queue = shown,
            Some(SideTab::Members | SideTab::Comments | SideTab::Friends) => {}
        }
    }
}

impl Default for VisualizerScreens {
    fn default() -> Self {
        Self {
            cover: true,
            lyrics: false,
            queue: false,
        }
    }
}

/// A window's saved position and size in logical pixels, plus whether it was maximized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Frame {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    maximized: bool,
}

impl Frame {
    fn of(window: &Window) -> Self {
        let placement = window.window_bounds();
        let bounds = placement.get_bounds();
        Self {
            x: bounds.origin.x / px(1.),
            y: bounds.origin.y / px(1.),
            width: bounds.size.width / px(1.),
            height: bounds.size.height / px(1.),
            maximized: matches!(placement, WindowBounds::Maximized(_)),
        }
    }

    /// Rejects what a corrupt write could produce: a non-finite coordinate or an empty size.
    fn sane(self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|it| it.is_finite())
            && self.width > 0.
            && self.height > 0.
    }

    /// Turns the frame back into a gpui placement, never smaller than `least`.
    fn placement(self, least: Size<Pixels>) -> WindowBounds {
        let bounds = Bounds {
            origin: point(px(self.x), px(self.y)),
            size: size(
                px(self.width).max(least.width),
                px(self.height).max(least.height),
            ),
        };
        match self.maximized {
            true => WindowBounds::Maximized(bounds),
            false => WindowBounds::Windowed(bounds),
        }
    }
}

fn system_font() -> String {
    SYSTEM_FONT.to_owned()
}

/// How long a save waits after the last change, so a slider drag lands as one write.
const SAVE_DELAY: Duration = Duration::from_millis(300);
/// The `app_state` row of the runtime state.
const RUNTIME: &str = "runtime";
/// The `app_state` row of the resumed track's position, newer than the runtime state's own.
const RESUME_POSITION: &str = "resume_position";
/// The `app_state` row of the queues kept for accounts other than the one in use.
const PARKED_QUEUES: &str = "parked_queues";
const SAVE_RETRY_DELAY: Duration = Duration::from_secs(1);
const SAVE_RETRIES: usize = 3;
/// How long the watcher waits for files to go quiet before reading them.
const RELOAD_DELAY: Duration = Duration::from_millis(150);
const RELOAD_RETRY_DELAY: Duration = Duration::from_secs(1);
const RELOAD_RETRIES: usize = 3;
const THEMES_DIRECTORY: &str = "themes";
const DEFAULT_VOLUME: f32 = 0.7;
/// The lowest frame rate cap settings.toml can set, so a typo cannot leave the window unusable.
const MIN_FRAME_RATE: u32 = 15;
/// How many chosen search results the history keeps, across every provider.
const PICKS: usize = 40;
const DEFAULT_SIDEBAR_WIDTH: f32 = 195.;
const DEFAULT_SIDEBAR_RIGHT_WIDTH: f32 = 254.;
const DEFAULT_FONT_SIZE: f32 = 14.;
const DEFAULT_LYRICS_SCALE: f32 = 1.;
const DEFAULT_STARTUP: &str = "home";
/// "Whatever the platform uses".
pub const SYSTEM_FONT: &str = "auto";

/// A pin together with the provider it belongs to. The pin is flattened so the stored JSON
/// reads as a pin with one extra `slug` key.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Held {
    slug: String,
    #[serde(flatten)]
    pin: Pin,
}

/// A search result the listener chose, with the provider it belongs to.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Picked {
    slug: String,
    hit: Hit,
}

/// Every preference `settings.toml` holds, one field per table of the file. Missing keys take
/// their defaults, and only values that differ from them are written.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Values {
    general: General,
    updates: Updates,
    appearance: Appearance,
    window: WindowStyle,
    motion: Motion,
    player_bar: PlayerBar,
    visualizer: Visualizer,
    playback: Playback,
    output: Output,
    equalizer: Equalizer,
    library: Library,
    subsonic: Subsonic,
    lyrics: Lyrics,
    spotify: Spotify,
    sessions: Sessions,
    account: SonoraAccount,
    discord: Discord,
    scrobbling: Scrobbling,
    /// What every slot of the title bar, the sidebar and the player bar holds, once the
    /// listener arranged them. Until then the slots follow the defaults.
    panels: Option<StoredPanels>,
    /// The keys the user chose for shortcuts under Settings, Keybinds, by shortcut id. A shortcut
    /// missing here keeps its defaults, and an empty list leaves it without a key.
    #[serde(deserialize_with = "read_keybinds")]
    keybinds: BTreeMap<String, Vec<String>>,
}

/// The `[general]` table: language, the first screen and how Sonora sits on the desktop.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct General {
    language: String,
    #[serde(default = "system_font")]
    font: String,
    startup: String,
    /// The provider to select on startup. Omit to restore the last-used provider.
    provider: Option<String>,
    adaptive_menu: bool,
    stay_awake: bool,
    /// Whether a file handed in by the OS goes straight to the now playing view.
    now_playing_on_file_open: bool,
    /// Whether the Windows taskbar button fills with the track's progress while it plays. Off
    /// clears the fill, so the button shows only its icon.
    taskbar_progress: bool,
    /// Whether Sonora starts by itself when the user logs in. `Autostart` keeps the system's
    /// entry in step with it.
    launch_at_login: bool,
    close_to_tray: bool,
    tray_icon: bool,
}

/// The `[updates]` table: how new releases are found and installed.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Updates {
    check: bool,
    /// Whether a release found is downloaded in the background and installed the next time
    /// Sonora starts, rather than only offered.
    install: bool,
    /// The release channel chosen in settings, by its id. Empty follows the running build's own
    /// channel, and a copy a package manager installed ignores it.
    channel: String,
}

/// The `[appearance]` table: theme, icons and the shape of the interface.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Appearance {
    theme: String,
    adaptive_theme: bool,
    /// Whether the theme wears the system's accent colour in place of its own.
    system_accent: bool,
    ambient: bool,
    ambient_motion: bool,
    icons: String,
    rounding: String,
    /// How tall table rows stand, by its id. See `RowSize`.
    row_size: String,
    /// What the account button in the title bar shows, by its id. See `AccountIcon`.
    account_icon: String,
    /// How wide pages stretch on a wide window, by its id. See `PageWidth`.
    page_width: String,
    font_size: f32,
    /// How many times larger than the display's own scale the whole interface draws, icons
    /// and spacing included.
    interface_scale: f32,
    /// Whether the app paints its frosted treatments. The key kept its old name, which stood
    /// for a blurred desktop behind the window, so a stored preference carries over.
    blur: bool,
    fullscreen_controls_autohide: String,
    /// Whether artists, albums and playlists lay a banner or their washed cover behind the hero,
    /// and pages without a picture a darkened accent, with the hero standing lower to leave it room.
    /// Set only in settings.toml.
    backdrops: bool,
}

/// The `[window]` table: the window frame and its controls.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct WindowStyle {
    transparent: bool,
    transparency: f32,
    /// The image laid behind the whole window, by its path. None leaves the window plain.
    background_image: Option<PathBuf>,
    /// How see-through the window is over `background_image`. It is kept apart from
    /// `transparency`, so taking the image away leaves the window as it was before.
    background_image_transparency: f32,
    /// Whether a see-through window asks the platform to blur the desktop behind it.
    blur: bool,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    server_side_decorations: bool,
    /// The window's own corner rounding, independent of `appearance.rounding`, the UI element radius.
    /// On Windows this maps onto DWM's two fixed presets and on macOS onto the toolbar styles
    /// AppKit sizes its corners by. On Linux/FreeBSD it only has an effect with client-side
    /// decorations, since server-side ones are the compositor's call.
    #[cfg(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "macos"
    ))]
    rounding: String,
    controls: bool,
    controls_on_left: bool,
    /// Whether the window controls Sonora draws are colored dots. Set only in settings.toml.
    #[cfg(not(target_os = "macos"))]
    traffic_lights: bool,
    /// Whether the dots swap minimize and maximize, so they keep the order of the plain controls
    /// with close at the outer edge. Set only in settings.toml.
    #[cfg(not(target_os = "macos"))]
    traffic_lights_reversed: bool,
    os_fullscreen: bool,
}

/// The `[motion]` table: animation and frame rate.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Motion {
    reduce: String,
    pace: String,
    /// The frame rate cap of the window while it is behind others, 0 for none.
    #[serde(deserialize_with = "read_frame_rate")]
    battery_saver: u32,
    /// The frame rate cap of the window at all times, 0 for none.
    #[serde(deserialize_with = "read_frame_rate")]
    frame_cap: u32,
}

/// The `[player_bar]` table: the player bar.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct PlayerBar {
    layout: String,
    /// When the player bar floats as an island, by its id. See `PlayerBarIsland`.
    island: String,
    /// Whether the island stands in the middle of the page between the sidebars rather than in
    /// the middle of the window.
    island_page: bool,
    transparent: bool,
    /// Whether the player bar's right clock counts down what is left of the track instead of
    /// showing its length.
    time_left: bool,
    /// How the seek line and the volume slider draw, by its id. See `SeekBarStyle`.
    seek_style: String,
}

/// The `[visualizer]` table: the visualizer.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Visualizer {
    enabled: bool,
    style: String,
    /// Whether the visualizer draws the track at its own level rather than at the volume.
    absolute: bool,
    screens: VisualizerScreens,
}

/// The `[playback]` table: how tracks play.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Playback {
    normalisation: bool,
    gapless: bool,
    sponsorblock: bool,
    /// Whether songs the streaming service marks as made by AI are taken out of the queue.
    skip_ai_music: bool,
    /// The stream level asked of a streaming service, by its settings name. A service that does
    /// not serve it plays the nearest one it does.
    stream_quality: String,
}

/// The `[output]` table: the sound device and how it is opened.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Output {
    /// The output device to play on, as a cpal device id, or `None` to follow the system's
    /// default. Kept while the device is gone, so playback returns to it, and cleared once it is
    /// there but will not open.
    device: Option<String>,
    /// The sample rate to open the output device at, in hertz, or `None` for the rate it runs
    /// at. A device that does not offer it opens at its own.
    rate: Option<u32>,
    /// The buffer to ask the output device for, in frames, or `None` for Sonora's own. A device
    /// that does not allow it gets the nearest it does.
    buffer: Option<u32>,
    /// Whether an output device that can is switched to the sample rate of each track that plays.
    match_rate: bool,
}

/// The `[equalizer]` table: the equalizer. Its profiles are files in the equalizer folder beside this one.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Equalizer {
    enabled: bool,
    /// Whether the output is limited under full scale while the equalizer is on, so a boost can
    /// play without a preamp turning everything down.
    limiter: bool,
    /// The name of the profile that plays, empty for the unnamed one presets load into. An older
    /// Sonora stored a position here, which reads as empty.
    #[serde(deserialize_with = "read_profile_name")]
    profile: String,
    /// The bass and treble shelves laid over whichever sound plays, in decibels, read leniently
    /// like the profiles.
    #[serde(deserialize_with = "archive::equalizer::read_tone")]
    bass: f64,
    #[serde(deserialize_with = "archive::equalizer::read_tone")]
    treble: f64,
    /// Which sound plays once the sound moves to a device, one rule per device, read leniently
    /// like the profiles.
    #[serde(
        deserialize_with = "archive::equalizer::read_rules",
        serialize_with = "archive::equalizer::write_rules"
    )]
    rules: Vec<DeviceRule>,
}

/// The `[library]` table: local folders, offline mode and the tracks kept after they play.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Library {
    folders: Vec<PathBuf>,
    /// Whether the listener put Sonora offline, so it shows and plays only what was downloaded
    /// until they go online again.
    offline: bool,
    /// Whether played tracks are kept, sealed, so playing one again downloads nothing.
    keep_tracks: bool,
    /// How many gigabytes the cache of played tracks may take. Downloads do not count.
    cache_gb: u32,
}

/// The `[subsonic]` table: what Subsonic servers are asked to send.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Subsonic {
    /// The format a Subsonic server is asked to convert tracks into, by its Subsonic name, or
    /// `None` to take what the server sends.
    format: Option<String>,
    /// The highest bitrate a Subsonic server is asked to send, in kilobits per second, or `None`
    /// for no ceiling.
    bitrate: Option<u32>,
}

/// The `[lyrics]` table: where lyrics come from and how they show.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Lyrics {
    /// Whether lyrics show anywhere and are looked up at all.
    enabled: bool,
    sources: Vec<String>,
    /// Every known lyrics source, the preferred one first. Lyrics of the same kind from two
    /// sources go to the one listed higher.
    priority: Vec<String>,
    /// Whether lyrics timed word by word are shown ahead of any others, whatever source they
    /// come from. The source order then only settles lyrics of the same kind. It took a new key
    /// when it came on by default, so settings saved while it was off pick up the new default.
    prefer_word_synced: bool,
    /// Whether lyrics that tell the singers apart are shown ahead of the word-synced ones too.
    prefer_duets: bool,
    local_files: bool,
    karaoke: bool,
    blur: bool,
    /// Whether lyrics without timing scroll on their own over the length of the song.
    scroll_plain: bool,
    romanized: bool,
    /// Whether the romanization is the main line, over the original text.
    romanized_first: bool,
    /// The font the lyrics are set in, or `auto` for the one the interface uses.
    font: String,
    panel_scale: f32,
    fullscreen_scale: f32,
    romanization: RomanizationScripts,
    /// Whether lyrics are translated into the language chosen in Settings, with the
    /// translation shown under each line.
    translation_enabled: bool,
    /// The service that translates lyrics: the free Google endpoint, Gemini, OpenAI,
    /// or an OpenAI-compatible endpoint at the server address below.
    translation_provider: Provider,
    /// The server address for the OpenAI-compatible service, empty for OpenAI's own.
    translation_base_url: String,
    /// The model name for the OpenAI-compatible service, empty for OpenAI's own.
    translation_model: String,
    /// The language lyrics are translated into, by its id. Empty follows the app
    /// language.
    translation_language: String,
}

/// The `[spotify]` table: spotify Connect.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Spotify {
    connect: bool,
    connect_name: ConnectName,
    connect_custom_name: String,
}

/// The `[sessions]` table: sonora Sessions.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Sessions {
    /// Whether Sonora Sessions go through the official server rather than `server`.
    official: bool,
    /// The WebSocket address of the Sonora Sessions server to use instead of the official one.
    server: String,
}

/// The `[account]` table: the listener's Sonora account.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct SonoraAccount {
    /// Whether this app takes part in Sonora Remote.
    remote: bool,
}

/// The `[discord]` table: the Discord status.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Discord {
    presence: bool,
    name: DiscordName,
    display: DiscordDisplay,
    show_paused: bool,
    badge: DiscordBadge,
    without_details: bool,
    /// Whether the Discord status names the album on the line under the artist.
    show_album: bool,
    hide_on_connect: bool,
    sonora_button: bool,
    provider_button: bool,
    local_artwork: bool,
    upload_covers: bool,
    /// Whether covers are uploaded to the official cover server rather than
    /// `cover_server`.
    cover_official: bool,
    /// The address of the cover server to upload to instead of the official one, as typed.
    cover_server: String,
}

/// The `[scrobbling]` table: scrobbling to Last.fm, ListenBrainz and the rest.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Scrobbling {
    /// Linked scrobbling services, by slug, that the user switched off. Their link stays.
    off: BTreeSet<String>,
    /// Scrobbling services, by slug, that receive confirmed track likes and unlikes.
    forward_favorites: BTreeSet<String>,
    /// Providers, by slug, whose plays stay out of the linked scrobbling services. Some of them
    /// scrobble to Last.fm on their own, and with both on every listen is counted twice.
    skip_providers: BTreeSet<String>,
    /// The percent of a track that has to play before the play is scrobbled, from 50 to 100.
    /// Settings shows no control for it, so it is edited by hand.
    percent: u8,
    /// Whether four minutes of listening scrobble a play however long the track is. Edited by
    /// hand like `percent`.
    four_minutes: bool,
}

/// The arrangement of the workspace's player bar, independent of its surface material and of
/// whether it floats as an island.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlayerBarLayout {
    #[default]
    Classic,
    Centered,
    Compact,
    /// The transport, the track over a thin seek line that opens under the pointer, and the
    /// tools, in one low row.
    Minimal,
}

impl PlayerBarLayout {
    pub const ALL: [Self; 4] = [Self::Classic, Self::Centered, Self::Compact, Self::Minimal];

    pub fn id(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Centered => "centered",
            Self::Compact => "compact",
            Self::Minimal => "minimal",
        }
    }

    /// The label's Fluent key, resolved by the view when it renders the layout cards.
    pub fn key(self) -> &'static str {
        match self {
            Self::Classic => "settings-player-bar-classic",
            Self::Centered => "settings-player-bar-centered",
            Self::Compact => "settings-player-bar-compact",
            Self::Minimal => "settings-player-bar-minimal",
        }
    }

    /// Reads a saved layout id, keeping the original bar for missing or unknown choices.
    pub fn from_id(id: &str) -> Self {
        match id {
            "centered" => Self::Centered,
            "compact" => Self::Compact,
            "minimal" => Self::Minimal,
            _ => Self::Classic,
        }
    }
}

/// How the seek line of the playing song and the volume slider beside it draw, everywhere the
/// song's progress shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeekBarStyle {
    /// A bar with round ends that swells under the pointer that holds it.
    #[default]
    Fluid,
    /// A thin track with a round thumb on it.
    Classic,
}

impl SeekBarStyle {
    pub const ALL: [Self; 2] = [Self::Fluid, Self::Classic];

    pub fn id(self) -> &'static str {
        match self {
            Self::Fluid => "fluid",
            Self::Classic => "classic",
        }
    }

    /// The label's Fluent key, resolved by the view when it renders the style cards.
    pub fn key(self) -> &'static str {
        match self {
            Self::Fluid => "settings-seek-bar-style-fluid",
            Self::Classic => "settings-seek-bar-style-classic",
        }
    }

    /// Reads a saved style id, taking the default for missing or unknown choices.
    pub fn from_id(id: &str) -> Self {
        match id {
            "classic" => Self::Classic,
            _ => Self::Fluid,
        }
    }
}

/// When the player bar floats over the page as a rounded island rather than running along the
/// window's foot. The island holds the chosen layout, and a window without room for it keeps
/// the bar whatever the choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlayerBarIsland {
    #[default]
    Off,
    /// Only on a vast window, where a bar across the whole foot would stretch thin.
    Wide,
    /// As soon as the window has room for the layout as an island.
    Fits,
}

impl PlayerBarIsland {
    pub const ALL: [Self; 3] = [Self::Off, Self::Wide, Self::Fits];

    pub fn id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Wide => "wide",
            Self::Fits => "fits",
        }
    }

    /// The segment's Fluent key, resolved by the view when it renders the choice.
    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "settings-player-bar-island-off",
            Self::Wide => "settings-player-bar-island-wide",
            Self::Fits => "settings-player-bar-island-fits",
        }
    }

    /// Reads a saved choice, keeping the bar for missing or unknown ones.
    pub fn from_id(id: &str) -> Self {
        match id {
            "wide" => Self::Wide,
            "fits" => Self::Fits,
            _ => Self::Off,
        }
    }
}

/// What the account button in the title bar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AccountIcon {
    /// The same person icon for every account. Its saved id is from when it was the default.
    Person,
    /// The logo of the provider in use, in the color of the icons beside it.
    #[default]
    Provider,
    /// The picture of the account at the provider in use.
    Profile,
    /// The picture of the Sonora account.
    Sonora,
}

impl AccountIcon {
    pub const ALL: [Self; 4] = [Self::Person, Self::Provider, Self::Profile, Self::Sonora];

    pub fn id(self) -> &'static str {
        match self {
            Self::Person => "default",
            Self::Provider => "provider",
            Self::Profile => "profile",
            Self::Sonora => "sonora",
        }
    }

    /// The segment's Fluent key, resolved by the view when it renders the choice.
    pub fn key(self) -> &'static str {
        match self {
            Self::Person => "settings-account-icon-person",
            Self::Provider => "settings-account-icon-provider",
            Self::Profile => "settings-account-icon-profile",
            Self::Sonora => "settings-account-icon-sonora",
        }
    }

    /// Reads a saved choice, taking the default for missing or unknown ones.
    pub fn from_id(id: &str) -> Self {
        match id {
            "default" => Self::Person,
            "profile" => Self::Profile,
            "sonora" => Self::Sonora,
            _ => Self::Provider,
        }
    }
}

/// How wide pages stretch on a wide window. `Centered` caps a page at `metrics.page` and stands
/// it in the middle of the content area, `Wide` lets it fill the whole content area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageWidth {
    #[default]
    Centered,
    Wide,
}

impl PageWidth {
    pub const ALL: [Self; 2] = [Self::Centered, Self::Wide];

    pub fn id(self) -> &'static str {
        match self {
            Self::Centered => "centered",
            Self::Wide => "wide",
        }
    }

    /// The label's Fluent key, resolved by the view when it renders the option cards.
    pub fn key(self) -> &'static str {
        match self {
            Self::Centered => "settings-page-width-centered",
            Self::Wide => "settings-page-width-wide",
        }
    }

    /// Reads a saved width id, keeping the centred layout for missing or unknown choices.
    pub fn from_id(id: &str) -> Self {
        match id {
            "wide" => Self::Wide,
            _ => Self::Centered,
        }
    }
}

/// Which watched sources may have changed in one filesystem event.
#[derive(Clone, Copy, Default)]
struct FileChanges {
    settings: bool,
    themes: bool,
    profiles: bool,
}

impl FileChanges {
    const ALL: Self = Self {
        settings: true,
        themes: true,
        profiles: true,
    };

    fn merge(&mut self, other: Self) {
        self.settings |= other.settings;
        self.themes |= other.themes;
        self.profiles |= other.profiles;
    }

    fn any(self) -> bool {
        self.settings || self.themes || self.profiles
    }
}

/// The result of trying to reload `settings.toml`.
#[derive(Clone, Copy)]
enum SettingsReload {
    Unchanged,
    Changed,
    Retry,
}

/// Whether a settings save should be tried again after a transient failure, which carries the
/// error so the last attempt can show it.
enum SettingsSave {
    Complete,
    Retry(String),
}

impl Default for General {
    fn default() -> Self {
        Self {
            language: i18n::AUTO.to_owned(),
            font: system_font(),
            startup: DEFAULT_STARTUP.to_owned(),
            provider: None,
            adaptive_menu: false,
            stay_awake: true,
            now_playing_on_file_open: true,
            taskbar_progress: true,
            launch_at_login: false,
            close_to_tray: true,
            tray_icon: true,
        }
    }
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            check: cfg!(target_os = "windows") || updates_itself(),
            install: true,
            channel: String::new(),
        }
    }
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: "dark".to_owned(),
            adaptive_theme: false,
            system_accent: false,
            ambient: true,
            ambient_motion: true,
            icons: icons::BASE.to_owned(),
            rounding: Rounding::Rounded.id().to_owned(),
            row_size: RowSize::default().id().to_owned(),
            account_icon: AccountIcon::default().id().to_owned(),
            page_width: PageWidth::default().id().to_owned(),
            font_size: DEFAULT_FONT_SIZE,
            interface_scale: 1.,
            blur: true,
            fullscreen_controls_autohide: FullscreenControlsAutohide::Automatic.id().to_owned(),
            backdrops: true,
        }
    }
}

impl Default for WindowStyle {
    fn default() -> Self {
        Self {
            transparent: false,
            transparency: ui::BACKDROP_TRANSPARENCY,
            background_image: None,
            background_image_transparency: ui::WALLPAPER_TRANSPARENCY,
            blur: true,
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            server_side_decorations: true,
            #[cfg(target_os = "windows")]
            rounding: Rounding::Rounded.id().to_owned(),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            rounding: Rounding::Square.id().to_owned(),
            #[cfg(target_os = "macos")]
            rounding: Rounding::Subtle.id().to_owned(),
            controls: true,
            controls_on_left: false,
            #[cfg(not(target_os = "macos"))]
            traffic_lights: false,
            #[cfg(not(target_os = "macos"))]
            traffic_lights_reversed: false,
            os_fullscreen: false,
        }
    }
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            reduce: Stillness::default().id().to_owned(),
            pace: Pace::default().id().to_owned(),
            battery_saver: 0,
            frame_cap: 0,
        }
    }
}

impl Default for PlayerBar {
    fn default() -> Self {
        Self {
            layout: PlayerBarLayout::default().id().to_owned(),
            island: PlayerBarIsland::default().id().to_owned(),
            island_page: true,
            transparent: true,
            time_left: false,
            seek_style: SeekBarStyle::default().id().to_owned(),
        }
    }
}

impl Default for Visualizer {
    fn default() -> Self {
        Self {
            enabled: true,
            style: ui::VisualizerStyle::default().id().to_owned(),
            absolute: false,
            screens: VisualizerScreens::default(),
        }
    }
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            normalisation: false,
            gapless: true,
            sponsorblock: false,
            skip_ai_music: false,
            stream_quality: Quality::default().id().to_owned(),
        }
    }
}

impl Default for Library {
    fn default() -> Self {
        Self {
            folders: Vec::new(),
            offline: false,
            keep_tracks: true,
            cache_gb: crate::vault::CACHE_GB,
        }
    }
}

impl Default for Lyrics {
    fn default() -> Self {
        Self {
            enabled: true,
            // Kugou, NetEase and Genius, the last three, start switched off.
            sources: {
                // sorted, as switching a source keeps them
                let mut sources: Vec<String> = LYRICS_SOURCES[..9]
                    .iter()
                    .map(|name| name.to_string())
                    .collect();
                sources.sort();
                sources
            },
            priority: lyrics_priority(&[]),
            prefer_word_synced: true,
            prefer_duets: false,
            local_files: true,
            karaoke: true,
            blur: true,
            scroll_plain: true,
            romanized: true,
            romanized_first: false,
            font: system_font(),
            panel_scale: DEFAULT_LYRICS_SCALE,
            fullscreen_scale: DEFAULT_LYRICS_SCALE,
            romanization: RomanizationScripts::default(),
            translation_enabled: false,
            translation_provider: Provider::default(),
            translation_base_url: String::new(),
            translation_model: String::new(),
            translation_language: String::new(),
        }
    }
}

impl Default for Spotify {
    fn default() -> Self {
        Self {
            connect: true,
            connect_name: ConnectName::Both,
            connect_custom_name: String::new(),
        }
    }
}

impl Default for SonoraAccount {
    fn default() -> Self {
        Self { remote: true }
    }
}

impl Default for Sessions {
    fn default() -> Self {
        Self {
            official: true,
            server: String::new(),
        }
    }
}

impl Default for Discord {
    fn default() -> Self {
        Self {
            presence: false,
            name: DiscordName::Sonora,
            display: DiscordDisplay::Name,
            show_paused: false,
            badge: DiscordBadge::Off,
            without_details: false,
            show_album: true,
            hide_on_connect: false,
            sonora_button: true,
            provider_button: true,
            local_artwork: true,
            upload_covers: true,
            cover_official: true,
            cover_server: String::new(),
        }
    }
}

impl Default for Scrobbling {
    fn default() -> Self {
        Self {
            off: BTreeSet::new(),
            forward_favorites: BTreeSet::new(),
            skip_providers: BTreeSet::new(),
            percent: scrobble::Threshold::default().percent,
            four_minutes: scrobble::Threshold::default().full_play,
        }
    }
}

impl Values {
    /// The values as they are used, with whatever a hand edit or an older Sonora left settled
    /// against the stored equalizer `profiles`.
    fn settled(mut self, profiles: &[Profile]) -> Self {
        settle_rules(&mut self.equalizer.rules, profiles);
        self
    }
}

/// One narrowed filter axis as stored per table: a flag that is on, or a range the user
/// shrank. Whole ranges and flags that are off read as untouched and take no space.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum FilterValue {
    Flag(bool),
    Range(f32, f32),
}

/// Everything `state.sqlite` holds under the `runtime` key: values the app changes on its own
/// while running, so saving them never rewrites `settings.toml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct StateValues {
    volume: f32,
    sidebar_width: f32,
    sidebar_open: bool,
    sidebar_rail: bool,
    sidebar_right_width: f32,
    sidebar_right_open: bool,
    sidebar_right_tab: SideTab,
    fullscreen_tab: Option<SideTab>,
    /// How the queue shuffles, kept as two switches since an older build reads the first one as
    /// a plain on or off.
    shuffle: bool,
    smart_shuffle: bool,
    repeat: Repeat,
    radio: bool,
    /// The provider the last session signed in to, or `None` while nothing was ever chosen or
    /// every account was signed out. It is left out of the saved value when `None`, so an older
    /// build reads its own default instead of failing on a null.
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    /// The account each slot was signed in to last, by slug, for telling whether another device uses
    /// the same one.
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    accounts: HashMap<String, String>,
    tables: HashMap<String, Layout>,
    sorting: HashMap<String, Option<Sorting>>,
    filters: HashMap<String, HashMap<String, FilterValue>>,
    views: HashMap<String, Mode>,
    pinned: Vec<Held>,
    sidebar_pinned_open: bool,
    sidebar_full_library: bool,
    sidebar_pin_sort: String,
    sidebar_pin_reversed: bool,
    friends_feed_open: bool,
    /// The saved queues, of which this value holds the live one.
    #[serde(rename = "resume")]
    queues: KeptQueues,
    window: Option<Frame>,
    mini_player: Option<Frame>,
    system_theme: String,
    /// The variant last chosen in each theme family, by family id.
    theme_variants: HashMap<String, String>,
    /// The search results the listener chose, newest first, without repeats.
    picks: Vec<Picked>,
    /// Missing system requirements the user asked never to hear about again, by slug.
    silenced_requirements: Vec<String>,
    /// Whether the equalizer screen shows its advanced controls, off so a first look shows only
    /// the switch, the curve and the presets.
    equalizer_advanced: bool,
    /// The unnamed equalizer profile presets load into, while there is one.
    equalizer_scratch: Option<Profile>,
    /// Whether the tag editor puts back the dates of the files it rewrites, as the listener
    /// last left its checkbox.
    keep_tag_dates: bool,
    /// Whether the listener went through the setup, after which only its first page comes back.
    onboarded: bool,
}

impl Default for StateValues {
    fn default() -> Self {
        Self {
            volume: DEFAULT_VOLUME,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            sidebar_open: true,
            sidebar_rail: false,
            sidebar_right_width: DEFAULT_SIDEBAR_RIGHT_WIDTH,
            sidebar_right_open: false,
            sidebar_right_tab: SideTab::Queue,
            fullscreen_tab: Some(SideTab::Lyrics),
            shuffle: false,
            smart_shuffle: false,
            repeat: Repeat::Off,
            radio: true,
            provider: None,
            accounts: HashMap::new(),
            tables: HashMap::new(),
            sorting: HashMap::new(),
            filters: HashMap::new(),
            views: HashMap::new(),
            pinned: Vec::new(),
            sidebar_pinned_open: false,
            sidebar_full_library: false,
            sidebar_pin_sort: String::new(),
            sidebar_pin_reversed: false,
            friends_feed_open: true,
            queues: KeptQueues::default(),
            window: None,
            mini_player: None,
            system_theme: ThemeKind::Dark.id().to_owned(),
            theme_variants: HashMap::new(),
            picks: Vec::new(),
            silenced_requirements: Vec::new(),
            equalizer_advanced: false,
            equalizer_scratch: None,
            keep_tag_dates: false,
            onboarded: false,
        }
    }
}

/// Stages the runtime JSON and resume position for writes through a shared SQLite connection.
/// Saving the whole runtime state clears the separate position saved before it.
struct StateStore {
    database: Database,
    /// Held for the whole of a write, so two writers never interleave.
    connection: Mutex<Option<rusqlite::Connection>>,
    /// What no writer has taken yet.
    staged: Mutex<Staged>,
}

/// The state waiting to be written: the encoded runtime state, the parked queues when they changed
/// along with it, and the position the resumed track has moved to since it was encoded.
#[derive(Default)]
struct Staged {
    runtime: Option<String>,
    parked: Option<String>,
    position: Option<f32>,
}

impl Staged {
    fn is_empty(&self) -> bool {
        self.runtime.is_none() && self.parked.is_none() && self.position.is_none()
    }

    /// Puts back what a failed write took, under anything newer staged meanwhile. A newer
    /// runtime state carries a newer position too.
    fn restore(&mut self, failed: Staged) {
        if self.parked.is_none() {
            self.parked = failed.parked;
        }
        if self.runtime.is_some() {
            return;
        }
        self.runtime = failed.runtime;
        if self.position.is_none() {
            self.position = failed.position;
        }
    }
}

impl StateStore {
    fn new(database: Database) -> Self {
        Self {
            database,
            connection: Mutex::new(None),
            staged: Mutex::new(Staged::default()),
        }
    }

    /// Runs `work` on the kept connection, opening one when there is none. A failure drops the
    /// connection, so the next call starts from a fresh one.
    fn with<T>(&self, work: impl FnOnce(&rusqlite::Connection) -> Result<T>) -> Result<T> {
        let mut kept = lock(&self.connection);
        let connection = match kept.take() {
            Some(connection) => connection,
            None => self.database.open()?,
        };
        let done = work(&connection);
        if done.is_ok() {
            *kept = Some(connection);
        }
        done
    }

    /// The runtime state, with the resumed track at the position saved after it. A database
    /// from before the position had a row of its own has the position in the blob alone.
    fn load(&self) -> Result<Option<StateValues>> {
        type Row = Option<String>;
        let (encoded, position, parked): (Row, Row, Row) = self.with(|connection| {
            let value = |key: &str| {
                connection
                    .query_row(
                        "SELECT value FROM app_state WHERE key = ?",
                        params![key],
                        |row| row.get(0),
                    )
                    .optional()
                    .context("cannot read app state")
            };
            Ok((
                value(RUNTIME)?,
                value(RESUME_POSITION)?,
                value(PARKED_QUEUES)?,
            ))
        })?;
        let Some(encoded) = encoded else {
            return Ok(None);
        };
        let mut state: StateValues =
            serde_json::from_str(&encoded).context("cannot decode app state")?;
        state.queues = state.queues.joined_by(parked.as_deref());
        if let Some(position) = position.and_then(|position| position.parse().ok()) {
            state.queues.set_position(position);
        }
        Ok(Some(state))
    }

    /// Encodes `state` as the next value to write, replacing one no writer has taken yet. It
    /// carries the position, so a position staged before it is dropped. Parked queues that changed
    /// are staged with it, so a queue is never written as gone from one place before the other.
    fn stage(&self, state: &mut StateValues) -> Result<()> {
        let encoded = serde_json::to_string(state).context("cannot encode app state")?;
        let parked = state
            .queues
            .unsaved()
            .transpose()
            .context("cannot encode the parked queues")?;
        let mut staged = lock(&self.staged);
        staged.runtime = Some(encoded);
        staged.position = None;
        if parked.is_some() {
            staged.parked = parked;
        }
        Ok(())
    }

    /// Stages where the resumed track has moved to, without encoding the rest of the state.
    fn stage_position(&self, position: f32) {
        lock(&self.staged).position = Some(position);
    }

    /// Takes the latest staged values while holding the connection and writes them in order.
    /// A failed write leaves values staged unless newer ones arrived, and the UI thread calls this only on quit.
    fn write_staged(&self) -> Result<()> {
        self.with(|connection| {
            let staged = std::mem::take(&mut *lock(&self.staged));
            if staged.is_empty() {
                return Ok(());
            }
            let written = write_state(connection, &staged);
            if written.is_err() {
                lock(&self.staged).restore(staged);
            }
            written.context("cannot save app state")
        })
    }

    #[cfg(test)]
    fn save(&self, state: &mut StateValues) -> Result<()> {
        self.stage(state)?;
        self.write_staged()
    }
}

/// Preferences from `settings.toml` and runtime state from `state.sqlite`, each saved on its own
/// debounce. `broken` protects a file that does not read from being overwritten with defaults.
pub struct AppSettings {
    values: Values,
    state: StateValues,
    path: PathBuf,
    /// Every equalizer profile, the unnamed one included. Named ones are saved as files.
    profiles: Vec<Profile>,
    profile_files: ProfileFiles,
    /// The debounced write of the named equalizer profiles.
    save_profiles: Option<Task<()>>,
    /// The theme files in the user's themes folder.
    themes: Vec<ThemeVariant>,
    /// The bundled themes and `themes`, grouped the way the Appearance page lists them.
    families: Vec<ThemeFamily>,
    /// The accent colour the system last reported, `None` while it reports none.
    system_accent_colour: Option<Hsla>,
    store: Arc<StateStore>,
    save: Option<Task<()>>,
    save_state: Option<Task<()>>,
    /// The debounced write of the resumed track's position alone.
    save_position: Option<Task<()>>,
    /// Set from a runtime state change until the debounce stages it for writing.
    state_changed: bool,
    watch: Option<Subscription>,
    mini_watch: Option<Subscription>,
    writable: bool,
    /// What `settings.toml` held when it was last read or written, so the watcher can tell our
    /// own writes from another program's and a save can edit the text in place.
    disk: Option<Vec<u8>>,
    /// The line to fix while `settings.toml` does not read.
    broken: Option<usize>,
    /// Whether the `settings.json` of an older Sonora could not be moved over, which leaves the
    /// settings read-only until a launch where it can.
    unmoved: bool,
    /// The watch on the config folder. Dropping it ends the watch.
    watcher: Option<RecommendedWatcher>,
    reload: Option<Task<()>>,
    /// Set once a save gives up after its retries, so the failure toast shows once until a
    /// save lands again.
    failing: bool,
    /// Which translation providers hold a key in the OS keychain, as last read or
    /// saved. The keys themselves never enter settings.
    translation_keys_saved: [TranslationKeyState; 3],
    /// Bumped on every successful key save, so replacing a rejected key with a
    /// valid one is a change observers can see, not only key presence.
    translation_key_revision: u64,
    /// Serializes every keychain read, save, and delete, so a slow startup
    /// read can never overwrite a key saved while it ran, and two saves land
    /// in the order they were asked for.
    translation_key_lock: Arc<futures::lock::Mutex<()>>,
    /// The startup keychain read, kept so it is not cancelled.
    translation_key_task: Option<Task<()>>,
}

/// Whether a translation provider's key is in the OS keychain, as last read.
/// `Unknown` is its own answer: a keychain that would not answer is not proof
/// no key is saved, so the delete button stays and a legacy key is never
/// written over whatever the keychain already holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslationKeyState {
    Unknown,
    Saved,
    Missing,
}

/// Emitted after settings reload or the selected custom palette changes.
/// Theme owners repaint because a reload never calls `Theme::set` itself.
pub struct Reloaded;

impl EventEmitter<Reloaded> for AppSettings {}

/// Another program changed the equalizer profile that plays, and nothing else that `Reloaded`
/// stands for.
pub(crate) struct PlayingProfileChanged;

impl EventEmitter<PlayingProfileChanged> for AppSettings {}

impl AppSettings {
    /// Loads from the standard config and data paths.
    pub fn load(database: Database) -> Self {
        Self::load_from(settings_path(), StateStore::new(database))
    }

    /// Loads from `folder` instead, for a test that needs settings of its own.
    #[cfg(test)]
    pub(crate) fn kept_in(folder: &Path) -> Self {
        let database = Database::at(folder.join("state.sqlite"));
        Self::load_from(folder.join("settings.toml"), StateStore::new(database))
    }

    /// A missing or unreadable `state.sqlite` row yields the default runtime state. Without a
    /// `settings.toml`, the `settings.json` an older Sonora kept beside it is moved over once,
    /// and without either a file holding only the header is made, so there is one to edit.
    fn load_from(path: PathBuf, store: StateStore) -> Self {
        let mut state = match store.load() {
            Ok(Some(saved)) => saved,
            Ok(None) => StateValues::default(),
            Err(error) => {
                log::warn!("settings: cannot load app state: {error:#}");
                StateValues::default()
            }
        };
        let (bytes, writable) = match fs::read(&path) {
            Ok(bytes) => (Some(bytes), true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (None, true),
            Err(error) => {
                log::warn!("settings: cannot read {}: {error}", path.display());
                (None, false)
            }
        };
        let profiles_path = profiles_path(&path);
        let (named, profile_files) = load_profiles(&profiles_path);
        let read = bytes.map(|bytes| {
            let text = String::from_utf8_lossy(&bytes);
            warn_unknown(&path, &text);
            (file::read(&text), bytes)
        });
        let mut unmoved = false;
        let (values, writable, disk, broken, named, profile_files) = match read {
            Some((Ok(values), bytes)) => {
                (values, writable, Some(bytes), None, named, profile_files)
            }
            Some((Err(line), _)) => {
                log::warn!("settings: cannot read {}, line {line}", path.display());
                (
                    Values::default(),
                    false,
                    None,
                    Some(line),
                    named,
                    profile_files,
                )
            }
            None if writable => match legacy::import(&path, &profiles_path, &mut state, &store) {
                Ok(Some(imported)) => (
                    imported.values,
                    true,
                    Some(imported.disk),
                    None,
                    imported.named,
                    imported.files,
                ),
                Err(error) => {
                    log::error!("settings: {error:#}");
                    unmoved = true;
                    (Values::default(), false, None, None, named, profile_files)
                }
                Ok(None) => {
                    let created = path
                        .parent()
                        .map_or(Ok(()), fs::create_dir_all)
                        .context("cannot create the settings folder")
                        .and_then(|()| replace(&path, file::HEADER.as_bytes()));
                    let disk = match created {
                        Ok(()) => Some(file::HEADER.as_bytes().to_vec()),
                        Err(error) => {
                            log::warn!("settings: cannot create {}: {error:#}", path.display());
                            None
                        }
                    };
                    (Values::default(), true, disk, None, named, profile_files)
                }
            },
            None => (Values::default(), false, None, None, named, profile_files),
        };
        let mut profiles: Vec<Profile> = state.equalizer_scratch.clone().into_iter().collect();
        profiles.extend(named);
        if profiles.is_empty() {
            profiles.push(Profile::flat());
        }
        let values = values.settled(&profiles);

        let themes = themes::load(&themes_path(&path), &[]).themes;
        let families = themes::catalog(&themes);

        Self {
            values,
            state,
            path,
            profiles,
            profile_files,
            save_profiles: None,
            themes,
            families,
            system_accent_colour: None,
            store: Arc::new(store),
            save: None,
            save_state: None,
            save_position: None,
            state_changed: false,
            watch: None,
            mini_watch: None,
            writable,
            disk,
            broken,
            unmoved,
            watcher: None,
            reload: None,
            failing: false,
            translation_keys_saved: [TranslationKeyState::Unknown; 3],
            translation_key_revision: 0,
            translation_key_lock: Arc::new(futures::lock::Mutex::new(())),
            translation_key_task: None,
        }
    }

    /// Tells the user that `settings.toml` does not read, or that an older `settings.json` could
    /// not be moved over, and that changes are not saved until it does. Does nothing while the
    /// files are fine.
    pub fn report_broken(&self, cx: &mut App) {
        if let Some(line) = self.broken {
            Toasts::about(
                Outcome::Failed,
                "toast-settings-broken",
                line.to_string(),
                cx,
            );
        } else if self.unmoved {
            Toasts::about(
                Outcome::Failed,
                "toast-settings-unmoved",
                legacy::LEGACY_FILE.to_owned(),
                cx,
            );
        }
    }

    pub fn volume(&self) -> f32 {
        self.state.volume.clamp(0., 1.)
    }

    pub fn normalisation(&self) -> bool {
        self.values.playback.normalisation
    }

    pub fn gapless(&self) -> bool {
        self.values.playback.gapless
    }

    pub fn sponsorblock(&self) -> bool {
        self.values.playback.sponsorblock
    }

    pub fn skip_ai_music(&self) -> bool {
        self.values.playback.skip_ai_music
    }

    pub fn keep_tracks(&self) -> bool {
        self.values.library.keep_tracks
    }

    /// The cache limit in gigabytes, held within the setting's bounds whatever a hand-edited
    /// settings file says.
    pub fn cache_gb(&self) -> u32 {
        let (low, high) = crate::vault::CACHE_GB_RANGE;
        self.values.library.cache_gb.clamp(low, high)
    }

    pub fn offline_mode(&self) -> bool {
        self.values.library.offline
    }

    /// Whether Sonora shows up as a Spotify Connect device while a Spotify account is signed in.
    pub fn spotify_connect(&self) -> bool {
        self.values.spotify.connect
    }

    /// How Sonora is named in the device list of Spotify's apps.
    pub fn spotify_connect_name(&self) -> ConnectName {
        self.values.spotify.connect_name
    }

    /// The name Sonora goes by in that list when it is `ConnectName::Custom`.
    pub fn spotify_connect_custom_name(&self) -> &str {
        &self.values.spotify.connect_custom_name
    }

    /// Whether any bar holds the Sessions button.
    pub fn sessions_button(&self) -> bool {
        self.panels().holds(Item::Sessions)
    }

    /// What every slot of the bars holds.
    pub fn panels(&self) -> Panels {
        match &self.values.panels {
            Some(stored) => Panels::read(stored),
            None => Panels::default(),
        }
    }

    /// Whether this app takes part in Sonora Remote, by which the listener's devices share one playback and control
    /// each other.
    pub fn sonora_remote(&self) -> bool {
        self.values.account.remote
    }

    /// Whether Sonora Sessions go through the official server.
    pub fn sessions_official(&self) -> bool {
        self.values.sessions.official
    }

    /// The address of the server to use instead of the official one, as typed.
    pub fn sessions_server(&self) -> &str {
        &self.values.sessions.server
    }

    /// Whether the playing track is published to a local Discord client.
    pub fn discord_presence(&self) -> bool {
        self.values.discord.presence
    }

    /// What the Discord status names itself after "listening to".
    pub fn discord_name(&self) -> DiscordName {
        self.values.discord.name
    }

    /// The name the Discord status goes out with. While details are hidden, a name that says which
    /// track is playing gives way to Sonora's.
    pub fn discord_shown_name(&self) -> DiscordName {
        match self.values.discord.name {
            name if self.values.discord.without_details && name.names_track() => {
                DiscordName::Sonora
            }
            name => name,
        }
    }

    /// What Discord's member list shows of the status.
    pub fn discord_display(&self) -> DiscordDisplay {
        self.values.discord.display
    }

    /// Whether the Discord status stays up while the track is paused.
    pub fn discord_show_paused(&self) -> bool {
        self.values.discord.show_paused
    }

    /// Which small picture the Discord status carries on its cover.
    pub fn discord_badge(&self) -> DiscordBadge {
        self.values.discord.badge
    }

    /// Whether the Discord status steps aside while Spotify Connect has playback, here or on
    /// another of the account's devices, for a listener who shows Spotify's own status instead.
    pub fn discord_hide_on_connect(&self) -> bool {
        self.values.discord.hide_on_connect
    }

    /// Whether the Discord status leaves the track out and only says that music is playing.
    pub fn discord_without_details(&self) -> bool {
        self.values.discord.without_details
    }

    /// Whether the Discord status names the album on the line under the artist.
    pub fn discord_show_album(&self) -> bool {
        self.values.discord.show_album
    }

    /// Whether the Discord status carries a button that opens the Sonora project page.
    pub fn discord_sonora_button(&self) -> bool {
        self.values.discord.sonora_button
    }

    /// Whether the Discord status carries a button that opens the track on sono.rs.
    pub fn discord_provider_button(&self) -> bool {
        self.values.discord.provider_button
    }

    /// Whether a local file's artist and album may be sent to a public catalogue to find a cover
    /// for its Discord status. Streamed tracks are looked up regardless.
    pub fn artwork_for_local_files(&self) -> bool {
        self.values.discord.local_artwork
    }

    /// Whether a cover no public catalogue has may be fetched from the provider and uploaded to
    /// a temporary public host, so the Discord status can show it. On unless the user turns it off.
    pub fn discord_upload_covers(&self) -> bool {
        self.values.discord.upload_covers
    }

    /// Whether covers are uploaded to the official cover server.
    pub fn discord_cover_official(&self) -> bool {
        self.values.discord.cover_official
    }

    /// The address of the cover server to use instead of the official one, as typed.
    pub fn discord_cover_server(&self) -> &str {
        &self.values.discord.cover_server
    }

    pub fn lyrics_for_local_files(&self) -> bool {
        self.values.lyrics.local_files
    }

    pub fn output_device(&self) -> Option<&str> {
        self.values.output.device.as_deref()
    }

    pub fn output_rate(&self) -> Option<u32> {
        self.values.output.rate
    }

    pub fn output_buffer(&self) -> Option<u32> {
        self.values.output.buffer
    }

    pub fn output_match_rate(&self) -> bool {
        self.values.output.match_rate
    }

    /// How a Subsonic server is asked to convert tracks. A format this build does not know reads
    /// as none.
    pub fn transcode(&self) -> Transcode {
        Transcode {
            codec: self
                .values
                .subsonic
                .format
                .as_deref()
                .and_then(Codec::from_id),
            bitrate: self.values.subsonic.bitrate,
        }
    }

    /// The stream level asked of a streaming service. A level this build does not know reads as
    /// the best.
    pub fn quality(&self) -> Quality {
        Quality::from_id(&self.values.playback.stream_quality).unwrap_or_default()
    }

    pub fn lyrics_enabled(&self) -> bool {
        self.values.lyrics.enabled
    }

    pub fn lyrics_providers(&self) -> &[String] {
        &self.values.lyrics.sources
    }

    /// Every known lyrics source, the preferred one first, disabled ones included.
    pub fn lyrics_provider_priority(&self) -> Vec<String> {
        lyrics_priority(&self.values.lyrics.priority)
    }

    /// The enabled lyrics sources, the preferred one first.
    pub fn enabled_lyrics_provider_priority(&self) -> Vec<String> {
        self.lyrics_provider_priority()
            .into_iter()
            .filter(|name| self.lyrics_provider_enabled(name))
            .collect()
    }

    /// Moves an enabled source into `gap`, counted between the enabled sources from 0 before the
    /// first to their count after the last. Disabled sources keep their place.
    pub fn place_lyrics_provider(&mut self, provider: &str, gap: usize, cx: &mut Context<Self>) {
        let mut order = self.lyrics_provider_priority();
        if !place_lyrics_provider(&mut order, &self.values.lyrics.sources, provider, gap) {
            return;
        }
        self.values.lyrics.priority = order;
        self.schedule_save(cx);
    }

    /// The kind of lyrics shown ahead of any others, whatever their source.
    pub fn lyrics_preference(&self) -> Preference {
        let lyrics = &self.values.lyrics;
        match (lyrics.prefer_duets, lyrics.prefer_word_synced) {
            (true, _) => Preference::Duets,
            (false, true) => Preference::WordSynced,
            (false, false) => Preference::SourceOrder,
        }
    }

    pub fn lyrics_provider_enabled(&self, provider: &str) -> bool {
        self.values
            .lyrics
            .sources
            .iter()
            .any(|name| name == provider)
    }

    pub fn karaoke_lyrics(&self) -> bool {
        self.values.lyrics.karaoke
    }

    pub fn blur_lyrics(&self) -> bool {
        self.values.lyrics.blur
    }

    pub fn scroll_plain_lyrics(&self) -> bool {
        self.values.lyrics.scroll_plain
    }

    pub fn romanized_lyrics(&self) -> bool {
        self.values.lyrics.romanized
    }

    pub fn romanized_first(&self) -> bool {
        self.values.lyrics.romanized_first
    }

    /// How the listener reads lyrics: the writing systems shown romanized, none while romanization
    /// is off, and which of the two texts is the main line.
    pub fn lyrics_reading(&self) -> Reading {
        Reading {
            scripts: match self.romanized_lyrics() {
                true => self.romanization_scripts().scripts(),
                false => Scripts::NONE,
            },
            romanized_first: self.romanized_first(),
        }
    }

    /// The font picked for the lyrics, or [`SYSTEM_FONT`] while they follow the interface's.
    pub fn lyrics_font(&self) -> &str {
        &self.values.lyrics.font
    }

    pub fn panel_lyrics_scale(&self) -> f32 {
        self.values
            .lyrics
            .panel_scale
            .clamp(ui::MIN_LYRICS_SCALE, ui::MAX_LYRICS_SCALE)
    }

    pub fn fullscreen_lyrics_scale(&self) -> f32 {
        self.values
            .lyrics
            .fullscreen_scale
            .clamp(ui::MIN_LYRICS_SCALE, ui::MAX_LYRICS_SCALE)
    }

    pub fn romanization_scripts(&self) -> RomanizationScripts {
        self.values.lyrics.romanization
    }

    pub fn lyrics_translation_enabled(&self) -> bool {
        self.values.lyrics.translation_enabled
    }

    pub fn translation_provider(&self) -> Provider {
        self.values.lyrics.translation_provider
    }

    pub fn translation_base_url(&self) -> &str {
        &self.values.lyrics.translation_base_url
    }

    pub fn translation_model(&self) -> &str {
        &self.values.lyrics.translation_model
    }

    /// The language lyrics are translated into, by its id. Empty follows the app language.
    pub fn translation_language(&self) -> &str {
        &self.values.lyrics.translation_language
    }

    /// Whether a key is known saved for the translation provider in the OS
    /// keychain. Always false for Google, and false while the keychain has
    /// not answered, so no translation is attempted on a guess.
    pub fn translation_key_saved(&self, provider: Provider) -> bool {
        self.translation_key_state(provider) == TranslationKeyState::Saved
    }

    /// What the keychain last said about the provider's key.
    pub fn translation_key_state(&self, provider: Provider) -> TranslationKeyState {
        match provider {
            Provider::Google => TranslationKeyState::Missing,
            Provider::Gemini => self.translation_keys_saved[0],
            Provider::OpenAI => self.translation_keys_saved[1],
            Provider::OpenAiCompatible => self.translation_keys_saved[2],
        }
    }

    /// How many key saves have landed, so a replacement key re-runs translation.
    pub fn translation_key_revision(&self) -> u64 {
        self.translation_key_revision
    }

    fn set_translation_key_saved(&mut self, provider: Provider, state: TranslationKeyState) {
        match provider {
            Provider::Google => {}
            Provider::Gemini => self.translation_keys_saved[0] = state,
            Provider::OpenAI => self.translation_keys_saved[1] = state,
            Provider::OpenAiCompatible => self.translation_keys_saved[2] = state,
        }
    }

    /// Reads which translation providers hold a key in the OS keychain, once at
    /// launch, moving any key an older Sonora kept in its keys file into the
    /// keychain and removing that file. Only whether a key exists is kept here;
    /// the key itself is read again when a translation runs.
    pub fn load_translation_keys(&mut self, cx: &mut Context<Self>) {
        let lock = self.translation_key_lock.clone();
        self.translation_key_task = Some(cx.spawn(async move |this, cx| {
            let _guard = lock.lock().await;
            for provider in [
                Provider::Gemini,
                Provider::OpenAI,
                Provider::OpenAiCompatible,
            ] {
                let Some(url) = provider.keychain_url() else {
                    continue;
                };
                let read = cx.update(|cx| cx.read_credentials(url)).await;
                let state = match &read {
                    Ok(Some((_, key))) if key.iter().any(|byte| !byte.is_ascii_whitespace()) => {
                        // The keychain already holds a key, so a plaintext
                        // copy left in the old file must not stay on disk.
                        remove_legacy_translation_key(provider);
                        TranslationKeyState::Saved
                    }
                    Ok(_) => match legacy_translation_key(provider) {
                        // A key file from before the keychain: move it over,
                        // then remove it, so the key lives in one place only.
                        Some(key) => {
                            let written = cx
                                .update(|cx| {
                                    cx.write_credentials(url, provider.name(), key.as_bytes())
                                })
                                .await;
                            match written {
                                Ok(()) => {
                                    remove_legacy_translation_key(provider);
                                    TranslationKeyState::Saved
                                }
                                // The keychain would not take it: the old
                                // file keeps the only copy for the next
                                // launch, and the state stays unknown.
                                Err(_) => TranslationKeyState::Unknown,
                            }
                        }
                        None => {
                            // No usable key for this provider: a corrupt or
                            // partial old file is cleaned up here, keeping
                            // any other provider's valid key for its turn.
                            remove_legacy_translation_key(provider);
                            TranslationKeyState::Missing
                        }
                    },
                    // The keychain would not answer. That is not proof no
                    // key is saved: nothing is migrated over whatever it
                    // holds, and the state stays unknown.
                    Err(_) => TranslationKeyState::Unknown,
                };
                this.update(cx, |this, cx| {
                    this.set_translation_key_saved(provider, state);
                    cx.notify();
                })
                .ok();
            }
        }));
    }

    /// The language lyrics are translated into, as a BCP 47 tag: the chosen language,
    /// or the app language when none is chosen.
    pub fn translation_target(&self) -> String {
        match self.values.lyrics.translation_language.trim() {
            "" => i18n::language().id().to_owned(),
            language => language.to_owned(),
        }
    }

    /// What a translation run needs: the chosen provider, server address, model name,
    /// and target language.
    pub fn translation_request(&self) -> crate::translate::TranslateRequest {
        crate::translate::TranslateRequest {
            provider: self.values.lyrics.translation_provider,
            base_url: self.values.lyrics.translation_base_url.clone(),
            model: self.values.lyrics.translation_model.clone(),
            target: self.translation_target(),
            api_key: None,
        }
    }

    pub fn adaptive_menu(&self) -> bool {
        self.values.general.adaptive_menu
    }

    pub fn update_channel(&self) -> Channel {
        Channel::from_id(&self.values.updates.channel)
    }

    pub fn check_updates(&self) -> bool {
        self.values.updates.check
    }

    pub fn auto_update(&self) -> bool {
        self.values.updates.install
    }

    pub fn close_to_tray(&self) -> bool {
        self.values.general.close_to_tray
    }

    pub fn tray_icon(&self) -> bool {
        self.values.general.tray_icon
    }

    pub fn launch_at_login(&self) -> bool {
        self.values.general.launch_at_login
    }

    /// Whether the values come from a `settings.toml` Sonora can save to. It is false while the
    /// file cannot be read or does not parse, when defaults stand in for what the user chose.
    pub fn writable(&self) -> bool {
        self.writable
    }

    /// Whether music keeps the system awake and, in fullscreen, the display.
    pub fn stay_awake(&self) -> bool {
        self.values.general.stay_awake
    }

    /// Whether a file opened from a file manager goes straight to the now playing view.
    pub fn now_playing_on_file_open(&self) -> bool {
        self.values.general.now_playing_on_file_open
    }

    /// Whether the Windows taskbar button fills with the track's progress while it plays.
    pub fn taskbar_progress(&self) -> bool {
        self.values.general.taskbar_progress
    }

    /// Whether plays from the provider with this slug are submitted to the linked scrobbling
    /// services. The provider itself hears about them either way.
    pub fn scrobbles(&self, provider: &str) -> bool {
        !self.values.scrobbling.skip_providers.contains(provider)
    }

    /// Whether listens go to the scrobbling service with this slug once it is linked.
    pub fn scrobbling_on(&self, service: &str) -> bool {
        !self.values.scrobbling.off.contains(service)
    }

    /// Whether the listener opted in to sharing favorite changes with this service.
    pub fn forwards_favorites(&self, service: &str) -> bool {
        self.values.scrobbling.forward_favorites.contains(service)
    }

    /// How much of a track has to play before it is scrobbled, with the percent held within
    /// [`scrobble::PERCENT_RANGE`] whatever a hand-edited settings file says.
    pub fn scrobble_threshold(&self) -> scrobble::Threshold {
        let range = scrobble::PERCENT_RANGE;
        scrobble::Threshold {
            percent: self
                .values
                .scrobbling
                .percent
                .clamp(*range.start(), *range.end()),
            full_play: self.values.scrobbling.four_minutes,
        }
    }

    pub fn sidebar_width(&self) -> f32 {
        self.state.sidebar_width
    }

    pub fn sidebar_open(&self) -> bool {
        self.state.sidebar_open
    }

    pub fn sidebar_rail(&self) -> bool {
        self.state.sidebar_rail
    }

    pub fn sidebar_right_width(&self) -> f32 {
        self.state.sidebar_right_width
    }

    pub fn sidebar_right_open(&self) -> bool {
        self.state.sidebar_right_open
    }

    /// The queue stands in for the lyrics while they are turned off.
    pub fn sidebar_right_tab(&self) -> SideTab {
        match self.state.sidebar_right_tab {
            SideTab::Lyrics if !self.lyrics_enabled() => SideTab::Queue,
            tab => tab,
        }
    }

    /// The panel the fullscreen view last showed beside the cover, or `None` when it showed the
    /// artwork alone, or while lyrics are turned off.
    pub fn fullscreen_tab(&self) -> Option<SideTab> {
        self.state
            .fullscreen_tab
            .filter(|tab| *tab != SideTab::Lyrics || self.lyrics_enabled())
    }

    pub fn shuffle(&self) -> Shuffle {
        match self.state.shuffle && self.state.smart_shuffle {
            true => Shuffle::Smart,
            false => self.state.shuffle.into(),
        }
    }

    pub fn repeat(&self) -> Repeat {
        self.state.repeat
    }

    pub fn radio(&self) -> bool {
        self.state.radio
    }

    pub fn language(&self) -> &str {
        &self.values.general.language
    }

    pub fn font(&self) -> &str {
        &self.values.general.font
    }

    /// The provider to open at launch: the one picked for startup, or else the last one signed
    /// in to. `None` means there is nothing to open and the sign-in page comes up. Older builds
    /// wrote an empty slug for that, which reads as `None` too.
    pub fn provider(&self) -> Option<&str> {
        self.values
            .general
            .provider
            .as_deref()
            .or(self.state.provider.as_deref())
            .filter(|slug| !slug.is_empty())
    }

    /// The provider explicitly selected for startup, or `None` to restore the last-used provider.
    pub fn startup_provider(&self) -> Option<&str> {
        self.values.general.provider.as_deref()
    }

    pub fn local_folders(&self) -> &[PathBuf] {
        &self.values.library.folders
    }

    pub fn startup(&self) -> &str {
        &self.values.general.startup
    }

    pub fn theme(&self) -> &str {
        &self.values.appearance.theme
    }

    /// Every theme file, bundled first and then the user's, grouped into families. The built-in
    /// System, Dark and Light themes are not in it and stay in `ThemeKind::ALL`.
    pub fn theme_families(&self) -> &[ThemeFamily] {
        &self.families
    }

    /// The family and variant of the selected theme, or `None` while a built-in theme is
    /// selected or the selected file is gone.
    pub fn theme_variant(&self) -> Option<(&ThemeFamily, &ThemeVariant)> {
        self.families.iter().find_map(|family| {
            family
                .variant(self.theme())
                .map(|variant| (family, variant))
        })
    }

    /// The variant choosing `family` would select: the one last chosen in it, else the first
    /// whose lightness matches the system appearance, else the first.
    pub fn family_variant(&self, family: &str, cx: &App) -> Option<&ThemeVariant> {
        let family = self.families.iter().find(|found| found.id == family)?;
        let light = ThemeKind::System.resolved(cx) == ThemeKind::Light;
        self.state
            .theme_variants
            .get(&family.id)
            .and_then(|id| family.variant(id))
            .or_else(|| {
                family
                    .variants
                    .iter()
                    .find(|variant| variant.is_light() == light)
            })
            .or_else(|| family.variants.first())
    }

    pub fn adaptive_theme(&self) -> bool {
        self.values.appearance.adaptive_theme
    }

    /// Whether the theme wears the system's accent colour in place of its own.
    pub fn system_accent(&self) -> bool {
        self.values.appearance.system_accent
    }

    /// The arrangement of the workspace's playback controls. Unknown saved ids use Classic, and
    /// so does Compact while the bar may float as an island, which is as low in every layout.
    /// Compact stays saved and comes back once the island is off.
    pub fn player_bar_layout(&self) -> PlayerBarLayout {
        match PlayerBarLayout::from_id(&self.values.player_bar.layout) {
            PlayerBarLayout::Compact if self.player_bar_island() != PlayerBarIsland::Off => {
                PlayerBarLayout::Classic
            }
            layout => layout,
        }
    }

    /// When the player bar floats as an island. Unknown saved ids keep the bar.
    pub fn player_bar_island(&self) -> PlayerBarIsland {
        PlayerBarIsland::from_id(&self.values.player_bar.island)
    }

    /// Whether the island stands in the middle of the page rather than of the window.
    pub fn player_bar_island_page(&self) -> bool {
        self.values.player_bar.island_page
    }

    /// Whether the listener asked for a see-through player bar. What the bar does is
    /// `player_bar_translucent`, which also needs the blur.
    pub fn player_bar_transparent(&self) -> bool {
        self.values.player_bar.transparent
    }

    /// Whether the player bar is drawn see-through with pages scrolling under it. It takes Blur
    /// UI as well, since without the blur the bar's text would sit on the bare page.
    pub fn player_bar_translucent(&self) -> bool {
        self.player_bar_transparent() && self.blur()
    }

    /// Whether the player bar shows the time left in the track where it would show its length.
    pub fn player_bar_time_left(&self) -> bool {
        self.values.player_bar.time_left
    }

    /// How the seek line and the volume slider draw. Unknown saved ids use the default.
    pub fn seek_bar_style(&self) -> SeekBarStyle {
        SeekBarStyle::from_id(&self.values.player_bar.seek_style)
    }

    /// Whether fullscreen paints the ambient background sampled from the cover.
    pub fn ambient(&self) -> bool {
        self.values.appearance.ambient
    }

    /// Whether the ambient background drifts. Off leaves it a still gradient, which is what
    /// the system reduce-motion preference does too.
    pub fn ambient_motion(&self) -> bool {
        self.values.appearance.ambient_motion
    }

    /// Whether the playing cover should colour the theme, given whether fullscreen is up. The
    /// ambient background is painted out of the tint, so fullscreen tints whatever the adaptive
    /// theme setting says.
    pub fn cover_tint(&self, fullscreen: bool) -> bool {
        self.adaptive_theme() || (fullscreen && self.ambient())
    }

    /// The visualizer's style, `None` when it is off. The old `visualizer` switch is still the
    /// off state, so a settings file written before the two were one setting keeps its answer.
    pub fn visualizer_style(&self) -> ui::VisualizerStyle {
        match self.values.visualizer.enabled {
            true => ui::VisualizerStyle::from_id(&self.values.visualizer.style),
            false => ui::VisualizerStyle::None,
        }
    }

    /// Whether the visualizer ignores Sonora's volume and draws the track at its own level.
    pub fn visualizer_absolute(&self) -> bool {
        self.values.visualizer.absolute
    }

    /// The views of the fullscreen player the visualizer is drawn in.
    pub fn visualizer_screens(&self) -> VisualizerScreens {
        self.values.visualizer.screens
    }

    pub fn fullscreen_controls_autohide(&self) -> FullscreenControlsAutohide {
        FullscreenControlsAutohide::from_id(&self.values.appearance.fullscreen_controls_autohide)
    }

    pub fn icons(&self) -> &str {
        &self.values.appearance.icons
    }

    pub fn rounding(&self) -> &str {
        &self.values.appearance.rounding
    }

    /// How tall table rows stand. An unknown saved id reads as standard.
    pub fn row_size(&self) -> RowSize {
        RowSize::from_id(&self.values.appearance.row_size)
    }

    /// What the account button in the title bar shows. Unknown saved ids use the default.
    pub fn account_icon(&self) -> AccountIcon {
        AccountIcon::from_id(&self.values.appearance.account_icon)
    }

    /// How wide pages stretch on a wide window. An unknown saved id reads as centred.
    pub fn page_width(&self) -> PageWidth {
        PageWidth::from_id(&self.values.appearance.page_width)
    }

    /// Whether pages lay a banner, a washed cover or a darkened accent behind the hero.
    pub fn backdrops(&self) -> bool {
        self.values.appearance.backdrops
    }

    /// Whether the app paints its frosted treatments. See `ui::blurring`.
    pub fn blur(&self) -> bool {
        self.values.appearance.blur
    }

    pub fn blur_window(&self) -> bool {
        self.values.window.blur
    }

    /// Whether opening the fullscreen view also puts the window into OS fullscreen.
    pub fn os_fullscreen(&self) -> bool {
        self.values.window.os_fullscreen
    }

    pub fn stillness(&self) -> Stillness {
        Stillness::from_id(&self.values.motion.reduce)
    }

    pub fn pace(&self) -> Pace {
        Pace::from_id(&self.values.motion.pace)
    }

    /// The shortest frame interval of the window while it is behind others. Set only in
    /// settings.toml and read once at start.
    pub fn battery_saver(&self) -> Option<Duration> {
        frame_interval(self.values.motion.battery_saver)
    }

    /// The shortest frame interval the window keeps even while it is in front. Set only in
    /// settings.toml and read once at start.
    pub fn frame_cap(&self) -> Option<Duration> {
        frame_interval(self.values.motion.frame_cap)
    }

    pub fn system_theme(&self) -> ThemeKind {
        ThemeKind::from_id(&self.state.system_theme)
    }

    pub fn look(&self) -> Look {
        Look {
            kind: ThemeKind::from_id(self.theme()),
            rounding: Rounding::from_id(self.rounding()),
            rows: self.row_size(),
            font: self.font_size(),
            transparent: self.transparent(),
            transparency: self.transparency(),
            blur: self.blur(),
            blur_window: self.blur_window(),
            tint: None,
            tint_secondary: None,
            accent: self.system_accent_colour.filter(|_| self.system_accent()),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn server_side_decorations(&self) -> bool {
        self.values.window.server_side_decorations
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn window_decorations(&self) -> WindowDecorations {
        match self.server_side_decorations() {
            true => WindowDecorations::Server,
            false => WindowDecorations::Client,
        }
    }

    #[cfg(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "macos"
    ))]
    pub fn window_rounding(&self) -> Rounding {
        Rounding::from_id(&self.values.window.rounding)
    }

    pub fn window_controls(&self) -> bool {
        self.values.window.controls
    }

    #[cfg(not(target_os = "macos"))]
    pub fn traffic_light_controls(&self) -> bool {
        self.values.window.traffic_lights
    }

    /// Whether the traffic light controls swap minimize and maximize.
    #[cfg(not(target_os = "macos"))]
    pub fn traffic_light_reversed(&self) -> bool {
        self.values.window.traffic_lights_reversed
    }

    pub fn controls_on_left(&self) -> bool {
        self.values.window.controls_on_left
    }

    pub fn font_size(&self) -> f32 {
        self.values
            .appearance
            .font_size
            .clamp(ui::MIN_FONT, ui::MAX_FONT)
    }

    /// How many times larger than the display's own scale the window draws everything.
    pub fn interface_scale(&self) -> f32 {
        self.values
            .appearance
            .interface_scale
            .clamp(ui::MIN_SCALE, ui::MAX_SCALE)
    }

    /// Whether the window's fills are thinned to show what is behind them: the background
    /// image when there is one, the desktop otherwise.
    pub fn transparent(&self) -> bool {
        match self.background_image() {
            Some(_) => self.transparency() > 0.,
            None => self.values.window.transparent,
        }
    }

    /// How see-through the window is over the background image when there is one, and over
    /// the desktop otherwise.
    pub fn transparency(&self) -> f32 {
        let window = &self.values.window;
        match window.background_image {
            Some(_) => window.background_image_transparency,
            None => window.transparency,
        }
        .clamp(0., ui::MAX_TRANSPARENCY)
    }

    /// The image laid behind the whole window, when the listener chose one.
    pub fn background_image(&self) -> Option<&Path> {
        self.values.window.background_image.as_deref()
    }

    /// The colours and sizes the selected theme file sets, none for a built-in theme.
    pub fn theme_overrides(&self) -> ThemeOverrides {
        self.theme_variant()
            .map(|(_, variant)| variant.overrides.clone())
            .unwrap_or_default()
    }

    /// Writes the theme or family a link offered into the themes folder and selects it the way
    /// choosing its card does, turning the adaptive theme off since only the neutral themes wear
    /// it. Returns the family's id.
    pub fn install_theme(&mut self, offer: &ThemeOffer, cx: &mut Context<Self>) -> Result<String> {
        let directory = themes_path(&self.path);
        let id = themes::install(offer, &directory, &self.themes)?;
        let loaded = themes::load(&directory, &self.themes);
        let count = loaded
            .themes
            .iter()
            .filter(|theme| theme.family == id)
            .count();
        anyhow::ensure!(
            count >= offer.family.variants.len(),
            "cannot load the installed theme {id}"
        );
        self.families = themes::catalog(&loaded.themes);
        self.themes = loaded.themes;
        if self.adaptive_theme() {
            self.set_adaptive_theme(false, cx);
        }
        self.set_theme_family(&id, cx);
        cx.notify();
        Ok(id)
    }

    /// Deletes the user's theme family `id` from the themes folder and says whether it worked.
    /// A selected theme in it falls back to Dark. A failure is logged and shown as a toast.
    pub fn delete_theme_family(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(family) = self.families.iter().find(|family| family.id == id).cloned() else {
            return false;
        };
        let directory = themes_path(&self.path);
        if let Err(error) = themes::remove(&family, &directory) {
            log::warn!("settings: cannot delete theme {id}: {error:#}");
            Toasts::about(
                Outcome::Failed,
                "toast-theme-delete-failed",
                family.name,
                cx,
            );
            return false;
        }
        log::info!("settings: deleted theme {id}");
        let loaded = themes::load(&directory, &self.themes);
        self.families = themes::catalog(&loaded.themes);
        self.themes = loaded.themes;
        if family.variant(self.theme()).is_some() {
            self.set_theme(ThemeKind::Dark.id(), cx);
        }
        if self.state.theme_variants.remove(id).is_some() {
            self.schedule_state_save(cx);
        }
        cx.notify();
        true
    }

    /// Creates and returns the folder that holds custom themes.
    pub fn ensure_themes_directory(&self) -> PathBuf {
        let path = themes_path(&self.path);
        if let Err(error) = fs::create_dir_all(&path) {
            log::warn!("settings: cannot create {}: {error}", path.display());
        }
        path
    }

    pub fn set_local_folders(&mut self, folders: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.values.library.folders == folders {
            return;
        }
        self.values.library.folders = folders;
        self.schedule_save(cx);
    }

    /// Persists playback's volume without invalidating views that observe preferences.
    /// Live volume changes are published by `Playback`, not by settings.
    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.state.volume = volume.clamp(0., 1.);
        self.save_state_quietly(cx);
    }

    pub fn set_normalisation(&mut self, normalisation: bool, cx: &mut Context<Self>) {
        self.values.playback.normalisation = normalisation;
        self.schedule_save(cx);
    }

    pub fn set_gapless(&mut self, gapless: bool, cx: &mut Context<Self>) {
        self.values.playback.gapless = gapless;
        self.schedule_save(cx);
    }

    pub fn set_sponsorblock(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.playback.sponsorblock = enabled;
        self.schedule_save(cx);
    }

    pub fn set_skip_ai_music(&mut self, skip: bool, cx: &mut Context<Self>) {
        self.values.playback.skip_ai_music = skip;
        self.schedule_save(cx);
    }

    pub fn set_keep_tracks(&mut self, keep_tracks: bool, cx: &mut Context<Self>) {
        self.values.library.keep_tracks = keep_tracks;
        self.schedule_save(cx);
    }

    pub fn set_offline_mode(&mut self, offline_mode: bool, cx: &mut Context<Self>) {
        self.values.library.offline = offline_mode;
        self.schedule_save(cx);
    }

    pub fn set_cache_gb(&mut self, cache_gb: u32, cx: &mut Context<Self>) {
        self.values.library.cache_gb = cache_gb;
        self.schedule_save(cx);
    }

    pub fn set_spotify_connect(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.spotify.connect = enabled;
        self.schedule_save(cx);
    }

    pub fn set_spotify_connect_name(&mut self, name: ConnectName, cx: &mut Context<Self>) {
        self.values.spotify.connect_name = name;
        self.schedule_save(cx);
    }

    pub fn set_spotify_connect_custom_name(&mut self, name: String, cx: &mut Context<Self>) {
        if self.values.spotify.connect_custom_name == name {
            return;
        }
        self.values.spotify.connect_custom_name = name;
        self.schedule_save(cx);
    }

    pub fn set_panels(&mut self, panels: Panels, cx: &mut Context<Self>) {
        let stored = Some(panels.stored());
        if self.values.panels == stored {
            return;
        }
        self.values.panels = stored;
        self.schedule_save(cx);
    }

    /// Puts the bars back the way a first run has them.
    pub fn reset_panels(&mut self, cx: &mut Context<Self>) {
        self.values.panels = None;
        self.schedule_save(cx);
    }

    pub fn set_sonora_remote(&mut self, on: bool, cx: &mut Context<Self>) {
        self.values.account.remote = on;
        self.schedule_save(cx);
    }

    pub fn set_sessions_official(&mut self, official: bool, cx: &mut Context<Self>) {
        self.values.sessions.official = official;
        self.schedule_save(cx);
    }

    pub fn set_sessions_server(&mut self, server: String, cx: &mut Context<Self>) {
        if self.values.sessions.server == server {
            return;
        }
        self.values.sessions.server = server;
        self.schedule_save(cx);
    }

    pub fn set_discord_presence(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord.presence = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_name(&mut self, name: DiscordName, cx: &mut Context<Self>) {
        self.values.discord.name = name;
        self.schedule_save(cx);
    }

    pub fn set_discord_display(&mut self, display: DiscordDisplay, cx: &mut Context<Self>) {
        self.values.discord.display = display;
        self.schedule_save(cx);
    }

    pub fn set_fullscreen_controls_autohide(
        &mut self,
        fca: FullscreenControlsAutohide,
        cx: &mut Context<Self>,
    ) {
        self.values.appearance.fullscreen_controls_autohide = fca.id().to_owned();
        self.schedule_save(cx);
    }

    pub fn set_discord_show_paused(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord.show_paused = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_badge(&mut self, badge: DiscordBadge, cx: &mut Context<Self>) {
        self.values.discord.badge = badge;
        self.schedule_save(cx);
    }

    pub fn set_discord_hide_on_connect(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord.hide_on_connect = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_without_details(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord.without_details = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_show_album(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord.show_album = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_sonora_button(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord.sonora_button = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_provider_button(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord.provider_button = enabled;
        self.schedule_save(cx);
    }

    pub fn set_artwork_for_local_files(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord.local_artwork = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_upload_covers(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord.upload_covers = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_cover_official(&mut self, official: bool, cx: &mut Context<Self>) {
        self.values.discord.cover_official = official;
        self.schedule_save(cx);
    }

    pub fn set_discord_cover_server(&mut self, server: String, cx: &mut Context<Self>) {
        if self.values.discord.cover_server == server {
            return;
        }
        self.values.discord.cover_server = server;
        self.schedule_save(cx);
    }

    pub fn set_lyrics_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.lyrics.enabled = enabled;
        self.schedule_save(cx);
    }

    pub fn set_lyrics_for_local_files(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.lyrics.local_files = enabled;
        self.schedule_save(cx);
    }

    pub fn set_output_device(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.values.output.device = id;
        self.schedule_save(cx);
    }

    pub fn set_output_rate(&mut self, rate: Option<u32>, cx: &mut Context<Self>) {
        self.values.output.rate = rate;
        self.schedule_save(cx);
    }

    pub fn set_output_buffer(&mut self, frames: Option<u32>, cx: &mut Context<Self>) {
        self.values.output.buffer = frames;
        self.schedule_save(cx);
    }

    pub fn set_output_match_rate(&mut self, on: bool, cx: &mut Context<Self>) {
        self.values.output.match_rate = on;
        self.schedule_save(cx);
    }

    pub fn set_transcode(&mut self, transcode: Transcode, cx: &mut Context<Self>) {
        self.values.subsonic.format = transcode.codec.map(|codec| codec.id().to_owned());
        self.values.subsonic.bitrate = transcode.bitrate;
        self.schedule_save(cx);
    }

    pub fn set_quality(&mut self, quality: Quality, cx: &mut Context<Self>) {
        self.values.playback.stream_quality = quality.id().to_owned();
        self.schedule_save(cx);
    }

    pub fn set_lyrics_provider(&mut self, provider: &str, enabled: bool, cx: &mut Context<Self>) {
        self.values.lyrics.sources.retain(|name| name != provider);
        if enabled {
            self.values.lyrics.sources.push(provider.to_owned());
        }
        self.values.lyrics.sources.sort();
        self.schedule_save(cx);
    }

    pub fn set_lyrics_preference(&mut self, preference: Preference, cx: &mut Context<Self>) {
        self.values.lyrics.prefer_word_synced = preference != Preference::SourceOrder;
        self.values.lyrics.prefer_duets = preference == Preference::Duets;
        self.schedule_save(cx);
    }

    pub fn set_karaoke_lyrics(&mut self, karaoke: bool, cx: &mut Context<Self>) {
        self.values.lyrics.karaoke = karaoke;
        self.schedule_save(cx);
    }

    pub fn set_blur_lyrics(&mut self, blur: bool, cx: &mut Context<Self>) {
        self.values.lyrics.blur = blur;
        self.schedule_save(cx);
    }

    pub fn set_scroll_plain_lyrics(&mut self, scroll: bool, cx: &mut Context<Self>) {
        self.values.lyrics.scroll_plain = scroll;
        self.schedule_save(cx);
    }

    pub fn set_romanized_lyrics(&mut self, romanized: bool, cx: &mut Context<Self>) {
        self.values.lyrics.romanized = romanized;
        self.schedule_save(cx);
    }

    pub fn set_romanized_first(&mut self, first: bool, cx: &mut Context<Self>) {
        self.values.lyrics.romanized_first = first;
        self.schedule_save(cx);
    }

    /// Sets the lyrics in `font`, or in the interface's when it is [`SYSTEM_FONT`].
    pub fn set_lyrics_font(&mut self, font: impl Into<String>, cx: &mut Context<Self>) {
        let font = font.into();
        if self.values.lyrics.font == font {
            return;
        }
        self.values.lyrics.font = font;
        cx.refresh_windows();
        self.schedule_save(cx);
    }

    pub fn set_panel_lyrics_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        self.values.lyrics.panel_scale = scale.clamp(ui::MIN_LYRICS_SCALE, ui::MAX_LYRICS_SCALE);
        self.schedule_save(cx);
    }

    pub fn set_fullscreen_lyrics_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        self.values.lyrics.fullscreen_scale =
            scale.clamp(ui::MIN_LYRICS_SCALE, ui::MAX_LYRICS_SCALE);
        self.schedule_save(cx);
    }

    pub fn set_romanization_script(
        &mut self,
        writing_system: WritingSystem,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.values.lyrics.romanization.set(writing_system, enabled);
        self.schedule_save(cx);
    }

    pub fn set_lyrics_translation_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.lyrics.translation_enabled = enabled;
        self.schedule_save(cx);
    }

    pub fn set_translation_provider(&mut self, provider: Provider, cx: &mut Context<Self>) {
        self.values.lyrics.translation_provider = provider;
        self.schedule_save(cx);
    }

    pub fn set_translation_base_url(&mut self, base_url: &str, cx: &mut Context<Self>) {
        self.values.lyrics.translation_base_url = base_url.to_owned();
        self.schedule_save(cx);
    }

    pub fn set_translation_model(&mut self, model: &str, cx: &mut Context<Self>) {
        self.values.lyrics.translation_model = model.to_owned();
        self.schedule_save(cx);
    }

    pub fn set_translation_language(&mut self, language: &str, cx: &mut Context<Self>) {
        self.values.lyrics.translation_language = language.to_owned();
        self.schedule_save(cx);
    }

    /// Saves `key` for the translation provider in the OS keychain. Google needs
    /// no key, and an empty key saves nothing, so a first press cannot silently
    /// keep nothing. The key itself is never logged, and a keychain failure is
    /// toasted about without naming the platform error.
    pub fn save_translation_key(
        &mut self,
        provider: Provider,
        key: String,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let Some(url) = provider.keychain_url() else {
            return Task::ready(false);
        };
        let key = key.trim().to_owned();
        if key.is_empty() {
            return Task::ready(false);
        }
        // Detached from the shared slot: storing it there would cancel the
        // startup keychain read or an earlier save still writing. The lock
        // still orders it after both.
        let lock = self.translation_key_lock.clone();
        cx.spawn(async move |this, cx| {
            let _guard = lock.lock().await;
            let written = cx
                .update(|cx| cx.write_credentials(url, provider.name(), key.as_bytes()))
                .await;
            let saved = written.is_ok();
            this.update(cx, |this, cx| match written {
                Ok(()) => {
                    log::info!("translation: saved a {provider:?} key in the keychain");
                    this.set_translation_key_saved(provider, TranslationKeyState::Saved);
                    this.translation_key_revision = this.translation_key_revision.wrapping_add(1);
                    remove_legacy_translation_key(provider);
                    cx.notify();
                }
                Err(_) => {
                    log::warn!("translation: the keychain would not store a {provider:?} key");
                    Toasts::show(Outcome::Failed, "toast-translation-key-save-failed", cx);
                }
            })
            .ok();
            saved
        })
    }

    /// Removes the saved key for the translation provider from the OS
    /// keychain, and any plaintext copy in the old keys file.
    pub fn delete_translation_key(&mut self, provider: Provider, cx: &mut Context<Self>) {
        let Some(url) = provider.keychain_url() else {
            return;
        };
        let lock = self.translation_key_lock.clone();
        cx.spawn(async move |this, cx| {
            let _guard = lock.lock().await;
            let deleted = cx.update(|cx| cx.delete_credentials(url)).await;
            this.update(cx, |this, cx| match deleted {
                Ok(()) => {
                    this.set_translation_key_saved(provider, TranslationKeyState::Missing);
                    this.translation_key_revision = this.translation_key_revision.wrapping_add(1);
                    remove_legacy_translation_key(provider);
                    cx.notify();
                }
                Err(_) => {
                    // The key may still be there; say so instead of hiding
                    // the delete button behind a guessed "no key".
                    this.set_translation_key_saved(provider, TranslationKeyState::Unknown);
                    log::warn!("translation: the keychain would not delete a {provider:?} key");
                    Toasts::show(Outcome::Failed, "toast-translation-key-save-failed", cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn set_adaptive_menu(&mut self, adaptive_menu: bool, cx: &mut Context<Self>) {
        self.values.general.adaptive_menu = adaptive_menu;
        self.schedule_save(cx);
    }

    /// The keys the user chose for shortcuts, by shortcut id.
    pub fn keybinds(&self) -> &BTreeMap<String, Vec<String>> {
        &self.values.keybinds
    }

    /// Replaces the keys the user chose for shortcuts. The app binds them once observers hear
    /// of the change.
    pub fn set_keybinds(
        &mut self,
        keybinds: BTreeMap<String, Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        self.values.keybinds = keybinds;
        self.schedule_save(cx);
    }

    pub fn set_update_channel(&mut self, channel: Channel, cx: &mut Context<Self>) {
        self.values.updates.channel = channel.id().to_owned();
        self.schedule_save(cx);
    }

    pub fn set_check_updates(&mut self, check_updates: bool, cx: &mut Context<Self>) {
        self.values.updates.check = check_updates;
        self.schedule_save(cx);
    }

    pub fn set_auto_update(&mut self, auto_update: bool, cx: &mut Context<Self>) {
        self.values.updates.install = auto_update;
        self.schedule_save(cx);
    }

    pub fn set_close_to_tray(&mut self, close_to_tray: bool, cx: &mut Context<Self>) {
        self.values.general.close_to_tray = close_to_tray;
        self.schedule_save(cx);
    }

    pub fn set_tray_icon(&mut self, tray_icon: bool, cx: &mut Context<Self>) {
        self.values.general.tray_icon = tray_icon;
        self.schedule_save(cx);
    }

    pub fn set_launch_at_login(&mut self, launch_at_login: bool, cx: &mut Context<Self>) {
        self.values.general.launch_at_login = launch_at_login;
        self.schedule_save(cx);
    }

    pub fn set_stay_awake(&mut self, stay_awake: bool, cx: &mut Context<Self>) {
        self.values.general.stay_awake = stay_awake;
        self.schedule_save(cx);
    }

    pub fn set_now_playing_on_file_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.values.general.now_playing_on_file_open = open;
        self.schedule_save(cx);
    }

    pub fn set_taskbar_progress(&mut self, taskbar_progress: bool, cx: &mut Context<Self>) {
        self.values.general.taskbar_progress = taskbar_progress;
        self.schedule_save(cx);
    }

    pub fn set_scrobbles(&mut self, provider: &str, enabled: bool, cx: &mut Context<Self>) {
        match enabled {
            true => self.values.scrobbling.skip_providers.remove(provider),
            false => self
                .values
                .scrobbling
                .skip_providers
                .insert(provider.to_owned()),
        };
        self.schedule_save(cx);
    }

    /// Turns submissions to one scrobbling service on or off, leaving its link alone.
    pub fn set_scrobbling(&mut self, service: &str, enabled: bool, cx: &mut Context<Self>) {
        let changed = match enabled {
            true => self.values.scrobbling.off.remove(service),
            false => self.values.scrobbling.off.insert(service.to_owned()),
        };
        if changed {
            self.schedule_save(cx);
        }
    }

    /// Turns sharing favorite changes with one scrobbling service on or off.
    pub fn set_forwards_favorites(&mut self, service: &str, on: bool, cx: &mut Context<Self>) {
        let services = &mut self.values.scrobbling.forward_favorites;
        let changed = match on {
            true => services.insert(service.to_owned()),
            false => services.remove(service),
        };
        if changed {
            self.schedule_save(cx);
        }
    }

    pub fn table(&self, table: &str) -> Layout {
        self.state.tables.get(table).cloned().unwrap_or_default()
    }

    /// Saves quietly: a column drag calls this on every move, and the table already shows the
    /// layout it hands in, while waking every settings observer would rebuild far more.
    pub fn set_table(&mut self, table: &str, layout: Layout, cx: &mut Context<Self>) {
        if self.state.tables.get(table) == Some(&layout) {
            return;
        }
        self.state.tables.insert(table.to_owned(), layout);
        self.save_state_quietly(cx);
    }

    pub fn view_or(&self, table: &str, fallback: Mode) -> Mode {
        self.state.views.get(table).copied().unwrap_or(fallback)
    }

    pub fn set_view(&mut self, table: &str, mode: Mode, cx: &mut Context<Self>) {
        if self.state.views.get(table) == Some(&mode) {
            return;
        }
        self.state.views.insert(table.to_owned(), mode);
        self.schedule_state_save(cx);
    }

    pub fn sorting(&self, table: &str) -> Option<Option<Sorting>> {
        self.state.sorting.get(table).cloned()
    }

    pub fn set_sorting(&mut self, table: &str, sorting: Option<Sorting>, cx: &mut Context<Self>) {
        if self.state.sorting.get(table) == Some(&sorting) {
            return;
        }
        self.state.sorting.insert(table.to_owned(), sorting);
        self.schedule_state_save(cx);
    }

    /// The narrowed filter axes stored under a table key, if any.
    pub fn filters(&self, table: &str) -> Option<HashMap<String, FilterValue>> {
        self.state.filters.get(table).cloned()
    }

    /// Stores the narrowed filter axes of a table. An empty map drops the entry, so resetting
    /// a table clears its stored filters on the next store.
    pub fn set_filters(
        &mut self,
        table: &str,
        filters: HashMap<String, FilterValue>,
        cx: &mut Context<Self>,
    ) {
        if filters.is_empty() {
            if self.state.filters.remove(table).is_none() {
                return;
            }
        } else {
            if self.state.filters.get(table) == Some(&filters) {
                return;
            }
            self.state.filters.insert(table.to_owned(), filters);
        }
        self.schedule_state_save(cx);
    }

    pub fn pinned(&self, slugs: &[&str]) -> Vec<Pin> {
        gather(&self.state.pinned, slugs)
    }

    /// The queue saved for `owner`, whether it is the live one or parked.
    pub(crate) fn queue_of(&self, owner: &Owner) -> Option<&Resume> {
        self.state.queues.of(owner)
    }

    /// Whether the live queue can be that of `owner`.
    pub(crate) fn live_queue_fits(&self, owner: &Owner) -> bool {
        self.state.queues.live_fits(owner)
    }

    /// How far into its current song the live queue stopped, in seconds.
    pub(crate) fn resume_position(&self) -> f32 {
        self.state.queues.position().unwrap_or_default()
    }

    /// Records the queue `owner` comes back to, at the position already saved for the same song.
    /// Saves quietly, since only a switch or a launch reads it and every queue edit and track
    /// change calls this.
    pub(crate) fn set_resume(
        &mut self,
        owner: Owner,
        resume: Option<Resume>,
        cx: &mut Context<Self>,
    ) {
        if self.state.queues.record(owner, resume) {
            self.save_state_quietly(cx);
        }
    }

    /// Sets the live queue aside for its owner to come back to.
    pub(crate) fn park_queue(&mut self, cx: &mut Context<Self>) {
        self.state.queues.park();
        self.save_state_quietly(cx);
    }

    /// Makes the queue saved for `owner` the live one, parking the one of anybody else.
    pub(crate) fn take_queue(&mut self, owner: &Owner, cx: &mut Context<Self>) {
        self.state.queues.take(owner);
        self.save_state_quietly(cx);
    }

    /// Drops every queue saved for the account slot `slug`.
    pub(crate) fn forget_queues(&mut self, slug: &str, cx: &mut Context<Self>) {
        self.state.queues.forget(slug);
        self.save_state_quietly(cx);
    }

    /// Saves quietly, since playback calls this every few seconds while it plays. Only the
    /// position is written, not the whole state with the queue it carries.
    pub fn set_resume_position(&mut self, position: f32, cx: &mut Context<Self>) {
        if !self.state.queues.set_position(position) {
            return;
        }
        // a whole save on its way carries the position with the rest
        if self.state_changed {
            return;
        }
        self.store.stage_position(position);
        self.save_position = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let Ok(store) = this.update(cx, |this, _| this.store.clone()) else {
                return;
            };
            let written = cx
                .background_executor()
                .spawn(async move { store.write_staged() })
                .await;
            if let Err(error) = written {
                log::error!("settings: cannot save the resume position: {error:#}");
            }
        }));
    }

    /// Pins at `gap`, a slot counted among the pins of the providers in `slugs`. An existing pin
    /// moves instead of duplicating, and nothing is saved when it already sits there.
    pub fn pin(
        &mut self,
        slug: &str,
        pin: Pin,
        gap: Option<usize>,
        slugs: &[&str],
        cx: &mut Context<Self>,
    ) {
        if !place(&mut self.state.pinned, slug, pin, gap, slugs) {
            return;
        }
        self.schedule_state_save(cx);
    }

    pub fn unpin(&mut self, slug: &str, pin: &Pin, cx: &mut Context<Self>) {
        if !take(&mut self.state.pinned, slug, pin) {
            return;
        }
        self.schedule_state_save(cx);
    }

    /// Saves quietly: a drag of the edge calls this on every move, and the sidebar holds its
    /// own width and fold while it runs, reading these only when it is built.
    pub fn set_sidebar(&mut self, width: f32, open: bool, rail: bool, cx: &mut Context<Self>) {
        if self.state.sidebar_width == width
            && self.state.sidebar_open == open
            && self.state.sidebar_rail == rail
        {
            return;
        }
        self.state.sidebar_width = width;
        self.state.sidebar_open = open;
        self.state.sidebar_rail = rail;
        self.save_state_quietly(cx);
    }

    /// Saves quietly, for the same reason as `set_sidebar`.
    pub fn set_sidebar_right_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.state.sidebar_right_width == width {
            return;
        }
        self.state.sidebar_right_width = width;
        self.save_state_quietly(cx);
    }

    pub fn set_sidebar_right_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.state.sidebar_right_open = open;
        self.schedule_state_save(cx);
    }

    pub fn set_sidebar_right_tab(&mut self, tab: SideTab, cx: &mut Context<Self>) {
        if self.state.sidebar_right_tab == tab {
            return;
        }
        self.state.sidebar_right_tab = tab;
        self.schedule_state_save(cx);
    }

    pub fn set_fullscreen_tab(&mut self, tab: Option<SideTab>, cx: &mut Context<Self>) {
        if self.state.fullscreen_tab == tab {
            return;
        }
        self.state.fullscreen_tab = tab;
        self.schedule_state_save(cx);
    }

    pub fn set_shuffle(&mut self, shuffle: Shuffle, cx: &mut Context<Self>) {
        self.state.shuffle = shuffle.shuffles();
        self.state.smart_shuffle = shuffle == Shuffle::Smart;
        self.schedule_state_save(cx);
    }

    pub fn set_repeat(&mut self, repeat: Repeat, cx: &mut Context<Self>) {
        self.state.repeat = repeat;
        self.schedule_state_save(cx);
    }

    pub fn set_radio(&mut self, radio: bool, cx: &mut Context<Self>) {
        self.state.radio = radio;
        self.schedule_state_save(cx);
    }

    pub fn set_language(&mut self, language: impl Into<String>, cx: &mut Context<Self>) {
        self.values.general.language = language.into();
        i18n::set(i18n::resolve(&self.values.general.language));
        cx.refresh_windows();
        self.schedule_save(cx);
    }

    pub fn set_font(&mut self, font: impl Into<String>, cx: &mut Context<Self>) {
        let font = font.into();
        if self.values.general.font == font {
            return;
        }
        self.values.general.font = font;
        cx.refresh_windows();
        self.schedule_save(cx);
    }

    /// Whether the sidebar's pinned section is expanded. Collapsed on a first run.
    pub fn sidebar_pinned_open(&self) -> bool {
        self.state.sidebar_pinned_open
    }

    pub fn set_sidebar_pinned_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.state.sidebar_pinned_open = open;
        self.schedule_state_save(cx);
    }

    /// Whether the songs the friends played lately are expanded in the Friends panel.
    pub fn friends_feed_open(&self) -> bool {
        self.state.friends_feed_open
    }

    pub fn set_friends_feed_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.state.friends_feed_open = open;
        self.schedule_state_save(cx);
    }

    /// Whether the sidebar lists the rest of the library under the pins.
    pub fn sidebar_full_library(&self) -> bool {
        self.state.sidebar_full_library
    }

    pub fn set_sidebar_full_library(&mut self, full: bool, cx: &mut Context<Self>) {
        self.state.sidebar_full_library = full;
        self.schedule_state_save(cx);
    }

    pub fn sidebar_pin_sort(&self) -> Option<PinSort> {
        PinSort::from_id(&self.state.sidebar_pin_sort)
    }

    pub fn sidebar_pin_reversed(&self) -> bool {
        self.state.sidebar_pin_reversed
    }

    pub fn set_sidebar_pin_sort(
        &mut self,
        sort: Option<PinSort>,
        reversed: bool,
        cx: &mut Context<Self>,
    ) {
        self.state.sidebar_pin_sort = sort.map(PinSort::id).unwrap_or_default().to_owned();
        self.state.sidebar_pin_reversed = reversed;
        self.schedule_state_save(cx);
    }

    /// The search results chosen on the providers in `slugs`, newest first.
    pub fn picks(&self, slugs: &[&str]) -> Vec<Hit> {
        self.state
            .picks
            .iter()
            .filter(|picked| slugs.contains(&picked.slug.as_str()))
            .map(|picked| picked.hit.clone())
            .collect()
    }

    /// Puts `hit` at the top of the search history, dropping an earlier copy and the oldest
    /// entry past the cap. The save skips settings observers, so the caller repaints what shows
    /// the history.
    pub fn remember_pick(&mut self, slug: &str, hit: Hit, cx: &mut Context<Self>) {
        let key = hit.key();
        let picks = &mut self.state.picks;
        picks.retain(|picked| picked.hit.key() != key);
        picks.insert(
            0,
            Picked {
                slug: slug.to_owned(),
                hit,
            },
        );
        picks.truncate(PICKS);
        self.save_state_quietly(cx);
    }

    /// Drops the hit with `key` from the search history. Like `remember_pick`, it wakes no
    /// observers.
    pub fn forget_pick(&mut self, key: &str, cx: &mut Context<Self>) {
        let kept = self.state.picks.len();
        self.state.picks.retain(|picked| picked.hit.key() != key);
        if self.state.picks.len() != kept {
            self.save_state_quietly(cx);
        }
    }

    /// Rewrites the pins of `slugs` into `order`, leaving another provider's pins in their slots.
    /// Nothing happens unless `order` holds exactly the pins already there.
    pub fn rearrange(&mut self, order: &[Pin], slugs: &[&str], cx: &mut Context<Self>) {
        let slots: Vec<usize> = shown(&self.state.pinned, slugs)
            .map(|(index, _)| index)
            .collect();
        let moved: Vec<Held> = order
            .iter()
            .filter_map(|pin| {
                self.state
                    .pinned
                    .iter()
                    .find(|held| held.pin.same(pin))
                    .cloned()
            })
            .collect();
        if moved.len() != slots.len() {
            return;
        }
        for (slot, held) in slots.into_iter().zip(moved) {
            self.state.pinned[slot] = held;
        }
        self.schedule_state_save(cx);
    }

    pub fn requirement_silenced(&self, slug: &str) -> bool {
        self.state
            .silenced_requirements
            .iter()
            .any(|silenced| silenced == slug)
    }

    pub fn silence_requirement(&mut self, slug: &str, cx: &mut Context<Self>) {
        if self.requirement_silenced(slug) {
            return;
        }
        self.state.silenced_requirements.push(slug.to_owned());
        self.schedule_state_save(cx);
    }

    /// Whether the listener went through the setup, or signed in before there was one.
    pub fn onboarded(&self) -> bool {
        self.state.onboarded || !self.state.accounts.is_empty()
    }

    /// Remembers that the listener went through the setup. Saying it again saves nothing.
    pub fn set_onboarded(&mut self, cx: &mut Context<Self>) {
        if !self.state.onboarded {
            self.state.onboarded = true;
            self.schedule_state_save(cx);
        }
    }

    /// Whether a tag edit leaves the modification time of the files it rewrites as it was.
    pub fn keep_tag_dates(&self) -> bool {
        self.state.keep_tag_dates
    }

    pub fn set_keep_tag_dates(&mut self, keep: bool, cx: &mut Context<Self>) {
        self.state.keep_tag_dates = keep;
        self.schedule_state_save(cx);
    }

    pub fn set_startup(&mut self, screen: impl Into<String>, cx: &mut Context<Self>) {
        let screen = screen.into();
        if self.values.general.startup == screen {
            return;
        }
        self.values.general.startup = screen;
        self.schedule_save(cx);
    }

    /// Remembers the provider a session signed in to, or forgets it with `None` once nothing is
    /// left to open.
    pub fn set_provider(&mut self, provider: Option<&str>, cx: &mut Context<Self>) {
        let provider = provider.map(str::to_owned);
        if self.state.provider == provider {
            return;
        }
        self.state.provider = provider;
        self.schedule_state_save(cx);
    }

    /// The account the slot `slug` was signed in to last.
    pub(crate) fn account_of(&self, slug: &str) -> Option<&str> {
        self.state.accounts.get(slug).map(String::as_str)
    }

    /// Notes which account the slot `slug` is signed in to, or that it is signed in to none.
    pub(crate) fn set_account(
        &mut self,
        slug: &str,
        account: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self.account_of(slug) == account {
            return;
        }
        match account {
            Some(account) => self
                .state
                .accounts
                .insert(slug.to_owned(), account.to_owned()),
            None => self.state.accounts.remove(slug),
        };
        self.save_state_quietly(cx);
    }

    /// Selects a provider for startup, or clears the preference to restore the last-used provider.
    pub fn set_startup_provider(&mut self, provider: Option<&str>, cx: &mut Context<Self>) {
        let provider = provider.map(str::to_owned);
        if self.values.general.provider == provider {
            return;
        }
        self.values.general.provider = provider;
        self.schedule_save(cx);
    }

    /// Selects a built-in theme by its `ThemeKind` id or a theme file by its variant id, and
    /// remembers a variant as the one its family opens on next time.
    pub fn set_theme(&mut self, theme: impl Into<String>, cx: &mut Context<Self>) {
        self.values.appearance.theme = theme.into();
        if let Some(family) = self.theme_variant().map(|(family, _)| family.id.clone())
            && self.state.theme_variants.get(&family) != Some(&self.values.appearance.theme)
        {
            let variant = self.values.appearance.theme.clone();
            self.state.theme_variants.insert(family, variant);
            self.schedule_state_save(cx);
        }
        self.schedule_save(cx);
    }

    /// Selects the variant `family_variant` picks for `family`. Returns false and changes
    /// nothing when there is no such family.
    pub fn set_theme_family(&mut self, family: &str, cx: &mut Context<Self>) -> bool {
        let Some(variant) = self
            .family_variant(family, cx)
            .map(|variant| variant.id.clone())
        else {
            return false;
        };
        self.set_theme(variant, cx);
        true
    }

    pub fn set_adaptive_theme(&mut self, adaptive: bool, cx: &mut Context<Self>) {
        self.values.appearance.adaptive_theme = adaptive;
        self.schedule_save(cx);
    }

    pub fn set_system_accent(&mut self, follow: bool, cx: &mut Context<Self>) {
        self.values.appearance.system_accent = follow;
        self.schedule_save(cx);
    }

    /// Keeps the accent colour the system reports, which nothing saves.
    pub(crate) fn report_accent(&mut self, accent: Option<Hsla>, cx: &mut Context<Self>) {
        if self.system_accent_colour != accent {
            self.system_accent_colour = accent;
            cx.notify();
        }
    }

    pub fn set_ambient(&mut self, ambient: bool, cx: &mut Context<Self>) {
        self.values.appearance.ambient = ambient;
        self.schedule_save(cx);
    }

    /// Applies a player bar layout immediately and saves it in the appearance preferences.
    pub fn set_player_bar_layout(&mut self, layout: PlayerBarLayout, cx: &mut Context<Self>) {
        self.values.player_bar.layout = layout.id().to_owned();
        self.schedule_save(cx);
    }

    /// Applies when the player bar floats as an island and saves it.
    pub fn set_player_bar_island(&mut self, island: PlayerBarIsland, cx: &mut Context<Self>) {
        self.values.player_bar.island = island.id().to_owned();
        self.schedule_save(cx);
    }

    pub fn set_player_bar_island_page(&mut self, page: bool, cx: &mut Context<Self>) {
        self.values.player_bar.island_page = page;
        self.schedule_save(cx);
    }

    /// Lets the page scroll under the player bar, or restores the solid bar below the page.
    pub fn set_player_bar_transparent(&mut self, transparent: bool, cx: &mut Context<Self>) {
        self.values.player_bar.transparent = transparent;
        self.schedule_save(cx);
    }

    pub fn set_player_bar_time_left(&mut self, time_left: bool, cx: &mut Context<Self>) {
        self.values.player_bar.time_left = time_left;
        self.schedule_save(cx);
    }

    pub fn set_seek_bar_style(&mut self, style: SeekBarStyle, cx: &mut Context<Self>) {
        self.values.player_bar.seek_style = style.id().to_owned();
        self.schedule_save(cx);
    }

    pub fn set_ambient_motion(&mut self, motion: bool, cx: &mut Context<Self>) {
        self.values.appearance.ambient_motion = motion;
        self.schedule_save(cx);
    }

    /// Picking a style turns the visualizer on; picking `None` turns it off and leaves the style
    /// behind it alone, so the old choice comes back with it.
    pub fn set_visualizer_style(&mut self, style: ui::VisualizerStyle, cx: &mut Context<Self>) {
        self.values.visualizer.enabled = style.shown();
        if style.shown() {
            self.values.visualizer.style = style.id().to_owned();
        }
        self.schedule_save(cx);
    }

    pub fn set_visualizer_absolute(&mut self, absolute: bool, cx: &mut Context<Self>) {
        self.values.visualizer.absolute = absolute;
        self.schedule_save(cx);
    }

    /// Draws the visualizer, or stops drawing it, while the fullscreen player shows `panel`,
    /// which is the cover alone when there is none.
    pub fn set_visualizer_screen(
        &mut self,
        panel: Option<SideTab>,
        shown: bool,
        cx: &mut Context<Self>,
    ) {
        self.values.visualizer.screens.set(panel, shown);
        self.schedule_save(cx);
    }

    pub fn set_icons(&mut self, pack: impl Into<String>, cx: &mut Context<Self>) {
        let pack = pack.into();
        if self.values.appearance.icons == pack {
            return;
        }
        icons::set(&pack);
        self.values.appearance.icons = pack;
        cx.refresh_windows();
        self.schedule_save(cx);
    }

    pub fn set_rounding(&mut self, rounding: impl Into<String>, cx: &mut Context<Self>) {
        self.values.appearance.rounding = rounding.into();
        self.schedule_save(cx);
    }

    pub fn set_row_size(&mut self, rows: RowSize, cx: &mut Context<Self>) {
        self.values.appearance.row_size = rows.id().to_owned();
        self.schedule_save(cx);
    }

    pub fn set_account_icon(&mut self, icon: AccountIcon, cx: &mut Context<Self>) {
        self.values.appearance.account_icon = icon.id().to_owned();
        self.schedule_save(cx);
    }

    /// Saves the page width and redraws every window, since each page reads it while rendering.
    pub fn set_page_width(&mut self, width: PageWidth, cx: &mut Context<Self>) {
        if self.page_width() == width {
            return;
        }
        self.values.appearance.page_width = width.id().to_owned();
        cx.refresh_windows();
        self.schedule_save(cx);
    }

    pub fn set_blur(&mut self, blur: bool, cx: &mut Context<Self>) {
        self.values.appearance.blur = blur;
        self.schedule_save(cx);
    }

    pub fn set_blur_window(&mut self, blur: bool, cx: &mut Context<Self>) {
        self.values.window.blur = blur;
        self.schedule_save(cx);
    }

    pub fn set_os_fullscreen(&mut self, value: bool, cx: &mut Context<Self>) {
        self.values.window.os_fullscreen = value;
        self.schedule_save(cx);
    }

    pub fn set_stillness(&mut self, stillness: Stillness, cx: &mut Context<Self>) {
        if self.stillness() == stillness {
            return;
        }
        self.values.motion.reduce = stillness.id().to_owned();
        ui::motion::apply(stillness, self.pace(), cx);
        self.schedule_save(cx);
    }

    pub fn set_pace(&mut self, pace: Pace, cx: &mut Context<Self>) {
        if self.pace() == pace {
            return;
        }
        self.values.motion.pace = pace.id().to_owned();
        ui::motion::apply(self.stillness(), pace, cx);
        self.schedule_save(cx);
    }

    pub fn set_system_theme(&mut self, kind: ThemeKind, cx: &mut Context<Self>) {
        if self.system_theme() == kind {
            return;
        }
        self.state.system_theme = kind.id().to_owned();
        self.schedule_state_save(cx);
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn set_server_side_decorations(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.values.window.server_side_decorations = shown;
        self.schedule_save(cx);
    }

    #[cfg(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "macos"
    ))]
    pub fn set_window_rounding(&mut self, rounding: Rounding, cx: &mut Context<Self>) {
        self.values.window.rounding = rounding.id().to_owned();
        self.schedule_save(cx);
    }

    pub fn set_window_controls(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.values.window.controls = shown;
        self.schedule_save(cx);
    }

    pub fn set_controls_on_left(&mut self, left: bool, cx: &mut Context<Self>) {
        self.values.window.controls_on_left = left;
        self.schedule_save(cx);
    }

    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.values.appearance.font_size = size.clamp(ui::MIN_FONT, ui::MAX_FONT);
        self.schedule_save(cx);
    }

    pub fn reset_font_size(&mut self, cx: &mut Context<Self>) {
        self.set_font_size(DEFAULT_FONT_SIZE, cx);
    }

    /// Keeps `scale` to two decimals, so the file holds `1.1` rather than a float's tail.
    pub fn set_interface_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        let scale = (scale.clamp(ui::MIN_SCALE, ui::MAX_SCALE) * 100.).round() / 100.;
        self.values.appearance.interface_scale = scale;
        self.schedule_save(cx);
    }

    /// Makes the window see-through to the desktop or opaque. A window with a background
    /// image shows that instead, at its own transparency, so this waits until the image goes.
    pub fn set_transparent(&mut self, transparent: bool, cx: &mut Context<Self>) {
        if self.background_image().is_none() {
            self.values.window.transparent = transparent;
        }
        self.schedule_save(cx);
    }

    /// Sets how see-through the window is over what `transparency` reads: the background
    /// image when there is one, the desktop otherwise.
    pub fn set_transparency(&mut self, transparency: f32, cx: &mut Context<Self>) {
        let transparency = transparency.clamp(0., ui::MAX_TRANSPARENCY);
        let window = &mut self.values.window;
        match window.background_image {
            Some(_) => window.background_image_transparency = transparency,
            None => window.transparency = transparency,
        }
        self.schedule_save(cx);
    }

    /// Lays `image` behind the whole window, or takes the image away with none. A window that
    /// had no image starts at `ui::WALLPAPER_TRANSPARENCY`, wherever the slider was left the last
    /// time one was shown. Swapping one image for another keeps the slider where it is.
    pub fn set_background_image(&mut self, image: Option<PathBuf>, cx: &mut Context<Self>) {
        let window = &mut self.values.window;
        if image.is_some() && window.background_image.is_none() {
            window.background_image_transparency = ui::WALLPAPER_TRANSPARENCY;
        }
        window.background_image = image;
        self.schedule_save(cx);
    }

    /// Saves the window frame now and on every move or resize.
    pub fn watch_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_frame(window, cx);
        self.watch = Some(cx.observe_window_bounds(window, |this, window, cx| {
            this.keep_frame(window, cx);
        }));
    }

    fn keep_frame(&mut self, window: &Window, cx: &mut Context<Self>) {
        let frame = Frame::of(window);
        if !frame.sane() || self.state.window == Some(frame) {
            return;
        }
        self.state.window = Some(frame);
        // Nothing draws the stored frame, so a move or resize wakes no observer.
        self.save_state_quietly(cx);
    }

    /// Saves the mini player's frame separately from the main window.
    pub fn watch_mini_player(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_mini_frame(window, cx);
        self.mini_watch = Some(cx.observe_window_bounds(window, |this, window, cx| {
            this.keep_mini_frame(window, cx);
        }));
    }

    fn keep_mini_frame(&mut self, window: &Window, cx: &mut Context<Self>) {
        let frame = Frame::of(window);
        if !frame.sane() || self.state.mini_player == Some(frame) {
            return;
        }
        self.state.mini_player = Some(frame);
        self.schedule_state_save(cx);
    }

    /// Wakes observers and debounces a `settings.toml` write.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.save_quietly(cx);
    }

    /// Debounces a `settings.toml` write. Replacing the task restarts the delay.
    fn save_quietly(&mut self, cx: &mut Context<Self>) {
        self.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            for attempt in 0..=SAVE_RETRIES {
                let Ok(result) = this.update(cx, |this, cx| this.save_now(cx)) else {
                    break;
                };
                let SettingsSave::Retry(error) = result else {
                    break;
                };
                if attempt == SAVE_RETRIES {
                    this.update(cx, |this, cx| this.give_up(error, cx)).ok();
                    break;
                }
                cx.background_executor().timer(SAVE_RETRY_DELAY).await;
            }
        }));
    }

    /// Wakes observers and debounces a `state.sqlite` write.
    fn schedule_state_save(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.save_state_quietly(cx);
    }

    /// Debounces a `state.sqlite` write without waking settings observers. The state is encoded
    /// on the UI thread and written on a background one.
    fn save_state_quietly(&mut self, cx: &mut Context<Self>) {
        self.state_changed = true;
        self.save_state = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let Ok(store) = this.update(cx, |this, _| this.stage_state()) else {
                return;
            };
            // Should a newer save drop this task before the write runs, the value stays staged
            // and that save writes it.
            let written = cx
                .background_executor()
                .spawn(async move { store.write_staged() })
                .await;
            if let Err(error) = written {
                log::error!("settings: cannot save app state: {error:#}");
            }
        }));
    }

    /// Stages the current runtime state for the next write and hands back the store to write it.
    fn stage_state(&mut self) -> Arc<StateStore> {
        self.state_changed = false;
        if let Err(error) = self.store.stage(&mut self.state) {
            log::error!("settings: cannot save app state: {error:#}");
        }
        self.store.clone()
    }

    /// Writes any runtime state not yet on disk before the app exits, waiting for a write
    /// already under way.
    pub fn save_state_on_quit(&mut self, cx: &mut Context<Self>) {
        cx.on_app_quit(|this, _| {
            this.save_state = None;
            this.save_position = None;
            if this.state_changed {
                this.stage_state();
            }
            if let Err(error) = this.store.write_staged() {
                log::error!("settings: cannot save app state on quit: {error:#}");
            }
            std::future::ready(())
        })
        .detach();
    }

    /// Tells the user that `settings.toml` could not be written, once per run of failed saves.
    fn give_up(&mut self, error: String, cx: &mut App) {
        if std::mem::replace(&mut self.failing, true) {
            return;
        }
        Toasts::with_detail(
            Outcome::Failed,
            "toast-settings-save-failed",
            None,
            error,
            cx,
        );
    }

    /// Writes `settings.toml` now, or logs why it cannot. A save skipped because another
    /// program changed the file warns the user when the reload that follows drops their change.
    fn save_now(&mut self, cx: &mut App) -> SettingsSave {
        if !self.writable {
            return SettingsSave::Complete;
        }
        let Some(parent) = self.path.parent() else {
            return SettingsSave::Complete;
        };
        if let Err(error) = fs::create_dir_all(parent) {
            log::error!("settings: cannot create {}: {error}", parent.display());
            return SettingsSave::Retry(error.to_string());
        }

        let previous = self.disk.as_deref().map(String::from_utf8_lossy);
        let bytes = match file::write(&self.values, previous.as_deref().unwrap_or("")) {
            Ok(text) => text.into_bytes(),
            Err(error) => {
                log::error!("settings: cannot serialize values: {error}");
                return SettingsSave::Complete;
            }
        };
        let current = match fs::read(&self.path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                log::warn!("settings: cannot read {}: {error}", self.path.display());
                return SettingsSave::Retry(error.to_string());
            }
        };
        if current != self.disk {
            log::warn!(
                "settings: not saving {}, file changed on disk",
                self.path.display()
            );
            if current
                .as_deref()
                .is_some_and(|current| overrides(current, &self.values))
            {
                Toasts::show(Outcome::Warning, "toast-settings-overwritten", cx);
            }
            return SettingsSave::Complete;
        }
        if let Err(error) = save_settings(&self.path, &bytes, current.as_deref()) {
            log::error!("settings: cannot write {}: {error:#}", self.path.display());
            return SettingsSave::Retry(format!("{error:#}"));
        }
        self.disk = Some(bytes);
        self.failing = false;
        SettingsSave::Complete
    }

    /// Watches the settings, the themes and the equalizer profiles for changes made by another program.
    pub fn watch_files(&mut self, cx: &mut Context<Self>) {
        let (Some(folder), Some(settings_name)) = (self.path.parent(), self.path.file_name())
        else {
            return;
        };
        if let Err(error) = fs::create_dir_all(folder) {
            log::warn!("settings: cannot create {}: {error}", folder.display());
            return;
        }
        let themes = themes_path(&self.path);
        if let Err(error) = fs::create_dir_all(&themes) {
            log::warn!("settings: cannot create {}: {error}", themes.display());
        }
        let case_insensitive = filesystem_ignores_case(&themes);

        let folder = fs::canonicalize(folder).unwrap_or_else(|_| absolute_path(folder));
        let mut settings_paths = vec![folder.join(settings_name)];
        if let Ok(path) = fs::canonicalize(&self.path)
            && !settings_paths.contains(&path)
        {
            settings_paths.push(path);
        }
        let profiles = folder.join(PROFILES_DIRECTORY);
        let mut theme_roots = vec![folder.join(THEMES_DIRECTORY)];
        if fs::symlink_metadata(&themes).is_ok_and(|metadata| metadata.file_type().is_dir())
            && let Ok(path) = fs::canonicalize(&themes)
            && !theme_roots
                .iter()
                .any(|root| same_path(root, &path, case_insensitive))
        {
            theme_roots.push(path);
        }

        let (sender, mut changes) = tokio::sync::mpsc::unbounded_channel();
        let trigger = sender.clone();
        let watcher = RecommendedWatcher::new(
            move |result: notify::Result<Event>| match result {
                Ok(event) => {
                    let changed = changed_files(
                        &event,
                        &settings_paths,
                        &theme_roots,
                        &profiles,
                        case_insensitive,
                    );
                    if changed.any() {
                        sender.send(changed).ok();
                    }
                }
                Err(error) => log::warn!("settings: watch failed: {error}"),
            },
            Config::default().with_follow_symlinks(false),
        );
        let mut watcher = match watcher {
            Ok(watcher) => watcher,
            Err(error) => {
                log::warn!("settings: cannot watch {}: {error}", folder.display());
                return;
            }
        };
        if let Err(error) = watcher.watch(&folder, RecursiveMode::Recursive) {
            log::warn!("settings: cannot watch {}: {error}", folder.display());
            return;
        }

        self.watcher = Some(watcher);
        self.reload = Some(cx.spawn(async move |this, cx| {
            let mut retry = FileChanges::default();
            let mut retry_attempts = 0;
            loop {
                let mut pending = if retry.any() {
                    let delay = cx.background_executor().timer(RELOAD_RETRY_DELAY);
                    tokio::pin!(delay);
                    tokio::select! {
                        biased;
                        next = changes.recv() => {
                            let Some(next) = next else {
                                break;
                            };
                            retry_attempts = 0;
                            retry.merge(next);
                            retry
                        },
                        _ = &mut delay => retry,
                    }
                } else {
                    let Some(next) = changes.recv().await else {
                        break;
                    };
                    retry_attempts = 0;
                    next
                };
                let mut disconnected = false;
                // A program that keeps writing a profile, as a dragged slider does, is still heard.
                let limit = cx.background_executor().timer(RELOAD_DELAY * 3);
                tokio::pin!(limit);
                loop {
                    let delay = cx.background_executor().timer(RELOAD_DELAY);
                    tokio::pin!(delay);
                    tokio::select! {
                        biased;
                        _ = &mut limit, if pending.profiles => break,
                        next = changes.recv() => match next {
                            Some(next) => {
                                retry_attempts = 0;
                                pending.merge(next);
                            }
                            None => {
                                disconnected = true;
                                break;
                            }
                        },
                        _ = &mut delay => break,
                    }
                }

                let requested = match this.update(cx, |this, cx| this.reload_files(pending, cx)) {
                    Ok(retry) => retry,
                    Err(_) => break,
                };
                if requested.any() && retry_attempts < RELOAD_RETRIES {
                    retry_attempts += 1;
                    retry = requested;
                } else {
                    retry_attempts = 0;
                    retry = FileChanges::default();
                }
                if disconnected {
                    break;
                }
            }
        }));
        // An edit made between `load` and the watch would go unseen, and app saves would then
        // refuse to overwrite it. Reading the settings file and the few profiles again is a byte
        // comparison when nothing changed. The themes are not read again: they cost far more, and a missed edit
        // there only shows at the next one.
        trigger
            .send(FileChanges {
                settings: true,
                themes: false,
                profiles: true,
            })
            .ok();
    }

    /// Reloads changed sources together so a theme and its selection appear at once.
    fn reload_files(&mut self, changed: FileChanges, cx: &mut Context<Self>) -> FileChanges {
        let previous_theme = self.theme_overrides();
        let was_writable = self.writable;
        let (themes_changed, themes_retry) = if changed.themes {
            let loaded = themes::load(&themes_path(&self.path), &self.themes);
            let different = loaded.themes != self.themes;
            if different {
                self.families = themes::catalog(&loaded.themes);
                self.themes = loaded.themes;
            }
            (different, loaded.retry)
        } else {
            (false, false)
        };
        // The settings name profiles, so the profiles are read first.
        let profiles = match changed.profiles {
            true => self.reload_profiles(),
            false => ProfilesReload::default(),
        };
        let settings = match changed.settings {
            true => self.reload_settings(cx),
            false => SettingsReload::Unchanged,
        };
        let settings_changed = matches!(settings, SettingsReload::Changed);
        if settings_changed || previous_theme != self.theme_overrides() {
            cx.emit(Reloaded);
        } else if profiles.playing {
            cx.emit(PlayingProfileChanged);
        }
        // a file that recovers by being emptied or deleted changes no value but unblocks observers
        if themes_changed || profiles.changed || settings_changed || self.writable != was_writable {
            cx.notify();
        }
        FileChanges {
            settings: matches!(settings, SettingsReload::Retry),
            themes: themes_retry,
            profiles: profiles.retry,
        }
    }

    /// Accepts valid external settings and protects a file that does not read from app saves.
    fn reload_settings(&mut self, cx: &mut Context<Self>) -> SettingsReload {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // a file that never existed keeps a failed move from settings.json read-only, so
                // the next launch tries it again
                let changed = self.disk.is_some() || self.broken.is_some();
                self.disk = None;
                if changed {
                    self.writable = true;
                    self.broken = None;
                    self.save = None;
                }
                return SettingsReload::Unchanged;
            }
            Err(error) => {
                log::warn!("settings: cannot read {}: {error}", self.path.display());
                return SettingsReload::Retry;
            }
        };
        if self.disk.as_ref() == Some(&bytes) && self.broken.is_none() {
            self.writable = true;
            self.broken = None;
            return SettingsReload::Unchanged;
        }
        let text = String::from_utf8_lossy(&bytes);
        let values = match file::read(&text) {
            Ok(values) => {
                warn_unknown(&self.path, &text);
                values.settled(&self.profiles)
            }
            Err(line) => {
                log::warn!("settings: cannot read {}, line {line}", self.path.display());
                let newly_broken = self.broken != Some(line);
                self.writable = false;
                self.broken = Some(line);
                self.save = None;
                if newly_broken {
                    self.report_broken(cx);
                }
                return SettingsReload::Unchanged;
            }
        };

        log::info!("settings: reloaded {}", self.path.display());
        let previous = std::mem::replace(&mut self.values, values);
        self.disk = Some(bytes);
        self.writable = true;
        self.broken = None;
        self.save = None;
        self.push_globals(&previous, cx);
        SettingsReload::Changed
    }

    /// Pushes the globals that the setters push themselves, for whatever a reload changed.
    fn push_globals(&self, previous: &Values, cx: &mut App) {
        let now = &self.values;
        if previous.general.language != now.general.language {
            i18n::set(i18n::resolve(&now.general.language));
        }
        if previous.appearance.icons != now.appearance.icons {
            icons::set(&now.appearance.icons);
        }
        if previous.motion.reduce != now.motion.reduce || previous.motion.pace != now.motion.pace {
            ui::motion::apply(self.stillness(), self.pace(), cx);
        }
        cx.refresh_windows();
    }
}

/// The saved window frame and its display, if its centre still lands on a connected display.
pub fn window_placement(least: Size<Pixels>, cx: &App) -> Option<(WindowBounds, DisplayId)> {
    let frame = Sonora::global(cx).settings.read(cx).state.window?;
    if !frame.sane() {
        return None;
    }

    let placement = frame.placement(least);
    let bounds = placement.get_bounds();
    cx.displays()
        .iter()
        .find(|display| display.bounds().contains(&bounds.center()))
        .map(|display| (placement, display.id()))
}

/// Starts saving the window frame for the next launch.
pub fn remember_window(window: &mut Window, cx: &mut App) {
    let settings = Sonora::global(cx).settings.clone();
    settings.update(cx, |settings, cx| settings.watch_window(window, cx));
}

/// Restores the mini player on a connected display, keeping its frame inside the usable area.
pub fn mini_player_placement(least: Size<Pixels>, cx: &App) -> Option<(WindowBounds, DisplayId)> {
    let frame = Sonora::global(cx).settings.read(cx).state.mini_player?;
    if !frame.sane() {
        return None;
    }
    let mut bounds = frame.placement(least).get_bounds();
    let display = cx
        .displays()
        .into_iter()
        .find(|display| display.bounds().contains(&bounds.center()))?;
    let area = display.visible_bounds();
    bounds.size.width = bounds.size.width.min(area.size.width);
    bounds.size.height = bounds.size.height.min(area.size.height);
    bounds.origin.x = bounds.origin.x.clamp(
        area.origin.x,
        (area.right() - bounds.size.width).max(area.origin.x),
    );
    bounds.origin.y = bounds.origin.y.clamp(
        area.origin.y,
        (area.bottom() - bounds.size.height).max(area.origin.y),
    );
    Some((WindowBounds::Windowed(bounds), display.id()))
}

/// Starts saving the mini player's position and size for the next launch.
pub fn remember_mini_player(window: &mut Window, cx: &mut App) {
    let settings = Sonora::global(cx).settings.clone();
    settings.update(cx, |settings, cx| settings.watch_mini_player(window, cx));
}

/// Whether reloading `current` from disk would replace `ours`. A file that does not read is left
/// to the broken-file toast, since the reload keeps our values.
fn overrides(current: &[u8], ours: &Values) -> bool {
    file::read(&String::from_utf8_lossy(current))
        .is_ok_and(|theirs| file::json(&theirs).ok() != file::json(ours).ok())
}

fn themes_path(settings: &Path) -> PathBuf {
    settings
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(THEMES_DIRECTORY)
}

/// Classifies one notify event without relying on backend-specific path spelling.
fn changed_files(
    event: &Event,
    settings: &[PathBuf],
    theme_roots: &[PathBuf],
    profiles: &Path,
    case_insensitive: bool,
) -> FileChanges {
    if event.need_rescan() {
        return FileChanges::ALL;
    }
    if !matches!(
        event.kind,
        EventKind::Any | EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    ) {
        return FileChanges::default();
    }

    let mut changed = FileChanges::default();
    for path in &event.paths {
        let absolute = absolute_path(path);
        let canonical = fs::canonicalize(&absolute).ok();
        let is_setting = settings.iter().any(|setting| {
            same_path(setting, &absolute, case_insensitive)
                || canonical
                    .as_ref()
                    .is_some_and(|path| same_path(setting, path, case_insensitive))
        });
        if is_setting {
            changed.settings = true;
            continue;
        }

        let profile = |path: &Path| {
            same_path(path, profiles, case_insensitive)
                || (is_profile_path(path)
                    && path
                        .parent()
                        .is_some_and(|parent| same_path(parent, profiles, case_insensitive)))
        };
        if profile(&absolute) || canonical.as_deref().is_some_and(profile) {
            changed.profiles = true;
        }

        let theme_path = |path: &Path| {
            let json = path
                .extension()
                .is_some_and(|extension| extension == "json");
            let within = |path: Option<&Path>| {
                path.is_some_and(|path| {
                    theme_roots
                        .iter()
                        .any(|root| same_path(path, root, case_insensitive))
                })
            };
            within(Some(path))
                || within(path.parent())
                || (json && within(path.parent().and_then(Path::parent)))
        };
        if theme_path(&absolute) || canonical.as_deref().is_some_and(theme_path) {
            changed.themes = true;
        }
    }
    changed
}

fn same_path(left: &Path, right: &Path, case_insensitive: bool) -> bool {
    match case_insensitive {
        true => left
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy()),
        false => left == right,
    }
}

#[cfg(target_os = "windows")]
fn filesystem_ignores_case(_: &Path) -> bool {
    true
}

#[cfg(target_os = "macos")]
fn filesystem_ignores_case(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    let name = name.to_string_lossy();
    let toggled = match name.bytes().any(|byte| byte.is_ascii_lowercase()) {
        true => name.to_ascii_uppercase(),
        false => name.to_ascii_lowercase(),
    };
    let other = path.with_file_name(toggled);
    if fs::symlink_metadata(&other).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return false;
    }
    match (fs::canonicalize(path), fs::canonicalize(other)) {
        (Ok(path), Ok(other)) => path == other,
        _ => false,
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn filesystem_ignores_case(_: &Path) -> bool {
    false
}

fn absolute_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_owned();
    }
    std::env::current_dir()
        .map(|directory| directory.join(path))
        .unwrap_or_else(|_| path.to_owned())
}

/// Keeps the previous valid settings in `settings.backup.toml` before saving a new version.
/// Unchanged saves and empty or broken previous files leave the backup alone. The caller must
/// check that `previous` still matches the last contents it accepted from disk.
fn save_settings(path: &Path, bytes: &[u8], previous: Option<&[u8]>) -> Result<()> {
    if previous == Some(bytes) {
        return Ok(());
    }
    if let Some(previous) =
        previous.filter(|previous| file::read(&String::from_utf8_lossy(previous)).is_ok())
    {
        replace(&path.with_file_name("settings.backup.toml"), previous)
            .context("cannot back up settings")?;
    }
    replace(path, bytes)
}

/// Writes the staged runtime state, parked queues and position in one transaction. The runtime state carries
/// the position it was encoded with, so it drops the position's own row, and a position staged
/// after it goes over it.
fn write_state(connection: &rusqlite::Connection, staged: &Staged) -> rusqlite::Result<()> {
    let transaction = connection.unchecked_transaction()?;
    let put = |key: &str, value: &str| {
        transaction.execute(
            "INSERT INTO app_state (key, value) VALUES (?, ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
    };
    if let Some(runtime) = &staged.runtime {
        put(RUNTIME, runtime)?;
        transaction.execute(
            "DELETE FROM app_state WHERE key = ?",
            params![RESUME_POSITION],
        )?;
    }
    if let Some(parked) = &staged.parked {
        put(PARKED_QUEUES, parked)?;
    }
    if let Some(position) = staged.position {
        put(RESUME_POSITION, &position.to_string())?;
    }
    transaction.commit()
}

/// Locks `mutex` even after a panic elsewhere poisoned it, since neither the kept connection nor
/// the staged text is ever left half changed.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn settings_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("sonora")
        .join("settings.toml")
}

/// Logs the keys of the settings file at `path` that hold no setting.
fn warn_unknown(path: &Path, text: &str) {
    let unknown = file::unknown(text);
    if !unknown.is_empty() {
        log::warn!(
            "settings: {} has keys Sonora does not know, which are ignored: {}",
            path.display(),
            unknown.join(", ")
        );
    }
}

/// The folder of named equalizer profiles beside the settings file.
fn profiles_path(settings: &Path) -> PathBuf {
    settings.with_file_name(PROFILES_DIRECTORY)
}

/// The name of the equalizer profile that plays, or empty for anything that is not a name, such
/// as the position an older Sonora stored.
fn read_profile_name<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value.as_str().unwrap_or_default().to_owned())
}

/// The pins of the given providers, in stored order.
fn gather(pinned: &[Held], slugs: &[&str]) -> Vec<Pin> {
    shown(pinned, slugs)
        .map(|(_, held)| held.pin.clone())
        .collect()
}

/// The pins of `slugs` with their index in the full list. Other providers' pins are skipped, not
/// removed, so they keep their place.
fn shown<'a>(
    pinned: &'a [Held],
    slugs: &'a [&str],
) -> impl Iterator<Item = (usize, &'a Held)> + 'a {
    pinned
        .iter()
        .enumerate()
        .filter(move |(_, held)| slugs.contains(&held.slug.as_str()))
}

/// Removes one pin and reports whether it was there.
fn take(pinned: &mut Vec<Held>, slug: &str, pin: &Pin) -> bool {
    let Some(index) = pinned
        .iter()
        .position(|held| held.slug == slug && held.pin.same(pin))
    else {
        return false;
    };
    pinned.remove(index);
    true
}

/// Inserts or moves `pin` into the `gap`th slot among the pins of `slugs`. `None` or a gap past
/// the end means the end. Returns false when nothing moved.
fn place(pinned: &mut Vec<Held>, slug: &str, pin: Pin, gap: Option<usize>, slugs: &[&str]) -> bool {
    let visible: Vec<usize> = shown(pinned, slugs).map(|(index, _)| index).collect();
    let gap = gap.unwrap_or(visible.len()).min(visible.len());
    let target = match gap {
        0 => visible.first().copied().unwrap_or(pinned.len()),
        gap => visible[gap - 1] + 1,
    };

    let Some(from) = pinned.iter().position(|held| held.pin.same(&pin)) else {
        pinned.insert(
            target,
            Held {
                slug: slug.to_owned(),
                pin,
            },
        );
        return true;
    };

    let to = gap_target(from, target, pinned.len());
    if to == from {
        return false;
    }

    let moved = pinned.remove(from);
    pinned.insert(to, moved);
    true
}

/// The interval of a frame rate cap, none for 0.
fn frame_interval(rate: u32) -> Option<Duration> {
    (rate > 0).then(|| Duration::from_secs(1) / rate.max(MIN_FRAME_RATE))
}

/// Reads a frame rate cap, taking the `off`, `light`, `medium` and `strong` steps `battery_saver`
/// was saved as before it took a number.
fn read_frame_rate<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value.as_str() {
        Some("light") => 90,
        Some("medium") => 60,
        Some("strong") => 30,
        Some(_) => 0,
        None => value.as_f64().map_or(0, |rate| match rate == 0. {
            true => 0,
            false => rate.clamp(MIN_FRAME_RATE as f64, u32::MAX as f64) as u32,
        }),
    })
}

/// The saved order with unknown and repeated names dropped and every source it lacks appended
/// in the default order.
/// Reads the `keybinds` map leniently: a shortcut saved as one string counts as a list of one, and
/// any other value is dropped with a warning, so a hand edit never makes the file unreadable.
fn read_keybinds<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, Vec<String>>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let Some(entries) = value.as_object() else {
        log::warn!("settings: keybinds {value} is not an object, keeping the default shortcuts");
        return Ok(BTreeMap::new());
    };
    Ok(entries
        .iter()
        .filter_map(|(id, keys)| {
            let parsed = match keys {
                serde_json::Value::String(key) => Some(vec![key.clone()]),
                serde_json::Value::Array(list) => list
                    .iter()
                    .map(|key| key.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>(),
                _ => None,
            };
            if parsed.is_none() {
                log::warn!("settings: keybind {id} is {keys}, keeping its default keys");
            }
            parsed.map(|parsed| (id.clone(), parsed))
        })
        .collect())
}

/// The slot a provider's key occupied in the old keys file.
fn legacy_slot(provider: Provider) -> Option<&'static str> {
    match provider {
        Provider::Google => None,
        Provider::Gemini => Some("gemini"),
        Provider::OpenAI => Some("openai"),
        Provider::OpenAiCompatible => Some("openai-compatible"),
    }
}

/// The usable keys in an old keys file's contents, by slot. A corrupt or
/// partial file still yields the keys that are intact: one provider's broken
/// entry never takes the others down with it.
fn legacy_keys(body: &[u8]) -> BTreeMap<String, String> {
    let Ok(serde_json::Value::Object(entries)) = serde_json::from_slice(body) else {
        return BTreeMap::new();
    };
    entries
        .into_iter()
        .filter(|(slot, _)| matches!(slot.as_str(), "gemini" | "openai" | "openai-compatible"))
        .filter_map(|(slot, value)| {
            let key = value.as_str()?.trim().to_owned();
            (!key.is_empty()).then_some((slot, key))
        })
        .collect()
}

/// What stays in the old keys file after `slot` is taken out: the other
/// providers' usable keys, or nothing, when the file itself should go. A
/// file that does not read as an object holds no usable key and goes whole.
fn legacy_keys_after_removing(body: &[u8], slot: &str) -> Option<BTreeMap<String, String>> {
    let mut keys = legacy_keys(body);
    keys.remove(slot);
    (!keys.is_empty()).then_some(keys)
}

/// The key an older Sonora kept for `provider` in its keys file, if any. The file
/// is only read here, to move the key into the OS keychain; nothing writes it.
fn legacy_translation_key(provider: Provider) -> Option<String> {
    let slot = legacy_slot(provider)?;
    let body = fs::read(music::credentials::dir("translation").join("keys.json")).ok()?;
    legacy_keys(&body).remove(slot)
}

/// Removes `provider`'s key from the old keys file once the keychain holds it,
/// removing the file itself when no usable key is left in it. Other
/// providers' keys stay for their own migration, and a corrupt file, which
/// holds nothing usable, does not stay on disk.
fn remove_legacy_translation_key(provider: Provider) {
    let Some(slot) = legacy_slot(provider) else {
        return;
    };
    let path = music::credentials::dir("translation").join("keys.json");
    let Ok(body) = fs::read(&path) else {
        return;
    };
    match legacy_keys_after_removing(&body, slot) {
        None => music::credentials::remove(&path),
        Some(keys) => {
            if let Ok(body) = serde_json::to_vec(&keys) {
                music::credentials::write(&path, &body).ok();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use lyrics::LOCAL;

    use super::*;
    use gpui::{AppContext as _, TestAppContext};
    use music::equalizer::{Curve, Preamp};
    use ui::PinKind;

    #[test]
    fn profile_events_include_atomic_replacements_and_folder_changes() {
        let root = tempfile::tempdir().unwrap();
        let profiles = root.path().join(PROFILES_DIRECTORY);
        let classify = |event: Event| changed_files(&event, &[], &[], &profiles, false);
        let event = Event::new(EventKind::Modify(notify::event::ModifyKind::Any))
            .add_path(profiles.join("pending"));
        assert!(!classify(event.clone()).any());
        let changes = classify(event.add_path(profiles.join("Amp.json")));
        assert!(changes.profiles && !changes.themes && !changes.settings);
        assert!(!classify(Event::new(EventKind::Any).add_path(root.path().join("Amp.json"))).any());
        assert!(classify(Event::new(EventKind::Any).add_path(profiles.clone())).profiles);
    }

    #[gpui::test]
    fn profile_edits_reach_the_playing_curve_without_losing_other_edits(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.toml");
        let folder = profiles_path(&path);
        fs::create_dir(&folder).unwrap();
        fs::write(
            &path,
            "[equalizer]\nenabled = true\nprofile = 'Amp'\nrules = [{ output = 'other', profile = 'Amp' }]\n",
        )
        .unwrap();
        let amp = folder.join("Amp.json");
        fs::write(&amp, r#"{"preamp":-2}"#).unwrap();
        let store = StateStore::new(Database::at(root.path().join("state.sqlite")));
        let settings = cx.new(|_| AppSettings::load_from(path, store));
        let equalizer = cx.new(|cx| crate::Equalizer::new(settings.clone(), cx));
        let reload = |cx: &mut TestAppContext| {
            let changed = FileChanges {
                profiles: true,
                ..Default::default()
            };
            settings.update(cx, |settings, cx| settings.reload_files(changed, cx))
        };

        let local = Curve::new(Preamp::Manual(-3.), vec![]).unwrap();
        equalizer.update(cx, |equalizer, cx| equalizer.set_curve(local.clone(), cx));
        fs::write(folder.join("Studio.json"), r#"{"preamp":-4}"#).unwrap();
        assert!(!reload(cx).any());
        cx.update(|cx| {
            assert_eq!(settings.read(cx).equalizer_curve(), local);
            assert_eq!(equalizer.read(cx).history(), (true, false));
        });

        settings.update(cx, |settings, _| settings.sync_profiles());
        fs::write(&amp, "{").unwrap();
        assert!(reload(cx).profiles);
        cx.update(|cx| assert_eq!(equalizer.read(cx).curve(), &local));
        fs::write(&amp, r#"{"preamp":-6}"#).unwrap();
        assert!(!reload(cx).any());
        cx.update(|cx| {
            assert_eq!(equalizer.read(cx).played().preamp(), Preamp::Manual(-6.));
            assert_eq!(equalizer.read(cx).history(), (false, false));
        });

        fs::remove_dir_all(&folder).unwrap();
        reload(cx);
        cx.update(|cx| assert_eq!(equalizer.read(cx).curve(), &Curve::bands(&[])));
        fs::create_dir(&folder).unwrap();
        fs::write(&amp, r#"{"preamp":-6}"#).unwrap();
        reload(cx);
        cx.update(|cx| {
            assert_eq!(equalizer.read(cx).curve().preamp(), Preamp::Manual(-6.));
            assert_eq!(settings.read(cx).equalizer_rules().len(), 1);
        });
    }

    #[test]
    fn favorite_forwarding_requires_explicit_opt_in_per_service() {
        let old = file::read("[scrobbling]\npercent = 75").unwrap();
        assert!(old.scrobbling.forward_favorites.is_empty());
        let chosen =
            file::read("[scrobbling]\nforward_favorites = ['listenbrainz', 'lastfm']").unwrap();
        let saved = file::write(&chosen, "").unwrap();
        assert_eq!(
            file::read(&saved).unwrap().scrobbling.forward_favorites,
            BTreeSet::from(["listenbrainz".into(), "lastfm".into()])
        );
    }

    #[test]
    fn an_unanswered_keychain_is_unknown_not_missing() {
        // Before the startup read lands, and after a keychain error, the
        // state is Unknown: no translation is attempted on a guess, and the
        // delete button stays because a key may well be saved.
        let root = tempfile::tempdir().unwrap();
        let store = StateStore::new(Database::at(root.path().join("state.sqlite")));
        let settings = AppSettings::load_from(root.path().join("settings.toml"), store);
        assert_eq!(
            settings.translation_key_state(Provider::Gemini),
            TranslationKeyState::Unknown
        );
        assert!(!settings.translation_key_saved(Provider::Gemini));
        assert_eq!(
            settings.translation_key_state(Provider::Google),
            TranslationKeyState::Missing
        );
    }

    #[test]
    fn a_corrupt_legacy_key_file_keeps_the_intact_keys() {
        // One broken entry and one unknown field: the intact keys still
        // migrate, and removing one provider leaves the other's key.
        let body = br#"{"gemini": 42, "openai": " sk-openai ", "other": "x",
            "openai-compatible": "sk-custom"}"#;
        let keys = legacy_keys(body);
        assert_eq!(keys.get("openai").map(String::as_str), Some("sk-openai"));
        assert_eq!(
            keys.get("openai-compatible").map(String::as_str),
            Some("sk-custom")
        );
        assert!(!keys.contains_key("gemini"));
        let left = legacy_keys_after_removing(body, "openai").unwrap();
        assert_eq!(left.len(), 1);
        assert!(left.contains_key("openai-compatible"));
        // Nothing usable left, or nothing readable at all: the file goes.
        assert!(legacy_keys_after_removing(body, "openai-compatible").is_some());
        assert_eq!(
            legacy_keys_after_removing(br#"{"gemini": 42}"#, "gemini"),
            None
        );
        assert_eq!(legacy_keys_after_removing(b"not json", "gemini"), None);
        assert_eq!(legacy_keys_after_removing(br#"["gemini"]"#, "gemini"), None);
    }

    #[test]
    fn lyrics_translation_defaults_off() {
        // Translation sends lyrics to the chosen provider, so it stays off
        // until the listener turns it on in Settings.
        let values: Values = serde_json::from_str("{}").unwrap();
        assert!(!values.lyrics.translation_enabled);
    }

    #[test]
    fn taskbar_progress_defaults_on_and_loads_off_from_settings_after_a_restart() {
        let values: Values = serde_json::from_str("{}").unwrap();
        assert!(values.general.taskbar_progress);

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.toml");
        fs::write(&path, "[general]\ntaskbar_progress = false\n").unwrap();
        let store = StateStore::new(Database::at(root.path().join("state.sqlite")));
        let settings = AppSettings::load_from(path, store);
        assert!(!settings.taskbar_progress());
    }

    #[test]
    fn hidden_discord_details_drop_only_names_that_give_the_track_away() {
        let shown = |name: &str, hidden: bool| {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("settings.toml");
            fs::write(
                &path,
                format!("[discord]\nname = \"{name}\"\nwithout_details = {hidden}\n"),
            )
            .unwrap();
            let store = StateStore::new(Database::at(root.path().join("state.sqlite")));
            AppSettings::load_from(path, store).discord_shown_name()
        };
        assert_eq!(shown("artist-title", false), DiscordName::ArtistTitle);
        assert_eq!(shown("artist-title", true), DiscordName::Sonora);
        assert_eq!(shown("music", true), DiscordName::Music);
    }

    #[test]
    fn page_width_defaults_to_centered_when_no_setting_is_stored() {
        let values: Values = serde_json::from_str("{}").unwrap();
        assert_eq!(
            PageWidth::from_id(&values.appearance.page_width),
            PageWidth::Centered
        );

        let root = tempfile::tempdir().unwrap();
        let store = StateStore::new(Database::at(root.path().join("state.sqlite")));
        let settings = AppSettings::load_from(root.path().join("settings.toml"), store);
        assert_eq!(settings.page_width(), PageWidth::Centered);
    }

    #[test]
    fn page_width_wide_loads_from_settings_and_unknown_ids_read_as_centered() {
        assert_eq!(PageWidth::from_id("wide"), PageWidth::Wide);
        assert_eq!(PageWidth::from_id("bogus"), PageWidth::Centered);

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.toml");
        fs::write(&path, "[appearance]\npage_width = \"wide\"\n").unwrap();
        let store = StateStore::new(Database::at(root.path().join("state.sqlite")));
        let settings = AppSettings::load_from(path, store);
        assert_eq!(settings.page_width(), PageWidth::Wide);
    }

    #[test]
    fn page_width_survives_a_restart() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.toml");
        fs::write(&path, "[appearance]\npage_width = \"wide\"\n").unwrap();
        let store = StateStore::new(Database::at(root.path().join("state.sqlite")));
        let before = AppSettings::load_from(path.clone(), store);
        assert_eq!(before.page_width(), PageWidth::Wide);

        // Write what a save would write, then load again as a fresh launch does.
        fs::write(&path, file::write(&before.values, "").unwrap()).unwrap();
        let store = StateStore::new(Database::at(root.path().join("state.sqlite")));
        let after = AppSettings::load_from(path, store);
        assert_eq!(after.page_width(), PageWidth::Wide);
    }

    #[test]
    fn lyrics_priority_defaults_and_round_trips_independently_of_enablement() {
        let mut values: Values = serde_json::from_str("{}").unwrap();
        assert_eq!(
            values.lyrics.priority,
            [
                LOCAL,
                "Subsonic",
                "Jellyfin",
                "Plex",
                "Unison",
                "Apple Music",
                "Spotify",
                "YouTube Music",
                "LrcLib",
                "Kugou",
                "NetEase",
                "Genius"
            ]
            .map(str::to_owned)
        );
        assert_eq!(
            lyrics_priority(&values.lyrics.priority),
            lyrics_priority(&[])
        );
        values.lyrics.priority = vec!["LrcLib".into(), "Spotify".into()];
        values.lyrics.sources = vec!["Spotify".into()];
        let loaded: Values =
            serde_json::from_str(&serde_json::to_string(&values).unwrap()).unwrap();
        assert_eq!(loaded.lyrics.priority, values.lyrics.priority);
        assert_eq!(loaded.lyrics.sources, values.lyrics.sources);
    }

    #[test]
    fn the_pinned_section_starts_closed_in_the_dragged_order() {
        let state = StateValues::default();
        assert!(!state.sidebar_pinned_open);
        assert!(!state.sidebar_full_library);
        assert!(!state.sidebar_pin_reversed);
        assert!(PinSort::from_id(&state.sidebar_pin_sort).is_none());
        assert!(PinSort::from_id("nonsense").is_none());
    }

    #[test]
    fn lyrics_start_karaoke_and_romanize_only_cjk() {
        let values: Values = serde_json::from_str("{}").expect("empty settings use defaults");

        assert!(values.lyrics.karaoke);
        assert!(values.lyrics.romanized);
        let romanized = [
            WritingSystem::Japanese,
            WritingSystem::Chinese,
            WritingSystem::Korean,
        ];
        for system in WritingSystem::ALL {
            assert_eq!(
                values.lyrics.romanization.contains(system),
                romanized.contains(&system)
            );
        }
    }

    #[test]
    fn one_saved_romanization_choice_keeps_the_other_defaults() {
        let values = file::read("[lyrics.romanization]\njapanese = false\n")
            .expect("partial script preferences use defaults");

        assert!(!values.lyrics.romanization.contains(WritingSystem::Japanese));
        assert!(values.lyrics.romanization.contains(WritingSystem::Chinese));
        assert!(!values.lyrics.romanization.contains(WritingSystem::Other));
    }

    const SLUGS: [&str; 2] = ["spotify", "local"];

    fn pin(id: &str) -> Pin {
        Pin::new(PinKind::Album, id, id)
    }

    fn held(slug: &str, id: &str) -> Held {
        Held {
            slug: slug.to_owned(),
            pin: pin(id),
        }
    }

    #[test]
    fn runtime_state_round_trips_through_sqlite() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state.sqlite");
        let store = StateStore::new(Database::at(path));
        let mut state = StateValues {
            volume: 0.2,
            provider: Some("youtube".to_owned()),
            sidebar_right_open: true,
            pinned: vec![held("spotify", "album")],
            ..StateValues::default()
        };

        store.save(&mut state).expect("state saves");
        let loaded = store.load().expect("state loads").expect("state exists");

        assert_eq!(loaded.volume, 0.2);
        assert_eq!(loaded.provider.as_deref(), Some("youtube"));
        assert!(loaded.sidebar_right_open);
        assert_eq!(loaded.pinned.len(), 1);
    }

    /// A first launch remembers no provider, and saving that writes no `provider` key, so an
    /// older build that expects a string falls back to its own default instead of a decode error.
    #[test]
    fn runtime_state_without_a_provider_leaves_the_key_out() {
        let fresh = StateValues::default();
        assert_eq!(fresh.provider, None);

        let encoded = serde_json::to_value(&fresh).unwrap();
        assert!(encoded.get("provider").is_none());

        let decoded: StateValues = serde_json::from_str("{}").unwrap();
        assert_eq!(decoded.provider, None);
    }

    fn ids(pinned: &[Held]) -> Vec<&str> {
        pinned.iter().map(|held| held.pin.id.as_str()).collect()
    }

    #[test]
    fn a_fresh_pin_lands_at_the_gap() {
        let mut pinned = vec![held("spotify", "a"), held("spotify", "b")];

        assert!(place(&mut pinned, "spotify", pin("c"), Some(1), &SLUGS));
        assert_eq!(ids(&pinned), ["a", "c", "b"]);
    }

    #[test]
    fn no_gap_appends() {
        let mut pinned = vec![held("spotify", "a")];

        assert!(place(&mut pinned, "spotify", pin("b"), None, &SLUGS));
        assert_eq!(ids(&pinned), ["a", "b"]);
    }

    #[test]
    fn a_gap_past_the_end_still_appends() {
        let mut pinned = vec![held("spotify", "a")];

        assert!(place(&mut pinned, "spotify", pin("b"), Some(9), &SLUGS));
        assert_eq!(ids(&pinned), ["a", "b"]);
    }

    #[test]
    fn pinning_twice_moves_instead_of_duplicating() {
        let mut pinned = vec![
            held("spotify", "a"),
            held("spotify", "b"),
            held("spotify", "c"),
        ];

        assert!(place(&mut pinned, "spotify", pin("a"), Some(3), &SLUGS));
        assert_eq!(ids(&pinned), ["b", "c", "a"]);
    }

    #[test]
    fn a_move_backwards_keeps_the_gap() {
        let mut pinned = vec![
            held("spotify", "a"),
            held("spotify", "b"),
            held("spotify", "c"),
        ];

        assert!(place(&mut pinned, "spotify", pin("c"), Some(0), &SLUGS));
        assert_eq!(ids(&pinned), ["c", "a", "b"]);
    }

    #[test]
    fn the_gaps_around_an_item_are_no_ops() {
        let mut pinned = vec![
            held("spotify", "a"),
            held("spotify", "b"),
            held("spotify", "c"),
        ];

        assert!(!place(&mut pinned, "spotify", pin("b"), Some(1), &SLUGS));
        assert!(!place(&mut pinned, "spotify", pin("b"), Some(2), &SLUGS));
        assert_eq!(ids(&pinned), ["a", "b", "c"]);
    }

    #[test]
    fn kinds_with_the_same_id_stay_apart() {
        let mut pinned = vec![held("spotify", "x")];

        assert!(place(
            &mut pinned,
            "spotify",
            Pin::new(PinKind::Song, "x", "x"),
            None,
            &SLUGS
        ));
        assert_eq!(pinned.len(), 2);
    }

    #[test]
    fn frame_rate_reads_numbers_and_the_old_steps() {
        let read =
            |json: &str| read_frame_rate(&mut serde_json::Deserializer::from_str(json)).unwrap();
        assert_eq!(read("120"), 120);
        assert_eq!(read("\"medium\""), 60);
        assert_eq!(read("\"off\""), 0);
        assert_eq!(read("-5"), MIN_FRAME_RATE);
        assert_eq!(read("16.5"), 16);
        assert_eq!(read("0.5"), MIN_FRAME_RATE);
        assert_eq!(read("-5.5"), MIN_FRAME_RATE);
        assert_eq!(read("0"), 0);
        assert_eq!(frame_interval(0), None);
        assert_eq!(frame_interval(5), Some(Duration::from_secs(1) / 15));
    }
}
