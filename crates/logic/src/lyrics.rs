//! Asking every lyrics source at once and putting what comes back in order.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use lyrics::romanize::{Romanizer, Scripts};
use music::{Isrc, LyricMatch, LyricsHit, LyricsProvider, LyricsQuery, Track, TrackId};
use tokio::task::JoinSet;

/// Words in a title that make it another recording of the song, which title matching ignores
/// along with the rest of a bracketed or dashed suffix. Spellings of one kind share a group.
const VERSIONS: [&[&str]; 10] = [
    &["instrumental"],
    &["live"],
    &["acoustic"],
    &["remix"],
    &["karaoke"],
    &["demo"],
    &["unplugged"],
    // "a cappella" splits into "a" and "cappella"
    &["cappella", "acapella", "acappella"],
    &["slowed"],
    &["sped"],
];

/// Hits sent to a lookup, with the provider that has now answered. Hits held from an earlier
/// lookup come with no provider.
pub type Reply = (Option<&'static str>, Vec<LyricsHit>);

/// Where `source` stands in the user's priority. Sources missing from it come last.
pub fn rank_in(priority: &[String], source: &str) -> usize {
    priority
        .iter()
        .position(|name| name == source)
        .unwrap_or(priority.len())
}

/// Ranks and shapes matching sheets, with romanization in every supported script.
pub fn ordered(
    query: &LyricsQuery,
    hits: Vec<LyricsHit>,
    priority: &[String],
    worded_first: bool,
) -> Vec<LyricsHit> {
    ordered_with_romanizer(
        query,
        hits,
        priority,
        worded_first,
        &mut Romanizer::new(Scripts::ALL),
    )
}

/// Ranks matching sheets by source priority, then shapes and romanizes the sheets that survive.
pub fn ordered_with_romanizer(
    query: &LyricsQuery,
    hits: Vec<LyricsHit>,
    priority: &[String],
    worded_first: bool,
    romanizer: &mut Romanizer,
) -> Vec<LyricsHit> {
    let mut ranked = lyrics::rank_with_priority(query, hits, priority, worded_first);
    lyrics::reshape(&mut ranked);
    romanizer.hits(&mut ranked);
    ranked
}

/// Whether a source still to answer could take the place of `shown`, the hit on display. The
/// best kind of lyrics can only lose to a source ranked higher, anything else to whichever
/// source answers next.
pub fn awaits_better(
    query: &LyricsQuery,
    shown: &LyricsHit,
    pending: &[&str],
    priority: &[String],
    worded_first: bool,
) -> bool {
    let place = match lyrics::best_kind(query, &shown.lyrics, worded_first) {
        true => rank_in(priority, shown.source),
        false => usize::MAX,
    };
    pending.iter().any(|name| rank_in(priority, name) < place)
}

/// Asks every provider at once and sends each one's name and hits for the queried track as
/// they arrive. A provider that fails sends its name with no hits, so the receiver knows it is
/// done. Returns the providers that replied, leaving out any that failed.
pub async fn gather(
    providers: Vec<Arc<dyn LyricsProvider>>,
    query: LyricsQuery,
    sender: tokio::sync::mpsc::UnboundedSender<Reply>,
) -> anyhow::Result<Vec<&'static str>> {
    let mut tasks = JoinSet::new();
    for provider in providers {
        let query = query.clone();
        tasks.spawn(async move {
            let name = provider.name();
            let found = provider
                .search(&query)
                .await
                .inspect_err(|error| log::warn!("lyrics: {name} did not answer: {error:#}"))
                .ok()
                .map(|mut found| {
                    // Hits for another track are dropped here, before the lookup holds and
                    // copies them.
                    found.retain(|hit| lyrics::matched(&query, hit));
                    log::debug!(
                        "lyrics: {name} returned {} matching answer(s) for {}",
                        found.len(),
                        query.title
                    );
                    found
                });
            (name, found)
        });
    }
    let mut answered = Vec::new();
    while !tasks.is_empty() {
        tokio::select! {
            // Dropping the foreground lookup (including on a provider change) must also
            // stop its network requests. Dropping this JoinSet aborts the remaining tasks.
            _ = sender.closed() => break,
            found = tasks.join_next() => {
                if let Some(Ok((name, found))) = found {
                    if found.is_some() {
                        answered.push(name);
                    }
                    sender.send((Some(name), found.unwrap_or_default())).ok();
                }
            }
        }
    }
    Ok(answered)
}

