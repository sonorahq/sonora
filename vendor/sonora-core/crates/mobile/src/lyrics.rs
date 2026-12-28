//! Lyrics lookups with the desktop app's own sources, ranking and cache.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Result;
use logic::lyrics::{awaits_better, gather, ordered_with_romanizer};
use lyrics::romanize::{Reading, Romanizer, Wording};
use music::{LyricsHit, LyricsProvider, LyricsQuery, TrackKey};
use tokio::sync::watch;

use crate::network::Network;
use crate::settings::{LyricsChoice, Settings};
use crate::{CoreError, Sonora};
use sheets::{Sheets, off};

mod sheets;
#[cfg(test)]
mod tests;

/// How long the slowest source may take before its answer is given up on.
const PATIENCE: Duration = Duration::from_secs(12);
/// How many songs keep their answer in memory. The others are read from the disk again.
const RECENT: usize = 16;

/// The lyrics of one track, from the source that ranked first.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Lyrics {
    /// What the source is called on screen.
    pub source: String,
    /// The page the source asks to be credited with.
    pub link: Option<String>,
    /// Who shared the sheet with the source, where it asks for them to be named.
    pub submitter: Option<LyricsSubmitter>,
    pub writers: Vec<String>,
    /// Whether the lines carry times. Plain lyrics come as lines too, all starting at zero.
    pub synced: bool,
    pub lines: Vec<LyricsLine>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LyricsSubmitter {
    pub name: String,
    pub page: String,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LyricsLine {
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    /// The main text, which is the romanization when the listener reads that first.
    pub text: String,
    /// The words with their own times, in order, or none where the source times whole lines.
    pub words: Vec<LyricsWord>,
    /// The other text of a line with a romanization, to show smaller beneath it.
    pub under: Option<LyricsText>,
    /// The voices behind the line, such as a shouted answer.
    pub backing: Vec<LyricsLane>,
    /// Whether a second singer has the line, which puts it on the other side of the sheet.
    pub counter: bool,
}

/// A voice behind a line, with times of its own.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LyricsLane {
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub text: String,
    /// The words with their own times, or none where the source times the whole voice.
    pub words: Vec<LyricsWord>,
    pub under: Option<LyricsText>,
}

/// The second text of a line, which is sung along with the main one.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LyricsText {
    pub text: String,
    /// The words with their own times, or none where the line has none.
    pub words: Vec<LyricsWord>,
}

/// A word or a syllable and when it is sung. Syllables of one word follow each other with no space.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LyricsWord {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// What a lookup found: lyrics, a track every source calls instrumental, or nothing.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum LyricsAnswer {
    /// The best sheet, and the best one of every other source in the order they rank.
    Found {
        lyrics: Lyrics,
        others: Vec<Lyrics>,
    },
    Instrumental,
    Missing,
}

/// Hears of lyrics before the last source has answered. Called from a background thread.
#[uniffi::export(with_foreign)]
pub trait LyricsListener: Send + Sync {
    fn early(&self, answer: LyricsAnswer);
}

/// Every source the phone knows. Which are asked and in what order is up to [`choice`].
pub(crate) fn sources(spotify: Arc<dyn LyricsProvider>) -> Vec<Arc<dyn LyricsProvider>> {
    let http = music::tls::client();
    vec![
        Arc::new(subsonic::SubsonicLyrics::new()),
        Arc::new(jellyfin::JellyfinLyrics::new()),
        Arc::new(plex::PlexLyrics::new()),
        spotify,
        Arc::new(youtube::YouTubeLyrics::new()),
        Arc::new(lyric_sources::lrcred::LrcRed::new(http.clone())),
        Arc::new(lyric_sources::unison::Unison::new(http.clone())),
        Arc::new(lyric_sources::lrclib::LrcLib::new(http.clone())),
        Arc::new(lyric_sources::kugou::Kugou::new(http.clone())),
        Arc::new(lyric_sources::netease::NetEase::new(http.clone())),
        Arc::new(lyric_sources::genius::Genius::new(http)),
    ]
}

