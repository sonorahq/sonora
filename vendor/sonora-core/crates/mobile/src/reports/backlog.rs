//! The listens the scrobbling services have not taken yet. They are kept in a file, so one made
//! without a network or just before the app went is sent later, under the desktop app's rules.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Result;
use scrobble::{Account, Play, Rejected, Service};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};

use super::Judge;
use crate::guard::caught;
use crate::keeper::Writer;

/// The most listens kept for one service. Past it the oldest go first.
const LIMIT: usize = 5000;
/// How long the sender waits after a failed attempt. Each failure in a row doubles the wait, up to
/// `LONGEST_WAIT`.
const FIRST_WAIT: Duration = Duration::from_secs(60);
const LONGEST_WAIT: Duration = Duration::from_secs(30 * 60);

/// One listen that waits for one service.
#[derive(Clone, Serialize, Deserialize)]
struct Waiting {
    service: String,
    play: Play,
    /// Tells it apart for as long as the app runs.
    #[serde(skip)]
    number: u64,
}

#[derive(Default)]
struct Held {
    waiting: Vec<Waiting>,
    numbers: u64,
}

/// Every waiting listen, oldest first. Clones share them.
#[derive(Clone)]
pub(crate) struct Backlog {
    writer: Arc<Writer>,
    held: Arc<Mutex<Held>>,
}

impl Backlog {
    /// Reads the listens kept in `file`. A missing or unreadable file starts with none, and a
    /// listen that cannot be read is left out.
    pub fn open(file: PathBuf) -> Self {
        let unreadable =
            |error: &serde_json::Error| log::warn!("reports: a kept listen is unreadable: {error}");
        let kept: Vec<serde_json::Value> = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).inspect_err(unreadable).ok())
            .unwrap_or_default();
        let mut waiting: Vec<Waiting> = kept
            .into_iter()
            .filter_map(|listen| serde_json::from_value(listen).inspect_err(unreadable).ok())
            .collect();
        for (number, waiting) in waiting.iter_mut().enumerate() {
            waiting.number = number as u64;
        }
        let held = Held {
            numbers: waiting.len() as u64,
            waiting,
        };
        Self {
            writer: Arc::new(Writer::new(file)),
            held: Arc::new(Mutex::new(held)),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the list and has it written when `edit` says that it did.
    fn change(&self, edit: impl FnOnce(&mut Held) -> bool) {
        let mut held = self.held();
        if edit(&mut held) {
            let waiting = held.waiting.clone();
            self.writer.write(move || serde_json::to_vec(&waiting));
        }
    }

    pub fn push(&self, service: &str, play: Play) {
        self.change(|held| {
            held.numbers += 1;
            held.waiting.push(Waiting {
                service: service.to_owned(),
                play,
                number: held.numbers,
            });
            let own = |waiting: &Waiting| waiting.service == service;
            if held.waiting.iter().filter(|waiting| own(waiting)).count() > LIMIT
                && let Some(oldest) = held.waiting.iter().position(own)
            {
                held.waiting.remove(oldest);
            }
            true
        });
    }

    /// The oldest listens that wait for a service, at most `count`, each with its number.
    fn oldest(&self, service: &str, count: usize) -> Vec<(u64, Play)> {
        let held = self.held();
        let own = held
            .waiting
            .iter()
            .filter(|waiting| waiting.service == service);
        own.take(count)
            .map(|waiting| (waiting.number, waiting.play.clone()))
            .collect()
    }

    fn remove(&self, numbers: &[u64]) {
        self.retain(|waiting| !numbers.contains(&waiting.number));
    }

    /// Drops every listen that waits for a service, which was unlinked.
    pub fn forget(&self, service: &str) {
        self.retain(|waiting| waiting.service != service);
    }

    fn retain(&self, keep: impl Fn(&Waiting) -> bool) {
        self.change(|held| {
            let before = held.waiting.len();
            held.waiting.retain(keep);
            held.waiting.len() != before
        });
    }

    #[cfg(test)]
    pub fn count(&self, service: &str) -> usize {
        self.oldest(service, usize::MAX).len()
    }

    #[cfg(test)]
    pub fn settle(&self) {
        self.writer.settle();
    }
}

/// Sends the listens that wait for a service whenever `wake` asks, the account changes or the wait
/// after a failure is over. It ends when the sender of `given` is dropped.
pub(super) async fn send(
    service: Arc<dyn Service>,
    backlog: Backlog,
    mut given: watch::Receiver<Option<Account>>,
    wake: Arc<Notify>,
    judge: Judge,
) {
    let mut wait: Option<Duration> = None;
    loop {
        let account = given.borrow_and_update().clone();
        let Some(account) = account else {
            wait = None;
            match given.changed().await {
                Ok(()) => continue,
                Err(_) => return,
            }
        };
        let drained = drain(service.as_ref(), &account, &backlog, || {
            given.has_changed().unwrap_or(true)
        })
        .await;
        // An empty backlog asked nothing, so it says nothing about the key.
        let answered = !matches!(drained, Ok(false));
        let answer = drained.map(|_| ());
        if answered {
            judge.hear(service.as_ref(), &account, &answer);
        }
        wait = answer.err().map(|error| {
            let next = wait.map_or(FIRST_WAIT, |wait| (wait * 2).min(LONGEST_WAIT));
            log::warn!(
                "reports: cannot submit to {}, trying again in {}s: {error:#}",
                service.id(),
                next.as_secs()
            );
            next
        });
        let over = async {
            match wait {
                Some(wait) => tokio::time::sleep(wait).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            changed = given.changed() => match changed {
                Ok(()) => wait = None,
                Err(_) => return,
            },
            () = wake.notified() => wait = None,
            () = over => {}
        }
    }
}

/// Sends what waits, oldest first, in slices of the service's size, until nothing is left or an
/// attempt fails, and answers whether the service was asked anything. The listens of a rejected
/// slice go again one at a time, so only the one the service refuses is dropped. It stops before a
/// slice once `turned` says that the account changed.
async fn drain(
    service: &dyn Service,
    account: &Account,
    backlog: &Backlog,
    turned: impl Fn() -> bool,
) -> Result<bool> {
    let id = service.id();
    let mut asked = false;
    // How many listens still go one at a time after a rejected slice.
    let mut alone = 0;
    while !turned() {
        let size = if alone > 0 { 1 } else { service.batch().max(1) };
        let (numbers, plays): (Vec<u64>, Vec<Play>) = backlog.oldest(id, size).into_iter().unzip();
        if plays.is_empty() {
            break;
        }
        asked = true;
        match caught(service.scrobble(account, &plays)).await {
            Ok(()) => {}
            Err(error) if Rejected::in_error(&error) && plays.len() > 1 => {
                log::warn!(
                    "reports: {id} rejected several listens, sending them one at a time: {error:#}"
                );
                alone = plays.len();
                continue;
            }
            Err(error) if Rejected::in_error(&error) => {
                log::warn!("reports: {id} rejected a listen, dropping it: {error:#}");
            }
            Err(error) => return Err(error),
        }
        alone = alone.saturating_sub(plays.len());
        backlog.remove(&numbers);
    }
    Ok(asked)
}
