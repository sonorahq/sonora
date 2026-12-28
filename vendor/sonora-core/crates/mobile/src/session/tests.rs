//! Sign-ins, and accounts that are away or whose session ended.

use std::io::{Read as _, Write as _};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::mpsc::UnboundedReceiver;

use super::*;
use crate::player::tests::NoCatalogue;

mod shown;
mod slots;

struct Prompted(UnboundedSender<String>);

impl SignInPrompts for Prompted {
    fn prompt(&self, prompt: SignInPrompt) {
        if let SignInPrompt::Url { url } = prompt {
            self.0.send(url).ok();
        }
    }
}

/// Spotify alone, signing in through a port and a folder of the test's own.
fn spotify_at(port: u16) -> (Arc<Accounts>, std::path::PathBuf) {
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();
    let folder = music::credentials::dir(&format!("test-{port}-{}", std::process::id()));
    let provider = spotify::SpotifyProvider::new(spotify::AuthConfig {
        client_id: "client".into(),
        redirect_uri: format!("http://127.0.0.1:{port}/login"),
        cache_dir: folder.clone(),
    });
    let lyrics = Arc::new(provider.lyrics());
    (
        Arc::new(Accounts::with(
            vec![Arc::new(provider)],
            Settings::for_test(),
            lyrics,
            None,
        )),
        folder,
    )
}

/// The provider also starts the system browser here, and that process holds the port for the
/// instant between its fork and its exec. The phone has no such program to start.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

type SigningIn = tokio::task::JoinHandle<Result<Account>>;

/// Starts a sign-in and answers it with the page it asked the listener to open.
async fn open(accounts: &Arc<Accounts>) -> (SigningIn, String, UnboundedReceiver<String>) {
    settle().await;
    let (sender, mut urls) = unbounded_channel();
    let running = tokio::spawn({
        let accounts = accounts.clone();
        async move {
            accounts
                .sign_in(
                    "spotify",
                    SignInRequest::Default,
                    Arc::new(Prompted(sender)),
                )
                .await
        }
    });
    let Some(url) = tokio::time::timeout(Duration::from_secs(5), urls.recv())
        .await
        .unwrap()
    else {
        panic!("no page: {:#}", running.await.unwrap().unwrap_err());
    };
    (running, url, urls)
}

async fn problem(running: SigningIn) -> SignInProblem {
    let error = tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    error
        .downcast_ref::<SignInFailure>()
        .expect("not a sign-in failure")
        .0
}

