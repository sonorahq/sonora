//! Songs a playlist could take in, for the listener to add one by one. They come from where smart
//! shuffle gets its own: the service's recommendations first, and the radio of the playlist after
//! them or in their place.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use logic::smart::Supply;
use logic::station::{unheard, unrepeated};
use music::{Track, TrackId};
use sonora_core::CoreError;
use tauri::State;

use crate::Core;

/// How often one call asks the service at most. A radio may open with songs the playlist has.
const DRAWS: usize = 5;
/// How many playlists are remembered, beyond which all of them start over.
const POOLS: usize = 12;

/// What was drawn for one playlist.
#[derive(Default)]
struct Pool {
    supply: Supply,
    /// Drawn and not shown yet.
    waiting: VecDeque<Track>,
    /// Every song drawn so far, so none is shown twice.
    dealt: HashSet<TrackId>,
}

/// The pools of the playlists by their account and id.
#[derive(Default)]
pub(crate) struct Suggestions(Mutex<Pools>);

/// Each has a lock of its own, which is held while the service is asked, so two calls for one playlist
/// never deal from the same songs.
type Pools = HashMap<(String, String), Arc<tokio::sync::Mutex<Pool>>>;

/// The next `count` songs that go with a playlist whose songs are `held`. Each call answers with new
/// ones, and with none when the service recommends nothing.
#[tauri::command]
pub(crate) async fn suggest_songs(
    core: State<'_, Core>,
    suggestions: State<'_, Suggestions>,
    provider: String,
    id: String,
    held: Vec<String>,
    count: usize,
) -> Result<Vec<sonora_core::Track>, CoreError> {
    let core = &core.0;
    let key = (provider.clone(), id.clone());
    let pool = {
        let mut pools = suggestions
            .0
            .lock()
            .unwrap_or_else(|held| held.into_inner());
        if pools.len() >= POOLS && !pools.contains_key(&key) {
            pools.clear();
        }
        pools.entry(key).or_default().clone()
    };
    let mut pool = pool.lock().await;
    let ids: HashSet<TrackId> = held.iter().map(|id| TrackId::from(id.as_str())).collect();
    let songs = core.known_songs(&provider, &held);
    pool.waiting
        .retain(|track| track.id.as_ref().is_some_and(|id| !ids.contains(id)));

    let mut failed = None;
    for _ in 0..DRAWS {
        if pool.waiting.len() >= count {
            break;
        }
        let Some(source) = pool.supply.next().cloned() else {
            break;
        };
        let (mut tracks, next) = match core
            .draw_suggestions(provider.clone(), id.clone(), source)
            .await
        {
            Ok(Some(drawn)) => drawn,
            Ok(None) => break,
            Err(error) => {
                failed = Some(error);
                break;
            }
        };
        unheard(&mut tracks, &ids);
        unheard(&mut tracks, &pool.dealt);
        unrepeated(&mut tracks, songs.iter().chain(&pool.waiting));
        pool.supply.landed(tracks.len(), next);
        pool.dealt
            .extend(tracks.iter().filter_map(|track| track.id.clone()));
        pool.waiting.extend(tracks);
    }
    let dealt: Vec<_> = (0..count).map_while(|_| pool.waiting.pop_front()).collect();
    if pool.supply.next().is_none() && pool.waiting.is_empty() {
        // Everything was shown, so the next call may start over.
        *pool = Pool::default();
    }
    match failed {
        Some(error) if dealt.is_empty() => Err(error),
        _ => Ok(core.copies(&provider, &dealt)),
    }
}
