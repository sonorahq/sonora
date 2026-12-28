use std::cmp::Reverse;
use std::collections::HashSet;
use std::hash::Hash;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{Isrc, ItemId, ReleaseDate, TrackId};

/// A size of the same cover that a provider can name without fetching anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoverSize {
    /// Big enough for a header or a desktop widget, 640 pixels on Spotify.
    Large,
    /// The original upload, for a cover that fills the screen.
    Full,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserProfile {
    /// What the listening history and other data kept for the account are filed under, so it
    /// never changes for an account.
    pub id: String,
    /// The id [`crate::features::Profiles`] opens the account's own page by, which is also the one
    /// its playlists and comments carry. `None` for an account that has no page.
    pub page: Option<String>,
    pub display_name: String,
    /// A picture for the account, when the provider hands one out. `None` falls back to the
    /// initials of `display_name`.
    pub avatar: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Contributor {
    pub id: String,
    pub name: String,
    pub avatar: Option<String>,
}

impl Contributor {
    pub fn unnamed(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            name: id.clone(),
            id,
            avatar: None,
        }
    }
}

/// How listeners took to a track: how many liked it, reposted it and commented on it. A count
/// the provider keeps no tally of stays empty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Engagement {
    pub likes: Option<u64>,
    pub reposts: Option<u64>,
    pub comments: Option<u64>,
    /// Whoever uploaded the track turned its comments off, so nobody can leave one.
    pub closed: bool,
}

/// What a track's own page tells beyond the track: how listeners took to it, what its uploader
/// wrote about it and the label that put it out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackNotes {
    pub engagement: Engagement,
    /// The uploader's description, or `None` where they left none or the provider keeps none.
    pub description: Option<String>,
    /// The record label the track itself names, for a provider that keeps one apart from the
    /// album's, as for a single that came out on none.
    pub label: Option<String>,
}

/// The listeners who played a track the most, as a provider that ranks them shows them on the
/// track's page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fans {
    /// Who played it the most of all, the most first.
    pub top: Vec<Fan>,
    /// Who played it the most in its first `first_days` days out, the most first.
    pub first: Vec<Fan>,
    pub first_days: u32,
}

/// One of a track's fans and how many times they played it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fan {
    /// Their id names the page `Destination::User` opens.
    pub who: Contributor,
    pub plays: u64,
    /// The provider vouches that the account is who it says.
    pub verified: bool,
}

/// A listener's comment on a track, as the track's own page lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Comment {
    pub id: String,
    /// Who wrote it. Their id names the page `Destination::User` opens.
    pub author: Contributor,
    pub body: String,
    /// The moment of the track it was left at, for a comment pinned to one.
    pub at: Option<Duration>,
    /// When it was written, in seconds since the Unix epoch.
    pub posted: Option<i64>,
    /// How many listeners liked it, on a provider that counts likes on comments.
    pub likes: Option<u64>,
    /// Whether the listener liked it.
    pub liked: bool,
    /// The track's own artist, when they liked it.
    pub artist_liked: Option<Contributor>,
    /// Whether the track's own artist wrote it.
    pub by_artist: bool,
    /// The comment it answers, for a reply listed among the comments.
    pub parent: Option<String>,
    /// How many replies it has, on a provider that reads them apart through
    /// `MusicApi::comment_replies` with `thread`. One that lists replies among the comments
    /// leaves it at zero, and their `parent` counts them.
    pub reply_count: usize,
    /// What the provider needs to read its replies apart.
    pub thread: Option<String>,
    /// How a reply to it starts, naming whoever wrote it, such as `@permalink`, on a provider
    /// whose replies do.
    pub mention: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct ArtistRef {
    pub name: String,
    pub id: Option<ItemId>,
    /// True when the credit links to the account that uploaded the song rather than to the
    /// credited artist's own page, as for a fan upload on YouTube or a re-upload on SoundCloud.
    /// Search does not offer such an account as an artist.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub channel: bool,
}

/// Someone credited on a track. A provider lists one credit per role, so a person who both
/// wrote and produced a song appears twice, and the song page joins them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Credit {
    pub name: String,
    /// What they did, in English. The song page translates the roles of [`CreditSection::of`]
    /// and shows any other as the provider wrote it. Empty for a [`CreditSection::Source`].
    pub role: String,
    pub id: Option<ItemId>,
    /// The group the provider filed the credit under. `None` lets [`Credit::section`] tell it
    /// from the role.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<CreditSection>,
}

impl Credit {
    /// Where the song page lists the credit.
    pub fn section(&self) -> CreditSection {
        self.section
            .unwrap_or_else(|| CreditSection::of(&self.role))
    }

    /// A role as a provider spells it, trimmed and with its first letter raised, so
    /// `music publisher` reads `Music publisher` the way every provider names a role.
    pub fn role_name(raw: &str) -> String {
        let mut chars = raw.trim().chars();
        chars
            .next()
            .map(|first| first.to_uppercase().chain(chars).collect())
            .unwrap_or_default()
    }
}

/// The groups of a song's credits, in the order the song page shows them.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum CreditSection {
    /// Who sings and plays on the recording.
    #[default]
    Performance,
    /// Who wrote the music and the lyrics.
    Writing,
    /// Who produced, recorded, mixed and mastered it.
    Production,
    /// The labels and distributors that delivered the credits.
    Source,
}

impl CreditSection {
    /// The group of a role named in English, any case, as DDEX and the services name roles. A
    /// role it does not know is a performance, as instruments and voices are.
    pub fn of(role: &str) -> Self {
        let role = role.to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| role.contains(word));
        if has(&[
            "publisher",
            "label",
            "distribut",
            "copyright",
            "manufacturer",
        ]) {
            Self::Source
        } else if has(&[
            "composer",
            "lyricist",
            "writer",
            "author",
            "arranger",
            "librettist",
            "orchestrat",
            "adapter",
            "translator",
        ]) {
            Self::Writing
        } else if has(&[
            "produc",
            "engineer",
            "mixer",
            "mixing",
            "mastering",
            "recording",
            "programm",
            "editor",
            "editing",
            "sound design",
            "tonmeister",
            "tape operator",
            "recordist",
            "studio personnel",
        ]) {
            Self::Production
        } else {
            Self::Performance
        }
    }
}

/// How much a local scan may take from what the previous one recorded. The variants run from
/// the cheapest to the most thorough, so two pending requests merge into the larger one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScanDepth {
    /// Trusts every folder whose modification time has not moved, so an edit in place goes
    /// unnoticed. Startup and Sonora's own tag edits use it.
    #[default]
    Quick,
    /// The Refresh button. It means `Changed` when every folder sits on a local disk and `Quick`
    /// when any of them is on network storage, where a stat per file costs a round trip.
    Refresh,
    /// Lists every folder and stats every file, then reads the tags again of every file whose
    /// modification time or size moved.
    Changed,
    /// Reads the tags of every file again, whatever the index holds for it.
    Full,
}

/// Diagnostics and exact file moves discovered by a local library scan.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScanReport {
    pub issues: Vec<String>,
    pub moved: Vec<(String, String)>,
    pub moved_albums: Vec<(String, String)>,
    /// Original file IDs proving the folder scope of each durable album alias.
    pub album_move_paths: std::collections::HashMap<String, Vec<String>>,
}

