use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use md5::{Digest, Md5};
use music::answer::Bounded as _;
use music::escape;
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt as _, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use super::{Account, KeyRefused, Link, Play, Rejected, Secret, Service};

/// The loopback port the browser hands the token back on.
const CALLBACK_PORT: u16 = 8990;
/// The path the browser comes back to. Any page in the browser can ask this port for something, so
/// the path ends in a part only the approval page is told.
static PATH: LazyLock<String> = LazyLock::new(|| format!("/scrobble/{:016x}", fastrand::u64(..)));
/// Whether this process holds the port, which another app can hold just as well.
static LISTENING: AtomicBool = AtomicBool::new(false);
/// How long a connection may take to say what it wants, and in how many bytes.
const REQUEST: Duration = Duration::from_secs(2);
const REQUEST_LINE: u64 = 8 * 1024;
/// How long the user has to approve in the browser before the link is given up on.
const WAIT: Duration = Duration::from_secs(300);
/// How many listens last.fm's `track.scrobble` takes in one call.
const LASTFM_BATCH: usize = 50;
/// The error codes that refuse the key rather than the request: invalid, then suspended.
const KEY_REFUSED: [u32; 2] = [10, 26];
/// The error codes that refuse the listens themselves: invalid parameters, then an invalid
/// resource. Sending them again cannot help.
const REJECTED: [u32; 2] = [6, 7];

const PAGE: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n\
    <html><body>Sonora is connected. You can close this window.</body></html>";

/// Says for as long as it lives that the callback listener is up.
struct Listening;

impl Listening {
    fn start() -> Self {
        LISTENING.store(true, Ordering::Release);
        Self
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        LISTENING.store(false, Ordering::Release);
    }
}

/// Whether a link under way waits for the browser. An app that shows [`Service::approval`] itself
/// waits for this first.
pub fn is_listening() -> bool {
    LISTENING.load(Ordering::Acquire)
}

/// Sonora's own last.fm API account. It names the app and never a listener, whose session is what
/// submits their listens, so shipping the secret gives nobody's account away. Last.fm lets a key
/// scrobble without Pro. A linked session only works with the key it was granted to, so a new pair
/// here leaves the accounts that are already linked on the old one.
const LASTFM_KEY: &str = "247111719c09be124627ce9b83372bf9";
const LASTFM_SECRET: &str = "b69fcf9c9c0060b4d4a87a5c1905aea0";
/// Libre.fm issues no API accounts, so the key and secret its protocol still asks for are ours
/// and constant.
const ANONYMOUS: &str = "sonora";

/// The last.fm 2.0 API. Libre.fm runs GNU FM, which answers the same methods at its own urls, so
/// the two services are one type with different addresses.
pub struct AudioScrobbler {
    id: &'static str,
    endpoint: &'static str,
    authorize: &'static str,
    /// The key and secret Sonora links with when the listener brings none.
    key: &'static str,
    secret: &'static str,
    /// Where a listener creates a key of their own, on a service that issues them.
    signup: Option<&'static str>,
    /// How many listens one `track.scrobble` carries. One means the server only implements the
    /// single unindexed form, which is what GNU FM does.
    batch: usize,
}

pub const LASTFM: AudioScrobbler = AudioScrobbler {
    id: "lastfm",
    endpoint: "https://ws.audioscrobbler.com/2.0/",
    authorize: "https://www.last.fm/api/auth/",
    key: LASTFM_KEY,
    secret: LASTFM_SECRET,
    signup: Some("https://www.last.fm/api/account/create"),
    batch: LASTFM_BATCH,
};

pub const LIBREFM: AudioScrobbler = AudioScrobbler {
    id: "librefm",
    endpoint: "https://libre.fm/2.0/",
    authorize: "https://libre.fm/api/auth/",
    key: ANONYMOUS,
    secret: ANONYMOUS,
    signup: None,
    batch: 1,
};