/// The query the sources take for `track`. `key` lets a source look the track up by its id when
/// it belongs to the service the source is part of.
pub(crate) fn query(track: &music::Track, key: Option<TrackKey>) -> LyricsQuery {
    logic::lyrics::found::query_for(track, key)
}

/// Everything the sources said about one song: every sheet that matched it and who replied.
#[derive(Clone, Debug, Default, PartialEq)]
struct Found {
    hits: Vec<LyricsHit>,
    answered: Vec<&'static str>,
}

impl Found {
    /// The sources of `asked` that still have to be asked. While none of the `enabled` ones has
    /// anything to show, that is all of them.
    fn pending(
        &self,
        mut asked: Vec<Arc<dyn LyricsProvider>>,
        query: &LyricsQuery,
        enabled: &[&'static str],
    ) -> Vec<Arc<dyn LyricsProvider>> {
        if self.usable(query, enabled) {
            asked.retain(|source| !self.answered.contains(&source.name()));
        }
        asked
    }

    /// The sheets of the sources `enabled`, without those of the sources in `asked`, which are
    /// about to answer anew.
    fn held(&self, enabled: &[&'static str], asked: &[&'static str]) -> Vec<LyricsHit> {
        let stands =
            |hit: &&LyricsHit| enabled.contains(&hit.source) && !asked.contains(&hit.source);
        self.hits.iter().filter(stands).cloned().collect()
    }

    fn usable(&self, query: &LyricsQuery, enabled: &[&'static str]) -> bool {
        self.hits
            .iter()
            .filter(|hit| enabled.contains(&hit.source))
            .any(|hit| {
                lyrics::eligible(query, hit) || hit.instrumental && lyrics::matched(query, hit)
            })
    }

    /// Takes in what the sources in `answered` said. What the others said before stays.
    fn learn(&mut self, hits: &[LyricsHit], answered: &[&'static str]) {
        self.hits.retain(|hit| !answered.contains(&hit.source));
        self.hits.extend(
            hits.iter()
                .filter(|hit| answered.contains(&hit.source))
                .cloned(),
        );
        for name in answered {
            if !self.answered.contains(name) {
                self.answered.push(name);
            }
        }
    }
}

/// How far a lookup is. The next one replaces it, so a slow reader only sees the newest.
#[derive(Clone)]
enum Stage {
    Asking,
    /// The best sheet so far, while sources are still to answer.
    Early(LyricsAnswer),
    Done(Result<LyricsAnswer, String>),
}

/// Looks lyrics up and remembers them. One song is only ever looked up once at a time.
pub(crate) struct Lyricist {
    /// Built once, since each holds its own connections and tokens.
    sources: Vec<Arc<dyn LyricsProvider>>,
    settings: Arc<Settings>,
    sheets: Arc<Sheets>,
    network: Arc<Network>,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    /// The songs looked at last, the newest first.
    recent: VecDeque<(String, Found)>,
    /// The lookups under way, with the sources and the order each one ranks by.
    asking: HashMap<String, (LyricsChoice, watch::Receiver<Stage>)>,
}

impl Lyricist {
    /// Keeps the lyrics looked up last in `cache` and those of downloaded songs in `lasting`, both
    /// folders of the core's own.
    pub fn new(
        sources: Vec<Arc<dyn LyricsProvider>>,
        settings: Arc<Settings>,
        cache: &Path,
        lasting: &Path,
        network: Arc<Network>,
    ) -> Self {
        let sheets = Sheets::at(cache.join("lyrics.sqlite"), lasting.join("lyrics.sqlite"));
        Self {
            sources,
            settings,
            sheets: Arc::new(sheets),
            network,
            held: Mutex::default(),
        }
    }

    /// Clears out sheets an older version of the app stored.
    pub async fn migrate(&self) {
        off(&self.sheets, Sheets::migrate).await.ok();
    }

    /// The lyrics of the song `query` asks about, from memory, the disk or the sources. `early`
    /// hears of a timed sheet that is there before the last source has answered.
    pub async fn lookup(
        self: &Arc<Self>,
        query: LyricsQuery,
        early: impl Fn(LyricsAnswer),
    ) -> Result<LyricsAnswer> {
        if query.title.is_empty() {
            anyhow::bail!("the track has no title");
        }
        let key = key(&query)?;
        let choice = self.settings.lyrics();
        if !choice.on {
            return Ok(LyricsAnswer::Missing);
        }
        let cached = self.found(&key).await;
        let sources: Vec<_> = self
            .sources
            .iter()
            .filter(|source| choice.asks(source.name()))
            .cloned()
            .collect();
        let enabled: Vec<&'static str> = sources.iter().map(|source| source.name()).collect();
        let asked = match self.network.reachable() {
            true => cached.pending(sources, &query, &enabled),
            false => Vec::new(),
        };
        let usable = cached.usable(&query, &enabled);
        if asked.is_empty() {
            if !usable && !self.network.reachable() {
                anyhow::bail!("the lyrics service could not be reached");
            }
            return Ok(choice.answer(&query, cached.held(&enabled, &[])));
        }
        if usable {
            early(choice.answer(&query, cached.held(&enabled, &[])));
        }
        let mut stage = self.join(key, query, choice, cached, enabled, asked);
        loop {
            let now = stage.borrow_and_update().clone();
            match now {
                Stage::Asking => {}
                Stage::Early(answer) => early(answer),
                Stage::Done(answer) => return answer.map_err(anyhow::Error::msg),
            }
            if stage.changed().await.is_err() {
                anyhow::bail!("the lookup was cut short");
            }
        }
    }

    /// Looks the lyrics up for later unless they are in memory.
    pub async fn ahead(self: &Arc<Self>, query: LyricsQuery) {
        let known =
            key(&query).is_ok_and(|key| self.held().recent.iter().any(|(held, _)| *held == key));
        if !known && let Err(error) = self.lookup(query, |_| {}).await {
            log::info!("lyrics: nothing ahead: {error:#}");
        }
    }

    /// Stores the lyrics of a downloaded song so that they last as long as it does.
    pub async fn keep(self: &Arc<Self>, query: LyricsQuery) -> Result<()> {
        let key = key(&query)?;
        self.lookup(query, |_| {}).await?;
        let found = self.found(&key).await;
        if found.hits.is_empty() {
            return Ok(());
        }
        off(&self.sheets, move |sheets| sheets.save(&key, &found, true)).await
    }

    /// Lets go of what [`Self::keep`] stored for `tracks` of the account `slug`.
    pub async fn release(&self, slug: &str, tracks: &[String]) {
        let keys: Vec<String> = tracks.iter().map(|id| place(slug, id)).collect();
        off(&self.sheets, move |sheets| sheets.release(&keys))
            .await
            .ok();
    }

    /// Lets go of everything [`Self::keep`] stored.
    pub async fn release_all(&self) {
        off(&self.sheets, Sheets::release_all).await.ok();
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is known about the song under `key`, which is nothing on its first lookup.
    async fn found(&self, key: &str) -> Found {
        {
            let mut held = self.held();
            if let Some(at) = held.recent.iter().position(|(held, _)| held == key)
                && let Some(entry) = held.recent.remove(at)
            {
                let found = entry.1.clone();
                held.recent.push_front(entry);
                return found;
            }
        }
        let known: Vec<&'static str> = self.sources.iter().map(|source| source.name()).collect();
        let place = key.to_owned();
        let stored = off(&self.sheets, move |sheets| sheets.get(&place, &known))
            .await
            .ok()
            .flatten();
        if let Some(found) = &stored {
            self.remember(key, found.clone());
        }
        stored.unwrap_or_default()
    }

    fn remember(&self, key: &str, found: Found) {
        let mut held = self.held();
        held.recent.retain(|(held, _)| held != key);
        held.recent.push_front((key.to_owned(), found));
        held.recent.truncate(RECENT);
    }

    /// Follows the lookup under way for `key`, or starts one. A lookup that ranks by other settings
    /// or that broke off is not followed.
    fn join(
        self: &Arc<Self>,
        key: String,
        query: LyricsQuery,
        choice: LyricsChoice,
        cached: Found,
        enabled: Vec<&'static str>,
        asked: Vec<Arc<dyn LyricsProvider>>,
    ) -> watch::Receiver<Stage> {
        let mut held = self.held();
        if let Some((by, stage)) = held.asking.get(&key)
            && *by == choice
            && stage.has_changed().is_ok()
        {
            return stage.clone();
        }
        let (stage, reader) = watch::channel(Stage::Asking);
        held.asking
            .insert(key.clone(), (choice.clone(), reader.clone()));
        let own = reader.clone();
        let this = self.clone();
        tokio::spawn(async move {
            let answer = this
                .ask(&key, query, choice, cached, enabled, asked, &stage)
                .await;
            let mut held = this.held();
            if held
                .asking
                .get(&key)
                .is_some_and(|(_, stage)| stage.same_channel(&own))
            {
                held.asking.remove(&key);
            }
            drop(held);
            stage.send_replace(Stage::Done(answer));
        });
        reader
    }

    /// Asks every source in `asked` at once. The first timed sheet is told right away and replaced
    /// once by the best one, as soon as no source left could beat that.
    #[allow(
        clippy::too_many_arguments,
        reason = "one caller, which has all of it at hand"
    )]
    async fn ask(
        &self,
        key: &str,
        query: LyricsQuery,
        choice: LyricsChoice,
        mut cached: Found,
        enabled: Vec<&'static str>,
        asked: Vec<Arc<dyn LyricsProvider>>,
        stage: &watch::Sender<Stage>,
    ) -> Result<LyricsAnswer, String> {
        let mut pending: Vec<&'static str> = asked.iter().map(|source| source.name()).collect();
        let mut hits = cached.held(&enabled, &pending);
        let (sender, mut incoming) = tokio::sync::mpsc::unbounded_channel();
        let worker = tokio::spawn(gather(asked, query.clone(), sender));
        let deadline = tokio::time::Instant::now() + PATIENCE;
        let mut replied = Vec::new();
        let (mut shown, mut settled) = (false, false);
        loop {
            let Ok(reply) = tokio::time::timeout_at(deadline, incoming.recv()).await else {
                log::warn!("lyrics: {} took too long", pending.join(", "));
                break;
            };
            let Some((from, found)) = reply else { break };
            pending.retain(|waiting| Some(*waiting) != from);
            replied.extend(from);
            hits.extend(found);
            if settled {
                continue;
            }
            let ranked = choice.rank(&query, hits.clone());
            let Some(best) = ranked.first().filter(|hit| hit.lyrics.synced()) else {
                continue;
            };
            settled = !awaits_better(&query, best, &pending, &choice.sources, choice.worded_first);
            if settled || !shown {
                shown = true;
                stage.send_replace(Stage::Early(choice.found(&ranked)));
            }
        }
        // Closing the channel stops the sources still at work.
        drop(incoming);
        let mut answered = worker.await.ok().and_then(Result::ok).unwrap_or_default();
        answered.retain(|name| replied.contains(name));
        if answered.is_empty() && !cached.usable(&query, &enabled) {
            return Err("no lyrics service could be reached".to_owned());
        }
        cached.learn(&hits, &answered);
        self.remember(key, cached.clone());
        let answer = choice.answer(&query, cached.held(&enabled, &[]));
        if !cached.hits.is_empty() {
            let key = key.to_owned();
            off(&self.sheets, move |sheets| {
                sheets.save(&key, &cached, false)
            })
            .await
            .ok();
        }
        Ok(answer)
    }
}

impl LyricsChoice {
    fn asks(&self, source: &str) -> bool {
        self.sources.iter().any(|name| name == source)
    }

    /// Ranks as the desktop app does. Word times or line times beat none, and among equals the
    /// source earlier in the order wins.
    fn rank(&self, query: &LyricsQuery, hits: Vec<LyricsHit>) -> Vec<LyricsHit> {
        let mut romanizer = Romanizer::new(self.reading.scripts);
        ordered_with_romanizer(
            query,
            hits,
            &self.sources,
            self.worded_first,
            &mut romanizer,
        )
    }

    fn answer(&self, query: &LyricsQuery, hits: Vec<LyricsHit>) -> LyricsAnswer {
        let instrumental = lyrics::instrumental(query, &hits);
        let ranked = self.rank(query, hits);
        match ranked.is_empty() {
            false => self.found(&ranked),
            true if instrumental => LyricsAnswer::Instrumental,
            true => LyricsAnswer::Missing,
        }
    }

    /// The first sheet of each source in `ranked`, which holds at least one.
    fn found(&self, ranked: &[LyricsHit]) -> LyricsAnswer {
        let mut seen: Vec<&'static str> = Vec::new();
        let mut firsts = ranked.iter().filter(|hit| {
            let fresh = !seen.contains(&hit.source);
            seen.push(hit.source);
            fresh
        });
        let sheet = |hit: &LyricsHit| self.shown(sheet(hit, self.reading));
        let Some(best) = firsts.next().map(sheet) else {
            return LyricsAnswer::Missing;
        };
        let worded = best.lines.iter().any(|line| !line.words.is_empty());
        let timing = if worded {
            "words"
        } else if best.synced {
            "lines"
        } else {
            "none"
        };
        log::info!("lyrics: {} answered, timed by {timing}", best.source);
        LyricsAnswer::Found {
            lyrics: best,
            others: firsts.map(sheet).collect(),
        }
    }

    /// Takes the times of the words away where none is to light up by itself. The end of the last one
    /// stays as the end of its line.
    fn shown(&self, mut sheet: Lyrics) -> Lyrics {
        if self.karaoke {
            return sheet;
        }
        let whole = |words: &mut Vec<LyricsWord>, end: &mut Option<u64>| {
            if let Some(last) = words.last() {
                *end = Some(last.end_ms);
            }
            words.clear();
        };
        let still = |under: &mut Option<LyricsText>| {
            if let Some(under) = under {
                under.words.clear();
            }
        };
        for line in &mut sheet.lines {
            whole(&mut line.words, &mut line.end_ms);
            still(&mut line.under);
            for lane in &mut line.backing {
                whole(&mut lane.words, &mut lane.end_ms);
                still(&mut lane.under);
            }
        }
        sheet
    }
}

#[uniffi::export]
impl Sonora {
    /// Looks up the lyrics of a track the core handed out. `early` hears of a timed sheet that is
    /// there while better ones may still come. The answer holds every source's.
    pub async fn lyrics(
        &self,
        provider: String,
        track_id: String,
        early: Arc<dyn LyricsListener>,
    ) -> Result<LyricsAnswer, CoreError> {
        let query = self.lyrics_query(&provider, track_id)?;
        let lyricist = self.lyricist.clone();
        self.run(async move { lyricist.lookup(query, |answer| early.early(answer)).await })
            .await
    }

    /// Looks up the lyrics of the song that comes next, so that they are there when it starts.
    pub fn lyrics_ahead(&self) {
        let Some(next) = self
            .player
            .queue()
            .upcoming
            .into_iter()
            .next()
            .map(|queued| queued.track)
        else {
            return;
        };
        if let Ok(query) = self.lyrics_query(&next.provider, next.id) {
            let lyricist = self.lyricist.clone();
            self.runtime
                .spawn(async move { lyricist.ahead(query).await });
        }
    }
}

impl Sonora {
    fn lyrics_query(&self, provider: &str, track_id: String) -> Result<LyricsQuery> {
        let track = self
            .accounts
            .pooled(provider, std::slice::from_ref(&track_id))
            .pop();
        self.accounts.lyrics_query(
            provider,
            &track.ok_or_else(|| anyhow::anyhow!("the track is no longer known"))?,
        )
    }
}

/// What a song's lyrics are stored under.
fn place(slug: &str, track: &str) -> String {
    format!("{slug}:{track}:lyrics")
}

fn key(query: &LyricsQuery) -> Result<String> {
    let track = query
        .track
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("the track has no id"))?;
    Ok(place(track.provider, &track.id))
}

/// A sheet as the app takes it, its lines put together as `reading` says.
fn sheet(hit: &LyricsHit, reading: Reading) -> Lyrics {
    let credit = lyrics::credit(hit.source);
    let source = match credit {
        Some(credit) => credit.name,
        None if hit.source == "LrcLib" => "LRCLIB",
        None => hit.source,
    };
    let page = hit
        .attribution
        .as_ref()
        .map(|attribution| attribution.page.clone());
    let submitter = hit
        .attribution
        .as_ref()
        .and_then(|attribution| attribution.submitter.as_ref());
    let bare = Lyrics {
        source: source.to_owned(),
        link: page.or_else(|| credit.map(|credit| credit.url.to_owned())),
        submitter: submitter.map(|by| LyricsSubmitter {
            name: by.name.clone(),
            page: by.page.clone(),
        }),
        writers: hit.writers.clone(),
        synced: hit.lyrics.synced(),
        lines: Vec::new(),
    };
    match &hit.lyrics {
        music::Lyrics::Plain { text, romanized } => Lyrics {
            lines: reading
                .plain(text, romanized.as_ref())
                .map(|line| LyricsLine {
                    start_ms: 0,
                    end_ms: None,
                    text: line.main.text.to_owned(),
                    words: Vec::new(),
                    under: line.under.map(under),
                    backing: Vec::new(),
                    counter: false,
                })
                .collect(),
            ..bare
        },
        music::Lyrics::Synced { lines } => Lyrics {
            lines: lines
                .iter()
                .map(|line| {
                    let stacked = reading.line(line);
                    LyricsLine {
                        start_ms: line.start.as_millis() as u64,
                        end_ms: line.end.map(|end| end.as_millis() as u64),
                        text: stacked.main.text.to_owned(),
                        words: words(stacked.main),
                        under: stacked.under.map(under),
                        backing: line
                            .secondary
                            .iter()
                            .map(|lane| {
                                let stacked = reading.lane(lane);
                                LyricsLane {
                                    start_ms: lane.start.as_millis() as u64,
                                    end_ms: lane.end.map(|end| end.as_millis() as u64),
                                    text: stacked.main.text.to_owned(),
                                    words: words(stacked.main),
                                    under: stacked.under.map(under),
                                }
                            })
                            .collect(),
                        counter: !line.voice.lead(),
                    }
                })
                .collect(),
            ..bare
        },
    }
}

fn under(wording: Wording) -> LyricsText {
    LyricsText {
        text: wording.text.to_owned(),
        words: words(wording),
    }
}

fn words(wording: Wording) -> Vec<LyricsWord> {
    wording.words.iter().copied().flatten().map(word).collect()
}

fn word(word: &music::LyricsWord) -> LyricsWord {
    LyricsWord {
        start_ms: word.start.as_millis() as u64,
        end_ms: word.end.as_millis() as u64,
        text: word.text.clone(),
    }
}
