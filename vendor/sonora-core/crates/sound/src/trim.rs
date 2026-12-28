//! The edit list of an MP4, which is how an AAC encode says where the music actually starts.
//!
//! Every AAC encoder writes priming samples before the first real one, and an `elst` box names
//! the part that should be heard. Trimming to it is what makes one track end where the next
//! begins, so every provider whose tracks can be MP4 reads it.

use std::time::Duration;

/// What to drop from the front of a decode, and how much of the rest is music.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Trim {
    pub skip: Duration,
    pub take: Option<Duration>,
}

/// What the edit list in `data`, which starts with the file's header, says is heard. `take` is
/// `None` where the edit names no length.
pub fn from_mp4(data: &[u8]) -> Option<Trim> {
    let moov = child(data, b"moov")?;
    let movie = timescale(child(moov, b"mvhd")?)?;
    let trak = child(moov, b"trak")?;
    let media = timescale(child(child(trak, b"mdia")?, b"mdhd")?)?;

    let elst = child(child(trak, b"edts")?, b"elst")?;
    let (segment, at) = edit(elst)?;

    Some(Trim {
        skip: span(at, media)?,
        take: match segment {
            0 => None,
            _ => Some(span(segment, movie)?),
        },
    })
}

/// `from_mp4` for an encode whose media runs exactly to the end of the music. It takes everything
/// behind the priming, which holds where the edit names no length or one rounded to a millisecond.
/// The length of a fragmented file has to count the priming in.
pub fn to_media_end(data: &[u8]) -> Option<Trim> {
    let edit = from_mp4(data)?;
    let take = media_length(data).and_then(|length| length.checked_sub(edit.skip));
    Some(Trim {
        take: take.filter(|take| !take.is_zero()).or(edit.take),
        ..edit
    })
}

/// How long the media runs, priming included: what the header of the track says, or for a
/// fragmented file, whose track header says zero, what the fragments add up to.
fn media_length(data: &[u8]) -> Option<Duration> {
    let moov = child(data, b"moov")?;
    let mdhd = child(child(child(moov, b"trak")?, b"mdia")?, b"mdhd")?;
    let (ticks, scale) = match sized(mdhd, 16, 24)? {
        0 => {
            let mehd = child(child(moov, b"mvex")?, b"mehd")?;
            (sized(mehd, 4, 4)?, timescale(child(moov, b"mvhd")?)?)
        }
        ticks => (ticks, timescale(mdhd)?),
    };
    span(ticks, scale)
}

/// How long `ticks` last at `scale` of them a second. `None` for more than a `Duration` holds, as
/// a broken header can claim.
fn span(ticks: u64, scale: u64) -> Option<Duration> {
    Duration::try_from_secs_f64(ticks as f64 / scale as f64).ok()
}

/// A number that is 32 bits wide at `short` in version 0 of a box and 64 at `long` in version 1.
fn sized(header: &[u8], short: usize, long: usize) -> Option<u64> {
    Some(match header.first()? {
        1 => u64::from_be_bytes(header.get(long..long + 8)?.try_into().ok()?),
        _ => u32::from_be_bytes(header.get(short..short + 4)?.try_into().ok()?).into(),
    })
}

fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    let mut at = 0usize;
    while at + 8 <= data.len() {
        let size = u32::from_be_bytes(data[at..at + 4].try_into().ok()?) as u64;
        let name = &data[at + 4..at + 8];
        let (head, size) = match size {
            1 => {
                let large = data.get(at + 8..at + 16)?;
                (16usize, u64::from_be_bytes(large.try_into().ok()?))
            }
            0 => (8usize, (data.len() - at) as u64),
            _ => (8usize, size),
        };
        let size = usize::try_from(size).ok()?;
        if size < head || size > data.len() - at {
            return None;
        }
        if name == kind {
            return Some(&data[at + head..at + size]);
        }
        at += size;
    }
    None
}

fn timescale(header: &[u8]) -> Option<u64> {
    let at = match header.first()? {
        1 => 20,
        _ => 12,
    };
    let field = header.get(at..at + 4)?;
    let scale = u32::from_be_bytes(field.try_into().ok()?);
    (scale > 0).then_some(scale as u64)
}

