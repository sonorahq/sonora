//! Conversions from Deezer's wire shapes to the crate's models. The gateway answers in
//! SCREAMING_SNAKE and the public REST api in snake_case, and neither is a stable contract,
//! so every read goes through tolerant helpers rather than derived structs.

use std::time::Duration;

use music::{
    AccountChoice, Album, ArtistRef, Contributor, CoverOrigin, Credit, Genre, GenreItem,
    GenreSection, ItemId, Playlist, ReleaseType, SavedArtist, Track, TrackId, TrackMeta,
    UserProfile, calendar, escape,
};
use serde_json::Value;

/// Sets a smart tracklist's id apart from a playlist's, so a later lookup knows to ask for
/// the tracklist. Deezer names these by a word such as `discovery` rather than a number.
pub const SMART: &str = "smarttracklist:";

/// Sets a Flow's id apart from a playlist's. What follows is the Flow's config, such as
/// `default` or `chill`.
pub const FLOW: &str = "flow:";

/// Who a smart tracklist or a Flow is credited to, since Deezer makes them for the listener.
const MAKER: &str = "Deezer";

/// A track id is a numeric string. Zero and negative ids are user uploads, which the
/// streaming endpoints treat differently; the sign stays in the string.
pub fn id(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_i64().map(|number| number.to_string()))
        .filter(|id| !id.is_empty() && id != "0")
}

/// An id as the number the gateway takes in some of its calls.
pub fn numeric(id: &str) -> Value {
    id.parse::<u64>()
        .map_or_else(|_| Value::from(id), Value::from)
}

/// What a listing of either api holds, empty when there is none.
pub fn rows(listing: &Value) -> &[Value] {
    listing
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// The first non-empty string under any of `keys`.
pub fn text<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| value.get(key))?.as_str()
}

/// The first string under any of `keys` as text to show, with the HTML references some catalog
/// entries are stored with, such as `J&#039;ai`, decoded.
pub fn plain(value: &Value, keys: &[&str]) -> Option<String> {
    text(value, keys).map(|text| escape::unescape(text).into_owned())
}

/// The first fractional number under any of `keys`, spelled as a number or as a string.
pub fn decimal(value: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|key| {
        let field = value.get(key)?;
        field
            .as_f64()
            .or_else(|| field.as_str()?.trim().parse().ok())
    })
}

/// The first number under any of `keys`. A key the response omits is skipped rather than
/// ending the search, because the two apis spell the same field differently and only one of
/// the spellings is ever present.
pub fn number(value: &Value, keys: &[&str]) -> Option<u64> {
    for key in keys {
        let Some(field) = value.get(key) else {
            continue;
        };
        if let Some(number) = field.as_u64() {
            return Some(number);
        }
        if let Some(text) = field.as_str()
            && let Ok(number) = text.parse()
        {
            return Some(number);
        }
    }
    None
}

/// A unix timestamp, or a gateway `YYYY-MM-DD HH:MM:SS` / `YYYY-MM-DD` string as seconds.
fn when(value: &Value, keys: &[&str]) -> Option<i64> {
    if let Some(at) = number(value, keys) {
        return Some(at as i64);
    }
    keys.iter().find_map(|key| {
        value
            .get(*key)
            .and_then(Value::as_str)
            .and_then(calendar::seconds)
    })
}

/// The signed-in account from the `USER` of `deezer.getUserData`. A refused arl answers user
/// id 0, which comes back as an empty id.
pub fn profile(user: &Value) -> UserProfile {
    let id = id(&user["USER_ID"]).unwrap_or_default();
    UserProfile {
        page: Some(id.clone()).filter(|id| !id.is_empty()),
        id,
        display_name: plain(user, &["BLOG_NAME"]).unwrap_or_else(|| "Deezer".to_owned()),
        avatar: image("user", text(user, &["USER_PICTURE"]), 300),
    }
}

