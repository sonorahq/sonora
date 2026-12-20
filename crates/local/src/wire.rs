use std::borrow::Cow;
use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::ffi::OsStr;
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use lofty::file::{AudioFile, TaggedFile, TaggedFileExt};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::prelude::Accessor;
use lofty::probe::Probe;
use lofty::tag::{ItemKey, Tag};
use music::{
    Album, ArtistRef, Credit, ItemId, LOCAL_ALBUM_PREFIX, LOCAL_ARTIST_PREFIX, LOCAL_TRACK_PREFIX,
    RecordingMbid, ReleaseType, Track, TrackId, TrackMeta,
};
use serde::{Deserialize, Serialize};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::formats::FormatOptions;
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{
    MetadataContainer, MetadataOptions, RawValue, StandardTag, Tag as SymphoniaTag,
};

const COVER_NAMES: &[&str] = &[
    "cover.jpg",
    "cover.jpeg",
    "cover.png",
    "cover.webp",
    "folder.jpg",
    "folder.jpeg",
    "folder.png",
    "folder.webp",
];

const ARTIST_NAMES: &[&str] = &[
    "artist.jpg",
    "artist.jpeg",
    "artist.png",
    "artist.webp",
    "folder.jpg",
    "folder.jpeg",
    "folder.png",
    "folder.webp",
    "cover.jpg",
    "cover.jpeg",
    "cover.png",
    "cover.webp",
];

const BANNER_NAMES: &[&str] = &["banner.jpg", "banner.jpeg", "banner.png", "banner.webp"];

/// The cache folder that pictures taken out of tags are copied into, named by their hash.
const EMBEDDED_COVERS: &str = "local-covers";
/// How long a picture taken out of tags is kept after a file last took it out, before a scan may
/// delete it for no file of the library holding it. A song opened from outside the library takes
/// its cover out each time it opens, so the queue and history keep it for about this long.
const UNUSED_COVERS: Duration = Duration::from_secs(14 * 24 * 60 * 60);
/// How old the mark on a kept picture is before taking it out again marks it anew, so the tracks
/// of one album, all taken out in one scan, do not each write to it.
const MARKED_AGAIN: Duration = Duration::from_secs(24 * 60 * 60);

/// The credit of an album whose tracks name no album artist and share no artist either.
const VARIOUS_ARTISTS: &str = "Various Artists";
/// The tags that credit someone beyond the artists, with the role each credits them in.
const CREDITED: &[(ItemKey, &str)] = &[
    (ItemKey::Composer, "Composer"),
    (ItemKey::Lyricist, "Lyricist"),
    (ItemKey::Writer, "Writer"),
    (ItemKey::Arranger, "Arranger"),
    (ItemKey::Conductor, "Conductor"),
    (ItemKey::Performer, "Performer"),
    (ItemKey::Remixer, "Remixer"),
    (ItemKey::Producer, "Producer"),
    (ItemKey::Engineer, "Engineer"),
    (ItemKey::MixEngineer, "Mixing engineer"),
    (ItemKey::MixDj, "DJ mixer"),
];

/// Owner URL MusicBrainz Picard writes on ID3v2 `UFID` frames carrying a recording ID.
const MUSICBRAINZ_UFID_OWNER: &str = "http://musicbrainz.org";
/// Schema version of a stored [`Tagged`] row in `local_files`, bumped when scanning extracts a
/// new field so older index rows are read once to pick it up.
pub(super) const SCAN_VERSION: u8 = 1;

const PLAYABLE_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "m4a", "mp4", "aac", "ogg", "oga", "wav", "aiff", "aif", "aifc", "opus", "webm",
    "mka", "wv", "ape",
];

/// Chooses the track or album artist keys when reading a tag's list of names.
enum Field {
    TrackArtist,
    AlbumArtist,
}

fn is_playable(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            PLAYABLE_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
        })
}

pub fn track_id(path: &Path) -> TrackId {
    TrackId::Local(path.to_path_buf())
}

pub fn path_from_track_id(id: &str) -> Option<&Path> {
    id.strip_prefix(LOCAL_TRACK_PREFIX).map(Path::new)
}

/// Byte offset where a leading ID3v2 tag ends, or 0 if `path` doesn't start with one.
/// Playback skips straight past it: ID3v2 carries no audio data, and some taggers write a
/// frame (`WXXX` from gamerip tools is the one seen in the wild) that both `symphonia` and
/// `lofty` refuse to parse, which otherwise makes the whole file fail to open for decoding.
pub fn id3v2_end(path: &Path) -> u64 {
    let Ok(mut file) = std::fs::File::open(path) else {
        return 0;
    };
    id3v2_end_in(&mut file, path)
}

/// [`id3v2_end`] for a file already open, read from its start. It leaves the file anywhere, so a
/// caller seeks before it reads on. `path` only names the file in the log.
pub fn id3v2_end_in(file: &mut (impl Read + Seek), path: &Path) -> u64 {
    let mut header = [0u8; 10];
    if file.seek(SeekFrom::Start(0)).is_err()
        || file.read_exact(&mut header).is_err()
        || &header[0..3] != b"ID3"
    {
        return 0;
    }

    let syncsafe = |byte: u8| u32::from(byte & 0x7f);
    let size = (syncsafe(header[6]) << 21)
        | (syncsafe(header[7]) << 14)
        | (syncsafe(header[8]) << 7)
        | syncsafe(header[9]);
    let footer = header[5] & 0x10 != 0;

    let skip = u64::from(size) + 10 + if footer { 10 } else { 0 };
    log::warn!(
        "[local_music] file {} id3v2 bytes skiped: {}",
        path.display(),
        skip
    );

    skip
}

/// True when the first MPEG frame past `skip` carries a Xing/Info VBR header whose declared
/// frame count is `0` instead of omitted. It reads the open `file` and leaves it anywhere.
pub fn has_lying_xing_frame_count(file: &mut (impl Read + Seek), skip: u64) -> bool {
    if file.seek(SeekFrom::Start(skip)).is_err() {
        return false;
    }

    let mut head = [0u8; 64];
    let Ok(read) = file.read(&mut head) else {
        return false;
    };
    let head = &head[..read];

    [b"Xing".as_slice(), b"Info".as_slice()]
        .into_iter()
        .filter_map(|marker| head.windows(4).position(|window| window == marker))
        .any(|pos| {
            let flags = head.get(pos + 4..pos + 8);
            let has_frame_count = flags.is_some_and(|flags| flags[3] & 0x1 != 0);
            let count = has_frame_count
                .then(|| head.get(pos + 8..pos + 12))
                .flatten();
            count.is_some_and(|bytes| bytes == [0, 0, 0, 0])
        })
}

pub fn normalize(value: &str) -> String {
    value.trim().to_lowercase()
}

pub fn album_id(artist: &str, name: &str) -> String {
    let mut hasher = DefaultHasher::new();
    normalize(artist).hash(&mut hasher);
    normalize(name).hash(&mut hasher);
    format!("{LOCAL_ALBUM_PREFIX}{:016x}", hasher.finish())
}

pub fn artist_id(name: &str) -> String {
    let mut hasher = DefaultHasher::new();
    normalize(name).hash(&mut hasher);
    format!("{LOCAL_ARTIST_PREFIX}{:016x}", hasher.finish())
}

