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
use chardetng::EncodingDetector;
use encoding_rs::{Encoding, WINDOWS_1251};
use futures::future::BoxFuture;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use reqwest::{Client, ClientBuilder, Method, Request, Response, Url};
use tokio::sync::watch;

use crate::decode::{self, Decoded, Media};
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
const ICY_ASK: &str = "icy-metadata";
const ICY_EVERY: &str = "icy-metaint";

/// The client every station is reached through. A station is somebody else's server, so it is
/// sent no credentials and no cookies.
static HTTP: LazyLock<Client> =
    LazyLock::new(|| patient(Client::builder()).build().unwrap_or_default());

/// Gives `client` the patience a station needs and the name Sonora goes by.
pub fn patient(client: ClientBuilder) -> ClientBuilder {
    client
        .connect_timeout(CONNECT)
        .read_timeout(SILENT)
        .user_agent(format!("Sonora/{}", agent::version()))
}

/// Sends every request of a station that may not reach everywhere, its redirects included, and
/// refuses an address the station may not reach.
pub type Fence = fn(Request) -> BoxFuture<'static, Result<Response>>;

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
    charset: Option<&'static Encoding>,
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
/// short preroll. The stream then keeps arriving until the station or the connection ends. A
/// station the listener did not pick is tuned in to behind a `fence`.
pub async fn tune(address: &str, fence: Option<Fence>) -> Result<Tuned> {
    tokio::time::timeout(TUNE, tune_in(address, fence))
        .await
        .context("the radio station did not start in time")?
}