/// An account from either api. The public api links to a blank picture for an account that has
/// none, which is left out.
pub fn account(value: &Value) -> Option<Contributor> {
    let id = value.get("USER_ID").or_else(|| value.get("id"))?;
    let id = self::id(id)?;
    let avatar = image("user", text(value, &["USER_PICTURE"]), 500).or_else(|| {
        text(value, &["picture_big"])
            .filter(|url| !url.contains("/user//"))
            .map(str::to_owned)
    });
    Some(Contributor {
        name: plain(value, &["BLOG_NAME", "name"])
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| id.clone()),
        avatar,
        id,
    })
}

/// Whether the `DATA` of an account's page belongs to one that shows nothing to the listener,
/// being private, deleted or blocked. The web player decides it the same way.
pub fn hidden(data: &Value) -> bool {
    !truthy(data, &["IS_PUBLIC"])
        || truthy(data, &["IS_BLOCKED"])
        || text(&data["USER"], &["ACTIVATION"]) == Some("2")
}

/// One member of `deezer.getChildAccounts` as a profile to pick, captioned the way the web
/// player captions it. None for a member without an id.
pub fn family_profile(member: &Value) -> Option<AccountChoice> {
    Some(AccountChoice {
        id: id(&member["USER_ID"])?,
        name: plain(member, &["BLOG_NAME"]).unwrap_or_else(|| "Deezer".to_owned()),
        detail: plain(&member["EXTRA_FAMILY"], &["CAPTION"])
            .filter(|caption| !caption.trim().is_empty()),
    })
}

/// The `https://cdn-images.dzcdn.net/images/<kind>/<md5>/<size>x<size>-000000-80-0-0.jpg`
/// cover url Deezer builds from a picture hash. None when the field holds something other
/// than a hash, which is the caller's cue to fall back to a url field.
pub fn image(kind: &str, md5: Option<&str>, size: u32) -> Option<String> {
    let md5 = md5?.trim();
    if !hashed(md5) {
        return None;
    }
    Some(format!(
        "https://cdn-images.dzcdn.net/images/{kind}/{md5}/{size}x{size}-000000-80-0-0.jpg"
    ))
}

/// Chooses a smaller square size that still covers `edge` for a supported Deezer image URL.
/// Returns `None` if no smaller size applies.
pub fn thumbnail_at(url: &str, edge: u32) -> Option<String> {
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    if !matches!(host, "cdn-images.dzcdn.net" | "e-cdns-images.dzcdn.net") {
        return None;
    }
    let (folder, file) = path.strip_prefix("images/")?.rsplit_once('/')?;
    let (sides, tail) = file.split_once('-')?;
    let (width, height) = sides.split_once('x')?;
    if width != height || !tail.ends_with(".jpg") {
        return None;
    }
    let side = music::cover::thumbnail_side(edge, width.parse().ok()?)?;
    Some(format!(
        "https://{host}/images/{folder}/{side}x{side}-{tail}"
    ))
}