/// A navigable local artist, keyed without regard to capitalization.
pub fn artist_ref(name: &str) -> ArtistRef {
    ArtistRef {
        id: Some(ItemId::local(artist_id(name))),
        name: name.to_owned(),
        channel: false,
    }
}

fn artist_refs(name: &str, names: Vec<String>) -> Vec<ArtistRef> {
    let names = match names.is_empty() {
        true => vec![name.to_owned()],
        false => names,
    };
    names.iter().map(|name| artist_ref(name)).collect()
}

/// Returns the artists from tags. It reads `TrackArtists`/`AlbumArtists` first, then falls back to
/// `TrackArtist`/`AlbumArtist`. Empty means there is no artist information or it can't be read.
fn one_or_many(tag: Option<&Tag>, field: Field) -> Vec<String> {
    let Some(tag) = tag else { return Vec::new() };
    let (plural, single) = match field {
        Field::TrackArtist => (ItemKey::TrackArtists, ItemKey::TrackArtist),
        Field::AlbumArtist => (ItemKey::AlbumArtists, ItemKey::AlbumArtist),
    };
    let names = clean_multiple(tag.get_strings(plural));
    match names.is_empty() {
        true => clean_multiple(tag.get_strings(single)),
        false => names,
    }
}

fn clean(value: Option<Cow<'_, str>>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Reads each nonempty tag value as one name, preserving its punctuation and internal spacing.
fn clean_multiple<'a>(values: impl Iterator<Item = &'a str>) -> Vec<String> {
    values
        .filter_map(|value| clean(Some(Cow::Borrowed(value))))
        .collect()
}

fn infer_from_stem(stem: &str) -> (Option<String>, Option<String>) {
    let split = stem
        .rsplit_once(" - ")
        .or_else(|| stem.rsplit_once(" \u{2013} "))
        .or_else(|| stem.rsplit_once(" \u{2014} "))
        .or_else(|| stem.rsplit_once(" \u{ff0d} "));

    if let Some((left, right)) = split {
        let left = left.trim();
        let right = right.trim();
        if !left.is_empty() && !right.is_empty() {
            if left.chars().all(|c| c.is_ascii_digit()) {
                return (Some(right.to_owned()), None);
            }
            if right.chars().all(|c| c.is_ascii_digit()) {
                return (Some(left.to_owned()), None);
            }
            let title = numbered(left).map_or_else(|| left.to_owned(), |(_, title)| title);
            return (Some(title), Some(right.to_owned()));
        }
    }
    numbered(stem)
        .map(|(_, title)| (Some(title), None))
        .unwrap_or((None, None))
}

/// Splits a leading track number of up to three digits off a file name, as in `11 - Title` or
/// `03. Title`, and answers the number and the title after it.
fn numbered(stem: &str) -> Option<(u32, String)> {
    let stem = stem.trim();
    for sep in [".", " - ", " \u{2013} ", " \u{2014} ", " \u{ff0d} "] {
        if let Some((digits, rest)) = stem.split_once(sep)
            && !digits.is_empty()
            && digits.len() <= 3
            && digits.chars().all(|c| c.is_ascii_digit())
        {
            let rest = rest.trim();
            if !rest.is_empty() {
                return Some((digits.parse().ok()?, rest.to_owned()));
            }
        }
    }
    None
}

/// One file as a scan reads it: the track, and the tags its album is grouped, dated and labelled by.
/// The index stores the tagged row so unchanged files do not need to be read again.
#[derive(Clone, Serialize, Deserialize)]
pub struct Tagged {
    pub track: Track,
    /// Hash of the complete file for unambiguous move recovery; older indexes fill it on scan.
    #[serde(default)]
    pub fingerprint: Option<String>,
    /// Whether audio or tags were readable, as distinct from filename-only fallback metadata.
    #[serde(default)]
    pub readable: bool,
    /// The album artist the tags name, `None` when they name none.
    pub album_artist: Option<String>,
    /// The individual album artists, empty when no album artist is tagged.
    pub album_artists: Vec<ArtistRef>,
    /// The year the tags date the track by, 0 when they give none. Albums are dated by the
    /// track's full release date instead. The field stays required, so a row an older build
    /// stored without a year is read again and picks up a full date it missed.
    pub year: i32,
    /// The release type the tags name, `None` when they name neither a type nor a compilation.
    pub release: Option<ReleaseType>,
    /// The record label the tags name, empty when they name none. Not an `Option`: serde would
    /// read a row stored without this field as `None` instead of rejecting it, so the file would
    /// never be read again for its label.
    pub label: String,
    /// Schema version of this row; older index rows default to 0 and are rescanned once.
    #[serde(default)]
    pub scan_version: u8,
}

impl Tagged {
    /// Restores album artist and genre data from older index rows.
    pub(super) fn restored(mut self) -> Self {
        if self.track.album_artist.is_empty()
            && let Some(artist) = &self.album_artist
        {
            self.track.album_artist = artist.as_str().into();
        }
        if self.track.genres.is_empty() && !self.track.meta.tags.is_empty() {
            let genres = &mut self.track.genres;
            self.track
                .meta
                .edit(|meta| *genres = std::mem::take(&mut meta.tags));
        }
        self
    }
}

struct FallbackProbe {
    duration: std::time::Duration,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    album_artist: Option<String>,
    track_number: u32,
    disc_number: u32,
    release_date: Option<music::ReleaseDate>,
    release: Vec<String>,
    genres: Vec<String>,
    moods: Vec<String>,
    bpm: Option<f32>,
    /// Everyone the tags credit beyond the artists, as a role and a name.
    people: Vec<(&'static str, String)>,
    languages: Vec<String>,
    label: Option<String>,
    recording_mbid: Option<String>,
    compilation: bool,
    cover_data: Option<(Vec<u8>, String)>,
}

fn probe_symphonia(path: &Path) -> Option<FallbackProbe> {
    if let Some(probe) = probe_symphonia_at(path, 0) {
        return Some(probe);
    }

    // skips till end of id3v2 tag
    let skip = id3v2_end(path);

    if skip == 0 {
        // tag not found, file is broken
        return None;
    }
    probe_symphonia_at(path, skip)
}

fn probe_symphonia_at(path: &Path, skip: u64) -> Option<FallbackProbe> {
    let mut file = std::fs::File::open(path).ok()?;
    if skip > 0 {
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::Start(skip)).ok()?;
    }
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|ext| ext.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .ok()?;

    let mut duration = std::time::Duration::ZERO;
    for track in format.tracks() {
        let Some(CodecParameters::Audio(params)) = &track.codec_params else {
            continue;
        };
        if let Some(time) = track
            .time_base
            .zip(track.duration)
            .and_then(|(tb, length)| tb.calc_duration(length))
        {
            let (seconds, nanos) = time.parts();
            duration = u64::try_from(seconds)
                .map(|seconds| std::time::Duration::new(seconds, nanos))
                .unwrap_or_default();
            if !duration.is_zero() {
                break;
            }
        } else if let (Some(n_frames), Some(rate)) = (track.num_frames, params.sample_rate)
            && rate > 0
        {
            duration = std::time::Duration::from_secs_f64(n_frames as f64 / rate as f64);
            if !duration.is_zero() {
                break;
            }
        }
    }

