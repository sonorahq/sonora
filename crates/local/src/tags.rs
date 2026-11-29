use std::borrow::Cow;
use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result};
use engine::Loudness;
use lofty::ape::{ApeFile, ApeItem, ApeTag};
use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::id3::v2::{Frame, SyncTextContentType, SynchronizedTextFrame, TimestampFormat};
use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::musepack::MpcFile;
use lofty::prelude::{Accessor, ItemKey};
use lofty::probe::Probe;
use lofty::tag::items::Timestamp;
use lofty::tag::{ItemValue, Tag, TagExt as _, TagItem, TagType};
use lofty::wavpack::WavPackFile;
use lyrics::{lrc, ttml};
use music::{Encoding, Lyrics, LyricsLine, LyricsWord, TrackTags, Voice};

use super::wire;

const BREAKS: [char; 2] = ['\n', '\r'];
/// The keys an MP4 or APE tag keeps a publisher or a record label under, in the order they are
/// read. Lofty maps none of them for those two tags, so they are reached through their own format.
const PUBLISHER_KEYS: [&str; 3] = ["PUBLISHER", "LABEL", "ORGANIZATION"];
/// The namespace a publisher atom is written under in an MP4 file that carries none yet. It is the
/// one every tagger that writes the field at all already uses.
const ITUNES_MEAN: &str = "com.apple.iTunes";

pub fn read(path: &Path) -> Result<TrackTags> {
    let tagged = Probe::open(path)
        .with_context(|| format!("cannot open {}", path.display()))?
        .read()
        .with_context(|| format!("cannot read the tags in {}", path.display()))?;
    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
        return Ok(TrackTags::default());
    };

    Ok(TrackTags {
        title: text(tag.title()),
        artists: wire::artists(tag),
        album: text(tag.album()),
        album_artist: held(tag, ItemKey::AlbumArtist),
        track_number: number(tag.track()),
        track_total: number(tag.track_total()),
        disc_number: number(tag.disk()),
        disc_total: number(tag.disk_total()),
        year: tag
            .date()
            .filter(|date| date.year > 0)
            .map(|date| date.year.to_string())
            .unwrap_or_default(),
        genre: text(tag.genre()),
        composer: held(tag, ItemKey::Composer),
        publisher: publisher(&tagged, path),
        isrc: held(tag, ItemKey::Isrc),
        comment: text(tag.comment()),
        lyrics: held(tag, ItemKey::Lyrics),
    })
}

/// The publisher a file names, or the record label standing in for it. Lofty maps the key for
/// Vorbis comments and ID3v2 alone, so an MP4 or APE tag, which it drops the key from, is read
/// from `path` a second time through its own format.
pub fn publisher(tagged: &TaggedFile, path: &Path) -> String {
    tagged
        .tags()
        .iter()
        .find_map(|tag| {
            [ItemKey::Publisher, ItemKey::Label]
                .into_iter()
                .find_map(|key| filled(tag.get_string(key)))
        })
        .or_else(|| unmapped_publisher(tagged, path))
        .unwrap_or_default()
}

/// A file's tags and properties without its cover art, for `encoding` and `loudness`.
pub fn tagged(path: &Path) -> Option<TaggedFile> {
    Probe::open(path)
        .ok()?
        .options(ParseOptions::new().read_cover_art(false))
        .read()
        .ok()
}

/// How a file is encoded, with the bit depth of a lossless codec or the bit rate of a lossy one.
/// `None` when the file leaves out the figure its codec is shown with.
pub fn encoding(tagged: &TaggedFile) -> Option<Encoding> {
    let properties = tagged.properties();
    let depth = properties.bit_depth();
    let kbps = properties.audio_bitrate();
    Some(match tagged.file_type() {
        FileType::Flac => Encoding::Flac {
            depth: depth?,
            rate: properties.sample_rate()?,
        },
        FileType::Wav | FileType::Aiff => Encoding::Pcm { depth: depth? },
        FileType::Mpeg => Encoding::Mp3 { kbps: kbps? },
        FileType::Aac => Encoding::Aac { kbps: kbps? },
        // An MP4 holds AAC or ALAC, and only ALAC has a bit depth.
        FileType::Mp4 => match depth {
            Some(depth) => Encoding::Alac { depth },
            None => Encoding::Aac { kbps: kbps? },
        },
        FileType::Vorbis => Encoding::Vorbis { kbps: kbps? },
        FileType::Opus => Encoding::Opus { kbps: kbps? },
        _ => Encoding::Other,
    })
}

