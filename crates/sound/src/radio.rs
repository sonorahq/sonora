//! Internet radio: a stream that never ends, from an address the listener typed or a server
//! listed.
//!
//! A station's address answers with the audio itself or with a short `.pls` or `.m3u` file that
//! names it. The audio is pulled into an ordinary [`Stream`], with a preroll short enough that a
//! station that sends no faster than it plays still starts within a second or two. The stream
//! keeps only its last few megabytes, so a station plays for as long as it is listened to.
//!
//! A station is asked for the ICY metadata Icecast and Shoutcast servers weave into the audio,
//! which names what it plays now. Those blocks are cut out before the decoder reads, and their
//! title is published as it changes.

use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use reqwest::header::CONTENT_TYPE;
use reqwest::{Response, Url};
use tokio::sync::watch;

use crate::aac::Aac;
use crate::decode::{Decoded, Media};
use crate::stream::{Body, Stream};

/// How much of a station's stream has to arrive before it plays. A station sends audio about as
/// fast as it is heard, so the preroll of a whole track would hold it silent for seconds.
const PREROLL: usize = 32 * 1024;
/// How much of a station's stream is kept, the latest of it. Minutes of audio at any bitrate a
/// station sends, so a pause picks up where it left off unless it lasted longer than that, and
/// then from the oldest audio still kept.
const WINDOW: usize = 8 * 1024 * 1024;
/// The most of a `.pls` or `.m3u` file that is read for the stream it names. Such a file is a
/// few lines long.
const LISTING_LIMIT: usize = 64 * 1024;
/// How many listings may point at further listings before the address is given up on.
const HOPS: usize = 3;
/// How long the station has to answer before tuning in fails.
const CONNECT: Duration = Duration::from_secs(10);
/// How long tuning in may take as a whole, from the first request to the end of the preroll.
const TUNE: Duration = Duration::from_secs(30);
/// How long a station may send nothing before its stream counts as lost, which tunes in again.
const SILENT: Duration = Duration::from_secs(20);
/// The header that asks a station to weave what it plays into the audio, and the one that says
/// how many bytes of audio come between two such notes.
const ICY_ASK: &str = "Icy-MetaData";
const ICY_EVERY: &str = "icy-metaint";

/// The client every station is reached through. A station is somebody else's server, so it is
/// sent no credentials and no cookies.
static HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(CONNECT)
        .read_timeout(SILENT)
        .user_agent(concat!("Sonora/", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_default()
});

/// A station tuned in to: its stream as it arrives, the media type it was labelled with, and
/// what it says it plays now.
#[derive(Clone)]
pub struct Tuned {
    stream: Stream<Icy>,
    kind: Option<String>,
    titles: watch::Receiver<Option<String>>,
}

/// The ICY notes a station weaves into its audio, cut out as the audio arrives so the decoder
/// never reads them. A station that sends none passes through untouched.
pub struct Icy {
    /// How many bytes of audio come between two notes, or `None` for a station that sends none.
    every: Option<usize>,
    at: Woven,
    titles: watch::Sender<Option<String>>,
}

/// Where in the woven stream the next byte falls.
enum Woven {
    /// Audio, with this many bytes left before the next note.
    Audio(usize),
    /// The byte that gives the next note's length.
    Length,
    /// A note, with this many bytes of it still to come after those held.
    Note(usize, Vec<u8>),
}

/// Opens the station at `address`, follows any listing that names its stream, and waits for the
/// short preroll. The stream then keeps arriving until the station or the connection ends.
pub async fn tune(address: &str) -> Result<Tuned> {
    tokio::time::timeout(TUNE, tune_in(address))
        .await
        .context("the radio station did not start in time")?
}