    let mut title = None;
    let mut artist = None;
    let mut album = None;
    let mut album_artist = None;
    let mut track_number = 0;
    let mut disc_number = 0;
    let mut release_date = None;
    let mut release = Vec::new();
    let mut genres = Vec::new();
    let mut moods = Vec::new();
    let mut bpm = None;
    let mut people = Vec::new();
    let mut languages = Vec::new();
    let mut label = None;
    let mut recording_mbid = None;
    let mut compilation = false;
    let mut cover_data = None;

    let mut collect_metadata = |container: &MetadataContainer| {
        for tag in &container.tags {
            if recording_mbid.is_none() {
                recording_mbid = symphonia_recording_mbid(tag);
            }
            let Some(std) = &tag.std else { continue };
            let text = || {
                let trimmed = tag.raw.value.to_string().trim().to_owned();
                (!trimmed.is_empty()).then_some(trimmed)
            };
            match std {
                StandardTag::TrackTitle(_) if title.is_none() => title = text(),
                StandardTag::Artist(_) if artist.is_none() => artist = text(),
                StandardTag::Album(_) if album.is_none() => album = text(),
                StandardTag::AlbumArtist(_) if album_artist.is_none() => album_artist = text(),
                StandardTag::TrackNumber(n) if track_number == 0 => {
                    track_number = u32::try_from(*n).unwrap_or_default();
                }
                StandardTag::DiscNumber(n) if disc_number == 0 => {
                    disc_number = u32::try_from(*n).unwrap_or_default();
                }
                StandardTag::MusicBrainzReleaseType(_) => release.extend(text()),
                StandardTag::Genre(_) => genres.extend(text()),
                StandardTag::Mood(_) => moods.extend(text()),
                StandardTag::Bpm(_) if bpm.is_none() => {
                    bpm = parse_bpm(&tag.raw.value.to_string());
                }
                StandardTag::Composer(_) => people.extend(text().map(|name| ("Composer", name))),
                StandardTag::Lyricist(_) => people.extend(text().map(|name| ("Lyricist", name))),
                StandardTag::Writer(_) => people.extend(text().map(|name| ("Writer", name))),
                StandardTag::Arranger(_) => people.extend(text().map(|name| ("Arranger", name))),
                StandardTag::Conductor(_) => {
                    people.extend(text().map(|name| ("Conductor", name)));
                }
                StandardTag::Performer(_) => {
                    people.extend(text().map(|name| ("Performer", name)));
                }
                StandardTag::Remixer(_) => people.extend(text().map(|name| ("Remixer", name))),
                StandardTag::Producer(_) => people.extend(text().map(|name| ("Producer", name))),
                StandardTag::Engineer(_) => people.extend(text().map(|name| ("Engineer", name))),
                StandardTag::MixEngineer(_) => {
                    people.extend(text().map(|name| ("Mixing engineer", name)));
                }
                StandardTag::MixDj(_) => people.extend(text().map(|name| ("DJ mixer", name))),
                StandardTag::Language(_) => languages.extend(text()),
                StandardTag::Label(_) if label.is_none() => label = text(),
                StandardTag::CompilationFlag(on) => compilation |= *on,
                StandardTag::RecordingDate(_) | StandardTag::ReleaseDate(_)
                    if release_date.is_none() =>
                {
                    release_date = music::ReleaseDate::parse(&tag.raw.value.to_string());
                }
                _ => {}
            }
        }
        if cover_data.is_none()
            && let Some(visual) = container.visuals.first()
        {
            let media_type = visual.media_type.clone().unwrap_or_default();
            cover_data = Some((visual.data.to_vec(), media_type));
        }
    };

    if let Some(revision) = format.metadata().current() {
        collect_metadata(&revision.media);
        for track in &revision.per_track {
            collect_metadata(&track.metadata);
        }
    }

    Some(FallbackProbe {
        duration,
        title,
        artist,
        album,
        album_artist,
        track_number,
        disc_number,
        release_date,
        release,
        genres,
        moods,
        bpm,
        people,
        languages,
        label,
        recording_mbid,
        compilation,
        cover_data,
    })
}

/// When a file last changed, in whole seconds since the epoch. `None` when the
/// filesystem does not keep the time or it sits outside what an `i64` of seconds holds.
pub fn modified_at(path: &Path) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    match modified.duration_since(std::time::UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_secs()).ok(),
        Err(before) => i64::try_from(before.duration().as_secs())
            .ok()
            .map(|seconds| -seconds),
    }
}

