//! The songs the listener of an account reposted to their followers.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::Result;
use music::features;

use crate::opened::Read;
use crate::session::Signed;

/// The reposts of one account.
#[derive(Default)]
struct Held {
    /// The ids of all of them, once they were read.
    ids: Option<HashSet<String>>,
    /// The songs reposted here or taken back since, which an answer of the service may miss.
    changed: HashMap<String, bool>,
}

impl Held {
    fn has(&self, id: &str) -> Option<bool> {
        let read = || Some(self.ids.as_ref()?.contains(id));
        self.changed.get(id).copied().or_else(read)
    }
}

#[derive(Default)]
pub(crate) struct Reposts {
    held: Mutex<HashMap<String, Read<Held>>>,
    /// Held while the list is read, so several songs asked about at once read it a single time.
    reading: tokio::sync::Mutex<()>,
    /// Held while a repost changes, so two changes of one song reach the service in their order.
    writing: tokio::sync::Mutex<()>,
}

impl Reposts {
    fn held(&self) -> MutexGuard<'_, HashMap<String, Read<Held>>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn forget(&self, slug: &str) {
        self.held().remove(slug);
    }

    /// Whether the song `id` is reposted, or nothing while the reposts are not read.
    pub fn known(&self, slug: &str, signed: &Arc<Signed>, id: &str) -> Option<bool> {
        let held = self.held();
        held.get(slug)
            .filter(|read| read.stands(signed))?
            .value
            .has(id)
    }

    /// Whether the song `id` is reposted, which reads every repost of the account unless that was
    /// done. Never on a service without reposts.
    pub async fn read(&self, slug: &str, signed: &Arc<Signed>, id: &str) -> Result<bool> {
        let Some(service) = signed.features.get::<dyn features::Reposts>() else {
            return Ok(false);
        };
        if let Some(known) = self.known(slug, signed, id) {
            return Ok(known);
        }
        let _reading = self.reading.lock().await;
        if let Some(known) = self.known(slug, signed, id) {
            return Ok(known);
        }
        let ids = service.reposted_tracks().await?.into_iter().collect();
        self.amend(slug, signed, |held| held.ids = Some(ids));
        Ok(self.known(slug, signed, id).unwrap_or_default())
    }

    /// Reposts the song `id` or takes the repost back.
    pub async fn set(
        &self,
        slug: &str,
        signed: &Arc<Signed>,
        service: &dyn features::Reposts,
        id: &str,
        reposted: bool,
    ) -> Result<()> {
        let _writing = self.writing.lock().await;
        service.set_reposted(id, reposted).await?;
        self.amend(slug, signed, |held| {
            held.changed.insert(id.to_owned(), reposted);
        });
        Ok(())
    }

    fn amend(&self, slug: &str, signed: &Arc<Signed>, amend: impl FnOnce(&mut Held)) {
        let mut held = self.held();
        let fresh = || Read::new(signed, Held::default());
        let read = held.entry(slug.to_owned()).or_insert_with(fresh);
        if !read.stands(signed) {
            *read = fresh();
        }
        amend(&mut read.value);
    }
}
