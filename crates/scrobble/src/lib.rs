//! Scrobbling to Last.fm, Libre.fm, ListenBrainz, Maloja and teal.fm: linking an account and
//! sending what played, under the rules every one of them shares.

use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use music::credentials;
use serde::{Deserialize, Serialize};

mod audioscrobbler;
mod listenbrainz;
mod maloja;
mod musicbrainz;
mod tealfm;

/// A track shorter than this never counts, and with [`Threshold::full_play`] on a play this long
/// always does. Last.fm wrote both rules and ListenBrainz, Maloja and teal.fm repeat them, so they
/// belong to the play rather than to any one service.
const MIN_LENGTH: Duration = Duration::from_secs(30);
const FULL_PLAY: Duration = Duration::from_secs(240);
/// How far short of the end a play may stop and still count as played to the end, since the last
/// position report lands a moment before the track does.
const END_SLACK: Duration = Duration::from_secs(3);
/// The shares of a track a listener may ask to hear before a play counts. Nothing below Last.fm's
/// half, so a setting can only make the rule stricter.
pub const PERCENT_RANGE: RangeInclusive<u8> = 50..=100;
/// How long one request to a scrobbling service may take.
const REQUEST_WAIT: Duration = Duration::from_secs(30);

/// Every scrobbling service the app offers, in the order the settings screen lists them.
pub fn services() -> Vec<Arc<dyn Service>> {
    vec![
        Arc::new(audioscrobbler::LASTFM),
        Arc::new(audioscrobbler::LIBREFM),
        Arc::new(listenbrainz::ListenBrainz::default()),
        Arc::new(maloja::Maloja),
        Arc::new(tealfm::TealFm::default()),
    ]
}

/// The service refused the API key itself rather than the request it signed. Last.fm answers
/// this way for an invalid or suspended key, which since 1 December 2026 includes every key whose
/// owner has no Last.fm Pro.
#[derive(Debug)]
pub struct KeyRefused {
    code: u32,
    message: String,
}

impl KeyRefused {
    /// Whether `error`, or the error it wraps under its context, is a refused key.
    pub fn in_error(error: &anyhow::Error) -> bool {
        error.downcast_ref::<Self>().is_some()
    }
}

impl std::fmt::Display for KeyRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the scrobbling service refused the api key ({}): {}",
            self.code, self.message
        )
    }
}

impl std::error::Error for KeyRefused {}

/// The service refused the listens themselves, so sending them again cannot help and they are
/// dropped. Any other failure leaves them waiting for the next attempt.
#[derive(Debug)]
pub struct Rejected(pub String);

impl Rejected {
    /// Whether `error`, or the error it wraps under its context, refused the listens for good.
    pub fn in_error(error: &anyhow::Error) -> bool {
        error.downcast_ref::<Self>().is_some()
    }
}

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the scrobbling service rejected the listens: {}", self.0)
    }
}

impl std::error::Error for Rejected {}

/// A temporary failure reported in a service's response body.
#[derive(Debug)]
pub struct Temporary(pub String);

impl Temporary {
    /// Whether another attempt may help after a transport or server failure.
    pub fn in_error(error: &anyhow::Error) -> bool {
        error.chain().any(|cause| {
            cause.is::<Self>()
                || cause
                    .downcast_ref::<reqwest::Error>()
                    .is_some_and(temporary_reqwest)
                || cause
                    .downcast_ref::<hyper::Error>()
                    .is_some_and(temporary_hyper)
                || cause
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(temporary_io)
        })
    }
}

impl std::fmt::Display for Temporary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Temporary {}

fn temporary_reqwest(error: &reqwest::Error) -> bool {
    error.is_timeout() || error.is_connect() || error.status().is_some_and(temporary_status)
}

fn temporary_hyper(error: &hyper::Error) -> bool {
    error.is_incomplete_message() || error.is_closed() || error.is_canceled() || error.is_timeout()
}

fn temporary_io(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::UnexpectedEof
            | std::io::ErrorKind::TimedOut
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::NotConnected
    )
}

