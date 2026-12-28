//! Apple Music's JSON turned into Sonora's models.
//!
//! Every resource arrives in the same envelope: an `id`, a `type`, an `attributes` object and
//! sometimes `relationships`. A library resource carries its own id (`i.`, `l.`, `r.`, `p.`)
//! and, when it was asked for with `include=catalog`, the catalog resource it came from.
//! Library rows without a catalog id (uploads, iTunes-synced albums, and library-only artists)
//! keep their library id (`i.`, `l.`, `r.`).
//!
//! An answer is read straight from its text into the shapes below, which keep only the fields a
//! reader here looks at and borrow their strings from that text. A field Apple sends in some
//! other shape than the one expected reads as absent, the way a missing one does.
//!
//! Nothing here fails the caller: a row that cannot be read is left out, which is what keeps one
//! odd entry in a library of thousands from emptying a page.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt::{self, Write as _};
use std::marker::PhantomData;
use std::sync::Mutex;
use std::time::Duration;

use music::{
    Album, Artist, ArtistProfile, ArtistRef, Contributor, ItemId, PinTarget, PinTargetKind,
    Playlist, ReleaseType, SavedArtist, Track, TrackId, TrackMeta, UpcomingRelease, calendar,
};
use serde::Deserialize;
use serde::de::value::MapAccessDeserializer;
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;

/// The size artwork is asked to render at, and the larger one for a page header.
pub const ART: u32 = 600;
pub const HERO: u32 = 1200;
/// The widest an artist banner is asked for, since it spans the whole page.
const BANNER: u64 = 2400;

/// The artist views the page shows first, before every edition arrives from the artist's albums.
/// Apple keeps live albums and compilations out of `full-albums`, so each needs its own view.
pub const DISCOGRAPHY: [&str; 4] = [
    "full-albums",
    "live-albums",
    "compilation-albums",
    "singles",
];

/// One field of an answer as whatever JSON Apple put at its place. A leaf is never looked
/// inside, so an object or an array there is skipped and only noted as present.
#[derive(Default)]
pub enum Leaf<'a> {
    /// Nothing was sent under this name.
    #[default]
    Absent,
    Text(Cow<'a, str>),
    Unsigned(u64),
    Signed(i64),
    Real(f64),
    Flag(bool),
    /// Present, but null, an object or an array.
    Other,
}

/// The top level of an answer. The rows sit under `data`, and `results` holds whatever else an
/// endpoint answers with, read as `R`.
#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a, R: Loose<'de>"))]
pub struct Answer<'a, R = IgnoredAny> {
    #[serde(deserialize_with = "loose")]
    pub data: Vec<Resource<'a>>,
    pub next: Leaf<'a>,
    #[serde(deserialize_with = "loose")]
    pub meta: Meta<'a>,
    #[serde(deserialize_with = "loose")]
    pub results: R,
    /// The resources of an answer asked for with `format[resources]=map`, by type and then id.
    #[serde(deserialize_with = "loose")]
    pub resources: Members<'a, Members<'a, Resource<'a>>>,
}

/// A page of a listing with every row left as the text it arrived as, so a row is only parsed
/// while a reader looks at it.
#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Outline<'a> {
    #[serde(deserialize_with = "loose")]
    pub data: Vec<Raw<'a>>,
    pub next: Leaf<'a>,
    #[serde(deserialize_with = "loose")]
    pub meta: Meta<'a>,
}

/// One row of a page, kept as the text it arrived as.
pub struct Raw<'a>(&'a RawValue);

#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Meta<'a> {
    pub total: Leaf<'a>,
}

/// The `results` of a search, one relation per type of hit.
#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Search<'a> {
    #[serde(deserialize_with = "loose")]
    pub songs: Relation<'a>,
    #[serde(deserialize_with = "loose")]
    pub albums: Relation<'a>,
    #[serde(deserialize_with = "loose")]
    pub playlists: Relation<'a>,
    #[serde(deserialize_with = "loose")]
    pub artists: Relation<'a>,
    #[serde(rename = "library-artists", deserialize_with = "loose")]
    pub library_artists: Relation<'a>,
}

/// The `results` of the charts, a list of charts per type.
#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Charts<'a> {
    #[serde(deserialize_with = "loose")]
    pub songs: Vec<Relation<'a>>,
    #[serde(deserialize_with = "loose")]
    pub albums: Vec<Relation<'a>>,
    #[serde(deserialize_with = "loose")]
    pub playlists: Vec<Relation<'a>>,
}

/// The `results` of a station built from a track: the station and its first tracks.
#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Seeded<'a> {
    #[serde(deserialize_with = "loose")]
    pub station: Station<'a>,
    #[serde(deserialize_with = "loose")]
    pub tracks: Vec<Resource<'a>>,
}

#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Station<'a> {
    pub id: Leaf<'a>,
}

/// One resource, with only the parts a reader here looks at.
#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Resource<'a> {
    pub id: Leaf<'a>,
    #[serde(rename = "type")]
    pub kind: Leaf<'a>,
    /// Present whenever the row names `attributes` at all, even as something other than an
    /// object.
    #[serde(deserialize_with = "loose")]
    pub attributes: Option<Attributes<'a>>,
    #[serde(deserialize_with = "loose")]
    pub relationships: Relationships<'a>,
    #[serde(deserialize_with = "loose")]
    pub views: Views<'a>,
    /// What Apple notes about a recommendation group for its own metrics.
    #[serde(deserialize_with = "loose")]
    pub meta: RowMeta<'a>,
}

/// The `meta` of a row. Only a recommendation group's is read.
#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct RowMeta<'a> {
    #[serde(deserialize_with = "loose")]
    pub metrics: Metrics<'a>,
}

/// The metrics Apple sends with a recommendation group.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", bound(deserialize = "'de: 'a"))]
pub struct Metrics<'a> {
    /// Which kind of shelf the group is, as a number in text, such as `"9"` for the new
    /// releases picked for the listener. It stays the same in every storefront and language.
    pub module_type: Leaf<'a>,
}

/// The attributes of every kind of resource read here, in one shape.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", bound(deserialize = "'de: 'a"))]
pub struct Attributes<'a> {
    pub name: Leaf<'a>,
    pub artist_name: Leaf<'a>,
    pub album_name: Leaf<'a>,
    pub curator_name: Leaf<'a>,
    /// The handle of the account that shared a playlist. A playlist of Apple's or of another
    /// curator has none.
    pub curator_social_handle: Leaf<'a>,
    /// The unique name of an account, which its page opens by.
    pub handle: Leaf<'a>,
    /// How the listener stands to an account, sent only when asked for with
    /// `extend=followState`.
    pub follow_state: Leaf<'a>,
    /// The page of the resource on music.apple.com.
    pub url: Leaf<'a>,
    /// The few words over a pick in an editorial carousel, such as "NEW ALBUM".
    pub design_badge: Leaf<'a>,
    pub content_rating: Leaf<'a>,
    pub release_date: Leaf<'a>,
    pub record_label: Leaf<'a>,
    pub copyright: Leaf<'a>,
    pub artist_bio: Leaf<'a>,
    pub date_added: Leaf<'a>,
    pub last_modified_date: Leaf<'a>,
    pub duration_in_millis: Leaf<'a>,
    pub isrc: Leaf<'a>,
    pub track_number: Leaf<'a>,
    pub disc_number: Leaf<'a>,
    pub track_count: Leaf<'a>,
    pub is_single: Leaf<'a>,
    pub is_compilation: Leaf<'a>,
    /// Whether an album is announced but not out yet, which Apple sends as a pre-release.
    pub is_prerelease: Leaf<'a>,
    pub can_edit: Leaf<'a>,
    pub has_collaboration: Leaf<'a>,
    pub is_public: Leaf<'a>,
    /// Only whether it is there matters: every real genre has a parent.
    pub parent_id: Leaf<'a>,
    pub personal_rating: Leaf<'a>,
    pub in_favorites: Leaf<'a>,
    /// What a recommendation group is, such as `recently-played`.
    pub kind: Leaf<'a>,
    /// Whether a recommendation group has a page of its own that lists more than its shelf.
    pub has_see_all: Leaf<'a>,
    /// Whether a station is a live broadcast, which plays no tracks of its own.
    pub is_live: Leaf<'a>,
    #[serde(deserialize_with = "loose")]
    pub genre_names: Vec<Leaf<'a>>,
    /// Present whenever Apple sent play parameters, which is what makes a song streamable. Apple
    /// sends null for a song that does not stream, and that reads as absent.
    #[serde(deserialize_with = "nullable")]
    pub play_params: Option<PlayParams<'a>>,
    #[serde(deserialize_with = "loose")]
    pub artwork: Artwork<'a>,
    /// The wide pictures Apple keeps for an artist page, sent only when asked for with
    /// `extend=editorialArtwork`.
    #[serde(deserialize_with = "loose")]
    pub editorial_artwork: Editorial<'a>,
    #[serde(deserialize_with = "loose")]
    pub editorial_notes: Notes<'a>,
    #[serde(deserialize_with = "loose")]
    pub title: Title<'a>,
    #[serde(deserialize_with = "loose")]
    pub loudness: Loudness<'a>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", bound(deserialize = "'de: 'a"))]