/// The ReplayGain a file's tags carry, from whichever of its tags has it. The track gain wins,
/// and the album gain stands in when that is all the file was tagged with.
pub fn loudness(tagged: &TaggedFile) -> Option<Loudness> {
    tagged.tags().iter().find_map(|tag| {
        let read = |key| tag.get_string(key).and_then(decibels);
        let (gain, peak) = match read(ItemKey::ReplayGainTrackGain) {
            Some(gain) => (gain, ItemKey::ReplayGainTrackPeak),
            None => (
                read(ItemKey::ReplayGainAlbumGain)?,
                ItemKey::ReplayGainAlbumPeak,
            ),
        };
        let peak = tag
            .get_string(peak)
            .and_then(|peak| peak.trim().parse().ok());
        Some(Loudness::replay_gain(gain, peak))
    })
}

/// A timed `SYLT` frame wins over the lyrics text, which is timed when it parses as TTML or LRC.
pub fn lyrics(path: &Path) -> Result<Option<Lyrics>> {
    if let Some(lines) = synchronized(path) {
        return Ok(Some(Lyrics::Synced {
            lines: lines.into(),
        }));
    }
    let text = read(path)?.lyrics;
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if let Some(lyrics) = ttml_lyrics(path, text) {
        return Ok(Some(lyrics));
    }
    let lines = lrc::parse(text);
    Ok(Some(match lines.is_empty() {
        true => lyrics::plain(text),
        false => Lyrics::Synced {
            lines: lines.into(),
        },
    }))
}

/// Decodes text that looks like a TTML document, as Apple Music downloaders store in the tags and
/// beside the track. A document that does not parse or holds no line is logged and gives `None`.
pub(super) fn ttml_lyrics(origin: &Path, text: &str) -> Option<Lyrics> {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if !text.starts_with("<tt") && !text.starts_with("<?xml") {
        return None;
    }
    let lyrics = match ttml::parse(text) {
        Ok(sheet) => sheet.lyrics,
        Err(error) => {
            log::warn!(
                "lyrics: cannot decode the TTML of {}: {error:#}",
                origin.display()
            );
            return None;
        }
    };
    let empty = match &lyrics {
        Lyrics::Plain { text, .. } => text.trim().is_empty(),
        Lyrics::Synced { lines } => lines.is_empty(),
    };
    if empty {
        log::warn!("lyrics: the TTML of {} holds no line", origin.display());
        return None;
    }
    Some(lyrics)
}

