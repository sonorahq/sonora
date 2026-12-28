//! api-v2's JSON turned into the app's models.
//!
//! Every read is tolerant: a field api-v2 leaves out or sets to `null` falls back to the
//! model's default rather than failing the whole row.

use std::sync::Arc;
use std::time::Duration;

use music::features::BannerShape;
use music::{
    Album, ArtistProfile, ArtistRef, Comment, Contributor, Credit, Engagement, Genre, GenreItem,
    ItemId, Playlist, ReleaseDate, ReleaseType, SavedArtist, Track, TrackId, TrackMeta, UserDetail,
    UserProfile, calendar,
};
use serde_json::Value;

/// What the urn of a playlist SoundCloud makes itself starts with: its stations, the mixes it
/// makes for the listener and its genre charts. Such a playlist keeps its urn as its id.
pub(crate) const SYSTEM: &str = "soundcloud:system-playlists:";

/// The size lists and cards show a picture at.
pub(crate) const LISTED: &str = "t500x500";

/// The size of a header picture, the biggest sndcdn makes from every upload.
pub(crate) const LARGE: &str = "t1080x1080";

/// The size of the upload itself, which keeps its own file type.
pub(crate) const ORIGINAL: &str = "original";

/// The size of an artist's banner, the wide picture across the top of their profile, which is
/// the size the web player draws it at.
const BANNER: &str = "t2480x520";
/// The shape of that banner.
pub(crate) const BANNER_SHAPE: BannerShape = BannerShape(2480, 520);

/// The sizes sndcdn names a picture by at the end of its file name, as in
/// `artworks-…-large.jpg`. Any of them can be swapped for another.
const SIZES: &[&str] = &[
    "mini",
    "tiny",
    "small",
    "badge",
    "t67x67",
    "large",
    "t120x120",
    "t200x200",
    "t300x300",
    "crop",
    "t500x500",
    "t1080x1080",
    "t1240x260",
    "t2480x520",
    "original",
];

/// What the picture of an account that never set one is called. It reads as no picture, so
/// the app shows initials instead.
const NO_AVATAR: &str = "default_avatar";

/// The signed-in account, from `/me`.
pub(crate) fn profile(me: &Value) -> UserProfile {
    let id = me
        .get("id")
        .and_then(Value::as_u64)
        .map(|it| it.to_string())
        .unwrap_or_default();
    let name = text(me, "full_name")
        .filter(|it| !it.trim().is_empty())
        .or_else(|| text(me, "username"))
        .unwrap_or_default()
        .to_owned();
    UserProfile {
        page: Some(id.clone()).filter(|id| !id.is_empty()),
        id,
        display_name: name,
        avatar: text(me, "avatar_url").map(str::to_owned),
    }
}

/// A string field, when present.
pub(crate) fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

/// A numeric id as text, written as a number or as a string of digits.
pub(crate) fn id(value: &Value) -> Option<String> {
    match value {
        Value::Number(number) => number.as_u64().map(|it| it.to_string()),
        Value::String(text) if is_number(text) => Some(text.clone()),
        _ => None,
    }
}

/// A numeric id, as [`id`] reads it, naming one of SoundCloud's own items.
pub(crate) fn item(value: &Value) -> Option<ItemId> {
    id(value).map(ItemId::provider)
}

/// Whether `text` is a numeric id.
pub(crate) fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// The rows of an answer: a listing's `collection`, or the bare array a batch answers with.
pub(crate) fn rows(answer: &Value) -> &[Value] {
    answer
        .get("collection")
        .unwrap_or(answer)
        .as_array()
        .map_or(&[], Vec::as_slice)
}

/// Whether a playlist lists this track by no more than its id, as it does every track past its
/// first few. The rest has to come from a batch read of the ids.
pub(crate) fn stub(track: &Value) -> bool {
    track.get("title").is_none()
}

/// How listeners took to `track`, by the counts it carries.
pub(crate) fn engagement(track: &Value) -> Engagement {
    Engagement {
        likes: track["likes_count"].as_u64(),
        reposts: track["reposts_count"].as_u64(),
        comments: track["comment_count"].as_u64(),
        closed: track["commentable"].as_bool() == Some(false),
    }
}

/// What the uploader wrote about `track` on its page, or `None` when they left it blank.
pub(crate) fn description(track: &Value) -> Option<String> {
    shown(track, "description").map(str::to_owned)
}

