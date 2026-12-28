//! What the listener set: how songs sound and stream, where lyrics come from and which plays are
//! scrobbled. The names, the choices and the defaults are the desktop app's `state::settings`,
//! which lives in a crate the phone cannot use.
//!
//! The rest of the core reads the answers from [`Settings`], and the app reads and changes them
//! through the exports at the end.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use lyrics::romanize::{Reading, Scripts};
use music::equalizer::{Curve, Edit, EqualizerWriter, Preset, TONE_RANGE, Tone};
use music::features::{AiMarks, Keeps, Qualities, SkipSegments, Transcodes};
use music::{Ask, Codec, Encoding, Offer, Quality, Transcode, Tuning, credentials};
use scrobble::Threshold;
use serde::{Deserialize, Serialize};

use crate::keeper::{Writer, lenient};
use crate::player::Command;
use crate::session::Accounts;
use crate::{Sonora, apple};

/// Every lyrics source by the name its provider reports, in the order the desktop app prefers
/// them. Its first one, the lyrics in local files, has no use on the phone.
const LYRICS_SOURCES: [&str; 11] = [
    "Subsonic",
    "Jellyfin",
    "Plex",
    "Unison",
    "Apple Music",
    "Spotify",
    "YouTube Music",
    "LrcLib",
    "Kugou",
    "NetEase",
    "Genius",
];
/// How many of those start switched on, counted from the first.
const LYRICS_ON: usize = 8;
/// The smallest and the largest text of the lyrics, in percent, and how far one step goes.
const LYRICS_SCALE: (u32, u32) = (60, 200);
const LYRICS_STEP: u32 = 10;

/// How many bands the equalizer's curve has, one for each octave.
const BANDS: usize = 10;
/// The frequencies between which the equalizer's response is drawn, and at how many points.
const HEARD: (f64, f64) = (20., 20_000.);
const POINTS: usize = 160;
/// The sample rate the response is drawn at, the one phones play at.
const RATE: u32 = 48_000;

type Bands = [f64; BANDS];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Values {
    #[serde(deserialize_with = "lenient")]
    playback: Playback,
    /// How each service streams, by its slug without the number of an account.
    #[serde(deserialize_with = "lenient")]
    streams: BTreeMap<String, Streams>,
    #[serde(deserialize_with = "lenient")]
    equalizer: Equalizer,
    #[serde(deserialize_with = "lenient")]
    lyrics: Lyrics,
    #[serde(deserialize_with = "lenient")]
    scrobbling: Scrobbling,
    #[serde(deserialize_with = "lenient")]
    sessions: Sessions,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Playback {
    normalisation: bool,
    /// Whether one song runs into the next without a pause.
    gapless: bool,
    /// Whether sections of a song that listeners marked as no music are passed over.
    sponsorblock: bool,
    /// Whether songs made by AI are left out of the queue.
    skip_ai_music: bool,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            normalisation: false,
            gapless: true,
            sponsorblock: false,
            skip_ai_music: false,
        }
    }
}

/// How a service streams on each kind of network.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Streams {
    wifi: Stream,
    mobile: Stream,
}

/// What one stream is asked for, in the words the desktop app stores them by. A word nobody
/// knows reads as the default.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Stream {
    quality: String,
    format: Option<String>,
    bitrate: Option<u32>,
}

impl Default for Stream {
    fn default() -> Self {
        Self {
            quality: Quality::default().id().to_owned(),
            format: None,
            bitrate: None,
        }
    }
}

impl Default for Streams {
    /// Wi-Fi takes the desktop's default, the best there is. Mobile data takes the best level
    /// that is not lossless, since a lossless hour can cost more than a gigabyte.
    fn default() -> Self {
        Self {
            wifi: Stream::default(),
            mobile: Stream {
                quality: Quality::High.id().to_owned(),
                ..Stream::default()
            },
        }
    }
}

impl Stream {
    fn ask(&self) -> Ask {
        Ask {
            quality: Quality::from_id(&self.quality).unwrap_or_default(),
            transcode: Transcode {
                codec: self.format.as_deref().and_then(Codec::from_id),
                bitrate: self.bitrate,
            },
        }
    }

