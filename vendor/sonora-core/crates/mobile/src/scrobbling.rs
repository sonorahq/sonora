//! The scrobbling services: which are linked, linking and unlinking them, and what the player
//! asks before it sends them a listen. How a service is spoken to is the desktop's own crate.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use scrobble::{KeyRefused, Link, Secret, Service, Threshold};
use tokio::sync::Notify;

use crate::player::Command;
use crate::reports::{Scrobblers, Target};
use crate::session::Accounts;
use crate::settings::Settings;
use crate::{CoreError, Sonora};

/// How often the crate's listener is looked for before the page opens.
const KNOCK: Duration = Duration::from_millis(100);

/// A scrobbling service as the settings show it.
#[derive(Clone, Debug, uniffi::Record)]
pub struct Scrobbler {
    pub id: String,
    pub name: String,
    pub form: LinkForm,
    /// A second way to link, for a listener who would rather not use the first.
    pub alternative: Option<LinkForm>,
    /// The page where the listener makes what either form asks for.
    pub signup: Option<String>,
    pub linked: bool,
    /// Whether listens go to it while it is linked.
    pub on: bool,
    /// What the linked account is called.
    pub account: Option<String>,
    /// Whether the service turned the API key down since it was linked.
    pub refused: bool,
}

/// What linking a service asks for. The fields go to `link_scrobbler` in the order named here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum LinkForm {
    /// Nothing but an approval on a page.
    Approval,
    /// An API key and its secret, then an approval on a page.
    Keys,
    /// A token, and the address of a server that may stay empty.
    Token,
    /// The address of a server and one of its API keys.
    Server,
    /// A handle and an app password.
    Password,
}

/// How a link ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum LinkOutcome {
    Linked,
    /// The service does not take this API key.
    KeyRefused,
    Offline,
    Failed,
    /// `cancel_link` or another link stopped it.
    Cancelled,
}

/// Opens the page a link is approved on. Called from a background thread.
#[uniffi::export(with_foreign)]
pub trait LinkPage: Send + Sync {
    fn approve(&self, url: String);
}

pub(crate) struct Scrobbling {
    services: Vec<Arc<dyn Service>>,
    state: Mutex<State>,
    /// Held by the link under way until its listener is gone, since only one can have the port.
    turn: tokio::sync::Mutex<()>,
}

struct State {
    accounts: HashMap<&'static str, scrobble::Account>,
    refused: HashSet<&'static str>,
    /// What stops the link under way.
    stop: Option<Arc<Notify>>,
}

impl Scrobbling {
    /// Reads every linked account, so it runs after the app's folders are known.
    pub fn new() -> Self {
        Self::with(scrobble::services(), scrobble::load)
    }

