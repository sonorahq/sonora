use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use archive::history::Store;
use artwork::charts::charted_covers;
use futures::future::join_all;
use gpui::http_client::{AsyncBody, HttpClient};
use gpui::{Context, Entity, SharedString, Task};
use serde::{Deserialize, Serialize};
use storage::Cache;

use crate::history::HistoryEdited;
use crate::{History, HistoryState, Io, Network, Reconnected, Sonora};

/// How many covers the gallery holds.
pub const GALLERY: usize = 9;
/// How many covers of the history are looked at for ones that load.
const CANDIDATES: usize = 3 * GALLERY;
/// The fewest different covers worth showing. The places left over repeat them.
const LEAST: usize = 5;
/// Where the covers of the chart are cached and for how many seconds.
const CHARTED: &str = "charted-covers";
const CHARTED_FOR: u64 = 7 * 24 * 60 * 60;
/// How long to wait before looking again after there was nothing to show.
const AGAIN: Duration = Duration::from_secs(30);
/// The scheme of a cover that is a file on this computer.
const FILE: &str = "file://";

/// What the gallery has to show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Showing {
    #[default]
    Looking,
    /// Exactly [`GALLERY`] covers, all of them already on this computer.
    Covers(Rc<[SharedString]>),
    /// Too few covers could be loaded, as on a first launch without a network.
    Nothing,
}

/// The covers beside the invitation to a Sonora account: the albums the listener played last on any
/// service, then those of the chart. They are picked once per launch, so they stay put while music
/// plays. They are picked again after the history was cleared or stopped following an account, and after
/// there was nothing to show.
pub struct Gallery {
    history: Entity<History>,
    showing: Showing,
    wanted: bool,
    load: Option<Task<()>>,
    /// When there was nothing to show.
    failed: Option<Instant>,
    /// Whether the history had plays and whether it was that of a whole account, to notice when that ends.
    filled: bool,
    everywhere: bool,
}

/// The covers of the chart as the cache keeps them.
#[derive(Default, Serialize, Deserialize)]
struct Charted {
    saved_at: u64,
    covers: Vec<String>,
}

impl Gallery {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let sonora = Sonora::global(cx);
        let (history, network) = (sonora.history.clone(), sonora.network.clone());
        cx.observe(&history, |this, history, cx| {
            let history = history.read(cx);
            let filled = !history.tracks().is_empty();
            let everywhere = history.everywhere();
            let cleared = this.filled && !filled;
            let left = this.everywhere && !everywhere;
            (this.filled, this.everywhere) = (filled, everywhere);
            match cleared || left {
                true => this.reset(cx),
                false => this.pick(cx),
            }
        })
        .detach();
        // the list empties before the log does, so what was picked in between is dropped as well
        cx.subscribe(&history, |this, history, _: &HistoryEdited, cx| {
            if history.read(cx).tracks().is_empty() {
                this.reset(cx);
            }
        })
        .detach();
        cx.subscribe(&network, |this, _, _: &Reconnected, cx| {
            if this.failed.take().is_some() {
                this.load = None;
                this.pick(cx);
            }
        })
        .detach();
        Self {
            history,
            showing: Showing::default(),
            wanted: false,
            load: None,
            failed: None,
            filled: false,
            everywhere: false,
        }
    }

    /// Drops the covers. They are picked anew once they are wanted again.
    fn reset(&mut self, cx: &mut Context<Self>) {
        self.showing = Showing::Looking;
        self.wanted = false;
        self.load = None;
        self.failed = None;
        cx.notify();
    }

    pub fn showing(&self) -> &Showing {
        &self.showing
    }

    /// Picks the covers unless that was done already. Nothing is asked of the network before.
    pub fn want(&mut self, cx: &mut Context<Self>) {
        self.wanted = true;
        if self.failed.is_some_and(|failed| failed.elapsed() > AGAIN) {
            self.failed = None;
            self.load = None;
        }
        self.pick(cx);
    }

    fn pick(&mut self, cx: &mut Context<Self>) {
        let history = self.history.read(cx);
        // the plays of an account that is being left are still in the log
        let busy = history.everywhere() || *history.state() == HistoryState::Loading;
        if !self.wanted || self.load.is_some() || busy {
            return;
        }
        let store = history.store();
        let recent = history
            .tracks()
            .iter()
            .filter_map(|track| track.cover.as_deref().map(str::to_owned))
            .collect();
        let http = cx.http_client();
        let online = !Network::lost(cx);
        self.load = Some(Io::global(cx).load(
            async move { Ok(gather(store, recent, http, online).await) },
            |this: &mut Self, covers, cx| {
                this.showing = match covers {
                    Ok(covers) if !covers.is_empty() => {
                        Showing::Covers(covers.into_iter().map(SharedString::from).collect())
                    }
                    _ => {
                        this.failed = Some(Instant::now());
                        Showing::Nothing
                    }
                };
                cx.notify();
            },
            cx,
        ));
    }
}