fn temporary_status(status: reqwest::StatusCode) -> bool {
    status.is_server_error()
        || matches!(
            status,
            reqwest::StatusCode::REQUEST_TIMEOUT | reqwest::StatusCode::TOO_MANY_REQUESTS
        )
}

/// One listen: what played and when it started. It is stored while it waits to be sent, so its
/// fields are part of the saved backlog.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Play {
    pub artist: String,
    pub title: String,
    pub album: Option<String>,
    pub duration: Duration,
    pub at: SystemTime,
    /// The recording's ISRC, when the provider knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isrc: Option<String>,
    /// The recording's MusicBrainz ID, when a local file embeds a valid one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_mbid: Option<String>,
    /// Every credited artist by name, `artist` first. Empty when the provider credits nobody
    /// apart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artists: Vec<String>,
    /// The track's place on its album, when the provider says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc_number: Option<u32>,
    /// The public streaming service the track played from. `None` for a file or a server of
    /// the listener's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

/// Where on a public streaming service a listen was played.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Source {
    /// The service's canonical domain, such as `spotify.com`.
    pub domain: String,
    /// The service's own name, such as `Spotify`.
    pub name: String,
    /// The track's public page.
    pub url: String,
    #[serde(default)]
    pub ids: SourceIds,
}

/// The service's own ids of a played track that ListenBrainz keeps beside its page.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub enum SourceIds {
    #[default]
    None,
    /// Links to the track's album and artists on Spotify. The track's own link is the page.
    Spotify {
        album: Option<String>,
        artists: Vec<String>,
    },
    /// The YouTube video id.
    YouTube(String),
}

/// How much of a track has to play before the play counts. The default is Last.fm's rule, half
/// the track or four minutes, whichever comes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Threshold {
    /// The percent of the track's length that has to play, within [`PERCENT_RANGE`].
    pub percent: u8,
    /// Whether four minutes of listening count however long the track is.
    pub full_play: bool,
}

impl Default for Threshold {
    fn default() -> Self {
        Self {
            percent: 50,
            full_play: true,
        }
    }
}

impl Play {
    /// Whether `played`, the time actually listened with seeks left out, has earned the listen a
    /// submission under `threshold`. A track under thirty seconds never earns one, however long
    /// it ran, and a share close to the whole track is met [`END_SLACK`] before the end.
    pub fn earned(&self, played: Duration, threshold: Threshold) -> bool {
        let share = (self.duration.as_nanos() * u128::from(threshold.percent)).div_ceil(100);
        let share = share.min(self.duration.saturating_sub(END_SLACK).as_nanos());
        let share = played.as_nanos() >= share;
        self.duration >= MIN_LENGTH && (share || threshold.full_play && played >= FULL_PLAY)
    }

    /// The start of the play in seconds since the epoch, which is how every service spells it.
    pub fn timestamp(&self) -> i64 {
        let seconds = self
            .at
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        i64::try_from(seconds).unwrap_or(i64::MAX)
    }

    /// The album, dropped when the provider left it empty.
    fn release(&self) -> Option<&str> {
        self.album.as_deref().filter(|album| !album.is_empty())
    }

    /// The length in whole seconds, or `None` when the provider did not know it.
    fn seconds(&self) -> Option<u64> {
        (!self.duration.is_zero()).then_some(self.duration.as_secs())
    }
}

/// How a service is linked, which is also what the settings row draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Nothing to type. The app opens the browser and catches the approval. Libre.fm, which
    /// issues no API accounts of its own.
    Browser,
    /// An API key and secret the user created, then the same browser approval. Last.fm.
    Keys,
    /// A token copied from the service's settings page, and an optional server address for a
    /// self-hosted instance or a stand-in that speaks the same API. ListenBrainz.
    Token,
    /// A server url and one of that server's API keys. Maloja.
    Server,
    /// An ATProto handle or DID and an app password for that account. teal.fm.
    Password,
}

/// What the settings screen collected for a `Link`. A service refuses a variant it did not ask
/// for.
#[derive(Clone, Debug)]
pub enum Secret {
    None,
    Keys {
        key: String,
        secret: String,
    },
    Token {
        token: String,
        server: String,
    },
    Server {
        url: String,
        key: String,
    },
    Password {
        identifier: String,
        password: String,
    },
}

