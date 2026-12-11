//! Conversions from Tidal's wire shapes to the crate's models. The api is not a published
//! contract and fields come and go between endpoints, so every read goes through tolerant
//! helpers rather than derived structs.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use music::{
    Album, ArtistRef, Credit, Genre, GenreItem, GenreSection, ItemId, Playlist, ReleaseType,
    SavedArtist, Track, TrackId, calendar,
};
use serde_json::Value;

/// The cover size used in lists, and the one used on a page header.
pub const COVER: u32 = 320;
pub const COVER_LARGE: u32 = 1280;
/// The square portrait sizes Tidal serves artists at.
pub const PORTRAIT: u32 = 320;
pub const PORTRAIT_LARGE: u32 = 750;
/// The square sizes Tidal serves playlist images at.
pub const SQUARE: u32 = 320;
/// The square size Tidal serves profile pictures at.
pub const AVATAR: u32 = 210;

/// What a mix id carries in front, to tell it from a playlist uuid.
pub const MIX: &str = "mix:";
/// Where Tidal serves every picture, by its uuid with each `-` turned into a `/`.
const TIDAL_IMAGES: &str = "https://resources.tidal.com/images/";
/// The size a genre image is asked for at. Tidal cuts genre art at 3:2 and has no square cut.
const GENRE: &str = "640x426";
/// The media tag of an album whose master Tidal serves in hi-res.
const HIRES: &str = "HIRES_LOSSLESS";

/// An album as a catalogue listing reads it, before [`distinct`] folds the masters of one
/// release into one.
pub struct Release {
    album: Album,
    twin: Twin,
    explicit: bool,
    hires: bool,
    popularity: u64,
}

/// What two masters of one release share. The title, version and artist are compared without
/// case or spacing. A clean and an explicit master of one release are twins too, as Tidal's own
/// players list them once.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Twin {
    title: String,
    version: String,
    main_artist: String,
    release_date: String,
    tracks: u64,
}

/// An id, spelled as a number or as a string.
pub fn id(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_i64().map(|number| number.to_string()))
        .filter(|id| !id.is_empty() && id != "0")
}

/// The string under `key`, if there is a non-empty one.
pub fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// The whole number under `key`, spelled as an integer or as a float.
pub fn number(value: &Value, key: &str) -> Option<u64> {
    let field = value.get(key)?;
    field
        .as_u64()
        .or_else(|| field.as_f64().map(|number| number as u64))
}

/// A count or position, in whatever integer type the model holds it. One that does not fit is
/// treated as missing rather than wrapped.
pub fn count<T: TryFrom<u64>>(value: &Value, key: &str) -> Option<T> {
    T::try_from(number(value, key)?).ok()
}

pub fn decimal(value: &Value, key: &str) -> Option<f64> {
    value.get(key)?.as_f64()
}

/// The items of a paged answer. Favorites and playlist items come wrapped in an object with
/// `item` beside `created` or `dateAdded`, and the wrapper is kept so the caller can read when
/// the item was added.
/// One row of a collection folder: a playlist by its uuid, or a folder by id and name.
pub enum Filed {
    Playlist(String),
    Folder { id: String, name: String },
}

/// Reads one row of a `my-collection/playlists/folders` listing. A row of any other kind, such
/// as a mix, is left out.
pub fn filed(row: &Value) -> Option<Filed> {
    let data = row.get("data")?;
    match text(row, "itemType")? {
        "FOLDER" => Some(Filed::Folder {
            id: text(data, "id")?.to_owned(),
            name: text(data, "name").unwrap_or_default().to_owned(),
        }),
        "PLAYLIST" => Some(Filed::Playlist(text(data, "uuid")?.to_owned())),
        _ => None,
    }
}

