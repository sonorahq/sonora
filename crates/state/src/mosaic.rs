use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
pub(crate) use archive::mosaic::{TILES, cache};
use futures::AsyncReadExt as _;
use gpui::http_client::{AsyncBody, HttpClient};
use gpui::{Context, Task};
use music::ItemId;
use tokio::sync::Semaphore;

/// In-flight mosaic work keyed by the playlist it serves.
pub(crate) type Tasks = HashMap<ItemId, Rc<Task<()>>>;

type Store<E> = fn(&mut E) -> &mut Tasks;
type Paint<E> = fn(&mut E, ItemId, u32, Vec<String>, &mut Context<E>);

/// Fetches covers once for a group. A superseded row is skipped even if other rows in its
/// batch are still waiting for the result.
pub(crate) fn fetch_covers<E: 'static>(
    io: &crate::Io,
    client: Arc<dyn music::MusicApi>,
    wanted: Vec<(ItemId, u32)>,
    throttle: Option<&'static Semaphore>,
    store: Store<E>,
    apply: Paint<E>,
    cx: &mut Context<E>,
) -> Tasks {
    if wanted.is_empty() {
        return HashMap::new();
    }
    let ids: Vec<String> = wanted.iter().map(|(id, _)| id.to_string()).collect();
    let keys = wanted.clone();
    let task = Rc::new_cyclic(|batch| {
        let batch = batch.clone();
        io.load(
            async move {
                let _turn = match throttle {
                    Some(limit) => Some(limit.acquire().await?),
                    None => None,
                };
                Ok(client.playlist_cover_batch(&ids, TILES).await)
            },
            move |this, result, cx| {
                let Some(batch) = batch.upgrade() else { return };
                let mut covers = result
                    .unwrap_or_else(|error| {
                        log::warn!("mosaic: cannot read playlist covers: {error:#}");
                        Vec::new()
                    })
                    .into_iter();
                for (id, stamp) in wanted {
                    let result = covers.next();
                    let pending = store(this);
                    if !pending
                        .get(&id)
                        .is_some_and(|task| Rc::ptr_eq(task, &batch))
                    {
                        continue;
                    }
                    pending.remove(&id);
                    match result {
                        Some(Ok(covers)) => apply(this, id, stamp, covers, cx),
                        Some(Err(error)) => {
                            log::warn!("mosaic: cannot read playlist covers: {error:#}")
                        }
                        None => {}
                    }
                }
            },
            cx,
        )
    });
    keys.into_iter().map(|(id, _)| (id, task.clone())).collect()
}

/// Builds artwork for a playlist after its cover URLs arrive.
pub(crate) fn paint<E: 'static>(
    io: &crate::Io,
    id: ItemId,
    stamp: u32,
    covers: Vec<String>,
    store: Store<E>,
    apply: fn(&mut E, &ItemId, String),
    cx: &mut Context<E>,
) -> Rc<Task<()>> {
    let http = cx.http_client();
    let built_for = id.clone();
    Rc::new_cyclic(|task| {
        let task = task.clone();
        io.load(
            async move { build(http, built_for.as_str(), stamp, covers).await },
            move |this, result, cx| {
                let Some(task) = task.upgrade() else { return };
                let pending = store(this);
                if !pending
                    .get(&id)
                    .is_some_and(|active| Rc::ptr_eq(active, &task))
                {
                    return;
                }
                pending.remove(&id);
                match result {
                    Ok(cover) => {
                        apply(this, &id, cover);
                        cx.notify();
                    }
                    Err(error) => log::warn!("mosaic: cannot build playlist artwork: {error:#}"),
                }
            },
            cx,
        )
    })
}

/// Builds the mosaic of a playlist from covers read through the app's own client, whose cache holds
/// most of them already.
pub(crate) async fn build(
    http: Arc<dyn HttpClient>,
    id: &str,
    stamp: u32,
    covers: Vec<String>,
) -> Result<String> {
    archive::mosaic::build(id, stamp, covers, |url| {
        let http = http.clone();
        async move { fetch(&http, &url).await }
    })
    .await
}

/// The picture for the list `key` names out of those of `covers` that differ, see
/// [`archive::mosaic::collage`].
pub(crate) async fn collage(
    http: Arc<dyn HttpClient>,
    key: &str,
    covers: Vec<String>,
) -> Result<String> {
    archive::mosaic::collage(key, covers, |url| {
        let http = http.clone();
        async move { fetch(&http, &url).await }
    })
    .await
}

async fn fetch(http: &Arc<dyn HttpClient>, url: &str) -> Result<Vec<u8>> {
    let mut response = http
        .get(url, AsyncBody::empty(), true)
        .await
        .context("cannot fetch a cover")?;
    if !response.status().is_success() {
        bail!("a cover request answered {}", response.status());
    }

    let mut bytes = Vec::new();
    response
        .body_mut()
        .read_to_end(&mut bytes)
        .await
        .context("cannot read a cover")?;

    Ok(bytes)
}