/// The record label `track` names as its own, or `None` when it names none.
pub(crate) fn label(track: &Value) -> Option<String> {
    shown(track, "label_name").map(str::to_owned)
}

/// A track, or `None` for a [`stub`].
pub(crate) fn track(value: &Value) -> Option<Track> {
    if stub(value) {
        return None;
    }
    let id = id(&value["id"])?;
    let user = &value["user"];
    let uploader = text(user, "username").unwrap_or_default();
    let publisher = &value["publisher_metadata"];
    let credited = shown(publisher, "artist").unwrap_or(uploader);
    let released = shown(value, "release_date").or_else(|| shown(value, "display_date"));
    let album = album_title(value);
    Some(Track {
        album_id: album.map(|_| ItemId::provider(format!("{TRACK_ALBUM}{id}"))),
        id: Some(TrackId::Provider(id)),
        name: text(value, "title").unwrap_or_default().to_owned(),
        playable: playable(value),
        artists: credited.into(),
        artist_refs: credits(credited, user).into(),
        album: album.unwrap_or_default().into(),
        cover: artwork(value, LISTED)
            .or_else(|| avatar(user, LISTED))
            .map(Arc::from),
        duration: millis(value, "full_duration")
            .or_else(|| millis(value, "duration"))
            .unwrap_or_default(),
        release_date: released.and_then(ReleaseDate::parse),
        explicit: explicit(value),
        genres: shown(value, "genre")
            .map(|genre| vec![genre.to_owned()])
            .unwrap_or_default(),
        meta: TrackMeta {
            playcount: value["playback_count"].as_u64(),
            isrc: shown(publisher, "isrc").map(str::to_owned),
            tags: tags(text(value, "tag_list").unwrap_or_default()),
            ..TrackMeta::default()
        }
        .into(),
        ..Track::default()
    })
}

/// Whether the publisher marks the track explicit. A [`stub`] says nothing and is not.
fn explicit(track: &Value) -> bool {
    track["publisher_metadata"]["explicit"]
        .as_bool()
        .unwrap_or(false)
}

/// Whether the account hears the whole track. api-v2 answers each account with its own
/// `policy`: `BLOCK` where the track cannot play, and `SNIP` where only a 30 second preview
/// does, as for a Go+ track on an account without Go+.
pub(crate) fn playable(track: &Value) -> bool {
    !matches!(text(track, "policy"), Some("BLOCK" | "SNIP"))
        && track["streamable"].as_bool() != Some(false)
}

/// A track a listing wraps with the moment it entered the listing, as the likes do.
pub(crate) fn liked(item: &Value) -> Option<Track> {
    let mut track = track(&item["track"])?;
    track.added_at = text(item, "created_at").and_then(calendar::seconds);
    Some(track)
}

/// Every track of a page of likes, newest first.
pub(crate) fn liked_tracks(page: &Value) -> Vec<Track> {
    rows(page).iter().filter_map(liked).collect()
}

/// Every comment of a page of a track's comments, in the order SoundCloud lists them.
pub(crate) fn comments(page: &Value) -> Vec<Comment> {
    rows(page).iter().filter_map(comment).collect()
}

/// A user as a comment names them: their id, name and a small picture.
pub(crate) fn person(user: &Value) -> Option<Contributor> {
    Some(Contributor {
        id: id(&user["id"])?,
        name: text(user, "username").unwrap_or_default().to_owned(),
        avatar: avatar(user, "t120x120"),
    })
}

/// One comment on a track. One with nothing to read is left out.
pub(crate) fn comment(value: &Value) -> Option<Comment> {
    let body = text(value, "body")?.trim();
    if body.is_empty() {
        return None;
    }
    let user = &value["user"];
    Some(Comment {
        id: id(&value["id"])?,
        author: person(user).unwrap_or_default(),
        body: body.to_owned(),
        at: value["timestamp"].as_u64().map(Duration::from_millis),
        posted: text(value, "created_at").and_then(calendar::seconds),
        mention: text(user, "permalink").map(|permalink| format!("@{permalink}")),
        ..Comment::default()
    })
}

/// A play of the play history, with the moment it was played as when it was added, which is
/// how the app's history reads a play.
pub(crate) fn played(item: &Value) -> Option<Track> {
    let mut track = track(&item["track"])?;
    track.added_at = item["played_at"].as_i64().map(|at| at / 1000);
    Some(track)
}

