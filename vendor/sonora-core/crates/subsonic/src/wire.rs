use std::time::Duration;

use music::{
    Album, ArtistRef, Credit, ItemId, Playlist, ReleaseType, SavedArtist, Track, TrackId,
    TrackMeta, UserProfile, iso_8601_to_epoch,
};
use opensubsonic::data::{
    AlbumId3, ArtistId3, Child, Contributor, ItemDate, ItemGenre, RecordLabel,
};

/// The brackets a server may put around the version of an album.
const BRACKETS: [(char, char); 4] = [('(', ')'), ('[', ']'), ('{', '}'), ('<', '>')];

pub fn track(song: Child, cover: Option<String>) -> Track {
    // only an OpenSubsonic server names the album's artists, so a plain one leaves this empty
    let (album_artist, _) = artists_of(
        None,
        None,
        song.album_artists.as_ref(),
        // a blank display name would hide the listed album artists
        song.display_album_artist
            .filter(|name| !name.trim().is_empty()),
    );
    let (artists, artist_refs) = artists_of(
        song.artist,
        song.artist_id,
        song.artists.as_ref(),
        song.display_artist,
    );
    Track {
        id: Some(TrackId::Provider(song.id.clone())),
        name: song.title,
        playable: !song.is_video.unwrap_or(false),
        artists: artists.into(),
        artist_refs: artist_refs.into(),
        album: song.album.unwrap_or_default().into(),
        album_artist: album_artist.into(),
        album_id: song
            .album_id
            .filter(|id| !id.is_empty())
            .map(ItemId::provider),
        cover: cover.map(Into::into),
        duration: music::length(Duration::from_secs(song.duration.unwrap_or(0).max(0) as u64)),
        added_at: iso_8601_to_epoch(song.created.as_deref()),
        release_date: music::ReleaseDate::from_parts(song.year.unwrap_or_default(), 0, 0),
        explicit: explicit(song.explicit_status.as_deref()),
        track_number: song.track.unwrap_or(0).max(0) as u32,
        disc_number: song.disc_number.unwrap_or(1).max(1) as u32,
        genres: genres(song.genres.as_deref(), song.genre),
        meta: TrackMeta {
            playcount: song.play_count.map(|count| count as u64),
            isrc: song
                .isrc
                .unwrap_or_default()
                .into_iter()
                .map(|isrc| isrc.trim().to_owned())
                .find(|isrc| !isrc.is_empty()),
            tags: song.groupings.unwrap_or_default(),
            moods: song.moods.unwrap_or_default(),
            bpm: song.bpm.filter(|bpm| *bpm > 0).map(|bpm| bpm as f32),
            work: song
                .works
                .unwrap_or_default()
                .into_iter()
                .map(|work| work.name.trim().to_owned())
                .find(|name| !name.is_empty()),
            ..TrackMeta::default()
        }
        .into(),
        ..Track::default()
    }
    .fitted()
}

/// Everyone an OpenSubsonic server credits on a song beyond its artists, such as composers,
/// producers and the players of each instrument.
pub fn credits(contributors: &[Contributor]) -> Vec<Credit> {
    contributors
        .iter()
        .filter(|person| !matches!(person.role.as_str(), "artist" | "albumartist"))
        .filter(|person| !person.artist.name.trim().is_empty())
        .map(|person| Credit {
            name: person.artist.name.trim().to_owned(),
            // A performer's sub-role is the instrument or voice they performed with.
            role: Credit::role_name(
                person
                    .sub_role
                    .as_deref()
                    .filter(|sub| person.role == "performer" && !sub.trim().is_empty())
                    .unwrap_or(&person.role),
            ),
            id: Some(ItemId::provider(&person.artist.id)).filter(|id| !id.is_empty()),
            section: None,
        })
        .collect()
}

/// The genres a song is filed under. An OpenSubsonic server lists each of them, and any other
/// server names one genre at most.
fn genres(listed: Option<&[ItemGenre]>, single: Option<String>) -> Vec<String> {
    let listed: Vec<String> = listed
        .unwrap_or_default()
        .iter()
        .map(|genre| genre.name.trim())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    if !listed.is_empty() {
        return listed;
    }

    single
        .map(|genre| genre.trim().to_owned())
        .filter(|genre| !genre.is_empty())
        .into_iter()
        .collect()
}

/// Reads the date of an OpenSubsonic release, falling back to the legacy year.
pub(super) fn release_date(date: Option<&ItemDate>, year: i32) -> Option<music::ReleaseDate> {
    date.and_then(|date| {
        music::ReleaseDate::from_parts(
            date.year.unwrap_or(year),
            date.month.unwrap_or_default(),
            date.day.unwrap_or_default(),
        )
    })
    .or_else(|| music::ReleaseDate::from_parts(year, 0, 0))
}

