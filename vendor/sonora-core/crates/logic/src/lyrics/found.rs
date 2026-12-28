//! What the lyrics sources said about one track, and the ranking of it a sheet shows.

use std::sync::Arc;

use lyrics::LOCAL;
use lyrics::romanize::{Romanizer, Scripts};
use music::{Isrc, LyricsHit, LyricsProvider, LyricsQuery, Track, TrackId, TrackKey};

use crate::lyrics::ordered_with_romanizer;

/// What a lyrics panel has to show for the song playing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LyricsState {
    Idle,
    Loading,
    Ready,
    Instrumental,
    Missing,
    Failed(String),
}

/// Puts the sheet on screen back in front after a new ranking, and says whether it is still there.
pub fn keep_displayed_first(hits: &mut Vec<LyricsHit>, displayed: Option<&LyricsHit>) -> bool {
    let Some(index) =
        displayed.and_then(|displayed| hits.iter().position(|hit| same(hit, displayed)))
    else {
        return false;
    };
    let displayed = hits.remove(index);
    hits.insert(0, displayed);
    true
}

/// Whether two hits are the same sheet from the same source.
pub fn same(left: &LyricsHit, right: &LyricsHit) -> bool {
    left.source == right.source
        && left.title == right.title
        && left.artist == right.artist
        && left.album == right.album
        && left.duration == right.duration
        && left.lyrics.worded() == right.lyrics.worded()
}

/// What the services have said about one track: every hit matched to it, unranked and from every
/// source, and the services that replied. The selection is applied when it is shown.
#[derive(Clone, Default)]
pub struct Found {
    pub hits: Vec<LyricsHit>,
    pub answered: Vec<&'static str>,
    /// Given when the answer is held in memory, so a ranking made ahead is only kept with the
    /// answer it was made from.
    pub stamp: u64,
    /// The answer as last ranked for the screen, made off the main thread, so showing it again
    /// with the same settings costs nothing.
    pub shown: Option<Arc<Shown>>,
}

impl Found {
    /// Sources that still need asking. Retry empty answers when none can be shown.
    pub fn pending(
        &self,
        mut asked: Vec<Arc<dyn LyricsProvider>>,
        query: &LyricsQuery,
        enabled: &[&str],
    ) -> Vec<Arc<dyn LyricsProvider>> {
        if self.usable(query, enabled) {
            asked.retain(|provider| !self.covers(provider));
        }
        asked
    }

    /// Enabled sheets whose sources will not be asked for a fresh answer.
    pub fn held(&self, enabled: &[&str], pending: &[Arc<dyn LyricsProvider>]) -> Vec<LyricsHit> {
        self.hits
            .iter()
            .filter(|hit| enabled.contains(&hit.source))
            .filter(|hit| !pending.iter().any(|provider| provider.name() == hit.source))
            .cloned()
            .collect()
    }

    /// Whether an enabled source has lyrics that can be shown, or confirms an instrumental.
    pub fn usable(&self, query: &LyricsQuery, enabled: &[impl AsRef<str>]) -> bool {
        self.hits.iter().any(|hit| {
            enabled.iter().any(|name| name.as_ref() == hit.source)
                && (lyrics::eligible(query, hit)
                    || (hit.instrumental && lyrics::matched(query, hit)))
        })
    }

    /// Whether `provider` has replied. Callers only reuse that answer while an enabled source
    /// holds something usable. A file's own lyrics are never covered, since they are read again
    /// on every play.
    pub fn covers(&self, provider: &Arc<dyn LyricsProvider>) -> bool {
        provider.name() != LOCAL && self.answered.contains(&provider.name())
    }
}

/// What ranks hits for the screen besides the hits: the track asked about, the sources the
/// listener has on and their order, whether word-by-word lyrics come first, and the scripts read
/// romanized.
#[derive(Clone, PartialEq)]
pub struct Ranking {
    pub query: LyricsQuery,
    pub enabled: Vec<String>,
    pub priority: Vec<String>,
    pub worded_first: bool,
    pub scripts: Scripts,
}

impl Ranking {
    /// Whether `other` ranks the same way for a query that asks the same, so a ranking made
    /// before the decoder corrected the song's length still stands.
    pub fn ranks_like(&self, other: &Ranking) -> bool {
        self.query.asks_same(&other.query)
            && self.enabled == other.enabled
            && self.priority == other.priority
            && self.worded_first == other.worded_first
            && self.scripts == other.scripts
    }

