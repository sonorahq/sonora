//! The library, the home page, the search and the long playlists against a made up service.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use logic::discography::ReleaseFilter;
use music::features::PlaylistFolders;
use music::{GenreItem, GenreSection, ItemId, MusicApi, Page, SavedArtist, Shape, TrackId};
use tokio::sync::Notify;

use super::Pages;
use crate::covers::Covers;
use crate::folders;
use crate::home::HomeSink;
use crate::models::{HomeFeed, SearchResults};
use crate::opened::Releases;
use crate::player::tests::FakeFactory;
use crate::search::SearchSink;
use crate::session::{Account, Accounts, Signed};

const SLUG: &str = "made-up";

fn song(id: &str) -> music::Track {
    music::Track {
        id: Some(TrackId::from(id)),
        name: id.to_owned(),
        playable: true,
        ..Default::default()
    }
}

fn songs(ids: &[&str]) -> Vec<music::Track> {
    ids.iter().map(|id| song(id)).collect()
}

fn names(tracks: &[music::Track]) -> Vec<&str> {
    tracks.iter().map(|track| track.name.as_str()).collect()
}

/// A service that answers what a test put in.
#[derive(Default)]
struct Made {
    /// The pages of the liked songs, where a missing one is a page that breaks.
    liked: Mutex<Vec<Option<Vec<&'static str>>>>,
    /// Holds every page of songs after the first back until it is told to go on.
    gate: Option<Arc<Notify>>,
    /// The answers to the home page, one per try.
    homes: Mutex<VecDeque<music::HomeFeed>>,
    asked: AtomicUsize,
    /// Whether a playlist's second page fails.
    broken: AtomicBool,
    albums_fail: AtomicBool,
    lists: Mutex<Vec<music::Playlist>>,
    lists_asked: AtomicUsize,
    /// The songs of the playlist where a test wants one of a single page.
    short: Mutex<Option<Vec<&'static str>>>,
    /// The folders of the playlists, where none is a listing that breaks.
    outline: Mutex<Option<Vec<music::OutlineEntry>>>,
}

#[async_trait]
impl PlaylistFolders for Made {
    async fn playlist_outline(&self) -> Result<Vec<music::OutlineEntry>> {
        self.outline
            .lock()
            .unwrap()
            .clone()
            .context("error sending request")
    }
}

