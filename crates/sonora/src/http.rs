use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, FileTimes, OpenOptions};
use std::future::Future;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Result, anyhow};
use bytes::Bytes;
use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::{BoxFuture, Shared};
use gpui::http_client::http::header::{
    self, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, COOKIE, RANGE,
};
use gpui::http_client::http::request::Parts;
use gpui::http_client::http::{HeaderValue, Method};
use gpui::http_client::{AsyncBody, HttpClient, Inner, Request, Response, Url};
use reqwest::StatusCode;
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;

const USER_AGENT: &str = "sonora";
const CACHE_BYTES: u64 = 128 * 1024 * 1024;
const CACHE_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const CACHE_SWEEP: Duration = Duration::from_secs(60 * 60);
/// How stale a cached image's modified time may grow before a read moves it forward. The
/// eviction order needs no finer grain than this, and refreshing it on every read would write
/// to the disk for every cover drawn.
const CACHE_TOUCH: Duration = Duration::from_secs(60 * 60);

type Sent = Pin<Box<dyn Future<Output = Result<Response<AsyncBody>>> + Send>>;
/// A cacheable GET on its way, which every caller asking for the same url meanwhile awaits
/// instead of sending its own.
type Flight = Shared<BoxFuture<'static, Result<(StatusCode, Bytes), Arc<anyhow::Error>>>>;
type Flights = Arc<Mutex<HashMap<String, Flight>>>;

/// The client gpui draws pictures through. What it may connect to is up to [`music::picture`].
pub struct Client {
    handle: Handle,
    user_agent: HeaderValue,
    cache: Option<Arc<DiskCache>>,
    flights: Flights,
}

impl Client {
    pub fn new(handle: Handle) -> Self {
        let root = dirs::cache_dir().map(|root| root.join("sonora").join("images"));
        Self::with_cache(handle, root)
    }

    /// A client that keeps images under `root`, or none when there is no root or it cannot be
    /// made. The first sweep runs in the background, so a launch never waits on the folder.
    fn with_cache(handle: Handle, root: Option<PathBuf>) -> Self {
        let cache = root.and_then(|root| match DiskCache::new(root, CACHE_BYTES, CACHE_AGE) {
            Ok(cache) => Some(Arc::new(cache)),
            Err(error) => {
                log::warn!("artwork: cannot initialize the disk cache: {error}");
                None
            }
        });
        if let Some(cache) = cache.clone() {
            handle.spawn_blocking(move || cache.sweep());
        }
        Self {
            handle,
            user_agent: HeaderValue::from_static(USER_AGENT),
            cache,
            flights: Flights::default(),
        }
    }
}