pub struct PlayParams<'a> {
    pub id: Leaf<'a>,
    pub catalog_id: Leaf<'a>,
    /// The catalog song a library row plays as now. It differs from `catalog_id` when Apple
    /// pulled the old id and delivered the song again under a new one.
    pub reporting_id: Leaf<'a>,
    /// The catalog id a library playlist was shared under. A playlist never shared has none.
    pub global_id: Leaf<'a>,
    /// The hash Apple's play reports name a station by, beside its id. Not every station has one.
    pub station_hash: Leaf<'a>,
}

#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Artwork<'a> {
    pub url: Leaf<'a>,
    pub width: Leaf<'a>,
    pub height: Leaf<'a>,
}

/// The editorial pictures of an artist, in the order a page banner prefers them.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", bound(deserialize = "'de: 'a"))]
pub struct Editorial<'a> {
    #[serde(deserialize_with = "loose")]
    pub banner_uber: Artwork<'a>,
    #[serde(deserialize_with = "loose")]
    pub super_hero_wide: Artwork<'a>,
    #[serde(deserialize_with = "loose")]
    pub centered_fullscreen_background: Artwork<'a>,
}

/// What Apple writes about an artist. Some answers send it as one string, kept in `text`, and
/// others as an object with a `standard` and a `short` text.
#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Notes<'a> {
    #[serde(skip)]
    pub text: Leaf<'a>,
    pub standard: Leaf<'a>,
    pub short: Leaf<'a>,
}

/// The title of a recommendation group.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", bound(deserialize = "'de: 'a"))]
pub struct Title<'a> {
    pub string_for_display: Leaf<'a>,
}

/// The loudness an audio analysis measured, as integrated LUFS and a true peak in dBFS.
#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Loudness<'a> {
    #[serde(deserialize_with = "loose")]
    pub main: Measure<'a>,
}

#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Measure<'a> {
    pub value: Leaf<'a>,
    pub peak: Leaf<'a>,
}

/// The relationships of a resource that any reader here follows.
#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Relationships<'a> {
    #[serde(deserialize_with = "loose")]
    pub catalog: Relation<'a>,
    #[serde(deserialize_with = "loose")]
    pub artists: Relation<'a>,
    #[serde(deserialize_with = "loose")]
    pub albums: Relation<'a>,
    #[serde(deserialize_with = "loose")]
    pub tracks: Relation<'a>,
    #[serde(deserialize_with = "loose")]
    pub contents: Relation<'a>,
    /// The tabs of an editorial grouping, the page the web player's New is drawn from.
    #[serde(deserialize_with = "loose")]
    pub tabs: Relation<'a>,
    /// The shelves of an editorial tab.
    #[serde(deserialize_with = "loose")]
    pub children: Relation<'a>,
    #[serde(rename = "audio-analysis", deserialize_with = "loose")]
    pub audio_analysis: Relation<'a>,
    /// The playlists an account shows on its page.
    #[serde(rename = "shared-playlists", deserialize_with = "loose")]
    pub shared_playlists: Relation<'a>,
}

/// One relationship or view: the resources it holds.
#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Relation<'a> {
    /// Present whenever the relationship names `data` at all. An included catalog relationship
    /// that came back without one names a song Apple has since pulled.
    #[serde(deserialize_with = "loose")]
    pub data: Option<Vec<Resource<'a>>>,
    /// Where the rest of the rows are, when Apple did not send all of them along.
    pub next: Leaf<'a>,
}

/// The named views an artist or an album page is asked for.
#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
pub struct Views<'a> {
    #[serde(rename = "top-songs", deserialize_with = "loose")]
    top_songs: Relation<'a>,
    #[serde(rename = "full-albums", deserialize_with = "loose")]
    full_albums: Relation<'a>,
    #[serde(rename = "live-albums", deserialize_with = "loose")]
    live_albums: Relation<'a>,
    #[serde(rename = "compilation-albums", deserialize_with = "loose")]
    compilation_albums: Relation<'a>,
    #[serde(rename = "singles", deserialize_with = "loose")]
    singles: Relation<'a>,
    #[serde(rename = "appears-on-albums", deserialize_with = "loose")]
    appears_on_albums: Relation<'a>,
    #[serde(rename = "related-albums", deserialize_with = "loose")]
    related_albums: Relation<'a>,
    /// The other editions of an album, as Apple itself groups them.
    #[serde(rename = "other-versions", deserialize_with = "loose")]
    other_versions: Relation<'a>,
    #[serde(rename = "similar-artists", deserialize_with = "loose")]
    similar_artists: Relation<'a>,
    /// The artist's newest release, which Apple puts here before it comes out too.
    #[serde(rename = "latest-release", deserialize_with = "loose")]
    latest_release: Relation<'a>,
}

/// The members of an object in the order Apple sent them, each read as `V`.
pub struct Members<'a, V>(Vec<(Cow<'a, str>, V)>);

/// A part of an answer that reads whatever JSON sits at its place. Anything that is not its
/// own shape reads as its default and is skipped without being kept.
pub trait Loose<'de>: Default {
    fn loose<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(Loosely(PhantomData))
    }

    /// Reads an object at this place.
    fn object<A: MapAccess<'de>>(mut map: A) -> Result<Self, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(Self::default())
    }

    /// Reads an array at this place.
    fn array<A: SeqAccess<'de>>(mut seq: A) -> Result<Self, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Self::default())
    }

    /// Reads a string at this place.
    fn text(_text: Cow<'de, str>) -> Self {
        Self::default()
    }
}

/// The visitor behind [`Loose::loose`]. It hands an object, an array or a string to the reader
/// and makes the default of anything else.
struct Loosely<T>(PhantomData<T>);

/// The visitor behind a [`Leaf`].
struct Seen<'a>(PhantomData<Leaf<'a>>);

/// Reads one element or member through [`Loose`].
struct Seed<T>(PhantomData<T>);

/// The visitor behind [`nullable`].
struct Nullable<T>(PhantomData<T>);

/// Reads the library songs of one listing in order and keeps their ids apart. Two library copies
/// of one catalog song would both take the catalog id, so every copy after the first plays through
/// its own library id. Make one per walk of a listing so every walk names the copies the same way.
#[derive(Default)]
pub struct LibrarySongs {
    named: Mutex<HashSet<String>>,
}

/// Reads each listed shape from an object, and as its default from anything else.
macro_rules! objects {
    ($($shape:ident),* $(,)?) => {$(
        impl<'de: 'a, 'a> Loose<'de> for $shape<'a> {
            fn object<A: MapAccess<'de>>(map: A) -> Result<Self, A::Error> {
                Self::deserialize(MapAccessDeserializer::new(map))
            }
        }
    )*};
}

objects!(
    Outline,
    Meta,
    RowMeta,
    Metrics,
    Search,
    Charts,
    Seeded,
    Station,
    Resource,
    Attributes,
    PlayParams,
    Artwork,
    Editorial,
    Title,
    Loudness,
    Measure,
    Relationships,
    Relation,
    Views,
);

