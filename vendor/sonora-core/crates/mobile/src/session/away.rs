//! Accounts whose service is out of reach or whose session ended. They keep their place and are
//! asked for again until they are back or the service refuses them.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use logic::session::{BACKOFF, HEARTBEAT, PROBE};
use music::{MusicProvider, ProviderSession, SignInFailure, SignInProblem, credentials};
use tokio::time::Instant;

use super::{Account, Accounts, Signed, explained, held, problem};

const FILE: &str = "account.json";

/// How long a service may take to bring a session back. The providers wait without a limit.
const PATIENCE: Duration = Duration::from_secs(30);

/// Hears of accounts that changed without the listener doing anything. Called from a background
/// thread.
#[uniffi::export(with_foreign)]
pub trait AccountWatcher: Send + Sync {
    /// The service of an account that was away answers again.
    fn returned(&self, slug: String);
    /// The service no longer takes the kept sign-in, so the account is gone.
    fn lapsed(&self, slug: String, problem: crate::SignInProblem);
}

/// What asking for a session again came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Renewal {
    Back,
    /// The service cannot be reached.
    Unreachable,
    /// The account is gone, and only a new sign-in helps.
    Refused,
    /// The service answered but gave no session, which may work later.
    Later,
}

/// Ends the wait for an account when it goes, also when bringing it back broke off.
struct Opened<'a>(&'a Accounts, &'a str);

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        if held(&self.0.opening).remove(self.1) {
            self.0.changed();
        }
    }
}

impl Accounts {
    /// Lists every kept account at once, before any service was asked. Each stays marked as opening
    /// until [`Self::restore`] was called for it and has returned.
    pub fn expect_kept(&self) {
        for provider in self.providers() {
            if provider.stored() || provider.stored_guest() {
                let slug = provider.slug().to_owned();
                held(&self.away).insert(slug.clone(), self.known_account(provider.as_ref()));
                held(&self.opening).insert(slug);
            }
        }
        self.changed();
    }

    /// Whether the first try to open the account `slug` is still under way.
    pub fn is_opening(&self, slug: &str) -> bool {
        held(&self.opening).contains(slug)
    }

    /// Waits until the first try to open the account `slug` has ended, whatever came of it.
    pub async fn opened(&self, slug: &str) {
        let mut changes = self.changes();
        while self.is_opening(slug) {
            if changes.changed().await.is_err() {
                return;
            }
        }
    }

    /// What [`Self::signed`] answers once the first try to open the account has ended.
    pub async fn arrived(&self, slug: &str) -> Result<Arc<Signed>> {
        self.opened(slug).await;
        self.signed(slug)
    }

    /// Brings back the sign-in kept for `slug`, or nothing when none is kept. An account whose
    /// service cannot be reached comes back as away.
    pub async fn restore(&self, slug: &str) -> Result<Option<Account>> {
        let _opened = Opened(self, slug);
        let provider = self.provider(slug)?;
        let departed = self.departed(slug);
        let turn = self.turn(slug);
        let _turn = turn.lock().await;
        if let Some(signed) = held(&self.signed)
            .get(slug)
            .filter(|signed| signed.api.alive())
        {
            return Ok(Some(signed.account.clone()));
        }
        self.bring_in(provider.as_ref(), departed).await
    }

    /// Opens a kept sign-in anew after what it reads was changed. One whose service cannot be
    /// reached is away until it can, since its old session reads the wrong things.
    pub(super) async fn reopen(&self, slug: &str) -> Result<Option<Account>> {
        let provider = self.provider(slug)?;
        let departed = self.departed(slug);
        let turn = self.turn(slug);
        let _turn = turn.lock().await;
        let account = self.bring_in(provider.as_ref(), departed).await?;
        if account.as_ref().is_none_or(|account| account.away) {
            held(&self.signed).remove(slug);
        }
        Ok(account)
    }