fn edit(elst: &[u8]) -> Option<(u64, u64)> {
    let version = *elst.first()?;
    let count = u32::from_be_bytes(elst.get(4..8)?.try_into().ok()?);
    let (width, mut at) = match version {
        1 => (20usize, 8usize),
        _ => (12usize, 8usize),
    };

    for _ in 0..count {
        let entry = elst.get(at..at + width)?;
        let (segment, media) = match version {
            1 => (
                u64::from_be_bytes(entry.get(0..8)?.try_into().ok()?),
                i64::from_be_bytes(entry.get(8..16)?.try_into().ok()?),
            ),
            _ => (
                u32::from_be_bytes(entry.get(0..4)?.try_into().ok()?) as u64,
                i32::from_be_bytes(entry.get(4..8)?.try_into().ok()?) as i64,
            ),
        };
        if media >= 0 {
            return Some((segment, media as u64));
        }
        at += width;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let size = (body.len() as u32 + 8).to_be_bytes();
        [&size, kind.as_slice(), body].concat()
    }

    fn words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_be_bytes()).collect()
    }

    /// The header of a 44.1 kHz file with 2048 samples of priming.
    fn file(movie: u32, segment: u32, media: u32, fragments: Option<u32>) -> Vec<u8> {
        let elst = atom(b"elst", &words(&[0, 1, segment, 2048, 0x10000]));
        let mdhd = atom(b"mdhd", &words(&[0, 0, 0, 44_100, media, 0]));
        let trak = [atom(b"edts", &elst), atom(b"mdia", &mdhd)].concat();
        let mut moov = [
            atom(b"mvhd", &words(&[0, 0, 0, movie, 0])),
            atom(b"trak", &trak),
        ]
        .concat();
        if let Some(length) = fragments {
            moov.extend(atom(b"mvex", &atom(b"mehd", &words(&[0, length]))));
        }
        [atom(b"ftyp", b"isom"), atom(b"moov", &moov)].concat()
    }

    fn frames(span: Duration) -> u64 {
        (span.as_secs_f64() * 44_100.0).round() as u64
    }

    #[test]
    fn a_fragmented_file_is_cut_to_the_sample() {
        let data = file(44_100, 0, 0, Some(2_839_148));
        assert_eq!(from_mp4(&data).unwrap().take, None);
        let trim = to_media_end(&data).unwrap();
        assert_eq!(frames(trim.skip), 2048);
        assert_eq!(trim.take.map(frames), Some(2_837_100));
    }

    #[test]
    fn a_length_rounded_to_milliseconds_gives_way_to_the_medias() {
        let data = file(1000, 64_333, 2_839_148, None);
        assert_eq!(from_mp4(&data).unwrap().take.map(frames), Some(2_837_085));
        assert_eq!(
            to_media_end(&data).unwrap().take.map(frames),
            Some(2_837_100)
        );
    }

    #[test]
    fn a_file_that_says_no_length_keeps_its_end() {
        let trim = to_media_end(&file(44_100, 0, 0, None)).unwrap();
        assert_eq!((frames(trim.skip), trim.take), (2048, None));
    }

    #[test]
    fn a_length_no_clock_can_hold_cuts_nothing() {
        let elst = [words(&[1 << 24, 1]), vec![0xff; 8], vec![0; 12]].concat();
        let trak = [
            atom(b"edts", &atom(b"elst", &elst)),
            atom(b"mdia", &atom(b"mdhd", &words(&[0, 0, 0, 1, 0, 0]))),
        ]
        .concat();
        let moov = [
            atom(b"mvhd", &words(&[0, 0, 0, 1, 0])),
            atom(b"trak", &trak),
        ]
        .concat();
        assert_eq!(to_media_end(&atom(b"moov", &moov)), None);
    }

    #[test]
    fn a_box_larger_than_any_file_ends_the_search() {
        let endless = [&words(&[1])[..], b"moov", &[0xff; 8]].concat();
        let data = [atom(b"ftyp", b"isom"), endless].concat();
        assert_eq!(to_media_end(&data), None);
    }
}