/// Goes where Spotify sends the browser after the listener refused on `page`.
fn refuse(port: u16, page: &str) -> String {
    let state = page
        .split(['?', '&'])
        .find_map(|part| part.strip_prefix("state="))
        .unwrap();
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        stream,
        "GET /login?error=access_denied&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).ok();
    answer
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_spotify_sign_in_frees_the_port_for_the_next() {
    let (accounts, folder) = spotify_at(18_989);
    for _ in 0..3 {
        let (running, page, _urls) = open(&accounts).await;
        assert!(page.starts_with("https://accounts.spotify.com/authorize?"));
        accounts.abandon("spotify");
        assert!(matches!(problem(running).await, SignInProblem::Cancelled));
    }
    let (first, _, _urls) = open(&accounts).await;
    settle().await;
    let (second, page, _more) = open(&accounts).await;
    assert!(matches!(problem(first).await, SignInProblem::Cancelled));
    tokio::task::spawn_blocking(move || refuse(18_989, &page))
        .await
        .unwrap();
    assert!(matches!(problem(second).await, SignInProblem::Cancelled));
    assert!(accounts.accounts().is_empty() && accounts.kept().is_empty());
    std::fs::remove_dir_all(folder).ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_on_spotifys_page_comes_back_and_a_retry_opens_a_new_page() {
    let (accounts, folder) = spotify_at(18_990);
    let (running, page, _urls) = open(&accounts).await;
    // A stray request, such as the browser asking for an icon, leaves the sign-in waiting.
    let stale = page.replace("state=", "state=x");
    let answer = tokio::task::spawn_blocking(move || refuse(18_990, &stale))
        .await
        .unwrap();
    assert!(answer.starts_with("HTTP/1.1 400"));
    assert!(!running.is_finished());

    let first = page.clone();
    tokio::task::spawn_blocking(move || refuse(18_990, &first))
        .await
        .unwrap();
    assert!(matches!(problem(running).await, SignInProblem::Cancelled));

    let (again, fresh, _urls) = open(&accounts).await;
    assert_ne!(page, fresh);
    accounts.abandon("spotify");
    problem(again).await;
    std::fs::remove_dir_all(folder).ok();
}

/// A service that answers each restore with the next line of a script, and whose sign-in waits
/// for a word from the listener.
#[derive(Default)]
struct Scripted {
    answers: Mutex<VecDeque<Reply>>,
    restores: AtomicUsize,
    stored: AtomicBool,
    /// Whether the session last given out has ended.
    ended: Arc<AtomicBool>,
    /// Whose profile the next sessions are, "ada" unless a test says so.
    who: Mutex<Option<&'static str>>,
}

enum Reply {
    Session,
    Nothing,
    Offline,
    Refusal,
    Panic,
}

impl Scripted {
    fn new(answers: impl IntoIterator<Item = Reply>) -> Arc<Self> {
        let answers = Mutex::new(answers.into_iter().collect());
        Arc::new(Self {
            answers,
            stored: AtomicBool::new(true),
            ..Self::default()
        })
    }

    fn session(&self) -> ProviderSession {
        self.ended.store(false, Ordering::Relaxed);
        ProviderSession {
            profile: music::UserProfile {
                id: self.who.lock().unwrap().unwrap_or("ada").into(),
                display_name: "Ada".into(),
                ..Default::default()
            },
            api: Arc::new(NoCatalogue {
                ended: self.ended.clone(),
                ..NoCatalogue::default()
            }),
            playback: Arc::new(Mute),
            shape: Shape::Saved,
            authenticated: true,
            features: Features::default(),
        }
    }
}

#[async_trait]
impl MusicProvider for Scripted {
    fn name(&self) -> &'static str {
        "Scripted"
    }
    fn slug(&self) -> &'static str {
        "scripted"
    }
    fn sign_in_options(&self) -> Vec<SignIn> {
        vec![SignIn::Default]
    }
    fn stored(&self) -> bool {
        self.stored.load(Ordering::Relaxed)
    }
    async fn restore(&self) -> Result<Option<ProviderSession>> {
        self.restores.fetch_add(1, Ordering::Relaxed);
        tokio::time::sleep(Duration::from_millis(20)).await;
        let answer = self.answers.lock().unwrap().pop_front();
        match answer.expect("one restore more than the script has") {
            Reply::Session => Ok(Some(self.session())),
            Reply::Nothing => Ok(None),
            Reply::Offline => anyhow::bail!("error sending request"),
            Reply::Panic => panic!("broken on purpose"),
            Reply::Refusal => Err(SignInFailure(SignInProblem::Credentials).into()),
        }
    }
    async fn sign_in(
        &self,
        _: SignIn,
        prompt: music::PromptSink,
        mut input: music::InputSource,
    ) -> Result<ProviderSession> {
        self.stored.store(true, Ordering::Relaxed);
        prompt(music::SignInPrompt::Url("page".into()));
        input.recv().await.context("nobody answers")?;
        Ok(self.session())
    }
    fn sign_out(&self) {
        self.stored.store(false, Ordering::Relaxed);
    }
}

struct Mute;

impl PlaybackFactory for Mute {
    fn start(
        &self,
        _: music::PlaybackConfig,
    ) -> (Box<dyn music::Player>, Box<dyn music::PlaybackEvents>) {
        unreachable!()
    }
}

/// Writes down what the accounts did by themselves.
#[derive(Default)]
struct Heard(Mutex<Vec<String>>);

impl AccountWatcher for Heard {
    fn returned(&self, slug: String) {
        self.0.lock().unwrap().push(format!("{slug} returned"));
    }
    fn lapsed(&self, slug: String, problem: crate::SignInProblem) {
        self.0
            .lock()
            .unwrap()
            .push(format!("{slug} lapsed: {problem:?}"));
    }
}

fn watched(service: &Arc<Scripted>) -> (Arc<Accounts>, Arc<Heard>) {
    let (accounts, heard) = (
        Arc::new(Accounts::of(vec![service.clone()])),
        Arc::new(Heard::default()),
    );
    assert!(accounts.watch(heard.clone()));
    (accounts, heard)
}