    fn of(ask: Ask) -> Self {
        Self {
            quality: ask.quality.id().to_owned(),
            format: ask.transcode.codec.map(|codec| codec.id().to_owned()),
            bitrate: ask.transcode.bitrate,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Equalizer {
    enabled: bool,
    limiter: bool,
    gains: Bands,
    /// The curve last drawn by hand, which picking a preset leaves here to return to.
    drawn: Option<Bands>,
    bass: f64,
    treble: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Lyrics {
    /// Whether lyrics show anywhere and are looked up at all.
    enabled: bool,
    /// The sources that are asked, by name.
    sources: BTreeSet<String>,
    /// Every known source, the preferred one first.
    priority: Vec<String>,
    prefer_word_synced: bool,
    /// Whether words light up as they are sung.
    karaoke: bool,
    /// Whether the lines around the sung one are out of focus.
    blur: bool,
    /// Whether lyrics without times scroll along with the song.
    scroll_plain: bool,
    romanized: bool,
    /// Whether the romanization is the main line, over the original text.
    romanized_first: bool,
    romanization: Romanization,
    /// How large the text is, in percent.
    scale: u32,
}

/// The writing systems whose lyrics get a reading in Latin letters.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Romanization {
    japanese: bool,
    chinese: bool,
    korean: bool,
    cyrillic: bool,
    greek: bool,
    arabic: bool,
    other: bool,
}

impl Default for Romanization {
    fn default() -> Self {
        Self {
            japanese: true,
            chinese: true,
            korean: true,
            cyrillic: false,
            greek: false,
            arabic: false,
            other: false,
        }
    }
}

impl Romanization {
    fn of(&mut self, system: WritingSystem) -> &mut bool {
        match system {
            WritingSystem::Japanese => &mut self.japanese,
            WritingSystem::Chinese => &mut self.chinese,
            WritingSystem::Korean => &mut self.korean,
            WritingSystem::Cyrillic => &mut self.cyrillic,
            WritingSystem::Greek => &mut self.greek,
            WritingSystem::Arabic => &mut self.arabic,
            WritingSystem::Other => &mut self.other,
        }
    }

    fn has(mut self, system: WritingSystem) -> bool {
        *self.of(system)
    }
}

impl Default for Lyrics {
    fn default() -> Self {
        Self {
            enabled: true,
            sources: LYRICS_SOURCES[..LYRICS_ON]
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            priority: ranked(&[]),
            prefer_word_synced: true,
            karaoke: true,
            blur: true,
            scroll_plain: true,
            romanized: true,
            romanized_first: false,
            romanization: Romanization::default(),
            scale: 100,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Scrobbling {
    /// Linked services, by id, that are switched off. Their link stays.
    off: BTreeSet<String>,
    /// Accounts, by slug, whose plays are kept from every linked service.
    skip_providers: BTreeSet<String>,
}

/// The server Sonora Sessions go through.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Sessions {
    official: bool,
    /// The listener's own server as they typed it, used while the official one is off.
    server: String,
}

impl Default for Sessions {
    fn default() -> Self {
        Self {
            official: true,
            server: String::new(),
        }
    }
}

/// Where lyrics are looked up and what is made of them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LyricsChoice {
    /// Whether they are looked up at all.
    pub on: bool,
    /// The names of the sources to ask, the preferred one first. No other source is asked.
    pub sources: Vec<String>,
    /// Whether lyrics timed word by word come before any others, whatever source has them.
    pub worded_first: bool,
    /// The writing systems that get a reading in Latin letters, and whether it comes first.
    pub reading: Reading,
    /// Whether the times of single words are of use.
    pub karaoke: bool,
}

/// The settings with the equalizer the engines listen through. It writes itself to its file after
/// every change.
pub(crate) struct Settings {
    held: Mutex<Held>,
    writer: Writer,
    /// Whether the phone is on mobile data or another network that is paid by the byte.
    metered: AtomicBool,
}

struct Held {
    values: Values,
    equalizer: EqualizerWriter,
}

impl Settings {
    /// Reads the settings kept in `file`. A missing or unreadable file gives the defaults.
    pub fn open(file: PathBuf) -> Self {
        let mut values: Values = std::fs::read(&file)
            .ok()
            .and_then(|bytes| {
                serde_json::from_slice(&bytes)
                    .inspect_err(|error| log::warn!("settings: the file is unreadable: {error}"))
                    .ok()
            })
            .unwrap_or_default();
        values.lyrics.priority = ranked(&values.lyrics.priority);
        let kept = &values.equalizer;
        let mut equalizer =
            EqualizerWriter::new(kept.enabled, kept.limiter, Curve::bands(&kept.gains));
        equalizer.set_tone(Tone::new(kept.bass, kept.treble), Edit::Replace);
        Self {
            held: Mutex::new(Held { values, equalizer }),
            writer: Writer::new(file),
            metered: AtomicBool::new(false),
        }
    }

    /// Defaults over a file no other test has.
    #[cfg(test)]
    pub fn for_test() -> Self {
        Self::open(
            std::env::temp_dir().join(format!("sonora-settings-{:x}.json", fastrand::u64(..))),
        )
    }

    #[cfg(test)]
    pub fn set_worded_lyrics_first(&self, on: bool) {
        self.change(|values| values.lyrics.prefer_word_synced = on);
    }

    #[cfg(test)]
    pub fn switch_lyrics(&self, on: bool) {
        self.change(|values| values.lyrics.enabled = on);
    }

    #[cfg(test)]
    pub fn switch_karaoke(&self, on: bool) {
        self.change(|values| values.lyrics.karaoke = on);
    }

    #[cfg(test)]
    pub fn lead_romanized(&self, on: bool) {
        self.change(|values| values.lyrics.romanized_first = on);
    }

    /// Gives a reading to `system` alone, or to none.
    #[cfg(test)]
    pub fn romanize(&self, system: Option<WritingSystem>) {
        self.change(|values| {
            values.lyrics.romanized = system.is_some();
            for other in WritingSystem::ALL {
                *values.lyrics.romanization.of(other) = Some(other) == system;
            }
        });
    }

    #[cfg(test)]
    pub fn settle(&self) {
        self.writer.settle();
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn read<T>(&self, read: impl FnOnce(&Values) -> T) -> T {
        read(&self.held().values)
    }

    /// Changes the settings and keeps them.
    fn change<T>(&self, change: impl FnOnce(&mut Values) -> T) -> T {
        let mut held = self.held();
        let answer = change(&mut held.values);
        self.keep(&held.values);
        answer
    }

    fn keep(&self, values: &Values) {
        let values = values.clone();
        self.writer
            .write(move || serde_json::to_vec_pretty(&values));
    }

    /// What an engine of the account `slug` plays with, on the network the phone is on.
    pub fn tuning(&self, slug: &str) -> Tuning {
        let kind = credentials::kind(slug);
        // Apple's players decide all of this by itself.
        if kind == apple::SLUG {
            return Tuning::default();
        }
        let mobile = self.metered.load(Ordering::Relaxed);
        self.read(|values| Tuning {
            normalisation: values.playback.normalisation,
            gapless: values.playback.gapless,
            ask: match values.streams.get(kind).cloned().unwrap_or_default() {
                Streams { mobile: stream, .. } if mobile => stream.ask(),
                Streams { wifi: stream, .. } => stream.ask(),
            },
        })
    }

    /// What a song that stays on the phone is fetched at, which is the choice for Wi-Fi on any
    /// network.
    pub fn lasting(&self, slug: &str) -> Ask {
        let kind = credentials::kind(slug);
        self.read(|values| {
            values
                .streams
                .get(kind)
                .cloned()
                .unwrap_or_default()
                .wifi
                .ask()
        })
    }

    /// Whether sections of a song that listeners marked as no music are passed over.
    pub fn skips_sections(&self) -> bool {
        self.read(|values| values.playback.sponsorblock)
    }

    pub fn set_skips_sections(&self, on: bool) {
        self.change(|values| values.playback.sponsorblock = on);
    }

    /// Whether songs made by AI are left out of the queue.
    pub fn blocks_ai(&self) -> bool {
        self.read(|values| values.playback.skip_ai_music)
    }

    pub fn set_blocks_ai(&self, on: bool) {
        self.change(|values| values.playback.skip_ai_music = on);
    }

    /// The equalizer as engines hear it. A change reaches them without a restart.
    pub fn equalizer(&self) -> music::Equalizer {
        self.held().equalizer.reader()
    }

    /// Says whether the network costs money by the byte. Answers whether that is news.
    pub fn meter(&self, metered: bool) -> bool {
        self.metered.swap(metered, Ordering::Relaxed) != metered
    }

    /// Where lyrics are looked up, for the lookup and its ranking.
    pub fn lyrics(&self) -> LyricsChoice {
        self.read(|Values { lyrics, .. }| LyricsChoice {
            on: lyrics.enabled,
            sources: lyrics
                .priority
                .iter()
                .filter(|name| lyrics.sources.contains(*name))
                .cloned()
                .collect(),
            worded_first: lyrics.prefer_word_synced,
            reading: Reading {
                scripts: match lyrics.romanized {
                    true => WritingSystem::ALL
                        .into_iter()
                        .filter(|&system| lyrics.romanization.has(system))
                        .map(Into::into)
                        .collect(),
                    false => Scripts::NONE,
                },
                romanized_first: lyrics.romanized_first,
            },
            karaoke: lyrics.karaoke,
        })
    }

    /// Whether listens go to the scrobbling service `id` once it is linked.
    pub fn scrobbling_on(&self, id: &str) -> bool {
        self.read(|values| !values.scrobbling.off.contains(id))
    }

    pub fn set_scrobbling_on(&self, id: &str, on: bool) {
        self.change(|values| mark(&mut values.scrobbling.off, id, !on));
    }

    /// Whether plays from the account `slug` go to the linked scrobbling services.
    pub fn scrobbles(&self, slug: &str) -> bool {
        self.read(|values| !values.scrobbling.skip_providers.contains(slug))
    }

    fn set_scrobbles(&self, slug: &str, on: bool) {
        self.change(|values| mark(&mut values.scrobbling.skip_providers, slug, !on));
    }

    /// The address sessions connect to: the listener's own server where they chose one, and the
    /// official one otherwise.
    pub fn session_server(&self) -> String {
        let own =
            self.read(|values| (!values.sessions.official).then(|| values.sessions.server.clone()));
        own.and_then(|typed| rooms::server::socket(&typed))
            .map_or_else(|| rooms::server::OFFICIAL.to_owned(), |url| url.to_string())
    }

    pub fn set_official_sessions(&self, on: bool) {
        self.change(|values| values.sessions.official = on);
    }

    pub fn set_session_server(&self, address: String) {
        self.change(|values| values.sessions.server = address);
    }

    /// How much of a song has to play before the play is scrobbled.
    pub fn threshold(&self) -> Threshold {
        Threshold::default()
    }

    /// Forgets what was set for an account that signed out.
    pub fn forget(&self, slug: &str) {
        self.change(|values| values.scrobbling.skip_providers.remove(slug));
    }

    pub fn set_stream(&self, kind: &str, network: StreamNetwork, ask: Ask) {
        self.change(|values| {
            let streams = values.streams.entry(kind.to_owned()).or_default();
            match network {
                StreamNetwork::Wifi => streams.wifi = Stream::of(ask),
                StreamNetwork::Mobile => streams.mobile = Stream::of(ask),
            }
        });
    }

    /// Changes the equalizer, and keeps it when `settled`. While a finger still moves the curve
    /// the change is only heard.
    fn equalize(&self, settled: bool, change: impl FnOnce(&mut Equalizer)) {
        let mut held = self.held();
        let Held { values, equalizer } = &mut *held;
        change(&mut values.equalizer);
        let edit = match settled {
            true => Edit::Replace,
            false => Edit::Glide,
        };
        let wanted = &values.equalizer;
        equalizer.set_curve(Curve::bands(&wanted.gains), edit);
        equalizer.set_tone(Tone::new(wanted.bass, wanted.treble), edit);
        equalizer.set_limiter(wanted.limiter);
        equalizer.set_enabled(wanted.enabled);
        if settled {
            self.keep(values);
        }
    }

    fn sound(&self) -> EqualizerSound {
        let held = self.held();
        let kept = &held.values.equalizer;
        let response = held.equalizer.played().response(RATE);
        let ratio = HEARD.1 / HEARD.0;
        EqualizerSound {
            on: kept.enabled,
            limiter: kept.limiter,
            preset: Preset::matching(held.equalizer.curve()).map(Into::into),
            drawn: kept.drawn.is_some(),
            gains: kept.gains.to_vec(),
            bass: kept.bass,
            treble: kept.treble,
            response: (0..POINTS)
                .map(|point| response.db(HEARD.0 * ratio.powf(point as f64 / (POINTS - 1) as f64)))
                .collect(),
        }
    }

    fn step_lyrics(&self, larger: bool) {
        self.change(|Values { lyrics, .. }| {
            let next = if larger {
                lyrics.scale + LYRICS_STEP
            } else {
                lyrics.scale.saturating_sub(LYRICS_STEP)
            };
            lyrics.scale = next.clamp(LYRICS_SCALE.0, LYRICS_SCALE.1);
        });
    }

    /// Moves a source that is on into `gap`, counted between the sources `shown` that are on.
    /// The others keep their place.
    fn place_lyrics(&self, name: &str, gap: usize, shown: impl Fn(&str) -> bool) {
        self.change(|Values { lyrics, .. }| {
            let slots: Vec<usize> = (0..lyrics.priority.len())
                .filter(|&at| {
                    lyrics.sources.contains(&lyrics.priority[at]) && shown(&lyrics.priority[at])
                })
                .collect();
            let mut order: Vec<String> = slots
                .iter()
                .map(|&at| lyrics.priority[at].clone())
                .collect();
            let Some(from) = order.iter().position(|held| held == name) else {
                return;
            };
            let moved = order.remove(from);
            let to = if gap > from { gap - 1 } else { gap };
            order.insert(to.min(order.len()), moved);
            for (at, name) in slots.into_iter().zip(order) {
                lyrics.priority[at] = name;
            }
        });
    }
}

/// Puts `name` into `set` or takes it out.
fn mark(set: &mut BTreeSet<String>, name: &str, on: bool) {
    match on {
        true => set.insert(name.to_owned()),
        false => set.remove(name),
    };
}

/// The lyrics sources in the order `kept`, with unknown names left out and a source it does not
/// name placed behind the one it follows by default.
fn ranked(kept: &[String]) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    for name in kept {
        if LYRICS_SOURCES.contains(&name.as_str()) && !order.contains(name) {
            order.push(name.clone());
        }
    }
    for (index, name) in LYRICS_SOURCES.iter().enumerate() {
        if order.iter().any(|held| held == name) {
            continue;
        }
        let before = LYRICS_SOURCES[..index].iter().rev();
        let after = before
            .into_iter()
            .find_map(|name| order.iter().position(|held| held == name));
        order.insert(after.map_or(order.len(), |at| at + 1), (*name).to_owned());
    }
    order
}

/// Every setting the app shows for the account on show, read at once. What that account has no use
/// for is missing.
#[derive(Clone, Debug, uniffi::Record)]
pub struct Preferences {
    /// What the account's service is called, or nothing while nobody is signed in.
    pub service: Option<String>,
    /// Whether songs are brought to one loudness. Nothing for a service whose own player decides.
    pub normalisation: Option<bool>,
    /// Whether one song runs into the next without a pause. Nothing for a service whose own player
    /// decides.
    pub gapless: Option<bool>,
    /// Whether SponsorBlock passes over sections that are no music. Nothing for a service without.
    pub sponsorblock: Option<bool>,
    /// Whether songs made by AI are left out of the queue. Nothing for a service that does not mark
    /// them.
    pub block_ai: Option<bool>,
    /// How the service streams. Nothing where there is nothing to say about it.
    pub stream: Option<StreamChoice>,
    /// Nothing for a service whose own player does not go through it.
    pub equalizer: Option<EqualizerSound>,
    /// Whether songs of the service can be kept once they played.
    pub keeps_played: bool,
    /// Whether plays from the account are scrobbled. Nothing while nobody is signed in.
    pub scrobbles: Option<bool>,
    pub lyrics: LyricsPreferences,
    pub sessions: SessionServer,
}

/// The server Sonora Sessions go through.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SessionServer {
    pub official: bool,
    /// The address of the listener's own, empty when none was saved.
    pub address: String,
}

/// How lyrics look and where they come from.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LyricsPreferences {
    /// Whether lyrics show anywhere and are looked up at all.
    pub on: bool,
    /// Whether words light up as they are sung.
    pub karaoke: bool,
    /// Whether the lines around the sung one are out of focus.
    pub blur: bool,
    /// Whether lyrics without times scroll along with the song.
    pub scroll_plain: bool,
    pub romanized: bool,
    /// Whether the romanization is the main line, over the original text.
    pub romanized_first: bool,
    /// Every writing system, and whether its lyrics get a reading in Latin letters.
    pub systems: Vec<RomanizedSystem>,
    /// How large the text is, in percent, and whether it can get any smaller or larger.
    pub scale: u32,
    pub smaller: bool,
    pub larger: bool,
    /// The lyrics sources, those that are on first and in the order they are preferred.
    pub sources: Vec<LyricsSource>,
    pub worded_first: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct RomanizedSystem {
    pub system: WritingSystem,
    pub on: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum WritingSystem {
    Japanese,
    Chinese,
    Korean,
    Cyrillic,
    Greek,
    Arabic,
    /// Every other one that is not Latin.
    Other,
}

impl WritingSystem {
    const ALL: [Self; 7] = [
        Self::Japanese,
        Self::Chinese,
        Self::Korean,
        Self::Cyrillic,
        Self::Greek,
        Self::Arabic,
        Self::Other,
    ];
}

impl From<WritingSystem> for music::WritingSystem {
    fn from(system: WritingSystem) -> Self {
        match system {
            WritingSystem::Japanese => Self::Japanese,
            WritingSystem::Chinese => Self::Chinese,
            WritingSystem::Korean => Self::Korean,
            WritingSystem::Cyrillic => Self::Cyrillic,
            WritingSystem::Greek => Self::Greek,
            WritingSystem::Arabic => Self::Arabic,
            WritingSystem::Other => Self::Other,
        }
    }
}

/// How a service streams, and what else it could.
#[derive(Clone, Debug, uniffi::Record)]
pub struct StreamChoice {
    /// The slug of the service, the same for each of its accounts.
    pub kind: String,
    pub service: String,
    /// The levels it streams at, the best first. A single one leaves no choice. Empty for a server of
    /// the listener's own.
    pub offers: Vec<StreamOffer>,
    /// Whether it converts songs on request, so a format and a highest bitrate can be asked for.
    pub converts: bool,
    pub wifi: StreamAsk,
    pub mobile: StreamAsk,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct StreamOffer {
    pub level: StreamLevel,
    /// What it streams as, such as `FLAC, up to 24-bit 192 kHz`.
    pub encoding: String,
}

/// What a stream is asked for.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct StreamAsk {
    pub level: StreamLevel,
    /// The format a server converts songs to, or nothing for the one they are in.
    pub format: Option<StreamFormat>,
    /// The highest bitrate a server may send, in kilobits a second.
    pub bitrate: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum StreamNetwork {
    Wifi,
    Mobile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum StreamLevel {
    HiRes,
    Lossless,
    High,
    Normal,
    Low,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum StreamFormat {
    Mp3,
    Opus,
    Aac,
}

/// The equalizer as its page shows it.
#[derive(Clone, Debug, uniffi::Record)]
pub struct EqualizerSound {
    pub on: bool,
    pub limiter: bool,
    /// The preset the curve is, or nothing when it was drawn by hand.
    pub preset: Option<EqualizerPreset>,
    /// Whether a curve drawn by hand is kept, which `play_drawn_curve` brings back.
    pub drawn: bool,
    /// The gain of each band in decibels, the lowest band first. A band is an octave wide and the
    /// first one is centred on 31.25 Hz.
    pub gains: Vec<f64>,
    pub bass: f64,
    pub treble: f64,
    /// What is heard, in decibels at even steps of pitch from 20 Hz to 20 kHz.
    pub response: Vec<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum EqualizerPreset {
    Flat,
    BassBoost,
    BassReducer,
    TrebleBoost,
    Vocal,
    Rock,
    Pop,
    Jazz,
    Classical,
    Electronic,
    Acoustic,
    Loudness,
}

/// A place lyrics are looked up.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LyricsSource {
    pub name: String,
    /// What it is called on screen.
    pub title: String,
    pub on: bool,
}

impl From<Quality> for StreamLevel {
    fn from(quality: Quality) -> Self {
        match quality {
            Quality::HiRes => Self::HiRes,
            Quality::Lossless => Self::Lossless,
            Quality::High => Self::High,
            Quality::Normal => Self::Normal,
            Quality::Low => Self::Low,
        }
    }
}

impl From<StreamLevel> for Quality {
    fn from(level: StreamLevel) -> Self {
        match level {
            StreamLevel::HiRes => Self::HiRes,
            StreamLevel::Lossless => Self::Lossless,
            StreamLevel::High => Self::High,
            StreamLevel::Normal => Self::Normal,
            StreamLevel::Low => Self::Low,
        }
    }
}

impl From<Codec> for StreamFormat {
    fn from(codec: Codec) -> Self {
        match codec {
            Codec::Mp3 => Self::Mp3,
            Codec::Opus => Self::Opus,
            Codec::Aac => Self::Aac,
        }
    }
}

impl From<StreamFormat> for Codec {
    fn from(format: StreamFormat) -> Self {
        match format {
            StreamFormat::Mp3 => Self::Mp3,
            StreamFormat::Opus => Self::Opus,
            StreamFormat::Aac => Self::Aac,
        }
    }
}

impl From<StreamAsk> for Ask {
    fn from(ask: StreamAsk) -> Self {
        Self {
            quality: ask.level.into(),
            transcode: Transcode {
                codec: ask.format.map(Into::into),
                bitrate: ask.bitrate,
            },
        }
    }
}

macro_rules! presets {
    ($($name:ident),+) => {
        impl From<Preset> for EqualizerPreset {
            fn from(preset: Preset) -> Self {
                match preset { $(Preset::$name => Self::$name),+ }
            }
        }
        impl From<EqualizerPreset> for Preset {
            fn from(preset: EqualizerPreset) -> Self {
                match preset { $(EqualizerPreset::$name => Self::$name),+ }
            }
        }
    };
}

presets!(
    Flat,
    BassBoost,
    BassReducer,
    TrebleBoost,
    Vocal,
    Rock,
    Pop,
    Jazz,
    Classical,
    Electronic,
    Acoustic,
    Loudness
);

/// The gains of a list from the app, with a band it leaves out flat.
fn bands(gains: &[f64]) -> Bands {
    std::array::from_fn(|band| {
        gains
            .get(band)
            .copied()
            .filter(|gain| gain.is_finite())
            .unwrap_or(0.)
    })
}

/// The gain of each band of a preset, which is made of the same bands as a drawn curve.
fn gains(preset: Preset) -> Bands {
    let gains: Vec<f64> = preset
        .curve()
        .filters()
        .iter()
        .map(|band| band.gain())
        .collect();
    bands(&gains)
}

/// What a service streams at one of its levels, in the desktop app's words.
fn encoding(offer: &Offer) -> String {
    let up_to = if offer.up_to { "up to " } else { "" };
    let lossy = |codec: &str, kbps: u32| format!("{codec}, {up_to}{kbps} kbps");
    match offer.encoding {
        Encoding::Flac { depth, rate } => {
            let khz = match rate % 1000 {
                0 => (rate / 1000).to_string(),
                _ => format!("{:.1}", f64::from(rate) / 1000.),
            };
            format!("FLAC, {up_to}{depth}-bit {khz} kHz")
        }
        Encoding::Aac { kbps } => lossy("AAC", kbps),
        Encoding::Vorbis { kbps } => lossy("Ogg Vorbis", kbps),
        Encoding::Mp3 { kbps } => lossy("MP3", kbps),
        Encoding::Opus { kbps } => lossy("Opus", kbps),
        Encoding::Alac { depth } => format!("ALAC, {up_to}{depth}-bit"),
        Encoding::Pcm { depth } => format!("PCM, {up_to}{depth}-bit"),
        Encoding::Other => String::new(),
    }
}

/// Whether the songs of the service `kind` play through the app's own engine, which everything about
/// their sound acts on. Apple's players take none of it.
fn shapes(kind: &str) -> bool {
    kind != apple::SLUG
}

/// How the account `slug` streams, by the desktop app's rule: nothing for a service that names no
/// level and converts nothing.
fn stream(accounts: &Accounts, slug: &str) -> Option<StreamChoice> {
    let kind = credentials::kind(slug);
    if !shapes(kind) {
        return None;
    }
    let signed = accounts.signed(slug).ok()?;
    // A service with a second engine serves other levels through it.
    let levels = signed
        .playback
        .qualities()
        .or_else(|| signed.features.get::<Qualities>().map(|levels| levels.0));
    let mut offers = levels.unwrap_or(&[]).to_vec();
    let converts = signed.features.has::<Transcodes>();
    if offers.is_empty() && !converts {
        return None;
    }
    offers.sort_by_key(|offer| std::cmp::Reverse(offer.quality));
    let shown = |stream: &Stream| {
        let Ask { quality, transcode } = stream.ask();
        StreamAsk {
            level: quality.within(&offers).into(),
            format: transcode.codec.map(Into::into),
            bitrate: transcode.bitrate,
        }
    };
    let kept = accounts
        .settings
        .read(|values| values.streams.get(kind).cloned())
        .unwrap_or_default();
    Some(StreamChoice {
        wifi: shown(&kept.wifi),
        mobile: shown(&kept.mobile),
        kind: kind.to_owned(),
        service: signed.account.service.clone(),
        offers: offers
            .iter()
            .map(|offer| StreamOffer {
                level: offer.quality.into(),
                encoding: encoding(offer),
            })
            .collect(),
        converts,
    })
}

/// What a lyrics source is called on screen, where that is not its own name.
fn source_title(name: &str) -> &str {
    match name {
        "Apple Music" => "lrc.red",
        "LrcLib" => "LRCLIB",
        _ => name,
    }
}

/// The settings as the account on show has them. The conditions are those of the desktop app's
/// settings pages.
pub(crate) fn preferences(accounts: &Accounts) -> Preferences {
    let settings = &accounts.settings;
    let shown = accounts.shown().filter(|slug| accounts.has(slug));
    let signed = shown.as_deref().and_then(|slug| accounts.signed(slug).ok());
    let has = |has: fn(&music::Features) -> bool| {
        signed.as_ref().is_some_and(|signed| has(&signed.features))
    };
    let shapes = shown
        .as_deref()
        .is_none_or(|slug| shapes(credentials::kind(slug)));
    let playback = settings.read(|values| values.playback.clone());
    Preferences {
        service: signed.as_ref().map(|signed| signed.account.service.clone()),
        normalisation: shapes.then_some(playback.normalisation),
        gapless: shapes.then_some(playback.gapless),
        sponsorblock: has(|features| features.has::<dyn SkipSegments>())
            .then_some(playback.sponsorblock),
        block_ai: has(|features| features.has::<dyn AiMarks>()).then_some(playback.skip_ai_music),
        stream: shown.as_deref().and_then(|slug| stream(accounts, slug)),
        equalizer: shapes.then(|| settings.sound()),
        keeps_played: shapes && has(|features| features.has::<Keeps>()),
        scrobbles: signed
            .as_ref()
            .map(|signed| settings.scrobbles(&signed.account.slug)),
        lyrics: lyrics_preferences(accounts),
        sessions: settings.read(|values| SessionServer {
            official: values.sessions.official,
            address: values.sessions.server.clone(),
        }),
    }
}

fn lyrics_preferences(accounts: &Accounts) -> LyricsPreferences {
    accounts.settings.read(|Values { lyrics, .. }| {
        let source = |name: &String| LyricsSource {
            name: name.clone(),
            title: source_title(name).to_owned(),
            on: lyrics.sources.contains(name),
        };
        let mut sources: Vec<LyricsSource> = lyrics
            .priority
            .iter()
            .filter(|name| askable(accounts, name))
            .map(source)
            .collect();
        sources.sort_by_key(|source| !source.on);
        let (least, most) = LYRICS_SCALE;
        let scale = lyrics.scale.clamp(least, most);
        LyricsPreferences {
            on: lyrics.enabled,
            karaoke: lyrics.karaoke,
            blur: lyrics.blur,
            scroll_plain: lyrics.scroll_plain,
            romanized: lyrics.romanized,
            romanized_first: lyrics.romanized_first,
            systems: WritingSystem::ALL
                .map(|system| RomanizedSystem {
                    system,
                    on: lyrics.romanization.has(system),
                })
                .to_vec(),
            scale,
            smaller: scale > least,
            larger: scale < most,
            sources,
            worded_first: lyrics.prefer_word_synced,
        }
    })
}

/// Whether the phone can ask the lyrics source `name` at all. Spotify's needs a Spotify account,
/// which a build without that provider cannot have.
fn askable(accounts: &Accounts, name: &str) -> bool {
    name != "Spotify" || accounts.provider("spotify").is_ok()
}

impl Sonora {
    /// Streams the next song as the listener chose for a network that is paid by the byte, or for
    /// one that is not.
    pub(crate) fn meter(&self, metered: bool) {
        if self.accounts.settings.meter(metered) {
            log::info!(
                "settings: streaming as on {}",
                if metered { "mobile data" } else { "wi-fi" }
            );
            self.player.send(Command::Retune { reload: false });
        }
    }
}

#[uniffi::export]
impl Sonora {
    /// Every setting as it stands for the account on show. What depends on its service is there once it
    /// is signed in.
    pub fn preferences(&self) -> Preferences {
        preferences(&self.accounts)
    }

    /// The part of [`Self::preferences`] the lyrics view follows.
    pub fn lyrics_preferences(&self) -> LyricsPreferences {
        lyrics_preferences(&self.accounts)
    }

    pub fn set_normalisation(&self, on: bool) {
        self.accounts
            .settings
            .change(|values| values.playback.normalisation = on);
        self.player.send(Command::Retune { reload: false });
    }

    pub fn set_gapless(&self, on: bool) {
        self.accounts
            .settings
            .change(|values| values.playback.gapless = on);
        self.player.send(Command::Retune { reload: false });
    }

    /// Switches SponsorBlock, which passes over sections that are no music.
    pub fn set_sponsorblock(&self, on: bool) {
        self.accounts.settings.set_skips_sections(on);
        self.player.send(Command::Retune { reload: false });
    }

    /// Leaves songs made by AI out of the queue. One the listener starts still plays.
    pub fn set_block_ai(&self, on: bool) {
        self.accounts.settings.set_blocks_ai(on);
        self.player.send(Command::Retune { reload: false });
    }

    /// Changes how a service streams on one kind of network. The playing song loads again where
    /// it is when that changes it.
    pub fn set_stream(&self, kind: String, network: StreamNetwork, ask: StreamAsk) {
        self.accounts
            .settings
            .set_stream(&kind, network, ask.into());
        self.player.send(Command::Retune { reload: true });
    }

    pub fn set_equalizer(&self, on: bool) {
        self.accounts
            .settings
            .equalize(true, |equalizer| equalizer.enabled = on);
    }

    /// Turns peaks over full scale down while the equalizer is on, so a boost does not clip.
    pub fn set_limiter(&self, on: bool) {
        self.accounts
            .settings
            .equalize(true, |equalizer| equalizer.limiter = on);
    }

    /// Plays a preset and turns the equalizer on.
    pub fn play_preset(&self, preset: EqualizerPreset) {
        self.accounts.settings.equalize(true, |equalizer| {
            equalizer.gains = gains(preset.into());
            equalizer.enabled = true;
        });
    }

    /// Plays the curve last drawn by hand and turns the equalizer on.
    pub fn play_drawn_curve(&self) {
        self.accounts.settings.equalize(true, |equalizer| {
            equalizer.gains = equalizer.drawn.unwrap_or(equalizer.gains);
            equalizer.enabled = true;
        });
    }

    /// Takes the gains of a curve drawn by hand, one for each band. Those of a finger that still
    /// moves are heard at once and kept when it lifts, with `settled`.
    pub fn draw_curve(&self, gains: Vec<f64>, settled: bool) {
        self.accounts.settings.equalize(settled, |equalizer| {
            equalizer.gains = bands(&gains);
            equalizer.drawn = Some(equalizer.gains);
        });
    }

    /// Lays bass and treble over the curve, in decibels, and turns the equalizer on.
    pub fn set_tone(&self, bass: f64, treble: f64, settled: bool) {
        let tone = Tone::new(bass, treble);
        self.accounts.settings.equalize(settled, |equalizer| {
            (equalizer.bass, equalizer.treble) = (tone.bass(), tone.treble());
            equalizer.enabled = true;
        });
    }

    /// The most decibels bass and treble go up or down.
    pub fn tone_reach(&self) -> f64 {
        *TONE_RANGE.end()
    }

    pub fn set_lyrics_source(&self, name: String, on: bool) {
        self.accounts
            .settings
            .change(|values| mark(&mut values.lyrics.sources, &name, on));
    }

    /// Moves a lyrics source that is on to the gap before the one at `gap` of those that are on.
    pub fn move_lyrics_source(&self, name: String, gap: u32) {
        self.accounts
            .settings
            .place_lyrics(&name, gap as usize, |name| askable(&self.accounts, name));
    }

    pub fn set_worded_lyrics_first(&self, on: bool) {
        self.accounts
            .settings
            .change(|values| values.lyrics.prefer_word_synced = on);
    }

    /// Shows lyrics and looks them up, or does neither.
    pub fn set_lyrics(&self, on: bool) {
        self.accounts
            .settings
            .change(|values| values.lyrics.enabled = on);
    }

    pub fn set_karaoke(&self, on: bool) {
        self.accounts
            .settings
            .change(|values| values.lyrics.karaoke = on);
    }

    pub fn set_blur_lyrics(&self, on: bool) {
        self.accounts
            .settings
            .change(|values| values.lyrics.blur = on);
    }

    pub fn set_scroll_plain_lyrics(&self, on: bool) {
        self.accounts
            .settings
            .change(|values| values.lyrics.scroll_plain = on);
    }

    pub fn set_romanized_lyrics(&self, on: bool) {
        self.accounts
            .settings
            .change(|values| values.lyrics.romanized = on);
    }

    /// Makes the romanization the main line, over the original text, or puts it back beneath.
    pub fn set_romanized_first(&self, on: bool) {
        self.accounts
            .settings
            .change(|values| values.lyrics.romanized_first = on);
    }

    pub fn set_romanized_system(&self, system: WritingSystem, on: bool) {
        self.accounts
            .settings
            .change(|values| *values.lyrics.romanization.of(system) = on);
    }

    /// Makes the text of the lyrics one step larger or smaller, as far as it goes.
    pub fn step_lyrics_scale(&self, larger: bool) {
        self.accounts.settings.step_lyrics(larger);
    }

    /// Whether plays from the account `slug` go to the linked scrobbling services.
    pub fn scrobbles(&self, slug: String) -> bool {
        self.accounts.settings.scrobbles(&slug)
    }

    pub fn set_scrobbles(&self, slug: String, on: bool) {
        self.accounts.settings.set_scrobbles(&slug, on);
    }
}

#[cfg(test)]
mod tests;