impl HttpClient for Client {
    fn user_agent(&self) -> Option<&HeaderValue> {
        Some(&self.user_agent)
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(&self, request: Request<AsyncBody>) -> Sent {
        let handle = self.handle.clone();
        let cache = self.cache.clone();
        let flights = self.flights.clone();

        Box::pin(async move {
            let (parts, body) = request.into_parts();
            let body = read(body)?;

            let (status, bytes) = match shareable(&parts, body.as_deref()) {
                true => {
                    let key = flight_key(&parts);
                    let (flight, start) = {
                        let mut waiting = lock(&flights);
                        match waiting.get(&key) {
                            Some(flight) => (flight.clone(), None),
                            None => {
                                let (sender, receiver) = oneshot::channel();
                                let flight = async move {
                                    receiver.await.map_err(|error| {
                                        Arc::new(anyhow!("cacheable request stopped: {error}"))
                                    })?
                                }
                                .boxed()
                                .shared();
                                waiting.insert(key.clone(), flight.clone());
                                (flight, Some((sender, key)))
                            }
                        }
                    };
                    if let Some((sender, key)) = start {
                        // A stopped runtime can drop the task inline, and Landing locks flights.
                        let landing = Landing { flights, key };
                        handle.spawn(async move {
                            let fetched = cached(parts, body, cache, landing).await;
                            sender.send(fetched.map_err(Arc::new)).ok();
                        });
                    }
                    flight.await.map_err(|error| anyhow!("{error:#}"))?
                }
                false => {
                    let fetched = handle.spawn(async move {
                        fetch(parts, body)
                            .await
                            .map(|(status, bytes, _)| (status, bytes))
                    });
                    fetched.await??
                }
            };
            Ok(Response::builder()
                .status(status)
                .body(AsyncBody::from(bytes))?)
        })
    }
}

/// Takes a finished GET out of the flights once its image is on disk, or as soon as it fails or
/// is dropped, so the next request for the url reads the disk cache or tries again. Until then an
/// identical request shares the bytes this one already holds.
struct Landing {
    flights: Flights,
    key: String,
}

impl Drop for Landing {
    fn drop(&mut self) {
        lock(&self.flights).remove(&self.key);
    }
}

/// Answers a cacheable GET from the disk cache, or from the network, storing an image that may
/// be kept. `landing` goes with the store, so the url stays in flight until the file is written.
async fn cached(
    parts: Parts,
    body: Option<Vec<u8>>,
    cache: Option<Arc<DiskCache>>,
    landing: Landing,
) -> Result<(StatusCode, Bytes)> {
    let uri = parts.uri.to_string();
    if let Some(cache) = cache.clone() {
        let read = uri.clone();
        let stored = tokio::task::spawn_blocking(move || cache.get(&read))
            .await
            .unwrap_or_else(|error| {
                log::warn!("artwork: cannot read the disk cache: {error}");
                None
            });
        if let Some(bytes) = stored {
            return Ok((StatusCode::OK, bytes.into()));
        }
    }

    let (status, bytes, keep) = fetch(parts, body).await?;
    if keep
        && status == StatusCode::OK
        && let Some(cache) = cache
    {
        let stored = bytes.clone();
        drop(tokio::task::spawn_blocking(move || {
            cache.put(&uri, &stored);
            drop(landing);
        }));
    }
    Ok((status, bytes))
}

/// Sends a request and reads the whole answer, with whether it is an image the disk cache may
/// keep: one the server did not mark private or not to be stored. A GET or HEAD that loses its
/// connection is sent once more, since a pooled connection the server already closed fails the
/// first request put on it, and a cover that failed stays a placeholder while it is on screen.
async fn fetch(parts: Parts, body: Option<Vec<u8>>) -> Result<(StatusCode, Bytes, bool)> {
    let again = matches!(parts.method, Method::GET | Method::HEAD).then(|| body.clone());
    match (exchange(&parts, body).await, again) {
        (Err(error), Some(body)) if dropped(&error) => {
            log::debug!("http: sending again after a dropped connection: {error}");
            exchange(&parts, body).await
        }
        (answer, _) => answer,
    }
}

/// Whether a request failed because its connection went away rather than because the server
/// answered or the request ran out of time, so sending it again may succeed. Reqwest reports a
/// body cut off after the headers as a decode error.
fn dropped(error: &anyhow::Error) -> bool {
    error.downcast_ref::<reqwest::Error>().is_some_and(|error| {
        (error.is_request() || error.is_body() || error.is_decode()) && !error.is_timeout()
    })
}

/// One round trip of [`fetch`].
async fn exchange(parts: &Parts, body: Option<Vec<u8>>) -> Result<(StatusCode, Bytes, bool)> {
    let url = Url::parse(&parts.uri.to_string())?;
    let mut outgoing = reqwest::Request::new(parts.method.clone(), url);
    *outgoing.headers_mut() = parts.headers.clone();
    outgoing
        .headers_mut()
        .entry(header::USER_AGENT)
        .or_insert(HeaderValue::from_static(USER_AGENT));
    *outgoing.body_mut() = body.map(Into::into);

    let incoming = music::picture::send(outgoing).await?;
    let status = incoming.status();
    let is_image = incoming
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("image/"));
    let private = incoming
        .headers()
        .get(CACHE_CONTROL)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.split(',').map(str::trim).any(|value| {
                value.eq_ignore_ascii_case("no-store") || value.eq_ignore_ascii_case("private")
            })
        });
    let bytes = incoming
        .bytes()
        .await
        .map_err(reqwest::Error::without_url)?;
    Ok((status, bytes, is_image && !private))
}

/// Images kept on disk between launches, one file per url named by its hash. Reads and writes
/// go to the files directly, and the lock only guards the running total, so a cover already
/// cached never waits on another read, a write or a sweep of the whole folder.
struct DiskCache {
    root: PathBuf,
    max_bytes: u64,
    /// What a sweep over `max_bytes` evicts down to, so the next one waits for a quarter of the
    /// cache to fill again rather than coming with the very next write.
    low_bytes: u64,
    max_age: Duration,
    ledger: Mutex<Ledger>,
    /// Held by the sweep under way. A write that finds it taken leaves the sweep to that one.
    sweeping: Mutex<()>,
}

/// Tracks the last sweep and the estimated bytes on disk once the first sweep has counted them.
/// Only a sweep can lower the estimate, so concurrent writes or removals can leave it too high.
struct Ledger {
    bytes: Option<u64>,
    swept: Instant,
    /// What writes have added since the sweep under way began counting the folder, which its
    /// count may have missed. `None` while no sweep is counting.
    landed: Option<u64>,
}