/// A song or episode as a provider lists it. The default is an unplayable track with no id, so a
/// caller that builds one from `..Default::default()` sets `playable` itself.
///
/// A library holds tens of thousands of these, and every queue, history and page holds clones,
/// so the album, cover and artist text is shared rather than owned: tracks of one album point at
/// one copy once [`share_text`] has run over them, and a clone copies no text. What only some
/// providers fill in lives in [`TrackMeta`], boxed only when a provider fills any of it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    pub id: Option<TrackId>,
    /// The full title, as every player, scrobbler and lyrics search should name the track.
    pub name: String,
    /// How many bytes at the end of `name` are a subtitle the provider keeps apart from the
    /// title, such as a version in brackets, so a list can draw it fainter. Set it through
    /// `mark_subtitle`. Zero when there is none.
    pub subtitle_len: u16,
    pub playable: bool,
    pub artists: Arc<str>,
    pub artist_refs: Arc<[ArtistRef]>,
    pub album: Arc<str>,
    /// Who the album is credited to, as the provider names it. Empty when the provider does not
    /// say, rather than the track's own artists.
    pub album_artist: Arc<str>,
    pub album_id: Option<ItemId>,
    pub cover: Option<Arc<str>>,
    pub duration: Duration,
    pub added_at: Option<i64>,
    #[serde(deserialize_with = "crate::calendar::lenient")]
    pub release_date: Option<ReleaseDate>,
    pub popularity: u32,
    pub explicit: bool,
    pub track_number: u32,
    pub disc_number: u32,
    /// Kept beside the list fields rather than in `meta`, since a local or Apple Music library
    /// tags nearly every track with one.
    pub genres: Vec<String>,
    /// Stored as the top-level fields it always was, so rows written by any build read back.
    #[serde(flatten)]
    pub meta: Meta,
}

/// What only some providers know about a track. YouTube Music and Tidal list tracks with none of
/// it, so a [`Track`] keeps it in a [`Meta`] that boxes it only when some of it is known.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackMeta {
    pub added_by: Option<Arc<Contributor>>,
    pub playcount: Option<u64>,
    pub isrc: Option<String>,
    pub tags: Vec<String>,
    pub moods: Vec<String>,
    pub bpm: Option<f32>,
    pub languages: Vec<String>,
    /// The classical work the track is a movement of, such as a symphony, so an album can head
    /// each work's tracks with its name. Left out of a stored row when unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    /// Whether the service marks the track as made by AI. Only Tidal says so with every listing,
    /// and the other services answer through [`crate::features::AiMarks`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ai: bool,
    /// The MusicBrainz release the file's tags name. Left out of a stored row when unknown.
    #[serde(skip_serializing_if = "MusicBrainzRelease::is_empty")]
    pub musicbrainz: MusicBrainzRelease,
}

/// The MusicBrainz release and release group a track's tags name, each empty when they name
/// none. A cover lookup asks the Cover Art Archive for them before searching by name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MusicBrainzRelease {
    pub release: String,
    pub group: String,
}

impl MusicBrainzRelease {
    pub fn is_empty(&self) -> bool {
        self.release.is_empty() && self.group.is_empty()
    }
}

/// What a track with no [`TrackMeta`] reads as.
static NO_META: TrackMeta = TrackMeta {
    added_by: None,
    playcount: None,
    isrc: None,
    tags: Vec::new(),
    moods: Vec::new(),
    bpm: None,
    languages: Vec::new(),
    work: None,
    ai: false,
    musicbrainz: MusicBrainzRelease {
        release: String::new(),
        group: String::new(),
    },
};

impl TrackMeta {
    /// Whether the provider knew none of it.
    pub fn is_empty(&self) -> bool {
        *self == NO_META
    }
}

/// A track's [`TrackMeta`], boxed only while some of it is known: it never holds an empty box,
/// so a track that knows none of it costs a pointer. It reads as the meta itself, empty when
/// nothing is known, and changes through [`Meta::edit`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta(Option<Box<TrackMeta>>);

impl Meta {
    /// Changes the meta, boxing it only when some of it is known afterwards. Clearing the last
    /// known field drops the box, and a change to a track that knows nothing allocates nothing
    /// unless it adds something.
    pub fn edit(&mut self, edit: impl FnOnce(&mut TrackMeta)) {
        match &mut self.0 {
            Some(meta) => {
                edit(meta);
                if meta.is_empty() {
                    self.0 = None;
                }
            }
            None => {
                let mut meta = TrackMeta::default();
                edit(&mut meta);
                *self = meta.into();
            }
        }
    }
}

impl From<TrackMeta> for Meta {
    fn from(meta: TrackMeta) -> Self {
        Self((!meta.is_empty()).then(|| Box::new(meta)))
    }
}

impl std::ops::Deref for Meta {
    type Target = TrackMeta;

    fn deref(&self) -> &TrackMeta {
        self.0.as_deref().unwrap_or(&NO_META)
    }
}

/// Writes every field even when nothing is known, as builds before the box did. The local index
/// tells its current rows by their `moods` key.
impl Serialize for Meta {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (**self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Meta {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        TrackMeta::deserialize(deserializer).map(Self::from)
    }
}

impl Track {
    /// The id the signed-in provider knows the song by, or `None` for a file or a station.
    pub fn provider_id(&self) -> Option<&str> {
        self.id.as_ref().and_then(TrackId::provider)
    }

    /// Whether the track's id is `id` in its text form, as a provider call or a stored row
    /// names it.
    pub fn has_id(&self, id: &str) -> bool {
        self.id.as_ref().is_some_and(|own| own == id)
    }

    /// The name split into the title and its subtitle, with the space between them left on the
    /// title. The subtitle is empty when there is none.
    pub fn title_parts(&self) -> (&str, &str) {
        let at = self.name.len().saturating_sub(self.subtitle_len.into());
        match self.subtitle_len > 0 && at > 0 && self.name.is_char_boundary(at) {
            true => self.name.split_at(at),
            false => (&self.name, ""),
        }
    }

    /// Marks `subtitle` as the subtitle of the name. It is left unmarked unless the name ends
    /// with it after a space and some title comes before it.
    pub fn mark_subtitle(&mut self, subtitle: &str) {
        let fits = !subtitle.trim().is_empty()
            && self.name.strip_suffix(subtitle).is_some_and(|title| {
                title.ends_with(char::is_whitespace) && !title.trim().is_empty()
            });
        self.subtitle_len = match fits {
            true => u16::try_from(subtitle.len()).unwrap_or(0),
            false => 0,
        };
    }