/// Only millisecond stamps are read: MPEG frame stamps would need the stream's frame length.
fn synchronized(path: &Path) -> Option<Vec<LyricsLine>> {
    let probe = Probe::open(path).ok()?.guess_file_type().ok()?;
    if probe.file_type() != Some(FileType::Mpeg) {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mpeg = MpegFile::read_from(&mut file, ParseOptions::new()).ok()?;
    let frame = mpeg
        .id3v2()?
        .into_iter()
        .filter_map(|frame| {
            let Frame::Binary(binary) = frame else {
                return None;
            };
            if frame.id().as_str() != "SYLT" {
                return None;
            }
            SynchronizedTextFrame::parse(&binary.data, frame.flags()).ok()
        })
        .filter(|synced| synced.timestamp_format == TimestampFormat::MS)
        // Many taggers never set the type, so untyped frames stay; chords and events do not.
        .filter(|synced| {
            matches!(
                synced.content_type,
                SyncTextContentType::Lyrics | SyncTextContentType::Other
            )
        })
        .min_by_key(|synced| synced.content_type != SyncTextContentType::Lyrics)?;
    let mut lines = sylt_lines(frame.content);
    lrc::normalize(&mut lines);
    (!lines.is_empty()).then_some(lines)
}

/// A newline at either end of an entry breaks the line, which is how a frame timed by syllable
/// marks its lines; a frame without any is timed by line.
fn sylt_lines(content: Vec<(u32, String)>) -> Vec<LyricsLine> {
    let worded = content
        .iter()
        .any(|(_, text)| text.starts_with(BREAKS) || text.ends_with(BREAKS));
    if !worded {
        return content
            .into_iter()
            .map(|(start, text)| line(millis(start), text.trim().to_owned(), None))
            .filter(|line| !line.text.is_empty())
            .collect();
    }

    let mut groups: Vec<Vec<LyricsWord>> = Vec::new();
    let mut open = false;
    for (start, text) in content {
        let start = millis(start);
        if let Some(previous) = groups.iter_mut().rev().find_map(|words| words.last_mut()) {
            previous.end = start.max(previous.start);
        }
        if !open || text.starts_with(BREAKS) {
            groups.push(Vec::new());
        }
        open = !text.ends_with(BREAKS);
        let text = text.trim_matches(BREAKS);
        if text.is_empty() {
            continue;
        }
        groups
            .last_mut()
            .expect("a line is always open")
            .push(LyricsWord {
                start,
                end: start,
                text: text.to_owned(),
            });
    }
    groups
        .into_iter()
        .filter_map(|words| {
            let start = words.first()?.start;
            let text: String = words.iter().map(|word| word.text.as_str()).collect();
            Some(line(start, text.trim().to_owned(), Some(words)))
        })
        .collect()
}

fn line(start: Duration, text: String, words: Option<Vec<LyricsWord>>) -> LyricsLine {
    LyricsLine {
        start,
        end: None,
        text,
        romanized: None,
        words,
        secondary: Vec::new(),
        voice: Voice::Lead,
    }
}

fn millis(value: u32) -> Duration {
    Duration::from_millis(u64::from(value))
}

pub fn write(path: &Path, tags: &TrackTags) -> Result<()> {
    let kind = update(path, |tag| {
        set(tag, ItemKey::TrackTitle, &tags.title);
        set_artists(tag, &tags.artists);
        set(tag, ItemKey::AlbumTitle, &tags.album);
        if held(tag, ItemKey::AlbumArtist) != tags.album_artist.trim() {
            tag.remove_key(ItemKey::AlbumArtists);
            set(tag, ItemKey::AlbumArtist, &tags.album_artist);
        }
        set(tag, ItemKey::Genre, &tags.genre);
        set(tag, ItemKey::Composer, &tags.composer);
        set(tag, ItemKey::Publisher, &tags.publisher);
        set(tag, ItemKey::Isrc, &tags.isrc);
        set(tag, ItemKey::Comment, &tags.comment);
        set(tag, ItemKey::Lyrics, &tags.lyrics);

        counted(tag, ItemKey::TrackNumber, &tags.track_number);
        counted(tag, ItemKey::TrackTotal, &tags.track_total);
        counted(tag, ItemKey::DiscNumber, &tags.disc_number);
        counted(tag, ItemKey::DiscTotal, &tags.disc_total);
        set_year(tag, &tags.year);
    })?;
    write_unmapped_publisher(path, kind, &tags.publisher)
}

pub fn write_year(path: &Path, value: &str) -> Result<()> {
    update(path, |tag| set_year(tag, value)).map(|_| ())
}

/// Applies `change` to every tag the file holds, adding its primary tag when it has none, so a
/// player that reads a secondary tag such as ID3v1 sees the edit too. A leading ID3v2.3 tag is
/// saved as ID3v2.3 again, since players that cannot read ID3v2.4 fall back to the stale ID3v1.
/// Returns the kind of file it saved, for the tags it cannot carry.
fn update(path: &Path, change: impl Fn(&mut Tag)) -> Result<FileType> {
    let mut tagged = Probe::open(path)
        .with_context(|| format!("cannot open {}", path.display()))?
        .read()
        .with_context(|| format!("cannot read the tags in {}", path.display()))?;
    if tagged.primary_tag().is_none() {
        let kind = tagged.primary_tag_type();
        tagged.insert_tag(Tag::new(kind));
    }
    let kinds: Vec<_> = tagged.tags().iter().map(Tag::tag_type).collect();
    if kinds.is_empty() {
        anyhow::bail!("{} cannot hold tags", path.display());
    }
    for kind in kinds {
        if let Some(tag) = tagged.tag_mut(kind) {
            change(tag);
        }
    }

    let stacked = matches!(tagged.file_type(), FileType::Mpeg | FileType::Aac);
    let options = WriteOptions::default().use_id3v23(stacked && leads_with_id3v23(path));
    tagged
        .save_to_path(path, options)
        .with_context(|| format!("cannot save the tags in {}", path.display()))?;
    if stacked {
        drop_stacked_id3v2(path)?;
    }
    Ok(tagged.file_type())
}

fn leads_with_id3v23(path: &Path) -> bool {
    let mut header = [0; 4];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .is_ok_and(|()| header == *b"ID3\x03")
}

/// Removes every ID3v2 tag that directly follows the first one. Lofty reads stacked tags as one,
/// letting the later ones win, but saves only the first, so a stale tag behind it would undo the
/// edit on the next read. The saved tag already holds every frame merged from the others.
fn drop_stacked_id3v2(path: &Path) -> Result<()> {
    let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    let Some(first) = id3v2_len(&bytes) else {
        return Ok(());
    };
    let mut end = first;
    while let Some(len) = bytes.get(end..).and_then(id3v2_len) {
        end += len;
    }
    if end == first {
        return Ok(());
    }
    let mut kept = Vec::with_capacity(bytes.len() - (end - first));
    kept.extend_from_slice(&bytes[..first]);
    kept.extend_from_slice(&bytes[end..]);
    std::fs::write(path, kept)
        .with_context(|| format!("cannot drop the stacked tags in {}", path.display()))
}

/// Writes the year, leaving the date alone while its year reads the same, so a month and day
/// survive, and so does a date the editor showed no year for.
fn set_year(tag: &mut Tag, value: &str) {
    let wanted = year(value);
    if wanted == tag.date().map(|date| date.year) {
        return;
    }
    match wanted {
        Some(year) => tag.set_date(Timestamp {
            year,
            month: None,
            day: None,
            hour: None,
            minute: None,
            second: None,
        }),
        None => tag.remove_date(),
    }
}

fn text(value: Option<std::borrow::Cow<'_, str>>) -> String {
    value
        .map(|value| value.trim().to_owned())
        .unwrap_or_default()
}

fn held(tag: &Tag, key: ItemKey) -> String {
    tag.get_string(key).map(str::to_owned).unwrap_or_default()
}

/// A ReplayGain value such as `-7.23 dB`, read as its number of decibels.
fn decibels(value: &str) -> Option<f32> {
    value
        .trim()
        .trim_end_matches(|c: char| c.is_ascii_alphabetic())
        .trim()
        .parse()
        .ok()
}

fn number(value: Option<u32>) -> String {
    value
        .filter(|value| *value > 0)
        .map(|value| value.to_string())
        .unwrap_or_default()
}

/// The full length of the ID3v2 tag at the start of `bytes`, header and footer included.
fn id3v2_len(bytes: &[u8]) -> Option<usize> {
    let header = bytes.get(..10)?;
    if &header[..3] != b"ID3" || header[6..].iter().any(|byte| *byte >= 0x80) {
        return None;
    }
    let size = header[6..]
        .iter()
        .fold(0usize, |size, byte| (size << 7) | usize::from(*byte));
    let footer = match header[5] & 0x10 != 0 {
        true => 10,
        false => 0,
    };
    Some(10 + size + footer).filter(|len| *len <= bytes.len())
}

fn year(value: &str) -> Option<u16> {
    value.trim().parse().ok().filter(|year| *year > 0)
}

/// Writes one field, leaving it alone when it already reads as `value`, so a key the file holds
/// several values under is not cut down to the first one the editor showed.
fn set(tag: &mut Tag, key: ItemKey, value: &str) {
    let value = value.trim();
    if tag.get_string(key).map(str::trim) == Some(value) {
        return;
    }
    match value.is_empty() {
        true => {
            tag.remove_key(key);
        }
        false => {
            tag.insert_text(key, value.to_owned());
        }
    }
}

/// Writes one value per artist under both artist keys. An unchanged list leaves the original
/// credit untouched when editing another field.
fn set_artists(tag: &mut Tag, artists: &[String]) {
    let artists: Vec<String> = artists
        .iter()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .collect();
    if wire::artists(tag) == artists {
        return;
    }
    tag.remove_key(ItemKey::TrackArtists);
    tag.remove_key(ItemKey::TrackArtist);
    for name in artists {
        tag.push(TagItem::new(
            ItemKey::TrackArtist,
            ItemValue::Text(name.clone()),
        ));
        tag.push(TagItem::new(ItemKey::TrackArtists, ItemValue::Text(name)));
    }
}

fn counted(tag: &mut Tag, key: ItemKey, value: &str) {
    match value.trim().parse::<u32>().ok().filter(|value| *value > 0) {
        Some(value) => set(tag, key, &value.to_string()),
        None => set(tag, key, ""),
    }
}

/// A tag value without its padding, or `None` when it holds nothing.
fn filled(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// The publisher lofty drops on its way into a `Tag`: a freeform MP4 atom, or an APE item. Only a
/// file that carries one of those two tags is read a second time, so a library whose publisher
/// lofty maps, as it does for ID3v2 and Vorbis comments, is parsed once as it was before.
fn unmapped_publisher(tagged: &TaggedFile, path: &Path) -> Option<String> {
    let kind = tagged.file_type();
    match kind {
        FileType::Mp4 if tagged.tag(TagType::Mp4Ilst).is_some() => {
            let mp4 = Mp4File::read_from(&mut File::open(path).ok()?, parsing()).ok()?;
            atom_publisher(mp4.ilst()?)
        }
        FileType::Ape | FileType::WavPack | FileType::Mpc | FileType::Mpeg
            if tagged.tag(TagType::Ape).is_some() =>
        {
            item_publisher(&ape_tag(path, kind)?)
        }
        _ => None,
    }
}

/// How a file is read for a tag lofty hands over as it stands, without its cover art.
fn parsing() -> ParseOptions {
    ParseOptions::new().read_cover_art(false)
}

/// The APE tag of whichever container carries it, read through that container's own format so the
/// keys lofty does not map survive. Owned, since the file it was read from is dropped with it.
fn ape_tag(path: &Path, kind: FileType) -> Option<ApeTag> {
    let mut file = File::open(path).ok()?;
    match kind {
        FileType::Ape => ApeFile::read_from(&mut file, parsing())
            .ok()?
            .ape()
            .cloned(),
        FileType::WavPack => WavPackFile::read_from(&mut file, parsing())
            .ok()?
            .ape()
            .cloned(),
        FileType::Mpc => MpcFile::read_from(&mut file, parsing())
            .ok()?
            .ape()
            .cloned(),
        FileType::Mpeg => MpegFile::read_from(&mut file, parsing())
            .ok()?
            .ape()
            .cloned(),
        _ => None,
    }
}

/// The first publisher among an MP4 tag's freeform atoms. Taggers disagree on the namespace they
/// put it in, so only the atom's name is matched.
fn atom_publisher(ilst: &Ilst) -> Option<String> {
    PUBLISHER_KEYS.iter().find_map(|key| {
        ilst.into_iter()
            .filter(|atom| atom_named(atom, key))
            .find_map(|atom| atom.data().find_map(atom_text))
    })
}

/// Whether `atom` is the freeform atom named `key`, whatever namespace it sits in.
fn atom_named(atom: &Atom<'_>, key: &str) -> bool {
    matches!(atom.ident(), AtomIdent::Freeform { name, .. } if name.eq_ignore_ascii_case(key))
}

fn atom_text(data: &AtomData) -> Option<String> {
    match data {
        AtomData::UTF8(text) | AtomData::UTF16(text) => filled(Some(text)),
        _ => None,
    }
}

/// The first publisher among an APE tag's items, whose keys carry no case of their own.
fn item_publisher(ape: &ApeTag) -> Option<String> {
    PUBLISHER_KEYS
        .iter()
        .find_map(|key| match ape.get(key)?.value() {
            ItemValue::Text(text) => filled(Some(text)),
            _ => None,
        })
}

/// Writes the publisher into the tag lofty cannot map it to, so an edit to an MP4 or APE file is
/// not dropped without a word. Every other file was already written by `update`, which reaches
/// every key its tags map.
fn write_unmapped_publisher(path: &Path, kind: FileType, value: &str) -> Result<()> {
    let value = value.trim();
    let saved = || format!("cannot save the publisher in {}", path.display());

    match kind {
        FileType::Mp4 => {
            let mut file =
                File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
            let mut mp4 = Mp4File::read_from(&mut file, parsing())
                .with_context(|| format!("cannot read the tags in {}", path.display()))?;
            drop(file);
            if mp4.ilst().is_none() {
                if value.is_empty() {
                    return Ok(());
                }
                mp4.set_ilst(Ilst::default());
            }
            let Some(ilst) = mp4.ilst_mut() else {
                return Ok(());
            };
            if set_atom_publisher(ilst, value) {
                ilst.save_to_path(path, WriteOptions::default())
                    .with_context(saved)?;
            }
        }
        FileType::Ape | FileType::WavPack | FileType::Mpc | FileType::Mpeg => {
            let held = ape_tag(path, kind);
            // An mp3 keeps its publisher in ID3v2, which `update` has already written, so its APE
            // tag is only kept in step when the file carries one. The other three hold a publisher
            // nowhere else, so one is added for them.
            if held.is_none() && (value.is_empty() || kind == FileType::Mpeg) {
                return Ok(());
            }
            let mut ape = held.unwrap_or_default();
            if set_item_publisher(&mut ape, value) {
                ape.save_to_path(path, WriteOptions::default())
                    .with_context(saved)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Puts `value` in the atom the file already keeps its publisher in, or in the iTunes one when it
/// keeps none, and clears every publisher atom when `value` is empty. Says whether anything
/// changed, so a file that already reads this way is not rewritten.
fn set_atom_publisher(ilst: &mut Ilst, value: &str) -> bool {
    if atom_publisher(ilst).unwrap_or_default() == value {
        return false;
    }
    let ident = publisher_ident(ilst).unwrap_or(AtomIdent::Freeform {
        mean: Cow::Borrowed(ITUNES_MEAN),
        name: Cow::Borrowed(PUBLISHER_KEYS[0]),
    });
    ilst.retain(|atom| !PUBLISHER_KEYS.iter().any(|key| atom_named(atom, key)));
    if !value.is_empty() {
        ilst.insert(Atom::new(ident, AtomData::UTF8(value.to_owned())));
    }
    true
}

/// The identifier of the atom a file keeps its publisher in, so an edit lands in the key its own
/// tagger used rather than in a second atom beside it.
fn publisher_ident(ilst: &Ilst) -> Option<AtomIdent<'static>> {
    PUBLISHER_KEYS.iter().find_map(|key| {
        ilst.into_iter()
            .find(|atom| atom_named(atom, key))
            .map(|atom| atom.ident().clone().into_owned())
    })
}

/// Puts `value` in the item the file already keeps its publisher in, or in `PUBLISHER` when it
/// keeps none, and clears every publisher item when `value` is empty. Says whether anything
/// changed.
fn set_item_publisher(ape: &mut ApeTag, value: &str) -> bool {
    if item_publisher(ape).unwrap_or_default() == value {
        return false;
    }
    let key = publisher_key(ape).unwrap_or_else(|| PUBLISHER_KEYS[0].to_owned());
    for held in PUBLISHER_KEYS {
        ape.remove(held);
    }
    if !value.is_empty() {
        let Ok(item) = ApeItem::new(key, ItemValue::Text(value.to_owned())) else {
            log::warn!("local: an ape tag cannot hold a publisher");
            return false;
        };
        ape.insert(item);
    }
    true
}

/// The key a file keeps its publisher under, so an edit lands in the one its own tagger used.
fn publisher_key(ape: &ApeTag) -> Option<String> {
    PUBLISHER_KEYS
        .iter()
        .find_map(|key| Some(ape.get(key)?.key().to_owned()))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn entries(content: &[(u32, &str)]) -> Vec<(u32, String)> {
        content
            .iter()
            .map(|(start, text)| (*start, (*text).to_owned()))
            .collect()
    }

    #[test]
    fn a_frame_without_newlines_is_timed_by_line() {
        let lines = sylt_lines(entries(&[(1000, "one"), (3000, " two ")]));

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].text, "two");
        assert!(lines.iter().all(|line| line.words.is_none()));
    }

    #[test]
    fn a_leading_newline_opens_a_line_of_syllables() {
        let lines = sylt_lines(entries(&[
            (1000, "\nBeau"),
            (1200, "ti"),
            (1400, "ful "),
            (1600, "day"),
            (3000, "\nNext"),
        ]));

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "Beautiful day");
        assert_eq!(lines[1].start, Duration::from_millis(3000));
        let words = lines[0]
            .words
            .as_ref()
            .expect("the line is timed by syllable");
        assert_eq!(words.len(), 4);
        assert_eq!(words[3].end, Duration::from_millis(3000));
    }

    #[test]
    fn a_trailing_newline_closes_the_line() {
        let lines = sylt_lines(entries(&[(0, "a "), (500, "b\n"), (1000, "c")]));

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "a b");
        assert_eq!(lines[1].start, Duration::from_millis(1000));
    }

    /// Writes a FLAC file holding no audio and the Vorbis comments given, each as `KEY=value`.
    pub(crate) fn flac(path: &Path, comments: &[&str]) {
        let mut info = vec![0x10, 0x00, 0x10, 0x00, 0, 0, 0, 0, 0, 0];
        let packed: u64 = (44_100 << 44) | (1 << 41) | (15 << 36);
        info.extend_from_slice(&packed.to_be_bytes());
        info.extend_from_slice(&[0; 16]);

        let vendor = b"sonora";
        let mut block = Vec::new();
        block.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        block.extend_from_slice(vendor);
        block.extend_from_slice(&(comments.len() as u32).to_le_bytes());
        for comment in comments {
            block.extend_from_slice(&(comment.len() as u32).to_le_bytes());
            block.extend_from_slice(comment.as_bytes());
        }

        let mut bytes = b"fLaC".to_vec();
        bytes.push(0x00);
        bytes.extend_from_slice(&(info.len() as u32).to_be_bytes()[1..]);
        bytes.extend_from_slice(&info);
        bytes.push(0x84);
        bytes.extend_from_slice(&(block.len() as u32).to_be_bytes()[1..]);
        bytes.extend_from_slice(&block);
        std::fs::write(path, bytes).unwrap();
    }

    /// One MP4 atom: its length, its four-byte name, then what it holds.
    fn boxed(ident: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut bytes = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(ident);
        bytes.extend_from_slice(payload);
        bytes
    }

    /// A handler atom naming `kind`, which lofty reads to tell an audio track from any other.
    fn hdlr(kind: &[u8; 4]) -> Vec<u8> {
        let mut payload = vec![0; 8];
        payload.extend_from_slice(kind);
        payload.extend_from_slice(&[0; 12]);
        boxed(b"hdlr", &payload)
    }

    /// A one-track MP4 that keeps `publisher` in the freeform atom foobar2000 and Picard write the
    /// field to. Lofty reads the track's `hdlr` and `mdhd` before it reaches the tag, so both are
    /// here; everything else a player would want is left out.
    fn m4a(path: &Path, publisher: &str) {
        let mut timing = vec![0; 12];
        timing.extend_from_slice(&44_100u32.to_be_bytes());
        timing.extend_from_slice(&44_100u32.to_be_bytes());
        timing.extend_from_slice(&[0; 4]);
        let mdia = boxed(b"mdia", &[hdlr(b"soun"), boxed(b"mdhd", &timing)].concat());

        let mut freeform = boxed(b"mean", &[&[0; 4], b"com.apple.iTunes".as_slice()].concat());
        freeform.extend(boxed(b"name", &[&[0; 4], b"PUBLISHER".as_slice()].concat()));
        let mut data = vec![0, 0, 0, 1, 0, 0, 0, 0];
        data.extend_from_slice(publisher.as_bytes());
        freeform.extend(boxed(b"data", &data));

        let ilst = boxed(b"ilst", &boxed(b"----", &freeform));
        let meta = boxed(b"meta", &[vec![0; 4], hdlr(b"mdir"), ilst].concat());
        let moov = boxed(
            b"moov",
            &[boxed(b"trak", &mdia), boxed(b"udta", &meta)].concat(),
        );
        let ftyp = boxed(b"ftyp", b"M4A \0\0\x02\0M4A mp42isom");

        std::fs::write(path, [ftyp, moov].concat()).unwrap();
    }

    #[test]
    fn a_freeform_publisher_atom_is_read() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("song.m4a");
        m4a(&path, "Motown");

        assert_eq!(read(&path).unwrap().publisher, "Motown");
    }

    fn stored(path: &Path) -> Tag {
        Probe::open(path)
            .unwrap()
            .read()
            .unwrap()
            .primary_tag()
            .cloned()
            .expect("a tag")
    }

    #[test]
    fn saving_a_new_title_keeps_every_genre() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = dir.join("song.flac");
        flac(&path, &["TITLE=Song", "GENRE=Rock", "GENRE=Pop"]);

        let mut tags = read(&path).unwrap();
        tags.title = "Renamed".to_owned();
        write(&path, &tags).unwrap();

        let tag = stored(&path);
        assert_eq!(tag.title().as_deref(), Some("Renamed"));
        assert_eq!(
            tag.get_strings(ItemKey::Genre).collect::<Vec<_>>(),
            ["Rock", "Pop"]
        );
    }

    #[test]
    fn saving_a_new_title_keeps_the_full_date() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = dir.join("song.flac");
        flac(&path, &["TITLE=Song", "DATE=2004-05-12"]);

        let mut tags = read(&path).unwrap();
        tags.title = "Renamed".to_owned();
        write(&path, &tags).unwrap();

        assert_eq!(
            stored(&path).get_string(ItemKey::RecordingDate),
            Some("2004-05-12")
        );
    }

    #[test]
    fn saving_a_new_year_replaces_the_date() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = dir.join("song.flac");
        flac(&path, &["TITLE=Song", "DATE=2004-05-12"]);

        let mut tags = read(&path).unwrap();
        tags.year = "2010".to_owned();
        write(&path, &tags).unwrap();

        assert_eq!(
            stored(&path).get_string(ItemKey::RecordingDate),
            Some("2010")
        );
    }
}