impl<'a> Leaf<'a> {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Leaf::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match *self {
            Leaf::Unsigned(number) => Some(number),
            Leaf::Signed(number) => u64::try_from(number).ok(),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Leaf::Unsigned(number) => i64::try_from(number).ok(),
            Leaf::Signed(number) => Some(number),
            _ => None,
        }
    }

    /// Any number as a float, the way a whole number reads as one too.
    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            Leaf::Unsigned(number) => Some(number as f64),
            Leaf::Signed(number) => Some(number as f64),
            Leaf::Real(number) => Some(number),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match *self {
            Leaf::Flag(flag) => Some(flag),
            _ => None,
        }
    }

    /// Whether Apple sent anything under this name, null included.
    pub fn is_present(&self) -> bool {
        !matches!(self, Leaf::Absent)
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Leaf<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(Seen(PhantomData))
    }
}

impl<'de: 'a, 'a> Loose<'de> for Leaf<'a> {
    fn loose<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::deserialize(deserializer)
    }
}

impl<'de: 'a, 'a> Visitor<'de> for Seen<'a> {
    type Value = Leaf<'a>;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_bool<E>(self, flag: bool) -> Result<Leaf<'a>, E> {
        Ok(Leaf::Flag(flag))
    }

    fn visit_i64<E>(self, number: i64) -> Result<Leaf<'a>, E> {
        Ok(Leaf::Signed(number))
    }

    fn visit_u64<E>(self, number: u64) -> Result<Leaf<'a>, E> {
        Ok(Leaf::Unsigned(number))
    }

    fn visit_f64<E>(self, number: f64) -> Result<Leaf<'a>, E> {
        Ok(Leaf::Real(number))
    }

    fn visit_borrowed_str<E>(self, text: &'de str) -> Result<Leaf<'a>, E> {
        Ok(Leaf::Text(Cow::Borrowed(text)))
    }

    fn visit_str<E>(self, text: &str) -> Result<Leaf<'a>, E> {
        Ok(Leaf::Text(Cow::Owned(text.to_owned())))
    }

    fn visit_string<E>(self, text: String) -> Result<Leaf<'a>, E> {
        Ok(Leaf::Text(Cow::Owned(text)))
    }

    fn visit_unit<E>(self) -> Result<Leaf<'a>, E> {
        Ok(Leaf::Other)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Leaf<'a>, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(Leaf::Other)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Leaf<'a>, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Leaf::Other)
    }
}

impl<'de, T: Loose<'de>> Visitor<'de> for Loosely<T> {
    type Value = T;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_bool<E>(self, _: bool) -> Result<T, E> {
        Ok(T::default())
    }

    fn visit_i64<E>(self, _: i64) -> Result<T, E> {
        Ok(T::default())
    }

    fn visit_u64<E>(self, _: u64) -> Result<T, E> {
        Ok(T::default())
    }

    fn visit_f64<E>(self, _: f64) -> Result<T, E> {
        Ok(T::default())
    }

    fn visit_borrowed_str<E>(self, text: &'de str) -> Result<T, E> {
        Ok(T::text(Cow::Borrowed(text)))
    }

    fn visit_str<E>(self, text: &str) -> Result<T, E> {
        Ok(T::text(Cow::Owned(text.to_owned())))
    }

    fn visit_string<E>(self, text: String) -> Result<T, E> {
        Ok(T::text(Cow::Owned(text)))
    }

    fn visit_unit<E>(self) -> Result<T, E> {
        Ok(T::default())
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
        T::object(map)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<T, A::Error> {
        T::array(seq)
    }
}

impl<'de, T: Loose<'de>> Visitor<'de> for Nullable<T> {
    type Value = Option<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_none<E>(self) -> Result<Option<T>, E> {
        Ok(None)
    }

    fn visit_unit<E>(self) -> Result<Option<T>, E> {
        Ok(None)
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Option<T>, D::Error> {
        T::loose(deserializer).map(Some)
    }
}

impl<'de, T: Loose<'de>> DeserializeSeed<'de> for Seed<T> {
    type Value = T;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<T, D::Error> {
        T::loose(deserializer)
    }
}

impl<'de, T: Loose<'de>> Loose<'de> for Vec<T> {
    fn array<A: SeqAccess<'de>>(mut seq: A) -> Result<Self, A::Error> {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0));
        while let Some(item) = seq.next_element_seed(Seed(PhantomData))? {
            items.push(item);
        }
        Ok(items)
    }
}

/// Present whenever anything at all was sent, null included, and absent only when the name was
/// missing.
impl<'de, T: Loose<'de>> Loose<'de> for Option<T> {
    fn loose<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::loose(deserializer).map(Some)
    }
}

impl<'de> Loose<'de> for IgnoredAny {}

impl Default for Raw<'_> {
    fn default() -> Self {
        Raw(RawValue::NULL)
    }
}

impl<'de: 'a, 'a> Loose<'de> for Raw<'a> {
    fn loose<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        <&'a RawValue>::deserialize(deserializer).map(Raw)
    }
}

impl<'de: 'a, 'a, R: Loose<'de>> Loose<'de> for Answer<'a, R> {
    fn object<A: MapAccess<'de>>(map: A) -> Result<Self, A::Error> {
        Self::deserialize(MapAccessDeserializer::new(map))
    }
}

impl<'de: 'a, 'a> Loose<'de> for Notes<'a> {
    fn object<A: MapAccess<'de>>(map: A) -> Result<Self, A::Error> {
        Self::deserialize(MapAccessDeserializer::new(map))
    }

    fn text(text: Cow<'de, str>) -> Self {
        Notes {
            text: Leaf::Text(text),
            ..Notes::default()
        }
    }
}

impl<'a, V> Default for Members<'a, V> {
    fn default() -> Self {
        Members(Vec::new())
    }
}

impl<'a, V> Members<'a, V> {
    /// The member under `name`, the last one when Apple sent the name twice.
    pub fn get(&self, name: &str) -> Option<&V> {
        self.0
            .iter()
            .rev()
            .find(|(key, _)| key.as_ref() == name)
            .map(|(_, value)| value)
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.0.iter().map(|(_, value)| value)
    }
}

impl<'de: 'a, 'a, V: Loose<'de>> Loose<'de> for Members<'a, V> {
    fn object<A: MapAccess<'de>>(mut map: A) -> Result<Self, A::Error> {
        let mut members = Vec::new();
        while let Some(key) = map.next_key::<Leaf<'a>>()? {
            let value = map.next_value_seed(Seed(PhantomData))?;
            if let Leaf::Text(key) = key {
                members.push((key, value));
            }
        }
        Ok(Members(members))
    }
}

impl<'a> Relation<'a> {
    /// The resources of the relationship, none when it has no `data` array.
    pub fn rows(&self) -> &[Resource<'a>] {
        self.data.as_deref().unwrap_or_default()
    }
}

impl<'a> Views<'a> {
    /// The rows of one named view, none for a name not asked for here.
    pub fn get(&self, name: &str) -> &[Resource<'a>] {
        let view = match name {
            "top-songs" => &self.top_songs,
            "full-albums" => &self.full_albums,
            "live-albums" => &self.live_albums,
            "compilation-albums" => &self.compilation_albums,
            "singles" => &self.singles,
            "appears-on-albums" => &self.appears_on_albums,
            "related-albums" => &self.related_albums,
            "other-versions" => &self.other_versions,
            "similar-artists" => &self.similar_artists,
            "latest-release" => &self.latest_release,
            _ => return &[],
        };
        view.rows()
    }
}

impl<'a> Outline<'a> {
    /// The rows of the page in order, each parsed only when the iterator reaches it. A row
    /// that is not JSON is skipped.
    pub fn rows(&self) -> impl Iterator<Item = Resource<'a>> + '_ {
        self.data.iter().filter_map(|raw| row(raw.0.get()))
    }

