//! Conversions from Tidal's wire shapes to the crate's models. The api is not a published
//! contract and fields come and go between endpoints, so every read goes through tolerant
//! helpers rather than derived structs.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use jiff::SignedDuration;
use jiff::civil::Date;
use music::{
    Album, ArtistRef, Contributor, Credit, Follower, Genre, GenreItem, GenreSection, ItemId,
    Playlist, ReleaseType, SavedArtist, Track, TrackId, calendar, editions,
};
use serde_json::{Value, json};

/// The cover size used in lists, and the one used on a page header.
pub const COVER: u32 = 320;
pub const COVER_LARGE: u32 = 1280;
/// The square portrait sizes Tidal serves artists at.
pub const PORTRAIT: u32 = 320;
pub const PORTRAIT_LARGE: u32 = 750;
/// The square sizes Tidal serves playlist images at.
pub const SQUARE: u32 = 320;

/// What a mix id carries in front, to tell it from a playlist uuid.
pub const MIX: &str = "mix:";
/// What the id of an account carries in front when it is the id of the account's artist page
/// rather than its user id.
pub const ACCOUNT: &str = "artist:";
/// Where Tidal serves every picture, by its uuid with each `-` turned into a `/`.
const TIDAL_IMAGES: &str = "https://resources.tidal.com/images/";
/// The size a genre image is asked for at. Tidal cuts genre art at 3:2 and has no square cut.
const GENRE: &str = "640x426";
/// The media tag of an album whose master Tidal serves in hi-res.
const HIRES: &str = "HIRES_LOSSLESS";
/// What Tidal titles the module of an album page that lists the other versions of the album, in the
/// language every request asks for.
const OTHER_VERSIONS: &str = "Other versions";
/// The fewest tracks a release Tidal calls a single has to hold to be read as an EP.
const EP_TRACKS: u32 = 4;

/// An album as a catalogue listing reads it, before [`distinct`] folds the masters of one
/// release into one.
#[derive(Clone)]
pub struct Release {
    album: Album,
    twin: Twin,
    hires: bool,
    atmos_only: bool,
    popularity: u64,
}