impl DiskCache {
    fn new(root: PathBuf, max_bytes: u64, max_age: Duration) -> std::io::Result<Self> {
        fs::create_dir_all(&root)?;
        Ok(Self {
            root,
            max_bytes,
            low_bytes: max_bytes - max_bytes / 4,
            max_age,
            ledger: Mutex::new(Ledger {
                bytes: None,
                swept: Instant::now(),
                landed: None,
            }),
            sweeping: Mutex::new(()),
        })
    }

    fn get(&self, url: &str) -> Option<Vec<u8>> {
        let path = self.path(url);
        let metadata = fs::metadata(&path).ok()?;
        let age = metadata
            .modified()
            .unwrap_or(SystemTime::UNIX_EPOCH)
            .elapsed()
            .ok();
        if age.is_some_and(|age| age > self.max_age) {
            fs::remove_file(&path).ok();
            return None;
        }

        match fs::read(&path) {
            Ok(bytes) => {
                if age.is_none_or(|age| age > CACHE_TOUCH) {
                    touch(&path);
                }
                Some(bytes)
            }
            Err(_) => {
                fs::remove_file(&path).ok();
                None
            }
        }
    }

    fn put(&self, url: &str, bytes: &[u8]) {
        if bytes.len() as u64 > self.max_bytes {
            return;
        }

        let path = self.path(url);
        let written = (|| {
            let mut file = tempfile::NamedTempFile::new_in(&self.root)?;
            file.write_all(bytes)?;
            file.persist(&path)?;
            std::io::Result::Ok(())
        })();
        if let Err(error) = written {
            log::debug!("artwork: cannot write a disk cache entry: {error}");
            return;
        }

        let due = {
            let mut ledger = lock(&self.ledger);
            ledger.bytes = ledger
                .bytes
                .map(|total| total.saturating_add(bytes.len() as u64));
            if let Some(landed) = &mut ledger.landed {
                *landed = landed.saturating_add(bytes.len() as u64);
            }
            ledger.bytes.is_none_or(|total| total > self.max_bytes)
                || ledger.swept.elapsed() >= CACHE_SWEEP
        };
        if due {
            self.sweep();
        }
    }

    /// Drops expired images and evicts the least recently used images down to `low_bytes` if the
    /// cache exceeds `max_bytes`. One sweep runs at a time and repeats if concurrent writes take
    /// the total back over the limit.
    fn sweep(&self) {
        let sweeping = match self.sweeping.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        loop {
            lock(&self.ledger).landed = Some(0);
            let kept = self.scan();
            let mut ledger = lock(&self.ledger);
            if !self.settle(&mut ledger, kept) {
                // The folder is let go before the total, so a write still waiting to add to the
                // total finds no sweep under way and runs its own.
                drop(sweeping);
                return;
            }
        }
    }

    /// Expires and evicts as [`Self::sweep`] says, and returns the bytes left on disk, or
    /// `None` when the folder cannot be read.
    fn scan(&self) -> Option<u64> {
        let now = SystemTime::now();
        let mut entries = Vec::new();
        for item in fs::read_dir(&self.root).ok()?.flatten() {
            let path = item.path();
            if !cache_entry(&path) {
                continue;
            }
            let Ok(metadata) = item.metadata() else {
                continue;
            };
            let used = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if now.duration_since(used).is_ok_and(|age| age > self.max_age) {
                fs::remove_file(path).ok();
            } else {
                entries.push((path, used, metadata.len()));
            }
        }

        let mut bytes = entries.iter().map(|(_, _, size)| size).sum::<u64>();
        if bytes > self.max_bytes {
            entries.sort_unstable_by_key(|(_, used, _)| *used);
            for (path, _, size) in entries {
                if bytes <= self.low_bytes {
                    break;
                }
                if fs::remove_file(path).is_ok() {
                    bytes = bytes.saturating_sub(size);
                }
            }
        }
        Some(bytes)
    }

    /// Ends a sweep's count: the total becomes the bytes it `kept` plus what landed while it
    /// counted, and the answer is whether those writes alone took it over `max_bytes`. A sweep
    /// that could not read the folder leaves the total as it was.
    fn settle(&self, ledger: &mut Ledger, kept: Option<u64>) -> bool {
        let landed = ledger.landed.take().unwrap_or(0);
        let Some(kept) = kept else {
            return false;
        };
        let total = kept.saturating_add(landed);
        ledger.bytes = Some(total);
        ledger.swept = Instant::now();
        kept <= self.max_bytes && total > self.max_bytes
    }