    /// Every row of the page read through `read`, in order. Each row is dropped as soon as
    /// `read` is done with it, so a page never exists as one whole tree.
    pub fn read<T, F>(&self, read: &F) -> Vec<T>
    where
        F: Fn(&Resource<'_>) -> Option<T> + ?Sized,
    {
        self.rows().filter_map(|row| read(&row)).collect()
    }
}

impl LibrarySongs {
    /// One row of the listing, read by [`library_song`] and given its library id when an earlier
    /// row already took the same catalog id.
    pub fn read(&self, value: &Resource, root: &str) -> Option<Track> {
        let mut track = library_song(value, root)?;
        let (Some(id), Some(own)) = (track.provider_id(), value.id.as_str()) else {
            return Some(track);
        };
        let streams_as_library = value
            .attributes
            .as_ref()
            .is_some_and(|attributes| attributes.play_params.is_some());
        if id == own || !streams_as_library {
            return Some(track);
        }
        let first = self
            .named
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id.to_owned());
        if !first {
            track.id = Some(TrackId::Provider(own.to_owned()));
        }
        Some(track)
    }
}

/// An answer body as an [`Answer`]. A body that is empty, is not JSON or is not an object reads
/// as an answer with nothing in it.
pub fn answer<'a, R: Loose<'a>>(body: &'a str) -> Answer<'a, R> {
    whole(body).unwrap_or_default()
}

/// A page body as an [`Outline`], empty when it is not the JSON a listing answers with.
pub fn outline(body: &str) -> Outline<'_> {
    whole(body).unwrap_or_default()
}

/// The catalog resource behind a library row, when it was included.
pub fn catalog<'r, 'a>(value: &'r Resource<'a>) -> Option<&'r Resource<'a>> {
    value.relationships.catalog.rows().first()
}

/// The catalog album behind a library album: its own catalog link, or else the album of the
/// first of its tracks that Apple still matches to the catalog.
///
/// The tracks only count for an album with no date added. That is one whose own entry Apple
/// removed while its songs stayed, which drops its catalog link and leaves only its name in the
/// library listing, so the catalog id is the only one anything else knows it by. An album with
/// a date added keeps its library id, as the listing does. The tracks are only there when the
/// album was read with `tracks`, their `catalog` and the catalog songs' `albums`.
pub fn catalog_album<'r, 'a>(value: &'r Resource<'a>) -> Option<&'r Resource<'a>> {
    if let Some(linked) = catalog(value) {
        return Some(linked);
    }
    let attributes = value.attributes.as_ref()?;
    if text(&attributes.date_added).is_some() {
        return None;
    }
    value
        .relationships
        .tracks
        .rows()
        .iter()
        .find_map(|track| catalog(track)?.relationships.albums.rows().first())
}

/// A non-empty string field.
pub fn text(field: &Leaf) -> Option<String> {
    field
        .as_str()
        .filter(|found| !found.is_empty())
        .map(str::to_owned)
}

fn number(field: &Leaf) -> u32 {
    field.as_u64().unwrap_or(0).min(u64::from(u32::MAX)) as u32
}

/// Apple hands out artwork as a template with the size left open. The query string of a
/// generated cover carries a signature, so only the placeholders are touched.
pub fn artwork(attributes: &Attributes, size: u32) -> Option<String> {
    let template = attributes.artwork.url.as_str()?;
    Some(sized(template, size, size))
}

/// Chooses a smaller square size that still covers `edge` for a supported Apple Music image URL.
/// Returns `None` if no smaller size applies and preserves any signature in the query.
pub fn thumbnail_at(url: &str, edge: u32) -> Option<String> {
    let (host, _) = url.strip_prefix("https://")?.split_once('/')?;
    if !host.ends_with(".mzstatic.com") {
        return None;
    }
    let end = url.find('?').unwrap_or(url.len());
    let start = url[..end].rfind('/')? + 1;
    let (width, rest) = url[start..end].split_once('x')?;
    let height = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (height, tail) = rest.split_at(height);
    if width != height || !tail.contains('.') || !width.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let side = music::cover::thumbnail_side(edge, width.parse().ok()?)?;
    Some(format!(
        "{}{side}x{side}{tail}{}",
        &url[..start],
        &url[end..]
    ))
}

/// The first editorial picture of an artist that Apple sent, at no more than `BANNER` across
/// and its own aspect.
pub fn banner(attributes: &Attributes) -> Option<String> {
    let editorial = &attributes.editorial_artwork;
    [
        &editorial.banner_uber,
        &editorial.super_hero_wide,
        &editorial.centered_fullscreen_background,
    ]
    .into_iter()
    .find_map(|art| {
        let template = art.url.as_str()?;
        let width = art.width.as_u64().filter(|width| *width > 0)?;
        let height = art.height.as_u64()?;
        let across = BANNER.min(width);
        let down = height * across / width;
        Some(sized(template, across as u32, down as u32))
    })
}

/// An ISO-8601 stamp as seconds since the epoch. Apple writes them two ways, `2026-09-15` and
/// `2026-09-15T12:03:39Z`, and only the date part matters for sorting a library.
pub fn moment(stamp: Option<&str>) -> Option<i64> {
    calendar::seconds(stamp?)
}

/// The artists of a resource. Apple only names them in one string unless the relationship was
/// asked for, and without an id an artist is not somewhere the app can go.
pub fn artist_refs(value: &Resource, attributes: &Attributes) -> Vec<ArtistRef> {
    let listed: Vec<ArtistRef> = value
        .relationships
        .artists
        .rows()
        .iter()
        .filter_map(|artist| {
            Some(ArtistRef {
                name: text(&artist.attributes.as_ref()?.name)?,
                id: artist.id.as_str().map(str::to_owned).map(ItemId::provider),
                channel: false,
            })
        })
        .collect();
    match listed.is_empty() {
        true => vec![ArtistRef {
            name: text(&attributes.artist_name).unwrap_or_default(),
            id: None,
            channel: false,
        }],
        false => listed,
    }
}

/// One catalog song. `root` is the genre that parents every other one, which is left out of the
/// song's genres.
pub fn song(value: &Resource, root: &str) -> Option<Track> {
    let id = value.id.as_str()?;
    song_as(value, id.to_owned(), root)
}

/// One row of a playlist: a library song on the listener's own playlists, a catalog song on
/// everyone else's.
pub fn playlist_track(row: &Resource, root: &str) -> Option<Track> {
    match row.kind.as_str() {
        Some("library-songs") => library_song(row, root),
        _ => song(row, root),
    }
}

/// One library song. It plays through the catalog id its play parameters name while the catalog
/// copy streams, and through its library id for an upload. A Matched song whose catalog copy Apple
/// pulled or stopped streaming plays through the reporting id when Apple delivered it again under
/// a new one, and otherwise through its library id, which web playback still serves. Only a row
/// with no play parameters of its own and no streaming catalog copy is listed unplayable.
pub fn library_song(value: &Resource, root: &str) -> Option<Track> {
    let attributes = value.attributes.as_ref();
    let params = attributes.and_then(|attributes| attributes.play_params.as_ref());
    let found = catalog(value);
    let catalog_id = params
        .and_then(|params| params.catalog_id.as_str())
        .or_else(|| found?.id.as_str());
    let streams = match found {
        Some(found) => found
            .attributes
            .as_ref()
            .is_some_and(|attributes| attributes.play_params.is_some()),
        // A catalog relationship that was not asked for says nothing either way.
        None => value.relationships.catalog.data.is_none(),
    };
    let (id, playable) = match (catalog_id, streams) {
        (Some(catalog_id), true) => (catalog_id, None),
        (Some(catalog_id), false) => match params
            .and_then(|params| params.reporting_id.as_str())
            .filter(|replacement| *replacement != catalog_id)
        {
            Some(replacement) => (replacement, Some(true)),
            None => match (params, value.id.as_str()) {
                (Some(_), Some(own)) => (own, Some(true)),
                _ => (catalog_id, Some(false)),
            },
        },
        (None, _) => (value.id.as_str()?, None),
    };
    let id = id.to_owned();
    // The catalog copy is richer when it came along. Apple puts no date on a library song row,
    // and the album's would group songs by album, so the song goes undated. The library listing
    // asks Apple for its songs newest first, which `Capabilities::song_arrival` says, so they
    // still sort by when they were added.
    // A catalog row sent with nothing but its id cannot build a track, so the library row does.
    let built = found.and_then(|found| Some((found, song_as(found, id.clone(), root)?)));
    let mut track = match built {
        Some((found, mut track)) => {
            if let Some(own) = attributes {
                if let Some(name) = text(&own.name) {
                    track.name = name;
                }
                if let Some(artists) = text(&own.artist_name) {
                    track.artists = artists.into();
                }
                if let Some(album) = text(&own.album_name) {
                    track.album = album.into();
                }
                if let Some(cover) = artwork(own, ART) {
                    track.cover = Some(cover.into());
                }
                if own.track_number.is_present() {
                    track.track_number = number(&own.track_number);
                }
                if own.disc_number.is_present() {
                    track.disc_number = number(&own.disc_number);
                }
                let library_album_id = value
                    .relationships
                    .albums
                    .rows()
                    .first()
                    .and_then(|album| album.id.as_str());
                let catalog_album_name = found
                    .attributes
                    .as_ref()
                    .and_then(|attributes| attributes.album_name.as_str());
                let own_album_name = own.album_name.as_str();
                if let Some(library_album_id) = library_album_id
                    && (own_album_name.is_some_and(|name| catalog_album_name != Some(name))
                        || track.album_id.is_none())
                {
                    track.album_id = Some(ItemId::provider(library_album_id));
                }
                if track.artist_refs.iter().all(|artist| artist.id.is_none()) {
                    track.artist_refs = artist_refs(value, own).into();
                }
            }
            track
        }
        None => song_as(value, id, root)?,
    };
    if let Some(playable) = playable {
        track.playable = playable;
    }
    track.added_at = attributes
        .and_then(|attributes| moment(attributes.date_added.as_str()))
        .or(track.added_at);
    Some(track)
}