    fn with(services: Vec<Arc<dyn Service>>, load: impl Fn(&str) -> scrobble::Account) -> Self {
        let accounts = services
            .iter()
            .map(|service| (service.id(), load(service.id())))
            .collect();
        let state = Mutex::new(State {
            accounts,
            refused: HashSet::new(),
            stop: None,
        });
        Self {
            services,
            state,
            turn: tokio::sync::Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes in how a request to the service `id` went, sent with `account`, so the settings can
    /// say that its key was refused, and answers whether that is news. The answer to an account
    /// replaced since then is dropped.
    pub fn judged(
        &self,
        id: &str,
        account: &scrobble::Account,
        outcome: &anyhow::Result<()>,
    ) -> bool {
        let mut state = self.state();
        let Some((&id, held)) = state.accounts.get_key_value(id) else {
            return false;
        };
        if held.session != account.session {
            return false;
        }
        match outcome {
            Ok(()) => {
                state.refused.remove(id);
                false
            }
            Err(error) => KeyRefused::in_error(error) && state.refused.insert(id),
        }
    }

    /// Every service with its account and whether listens go to it while it is linked.
    fn targets(&self, settings: &Settings) -> Vec<Target> {
        let state = self.state();
        let target = |service: &Arc<dyn Service>| Target {
            service: service.clone(),
            account: state
                .accounts
                .get(service.id())
                .cloned()
                .unwrap_or_default(),
            on: settings.scrobbling_on(service.id()),
        };
        self.services.iter().map(target).collect()
    }

    fn list(&self, settings: &Settings) -> Vec<Scrobbler> {
        let state = self.state();
        self.services
            .iter()
            .map(|service| {
                let id = service.id();
                let account = state.accounts.get(id).filter(|account| account.linked());
                Scrobbler {
                    id: id.to_owned(),
                    name: name(id).to_owned(),
                    form: service.link().into(),
                    alternative: service.alternative().map(LinkForm::from),
                    signup: service.signup().map(str::to_owned),
                    linked: account.is_some(),
                    on: settings.scrobbling_on(id),
                    account: account
                        .map(|account| account.name.clone())
                        .filter(|name| !name.is_empty()),
                    refused: state.refused.contains(id),
                }
            })
            .collect()
    }

    /// Links the service `id` with what a form of it collected, and stops a link under way before.
    async fn link(&self, id: &str, secret: Secret, page: Arc<dyn LinkPage>) -> LinkOutcome {
        let Some(service) = self.services.iter().find(|service| service.id() == id) else {
            return LinkOutcome::Failed;
        };
        let stop = Arc::new(Notify::new());
        if let Some(earlier) = self.state().stop.replace(stop.clone()) {
            earlier.notify_one();
        }
        let _turn = self.turn.lock().await;
        // The crate opens the page in the computer's browser, which a phone app cannot do from
        // there, so the app shows it itself once the crate listens for the answer.
        let approval = service.approval(&secret);
        let approve = async {
            if let Some(url) = approval {
                while !scrobble::is_listening() {
                    tokio::time::sleep(KNOCK).await;
                }
                page.approve(url);
            }
            std::future::pending::<()>().await;
        };
        let outcome = tokio::select! {
            biased;
            () = stop.notified() => return LinkOutcome::Cancelled,
            outcome = service.connect(secret) => outcome,
            () = approve => return LinkOutcome::Failed,
        };
        let kept = outcome.and_then(|account| {
            scrobble::store(service.id(), &account)?;
            Ok(account)
        });
        match kept {
            Ok(account) => {
                let mut state = self.state();
                state.refused.remove(service.id());
                state.accounts.insert(service.id(), account);
                LinkOutcome::Linked
            }
            Err(error) => {
                log::warn!("scrobbling: {id} is not linked: {error:#}");
                match KeyRefused::in_error(&error) {
                    true => LinkOutcome::KeyRefused,
                    false if music::trouble::offline(&format!("{error:#}")) => LinkOutcome::Offline,
                    false => LinkOutcome::Failed,
                }
            }
        }
    }

    fn cancel(&self) {
        if let Some(stop) = self.state().stop.take() {
            stop.notify_one();
        }
    }

    fn unlink(&self, id: &str) {
        let mut state = self.state();
        if let Some(account) = state.accounts.get_mut(id) {
            *account = scrobble::Account::default();
            scrobble::forget(id);
        }
        state.refused.remove(id);
    }
}

/// The linked services as the player sees them, by what the settings say.
pub(crate) struct Linked {
    pub scrobbling: Arc<Scrobbling>,
    pub accounts: Arc<Accounts>,
}

impl Scrobblers for Linked {
    fn targets(&self) -> Vec<Target> {
        self.scrobbling.targets(&self.accounts.settings)
    }
    fn name(&self, id: &'static str) -> &'static str {
        name(id)
    }
    fn scrobbles(&self, slug: &str) -> bool {
        self.accounts.settings.scrobbles(slug)
    }
    fn threshold(&self) -> Threshold {
        self.accounts.settings.threshold()
    }
    fn judged(&self, id: &str, account: &scrobble::Account, outcome: &anyhow::Result<()>) -> bool {
        self.scrobbling.judged(id, account, outcome)
    }
}

fn name(id: &'static str) -> &'static str {
    match id {
        "lastfm" => "Last.fm",
        "librefm" => "Libre.fm",
        "listenbrainz" => "ListenBrainz",
        "maloja" => "Maloja",
        "tealfm" => "teal.fm",
        other => other,
    }
}

impl From<Link> for LinkForm {
    fn from(link: Link) -> Self {
        match link {
            Link::Browser => Self::Approval,
            Link::Keys => Self::Keys,
            Link::Token => Self::Token,
            Link::Server => Self::Server,
            Link::Password => Self::Password,
        }
    }
}

impl LinkForm {
    /// What the two fields of this form hold.
    fn secret(self, first: String, second: String) -> Secret {
        match self {
            Self::Approval => Secret::None,
            Self::Keys => Secret::Keys {
                key: first,
                secret: second,
            },
            Self::Token => Secret::Token {
                token: first,
                server: second,
            },
            Self::Server => Secret::Server {
                url: first,
                key: second,
            },
            Self::Password => Secret::Password {
                identifier: first,
                password: second,
            },
        }
    }
}

#[uniffi::export]
impl Sonora {
    /// Every scrobbling service and how it stands.
    pub fn scrobblers(&self) -> Vec<Scrobbler> {
        self.scrobbling.list(&self.accounts.settings)
    }

    /// Links a scrobbling service with the two fields of `form`, which is one the service offers,
    /// and switches it on. One that is approved on a page asks for it through `page` and waits up
    /// to five minutes.
    pub async fn link_scrobbler(
        &self,
        id: String,
        form: LinkForm,
        first: String,
        second: String,
        page: Arc<dyn LinkPage>,
    ) -> Result<LinkOutcome, CoreError> {
        let (scrobbling, accounts, player) = (
            self.scrobbling.clone(),
            self.accounts.clone(),
            self.player.clone(),
        );
        self.run(async move {
            let outcome = scrobbling.link(&id, form.secret(first, second), page).await;
            if outcome == LinkOutcome::Linked {
                accounts.settings.set_scrobbling_on(&id, true);
                player.send(Command::Scrobblers);
            }
            Ok(outcome)
        })
        .await
    }

    /// Gives up the link under way, which then ends as cancelled.
    pub fn cancel_link(&self) {
        self.scrobbling.cancel();
    }

    /// Forgets the account of a scrobbling service.
    pub fn unlink_scrobbler(&self, id: String) {
        self.scrobbling.unlink(&id);
        self.player.send(Command::Scrobblers);
    }

    /// Switches a linked service on or off without unlinking it.
    pub fn set_scrobbler(&self, id: String, on: bool) {
        self.accounts.settings.set_scrobbling_on(&id, on);
        self.player.send(Command::Scrobblers);
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Result;
    use async_trait::async_trait;

    use super::*;

    /// A service that waits for an approval which never comes, and one that takes a token.
    struct Fake(&'static str, Link);

    #[async_trait]
    impl Service for Fake {
        fn id(&self) -> &'static str {
            self.0
        }
        fn link(&self) -> Link {
            self.1
        }
        async fn connect(&self, _: Secret) -> Result<scrobble::Account> {
            match self.1 {
                Link::Token => anyhow::bail!("no such token"),
                _ => std::future::pending().await,
            }
        }
        async fn scrobble(&self, _: &scrobble::Account, _: &[scrobble::Play]) -> Result<()> {
            Ok(())
        }
    }

    struct Nowhere;
    impl LinkPage for Nowhere {
        fn approve(&self, _: String) {}
    }

    fn linked(session: &str) -> scrobble::Account {
        scrobble::Account {
            session: session.into(),
            name: "listener".into(),
            ..Default::default()
        }
    }

    fn settings(name: &str) -> Settings {
        let file = std::env::temp_dir().join(format!(
            "sonora-scrobbling-{name}-{}.json",
            std::process::id()
        ));
        std::fs::remove_file(&file).ok();
        Settings::open(file)
    }

    #[test]
    fn listens_go_to_the_linked_services_that_are_on() {
        let settings = settings("live");
        let services: Vec<Arc<dyn Service>> = vec![
            Arc::new(Fake("a", Link::Token)),
            Arc::new(Fake("b", Link::Token)),
            Arc::new(Fake("c", Link::Token)),
        ];
        let scrobbling = Scrobbling::with(services, |id| {
            if id == "c" {
                Default::default()
            } else {
                linked("key")
            }
        });
        settings.set_scrobbling_on("b", false);
        let live = scrobbling
            .targets(&settings)
            .into_iter()
            .filter(|target| target.on && target.account.linked());
        assert_eq!(
            live.map(|target| target.service.id()).collect::<Vec<_>>(),
            ["a"]
        );
    }

    #[test]
    fn a_refusal_marks_only_the_account_it_was_about() {
        let settings = settings("refused");
        let scrobbling =
            Scrobbling::with(vec![Arc::new(Fake("a", Link::Token))], |_| linked("new"));
        let refused = || scrobbling.list(&settings)[0].refused;
        scrobbling.judged("a", &linked("old"), &Err(anyhow::anyhow!("other")));
        assert!(!refused());
        scrobbling.state().refused.insert("a");
        scrobbling.judged("a", &linked("old"), &Ok(()));
        assert!(refused());
        scrobbling.judged("a", &linked("new"), &Ok(()));
        assert!(!refused());
    }

    #[tokio::test]
    async fn another_link_or_a_cancel_stops_the_one_under_way() {
        let scrobbling = Arc::new(Scrobbling::with(
            vec![
                Arc::new(Fake("slow", Link::Password)),
                Arc::new(Fake("quick", Link::Token)),
            ],
            |_| Default::default(),
        ));
        let start = || {
            let scrobbling = scrobbling.clone();
            tokio::spawn(async move {
                scrobbling
                    .link("slow", Secret::None, Arc::new(Nowhere))
                    .await
            })
        };
        let first = start();
        tokio::task::yield_now().await;
        let second = scrobbling
            .link("quick", Secret::None, Arc::new(Nowhere))
            .await;
        assert_eq!(
            (first.await.unwrap(), second),
            (LinkOutcome::Cancelled, LinkOutcome::Failed)
        );
        let third = start();
        tokio::task::yield_now().await;
        scrobbling.cancel();
        assert_eq!(third.await.unwrap(), LinkOutcome::Cancelled);
    }

    /// Reaches the crate's own services, since the app draws a form for each of them.
    #[test]
    fn lastfm_links_with_a_page_and_keeps_a_key_of_the_listeners_own_as_the_other_way() {
        let settings = settings("forms");
        let scrobbling = Scrobbling::with(scrobble::services(), |_| Default::default());
        let forms = |id: &str| {
            let service = scrobbling
                .list(&settings)
                .into_iter()
                .find(|service| service.id == id)
                .unwrap();
            (service.form, service.alternative)
        };
        assert_eq!(forms("lastfm"), (LinkForm::Approval, Some(LinkForm::Keys)));
        assert_eq!(forms("librefm"), (LinkForm::Approval, None));
        assert_eq!(forms("maloja"), (LinkForm::Server, None));
    }
}
