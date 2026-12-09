//! Asking every lyrics source at once and putting what comes back in order.

use std::sync::Arc;
use std::time::Duration;

use lyrics::romanize::{Romanizer, Scripts};
use music::{Isrc, LyricMatch, LyricsHit, LyricsProvider, LyricsQuery, Track, TrackId};
use tokio::task::JoinSet;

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
    if isrc.as_str().is_empty() {
        return None;
    }
    tracks.into_iter().find(|track| {
        playable(track)
            && track
                .meta
                .isrc
                .as_deref()
                .is_some_and(|code| isrc.matches(code))
    })
}

/// Resolves a lyrics hit among catalogue results. An exact recording code wins. Otherwise the
/// closest known duration wins among songs whose metadata fits, in catalogue order on ties.
pub fn match_recording<'a>(hit: &LyricMatch, tracks: &'a [Track]) -> Option<&'a Track> {
    if let Some(track) = track_by_isrc(&hit.isrc, tracks) {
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
            playable(track) && lyrics::matches(&query, &track.name, &track.artists, duration(track))
        })
        .min_by_key(|track| match (hit.duration, duration(track)) {
            (Some(wanted), Some(found)) => wanted.abs_diff(found),
            (Some(_), None) => Duration::MAX,
            (None, _) => Duration::ZERO,
        })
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
    use music::TrackMeta;

    fn hit() -> LyricMatch {
        LyricMatch {
            isrc: "GBUM71100986".to_owned().into(),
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
}