/// One catalog album.
pub fn album(value: &Resource) -> Option<Album> {
    let id = value.id.as_str()?;
    let attributes = value.attributes.as_ref()?;
    let release = text(&attributes.release_date)
        .as_deref()
        .and_then(music::ReleaseDate::parse);
    Some(Album {
        explicit: attributes.content_rating.as_str() == Some("explicit"),
        id: ItemId::provider(id),
        name: text(&attributes.name)?,
        artists: text(&attributes.artist_name).unwrap_or_default(),
        artist_refs: artist_refs(value, attributes),
        cover: artwork(attributes, ART),
        cover_large: artwork(attributes, HERO),
        release_type: release_type(attributes),
        year: release.map_or(0, |date| date.year() as i32),
        track_count: number(&attributes.track_count),
        release_date: release,
        label: text(&attributes.record_label).unwrap_or_default(),
        copyrights: text(&attributes.copyright).into_iter().collect(),
        added_at: moment(attributes.date_added.as_str()),
    })
}

/// When a pre-release album comes out, in Unix seconds, while that is still ahead. Apple gives
/// only the day, and an album unlocks at midnight local time, so this is midnight of that day in
/// the time zone of this computer.
pub fn release_at(value: &Resource) -> Option<i64> {
    let attributes = value.attributes.as_ref()?;
    if attributes.is_prerelease.as_bool() != Some(true) {
        return None;
    }
    music::ReleaseDate::parse(attributes.release_date.as_str()?)?.upcoming_midnight()
}

/// The artist's latest release while it is still a pre-release, for the artist page to count
/// down to.
fn upcoming(value: &Resource) -> Option<UpcomingRelease> {
    Some(UpcomingRelease {
        release_at: release_at(value)?,
        album: album(value)?,
    })
}

/// Whether a library album row is a name and nothing else: no songs and no catalog release.
/// An album emptied of every song looks like this, and so does one Apple lists bare although
/// it still holds its songs. Only reading the album on its own tells the two apart.
pub fn hollow_album(value: &Resource) -> bool {
    let emptied = value
        .attributes
        .as_ref()
        .is_some_and(|attributes| attributes.track_count.as_u64() == Some(0));
    emptied && catalog_album(value).is_none()
}

/// One library album, which opens through the catalog release it came from, found through its
/// tracks when Apple dropped the album's own link, or its library id when not in the catalog.
/// A [hollow](hollow_album) row is skipped, since it has no artist or cover to show.
pub fn library_album(value: &Resource) -> Option<Album> {
    if hollow_album(value) {
        return None;
    }
    let linked = catalog_album(value);
    let mut album = match linked {
        Some(found) => {
            let id = found.id.as_str()?;
            match album(found) {
                Some(album) => album,
                None => Album {
                    id: ItemId::provider(id),
                    ..album(value)?
                },
            }
        }
        None => album(value)?,
    };
    album.added_at = value
        .attributes
        .as_ref()
        .and_then(|attributes| moment(attributes.date_added.as_str()))
        .or(album.added_at);
    Some(album)
}

/// What Apple calls the release, as far as the model has a name for it.
fn release_type(attributes: &Attributes) -> ReleaseType {
    let single = attributes.is_single.as_bool().unwrap_or(false);
    let compilation = attributes.is_compilation.as_bool().unwrap_or(false);
    let tracks = number(&attributes.track_count);
    match (single, compilation, tracks) {
        (true, _, _) => ReleaseType::Single,
        (_, true, _) => ReleaseType::Compilation,
        (_, _, 2..=6) => ReleaseType::Ep,
        _ => ReleaseType::Album,
    }
}

/// One catalog playlist, which is Apple's, a curator's or one an account shared. Only an account
/// has a page to open, so only its handle becomes the owner's id.
pub fn playlist(value: &Resource) -> Option<Playlist> {
    let id = value.id.as_str()?;
    let attributes = value.attributes.as_ref()?;
    let curator = text(&attributes.curator_name).unwrap_or_else(|| "Apple Music".to_owned());
    Some(Playlist {
        revision: None,
        id: ItemId::provider(id),
        name: text(&attributes.name)?,
        owner: curator,
        owner_id: text(&attributes.curator_social_handle).unwrap_or_default(),
        owned: false,
        collaborative: false,
        blend: false,
        public: true,
        cover: artwork(attributes, ART),
        cover_origin: music::CoverOrigin::Unknown,
        track_count: match number(&attributes.track_count) {
            0 => value.relationships.tracks.rows().len() as u32,
            count => count,
        },
        modified_at: moment(attributes.last_modified_date.as_str()),
        read_only: false,
    })
}

/// A station that plays tracks. A live one is a broadcast with no tracks to queue, so it is left
/// out.
pub fn station(value: &Resource) -> Option<music::Station> {
    let attributes = value.attributes.as_ref()?;
    if attributes.is_live.as_bool() == Some(true) {
        return None;
    }
    Some(music::Station {
        id: ItemId::provider(value.id.as_str()?),
        name: text(&attributes.name)?,
        cover: artwork(attributes, ART),
    })
}

/// One playlist of the library. Its catalog copy names whoever shared it. Without one it is
/// `listener`'s own when they can edit it, and nobody is named when they cannot.
pub fn library_playlist(value: &Resource, listener: &Contributor) -> Option<Playlist> {
    let id = value.id.as_str()?;
    let attributes = value.attributes.as_ref()?;
    let shared = catalog(value).and_then(|shared| {
        let attributes = shared.attributes.as_ref()?;
        let handle = text(&attributes.curator_social_handle).unwrap_or_default();
        Some((text(&attributes.curator_name)?, handle))
    });
    let owned = attributes.can_edit.as_bool().unwrap_or(false);
    let (owner, owner_id) = shared.unwrap_or_else(|| match owned {
        true => (listener.name.clone(), listener.id.clone()),
        false => Default::default(),
    });
    Some(Playlist {
        revision: None,
        id: ItemId::provider(id),
        name: text(&attributes.name)?,
        owner,
        owner_id,
        owned,
        collaborative: attributes.has_collaboration.as_bool().unwrap_or(false),
        blend: false,
        public: attributes.is_public.as_bool().unwrap_or(false),
        cover: artwork(attributes, ART),
        cover_origin: music::CoverOrigin::Unknown,
        track_count: number(&attributes.track_count),
        modified_at: moment(attributes.last_modified_date.as_str())
            .or_else(|| moment(attributes.date_added.as_str())),
        read_only: false,
    })
}