#[tokio::test]
async fn an_account_without_a_network_keeps_its_place_and_comes_back() {
    let service = Scripted::new([Reply::Offline, Reply::Offline, Reply::Session]);
    let (accounts, heard) = watched(&service);
    let kept = accounts.restore("scripted").await.unwrap().unwrap();
    assert!(kept.away && kept.authenticated);
    assert_eq!(accounts.accounts(), [kept]);
    let error = crate::CoreError::from(accounts.signed("scripted").err().unwrap());
    assert!(matches!(error, crate::CoreError::Offline));

    assert_eq!(accounts.renew("scripted").await, Renewal::Unreachable);
    assert!(accounts.accounts()[0].away);
    assert_eq!(accounts.renew("scripted").await, Renewal::Back);
    assert_eq!(
        (
            accounts.accounts()[0].name.as_str(),
            accounts.accounts()[0].away
        ),
        ("Ada", false)
    );
    assert!(accounts.signed("scripted").is_ok());
    assert_eq!(*heard.0.lock().unwrap(), ["scripted returned"]);
}

#[tokio::test]
async fn a_kept_account_is_there_at_once_and_what_is_asked_of_it_waits() {
    let service = Scripted::new([Reply::Session]);
    let (accounts, heard) = watched(&service);
    accounts.expect_kept();
    let shown = accounts.accounts();
    assert!(shown.len() == 1 && shown[0].away && shown[0].opening && shown[0].authenticated);
    let (restored, arrived, renewed) = futures::join!(
        accounts.restore("scripted"),
        accounts.arrived("scripted"),
        accounts.renew("scripted")
    );
    assert_eq!(
        (renewed, arrived.unwrap().account.name.as_str()),
        (Renewal::Back, "Ada")
    );
    assert_eq!(accounts.accounts(), [restored.unwrap().unwrap()]);
    assert!(!accounts.accounts()[0].opening && !accounts.accounts()[0].away);
    // The caller of `restore` knows, so nobody else is told.
    assert!(heard.0.lock().unwrap().is_empty());

    let accounts = Accounts::of(vec![service.clone()]);
    service.stored.store(false, Ordering::Relaxed);
    accounts.expect_kept();
    assert!(accounts.accounts().is_empty() && accounts.arrived("scripted").await.is_err());
}

#[tokio::test]
async fn nobody_waits_for_an_account_past_its_first_try() {
    let service = Scripted::new([Reply::Offline]);
    let (accounts, _) = watched(&service);
    accounts.expect_kept();
    let (_, arrived, renewed) = futures::join!(
        accounts.restore("scripted"),
        accounts.arrived("scripted"),
        accounts.renew("scripted")
    );
    assert!(matches!(
        crate::CoreError::from(arrived.err().unwrap()),
        crate::CoreError::Offline
    ));
    assert_eq!(
        (renewed, service.restores.load(Ordering::Relaxed)),
        (Renewal::Unreachable, 1)
    );
    assert!(accounts.accounts()[0].away && !accounts.accounts()[0].opening);

    for (answer, stays) in [(Reply::Refusal, false), (Reply::Panic, true)] {
        let (accounts, _) = watched(&Scripted::new([answer]));
        accounts.expect_kept();
        let running = tokio::spawn({
            let accounts = accounts.clone();
            async move { accounts.restore("scripted").await }
        });
        assert!(accounts.arrived("scripted").await.is_err());
        assert_eq!(accounts.accounts().len(), usize::from(stays));
        assert!(!matches!(running.await, Ok(Ok(_))));
    }

    let (accounts, _) = watched(&Scripted::new([]));
    accounts.expect_kept();
    let (arrived, ()) = futures::join!(accounts.arrived("scripted"), async {
        accounts.sign_out("scripted")
    });
    assert!(arrived.is_err() && accounts.accounts().is_empty());
}

#[tokio::test]
async fn an_account_that_is_away_is_shown_by_the_name_it_had() {
    fn folder(slug: &str) -> PathBuf {
        music::credentials::dir(&format!("test-name-{}-{slug}", std::process::id()))
    }
    let launch = |answer| {
        let lyrics = Arc::new(youtube::YouTubeLyrics::new());
        Accounts::with(
            vec![Scripted::new([answer])],
            Settings::for_test(),
            lyrics,
            Some(folder),
        )
    };
    launch(Reply::Session).restore("scripted").await.unwrap();
    let accounts = launch(Reply::Offline);
    let account = accounts.restore("scripted").await.unwrap().unwrap();
    assert_eq!((account.name.as_str(), account.away), ("Ada", true));
    assert_eq!(accounts.scope("scripted").as_deref(), Some("scripted:ada"));
    accounts.sign_out("scripted");
    assert!(accounts.accounts().is_empty());
    let account = launch(Reply::Offline)
        .restore("scripted")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(account.name, "Scripted");
    std::fs::remove_dir_all(folder("scripted")).ok();
}