/// A playlist the listener can open, SoundCloud's own included. `me` is the signed-in user's
/// id, which tells the listener's own playlists apart. An album reads as a playlist too.
pub(crate) fn playlist(value: &Value, me: &str) -> Option<Playlist> {
    if system(value) {
        return system_playlist(value);
    }
    let user = &value["user"];
    let owner_id = id(&user["id"])
        .or_else(|| id(&value["user_id"]))
        .unwrap_or_default();
    let public = match text(value, "sharing") {
        Some(sharing) => sharing == "public",
        None => value["public"].as_bool().unwrap_or(true),
    };
    Some(Playlist {
        id: item(&value["id"])?,
        name: text(value, "title").unwrap_or_default().to_owned(),
        owner: text(user, "username").unwrap_or_default().to_owned(),
        owned: !owner_id.is_empty() && owner_id == me,
        owner_id,
        public,
        cover: set_cover(value, LISTED),
        track_count: count(value),
        modified_at: text(value, "last_modified").and_then(calendar::seconds),
        ..Playlist::default()
    })
}

/// A playlist SoundCloud makes itself, such as a station, a mix or a genre chart. It picks its
/// own tracks, so nobody adds or moves any, and it belongs to no account.
pub(crate) fn system_playlist(value: &Value) -> Option<Playlist> {
    let urn = text(value, "urn")
        .or_else(|| text(value, "id"))
        .filter(|urn| urn.starts_with(SYSTEM))?;
    let maker = &value["user"];
    let title = shown(value, "title");
    let short = shown(value, "short_title");
    // "Related tracks: Bleed" reads as "Bleed" over "Related tracks", and a station as its
    // artist over "Artist station", the way SoundCloud's own cards put them
    let kind = title
        .zip(short)
        .and_then(|(title, short)| title.strip_suffix(short))
        .map(|prefix| prefix.trim_end_matches([':', ' ', '-']).trim())
        .filter(|prefix| !prefix.is_empty())
        .or_else(|| shown(value, "short_description"));
    Some(Playlist {
        id: ItemId::provider(urn),
        name: short.or(title).unwrap_or_default().to_owned(),
        owner: kind
            .or_else(|| text(maker, "username"))
            .unwrap_or_default()
            .to_owned(),
        public: value["is_public"].as_bool().unwrap_or(true),
        cover: artwork(value, LISTED).or_else(|| {
            text(value, "calculated_artwork_url")
                .map(|url| sized(url, LISTED).unwrap_or_else(|| url.to_owned()))
        }),
        track_count: count(value),
        modified_at: text(value, "last_updated").and_then(calendar::seconds),
        read_only: true,
        ..Playlist::default()
    })
}

/// Whether a playlist row is one SoundCloud makes itself.
pub(crate) fn system(value: &Value) -> bool {
    text(value, "kind") == Some("system-playlist")
        || text(value, "urn").is_some_and(|urn| urn.starts_with(SYSTEM))
}

/// Whether a playlist row is a release rather than a playlist.
pub(crate) fn is_album(value: &Value) -> bool {
    value["is_album"].as_bool().unwrap_or(false)
}

/// A release: on SoundCloud an album, an EP, a single or a compilation is a playlist that says
/// which it is. It counts as explicit when one of the songs it lists in full does.
pub(crate) fn album(value: &Value) -> Option<Album> {
    let user = &value["user"];
    let released = shown(value, "release_date")
        .or_else(|| shown(value, "published_at"))
        .or_else(|| shown(value, "display_date"))
        .and_then(ReleaseDate::parse);
    let release_type = match text(value, "set_type") {
        Some("ep") => ReleaseType::Ep,
        Some("single") => ReleaseType::Single,
        Some("compilation") => ReleaseType::Compilation,
        _ => ReleaseType::Album,
    };
    Some(Album {
        id: item(&value["id"])?,
        name: text(value, "title").unwrap_or_default().to_owned(),
        artists: text(user, "username").unwrap_or_default().to_owned(),
        artist_refs: credit(user).into_iter().collect(),
        cover: set_cover(value, LISTED).or_else(|| avatar(user, LISTED)),
        cover_large: set_cover(value, LARGE).or_else(|| avatar(user, LARGE)),
        release_type,
        year: released.map_or(0, |date| date.year() as i32),
        track_count: count(value),
        release_date: released,
        label: shown(value, "label_name").unwrap_or_default().to_owned(),
        explicit: rows(&value["tracks"]).iter().any(explicit),
        ..Album::default()
    })
}

