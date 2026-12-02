//! User preferences and runtime state
//!
//! Preferences a user sets on purpose go in `settings.json` as [`Values`]. Everything the app
//! changes on its own while running, such as the window frame or the volume, goes in
//! `state.sqlite` as [`StateValues`]. [`AppSettings`] holds both and saves each on its own
//! debounce, so a sidebar drag never rewrites the preferences file.

mod equalizer;
mod themes;

pub use self::equalizer::equalizer_profile_label;
pub use self::themes::{ThemeFamily, ThemeOffer, ThemeVariant};
pub(crate) use self::themes::{is_own_link, read_link as read_theme_link};

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result};
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use gpui::WindowDecorations;
use gpui::{
    App, Bounds, Context, DisplayId, EventEmitter, Pixels, Size, Subscription, Task, Window,
    WindowBounds, point, px, size,
};
use lyrics::LOCAL;
use music::{Codec, Quality, Transcode, WritingSystem};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use rusqlite::{OptionalExtension, params};
use scrobble::Account;
use serde::{Deserialize, Serialize};
use storage::Database;
use ui::{
    Layout, Look, Mode, Pace, Pin, Rounding, RowSize, Saver, Sorting, Stillness, ThemeKind,
    ThemeOverrides,
};

use self::equalizer::Profile;
use crate::equalizer::DeviceRule;
use crate::pins::PinSort;
use crate::queue::{Resume, gap_target};
use crate::updates::{Channel, updates_itself};
use crate::{Hit, Outcome, Repeat, Sonora, Toasts};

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
}

/// The writing systems lyrics romanization applies to. Only CJK are enabled by default.
/// A partial object in `settings.json` keeps the defaults for the scripts it leaves out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RomanizationScripts {
    japanese: bool,
    chinese: bool,
    korean: bool,
    cyrillic: bool,
    greek: bool,
    arabic: bool,
    other: bool,
}

impl RomanizationScripts {
    pub fn contains(self, writing_system: WritingSystem) -> bool {
        match writing_system {
            WritingSystem::Japanese => self.japanese,
            WritingSystem::Chinese => self.chinese,
            WritingSystem::Korean => self.korean,
            WritingSystem::Cyrillic => self.cyrillic,
            WritingSystem::Greek => self.greek,
            WritingSystem::Arabic => self.arabic,
            WritingSystem::Other => self.other,
        }
    }

    fn set(&mut self, writing_system: WritingSystem, enabled: bool) {
        match writing_system {
            WritingSystem::Japanese => self.japanese = enabled,
            WritingSystem::Chinese => self.chinese = enabled,
            WritingSystem::Korean => self.korean = enabled,
            WritingSystem::Cyrillic => self.cyrillic = enabled,
            WritingSystem::Greek => self.greek = enabled,
            WritingSystem::Arabic => self.arabic = enabled,
            WritingSystem::Other => self.other = enabled,
        }
    }
}

impl Default for RomanizationScripts {
    fn default() -> Self {
        Self {
            japanese: true,
            chinese: true,
            korean: true,
            cyrillic: false,
            greek: false,
            arabic: false,
            other: false,
        }
    }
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
    /// cover alone when there is none. The members panel never shows there.
    pub fn contains(self, panel: Option<SideTab>) -> bool {
        match panel {
            None => self.cover,
            Some(SideTab::Lyrics) => self.lyrics,
            Some(SideTab::Queue) => self.queue,
            Some(SideTab::Members) => false,
        }
    }

    fn set(&mut self, panel: Option<SideTab>, shown: bool) {
        match panel {
            None => self.cover = shown,
            Some(SideTab::Lyrics) => self.lyrics = shown,
            Some(SideTab::Queue) => self.queue = shown,
            Some(SideTab::Members) => {}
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
const SAVE_RETRY_DELAY: Duration = Duration::from_secs(1);
const SAVE_RETRIES: usize = 3;
/// How long the watcher waits for files to go quiet before reading them.
const RELOAD_DELAY: Duration = Duration::from_millis(150);
const RELOAD_RETRY_DELAY: Duration = Duration::from_secs(1);
const RELOAD_RETRIES: usize = 3;
const THEMES_DIRECTORY: &str = "themes";
const DEFAULT_VOLUME: f32 = 0.7;
/// How many chosen search results the history keeps, across every provider.
const PICKS: usize = 40;
const DEFAULT_SIDEBAR_WIDTH: f32 = 195.;
const DEFAULT_SIDEBAR_RIGHT_WIDTH: f32 = 254.;
const DEFAULT_FONT_SIZE: f32 = 14.;
const DEFAULT_LYRICS_SCALE: f32 = 1.;
const DEFAULT_STARTUP: &str = "home";
/// "Whatever the platform uses".
pub const SYSTEM_FONT: &str = "auto";
/// Every lyrics source Sonora knows by the name its provider reports, in the order a fresh
/// install prefers them.
pub const LYRICS_SOURCES: [&str; 10] = [
    LOCAL,
    "Subsonic",
    "Jellyfin",
    "Plex",
    "Spotify",
    "YouTube Music",
    "Apple Music",
    "LrcLib",
    "Kugou",
    "NetEase",
];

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

/// Everything `settings.json` holds. Preferences a user sets on purpose, safe to edit by hand.
/// Missing keys take their defaults, unknown keys are ignored.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Values {
    /// The provider to select on startup. Omit to restore the last-used provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    normalisation: bool,
    gapless: bool,
    sponsorblock: bool,
    /// Whether played tracks are kept, sealed, so playing one again downloads nothing.
    keep_tracks: bool,
    /// How many gigabytes the cache of played tracks may take. Downloads do not count.
    cache_gb: u32,
    /// Whether the listener put Sonora offline, so it shows and plays only what was downloaded
    /// until they go online again.
    offline_mode: bool,
    equalizer: bool,
    /// The ten band gains an older Sonora saved. Read once to seed the profiles when there are
    /// none, never written back, and read leniently like the keys that replaced it.
    #[serde(skip_serializing, deserialize_with = "equalizer::read_gains")]
    equalizer_bands: Vec<f32>,
    /// The stored curves, kept even while `equalizer` is off. `equalizer_profile` picks the one
    /// that plays. Both read leniently, so a hand-edited mistake never makes the file unreadable.
    #[serde(deserialize_with = "equalizer::Profile::read_all")]
    equalizer_profiles: Vec<Profile>,
    #[serde(deserialize_with = "equalizer::read_index")]
    equalizer_profile: usize,
    /// Which sound plays once the sound moves to a device, one rule per device, read leniently
    /// like the profiles.
    #[serde(
        deserialize_with = "equalizer::read_rules",
        serialize_with = "equalizer::write_rules"
    )]
    equalizer_rules: Vec<DeviceRule>,
    /// Whether the equalizer screen shows its advanced controls, off so a first look shows only
    /// the switch, the curve and the presets.
    equalizer_advanced: bool,
    /// The bass and treble shelves laid over whichever sound plays, in decibels, read leniently
    /// like the profiles.
    #[serde(deserialize_with = "equalizer::read_tone")]
    equalizer_bass: f64,
    #[serde(deserialize_with = "equalizer::read_tone")]
    equalizer_treble: f64,
    spotify_connect: bool,
    spotify_connect_name: ConnectName,
    spotify_connect_custom_name: String,
    /// Whether the player bar shows the Sessions button.
    sessions_button: bool,
    /// Whether Sonora Sessions go through the official server rather than `sessions_server`.
    sessions_official: bool,
    /// The WebSocket address of the Sonora Sessions server to use instead of the official one.
    sessions_server: String,
    discord_presence: bool,
    discord_name: DiscordName,
    discord_show_paused: bool,
    discord_badge: bool,
    discord_without_details: bool,
    discord_hide_on_connect: bool,
    discord_sonora_button: bool,
    discord_provider_button: bool,
    artwork_for_local_files: bool,
    discord_upload_covers: bool,
    lyrics_for_local_files: bool,
    /// The output device to play on, as a cpal device id, or `None` to follow the system's
    /// default. Kept while the device is gone, so playback returns to it, and cleared once it is
    /// there but will not open.
    output_device: Option<String>,
    /// The sample rate to open the output device at, in hertz, or `None` for the rate it runs
    /// at. A device that does not offer it opens at its own.
    output_rate: Option<u32>,
    /// The buffer to ask the output device for, in frames, or `None` for Sonora's own. A device
    /// that does not allow it gets the nearest it does.
    output_buffer: Option<u32>,
    /// Whether a direct output device is switched to the sample rate of each track that plays.
    output_match_rate: bool,
    /// The format a Subsonic server is asked to convert tracks into, by its Subsonic name, or
    /// `None` to take what the server sends.
    subsonic_format: Option<String>,
    /// The highest bitrate a Subsonic server is asked to send, in kilobits per second, or `None`
    /// for no ceiling.
    subsonic_bitrate: Option<u32>,
    /// The stream level asked of a streaming service, by its settings name. A service that does
    /// not serve it plays the nearest one it does.
    stream_quality: String,
    /// Set once Local has been added to a list saved before it existed, so a user who turns it
    /// off afterwards is not given it back.
    local_lyrics_offered: bool,
    /// Set once Subsonic has been added to a list saved before it existed, so a user who turns it
    /// off afterwards is not given it back.
    subsonic_lyrics_offered: bool,
    /// Set once Jellyfin has been added to a list saved before it existed, so a user who turns it
    /// off afterwards is not given it back.
    jellyfin_lyrics_offered: bool,
    /// Whether lyrics show anywhere and are looked up at all.
    lyrics_enabled: bool,
    /// Set once Plex has been added to a list saved before it existed, so a user who turns it
    /// off afterwards is not given it back.
    plex_lyrics_offered: bool,
    lyrics_providers: Vec<String>,
    /// Every known lyrics source, the preferred one first. Lyrics of the same kind from two
    /// sources go to the one listed higher.
    lyrics_provider_priority: Vec<String>,
    /// Whether lyrics timed word by word are shown ahead of any others, whatever source they
    /// come from. The source order then only settles lyrics of the same kind. It took a new key
    /// when it came on by default, so settings saved while it was off pick up the new default.
    lyrics_prefer_word_synced: bool,
    karaoke_lyrics: bool,
    blur_lyrics: bool,
    /// Whether lyrics without timing scroll on their own over the length of the song.
    scroll_plain_lyrics: bool,
    romanized_lyrics: bool,
    panel_lyrics_scale: f32,
    fullscreen_lyrics_scale: f32,
    romanization_scripts: RomanizationScripts,
    adaptive_menu: bool,
    check_updates: bool,
    /// Whether a release found is downloaded in the background and installed the next time
    /// Sonora starts, rather than only offered.
    auto_update: bool,
    /// The release channel chosen in settings, by its id. Empty follows the running build's own
    /// channel, and a copy a package manager installed ignores it.
    update_channel: String,
    close_to_tray: bool,
    tray_icon: bool,
    stay_awake: bool,
    /// Whether a file handed in by the OS goes straight to the now playing view.
    now_playing_on_file_open: bool,
    /// Whether the Windows taskbar button fills with the track's progress while it plays. Off
    /// clears the fill, so the button shows only its icon.
    taskbar_progress: bool,
    language: String,
    #[serde(default = "system_font")]
    font: String,
    startup: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    local_folders: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    hidden_nav: Vec<String>,
    /// The optional sidebar rows the user added, which stay out of the sidebar otherwise.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    added_nav: Vec<String>,
    /// Missing system requirements the user asked never to hear about again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    silenced_requirements: Vec<String>,
    /// Scrobbling accounts as Sonora kept them here before they moved into the accounts folder.
    /// The first launch that finds one moves it out, and only one that cannot move stays.
    // TODO(0.52.0): remove this field and the migration that reads it.
    #[serde(rename = "scrobbling", skip_serializing_if = "BTreeMap::is_empty")]
    legacy_scrobbling: BTreeMap<String, LegacyScrobbler>,
    /// Linked scrobbling services, by slug, that the user switched off. Their link stays.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    scrobbling_off: BTreeSet<String>,
    /// Providers, by slug, whose plays stay out of the linked scrobbling services. Some of them
    /// scrobble to Last.fm on their own, and with both on every listen is counted twice.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    unscrobbled: BTreeSet<String>,
    /// The keys the user chose for shortcuts under Settings, Keybinds, by shortcut id. A shortcut
    /// missing here keeps its defaults, and an empty list leaves it without a key.
    #[serde(
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "read_keybinds"
    )]
    keybinds: BTreeMap<String, Vec<String>>,
    appearance: Appearance,
}