    /// Returns the track release date, filling in compatible detail from the album.
    pub fn release_date_with(&self, album_date: Option<ReleaseDate>) -> Option<ReleaseDate> {
        album_date
            .filter(|&album| {
                self.release_date
                    .is_none_or(|date| date.is_prefix_of(album))
            })
            .or(self.release_date)
    }
}

/// Points the album, cover and artist text that `tracks` repeat at one copy each. A provider
/// builds every track's text apart, so a batch of whole albums holds a copy per track until this
/// runs over it. Run it on a batch that is kept, such as a library or a long playlist.
pub fn share_text<'a>(tracks: impl IntoIterator<Item = &'a mut Track>) {
    // Seeded with the empty values, which share a static copy and never allocate.
    let mut text = HashSet::from([Arc::<str>::default()]);
    let mut artists = HashSet::from([Arc::<[ArtistRef]>::default()]);
    for track in tracks {
        let fields = [
            &mut track.artists,
            &mut track.album,
            &mut track.album_artist,
        ];
        for field in fields.into_iter().chain(track.cover.as_mut()) {
            share(&mut text, field);
        }
        if let Some(album) = track.album_id.as_mut() {
            album.share_text(|id| share(&mut text, id));
        }
        share(&mut artists, &mut track.artist_refs);
    }
}

/// Swaps `value` for the copy `seen` holds of it, or keeps it as that copy.
fn share<T: Eq + Hash + ?Sized>(seen: &mut HashSet<Arc<T>>, value: &mut Arc<T>) {
    match seen.get(&**value) {
        Some(kept) => value.clone_from(kept),
        None => {
            seen.insert(Arc::clone(value));
        }
    }
}

/// The longest a track may claim to be, 30 days. A server or another listener can name any length, and
/// adding or converting a few absurd ones overflows.
pub const LONGEST_TRACK: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// `claimed` as the length of a track, held to [`LONGEST_TRACK`].
pub fn length(claimed: Duration) -> Duration {
    claimed.min(LONGEST_TRACK)
}

/// An internet radio station: a name and the address of a stream that never ends. Sonora keeps
/// stations of its own, and a server such as Navidrome can list more.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RadioStation {
    /// Sonora's own id for a station it keeps, or the server's id for one the server lists.
    pub id: String,
    pub name: String,
    /// Where the stream plays from. It may name a `.pls` or `.m3u` file that points at the
    /// stream rather than the stream itself.
    pub address: String,
    /// The station's own website.
    pub homepage: Option<String>,
    /// The picture of the station's logo the listener picked, as a web address or a `file://`
    /// path.
    pub cover: Option<String>,
    /// The picture the server keeps for a station it lists, shown when the listener picked none.
    /// Its address signs in to the server, so it never reaches the editor or an exported list.
    pub server_cover: Option<String>,
}

impl RadioStation {
    /// The station as a playable track. It has no artist and no length, so nothing scrobbles
    /// or seeks it.
    pub fn track(&self) -> Track {
        Track {
            id: Some(TrackId::Station(self.address.clone())),
            name: self.name.clone(),
            cover: self.artwork().map(Arc::from),
            playable: true,
            ..Track::default()
        }
        .fitted()
    }

    /// The picture to draw for the station: the listener's own, else the server's.
    pub fn artwork(&self) -> Option<&str> {
        self.cover.as_deref().or(self.server_cover.as_deref())
    }

    /// The station's website when it is one a browser opens. A server can name any address, a
    /// file or another app's link included, so whatever opens the website reads it from here.
    pub fn website(&self) -> Option<&str> {
        let homepage = self.homepage.as_deref()?.trim();
        crate::stations::on_web(homepage).then_some(homepage)
    }

    /// The host of the station's website, or of its stream when it names no website.
    pub fn caption(&self) -> Option<&str> {
        self.homepage
            .as_deref()
            .and_then(crate::stations::host)
            .or_else(|| crate::stations::host(&self.address))
    }
}

/// A station a streaming provider plays without end, as Apple Music's. It lists nothing, since
/// what it plays is picked as it plays, so it starts where anything else would open a page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Station {
    pub id: ItemId,
    pub name: String,
    pub cover: Option<String>,
}

/// What the listener typed for a station they add or change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StationDraft {
    pub name: String,
    pub address: String,
    pub homepage: Option<String>,
    pub cover: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Playlist {
    pub id: ItemId,
    pub name: String,
    pub owner: String,
    pub owner_id: String,
    pub owned: bool,
    pub collaborative: bool,
    pub blend: bool,
    pub public: bool,
    pub cover: Option<String>,
    /// Whether `cover` is a picture the listener put on the playlist or the provider's own.
    pub cover_origin: CoverOrigin,
    /// How many tracks the playlist holds. Zero also stands for a count the provider does not
    /// report, as for a Tidal mix, so a screen leaves it out rather than showing it.
    pub track_count: u32,
    pub modified_at: Option<i64>,
    /// The provider chooses the tracks itself, as for a Navidrome smart playlist, so none can
    /// be added, removed or moved by hand even by its owner.
    pub read_only: bool,
    /// Revision of the provider snapshot used to build this playlist.
    #[serde(skip)]
    pub revision: Option<Vec<u8>>,
}

impl Playlist {
    /// Whether the listener can add, remove or move this playlist's tracks.
    pub fn takes_tracks(&self) -> bool {
        (self.owned || self.collaborative) && !self.read_only
    }
}

/// Whose picture a playlist's cover is, as far as its provider can tell from what it already
/// reads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoverOrigin {
    /// The provider cannot tell, so the listener may always try to take the cover off.
    #[default]
    Unknown,
    /// The provider chose the cover, so there is no picture of the listener's to take off.
    Provider,
    /// A picture the listener put on the playlist. `fallback` is the cover the playlist shows
    /// once it comes off, or `None` when that is no cover or the provider only knows after the
    /// change.
    Own { fallback: Option<String> },
}

impl CoverOrigin {
    /// Whether the playlist may show a picture of the listener's that taking the cover off
    /// would remove.
    pub fn removable(&self) -> bool {
        !matches!(self, Self::Provider)
    }

    /// The origin once the listener puts a picture of their own on a playlist that showed
    /// `shown`.
    pub fn replaced(self, shown: Option<String>) -> Self {
        match self {
            Self::Provider => Self::Own { fallback: shown },
            kept => kept,
        }
    }

    /// The origin once the listener takes their own picture off.
    pub fn removed(self) -> Self {
        match self {
            Self::Unknown => Self::Unknown,
            _ => Self::Provider,
        }
    }
}

/// One row of a library's playlist outline: a playlist by id, or a folder with the rows inside it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutlineEntry {
    Playlist(ItemId),
    Folder(PlaylistFolder),
}

/// A folder the listener files playlists into. It has no page on the provider and nothing plays
/// it on its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistFolder {
    pub id: ItemId,
    pub name: String,
    /// What sits directly inside, in the provider's order.
    pub entries: Vec<OutlineEntry>,
}

/// Something that sits in a playlist folder or at the top level beside the folders, by id.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Filed {
    Playlist(ItemId),
    Folder(ItemId),
}

impl Filed {
    pub fn id(&self) -> &ItemId {
        match self {
            Self::Playlist(id) | Self::Folder(id) => id,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReleaseType {
    #[default]
    Album,
    Single,
    Compilation,
    Ep,
    Audiobook,
    Podcast,
}

impl ReleaseType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Album => "Album",
            Self::Single => "Single",
            Self::Compilation => "Compilation",
            Self::Ep => "EP",
            Self::Audiobook => "Audiobook",
            Self::Podcast => "Podcast",
        }
    }