async fn tune_in(address: &str) -> Result<Tuned> {
    let mut address = Url::parse(address.trim()).context("the station address is no url")?;
    for _ in 0..=HOPS {
        let response = open(&address).await?;
        if !lists_streams(&response) {
            let kind = media_type(&response);
            let every = response
                .headers()
                .get(ICY_EVERY)
                .and_then(|every| every.to_str().ok()?.trim().parse::<usize>().ok())
                .filter(|every| *every > 0);
            let (sender, titles) = watch::channel(None);
            let icy = Icy {
                every,
                at: Woven::Audio(every.unwrap_or_default()),
                titles: sender,
            };
            let mut stream = Stream::pulling(response, None, icy);
            stream.wait_for(PREROLL).await?;
            return Ok(Tuned {
                stream,
                kind,
                titles,
            });
        }
        let listing = response.url().clone();
        let listed = read_listing(response).await?;
        // HLS hands out short segments to fetch in turn, which this stream cannot follow
        if listed.contains("#EXT-X-") {
            bail!("the station streams HLS, which Sonora cannot play yet");
        }
        address =
            first_stream(&listed, &listing).context("the station's playlist names no stream")?;
    }
    bail!("the station's playlists point at each other")
}

/// The tuned station's audio as a raw byte stream, with any ICY notes already cut out.
pub struct AudioStream {
    reader: crate::stream::Reader<Icy>,
    kind: Option<String>,
}

impl AudioStream {
    /// The media type the station labelled its stream with, when it sent one.
    pub fn media_type(&self) -> Option<&str> {
        self.kind.as_deref()
    }
}

impl std::io::Read for AudioStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        std::io::Read::read(&mut self.reader, buf)
    }
}

impl Tuned {
    /// A byte stream of the audio the station sends, from the oldest bytes it keeps, so a
    /// browser or another player can read the station without ICY metadata in the audio.
    pub fn audio(&self) -> AudioStream {
        AudioStream {
            reader: self.stream.reader(),
            kind: self.kind.clone(),
        }
    }

    /// A decoder over the stream from the oldest audio it keeps. It cannot seek, since what it
    /// would seek into has not been broadcast yet.
    pub fn decode(&self) -> Result<Decoded> {
        let mut builder = rodio::Decoder::builder()
            .with_symphonia_decoder::<Aac>()
            .with_data(Media::new(self.stream.reader()))
            .with_seekable(false);
        if let Some(kind) = self.kind.as_deref() {
            builder = builder.with_mime_type(kind);
        }
        let decoder = builder.build().context("cannot decode the station")?;
        Ok(Decoded::new(decoder))
    }

    /// What the station says it plays now, as it changes. It holds `None` until the station
    /// names something, and for one that never does.
    pub fn titles(&self) -> watch::Receiver<Option<String>> {
        self.titles.clone()
    }
}

impl Body for Icy {
    fn window(&self) -> Option<usize> {
        Some(WINDOW)
    }

    fn feed(&mut self, chunk: &[u8], out: &mut Vec<u8>) {
        let Some(every) = self.every else {
            out.extend_from_slice(chunk);
            return;
        };
        let mut rest = chunk;
        while !rest.is_empty() {
            match &mut self.at {
                Woven::Audio(left) => {
                    let taken = (*left).min(rest.len());
                    out.extend_from_slice(&rest[..taken]);
                    rest = &rest[taken..];
                    *left -= taken;
                    if *left == 0 {
                        self.at = Woven::Length;
                    }
                }
                Woven::Length => {
                    let length = usize::from(rest[0]) * 16;
                    rest = &rest[1..];
                    self.at = match length {
                        0 => Woven::Audio(every),
                        length => Woven::Note(length, Vec::with_capacity(length)),
                    };
                }
                Woven::Note(left, held) => {
                    let taken = (*left).min(rest.len());
                    held.extend_from_slice(&rest[..taken]);
                    rest = &rest[taken..];
                    *left -= taken;
                    if *left == 0 {
                        let title = stream_title(held);
                        self.titles.send_if_modified(|now| {
                            let changed = *now != title;
                            *now = title;
                            changed
                        });
                        self.at = Woven::Audio(every);
                    }
                }
            }
        }
    }
}