/// A scrobbling account as `settings.json` held it, with its on switch beside the secrets.
// TODO(0.52.0): remove with `Values::legacy_scrobbling`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct LegacyScrobbler {
    #[serde(flatten)]
    pub account: Account,
    pub enabled: bool,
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

/// Preset sizes for the floating mini player window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MiniPlayerSize {
    Compact,
    #[default]
    Standard,
    Large,
}

impl MiniPlayerSize {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Standard, Self::Large];

    pub fn id(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Standard => "standard",
            Self::Large => "large",
        }
    }

    /// Fluent key for this size preset, resolved by views.
    pub fn key(self) -> &'static str {
        match self {
            Self::Compact => "settings-mini-player-size-compact",
            Self::Standard => "settings-mini-player-size-standard",
            Self::Large => "settings-mini-player-size-large",
        }
    }

    /// Parses a stored size id, falling back to [`Self::Standard`] for unknown values.
    pub fn from_id(id: &str) -> Self {
        match id {
            "compact" => Self::Compact,
            "large" => Self::Large,
            _ => Self::Standard,
        }
    }
}

/// Card layout orientation of the floating mini player window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MiniPlayerOrientation {
    #[default]
    Landscape,
    Portrait,
}

impl MiniPlayerOrientation {
    pub const ALL: [Self; 2] = [Self::Landscape, Self::Portrait];

    pub fn id(self) -> &'static str {
        match self {
            Self::Landscape => "landscape",
            Self::Portrait => "portrait",
        }
    }

    /// Fluent key for this orientation preset, resolved by views.
    pub fn key(self) -> &'static str {
        match self {
            Self::Landscape => "settings-mini-player-orientation-landscape",
            Self::Portrait => "settings-mini-player-orientation-portrait",
        }
    }

    /// Parses a stored orientation id, falling back to [`Self::Landscape`].
    pub fn from_id(id: &str) -> Self {
        match id {
            "portrait" => Self::Portrait,
            _ => Self::Landscape,
        }
    }
}

/// Lyrics presentation mode in the floating mini player.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MiniPlayerLyricsMode {
    #[default]
    Off,
    Bar,
    Fullscreen,
}

impl MiniPlayerLyricsMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Bar, Self::Fullscreen];

    pub fn id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Bar => "bar",
            Self::Fullscreen => "fullscreen",
        }
    }

    /// Fluent key for this mode, resolved by views.
    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "settings-mini-player-lyrics-off",
            Self::Bar => "settings-mini-player-lyrics-bar",
            Self::Fullscreen => "settings-mini-player-lyrics-fullscreen",
        }
    }

    /// Parses a stored mode id, falling back to [`Self::Off`] for unknown values.
    pub fn from_id(id: &str) -> Self {
        match id {
            "bar" => Self::Bar,
            "fullscreen" => Self::Fullscreen,
            _ => Self::Off,
        }
    }
}

/// Text scale preset for lyrics inside the floating mini player.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MiniPlayerLyricsSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl MiniPlayerLyricsSize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    pub fn id(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }

    /// Fluent key for this size preset, resolved by views.
    pub fn key(self) -> &'static str {
        match self {
            Self::Small => "settings-mini-player-lyrics-size-small",
            Self::Medium => "settings-mini-player-lyrics-size-medium",
            Self::Large => "settings-mini-player-lyrics-size-large",
        }
    }

    /// Parses a stored lyrics size id, falling back to [`Self::Medium`].
    pub fn from_id(id: &str) -> Self {
        match id {
            "small" => Self::Small,
            "large" => Self::Large,
            _ => Self::Medium,
        }
    }
}

/// Preferences governing the floating mini player window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MiniPlayerPrefs {
    pub ambient: bool,
    pub always_on_top: bool,
    pub minimize_main: bool,
    pub pin_button: bool,
    pub lyrics_button: bool,
    pub queue_button: bool,
    pub shuffle_button: bool,
    pub repeat_button: bool,
    pub volume_button: bool,
    pub lyrics_mode: MiniPlayerLyricsMode,
    pub lyrics_blur: bool,
    pub lyrics_karaoke: bool,
    pub lyrics_size: MiniPlayerLyricsSize,
    pub orientation: MiniPlayerOrientation,
    pub expanded_orientation: MiniPlayerOrientation,
    pub size: MiniPlayerSize,
    pub rounding: Rounding,
}

impl Default for MiniPlayerPrefs {
    fn default() -> Self {
        Self {
            ambient: true,
            always_on_top: true,
            minimize_main: false,
            pin_button: true,
            lyrics_button: true,
            queue_button: true,
            shuffle_button: false,
            repeat_button: false,
            volume_button: true,
            lyrics_mode: MiniPlayerLyricsMode::Off,
            lyrics_blur: true,
            lyrics_karaoke: true,
            lyrics_size: MiniPlayerLyricsSize::Medium,
            orientation: MiniPlayerOrientation::Landscape,
            expanded_orientation: MiniPlayerOrientation::Portrait,
            size: MiniPlayerSize::Standard,
            rounding: Rounding::Round,
        }
    }
}

/// The `appearance` block of `settings.json`. Fixed choices are stored by id, removed variant
/// falls back to the default instead of failing the parse.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Appearance {
    theme: String,
    adaptive_theme: bool,
    ambient: bool,
    ambient_motion: bool,
    visualizer: bool,
    visualizer_style: String,
    /// Whether the visualizer draws the track at its own level rather than at the volume.
    visualizer_absolute: bool,
    visualizer_screens: VisualizerScreens,
    player_bar_layout: String,
    /// When the player bar floats as an island, by its id. See `PlayerBarIsland`.
    player_bar_island: String,
    /// Whether the island stands in the middle of the page between the sidebars rather than in
    /// the middle of the window.
    player_bar_island_page: bool,
    player_bar_transparent: bool,
    /// Whether the player bar's right clock counts down what is left of the track instead of
    /// showing its length.
    player_bar_time_left: bool,
    mini_player_ambient: bool,
    mini_player_always_on_top: bool,
    mini_player_minimize_main: bool,
    mini_player_pin_button: bool,
    mini_player_lyrics_button: bool,
    mini_player_queue_button: bool,
    mini_player_shuffle: bool,
    mini_player_repeat: bool,
    mini_player_volume: bool,
    mini_player_lyrics_mode: String,
    mini_player_lyrics_blur: bool,
    mini_player_lyrics_karaoke: bool,
    mini_player_lyrics_size: String,
    mini_player_orientation: String,
    mini_player_expanded_orientation: String,
    mini_player_size: String,
    mini_player_rounding: String,
    icons: String,
    rounding: String,
    /// How tall table rows stand, by its id. See `RowSize`.
    row_size: String,
    /// How wide pages stretch on a wide window, by its id. See `PageWidth`.
    page_width: String,
    /// Whether the app paints its frosted treatments. The key kept its old name, which stood
    /// for a blurred desktop behind the window, so a stored preference carries over.
    blur: bool,
    /// Whether a see-through window asks the platform to blur the desktop behind it.
    blur_window: bool,
    font_size: f32,
    transparent: bool,
    transparency: f32,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    server_side_decorations: bool,
    /// The window's own corner rounding, independent of `rounding` (the UI element radius).
    /// On Windows this maps onto DWM's two fixed presets and on macOS onto the toolbar styles
    /// AppKit sizes its corners by. On Linux/FreeBSD it only has an effect with client-side
    /// decorations, since server-side ones are the compositor's call.
    #[cfg(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "macos"
    ))]
    window_rounding: String,
    window_controls: bool,
    /// Whether the window controls Sonora draws are colored dots. Set only in settings.json.
    #[cfg(not(target_os = "macos"))]
    traffic_light_controls: bool,
    /// Whether the dots swap minimize and maximize, so they keep the order of the plain controls
    /// with close at the outer edge. Set only in settings.json.
    #[cfg(not(target_os = "macos"))]
    traffic_light_reversed: bool,
    controls_on_left: bool,
    reduce_motion: String,
    motion_pace: String,
    battery_saver: String,
    theme_overrides: ThemeOverrides,
    fullscreen_controls_autohide: String,
    os_fullscreen: bool,
}

/// Which watched sources may have changed in one filesystem event.
#[derive(Clone, Copy, Default)]
struct FileChanges {
    settings: bool,
    themes: bool,
}

impl FileChanges {
    const ALL: Self = Self {
        settings: true,
        themes: true,
    };

    fn merge(&mut self, other: Self) {
        self.settings |= other.settings;
        self.themes |= other.themes;
    }

    fn any(self) -> bool {
        self.settings || self.themes
    }
}

/// The result of trying to reload `settings.json`.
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

impl Default for Values {
    fn default() -> Self {
        Self {
            provider: None,
            normalisation: false,
            gapless: true,
            sponsorblock: false,
            keep_tracks: true,
            offline_mode: false,
            cache_gb: crate::vault::CACHE_GB,
            equalizer: false,
            equalizer_bands: Vec::new(),
            equalizer_profiles: Vec::new(),
            equalizer_profile: 0,
            equalizer_rules: Vec::new(),
            equalizer_advanced: false,
            equalizer_bass: 0.,
            equalizer_treble: 0.,
            spotify_connect: true,
            spotify_connect_name: ConnectName::Both,
            spotify_connect_custom_name: String::new(),
            sessions_button: true,
            sessions_official: true,
            sessions_server: String::new(),
            discord_presence: false,
            discord_name: DiscordName::Sonora,
            discord_show_paused: false,
            discord_badge: false,
            discord_without_details: false,
            discord_hide_on_connect: false,
            discord_sonora_button: true,
            discord_provider_button: true,
            artwork_for_local_files: true,
            discord_upload_covers: true,
            lyrics_for_local_files: true,
            output_device: None,
            output_rate: None,
            output_buffer: None,
            output_match_rate: false,
            subsonic_format: None,
            subsonic_bitrate: None,
            stream_quality: Quality::default().id().to_owned(),
            local_lyrics_offered: false,
            subsonic_lyrics_offered: false,
            jellyfin_lyrics_offered: false,
            lyrics_enabled: true,
            plex_lyrics_offered: false,
            lyrics_provider_priority: lyrics_priority(&[]),
            // Kugou and NetEase, the last two, start switched off.
            lyrics_providers: LYRICS_SOURCES[..8]
                .iter()
                .map(|name| name.to_string())
                .collect(),
            lyrics_prefer_word_synced: true,
            karaoke_lyrics: true,
            blur_lyrics: true,
            scroll_plain_lyrics: true,
            romanized_lyrics: true,
            panel_lyrics_scale: DEFAULT_LYRICS_SCALE,
            fullscreen_lyrics_scale: DEFAULT_LYRICS_SCALE,
            romanization_scripts: RomanizationScripts::default(),
            adaptive_menu: false,
            check_updates: cfg!(target_os = "windows") || updates_itself(),
            auto_update: true,
            update_channel: String::new(),
            close_to_tray: true,
            tray_icon: true,
            stay_awake: true,
            now_playing_on_file_open: true,
            taskbar_progress: true,
            language: i18n::AUTO.to_owned(),
            font: system_font(),
            startup: DEFAULT_STARTUP.to_owned(),
            local_folders: Vec::new(),
            hidden_nav: Vec::new(),
            added_nav: Vec::new(),
            silenced_requirements: Vec::new(),
            legacy_scrobbling: BTreeMap::new(),
            scrobbling_off: BTreeSet::new(),
            unscrobbled: BTreeSet::new(),
            keybinds: BTreeMap::new(),
            appearance: Appearance::default(),
        }
    }
}

