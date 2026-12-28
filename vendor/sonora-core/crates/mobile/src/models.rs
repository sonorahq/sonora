//! The shapes the apps see. Each is a plain copy of a desktop model with the ids spelled as text,
//! since an app reads them and hands them back without looking inside.

use std::cell::RefCell;
use std::sync::Arc;

use music::features::Profiles;
use music::{Contributor, Follower, GenreItem, ItemId, SectionLink, TrackId};
use serde::{Deserialize, Serialize};

use crate::borrowed;
use crate::library::SongList;
use crate::opened::ReleasePage;
use crate::playlists::{PlaylistRights, rights_of};
use crate::ranking::ArtistHit;
use crate::session::{Accounts, Signed};

/// A song as a list row and the player show it. `provider` is the slug of the account it came
/// from, which every call about the track takes back.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Track {
    pub provider: String,
    /// Empty for a row the provider lists but cannot name, which is never playable.
    pub id: String,
    /// The full title, `subtitle` included.
    pub name: String,
    /// The end of `name` that a list of songs draws fainter, such as a version in brackets. Empty
    /// when the service does not keep one apart from the title.
    pub subtitle: String,
    pub artists: String,
    pub artist_refs: Vec<ArtistRef>,
    pub album: String,
    pub album_id: Option<String>,
    pub cover: Option<String>,
    pub duration_ms: u64,
    pub explicit: bool,
    pub playable: bool,
    pub track_number: u32,
    pub disc_number: u32,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ArtistRef {
    pub name: String,
    pub id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ReleaseKind {
    Album,
    Single,
    Compilation,
    Ep,
    Audiobook,
    Podcast,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Album {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub artists: String,
    pub artist_refs: Vec<ArtistRef>,
    pub cover: Option<String>,
    pub kind: ReleaseKind,
    /// Zero when the provider does not say.
    pub year: i32,
    pub track_count: u32,
    /// Whether the service marks it as explicit.
    #[uniffi(default = false)]
    pub explicit: bool,
    /// Who holds the recording, as the line under an album's songs says it.
    pub rights: Option<String>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Playlist {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub owner: String,
    /// The account whose page opens for the owner, where the service keeps one.
    pub owner_id: Option<String>,
    pub owned: bool,
    pub cover: Option<String>,
    /// Zero also stands for a count the provider does not report.
    pub track_count: u32,
    pub public: bool,
    pub rights: PlaylistRights,
}

/// An artist as a card or a row shows them.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ArtistCard {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub cover: Option<String>,
}

/// An account as a card or a row shows it, which `profile` reads the page of.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct AccountCard {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub cover: Option<String>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Genre {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub cover: Option<String>,
}

/// A station the provider plays without an end. It has no page, so a tap starts it, which
/// `start_collection_radio` does.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Station {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub cover: Option<String>,
}

/// One card of a shelf, a search or a list of people.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum Item {
    Track { track: Track },
    Album { album: Album },
    Playlist { playlist: Playlist },
    Artist { artist: ArtistCard },
    Genre { genre: Genre },
    Station { station: Station },
    Account { account: AccountCard },
}

/// A page a shelf is the first row of, which its heading opens.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum ShelfLink {
    /// The new releases of the artists the listener follows.
    Releases,
    /// What the service's editors picked as new.
    Picks,
    /// Every play of the account.
    Recents,
    /// The shelf itself in full.
    Shelf { id: String },
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Shelf {
    pub title: String,
    pub items: Vec<Item>,
    pub more: Option<ShelfLink>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct HomeFeed {
    /// What the account played lately and then what the provider picks for it.
    pub quick_picks: Vec<Item>,
    /// Whether `quick_picks` is empty only because they are still on their way. A later feed has
    /// them, or says that none come.
    #[uniffi(default = false)]
    pub picking: bool,
    pub shelves: Vec<Shelf>,
}

#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct SearchResults {
    /// What fits the query best, which is also listed among its kind. An account, which only a link
    /// finds, stands here alone.
    pub best: Option<Item>,
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<ArtistCard>,
    pub playlists: Vec<Playlist>,
}

