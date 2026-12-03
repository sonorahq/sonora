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
use futures::future::{BoxFuture, Shared};
use gpui::http_client::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, COOKIE, RANGE};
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

pub struct Client {
    inner: reqwest::Client,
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
        let _guard = handle.enter();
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
            inner: music::tls::preconfigure(reqwest::Client::builder())
                .user_agent(USER_AGENT)
                .build()
                .unwrap_or_default(),
            handle: handle.clone(),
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
        let client = self.inner.clone();
        let handle = self.handle.clone();
        let cache = self.cache.clone();
        let flights = self.flights.clone();

        Box::pin(async move {
            let (parts, body) = request.into_parts();
            let body = read(body)?;
            let cacheable = parts.method == Method::GET
                && !parts.headers.contains_key(AUTHORIZATION)
                && !parts.headers.contains_key(COOKIE)
                && !parts.headers.contains_key(RANGE);

            let (status, bytes) = match cacheable {
                true => {
                    let key = flight_key(&parts);
                    let flight = {
                        let mut waiting = lock(&flights);
                        match waiting.get(&key) {
                            Some(flight) => flight.clone(),
                            None => {
                                let landing = Landing {
                                    flights: flights.clone(),
                                    key: key.clone(),
                                };
                                let task =
                                    handle.spawn(cached(client, parts, body, cache, landing));
                                let flight = async move {
                                    match task.await {
                                        Ok(fetched) => fetched.map_err(Arc::new),
                                        Err(error) => Err(Arc::new(anyhow!(error))),
                                    }
                                }
                                .boxed()
                                .shared();
                                waiting.insert(key, flight.clone());
                                flight
                            }
                        }
                    };
                    flight.await.map_err(|error| anyhow!("{error:#}"))?
                }
                false => {
                    let fetched = handle.spawn(async move {
                        fetch(&client, parts, body)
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
    client: reqwest::Client,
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

    let (status, bytes, keep) = fetch(&client, parts, body).await?;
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
/// keep: one the server did not mark private or not to be stored.
async fn fetch(
    client: &reqwest::Client,
    parts: Parts,
    body: Option<Vec<u8>>,
) -> Result<(StatusCode, Bytes, bool)> {
    let mut outgoing = client
        .request(parts.method, parts.uri.to_string())
        .headers(parts.headers);
    if let Some(body) = body {
        outgoing = outgoing.body(body);
    }

    let incoming = outgoing.send().await.map_err(reqwest::Error::without_url)?;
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
    let bytes = incoming.bytes().await?;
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

/// The most bytes the cache can hold, unknown until the first sweep has counted them, and when
/// the last sweep ran. Writes add to the total and only a sweep lowers it, so however a write or
/// a removal crosses a sweep, the total can only be left too high, which brings the next sweep
/// sooner.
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

    /// Drops every expired image and, once the cache holds more than `max_bytes`, the least
    /// recently used ones down to `low_bytes`, then counts what is left. A sweep already under
    /// way makes this one return at once. Writes that land meanwhile are added on top of the
    /// count, since it may have passed their files, and when they take the cache back over
    /// `max_bytes` this sweep goes round again for them, since each skipped its own.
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    use futures::AsyncReadExt as _;
    use gpui::http_client::http::header::ACCEPT;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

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
    fn reads_a_recently_used_image_without_writing_its_age() {
        let root = tempfile::tempdir().unwrap();
        let cache =
            DiskCache::new(root.path().to_path_buf(), 32, Duration::from_secs(86_400)).unwrap();
        cache.put("https://example.com/cover", b"image");

        let path = cache.path("https://example.com/cover");
        aged(&path, Duration::from_secs(30));
        let recent = modified(&path);

        assert_eq!(
            cache.get("https://example.com/cover"),
            Some(b"image".to_vec())
        );
        assert_eq!(modified(&path), recent);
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

    #[test]
    fn evicts_down_to_the_low_mark_so_the_next_writes_sweep_nothing() {
        let root = tempfile::tempdir().unwrap();
        let cache =
            DiskCache::new(root.path().to_path_buf(), 40, Duration::from_secs(600)).unwrap();
        let urls: Vec<String> = (0..5).map(|index| format!("cover-{index}")).collect();
        for (index, url) in urls.iter().enumerate() {
            cache.put(url, &[0; 10]);
            aged(
                &cache.path(url),
                Duration::from_secs(100 - index as u64 * 10),
            );
        }

        // The fifth write took the cache to 50 bytes, past 40, and the sweep evicted the two
        // oldest images to come back to 30, under the low mark of 30, not one to land on 40.
        assert!(!cache.path(&urls[0]).exists());
        assert!(!cache.path(&urls[1]).exists());
        assert!(urls[2..].iter().all(|url| cache.path(url).exists()));
        assert_eq!(lock(&cache.ledger).bytes, Some(30));
        let swept = lock(&cache.ledger).swept;

        cache.put("cover-5", &[0; 10]);
        assert_eq!(lock(&cache.ledger).bytes, Some(40));
        assert_eq!(lock(&cache.ledger).swept, swept);
        assert!(cache.path(&urls[2]).exists());
    }

    #[test]
    fn reads_and_writes_while_a_sweep_holds_the_folder() {
        let root = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(root.path().to_path_buf(), 8, Duration::from_secs(600)).unwrap();
        cache.put("kept", b"image");

        // A sweep under way holds the folder. The write below takes the cache past its limit,
        // so it would sweep too, and leaves that to the one already running instead of waiting.
        let sweeping = cache.sweeping.lock().unwrap();
        assert_eq!(cache.get("kept"), Some(b"image".to_vec()));
        cache.put("written", b"other");
        assert_eq!(cache.get("written"), Some(b"other".to_vec()));
        assert_eq!(cache.get("kept"), Some(b"image".to_vec()));
        assert_eq!(lock(&cache.ledger).bytes, Some(10));
        drop(sweeping);
    }

    #[test]
    fn counts_a_write_that_lands_after_a_sweep_counted_the_folder() {
        let root = tempfile::tempdir().unwrap();
        let cache =
            DiskCache::new(root.path().to_path_buf(), 64, Duration::from_secs(600)).unwrap();
        cache.put("kept", b"image");

        // The steps of one sweep, with a write landing after its count and before its total.
        lock(&cache.ledger).landed = Some(0);
        let kept = cache.scan();
        cache.put("written", b"other");
        assert!(!cache.settle(&mut lock(&cache.ledger), kept));

        assert_eq!(kept, Some(5));
        assert_eq!(lock(&cache.ledger).bytes, Some(10));
        assert_eq!(lock(&cache.ledger).landed, None);
        cache.sweep();
        assert_eq!(lock(&cache.ledger).bytes, Some(10));
    }

    #[test]
    fn sweeps_again_when_writes_during_a_sweep_pass_the_limit() {
        let root = tempfile::tempdir().unwrap();
        let cache =
            DiskCache::new(root.path().to_path_buf(), 16, Duration::from_secs(600)).unwrap();
        cache.put("old", &[0; 10]);
        aged(&cache.path("old"), Duration::from_secs(60));

        // A sweep counts 10 bytes, and a write past the limit leaves its own sweep to that one,
        // which has to go round again rather than settle over the limit.
        let sweeping = cache.sweeping.lock().unwrap();
        lock(&cache.ledger).landed = Some(0);
        let kept = cache.scan();
        cache.put("new", &[0; 10]);
        assert!(cache.settle(&mut lock(&cache.ledger), kept));
        drop(sweeping);

        cache.sweep();
        assert!(!cache.path("old").exists());
        assert_eq!(lock(&cache.ledger).bytes, Some(10));
    }

    #[test]
    fn serves_many_readers_and_writers_at_once() {
        let root = tempfile::tempdir().unwrap();
        let cache = Arc::new(
            DiskCache::new(root.path().to_path_buf(), 1 << 20, Duration::from_secs(600)).unwrap(),
        );
        cache.put("shared", b"cover");
        let threads: Vec<_> = (0..16)
            .map(|index| {
                let cache = cache.clone();
                std::thread::spawn(move || {
                    for round in 0..50 {
                        assert_eq!(cache.get("shared"), Some(b"cover".to_vec()));
                        cache.put(&format!("cover-{index}-{round}"), &[index as u8; 64]);
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }

        assert_eq!(lock(&cache.ledger).bytes, Some(5 + 16 * 50 * 64));
    }

    /// Serves one small PNG to every connection after a pause, counting the connections.
    async fn slow_image_server(served: Arc<AtomicUsize>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                served.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut request = [0; 1024];
                    let _ = socket.read(&mut request).await;
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    let body = b"\x89PNG fake";
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: image/png\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                });
            }
        });
        format!("http://{address}/cover.png")
    }

    #[test]
    fn coalesces_concurrent_requests_for_one_image() {
        rustls::crypto::ring::default_provider()
            .install_default()
            .ok();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let root = tempfile::tempdir().unwrap();
        let served = Arc::new(AtomicUsize::new(0));
        let url = runtime.block_on(slow_image_server(served.clone()));
        let client = Arc::new(Client::with_cache(
            runtime.handle().clone(),
            Some(root.path().to_path_buf()),
        ));

        let bodies = runtime.block_on(async {
            let requests = (0..20).map(|_| {
                let client = client.clone();
                let url = url.clone();
                async move {
                    let request = Request::get(url).body(AsyncBody::empty()).unwrap();
                    let mut response = client.send(request).await.unwrap();
                    let mut body = Vec::new();
                    response.body_mut().read_to_end(&mut body).await.unwrap();
                    body
                }
            });
            futures::future::join_all(requests).await
        });

        assert_eq!(served.load(Ordering::SeqCst), 1);
        assert!(bodies.iter().all(|body| body == b"\x89PNG fake"));
        // Once its image is on disk the url leaves the flights, and the next request reads it
        // from there rather than from the server.
        runtime.block_on(async {
            for _ in 0..100 {
                if lock(&client.flights).is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        assert!(lock(&client.flights).is_empty());
        let again = runtime.block_on(async {
            let request = Request::get(url.clone()).body(AsyncBody::empty()).unwrap();
            client.send(request).await.unwrap().status()
        });
        assert_eq!(again, StatusCode::OK);
        assert_eq!(served.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn sends_its_own_request_for_another_representation() {
        rustls::crypto::ring::default_provider()
            .install_default()
            .ok();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let served = Arc::new(AtomicUsize::new(0));
        let url = runtime.block_on(slow_image_server(served.clone()));
        let client = Arc::new(Client::with_cache(runtime.handle().clone(), None));

        runtime.block_on(async {
            let requests = ["image/png", "application/json", "image/png"].map(|accept| {
                let request = Request::get(url.clone())
                    .header(ACCEPT, accept)
                    .body(AsyncBody::empty())
                    .unwrap();
                client.send(request)
            });
            for response in futures::future::join_all(requests).await {
                assert_eq!(response.unwrap().status(), StatusCode::OK);
            }
        });

        assert_eq!(served.load(Ordering::SeqCst), 2);
    }
}