/// An account of Apple's social profiles. Its handle is the id, since that is all a playlist
/// says of its owner.
pub fn account(value: &Resource) -> Option<Contributor> {
    let attributes = value.attributes.as_ref()?;
    let handle = text(&attributes.handle)?;
    Some(Contributor {
        name: text(&attributes.name).unwrap_or_else(|| handle.clone()),
        avatar: artwork(attributes, ART),
        id: handle,
    })
}

/// Whether the listener follows an account. `None` for their own and when Apple did not say.
pub fn followed(value: &Resource) -> Option<bool> {
    match value.attributes.as_ref()?.follow_state.as_str()? {
        "self" => None,
        state => Some(state == "following"),
    }
}

/// One library artist, read from its catalog counterpart when present or from the library row
/// itself.
pub fn saved_artist(value: &Resource) -> Option<SavedArtist> {
    match catalog(value) {
        Some(found) => {
            let attributes = found.attributes.as_ref();
            Some(SavedArtist {
                id: ItemId::provider(found.id.as_str()?),
                name: attributes
                    .and_then(|attributes| text(&attributes.name))
                    .or_else(|| text(&value.attributes.as_ref()?.name))?,
                cover: attributes.and_then(|attributes| artwork(attributes, ART)),
                added_at: value
                    .attributes
                    .as_ref()
                    .and_then(|attributes| moment(attributes.date_added.as_str())),
            })
        }
        None => {
            let attributes = value.attributes.as_ref()?;
            Some(SavedArtist {
                id: ItemId::provider(value.id.as_str()?),
                name: text(&attributes.name)?,
                cover: artwork(attributes, ART),
                added_at: moment(attributes.date_added.as_str()),
            })
        }
    }
}

/// A catalog artist page, with whatever its views brought along. `root` is the genre left out
/// of its top songs.
pub fn artist(value: &Resource, root: &str) -> Option<Artist> {
    let attributes = value.attributes.as_ref()?;
    let notes = &attributes.editorial_notes;
    Some(Artist {
        name: text(&attributes.name)?,
        cover_large: artwork(attributes, HERO),
        upcoming_release: view(value, "latest-release").first().and_then(upcoming),
        banner: banner(attributes),
        biography: text(&notes.text)
            .or_else(|| text(&notes.standard))
            .or_else(|| text(&attributes.artist_bio)),
        monthly_listeners: None,
        followers: None,
        top_tracks: view(value, "top-songs")
            .iter()
            .filter_map(|row| song(row, root))
            .collect(),
        albums: music::newest_first(
            DISCOGRAPHY
                .iter()
                .flat_map(|name| view(value, name))
                .filter_map(album)
                .collect(),
        ),
    })
}

/// A library artist page built from the albums and tracks the listener has by them.
pub fn library_artist_page(value: &Resource, root: &str) -> Option<Artist> {
    let attributes = value.attributes.as_ref()?;
    let albums = music::newest_first(
        value
            .relationships
            .albums
            .rows()
            .iter()
            .filter_map(library_album)
            .collect(),
    );
    let top_tracks = value
        .relationships
        .albums
        .rows()
        .iter()
        .flat_map(|album| album.relationships.tracks.rows())
        .filter_map(|row| library_song(row, root))
        .collect();
    let cover_large = artwork(attributes, HERO).or_else(|| {
        albums
            .iter()
            .find_map(|album| album.cover_large.as_ref().or(album.cover.as_ref()))
            .cloned()
    });
    Some(Artist {
        name: text(&attributes.name)?,
        cover_large,
        upcoming_release: None,
        banner: banner(attributes),
        biography: None,
        monthly_listeners: None,
        followers: None,
        top_tracks,
        albums,
    })
}

/// Combines catalog and library releases, deduplicating by id and ordering newest first.
pub fn merge_albums(mut albums: Vec<Album>, additions: Vec<Album>) -> Vec<Album> {
    let mut seen: HashSet<ItemId> = albums.iter().map(|album| album.id.clone()).collect();
    albums.extend(
        additions
            .into_iter()
            .filter(|album| seen.insert(album.id.clone())),
    );
    music::newest_first(albums)
}

pub fn artist_profile(value: &Resource) -> Option<ArtistProfile> {
    let attributes = value.attributes.as_ref()?;
    let notes = &attributes.editorial_notes;
    Some(ArtistProfile {
        name: text(&attributes.name)?,
        cover_large: artwork(attributes, HERO),
        biography: text(&notes.standard)
            .or_else(|| text(&notes.short))
            .or_else(|| text(&attributes.artist_bio)),
    })
}

/// One catalog artist with an id to open and a face, out of a similar-artists view or an
/// artist search.
pub fn similar_artist(value: &Resource) -> Option<SavedArtist> {
    let attributes = value.attributes.as_ref()?;
    Some(SavedArtist {
        id: ItemId::provider(value.id.as_str()?),
        name: text(&attributes.name)?,
        cover: artwork(attributes, ART),
        added_at: None,
    })
}

/// The rows of one named view of a resource, which is how an artist page carries its songs and
/// releases.
pub fn view<'r, 'a>(value: &'r Resource<'a>, name: &str) -> &'r [Resource<'a>] {
    value.views.get(name)
}

/// The listener's pins in pin order, each with its library id, read from an answer that sent
/// its resources as a map.
///
/// Every pin in `data` is only a reference, looked up in `resources`. Its catalog reference is
/// looked up there too and read in its place, since a library artist has no artwork of its own.
/// A pinned song or video has no sidebar row and is left out.
pub fn pins(answer: &Answer, owner: &str) -> Vec<(String, PinTarget)> {
    let resource = |reference: &Resource| {
        answer
            .resources
            .get(reference.kind.as_str()?)?
            .get(reference.id.as_str()?)
    };
    answer
        .data
        .iter()
        .filter_map(|reference| {
            let pin = resource(reference)?;
            let found = catalog(pin).map(|found| resource(found).unwrap_or(found));
            let mut target = pin_target(pin, found, owner)?;
            target.pinned = true;
            Some((pin.id.as_str()?.to_owned(), target))
        })
        .collect()
}

/// Where a pinned library album really leads when the pin list could not link it: the catalog
/// album behind it and that album's cover.
#[derive(Clone)]
pub struct PinLink {
    id: ItemId,
    cover: Option<String>,
}

impl PinLink {
    /// Points a pin target at the catalog album. The catalog cover stands in for the library
    /// one Apple does not keep for such an album.
    pub fn apply(&self, target: &mut PinTarget) {
        target.id.clone_from(&self.id);
        if target.cover.is_none() {
            target.cover.clone_from(&self.cover);
        }
    }
}

/// The link of a pin to the catalog album `album`, read through [`catalog_album`].
pub fn pin_link(album: &Resource) -> Option<PinLink> {
    Some(PinLink {
        id: ItemId::provider(album.id.as_str()?),
        cover: album
            .attributes
            .as_ref()
            .and_then(|attributes| artwork(attributes, ART)),
    })
}

/// The library id of the artist in a library search answer whose catalog artist is `id`. The
/// rows are read whether the answer lists them inline or sends them as a resource map.
pub fn library_artist(answer: &Answer<Search>, id: &str) -> Option<String> {
    let inline = answer.results.library_artists.rows().iter();
    let mapped = answer
        .resources
        .get("library-artists")
        .into_iter()
        .flat_map(Members::values);
    inline
        .chain(mapped)
        .find(|row| catalog(row).and_then(|found| found.id.as_str()) == Some(id))
        .and_then(|row| row.id.as_str().map(str::to_owned))
}

/// The library resource type Apple keeps pins of a kind under, or `None` for a kind Apple
/// cannot pin.
pub fn pin_kind(kind: PinTargetKind) -> Option<&'static str> {
    match kind {
        PinTargetKind::Playlist => Some("playlists"),
        PinTargetKind::Album => Some("albums"),
        PinTargetKind::Artist => Some("artists"),
        _ => None,
    }
}