/// What names a track standing among an artist's releases as a single of its own, in place of
/// a set's id.
pub(crate) const TRACK_RELEASE: &str = "soundcloud:tracks:";

/// What names the release a track came out on, in place of a set's id, while all the track
/// carries is the release's title. Opening it finds the set, or the track as a single.
pub(crate) const TRACK_ALBUM: &str = "soundcloud:track-album:";

/// The title of the release the publisher says `track` came out on.
pub(crate) fn album_title(track: &Value) -> Option<&str> {
    shown(&track["publisher_metadata"], "album_title")
}

/// A title as two uploads of one song, or a set and the release a track names, share it:
/// lowercase, with its words one space apart.
pub(crate) fn plain(title: &str) -> String {
    title
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// `title` without a note in brackets at its end, such as an old upload's "(NOW on ITUNES!!)".
/// A title that is nothing but the note stays whole.
pub(crate) fn bare(title: &str) -> &str {
    let title = title.trim_end();
    let open = match title.chars().last() {
        Some(')') => '(',
        Some(']') => '[',
        _ => return title,
    };
    match title.rfind(open).map(|at| title[..at].trim_end()) {
        Some(rest) if !rest.is_empty() => rest,
        _ => title,
    }
}

/// A track the artist uploaded outside their sets, as a single among their releases.
pub(crate) fn single(value: &Value) -> Option<Album> {
    let track = track(value)?;
    let id = id(&value["id"])?;
    let user = &value["user"];
    Some(Album {
        id: ItemId::provider(format!("{TRACK_RELEASE}{id}")),
        name: track.name,
        artists: track.artists.to_string(),
        artist_refs: track.artist_refs.to_vec(),
        cover: track.cover.as_deref().map(str::to_owned),
        cover_large: artwork(value, LARGE).or_else(|| avatar(user, LARGE)),
        release_type: ReleaseType::Single,
        year: track.release_date.map_or(0, |date| date.year() as i32),
        track_count: 1,
        release_date: track.release_date,
        explicit: track.explicit,
        ..Album::default()
    })
}

/// An artist the listener follows or found: on SoundCloud any user.
pub(crate) fn saved_artist(user: &Value) -> Option<SavedArtist> {
    Some(SavedArtist {
        id: item(&user["id"])?,
        name: text(user, "username").unwrap_or_default().to_owned(),
        cover: avatar(user, LISTED),
        added_at: None,
    })
}

/// The header of a user's artist page.
pub(crate) fn artist_profile(user: &Value) -> ArtistProfile {
    ArtistProfile {
        name: text(user, "username").unwrap_or_default().to_owned(),
        cover_large: avatar(user, LARGE),
        biography: shown(user, "description").map(str::to_owned),
    }
}

/// A user's account page, without what the listener's own session adds to it.
pub(crate) fn account(user: &Value) -> Option<UserDetail> {
    let who = Contributor {
        avatar: avatar(user, LISTED),
        ..person(user)?
    };
    // the page of someone who uploaded nothing says no more than their profile
    let uploads = user["track_count"].as_u64().unwrap_or_default();
    Some(UserDetail {
        handle: shown(user, "permalink")
            .filter(|handle| !handle.eq_ignore_ascii_case(&who.name))
            .map(str::to_owned),
        about: shown(user, "description").map(str::to_owned),
        url: shown(user, "permalink_url").map(str::to_owned),
        banner: banner(user),
        followers: user["followers_count"].as_u64(),
        following: user["followings_count"].as_u64(),
        artist: item(&user["id"]).filter(|_| uploads > 0),
        who,
        ..UserDetail::default()
    })
}

/// What a row of a user's likes or reposts wraps: a track, a playlist or a release.
pub(crate) fn wrapped(row: &Value, me: &str) -> Option<GenreItem> {
    ["track", "playlist"]
        .iter()
        .find_map(|kind| genre_item(&row[*kind], me))
}

/// The wide picture a user put across the top of their profile.
pub(crate) fn banner(user: &Value) -> Option<String> {
    let visual = user["visuals"]["visuals"].as_array()?.first()?;
    let url = text(visual, "visual_url")?;
    Some(sized(url, BANNER).unwrap_or_else(|| url.to_owned()))
}

/// A genre chart as a genre to browse. It keeps its urn as its id.
pub(crate) fn genre(value: &Value) -> Option<Genre> {
    let chart = system_playlist(value)?;
    Some(Genre {
        id: chart.id,
        name: chart.name,
        cover: chart.cover,
    })
}

/// One card of a home shelf, whatever it holds.
pub(crate) fn genre_item(value: &Value, me: &str) -> Option<GenreItem> {
    match text(value, "kind")? {
        "track" => track(value).map(GenreItem::Track),
        "user" => saved_artist(value).map(GenreItem::Artist),
        "system-playlist" => system_playlist(value).map(GenreItem::Playlist),
        "playlist" if is_album(value) => album(value).map(GenreItem::Album),
        "playlist" => playlist(value, me).map(GenreItem::Playlist),
        _ => None,
    }
}

/// A playlist of the listener's library listing (`me/library/all`) that someone else made:
/// a liked playlist, or a liked mix or station of SoundCloud's own. Albums and the listener's
/// own playlists are read elsewhere.
pub(crate) fn liked_playlist(item: &Value, me: &str) -> Option<Playlist> {
    match text(item, "type")? {
        "playlist-like" if !is_album(&item["playlist"]) => playlist(&item["playlist"], me),
        "system-playlist-like" => system_playlist(&item["system_playlist"]),
        _ => None,
    }
}

/// A release of the listener's library listing, liked or their own, with when it got there.
pub(crate) fn library_album(item: &Value) -> Option<Album> {
    let release = &item["playlist"];
    if !matches!(text(item, "type")?, "playlist" | "playlist-like") || !is_album(release) {
        return None;
    }
    let mut album = album(release)?;
    album.added_at = text(item, "created_at").and_then(calendar::seconds);
    Some(album)
}

/// `url` with its size swapped for `size`. sndcdn serves every picture at a fixed set of
/// sizes, named at the end of the file name, as in `artworks-…-large.jpg`. `None` for a url of
/// any other shape, such as the covers SoundCloud draws for its own mixes.
pub(crate) fn sized(url: &str, size: &str) -> Option<String> {
    let (head, file) = url.rsplit_once('/')?;
    let host = head.strip_prefix("https://")?;
    if !host.starts_with('i') || !host.ends_with(".sndcdn.com") || host.contains('/') {
        return None;
    }
    let (stem, rest) = file.rsplit_once('-')?;
    let (token, extension) = rest.split_once('.')?;
    SIZES
        .contains(&token)
        .then(|| format!("{head}/{stem}-{size}.{extension}"))
}

/// The tags of a `tag_list`, where tags are separated by spaces and a tag of several words is
/// quoted. Machine tags such as `soundcloud:source=web-record` are left out.
pub(crate) fn tags(list: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    let mut rest = list.trim();
    while !rest.is_empty() {
        let (tag, after) = match rest.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
            None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        let tag = tag.trim();
        let machine = tag.contains(':') && tag.contains('=');
        if !tag.is_empty() && !machine && !tags.iter().any(|kept| kept.eq_ignore_ascii_case(tag)) {
            tags.push(tag.to_owned());
        }
        rest = after.trim_start();
    }
    tags
}

/// A picture field at `size`, kept as it is when its url names no size.
pub(crate) fn artwork(value: &Value, size: &str) -> Option<String> {
    let url = shown(value, "artwork_url")?;
    Some(sized(url, size).unwrap_or_else(|| url.to_owned()))
}

/// A user's picture at `size`, unless they never set one.
fn avatar(user: &Value, size: &str) -> Option<String> {
    picture(shown(user, "avatar_url")?, size)
}

/// The user picture at `url` at `size`, unless it is the one SoundCloud draws for whoever never
/// set one.
pub(crate) fn picture(url: &str, size: &str) -> Option<String> {
    (!url.is_empty() && !url.contains(NO_AVATAR))
        .then(|| sized(url, size).unwrap_or_else(|| url.to_owned()))
}

/// The cover of a set, which falls back to the first of its tracks it lists in full, the way
/// the web player shows a set without artwork of its own. A listing that carries no tracks
/// leaves the cover to the tracks a later read fills in.
fn set_cover(value: &Value, size: &str) -> Option<String> {
    artwork(value, size).or_else(|| {
        rows(&value["tracks"])
            .iter()
            .find_map(|track| artwork(track, size))
    })
}

/// How many tracks a set holds, counted from its rows when it does not say.
fn count(value: &Value) -> u32 {
    value["track_count"]
        .as_u64()
        .unwrap_or_else(|| rows(&value["tracks"]).len() as u64)
        .try_into()
        .unwrap_or(u32::MAX)
}

/// A length in milliseconds.
fn millis(value: &Value, key: &str) -> Option<Duration> {
    value[key]
        .as_u64()
        .map(|millis| music::length(Duration::from_millis(millis)))
}

/// A string field worth showing: present and not blank.
fn shown<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    text(value, key).map(str::trim).filter(|it| !it.is_empty())
}