pub fn items(page: &Value) -> &[Value] {
    page.get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// An item out of its wrapper, or the value itself when it is not wrapped.
pub fn unwrap(value: &Value) -> &Value {
    value
        .get("item")
        .filter(|item| item.is_object())
        .unwrap_or(value)
}

/// The `resources.tidal.com` url of an image uuid at a square size. A field that already holds
/// a url is passed through as it is.
pub fn image(uuid: Option<&str>, size: u32) -> Option<String> {
    let uuid = uuid?;
    if uuid.starts_with("https://") {
        return Some(uuid.to_owned());
    }
    Some(format!(
        "{TIDAL_IMAGES}{}/{size}x{size}.jpg",
        uuid.replace('-', "/")
    ))
}

/// Chooses a smaller Tidal cover that still covers `edge` and exists for every image kind
/// served at the URL's current size. Returns `None` if no such size applies.
pub fn thumbnail_at(url: &str, edge: u32) -> Option<String> {
    let rest = url.strip_prefix(TIDAL_IMAGES)?;
    let (path, file) = rest.rsplit_once('/')?;
    let (width, height) = file.strip_suffix(".jpg")?.split_once('x')?;
    if width != height || path.is_empty() {
        return None;
    }
    let sizes: &[u32] = match width.parse::<u32>().ok()? {
        // An album cover in a page header.
        COVER_LARGE => &[160, 320, 640],
        // An artist portrait in a page header, or the album cover drawn in its place.
        PORTRAIT_LARGE => &[160, 320],
        // A cover, portrait or playlist picture in a list.
        COVER => &[160],
        _ => return None,
    };
    let side = sizes.iter().find(|side| **side >= edge)?;
    Some(format!("{TIDAL_IMAGES}{path}/{side}x{side}.jpg"))
}

/// A track's credits as `/tracks/{id}/credits` lists them: one group per role, such as
/// `Producer` or `Mastering Engineer`, each naming its people by artist id.
pub fn credits(answer: &Value) -> Vec<Credit> {
    answer
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| {
            let role = text(group, "type")
                .map(Credit::role_name)
                .unwrap_or_default();
            group
                .get("contributors")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(move |person| {
                    Some(Credit {
                        name: text(person, "name")?.to_owned(),
                        role: role.clone(),
                        id: person.get("id").and_then(id).map(ItemId::provider),
                        section: None,
                    })
                })
        })
        .collect()
}

/// A track out of a bare or wrapped track object. Videos, which share playlists and mixes
/// with tracks, are left out.
pub fn track(wrapper: &Value) -> Option<Track> {
    let value = unwrap(wrapper);
    if wrapper.get("type").and_then(Value::as_str) == Some("video")
        || value.get("type").and_then(Value::as_str) == Some("Music Video")
    {
        return None;
    }
    let id = value.get("id").and_then(id)?;
    let title = text(value, "title")?;
    let (name, subtitle) = match text(value, "version") {
        Some(version) if !title.contains(version) => {
            (format!("{title} ({version})"), format!("({version})"))
        }
        Some(version) => (title.to_owned(), format!("({version})")),
        None => (title.to_owned(), String::new()),
    };
    let (artists, artist_refs) = artists_of(value);
    let album = value.get("album").unwrap_or(&Value::Null);
    // An Atmos-only copy stays listed, so an album keeps its track count, but cannot play.
    let playable = value
        .get("allowStreaming")
        .and_then(Value::as_bool)
        .unwrap_or(true)
        && value
            .get("streamReady")
            .and_then(Value::as_bool)
            .unwrap_or(true)
        && !atmos_only(value);
    let mut track = Track {
        id: Some(TrackId::Provider(id)),
        name,
        playable,
        artists: artists.into(),
        artist_refs: artist_refs.into(),
        album: text(album, "title").unwrap_or_default().into(),
        // the album a Tidal track carries has no artists
        album_artist: Default::default(),
        album_id: album.get("id").and_then(self::id).map(ItemId::provider),
        cover: image(text(album, "cover"), COVER).map(Into::into),
        duration: Duration::from_secs(number(value, "duration").unwrap_or(0)),
        added_at: added(wrapper),
        release_date: text(album, "releaseDate").and_then(music::ReleaseDate::parse),
        popularity: count(value, "popularity").unwrap_or(0),
        explicit: value
            .get("explicit")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        track_number: count(value, "trackNumber").unwrap_or(0),
        disc_number: count(value, "volumeNumber").unwrap_or(1),
        ..Track::default()
    };
    track.mark_subtitle(&subtitle);
    if let Some(isrc) = text(value, "isrc") {
        track.meta.edit(|meta| meta.isrc = Some(isrc.to_owned()));
    }
    if value.get("ai").and_then(Value::as_bool) == Some(true) {
        track.meta.edit(|meta| meta.ai = true);
    }
    Some(track)
}