/// Whether a picture field is the hash an image url is built from. The public api answers
/// several of them with a link to the image instead, and a link cannot stand in for a hash.
/// A collage is several hashes joined by `-`, so each part is checked on its own.
fn hashed(value: &str) -> bool {
    !value.is_empty()
        && value
            .split('-')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn cover(value: &Value, size: u32) -> Option<String> {
    let md5 = text(value, &["md5_image", "ALB_PICTURE", "picture"]);
    image("cover", md5, size)
        .or_else(|| text(value, &["cover_big", "picture_big"]).map(str::to_owned))
}

fn artist_picture(value: &Value, size: u32) -> Option<String> {
    let md5 = text(value, &["picture", "ART_PICTURE"]);
    image("artist", md5, size).or_else(|| text(value, &["picture_big"]).map(str::to_owned))
}

/// Every artist a track credits, joined for display and as refs. A gateway track lists them
/// with their ids under ARTISTS and a full public-api track under `contributors`, so those come
/// first. The contributor names, then the single artist, cover listings that carry neither.
fn artists_of(value: &Value) -> (String, Vec<ArtistRef>) {
    let listed: Vec<ArtistRef> = ["ARTISTS", "contributors"]
        .iter()
        .find_map(|key| value.get(key).and_then(Value::as_array))
        .into_iter()
        .flatten()
        .filter_map(|artist| {
            Some(ArtistRef {
                name: plain(artist, &["ART_NAME", "name"])?,
                id: artist
                    .get("ART_ID")
                    .or_else(|| artist.get("id"))
                    .and_then(id)
                    .map(ItemId::provider),
                channel: false,
            })
        })
        .collect();
    if !listed.is_empty() {
        let names: Vec<&str> = listed.iter().map(|artist| artist.name.as_str()).collect();
        return (names.join(", "), listed);
    }
    if let Some(list) = value
        .get("SNG_CONTRIBUTORS")
        .and_then(|contributors| {
            contributors
                .get("main_artist")
                .or_else(|| contributors.get("mainartist"))
        })
        .and_then(Value::as_array)
        && !list.is_empty()
    {
        let names: Vec<String> = list
            .iter()
            .filter_map(Value::as_str)
            .map(|name| escape::unescape(name).into_owned())
            .collect();
        let single = value
            .get("ART_ID")
            .and_then(id)
            .map(|artist_id| (names.clone(), artist_id));
        let refs = match (single, names.len()) {
            (Some((names, artist_id)), 1) => vec![ArtistRef {
                name: names[0].clone(),
                id: Some(ItemId::provider(artist_id)),
                channel: false,
            }],
            _ => names
                .iter()
                .map(|name| ArtistRef {
                    name: name.clone(),
                    id: None,
                    channel: false,
                })
                .collect(),
        };
        return (names.join(", "), refs);
    }
    if let Some(artist) = value.get("artist")
        && let Some(name) = plain(artist, &["name"])
    {
        return (
            name.clone(),
            vec![ArtistRef {
                name,
                id: artist.get("id").and_then(id).map(ItemId::provider),
                channel: false,
            }],
        );
    }
    let name = plain(value, &["ART_NAME", "artist_name"]).unwrap_or_default();
    let refs = match name.is_empty() {
        true => Vec::new(),
        false => vec![ArtistRef {
            name: name.clone(),
            id: value.get("ART_ID").and_then(id).map(ItemId::provider),
            channel: false,
        }],
    };
    (name, refs)
}

/// Whether the first field under any of `keys` is set, spelled as a bool, a number or a string.
pub fn truthy(value: &Value, keys: &[&str]) -> bool {
    keys.iter()
        .find_map(|key| value.get(key))
        .map(|field| match field {
            Value::Bool(flag) => *flag,
            Value::Number(number) => number.as_i64() != Some(0),
            Value::String(text) => matches!(text.as_str(), "1" | "true"),
            _ => false,
        })
        .unwrap_or(false)
}

/// A track's full title and its version. The gateway names a track without its version and
/// hands the version over in a field of its own, so the two are joined here and a track keeps
/// one name whichever api listed it. The public api's title already ends with its version.
fn versioned(title: &str, version: Option<&str>) -> (String, String) {
    let version = version.map(str::trim).filter(|version| !version.is_empty());
    match version {
        Some(version) if !title.contains(version) => {
            (format!("{title} {version}"), version.to_owned())
        }
        Some(version) => (title.to_owned(), version.to_owned()),
        None => (title.to_owned(), String::new()),
    }
}

/// Who wrote, produced and engineered a song, read from the contributors `song.getData` lists by
/// role, after the track's own artists. Empty when Deezer names nobody beyond the main artists,
/// so the song page keeps crediting the artists by itself.
pub fn credits(value: &Value, artists: &[ArtistRef]) -> Vec<Credit> {
    let Some(contributors) = value.get("SNG_CONTRIBUTORS").and_then(Value::as_object) else {
        return Vec::new();
    };
    let others: Vec<Credit> = contributors
        .iter()
        .filter(|(key, _)| !matches!(key.as_str(), "main_artist" | "mainartist"))
        .flat_map(|(key, names)| {
            // Deezer keys its roles by their DDEX codes, save for a few of its own.
            let role = match key.as_str() {
                "author" => "Lyricist".to_owned(),
                "artist" => "Performer".to_owned(),
                "featuring" | "featured_artist" => "Featured artist".to_owned(),
                other => crate::ddex::role(other)
                    .unwrap_or_else(|| Credit::role_name(&other.replace('_', " "))),
            };
            names
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|name| escape::unescape(name.trim()).into_owned())
                .filter(|name| !name.is_empty())
                // Its plain artists repeat the track's own, once by name and once as the
                // joined line, so only the other performers are kept.
                .filter(|name| key != "artist" || !names_track_artists(name, artists))
                .map(move |name| Credit {
                    name,
                    role: role.clone(),
                    id: None,
                    section: None,
                })
                .collect::<Vec<_>>()
        })
        .collect();
    if others.is_empty() {
        return Vec::new();
    }
    // The track's artists keep their ids, but only those Deezer lists as main artists are
    // credited as one. The rest are guests, whom the contributors name as featured.
    let main: Vec<&str> = ["main_artist", "mainartist"]
        .iter()
        .filter_map(|key| contributors.get(*key).and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    artists
        .iter()
        .map(|artist| {
            let leads = main.is_empty()
                || main
                    .iter()
                    .any(|name| escape::unescape(name.trim()).eq_ignore_ascii_case(&artist.name));
            Credit {
                name: artist.name.clone(),
                role: match leads {
                    true => "Main artist",
                    false => "Featured artist",
                }
                .to_owned(),
                id: artist.id.clone(),
                section: None,
            }
        })
        .chain(others)
        .collect()
}

/// Whether `name` is one of the track's artists or several of them joined into one line.
fn names_track_artists(name: &str, artists: &[ArtistRef]) -> bool {
    let mut names: Vec<&str> = artists.iter().map(|artist| artist.name.as_str()).collect();
    // The longest first, so `Earth, Wind & Fire` goes before any shorter name inside it.
    names.sort_by_key(|name| std::cmp::Reverse(name.len()));
    let mut rest = name.to_lowercase();
    for artist in names.into_iter().filter(|artist| !artist.is_empty()) {
        rest = rest.replace(&artist.to_lowercase(), "");
    }
    rest.chars()
        .all(|c| c == ',' || c == '&' || c.is_whitespace())
}

/// One track from either api. Anything the response omits falls back to a neutral default;
/// `duration` is the one field every listing answers.
pub fn track(value: &Value) -> Option<Track> {
    let track_id = value
        .get("SNG_ID")
        .or_else(|| value.get("id"))
        .and_then(id)?;
    let (name, subtitle) = versioned(
        &plain(value, &["SNG_TITLE", "title", "TITLE"]).unwrap_or_default(),
        plain(value, &["VERSION", "title_version"]).as_deref(),
    );
    let (artists, artist_refs) = artists_of(value);
    let album = value.get("album").cloned().unwrap_or(Value::Null);
    let mut track = Track {
        id: Some(TrackId::Provider(track_id)),
        name,
        playable: truthy(value, &["readable"])
            || !value
                .get("readable")
                .map(|flag| flag.is_boolean())
                .unwrap_or(false),
        artists: artists.into(),
        artist_refs: artist_refs.into(),
        album: plain(&album, &["title"])
            .or_else(|| plain(value, &["ALB_TITLE"]))
            .unwrap_or_default()
            .into(),
        // a Deezer track names its own artists, never the album's
        album_artist: Default::default(),
        album_id: album
            .get("id")
            .and_then(id)
            .or_else(|| value.get("ALB_ID").and_then(id))
            .map(ItemId::provider),
        cover: cover(&album, 300)
            .or_else(|| cover(value, 300))
            .map(Into::into),
        duration: music::length(Duration::from_secs(
            number(value, &["DURATION", "duration"]).unwrap_or(0),
        )),
        added_at: when(value, &["ADDED_AT", "time_add", "DATE_ADD"]),
        release_date: text(value, &["PHYSICAL_RELEASE_DATE", "release_date"])
            .or_else(|| text(&album, &["release_date"]))
            .and_then(music::ReleaseDate::parse),
        meta: TrackMeta {
            isrc: plain(value, &["ISRC", "isrc"]),
            bpm: value
                .get("bpm")
                .and_then(|bpm| bpm.as_f64().or_else(|| bpm.as_str()?.parse().ok()))
                .map(|bpm| bpm as f32)
                .filter(|bpm| bpm.is_finite() && *bpm > 0.),
            ..TrackMeta::default()
        }
        .into(),
        popularity: number(value, &["RANK", "rank", "RANK_SNG"])
            .map(|rank| (rank / 10_000).min(100) as u32)
            .unwrap_or(0),
        explicit: truthy(value, &["explicit_lyrics", "EXPLICIT_LYRICS"]),
        track_number: number(value, &["TRACK_NUMBER", "track_position"]).unwrap_or(0) as u32,
        disc_number: number(value, &["DISK_NUMBER", "disk_number"]).unwrap_or(1) as u32,
        ..Track::default()
    };
    track.mark_subtitle(&subtitle);
    Some(track)
}

/// A play of the listening history, with the moment it was played as when it was added, which is
/// how the app's history reads a play.
pub fn played(value: &Value) -> Option<Track> {
    let mut track = track(value)?;
    track.added_at = when(value, &["TS"]);
    Some(track)
}

pub fn track_list(value: &Value) -> Vec<Track> {
    value
        .get("data")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(track).collect())
        .unwrap_or_default()
}