    /// `hits` in the order and shape they are shown in.
    pub fn order(&self, hits: Vec<LyricsHit>, romanizer: &mut Romanizer) -> Vec<LyricsHit> {
        ordered_with_romanizer(
            &self.query,
            hits,
            &self.priority,
            self.worded_first,
            romanizer,
        )
    }

    /// What `held` has from the enabled sources, ranked for the screen.
    pub fn show(&self, held: &[LyricsHit]) -> Shown {
        let hits: Vec<LyricsHit> = held
            .iter()
            .filter(|hit| self.enabled.iter().any(|name| name == hit.source))
            .cloned()
            .collect();
        let instrumental = lyrics::instrumental(&self.query, &hits);
        Shown {
            hits: self.order(hits, &mut Romanizer::new(self.scripts)),
            instrumental,
            ranking: self.clone(),
        }
    }
}

/// A held answer ranked for the screen, whether it says the track is instrumental, and what it
/// was ranked with.
pub struct Shown {
    pub hits: Vec<LyricsHit>,
    pub instrumental: bool,
    pub ranking: Ranking,
}

/// Whether `query` asks what [`query_for`] makes of `track` with the key of `provider` and `id`,
/// compared field by field instead of built and with the slack of
/// [`LyricsQuery::asks_same`].
pub fn asks(
    query: &LyricsQuery,
    track: &Track,
    provider: Option<&'static str>,
    id: &TrackId,
) -> bool {
    query.title == track.name
        && *query.artist == *track.artists
        && query.album.as_deref() == (!track.album.is_empty()).then_some(&*track.album)
        && query.fits_length(track.duration)
        && query.fits_recording(track.meta.isrc.as_deref().and_then(Isrc::read).as_ref())
        && match (&query.track, provider) {
            (Some(key), Some(provider)) => key.provider == provider && *id == *key.id,
            (None, None) => true,
            _ => false,
        }
}

/// Whether a sheet on screen is still the one a romanization was started from: the same lines,
/// or the same text.
pub fn unchanged(now: &music::Lyrics, then: &music::Lyrics) -> bool {
    match (now, then) {
        (music::Lyrics::Synced { lines: now }, music::Lyrics::Synced { lines: then }) => {
            Arc::ptr_eq(now, then)
        }
        (now @ music::Lyrics::Plain { .. }, then @ music::Lyrics::Plain { .. }) => now == then,
        _ => false,
    }
}

/// What a panel shows for ranked `hits`.
pub fn state_for(hits: &[LyricsHit], instrumental: bool) -> LyricsState {
    match (hits.is_empty(), instrumental) {
        (false, _) => LyricsState::Ready,
        (true, true) => LyricsState::Instrumental,
        (true, false) => LyricsState::Missing,
    }
}

/// What to ask about the song a station track says it plays, or `None` while it names no song
/// with its artist. A station lists none, so an artist means a song is on air. The album holds
/// the station's name and a station has no length, so both are left out.
pub fn station_query(track: &Track) -> Option<LyricsQuery> {
    (!track.artists.is_empty()).then(|| LyricsQuery {
        title: track.name.clone(),
        artist: track.artists.to_string(),
        ..LyricsQuery::default()
    })
}

/// What the lyrics sources are asked about `track`, with its `key` where its provider has lyrics.
pub fn query_for(track: &Track, key: Option<TrackKey>) -> LyricsQuery {
    LyricsQuery {
        title: track.name.clone(),
        artist: track.artists.to_string(),
        album: (!track.album.is_empty()).then(|| track.album.to_string()),
        duration: track.duration,
        isrc: track.meta.isrc.as_deref().and_then(Isrc::read),
        track: key,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use music::{Lyrics as Sheet, LyricsHit, LyricsLine, LyricsWord};

    use super::keep_displayed_first;

    fn hit(source: &'static str, lyrics: Sheet) -> LyricsHit {
        LyricsHit {
            source,
            lyrics,
            title: "title".to_owned(),
            artist: "artist".to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn a_displayed_karaoke_result_stays_selected_after_final_ranking() {
        let plain = hit("plain", lyrics::plain("line"));
        let displayed = hit(
            "karaoke",
            Sheet::Synced {
                lines: vec![LyricsLine {
                    end: Some(Duration::from_secs(1)),
                    text: "line".to_owned(),
                    words: Some(vec![LyricsWord {
                        start: Duration::ZERO,
                        end: Duration::from_secs(1),
                        text: "line".to_owned(),
                    }]),
                    ..Default::default()
                }]
                .into(),
            },
        );
        let mut final_ranking = vec![plain, displayed.clone()];

        keep_displayed_first(&mut final_ranking, Some(&displayed));

        assert_eq!(final_ranking.first(), Some(&displayed));
    }
}