/// Reads one file into a track, with the album artist, year, release type and label its tags claim.
/// A file naming an album artist joins that artist's album of the same name. One that names none
/// joins the album of the same name in its own folder, so featured artists never split an album.
/// The year comes out of the same read because it is what an album is dated by, and opening every
/// album's first track again costs a round trip each on a share.
pub fn track_from_file(
    path: &Path,
    artist_hint: Option<&str>,
    album_hint: Option<&str>,
    cache_dir: &Path,
) -> Option<Tagged> {
    let tagged = Probe::open(path).ok().and_then(|file| file.read().ok());
    let tag = tagged
        .as_ref()
        .and_then(|file| file.primary_tag().or_else(|| file.first_tag()));

    let mut duration = tagged
        .as_ref()
        .map(|file| file.properties().duration())
        .unwrap_or_default();

    let fallback = if duration.is_zero() || tag.is_none() {
        probe_symphonia(path)
    } else {
        None
    };

    if duration.is_zero()
        && let Some(ref fb) = fallback
    {
        duration = fb.duration;
    }

    let readable = tagged.is_some() || fallback.is_some();

    let (inferred_title, inferred_artist) = infer_from_stem(&file_stem(path));

    let name = clean(tag.and_then(Accessor::title))
        .or_else(|| fallback.as_ref().and_then(|fb| fb.title.clone()))
        .or(inferred_title)
        .unwrap_or_else(|| file_stem(path));

    let artist_names = one_or_many(tag, Field::TrackArtist);
    let artist = (!artist_names.is_empty())
        .then(|| artist_names.join(", "))
        .or_else(|| fallback.as_ref().and_then(|fb| fb.artist.clone()))
        .or_else(|| artist_hint.map(str::to_owned))
        .or(inferred_artist)
        .unwrap_or_else(|| "Unknown Artist".to_owned());
    let track_artist_refs = artist_refs(&artist, artist_names);

    let album_artist_names = one_or_many(tag, Field::AlbumArtist);
    let album_artist = (!album_artist_names.is_empty())
        .then(|| album_artist_names.join(", "))
        .or_else(|| fallback.as_ref().and_then(|fb| fb.album_artist.clone()));
    let album_artists = album_artist
        .as_deref()
        .map_or_else(Vec::new, |name| artist_refs(name, album_artist_names));

    let album_name = clean(tag.and_then(Accessor::album))
        .or_else(|| fallback.as_ref().and_then(|fb| fb.album.clone()))
        .or_else(|| album_hint.map(str::to_owned))
        .unwrap_or_default();

    let track_number = tag
        .and_then(Accessor::track)
        .or_else(|| {
            fallback
                .as_ref()
                .map(|fb| fb.track_number)
                .filter(|n| *n > 0)
        })
        .or_else(|| numbered(&file_stem(path)).map(|(number, _)| number))
        .unwrap_or(0);

    let disc_number = tag
        .and_then(Accessor::disk)
        .or_else(|| {
            fallback
                .as_ref()
                .map(|fb| fb.disc_number)
                .filter(|n| *n > 0)
        })
        .unwrap_or(0);

    let mut cover = extract_cover(tag, cache_dir);
    if cover.is_none()
        && let Some(ref fb) = fallback
        && let Some((ref data, ref mime)) = fb.cover_data
    {
        cover = cache_image_data(data, mime, cache_dir);
    }

    let album_id = (!album_name.is_empty()).then(|| {
        let owner = album_artist
            .clone()
            .unwrap_or_else(|| album_folder(path).to_string_lossy().into_owned());
        album_id(&owner, &album_name)
    });
    let release_date = tag
        .and_then(|tag| tag.date())
        .and_then(|date| {
            music::ReleaseDate::from_parts(
                i32::from(date.year),
                i32::from(date.month.unwrap_or_default()),
                i32::from(date.day.unwrap_or_default()),
            )
        })
        .or_else(|| fallback.as_ref()?.release_date);
    let year = release_date.map_or(0, |date| date.year() as i32);

    let release = match tag {
        Some(tag) => release_type(
            tag.get_strings(ItemKey::MusicBrainzReleaseType),
            tag.get_string(ItemKey::FlagCompilation)
                .is_some_and(flagged),
        ),
        None => fallback
            .as_ref()
            .and_then(|fb| release_type(fb.release.iter().map(String::as_str), fb.compilation)),
    };

    let lofty_mbid = lofty_recording_mbid(tagged.as_ref());
    let (genres, moods, bpm, languages, label, recording_mbid) = match (tag, fallback) {
        (Some(tag), fallback) => {
            let listed = |key| clean_multiple(tag.get_strings(key));
            (
                listed(ItemKey::Genre),
                listed(ItemKey::Mood),
                [ItemKey::Bpm, ItemKey::IntegerBpm]
                    .into_iter()
                    .find_map(|key| parse_bpm(tag.get_string(key)?)),
                listed(ItemKey::Language),
                listed(ItemKey::Label)
                    .into_iter()
                    .chain(listed(ItemKey::Publisher))
                    .next()
                    .unwrap_or_default(),
                lofty_mbid.or_else(|| fallback.and_then(|fb| fb.recording_mbid)),
            )
        }
        (None, Some(fb)) => (
            fb.genres,
            fb.moods,
            fb.bpm,
            fb.languages,
            fb.label.unwrap_or_default(),
            lofty_mbid.or(fb.recording_mbid),
        ),
        (None, None) => (
            Vec::new(),
            Vec::new(),
            None,
            Vec::new(),
            String::new(),
            lofty_mbid,
        ),
    };
    Some(Tagged {
        track: Track {
            id: Some(track_id(path)),
            name,
            subtitle_len: 0,
            playable: is_playable(path),
            artists: artist.into(),
            artist_refs: track_artist_refs.into(),
            album: album_name.into(),
            album_artist: album_artist.as_deref().unwrap_or_default().into(),
            album_id: album_id.map(ItemId::local),
            cover: cover.map(Into::into),
            duration,
            added_at: modified_at(path),
            popularity: 0,
            explicit: false,
            track_number,
            disc_number,
            release_date,
            genres,
            meta: TrackMeta {
                recording_mbid,
                moods,
                bpm,
                languages: languages.iter().map(|code| language_code(code)).collect(),
                ..TrackMeta::default()
            }
            .into(),
        },
        fingerprint: None,
        readable,
        album_artist,
        album_artists,
        year,
        release,
        label,
        scan_version: SCAN_VERSION,
    })
}

/// Extracts a valid MusicBrainz recording ID from a Lofty file's tags, checking the primary tag
/// first. Lofty maps recording tags (`MUSICBRAINZ_TRACKID`, ID3v2 `UFID` for
/// `http://musicbrainz.org`, MP4 `MusicBrainz Track Id`) to [`ItemKey::MusicBrainzRecordingId`]
/// and release-track tags to [`ItemKey::MusicBrainzTrackId`], which is ignored here.
fn lofty_recording_mbid(tagged: Option<&TaggedFile>) -> Option<String> {
    let tagged = tagged?;
    let primary = tagged.primary_tag();
    primary
        .into_iter()
        .chain(
            tagged
                .tags()
                .iter()
                .filter(|tag| !primary.is_some_and(|first| std::ptr::eq(first, *tag))),
        )
        .flat_map(|tag| tag.get_strings(ItemKey::MusicBrainzRecordingId))
        .find_map(RecordingMbid::read)
        .map(String::from)
}

/// Extracts a valid MusicBrainz recording ID from a Symphonia tag, ignoring release-track IDs.
/// Symphonia maps Picard's `MUSICBRAINZ_TRACKID` / iTunes `MusicBrainz Track Id` recording tags
/// to [`StandardTag::MusicBrainzTrackId`] and keeps ID3v2 `UFID` frames raw.
fn symphonia_recording_mbid(tag: &SymphoniaTag) -> Option<String> {
    match &tag.std {
        Some(StandardTag::MusicBrainzRecordingId(id) | StandardTag::MusicBrainzTrackId(id)) => {
            RecordingMbid::read(id).map(String::from)
        }
        None if tag.raw.key.eq_ignore_ascii_case("UFID") => {
            let musicbrainz = tag
                .raw
                .sub_fields
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(|field| {
                    field.field.eq_ignore_ascii_case("OWNER")
                        && matches!(
                            &field.value,
                            RawValue::String(owner) if owner.as_str() == MUSICBRAINZ_UFID_OWNER
                        )
                });
            if !musicbrainz {
                return None;
            }
            let RawValue::Binary(bytes) = &tag.raw.value else {
                return None;
            };
            let text = std::str::from_utf8(bytes).ok()?.trim_end_matches('\0');
            RecordingMbid::read(text).map(String::from)
        }
        _ => None,
    }
}

fn parse_bpm(value: &str) -> Option<f32> {
    value
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|bpm| bpm.is_finite() && *bpm > 0.)
}