/// One library album, artist or playlist as an unpinned pin target, read with `catalog` as the
/// catalog item behind it when present.
fn pin_target(value: &Resource, catalog: Option<&Resource>, owner: &str) -> Option<PinTarget> {
    let kind = value.kind.as_str()?;
    let attributes = value.attributes.as_ref()?;
    let (kind, id, subtitle) = match kind {
        "library-albums" | "albums" => (
            PinTargetKind::Album,
            catalog
                .and_then(|found| found.id.as_str())
                .or_else(|| value.id.as_str()),
            text(&attributes.artist_name).unwrap_or_default(),
        ),
        "library-playlists" | "playlists" => (
            PinTargetKind::Playlist,
            value.id.as_str(),
            text(&attributes.curator_name).unwrap_or_else(|| owner.to_owned()),
        ),
        "library-artists" | "artists" => (
            PinTargetKind::Artist,
            catalog
                .and_then(|found| found.id.as_str())
                .or_else(|| value.id.as_str()),
            String::new(),
        ),
        _ => return None,
    };
    Some(PinTarget {
        id: ItemId::provider(id?),
        name: text(&attributes.name)?,
        subtitle,
        cover: artwork(attributes, ART).or_else(|| artwork(catalog?.attributes.as_ref()?, ART)),
        kind,
        pinned: false,
    })
}

/// One song listed under `id`, which a library row sets to the catalog id it plays through. The
/// row still needs an id of its own, as every song has. Apple files every song under `root` as
/// well as its real genres, so that one is dropped.
fn song_as(value: &Resource, id: String, root: &str) -> Option<Track> {
    value.id.as_str()?;
    let attributes = value.attributes.as_ref()?;
    Some(Track {
        id: Some(TrackId::Provider(id)),
        name: text(&attributes.name)?,
        // Without play parameters a song is listed but not streamable here.
        playable: attributes.play_params.is_some(),
        artists: text(&attributes.artist_name).unwrap_or_default().into(),
        artist_refs: artist_refs(value, attributes).into(),
        album: text(&attributes.album_name).unwrap_or_default().into(),
        // Apple lists a song's own artist only
        album_artist: Default::default(),
        album_id: value
            .relationships
            .albums
            .rows()
            .first()
            .and_then(|album| album.id.as_str())
            .map(ItemId::provider),
        cover: artwork(attributes, ART).map(Into::into),
        duration: music::length(Duration::from_millis(
            attributes.duration_in_millis.as_u64().unwrap_or(0),
        )),
        added_at: moment(attributes.date_added.as_str()),
        release_date: attributes
            .release_date
            .as_str()
            .and_then(music::ReleaseDate::parse),
        popularity: 0,
        explicit: attributes.content_rating.as_str() == Some("explicit"),
        track_number: number(&attributes.track_number),
        disc_number: number(&attributes.disc_number),
        genres: attributes
            .genre_names
            .iter()
            .filter_map(Leaf::as_str)
            .filter(|genre| *genre != root)
            .map(str::to_owned)
            .collect(),
        meta: TrackMeta {
            isrc: text(&attributes.isrc),
            ..TrackMeta::default()
        }
        .into(),
        ..Track::default()
    })
}

/// One row of a listing, or nothing when its text is not JSON.
fn row(text: &str) -> Option<Resource<'_>> {
    whole(text)
}

/// A whole text read as `T`, or nothing when it is not one JSON value with only whitespace
/// around it.
fn whole<'a, T: Loose<'a>>(text: &'a str) -> Option<T> {
    let mut json = serde_json::Deserializer::from_str(text);
    let read = T::loose(&mut json).ok()?;
    json.end().ok()?;
    Some(read)
}

/// Reads a field through [`Loose`], for `deserialize_with`.
fn loose<'de, D: Deserializer<'de>, T: Loose<'de>>(deserializer: D) -> Result<T, D::Error> {
    T::loose(deserializer)
}

/// Reads a field like [`loose`] does, except that null reads as nothing.
fn nullable<'de, D: Deserializer<'de>, T: Loose<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    deserializer.deserialize_option(Nullable(PhantomData))
}

