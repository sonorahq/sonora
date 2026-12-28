//! The playlists that were opened last and the copies of them on the disk, which change together and
//! in one order.

use std::collections::HashMap;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Context as _, Result};
use archive::playlist_pages::{self, PlaylistPages, Stamp};
use music::{ItemId, PlaylistDetail};

use crate::covers::Covers;
use crate::guard::attempt;
use crate::library::Covered as _;
use crate::opened::Rows;

type Job = Box<dyn FnOnce(&Disk) + Send>;

/// The playlists as the pages last had them. Every change goes to memory and, in the same breath,
/// into the line of one thread that writes the disk, so a late write never undoes a later one.
pub(crate) struct Playlists {
    held: Mutex<Held>,
    jobs: Sender<Job>,
}

#[derive(Default)]
struct Held {
    lists: Rows<Arc<PlaylistDetail>>,
    /// How often each account was forgotten.
    left: HashMap<String, u64>,
    /// How often a playlist of any account changed in a way nobody could follow.
    lost: u64,
}

/// When a read began, which tells whether its answer still counts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Moment {
    left: u64,
    lost: u64,
}

impl Held {
    fn moment(&self, slug: &str) -> Moment {
        Moment {
            left: self.left.get(slug).copied().unwrap_or_default(),
            lost: self.lost,
        }
    }
}

impl Playlists {
    pub fn new(cache: storage::Cache, covers: Arc<Covers>) -> Self {
        let (jobs, asked) = mpsc::channel::<Job>();
        let disk = Disk { cache, covers };
        std::thread::Builder::new()
            .name("playlists".into())
            .spawn(move || {
                for job in asked {
                    attempt(|| job(&disk));
                }
            })
            .inspect_err(|error| log::error!("playlists: cannot start: {error}"))
            .ok();
        Self {
            held: Mutex::default(),
            jobs,
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self, job: impl FnOnce(&Disk) + Send + 'static) {
        self.jobs.send(Box::new(job)).ok();
    }

    /// Puts what is held of a playlist on the disk too, or takes it off when that is not all of
    /// it. It is called with the lock still held.
    fn store(&self, slug: &str, id: &str, detail: &Arc<PlaylistDetail>) {
        let (slug, id, detail) = (slug.to_owned(), id.to_owned(), detail.clone());
        self.write(move |disk| disk.keep(&slug, &id, &detail));
    }

    pub fn moment(&self, slug: &str) -> Moment {
        self.held().moment(slug)
    }

    /// Whether the account that was there at `since` still is.
    pub fn stays(&self, slug: &str, since: Moment) -> bool {
        self.moment(slug).left == since.left
    }

    pub fn get(&self, slug: &str, id: &str) -> Option<Arc<PlaylistDetail>> {
        self.held().lists.look(slug, id).cloned()
    }

    /// Holds what a read that began at `since` brought, unless the account is gone, and says
    /// whether it did.
    pub fn put(&self, slug: &str, id: &str, detail: &Arc<PlaylistDetail>, since: Moment) -> bool {
        let mut held = self.held();
        if held.moment(slug).left != since.left {
            return false;
        }
        held.lists.put(slug, id, detail.clone());
        if detail.continuation.is_none() {
            self.store(slug, id, detail);
        }
        true
    }

    /// Holds a copy that lies on this device anyway. One that is held already goes first, and so
    /// does any change since `since`.
    pub fn put_copy(
        &self,
        slug: &str,
        id: &str,
        detail: &Arc<PlaylistDetail>,
        since: Moment,
    ) -> bool {
        let mut held = self.held();
        if held.moment(slug) != since || held.lists.look(slug, id).is_some() {
            return false;
        }
        held.lists.put(slug, id, detail.clone());
        true
    }

    /// Puts `new` in the place of `old`, unless something else stands there by now.
    pub fn replace(
        &self,
        slug: &str,
        id: &str,
        old: &Arc<PlaylistDetail>,
        new: &Arc<PlaylistDetail>,
    ) -> bool {
        let mut held = self.held();
        if !held
            .lists
            .look(slug, id)
            .is_some_and(|kept| Arc::ptr_eq(kept, old))
        {
            return false;
        }
        held.lists.put(slug, id, new.clone());
        if new.continuation.is_none() {
            self.store(slug, id, new);
        }
        true
    }

    /// Changes what is held of a playlist and answers how it is now. Where `whole` is asked for, one
    /// that is not read to its end is dropped instead.
    pub fn amend(
        &self,
        slug: &str,
        id: &str,
        whole: bool,
        amend: impl FnOnce(&mut PlaylistDetail),
    ) -> Option<Arc<PlaylistDetail>> {
        let mut held = self.held();
        let taken = held.lists.take(slug, id);
        let Some(mut detail) = taken.filter(|detail| !whole || detail.continuation.is_none())
        else {
            self.lose(&mut held, slug, id);
            return None;
        };
        amend(Arc::make_mut(&mut detail));
        held.lists.put(slug, id, detail.clone());
        self.store(slug, id, &detail);
        Some(detail)
    }

    /// Drops a playlist, whose next look reads it anew.
    pub fn drop(&self, slug: &str, id: &str) {
        let mut held = self.held();
        held.lists.take(slug, id);
        self.lose(&mut held, slug, id);
    }

    fn lose(&self, held: &mut Held, slug: &str, id: &str) {
        held.lost += 1;
        let (slug, id) = (slug.to_owned(), ItemId::provider(id));
        self.write(move |disk| disk.pages(&slug).remove(&id));
    }

    /// Drops everything of an account, in memory and on the disk.
    pub fn forget(&self, slug: &str) {
        let mut held = self.held();
        held.lists.forget(slug);
        *held.left.entry(slug.to_owned()).or_default() += 1;
        let slug = slug.to_owned();
        self.write(move |disk| disk.pages(&slug).clear());
    }

    /// The copy of a playlist on the disk, once everything asked for before is written.
    pub async fn stored(&self, slug: &str, id: &str) -> Result<Option<PlaylistDetail>> {
        let (answer, answered) = tokio::sync::oneshot::channel();
        let (slug, id) = (slug.to_owned(), ItemId::provider(id));
        self.write(move |disk| {
            answer.send(disk.read(&slug, &id)).ok();
        });
        answered.await.context("the playlists have stopped")
    }
}

/// The copies in the caches folder, whose covers carry no sign-in. Everything here blocks.
struct Disk {
    cache: storage::Cache,
    covers: Arc<Covers>,
}

impl Disk {
    fn pages(&self, slug: &str) -> PlaylistPages {
        PlaylistPages::new(self.cache.clone(), slug)
    }