impl Values {
    /// The values as they are used, with whatever a hand edit or an older Sonora left settled.
    fn settled(mut self) -> Self {
        self.settle_equalizer();
        self.settle_island();
        self
    }

    /// Turns the Island layout of nightly builds into the Minimal layout it drew, floating
    /// whenever it fits as that layout did.
    // TODO(0.52.0): remove once no nightly settings name the island layout.
    fn settle_island(&mut self) {
        let appearance = &mut self.appearance;
        if appearance.player_bar_layout == "island" {
            appearance.player_bar_layout = PlayerBarLayout::Minimal.id().to_owned();
            appearance.player_bar_island = PlayerBarIsland::Fits.id().to_owned();
        }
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
/// while running, so saving them never rewrites `settings.json`.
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
    shuffle: bool,
    repeat: Repeat,
    radio: bool,
    provider: String,
    tables: HashMap<String, Layout>,
    sorting: HashMap<String, Option<Sorting>>,
    filters: HashMap<String, HashMap<String, FilterValue>>,
    views: HashMap<String, Mode>,
    pinned: Vec<Held>,
    sidebar_pinned_open: bool,
    sidebar_full_library: bool,
    sidebar_pin_sort: String,
    sidebar_pin_reversed: bool,
    resume: Option<Resume>,
    window: Option<Frame>,
    mini_player_origin: Option<(f32, f32)>,
    system_theme: String,
    /// The variant last chosen in each theme family, by family id.
    theme_variants: HashMap<String, String>,
    /// The search results the listener chose, newest first, without repeats.
    picks: Vec<Picked>,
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
            repeat: Repeat::Off,
            radio: true,
            provider: "spotify".to_owned(),
            tables: HashMap::new(),
            sorting: HashMap::new(),
            filters: HashMap::new(),
            views: HashMap::new(),
            pinned: Vec::new(),
            sidebar_pinned_open: false,
            sidebar_full_library: false,
            sidebar_pin_sort: String::new(),
            sidebar_pin_reversed: false,
            resume: None,
            window: None,
            mini_player_origin: None,
            system_theme: ThemeKind::Dark.id().to_owned(),
            theme_variants: HashMap::new(),
            picks: Vec::new(),
        }
    }
}

/// The `runtime` row of the `app_state` table: one JSON blob, replaced whole on every save.
/// Every call goes through one kept connection, because playback saves every few seconds and
/// opening the database again parses its whole schema each time. A save is staged on the UI
/// thread and written by [`StateStore::write_staged`] from any thread, and only the newest staged
/// value is ever written.
struct StateStore {
    database: Database,
    /// Held for the whole of a write, so two writers never interleave.
    connection: Mutex<Option<rusqlite::Connection>>,
    /// The newest encoded state that no writer has taken yet.
    staged: Mutex<Option<String>>,
}

impl StateStore {
    fn new(database: Database) -> Self {
        Self {
            database,
            connection: Mutex::new(None),
            staged: Mutex::new(None),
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

    fn load(&self) -> Result<Option<StateValues>> {
        let encoded: Option<String> = self.with(|connection| {
            connection
                .query_row(
                    "SELECT value FROM app_state WHERE key = 'runtime'",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .context("cannot read app state")
        })?;
        encoded
            .map(|encoded| serde_json::from_str(&encoded).context("cannot decode app state"))
            .transpose()
    }

    /// Encodes `state` as the next value to write, replacing one no writer has taken yet.
    fn stage(&self, state: &StateValues) -> Result<()> {
        let encoded = serde_json::to_string(state).context("cannot encode app state")?;
        *lock(&self.staged) = Some(encoded);
        Ok(())
    }

    /// Writes the staged value, if any is left. It blocks on disk, and on a write already under
    /// way, so the UI thread calls it only on quit. The value is taken while the connection is
    /// held, so an older value can never land after a newer one. A failed write keeps its value
    /// staged unless a newer one arrived meanwhile.
    fn write_staged(&self) -> Result<()> {
        self.with(|connection| {
            let Some(encoded) = lock(&self.staged).take() else {
                return Ok(());
            };
            let written = connection.execute(
                "INSERT INTO app_state (key, value) VALUES ('runtime', ?)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![encoded],
            );
            if written.is_err() {
                lock(&self.staged).get_or_insert(encoded);
            }
            written.context("cannot save app state")?;
            Ok(())
        })
    }

    #[cfg(test)]
    fn save(&self, state: &StateValues) -> Result<()> {
        self.stage(state)?;
        self.write_staged()
    }
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: "dark".to_owned(),
            adaptive_theme: false,
            ambient: true,
            ambient_motion: true,
            visualizer: true,
            visualizer_style: ui::VisualizerStyle::default().id().to_owned(),
            visualizer_absolute: false,
            visualizer_screens: VisualizerScreens::default(),
            player_bar_layout: PlayerBarLayout::default().id().to_owned(),
            player_bar_island: PlayerBarIsland::default().id().to_owned(),
            player_bar_island_page: true,
            player_bar_transparent: true,
            player_bar_time_left: false,
            mini_player_ambient: true,
            mini_player_always_on_top: true,
            mini_player_minimize_main: false,
            mini_player_pin_button: true,
            mini_player_lyrics_button: true,
            mini_player_queue_button: true,
            mini_player_shuffle: false,
            mini_player_repeat: false,
            mini_player_volume: true,
            mini_player_lyrics_mode: MiniPlayerLyricsMode::default().id().to_owned(),
            mini_player_lyrics_blur: true,
            mini_player_lyrics_karaoke: true,
            mini_player_lyrics_size: MiniPlayerLyricsSize::default().id().to_owned(),
            mini_player_orientation: MiniPlayerOrientation::default().id().to_owned(),
            mini_player_expanded_orientation: MiniPlayerOrientation::Portrait.id().to_owned(),
            mini_player_size: MiniPlayerSize::default().id().to_owned(),
            mini_player_rounding: Rounding::Round.id().to_owned(),
            icons: icons::BASE.to_owned(),
            rounding: Rounding::Rounded.id().to_owned(),
            row_size: RowSize::default().id().to_owned(),
            page_width: PageWidth::default().id().to_owned(),
            blur: true,
            blur_window: true,
            font_size: DEFAULT_FONT_SIZE,
            transparent: false,
            transparency: ui::BACKDROP_TRANSPARENCY,
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            server_side_decorations: true,
            #[cfg(target_os = "windows")]
            window_rounding: Rounding::Rounded.id().to_owned(),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            window_rounding: Rounding::Square.id().to_owned(),
            #[cfg(target_os = "macos")]
            window_rounding: Rounding::Subtle.id().to_owned(),
            window_controls: true,
            #[cfg(not(target_os = "macos"))]
            traffic_light_controls: false,
            #[cfg(not(target_os = "macos"))]
            traffic_light_reversed: false,
            controls_on_left: false,
            reduce_motion: Stillness::default().id().to_owned(),
            motion_pace: Pace::default().id().to_owned(),
            battery_saver: Saver::default().id().to_owned(),
            theme_overrides: ThemeOverrides::default(),
            fullscreen_controls_autohide: FullscreenControlsAutohide::Automatic.id().to_owned(),
            os_fullscreen: false,
        }
    }
}

/// Preferences from `settings.json` and runtime state from `state.sqlite`, each saved on its own
/// debounce. `broken` protects nonempty invalid JSON from being overwritten with defaults.
pub struct AppSettings {
    values: Values,
    state: StateValues,
    path: PathBuf,
    /// The theme files in the user's themes folder.
    themes: Vec<ThemeVariant>,
    /// The bundled themes and `themes`, grouped the way the Appearance page lists them.
    families: Vec<ThemeFamily>,
    store: Arc<StateStore>,
    save: Option<Task<()>>,
    save_state: Option<Task<()>>,
    /// Set from a runtime state change until the debounce stages it for writing.
    state_changed: bool,
    watch: Option<Subscription>,
    writable: bool,
    /// What `settings.json` held when it was last read or written, so the watcher can tell our
    /// own writes from another program's.
    disk: Option<Vec<u8>>,
    /// The line of the parse error while `settings.json` does not parse.
    broken: Option<usize>,
    /// The watch on the config folder. Dropping it ends the watch.
    watcher: Option<RecommendedWatcher>,
    reload: Option<Task<()>>,
    /// Set once a save gives up after its retries, so the failure toast shows once until a
    /// save lands again.
    failing: bool,
}

/// Emitted after settings reload or the selected custom palette changes.
/// Theme owners repaint because a reload never calls `Theme::set` itself.
pub struct Reloaded;

impl EventEmitter<Reloaded> for AppSettings {}

impl AppSettings {
    /// Loads from the standard config and data paths.
    pub fn load(database: Database) -> Self {
        Self::load_from(settings_path(), StateStore::new(database))
    }