/// The user who uploaded something, credited by their profile, which is what the app opens as
/// their artist page.
fn credit(user: &Value) -> Option<ArtistRef> {
    Some(ArtistRef {
        name: text(user, "username").unwrap_or_default().to_owned(),
        id: Some(item(&user["id"])?),
        channel: false,
    })
}

/// Who wrote `track`, as its release metadata names them, a writer who is its uploader linked
/// to their page. Empty where it names nobody, and the song page then credits the track's own
/// artists alone.
pub(crate) fn writers(track: &Value) -> Vec<Credit> {
    let Some(written) = shown(&track["publisher_metadata"], "writer_composer") else {
        return Vec::new();
    };
    let user = &track["user"];
    let uploader = credit(user);
    let permalink = text(user, "permalink").unwrap_or_default();
    written
        .split([',', '/', ';', '&'])
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| Credit {
            id: uploader
                .as_ref()
                .filter(|uploader| same_name(&uploader.name, name) || same_name(permalink, name))
                .and_then(|uploader| uploader.id.clone()),
            name: name.to_owned(),
            role: "Composer".to_owned(),
            section: None,
        })
        .collect()
}

/// The artists a track credits, from the names its release lists, such as "Calvin Harris, Dua
/// Lipa & Young Thug". A name that is the uploader's own, as their username or the address of
/// their profile spells it, links to their page under their username, the name the page shows.
/// So does a lone name that is not, as on a re-upload or a label's upload, since that page is
/// where the song lives, but under the credited name and as the uploader's channel, which search
/// never offers as an artist. The rest have no page SoundCloud names.
fn credits(credited: &str, user: &Value) -> Vec<ArtistRef> {
    let uploader = credit(user);
    let permalink = text(user, "permalink").unwrap_or_default();
    let names = artist_names(credited);
    let lone = names.len() == 1;
    let refs: Vec<ArtistRef> = names
        .into_iter()
        .map(|name| {
            let own = uploader
                .as_ref()
                .filter(|uploader| same_name(&uploader.name, &name) || same_name(permalink, &name));
            if let Some(own) = own {
                // a username of nothing but invisible marks would leave the credit unreadable
                let readable = own.name.chars().any(char::is_alphanumeric);
                return ArtistRef {
                    name: match readable {
                        true => own.name.clone(),
                        false => name,
                    },
                    ..own.clone()
                };
            }
            let id = uploader
                .as_ref()
                .filter(|_| lone)
                .and_then(|uploader| uploader.id.clone());
            ArtistRef {
                name,
                channel: id.is_some(),
                id,
            }
        })
        .collect();
    match refs.is_empty() {
        true => uploader.into_iter().collect(),
        false => refs,
    }
}