/// The other versions of an album, as [`versions`] finds them.
pub struct Versions {
    /// The versions to show, plainest first and each of them once.
    pub shown: Vec<Album>,
    /// Every release that is the album or a version of it, the ones not shown included.
    pub ids: HashSet<ItemId>,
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

/// Who is around an artist page, with the wide picture on top of it. A count Tidal keeps to
/// itself is left out.
#[derive(Default)]
pub struct Standing {
    pub followers: Option<u64>,
    pub following: Option<u64>,
    pub banner: Option<String>,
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
        duration: music::length(Duration::from_secs(number(value, "duration").unwrap_or(0))),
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
        explicit: value
            .get("explicit")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        id: ItemId::provider(id),
        name: text(value, "title")?.to_owned(),
        artists,
        artist_refs,
        cover: image(cover, COVER),
        cover_large: image(cover, COVER_LARGE),
        release_type: release_type(value),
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

/// What kind of release an album object is. Tidal files many EPs as singles, so a single of
/// `EP_TRACKS` or more is read as an EP. A single with that many B-sides becomes one too.
fn release_type(value: &Value) -> ReleaseType {
    match text(value, "type") {
        Some("SINGLE") if count(value, "numberOfTracks").unwrap_or(0) >= EP_TRACKS => {
            ReleaseType::Ep
        }
        Some("SINGLE") => ReleaseType::Single,
        Some("EP") => ReleaseType::Ep,
        Some("COMPILATION") => ReleaseType::Compilation,
        _ => ReleaseType::Album,
    }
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
    Some(Release {
        album,
        twin,
        hires,
        atmos_only: atmos_only(value),
        popularity: number(value, "popularity").unwrap_or(0),
    })
}

pub fn release_list(page: &Value) -> Vec<Release> {
    items(page).iter().filter_map(release).collect()
}

/// The part of a page of releases that came out from `since` onwards, and whether an older one
/// follows it. Tidal lists releases newest first, so nothing after that one is new enough.
pub fn released_since(mut releases: Vec<Release>, since: Date) -> (Vec<Release>, bool) {
    let older = releases.iter().position(|release| {
        let day = release.album.release_date.and_then(|date| date.full_day());
        day.is_some_and(|day| day < since)
    });
    if let Some(older) = older {
        releases.truncate(older);
    }
    (releases, older.is_some())
}

/// The album an album page is about, then the other versions Tidal lists on it. It names five at
/// most and knows some that no name tells, such as `emails i can't send fwd:`.
pub fn page_versions(page: &Value) -> Vec<Release> {
    let header = modules(page).filter_map(|module| module.get("album"));
    let listed = modules(page)
        .filter(|module| text(module, "title") == Some(OTHER_VERSIONS))
        .flat_map(|module| items(module.get("pagedList").unwrap_or(&Value::Null)));
    header.chain(listed).filter_map(release).collect()
}

/// The other versions of the album `album_id`: what goes by its name among `releases`, then the
/// ones Tidal `named` with what goes by theirs. A clean and an explicit master are two versions,
/// while masters that differ only in hi-res are one, and one in Dolby Atmos alone is not shown
/// since it cannot play.
pub fn versions(mut releases: Vec<Release>, named: Vec<Release>, album_id: &str) -> Versions {
    let own = ItemId::provider(album_id);
    let mut roots = vec![own.clone()];
    for release in named {
        roots.push(release.album.id.clone());
        if !releases
            .iter()
            .any(|held| held.album.id == release.album.id)
        {
            releases.push(release);
        }
    }
    let albums: Vec<Album> = releases
        .iter()
        .map(|release| release.album.clone())
        .collect();
    let name = albums
        .iter()
        .find(|album| album.id == own)
        .map_or("", |album| album.name.as_str());
    let mut ids = HashSet::new();
    let mut found = Vec::new();
    for root in roots {
        let others = editions::versions(&albums, &root);
        for id in std::iter::once(root).chain(others.into_iter().map(|album| album.id)) {
            if ids.insert(id.clone()) {
                found.push(id);
            }
        }
    }

    let mut related: HashMap<ItemId, Release> = releases
        .into_iter()
        .filter(|release| !release.atmos_only && ids.contains(&release.album.id))
        .map(|release| (release.album.id.clone(), release))
        .collect();
    let master = |release: &Release| (release.twin.clone(), release.album.explicit);
    let open = related.get(&own).map(master);
    let mut shown: Vec<Release> = Vec::new();
    for release in found.iter().filter_map(|id| related.remove(id)) {
        let copy = Some(master(&release));
        if copy == open {
            continue;
        }
        let rank = |release: &Release| (release.hires, release.popularity);
        match shown.iter_mut().find(|held| Some(master(held)) == copy) {
            Some(held) if rank(&release) > rank(held) => *held = release,
            Some(_) => {}
            None => shown.push(release),
        }
    }
    Versions {
        shown: editions::merged(
            name,
            shown.into_iter().map(|release| release.album).collect(),
            Vec::new(),
        ),
        ids,
    }
}

/// The releases that are none of `ids`.
pub fn without(mut releases: Vec<Release>, ids: &HashSet<ItemId>) -> Vec<Release> {
    releases.retain(|release| !ids.contains(&release.album.id));
    releases
}

/// The releases Tidal files as albums, out of a listing that holds the EPs and singles too.
pub fn full_length(mut releases: Vec<Release>) -> Vec<Release> {
    releases.retain(|release| {
        !matches!(
            release.album.release_type,
            ReleaseType::Single | ReleaseType::Ep
        )
    });
    releases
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
                    |release: &Release| (release.album.explicit, release.hires, release.popularity);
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

/// The releases of a catalogue listing apart from those in Dolby Atmos alone, newest first. The
/// masters [`distinct`] folds stay apart, since one can hold a song the others lack, and the one it
/// prefers comes first among the releases of a day.
pub fn masters(mut releases: Vec<Release>) -> Vec<Album> {
    releases.retain(|release| !release.atmos_only);
    releases.sort_by_key(|release| {
        Reverse((release.album.explicit, release.hires, release.popularity))
    });
    music::newest_first(releases.into_iter().map(|release| release.album).collect())
}

/// The songs of `releases` out of an answer of Tidal's published api that came with
/// `items.artists`. The answer carries only the first songs of a long release, so a release whose
/// songs are not all there is left out.
pub fn release_songs(answer: &Value, releases: &[Album]) -> HashMap<ItemId, Vec<Track>> {
    let listed = answer["data"].as_array().into_iter().flatten();
    listed
        .filter_map(|row| {
            let id = text(row, "id")?;
            let release = releases.iter().find(|release| release.id.as_str() == id)?;
            let items = &row["relationships"]["items"];
            let songs: Vec<Track> = items["data"]
                .as_array()?
                .iter()
                .filter(|item| text(item, "type") == Some("tracks"))
                .map(|item| published_track(answer, item, release))
                .collect::<Option<_>>()?;
            let whole =
                items["links"].get("next").is_none() && songs.len() >= release.track_count as usize;
            whole.then(|| (release.id.clone(), songs))
        })
        .collect()
}

/// A track of Tidal's published api, put into the shape [`track`] reads. `item` is its row in the
/// track list of `release`. One whose artists are not all in the answer is not read.
fn published_track(answer: &Value, item: &Value, release: &Album) -> Option<Track> {
    let id = text(item, "id")?;
    let object = included(answer, "tracks", id)?;
    let about = &object["attributes"];
    let credited = &object["relationships"]["artists"];
    if credited["links"].get("next").is_some() {
        return None;
    }
    let artists: Vec<Value> = credited["data"]
        .as_array()?
        .iter()
        .map(|artist| {
            let id = text(artist, "id")?;
            let name = text(&included(answer, "artists", id)?["attributes"], "name")?;
            Some(json!({ "id": id, "name": name }))
        })
        .collect::<Option<_>>()?;
    let streams = about["availability"]
        .as_array()
        .is_some_and(|ways| ways.iter().any(|way| way.as_str() == Some("STREAM")));
    let length: SignedDuration = text(about, "duration")?.parse().ok()?;
    let mut track = track(&json!({
        "id": id,
        "title": about["title"],
        "version": about["version"],
        "isrc": about["isrc"],
        "explicit": about["explicit"],
        "ai": about["ai"],
        "duration": length.as_secs(),
        "popularity": decimal(about, "popularity").map(|share| (share * 100.0).round()),
        "allowStreaming": streams,
        "audioModes": about["mediaTags"],
        "trackNumber": item["meta"]["trackNumber"],
        "volumeNumber": item["meta"]["volumeNumber"],
        "artists": artists,
    }))?;
    track.album = release.name.as_str().into();
    track.album_id = Some(release.id.clone());
    track.cover = release.cover.as_deref().map(Into::into);
    Some(track)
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
/// Only an account's playlist gets an owner id. The creator of an artist's is an artist, and
/// Tidal's own have none.
pub fn playlist(wrapper: &Value, user_id: &str) -> Option<Playlist> {
    let value = unwrap(wrapper);
    let id = text(value, "uuid")?.to_owned();
    let creator = value.get("creator").unwrap_or(&Value::Null);
    let creator_id = creator.get("id").and_then(self::id).unwrap_or_default();
    // Tidal's own playlists name no creator, and a listener's often do not either.
    // `id` reads Tidal's editorial creator id, zero, as no id at all.
    let editorial = creator_id.is_empty();
    let owner_id = match text(value, "type") {
        Some("ARTIST") => String::new(),
        _ => creator_id,
    };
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
            .unwrap_or_else(|| text(value, "sharingLevel") == Some("PUBLIC")),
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

/// What an account is called: its name, or its `@handle` when it gave none.
pub fn account_name(value: &Value) -> Option<String> {
    text(value, "name")
        .map(str::to_owned)
        .or_else(|| text(value, "handle").map(|handle| format!("@{handle}")))
}

/// An account's picture, which a profile wraps in an object and an artist page does not.
pub fn avatar(value: &Value, size: u32) -> Option<String> {
    let picture = value.get("picture")?;
    image(
        text(picture, "url").or_else(|| text(value, "picture")),
        size,
    )
}

/// An account out of its profile or its artist page, under the `id` it was asked for by. One
/// without any name shows that id.
pub fn account(value: &Value, id: &str, size: u32) -> Contributor {
    Contributor {
        name: account_name(value).unwrap_or_else(|| id.to_owned()),
        avatar: avatar(value, size),
        id: id.to_owned(),
    }
}

/// The songs an account uploaded itself, from its artist page.
pub fn uploads(page: &Value) -> Vec<Track> {
    items(page)
        .iter()
        .filter(|module| text(module, "moduleId") == Some("ARTIST_TRACK_UPLOADS"))
        .flat_map(items)
        .filter_map(|card| track(card.get("data")?))
        .collect()
}

/// Whether an artist page holds music of its own, rather than only what an account shows.
pub fn puts_out_music(page: &Value) -> bool {
    items(page)
        .iter()
        .flat_map(items)
        .any(|card| matches!(text(card, "type"), Some("ALBUM" | "TRACK")))
}

/// Reads an artist of Tidal's published api that came with its `bannerArt`.
pub fn standing(answer: &Value) -> Standing {
    let artist = &answer["data"];
    Standing {
        followers: number(&artist["attributes"], "numberOfFollowers"),
        following: number(&artist["attributes"], "numberOfFollowing"),
        banner: artwork(answer, artist, "bannerArt", |width, height| width > height),
    }
}

/// The accounts and artists on one page of a followers or following listing, in its order. All
/// of them are artist pages to Tidal. Only an account follows others, so one that has a count of
/// those is an account, unless Tidal says that it stands for an artist too.
pub fn members(answer: &Value) -> Vec<Follower> {
    let listed = answer["data"].as_array().into_iter().flatten();
    listed
        .filter_map(|row| {
            let id = text(row, "id")?;
            let artist = included(answer, "artists", id)?;
            let about = &artist["attributes"];
            let account = match text(about, "ownerType") {
                Some(owner) => owner == "USER",
                None => about.get("numberOfFollowing").is_some(),
            };
            Some(Follower {
                who: Contributor {
                    id: format!("{ACCOUNT}{id}"),
                    name: account_name(about)?,
                    avatar: artwork(answer, artist, "profileArt", |width, height| {
                        width == height && width <= u64::from(PORTRAIT)
                    }),
                },
                artist: (!account).then(|| ItemId::provider(id)),
            })
        })
        .collect()
}

/// The object an answer of Tidal's published api carries beside its data.
fn included<'a>(answer: &'a Value, kind: &str, id: &str) -> Option<&'a Value> {
    answer["included"]
        .as_array()?
        .iter()
        .find(|object| text(object, "id") == Some(id) && text(object, "type") == Some(kind))
}

/// The largest file that `fits` of the picture `owner` links to as `relation`. Tidal lists the
/// files from the largest down.
fn artwork(
    answer: &Value,
    owner: &Value,
    relation: &str,
    fits: impl Fn(u64, u64) -> bool,
) -> Option<String> {
    let id = text(&owner["relationships"][relation]["data"][0], "id")?;
    let files = &included(answer, "artworks", id)?["attributes"]["files"];
    files
        .as_array()?
        .iter()
        .find(|file| {
            let side = |key| number(&file["meta"], key).unwrap_or(0);
            fits(side("width"), side("height"))
        })
        .and_then(|file| text(file, "href"))
        .map(str::to_owned)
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

/// Text lowercased with its runs of whitespace made single spaces and its apostrophes straight,
/// for comparing names.
fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('’', "'")
        .to_lowercase()
}

/// Text lowercased with only its letters and digits, so "Hip-Hop" and `hip_hop` compare equal.
fn folded(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether a track or an album is a Dolby Atmos copy with no stereo version behind it. Only a Widevine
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
    use jiff::civil::date;
    use music::{GenreItem, ItemId, ReleaseType};
    use serde_json::json;

    use super::{
        PORTRAIT, PORTRAIT_LARGE, account, album, artist, explore_links, genre, masters, members,
        page_sections, page_versions, playlist, portrait, release_list, release_songs,
        released_since, versions, with_explore,
    };

    #[test]
    fn new_releases_end_at_the_first_older_one() {
        let page = json!({"items": [
            {"id": 1, "title": "New", "releaseDate": "2026-12-04"},
            {"id": 2, "title": "On the day", "releaseDate": "2026-06-23"},
            {"id": 3, "title": "Old", "releaseDate": "2026-06-22"},
            {"id": 4, "title": "Older", "releaseDate": "2020-01-01"}
        ]});
        let kept = |since| {
            let (releases, older) = released_since(release_list(&page), since);
            (releases.len(), older)
        };
        assert_eq!(kept(date(2026, 6, 23)), (2, true));
        assert_eq!(kept(date(2020, 1, 1)), (4, false));
    }

    #[test]
    fn a_release_an_answer_cuts_short_is_left_out() {
        let release = |id: &str, tracks: u32| {
            album(&json!({"id": id, "title": "Pike", "cover": "aa-bb", "numberOfTracks": tracks}))
                .unwrap()
        };
        let row = |id: &str, track: &str, links: serde_json::Value| {
            json!({"id": id, "relationships": {"items": {"links": links, "data": [
                {"id": track, "type": "tracks", "meta": {"volumeNumber": 2, "trackNumber": 3}},
                {"id": "11", "type": "videos", "meta": {"volumeNumber": 2, "trackNumber": 4}}
            ]}}})
        };
        let answer = json!({
            "data": [
                row("1", "10", json!({})),
                row("2", "10", json!({"next": "/more"})),
                row("3", "10", json!({})),
                row("4", "12", json!({}))
            ],
            "included": [
                {"id": "10", "type": "tracks",
                 "attributes": {"title": "Hush", "version": "Live", "isrc": "X", "duration": "PT1H2M3S",
                                "popularity": 0.546, "explicit": true, "availability": ["STREAM"],
                                "mediaTags": ["LOSSLESS"]},
                 "relationships": {"artists": {"data": [{"id": "7", "type": "artists"}]}}},
                {"id": "12", "type": "tracks",
                 "attributes": {"title": "Cut", "duration": "PT3M", "availability": ["STREAM"]},
                 "relationships": {"artists": {"data": [{"id": "7", "type": "artists"},
                                                        {"id": "8", "type": "artists"}]}}},
                {"id": "7", "type": "artists", "attributes": {"name": "Buckethead"}}
            ]
        });
        let releases = [("1", 1), ("2", 1), ("3", 2), ("4", 1)].map(|(id, n)| release(id, n));
        let songs = release_songs(&answer, &releases);
        assert_eq!(songs.len(), 1);
        let [song] = songs[&ItemId::provider("1")].as_slice() else {
            panic!("the video counts as a song");
        };
        assert_eq!(song.name, "Hush (Live)");
        assert_eq!(song.duration.as_secs(), 3723);
        assert_eq!((song.disc_number, song.track_number), (2, 3));
        assert_eq!(song.popularity, 55);
        assert_eq!(&*song.album, "Pike");
        assert_eq!(&*song.artists, "Buckethead");
        assert!(song.playable && song.explicit);
    }

    #[test]
    fn an_atmos_master_never_stands_in_for_the_stereo_one() {
        let twin = |id: u32, mode: &str, popularity: u32| {
            json!({"id": id, "title": "Seeing Green", "releaseDate": "2021-05-14", "numberOfTracks": 1,
                   "audioModes": [mode], "popularity": popularity})
        };
        let page = json!({"items": [
            twin(1, "STEREO", 10), twin(2, "DOLBY_ATMOS", 90), twin(3, "STEREO", 20)
        ]});
        let ids: Vec<ItemId> = masters(release_list(&page))
            .into_iter()
            .map(|album| album.id)
            .collect();
        assert_eq!(ids, ["3", "1"].map(ItemId::provider));
    }

    #[test]
    fn a_single_as_long_as_an_ep_is_one() {
        let kind = |kind: &str, tracks: u32| {
            let value = json!({"id": 1, "title": "A", "type": kind, "numberOfTracks": tracks});
            album(&value).unwrap().release_type
        };
        assert_eq!(kind("SINGLE", 3), ReleaseType::Single);
        assert_eq!(kind("SINGLE", 4), ReleaseType::Ep);
        assert_eq!(kind("EP", 2), ReleaseType::Ep);
        assert_eq!(kind("ALBUM", 6), ReleaseType::Album);
    }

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

    #[test]
    fn only_an_accounts_playlist_names_an_owner_to_open() {
        let read = |kind: &str, creator| {
            let row = json!({ "uuid": "p", "title": "Mix", "type": kind, "creator": creator });
            let playlist = playlist(&row, "42").unwrap();
            (playlist.owner, playlist.owner_id, playlist.owned)
        };
        let owned = |owner: &str, id: &str, owned| (owner.to_owned(), id.to_owned(), owned);

        assert_eq!(read("USER", json!({ "id": 42 })), owned("", "42", true));
        assert_eq!(
            read("USER", json!({ "id": 7, "name": "Someone" })),
            owned("Someone", "7", false)
        );
        assert_eq!(
            read("ARTIST", json!({ "id": 42, "name": "A Band" })),
            owned("A Band", "", false)
        );
        assert_eq!(
            read("EDITORIAL", json!({ "id": 0 })),
            owned("TIDAL", "", false)
        );
    }

    #[test]
    fn a_picture_is_read_bare_and_out_of_its_object() {
        let bare = json!({ "handle": "someone", "picture": "a-b" });
        let wrapped = json!({ "handle": "someone", "picture": { "url": "a-b" } });
        let read = account(&bare, "7", PORTRAIT);

        assert_eq!(read, account(&wrapped, "7", PORTRAIT));
        assert_eq!(read.name, "@someone");
        assert_eq!(
            read.avatar.as_deref(),
            Some("https://resources.tidal.com/images/a/b/320x320.jpg")
        );
        assert_eq!(account(&json!({}), "7", PORTRAIT).name, "7");
    }

    #[test]
    fn a_circle_tells_accounts_from_artists_and_keeps_its_order() {
        let artist = |id: &str, about| json!({ "id": id, "type": "artists", "attributes": about });
        let mut pictured = artist("1", json!({ "name": "Fan", "ownerType": "USER" }));
        pictured["relationships"] = json!({ "profileArt": { "data": [{ "id": "art" }] } });
        let answer = json!({
            "data": [{ "id": "1" }, { "id": "2" }, { "id": "3" }, { "id": "4" }, { "id": "5" }],
            "included": [
                artist("5", json!({ "name": "Fan with songs", "ownerType": "MIXED", "numberOfFollowing": 3 })),
                artist("4", json!({ "name": "Unclaimed" })),
                artist("3", json!({ "handle": "quiet", "numberOfFollowing": 0 })),
                artist("2", json!({ "name": "Band", "ownerType": "LABEL" })),
                pictured,
                { "id": "art", "type": "artworks", "attributes": { "files": [
                    { "href": "750", "meta": { "width": 750, "height": 750 } },
                    { "href": "320", "meta": { "width": 320, "height": 320 } },
                ] } },
            ],
        });
        let read = members(&answer);
        let shown: Vec<_> = read
            .iter()
            .map(|member| {
                let artist = member.artist.as_ref().map(|id| id.as_str());
                (member.who.id.as_str(), member.who.name.as_str(), artist)
            })
            .collect();

        assert_eq!(
            shown,
            [
                ("artist:1", "Fan", None),
                ("artist:2", "Band", Some("2")),
                ("artist:3", "@quiet", None),
                ("artist:4", "Unclaimed", Some("4")),
                ("artist:5", "Fan with songs", Some("5")),
            ]
        );
        assert_eq!(read[0].who.avatar.as_deref(), Some("320"));
    }

    #[test]
    fn versions_are_the_masters_of_an_album_that_differ_to_a_listener() {
        let row = |id: u64, title: &str, tracks: u32, explicit: bool, tag: &str| {
            json!({
                "id": id,
                "title": title,
                "type": "ALBUM",
                "numberOfTracks": tracks,
                "releaseDate": "2022-07-15",
                "explicit": explicit,
                "audioModes": [match tag { "DOLBY_ATMOS" => tag, _ => "STEREO" }],
                "mediaMetadata": { "tags": [tag] },
                "artists": [{ "id": 4751756, "name": "Sabrina Carpenter" }],
            })
        };
        let listing = json!({ "items": [
            row(1, "emails i can't send fwd:", 17, true, "LOSSLESS"),
            row(2, "emails i can’t send fwd:", 17, true, "HIRES_LOSSLESS"),
            row(3, "emails i can't send", 13, true, "HIRES_LOSSLESS"),
            row(4, "emails i can't send", 13, true, "LOSSLESS"),
            row(5, "emails i can't send", 13, false, "LOSSLESS"),
            row(6, "emails i can't send", 13, false, "HIRES_LOSSLESS"),
            row(7, "emails i can't send", 13, true, "DOLBY_ATMOS"),
            row(8, "emails i can't send (Deluxe)", 15, true, "LOSSLESS"),
            row(9, "Singular Act I", 8, false, "LOSSLESS"),
        ] });
        let page = json!({ "rows": [
            { "modules": [{
                "type": "ALBUM_HEADER",
                "title": "",
                "album": row(4, "emails i can't send", 13, true, "LOSSLESS"),
            }] },
            { "modules": [{
                "type": "ALBUM_LIST",
                "title": "Other versions",
                "pagedList": { "items": [
                    row(2, "emails i can’t send fwd:", 17, true, "HIRES_LOSSLESS"),
                ] },
            }] },
            { "modules": [{
                "type": "ALBUM_LIST",
                "title": "More Albums by Sabrina Carpenter",
                "pagedList": { "items": [row(9, "Singular Act I", 8, false, "LOSSLESS")] },
            }] },
        ] });
        let found = |album_id| {
            let found = versions(release_list(&listing), page_versions(&page), album_id);
            let shown: Vec<_> = found
                .shown
                .iter()
                .map(|album| album.id.to_string())
                .collect();
            (shown, found.ids.len())
        };
        assert_eq!(found("4"), (vec!["6".into(), "8".into(), "2".into()], 8));
        // A page of the Atmos master still leads to the one that plays.
        assert_eq!(found("7").0, ["3", "6", "8", "2"]);
    }
}
