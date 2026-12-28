//! How a provider's own listening history joins the plays kept here.

use std::collections::HashSet;

use anyhow::Result;
use music::{Track, TrackId};

/// How many plays of one account the history keeps, on disk and in the list.
pub const LOCAL_LIMIT: usize = 5000;

/// Folds the provider's cross-device recently played into the local play log. The timestamped
/// local log leads, so whatever just played here stays on top. Played-elsewhere tracks fold in
/// after, deduped, in the provider's newest-first order. A failed fetch folds in nothing, and
/// no more than `limit` plays come back.
pub fn merge_recent(recent: Result<Vec<Track>>, mut local: Vec<Track>, limit: usize) -> Vec<Track> {
    let mut recent = recent.unwrap_or_else(|error| {
        log::warn!("history: cannot load the provider's recently played: {error:#}");
        Vec::new()
    });
    local.truncate(limit);
    let fresh: Vec<bool> = {
        let mut seen: HashSet<&TrackId> =
            local.iter().filter_map(|track| track.id.as_ref()).collect();
        recent
            .iter()
            .map(|track| track.id.as_ref().is_some_and(|id| seen.insert(id)))
            .collect()
    };
    let mut fresh = fresh.into_iter();
    recent.retain(|_| fresh.next().unwrap_or(false));
    recent.truncate(limit - local.len());
    local.reserve_exact(recent.len());
    local.extend(recent);
    local
}

/// Drops every play after the first of the same track at the same time, keeping the order.
pub fn dedupe(plays: &mut Vec<Track>) {
    let first: Vec<bool> = {
        let mut seen = HashSet::new();
        plays
            .iter()
            .map(|track| seen.insert((track.id.as_ref(), track.added_at)))
            .collect()
    };
    let mut first = first.into_iter();
    plays.retain(|_| first.next().unwrap_or(true));
}