impl SearchResults {
    /// Puts `item` first among its kind, once, as what fits best.
    pub(crate) fn lead_with(&mut self, item: Item) {
        self.best = Some(item.clone());
        match item {
            Item::Track { track } => {
                self.tracks.retain(|other| other.id != track.id);
                self.tracks.insert(0, track);
            }
            Item::Album { album } => {
                self.albums.retain(|other| other.id != album.id);
                self.albums.insert(0, album);
            }
            Item::Playlist { playlist } => {
                self.playlists.retain(|other| other.id != playlist.id);
                self.playlists.insert(0, playlist);
            }
            Item::Artist { artist } => {
                self.artists.retain(|other| other.id != artist.id);
                self.artists.insert(0, artist);
            }
            Item::Genre { .. } | Item::Station { .. } | Item::Account { .. } => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct AlbumDetail {
    pub album: Album,
    pub tracks: Vec<Track>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PlaylistDetail {
    pub playlist: Playlist,
    pub tracks: Vec<Track>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ArtistDetail {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub cover: Option<String>,

    pub biography: Option<String>,
    pub monthly_listeners: Option<u64>,
    pub top_tracks: Vec<Track>,
    pub albums: Vec<Album>,
}

/// What follows an album's songs: its other versions, its artist's other releases and the artists
/// listeners of it also play.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct AlbumMore {
    /// Such as a deluxe edition or a remaster, plainest first.
    pub versions: Vec<Album>,
    pub also_like: Vec<Album>,
    pub similar: Vec<ArtistCard>,
}

/// What follows an artist's overview. A list that comes back empty leaves what the page has.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct ArtistMore {
    pub top_tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub appears_on: Vec<Album>,
    /// The playlists the artist put together.
    pub playlists: Vec<Playlist>,
    pub similar: Vec<ArtistCard>,
    /// The releases as the lists of the page show them. Only one part has them, which comes as
    /// soon as the whole discography is in.
    pub releases: Option<ReleasePage>,
}

/// An album's page as far as it was read before.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct KeptAlbum {
    pub detail: AlbumDetail,
    /// What follows the songs, where that was read too.
    pub more: Option<AlbumMore>,
}

/// An artist's page as far as it was read before.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct KeptArtist {
    pub detail: ArtistDetail,
    /// What follows the overview, where that was read too.
    pub more: Option<ArtistMore>,
    /// The releases as the lists of the page show them, where those were read.
    pub releases: Option<ReleasePage>,
}

/// A playlist as it was read before, ready to be shown.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct KeptPlaylist {
    pub playlist: Playlist,
    /// Its songs in the order asked for, or nothing for a list too long to be handed over while
    /// the app waits. `playlist_rows` has those.
    pub songs: Option<SongList>,
}

/// Everything saved apart from songs, which is what the heart on a page checks. A kind that could
/// not be read is left out, so nothing in it passes for unsaved.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct SavedIds {
    pub albums: Option<Vec<String>>,
    pub playlists: Option<Vec<Playlist>>,
    pub artists: Option<Vec<String>>,
}

/// A page the listener can keep in the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SavedKind {
    Album,
    Playlist,
    Artist,
}

/// A song that was played, and when in seconds since 1970, where that is known.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Played {
    pub track: Track,
    pub at: Option<i64>,
}

/// The listening history as far as it is read.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PlayLog {
    pub plays: Vec<Played>,
    /// Whether the provider holds older plays than these.
    pub more: bool,
}

/// Copies desktop models for one account, stamping its slug on everything. Every track it
/// copies goes into the accounts' pool when the copier is dropped, so a play request can name it
/// by id. It is not `Send`, so make it after the last await.
pub(crate) struct Copier<'a> {
    pub slug: &'a str,
    pub seen: RefCell<Vec<music::Track>>,
    pub accounts: &'a Accounts,
}

impl Drop for Copier<'_> {
    fn drop(&mut self) {
        let seen = std::mem::take(self.seen.get_mut());
        if !seen.is_empty() {
            self.accounts.remember(self.slug, seen);
        }
    }
}