/// A linked scrobbling account, both as `Service::connect` returns it and as [`store`] keeps it.
/// `session` is whatever authenticates a later submission, so an empty one means the account is
/// not linked. Whether listens go to it is a preference that `settings.toml` keeps.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    /// The API key, for the services that issue one, or the DID of an ATProto account.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// The shared secret that signs requests. Only the audioscrobbler protocol uses it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub secret: String,
    /// The session key, user token, server key or app password that authenticates a submission.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// The server this account lives on, for the services the user hosts themselves, or the PDS
    /// of an ATProto account. Empty means the service's own public instance.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub server: String,
    /// What the settings row calls the account.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
}

impl Account {
    /// Whether the account carries enough to submit with.
    pub fn linked(&self) -> bool {
        !self.session.is_empty()
    }
}

/// A scrobbling service: how it is linked, and how a linked account submits listens.
#[async_trait]
pub trait Service: Send + Sync {
    /// The slug that keys the account in `settings.toml` and names the i18n keys of its row.
    fn id(&self) -> &'static str;

    /// What the settings row has to collect before `connect` can run.
    fn link(&self) -> Link;

    /// Where the user goes to create the credentials `link` asks for.
    fn signup(&self) -> Option<&'static str> {
        None
    }

    /// Turns collected input into a stored account. A `Browser` or `Keys` service opens the
    /// browser itself, once its callback listener is up, and resolves when the user approves or
    /// the wait runs out.
    async fn connect(&self, secret: Secret) -> Result<Account>;

    /// Whether `played` has earned the listen a submission to this service. Most services follow
    /// [`Play::earned`], and one with a stricter rule of its own narrows it.
    fn earned(&self, play: &Play, played: Duration, threshold: Threshold) -> bool {
        play.earned(played, threshold)
    }

    /// Tells the service what is playing right now and where playback stands in it. It runs on
    /// every start, resume and seek, one call at a time per service, in the order they happened.
    /// A service with no such concept keeps the default and makes no request.
    async fn now_playing(&self, account: &Account, play: &Play, position: Duration) -> Result<()> {
        let _ = (account, play, position);
        Ok(())
    }

    /// Shares a confirmed like or unlike, even for a track that has never played.
    /// Services without favorites make no request.
    async fn favorite(&self, account: &Account, play: &Play, saved: bool) -> Result<()> {
        let _ = (account, play, saved);
        Ok(())
    }

    /// Takes back the last `now_playing` after a pause, the end of playback or a quit. A service
    /// whose now-playing report runs out by itself keeps the default and makes no request.
    async fn stopped(&self, account: &Account) -> Result<()> {
        let _ = account;
        Ok(())
    }

    /// The most listens one `scrobble` call sends in a single request, so a call that fails
    /// has sent none of them. The backlog is drained in slices of this size.
    fn batch(&self) -> usize {
        1
    }

    /// Submits finished listens, oldest first. The account is one `connect` returned, since a
    /// row only submits while its account is linked and switched on. A refusal of the listens
    /// themselves comes back as [`Rejected`], and any other error keeps them for a retry.
    async fn scrobble(&self, account: &Account, plays: &[Play]) -> Result<()>;
}

/// The account linked to a service, blank when it was never linked or its file cannot be read.
pub fn load(service: &str) -> Account {
    let path = file(service);
    let body = match std::fs::read(&path) {
        Ok(body) => body,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Account::default(),
        Err(error) => {
            log::warn!("scrobble: cannot read {}: {error}", path.display());
            return Account::default();
        }
    };
    serde_json::from_slice(&body).unwrap_or_else(|error| {
        log::warn!("scrobble: cannot parse {}: {error}", path.display());
        Account::default()
    })
}

/// Keeps a linked account in a file only its owner can read, beside the providers' sign-ins.
pub fn store(service: &str, account: &Account) -> Result<()> {
    let body = serde_json::to_vec(account).context("cannot encode the scrobbling account")?;
    credentials::write(&file(service), &body)
        .with_context(|| format!("cannot store the {service} scrobbling account"))
}

