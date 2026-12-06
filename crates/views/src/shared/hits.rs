//! What the app shows and does for a search hit, the same on the search page and in the quick
//! search.

use gpui::prelude::*;
use gpui::{AnyElement, App, Entity, SharedString, div};
use i18n::t;
use music::TrackId;
use router::{Destination, navigate};
use state::{Hit, Kind, Origin, Playback, Sonora};
use ui::{ActiveTheme as _, Card, InlineLink, InlineLinks, Pinnable, Text, Theme, clock, tabular};

use crate::shared::artist_links::ArtistLinks as _;
use crate::shared::cards::{self, track_status};
use crate::shared::pins::Pinned as _;
use crate::shared::station_menu::tune_all;

const BULLET: SharedString = SharedString::new_static("·");

/// How a search hit is drawn.
pub(crate) trait HitCard {
    /// The card for the hit. `compact` is the mixed list, where the subtitle leads with the kind
    /// and a song names its album. A local hit carries the library's local file badge unless
    /// every hit is local. The caller decides what a press and the play button do.
    fn card(&self, place: usize, compact: bool, current: bool, cx: &App) -> Card;

    /// The line under the hit's name as plain text.
    fn meta(&self, compact: bool) -> SharedString;

    /// Whether the hit carries the local file badge. A local hit does unless the session plays
    /// local files alone, when every hit is local and the badge would tell nothing apart.
    fn marks_local(&self, cx: &App) -> bool;
}

/// What choosing a search hit does.
pub(crate) trait HitActions {
    /// What Enter or a click does: a song starts playing with its radio after it, a station
    /// tunes in, and any other hit opens its page. Either way the hit moves to the top of the
    /// search history.
    fn enter(&self, playback: &Entity<Playback>, cx: &mut App);

    /// The play button on a hit: pauses or resumes what already plays from it, and starts it
    /// otherwise. The hit moves to the top of the search history.
    fn toggle(&self, playback: &Entity<Playback>, cx: &mut App);

    /// Opens the hit's page, a song's included. A station opens the Radio page and an artist the
    /// provider gave no id opens nothing.
    fn open_page(&self, cx: &mut App);

    /// The id of the track a song or station hit plays, which the player reports while it is
    /// loaded.
    fn plays(&self) -> Option<TrackId>;

    /// The origin that playing the hit starts, for every kind but a song, which starts a radio,
    /// and a station, which tunes in.
    fn origin(&self) -> Option<Origin>;
}

/// The words for a kind of hit.
pub(crate) trait KindName {
    /// The kind as a noun, such as "Song".
    fn noun(self) -> SharedString;

    /// The kind as the tag a row of the mixed list leads with.
    fn tag(self) -> SharedString;
}

impl HitCard for Hit {
    fn card(&self, place: usize, compact: bool, current: bool, cx: &App) -> Card {
        card_of(self, place, compact, current, cx)
    }

    fn meta(&self, compact: bool) -> SharedString {
        meta_of(self, compact)
    }

    fn marks_local(&self, cx: &App) -> bool {
        marks_local_badge(self, cx)
    }
}

impl HitActions for Hit {
    fn enter(&self, playback: &Entity<Playback>, cx: &mut App) {
        enter_hit(self, playback, cx)
    }

    fn toggle(&self, playback: &Entity<Playback>, cx: &mut App) {
        toggle_hit(self, playback, cx)
    }

    fn open_page(&self, cx: &mut App) {
        open_page_of(self, cx)
    }

    fn plays(&self) -> Option<TrackId> {
        plays_of(self)
    }

    fn origin(&self) -> Option<Origin> {
        origin_of(self)
    }
}

impl KindName for Kind {
    fn noun(self) -> SharedString {
        match self {
            Kind::Song => t!("kind-song"),
            Kind::Artist => t!("kind-artist"),
            Kind::Album => t!("kind-album"),
            Kind::Playlist => t!("kind-playlist"),
            Kind::Station => t!("kind-station"),
        }
    }