pub fn track_list(page: &Value) -> Vec<Track> {
    items(page).iter().filter_map(track).collect()
}

/// An album out of a bare or wrapped album object.
pub fn album(wrapper: &Value) -> Option<Album> {
    let value = unwrap(wrapper);
    let id = value.get("id").and_then(id)?;
    let (artists, artist_refs) = artists_of(value);
    let release_date = text(value, "releaseDate")
        .or_else(|| text(value, "streamStartDate"))
        .unwrap_or_default();
    let cover = text(value, "cover");
    Some(Album {
        id: ItemId::provider(id),
        name: text(value, "title")?.to_owned(),
        artists,
        artist_refs,
        cover: image(cover, COVER),
        cover_large: image(cover, COVER_LARGE),
        release_type: match text(value, "type") {
            Some("SINGLE") => ReleaseType::Single,
            Some("EP") => ReleaseType::Ep,
            Some("COMPILATION") => ReleaseType::Compilation,
            _ => ReleaseType::Album,
        },
        year: release_date
            .get(..4)
            .and_then(|year| year.parse().ok())
            .unwrap_or(0),
        track_count: count(value, "numberOfTracks").unwrap_or(0),
        release_date: music::ReleaseDate::parse(release_date),
        label: String::new(),
        copyrights: text(value, "copyright")
            .map(|copyright| vec![copyright.to_owned()])
            .unwrap_or_default(),
        added_at: added(wrapper),
    })
}

pub fn album_list(page: &Value) -> Vec<Album> {
    items(page).iter().filter_map(album).collect()
}

/// A catalogue album with what [`distinct`] needs to tell the masters of one release apart.
pub fn release(wrapper: &Value) -> Option<Release> {
    let value = unwrap(wrapper);
    let album = album(wrapper)?;
    let main_artist = value
        .get("artist")
        .or_else(|| value.get("artists")?.as_array()?.first())
        .and_then(|artist| {
            artist
                .get("id")
                .and_then(id)
                .or_else(|| text(artist, "name").map(normalized))
        })
        .unwrap_or_default();
    let twin = Twin {
        title: normalized(text(value, "title").unwrap_or_default()),
        version: normalized(text(value, "version").unwrap_or_default()),
        main_artist,
        release_date: text(value, "releaseDate").unwrap_or_default().to_owned(),
        tracks: number(value, "numberOfTracks").unwrap_or(0),
    };
    let hires = value
        .get("mediaMetadata")
        .and_then(|metadata| metadata.get("tags"))
        .and_then(Value::as_array)
        .is_some_and(|tags| tags.iter().any(|tag| tag.as_str() == Some(HIRES)));
    let explicit = value
        .get("explicit")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(Release {
        album,
        twin,
        explicit,
        hires,
        popularity: number(value, "popularity").unwrap_or(0),
    })
}

pub fn release_list(page: &Value) -> Vec<Release> {
    items(page).iter().filter_map(release).collect()
}

/// The releases without the album `album_id` and every twin of it, for a rail beside that
/// album's own page.
pub fn without(releases: Vec<Release>, album_id: &str) -> Vec<Release> {
    let Some(twin) = releases
        .iter()
        .find(|release| release.album.id.as_str() == album_id)
        .map(|release| release.twin.clone())
    else {
        return releases;
    };
    releases
        .into_iter()
        .filter(|release| release.twin != twin)
        .collect()
}