/// The song `value` of one of the sets of `artist`, or `None` when it is a song of other artists:
/// somebody else uploaded it and its release does not credit the artist. Its credits link to the
/// artist's page, as they do on their own uploads.
pub(crate) fn set_song(value: &Value, artist: &Value) -> Option<Track> {
    let mut track = track(value)?;
    if id(&value["user"]["id"]) != id(&artist["id"]) {
        let credited = shown(&value["publisher_metadata"], "artist")?;
        let named = ["username", "permalink"]
            .iter()
            .any(|key| text(artist, key).is_some_and(|name| names(credited, name)));
        if !named {
            return None;
        }
        track.artist_refs = credits(credited, artist).into();
    }
    Some(track)
}

/// Whether the credit line `credited` names `artist`, alone or among others, as in "Flume & Chet
/// Faker". A name that joins others itself, as "Above & Beyond" does, has to be there whole.
fn names(credited: &str, artist: &str) -> bool {
    if same_name(credited, artist) {
        return true;
    }
    let (line, name) = (name_parts(credited), name_parts(artist));
    !name.is_empty()
        && line.windows(name.len()).any(|run| {
            run.iter()
                .zip(&name)
                .all(|(left, right)| same_name(left, right))
        })
}

/// What stands between the marks and words that join artists in a credit line.
fn name_parts(line: &str) -> Vec<String> {
    const MARKS: [char; 12] = [',', '&', '/', ';', '+', '|', '×', '(', ')', '[', ']', '、'];
    const JOINS: [&str; 7] = ["x", "and", "vs", "with", "feat", "ft", "featuring"];
    let joins = |word: &&str| {
        let word = word.trim_end_matches('.').to_lowercase();
        JOINS.contains(&word.as_str())
    };
    line.split(MARKS)
        .flat_map(|piece| {
            let words: Vec<&str> = piece.split_whitespace().collect();
            words
                .split(joins)
                .map(|words| words.join(" "))
                .collect::<Vec<_>>()
        })
        .filter(|part| part.chars().any(char::is_alphanumeric))
        .collect()
}