/// Files a track listed on its album's own tracklist under that album. Such a listing leaves
/// out the album each track belongs to, so its title, id and cover come from the album.
pub fn shelve(track: &mut Track, album: &Album) {
    if track.album.is_empty() {
        track.album = album.name.as_str().into();
    }
    if track.album_id.is_none() {
        track.album_id = Some(ItemId::provider(album.id.as_str()));
    }
    if track.cover.is_none() {
        track.cover = album.cover.as_deref().map(Into::into);
    }
}

/// One album from either api.
pub fn album(value: &Value) -> Option<Album> {
    let album_id = value
        .get("ALB_ID")
        .or_else(|| value.get("id"))
        .and_then(id)?;
    let (artists, artist_refs) = artists_of(value);
    let release = text(
        value,
        &[
            "release_date",
            "PHYSICAL_RELEASE_DATE",
            "DIGITAL_RELEASE_DATE",
        ],
    )
    .unwrap_or_default();
    let year = release
        .split('-')
        .next()
        .and_then(|year| year.parse().ok())
        .unwrap_or(0);
    Some(Album {
        explicit: explicit_album(value),
        id: ItemId::provider(album_id),
        name: plain(value, &["ALB_TITLE", "title"]).unwrap_or_default(),
        artists,
        artist_refs,
        cover: cover(value, 300),
        cover_large: cover(value, 1200),
        release_type: match text(value, &["record_type"]) {
            Some("single") => ReleaseType::Single,
            Some("ep") => ReleaseType::Ep,
            Some("compile") => ReleaseType::Compilation,
            _ => ReleaseType::Album,
        },
        year,
        track_count: number(value, &["NB_TRAK", "nb_tracks"]).unwrap_or(0) as u32,
        release_date: music::ReleaseDate::parse(release),
        label: plain(value, &["label", "LABEL"]).unwrap_or_default(),
        copyrights: Vec::new(),
        added_at: when(value, &["ADDED_AT", "time_add", "DATE_ADD"]),
    })
}