/// An artwork template with its placeholders filled in one pass: the sides with `width` and
/// `height`, the format with `jpg` and the crop with nothing.
fn sized(template: &str, width: u32, height: u32) -> String {
    let mut filled = String::with_capacity(template.len() + 8);
    let mut rest = template;
    while let Some(at) = rest.find('{') {
        filled.push_str(&rest[..at]);
        rest = &rest[at..];
        match rest.get(..3) {
            Some("{w}") => {
                let _ = write!(filled, "{width}");
                rest = &rest[3..];
            }
            Some("{h}") => {
                let _ = write!(filled, "{height}");
                rest = &rest[3..];
            }
            Some("{f}") => {
                filled.push_str("jpg");
                rest = &rest[3..];
            }
            Some("{c}") => rest = &rest[3..],
            _ => {
                filled.push('{');
                rest = &rest[1..];
            }
        }
    }
    filled.push_str(rest);
    filled
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn read(value: &Value) -> Resource<'_> {
        Resource::loose(value).unwrap()
    }

    fn catalog_song() -> Value {
        serde_json::json!({
            "id": "1440857781",
            "type": "songs",
            "attributes": {
                "name": "Blue Monday",
                "artistName": "New Order",
                "albumName": "Substance",
                "durationInMillis": 447_000u64,
                "trackNumber": 3,
                "discNumber": 1,
                "contentRating": "explicit",
                "genreNames": ["Alternative", "Music"],
                "playParams": { "id": "1440857781", "kind": "song" },
                "artwork": { "url": "https://is1.mzstatic.com/a/{w}x{h}bb.{f}" },
                "isrc": "USQW18300001"
            },
            "relationships": {
                "artists": { "data": [{ "id": "555", "attributes": { "name": "New Order" } }] },
                "albums": { "data": [{ "id": "888" }] }
            },
        })
    }

    #[test]
    fn reads_a_catalog_song() {
        let track = song(&read(&catalog_song()), "Music").unwrap();
        assert_eq!(track.provider_id(), Some("1440857781"));
        assert_eq!(track.name, "Blue Monday");
        assert_eq!(track.album_id.as_ref().map(ItemId::as_str), Some("888"));
        assert_eq!(track.duration, Duration::from_millis(447_000));
        assert!(track.explicit);
        assert!(track.playable);
        assert_eq!(track.genres, vec!["Alternative"]);
        assert_eq!(
            track.cover.as_deref(),
            Some("https://is1.mzstatic.com/a/600x600bb.jpg")
        );
        // The relationship is what makes an artist clickable.
        assert_eq!(
            track.artist_refs[0].id.as_ref().map(ItemId::as_str),
            Some("555")
        );
        assert_eq!(track.meta.isrc.as_deref(), Some("USQW18300001"))
    }

    #[test]
    fn a_song_with_no_play_parameters_is_not_playable() {
        let mut row = catalog_song();
        row["attributes"]["playParams"] = Value::Null;
        row["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("playParams");
        assert!(!song(&read(&row), "Music").unwrap().playable);
    }

    #[test]
    fn a_library_song_plays_through_its_catalog_id() {
        let row = serde_json::json!({
            "id": "i.abc123",
            "type": "library-songs",
            "attributes": {
                "name": "Blue Monday",
                "artistName": "New Order",
                "dateAdded": "2025-02-13T10:04:40Z",
                "playParams": { "catalogId": "1440857781", "isLibrary": true }
            }
        });
        let track = library_song(&read(&row), "Music").unwrap();
        assert_eq!(track.provider_id(), Some("1440857781"));
        assert_eq!(track.added_at, Some(1_739_441_080));
    }

    #[test]
    fn an_upload_with_no_catalog_id_keeps_its_library_id() {
        let row = serde_json::json!({
            "id": "i.abc123",
            "type": "library-songs",
            "attributes": {
                "name": "Home Recording",
                "playParams": { "id": "i.abc123", "isLibrary": true }
            }
        });
        let track = library_song(&read(&row), "Music").unwrap();
        assert_eq!(track.provider_id(), Some("i.abc123"));
        assert!(track.playable);
    }

    /// The library row carries the date, the catalog row everything else.
    #[test]
    fn a_library_album_takes_the_catalog_id_and_keeps_its_date() {
        let row = serde_json::json!({
            "id": "l.xyz",
            "type": "library-albums",
            "attributes": { "name": "Substance", "artistName": "New Order", "dateAdded": "2025-10-14" },
            "relationships": { "catalog": { "data": [{
                "id": "617154241",
                "attributes": { "name": "Substance", "artistName": "New Order", "trackCount": 24, "releaseDate": "1987-08-17" }
            }] } }
        });
        let album = library_album(&read(&row)).unwrap();
        assert_eq!(album.id.as_str(), "617154241");
        assert_eq!(album.year, 1987);
        assert_eq!(album.track_count, 24);
        assert_eq!(album.added_at, Some(1_760_400_000));
    }

    #[test]
    fn a_bare_listed_album_reads_through_its_tracks_on_its_own() {
        let listed = serde_json::json!({
            "id": "l.CFkshWw",
            "type": "library-albums",
            "attributes": { "name": "Spiritbox", "trackCount": 0 },
            "relationships": { "catalog": { "data": [] } }
        });
        assert!(hollow_album(&read(&listed)));
        assert!(library_album(&read(&listed)).is_none());
        let single = serde_json::json!({
            "id": "l.CFkshWw",
            "type": "library-albums",
            "attributes": { "name": "Spiritbox", "trackCount": 7 },
            "relationships": {
                "catalog": { "data": [] },
                "tracks": { "data": [{
                    "id": "i.ZOM0lBgfv8grOla",
                    "type": "library-songs",
                    "relationships": { "catalog": { "data": [{
                        "id": "1547706768",
                        "type": "songs",
                        "relationships": { "albums": { "data": [{
                            "id": "1547706767",
                            "type": "albums",
                            "attributes": { "name": "Spiritbox", "artistName": "Spiritbox", "trackCount": 7, "releaseDate": "2017-10-27" }
                        }] } }
                    }] } }
                }] }
            }
        });
        assert!(!hollow_album(&read(&single)));
        let album = library_album(&read(&single)).unwrap();
        assert_eq!(album.id.as_str(), "1547706767");
        assert_eq!(album.artists, "Spiritbox");
    }

    #[test]
    fn dates_come_back_as_seconds() {
        assert_eq!(moment(Some("1970-01-01")), Some(0));
        assert_eq!(moment(Some("2026-09-15")), Some(1_789_430_400));
        assert_eq!(moment(Some("2026-09-15T12:03:39Z")), Some(1_789_473_819));
        assert_eq!(
            moment(Some("2026-09-15T12:03:39.456Z")),
            Some(1_789_473_819)
        );
        assert_eq!(moment(Some("not a date")), None);
        assert_eq!(moment(None), None);
    }

    #[test]
    fn the_track_count_decides_an_ep_from_an_album() {
        let ep = serde_json::json!({ "trackCount": 4 });
        let album = serde_json::json!({ "trackCount": 12 });
        let single = serde_json::json!({ "trackCount": 1, "isSingle": true });
        let read = |value| Attributes::loose(value).unwrap();
        assert_eq!(release_type(&read(&ep)), ReleaseType::Ep);
        assert_eq!(release_type(&read(&album)), ReleaseType::Album);
        assert_eq!(release_type(&read(&single)), ReleaseType::Single);
    }

    #[test]
    fn a_library_playlist_is_the_listeners_own() {
        let row = serde_json::json!({
            "id": "p.abc",
            "attributes": {
                "name": "Classical",
                "canEdit": true,
                "isPublic": false,
                "lastModifiedDate": "2026-05-12T22:57:25Z"
            }
        });
        let listener = Contributor {
            id: "listener1".into(),
            name: "Me".into(),
            avatar: None,
        };
        let playlist = library_playlist(&read(&row), &listener).unwrap();
        assert_eq!(playlist.id.as_str(), "p.abc");
        assert!(playlist.owned);
        assert!(!playlist.public);
        assert_eq!(playlist.owner, "Me");
        assert_eq!(playlist.owner_id, "listener1");
    }

    #[test]
    fn a_saved_playlist_is_its_curators_and_only_an_account_has_a_page() {
        let saved = |curator: serde_json::Value| {
            let row = serde_json::json!({
                "id": "p.abc",
                "attributes": { "name": "Saved", "canEdit": false },
                "relationships": { "catalog": { "data": [{ "id": "pl.1", "attributes": curator }] } }
            });
            let playlist = library_playlist(&read(&row), &Contributor::default()).unwrap();
            (playlist.owner, playlist.owner_id)
        };
        assert_eq!(
            saved(
                serde_json::json!({ "curatorName": "Someone", "curatorSocialHandle": "someone1" })
            ),
            ("Someone".into(), "someone1".into())
        );
        assert_eq!(
            saved(serde_json::json!({ "curatorName": "Apple Music Pop" })),
            ("Apple Music Pop".into(), String::new())
        );
    }

    #[test]
    fn only_a_follow_apple_reports_counts() {
        let state = |state: &str| {
            let row = serde_json::json!({ "attributes": { "followState": state } });
            followed(&read(&row))
        };
        assert_eq!(state("following"), Some(true));
        assert_eq!(state("requested"), Some(false));
        assert_eq!(state("notFollowing"), Some(false));
        assert_eq!(state("self"), None);
        assert_eq!(
            followed(&read(&serde_json::json!({ "attributes": {} }))),
            None
        );
    }

    #[test]
    fn an_artist_page_reads_its_views() {
        let row = serde_json::json!({
            "id": "5468295",
            "attributes": {
                "name": "Daft Punk",
                "artwork": { "url": "https://is1.mzstatic.com/a/{w}x{h}bb.jpg" },
                "editorialNotes": { "standard": "Robots." }
            },
            "views": {
                "top-songs": { "data": [catalog_song()] },
                "full-albums": { "data": [{
                    "id": "617154241",
                    "attributes": { "name": "Random Access Memories", "artistName": "Daft Punk", "trackCount": 13 }
                }] }
            }
        });
        let artist = artist(&read(&row), "Music").unwrap();
        assert_eq!(artist.name, "Daft Punk");
        assert_eq!(artist.biography.as_deref(), Some("Robots."));
        assert_eq!(artist.top_tracks.len(), 1);
        assert_eq!(artist.albums.len(), 1);
        assert_eq!(
            artist.cover_large.as_deref(),
            Some("https://is1.mzstatic.com/a/1200x1200bb.jpg")
        );

        let favorite = serde_json::json!({
            "id": "r.abc",
            "type": "library-artists",
            "attributes": { "name": "Daft Punk", "inFavorites": true },
            "relationships": { "catalog": { "data": [{ "id": "5468295", "type": "artists" }] } }
        });
        let favorite = read(&favorite);
        assert_eq!(
            favorite.attributes.as_ref().unwrap().in_favorites.as_bool(),
            Some(true)
        );
        let artist = saved_artist(&favorite).unwrap();
        assert_eq!(artist.id.as_str(), "5468295");
        assert_eq!(artist.name, "Daft Punk");
    }

    #[test]
    fn a_library_row_becomes_a_landing_item() {
        let row = serde_json::json!({
            "id": "l.xyz",
            "type": "library-albums",
            "attributes": { "name": "Omen", "artistName": "Of Virtue",
                            "artwork": { "url": "https://is1.mzstatic.com/a/{w}x{h}bb.jpg" } },
            "relationships": { "catalog": { "data": [{ "id": "1691419979", "attributes": {} }] } }
        });
        let row = read(&row);
        let item = pin_target(&row, catalog(&row), "Me").unwrap();
        assert_eq!(item.id, ItemId::provider("1691419979"));
        assert_eq!(item.kind, PinTargetKind::Album);
        assert_eq!(item.subtitle, "Of Virtue");
    }

    #[test]
    fn a_kind_the_model_has_no_place_for_is_dropped() {
        let row = serde_json::json!({
            "type": "library-music-videos",
            "attributes": { "name": "A Video" }
        });
        assert!(pin_target(&read(&row), None, "Me").is_none());
    }
}
