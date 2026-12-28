//! The pictures found for a provider's genres as `cache.sqlite` keeps them.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use music::ItemId;
use serde::Deserialize;

/// How long the pictures found for a provider's genres are reused before they are looked up again.
const KEEP_COVERS: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The pictures found for a provider's genres by genre id, with `None` for a genre known to have
/// none.
pub type Covers = HashMap<ItemId, Option<String>>;

/// The pictures a provider's genres were last dressed with, as `cache.sqlite` keeps them.
#[derive(Deserialize)]
struct Stored {
    saved: u64,
    covers: Covers,
}

/// The genre pictures stored for the provider `slug`, or none when they are missing, unreadable
/// or older than `KEEP_COVERS`. It blocks on sqlite.
pub fn remembered(cache: &storage::Cache, slug: &str) -> Covers {
    let stored = cache.read(&covers_key(slug), |text| {
        serde_json::from_str::<Stored>(text).ok()
    });
    match stored {
        Ok(Some(Some(stored))) if now().saturating_sub(stored.saved) < KEEP_COVERS.as_secs() => {
            stored.covers
        }
        Ok(_) => Covers::new(),
        Err(error) => {
            log::warn!("genres: {error:#}");
            Covers::new()
        }
    }
}

/// Stores the genre pictures found for the provider `slug`, replacing what was kept before. It
/// blocks on sqlite.
pub fn remember(cache: &storage::Cache, slug: &str, covers: &Covers) {
    let saved = now();
    let value = serde_json::json!({ "saved": saved, "covers": covers }).to_string();
    if let Err(error) = cache.write(&covers_key(slug), &value, saved as i64) {
        log::warn!("genres: {error:#}");
    }
}

fn covers_key(slug: &str) -> String {
    format!("genre-covers/{slug}")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