#[tokio::test]
async fn each_profile_has_plays_of_its_own_and_the_first_one_takes_the_old() {
    let place = std::env::temp_dir().join(format!("sonora-scope-{}", fastrand::u64(..)));
    std::fs::create_dir_all(&place).unwrap();
    let covers = Arc::new(crate::covers::Covers::in_memory());
    let history = Arc::new(History::open(place.join("history.json"), covers));
    let track = |name: &str| music::Track {
        id: Some(name.into()),
        name: name.into(),
        ..Default::default()
    };
    history.note("scripted", track("before the update"));

    let service = Scripted::new([Reply::Session, Reply::Session, Reply::Offline]);
    let accounts = Accounts::of(vec![service.clone()]);
    accounts.history.set(history.clone()).ok();
    assert_eq!(accounts.scope("scripted"), None);
    accounts.restore("scripted").await.unwrap();
    assert_eq!(accounts.scope("scripted").as_deref(), Some("scripted:ada"));
    accounts.sign_out("scripted");
    assert_eq!(accounts.scope("scripted"), None);

    *service.who.lock().unwrap() = Some("bob");
    accounts.restore("scripted").await.unwrap();
    history.note(&accounts.scope("scripted").unwrap(), track("bob's own"));
    assert_eq!(history.names("scripted:ada"), ["before the update"]);
    assert_eq!(history.names("scripted:bob"), ["bob's own"]);

    // Away and never opened by this version, so nobody knows yet whose plays these are.
    accounts.sign_out("scripted");
    accounts.restore("scripted").await.unwrap();
    assert_eq!(accounts.scope("scripted").as_deref(), Some("scripted"));
    std::fs::remove_dir_all(place).ok();
}

#[test]
fn an_account_kept_by_the_first_version_is_still_read() {
    let kept = r#"{"slug":"tidal","kind":"tidal","service":"TIDAL","name":"Ada","avatar":null,"authenticated":true}"#;
    let account: Account = serde_json::from_str(kept).unwrap();
    assert_eq!(
        (
            account.name.as_str(),
            account.profile,
            account.authenticated
        ),
        ("Ada", None, true)
    );
}