/// Builds the album `tracks` were grouped under. `id` is the one the tracks carry, since it is
/// keyed by folder rather than by `artist` when the files name no album artist. Its art is the
/// first track's, which the scan replaces with the album folder's cover when there is one.
pub fn album_from_tracks(
    id: &str,
    name: &str,
    artist_refs: &[ArtistRef],
    tracks: &[Track],
    release_date: Option<music::ReleaseDate>,
    release: ReleaseType,
    label: String,
) -> Album {
    let artists = artist_refs
        .iter()
        .map(|artist| artist.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let cover = tracks
        .iter()
        .find_map(|track| track.cover.as_deref().map(str::to_owned));
    Album {
        id: ItemId::local(id),
        name: name.to_owned(),
        artists,
        artist_refs: artist_refs.to_vec(),
        cover: cover.clone(),
        cover_large: cover,
        release_type: release,
        year: release_date.map_or(0, |date| date.year() as i32),
        track_count: tracks.len() as u32,
        release_date,
        label,
        copyrights: Vec::new(),
        added_at: tracks.iter().filter_map(|track| track.added_at).max(),
    }
}

/// The artists every track credits, in the first track's order. Tracks sharing nobody are
/// credited to various artists; display credits never need to be split again.
pub fn shared_artists(tracks: &[Track]) -> Vec<ArtistRef> {
    let Some((first, rest)) = tracks.split_first() else {
        return vec![artist_ref(VARIOUS_ARTISTS)];
    };
    let others: Vec<HashSet<String>> = rest
        .iter()
        .map(|track| {
            track
                .artist_refs
                .iter()
                .map(|artist| normalize(&artist.name))
                .collect()
        })
        .collect();
    let shared: Vec<ArtistRef> = first
        .artist_refs
        .iter()
        .filter(|artist| {
            others
                .iter()
                .all(|credits| credits.contains(&normalize(&artist.name)))
        })
        .cloned()
        .collect();
    match shared.is_empty() {
        true => vec![artist_ref(VARIOUS_ARTISTS)],
        false => shared,
    }
}

/// The individual track artists, preferring ARTISTS over ARTIST without splitting any value.
pub(super) fn artists(tag: &Tag) -> Vec<String> {
    one_or_many(Some(tag), Field::TrackArtist)
}

/// The individual album artists, preferring ALBUMARTISTS over ALBUMARTIST without splitting any
/// value.
pub(super) fn album_artists(tag: &Tag) -> Vec<String> {
    one_or_many(Some(tag), Field::AlbumArtist)
}

/// The folder an untagged track's album is keyed by. A disc folder such as `CD1` or `Disc 2`
/// stands for the album folder above it, so a multi-disc rip still makes one album.
pub(super) fn album_folder(path: &Path) -> &Path {
    let Some(dir) = path.parent() else {
        return path;
    };
    let name = dir
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let disc = ["cd", "disc", "disk"].iter().any(|prefix| {
        name.strip_prefix(prefix).is_some_and(|rest| {
            let rest = rest.trim_start_matches([' ', '_', '-', '.']);
            !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
        })
    });
    match disc {
        true => dir.parent().unwrap_or(dir),
        false => dir,
    }
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// The album art beside a track: its own folder's, or the album folder's above a disc folder
/// such as `CD1`. Each folder is listed, so a capitalised `Cover.jpg` counts too.
pub fn art_beside(path: &Path) -> Option<String> {
    let dir = path.parent()?;
    let album = album_folder(path);
    folder_cover(dir).or_else(|| (album != dir).then(|| folder_cover(album)).flatten())
}

/// The album art among the files of `dir`, found from one listing of it.
fn folder_cover(dir: &Path) -> Option<String> {
    let images: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.file_name().is_some_and(is_art))
        .collect();
    cover_among(&images)
}

/// Whether a file of this name could be a folder's album art, artist portrait or artist banner,
/// ignoring case.
pub(super) fn is_art(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    COVER_NAMES
        .iter()
        .chain(ARTIST_NAMES)
        .chain(BANNER_NAMES)
        .any(|known| name.eq_ignore_ascii_case(known))
}

/// The album art among a folder's `images`, by the first of [`COVER_NAMES`] one of them matches.
pub(super) fn cover_among(images: &[PathBuf]) -> Option<String> {
    among(images, COVER_NAMES)
}

/// The artist portrait among a folder's `images`, by the first of [`ARTIST_NAMES`] one matches.
pub(super) fn portrait_among(images: &[PathBuf]) -> Option<String> {
    among(images, ARTIST_NAMES)
}

/// The artist banner among a folder's `images`, by the first of [`BANNER_NAMES`] one matches.
pub(super) fn banner_among(images: &[PathBuf]) -> Option<String> {
    among(images, BANNER_NAMES)
}

fn among(images: &[PathBuf], names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|name| {
            images.iter().find(|image| {
                image
                    .file_name()
                    .is_some_and(|file| file.to_string_lossy().eq_ignore_ascii_case(name))
            })
        })
        .map(|image| format!("file://{}", image.display()))
}

/// Whether `cover` is a picture taken out of a file's own tags, as opposed to art found in its
/// folder. Only those are kept with the file's tags, since folder art can change without the file.
pub(super) fn is_embedded(cover: &str, cache_dir: &Path) -> bool {
    let prefix = format!("file://{}", cache_dir.join(EMBEDDED_COVERS).display());
    cover.starts_with(&prefix)
}

/// The picture in a file's tag, the front cover first, copied into the cache.
fn extract_cover(tag: Option<&Tag>, cache_dir: &Path) -> Option<String> {
    let picture = tag.and_then(|tag| {
        tag.pictures()
            .iter()
            .find(|picture| picture.pic_type() == PictureType::CoverFront)
            .or_else(|| tag.pictures().first())
    })?;
    cache_picture(picture, cache_dir)
}

fn cache_picture(picture: &Picture, cache_dir: &Path) -> Option<String> {
    let extension = match picture.mime_type() {
        Some(MimeType::Png) => "png",
        Some(MimeType::Gif) => "gif",
        Some(MimeType::Bmp) => "bmp",
        Some(MimeType::Tiff) => "tiff",
        _ => "jpg",
    };

    cache_image_data(picture.data(), extension, cache_dir)
}

fn cache_image_data(data: &[u8], media_type_or_ext: &str, cache_dir: &Path) -> Option<String> {
    if data.is_empty() {
        return None;
    }

    let extension = if media_type_or_ext.contains("png") {
        "png"
    } else if media_type_or_ext.contains("gif") {
        "gif"
    } else if media_type_or_ext.contains("bmp") {
        "bmp"
    } else if media_type_or_ext.contains("tiff") {
        "tiff"
    } else {
        "jpg"
    };

    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    let hash = hasher.finish();

    let dir = cache_dir.join(EMBEDDED_COVERS);
    let dest = dir.join(format!("{hash:016x}.{extension}"));
    match std::fs::metadata(&dest) {
        Ok(kept) => mark_used(&dest, &kept),
        Err(_) => keep_whole(&dir, &dest, data)
            .inspect_err(|error| log::warn!("local: cannot keep a cover: {error}"))
            .ok()?,
    }
    Some(format!("file://{}", dest.display()))
}

/// Marks a kept picture as taken out again, so [`forget_unused_covers`] counts its age from now.
/// A mark younger than [`MARKED_AGAIN`] is left as it is.
fn mark_used(dest: &Path, kept: &std::fs::Metadata) {
    let fresh = kept
        .modified()
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < MARKED_AGAIN);
    if fresh {
        return;
    }
    let marked = std::fs::File::options()
        .write(true)
        .open(dest)
        .and_then(|file| file.set_modified(SystemTime::now()));
    if let Err(error) = marked {
        log::debug!("local: cannot mark a cover used: {error}");
    }
}

/// Writes `data` to `dest` in `dir` through a file of its own that is renamed into place, so the
/// scan threads that find the same cover in every track of an album never read one half written.
/// The folder is made only when it is missing, which is once.
fn keep_whole(dir: &Path, dest: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut file = match tempfile::NamedTempFile::new_in(dir) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(dir)?;
            tempfile::NamedTempFile::new_in(dir)?
        }
        Err(error) => return Err(error),
    };
    file.write_all(data)?;
    match file.persist(dest) {
        Ok(_) => Ok(()),
        // another thread put the same picture there first, which Windows will not replace
        Err(_) if dest.exists() => Ok(()),
        Err(error) => Err(error.error),
    }
}