    fn tag(self) -> SharedString {
        let noun = self.noun();
        t!("search-tag", kind = &noun)
    }
}

fn card_of(hit: &Hit, place: usize, compact: bool, current: bool, cx: &App) -> Card {
    let theme = cx.theme();
    let local = marks_local_badge(hit, cx);
    let meta = subtitle(hit, place, compact, theme);
    let card = match hit {
        Hit::Song(track) => Card::new(("song", place), track.name.clone())
            .cover(track.cover.as_deref().map(str::to_owned))
            .fallback("icons/music.svg")
            .when(current, |card| card.tint(theme.primary))
            .when(track.explicit, |card| card.explicit())
            .trailing(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_size(theme.text(Text::Small))
                    .text_color(theme.muted_foreground)
                    .font_features(tabular())
                    .child(clock(track.duration)),
            ),
        Hit::Artist(artist) => Card::new(("artist", place), artist.name.clone())
            .cover(artist.cover.clone())
            .fallback(ui::PinKind::Artist.icon())
            .circle()
            .underline(),
        Hit::Album(album) => Card::new(("album", place), album.name.clone())
            .cover(album.cover.clone())
            .fallback("icons/disc-3.svg")
            .underline(),
        Hit::Playlist(list) => Card::new(("playlist", place), list.name.clone())
            .cover(list.cover.clone())
            .fallback("icons/list.svg")
            .underline(),
        Hit::Station(station) => Card::new(("station", place), station.name.clone())
            .cover(station.cover.clone())
            .fallback("icons/radio.svg")
            .stops()
            .when(current, |card| card.tint(theme.primary)),
    };

    cards::marked_local(card, local)
        .meta(meta)
        .when_some(hit.pin(), Pinnable::pin)
        .when(compact, Card::tucked)
        // The mixed list tags each row with its kind, which the card's name leaves out.
        .when(compact, |card| card.aria_description(hit.kind().noun()))
}

fn marks_local_badge(hit: &Hit, cx: &App) -> bool {
    !Sonora::global(cx).session.read(cx).local_only() && hit.is_local()
}

/// The line under a hit's name, where every artist, owner and album links to its page.
fn subtitle(hit: &Hit, place: usize, compact: bool, theme: &Theme) -> AnyElement {
    if let (Hit::Album(album), false) = (hit, compact) {
        return cards::released(
            format!("album-artist-{place}"),
            album.year,
            None,
            &album.artist_refs,
            album.artists.clone(),
            theme,
        )
        .into_any_element();
    }

    let muted = theme.muted_foreground;
    let (kind, id, artists, fallback) = match hit {
        Hit::Song(track) => (
            Kind::Song,
            format!("song-artist-{place}"),
            &*track.artist_refs,
            SharedString::from(track.artists.clone()),
        ),
        Hit::Album(album) => (
            Kind::Album,
            format!("album-artist-{place}"),
            &album.artist_refs[..],
            album.artists.clone().into(),
        ),
        Hit::Playlist(list) if !list.owner.is_empty() => (
            Kind::Playlist,
            format!("playlist-owner-{place}"),
            &[][..],
            list.owner.clone().into(),
        ),
        Hit::Artist(_) | Hit::Playlist(_) | Hit::Station(_) => {
            return ui::ClippedText::new("meta", meta_of(hit, compact)).into_any_element();
        }
    };

    let links = InlineLinks::artists(id, artists, fallback, muted).truncate();
    if !compact {
        return links.into_any_element();
    }

    let album = match hit {
        Hit::Song(track) if !track.album.is_empty() => Some(
            InlineLinks::new(
                format!("song-album-{place}"),
                [InlineLink::new(
                    track.album.clone(),
                    track.album_id.clone().map(|id| id.text().into()),
                )],
                track.album.clone(),
                muted,
            )
            .truncate()
            .on_click(|id, cx| navigate(Destination::Album(id), cx)),
        ),
        _ => None,
    };

    div()
        .flex()
        .min_w_0()
        .gap_1()
        .child(div().flex_none().child(kind.tag()))
        .child(links)
        .when_some(album, |this, album| {
            this.child(div().flex_none().child(BULLET)).child(album)
        })
        .into_any_element()
}