/// The `StreamTitle` an ICY note names, trimmed, or `None` when it names none or an empty one.
/// The value runs to the `';` that closes it, since a title may hold an apostrophe of its own.
fn stream_title(note: &[u8]) -> Option<String> {
    let note = text(note);
    let start = note.find("StreamTitle='")? + "StreamTitle='".len();
    let value = &note[start..];
    let value = match value.find("';") {
        Some(end) => &value[..end],
        None => value.trim_end_matches('\''),
    };
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// A note's bytes as text: UTF-8 where they are, else Latin-1, which older servers send.
fn text(note: &[u8]) -> String {
    let note = note.split(|byte| *byte == 0).next().unwrap_or_default();
    match std::str::from_utf8(note) {
        Ok(text) => text.to_owned(),
        Err(_) => note.iter().map(|byte| char::from(*byte)).collect(),
    }
}

/// Sends the request for `address` and answers once the headers are in. A failure leaves the
/// address out of the error, since it can carry a listener's token.
async fn open(address: &Url) -> Result<Response> {
    HTTP.get(address.clone())
        .header(ICY_ASK, "1")
        .send()
        .await
        .map_err(reqwest::Error::without_url)
        .context("cannot reach the radio station")?
        .error_for_status()
        .map_err(reqwest::Error::without_url)
        .context("the radio station refused the stream")
}

/// The text of a `.pls` or `.m3u` file, up to [`LISTING_LIMIT`].
async fn read_listing(mut response: Response) -> Result<String> {
    let mut listed = Vec::new();
    while listed.len() < LISTING_LIMIT
        && let Some(chunk) = response
            .chunk()
            .await
            .map_err(reqwest::Error::without_url)
            .context("cannot read the radio station's playlist")?
    {
        let room = LISTING_LIMIT - listed.len();
        listed.extend_from_slice(&chunk[..chunk.len().min(room)]);
    }
    Ok(String::from_utf8_lossy(&listed).into_owned())
}

/// The media type the response labels its body with, lowercased and without parameters.
fn media_type(response: &Response) -> Option<String> {
    let kind = response.headers().get(CONTENT_TYPE)?.to_str().ok()?;
    let kind = kind.split(';').next()?.trim().to_ascii_lowercase();
    (!kind.is_empty()).then_some(kind)
}

/// Whether a station's address answered with a `.pls` or `.m3u` file that names its stream,
/// rather than with the audio. A file labelled as something other than audio is judged by the
/// extension of its address.
fn lists_streams(response: &Response) -> bool {
    let kind = media_type(response).unwrap_or_default();
    if [
        "audio/x-scpls",
        "audio/scpls",
        "audio/x-mpegurl",
        "audio/mpegurl",
        "application/vnd.apple.mpegurl",
        "application/x-mpegurl",
    ]
    .contains(&kind.as_str())
    {
        return true;
    }
    let path = response.url().path().to_ascii_lowercase();
    !kind.starts_with("audio/")
        && (path.ends_with(".pls") || path.ends_with(".m3u") || path.ends_with(".m3u8"))
}

/// The first stream a `.pls` or `.m3u` file names, with an entry relative to `listing`, the
/// address the file came from, resolved against it.
fn first_stream(listed: &str, listing: &Url) -> Option<Url> {
    let listed = listed.trim_start_matches('\u{feff}');
    let pls = listed
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("[playlist]");
    listed
        .lines()
        .map(str::trim)
        .filter_map(|line| match pls {
            true => line
                .split_once('=')
                .filter(|(key, _)| key.trim().to_ascii_lowercase().starts_with("file"))
                .map(|(_, entry)| entry.trim()),
            false => (!line.starts_with('#')).then_some(line),
        })
        .filter(|entry| !entry.is_empty())
        .filter_map(|entry| listing.join(entry).ok())
        .find(|address| matches!(address.scheme(), "http" | "https"))
}