#[async_trait]
impl Service for AudioScrobbler {
    fn id(&self) -> &'static str {
        self.id
    }

    fn link(&self) -> Link {
        Link::Browser
    }

    fn alternative(&self) -> Option<Link> {
        self.signup.map(|_| Link::Keys)
    }

    fn signup(&self) -> Option<&'static str> {
        self.signup
    }

    fn batch(&self) -> usize {
        self.batch
    }

    fn approval(&self, secret: &Secret) -> Option<String> {
        let (key, _) = self.keys(secret)?;
        Some(authorize_url(self.authorize, key))
    }

    async fn connect(&self, secret: Secret) -> Result<Account> {
        let Some((key, shared)) = self.keys(&secret) else {
            bail!("{} needs an api key and a secret", self.id);
        };
        let (key, shared) = (key.to_owned(), shared.to_owned());
        // Last.fm refuses a bad key on its approval page and never calls back, so the key is
        // checked here first, where a refusal still reaches the settings row. Any other failure
        // is left to the browser flow, which asks for a token of its own.
        if self.signup.is_some() {
            let form = vec![
                ("method".to_owned(), "auth.getToken".to_owned()),
                ("api_key".to_owned(), key.clone()),
            ];
            if let Err(error) = post(self.endpoint, &shared, form).await
                && KeyRefused::in_error(&error)
            {
                return Err(error);
            }
        }

        let listener = TcpListener::bind(("127.0.0.1", CALLBACK_PORT))
            .await
            .context("cannot listen for the scrobbling callback")?;
        let _listening = Listening::start();
        open::that_in_background(authorize_url(self.authorize, &key));

        let token = token(listener).await?;
        let form = vec![
            ("method".to_owned(), "auth.getSession".to_owned()),
            ("api_key".to_owned(), key.clone()),
            ("token".to_owned(), token),
        ];
        let answer = post(self.endpoint, &shared, form).await?;
        let Some(granted) = answer.session else {
            bail!("{} returned no session", self.id);
        };

        Ok(Account {
            key,
            secret: shared,
            session: granted.key,
            name: granted.name,
            ..Account::default()
        })
    }

    async fn now_playing(&self, account: &Account, play: &Play, _: Duration) -> Result<()> {
        let mut form = vec![
            ("method".to_owned(), "track.updateNowPlaying".to_owned()),
            ("artist".to_owned(), play.artist.clone()),
            ("track".to_owned(), play.title.clone()),
        ];
        if let Some(seconds) = play.seconds() {
            form.push(("duration".to_owned(), seconds.to_string()));
        }
        if let Some(album) = play.release() {
            form.push(("album".to_owned(), album.to_owned()));
        }
        self.call(account, form).await.map(|_| ())
    }

    async fn scrobble(&self, account: &Account, plays: &[Play]) -> Result<()> {
        for batch in plays.chunks(self.batch) {
            let mut form = vec![("method".to_owned(), "track.scrobble".to_owned())];
            for (index, play) in batch.iter().enumerate() {
                form.push((self.slot("artist", index), play.artist.clone()));
                form.push((self.slot("track", index), play.title.clone()));
                form.push((self.slot("timestamp", index), play.timestamp().to_string()));
                if let Some(seconds) = play.seconds() {
                    form.push((self.slot("duration", index), seconds.to_string()));
                }
                if let Some(album) = play.release() {
                    form.push((self.slot("album", index), album.to_owned()));
                }
            }
            let answer = self.call(account, form).await?;
            let ignored = answer.scrobbles.as_ref().map_or(0, ignored);
            if ignored > 0 {
                log::warn!(
                    "scrobble: {} ignored {ignored} of {} listens",
                    self.id,
                    batch.len()
                );
            }
        }
        Ok(())
    }
}

impl AudioScrobbler {
    /// The API key and secret to link with, the listener's own or Sonora's when they brought none.
    /// Nothing comes back for a blank field or for input this service did not ask for.
    fn keys<'a>(&self, secret: &'a Secret) -> Option<(&'a str, &'a str)> {
        let (key, shared) = match secret {
            Secret::Keys { key, secret } => (key.trim(), secret.trim()),
            Secret::None => (self.key, self.secret),
            _ => return None,
        };
        (!key.is_empty() && !shared.is_empty()).then_some((key, shared))
    }

    /// Names one listen's parameter. A batching server numbers them, a single-listen one takes
    /// the plain name and would read a numbered parameter as an array.
    fn slot(&self, name: &str, index: usize) -> String {
        match self.batch > 1 {
            true => format!("{name}[{index}]"),
            false => name.to_owned(),
        }
    }

    async fn call(&self, account: &Account, mut form: Vec<(String, String)>) -> Result<Answer> {
        form.push(("api_key".to_owned(), account.key.clone()));
        form.push(("sk".to_owned(), account.session.clone()));
        post(self.endpoint, &account.secret, form).await
    }
}