    fn path(&self, url: &str) -> PathBuf {
        self.root.join(key(url))
    }
}

/// Takes `mutex` whether or not a thread panicked holding it, since everything it guards is
/// left whole between statements.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Moves an image's modified time to now, which is when the cache counts it as last used.
fn touch(path: &Path) {
    if let Ok(file) = OpenOptions::new().write(true).open(path) {
        let now = SystemTime::now();
        file.set_times(FileTimes::new().set_accessed(now).set_modified(now))
            .ok();
    }
}

/// Whether a request may share another's flight and the disk cache: a GET whose answer rests on
/// its url and headers alone. A body, credentials or a range make the answer the caller's own.
fn shareable(parts: &Parts, body: Option<&[u8]>) -> bool {
    parts.method == Method::GET
        && body.is_none_or(<[u8]>::is_empty)
        && !parts.headers.contains_key(AUTHORIZATION)
        && !parts.headers.contains_key(COOKIE)
        && !parts.headers.contains_key(RANGE)
}

/// What two cacheable GETs must have in common to share one flight: the url and every header,
/// so a request that asks for another representation, through `Accept` or anything else, sends
/// its own.
fn flight_key(parts: &Parts) -> String {
    let mut key = parts.uri.to_string();
    for (name, value) in &parts.headers {
        write!(key, "\n{name}: {}", value.as_bytes().escape_ascii()).ok();
    }
    key
}

fn key(url: &str) -> String {
    Sha256::digest(url.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn cache_entry(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.len() == 64 && name.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn read(body: AsyncBody) -> Result<Option<Vec<u8>>> {
    match body.0 {
        Inner::Empty => Ok(None),
        Inner::Bytes(mut cursor) => {
            let mut bytes = Vec::new();
            cursor.read_to_end(&mut bytes)?;
            Ok(Some(bytes))
        }
        Inner::AsyncReader(_) => Err(anyhow!("streaming request bodies are not supported")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aged(path: &Path, age: Duration) {
        OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(SystemTime::now() - age))
            .unwrap();
    }

    fn modified(path: &Path) -> SystemTime {
        fs::metadata(path).unwrap().modified().unwrap()
    }

    /// A GET that carries a body has an answer of its own, so it neither shares a flight nor
    /// reads or fills the disk cache, while one without a body does.
    #[test]
    fn a_get_with_a_body_is_not_shared() {
        let get = || {
            Request::get("https://example.com/cover")
                .body(())
                .unwrap()
                .into_parts()
                .0
        };
        assert!(shareable(&get(), None));
        assert!(shareable(&get(), Some(&[][..])));
        assert!(!shareable(&get(), Some(&b"query"[..])));
    }

    /// An address can come from another member of a session, so nothing here answers for it.
    #[test]
    fn a_picture_is_never_asked_of_this_machine() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let client = Client::with_cache(runtime.handle().clone(), None);
        for host in ["127.0.0.1", "localhost"] {
            let url = format!("http://{host}:{port}/cover");
            let answer = runtime.block_on(client.get(&url, ().into(), true));
            assert!(answer.is_err(), "{host}");
        }
        let asked = listener.accept();
        assert_eq!(asked.unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn reads_a_cached_image_and_refreshes_a_stale_age() {
        let root = tempfile::tempdir().unwrap();
        let cache =
            DiskCache::new(root.path().to_path_buf(), 32, Duration::from_secs(86_400)).unwrap();
        cache.put("https://example.com/cover", b"image");

        let path = cache.path("https://example.com/cover");
        aged(&path, CACHE_TOUCH * 2);
        let old = modified(&path);

        assert_eq!(
            cache.get("https://example.com/cover"),
            Some(b"image".to_vec())
        );
        assert!(modified(&path) > old);
    }

    #[test]
    fn removes_expired_images() {
        let root = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(root.path().to_path_buf(), 32, Duration::from_secs(60)).unwrap();
        cache.put("expired", b"old");
        let expired = cache.path("expired");
        aged(&expired, Duration::from_secs(120));
        cache.sweep();

        assert!(!expired.exists());
    }

    #[test]
    fn evicts_the_least_recently_used_image_at_the_size_limit() {
        let root = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(root.path().to_path_buf(), 6, Duration::from_secs(60)).unwrap();
        cache.put("old", b"old");
        let old = cache.path("old");
        aged(&old, Duration::from_secs(30));
        cache.put("new", b"fresh");

        assert!(!old.exists());
        assert_eq!(cache.get("new"), Some(b"fresh".to_vec()));
        assert!(lock(&cache.ledger).bytes.unwrap() <= 6);
    }
}