fn meta_of(hit: &Hit, compact: bool) -> SharedString {
    match hit {
        Hit::Song(track) => SharedString::from(track.artists.clone()),
        Hit::Album(album) => SharedString::from(album.artists.clone()),
        Hit::Artist(artist) => match compact {
            true => Kind::Artist.noun(),
            false => held(artist.saved),
        },
        Hit::Playlist(list) => match list.owner.is_empty() {
            true => Kind::Playlist.noun(),
            false => SharedString::from(list.owner.clone()),
        },
        Hit::Station(station) => match (station.caption(), compact) {
            (None, _) => Kind::Station.noun(),
            (Some(caption), true) => format!("{} {caption}", Kind::Station.tag()).into(),
            (Some(caption), false) => SharedString::from(caption.to_owned()),
        },
    }
}

fn held(saved: usize) -> SharedString {
    match saved {
        0 => Kind::Artist.noun(),
        count => t!("search-saved", count = count),
    }
}

fn open_page_of(hit: &Hit, cx: &mut App) {
    match hit {
        Hit::Song(track) => {
            if let Some(id) = &track.id {
                navigate(Destination::Song(SharedString::from(id.to_string())), cx);
            }
        }
        Hit::Artist(artist) => {
            if let Some(id) = &artist.id {
                navigate(Destination::Artist(SharedString::from(id.text())), cx);
            }
        }
        Hit::Album(album) => {
            navigate(Destination::Album(SharedString::from(album.id.text())), cx);
        }
        Hit::Playlist(list) => {
            navigate(
                Destination::Playlist(SharedString::from(list.id.text())),
                cx,
            );
        }
        Hit::Station(_) => navigate(Destination::Radio, cx),
    }
}

fn plays_of(hit: &Hit) -> Option<TrackId> {
    match hit {
        Hit::Song(track) => track.id.clone(),
        Hit::Station(station) => station.track().id,
        Hit::Artist(_) | Hit::Album(_) | Hit::Playlist(_) => None,
    }
}

fn origin_of(hit: &Hit) -> Option<Origin> {
    match hit {
        Hit::Song(_) | Hit::Station(_) => None,
        Hit::Artist(artist) => Some(Origin::artist(artist.id.clone()?).named(artist.name.clone())),
        Hit::Album(album) => Some(Origin::album(album.id.clone()).named(album.name.clone())),
        Hit::Playlist(list) => Some(Origin::playlist(list.id.clone()).named(list.name.clone())),
    }
}

fn enter_hit(hit: &Hit, playback: &Entity<Playback>, cx: &mut App) {
    hit.remember(cx);
    match hit {
        Hit::Song(track) => playback.update(cx, |playback, cx| playback.play_radio(track, cx)),
        Hit::Station(station) => tune_all(&station.track(), cx),
        _ => open_page_of(hit, cx),
    }
}

fn toggle_hit(hit: &Hit, playback: &Entity<Playback>, cx: &mut App) {
    hit.remember(cx);
    if let Hit::Station(station) = hit {
        let track = station.track();
        match track_status(&track, playback, cx).0 {
            true => playback.update(cx, |playback, cx| playback.toggle_play(cx)),
            false => tune_all(&track, cx),
        }
        return;
    }
    playback.update(cx, |playback, cx| match (hit, origin_of(hit)) {
        (Hit::Song(track), _) => {
            let current = track.id.is_some()
                && playback.track().and_then(|playing| playing.id.as_ref()) == track.id.as_ref();
            match current {
                true => playback.toggle_play(cx),
                false => playback.play_radio(track, cx),
            }
        }
        (_, Some(origin)) => playback.toggle_origin(&origin, cx),
        (_, None) => {}
    });
}