    /// Asks `provider` for a session of the kept sign-in, with its turn held. An account signed out
    /// since `departed` was read is not there any more.
    async fn bring_in(
        &self,
        provider: &dyn MusicProvider,
        departed: u64,
    ) -> Result<Option<Account>> {
        let slug = provider.slug();
        let error = match bring_back(provider).await {
            Ok(Some(session)) => return Ok(self.adopt_unless_left(provider, departed, session)),
            _ if self.departed(slug) != departed => return Ok(None),
            Ok(None) if provider.stored() => SignInFailure(SignInProblem::Credentials).into(),
            Ok(None) => {
                held(&self.away).remove(slug);
                return Ok(None);
            }
            Err(error) => error,
        };
        log::warn!("restore: {slug} did not come back: {error:#}");
        if problem(&error) != Some(SignInProblem::Network) {
            held(&self.away).remove(slug);
            return Err(error);
        }
        let account = self.known_account(provider);
        held(&self.away).insert(slug.to_owned(), account.clone());
        self.changed();
        Ok(Some(account))
    }

    /// Whether `slug` is an account that needs [`Self::renew`] before anything can be asked of it.
    pub fn troubled(&self, slug: &str) -> bool {
        held(&self.away).contains_key(slug)
            || held(&self.signed)
                .get(slug)
                .is_some_and(|signed| !signed.api.alive())
    }

    /// Asks for a new session of an account that is away or whose session ended, one call at a
    /// time. A second caller waits for the first and gets what came of it.
    pub async fn renew(&self, slug: &str) -> Renewal {
        let Ok(provider) = self.provider(slug) else {
            return Renewal::Later;
        };
        // The listener is signing in anew, which settles it.
        if held(&self.attempts).contains_key(slug) {
            return Renewal::Later;
        }
        // The first try of the launch answers for this one as well.
        if self.is_opening(slug) {
            self.opened(slug).await;
            return match self.signed(slug) {
                Ok(_) => Renewal::Back,
                Err(_) if self.is_away(slug) => Renewal::Unreachable,
                Err(_) => Renewal::Refused,
            };
        }
        let departed = self.departed(slug);
        let turn = self.turn(slug);
        let _turn = turn.lock().await;
        if !self.troubled(slug) {
            return self
                .signed(slug)
                .map_or(Renewal::Refused, |_| Renewal::Back);
        }
        let restored = bring_back(provider.as_ref()).await;
        let was_away = held(&self.away).contains_key(slug);
        match restored {
            Ok(Some(session)) => {
                if self
                    .adopt_unless_left(provider.as_ref(), departed, session)
                    .is_none()
                {
                    return Renewal::Refused;
                }
                log::info!("accounts: {slug} is back");
                if was_away && let Some(watcher) = self.watcher() {
                    watcher.returned(slug.to_owned());
                }
                Renewal::Back
            }
            _ if self.departed(slug) != departed => Renewal::Refused,
            Ok(None) if !was_away && provider.stored() => Renewal::Later,
            Ok(None) => self.lapse(slug),
            Err(error) => {
                log::warn!("accounts: {slug} did not come back: {error:#}");
                match problem(&error) {
                    Some(SignInProblem::Network) => Renewal::Unreachable,
                    Some(SignInProblem::Credentials) => self.lapse(slug),
                    _ => Renewal::Later,
                }
            }
        }
    }

    /// Lets go of an account its service refused. What the provider keeps stays its own matter.
    fn lapse(&self, slug: &str) -> Renewal {
        log::warn!("accounts: {slug} no longer takes the kept sign-in");
        held(&self.signed).remove(slug);
        held(&self.away).remove(slug);
        self.changed();
        if let Some(watcher) = self.watcher() {
            watcher.lapsed(slug.to_owned(), crate::SignInProblem::Credentials);
        }
        Renewal::Refused
    }

    /// Tells `watcher` about the accounts from now on. Says whether it is the first one, in which
    /// case [`Self::look_after`] has to be started.
    pub fn watch(&self, watcher: Arc<dyn AccountWatcher>) -> bool {
        held(&self.watcher).replace(watcher).is_none()
    }