/// Deletes the pictures taken out of tags that no file of the library holds any more and that
/// are older than [`UNUSED_COVERS`]. `kept` are the covers of every file the index keeps, as the
/// tracks carry them.
pub(super) fn forget_unused_covers<'a>(cache_dir: &Path, kept: impl Iterator<Item = &'a str>) {
    let dir = cache_dir.join(EMBEDDED_COVERS);
    let prefix = format!("file://{}", dir.display());
    let kept: HashSet<&str> = kept
        .filter_map(|cover| cover.strip_prefix(&prefix))
        .map(|name| name.trim_start_matches(['/', '\\']))
        .collect();
    let Ok(listing) = std::fs::read_dir(&dir) else {
        return;
    };
    let Some(before) = SystemTime::now().checked_sub(UNUSED_COVERS) else {
        return;
    };
    let mut forgotten = 0;
    for entry in listing.flatten() {
        let name = entry.file_name();
        if name.to_str().is_some_and(|name| kept.contains(name)) {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| modified < before);
        if old && std::fs::remove_file(entry.path()).is_ok() {
            forgotten += 1;
        }
    }
    if forgotten > 0 {
        log::debug!("local: forgot {forgotten} covers no file holds any more");
    }
}

/// The release type MusicBrainz tags name, `None` when they name no type and no compilation flag.
fn release_type<'a>(
    types: impl IntoIterator<Item = &'a str>,
    compilation: bool,
) -> Option<ReleaseType> {
    let mut types = types
        .into_iter()
        .filter(|kind| !kind.trim().is_empty())
        .peekable();
    (types.peek().is_some() || compilation)
        .then(|| ReleaseType::from_musicbrainz(types, compilation))
}

/// Whether a flag tag such as `COMPILATION` or `TCMP` is set, which taggers write as `1`.
fn flagged(value: &str) -> bool {
    matches!(value.trim(), "1" | "true" | "True" | "TRUE")
}

/// The two-letter code the views name a language by. Tags use three-letter ISO 639-2 codes, and a
/// value the views do not know, such as a full name, stays as written.
fn language_code(code: &str) -> String {
    let short = match code.to_ascii_lowercase().as_str() {
        "ara" => "ar",
        "ger" | "deu" => "de",
        "eng" => "en",
        "spa" => "es",
        "fre" | "fra" => "fr",
        "hin" => "hi",
        "ita" => "it",
        "jpn" => "ja",
        "kor" => "ko",
        "por" => "pt",
        "rus" => "ru",
        "tur" => "tr",
        "ukr" => "uk",
        "chi" | "zho" => "zh",
        _ => return code.to_owned(),
    };
    short.to_owned()
}

/// Everyone a file's tags credit beyond its artists, read from the file itself since the
/// index keeps no credits. A file that cannot be read credits nobody.
pub fn credits(path: &Path) -> Vec<Credit> {
    let tagged = Probe::open(path).ok().and_then(|file| file.read().ok());
    let tag = tagged
        .as_ref()
        .and_then(|file| file.primary_tag().or_else(|| file.first_tag()));
    let people = match tag {
        Some(tag) => CREDITED
            .iter()
            .flat_map(|(key, role)| {
                clean_multiple(tag.get_strings(*key))
                    .into_iter()
                    .map(move |name| (*role, name))
            })
            .collect(),
        None => probe_symphonia(path)
            .map(|probe| probe.people)
            .unwrap_or_default(),
    };
    people
        .into_iter()
        .map(|(role, name)| {
            let (name, role) = match role {
                "Performer" => performer(name),
                role => (name, role.to_owned()),
            };
            Credit {
                name,
                role,
                id: None,
                section: None,
            }
        })
        .collect()
}