/// The names in a credit line. A comma lists artists, and so does an ampersand before the last
/// of them, while one without a comma belongs to a single name, as in "Chase & Status".
/// "feat." and "ft." bring in another.
fn artist_names(credited: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let listed: Vec<&str> = credited.split(", ").collect();
    let several = listed.len() > 1;
    for (index, part) in listed.iter().enumerate() {
        let last = index + 1 == listed.len();
        let parts: Vec<&str> = match several && last {
            true => part.split(" & ").collect(),
            false => vec![part],
        };
        for part in parts {
            for name in featured(part) {
                let name = name.trim();
                if !name.is_empty() && !names.iter().any(|held| same_name(held, name)) {
                    names.push(name.to_owned());
                }
            }
        }
    }
    names
}

/// A name with the artists it features split off, as in "Drake feat. Rihanna". The marks past
/// `MOST_FEATURED` stay in the last name, since an uploader can write as many as fit.
fn featured(part: &str) -> Vec<&str> {
    const MOST_FEATURED: usize = 50;
    const MARKS: [&str; 4] = [" feat. ", " ft. ", " featuring ", " feat "];
    // an ascii lowercase copy keeps every byte where it was
    let lower = part.to_ascii_lowercase();
    let mut names = Vec::new();
    let mut from = 0;
    while names.len() < MOST_FEATURED
        && let Some((at, len)) = MARKS
            .iter()
            .filter_map(|mark| lower[from..].find(mark).map(|at| (at, mark.len())))
            .min_by_key(|(at, _)| *at)
    {
        names.push(&part[from..from + at]);
        from += at + len;
    }
    names.push(&part[from..]);
    names
}

/// Whether two names are the same artist, whatever their case and punctuation.
fn same_name(left: &str, right: &str) -> bool {
    let plain = |name: &str| -> String {
        name.chars()
            .filter(|character| character.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let (left, right) = (plain(left), plain(right));
    !left.is_empty() && left == right
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_song_of_a_set_is_the_artists_when_they_uploaded_it_or_it_credits_them() {
        let user = |id: u64, name: &str| json!({ "id": id, "username": name });
        let kept = |uploader: Value, credited: Option<&str>, artist: &Value| {
            let song = json!({
                "id": 1, "title": "Song", "user": uploader, "streamable": true,
                "publisher_metadata": { "artist": credited },
            });
            let page = id(&artist["id"]).unwrap();
            // the credits have to let the song past the rule every provider shares
            set_song(&song, artist)
                .is_some_and(|track| music::artist_songs(vec![track], &page).len() == 1)
        };
        let flume = user(7, "Flume");
        let label = user(8, "future classic");

        for credited in [
            "Flume",
            "Flume & Chet Faker",
            "Vera Blue feat. Flume",
            "Skrillex x Flume",
        ] {
            assert!(kept(label.clone(), Some(credited), &flume), "{credited}");
        }
        assert!(kept(
            flume.clone(),
            Some("What So Not, Emoh Instead"),
            &flume
        ));

        assert!(!kept(label.clone(), Some("Flumes, Chet Faker"), &flume));
        assert!(!kept(label.clone(), None, &flume));

        let duo = user(9, "Above & Beyond");
        let guest = user(10, "Zoë Johnston");
        assert!(kept(guest, Some("Zoë Johnston, Above & Beyond"), &duo));
        assert!(!kept(label.clone(), Some("Above, Zoë Johnston"), &duo));

        assert!(kept(label.clone(), Some("AC/DC"), &user(11, "ACDC")));
        assert!(kept(label, Some("X"), &user(12, "X")));
    }
}
