//! The list of downloads against an account whose downloads the tests answer themselves.

use std::path::PathBuf;

use futures::future::BoxFuture;
use music::{Features, PlaybackEvent, PlaybackEvents, Shape};
use tokio::sync::oneshot;

use super::*;
use crate::arrange::{Arrangement, SortField, Sorting};
use crate::player::Stock as _;
use crate::player::tests::{FakeProvider, Folder, Lists, NoCatalogue, song};
use crate::session::Account;

type Asked = Arc<Mutex<Vec<(String, oneshot::Sender<Result<()>>)>>>;

/// Fetches nothing until a test answers for it.
#[derive(Clone, Default)]
struct Fetcher {
    asked: Asked,
    discarded: Arc<Mutex<Vec<String>>>,
}

impl Fetcher {
    fn asked(&self) -> Vec<String> {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn answer(&self, id: &str, answer: Result<()>) {
        let mut asked = self.asked.lock().unwrap();
        let at = asked
            .iter()
            .position(|(known, _)| known == id)
            .expect("it was asked for");
        asked.remove(at).1.send(answer).ok();
    }
}

impl Player for Fetcher {
    fn load(&self, _: &TrackId, _: Duration, _: bool) -> Result<()> {
        unreachable!()
    }
    fn load_paused_at(&self, _: &TrackId, _: Duration) -> Result<()> {
        unreachable!()
    }
    fn preload(&self, _: &TrackId, _: bool) -> Result<()> {
        unreachable!()
    }
    fn unline(&self) {}
    fn play(&self) {}
    fn pause(&self) {}
    fn stop(&self) {}
    fn seek(&self, _: Duration) {}
    fn set_gain(&self, _: f32) {}
    fn download(&self, id: &TrackId, _: Fraction) -> BoxFuture<'static, Result<()>> {
        let (sender, answer) = oneshot::channel();
        self.asked.lock().unwrap().push((id.to_string(), sender));
        Box::pin(async move { answer.await? })
    }
    fn discard(&self, id: &TrackId) {
        self.discarded.lock().unwrap().push(id.to_string());
    }
}

struct Silent;

#[async_trait::async_trait]
impl PlaybackEvents for Silent {
    async fn next(&mut self) -> Option<PlaybackEvent> {
        None
    }
}

struct Factory(Fetcher);

impl PlaybackFactory for Factory {
    fn start(&self, _: PlaybackConfig) -> (Box<dyn Player>, Box<dyn PlaybackEvents>) {
        (Box::new(self.0.clone()), Box::new(Silent))
    }
}

struct Rig {
    downloads: Arc<Downloads>,
    fetcher: Fetcher,
    network: Arc<Network>,
    folder: Arc<Folder>,
    lists: Lists,
    favorites: Arc<Mutex<Vec<&'static str>>>,
}

/// The playlist `p` as its service lists it.
fn detail(songs: &[&str]) -> music::PlaylistDetail {
    let playlist = music::Playlist {
        id: music::ItemId::provider("p"),
        ..Default::default()
    };
    music::PlaylistDetail {
        playlist,
        tracks: songs.iter().map(|id| song(id)).collect(),
        continuation: None,
    }
}

impl Rig {
    async fn new() -> Self {
        Self::in_folder(Arc::new(Folder::new())).await
    }

    async fn in_folder(folder: Arc<Folder>) -> Self {
        let accounts = Arc::new(Accounts::of(vec![Arc::new(FakeProvider::default())]));
        let fetcher = Fetcher::default();
        let lists = Lists::default();
        let favorites = Arc::<Mutex<Vec<_>>>::default();
        accounts.put(
            "one",
            Signed {
                api: Arc::new(NoCatalogue {
                    lists: lists.clone(),
                    favorites: favorites.clone(),
                    ..Default::default()
                }),
                playback: Arc::new(Factory(fetcher.clone())),
                shape: Shape::Saved,
                features: Features::default().with(Arc::new(Offered)),
                account: Account {
                    slug: "one".into(),
                    kind: "one".into(),
                    service: "One".into(),
                    name: "one".into(),
                    avatar: None,
                    profile: Some("ada".into()),
                    page: None,
                    authenticated: true,
                    away: false,
                    opening: false,
                    catalog: false,
                    downloads: false,
                },
                person: "Ada".into(),
            },
        );
        let network = Arc::new(Network::new());
        let covers = Arc::new(Covers::in_memory());
        let offline: PathBuf = folder.0.join("offline");
        std::fs::create_dir_all(&offline).unwrap();
        let settings = accounts.settings.clone();
        let lyricist = Arc::new(Lyricist::new(
            Vec::new(),
            settings,
            &folder.0,
            &offline,
            network.clone(),
        ));
        let runtime = Handle::current();
        let downloads = Downloads::open(
            runtime,
            accounts,
            covers,
            lyricist,
            network.clone(),
            &folder.0,
            &offline,
        );
        let rig = Self {
            downloads,
            fetcher,
            network,
            folder,
            lists,
            favorites,
        };
        rig.until(|rig| rig.downloads.state().lines.contains_key("one"))
            .await;
        rig
    }