    fn watcher(&self) -> Option<Arc<dyn AccountWatcher>> {
        held(&self.watcher).clone()
    }

    /// Asks for every troubled account at once rather than when its wait is over.
    pub fn check(&self) {
        self.nudge.notify_one();
    }

    /// Asks for troubled accounts until each is settled. Never returns.
    pub async fn look_after(&self) {
        let mut tries: HashMap<&'static str, (usize, Instant)> = HashMap::new();
        loop {
            let now = Instant::now();
            let mut due = Vec::new();
            for slug in self.providers().iter().map(|provider| provider.slug()) {
                if !self.troubled(slug) {
                    tries.remove(slug);
                    continue;
                }
                let (_, at) = tries
                    .entry(slug)
                    .or_insert_with(|| (0, now + self.wait(slug, 0)));
                if *at <= now {
                    due.push(slug);
                }
            }
            futures::future::join_all(due.iter().map(|slug| self.renew(slug))).await;
            for slug in due {
                let (count, at) = tries.entry(slug).or_insert((0, now));
                *count += 1;
                *at = Instant::now() + self.wait(slug, *count);
            }
            tries.retain(|slug, _| self.troubled(slug));
            let next = tries
                .values()
                .map(|(_, at)| *at)
                .min()
                .unwrap_or_else(|| Instant::now() + HEARTBEAT);
            tokio::select! {
                () = tokio::time::sleep_until(next.min(Instant::now() + HEARTBEAT)) => {}
                () = self.nudge.notified() => {
                    let now = Instant::now();
                    tries.clear();
                    tries.extend(self.providers().iter().map(|provider| (provider.slug(), (0, now))));
                }
            }
        }
    }

    fn wait(&self, slug: &str, tries: usize) -> Duration {
        let steps: &[Duration] = match held(&self.away).contains_key(slug) {
            true => &PROBE,
            false => &BACKOFF,
        };
        steps[tries.min(steps.len() - 1)]
    }

    /// Keeps what an account is called for a launch that cannot ask its service.
    pub(super) fn remember_account(&self, account: &Account) {
        let Some(folder) = self.folder else { return };
        let written = serde_json::to_vec(account)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| credentials::write(&folder(&account.slug).join(FILE), &bytes));
        if let Err(error) = written {
            log::warn!(
                "accounts: the name of {} is not kept: {error:#}",
                account.slug
            );
        }
    }

    pub(super) fn forget_account(&self, slug: &str) {
        if let Some(folder) = self.folder {
            credentials::remove(&folder(slug).join(FILE));
        }
    }

    /// The account of `provider` as it was last known, marked as away. One kept by an app that
    /// wrote no name yet goes by its service.
    pub(super) fn known_account(&self, provider: &dyn MusicProvider) -> Account {
        let kept = self
            .folder
            .and_then(|folder| std::fs::read(folder(provider.slug()).join(FILE)).ok())
            .and_then(|bytes| serde_json::from_slice::<Account>(&bytes).ok());
        let account = kept.unwrap_or_else(|| Account {
            slug: provider.slug().to_owned(),
            kind: provider.kind().to_owned(),
            service: provider.name().to_owned(),
            name: provider
                .account_name()
                .unwrap_or_else(|| provider.name().to_owned()),
            avatar: None,
            profile: None,
            page: None,
            authenticated: provider.stored(),
            away: true,
            opening: false,
            catalog: false,
            downloads: false,
        });
        Account {
            away: true,
            ..account
        }
    }
}

/// The provider's own restore with a limit on how long it takes.
async fn bring_back(provider: &dyn MusicProvider) -> Result<Option<ProviderSession>> {
    match tokio::time::timeout(PATIENCE, provider.restore()).await {
        Ok(restored) => restored.map_err(explained),
        Err(_) => Err(SignInFailure(SignInProblem::Network)).context("the service took too long"),
    }
}