/// Whether a listing marks an album explicit. Cards, search and album pages of the gateway leave the
/// flag out and only give the status, where 1 is explicit and 4 is explicit in part.
fn explicit_album(value: &Value) -> bool {
    truthy(value, &["explicit_lyrics", "EXPLICIT_LYRICS"])
        || value
            .get("EXPLICIT_ALBUM_CONTENT")
            .and_then(|content| number(content, &["EXPLICIT_LYRICS_STATUS"]))
            .is_some_and(|status| matches!(status, 1 | 4))
}

/// One album from Deezer's GraphQL api, which credits no artist here. Its date is the day the
/// album first came out, whichever edition this is.
pub fn release(value: &Value) -> Option<Album> {
    let date = text(value, &["releaseDate"]).and_then(music::ReleaseDate::parse);
    let cover = |size: &str| value["cover"][size][0].as_str().map(str::to_owned);
    Some(Album {
        id: ItemId::provider(value.get("id").and_then(id)?),
        name: plain(value, &["displayTitle"])?,
        explicit: truthy(value, &["isExplicit"]),
        release_type: match text(value, &["type"]) {
            Some("SINGLES") => ReleaseType::Single,
            Some("EP") => ReleaseType::Ep,
            _ => ReleaseType::Album,
        },
        cover: cover("small"),
        cover_large: cover("large"),
        year: date.map_or(0, |date| date.year() as i32),
        track_count: number(value, &["tracksCount"]).unwrap_or(0) as u32,
        release_date: date,
        ..Album::default()
    })
}