/// Finds a playable song with an exact recording code in tracks already held by Sonora.
pub fn track_by_isrc<'a>(
    isrc: &Isrc,
    tracks: impl IntoIterator<Item = &'a Track>,
) -> Option<&'a Track> {
    tracks.into_iter().find(|track| {
        playable(track) && track.meta.isrc.as_deref().and_then(Isrc::read).as_ref() == Some(isrc)
    })
}

/// Resolves a lyrics hit among catalogue results. An exact recording code wins. Otherwise the
/// closest known duration wins among songs whose metadata fits, in catalogue order on ties.
pub fn match_recording<'a>(hit: &LyricMatch, tracks: &'a [Track]) -> Option<&'a Track> {
    if let Some(track) = hit
        .isrc
        .as_ref()
        .and_then(|isrc| track_by_isrc(isrc, tracks))
    {
        return Some(track);
    }

    let query = LyricsQuery {
        title: hit.title.clone(),
        artist: hit.artist.clone(),
        duration: hit.duration.unwrap_or_default(),
        ..LyricsQuery::default()
    };
    let duration = |track: &Track| (!track.duration.is_zero()).then_some(track.duration);
    tracks
        .iter()
        .filter(|track| {
            playable(track)
                && same_version(&hit.title, &track.name)
                && lyrics::recording_matches(&query, &track.name, &track.artists, duration(track))
        })
        .min_by_key(|track| match (hit.duration, duration(track)) {
            (Some(wanted), Some(found)) => wanted.abs_diff(found),
            (Some(_), None) => Duration::MAX,
            (None, _) => Duration::ZERO,
        })
}

/// Joins what every lyric search source found for `query` into one list, with the part of each
/// excerpt that contains the query. A recording two sources both found is listed once, keeping
/// the first source's entry and filling in the other's ISRC or verified excerpt. Results whose
/// excerpt contains the query come first; otherwise the sources' order is kept.
pub fn merge_matches(
    query: &str,
    answers: Vec<Vec<LyricMatch>>,
) -> Vec<(LyricMatch, Option<Range<usize>>)> {
    let mut rows: Vec<Merged> = Vec::new();
    for hit in answers.into_iter().flatten() {
        let highlight = lyrics::excerpt_match(&hit.excerpt, query);
        // a row takes at most one result from each source, so two editions one source lists
        // stay two rows
        let kept = rows.iter_mut().find(|row| {
            !row.sources.contains(&hit.key.source) && same_recording(&row.recording, &hit)
        });
        match kept {
            Some(row) => {
                row.sources.push(hit.key.source);
                if row.highlight.is_none() && highlight.is_some() {
                    row.recording.excerpt = hit.excerpt;
                    row.highlight = highlight;
                }
                if row.recording.isrc.is_none() {
                    row.recording.isrc = hit.isrc;
                }
            }
            None => rows.push(Merged {
                sources: vec![hit.key.source],
                recording: hit,
                highlight,
            }),
        }
    }
    rows.sort_by_key(|row| row.highlight.is_none());
    rows.into_iter()
        .map(|row| (row.recording, row.highlight))
        .collect()
}

/// A row being merged, with every source whose result it has taken in.
struct Merged {
    recording: LyricMatch,
    highlight: Option<Range<usize>>,
    sources: Vec<&'static str>,
}

