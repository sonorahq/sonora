//! Asking every lyrics source at once and putting what comes back in order.

use std::collections::HashSet;
use std::sync::Arc;

use lyrics::romanize::{Romanizer, Scripts};
use music::{LyricsHit, LyricsProvider, LyricsQuery};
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

/// Ranks matching sheets by source priority and shows every one unsynced, for a song a radio
/// station plays, where nothing tells how far into the song the stream is. Sheets that read the
/// same once their timing is gone are kept once.
pub fn unsynced(
    query: &LyricsQuery,
    hits: Vec<LyricsHit>,
    priority: &[String],
    romanizer: &mut Romanizer,
) -> Vec<LyricsHit> {
    let mut ranked = lyrics::rank_with_priority(query, hits, priority, false);
    for hit in &mut ranked {
        hit.lyrics = lyrics::unsynced(&hit.lyrics);
    }
    let mut seen = HashSet::new();
    ranked.retain(|hit| seen.insert(hit.lyrics.text()));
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use lyrics::romanize::{Romanizer, Scripts};
    use music::{Lyrics, LyricsHit, LyricsLine, LyricsQuery};

    use super::unsynced;

    fn hit(source: &'static str, lyrics: Lyrics) -> LyricsHit {
        LyricsHit {
            source,
            lyrics,
            title: "Song".to_owned(),
            artist: "Artist".to_owned(),
            ..Default::default()
        }
    }

    fn line(at: u64, text: &str) -> LyricsLine {
        LyricsLine {
            start: Duration::from_secs(at),
            text: text.to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn a_station_song_shows_every_sheet_unsynced_and_each_once() {
        let query = LyricsQuery {
            title: "Song".to_owned(),
            artist: "Artist".to_owned(),
            ..Default::default()
        };
        let synced = Lyrics::Synced {
            lines: vec![line(1, "first"), line(4, "second")].into(),
        };
        let hits = vec![
            hit("plain", lyrics::plain("first\nsecond")),
            hit("synced", synced),
        ];
        let shown = unsynced(&query, hits, &[], &mut Romanizer::new(Scripts::NONE));
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].source, "synced");
        assert_eq!(shown[0].lyrics, lyrics::plain("first\nsecond"));
    }
}
