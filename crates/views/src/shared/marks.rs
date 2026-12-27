//! The marks of the services Sonora signs in to, read once from the slug or id that names them.

use gpui::{App, Hsla, SharedString, rgb};
use i18n::t;
use ui::ActiveTheme as _;

/// The brand colours of the providers' marks.
const SPOTIFY: u32 = 0x1ed760;
const YOUTUBE: u32 = 0xff0033;
const DEEZER: u32 = 0xa238ff;
const APPLE: u32 = 0xfa2d48;
const SUBSONIC: u32 = 0xffa31a;
const JELLYFIN: u32 = 0x00a4dc;
const PLEX: u32 = 0xe5a00d;
const SOUNDCLOUD: u32 = 0xff5500;
/// Tidal's mark has no colour of its own, so a disc under it takes Tidal's black.
const TIDAL_DISC: u32 = 0x000000;
/// The brand colours of the scrobbling services' marks. ListenBrainz's mark is navy and orange
/// and Libre.fm's orange with a red dot, so each takes the colour that holds on a dark page.
const LASTFM: u32 = 0xd51007;
const LIBREFM: u32 = 0xf57900;
const LISTENBRAINZ: u32 = 0xeb743b;
const MALOJA: u32 = 0xdec329;
const TEALFM: u32 = 0x14b8a6;

/// A streaming provider as its mark draws it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderMark {
    Spotify,
    YouTube,
    Subsonic,
    Plex,
    Deezer,
    Apple,
    Tidal,
    Jellyfin,
    SoundCloud,
    /// A provider without a mark of its own, local files among them.
    Other,
}

/// A scrobbling service as its mark draws it, as `assets/icons/common/LICENSE` credits them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScrobblerMark {
    LastFm,
    LibreFm,
    ListenBrainz,
    Maloja,
    TealFm,
    Other,
}

impl ProviderMark {
    /// The mark of the provider an account slug belongs to, whichever of its accounts it is.
    pub(crate) fn of(slug: &str) -> Self {
        match music::credentials::kind(slug) {
            "spotify" => Self::Spotify,
            "youtube" => Self::YouTube,
            "subsonic" => Self::Subsonic,
            "plex" => Self::Plex,
            "deezer" => Self::Deezer,
            "apple" => Self::Apple,
            "tidal" => Self::Tidal,
            "jellyfin" => Self::Jellyfin,
            "soundcloud" => Self::SoundCloud,
            _ => Self::Other,
        }
    }

    pub(crate) fn logo(self) -> &'static str {
        match self {
            Self::Spotify => "icons/spotify.svg",
            Self::YouTube => "icons/youtubemusic.svg",
            Self::Subsonic => "icons/subsonic.svg",
            Self::Plex => "icons/plex.svg",
            Self::Deezer => "icons/deezer.svg",
            Self::Apple => "icons/applemusic.svg",
            Self::Tidal => "icons/tidal.svg",
            Self::Jellyfin => "icons/jellyfin.svg",
            Self::SoundCloud => "icons/soundcloud.svg",
            Self::Other => "icons/music.svg",
        }
    }

    /// How much larger the logo has to draw to look the size of a round or square one. A wide or a
    /// narrow logo leaves much of its square box empty.
    pub(crate) fn evened(self) -> f32 {
        match self {
            Self::SoundCloud => 1.3,
            Self::Tidal | Self::Subsonic => 1.2,
            Self::Plex => 1.15,
            Self::Spotify
            | Self::YouTube
            | Self::Deezer
            | Self::Apple
            | Self::Jellyfin
            | Self::Other => 1.,
        }
    }

    /// The brand colour of the mark. Tidal's mark is plain black or white, so it takes the
    /// foreground, as does any provider without a colour of its own.
    pub(crate) fn brand(self, cx: &App) -> Hsla {
        match self {
            Self::Spotify => rgb(SPOTIFY).into(),
            Self::YouTube => rgb(YOUTUBE).into(),
            Self::Deezer => rgb(DEEZER).into(),
            Self::Apple => rgb(APPLE).into(),
            Self::Subsonic => rgb(SUBSONIC).into(),
            Self::Jellyfin => rgb(JELLYFIN).into(),
            Self::Plex => rgb(PLEX).into(),
            Self::SoundCloud => rgb(SOUNDCLOUD).into(),
            Self::Tidal | Self::Other => cx.theme().foreground,
        }
    }

    /// The colour of a round badge under the mark drawn in white. Tidal's black stands in for the
    /// foreground its plain mark takes elsewhere.
    pub(crate) fn disc(self, cx: &App) -> Hsla {
        match self {
            Self::Tidal => rgb(TIDAL_DISC).into(),
            _ => self.brand(cx),
        }
    }

    /// What a hint beside the provider's name explains, for a provider whose own name says
    /// little to someone who knows only the server they run.
    pub(crate) fn hint(self) -> Option<SharedString> {
        match self {
            Self::Subsonic => Some(t!("login-subsonic-hint")),
            _ => None,
        }
    }
}

impl ScrobblerMark {
    /// The mark of the scrobbling service `id`.
    pub(crate) fn of(id: &str) -> Self {
        match id {
            "lastfm" => Self::LastFm,
            "librefm" => Self::LibreFm,
            "listenbrainz" => Self::ListenBrainz,
            "maloja" => Self::Maloja,
            "tealfm" => Self::TealFm,
            _ => Self::Other,
        }
    }

    pub(crate) fn logo(self) -> &'static str {
        match self {
            Self::LastFm => "icons/lastfm.svg",
            Self::LibreFm => "icons/librefm.svg",
            Self::ListenBrainz => "icons/listenbrainz.svg",
            Self::Maloja => "icons/maloja.svg",
            Self::TealFm => "icons/tealfm.svg",
            Self::Other => "icons/music.svg",
        }
    }

    /// The brand colour of the mark, or the accent for a service without one.
    pub(crate) fn brand(self, cx: &App) -> Hsla {
        match self {
            Self::LastFm => rgb(LASTFM).into(),
            Self::LibreFm => rgb(LIBREFM).into(),
            Self::ListenBrainz => rgb(LISTENBRAINZ).into(),
            Self::Maloja => rgb(MALOJA).into(),
            Self::TealFm => rgb(TEALFM).into(),
            Self::Other => cx.theme().primary,
        }
    }
}