/// One playlist, from `deezer.pageProfile`, `deezer.pagePlaylist` or the public api.
pub fn playlist(value: &Value, user_id: &str) -> Option<Playlist> {
    let playlist_id = value
        .get("PLAYLIST_ID")
        .or_else(|| value.get("id"))
        .and_then(id)?;
    // a fetched playlist names its owner `creator`, one found by search names it `user`
    let creator = value.get("creator").or_else(|| value.get("user"));
    let owner = text(value, &["PARENT_USERNAME", "CREATOR_NAME"])
        .or_else(|| {
            creator
                .and_then(|creator| creator.get("name"))
                .and_then(Value::as_str)
        })
        .unwrap_or_default();
    let owner_id = text(value, &["PARENT_USER_ID"])
        .map(str::to_owned)
        .or_else(|| creator.and_then(|creator| creator.get("id")).and_then(id))
        .unwrap_or_default();
    // a playlist with no picture of its own answers with a collage of four album hashes, and
    // PICTURE_TYPE is what says the url is built under `cover` rather than `playlist`
    let md5 = text(value, &["PLAYLIST_PICTURE", "picture"]);
    let picture_type = text(value, &["PICTURE_TYPE"]);
    let cover_origin = match (picture_type, md5) {
        (Some("cover"), _) => CoverOrigin::Provider,
        (Some("playlist"), Some(_)) => CoverOrigin::Own { fallback: None },
        _ => CoverOrigin::Unknown,
    };
    let kind = picture_type.unwrap_or("playlist");
    Some(Playlist {
        revision: None,
        id: ItemId::provider(playlist_id),
        name: plain(value, &["TITLE", "title"]).unwrap_or_default(),
        owner: escape::unescape(owner).into_owned(),
        owner_id: owner_id.clone(),
        owned: !owner_id.is_empty() && owner_id == user_id,
        collaborative: false,
        blend: false,
        // 0 is public, 1 private and 2 collaborative
        public: number(value, &["STATUS"])
            .map(|status| status != 1)
            .unwrap_or_else(|| truthy(value, &["public"])),
        cover: image(kind, md5, 300)
            .or_else(|| text(value, &["picture_medium"]).map(str::to_owned)),
        cover_origin,
        track_count: number(value, &["NB_SONG", "nb_tracks"]).unwrap_or(0) as u32,
        modified_at: when(value, &["DATE_MOD"]),
        read_only: false,
    })
}

/// One saved (favorite) artist.
pub fn saved_artist(value: &Value) -> Option<SavedArtist> {
    let artist_id = value
        .get("ART_ID")
        .or_else(|| value.get("id"))
        .and_then(id)?;
    Some(SavedArtist {
        id: ItemId::provider(artist_id),
        name: plain(value, &["ART_NAME", "name"]).unwrap_or_default(),
        cover: artist_picture(value, 300),
        added_at: when(value, &["ADDED_AT", "time_add", "DATE_ADD"]),
    })
}

/// The sections of a `page.get` answer that hold at least one card Sonora can draw, in the
/// order Deezer lays them out. A section without a title takes `fallback`, which is how a
/// module page names its one untitled grid.
pub fn sections(page: &Value, user_id: &str, fallback: &str) -> Vec<GenreSection> {
    page.get("sections")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|section| {
            let items: Vec<GenreItem> = section
                .get("items")
                .and_then(Value::as_array)?
                .iter()
                .filter_map(|item| card(item, user_id))
                .collect();
            let title = plain(section, &["title"])
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| fallback.to_owned());
            (!items.is_empty()).then_some(GenreSection {
                title,
                items,
                more: None,
            })
        })
        .collect()
}