/// The albums of a catalogue listing with each release shown once. Tidal lists some releases
/// twice under different ids, one master explicit and one clean, or one in hi-res and one not,
/// so of two that agree on every field of [`Twin`] the explicit one stays, as in Tidal's own
/// players, then the hi-res one, then the more popular. The kept album takes the place where the
/// first of them appeared.
pub fn distinct(releases: Vec<Release>) -> Vec<Album> {
    let mut kept: Vec<Release> = Vec::with_capacity(releases.len());
    let mut seats: HashMap<Twin, usize> = HashMap::new();
    for release in releases {
        match seats.get(&release.twin) {
            Some(&seat) => {
                let held = &kept[seat];
                let rank =
                    |release: &Release| (release.explicit, release.hires, release.popularity);
                if rank(&release) > rank(held) {
                    kept[seat] = release;
                }
            }
            None => {
                seats.insert(release.twin.clone(), kept.len());
                kept.push(release);
            }
        }
    }
    kept.into_iter().map(|release| release.album).collect()
}

/// An artist's portrait, or the album cover Tidal names in its place for an artist it keeps no
/// portrait of, which is what its own players draw then. Tidal serves a cover at both portrait
/// sizes.
pub fn portrait(artist: &Value, size: u32) -> Option<String> {
    let named = |key| text(artist, key).filter(|uuid| !uuid.is_empty());
    image(
        named("picture").or_else(|| named("selectedAlbumCoverFallback")),
        size,
    )
}

/// An artist out of a bare or wrapped artist object.
pub fn artist(wrapper: &Value) -> Option<SavedArtist> {
    let value = unwrap(wrapper);
    Some(SavedArtist {
        id: ItemId::provider(value.get("id").and_then(id)?),
        name: text(value, "name")?.to_owned(),
        cover: portrait(value, PORTRAIT),
        added_at: added(wrapper),
    })
}

pub fn artist_list(page: &Value) -> Vec<SavedArtist> {
    items(page).iter().filter_map(artist).collect()
}

/// A genre out of `/genres`. Its id is the path Tidal lists the genre's music under.
pub fn genre(value: &Value) -> Option<Genre> {
    Some(Genre {
        id: ItemId::provider(text(value, "path")?),
        name: text(value, "name")?.to_owned(),
        cover: text(value, "image").map(|uuid| {
            format!(
                "https://resources.tidal.com/images/{}/{GENRE}.jpg",
                uuid.replace('-', "/")
            )
        }),
    })
}

/// The path prefix of a genre that is one of Tidal's own pages, such as a mood or a decade from
/// Explore. Its id is the page path, which `genre` opens it by.
pub const PAGE: &str = "pages/";

/// The page links on an Explore answer, as genres whose id is the page path. A card that leads
/// anywhere other than a `pages/` path, such as a playlist, is left out.
pub fn explore_links(page: &Value) -> Vec<Genre> {
    modules(page)
        .flat_map(|module| items(module.get("pagedList").unwrap_or(&Value::Null)))
        .filter_map(page_link)
        .collect()
}

/// The genres Browse lists: the `/genres` entries first, then the Explore page links after them,
/// with each id kept once. Explore also links most `/genres` entries to a page of their own, under
/// the same name ("R&B / Soul") or the same path ("Hiphop" and `pages/genre_hip_hop`); that link is
/// left out, so each genre is listed once, with its picture.
pub fn with_explore(listed: Vec<Genre>, links: Vec<Genre>) -> Vec<Genre> {
    let keys = |key: fn(&Genre) -> &str| -> HashSet<String> {
        listed
            .iter()
            .map(|genre| folded(key(genre)))
            .filter(|key| !key.is_empty())
            .collect()
    };
    let (names, paths) = (keys(|genre| &genre.name), keys(|genre| genre.id.as_str()));
    let links = links.into_iter().filter(|link| {
        let path = link
            .id
            .as_str()
            .strip_prefix(PAGE)
            .unwrap_or(link.id.as_str());
        let path = path.strip_prefix("genre_").unwrap_or(path);
        !names.contains(&folded(&link.name)) && !paths.contains(&folded(path))
    });
    let mut seen = HashSet::new();
    listed
        .into_iter()
        .chain(links)
        .filter(|genre| seen.insert(genre.id.clone()))
        .collect()
}