impl Copier<'_> {
    pub fn track(&self, track: &music::Track) -> Track {
        if track.id.is_some() {
            self.seen.borrow_mut().push(track.clone());
        }
        Track {
            provider: self.slug.to_owned(),
            id: track
                .id
                .as_ref()
                .map(TrackId::to_string)
                .unwrap_or_default(),
            name: track.name.clone(),
            subtitle: track.title_parts().1.to_owned(),
            artists: track.artists.to_string(),
            artist_refs: track.artist_refs.iter().map(artist_ref).collect(),
            album: track.album.to_string(),
            album_id: track.album_id.as_ref().map(item_text),
            cover: track.cover.as_deref().map(str::to_owned),
            duration_ms: track.duration.as_millis() as u64,
            explicit: track.explicit,
            playable: track.playable && track.id.is_some(),
            track_number: track.track_number,
            disc_number: track.disc_number,
        }
    }

    pub fn tracks(&self, tracks: &[music::Track]) -> Vec<Track> {
        tracks.iter().map(|track| self.track(track)).collect()
    }

    pub fn album(&self, album: &music::Album) -> Album {
        Album {
            provider: self.slug.to_owned(),
            id: item_text(&album.id),
            name: album.name.clone(),
            artists: album.artists.clone(),
            artist_refs: album.artist_refs.iter().map(artist_ref).collect(),
            cover: album.cover_large.clone().or_else(|| {
                let cover = album.cover.clone()?;
                // An album known only from its songs has the cover of their rows.
                Some(match self.accounts.signed(self.slug) {
                    Ok(signed) => borrowed::large(&*signed.api, cover),
                    Err(_) => cover,
                })
            }),
            kind: match album.release_type {
                music::ReleaseType::Album => ReleaseKind::Album,
                music::ReleaseType::Single => ReleaseKind::Single,
                music::ReleaseType::Compilation => ReleaseKind::Compilation,
                music::ReleaseType::Ep => ReleaseKind::Ep,
                music::ReleaseType::Audiobook => ReleaseKind::Audiobook,
                music::ReleaseType::Podcast => ReleaseKind::Podcast,
            },
            year: album.year,
            track_count: album.track_count,
            explicit: album.explicit,
            rights: rights(album),
        }
    }

    pub fn albums(&self, albums: &[music::Album]) -> Vec<Album> {
        albums.iter().map(|album| self.album(album)).collect()
    }

    pub fn playlist(&self, playlist: &music::Playlist) -> Playlist {
        let signed = self.accounts.signed(self.slug).ok();
        let opens = |signed: &Arc<Signed>| signed.features.has::<dyn Profiles>();
        Playlist {
            provider: self.slug.to_owned(),
            id: item_text(&playlist.id),
            name: playlist.name.clone(),
            owner: playlist.owner.clone(),
            owner_id: Some(playlist.owner_id.clone())
                .filter(|id| !id.is_empty() && signed.as_ref().is_some_and(opens)),
            owned: playlist.owned,
            cover: playlist.cover.clone(),
            track_count: playlist.track_count,
            public: playlist.public,
            rights: signed
                .map(|signed| rights_of(playlist, &signed))
                .unwrap_or_default(),
        }
    }

    pub fn playlists(&self, playlists: &[music::Playlist]) -> Vec<Playlist> {
        playlists
            .iter()
            .map(|playlist| self.playlist(playlist))
            .collect()
    }

    pub fn artist(&self, artist: &music::SavedArtist) -> ArtistCard {
        ArtistCard {
            provider: self.slug.to_owned(),
            id: item_text(&artist.id),
            name: artist.name.clone(),
            cover: artist.cover.clone(),
        }
    }

    pub fn artists(&self, artists: &[music::SavedArtist]) -> Vec<ArtistCard> {
        artists.iter().map(|artist| self.artist(artist)).collect()
    }

    /// An artist a search found, or nothing for one it knows only by name.
    pub fn found(&self, artist: &ArtistHit) -> Option<ArtistCard> {
        Some(ArtistCard {
            provider: self.slug.to_owned(),
            id: item_text(artist.id.as_ref()?),
            name: artist.name.clone(),
            cover: artist.cover.clone(),
        })
    }

    pub fn account(&self, account: &Contributor) -> AccountCard {
        AccountCard {
            provider: self.slug.to_owned(),
            id: account.id.clone(),
            name: account.name.clone(),
            cover: account.avatar.clone(),
        }
    }

    /// Somebody around an account, as the page that opens for them.
    pub fn person(&self, person: &Follower) -> Item {
        let AccountCard {
            provider,
            id,
            name,
            cover,
        } = self.account(&person.who);
        match &person.artist {
            Some(artist) => Item::Artist {
                artist: ArtistCard {
                    provider,
                    id: item_text(artist),
                    name,
                    cover,
                },
            },
            None => Item::Account {
                account: AccountCard {
                    provider,
                    id,
                    name,
                    cover,
                },
            },
        }
    }

    pub fn genre(&self, genre: &music::Genre) -> Genre {
        Genre {
            provider: self.slug.to_owned(),
            id: item_text(&genre.id),
            name: genre.name.clone(),
            cover: genre.cover.clone(),
        }
    }

    /// A shelf card, or nothing for a kind the phone has no page for yet.
    pub fn item(&self, item: &GenreItem) -> Option<Item> {
        Some(match item {
            GenreItem::Track(track) => Item::Track {
                track: self.track(track),
            },
            GenreItem::Album(album) => Item::Album {
                album: self.album(album),
            },
            GenreItem::Playlist(playlist) => Item::Playlist {
                playlist: self.playlist(playlist),
            },
            GenreItem::Artist(artist) => Item::Artist {
                artist: self.artist(artist),
            },
            GenreItem::Genre(genre) => Item::Genre {
                genre: self.genre(genre),
            },
            GenreItem::Station(station) => Item::Station {
                station: Station {
                    provider: self.slug.to_owned(),
                    id: item_text(&station.id),
                    name: station.name.clone(),
                    cover: station.cover.clone(),
                },
            },
        })
    }

    pub fn items(&self, items: &[GenreItem]) -> Vec<Item> {
        items.iter().filter_map(|item| self.item(item)).collect()
    }

    /// A shelf under `title`, which may be a key of the desktop's translations.
    pub fn shelf(&self, title: &str, items: &[GenreItem], more: Option<ShelfLink>) -> Shelf {
        Shelf {
            title: heading(title),
            items: self.items(items),
            more,
        }
    }

    pub fn shelves(&self, sections: &[music::GenreSection]) -> Vec<Shelf> {
        sections
            .iter()
            .map(|section| {
                let more = match &section.more {
                    _ if played(&section.title) => Some(ShelfLink::Recents),
                    Some(SectionLink::Releases) => Some(ShelfLink::Releases),
                    Some(SectionLink::Picks) => Some(ShelfLink::Picks),
                    Some(SectionLink::Shelf(id)) => Some(ShelfLink::Shelf { id: id.clone() }),
                    None => None,
                };
                self.shelf(&section.title, &section.items, more)
            })
            .filter(|shelf| !shelf.items.is_empty())
            .collect()
    }
}