/// One card of a `page.get` section. The `data` under it is the same gateway record the rest
/// of the gateway answers with, except for a Flow and a channel, which only the card describes
/// in full.
fn card(item: &Value, user_id: &str) -> Option<GenreItem> {
    let data = item.get("data")?;
    match text(item, &["type"])? {
        "album" => album(data).map(GenreItem::Album),
        "playlist" => playlist(data, user_id).map(GenreItem::Playlist),
        "artist" => saved_artist(data).map(GenreItem::Artist),
        "track" => track(data).map(GenreItem::Track),
        "smarttracklist" => smart_tracklist(data).map(GenreItem::Playlist),
        "flow" => flow(item).map(GenreItem::Playlist),
        "channel" => channel(item).map(GenreItem::Genre),
        _ => None,
    }
}

/// A smart tracklist as a playlist, from a home card or the `DATA` of
/// `deezer.pageSmartTracklist`. Every daily mix is titled `daily`, so the generated title
/// tells them apart, with the date it ends in left out.
pub fn smart_tracklist(value: &Value) -> Option<Playlist> {
    let smart_id = text(value, &["SMARTTRACKLIST_ID"]).filter(|id| !id.is_empty())?;
    let name = text(value, &["AUTO_GENERATED_TITLE"])
        .map(undated)
        .filter(|name| !name.is_empty())
        .or_else(|| text(value, &["TITLE"]))
        .unwrap_or(smart_id);
    let cover = value.get("COVER").and_then(|cover| {
        image(
            text(cover, &["TYPE"]).unwrap_or("cover"),
            text(cover, &["MD5"]),
            300,
        )
    });
    Some(made(
        format!("{SMART}{smart_id}"),
        name,
        cover,
        number(value, &["NB_SONG"]).unwrap_or(0) as u32,
    ))
}

/// A Flow card as a playlist. The card's `data` names the Flow but leaves its picture to the
/// card itself.
pub fn flow(item: &Value) -> Option<Playlist> {
    let data = item.get("data").unwrap_or(&Value::Null);
    let config = text(item, &["id"])
        .or_else(|| text(data, &["id"]))
        .filter(|id| !id.is_empty())?;
    let name = text(item, &["title"])
        .or_else(|| text(data, &["title"]))
        .unwrap_or("Flow");
    Some(made(format!("{FLOW}{config}"), name, picture(item, 300), 0))
}

/// A channel card as a genre whose id is the page path `page.get` opens it by, such as
/// `channels/metal`. A card that leads anywhere else, such as the concerts page, is left out.
fn channel(item: &Value) -> Option<Genre> {
    let path = text(item, &["target"])?.trim_start_matches('/');
    if !path.starts_with("channels/") {
        return None;
    }
    let data = item.get("data").unwrap_or(&Value::Null);
    let name = text(item, &["title"]).or_else(|| text(data, &["title", "name"]))?;
    let cover = picture(item, 300).or_else(|| {
        let linked = item.get("image_linked_item")?;
        image(
            text(linked, &["type"]).unwrap_or("playlist"),
            text(linked, &["md5"]),
            300,
        )
    });
    Some(Genre {
        id: ItemId::provider(path),
        name: escape::unescape(name).into_owned(),
        cover,
    })
}

/// The first picture a card lists.
fn picture(item: &Value, size: u32) -> Option<String> {
    let first = item.get("pictures")?.as_array()?.first()?;
    image(
        text(first, &["type"]).unwrap_or("cover"),
        text(first, &["md5"]),
        size,
    )
}

/// A playlist Deezer makes for the listener rather than one a user owns.
fn made(id: String, name: &str, cover: Option<String>, track_count: u32) -> Playlist {
    Playlist {
        revision: None,
        id: ItemId::provider(id),
        name: escape::unescape(name).into_owned(),
        owner: MAKER.to_owned(),
        owner_id: String::new(),
        owned: false,
        collaborative: false,
        blend: false,
        public: true,
        cover,
        cover_origin: CoverOrigin::Unknown,
        track_count,
        modified_at: None,
        read_only: false,
    }
}