    /// Waits for something the background tasks bring about.
    async fn until(&self, there: impl Fn(&Self) -> bool) {
        for _ in 0..400 {
            if there(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("it never came: asked for {:?}", self.fetcher.asked());
    }

    fn state(&self, id: &str) -> Option<DownloadState> {
        self.downloads.state().lines["one"].state(id)
    }

    fn download(&self, ids: &[&str]) {
        self.downloads
            .download_tracks("one", ids.iter().map(|id| song(id)).collect());
    }

    fn keep(&self, id: &str, songs: &[&str]) {
        let playlist = music::Playlist {
            id: music::ItemId::provider(id),
            ..Default::default()
        };
        let set = Set {
            head: Head::Playlist(playlist),
            tracks: songs.iter().map(|id| song(id)).collect(),
            newest_first: None,
        };
        self.downloads
            .put("one", &(CollectionKind::Playlist, id.into()), set, None);
    }

    /// Has the service wait with its next listing of a playlist until the sender is used.
    fn listing(&self) -> oneshot::Sender<music::PlaylistDetail> {
        let (sender, answer) = oneshot::channel();
        self.lists.lock().unwrap().push_back(answer);
        sender
    }

    fn underway(&self) -> DownloadsUnderway {
        self.downloads.underway("one").unwrap()
    }

    fn list(&self) -> DownloadList {
        self.downloads.list_of("one").unwrap()
    }
}

#[tokio::test]
async fn two_songs_run_at_once_and_the_rest_follow() {
    let rig = Rig::new().await;
    rig.download(&["a", "b", "c", "x"]);
    assert_eq!(rig.fetcher.asked(), ["a", "b"]);
    assert_eq!(rig.state("c"), Some(DownloadState::Waiting));
    assert_eq!(
        rig.state("x"),
        None,
        "a song that does not play is not downloaded"
    );
    rig.fetcher.answer("a", Ok(()));
    rig.until(|rig| rig.fetcher.asked() == ["b", "c"]).await;
    assert!(rig.downloads.has("one", "a"));
    assert_eq!(rig.underway().left.unwrap().songs, 2);
}

#[tokio::test]
async fn a_finished_song_is_there_after_the_next_launch() {
    let rig = Rig::new().await;
    rig.download(&["a", "b"]);
    rig.fetcher.answer("a", Ok(()));
    rig.until(|rig| rig.downloads.has("one", "a")).await;
    let folder = rig.folder.clone();
    drop(rig);
    let rig = Rig::in_folder(folder).await;
    assert!(rig.downloads.has("one", "a"));
    rig.until(|rig| rig.fetcher.asked() == ["b"]).await;
}

#[tokio::test]
async fn a_lost_network_puts_what_runs_back_in_line() {
    let rig = Rig::new().await;
    rig.download(&["a"]);
    rig.network.tell(Link {
        reachable: false,
        metered: false,
    });
    rig.until(|rig| rig.state("a") == Some(DownloadState::Waiting))
        .await;
    assert_eq!(
        rig.underway().left.unwrap().pause,
        Some(DownloadPause::Offline)
    );
    rig.fetcher.asked.lock().unwrap().clear();
    rig.network.tell(Link {
        reachable: true,
        metered: false,
    });
    rig.until(|rig| rig.fetcher.asked() == ["a"]).await;
}

#[tokio::test]
async fn mobile_data_waits_for_wifi_unless_it_is_allowed() {
    let rig = Rig::new().await;
    rig.network.tell(Link {
        reachable: true,
        metered: true,
    });
    rig.download(&["a"]);
    assert!(rig.fetcher.asked().is_empty());
    assert_eq!(
        rig.underway().left.unwrap().pause,
        Some(DownloadPause::Metered)
    );
    rig.downloads.state().settings.wifi_only = false;
    rig.downloads.pump("one");
    assert_eq!(rig.fetcher.asked(), ["a"]);
}

#[tokio::test]
async fn a_refusal_rests_the_line_and_a_failure_does_not() {
    let rig = Rig::new().await;
    rig.download(&["a", "b", "c"]);
    rig.fetcher
        .answer("a", Err(anyhow::anyhow!("no such song")));
    rig.until(|rig| rig.fetcher.asked() == ["b", "c"]).await;
    assert_eq!(rig.state("a"), Some(DownloadState::Failed));
    rig.fetcher.answer("b", Err(music::Throttled.into()));
    rig.until(|rig| rig.state("b") == Some(DownloadState::Waiting))
        .await;
    rig.fetcher.answer("c", Ok(()));
    rig.until(|rig| rig.downloads.has("one", "c")).await;
    assert!(rig.fetcher.asked().is_empty());
    assert_eq!(
        [rest(1), rest(2), rest(3), rest(9)].map(|rest| rest.as_secs()),
        [15, 30, 60, 60]
    );
}

#[tokio::test]
async fn a_stream_that_breaks_off_goes_again() {
    let rig = Rig::new().await;
    rig.download(&["a"]);
    rig.fetcher.answer(
        "a",
        Err(anyhow::anyhow!(
            "the stream broke before playback could start"
        )),
    );
    rig.until(|rig| rig.state("a") == Some(DownloadState::Waiting))
        .await;
    assert_eq!(
        rig.underway().left.unwrap().pause,
        Some(DownloadPause::Offline)
    );
}

#[tokio::test]
async fn a_song_stays_while_something_else_keeps_it() {
    let rig = Rig::new().await;
    rig.download(&["a"]);
    rig.keep("p", &["a", "b", "c"]);
    rig.keep("q", &["c"]);
    rig.downloads
        .remove_set("one", CollectionKind::Playlist, "p");
    assert!(rig.state("a").is_some() && rig.state("c").is_some());
    assert_eq!(rig.state("b"), None);
    rig.downloads.remove_tracks("one", &["c".into()]);
    assert!(
        rig.downloads.state().lines["one"].sets.is_empty(),
        "a collection without songs goes"
    );
}

#[tokio::test]
async fn a_song_removed_while_it_ran_leaves_no_file() {
    let rig = Rig::new().await;
    rig.download(&["a"]);
    rig.downloads.remove_tracks("one", &["a".into()]);
    rig.until(|rig| rig.fetcher.discarded.lock().unwrap().len() == 1)
        .await;
    rig.fetcher.answer("a", Ok(()));
    rig.until(|rig| rig.fetcher.discarded.lock().unwrap().len() == 2)
        .await;
    assert_eq!(rig.state("a"), None);
}

#[tokio::test]
async fn a_playlist_follows_its_service_and_an_empty_answer_changes_nothing() {
    let rig = Rig::new().await;
    rig.keep("p", &["a", "b"]);
    let key = (CollectionKind::Playlist, "p".to_owned());
    let set = |songs: &[&str]| {
        let old = rig
            .downloads
            .set("one", CollectionKind::Playlist, "p")
            .unwrap();
        Set {
            tracks: songs.iter().map(|id| song(id)).collect(),
            ..old
        }
    };
    rig.downloads.catch_up("one", &key, set(&[]));
    assert!(rig.state("a").is_some());
    rig.downloads.catch_up("one", &key, set(&["b", "c"]));
    assert_eq!(rig.state("a"), None);
    assert!(rig.state("b").is_some() && rig.state("c").is_some());
}

#[tokio::test]
async fn a_playlist_cancelled_while_it_is_listed_does_not_come_back() {
    let rig = Rig::new().await;
    let key: Key = (CollectionKind::Playlist, "p".into());
    let cancels: [fn(&Arc<Downloads>); 2] = [
        |downloads| downloads.remove_set("one", CollectionKind::Playlist, "p"),
        |downloads| assert_eq!(downloads.cancel_all("one"), 0),
    ];
    for cancel in cancels {
        let (first, second) = (rig.listing(), rig.listing());
        let start = || {
            let downloads = rig.downloads.clone();
            tokio::spawn(async move {
                downloads
                    .download_set("one", CollectionKind::Playlist, "p")
                    .await
            })
        };
        let one = start();
        rig.until(|rig| rig.lists.lock().unwrap().len() == 1).await;
        cancel(&rig.downloads);
        assert!(rig.downloads.state().lines["one"].listing.is_empty());
        // Asked for anew, it is listed on its own while the cancelled listing still runs.
        let two = start();
        rig.until(|rig| rig.lists.lock().unwrap().is_empty()).await;
        first.send(detail(&["a"])).unwrap();
        one.await.unwrap().unwrap();
        assert_eq!(rig.state("a"), None);
        assert!(
            rig.downloads.state().lines["one"]
                .listing
                .contains_key(&key)
        );
        second.send(detail(&["b"])).unwrap();
        two.await.unwrap().unwrap();
        assert!(rig.state("b").is_some());
        rig.downloads
            .remove_set("one", CollectionKind::Playlist, "p");
        assert_eq!(rig.state("b"), None);
    }
}

#[tokio::test]
async fn a_change_during_the_listing_brings_another_one() {
    let rig = Rig::new().await;
    rig.keep("p", &["a"]);
    let (first, second) = (rig.listing(), rig.listing());
    rig.downloads.sync("one", true);
    rig.until(|rig| rig.lists.lock().unwrap().len() == 1).await;
    rig.downloads.sync("one", true);
    first.send(detail(&["a"])).unwrap();
    second.send(detail(&["a", "b"])).unwrap();
    rig.until(|rig| rig.state("b").is_some()).await;
}

#[tokio::test]
async fn the_favorites_follow_the_likes_and_leave_what_a_playlist_keeps() {
    let rig = Rig::new().await;
    let kind = CollectionKind::Favorites;
    rig.keep("p", &["b"]);
    *rig.favorites.lock().unwrap() = vec!["a", "b"];
    rig.downloads.download_set("one", kind, "").await.unwrap();
    assert!(rig.state("a").is_some());
    assert_eq!(rig.underway().active.len(), 1, "only the playlist is told");

    *rig.favorites.lock().unwrap() = vec!["c", "b"];
    rig.downloads.sync("one", true);
    rig.until(|rig| rig.state("c").is_some() && rig.state("a").is_none())
        .await;

    let folder = rig.folder.clone();
    drop(rig);
    let rig = Rig::in_folder(folder).await;
    let kept = rig.downloads.set("one", kind, "any id").unwrap();
    assert_eq!(kept.ids().collect::<Vec<_>>(), ["c", "b"]);
    rig.downloads.remove_set("one", kind, "");
    assert_eq!(rig.state("c"), None);
    assert!(rig.state("b").is_some());
}

#[tokio::test]
async fn a_downloaded_playlist_is_sorted_without_its_service() {
    let rig = Rig::new().await;
    let playlist = music::Playlist {
        id: music::ItemId::provider("p"),
        owned: true,
        ..Default::default()
    };
    let tracks = ["b", "c", "a"].map(song).to_vec();
    let set = Set {
        head: Head::Playlist(playlist),
        tracks,
        newest_first: Some(false),
    };
    rig.downloads
        .put("one", &(CollectionKind::Playlist, "p".into()), set, None);
    let folder = std::env::temp_dir().join(format!("sonora-opened-{}", fastrand::u64(..)));
    let opened = opened::Opened::new(
        storage::Cache::at(folder.join("cache.sqlite")),
        Arc::new(Covers::in_memory()),
    );
    let copy = opened
        .downloaded(&rig.downloads.accounts, &rig.downloads, "one", "p")
        .unwrap();
    let rows = |field, descending| {
        let sorting = Some(Sorting { field, descending });
        let wanted = Arrangement {
            sorting,
            ..Default::default()
        };
        let (rows, state) = opened::arranged(&copy, rig.downloads.arrival("one", "p"), &wanted);
        assert!(!state.loading);
        rows.iter()
            .map(|track| track.provider_id().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(rows(SortField::Title, false), ["a", "b", "c"]);
    assert_eq!(rows(SortField::DateAdded, true), ["a", "c", "b"]);
}

#[tokio::test]
async fn a_set_is_done_without_the_songs_that_failed() {
    let rig = Rig::new().await;
    rig.keep("p", &["a", "b"]);
    rig.fetcher
        .answer("a", Err(anyhow::anyhow!("no such song")));
    rig.fetcher.answer("b", Ok(()));
    rig.until(|rig| rig.downloads.has("one", "b")).await;
    let list = rig.list();
    assert_eq!(
        (list.collections[0].state, list.collections[0].total),
        (DownloadState::Done, 1)
    );
    assert_eq!(
        rig.underway(),
        DownloadsUnderway {
            active: Vec::new(),
            left: None
        }
    );
}

#[tokio::test]
async fn removing_everything_empties_the_list_for_good() {
    let rig = Rig::new().await;
    rig.keep("p", &["a"]);
    rig.fetcher.answer("a", Ok(()));
    rig.until(|rig| rig.downloads.has("one", "a")).await;
    rig.downloads.remove_all().await;
    let folder = rig.folder.clone();
    drop(rig);
    let rig = Rig::in_folder(folder).await;
    assert_eq!(rig.list().songs.len() + rig.list().collections.len(), 0);
}

#[test]
fn a_lost_key_is_not_replaced_while_there_are_downloads() {
    let folder = Folder::new();
    let open = || open_vault(folder.0.join("cache"), &folder.0, GIGABYTE);
    assert!(open().unlocked());
    std::fs::create_dir_all(folder.0.join("downloads/one")).unwrap();
    std::fs::write(folder.0.join("downloads/one").join("ab".repeat(16)), "song").unwrap();
    std::fs::remove_file(folder.0.join("vault.key")).unwrap();
    assert!(!open().unlocked());
    assert!(!folder.0.join("vault.key").exists());
}
