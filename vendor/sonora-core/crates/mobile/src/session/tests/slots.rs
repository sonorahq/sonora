//! The account slots, over a provider that keeps its sign-ins in memory.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use music::{InputSource, Library, PromptSink};

use super::*;

/// The sign-ins of every slot, by slug.
type Disk = Arc<Mutex<BTreeMap<&'static str, String>>>;

struct Server {
    slug: &'static str,
    disk: Disk,
    chosen: Mutex<Vec<Library>>,
}

impl Server {
    fn slot(slug: &'static str, disk: &Disk) -> Arc<dyn MusicProvider> {
        Arc::new(Self {
            slug,
            disk: disk.clone(),
            chosen: Mutex::default(),
        })
    }
}

#[async_trait]
impl MusicProvider for Server {
    fn name(&self) -> &'static str {
        "Server"
    }
    fn slug(&self) -> &'static str {
        self.slug
    }
    fn kind(&self) -> &'static str {
        "server"
    }
    fn keeps_several(&self) -> bool {
        true
    }
    fn spare(&self) -> Option<Arc<dyn MusicProvider>> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let slug = format!("server-{}", COUNT.fetch_add(1, Ordering::Relaxed));
        Some(Self::slot(slug.leak(), &self.disk))
    }
    fn sign_in_options(&self) -> Vec<SignIn> {
        Vec::new()
    }
    fn stored(&self) -> bool {
        held(&self.disk).contains_key(self.slug)
    }
    fn account_name(&self) -> Option<String> {
        held(&self.disk).get(self.slug).cloned()
    }
    fn chosen_libraries(&self) -> Vec<Library> {
        held(&self.chosen).clone()
    }
    fn choose_libraries(&self, libraries: Vec<Library>) -> Result<()> {
        *held(&self.chosen) = libraries;
        Ok(())
    }
    async fn libraries(&self) -> Result<music::Libraries> {
        Ok(music::Libraries {
            all: vec![library(1), library(2)],
            several: true,
        })
    }
    async fn restore(&self) -> Result<Option<ProviderSession>> {
        Ok(None)
    }
    async fn sign_in(&self, _: SignIn, _: PromptSink, _: InputSource) -> Result<ProviderSession> {
        anyhow::bail!("not in this test")
    }
    fn sign_out(&self) {
        held(&self.disk).remove(self.slug);
    }
}

fn library(id: i64) -> Library {
    Library {
        id,
        name: Some(format!("Library {id}")),
    }
}

fn accounts() -> (Accounts, Disk) {
    let disk = Disk::default();
    (Accounts::of(vec![Server::slot("server", &disk)]), disk)
}

/// Keeps a sign-in in the slot the service offers, as signing in does.
fn add(accounts: &Accounts, disk: &Disk, name: &str) -> String {
    let slug = accounts.services()[0].slug.clone();
    held(disk).insert(accounts.provider(&slug).unwrap().slug(), name.into());
    slug
}

#[test]
fn a_second_server_gets_a_slot_of_its_own() {
    let (accounts, disk) = accounts();
    assert_eq!(add(&accounts, &disk, "Home"), "server");
    let second = add(&accounts, &disk, "Home");
    assert_ne!(second, "server");
    assert_eq!(accounts.services().len(), 1);
    let kept = accounts.kept();
    assert_eq!(
        kept.iter()
            .map(|kept| kept.slug.clone())
            .collect::<Vec<_>>(),
        ["server".to_owned(), second]
    );
    assert_eq!(
        kept.iter()
            .filter_map(|kept| kept.label.as_deref())
            .collect::<Vec<_>>(),
        ["Home", "Home 2"]
    );
}

#[test]
fn an_empty_slot_is_offered_again() {
    let (accounts, disk) = accounts();
    add(&accounts, &disk, "Home");
    let offered = accounts.services()[0].slug.clone();
    assert_eq!(accounts.services()[0].slug, offered);
    accounts.sign_out("server");
    assert_eq!(accounts.services()[0].slug, "server");
    assert!(accounts.kept().is_empty());
}

#[tokio::test]
async fn a_chosen_library_the_server_lost_stays_in_the_list() {
    let (accounts, _) = accounts();
    accounts
        .provider("server")
        .unwrap()
        .choose_libraries(vec![library(1), library(9)])
        .unwrap();
    let listed = accounts.libraries("server").await.unwrap().all;
    let shown: Vec<_> = listed
        .iter()
        .map(|library| (library.id, library.chosen, library.missing))
        .collect();
    assert_eq!(
        shown,
        [(1, true, false), (2, false, false), (9, true, true)]
    );
    accounts.choose_libraries("server", &[2, 9]).await.unwrap();
    let chosen = accounts.provider("server").unwrap().chosen_libraries();
    assert_eq!(chosen, [library(2), library(9)]);
}