pub fn album(source: AlbumId3, cover: Option<String>, cover_large: Option<String>) -> Album {
    let (artists, artist_refs) = artists_of(
        source.artist,
        source.artist_id,
        source.artists.as_ref(),
        source.display_artist,
    );
    let year = source.year.unwrap_or(0);
    let label = labels(source.record_labels.as_deref());
    Album {
        explicit: explicit(source.explicit_status.as_deref()),
        id: ItemId::provider(source.id),
        name: album_name(&source.name, source.version.as_deref()),
        artists,
        artist_refs,
        cover,
        cover_large,
        release_type: release_type(source.release_types.as_deref(), source.is_compilation),
        year,
        track_count: source.song_count.unwrap_or(0).max(0) as u32,
        release_date: release_date(source.release_date.as_ref(), year),
        label,
        copyrights: Vec::new(),
        added_at: iso_8601_to_epoch(source.created.as_deref()),
    }
    .fitted()
}

/// Whether an OpenSubsonic server marks a song or an album explicit. A clean edit and one the
/// server knows nothing about both read as not explicit.
pub fn explicit(status: Option<&str>) -> bool {
    status == Some("explicit")
}

/// The name of an album with its version in brackets, once. Navidrome joins the two itself since
/// 0.61 unless told not to, even when the name tells the version already, while older releases and
/// other servers keep the version in its own field.
pub fn album_name(name: &str, version: Option<&str>) -> String {
    let version = version.unwrap_or_default().trim();
    let bare = BRACKETS
        .iter()
        .find_map(|&(open, close)| version.strip_prefix(open)?.strip_suffix(close))
        .unwrap_or(version)
        .trim();
    if bare.is_empty() {
        return name.to_owned();
    }
    let title = BRACKETS
        .iter()
        .find_map(|(open, close)| name.strip_suffix(&format!(" {open}{bare}{close}")))
        .unwrap_or(name);
    match (says_version(title, bare), title == name) {
        (true, _) => title.to_owned(),
        (false, false) => name.to_owned(),
        (false, true) => format!("{name} ({bare})"),
    }
}

/// Whether `name` already tells `version`, in brackets or as the words it ends with. A name such as
/// `Live Through This` does not tell that it is live.
fn says_version(name: &str, version: &str) -> bool {
    let (name, version) = (name.to_lowercase(), version.to_lowercase());
    name.match_indices(&version).any(|(at, _)| {
        let (front, back) = (&name[..at], &name[at + version.len()..]);
        let whole =
            !front.ends_with(char::is_alphanumeric) && !back.starts_with(char::is_alphanumeric);
        let opened = |letter: char| BRACKETS.iter().any(|(open, _)| *open == letter);
        let closed = |letter: char| BRACKETS.iter().any(|(_, close)| *close == letter);
        let bracketed = front.matches(opened).count() > front.matches(closed).count();
        whole && (bracketed || (back.is_empty() && !front.trim().is_empty()))
    })
}