/// A performer tag as a name and a role. Taggers write the instrument after the name, as in
/// `Finn Guest (guitar)`, and a tag without one credits a plain performer.
fn performer(tag: String) -> (String, String) {
    if let Some((name, instrument)) = tag
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" ("))
        .filter(|(name, instrument)| !name.trim().is_empty() && !instrument.trim().is_empty())
    {
        return (name.trim().to_owned(), Credit::role_name(instrument));
    }
    (tag, "Performer".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    use lofty::tag::{ItemValue, TagItem, TagType};

    #[test]
    fn an_old_index_row_restores_its_album_artist_and_genres() {
        let row = serde_json::json!({
            "track": {
                "name": "Blue Monday",
                "artists": "New Order, Arthur Baker",
                "tags": ["Synth-pop"],
            },
            "album_artist": "New Order",
            "album_artists": [],
            "year": 0,
            "release": null,
            "label": "",
        });
        let tagged: Tagged = serde_json::from_value(row).unwrap();
        assert_eq!(&*tagged.track.album_artist, "");
        let restored = tagged.restored().track;
        assert_eq!(&*restored.album_artist, "New Order");
        assert_eq!(restored.genres, ["Synth-pop"]);
        assert!(restored.meta.tags.is_empty());
    }

    #[test]
    fn infer_stem_with_title_and_artist() {
        let (title, artist) = infer_from_stem("Chann Vi Gawah - Madhav Mahajan");
        assert_eq!(title.as_deref(), Some("Chann Vi Gawah"));
        assert_eq!(artist.as_deref(), Some("Madhav Mahajan"));
    }

    #[test]
    fn infer_stem_with_leading_track_number() {
        let (title, artist) = infer_from_stem("01 - Bohemian Rhapsody");
        assert_eq!(title.as_deref(), Some("Bohemian Rhapsody"));
        assert_eq!(artist, None);
    }

    #[test]
    fn a_file_without_a_track_tag_takes_its_number_from_its_name() {
        let root = tempfile::tempdir().unwrap();
        let tagged = |name: &str, comments: &[&str]| {
            let path = root.path().join(name);
            crate::tags::tests::flac(&path, comments);
            track_from_file(&path, None, None, root.path())
                .unwrap()
                .track
        };

        let untagged = tagged(
            "11 - Ain't She Sweet (Remastered).flac",
            &["TITLE=Ain't She Sweet (Remastered)", "ALBUM=Anthology 1"],
        );
        assert_eq!(untagged.track_number, 11);

        let tagged = tagged(
            "11 - Free As A Bird.flac",
            &["TITLE=Free As A Bird", "TRACKNUMBER=2"],
        );
        assert_eq!(tagged.track_number, 2);
    }

    #[test]
    fn infer_stem_with_trailing_track_number() {
        let (title, artist) = infer_from_stem("Bohemian Rhapsody - 01");
        assert_eq!(title.as_deref(), Some("Bohemian Rhapsody"));
        assert_eq!(artist, None);
    }

    #[test]
    fn infer_stem_multiple_hyphens() {
        let (title, artist) =
            infer_from_stem("Aasa Kooda - From Think Indie - Sai Abhyankkar, Sai Smriti");
        assert_eq!(title.as_deref(), Some("Aasa Kooda - From Think Indie"));
        assert_eq!(artist.as_deref(), Some("Sai Abhyankkar, Sai Smriti"));
    }

    #[test]
    fn infer_stem_no_hyphen() {
        let (title, artist) = infer_from_stem("SingleTitle");
        assert_eq!(title, None);
        assert_eq!(artist, None);
    }

    fn tagged(items: &[(ItemKey, &str)]) -> Tag {
        let mut tag = Tag::new(TagType::VorbisComments);
        for (key, value) in items {
            let item = TagItem::new(*key, ItemValue::Text((*value).to_owned()));
            assert!(
                tag.push(item),
                "{key:?} field is not supported by this format"
            );
        }
        tag
    }

    #[test]
    fn a_repeated_field_is_several_artists() {
        let tag = tagged(&[
            (ItemKey::TrackArtist, "First"),
            (ItemKey::TrackArtist, " Second"),
            (ItemKey::TrackArtist, "Third  "),
        ]);

        let names = one_or_many(Some(&tag), Field::TrackArtist);
        let refs = artist_refs(&names.join(", "), names);

        assert_eq!(refs.len(), 3);
        assert_eq!(refs[0].name, "First");
        assert_eq!(refs[1].name, "Second");
        assert_eq!(refs[2].name, "Third");
    }

    #[test]
    fn the_credited_list_wins_over_the_single_field() {
        let tag = tagged(&[
            (ItemKey::TrackArtist, "First & Second"),
            (ItemKey::TrackArtists, "First"),
            (ItemKey::TrackArtists, "Second"),
        ]);

        let names = one_or_many(Some(&tag), Field::TrackArtist);

        assert_eq!(names, ["First", "Second"]);
    }

    #[test]
    fn an_artist_id_ignores_capitalization() {
        assert_eq!(artist_id("Artist"), artist_id("artist"));
    }

    #[test]
    fn cache_image_data_deduplication_and_empty() {
        let root = tempfile::tempdir().unwrap();
        let temp = root.path();

        assert!(cache_image_data(&[], "jpg", temp).is_none());

        let pic1 = cache_image_data(&[1, 2, 3], "image/jpeg", temp);
        let pic2 = cache_image_data(&[1, 2, 3], "jpg", temp);
        let pic3 = cache_image_data(&[4, 5, 6], "png", temp);

        assert_eq!(pic1, pic2);
        assert_ne!(pic1, pic3);
    }

    #[test]
    fn parses_webm_opus_track() {
        let path = Path::new(r"D:\Songs\Chann Vi Gawah - Madhav Mahajan.opus");
        if !path.exists() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let temp = root.path();
        let track = track_from_file(path, None, None, temp)
            .expect("track parsed")
            .track;
        assert!(track.playable);
        assert_eq!(track.name, "Chann Vi Gawah");
        assert_eq!(&*track.artists, "Madhav Mahajan");
        assert_eq!(track.duration.as_secs(), 252);
    }

    #[test]
    fn decodes_webm_opus_playback() {
        use rodio::Source;
        let path = Path::new(r"D:\Songs\Chann Vi Gawah - Madhav Mahajan.opus");
        if !path.exists() {
            return;
        }
        let file = std::fs::File::open(path).unwrap();
        let reader = std::io::BufReader::new(file);
        let decoder = rodio::Decoder::builder().with_data(reader).build().unwrap();
        let duration = decoder.total_duration().unwrap();
        assert_eq!(duration.as_secs(), 252);
    }

    #[test]
    fn a_track_is_dated_by_the_file_it_came_from() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = dir.join("song.mp3");
        std::fs::write(&path, []).unwrap();

        let stamped = modified_at(&path).expect("a file just written has a modified time");
        let track = track_from_file(&path, None, None, dir)
            .expect("a track")
            .track;

        assert_eq!(track.added_at, Some(stamped));
    }

    #[test]
    fn an_album_is_dated_by_its_newest_track() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = dir.join("song.mp3");
        std::fs::write(&path, []).unwrap();

        let mut older = track_from_file(&path, None, None, dir)
            .expect("a track")
            .track;
        let mut newer = older.clone();
        older.added_at = Some(1_000);
        newer.added_at = Some(2_000);

        let album = album_from_tracks(
            "id",
            "Album",
            &[artist_ref("Artist")],
            &[older, newer],
            music::ReleaseDate::from_parts(2026, 0, 0),
            ReleaseType::Album,
            String::new(),
        );

        assert_eq!(album.added_at, Some(2_000));
    }

    #[test]
    fn a_missing_file_has_no_date() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        assert_eq!(modified_at(&dir.join("gone.mp3")), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_tagged_file_whose_name_is_not_unicode_still_scans() {
        use std::os::windows::ffi::OsStringExt;

        log::set_max_level(log::LevelFilter::Warn);
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let name = std::ffi::OsString::from_wide(&[0xd800, 0x2e, 0x6d, 0x70, 0x33]);
        let path = dir.join(name);
        std::fs::write(&path, b"ID3\x04\x00\x00\x00\x00\x00\x00").unwrap();

        assert!(track_from_file(&path, None, None, dir).is_some());
    }

    #[test]
    fn the_release_type_comes_from_the_tags() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let cases = [
            (
                "ep.flac",
                &["ALBUM=The Path", "RELEASETYPE=ep"][..],
                Some(ReleaseType::Ep),
            ),
            (
                "single.flac",
                &["RELEASETYPE=Single"],
                Some(ReleaseType::Single),
            ),
            (
                "album.flac",
                &["RELEASETYPE=album"],
                Some(ReleaseType::Album),
            ),
            (
                "live.flac",
                &["RELEASETYPE=album; compilation"],
                Some(ReleaseType::Compilation),
            ),
            (
                "flagged.flac",
                &["COMPILATION=1"],
                Some(ReleaseType::Compilation),
            ),
            ("untyped.flac", &["ALBUM=Untyped"], None),
        ];
        for (name, comments, expected) in cases {
            let path = dir.join(name);
            super::super::tags::tests::flac(&path, comments);

            let tagged = track_from_file(&path, None, None, dir).expect("a track");

            assert_eq!(tagged.release, expected, "{name}");
        }
    }

    /// Writes a minimal MP3 holding an ID3v2.3 tag with `frames` and one silent MPEG-1 Layer III
    /// frame so both Lofty and Symphonia probe it as a readable local file.
    fn mp3(path: &Path, frames: &[(&[u8; 4], Vec<u8>)]) {
        let mut body = Vec::new();
        for (id, payload) in frames {
            body.extend_from_slice(*id);
            body.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            body.extend_from_slice(&[0, 0]);
            body.extend_from_slice(payload);
        }
        let size = body.len() as u32;
        let syncsafe = [
            ((size >> 21) & 0x7f) as u8,
            ((size >> 14) & 0x7f) as u8,
            ((size >> 7) & 0x7f) as u8,
            (size & 0x7f) as u8,
        ];
        let mut bytes = Vec::with_capacity(10 + body.len() + 417);
        bytes.extend_from_slice(b"ID3\x03\x00\x00");
        bytes.extend_from_slice(&syncsafe);
        bytes.extend_from_slice(&body);
        // Two 128 kbps 44.1 kHz stereo MPEG-1 Layer III frames (417 bytes each) so Lofty validates
        // the MPEG frame sync and reads the ID3v2 tag.
        for _ in 0..2 {
            bytes.extend_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
            bytes.resize(bytes.len() + 413, 0);
        }
        std::fs::write(path, bytes).unwrap();
    }

    fn id3_text(value: &str) -> Vec<u8> {
        let mut payload = vec![0];
        payload.extend_from_slice(value.as_bytes());
        payload
    }

    fn id3_ufid(owner: &str, identifier: &str) -> Vec<u8> {
        let mut payload = owner.as_bytes().to_vec();
        payload.push(0);
        payload.extend_from_slice(identifier.as_bytes());
        payload
    }

    fn id3_txxx(description: &str, value: &str) -> Vec<u8> {
        let mut payload = vec![0];
        payload.extend_from_slice(description.as_bytes());
        payload.push(0);
        payload.extend_from_slice(value.as_bytes());
        payload
    }

    #[test]
    fn flac_recording_mbid_distinguishes_valid_missing_invalid_and_release_track_only() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let recording = "cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca2";
        let release_track = "22222222-3333-4444-5555-666666666666";

        let cases = [
            (
                "valid.flac",
                vec![
                    "TITLE=Valid",
                    "ARTIST=Artist",
                    "MUSICBRAINZ_TRACKID=  CDD18D7D-5FC1-4EB1-A74E-0B4C7DB31CA2  ",
                ],
                Some(recording),
            ),
            (
                "both.flac",
                vec![
                    "TITLE=Both",
                    "ARTIST=Artist",
                    "MUSICBRAINZ_RELEASETRACKID=22222222-3333-4444-5555-666666666666",
                    "MUSICBRAINZ_TRACKID=cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca2",
                ],
                Some(recording),
            ),
            ("missing.flac", vec!["TITLE=Missing", "ARTIST=Artist"], None),
            (
                "invalid.flac",
                vec![
                    "TITLE=Invalid",
                    "ARTIST=Artist",
                    "MUSICBRAINZ_TRACKID=not-a-uuid",
                ],
                None,
            ),
            (
                "invalid-with-release-track.flac",
                vec![
                    "TITLE=InvalidWithReleaseTrack",
                    "ARTIST=Artist",
                    "MUSICBRAINZ_TRACKID=not-a-uuid",
                    "MUSICBRAINZ_RELEASETRACKID=22222222-3333-4444-5555-666666666666",
                ],
                None,
            ),
            (
                "release-track-only.flac",
                vec![
                    "TITLE=ReleaseTrackOnly",
                    "ARTIST=Artist",
                    "MUSICBRAINZ_RELEASETRACKID=22222222-3333-4444-5555-666666666666",
                ],
                None,
            ),
        ];

        for (name, comments, expected) in cases {
            let path = dir.join(name);
            super::super::tags::tests::flac(&path, &comments);
            let tagged = track_from_file(&path, None, None, dir).expect("a track");
            assert_eq!(
                tagged.track.meta.recording_mbid.as_deref(),
                expected,
                "{name} (release_track={release_track})"
            );
        }
    }

    #[test]
    fn id3v2_recording_mbid_distinguishes_ufid_from_release_track_and_other_owners() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let recording = "cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca2";
        let release_track = "22222222-3333-4444-5555-666666666666";

        let cases = [
            (
                "valid.mp3",
                vec![
                    (b"TIT2", id3_text("Valid")),
                    (b"TPE1", id3_text("Artist")),
                    (
                        b"UFID",
                        id3_ufid(MUSICBRAINZ_UFID_OWNER, &recording.to_ascii_uppercase()),
                    ),
                ],
                Some(recording),
            ),
            (
                "both.mp3",
                vec![
                    (b"TIT2", id3_text("Both")),
                    (b"TPE1", id3_text("Artist")),
                    (
                        b"TXXX",
                        id3_txxx("MusicBrainz Release Track Id", release_track),
                    ),
                    (b"UFID", id3_ufid(MUSICBRAINZ_UFID_OWNER, recording)),
                ],
                Some(recording),
            ),
            (
                "missing.mp3",
                vec![
                    (b"TIT2", id3_text("Missing")),
                    (b"TPE1", id3_text("Artist")),
                ],
                None,
            ),
            (
                "invalid.mp3",
                vec![
                    (b"TIT2", id3_text("Invalid")),
                    (b"TPE1", id3_text("Artist")),
                    (b"UFID", id3_ufid(MUSICBRAINZ_UFID_OWNER, "not-a-uuid")),
                ],
                None,
            ),
            (
                "other-owner.mp3",
                vec![
                    (b"TIT2", id3_text("OtherOwner")),
                    (b"TPE1", id3_text("Artist")),
                    (b"UFID", id3_ufid("http://example.com", recording)),
                ],
                None,
            ),
            (
                "release-track-only.mp3",
                vec![
                    (b"TIT2", id3_text("ReleaseTrackOnly")),
                    (b"TPE1", id3_text("Artist")),
                    (
                        b"TXXX",
                        id3_txxx("MusicBrainz Release Track Id", release_track),
                    ),
                ],
                None,
            ),
        ];

        for (name, frames, expected) in cases {
            let path = dir.join(name);
            mp3(&path, &frames);
            let tagged = track_from_file(&path, None, None, dir).expect("a track");
            assert!(tagged.readable, "{name}");
            assert_eq!(
                tagged.track.meta.recording_mbid.as_deref(),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn symphonia_fallback_distinguishes_recording_mbid_from_release_track_id() {
        use std::sync::Arc;
        use symphonia::core::meta::{RawTag, RawTagSubField};

        let recording = "cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca2";
        let release_track = "22222222-3333-4444-5555-666666666666";

        let std_tag =
            |std: StandardTag, value: &str| SymphoniaTag::new_std(RawTag::new("TAG", value), std);
        assert_eq!(
            symphonia_recording_mbid(&std_tag(
                StandardTag::MusicBrainzRecordingId(Arc::new(recording.to_ascii_uppercase())),
                recording,
            ))
            .as_deref(),
            Some(recording)
        );
        assert_eq!(
            symphonia_recording_mbid(&std_tag(
                StandardTag::MusicBrainzTrackId(Arc::new(recording.to_owned())),
                recording,
            ))
            .as_deref(),
            Some(recording)
        );
        assert_eq!(
            symphonia_recording_mbid(&std_tag(
                StandardTag::MusicBrainzReleaseTrackId(Arc::new(release_track.to_owned())),
                release_track,
            )),
            None
        );
        assert_eq!(
            symphonia_recording_mbid(&std_tag(
                StandardTag::MusicBrainzTrackId(Arc::new("not-a-uuid".to_owned())),
                "not-a-uuid",
            )),
            None
        );

        let ufid = |owner: &str, bytes: &[u8]| {
            SymphoniaTag::new(RawTag::new_with_sub_fields(
                "UFID",
                bytes,
                Box::new([RawTagSubField::new("OWNER", owner)]),
            ))
        };
        assert_eq!(
            symphonia_recording_mbid(&ufid(
                MUSICBRAINZ_UFID_OWNER,
                recording.to_ascii_uppercase().as_bytes()
            ))
            .as_deref(),
            Some(recording)
        );
        assert_eq!(
            symphonia_recording_mbid(&ufid("http://example.com", recording.as_bytes())),
            None
        );
        assert_eq!(
            symphonia_recording_mbid(&ufid(MUSICBRAINZ_UFID_OWNER, b"not-a-uuid")),
            None
        );
    }
}