/// Two sources' results name the same recording: the same ISRC when both know it, otherwise the
/// same title and artist with a close length.
fn same_recording(kept: &LyricMatch, hit: &LyricMatch) -> bool {
    if let (Some(kept), Some(hit)) = (&kept.isrc, &hit.isrc) {
        return kept == hit;
    }
    let query = LyricsQuery {
        title: kept.title.clone(),
        artist: kept.artist.clone(),
        duration: kept.duration.unwrap_or_default(),
        ..LyricsQuery::default()
    };
    same_version(&kept.title, &hit.title)
        && lyrics::recording_matches(&query, &hit.title, &hit.artist, hit.duration)
}

/// Whether two titles name the same kind of recording: an instrumental, live or remixed take
/// never stands in for the original, whatever else the titles share. A remaster does.
fn same_version(left: &str, right: &str) -> bool {
    let marks = |title: &str| {
        let title = title.to_lowercase();
        let words: Vec<&str> = title
            .split(|letter: char| !letter.is_alphanumeric())
            .collect();
        VERSIONS.map(|spellings| spellings.iter().any(|spelling| words.contains(spelling)))
    };
    marks(left) == marks(right)
}

/// Stations and empty ids do not name recordings the player can open.
fn playable(track: &Track) -> bool {
    track.playable
        && match &track.id {
            Some(TrackId::Provider(id)) => !id.is_empty(),
            Some(TrackId::Local(path)) => !path.as_os_str().is_empty(),
            Some(TrackId::Station(_)) | None => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use music::{MatchKey, TrackMeta};

    fn hit() -> LyricMatch {
        LyricMatch {
            key: MatchKey {
                source: "test",
                id: "1".into(),
            },
            isrc: Isrc::read("GBUM71100986"),
            title: "Quiet Waters".into(),
            artist: "The Orchards".into(),
            album: None,
            release_date: None,
            duration: Some(Duration::from_secs(180)),
            cover: None,
            excerpt: String::new(),
        }
    }

    fn track(id: &str, title: &str, artist: &str, millis: u64, isrc: Option<&str>) -> Track {
        Track {
            id: Some(TrackId::Provider(id.to_owned())),
            name: title.into(),
            artists: artist.into(),
            duration: Duration::from_millis(millis),
            playable: true,
            meta: TrackMeta {
                isrc: isrc.map(str::to_owned),
                ..TrackMeta::default()
            }
            .into(),
            ..Track::default()
        }
    }

    #[test]
    fn an_exact_playable_isrc_wins_even_with_a_different_duration() {
        let close = track("close", "Quiet Waters", "The Orchards", 180_000, None);
        let exact = track(
            "exact",
            "Quiet Waters",
            "The Orchards",
            240_000,
            Some("gbum71100986"),
        );
        let tracks = [close.clone(), exact.clone()];
        assert_eq!(match_recording(&hit(), &tracks), Some(&exact));

        let no_id = Track {
            id: None,
            ..exact.clone()
        };
        let unavailable = Track {
            playable: false,
            ..exact
        };
        let tracks = [no_id, unavailable, close.clone()];
        assert_eq!(match_recording(&hit(), &tracks), Some(&close));
    }

    #[test]
    fn a_cover_or_a_longer_live_version_cannot_replace_the_recording() {
        let cover = track("cover", "Quiet Waters", "Midnight Choir", 180_000, None);
        let live = track("live", "Quiet Waters (Live)", "The Orchards", 245_000, None);
        assert!(match_recording(&hit(), &[cover, live]).is_none());
    }

    #[test]
    fn metadata_matches_use_the_closest_known_duration() {
        let unknown = track("unknown", "Quiet Waters", "The Orchards", 0, None);
        let farther = track("farther", "Quiet Waters", "The Orchards", 181_400, None);
        let close = track("close", "Quiet Waters", "The Orchards", 180_300, None);
        let tracks = [unknown, farther, close.clone()];
        assert_eq!(match_recording(&hit(), &tracks), Some(&close));
    }

    fn found(
        source: &'static str,
        id: &str,
        title: &str,
        isrc: Option<&str>,
        excerpt: &str,
    ) -> LyricMatch {
        LyricMatch {
            key: MatchKey {
                source,
                id: id.into(),
            },
            isrc: isrc.and_then(Isrc::read),
            title: title.into(),
            excerpt: excerpt.into(),
            ..hit()
        }
    }

    #[test]
    fn merged_results_list_a_recording_once_and_verified_excerpts_first() {
        let query = "no serviría de nada";
        let answers = vec![
            vec![
                found(
                    "lrc",
                    "A",
                    "Other Song",
                    Some("GBAAA1100986"),
                    "something else",
                ),
                found(
                    "lrc",
                    "B",
                    "Quiet Waters",
                    Some("GBBBB1100986"),
                    "another verse",
                ),
                found(
                    "lrc",
                    "C",
                    "Quiet Waters",
                    Some("GBCCC1100986"),
                    "a live take",
                ),
            ],
            vec![found(
                "net",
                "9",
                "Quiet Waters",
                None,
                "pero no serviría de nada",
            )],
        ];
        let rows = merge_matches(query, answers);
        let ids: Vec<_> = rows.iter().map(|(row, _)| row.key.id.as_str()).collect();
        // the second source's copy fills in the first one's excerpt, and versions of one source
        // with their own ISRCs stay apart
        assert_eq!(ids, ["B", "A", "C"]);
        let (first, highlight) = &rows[0];
        assert_eq!(first.isrc.as_ref().map(Isrc::as_str), Some("GBBBB1100986"));
        assert_eq!(&first.excerpt[highlight.clone().unwrap()], query);
    }

    #[test]
    fn a_merged_row_takes_one_result_per_source() {
        let answers = vec![
            vec![found("lrc", "A", "Quiet Waters", None, "")],
            vec![
                found("net", "1", "Quiet Waters", None, ""),
                found("net", "2", "Quiet Waters", None, ""),
            ],
        ];
        let rows = merge_matches("anything", answers);
        let ids: Vec<_> = rows.iter().map(|(row, _)| row.key.id.as_str()).collect();
        assert_eq!(ids, ["A", "2"]);
    }

    #[test]
    fn a_partial_title_neither_plays_nor_merges_a_different_song() {
        let song = found("lrc", "A", "Love", None, "");
        let other = found("net", "1", "Love You", None, "");
        let candidate = track("other", &other.title, &song.artist, 180_000, None);
        assert!(match_recording(&song, &[candidate]).is_none());
        assert_eq!(
            merge_matches("anything", vec![vec![song], vec![other]]).len(),
            2
        );
    }

    #[test]
    fn another_take_of_the_song_is_neither_played_nor_merged() {
        let instrumental = track(
            "inst",
            "Quiet Waters (Instrumental)",
            "The Orchards",
            180_000,
            None,
        );
        let remaster = track(
            "remaster",
            "Quiet Waters - Remastered 2011",
            "The Orchards",
            180_000,
            None,
        );
        let unnamed = LyricMatch {
            isrc: None,
            ..hit()
        };
        assert_eq!(
            match_recording(&unnamed, &[instrumental.clone(), remaster.clone()]),
            Some(&remaster)
        );
        assert!(match_recording(&unnamed, &[instrumental]).is_none());

        let answers = vec![
            vec![found("lrc", "A", "Quiet Waters", None, "")],
            vec![found("net", "1", "Quiet Waters (Live)", None, "")],
        ];
        assert_eq!(merge_matches("anything", answers).len(), 2);

        let answers = vec![
            vec![found("lrc", "A", "Quiet Waters (A Cappella)", None, "")],
            vec![found("net", "1", "Quiet Waters (Acapella)", None, "")],
        ];
        assert_eq!(merge_matches("anything", answers).len(), 1);
    }
}