/// Deletes a service's stored account.
pub fn forget(service: &str) {
    credentials::remove(&file(service));
}

/// Where a service's account lives, `accounts/scrobbling/<service>/credentials.json`.
fn file(service: &str) -> PathBuf {
    credentials::dir("scrobbling")
        .join(service)
        .join(credentials::FILE)
}

/// The one http client every service shares, so they pool connections and reuse TLS sessions
/// between them rather than each holding its own. A request that stalls fails after
/// [`REQUEST_WAIT`], so a dead server cannot hold up the listens waiting behind it.
fn http() -> &'static reqwest::Client {
    static HTTP: OnceLock<reqwest::Client> = OnceLock::new();
    HTTP.get_or_init(|| {
        let builder = reqwest::Client::builder().timeout(REQUEST_WAIT);
        // Loopback tests run without the app installing a crypto provider.
        #[cfg(test)]
        let builder = music::tls::preconfigure(builder.no_proxy());
        builder.build().unwrap_or_default()
    })
}

/// The server url without its trailing slash, with `https://` added when the user left the
/// scheme out. An empty url stays empty.
fn root(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    match url.is_empty() || url.contains("://") {
        true => url.to_owned(),
        false => format!("https://{url}"),
    }
}

/// The host and port of a server url, which names an account when the server reports no name.
fn host(url: &str) -> String {
    url.split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or(url)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    pub fn play(source: Option<Source>) -> Play {
        Play {
            artist: "Artist".into(),
            title: "Title".into(),
            album: None,
            duration: Duration::from_secs(200),
            at: SystemTime::UNIX_EPOCH,
            isrc: None,
            recording_mbid: None,
            artists: vec!["Artist".into(), "Guest".into()],
            track_number: Some(3),
            disc_number: None,
            source,
        }
    }

    async fn read_post(stream: &mut BufReader<tokio::net::TcpStream>) -> (String, String) {
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(stream.read_line(&mut headers).await.unwrap(), 0);
        }
        let length = headers
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap();
        let mut body = vec![0; length];
        stream.read_exact(&mut body).await.unwrap();
        (headers, String::from_utf8(body).unwrap())
    }

    async fn read_request(stream: &mut BufReader<tokio::net::TcpStream>) -> (String, String) {
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(stream.read_line(&mut headers).await.unwrap(), 0);
        }
        let length = headers
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        let mut body = vec![0; length];
        if length > 0 {
            stream.read_exact(&mut body).await.unwrap();
        }
        (headers, String::from_utf8(body).unwrap())
    }

    /// A loopback HTTP server that serves scripted responses and records every request it saw.
    pub struct Scripted {
        url: String,
        requests: Arc<std::sync::Mutex<Vec<(String, String)>>>,
        server: JoinHandle<()>,
    }

    impl Scripted {
        /// Starts a loopback server that answers each request with the next `(status, body)` pair.
        pub async fn start(replies: Vec<(&'static str, String)>) -> Self {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
            let recorded = Arc::clone(&requests);
            let mut replies = std::collections::VecDeque::from(replies);
            let server = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let mut stream = BufReader::new(stream);
                    let captured = read_request(&mut stream).await;
                    recorded.lock().unwrap().push(captured);
                    let (status, body) = replies
                        .pop_front()
                        .unwrap_or_else(|| ("500 Internal Server Error", "{}".into()));
                    let reply = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.get_mut().write_all(reply.as_bytes()).await;
                }
            });
            Self {
                url,
                requests,
                server,
            }
        }

        pub fn url(&self) -> &str {
            &self.url
        }

        pub fn requests(&self) -> Vec<(String, String)> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Drop for Scripted {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    /// Captures one POST and responds with an empty JSON object.
    pub async fn endpoint(status: &'static str) -> (String, JoinHandle<(String, String)>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let request = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let captured = read_post(&mut stream).await;
            let reply =
                format!("HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}");
            stream.get_mut().write_all(reply.as_bytes()).await.unwrap();
            captured
        });
        (url, request)
    }

    /// Captures one POST and closes the socket before writing response headers.
    async fn closed_before_headers() -> (String, JoinHandle<(String, String)>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let request = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let captured = read_post(&mut stream).await;
            drop(stream);
            captured
        });
        (url, request)
    }

    /// Captures one POST and responds with bytes that are not valid HTTP.
    async fn malformed_response() -> (String, JoinHandle<(String, String)>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let request = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let captured = read_post(&mut stream).await;
            stream
                .get_mut()
                .write_all(b"not http\r\n\r\n")
                .await
                .unwrap();
            captured
        });
        (url, request)
    }

    #[tokio::test]
    async fn fresh_post_closed_before_headers_is_temporary_while_permanent_4xx_is_not() {
        let (url, request) = closed_before_headers().await;
        let error = http()
            .post(&url)
            .body("artist=Artist&track=Title")
            .send()
            .await
            .context("cannot reach the scrobbling service")
            .unwrap_err();
        let (headers, body) = request.await.unwrap();
        assert!(headers.starts_with("POST / HTTP/1.1\r\n"));
        assert_eq!(body, "artist=Artist&track=Title");
        let transport = error.downcast_ref::<reqwest::Error>().unwrap();
        assert!(!transport.is_connect());
        assert!(!transport.is_timeout());
        assert!(transport.status().is_none());
        assert!(error.chain().any(|cause| {
            cause
                .downcast_ref::<hyper::Error>()
                .is_some_and(hyper::Error::is_incomplete_message)
        }));
        assert!(Temporary::in_error(&error));

        for status in ["400 Bad Request", "403 Forbidden"] {
            let (url, request) = endpoint(status).await;
            let error = http()
                .post(&url)
                .body("artist=Artist&track=Title")
                .send()
                .await
                .unwrap()
                .error_for_status()
                .context("the scrobbling service refused the request")
                .unwrap_err();
            request.await.unwrap();
            assert!(!Temporary::in_error(&error), "{status} should not retry");
        }

        let (url, request) = malformed_response().await;
        let error = http()
            .post(&url)
            .body("artist=Artist&track=Title")
            .send()
            .await
            .context("cannot reach the scrobbling service")
            .unwrap_err();
        request.await.unwrap();
        assert!(error.chain().any(|cause| {
            cause
                .downcast_ref::<hyper::Error>()
                .is_some_and(hyper::Error::is_parse)
        }));
        assert!(!Temporary::in_error(&error));
    }

    #[test]
    fn temporary_inspects_typed_causes_without_string_matching() {
        for kind in [
            std::io::ErrorKind::ConnectionReset,
            std::io::ErrorKind::ConnectionAborted,
            std::io::ErrorKind::BrokenPipe,
            std::io::ErrorKind::UnexpectedEof,
            std::io::ErrorKind::TimedOut,
        ] {
            let error = anyhow::Error::new(std::io::Error::from(kind))
                .context("cannot reach the scrobbling service");
            assert!(Temporary::in_error(&error), "{kind:?} should be temporary");
        }

        for kind in [
            std::io::ErrorKind::InvalidData,
            std::io::ErrorKind::PermissionDenied,
        ] {
            let error = anyhow::Error::new(std::io::Error::from(kind))
                .context("cannot read the scrobbling answer");
            assert!(
                !Temporary::in_error(&error),
                "{kind:?} should not be temporary"
            );
        }

        assert!(Temporary::in_error(
            &anyhow::Error::new(Temporary("try again".into())).context("scrobble failed")
        ));
        assert!(!Temporary::in_error(&anyhow::Error::new(KeyRefused {
            code: 10,
            message: "invalid key".into(),
        })));
        assert!(!Temporary::in_error(&anyhow::Error::new(Rejected(
            "bad listen".into()
        ))));
        assert!(!Temporary::in_error(&anyhow::anyhow!(
            "connection reset by peer"
        )));
        assert!(!Temporary::in_error(&anyhow::anyhow!(
            "connection closed before message completed"
        )));
    }
}