async fn tune_in(address: &str, fence: Option<Fence>) -> Result<Tuned> {
    let mut address = Url::parse(address.trim()).context("the station address is no url")?;
    for _ in 0..=HOPS {
        let response = open(&address, fence).await?;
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
                charset: metadata_charset(response.headers()),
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

impl Tuned {
    /// A decoder over the stream from the oldest audio it keeps. It cannot seek, since what it
    /// would seek into has not been broadcast yet.
    pub fn decode(&self) -> Result<Decoded> {
        let mut builder = decode::builder()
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
                        let title = stream_title(held, self.charset);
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
fn stream_title(note: &[u8], charset: Option<&'static Encoding>) -> Option<String> {
    let note = note.split(|byte| *byte == 0).next()?;
    let key = b"StreamTitle='";
    let start = note.windows(key.len()).position(|part| part == key)? + key.len();
    let value = &note[start..];
    let value = match value.windows(2).position(|part| part == b"';") {
        Some(end) => &value[..end],
        None => value.strip_suffix(b"'").unwrap_or(value),
    };
    let value = text(value, charset);
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// Reads a station's legacy metadata charset, preferring the ICY header. The note's keys,
/// delimiters and padding must keep their ASCII byte values, so ignore incompatible charsets.
fn metadata_charset(headers: &HeaderMap) -> Option<&'static Encoding> {
    fn encoding(label: &str) -> Option<&'static Encoding> {
        Encoding::for_label_no_replacement(label.trim().trim_matches('"').as_bytes())
            .filter(|encoding| encoding.is_ascii_compatible())
    }
    headers
        .get("icy-charset")
        .and_then(|value| encoding(value.to_str().ok()?))
        .or_else(|| {
            let kind = headers.get(CONTENT_TYPE)?.to_str().ok()?;
            kind.split(';').skip(1).find_map(|parameter| {
                let (name, value) = parameter.split_once('=')?;
                name.trim()
                    .eq_ignore_ascii_case("charset")
                    .then(|| encoding(value))
                    .flatten()
            })
        })
}

/// Preserve valid UTF-8, then honor a legacy declaration. Infer Windows-1251 only if the
/// detector selects it and finds a Cyrillic word of four or more letters with a lowercase letter.
/// This excludes all-caps Western collisions and also leaves unlabelled all-caps Cyrillic as
/// Latin-1. Some lowercase byte sequences can still be ambiguous.
fn text(bytes: &[u8], charset: Option<&'static Encoding>) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    if let Some(text) = charset
        .and_then(|charset| charset.decode_without_bom_handling_and_without_replacement(bytes))
    {
        return text.into_owned();
    }
    let mut detector = EncodingDetector::new();
    detector.feed(bytes, true);
    if detector.guess(None, false) == WINDOWS_1251
        && let Some(text) = WINDOWS_1251.decode_without_bom_handling_and_without_replacement(bytes)
        && text
            .split(|letter: char| !('А'..='я').contains(&letter) && !matches!(letter, 'Ё' | 'ё'))
            .any(|word| word.chars().count() >= 4 && word.chars().any(char::is_lowercase))
    {
        return text.into_owned();
    }
    bytes.iter().map(|byte| char::from(*byte)).collect()
}

/// Sends the request for `address` and answers once the headers are in. A failure leaves the
/// address out of the error, since it can carry a listener's token.
async fn open(address: &Url, fence: Option<Fence>) -> Result<Response> {
    let mut request = Request::new(Method::GET, address.clone());
    request
        .headers_mut()
        .insert(ICY_ASK, HeaderValue::from_static("1"));
    let answer = match fence {
        Some(fence) => fence(request).await,
        None => HTTP
            .execute(request)
            .await
            .map_err(|error| error.without_url().into()),
    };
    answer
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

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    #[test]
    fn an_unlabelled_title_keeps_utf8_and_western_text_and_infers_russian() {
        for (note, expected) in [
            (
                b"StreamTitle='TAKETAKE - \xcf\xf0\xe0\xe2\xe8\xeb\xe0';\0".as_slice(),
                "TAKETAKE - Правила",
            ),
            ("StreamTitle='Один';".as_bytes(), "Один"),
            (b"StreamTitle='Bj\xf6rk - J\xf3ga';", "Björk - Jóga"),
            (b"StreamTitle='Caf\xe9 d\xe9j\xe0 vu';", "Café déjà vu"),
            (b"StreamTitle='\xc0\xc9\xcf\xd6\xdc';", "ÀÉÏÖÜ"),
            (
                b"StreamTitle='Guns N' Roses';StreamUrl='\xff';",
                "Guns N' Roses",
            ),
        ] {
            assert_eq!(stream_title(note, None).as_deref(), Some(expected));
        }
    }

    #[test]
    fn the_station_can_disambiguate_short_and_western_titles() {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            "audio/mpeg; Charset=\"windows-1251\"".parse().unwrap(),
        );
        assert_eq!(
            stream_title(b"StreamTitle='\xc4\xe0';", metadata_charset(&headers)).as_deref(),
            Some("Да")
        );
        headers.insert("icy-charset", "ISO-8859-1".parse().unwrap());
        assert_eq!(
            stream_title("StreamTitle='Один';".as_bytes(), metadata_charset(&headers)).as_deref(),
            Some("Один")
        );
        assert_eq!(
            stream_title(
                b"StreamTitle='\xcf\xf0\xe0\xe2\xe8\xeb\xe0';",
                metadata_charset(&headers)
            )
            .as_deref(),
            Some("Ïðàâèëà")
        );
    }

    #[test]
    fn incompatible_charsets_cannot_decode_the_icy_framing() {
        let mut headers = HeaderMap::new();
        headers.insert("icy-charset", "UTF-16BE".parse().unwrap());
        headers.insert(
            CONTENT_TYPE,
            "audio/mpeg; charset=UTF-16LE".parse().unwrap(),
        );
        assert!(metadata_charset(&headers).is_none());
        let utf16: Vec<u8> = "StreamTitle='Один';"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(stream_title(&utf16, metadata_charset(&headers)), None);
        headers.insert(
            CONTENT_TYPE,
            "audio/mpeg; charset=windows-1251".parse().unwrap(),
        );
        assert_eq!(metadata_charset(&headers), Some(WINDOWS_1251));
    }

    #[tokio::test]
    async fn tuning_publishes_titles_through_the_title_watch() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        for (header, note, expected) in [
            (
                "icy-charset: windows-1251\r\n",
                b"StreamTitle='\xc4\xe0';".as_slice(),
                "Да",
            ),
            (
                "icy-charset: ISO-8859-1\r\n",
                "StreamTitle='Один';".as_bytes(),
                "Один",
            ),
            (
                "icy-charset: UTF-16LE\r\n",
                b"StreamTitle='\xc0\xc9\xcf\xd6\xdc';",
                "ÀÉÏÖÜ",
            ),
            (
                "",
                b"StreamTitle='TAKETAKE - \xcf\xf0\xe0\xe2\xe8\xeb\xe0';",
                "TAKETAKE - Правила",
            ),
        ] {
            expect_tuned_title(header, note, expected).await;
        }
    }

    async fn expect_tuned_title(header: &'static str, note: &'static [u8], expected: &str) {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", server.local_addr().unwrap());
        let serving = tokio::spawn(async move {
            let (mut socket, _) = server.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            assert!(
                String::from_utf8(request)
                    .unwrap()
                    .to_ascii_lowercase()
                    .contains("icy-metadata: 1")
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nicy-metaint: {PREROLL}\r\n{header}Connection: close\r\n\r\n"
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            let mut audio = vec![0; PREROLL];
            let units = note.len().div_ceil(16);
            audio.push(u8::try_from(units).unwrap());
            audio.extend_from_slice(note);
            audio.resize(PREROLL + 1 + 16 * units, 0);
            socket.write_all(&audio).await.unwrap();
        });
        let tuned = tune(&address, None).await.unwrap();
        let mut titles = tuned.titles();
        tokio::time::timeout(Duration::from_secs(2), titles.wait_for(Option::is_some))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(titles.borrow().as_deref(), Some(expected));
        serving.await.unwrap();
    }
}