/// Whether a shelf shows what was played lately, be it Sonora's own or one a provider calls so.
fn played(title: &str) -> bool {
    title == logic::home::PLAYED_TITLE || title.trim().eq_ignore_ascii_case("recently played")
}

/// The words over a shelf. Some providers name one of their shelves by a key of the desktop's
/// translations, which stands here for the desktop's own English. Any other title is shown as it is.
fn heading(title: &str) -> String {
    let words = match title {
        "home-quick-picks" => "Quick picks",
        "home-stations" => "Stations",
        "home-recently-added" => "Recently added",
        "home-newest-releases" => "Newest releases",
        "home-recently-played" => "Recently played",
        "home-most-played" => "Most played",
        "home-favorite-albums" => "Favorite albums",
        "nav-releases" => "New Releases",
        "nav-new" => "Editors' Picks",
        "nav-songs" => "Songs",
        "nav-albums" => "Albums",
        "nav-playlists" => "Playlists",
        "nav-artists" => "Artists",
        "user-uploads" => "Uploads",
        "user-top-tracks" => "Top songs",
        "user-recent-tracks" => "Recently played songs",
        "user-liked-tracks" => "Liked songs",
        "user-reposts" => "Reposts",
        "user-saved-playlists" => "Saved playlists",
        "user-top-playlists" => "Top playlists",
        "user-top-albums" => "Top albums",
        "user-recent-albums" => "Recently played albums",
        "user-top-artists" => "Top artists",
        "user-recent-artists" => "Recently played artists",
        other => other,
    };
    words.to_owned()
}

/// The first copyright line of an album, or its label where the provider names no more.
fn rights(album: &music::Album) -> Option<String> {
    let written = album
        .copyrights
        .iter()
        .find(|line| !line.trim().is_empty())
        .cloned();
    written.or_else(|| match (album.label.trim(), album.year) {
        ("", _) => None,
        (label, 0) => Some(format!("℗ {label}")),
        (label, year) => Some(format!("℗ {year} {label}")),
    })
}

fn artist_ref(artist: &music::ArtistRef) -> ArtistRef {
    ArtistRef {
        name: artist.name.clone(),
        id: artist.id.as_ref().map(item_text),
    }
}

/// The text a provider's own calls take for an item.
fn item_text(id: &ItemId) -> String {
    id.as_str().to_owned()
}

/// Shares one copy of a desktop track between the queue and the pool.
pub(crate) type Kept = Arc<music::Track>;

#[cfg(test)]
mod tests {
    use super::*;

    fn artist(id: &str) -> ArtistCard {
        ArtistCard {
            provider: "one".into(),
            id: id.into(),
            name: id.into(),
            cover: None,
        }
    }

    #[test]
    fn a_linked_item_leads_its_kind_once() {
        let mut found = SearchResults {
            tracks: Vec::new(),
            albums: Vec::new(),
            artists: vec![artist("a"), artist("b")],
            playlists: Vec::new(),
            best: None,
        };
        found.lead_with(Item::Artist {
            artist: artist("b"),
        });
        found.lead_with(Item::Artist {
            artist: artist("c"),
        });
        assert_eq!(found.artists, [artist("c"), artist("b"), artist("a")]);
        assert_eq!(
            found.best,
            Some(Item::Artist {
                artist: artist("c")
            })
        );
    }
}