#[tokio::test]
async fn a_refused_account_is_let_go_with_a_word() {
    let service = Scripted::new([Reply::Offline, Reply::Refusal]);
    let (accounts, heard) = watched(&service);
    accounts.restore("scripted").await.unwrap();
    assert_eq!(accounts.renew("scripted").await, Renewal::Refused);
    assert!(accounts.accounts().is_empty());
    assert_eq!(*heard.0.lock().unwrap(), ["scripted lapsed: Credentials"]);
    // at a launch the call itself says so, also when the provider only comes back empty-handed
    for answer in [Reply::Refusal, Reply::Nothing] {
        let (accounts, heard) = watched(&Scripted::new([answer]));
        let error = accounts.restore("scripted").await.unwrap_err();
        assert_eq!(super::problem(&error), Some(SignInProblem::Credentials));
        assert!(accounts.accounts().is_empty() && heard.0.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn an_ended_session_is_asked_for_once_however_many_need_it() {
    let service = Scripted::new([
        Reply::Session,
        Reply::Offline,
        Reply::Nothing,
        Reply::Session,
    ]);
    let (accounts, heard) = watched(&service);
    accounts.restore("scripted").await.unwrap();
    assert!(!accounts.troubled("scripted"));
    service.ended.store(true, Ordering::Relaxed);
    // the account stays signed in while a new session is not to be had
    assert_eq!(accounts.renew("scripted").await, Renewal::Unreachable);
    assert_eq!(accounts.renew("scripted").await, Renewal::Later);
    assert!(accounts.signed("scripted").is_ok() && !accounts.accounts()[0].away);

    let both = futures::join!(accounts.renew("scripted"), accounts.renew("scripted"));
    assert_eq!(both, (Renewal::Back, Renewal::Back));
    assert_eq!(service.restores.load(Ordering::Relaxed), 4);
    assert!(heard.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_look_after_the_accounts_brings_one_back_when_told_to_check() {
    let service = Scripted::new([Reply::Offline, Reply::Session]);
    let (accounts, heard) = watched(&service);
    accounts.restore("scripted").await.unwrap();
    let care = tokio::spawn({
        let accounts = accounts.clone();
        async move { accounts.look_after().await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(accounts.accounts()[0].away);
    accounts.check();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(*heard.0.lock().unwrap(), ["scripted returned"]);
    care.abort();
}

#[tokio::test]
async fn a_cancelled_sign_in_undoes_what_it_kept_and_an_answered_one_goes_through() {
    let service = Scripted::new([]);
    service.stored.store(false, Ordering::Relaxed);
    let (accounts, _) = watched(&service);
    let start = || {
        let (sender, urls) = unbounded_channel();
        let accounts = accounts.clone();
        let running = async move {
            accounts
                .sign_in(
                    "scripted",
                    SignInRequest::Default,
                    Arc::new(Prompted(sender)),
                )
                .await
        };
        (tokio::spawn(running), urls)
    };
    let (first, mut urls) = start();
    urls.recv().await.unwrap();
    assert!(service.stored());
    accounts.abandon("scripted");
    assert_eq!(problem(first).await, SignInProblem::Cancelled);
    assert!(!service.stored() && accounts.accounts().is_empty());

    let (second, mut urls) = start();
    urls.recv().await.unwrap();
    let (third, mut urls) = start();
    urls.recv().await.unwrap();
    assert_eq!(problem(second).await, SignInProblem::Cancelled);
    accounts.answer("scripted", "yes".into());
    assert_eq!(third.await.unwrap().unwrap().name, "Ada");
}

#[tokio::test]
async fn a_changed_account_is_opened_anew_and_waits_for_its_service() {
    let service = Scripted::new([
        Reply::Session,
        Reply::Session,
        Reply::Offline,
        Reply::Session,
    ]);
    let (accounts, heard) = watched(&service);
    accounts.restore("scripted").await.unwrap();
    let before = accounts.signed("scripted").unwrap();
    assert!(!accounts.reopen("scripted").await.unwrap().unwrap().away);
    assert!(!Arc::ptr_eq(&before, &accounts.signed("scripted").unwrap()));

    assert!(accounts.reopen("scripted").await.unwrap().unwrap().away);
    assert!(accounts.signed("scripted").is_err() && accounts.accounts()[0].away);
    assert_eq!(accounts.renew("scripted").await, Renewal::Back);
    assert_eq!(*heard.0.lock().unwrap(), ["scripted returned"]);
}

#[tokio::test]
async fn a_session_that_comes_after_the_sign_out_is_given_back() {
    let service = Scripted::new([
        Reply::Session,
        Reply::Offline,
        Reply::Offline,
        Reply::Session,
    ]);
    let (accounts, heard) = watched(&service);
    let restore = || {
        let accounts = accounts.clone();
        tokio::spawn(async move { accounts.restore("scripted").await })
    };
    for _ in 0..2 {
        let running = restore();
        tokio::time::sleep(Duration::from_millis(5)).await;
        accounts.sign_out("scripted");
        assert_eq!(running.await.unwrap().unwrap(), None);
        assert!(accounts.accounts().is_empty());
    }
    restore().await.unwrap().unwrap();
    let renewing = tokio::spawn({
        let accounts = accounts.clone();
        async move { accounts.renew("scripted").await }
    });
    tokio::time::sleep(Duration::from_millis(5)).await;
    accounts.sign_out("scripted");
    // the provider keeps the token it was just given
    service.stored.store(true, Ordering::Relaxed);
    assert_eq!(renewing.await.unwrap(), Renewal::Refused);
    assert!(accounts.accounts().is_empty() && !service.stored());
    assert!(heard.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_sign_out_stops_the_sign_in_under_way() {
    let service = Scripted::new([]);
    let (accounts, _) = watched(&service);
    let (sender, mut urls) = unbounded_channel();
    let running = tokio::spawn({
        let accounts = accounts.clone();
        async move {
            accounts
                .sign_in(
                    "scripted",
                    SignInRequest::Default,
                    Arc::new(Prompted(sender)),
                )
                .await
        }
    });
    urls.recv().await.unwrap();
    accounts.set_partial("scripted", "list", true);
    accounts.sign_out("scripted");
    assert_eq!(problem(running).await, SignInProblem::Cancelled);
    assert!(accounts.accounts().is_empty() && !accounts.is_partial("scripted", "list"));
}

#[tokio::test]
async fn an_account_that_is_away_is_told_from_none() {
    let accounts = Accounts::of(vec![Scripted::new([Reply::Offline])]);
    assert!(accounts.member("scripted").unwrap().is_none());
    accounts.restore("scripted").await.unwrap();
    let error = accounts.member("scripted").err().unwrap();
    assert!(matches!(
        crate::CoreError::from(error),
        crate::CoreError::Offline
    ));
}