    /// Reads the MusicBrainz release types a tag or an OpenSubsonic server lists, such as
    /// `["album", "compilation"]` or a single `"EP; Live"`, in any case. A primary EP or single
    /// wins over a compilation, and a release naming neither is an album.
    pub fn from_musicbrainz<'a>(
        types: impl IntoIterator<Item = &'a str>,
        compilation: bool,
    ) -> Self {
        let mut named = compilation.then_some(Self::Compilation);
        let parts = types
            .into_iter()
            .flat_map(|types| types.split([';', '/', ',', '\0']))
            .map(str::trim);
        for part in parts {
            match part.to_ascii_lowercase().as_str() {
                "ep" => return Self::Ep,
                "single" => return Self::Single,
                "compilation" => named = Some(Self::Compilation),
                _ => {}
            }
        }
        named.unwrap_or(Self::Album)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Album {
    pub id: ItemId,
    pub name: String,
    pub artists: String,
    pub artist_refs: Vec<ArtistRef>,
    pub cover: Option<String>,
    pub cover_large: Option<String>,
    pub release_type: ReleaseType,
    pub year: i32,
    pub track_count: u32,
    /// Whether the provider marks the release as explicit. False where it does not say.
    pub explicit: bool,
    #[serde(deserialize_with = "crate::calendar::lenient")]
    pub release_date: Option<ReleaseDate>,
    pub label: String,
    pub copyrights: Vec<String>,
    pub added_at: Option<i64>,
}

impl Album {
    /// Fills in release dates for tracks loaded alongside this album.
    pub fn date_tracks(&self, tracks: &mut [Track]) {
        let date = self
            .release_date
            .or_else(|| ReleaseDate::from_parts(self.year, 0, 0));
        for track in tracks {
            track.release_date = track.release_date_with(date);
        }
    }

    /// Credits the album to `artist` when it names no one. A provider calls this on releases
    /// read from an artist's own listing, which often leaves the artist out of each entry.
    pub fn credit(mut self, artist: &ArtistRef) -> Self {
        if self.artists.is_empty() && self.artist_refs.is_empty() && !artist.name.is_empty() {
            self.artists = artist.name.clone();
            self.artist_refs = vec![artist.clone()];
        }
        self
    }

    /// The record label to show, trimmed. `None` when the provider names no label or the
    /// placeholder MusicBrainz tags a release with when it has none (`[no label]`).
    pub fn label_name(&self) -> Option<&str> {
        let label = self.label.trim();
        match label.is_empty() || is_no_label(label) {
            true => None,
            false => Some(label),
        }
    }

    /// The copyright lines to show: the provider's own, minus any that credit the `[no label]`
    /// placeholder. Empty when the provider gives none.
    pub fn copyright_lines(&self) -> Vec<&str> {
        self.copyrights
            .iter()
            .map(String::as_str)
            .filter(|line| !line.to_lowercase().contains(NO_LABEL))
            .collect()
    }

    /// True when this album credits at least one artist `other` credits. Two credits with
    /// ids match by id, and a credit without one matches by name, ignoring case.
    pub fn shares_artist(&self, other: &Album) -> bool {
        self.artist_refs.iter().any(|mine| {
            other
                .artist_refs
                .iter()
                .any(|theirs| match (&mine.id, &theirs.id) {
                    (Some(mine), Some(theirs)) => mine == theirs,
                    _ => !mine.name.is_empty() && mine.name.eq_ignore_ascii_case(&theirs.name),
                })
        })
    }
}

/// The label MusicBrainz tags a release with when it has none.
const NO_LABEL: &str = "[no label]";

/// Whether `label` is the `[no label]` placeholder, in any letter case.
fn is_no_label(label: &str) -> bool {
    label.eq_ignore_ascii_case(NO_LABEL)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AlbumDetail {
    pub album: Album,
    pub tracks: Vec<Track>,
    /// The provider's countdown target, in Unix seconds, when it publishes one.
    pub release_at: Option<i64>,
}

impl AlbumDetail {
    /// Keeps the tracks a pre-release cannot play yet listed without an id, so nobody can save,
    /// queue or download them before the album comes out.
    pub fn hold_unreleased(&mut self) {
        if self.release_at.is_none() {
            return;
        }
        for track in self.tracks.iter_mut().filter(|track| !track.playable) {
            track.id = None;
        }
    }
}

/// What an album page fills in once its tracks are already on screen: the releases the
/// provider lists as related, with more from the same artist first and similar artists'
/// releases topping the rail up, plus the similar artists themselves for the rail's
/// artists tab. Every list replaces what the page held, and an empty one leaves that
/// part alone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AlbumCatalogue {
    /// The other versions of the album, such as a deluxe edition or a remaster, plainest first, as
    /// [`crate::editions::versions`] orders them. The lists below hold none of them.
    pub versions: Vec<Album>,
    pub also_like: Vec<Album>,
    pub similar: Vec<SavedArtist>,
}

impl AlbumCatalogue {
    pub fn is_empty(&self) -> bool {
        self.versions.is_empty() && self.also_like.is_empty() && self.similar.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Genre {
    pub id: ItemId,
    pub name: String,
    pub cover: Option<String>,
}

/// One card of a browse shelf. A provider's home and genre pages mix whatever the shelf holds,
/// so a track or an artist sits beside albums and playlists in the same row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum GenreItem {
    Playlist(Playlist),
    Album(Album),
    Genre(Genre),
    Track(Track),
    Artist(SavedArtist),
    Station(Station),
}

/// A page a shelf is the first row of, which the shelf's heading opens.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SectionLink {
    /// The new releases of the artists the listener follows.
    Releases,
    /// The page of what the provider's editors picked as new, which
    /// [`crate::features::EditorsPicks`] serves.
    Picks,
    /// The shelf itself in full, which [`crate::features::ShelfPages`] serves under the
    /// provider's own id of the shelf.
    Shelf(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GenreSection {
    pub title: String,
    pub items: Vec<GenreItem>,
    /// The page that shows more of this shelf, when there is one. A provider sets it on the
    /// shelf of its home feed that stands for that page.
    pub more: Option<SectionLink>,
}

/// One completed category from a provider search.
pub enum SearchPart {
    Tracks(Vec<Track>),
    Albums(Vec<Album>),
    Artists(Vec<SavedArtist>),
    Playlists(Vec<Playlist>),
}

/// What one search found for every kind it looks for. Each kind keeps its own outcome, so a
/// part the provider refused leaves the others standing.
#[derive(Debug)]
pub struct Found {
    pub tracks: anyhow::Result<Vec<Track>>,
    pub albums: anyhow::Result<Vec<Album>>,
    pub playlists: anyhow::Result<Vec<Playlist>>,
    pub artists: anyhow::Result<Vec<SavedArtist>>,
    /// Where each row stood in the provider's one ranking across every kind, for a search that
    /// mixes them. `None` where each kind was ranked on its own.
    pub mixed: Option<Mixed>,
}

/// One page of the account's listening history, newest first, and where the page after it
/// starts: a cursor to hand back to `recently_played_page`, or `None` after the oldest play.
#[derive(Clone, Debug, Default)]
pub struct Plays {
    pub tracks: Vec<Track>,
    pub next: Option<String>,
    /// Whether each track's `added_at` is when it was played, so the history can keep the plays
    /// a provider forgets after a while.
    pub dated: bool,
}

/// The places the rows of a mixed search held in the provider's one ranking, counted from the
/// top. Each list follows the rows of its kind in `Found`, so `tracks[2]` is where the third
/// song stood.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mixed {
    pub tracks: Vec<usize>,
    pub albums: Vec<usize>,
    pub playlists: Vec<usize>,
    pub artists: Vec<usize>,
}

impl Found {
    /// Every kind failed with `error`, for a provider that asks for all of them in one request.
    pub fn failed(error: anyhow::Error) -> Self {
        let again = || anyhow::anyhow!("{error:#}");
        Self {
            albums: Err(again()),
            playlists: Err(again()),
            artists: Err(again()),
            tracks: Err(error),
            mixed: None,
        }
    }

    /// Whether no kind came back at all.
    pub fn is_failed(&self) -> bool {
        self.tracks.is_err()
            && self.albums.is_err()
            && self.playlists.is_err()
            && self.artists.is_err()
    }

    /// Runs the four searches at once and hands each kind to `preview` as it lands, so a quick
    /// kind shows while a slow one is still on its way.
    pub async fn streamed(
        tracks: impl Future<Output = anyhow::Result<Vec<Track>>>,
        albums: impl Future<Output = anyhow::Result<Vec<Album>>>,
        playlists: impl Future<Output = anyhow::Result<Vec<Playlist>>>,
        artists: impl Future<Output = anyhow::Result<Vec<SavedArtist>>>,
        preview: &tokio::sync::mpsc::Sender<SearchPart>,
    ) -> Self {
        let (tracks, albums, playlists, artists) = futures::join!(
            handed(tracks, preview, SearchPart::Tracks),
            handed(albums, preview, SearchPart::Albums),
            handed(playlists, preview, SearchPart::Playlists),
            handed(artists, preview, SearchPart::Artists),
        );
        Self {
            tracks,
            albums,
            playlists,
            artists,
            mixed: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HomeFeed {
    /// What the user has been playing lately, in every shape the provider lists it: songs and
    /// videos, but also the albums, playlists and artists they came from.
    pub listen_again: Vec<GenreItem>,
    pub quick_picks: Option<Vec<Track>>,
    pub sections: Vec<GenreSection>,
}

/// One pick a provider's editors put at the top of a page, with the few words they file it
/// under, such as "New album" or "Updated playlist", in the provider's own language.
#[derive(Clone, Debug, PartialEq)]
pub struct Featured {
    pub badge: String,
    pub item: GenreItem,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GenreDetail {
    pub name: String,
    /// What the editors lead the page with, drawn larger above its shelves. Empty on a page
    /// that leads with nothing.
    pub featured: Vec<Featured>,
    pub sections: Vec<GenreSection>,
}

impl GenreDetail {
    /// The picture a tile for this genre wears: the first album cover on the page, else the
    /// first playlist cover.
    pub fn cover(&self) -> Option<String> {
        let items = || self.sections.iter().flat_map(|section| &section.items);
        let album = items().find_map(|item| match item {
            GenreItem::Album(album) => album.cover.clone(),
            _ => None,
        });
        album.or_else(|| {
            items().find_map(|item| match item {
                GenreItem::Playlist(playlist) => playlist.cover.clone(),
                _ => None,
            })
        })
    }
}

/// A section of a track to skip, such as a sponsor read in a video, with an exclusive end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkipSegment {
    pub start: Duration,
    pub end: Duration,
    /// The length of the recording the section was marked on, which may differ from the track.
    pub recording: Duration,
}

impl SkipSegment {
    /// Whether the section was marked on a recording of `duration`, give or take rounding. An
    /// unknown or different length must never cause an automatic seek.
    pub fn matches_duration(&self, duration: Duration) -> bool {
        const TOLERANCE: Duration = Duration::from_secs(2);
        !duration.is_zero() && self.recording.abs_diff(duration) <= TOLERANCE
    }
}

/// What reading a playlist file into the library came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportedPlaylist {
    /// The playlist made from the file, or `None` when none of its songs is in the library,
    /// in which case nothing was made.
    pub playlist: Option<Playlist>,
    /// The file's name without its extension, which the new playlist is called.
    pub name: String,
    /// How many entries named a file the library does not hold, and so were left out.
    pub skipped: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackTags {
    pub title: String,
    /// The track's artists, one name each, in the order the file credits them.
    pub artists: Vec<String>,
    pub album: String,
    /// The album's artists, one name each, in the order the file credits them.
    pub album_artists: Vec<String>,
    pub track_number: String,
    pub track_total: String,
    pub disc_number: String,
    pub disc_total: String,
    /// The release date as the file holds it, a bare year such as `2004` or a full date such as
    /// `2004-05-12`.
    pub date: String,
    pub genre: String,
    pub composer: String,
    pub publisher: String,
    pub isrc: String,
    pub comment: String,
    pub lyrics: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaylistDetail {
    pub playlist: Playlist,
    pub tracks: Vec<Track>,
    pub continuation: Option<String>,
}

/// Which end of a list holds the songs added last, for a list that comes in the order its songs
/// were added but has no date on each. A Date added sort on such a list follows its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrival {
    OldestFirst,
    NewestFirst,
}

impl Arrival {
    /// Puts a row the listener just added where the provider will list it: last in an
    /// oldest-first list, first in a newest-first one.
    pub fn admit<T>(self, rows: &mut Vec<T>, row: T) {
        match self {
            Self::OldestFirst => rows.push(row),
            Self::NewestFirst => rows.insert(0, row),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArtistProfile {
    pub name: String,
    pub cover_large: Option<String>,
    pub biography: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedArtist {
    pub id: ItemId,
    pub name: String,
    pub cover: Option<String>,
    pub added_at: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Artist {
    pub name: String,
    pub cover_large: Option<String>,
    /// A wide picture for the top of the artist page, when the provider keeps one apart from
    /// the portrait in `cover_large`.
    pub banner: Option<String>,
    pub biography: Option<String>,
    pub monthly_listeners: Option<u64>,
    /// How many accounts follow the artist, when the provider counts followers apart from
    /// listeners. Left empty rather than zero when the provider does not say.
    pub followers: Option<u64>,
    pub top_tracks: Vec<Track>,
    /// Releases of every kind together, in the order [`newest_first`] gives.
    pub albums: Vec<Album>,
    pub upcoming_release: Option<UpcomingRelease>,
}

/// A release the provider puts on an artist page while its countdown runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpcomingRelease {
    pub album: Album,
    /// The provider's countdown target in Unix seconds.
    pub release_at: i64,
}

/// Orders releases by release date, newest first. Releases of one day keep the order they came in
/// and those without a date go last. A provider runs an artist's releases through it once every
/// listing it read them from is put together.
pub fn newest_first(mut albums: Vec<Album>) -> Vec<Album> {
    albums.sort_by_key(|album| Reverse(album.release_date));
    albums
}

/// What an artist page fills in once its overview is already on screen. Every list
/// replaces what `MusicApi::artist` answered with, and an empty one leaves that part alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtistCatalogue {
    /// Releases of every kind together. For an artist page they come in the order [`newest_first`]
    /// gives, while the feed of new releases orders them itself.
    pub albums: Vec<Album>,
    pub top_tracks: Vec<Track>,
    /// What the artist guests on, from the provider's appears-on listing.
    pub appears_on: Vec<Album>,
    /// The playlists the artist put together, apart from their releases.
    pub playlists: Vec<Playlist>,
}

impl ArtistCatalogue {
    pub fn is_empty(&self) -> bool {
        self.albums.is_empty()
            && self.top_tracks.is_empty()
            && self.appears_on.is_empty()
            && self.playlists.is_empty()
    }

    /// The catalogue without the releases that came out before `since`, and whether there were
    /// any. One that names no full day stays.
    pub fn released_since(mut self, since: jiff::civil::Date) -> (Self, bool) {
        let count = self.albums.len() + self.appears_on.len();
        let recent = |album: &Album| {
            let day = album.release_date.and_then(ReleaseDate::full_day);
            day.is_none_or(|day| day >= since)
        };
        self.albums.retain(recent);
        self.appears_on.retain(recent);
        let older = self.albums.len() + self.appears_on.len() < count;
        (self, older)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lyrics {
    Plain {
        text: String,
        /// One line for each line of `text`, blank where that line needs no romanization.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        romanized: Option<RomanizedText>,
    },
    Synced {
        lines: Arc<[LyricsLine]>,
    },
}

/// No lyrics at all, as empty plain text.
impl Default for Lyrics {
    fn default() -> Self {
        Self::Plain {
            text: String::new(),
            romanized: None,
        }
    }
}

impl Lyrics {
    pub fn synced(&self) -> bool {
        matches!(self, Self::Synced { .. })
    }

    pub fn worded(&self) -> bool {
        match self {
            Self::Plain { .. } => false,
            Self::Synced { lines } => lines.iter().any(LyricsLine::worded),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::Plain { text, .. } => text.trim().is_empty(),
            Self::Synced { lines } => lines.is_empty(),
        }
    }

    /// The words of the whole sheet without timing, one sung line a line, backing vocals
    /// included.
    pub fn text(&self) -> String {
        match self {
            Self::Plain { text, .. } => text.clone(),
            Self::Synced { lines } => lines
                .iter()
                .flat_map(|line| {
                    std::iter::once(line.text.as_str())
                        .chain(line.secondary.iter().map(|lane| lane.text.as_str()))
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }

    pub fn span(&self) -> Option<Duration> {
        let Self::Synced { lines } = self else {
            return None;
        };
        lines
            .iter()
            .map(|line| line.end.unwrap_or(line.start))
            .max()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricsLine {
    pub start: Duration,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<Duration>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub romanized: Option<RomanizedText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<LyricsWord>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secondary: Vec<LyricsLane>,
    #[serde(default, skip_serializing_if = "Voice::lead")]
    pub voice: Voice,
}

impl LyricsLine {
    pub fn worded(&self) -> bool {
        self.words.as_ref().is_some_and(|words| !words.is_empty())
            || self.secondary.iter().any(LyricsLane::worded)
    }

    pub fn sung_end(&self) -> Option<Duration> {
        let primary = self
            .words
            .as_ref()
            .and_then(|words| words.iter().rev().find(|word| !word.text.trim().is_empty()))
            .map(|word| word.end.max(word.start).max(self.start))
            .or(self.end);
        self.secondary
            .iter()
            .filter_map(LyricsLane::sung_end)
            .chain(primary)
            .max()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricsLane {
    pub start: Duration,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<Duration>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub romanized: Option<RomanizedText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<LyricsWord>>,
}

impl LyricsLane {
    pub fn worded(&self) -> bool {
        self.words.as_ref().is_some_and(|words| !words.is_empty())
    }

    pub fn sung_end(&self) -> Option<Duration> {
        self.words
            .as_ref()
            .and_then(|words| words.iter().rev().find(|word| !word.text.trim().is_empty()))
            .map(|word| word.end.max(word.start).max(self.start))
            .or(self.end)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RomanizedText {
    pub text: String,
    /// The parts of `text` in order and when each is sung, for a line whose own words are timed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<LyricsWord>>,
    pub writing_system: WritingSystem,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WritingSystem {
    Japanese,
    Chinese,
    Korean,
    Cyrillic,
    Greek,
    Arabic,
    #[default]
    Other,
}

impl WritingSystem {
    pub const ALL: [Self; 7] = [
        Self::Japanese,
        Self::Chinese,
        Self::Korean,
        Self::Cyrillic,
        Self::Greek,
        Self::Arabic,
        Self::Other,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Voice {
    #[default]
    Lead,
    Counter,
}

impl Voice {
    pub fn lead(&self) -> bool {
        matches!(self, Self::Lead)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricsWord {
    pub start: Duration,
    pub end: Duration,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
/// A track as the lyrics sources ask a provider about it: the slug of the account it belongs to,
/// the provider that account is one of, and the track's id there.
pub struct TrackKey {
    pub provider: &'static str,
    pub kind: &'static str,
    pub id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LyricsQuery {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration: Duration,
    /// The recording's code, which a source that knows it answers for whatever the song is called.
    pub isrc: Option<Isrc>,
    pub track: Option<TrackKey>,
}

impl LyricsQuery {
    /// The track's id when it belongs to `provider`, on whichever of its accounts.
    pub fn id_for(&self, provider: &str) -> Option<&str> {
        self.key_for(provider).map(|track| track.id.as_str())
    }

    /// The track and the slug of the account it belongs to, when that account is one of
    /// `provider`'s.
    pub fn key_for(&self, provider: &str) -> Option<&TrackKey> {
        self.track.as_ref().filter(|track| track.kind == provider)
    }

    /// Whether `other` asks about the same song. Lengths a couple of seconds apart count as one,
    /// since a player learns the exact length from the decoder only after a song starts, and the
    /// lyrics found for the listed length still fit it.
    pub fn asks_same(&self, other: &LyricsQuery) -> bool {
        self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.track == other.track
            && self.fits_length(other.duration)
            && self.fits_recording(other.isrc.as_ref())
    }

    /// Whether a song listed with `isrc` is the recording asked about. A listing that leaves the
    /// code out still is, while a code learned where none was known is a new question.
    pub fn fits_recording(&self, isrc: Option<&Isrc>) -> bool {
        isrc.is_none() || self.isrc.as_ref() == isrc
    }

    /// Whether a song of `duration` is as long as the one asked about, give or take the rounding
    /// of a listed length. A length learned where none was known is a new question.
    pub fn fits_length(&self, duration: Duration) -> bool {
        const TOLERANCE: Duration = Duration::from_secs(2);
        match (self.duration.is_zero(), duration.is_zero()) {
            (true, true) => true,
            (false, false) => self.duration.abs_diff(duration) <= TOLERANCE,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LyricsHit {
    pub source: &'static str,
    pub trust: u32,
    pub lyrics: Lyrics,
    pub instrumental: bool,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration: Option<Duration>,
    /// The recording the source keeps the sheet under, where it says.
    pub isrc: Option<Isrc>,
    pub writers: Vec<String>,
    /// The page and submitter a community source asks to be credited with for this one sheet,
    /// on top of its own name.
    pub attribution: Option<LyricsAttribution>,
}

/// Where a sheet from a community source lives and who submitted it, both of which the source
/// asks every app that shows the sheet to link.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsAttribution {
    /// The sheet's own page at the source, where a listener can vote on it or fix it.
    pub page: String,
    pub submitter: Option<LyricsSubmitter>,
}

/// The person who submitted a sheet, with their profile at the source.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsSubmitter {
    pub name: String,
    pub page: String,
}

/// Something the provider keeps sidebar pins for, with whether it is pinned now. Its kind and id
/// are what `Pins::set_pinned` takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinTarget {
    /// The playlist, album or artist pinned. The liked songs have no id and keep an empty one.
    pub id: ItemId,
    pub name: String,
    pub subtitle: String,
    pub cover: Option<String>,
    pub kind: PinTargetKind,
    pub pinned: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PinTargetKind {
    Playlist,
    Album,
    Artist,
    LikedSongs,
    Audiobook,
    Show,
    Folder,
}

/// How a provider answered a pin change. `LimitReached` means it turned the pin away for
/// holding too many already, and `Outside` that it can only pin what is in the listener's
/// library. Either way the pin stays a local one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinOutcome {
    Updated,
    /// The provider accepted the write but its list may omit the pin.
    Accepted,
    LimitReached,
    Outside,
}

/// Awaits one kind of a search and hands a copy of what it found to `preview`, unless nobody
/// listens any more.
async fn handed<T: Clone>(
    work: impl Future<Output = anyhow::Result<Vec<T>>>,
    preview: &tokio::sync::mpsc::Sender<SearchPart>,
    wrap: impl FnOnce(Vec<T>) -> SearchPart,
) -> anyhow::Result<Vec<T>> {
    let rows = work.await?;
    if !preview.is_closed() {
        preview.send(wrap(rows.clone())).await.ok();
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labelled(label: &str, copyrights: &[&str]) -> Album {
        Album {
            label: label.to_owned(),
            copyrights: copyrights.iter().map(|line| (*line).to_owned()).collect(),
            ..Album::default()
        }
    }

    #[test]
    fn no_label_placeholder_shows_no_label_or_copyright() {
        let album = labelled("[no label]", &["℗ 2020 [No Label]"]);
        assert_eq!(album.label_name(), None);
        assert!(album.copyright_lines().is_empty());
        assert_eq!(labelled(" [NO LABEL] ", &[]).label_name(), None);
    }

    #[test]
    fn real_label_and_copyrights_are_kept() {
        let album = labelled(" Warp ", &["℗ 2020 Warp Records", "© 2020 Warp"]);
        assert_eq!(album.label_name(), Some("Warp"));
        assert_eq!(
            album.copyright_lines(),
            ["℗ 2020 Warp Records", "© 2020 Warp"]
        );
    }

    #[test]
    fn missing_label_is_unchanged() {
        let album = labelled("", &[]);
        assert_eq!(album.label_name(), None);
        assert!(album.copyright_lines().is_empty());
        assert_eq!(labelled("  ", &["© 2020 Someone"]).label_name(), None);
        assert_eq!(
            labelled("", &["© 2020 Someone"]).copyright_lines(),
            ["© 2020 Someone"]
        );
    }

    #[test]
    fn musicbrainz_types_name_the_release() {
        let cases = [
            (&["ep"][..], false, ReleaseType::Ep),
            (&["EP", "Live"], false, ReleaseType::Ep),
            (&["single"], false, ReleaseType::Single),
            (&["album", "compilation"], false, ReleaseType::Compilation),
            (&["Album; Compilation"], false, ReleaseType::Compilation),
            (&["ep/compilation"], false, ReleaseType::Ep),
            (&["album"], true, ReleaseType::Compilation),
            (&["album", "soundtrack"], false, ReleaseType::Album),
            (&[], false, ReleaseType::Album),
        ];
        for (types, compilation, expected) in cases {
            assert_eq!(
                ReleaseType::from_musicbrainz(types.iter().copied(), compilation),
                expected,
                "{types:?}"
            );
        }
    }

    /// Tracks as v0.52.0 wrote them, before the rare fields moved into a box: a default track,
    /// a track that fills every field and a radio station.
    const V0_52_0: [&str; 3] = [
        r#"{"id":null,"name":"","subtitle_len":0,"playable":false,"artists":"","artist_refs":[],"album":"","album_artist":"","album_id":null,"cover":null,"duration":{"secs":0,"nanos":0},"added_at":null,"added_by":null,"release_date":null,"playcount":null,"popularity":0,"explicit":false,"track_number":0,"disc_number":0,"isrc":null,"genres":[],"tags":[],"moods":[],"bpm":null,"languages":[],"credits":[]}"#,
        r#"{"id":"4uLU6hMCjMI75M1A2tKUQC","name":"Blue Monday (Remastered)","subtitle_len":12,"playable":true,"artists":"New Order, Arthur Baker","artist_refs":[{"name":"New Order","id":"0yNLKJebCb8Aueb54LYya3"},{"name":"Arthur Baker","id":null,"channel":true}],"album":"Power, Corruption & Lies","album_artist":"New Order","album_id":"2Gq5U3rDvaJfvKpUnHfJ5d","cover":"https://i.scdn.co/image/ab67616d00001e02cover","duration":{"secs":447,"nanos":500000000},"added_at":1700000000,"added_by":{"id":"sleeper","name":"Sleeper","avatar":"https://avatar"},"release_date":"1983-03-07","playcount":123456789,"popularity":71,"explicit":true,"track_number":1,"disc_number":2,"isrc":"GBAAP0300011","genres":["Synth-pop","New wave"],"tags":["Dance"],"moods":["Energetic"],"bpm":130.5,"languages":["en"],"credits":[{"name":"New Order","role":"Main artist","id":"0yNLKJebCb8Aueb54LYya3"},{"name":"Stephen Morris","role":"Composer","id":null}]}"#,
        r#"{"id":"station:https://stream.example/radio","name":"Radio","subtitle_len":0,"playable":true,"artists":"","artist_refs":[],"album":"","album_artist":"","album_id":null,"cover":null,"duration":{"secs":0,"nanos":0},"added_at":null,"added_by":null,"release_date":null,"playcount":null,"popularity":0,"explicit":false,"track_number":0,"disc_number":0,"isrc":null,"genres":[],"tags":[],"moods":[],"bpm":null,"languages":[],"credits":[]}"#,
    ];

    /// The second of [`V0_52_0`], built by hand.
    fn blue_monday() -> Track {
        Track {
            id: Some(TrackId::Provider("4uLU6hMCjMI75M1A2tKUQC".to_owned())),
            name: "Blue Monday (Remastered)".to_owned(),
            subtitle_len: 12,
            playable: true,
            artists: "New Order, Arthur Baker".into(),
            artist_refs: Arc::from([
                ArtistRef {
                    name: "New Order".to_owned(),
                    id: Some(ItemId::provider("0yNLKJebCb8Aueb54LYya3")),
                    channel: false,
                },
                ArtistRef {
                    name: "Arthur Baker".to_owned(),
                    id: None,
                    channel: true,
                },
            ]),
            album: "Power, Corruption & Lies".into(),
            album_artist: "New Order".into(),
            album_id: Some(ItemId::provider("2Gq5U3rDvaJfvKpUnHfJ5d")),
            cover: Some("https://i.scdn.co/image/ab67616d00001e02cover".into()),
            duration: Duration::from_millis(447_500),
            added_at: Some(1_700_000_000),
            release_date: ReleaseDate::from_parts(1983, 3, 7),
            popularity: 71,
            explicit: true,
            track_number: 1,
            disc_number: 2,
            genres: vec!["Synth-pop".to_owned(), "New wave".to_owned()],
            meta: TrackMeta {
                added_by: Some(Arc::new(Contributor {
                    id: "sleeper".to_owned(),
                    name: "Sleeper".to_owned(),
                    avatar: Some("https://avatar".to_owned()),
                })),
                playcount: Some(123_456_789),
                isrc: Some("GBAAP0300011".to_owned()),
                tags: vec!["Dance".to_owned()],
                moods: vec!["Energetic".to_owned()],
                bpm: Some(130.5),
                languages: vec!["en".to_owned()],
                work: None,
                ai: false,
                musicbrainz: MusicBrainzRelease::default(),
            }
            .into(),
        }
    }

    #[test]
    fn a_track_reads_and_writes_as_v0_52_0_stored_it() {
        let [default, full, station] = V0_52_0.map(|stored| {
            let track: Track = serde_json::from_str(stored).unwrap();
            let written = serde_json::to_value(&track).unwrap();
            let mut expected = serde_json::from_str::<serde_json::Value>(stored).unwrap();
            // credits moved to `MusicApi::credits`, so a row that still holds them reads as before
            expected.as_object_mut().unwrap().remove("credits");
            assert_eq!(written, expected);
            track
        });
        assert_eq!(default, Track::default());
        assert!(default.meta.0.is_none());
        assert_eq!(full, blue_monday());
        assert_eq!(
            station,
            RadioStation {
                name: "Radio".to_owned(),
                address: "https://stream.example/radio".to_owned(),
                ..RadioStation::default()
            }
            .track()
        );
        // the local index tells a current row by this key, so it is written even when empty
        assert!(
            serde_json::to_string(&default)
                .unwrap()
                .contains(r#""moods":["#)
        );
    }

    #[test]
    fn a_station_website_is_only_ever_on_the_web() {
        let website = |homepage: &str| {
            let station = RadioStation {
                homepage: Some(homepage.to_owned()),
                ..RadioStation::default()
            };
            station.website().map(str::to_owned)
        };
        for open in ["https://somafm.com/", "HTTP://somafm.com"] {
            assert_eq!(website(open).as_deref(), Some(open));
        }
        for shut in [
            "",
            "somafm.com",
            "file:///etc/passwd",
            "smb://server/share",
            r"\\server\share\radio.exe",
            "javascript:https://somafm.com",
        ] {
            assert_eq!(website(shut), None, "{shut}");
        }
    }

    #[test]
    fn a_row_without_the_rare_fields_boxes_nothing() {
        let track: Track =
            serde_json::from_str(r#"{"name":"Blue Monday","genres":["Synth-pop"]}"#).unwrap();
        assert_eq!(track.genres, ["Synth-pop"]);
        assert!(track.meta.0.is_none());
    }

    #[test]
    fn a_track_stays_small() {
        // 432 bytes each before the rare fields were boxed and the album text was shared.
        assert!(size_of::<Track>() <= 240, "{}", size_of::<Track>());
        assert!(size_of::<GenreItem>() <= 240, "{}", size_of::<GenreItem>());
    }

    #[test]
    fn a_default_track_owns_nothing() {
        let (one, two) = (Track::default(), Track::default());
        assert!(Arc::ptr_eq(&one.album, &two.album));
        assert!(Arc::ptr_eq(&one.artist_refs, &two.artist_refs));
        assert!(one.meta.0.is_none());
    }

    #[test]
    fn an_empty_meta_is_never_boxed() {
        assert!(Meta::from(TrackMeta::default()).0.is_none());
        let mut meta = Meta::default();
        meta.edit(|meta| meta.isrc = None);
        assert!(meta.0.is_none());
        meta.edit(|meta| meta.isrc = Some("GBAAP0300011".to_owned()));
        assert_eq!(meta.isrc.as_deref(), Some("GBAAP0300011"));
        assert_ne!(meta, Meta::default());
        meta.edit(|meta| meta.isrc = None);
        assert!(meta.0.is_none());
        assert_eq!(meta, Meta::default());
    }

    #[test]
    fn repeated_text_is_shared_once() {
        let track = |album: &str| Track {
            artists: "New Order".into(),
            artist_refs: Arc::from([ArtistRef {
                name: "New Order".to_owned(),
                id: Some(ItemId::provider("0yNLKJebCb8Aueb54LYya3")),
                channel: false,
            }]),
            album: album.into(),
            album_artist: "".into(),
            cover: Some(format!("https://cover/{album}").into()),
            ..Track::default()
        };
        let mut tracks = [track("Low-Life"), track("Low-Life"), track("Brotherhood")];
        assert!(!Arc::ptr_eq(&tracks[0].album, &tracks[1].album));

        share_text(&mut tracks);
        let [first, second, third] = &tracks;
        assert!(Arc::ptr_eq(&first.album, &second.album));
        assert!(Arc::ptr_eq(
            first.cover.as_ref().unwrap(),
            second.cover.as_ref().unwrap()
        ));
        assert!(!Arc::ptr_eq(&first.album, &third.album));
        assert_eq!(&*third.album, "Brotherhood");
        assert!(Arc::ptr_eq(&first.artists, &third.artists));
        assert!(Arc::ptr_eq(&first.artist_refs, &third.artist_refs));
        // an empty text goes back to the one every default track shares
        assert!(Arc::ptr_eq(
            &first.album_artist,
            &Track::default().album_artist
        ));
    }

    #[test]
    fn a_decoded_length_asks_the_same_lyrics_question() {
        let listed = LyricsQuery {
            title: "Heavener".to_owned(),
            artist: "Invent Animate".to_owned(),
            duration: Duration::from_millis(229_000),
            ..LyricsQuery::default()
        };
        let decoded = LyricsQuery {
            duration: Duration::from_millis(229_640),
            ..listed.clone()
        };
        assert!(listed.asks_same(&decoded));
        let other_cut = LyricsQuery {
            duration: Duration::from_secs(260),
            ..listed.clone()
        };
        assert!(!listed.asks_same(&other_cut));
        // a length learned where none was listed is worth asking about again
        let unlisted = LyricsQuery {
            duration: Duration::ZERO,
            ..listed.clone()
        };
        assert!(!unlisted.asks_same(&listed));
        // so is a recording code, while a listing that drops the code asks nothing new
        let coded = LyricsQuery {
            isrc: Isrc::read("GBAAP0300011"),
            ..listed.clone()
        };
        assert!(!listed.asks_same(&coded));
        assert!(coded.asks_same(&listed));
    }
}