    /// A missing or unreadable `state.sqlite` row yields the default runtime state.
    fn load_from(path: PathBuf, store: StateStore) -> Self {
        let (bytes, writable) = match fs::read(&path) {
            Ok(bytes) => (Some(bytes), true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (None, true),
            Err(error) => {
                log::warn!("settings: cannot read {}: {error}", path.display());
                (None, false)
            }
        };
        let parsed = bytes.map(|bytes| (serde_json::from_slice::<Values>(json(&bytes)), bytes));
        let parsed = parsed.map(|(values, bytes)| (values.map(offer_new_lyrics), bytes));
        let (values, writable, disk, broken) = match parsed {
            Some((Ok(values), bytes)) => (values.settled(), writable, Some(bytes), None),
            Some((Err(_), bytes)) if empty_settings(&bytes) => {
                let values = Values {
                    subsonic_lyrics_offered: true,
                    jellyfin_lyrics_offered: true,
                    plex_lyrics_offered: true,
                    ..Values::default()
                };
                (values.settled(), writable, Some(bytes), None)
            }
            Some((Err(error), _)) => {
                log::warn!("settings: cannot parse {}: {error}", path.display());
                (Values::default().settled(), false, None, Some(error.line()))
            }
            // The default provider list already has Subsonic, Jellyfin and Plex, so a fresh install
            // marks them offered and a user who turns one off does not get it back on the next launch.
            None => {
                let values = Values {
                    subsonic_lyrics_offered: true,
                    jellyfin_lyrics_offered: true,
                    plex_lyrics_offered: true,
                    ..Values::default()
                };
                (values.settled(), writable, None, None)
            }
        };

        let state = match store.load() {
            Ok(Some(saved)) => saved,
            Ok(None) => StateValues::default(),
            Err(error) => {
                log::warn!("settings: cannot load app state: {error:#}");
                StateValues::default()
            }
        };
        let themes = themes::load(&themes_path(&path), &[]).themes;
        let families = themes::catalog(&themes);

        Self {
            values,
            state,
            path,
            themes,
            families,
            store: Arc::new(store),
            save: None,
            save_state: None,
            state_changed: false,
            watch: None,
            writable,
            disk,
            broken,
            watcher: None,
            reload: None,
            failing: false,
        }
    }

    /// Tells the user that `settings.json` does not parse and that changes are not saved until
    /// it does. Does nothing while the file is fine.
    pub fn report_broken(&self, cx: &mut App) {
        if let Some(line) = self.broken {
            Toasts::about(
                Outcome::Failed,
                "toast-settings-broken",
                line.to_string(),
                cx,
            );
        }
    }

    pub fn volume(&self) -> f32 {
        self.state.volume.clamp(0., 1.)
    }

    pub fn normalisation(&self) -> bool {
        self.values.normalisation
    }

    pub fn gapless(&self) -> bool {
        self.values.gapless
    }

    pub fn sponsorblock(&self) -> bool {
        self.values.sponsorblock
    }

    pub fn keep_tracks(&self) -> bool {
        self.values.keep_tracks
    }

    /// The cache limit in gigabytes, held within the setting's bounds whatever a hand-edited
    /// settings file says.
    pub fn cache_gb(&self) -> u32 {
        let (low, high) = crate::vault::CACHE_GB_RANGE;
        self.values.cache_gb.clamp(low, high)
    }

    pub fn offline_mode(&self) -> bool {
        self.values.offline_mode
    }

    /// Whether Sonora shows up as a Spotify Connect device while a Spotify account is signed in.
    pub fn spotify_connect(&self) -> bool {
        self.values.spotify_connect
    }

    /// How Sonora is named in the device list of Spotify's apps.
    pub fn spotify_connect_name(&self) -> ConnectName {
        self.values.spotify_connect_name
    }

    /// The name Sonora goes by in that list when it is `ConnectName::Custom`.
    pub fn spotify_connect_custom_name(&self) -> &str {
        &self.values.spotify_connect_custom_name
    }

    /// Whether the player bar shows the Sessions button.
    pub fn sessions_button(&self) -> bool {
        self.values.sessions_button
    }

    /// Whether Sonora Sessions go through the official server.
    pub fn sessions_official(&self) -> bool {
        self.values.sessions_official
    }

    /// The address of the server to use instead of the official one, as typed.
    pub fn sessions_server(&self) -> &str {
        &self.values.sessions_server
    }

    /// Whether the playing track is published to a local Discord client.
    pub fn discord_presence(&self) -> bool {
        self.values.discord_presence
    }

    /// What the Discord status names itself after "listening to".
    pub fn discord_name(&self) -> DiscordName {
        self.values.discord_name
    }

    /// Whether the Discord status stays up while the track is paused.
    pub fn discord_show_paused(&self) -> bool {
        self.values.discord_show_paused
    }

    /// Whether the Discord status carries the badge of the provider the track came from.
    pub fn discord_badge(&self) -> bool {
        self.values.discord_badge
    }

    /// Whether the Discord status steps aside while Spotify Connect has playback, here or on
    /// another of the account's devices, for a listener who shows Spotify's own status instead.
    pub fn discord_hide_on_connect(&self) -> bool {
        self.values.discord_hide_on_connect
    }

    /// Whether the Discord status leaves the track out and only says that music is playing.
    pub fn discord_without_details(&self) -> bool {
        self.values.discord_without_details
    }

    /// Whether the Discord status carries a button that opens the Sonora project page.
    pub fn discord_sonora_button(&self) -> bool {
        self.values.discord_sonora_button
    }

    /// Whether the Discord status carries a button that opens the track on its provider.
    pub fn discord_provider_button(&self) -> bool {
        self.values.discord_provider_button
    }

    /// Whether a local file's artist and album may be sent to a public catalogue to find a cover
    /// for its Discord status. Streamed tracks are looked up regardless.
    pub fn artwork_for_local_files(&self) -> bool {
        self.values.artwork_for_local_files
    }

    /// Whether a cover no public catalogue has may be fetched from the provider and uploaded to
    /// a temporary public host, so the Discord status can show it. On unless the user turns it off.
    pub fn discord_upload_covers(&self) -> bool {
        self.values.discord_upload_covers
    }

    pub fn lyrics_for_local_files(&self) -> bool {
        self.values.lyrics_for_local_files
    }

    pub fn output_device(&self) -> Option<&str> {
        self.values.output_device.as_deref()
    }

    pub fn output_rate(&self) -> Option<u32> {
        self.values.output_rate
    }

    pub fn output_buffer(&self) -> Option<u32> {
        self.values.output_buffer
    }

    pub fn output_match_rate(&self) -> bool {
        self.values.output_match_rate
    }

    /// How a Subsonic server is asked to convert tracks. A format this build does not know reads
    /// as none.
    pub fn transcode(&self) -> Transcode {
        Transcode {
            codec: self
                .values
                .subsonic_format
                .as_deref()
                .and_then(Codec::from_id),
            bitrate: self.values.subsonic_bitrate,
        }
    }

    /// The stream level asked of a streaming service. A level this build does not know reads as
    /// the best.
    pub fn quality(&self) -> Quality {
        Quality::from_id(&self.values.stream_quality).unwrap_or_default()
    }

    pub fn lyrics_enabled(&self) -> bool {
        self.values.lyrics_enabled
    }

    pub fn lyrics_providers(&self) -> &[String] {
        &self.values.lyrics_providers
    }

    /// Every known lyrics source, the preferred one first, disabled ones included.
    pub fn lyrics_provider_priority(&self) -> Vec<String> {
        lyrics_priority(&self.values.lyrics_provider_priority)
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
        if !place_lyrics_provider(&mut order, &self.values.lyrics_providers, provider, gap) {
            return;
        }
        self.values.lyrics_provider_priority = order;
        self.schedule_save(cx);
    }

    /// Whether lyrics timed word by word are shown ahead of any others, whatever their source.
    pub fn lyrics_word_synced_first(&self) -> bool {
        self.values.lyrics_prefer_word_synced
    }

    pub fn lyrics_provider_enabled(&self, provider: &str) -> bool {
        self.values
            .lyrics_providers
            .iter()
            .any(|name| name == provider)
    }

    pub fn karaoke_lyrics(&self) -> bool {
        self.values.karaoke_lyrics
    }

    pub fn blur_lyrics(&self) -> bool {
        self.values.blur_lyrics
    }

    pub fn scroll_plain_lyrics(&self) -> bool {
        self.values.scroll_plain_lyrics
    }

    pub fn romanized_lyrics(&self) -> bool {
        self.values.romanized_lyrics
    }

    pub fn panel_lyrics_scale(&self) -> f32 {
        self.values
            .panel_lyrics_scale
            .clamp(ui::MIN_LYRICS_SCALE, ui::MAX_LYRICS_SCALE)
    }

    pub fn fullscreen_lyrics_scale(&self) -> f32 {
        self.values
            .fullscreen_lyrics_scale
            .clamp(ui::MIN_LYRICS_SCALE, ui::MAX_LYRICS_SCALE)
    }

    pub fn romanization_scripts(&self) -> RomanizationScripts {
        self.values.romanization_scripts
    }

    pub fn adaptive_menu(&self) -> bool {
        self.values.adaptive_menu
    }

    pub fn update_channel(&self) -> Channel {
        Channel::from_id(&self.values.update_channel)
    }

    pub fn check_updates(&self) -> bool {
        self.values.check_updates
    }

    pub fn auto_update(&self) -> bool {
        self.values.auto_update
    }

    pub fn close_to_tray(&self) -> bool {
        self.values.close_to_tray
    }

    pub fn tray_icon(&self) -> bool {
        self.values.tray_icon
    }

    /// Whether music keeps the system awake and, in fullscreen, the display.
    pub fn stay_awake(&self) -> bool {
        self.values.stay_awake
    }

    /// Whether a file opened from a file manager goes straight to the now playing view.
    pub fn now_playing_on_file_open(&self) -> bool {
        self.values.now_playing_on_file_open
    }

    /// Whether the Windows taskbar button fills with the track's progress while it plays.
    pub fn taskbar_progress(&self) -> bool {
        self.values.taskbar_progress
    }

    /// Whether plays from the provider with this slug are submitted to the linked scrobbling
    /// services. The provider itself hears about them either way.
    pub fn scrobbles(&self, provider: &str) -> bool {
        !self.values.unscrobbled.contains(provider)
    }

    /// Whether listens go to the scrobbling service with this slug once it is linked.
    pub fn scrobbling_on(&self, service: &str) -> bool {
        !self.values.scrobbling_off.contains(service)
    }

    /// The scrobbling accounts an older Sonora left in `settings.json`, keyed by service slug.
    // TODO(0.52.0): remove with `Values::legacy_scrobbling`.
    pub(crate) fn legacy_scrobbling(&self) -> &BTreeMap<String, LegacyScrobbler> {
        &self.values.legacy_scrobbling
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

    pub fn shuffle(&self) -> bool {
        self.state.shuffle
    }

    pub fn repeat(&self) -> Repeat {
        self.state.repeat
    }

    pub fn radio(&self) -> bool {
        self.state.radio
    }

    pub fn language(&self) -> &str {
        &self.values.language
    }

    pub fn font(&self) -> &str {
        &self.values.font
    }

    pub fn provider(&self) -> &str {
        self.values
            .provider
            .as_deref()
            .unwrap_or(&self.state.provider)
    }

    /// The provider explicitly selected for startup, or `None` to restore the last-used provider.
    pub fn startup_provider(&self) -> Option<&str> {
        self.values.provider.as_deref()
    }

    pub fn local_folders(&self) -> &[PathBuf] {
        &self.values.local_folders
    }

    pub fn startup(&self) -> &str {
        &self.values.startup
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

    /// The arrangement of the workspace's playback controls. Unknown saved ids use Classic, and
    /// so does Compact while the bar may float as an island, which is as low in every layout.
    /// Compact stays saved and comes back once the island is off.
    pub fn player_bar_layout(&self) -> PlayerBarLayout {
        match PlayerBarLayout::from_id(&self.values.appearance.player_bar_layout) {
            PlayerBarLayout::Compact if self.player_bar_island() != PlayerBarIsland::Off => {
                PlayerBarLayout::Classic
            }
            layout => layout,
        }
    }

    /// When the player bar floats as an island. Unknown saved ids keep the bar.
    pub fn player_bar_island(&self) -> PlayerBarIsland {
        PlayerBarIsland::from_id(&self.values.appearance.player_bar_island)
    }

    /// Whether the island stands in the middle of the page rather than of the window.
    pub fn player_bar_island_page(&self) -> bool {
        self.values.appearance.player_bar_island_page
    }

    /// Whether the listener asked for a see-through player bar. What the bar does is
    /// `player_bar_translucent`, which also needs the blur.
    pub fn player_bar_transparent(&self) -> bool {
        self.values.appearance.player_bar_transparent
    }

    /// Whether the player bar is drawn see-through with pages scrolling under it. It takes Blur
    /// UI as well, since without the blur the bar's text would sit on the bare page.
    pub fn player_bar_translucent(&self) -> bool {
        self.player_bar_transparent() && self.blur()
    }

    /// Whether the player bar shows the time left in the track where it would show its length.
    pub fn player_bar_time_left(&self) -> bool {
        self.values.appearance.player_bar_time_left
    }

    /// Reads the floating mini player preferences.
    pub fn mini_player(&self) -> MiniPlayerPrefs {
        let appearance = &self.values.appearance;
        MiniPlayerPrefs {
            ambient: appearance.mini_player_ambient,
            always_on_top: appearance.mini_player_always_on_top,
            minimize_main: appearance.mini_player_minimize_main,
            pin_button: appearance.mini_player_pin_button,
            lyrics_button: appearance.mini_player_lyrics_button,
            queue_button: appearance.mini_player_queue_button,
            shuffle_button: appearance.mini_player_shuffle,
            repeat_button: appearance.mini_player_repeat,
            volume_button: appearance.mini_player_volume,
            lyrics_mode: match self.lyrics_enabled() {
                true => MiniPlayerLyricsMode::from_id(&appearance.mini_player_lyrics_mode),
                false => MiniPlayerLyricsMode::Off,
            },
            lyrics_blur: appearance.mini_player_lyrics_blur,
            lyrics_karaoke: appearance.mini_player_lyrics_karaoke,
            lyrics_size: MiniPlayerLyricsSize::from_id(&appearance.mini_player_lyrics_size),
            orientation: MiniPlayerOrientation::from_id(&appearance.mini_player_orientation),
            expanded_orientation: MiniPlayerOrientation::from_id(
                &appearance.mini_player_expanded_orientation,
            ),
            size: MiniPlayerSize::from_id(&appearance.mini_player_size),
            rounding: Rounding::from_id(&appearance.mini_player_rounding),
        }
    }

    /// Last saved logical `(x, y)` origin of the floating mini player window.
    pub fn mini_player_origin(&self) -> Option<(f32, f32)> {
        self.state.mini_player_origin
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
        match self.values.appearance.visualizer {
            true => ui::VisualizerStyle::from_id(&self.values.appearance.visualizer_style),
            false => ui::VisualizerStyle::None,
        }
    }

    /// Whether the visualizer ignores Sonora's volume and draws the track at its own level.
    pub fn visualizer_absolute(&self) -> bool {
        self.values.appearance.visualizer_absolute
    }

    /// The views of the fullscreen player the visualizer is drawn in.
    pub fn visualizer_screens(&self) -> VisualizerScreens {
        self.values.appearance.visualizer_screens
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

    /// How wide pages stretch on a wide window. An unknown saved id reads as centred.
    pub fn page_width(&self) -> PageWidth {
        PageWidth::from_id(&self.values.appearance.page_width)
    }

    /// Whether the app paints its frosted treatments. See `ui::blurring`.
    pub fn blur(&self) -> bool {
        self.values.appearance.blur
    }

    pub fn blur_window(&self) -> bool {
        self.values.appearance.blur_window
    }

    /// Whether opening the fullscreen view also puts the window into OS fullscreen.
    pub fn os_fullscreen(&self) -> bool {
        self.values.appearance.os_fullscreen
    }

    pub fn stillness(&self) -> Stillness {
        Stillness::from_id(&self.values.appearance.reduce_motion)
    }

    pub fn pace(&self) -> Pace {
        Pace::from_id(&self.values.appearance.motion_pace)
    }

    pub fn saver(&self) -> Saver {
        Saver::from_id(&self.values.appearance.battery_saver)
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
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn server_side_decorations(&self) -> bool {
        self.values.appearance.server_side_decorations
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
        Rounding::from_id(&self.values.appearance.window_rounding)
    }

    pub fn window_controls(&self) -> bool {
        self.values.appearance.window_controls
    }

    #[cfg(not(target_os = "macos"))]
    pub fn traffic_light_controls(&self) -> bool {
        self.values.appearance.traffic_light_controls
    }

    /// Whether the traffic light controls swap minimize and maximize.
    #[cfg(not(target_os = "macos"))]
    pub fn traffic_light_reversed(&self) -> bool {
        self.values.appearance.traffic_light_reversed
    }

    pub fn controls_on_left(&self) -> bool {
        self.values.appearance.controls_on_left
    }

    pub fn font_size(&self) -> f32 {
        self.values
            .appearance
            .font_size
            .clamp(ui::MIN_FONT, ui::MAX_FONT)
    }

    pub fn transparent(&self) -> bool {
        self.values.appearance.transparent
    }

    pub fn transparency(&self) -> f32 {
        self.values
            .appearance
            .transparency
            .clamp(0., ui::MAX_TRANSPARENCY)
    }

    /// Combines the selected theme file with legacy overrides from `settings.json`.
    pub fn theme_overrides(&self) -> ThemeOverrides {
        let inline = &self.values.appearance.theme_overrides;
        self.theme_variant()
            .map(|(_, variant)| variant.overrides.clone().merged(inline))
            .unwrap_or_else(|| inline.clone())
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
        if self.values.local_folders == folders {
            return;
        }
        self.values.local_folders = folders;
        self.schedule_save(cx);
    }

    /// Persists playback's volume without invalidating views that observe preferences.
    /// Live volume changes are published by `Playback`, not by settings.
    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.state.volume = volume.clamp(0., 1.);
        self.save_state_quietly(cx);
    }

    pub fn set_normalisation(&mut self, normalisation: bool, cx: &mut Context<Self>) {
        self.values.normalisation = normalisation;
        self.schedule_save(cx);
    }

    pub fn set_gapless(&mut self, gapless: bool, cx: &mut Context<Self>) {
        self.values.gapless = gapless;
        self.schedule_save(cx);
    }

    pub fn set_sponsorblock(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.sponsorblock = enabled;
        self.schedule_save(cx);
    }

    pub fn set_keep_tracks(&mut self, keep_tracks: bool, cx: &mut Context<Self>) {
        self.values.keep_tracks = keep_tracks;
        self.schedule_save(cx);
    }

    pub fn set_offline_mode(&mut self, offline_mode: bool, cx: &mut Context<Self>) {
        self.values.offline_mode = offline_mode;
        self.schedule_save(cx);
    }

    pub fn set_cache_gb(&mut self, cache_gb: u32, cx: &mut Context<Self>) {
        self.values.cache_gb = cache_gb;
        self.schedule_save(cx);
    }

    pub fn set_spotify_connect(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.spotify_connect = enabled;
        self.schedule_save(cx);
    }

    pub fn set_spotify_connect_name(&mut self, name: ConnectName, cx: &mut Context<Self>) {
        self.values.spotify_connect_name = name;
        self.schedule_save(cx);
    }

    pub fn set_spotify_connect_custom_name(&mut self, name: String, cx: &mut Context<Self>) {
        if self.values.spotify_connect_custom_name == name {
            return;
        }
        self.values.spotify_connect_custom_name = name;
        self.schedule_save(cx);
    }

    pub fn set_sessions_button(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.values.sessions_button = shown;
        self.schedule_save(cx);
    }

    pub fn set_sessions_official(&mut self, official: bool, cx: &mut Context<Self>) {
        self.values.sessions_official = official;
        self.schedule_save(cx);
    }

    pub fn set_sessions_server(&mut self, server: String, cx: &mut Context<Self>) {
        if self.values.sessions_server == server {
            return;
        }
        self.values.sessions_server = server;
        self.schedule_save(cx);
    }

    pub fn set_discord_presence(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord_presence = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_name(&mut self, name: DiscordName, cx: &mut Context<Self>) {
        self.values.discord_name = name;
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
        self.values.discord_show_paused = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_badge(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord_badge = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_hide_on_connect(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord_hide_on_connect = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_without_details(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord_without_details = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_sonora_button(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord_sonora_button = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_provider_button(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord_provider_button = enabled;
        self.schedule_save(cx);
    }

    pub fn set_artwork_for_local_files(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.artwork_for_local_files = enabled;
        self.schedule_save(cx);
    }

    pub fn set_discord_upload_covers(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.discord_upload_covers = enabled;
        self.schedule_save(cx);
    }

    pub fn set_lyrics_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.lyrics_enabled = enabled;
        self.schedule_save(cx);
    }

    pub fn set_lyrics_for_local_files(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.values.lyrics_for_local_files = enabled;
        self.schedule_save(cx);
    }

    pub fn set_output_device(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.values.output_device = id;
        self.schedule_save(cx);
    }

    pub fn set_output_rate(&mut self, rate: Option<u32>, cx: &mut Context<Self>) {
        self.values.output_rate = rate;
        self.schedule_save(cx);
    }

    pub fn set_output_buffer(&mut self, frames: Option<u32>, cx: &mut Context<Self>) {
        self.values.output_buffer = frames;
        self.schedule_save(cx);
    }

    pub fn set_output_match_rate(&mut self, on: bool, cx: &mut Context<Self>) {
        self.values.output_match_rate = on;
        self.schedule_save(cx);
    }

    pub fn set_transcode(&mut self, transcode: Transcode, cx: &mut Context<Self>) {
        self.values.subsonic_format = transcode.codec.map(|codec| codec.id().to_owned());
        self.values.subsonic_bitrate = transcode.bitrate;
        self.schedule_save(cx);
    }

    pub fn set_quality(&mut self, quality: Quality, cx: &mut Context<Self>) {
        self.values.stream_quality = quality.id().to_owned();
        self.schedule_save(cx);
    }

    pub fn set_lyrics_provider(&mut self, provider: &str, enabled: bool, cx: &mut Context<Self>) {
        self.values.lyrics_providers.retain(|name| name != provider);
        if enabled {
            self.values.lyrics_providers.push(provider.to_owned());
        }
        self.values.lyrics_providers.sort();
        self.schedule_save(cx);
    }

    pub fn set_lyrics_word_synced_first(&mut self, first: bool, cx: &mut Context<Self>) {
        self.values.lyrics_prefer_word_synced = first;
        self.schedule_save(cx);
    }

    pub fn set_karaoke_lyrics(&mut self, karaoke: bool, cx: &mut Context<Self>) {
        self.values.karaoke_lyrics = karaoke;
        self.schedule_save(cx);
    }

    pub fn set_blur_lyrics(&mut self, blur: bool, cx: &mut Context<Self>) {
        self.values.blur_lyrics = blur;
        self.schedule_save(cx);
    }

    pub fn set_scroll_plain_lyrics(&mut self, scroll: bool, cx: &mut Context<Self>) {
        self.values.scroll_plain_lyrics = scroll;
        self.schedule_save(cx);
    }

    pub fn set_romanized_lyrics(&mut self, romanized: bool, cx: &mut Context<Self>) {
        self.values.romanized_lyrics = romanized;
        self.schedule_save(cx);
    }

    pub fn set_panel_lyrics_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        self.values.panel_lyrics_scale = scale.clamp(ui::MIN_LYRICS_SCALE, ui::MAX_LYRICS_SCALE);
        self.schedule_save(cx);
    }

    pub fn set_fullscreen_lyrics_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        self.values.fullscreen_lyrics_scale =
            scale.clamp(ui::MIN_LYRICS_SCALE, ui::MAX_LYRICS_SCALE);
        self.schedule_save(cx);
    }

    pub fn set_romanization_script(
        &mut self,
        writing_system: WritingSystem,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.values
            .romanization_scripts
            .set(writing_system, enabled);
        self.schedule_save(cx);
    }

    pub fn set_adaptive_menu(&mut self, adaptive_menu: bool, cx: &mut Context<Self>) {
        self.values.adaptive_menu = adaptive_menu;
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
        self.values.update_channel = channel.id().to_owned();
        self.schedule_save(cx);
    }

    pub fn set_check_updates(&mut self, check_updates: bool, cx: &mut Context<Self>) {
        self.values.check_updates = check_updates;
        self.schedule_save(cx);
    }

    pub fn set_auto_update(&mut self, auto_update: bool, cx: &mut Context<Self>) {
        self.values.auto_update = auto_update;
        self.schedule_save(cx);
    }

    pub fn set_close_to_tray(&mut self, close_to_tray: bool, cx: &mut Context<Self>) {
        self.values.close_to_tray = close_to_tray;
        self.schedule_save(cx);
    }

    pub fn set_tray_icon(&mut self, tray_icon: bool, cx: &mut Context<Self>) {
        self.values.tray_icon = tray_icon;
        self.schedule_save(cx);
    }

    pub fn set_stay_awake(&mut self, stay_awake: bool, cx: &mut Context<Self>) {
        self.values.stay_awake = stay_awake;
        self.schedule_save(cx);
    }

    pub fn set_now_playing_on_file_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.values.now_playing_on_file_open = open;
        self.schedule_save(cx);
    }

    pub fn set_taskbar_progress(&mut self, taskbar_progress: bool, cx: &mut Context<Self>) {
        self.values.taskbar_progress = taskbar_progress;
        self.schedule_save(cx);
    }

    pub fn set_scrobbles(&mut self, provider: &str, enabled: bool, cx: &mut Context<Self>) {
        match enabled {
            true => self.values.unscrobbled.remove(provider),
            false => self.values.unscrobbled.insert(provider.to_owned()),
        };
        self.schedule_save(cx);
    }

    /// Turns submissions to one scrobbling service on or off, leaving its link alone.
    pub fn set_scrobbling(&mut self, service: &str, enabled: bool, cx: &mut Context<Self>) {
        let changed = match enabled {
            true => self.values.scrobbling_off.remove(service),
            false => self.values.scrobbling_off.insert(service.to_owned()),
        };
        if changed {
            self.schedule_save(cx);
        }
    }

    /// Drops the legacy accounts that now live in the accounts folder, keeping the on switch of
    /// each. `moved` pairs a service slug with whether it was on.
    // TODO(0.52.0): remove with `Values::legacy_scrobbling`.
    pub(crate) fn forget_legacy_scrobbling(
        &mut self,
        moved: &[(String, bool)],
        cx: &mut Context<Self>,
    ) {
        if moved.is_empty() {
            return;
        }
        for (service, enabled) in moved {
            self.values.legacy_scrobbling.remove(service);
            if !enabled {
                self.values.scrobbling_off.insert(service.clone());
            }
        }
        self.schedule_save(cx);
    }

    pub fn table(&self, table: &str) -> Layout {
        self.state.tables.get(table).cloned().unwrap_or_default()
    }

    pub fn set_table(&mut self, table: &str, layout: Layout, cx: &mut Context<Self>) {
        if self.state.tables.get(table) == Some(&layout) {
            return;
        }
        self.state.tables.insert(table.to_owned(), layout);
        self.schedule_state_save(cx);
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

    pub fn resume(&self) -> Option<&Resume> {
        self.state.resume.as_ref()
    }

    /// Records where playback picks up on the next launch. See `carry` for what survives. Saves
    /// quietly, since only startup reads it and every queue edit and track change calls this.
    pub fn set_resume(&mut self, resume: Option<Resume>, cx: &mut Context<Self>) {
        let mut resume = resume;
        if let Some(next) = resume.as_mut() {
            carry(self.state.resume.as_ref(), next);
        }
        if self.state.resume == resume {
            return;
        }
        self.state.resume = resume;
        self.save_state_quietly(cx);
    }

    /// Saves quietly, since playback calls this on every position tick.
    pub fn set_resume_position(&mut self, position: f32, cx: &mut Context<Self>) {
        let Some(resume) = self.state.resume.as_mut() else {
            return;
        };
        if resume.position == position {
            return;
        }
        resume.position = position;
        self.save_state_quietly(cx);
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

    pub fn set_sidebar(&mut self, width: f32, open: bool, rail: bool, cx: &mut Context<Self>) {
        self.state.sidebar_width = width;
        self.state.sidebar_open = open;
        self.state.sidebar_rail = rail;
        self.schedule_state_save(cx);
    }

    pub fn set_sidebar_right_width(&mut self, width: f32, cx: &mut Context<Self>) {
        self.state.sidebar_right_width = width;
        self.schedule_state_save(cx);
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

    pub fn set_shuffle(&mut self, shuffle: bool, cx: &mut Context<Self>) {
        self.state.shuffle = shuffle;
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
        self.values.language = language.into();
        i18n::set(i18n::resolve(&self.values.language));
        cx.refresh_windows();
        self.schedule_save(cx);
    }

    pub fn set_font(&mut self, font: impl Into<String>, cx: &mut Context<Self>) {
        let font = font.into();
        if self.values.font == font {
            return;
        }
        self.values.font = font;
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

    pub fn nav_shown(&self, entry: &str) -> bool {
        !self.values.hidden_nav.iter().any(|hidden| hidden == entry)
    }

    pub fn set_nav_shown(&mut self, entry: &str, shown: bool, cx: &mut Context<Self>) {
        if self.nav_shown(entry) == shown {
            return;
        }
        match shown {
            true => self.values.hidden_nav.retain(|hidden| hidden != entry),
            false => self.values.hidden_nav.push(entry.to_owned()),
        }
        self.schedule_save(cx);
    }

    /// Whether the user added the optional sidebar row `entry`. None is added on a first run.
    pub fn nav_added(&self, entry: &str) -> bool {
        self.values.added_nav.iter().any(|added| added == entry)
    }

    pub fn set_nav_added(&mut self, entry: &str, added: bool, cx: &mut Context<Self>) {
        if self.nav_added(entry) == added {
            return;
        }
        match added {
            true => self.values.added_nav.push(entry.to_owned()),
            false => self.values.added_nav.retain(|known| known != entry),
        }
        self.schedule_save(cx);
    }

    pub fn requirement_silenced(&self, slug: &str) -> bool {
        self.values
            .silenced_requirements
            .iter()
            .any(|silenced| silenced == slug)
    }

    pub fn silence_requirement(&mut self, slug: &str, cx: &mut Context<Self>) {
        if self.requirement_silenced(slug) {
            return;
        }
        self.values.silenced_requirements.push(slug.to_owned());
        self.schedule_save(cx);
    }

    pub fn set_startup(&mut self, screen: impl Into<String>, cx: &mut Context<Self>) {
        let screen = screen.into();
        if self.values.startup == screen {
            return;
        }
        self.values.startup = screen;
        self.schedule_save(cx);
    }

    pub fn set_provider(&mut self, provider: impl Into<String>, cx: &mut Context<Self>) {
        let provider = provider.into();
        if self.state.provider == provider {
            return;
        }
        self.state.provider = provider;
        self.schedule_state_save(cx);
    }

    /// Selects a provider for startup, or clears the preference to restore the last-used provider.
    pub fn set_startup_provider(&mut self, provider: Option<&str>, cx: &mut Context<Self>) {
        let provider = provider.map(str::to_owned);
        if self.values.provider == provider {
            return;
        }
        self.values.provider = provider;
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

    pub fn set_ambient(&mut self, ambient: bool, cx: &mut Context<Self>) {
        self.values.appearance.ambient = ambient;
        self.schedule_save(cx);
    }

    /// Applies a player bar layout immediately and saves it in the appearance preferences.
    pub fn set_player_bar_layout(&mut self, layout: PlayerBarLayout, cx: &mut Context<Self>) {
        self.values.appearance.player_bar_layout = layout.id().to_owned();
        self.schedule_save(cx);
    }

    /// Applies when the player bar floats as an island and saves it.
    pub fn set_player_bar_island(&mut self, island: PlayerBarIsland, cx: &mut Context<Self>) {
        self.values.appearance.player_bar_island = island.id().to_owned();
        self.schedule_save(cx);
    }

    pub fn set_player_bar_island_page(&mut self, page: bool, cx: &mut Context<Self>) {
        self.values.appearance.player_bar_island_page = page;
        self.schedule_save(cx);
    }

    /// Lets the page scroll under the player bar, or restores the solid bar below the page.
    pub fn set_player_bar_transparent(&mut self, transparent: bool, cx: &mut Context<Self>) {
        self.values.appearance.player_bar_transparent = transparent;
        self.schedule_save(cx);
    }

    pub fn set_player_bar_time_left(&mut self, time_left: bool, cx: &mut Context<Self>) {
        self.values.appearance.player_bar_time_left = time_left;
        self.schedule_save(cx);
    }

    /// Toggles the cover-sampled ambient background on the floating mini player.
    pub fn set_mini_player_ambient(&mut self, ambient: bool, cx: &mut Context<Self>) {
        self.values.appearance.mini_player_ambient = ambient;
        self.schedule_save(cx);
    }

    /// Toggles keeping the floating mini player above other windows.
    pub fn set_mini_player_always_on_top(&mut self, always_on_top: bool, cx: &mut Context<Self>) {
        self.values.appearance.mini_player_always_on_top = always_on_top;
        self.schedule_save(cx);
    }

    /// Toggles minimizing the main window when the mini player opens.
    pub fn set_mini_player_minimize_main(&mut self, minimize: bool, cx: &mut Context<Self>) {
        self.values.appearance.mini_player_minimize_main = minimize;
        self.schedule_save(cx);
    }

    /// Toggles the always-on-top pin button in the mini player header.
    pub fn set_mini_player_pin_button(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.values.appearance.mini_player_pin_button = shown;
        self.schedule_save(cx);
    }

    /// Toggles the lyrics button in the mini player.
    pub fn set_mini_player_lyrics_button(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.values.appearance.mini_player_lyrics_button = shown;
        self.schedule_save(cx);
    }

    /// Toggles the queue button in the mini player.
    pub fn set_mini_player_queue_button(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.values.appearance.mini_player_queue_button = shown;
        self.schedule_save(cx);
    }

    /// Toggles the shuffle button in the mini player transport row.
    pub fn set_mini_player_shuffle(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.values.appearance.mini_player_shuffle = shown;
        self.schedule_save(cx);
    }

    /// Toggles the repeat button in the mini player transport row.
    pub fn set_mini_player_repeat(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.values.appearance.mini_player_repeat = shown;
        self.schedule_save(cx);
    }

    /// Toggles the hover-expanding volume button in the mini player transport row.
    pub fn set_mini_player_volume(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.values.appearance.mini_player_volume = shown;
        self.schedule_save(cx);
    }

    /// Sets the card orientation preset of the floating mini player.
    pub fn set_mini_player_orientation(
        &mut self,
        orientation: MiniPlayerOrientation,
        cx: &mut Context<Self>,
    ) {
        self.values.appearance.mini_player_orientation = orientation.id().to_owned();
        self.schedule_save(cx);
    }

    /// Sets the orientation preset used when lyrics or queue are expanded in the mini player.
    pub fn set_mini_player_expanded_orientation(
        &mut self,
        orientation: MiniPlayerOrientation,
        cx: &mut Context<Self>,
    ) {
        self.values.appearance.mini_player_expanded_orientation = orientation.id().to_owned();
        self.schedule_save(cx);
    }

    /// Sets the lyrics presentation mode in the floating mini player.
    pub fn set_mini_player_lyrics_mode(
        &mut self,
        mode: MiniPlayerLyricsMode,
        cx: &mut Context<Self>,
    ) {
        self.values.appearance.mini_player_lyrics_mode = mode.id().to_owned();
        self.schedule_save(cx);
    }

    /// Toggles blurring inactive lyric lines in the immersive mini player.
    pub fn set_mini_player_lyrics_blur(&mut self, blur: bool, cx: &mut Context<Self>) {
        self.values.appearance.mini_player_lyrics_blur = blur;
        self.schedule_save(cx);
    }

    /// Toggles word-by-word karaoke sweep in the immersive mini player.
    pub fn set_mini_player_lyrics_karaoke(&mut self, karaoke: bool, cx: &mut Context<Self>) {
        self.values.appearance.mini_player_lyrics_karaoke = karaoke;
        self.schedule_save(cx);
    }

    /// Sets the lyric text scale preset in the floating mini player.
    pub fn set_mini_player_lyrics_size(
        &mut self,
        size: MiniPlayerLyricsSize,
        cx: &mut Context<Self>,
    ) {
        self.values.appearance.mini_player_lyrics_size = size.id().to_owned();
        self.schedule_save(cx);
    }

    /// Sets the size preset of the floating mini player.
    pub fn set_mini_player_size(&mut self, size: MiniPlayerSize, cx: &mut Context<Self>) {
        self.values.appearance.mini_player_size = size.id().to_owned();
        self.schedule_save(cx);
    }

    /// Sets the corner rounding preset of the floating mini player.
    pub fn set_mini_player_rounding(&mut self, rounding: Rounding, cx: &mut Context<Self>) {
        self.values.appearance.mini_player_rounding = rounding.id().to_owned();
        self.schedule_save(cx);
    }

    /// Persists the mini player window origin into runtime state without rewriting `settings.json`.
    pub fn set_mini_player_origin(&mut self, origin: Option<(f32, f32)>, cx: &mut Context<Self>) {
        if self.state.mini_player_origin == origin {
            return;
        }
        self.state.mini_player_origin = origin;
        self.save_state_quietly(cx);
    }

    pub fn set_ambient_motion(&mut self, motion: bool, cx: &mut Context<Self>) {
        self.values.appearance.ambient_motion = motion;
        self.schedule_save(cx);
    }

    /// Picking a style turns the visualizer on; picking `None` turns it off and leaves the style
    /// behind it alone, so the old choice comes back with it.
    pub fn set_visualizer_style(&mut self, style: ui::VisualizerStyle, cx: &mut Context<Self>) {
        self.values.appearance.visualizer = style.shown();
        if style.shown() {
            self.values.appearance.visualizer_style = style.id().to_owned();
        }
        self.schedule_save(cx);
    }

    pub fn set_visualizer_absolute(&mut self, absolute: bool, cx: &mut Context<Self>) {
        self.values.appearance.visualizer_absolute = absolute;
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
        self.values.appearance.visualizer_screens.set(panel, shown);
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
        self.values.appearance.blur_window = blur;
        self.schedule_save(cx);
    }

    pub fn set_os_fullscreen(&mut self, value: bool, cx: &mut Context<Self>) {
        self.values.appearance.os_fullscreen = value;
        self.schedule_save(cx);
    }

    pub fn set_stillness(&mut self, stillness: Stillness, cx: &mut Context<Self>) {
        if self.stillness() == stillness {
            return;
        }
        self.values.appearance.reduce_motion = stillness.id().to_owned();
        ui::motion::apply(stillness, self.pace(), cx);
        self.schedule_save(cx);
    }

    pub fn set_pace(&mut self, pace: Pace, cx: &mut Context<Self>) {
        if self.pace() == pace {
            return;
        }
        self.values.appearance.motion_pace = pace.id().to_owned();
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

    pub fn set_saver(&mut self, saver: Saver, cx: &mut Context<Self>) {
        if self.saver() == saver {
            return;
        }
        self.values.appearance.battery_saver = saver.id().to_owned();
        self.schedule_save(cx);
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn set_server_side_decorations(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.values.appearance.server_side_decorations = shown;
        self.schedule_save(cx);
    }

    #[cfg(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "macos"
    ))]
    pub fn set_window_rounding(&mut self, rounding: Rounding, cx: &mut Context<Self>) {
        self.values.appearance.window_rounding = rounding.id().to_owned();
        self.schedule_save(cx);
    }

    pub fn set_window_controls(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.values.appearance.window_controls = shown;
        self.schedule_save(cx);
    }

    pub fn set_controls_on_left(&mut self, left: bool, cx: &mut Context<Self>) {
        self.values.appearance.controls_on_left = left;
        self.schedule_save(cx);
    }

    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.values.appearance.font_size = size.clamp(ui::MIN_FONT, ui::MAX_FONT);
        self.schedule_save(cx);
    }

    pub fn reset_font_size(&mut self, cx: &mut Context<Self>) {
        self.set_font_size(DEFAULT_FONT_SIZE, cx);
    }

    pub fn set_transparent(&mut self, transparent: bool, cx: &mut Context<Self>) {
        self.values.appearance.transparent = transparent;
        self.schedule_save(cx);
    }

    pub fn set_transparency(&mut self, transparency: f32, cx: &mut Context<Self>) {
        self.values.appearance.transparency = transparency.clamp(0., ui::MAX_TRANSPARENCY);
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

    /// Wakes observers and debounces a `settings.json` write.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.save_quietly(cx);
    }

    /// Debounces a `settings.json` write. Replacing the task restarts the delay.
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
        if let Err(error) = self.store.stage(&self.state) {
            log::error!("settings: cannot save app state: {error:#}");
        }
        self.store.clone()
    }

    /// Writes any runtime state not yet on disk before the app exits, waiting for a write
    /// already under way.
    pub fn save_state_on_quit(&mut self, cx: &mut Context<Self>) {
        cx.on_app_quit(|this, _| {
            this.save_state = None;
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

    /// Tells the user that `settings.json` could not be written, once per run of failed saves.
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

    /// Writes `settings.json` now, or logs why it cannot. A save skipped because another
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

        let bytes = match serde_json::to_vec_pretty(&self.values) {
            Ok(bytes) => bytes,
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
                .is_some_and(|current| overrides(current, &bytes))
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

    /// Watches the config and themes folders for changes made by another program.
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
                    let changed =
                        changed_files(&event, &settings_paths, &theme_roots, case_insensitive);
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
                loop {
                    let delay = cx.background_executor().timer(RELOAD_DELAY);
                    tokio::pin!(delay);
                    tokio::select! {
                        biased;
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
        trigger.send(FileChanges::ALL).ok();
    }

    /// Reloads changed sources together so a theme and its selection appear at once.
    fn reload_files(&mut self, changed: FileChanges, cx: &mut Context<Self>) -> FileChanges {
        let previous_theme = self.theme_overrides();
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
        let settings = match changed.settings {
            true => self.reload_settings(cx),
            false => SettingsReload::Unchanged,
        };
        let settings_changed = matches!(settings, SettingsReload::Changed);
        if settings_changed || previous_theme != self.theme_overrides() {
            cx.emit(Reloaded);
        }
        if themes_changed || settings_changed {
            cx.notify();
        }
        FileChanges {
            settings: matches!(settings, SettingsReload::Retry),
            themes: themes_retry,
        }
    }

    /// Accepts valid external settings, treats an empty file like a deletion, and protects
    /// nonempty broken files from app saves.
    fn reload_settings(&mut self, cx: &mut Context<Self>) -> SettingsReload {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let changed = self.disk.is_some() || self.broken.is_some();
                self.disk = None;
                self.writable = true;
                self.broken = None;
                if changed {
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
        if empty_settings(&bytes) {
            self.disk = Some(bytes);
            self.writable = true;
            self.broken = None;
            return SettingsReload::Unchanged;
        }
        let values = match serde_json::from_slice::<Values>(json(&bytes)) {
            Ok(values) => offer_new_lyrics(values).settled(),
            Err(error) => {
                log::warn!("settings: cannot parse {}: {error}", self.path.display());
                let newly_broken = self.broken != Some(error.line());
                self.writable = false;
                self.broken = Some(error.line());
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
        let (before, now) = (&previous.appearance, &self.values.appearance);
        if previous.language != self.values.language {
            i18n::set(i18n::resolve(&self.values.language));
        }
        if before.icons != now.icons {
            icons::set(&now.icons);
        }
        if before.reduce_motion != now.reduce_motion || before.motion_pace != now.motion_pace {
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

/// Whether reloading `current` from disk would replace the values that serialize to `ours`. A
/// file that does not parse is left to the broken-file toast, since the reload keeps our values.
fn overrides(current: &[u8], ours: &[u8]) -> bool {
    serde_json::from_slice::<Values>(json(current))
        .ok()
        .and_then(|theirs| serde_json::to_vec_pretty(&theirs).ok())
        .is_some_and(|theirs| theirs != ours)
}

/// The JSON in a file without the UTF-8 byte order mark that Notepad and PowerShell can put in
/// front of it on Windows, which serde_json rejects as an unexpected character.
fn json(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)
}

/// Whether a file contains no settings to protect, allowing a later preference change to save.
fn empty_settings(bytes: &[u8]) -> bool {
    json(bytes).iter().all(u8::is_ascii_whitespace)
}

/// A saved provider list replaces the default one, so each server source added since reaches
/// an existing user once.
fn offer_new_lyrics(mut values: Values) -> Values {
    let sources = [
        (&mut values.subsonic_lyrics_offered, "Subsonic"),
        (&mut values.jellyfin_lyrics_offered, "Jellyfin"),
        (&mut values.plex_lyrics_offered, "Plex"),
    ];
    for (offered, name) in sources {
        if !*offered {
            *offered = true;
            if !values.lyrics_providers.iter().any(|held| held == name) {
                values.lyrics_providers.push(name.to_owned());
            }
        }
    }
    values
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

/// Keeps the previous valid settings in `sonora.backup.json` before saving a new version.
/// Unchanged saves and empty or broken previous files leave the backup alone. The caller must
/// check that `previous` still matches the last contents it accepted from disk.
fn save_settings(path: &Path, bytes: &[u8], previous: Option<&[u8]>) -> Result<()> {
    if previous == Some(bytes) {
        return Ok(());
    }
    if let Some(previous) =
        previous.filter(|previous| serde_json::from_slice::<Values>(json(previous)).is_ok())
    {
        write_settings(
            &path.with_file_name("sonora.backup.json"),
            &without_scrobbling(previous),
        )
        .context("cannot back up settings")?;
    }
    write_settings(path, bytes)
}

/// Settings without the scrobbling accounts an older Sonora kept in them, so the backup of the
/// file they are moved out of does not keep a copy. Settings without them come back unchanged.
// TODO(0.52.0): remove with `Values::legacy_scrobbling` and back up `previous` as it is.
fn without_scrobbling(previous: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    let Ok(mut values) =
        serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(json(previous))
    else {
        return previous.into();
    };
    if values.remove("scrobbling").is_none() {
        return previous.into();
    }
    serde_json::to_vec_pretty(&values).map_or_else(|_| previous.into(), Into::into)
}

/// Replaces settings with a synced file beside the destination, so an interrupted save leaves
/// the previous contents intact. Symlinks keep pointing to their target. On unix only the owner
/// may read it, since an older Sonora kept scrobbling keys in it.
fn write_settings(path: &Path, bytes: &[u8]) -> Result<()> {
    let path = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            fs::canonicalize(path).context("cannot resolve settings symlink")?
        }
        Ok(_) => path.to_owned(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => path.to_owned(),
        Err(error) => return Err(error).context("cannot inspect settings file"),
    };
    let parent = path.parent().context("cannot find settings directory")?;
    match fs::metadata(&path) {
        Ok(metadata) => anyhow::ensure!(
            !metadata.permissions().readonly(),
            "cannot write read-only settings file"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("cannot read settings permissions"),
    }
    let mut temporary = tempfile::Builder::new()
        .prefix(".settings-")
        .tempfile_in(parent)
        .context("cannot create temporary settings file")?;
    temporary
        .write_all(bytes)
        .context("cannot write temporary settings file")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))
            .context("cannot restrict settings permissions")?;
    }
    temporary
        .as_file()
        .sync_all()
        .context("cannot sync temporary settings file")?;
    temporary
        .persist(&path)
        .map_err(|error| error.error)
        .context("cannot replace settings file")?;
    #[cfg(unix)]
    if let Err(error) = fs::File::open(parent).and_then(|folder| folder.sync_all()) {
        log::debug!("settings: cannot sync {}: {error}", parent.display());
    }
    Ok(())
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
        .join("settings.json")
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

/// Carries the position over from the previous record while the same track is current on the
/// same provider.
fn carry(previous: Option<&Resume>, next: &mut Resume) {
    let playing = |resume: &Resume| resume.current.as_ref().map(|stub| stub.id.clone());
    let same = previous.filter(|old| old.provider == next.provider);
    next.position = same
        .filter(|old| playing(old) == playing(next))
        .map_or(0., |old| old.position);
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

/// The saved source order with every source it does not know put in, each right after the nearest
/// source before it in the default order, or last when the list has none of those. A source added
/// since a list was saved then ranks where a fresh install has it.
fn lyrics_priority(saved: &[String]) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    for name in saved.iter().map(String::as_str) {
        if LYRICS_SOURCES.contains(&name) && !order.iter().any(|held| held == name) {
            order.push(name.to_owned());
        }
    }
    for (index, name) in LYRICS_SOURCES.iter().enumerate() {
        if order.iter().any(|held| held == name) {
            continue;
        }
        let after = LYRICS_SOURCES[..index]
            .iter()
            .rev()
            .find_map(|before| order.iter().position(|held| held == before));
        order.insert(after.map_or(order.len(), |at| at + 1), (*name).to_owned());
    }
    order
}

/// The positions in `order` that hold an enabled source.
fn enabled_slots(order: &[String], enabled: &[String]) -> Vec<usize> {
    (0..order.len())
        .filter(|index| enabled.contains(&order[*index]))
        .collect()
}

/// Moves `provider` into a gap between the enabled sources and writes them back into the slots
/// they held, so disabled sources stay where they were. Returns whether anything moved.
fn place_lyrics_provider(
    order: &mut [String],
    enabled: &[String],
    provider: &str,
    gap: usize,
) -> bool {
    let slots = enabled_slots(order, enabled);
    let mut visible: Vec<String> = slots.iter().map(|index| order[*index].clone()).collect();
    let Some(from) = visible.iter().position(|name| name == provider) else {
        return false;
    };
    let to = match gap > from {
        true => gap - 1,
        false => gap,
    };
    if to == from || to >= visible.len() {
        return false;
    }
    let moved = visible.remove(from);
    visible.insert(to, moved);
    for (index, name) in slots.into_iter().zip(visible) {
        order[index] = name;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::Stub;
    use ui::PinKind;

    #[test]
    fn taskbar_progress_defaults_on_and_loads_off_from_settings_json_after_a_restart() {
        let values: Values = serde_json::from_str("{}").unwrap();
        assert!(values.taskbar_progress);

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, r#"{"taskbar_progress": false}"#).unwrap();
        let store = StateStore::new(Database::at(root.path().join("state.sqlite")));
        let settings = AppSettings::load_from(path, store);
        assert!(!settings.taskbar_progress());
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
        let settings = AppSettings::load_from(root.path().join("settings.json"), store);
        assert_eq!(settings.page_width(), PageWidth::Centered);
    }

    #[test]
    fn page_width_wide_loads_from_settings_json_and_unknown_ids_read_as_centered() {
        assert_eq!(PageWidth::from_id("wide"), PageWidth::Wide);
        assert_eq!(PageWidth::from_id("bogus"), PageWidth::Centered);

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, r#"{"appearance": {"page_width": "wide"}}"#).unwrap();
        let store = StateStore::new(Database::at(root.path().join("state.sqlite")));
        let settings = AppSettings::load_from(path, store);
        assert_eq!(settings.page_width(), PageWidth::Wide);
    }

    #[test]
    fn page_width_survives_a_restart() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, r#"{"appearance": {"page_width": "wide"}}"#).unwrap();
        let store = StateStore::new(Database::at(root.path().join("state.sqlite")));
        let before = AppSettings::load_from(path.clone(), store);
        assert_eq!(before.page_width(), PageWidth::Wide);

        // Write what a save would write, then load again as a fresh launch does.
        let saved = serde_json::to_vec(&before.values).unwrap();
        fs::write(&path, saved).unwrap();
        let store = StateStore::new(Database::at(root.path().join("state.sqlite")));
        let after = AppSettings::load_from(path, store);
        assert_eq!(after.page_width(), PageWidth::Wide);
    }

    #[test]
    fn lyrics_priority_defaults_and_round_trips_independently_of_enablement() {
        let mut values: Values = serde_json::from_str("{}").unwrap();
        assert_eq!(
            values.lyrics_provider_priority,
            [
                LOCAL,
                "Subsonic",
                "Jellyfin",
                "Plex",
                "Spotify",
                "YouTube Music",
                "Apple Music",
                "LrcLib",
                "Kugou",
                "NetEase"
            ]
            .map(str::to_owned)
        );
        assert_eq!(
            lyrics_priority(&values.lyrics_provider_priority),
            lyrics_priority(&[])
        );
        values.lyrics_provider_priority = vec!["LrcLib".into(), "Spotify".into()];
        values.lyrics_providers = vec!["Spotify".into()];
        let loaded: Values =
            serde_json::from_str(&serde_json::to_string(&values).unwrap()).unwrap();
        assert_eq!(
            loaded.lyrics_provider_priority,
            values.lyrics_provider_priority
        );
        assert_eq!(loaded.lyrics_providers, values.lyrics_providers);
    }

    #[test]
    fn lyrics_priority_ignores_unknown_and_duplicate_sources_and_appends_missing_ones() {
        let order = lyrics_priority(&["LrcLib".into(), "unknown".into(), "LrcLib".into()]);
        assert_eq!(order[0], "LrcLib");
        assert_eq!(order.len(), LYRICS_SOURCES.len());
        assert!(!order.iter().any(|name| name == "unknown"));
        assert_eq!(order.iter().filter(|name| *name == "LrcLib").count(), 1);
    }

    #[test]
    fn dropping_lyrics_sources_lands_in_the_gap_and_preserves_disabled_slots() {
        let mut order = vec![
            "Spotify".into(),
            "YouTube Music".into(),
            "LrcLib".into(),
            "Apple Music".into(),
        ];
        let enabled = vec!["Spotify".into(), "LrcLib".into(), "Apple Music".into()];
        assert!(place_lyrics_provider(
            &mut order,
            &enabled,
            "Apple Music",
            0
        ));
        assert_eq!(
            order,
            vec!["Apple Music", "YouTube Music", "Spotify", "LrcLib"]
        );
        assert!(place_lyrics_provider(
            &mut order,
            &enabled,
            "Apple Music",
            3
        ));
        assert_eq!(
            order,
            vec!["Spotify", "YouTube Music", "LrcLib", "Apple Music"]
        );
        assert!(place_lyrics_provider(&mut order, &enabled, "Spotify", 2));
        assert_eq!(
            order,
            vec!["LrcLib", "YouTube Music", "Spotify", "Apple Music"]
        );
        assert!(!place_lyrics_provider(&mut order, &enabled, "Spotify", 1));
        assert!(!place_lyrics_provider(&mut order, &enabled, "Spotify", 2));
        assert!(!place_lyrics_provider(&mut order, &enabled, "Spotify", 9));
        assert!(!place_lyrics_provider(
            &mut order,
            &enabled,
            "YouTube Music",
            0
        ));
        assert!(!place_lyrics_provider(&mut order, &[], "Spotify", 0));
    }

    fn resume(provider: &str, playing: &str, position: f32) -> Resume {
        Resume {
            provider: provider.to_owned(),
            position,
            current: Some(Stub {
                id: playing.into(),
                ..Stub::default()
            }),
            ..Resume::default()
        }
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

        assert!(values.karaoke_lyrics);
        assert!(values.romanized_lyrics);
        let romanized = [
            WritingSystem::Japanese,
            WritingSystem::Chinese,
            WritingSystem::Korean,
        ];
        for system in WritingSystem::ALL {
            assert_eq!(
                values.romanization_scripts.contains(system),
                romanized.contains(&system)
            );
        }
    }

    #[test]
    fn one_saved_romanization_choice_keeps_the_other_defaults() {
        let values: Values = serde_json::from_str(
            r#"{
                "romanization_scripts": { "japanese": false }
            }"#,
        )
        .expect("partial script preferences use defaults");

        assert!(
            !values
                .romanization_scripts
                .contains(WritingSystem::Japanese)
        );
        assert!(values.romanization_scripts.contains(WritingSystem::Chinese));
        assert!(!values.romanization_scripts.contains(WritingSystem::Other));
    }

    #[test]
    fn the_saved_position_follows_the_same_track() {
        let previous = resume("spotify", "abc", 42.);
        let mut next = resume("spotify", "abc", 0.);

        carry(Some(&previous), &mut next);

        assert_eq!(next.position, 42.);
    }

    #[test]
    fn a_new_track_starts_from_the_beginning() {
        let previous = resume("spotify", "abc", 42.);
        let mut next = resume("spotify", "def", 0.);

        carry(Some(&previous), &mut next);

        assert_eq!(next.position, 0.);
    }

    #[test]
    fn another_provider_never_inherits_a_position() {
        let previous = resume("spotify", "abc", 42.);
        let mut next = resume("youtube", "abc", 0.);

        carry(Some(&previous), &mut next);

        assert_eq!(next.position, 0.);
    }

    #[test]
    fn a_first_record_starts_from_the_beginning() {
        let mut next = resume("spotify", "abc", 42.);

        carry(None, &mut next);

        assert_eq!(next.position, 0.);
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
        let state = StateValues {
            volume: 0.2,
            provider: "youtube".to_owned(),
            sidebar_right_open: true,
            pinned: vec![held("spotify", "album")],
            ..StateValues::default()
        };

        store.save(&state).expect("state saves");
        let loaded = store.load().expect("state loads").expect("state exists");

        assert_eq!(loaded.volume, 0.2);
        assert_eq!(loaded.provider, "youtube");
        assert!(loaded.sidebar_right_open);
        assert_eq!(loaded.pinned.len(), 1);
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
}