/// [`GALLERY`] covers that load, or none.
async fn gather(
    store: Store,
    recent: Vec<String>,
    http: Arc<dyn HttpClient>,
    online: bool,
) -> Vec<String> {
    let logged = tokio::task::spawn_blocking(move || store.covers(CANDIDATES)).await;
    let mut played = match logged {
        Ok(Ok(covers)) => covers,
        Ok(Err(error)) => {
            log::warn!("gallery: cannot read the covers of the history: {error:#}");
            Vec::new()
        }
        Err(_) => Vec::new(),
    };
    append(&mut played, recent);
    played.truncate(CANDIDATES);

    let mut covers = Vec::new();
    load(&http, played, &mut covers).await;
    if covers.len() < GALLERY {
        load(&http, charted(online).await, &mut covers).await;
    }
    fill(covers)
}

/// Adds the covers of `more` that `covers` does not have.
fn append(covers: &mut Vec<String>, more: Vec<String>) {
    for cover in more {
        if !covers.contains(&cover) {
            covers.push(cover);
        }
    }
}

/// Repeats the covers until there are [`GALLERY`], or drops them when they are too few for that.
fn fill(covers: Vec<String>) -> Vec<String> {
    if covers.len() < LEAST {
        return Vec::new();
    }
    covers.into_iter().cycle().take(GALLERY).collect()
}

/// Adds the first of `candidates` that load to `covers` until it is full. Loading goes through the
/// client the app draws pictures with, whose disk cache then holds them, so a cover that was seen
/// before loads without a network.
async fn load(http: &Arc<dyn HttpClient>, candidates: Vec<String>, covers: &mut Vec<String>) {
    let mut candidates = candidates
        .into_iter()
        .filter(|cover| !covers.contains(cover))
        .collect::<Vec<_>>()
        .into_iter();
    while covers.len() < GALLERY {
        let batch: Vec<String> = candidates.by_ref().take(GALLERY - covers.len()).collect();
        if batch.is_empty() {
            return;
        }
        let loaded = join_all(batch.iter().map(|cover| loads(http, cover))).await;
        let good = batch.into_iter().zip(loaded).filter(|(_, loaded)| *loaded);
        covers.extend(good.map(|(cover, _)| cover));
    }
}

async fn loads(http: &Arc<dyn HttpClient>, cover: &str) -> bool {
    if let Some(path) = cover.strip_prefix(FILE) {
        return tokio::fs::try_exists(path).await.unwrap_or(false);
    }
    match http.get(cover, AsyncBody::empty(), true).await {
        Ok(answer) => answer.status().is_success(),
        Err(_) => false,
    }
}

/// The covers of the chart, asked for once a week. Without a network, or when the chart cannot be
/// read, the ones cached before still serve.
async fn charted(online: bool) -> Vec<String> {
    let kept = tokio::task::spawn_blocking(|| {
        let read = |text: &str| serde_json::from_str::<Charted>(text).ok();
        Cache::standard().read(CHARTED, read)
    });
    let kept = match kept.await {
        Ok(Ok(kept)) => kept.flatten().unwrap_or_default(),
        _ => Charted::default(),
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if !online || now.saturating_sub(kept.saved_at) < CHARTED_FOR {
        return kept.covers;
    }
    match charted_covers(GALLERY).await {
        Ok(covers) if !covers.is_empty() => {
            let fresh = Charted {
                saved_at: now,
                covers: covers.clone(),
            };
            tokio::task::spawn_blocking(move || {
                let Ok(text) = serde_json::to_string(&fresh) else {
                    return;
                };
                if let Err(error) = Cache::standard().write(CHARTED, &text, now as i64) {
                    log::warn!("gallery: cannot cache the chart: {error:#}");
                }
            });
            covers
        }
        Ok(_) => kept.covers,
        Err(error) => {
            log::warn!("gallery: cannot read the chart: {error:#}");
            kept.covers
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covers(count: usize) -> Vec<String> {
        (0..count).map(|cover| cover.to_string()).collect()
    }

    #[test]
    fn a_few_covers_repeat_and_too_few_show_nothing() {
        assert_eq!(fill(covers(GALLERY)), covers(GALLERY));
        assert_eq!(
            fill(covers(LEAST)),
            ["0", "1", "2", "3", "4", "0", "1", "2", "3"]
        );
        assert!(fill(covers(LEAST - 1)).is_empty());
    }
}