/// The shelves of a Tidal page: each module that holds at least one card Sonora can draw, in the
/// order Tidal lays them out. A module without a title takes the page's own title. A card that
/// links to another `pages/` path becomes a genre, which opens the same way.
pub fn page_sections(page: &Value, user_id: &str) -> Vec<GenreSection> {
    let fallback = text(page, "title").unwrap_or_default();
    modules(page)
        .filter_map(|module| {
            let kind = text(module, "type").unwrap_or_default();
            let list = module.get("pagedList").unwrap_or(&Value::Null);
            let cards: Vec<GenreItem> = items(list)
                .iter()
                .filter_map(|item| page_card(kind, item, user_id))
                .collect();
            let title = text(module, "title").unwrap_or(fallback).to_owned();
            (!cards.is_empty()).then_some(GenreSection {
                title,
                items: cards,
                more: None,
            })
        })
        .collect()
}

/// The modules of a `/pages/...` answer, which Tidal lays out as rows of them.
fn modules(page: &Value) -> impl Iterator<Item = &Value> {
    page.get("rows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| row.get("modules").and_then(Value::as_array))
        .flatten()
}

/// One card of a page module. A page link is read first, whatever the module holds, and the
/// rest are read as the kind of the module they sit in.
fn page_card(kind: &str, item: &Value, user_id: &str) -> Option<GenreItem> {
    if let Some(genre) = page_link(item) {
        return Some(GenreItem::Genre(genre));
    }
    match kind {
        "ALBUM_LIST" => album(item).map(GenreItem::Album),
        "PLAYLIST_LIST" => playlist(item, user_id).map(GenreItem::Playlist),
        "MIX_LIST" => mix(item).map(GenreItem::Playlist),
        "TRACK_LIST" => track(item)
            .filter(|track| track.playable)
            .map(GenreItem::Track),
        "ARTIST_LIST" => artist(item).map(GenreItem::Artist),
        _ => None,
    }
}

/// A card that links to another Tidal page, as a genre whose id is that path. Only a path under
/// `pages/` counts, so a link to anything else is not a genre.
fn page_link(item: &Value) -> Option<Genre> {
    let path = text(item, "apiPath")?.trim_start_matches('/');
    if !path.starts_with(PAGE) {
        return None;
    }
    Some(Genre {
        id: ItemId::provider(path),
        name: text(item, "title")?.to_owned(),
        cover: None,
    })
}

/// A playlist out of a bare or wrapped playlist object. `user_id` decides whether the
/// listener owns it. One of the listener's comes with no owner name, which [`credit`] fills.
pub fn playlist(wrapper: &Value, user_id: &str) -> Option<Playlist> {
    let value = unwrap(wrapper);
    let id = text(value, "uuid")?.to_owned();
    let creator = value.get("creator").unwrap_or(&Value::Null);
    let owner_id = creator.get("id").and_then(self::id).unwrap_or_default();
    // Tidal's own playlists name no creator, and a listener's often do not either.
    // `id` reads Tidal's editorial creator id, zero, as no id at all.
    let editorial = owner_id.is_empty();
    let owner = text(creator, "name")
        .or_else(|| editorial.then_some("TIDAL"))
        .unwrap_or_default()
        .to_owned();
    let modified_at = text(value, "lastUpdated")
        .or_else(|| text(value, "created"))
        .and_then(calendar::seconds);
    Some(Playlist {
        revision: None,
        name: text(value, "title").unwrap_or_default().to_owned(),
        owned: !user_id.is_empty() && owner_id == user_id,
        owner,
        owner_id,
        collaborative: false,
        blend: false,
        public: value
            .get("publicPlaylist")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        cover: image(text(value, "squareImage"), SQUARE)
            .or_else(|| image(text(value, "image"), SQUARE)),
        cover_origin: music::CoverOrigin::Unknown,
        track_count: count(value, "numberOfTracks").unwrap_or(0),
        modified_at,
        id: ItemId::provider(id),
        read_only: false,
    })
}

/// Names the listener as the owner of a playlist of theirs whose creator Tidal left unnamed,
/// which it does for every playlist a listener makes.
pub fn credit(playlist: &mut Playlist, listener: &str) {
    if playlist.owned && playlist.owner.is_empty() {
        playlist.owner = listener.to_owned();
    }
}

/// A mix as a playlist the listener does not own. Its id carries `MIX` in front, so a later
/// lookup knows to ask for a mix rather than a playlist. The `v1` pages and the `v2` feed
/// spell a mix's title and images differently, so both spellings are read.
pub fn mix(value: &Value) -> Option<Playlist> {
    let id = value.get("id").and_then(id)?;
    let title = text(value, "title")
        .or_else(|| {
            value
                .get("titleTextInfo")
                .and_then(|info| text(info, "text"))
        })?
        .to_owned();
    let cover = value
        .get("images")
        .and_then(|images| images.get("MEDIUM").or_else(|| images.get("LARGE")))
        .and_then(|image| text(image, "url"))
        .or_else(|| {
            value
                .get("mixImages")
                .and_then(Value::as_array)
                .and_then(|images| images.iter().find_map(|image| text(image, "url")))
        })
        .map(str::to_owned);
    Some(Playlist {
        revision: None,
        id: ItemId::provider(format!("{MIX}{id}")),
        name: title,
        // Tidal makes every mix. Its subtitles say so in a sentence, or describe the mix.
        owner: "TIDAL".to_owned(),
        owner_id: String::new(),
        owned: false,
        collaborative: false,
        blend: false,
        public: true,
        cover,
        cover_origin: music::CoverOrigin::Unknown,
        // A mix's listing carries no count, and only its page says how many tracks it holds.
        track_count: 0,
        modified_at: None,
        read_only: false,
    })
}

/// An artist biography without Tidal's link markup. A `[wimpLink artistId="…"]Name[/wimpLink]`
/// link keeps its name, and the `<br/>` breaks become new lines.
pub fn plain_bio(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        plain.push_str(&rest[..open]);
        let Some(close) = rest[open..].find(']') else {
            rest = &rest[open..];
            break;
        };
        rest = &rest[open + close + 1..];
    }
    plain.push_str(rest);
    plain
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .trim()
        .to_owned()
}