#[derive(Deserialize)]
struct Answer {
    error: Option<u32>,
    message: Option<String>,
    session: Option<Granted>,
    /// What `track.scrobble` says about the batch, kept loose since only one count is read.
    scrobbles: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Granted {
    key: String,
    name: String,
}

fn authorize_url(authorize: &str, key: &str) -> String {
    format!(
        "{authorize}?api_key={}&cb={}",
        escape::component(key),
        escape::component(&format!("http://127.0.0.1:{CALLBACK_PORT}{}", *PATH))
    )
}

/// Waits for the browser to come back with the request token on [`PATH`]. Anything else that reaches
/// the listener is answered and ignored, so neither a stray favicon fetch nor another page ends the
/// wait, and a connection that says nothing is dropped.
async fn token(listener: TcpListener) -> Result<String> {
    let deadline = tokio::time::Instant::now() + WAIT;

    loop {
        let accepted = tokio::time::timeout_at(deadline, listener.accept())
            .await
            .context("the browser did not come back in time")?;
        let (mut stream, _) = accepted.context("cannot accept the scrobbling callback")?;

        let mut line = String::new();
        let mut reader = BufReader::new(&mut stream).take(REQUEST_LINE);
        match tokio::time::timeout(REQUEST, reader.read_line(&mut line)).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                log::warn!("scrobble: cannot read the callback: {error}");
                continue;
            }
            Err(_) => continue,
        }
        let found = is_callback(&line)
            .then(|| parameter(&line, "token"))
            .flatten();
        stream.write_all(PAGE.as_bytes()).await.ok();
        if let Some(token) = found {
            return Ok(token);
        }
    }
}

/// Whether the request `line` asks for [`PATH`].
fn is_callback(line: &str) -> bool {
    let target = line.split_whitespace().nth(1).unwrap_or_default();
    target.split('?').next() == Some(PATH.as_str())
}

/// Signs the form the way the protocol asks, posts it and turns a refusal into an error. A refused
/// key comes back as [`KeyRefused`], so the caller can tell it from a passing failure.
async fn post(endpoint: &str, secret: &str, mut form: Vec<(String, String)>) -> Result<Answer> {
    form.sort_by(|left, right| left.0.cmp(&right.0));
    form.push(("api_sig".to_owned(), signature(&form, secret)));
    form.push(("format".to_owned(), "json".to_owned()));

    let answer: Answer = super::http()
        .post(endpoint)
        .form(&form)
        .send()
        .await
        .context("cannot reach the scrobbling service")?
        .json_within()
        .await
        .context("cannot read the scrobbling answer")?;

    if let Some(code) = answer.error {
        let message = answer.message.unwrap_or_default();
        if KEY_REFUSED.contains(&code) {
            return Err(KeyRefused { code, message }.into());
        }
        if REJECTED.contains(&code) {
            return Err(Rejected(format!("({code}) {message}")).into());
        }
        bail!("the scrobbling service refused the request ({code}): {message}");
    }
    Ok(answer)
}

fn signature(form: &[(String, String)], secret: &str) -> String {
    let mut base = String::new();
    for (name, value) in form {
        base.push_str(name);
        base.push_str(value);
    }
    base.push_str(secret);
    Md5::digest(base.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn parameter(request: &str, name: &str) -> Option<String> {
    let (_, query) = request.split_whitespace().nth(1)?.split_once('?')?;
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name).then(|| percent_decode_str(value).decode_utf8_lossy().into_owned())
    })
}

/// How many listens of a batch the service dropped. It answers success even when its filters
/// dropped every listen, and only this count tells. Last.fm spells it as a number and GNU FM may
/// spell it as a string, so both are read.
fn ignored(scrobbles: &serde_json::Value) -> u64 {
    let Some(ignored) = scrobbles.pointer("/@attr/ignored") else {
        return 0;
    };
    ignored
        .as_u64()
        .or_else(|| ignored.as_str()?.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Any page in the browser can reach the port, and one that hands over a token of its own would
    /// link the listener to somebody else's profile.
    #[tokio::test]
    async fn only_the_approval_page_can_hand_over_a_token() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let waiting = tokio::spawn(token(listener));
        for (path, name) in [("/", "a"), ("/scrobble", "b"), (PATH.as_str(), "c")] {
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            let request = format!("GET {path}?token={name} HTTP/1.1\r\n\r\n");
            stream.write_all(request.as_bytes()).await.unwrap();
        }
        assert_eq!(waiting.await.unwrap().unwrap(), "c");
    }

    #[test]
    fn the_page_to_approve_on_carries_the_key_and_the_way_back() {
        let back = format!(
            "cb=http%3A%2F%2F127.0.0.1%3A8990{}",
            escape::component(&PATH)
        );
        let own = |key: &str, secret: &str| Secret::Keys {
            key: key.into(),
            secret: secret.into(),
        };
        assert_eq!(
            LASTFM.approval(&own(" k&y ", "s")).unwrap(),
            format!("https://www.last.fm/api/auth/?api_key=k%26y&{back}")
        );
        assert_eq!(
            LASTFM.approval(&Secret::None).unwrap(),
            format!("https://www.last.fm/api/auth/?api_key={LASTFM_KEY}&{back}")
        );
        assert_eq!(
            LIBREFM.approval(&Secret::None).unwrap(),
            format!("https://libre.fm/api/auth/?api_key=sonora&{back}")
        );
        assert_eq!(LASTFM.approval(&own("k", " ")), None);
    }
}