    /// Keeps a playlist in place of the copy that is there. One that is not all here is not kept,
    /// and neither is one whose songs are missing, a mistake services make.
    fn keep(&self, slug: &str, id: &str, detail: &PlaylistDetail) {
        let (pages, id) = (self.pages(slug), ItemId::provider(id));
        pages.remove(&id);
        if detail.continuation.is_some()
            || detail.tracks.is_empty() && detail.playlist.track_count > 0
        {
            return;
        }
        let mut bare = |cover: &str| Some(self.covers.bare(slug, cover));
        let (mut playlist, mut tracks) = (detail.playlist.clone(), detail.tracks.clone());
        // It is looked for by the id its page was opened with.
        playlist.id = id;
        playlist.covers(&mut bare);
        tracks.iter_mut().for_each(|track| track.covers(&mut bare));
        pages.keep(
            Stamp::of(&playlist),
            &playlist,
            &tracks,
            playlist_pages::now(),
        );
    }

    fn read(&self, slug: &str, id: &ItemId) -> Option<PlaylistDetail> {
        let mut detail = self.pages(slug).read(id)?;
        let mut signed = |cover: &str| self.covers.signed(slug, cover);
        detail.playlist.covers(&mut signed);
        detail
            .tracks
            .iter_mut()
            .for_each(|track| track.covers(&mut signed));
        Some(detail)
    }
}