/// The record labels an OpenSubsonic server lists for an album, joined into one credit. A
/// server without the extension lists none, which leaves the label empty.
pub fn labels(labels: Option<&[RecordLabel]>) -> String {
    labels
        .unwrap_or_default()
        .iter()
        .map(|label| label.name.trim())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The kind of release an OpenSubsonic server lists for an album. A server without the extension
/// lists no types, which leaves every album an album unless it is flagged as a compilation.
pub fn release_type(types: Option<&[String]>, compilation: Option<bool>) -> ReleaseType {
    ReleaseType::from_musicbrainz(
        types.unwrap_or_default().iter().map(String::as_str),
        compilation.unwrap_or(false),
    )
}

/// A playlist as the Subsonic API lists it. It counts as the listener's own when the owner
/// matches `username` without case, since Navidrome signs an account in under any spelling of
/// its name and reports the stored one as the owner. The owner's id is then `username`, so it is
/// the same as the profile's.
pub fn playlist(
    id: &str,
    name: &str,
    owner: Option<&str>,
    public: bool,
    track_count: u32,
    cover: Option<String>,
    username: &str,
) -> Playlist {
    let owner = owner.unwrap_or_default().to_owned();
    let owned = !owner.is_empty() && owner.eq_ignore_ascii_case(username);
    Playlist {
        revision: None,
        id: ItemId::provider(id),
        name: name.to_owned(),
        owner_id: match owned {
            true => username.to_owned(),
            false => owner.clone(),
        },
        owner,
        owned,
        collaborative: false,
        blend: false,
        public,
        cover,
        cover_origin: music::CoverOrigin::Unknown,
        track_count,
        modified_at: None,
        read_only: false,
    }
    .fitted()
}

pub fn saved_artist(source: &ArtistId3, cover: Option<String>) -> SavedArtist {
    SavedArtist {
        id: ItemId::provider(source.id.clone()),
        name: source.name.clone(),
        cover,
        added_at: None,
    }
    .fitted()
}

pub fn profile(username: String) -> UserProfile {
    UserProfile {
        id: username.clone(),
        page: Some(username.clone()),
        display_name: username,
        avatar: None,
    }
}

pub(crate) fn artists_of(
    artist: Option<String>,
    artist_id: Option<String>,
    many: Option<&Vec<ArtistId3>>,
    display: Option<String>,
) -> (String, Vec<ArtistRef>) {
    if let Some(list) = many.filter(|list| !list.is_empty()) {
        let refs = list
            .iter()
            .map(|item| ArtistRef {
                name: item.name.clone(),
                id: Some(ItemId::provider(item.id.clone())),
                channel: false,
            })
            .collect();
        return match display {
            Some(name) => (name, refs),
            None => {
                let joined = list
                    .iter()
                    .map(|item| item.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                (joined, refs)
            }
        };
    }
    let name = display.or(artist).unwrap_or_default();
    let id = artist_id.filter(|id| !id.is_empty());
    let refs = match (name.is_empty(), id) {
        (true, _) => Vec::new(),
        (false, id) => vec![ArtistRef {
            name: name.clone(),
            id: id.map(ItemId::provider),
            channel: false,
        }],
    };
    (name, refs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(extra: serde_json::Value) -> Child {
        let mut value = serde_json::json!({
            "id": "1",
            "isDir": false,
            "title": "Blue Monday",
            "artist": "New Order, Arthur Baker",
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_song_carries_the_first_recording_code_the_server_lists() {
        let coded = song(serde_json::json!({"isrc": ["", "GBAAP0300011", "GBAAP0300012"]}));
        assert_eq!(
            track(coded, None).meta.isrc.as_deref(),
            Some("GBAAP0300011")
        );
        let bare = song(serde_json::json!({"isrc": []}));
        assert_eq!(track(bare, None).meta.isrc, None);
    }

    #[test]
    fn an_opensubsonic_song_names_its_album_artist() {
        let shown = track(
            song(serde_json::json!({ "displayAlbumArtist": "New Order" })),
            None,
        );
        assert_eq!(&*shown.album_artist, "New Order");
        let listed = serde_json::json!({ "albumArtists": [{ "id": "a", "name": "New Order" }] });
        assert_eq!(&*track(song(listed), None).album_artist, "New Order");
        let blank = serde_json::json!({
            "displayAlbumArtist": " ",
            "albumArtists": [{ "id": "a", "name": "New Order" }],
        });
        assert_eq!(&*track(song(blank), None).album_artist, "New Order");
    }

    #[test]
    fn a_plain_subsonic_song_leaves_the_album_artist_empty() {
        let plain = track(song(serde_json::json!({})), None);
        assert_eq!(&*plain.album_artist, "");
        assert_eq!(&*plain.artists, "New Order, Arthur Baker");
    }

    #[test]
    fn a_playlist_is_owned_under_any_spelling_of_the_username() {
        let listed = |owner| playlist("1", "Mix", owner, false, 0, None, "Admin");
        assert!(listed(Some("admin")).owned);
        assert_eq!(listed(Some("admin")).owner_id, "Admin");
        assert!(!listed(Some("someone")).owned);
        assert!(!listed(None).owned);
    }

    #[test]
    fn an_album_shows_its_version_once() {
        let cases = [
            ("Nevermind", None, "Nevermind"),
            ("Nevermind", Some(" "), "Nevermind"),
            (
                "Nevermind",
                Some("Deluxe Edition"),
                "Nevermind (Deluxe Edition)",
            ),
            ("Nevermind", Some("[Deluxe]"), "Nevermind (Deluxe)"),
            (
                "Nevermind (Deluxe Edition)",
                Some("Deluxe Edition"),
                "Nevermind (Deluxe Edition)",
            ),
            ("Nevermind [Deluxe]", Some("[Deluxe]"), "Nevermind [Deluxe]"),
            (
                "Nevermind [Deluxe Edition] (deluxe edition)",
                Some("deluxe edition"),
                "Nevermind [Deluxe Edition]",
            ),
            (
                "Nevermind (30th Anniversary Super Deluxe)",
                Some("super deluxe"),
                "Nevermind (30th Anniversary Super Deluxe)",
            ),
            ("Fearless - Deluxe", Some("Deluxe"), "Fearless - Deluxe"),
            (
                "Live Through This",
                Some("Live"),
                "Live Through This (Live)",
            ),
            ("Alive", Some("live"), "Alive (live)"),
            ("Live", Some("Live"), "Live (Live)"),
        ];
        for (name, version, shown) in cases {
            assert_eq!(album_name(name, version), shown, "{name} {version:?}");
        }
    }
}
