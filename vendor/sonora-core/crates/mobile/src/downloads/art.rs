//! The covers of what is downloaded, as files the app shows without a network.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use ring::digest;
use spotify::SpotifyProvider;

use super::store::Store;
use crate::covers::{Covers, blank};

/// How long one cover may take to arrive.
const PATIENCE: Duration = Duration::from_secs(60);

/// Files are named after the cover's address without its sign-in values, so a new sign-in finds
/// them again.
pub(super) struct Art {
    folder: PathBuf,
    covers: Arc<Covers>,
    store: Arc<Store>,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    /// The large address of each cover, both without their sign-in values.
    pairs: HashMap<String, String>,
    files: HashSet<String>,
}

impl Art {
    pub fn new(folder: PathBuf, covers: Arc<Covers>, store: Arc<Store>) -> Self {
        if let Err(error) = std::fs::create_dir_all(&folder) {
            log::error!("downloads: no folder for covers: {error}");
        }
        let names = std::fs::read_dir(&folder).into_iter().flatten().flatten();
        let held = Held {
            pairs: store.covers().into_iter().collect(),
            files: names
                .filter_map(|entry| entry.file_name().into_string().ok())
                .collect(),
        };
        Self {
            folder,
            covers,
            store,
            held: Mutex::new(held),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The file with the picture at `address`, when it came with a download. A list may name another
    /// size of a Spotify cover than the download did, so the large one stands for all of them.
    pub fn file(&self, address: &str) -> Option<PathBuf> {
        self.stored(address)
            .or_else(|| self.stored(&SpotifyProvider::large_at(address)?))
    }

    fn stored(&self, address: &str) -> Option<PathBuf> {
        let name = name(&blank(address));
        self.held()
            .files
            .contains(&name)
            .then(|| self.folder.join(name))
    }

    /// The large address that belongs to `cover` of the account `slug`, for when its service
    /// cannot be asked.
    pub fn large(&self, slug: &str, cover: &str) -> Option<String> {
        let paired = self.held().pairs.get(&blank(cover)).cloned();
        let Some(large) = paired else {
            return SpotifyProvider::large_at(cover).filter(|large| self.stored(large).is_some());
        };
        Some(self.covers.signed(slug, &large).unwrap_or(large))
    }

    pub fn has(&self, cover: &str) -> bool {
        self.held().pairs.contains_key(&blank(cover))
    }

    /// Fetches a cover and its large size.
    pub async fn fetch(&self, cover: &str, large: &str) -> Result<()> {
        for address in [cover, large] {
            if self.stored(address).is_none() {
                self.save(address).await?;
            }
        }
        let (cover, large) = (blank(cover), blank(large));
        self.held().pairs.insert(cover.clone(), large.clone());
        self.store.pair_covers(cover, large);
        Ok(())
    }

    async fn save(&self, address: &str) -> Result<()> {
        let bytes = music::picture::get(address, PATIENCE).await?;
        ensure!(!bytes.is_empty(), "the cover is empty");
        let name = name(&blank(address));
        let (file, fresh) = (
            self.folder.join(&name),
            self.folder.join(format!("{name}.new")),
        );
        tokio::task::spawn_blocking(move || {
            std::fs::write(&fresh, &bytes)?;
            std::fs::rename(&fresh, &file)
        })
        .await?
        .context("cannot write a cover")?;
        self.held().files.insert(name);
        Ok(())
    }

    /// Removes every cover that none of `used` needs. Waits for the disk.
    pub fn sweep(&self, used: &[String]) {
        let used: HashSet<String> = used.iter().map(|cover| blank(cover)).collect();
        let (gone, files) = {
            let mut held = self.held();
            let gone: Vec<String> = held
                .pairs
                .keys()
                .filter(|small| !used.contains(*small))
                .cloned()
                .collect();
            for small in &gone {
                held.pairs.remove(small);
            }
            let kept: HashSet<String> = held
                .pairs
                .iter()
                .flat_map(|(small, large)| [name(small), name(large)])
                .collect();
            let files: Vec<String> = held.files.difference(&kept).cloned().collect();
            held.files.retain(|file| kept.contains(file));
            (gone, files)
        };
        if !gone.is_empty() {
            self.store.unpair_covers(gone);
        }
        for file in files {
            std::fs::remove_file(self.folder.join(file)).ok();
        }
    }
}

fn name(address: &str) -> String {
    let hash = digest::digest(&digest::SHA256, address.as_bytes());
    hash.as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