/// When a wrapped item was added, as seconds since the epoch.
fn added(wrapper: &Value) -> Option<i64> {
    text(wrapper, "created")
        .or_else(|| text(wrapper, "dateAdded"))
        .or_else(|| text(unwrap(wrapper), "dateAdded"))
        .and_then(calendar::seconds)
}

/// The artists of a track or an album, as one line to show and as links.
fn artists_of(value: &Value) -> (String, Vec<ArtistRef>) {
    // Most answers list every artist, and a few only name the main one.
    let list: &[Value] = match value.get("artists").and_then(Value::as_array) {
        Some(list) if !list.is_empty() => list,
        _ => value
            .get("artist")
            .map(std::slice::from_ref)
            .unwrap_or_default(),
    };
    let refs: Vec<ArtistRef> = list
        .iter()
        .filter_map(|artist| {
            Some(ArtistRef {
                name: text(artist, "name")?.to_owned(),
                id: artist.get("id").and_then(id).map(ItemId::provider),
                channel: false,
            })
        })
        .collect();
    let names = refs
        .iter()
        .map(|artist| artist.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    (names, refs)
}

/// Text lowercased with its runs of whitespace made single spaces, for comparing names.
fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Text lowercased with only its letters and digits, so "Hip-Hop" and `hip_hop` compare equal.
fn folded(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether a track is a Dolby Atmos copy with no stereo version behind it. Only a Widevine
/// stream carries one, which Sonora does not play.
fn atmos_only(value: &Value) -> bool {
    value
        .get("audioModes")
        .and_then(Value::as_array)
        .is_some_and(|modes| {
            !modes.is_empty()
                && modes
                    .iter()
                    .all(|mode| mode.as_str() == Some("DOLBY_ATMOS"))
        })
}

#[cfg(test)]
mod tests {
    use music::GenreItem;
    use serde_json::json;

    use super::{
        PORTRAIT, PORTRAIT_LARGE, artist, explore_links, genre, page_sections, portrait,
        with_explore,
    };

    #[test]
    fn explore_links_follow_the_genres_with_each_id_once() {
        let listed =
            vec![genre(&json!({"path": "rock", "name": "Rock", "image": "aa-bb"})).unwrap()];
        let explore = json!({"rows": [{"modules": [
            {"type": "PAGE_LINKS_CARD_LIST", "title": "Moods", "pagedList": {"items": [
                {"type": "PAGE_LINK", "title": "Chill", "apiPath": "pages/explore_mood_chill"},
                {"type": "PAGE_LINK", "title": "Party", "apiPath": "/pages/explore_mood_party"},
                {"type": "PAGE_LINK", "title": "Chill", "apiPath": "pages/explore_mood_chill"},
                {"type": "PLAYLIST", "title": "Not a page", "apiPath": "playlists/1"}
            ]}},
            {"type": "PAGE_LINKS_CARD_LIST", "title": "Decades", "pagedList": {"items": [
                {"type": "PAGE_LINK", "title": "1990s", "apiPath": "pages/explore_decade_1990"}
            ]}}
        ]}]});
        let genres = with_explore(listed, explore_links(&explore));
        let ids: Vec<&str> = genres.iter().map(|genre| genre.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "rock",
                "pages/explore_mood_chill",
                "pages/explore_mood_party",
                "pages/explore_decade_1990"
            ]
        );
        assert_eq!(genres[1].name, "Chill");
        assert_eq!(genres[1].cover, None);
    }

    #[test]
    fn a_tidal_page_opens_as_shelves_with_its_links_as_genres() {
        let page = json!({"title": "Chill", "rows": [{"modules": [
            {"type": "PAGE_LINKS_CARD_LIST", "title": "Related", "pagedList": {"items": [
                {"type": "PAGE_LINK", "title": "Focus", "apiPath": "pages/explore_mood_focus"}
            ]}},
            {"type": "ALBUM_LIST", "title": "New albums", "pagedList": {"items": [
                {"id": 7, "title": "Quiet", "artists": [{"id": 1, "name": "A"}],
                 "cover": "aa-bb", "releaseDate": "2026-01-02"}
            ]}},
            {"type": "TRACK_LIST", "title": "Tracks", "pagedList": {"items": [
                {"id": 9, "title": "Hush", "duration": 200, "allowStreaming": true,
                 "streamReady": true, "artists": [{"id": 1, "name": "A"}],
                 "album": {"id": 7, "title": "Quiet", "cover": "aa-bb"}}
            ]}},
            {"type": "ALBUM_LIST", "pagedList": {"items": [
                {"id": 8, "title": "Untitled", "artists": [{"id": 1, "name": "A"}]}
            ]}},
            {"type": "ALBUM_LIST", "title": "Empty", "pagedList": {"items": []}}
        ]}]});
        let sections = page_sections(&page, "");
        let titles: Vec<&str> = sections
            .iter()
            .map(|section| section.title.as_str())
            .collect();
        assert_eq!(titles, ["Related", "New albums", "Tracks", "Chill"]);
        assert!(matches!(
            sections[0].items.as_slice(),
            [GenreItem::Genre(link)] if link.id.as_str() == "pages/explore_mood_focus" && link.name == "Focus"
        ));
        assert!(
            matches!(sections[1].items.as_slice(), [GenreItem::Album(album)] if album.id.as_str() == "7")
        );
        assert!(
            matches!(sections[2].items.as_slice(), [GenreItem::Track(track)] if track.playable)
        );
    }

    #[test]
    fn an_artist_without_a_portrait_is_drawn_with_the_cover_tidal_names() {
        let both = json!({"id": 1, "name": "A", "picture": "aa-bb", "selectedAlbumCoverFallback": "cc-dd"});
        assert_eq!(
            portrait(&both, PORTRAIT).as_deref(),
            Some("https://resources.tidal.com/images/aa/bb/320x320.jpg")
        );
        let unpictured =
            json!({"id": 1, "name": "A", "picture": null, "selectedAlbumCoverFallback": "cc-dd"});
        assert_eq!(
            portrait(&unpictured, PORTRAIT_LARGE).as_deref(),
            Some("https://resources.tidal.com/images/cc/dd/750x750.jpg")
        );
        assert_eq!(
            artist(&unpictured)
                .and_then(|artist| artist.cover)
                .as_deref(),
            Some("https://resources.tidal.com/images/cc/dd/320x320.jpg")
        );
        assert_eq!(portrait(&json!({"id": 1, "picture": ""}), PORTRAIT), None);
    }
}