#[async_trait]
impl MusicApi for Made {
    async fn saved_tracks_paged(&self) -> Result<music::Pages<music::Track>> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = tokio::sync::mpsc::channel(8);
        let (pages, gate) = (self.liked.lock().unwrap().clone(), self.gate.clone());
        tokio::spawn(async move {
            for (at, page) in pages.into_iter().enumerate() {
                if at > 0
                    && let Some(gate) = &gate
                {
                    gate.notified().await;
                }
                let page = match page {
                    Some(ids) => Ok(Page {
                        total: None,
                        items: songs(&ids),
                    }),
                    None => Err(anyhow::anyhow!("the page broke")),
                };
                sender.send(page).await.ok();
            }
        });
        Ok(receiver)
    }
    async fn home_paged(&self) -> Result<music::Feed> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        Ok(music::at_once(
            self.homes.lock().unwrap().pop_front().unwrap_or_default(),
        ))
    }
    async fn search_albums(&self, _: &str) -> Result<Vec<music::Album>> {
        match self.albums_fail.load(Ordering::Relaxed) {
            true => bail!("no albums"),
            false => Ok(Vec::new()),
        }
    }
    async fn playlist_continuation(
        &self,
        next: &str,
    ) -> Result<(Vec<music::Track>, Option<String>)> {
        match (next, self.broken.load(Ordering::Relaxed)) {
            ("two", _) => Ok((songs(&["b"]), Some("three".to_owned()))),
            (_, true) => bail!("error sending request"),
            _ => Ok((songs(&["c"]), None)),
        }
    }
    async fn playlist(&self, _: &str) -> Result<music::PlaylistDetail> {
        let short = self.short.lock().unwrap().clone();
        if let Some(gate) = self.gate.as_ref().filter(|_| short.is_some()) {
            gate.notified().await;
        }
        if let Some(ids) = short {
            return Ok(music::PlaylistDetail {
                playlist: music::Playlist::default(),
                tracks: songs(&ids),
                continuation: None,
            });
        }
        Ok(music::PlaylistDetail {
            playlist: music::Playlist::default(),
            tracks: songs(&["a"]),
            continuation: Some("two".to_owned()),
        })
    }
    async fn search(&self, _: &str) -> Result<Vec<music::Track>> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        Ok(songs(&["found one"]))
    }
    async fn saved_tracks(&self) -> Result<Vec<music::Track>> {
        Ok(Vec::new())
    }
    async fn playlists(&self) -> Result<Vec<music::Playlist>> {
        // Every read takes a little longer than the one before it.
        let waits = self.lists_asked.fetch_add(1, Ordering::Relaxed) as u64 % 3;
        tokio::time::sleep(Duration::from_millis(5 + 10 * waits)).await;
        Ok(self.lists.lock().unwrap().clone())
    }
    async fn saved_albums(&self) -> Result<Vec<music::Album>> {
        Ok(Vec::new())
    }
    async fn saved_artists(&self) -> Result<Vec<SavedArtist>> {
        Ok(Vec::new())
    }
    async fn artist_images(&self, _: Vec<String>) -> Result<HashMap<String, String>> {
        Ok(HashMap::new())
    }
    fn share_url(&self, _: music::MediaKind, _: &str) -> Option<String> {
        unreachable!()
    }
    async fn profile(&self) -> Result<music::UserProfile> {
        unreachable!()
    }
    async fn artist(&self, _: &str) -> Result<music::Artist> {
        unreachable!()
    }
    async fn artist_profile(&self, _: &str) -> Result<music::ArtistProfile> {
        unreachable!()
    }
    async fn set_track_saved(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
    async fn track(&self, _: &str) -> Result<music::Track> {
        unreachable!()
    }
    async fn credits(&self, _: &str) -> Result<Vec<music::Credit>> {
        unreachable!()
    }
    async fn create_playlist(&self, _: &str) -> Result<String> {
        unreachable!()
    }
    async fn rename_playlist(&self, _: &str, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn delete_playlist(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn remove_playlist_from_library(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn add_playlist_to_library(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn add_track_to_playlist(&self, _: &str, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn remove_track_from_playlist(&self, _: &str, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn set_album_saved(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
    async fn set_artist_saved(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
    async fn album(&self, _: &str) -> Result<music::AlbumDetail> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        Ok(music::AlbumDetail {
            album: music::Album::default(),
            tracks: songs(&["a"]),
            release_at: None,
        })
    }
    async fn album_tracks(&self, _: &str) -> Result<Vec<music::Track>> {
        unreachable!()
    }
    async fn playlist_tracks(&self, _: &str) -> Result<Vec<music::Track>> {
        unreachable!()
    }
    async fn playlist_covers(&self, _: &str, _: usize) -> Result<Vec<String>> {
        unreachable!()
    }
}

/// The pages over one made up account, in a folder of their own.
struct Rig {
    folder: PathBuf,
    accounts: Arc<Accounts>,
    pages: Pages,
    api: Arc<Made>,
    signed: Arc<Signed>,
}

impl Rig {
    fn new(api: Made) -> Self {
        let folder = std::env::temp_dir().join(format!("sonora-pages-{}", fastrand::u64(..)));
        std::fs::create_dir_all(&folder).unwrap();
        Self::over(folder, Arc::new(api))
    }

    fn over(folder: PathBuf, api: Arc<Made>) -> Self {
        let accounts = Arc::new(Accounts::of(Vec::new()));
        accounts.put(
            SLUG,
            Signed {
                api: api.clone(),
                playback: Arc::new(FakeFactory(Default::default())),
                shape: Shape::Saved,
                features: music::features::Features::default()
                    .with::<dyn PlaylistFolders>(api.clone()),
                account: Account {
                    slug: SLUG.into(),
                    kind: SLUG.into(),
                    service: SLUG.into(),
                    name: "Ada".into(),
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
        let signed = accounts.signed(SLUG).unwrap();
        let pages = Pages::new(&folder, Arc::new(Covers::in_memory()));
        Self {
            folder,
            accounts,
            pages,
            api,
            signed,
        }
    }

    /// The app started anew with what it kept.
    fn restart(self) -> Self {
        Self::over(self.folder, self.api)
    }

    async fn songs(&self, refresh: bool) -> Vec<String> {
        let lists = self.pages.library.open(SLUG, &self.signed, refresh).await;
        names(&lists.songs).into_iter().map(str::to_owned).collect()
    }

    fn shown(&self) -> Vec<String> {
        names(&self.pages.library.lists(SLUG).songs)
            .into_iter()
            .map(str::to_owned)
            .collect()
    }
}

/// Waits until `ready` holds, for a second at most.
async fn eventually(ready: impl Fn() -> bool) {
    for _ in 0..200 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("it never happened");
}

#[tokio::test]
async fn a_library_shows_each_page_as_it_lands() {
    let gate = Arc::new(Notify::new());
    let liked = Mutex::new(vec![Some(vec!["a", "b"]), Some(vec!["c"])]);
    let rig = Rig::new(Made {
        liked,
        gate: Some(gate.clone()),
        ..Made::default()
    });
    let (library, signed) = (rig.pages.library.clone(), rig.signed.clone());
    let load = tokio::spawn(async move { library.open(SLUG, &signed, false).await });
    eventually(|| rig.shown() == ["a", "b"]).await;
    gate.notify_one();
    assert_eq!(names(&load.await.unwrap().songs), ["a", "b", "c"]);
    // Read once, it is not asked for again.
    rig.songs(false).await;
    assert_eq!(rig.api.asked.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn favorites_still_coming_in_are_told_from_a_whole_list() {
    let gate = Arc::new(Notify::new());
    let liked = Mutex::new(vec![Some(vec!["a", "b"]), Some(vec!["c"])]);
    let rig = Rig::new(Made {
        liked,
        gate: Some(gate.clone()),
        ..Made::default()
    });
    let library = rig.pages.library.clone();
    assert!(!library.arriving(SLUG, 0), "nothing was opened yet");
    let (loading, signed) = (library.clone(), rig.signed.clone());
    let load = tokio::spawn(async move { loading.open(SLUG, &signed, false).await });
    eventually(|| rig.shown() == ["a", "b"]).await;
    assert!(library.arriving(SLUG, 2));
    assert!(
        !library.arriving(SLUG, 1),
        "a narrowed list is played as it is"
    );
    gate.notify_one();
    load.await.unwrap();
    assert!(!library.arriving(SLUG, 3));
}

#[tokio::test]
async fn favorites_that_did_not_load_are_not_an_empty_list() {
    let rig = Rig::new(Made {
        liked: Mutex::new(vec![None]),
        ..Made::default()
    });
    let library = &rig.pages.library;
    assert!(library.likes(SLUG, Some(&rig.signed), true).await.is_err());
    // The load goes on for the other lists, and a new one starts only after it.
    rig.songs(false).await;
    *rig.api.liked.lock().unwrap() = vec![Some(vec![])];
    rig.songs(true).await;
    assert!(
        library
            .likes(SLUG, Some(&rig.signed), true)
            .await
            .unwrap()
            .is_empty()
    );
    *rig.api.liked.lock().unwrap() = vec![Some(vec!["a"])];
    rig.songs(true).await;
    assert_eq!(
        names(&library.likes(SLUG, None, false).await.unwrap()),
        ["a"]
    );
}

#[tokio::test]
async fn a_library_starts_from_the_last_launch_and_changes_at_once() {
    let rig = Rig::new(Made {
        liked: Mutex::new(vec![Some(vec!["a", "b"])]),
        ..Made::default()
    });
    assert_eq!(rig.songs(false).await, ["a", "b"]);
    let key = rig.folder.join("cache.sqlite");
    eventually(|| {
        storage::Cache::at(key.clone())
            .read(&format!("{SLUG}/songs"), |_| ())
            .unwrap()
            .is_some()
    })
    .await;

    let gate = Arc::new(Notify::new());
    let mut rig = rig.restart();
    let liked = Mutex::new(vec![Some(vec!["c"]), Some(vec!["d"])]);
    rig = Rig::over(
        rig.folder,
        Arc::new(Made {
            liked,
            gate: Some(gate.clone()),
            ..Made::default()
        }),
    );
    let (library, signed) = (rig.pages.library.clone(), rig.signed.clone());
    let load = tokio::spawn(async move { library.open(SLUG, &signed, false).await });
    eventually(|| rig.shown() == ["a", "b"]).await;
    eventually(|| rig.api.asked.load(Ordering::Relaxed) == 1).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(
        rig.shown(),
        ["a", "b"],
        "the first page alone does not replace the list"
    );
    gate.notify_one();
    assert_eq!(names(&load.await.unwrap().songs), ["c", "d"]);
}

#[tokio::test]
async fn a_library_shows_what_was_kept_before_its_account_is_back() {
    let rig = Rig::new(Made {
        liked: Mutex::new(vec![Some(vec!["a", "b"])]),
        ..Made::default()
    });
    rig.songs(false).await;
    let key = rig.folder.join("cache.sqlite");
    eventually(|| {
        storage::Cache::at(key.clone())
            .read(&format!("{SLUG}/songs"), |_| ())
            .unwrap()
            .is_some()
    })
    .await;

    let rig = rig.restart();
    rig.pages.library.open_early(SLUG).await;
    assert_eq!(rig.shown(), ["a", "b"]);
    assert_eq!(
        rig.api.asked.load(Ordering::Relaxed),
        1,
        "only the first launch asked"
    );
    *rig.api.liked.lock().unwrap() = vec![Some(vec!["c"])];
    assert_eq!(
        rig.songs(false).await,
        ["c"],
        "the session goes on with the same lists"
    );
}

#[tokio::test]
async fn a_load_that_breaks_keeps_the_rows_and_is_tried_again() {
    let rig = Rig::new(Made {
        liked: Mutex::new(vec![Some(vec!["a", "b"])]),
        ..Made::default()
    });
    rig.songs(false).await;
    *rig.api.liked.lock().unwrap() = vec![Some(vec!["c"]), None];
    assert_eq!(rig.songs(true).await, ["a", "b"]);
    *rig.api.liked.lock().unwrap() = vec![Some(vec!["c"])];
    assert_eq!(rig.songs(false).await, ["c"]);
}

#[tokio::test]
async fn a_sign_out_forgets_the_library() {
    let rig = Rig::new(Made {
        liked: Mutex::new(vec![Some(vec!["a"])]),
        ..Made::default()
    });
    rig.songs(false).await;
    rig.pages.forget(SLUG);
    let rig = rig.restart();
    *rig.api.liked.lock().unwrap() = vec![None];
    assert!(rig.songs(false).await.is_empty());
}

#[tokio::test]
async fn a_long_playlist_goes_on_from_the_page_that_broke() {
    let rig = Rig::new(Made::default());
    rig.api.broken.store(true, Ordering::Relaxed);
    let opened = &rig.pages.opened;
    assert_eq!(
        names(
            &opened
                .playlist(&rig.accounts, SLUG, &rig.signed, "p")
                .await
                .unwrap()
                .tracks
        ),
        ["a"]
    );
    assert!(
        opened
            .finish(&rig.accounts, SLUG, &rig.signed, "p")
            .await
            .is_err()
    );
    assert!(
        rig.accounts.is_partial(SLUG, "p"),
        "playing it reads the rest"
    );
    assert_eq!(
        names(
            &opened
                .known(&rig.accounts, SLUG, &rig.signed, "p")
                .await
                .unwrap()
                .tracks
        ),
        ["a", "b"]
    );
    rig.api.broken.store(false, Ordering::Relaxed);
    let whole = opened
        .finish(&rig.accounts, SLUG, &rig.signed, "p")
        .await
        .unwrap();
    assert_eq!(
        (names(&whole.tracks), whole.continuation.is_none()),
        (vec!["a", "b", "c"], true)
    );
    assert!(!rig.accounts.is_partial(SLUG, "p"));
}

#[tokio::test]
async fn an_edit_changes_the_songs_held_of_a_whole_playlist_and_drops_a_part_of_one() {
    let rig = Rig::new(Made::default());
    let opened = &rig.pages.opened;
    let without_b = |songs: &mut Vec<music::Track>| songs.retain(|song| song.name != "b");
    opened
        .playlist(&rig.accounts, SLUG, &rig.signed, "p")
        .await
        .unwrap();
    assert_eq!(opened.amend_songs(SLUG, "p", without_b), None);
    opened
        .finish(&rig.accounts, SLUG, &rig.signed, "p")
        .await
        .unwrap();
    assert_eq!(opened.amend_songs(SLUG, "p", without_b), Some(2));
    opened.amend(SLUG, "p", |list| list.name = "New".to_owned());
    let held = opened
        .known(&rig.accounts, SLUG, &rig.signed, "p")
        .await
        .unwrap();
    assert_eq!(
        (names(&held.tracks), held.playlist.name.as_str()),
        (vec!["a", "c"], "New")
    );
}

/// Waits until the disk has these songs of the playlist `p`, or nothing of it.
async fn on_disk(folder: &std::path::Path, wanted: Option<&[&str]>) {
    let cache = storage::Cache::at(folder.join("cache.sqlite"));
    let pages = archive::playlist_pages::PlaylistPages::new(cache, SLUG);
    eventually(|| {
        let kept = pages.read(&music::ItemId::provider("p"));
        kept.as_ref().map(|kept| names(&kept.tracks)) == wanted.map(<[&str]>::to_vec)
    })
    .await;
}

#[tokio::test]
async fn a_whole_playlist_is_there_after_a_restart_and_is_renewed_behind_its_page() {
    let rig = Rig::new(Made::default());
    let opened = &rig.pages.opened;
    assert!(!opened.recall(&rig.accounts, SLUG, "p").await.unwrap());
    opened
        .finish(&rig.accounts, SLUG, &rig.signed, "p")
        .await
        .unwrap();
    on_disk(&rig.folder, Some(&["a", "b", "c"])).await;
    let rig = rig.restart();
    let opened = &rig.pages.opened;
    assert!(opened.recall(&rig.accounts, SLUG, "p").await.unwrap());
    *rig.api.short.lock().unwrap() = Some(vec!["a", "d"]);
    // What the disk had stands until the service has answered.
    let known = || opened.known(&rig.accounts, SLUG, &rig.signed, "p");
    assert_eq!(names(&known().await.unwrap().tracks), ["a", "b", "c"]);
    opened
        .renew(&rig.accounts, SLUG, &rig.signed, "p")
        .await
        .unwrap();
    assert_eq!(names(&known().await.unwrap().tracks), ["a", "d"]);
    on_disk(&rig.folder, Some(&["a", "d"])).await;
    // Songs were added, and only the service knows where.
    opened.forget_playlist(SLUG, "p");
    on_disk(&rig.folder, None).await;
}

#[tokio::test]
async fn a_playlist_changed_while_it_is_renewed_stays_as_the_change_left_it() {
    let gate = Arc::new(Notify::new());
    let rig = Rig::new(Made {
        short: Mutex::new(Some(vec!["a", "b"])),
        gate: Some(gate.clone()),
        ..Made::default()
    });
    let opened = &rig.pages.opened;
    gate.notify_one();
    opened
        .playlist(&rig.accounts, SLUG, &rig.signed, "p")
        .await
        .unwrap();
    let renewed = opened.renew(&rig.accounts, SLUG, &rig.signed, "p");
    let changed = async {
        opened.amend_songs(SLUG, "p", |songs| songs.truncate(1));
        gate.notify_one();
    };
    let (renewed, ()) = futures::join!(renewed, changed);
    renewed.unwrap();
    let held = opened
        .known(&rig.accounts, SLUG, &rig.signed, "p")
        .await
        .unwrap();
    assert_eq!(names(&held.tracks), ["a"]);
}

#[tokio::test]
async fn a_signed_out_account_leaves_no_playlist_behind() {
    let gate = Arc::new(Notify::new());
    let rig = Rig::new(Made {
        short: Mutex::new(Some(vec!["a"])),
        gate: Some(gate.clone()),
        ..Made::default()
    });
    let opened = &rig.pages.opened;
    let read = || opened.playlist(&rig.accounts, SLUG, &rig.signed, "p");
    gate.notify_one();
    read().await.unwrap();
    // The write of what was just read may still wait.
    rig.pages.forget(SLUG);
    assert!(!opened.recall(&rig.accounts, SLUG, "p").await.unwrap());
    let left = async {
        rig.pages.forget(SLUG);
        gate.notify_one();
    };
    let (late, ()) = futures::join!(read(), left);
    late.unwrap();
    assert!(!opened.recall(&rig.accounts, SLUG, "p").await.unwrap());
}

#[tokio::test]
async fn a_change_to_a_part_of_a_playlist_takes_its_old_copy_off_the_disk() {
    let rig = Rig::new(Made::default());
    let opened = &rig.pages.opened;
    opened
        .finish(&rig.accounts, SLUG, &rig.signed, "p")
        .await
        .unwrap();
    // The page is opened again and only its first songs are in when the name changes.
    opened
        .playlist(&rig.accounts, SLUG, &rig.signed, "p")
        .await
        .unwrap();
    opened.amend(SLUG, "p", |list| list.name = "New".to_owned());
    on_disk(&rig.folder, None).await;
}

#[tokio::test]
async fn what_follows_an_album_is_told_apart_by_its_artist() {
    let rig = Rig::new(Made::default());
    let catalog = rig.pages.opened.catalog(SLUG, &rig.signed);
    catalog.beside("one", None).await.unwrap();
    assert!(catalog.peek_beside("one", None).is_some());
    assert!(catalog.peek_beside("one", Some("ada")).is_none());
    catalog.similar("ada", Some("one")).await.unwrap();
    assert!(catalog.peek_similar("ada").is_some());
    assert!(catalog.peek_beside("one", Some("ada")).is_some());
}

#[tokio::test]
async fn an_album_is_read_once_for_each_session() {
    let rig = Rig::new(Made::default());
    let opened = &rig.pages.opened;
    let kept = |signed: &Arc<Signed>| {
        opened
            .catalog(SLUG, signed)
            .pages
            .peek_album("one")
            .is_some()
    };
    assert!(!kept(&rig.signed));
    for _ in 0..2 {
        let catalog = opened.catalog(SLUG, &rig.signed);
        catalog.pages.album("one").await.unwrap();
    }
    assert!(kept(&rig.signed));
    assert_eq!(rig.api.asked.load(Ordering::Relaxed), 1);
    let other = Rig::over(rig.folder.clone(), rig.api.clone());
    assert!(!kept(&other.signed));
}

#[tokio::test]
async fn an_edited_playlist_changes_in_the_library_at_once() {
    let rig = Rig::new(Made::default());
    let library = &rig.pages.library;
    let made = || music::Playlist {
        name: "Mine".to_owned(),
        ..Default::default()
    };
    library.open(SLUG, &rig.signed, false).await;
    library.amend_playlists(SLUG, &rig.signed, |lists| lists.push(made()));
    assert_eq!(library.lists(SLUG).playlists.len(), 1);
    // The provider lists none yet, and only a read that is asked for says so.
    library.open(SLUG, &rig.signed, true).await;
    assert!(library.lists(SLUG).playlists.is_empty());
}

#[tokio::test]
async fn playlists_read_twice_at_once_are_listed_once() {
    let rig = Rig::new(Made::default());
    let mine = music::Playlist {
        id: music::ItemId::provider("p"),
        name: "Mine".to_owned(),
        ..Default::default()
    };
    let library = &rig.pages.library;
    *rig.api.lists.lock().unwrap() = vec![mine];
    library.open(SLUG, &rig.signed, false).await;
    for wait in 0..4 {
        library.reread_playlists(SLUG, &rig.signed);
        library.reread_playlists(SLUG, &rig.signed);
        tokio::time::sleep(Duration::from_millis(5 * wait)).await;
        library.open(SLUG, &rig.signed, true).await;
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(library.lists(SLUG).playlists.len(), 1);
    }
}

#[tokio::test]
async fn the_folders_come_with_the_playlists_and_outlast_a_failed_read() {
    let rig = Rig::new(Made {
        outline: Mutex::new(Some(folders::tests::entries())),
        ..Made::default()
    });
    *rig.api.lists.lock().unwrap() = ["a", "b", "c"]
        .map(|id| folders::tests::playlist(id, true))
        .to_vec();
    let library = &rig.pages.library;
    let top = || {
        let (lists, copier) = (library.lists(SLUG).playlists, rig.accounts.copier(SLUG));
        let outline = library.outline(SLUG, Some(&rig.signed));
        folders::tests::names(&outline.top(&lists, &Default::default(), &copier))
    };
    library.open(SLUG, &rig.signed, false).await;
    assert_eq!(top(), ["Rock/", "Ambient/", "c"]);
    assert_eq!(
        library.lists(SLUG).playlists.len(),
        3,
        "the list to add songs to stays flat"
    );

    *rig.api.outline.lock().unwrap() = None;
    library.open(SLUG, &rig.signed, true).await;
    assert_eq!(top(), ["Rock/", "Ambient/", "c"]);

    *rig.api.outline.lock().unwrap() = Some(Vec::new());
    library.reread_playlists(SLUG, &rig.signed);
    eventually(|| top() == ["a", "b", "c"]).await;
    library.forget(SLUG);
    assert!(top().is_empty());
}

#[derive(Default)]
struct Feeds(Mutex<Vec<HomeFeed>>);

impl HomeSink for Feeds {
    fn feed(&self, feed: HomeFeed) {
        self.0.lock().unwrap().push(feed);
    }
    fn settled(&self, _: HomeFeed) {}
}

fn shelf(title: &str) -> GenreSection {
    GenreSection {
        title: title.to_owned(),
        items: vec![GenreItem::Track(song("s"))],
        more: None,
    }
}

#[tokio::test]
async fn an_empty_home_is_mixed_from_the_library_and_asked_for_again() {
    tokio::time::pause();
    let homes = VecDeque::from([
        music::HomeFeed::default(),
        music::HomeFeed {
            sections: vec![shelf("back")],
            ..Default::default()
        },
    ]);
    let liked = Mutex::new(vec![Some(vec!["a", "b"])]);
    let rig = Rig::new(Made {
        homes: Mutex::new(homes),
        liked,
        ..Made::default()
    });
    let sink = Arc::new(Feeds::default());
    let homes = &rig.pages.homes;
    homes
        .read(
            rig.accounts.clone(),
            SLUG.to_owned(),
            rig.signed.clone(),
            sink.clone(),
        )
        .await
        .unwrap();
    {
        let feeds = sink.0.lock().unwrap();
        assert_eq!(feeds.last().unwrap().quick_picks.len(), 2);
        assert!(feeds.last().unwrap().shelves.is_empty());
    }
    tokio::time::sleep(Duration::from_secs(4)).await;
    let feeds = sink.0.lock().unwrap();
    assert_eq!(feeds.last().unwrap().shelves[0].title, "back");
    assert_eq!(feeds.last().unwrap().quick_picks.len(), 2);
}

#[tokio::test]
async fn a_home_says_that_quick_picks_are_on_their_way_until_the_mix_is_in() {
    tokio::time::pause();
    let full = || music::HomeFeed {
        sections: vec![shelf("first")],
        ..Default::default()
    };
    // The last service answers only when it is asked again, after a first mix that came out empty.
    for (homes, liked, picks) in [
        (vec![full()], vec!["a", "b"], 2),
        (vec![full()], Vec::new(), 0),
        (vec![music::HomeFeed::default(), full()], Vec::new(), 0),
    ] {
        let rig = Rig::new(Made {
            homes: Mutex::new(homes.into()),
            liked: Mutex::new(vec![Some(liked)]),
            ..Made::default()
        });
        let sink = Arc::new(Feeds::default());
        let (accounts, signed) = (rig.accounts.clone(), rig.signed.clone());
        let homes = &rig.pages.homes;
        homes
            .read(accounts, SLUG.to_owned(), signed, sink.clone())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(4)).await;
        eventually(|| {
            let feeds = sink.0.lock().unwrap();
            feeds.last().is_some_and(|feed| !feed.picking)
        })
        .await;
        let feeds = sink.0.lock().unwrap();
        assert!(feeds[0].picking && feeds[0].quick_picks.is_empty());
        assert_eq!(feeds.last().unwrap().quick_picks.len(), picks);
        assert_eq!(feeds.last().unwrap().shelves.len(), 1);
    }
}

#[derive(Default)]
struct Hits(Mutex<Vec<SearchResults>>);

impl SearchSink for Hits {
    fn results(&self, results: SearchResults) {
        self.0.lock().unwrap().push(results);
    }
}

#[tokio::test]
async fn a_search_lists_the_library_first_and_asks_again_only_after_a_failure() {
    let rig = Rig::new(Made {
        liked: Mutex::new(vec![Some(vec!["found mine"])]),
        ..Made::default()
    });
    rig.songs(false).await;
    rig.api.albums_fail.store(true, Ordering::Relaxed);
    let before = rig.api.asked.load(Ordering::Relaxed);
    let sink = Hits::default();
    let search = || {
        rig.pages
            .searches
            .search(&rig.accounts, SLUG, &rig.signed, "found", &sink)
    };
    search().await.unwrap();
    {
        let hits = sink.0.lock().unwrap();
        assert_eq!(
            hits[0].tracks.len(),
            1,
            "the library answers before the service"
        );
        assert_eq!(hits.last().unwrap().tracks[0].name, "found mine");
        assert_eq!(hits.last().unwrap().tracks.len(), 2);
    }
    rig.api.albums_fail.store(false, Ordering::Relaxed);
    search().await.unwrap();
    search().await.unwrap();
    assert_eq!(rig.api.asked.load(Ordering::Relaxed) - before, 2);
}

#[tokio::test]
async fn the_releases_are_read_until_their_list_grows() {
    let rig = Rig::new(Made::default());
    let catalog = rig.pages.opened.catalog(SLUG, &rig.signed);
    let release = |id: &str, name: &str, date: &str, tracks| music::Album {
        id: ItemId::provider(id),
        name: name.into(),
        release_type: match tracks {
            1 => music::ReleaseType::Single,
            _ => music::ReleaseType::Album,
        },
        release_date: music::ReleaseDate::parse(date),
        track_count: tracks,
        ..music::Album::default()
    };
    let (sender, pages) = tokio::sync::mpsc::channel(8);
    // Every album made here holds the song "a".
    let albums = vec![release("record", "Record", "2025-05-01", 9)];
    let releases = Releases::new(albums, false, Some(pages));
    for (id, name, date) in [
        ("remix", "b", "2025-04-02"),
        ("ahead", "a", "2025-04-01"),
        ("old", "c", "2011-01-01"),
    ] {
        let items = vec![release(id, name, date, 1)];
        sender.send(Ok(Page { total: None, items })).await.unwrap();
    }
    drop(sender);
    let shown = |filter| {
        let known = releases.known();
        let listed = known.list(filter);
        let seats = listed.seats.into_iter();
        let ids: Vec<_> = seats
            .map(|seat| known.albums()[seat].id.as_str().to_owned())
            .collect();
        (ids.join(" "), listed.whole)
    };
    let all = ReleaseFilter::All;
    assert_eq!(shown(all), (String::new(), false));
    releases.read_on(&catalog, all).await;
    assert_eq!(shown(all), ("record".into(), false));
    releases.read_on(&catalog, all).await;
    assert_eq!(shown(all), ("record remix".into(), false));
    releases.read_on(&catalog, all).await;
    assert_eq!(shown(all), ("record remix old".into(), false));
    releases.read_on(&catalog, all).await;
    assert_eq!(shown(all), ("record remix old".into(), true));
    let singles = shown(ReleaseFilter::Singles);
    assert_eq!(singles, ("remix ahead old".into(), true));
    assert!(!releases.broke());

    // A page that fails ends the list for now, and the next page that is opened reads it anew.
    let (sender, pages) = tokio::sync::mpsc::channel(8);
    let releases = Releases::new(Vec::new(), false, Some(pages));
    sender.send(Err(anyhow::anyhow!("gone"))).await.unwrap();
    releases.read_on(&catalog, all).await;
    assert!(releases.known().list(all).whole && releases.broke());
}