/// A generated title without the ` - 31.10.2026` it ends in, whatever the date's format.
fn undated(title: &str) -> &str {
    match title.rsplit_once(" - ") {
        Some((name, date))
            if date.bytes().any(|byte| byte.is_ascii_digit())
                && date
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || b"./-".contains(&byte)) =>
        {
            name.trim()
        }
        _ => title.trim(),
    }
}

/// The music channels of the `channels/explore` page. Podcasts are not something Sonora
/// plays, so the podcasts channel goes, and so does any section where a channel's picture
/// comes from a podcast, which is how the podcast categories show.
pub fn explore(page: &Value) -> Vec<Genre> {
    page.get("sections")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|section| section.get("items")?.as_array())
        .filter(|items| {
            !items.iter().any(|item| {
                item.get("image_linked_item")
                    .and_then(|linked| text(linked, &["type"]))
                    == Some("talk")
            })
        })
        .flatten()
        .filter(|item| text(item, &["type"]) == Some("channel"))
        .filter_map(channel)
        .filter(|genre| genre.id.as_str() != "channels/podcasts")
        .collect()
}

/// When the songs a gateway tracklist still holds back unlock, in Unix seconds, while that is
/// ahead. Deezer stamps the instant on the streaming rights of each held-back song.
pub fn unlocks_at(songs: &Value) -> Option<i64> {
    let now = jiff::Timestamp::now().as_second();
    songs
        .as_array()?
        .iter()
        .filter_map(|song| {
            let rights = song.get("RIGHTS")?;
            ["STREAM_SUB_TIMESTAMP", "STREAM_ADS_TIMESTAMP"]
                .iter()
                .find_map(|key| rights.get(key)?.as_i64())
        })
        .filter(|at| *at > now)
        .max()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{account, album, hidden, playlist};

    #[test]
    fn an_account_reads_the_same_from_both_apis() {
        let gateway = json!({ "USER_ID": "42", "BLOG_NAME": "Some &amp; One", "USER_PICTURE": "" });
        let public = json!({
            "id": 42,
            "name": "Some & One",
            "picture_big": "https://cdn-images.dzcdn.net/images/user//500x500-000000-80-0-0.jpg",
        });
        let read = account(&gateway).unwrap();

        assert_eq!(Some(&read), account(&public).as_ref());
        assert_eq!(read.name, "Some & One");
        assert_eq!(read.avatar, None);
    }

    #[test]
    fn a_private_a_blocked_and_a_deleted_account_are_hidden() {
        let page = |public, blocked, activation| {
            hidden(&json!({
                "IS_PUBLIC": public,
                "IS_BLOCKED": blocked,
                "USER": { "ACTIVATION": activation },
            }))
        };

        assert!(!page(true, false, "1"));
        assert!(page(false, false, "1"));
        assert!(page(true, true, "1"));
        assert!(page(true, false, "2"));
    }

    #[test]
    fn an_album_is_explicit_by_its_flag_or_its_status() {
        let explicit = |mut row: serde_json::Value| {
            row["id"] = json!(1);
            album(&row).unwrap().explicit
        };
        let status =
            |status| json!({ "EXPLICIT_ALBUM_CONTENT": { "EXPLICIT_LYRICS_STATUS": status } });

        assert!(explicit(json!({ "explicit_lyrics": true })));
        assert!(explicit(json!({ "EXPLICIT_LYRICS": "1" })));
        assert!(!explicit(json!({ "EXPLICIT_LYRICS": "0" })));
        assert!(explicit(status(1)));
        assert!(explicit(status(4)));
        // edited, and a rating nobody gave
        assert!(!explicit(status(3)));
        assert!(!explicit(status(6)));
    }

    #[test]
    fn only_a_playlist_of_status_one_is_private() {
        let public = |status| {
            let row = json!({ "PLAYLIST_ID": "1", "TITLE": "Mix", "STATUS": status });
            playlist(&row, "").unwrap().public
        };

        assert!(public(0));
        assert!(!public(1));
        assert!(public(2));
    }
}
