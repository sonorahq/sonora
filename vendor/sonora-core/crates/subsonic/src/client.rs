use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, anyhow, bail};
use async_trait::async_trait;
use engine::Loudness;
use futures::{StreamExt as _, TryStreamExt as _, stream};
use music::Library;
use music::answer::{self, Bounded as _, MOST_ENTRIES};
use music::cover::{self, CoverLimits};
use music::editions;
use music::escape;
use music::features::{
    CollectionRadio, PlaylistCovers, PlaylistOrder, PlaylistVisibility, Radio, RadioStations,
    ServerShares, SmartPlaylists,
};
use music::fitted;
use music::order;
use music::smart::SmartPlaylistUpdate;
use music::{
    Album, AlbumCatalogue, AlbumDetail, Artist, ArtistProfile, ArtistRef, Codec, CoverSize, Genre,
    GenreDetail, GenreItem, GenreSection, HomeFeed, ItemId, MediaKind, MusicApi, Playlist,
    PlaylistDetail, Plays, RadioSeed, RadioStation, Report, SUGGESTIONS, SavedArtist,
    SmartPlaylist, SmartRules, StationDraft, Track, Transcode, UserProfile, distinct_covers,
    iso_8601_to_epoch,
};
use opensubsonic::api::lists::AlbumListType;
use opensubsonic::data::{AlbumId3, AlbumWithSongsId3, Child, Genre as SourceGenre};
use opensubsonic::{
    AlbumListOptions, Auth, Client, RandomSongsOptions, Search3Options, StreamOptions,
    UpdatePlaylistOptions,
};
use tokio::sync::{Mutex, OnceCell};
use tokio::task::JoinSet;

use crate::auth::Signature;
use crate::wire;

const PORTRAIT_LIMIT: usize = 24;
const RADIO_COUNT: i32 = 25;
/// How many similar artists lend their albums to a thin rail, and how many albums each
/// lends.
const SIMILAR_ARTISTS: usize = 6;
const SIMILAR_RELEASES: usize = 2;
const HOME_SONGS: i32 = 25;
const HOME_ALBUMS: i32 = 12;
/// How many of the albums played last the history reads its songs from.
const RECENT_ALBUMS: i32 = 30;
/// How many albums playing an artist or reading the history asks for at once.
const ALBUM_READS: usize = 4;
/// How many songs `getTopSongs` ranks for the artist page.
const TOP_SONGS: i32 = 20;
/// How many pages of songs that match an artist's name are read. A common word matches much of a
/// library, and past this many the songs the artist only guests on are left out.
const NAME_PAGES: usize = 10;
const LIBRARY_PAGE: i32 = 500;
/// One page of the library membership walk.
const SCOPE_PAGE: i32 = 500;
/// The most pages the walk reads before it calls the library too large to verify.
const SCOPE_PAGES: i32 = 100;
/// How long a read of the library's album ids stands before the next scoped artist call reads
/// it again, so albums added on the server show up without a restart.
const SCOPE_TTL: Duration = Duration::from_secs(10 * 60);
const API_VERSION: &str = "1.16.1";
const CLIENT_NAME: &str = "sonora";
/// The first Navidrome that takes a playlist picture through its own API.
const NAVIDROME_COVERS: (u32, u32) = (0, 61);
/// The first Navidrome that keeps several libraries and reads every `musicFolderId` a request
/// names together.
const NAVIDROME_LIBRARIES: (u32, u32) = (0, 58);
/// The first Navidrome declared to take smart playlists through its own API. The create,
/// edit and read contract is the same across the 0.64 releases (their playlist REST adapters
/// differ only in delete error mapping, which these calls do not use), and the live exercise
/// ran against 0.64.2. An earlier Navidrome may answer them, but only a version whose
/// contract was verified is declared.
const NAVIDROME_SMART: (u32, u32) = (0, 64);
/// The first Navidrome that makes share links through `createShare`.
const NAVIDROME_SHARES: (u32, u32) = (0, 49);
/// The first Navidrome that reads a song's subtitle tag and joins it onto the Subsonic title.
const NAVIDROME_SUBTITLES: (u32, u32) = (0, 55);
/// How many song ids one subtitle lookup names, which keeps its url under the 8 KB a proxy
/// such as nginx takes by default.
const SUBTITLE_BATCH: usize = 150;
/// How many subtitle lookups run at once.
const SUBTITLE_READS: usize = 4;
/// How long a list waits for its subtitles before it shows without them, since the http client
/// has no timeout of its own.
const SUBTITLE_DEADLINE: Duration = Duration::from_secs(5);
/// How long a native sign-in may take. It holds every other native request back, so one that is
/// never answered has to end. Readers that cannot wait this long bound their whole lookup.
const NAVIDROME_SIGN_IN_WAIT: Duration = Duration::from_secs(15);
/// How long a failed native sign-in keeps every feature of the account from trying another. Navidrome
/// takes five in twenty seconds by default. A reader that tries again after a longer pause gets one.
const NAVIDROME_SIGN_IN_COOLDOWN: Duration = Duration::from_secs(10);
/// Navidrome takes up to 10 MB by default, and shows a cover at most this large.
const PLAYLIST_COVER: CoverLimits = CoverLimits {
    side: 1500,
    bytes: 4 * 1024 * 1024,
};
/// The OpenSubsonic extension that takes a playback position and state.
const PLAYBACK_REPORT: &str = "playbackReport";
/// The OpenSubsonic extension that takes every parameter as a form body, so a long song list
/// does not have to fit in the address.
const FORM_POST: &str = "formPost";
/// The edge of a list cover, in pixels.
pub(crate) const COVER: i32 = 300;
/// The edge of a large cover, wide enough for the fullscreen player on a 2x display. The server
/// only scales down, so a smaller original comes back as it is. Asking for the original instead
/// would send whole multi-megabyte scans to every album card.
const COVER_LARGE: i32 = 1200;

/// The album ids of the chosen library and when they were read.
type Membership = (Instant, Arc<HashSet<String>>);

/// Who Navidrome's own API says the listener is.
#[derive(Clone, Debug, Default)]
pub(crate) struct NavidromeAccount {
    /// The name an admin gave the account, which only other people read. Often the username.
    pub(crate) name: String,
    /// Whether the account may read the server's list of users.
    pub(crate) admin: bool,
}

/// The native token and the earliest retry after a failed or cancelled sign-in.
#[derive(Default)]
struct NavidromeSignIn {
    /// A fresh allocation also distinguishes renewals that return identical token bytes.
    token: Option<Arc<NavidromeToken>>,
    /// Who the last sign-in that went through answered for.
    account: NavidromeAccount,
    retry_after: Option<Instant>,
}

/// A renewed token keeps its cooldown until the API accepts it. A caller canceled before
/// reaching the API cannot accidentally clear it, and a late response only marks its own token.
struct NavidromeToken {
    value: String,
    retry_after: Option<Instant>,
    accepted: AtomicBool,
}

impl NavidromeToken {
    fn new(value: String, renewed: bool) -> Arc<Self> {
        Arc::new(Self {
            value,
            retry_after: renewed.then(|| Instant::now() + NAVIDROME_SIGN_IN_COOLDOWN),
            accepted: AtomicBool::new(false),
        })
    }

    fn can_renew(&self, now: Instant) -> bool {
        self.accepted.load(Ordering::Relaxed) || self.retry_after.is_none_or(|until| now >= until)
    }

    fn observe(&self, response: &reqwest::Response) {
        if response.status().is_success() {
            self.accepted.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Clone)]
pub struct SubsonicClient {
    client: Client,
    pub(crate) username: String,
    /// The password Navidrome's own API signs in with, which a playlist picture goes through.
    password: String,
    /// The fixed signature as a query, which every hand-built Subsonic url starts with.
    pub(crate) signed: String,
    /// The server address with no trailing slash.
    pub(crate) server: String,
    pub(super) http: reqwest::Client,
    /// The client Navidrome's own API is asked through, with the password and the token it gave.
    /// It never follows a redirect off the server.
    native: reqwest::Client,
    /// The cover art endpoint with the fixed signature already on it. The library client signs
    /// every url afresh, which would give one cover a new url on every conversion and defeat
    /// every image cache between here and the screen.
    covers: String,
    /// The OpenSubsonic extensions the server lists, asked the first time one matters. A plain
    /// Subsonic server lists none.
    extensions: Arc<OnceCell<HashSet<String>>>,
    /// The libraries every scoped request is limited to, chosen in settings, as the
    /// `musicFolderId` values requests carry. Empty reads the whole server. It is fixed for the
    /// client's life, because a change rebuilds the session.
    folders: Vec<String>,
    /// The chosen libraries' album ids and when they were read, shared by every clone so one
    /// walk serves every artist page until `SCOPE_TTL` runs out.
    scope: Arc<Mutex<Option<Membership>>>,
    /// The server's Navidrome release, asked the first time a Navidrome-only call needs it.
    navidrome: Arc<OnceCell<Option<(u32, u32)>>>,
    /// The account's token for Navidrome's own API, signed in once and reused: the sign-in
    /// endpoint is rate-limited, so a run of playlist calls shares one token and signs in
    /// again only after the server refuses it.
    sign_in: Arc<Mutex<NavidromeSignIn>>,
}

/// The request options that take a `musicFolderId`, so `SubsonicClient::scoped` can limit any
/// of them to the chosen libraries.
trait InFolder {
    fn in_folders(self, folders: Vec<String>) -> Self;
}

impl InFolder for Search3Options {
    fn in_folders(self, folders: Vec<String>) -> Self {
        self.music_folder_ids(folders)
    }
}

impl InFolder for AlbumListOptions {
    fn in_folders(self, folders: Vec<String>) -> Self {
        self.music_folder_ids(folders)
    }
}

impl InFolder for RandomSongsOptions {
    fn in_folders(self, folders: Vec<String>) -> Self {
        self.music_folder_ids(folders)
    }
}

/// What the listener starred, in the server's order.
#[derive(Debug, Default)]
pub(crate) struct Starred {
    pub(crate) songs: Vec<Track>,
    pub(crate) albums: Vec<Album>,
    pub(crate) artists: Vec<SavedArtist>,
}

/// What the server records about a track that playback wants before the decoder can tell.
#[derive(Clone, Debug, Default)]
pub struct Details {
    pub duration: Option<Duration>,
    /// The track's ReplayGain, which OpenSubsonic servers such as Navidrome report and plain
    /// Subsonic servers do not.
    pub loudness: Option<Loudness>,
    /// The bit rate of the file the server holds, in kilobits a second.
    pub kbps: Option<u32>,
    /// How many bytes that file is.
    pub size: Option<u64>,
    /// The artist and title, which a plain download's file is named after.
    pub label: Option<String>,
}

/// The ids a paged listing already holds, so a repeat page tells it apart from fresh rows. Some
/// servers answer every offset with their first page; without the check such a server would be
/// asked for pages forever.
#[derive(Default)]
struct Paged {
    seen: HashSet<String>,
}

impl Paged {
    /// Records the ids of one page, answering which positions were new and what the page means
    /// for the listing. Only an empty page ends it normally: a server is free to answer fewer
    /// rows than asked, so a short page is just another page. A nonempty page whose rows were
    /// all seen before means the server ignores the offset; asking again would loop forever,
    /// and what it served so far is its first page, not the whole listing.
    fn absorb(&mut self, ids: &[String]) -> (Vec<bool>, Turn) {
        let fresh: Vec<bool> = ids.iter().map(|id| self.seen.insert(id.clone())).collect();
        let turn = match ids.is_empty() {
            true => Turn::End,
            false if fresh.iter().any(|fresh| *fresh) => Turn::More,
            false => Turn::Stalled,
        };
        (fresh, turn)
    }
}

/// What one page meant for a paged listing.
enum Turn {
    /// Fresh rows arrived; ask for the next page.
    More,
    /// An empty page: the listing is complete.
    End,
    /// A nonempty page whose rows were all seen before. The server ignores the offset, so the
    /// listing cannot be completed by paging.
    Stalled,
}

impl SubsonicClient {
    pub fn new(
        server: String,
        username: String,
        password: String,
        signature: &Signature,
        libraries: Vec<i64>,
    ) -> Result<Self> {
        let server = server.trim_end_matches('/').to_owned();
        let client = Client::new(&server, Auth::token(&username, password.clone()))
            .context("cannot parse the subsonic server address")?
            .with_client_name(CLIENT_NAME);
        let signed = format!(
            "u={}&t={}&s={}&v={API_VERSION}&c={CLIENT_NAME}&f=json",
            escape::component(&username),
            escape::component(&signature.token),
            escape::component(&signature.salt),
        );
        let covers = format!("{server}/rest/getCoverArt?{signed}");
        Ok(Self {
            client,
            username,
            password,
            signed,
            server,
            http: unreferred(),
            native: at_home(),
            covers,
            extensions: Arc::default(),
            folders: libraries.iter().map(i64::to_string).collect(),
            scope: Arc::default(),
            navidrome: Arc::default(),
            sign_in: Arc::default(),
        })
    }

    /// The library scope as the calls that take a list of `musicFolderId` values want it.
    fn folder_refs(&self) -> Vec<&str> {
        self.folders.iter().map(String::as_str).collect()
    }

    /// Limits a request's options to the chosen libraries, or leaves them alone when the
    /// account reads the whole server.
    fn scoped<O: InFolder>(&self, options: O) -> O {
        options.in_folders(self.folders.clone())
    }

    /// The album ids of the chosen libraries, or `None` for an account that reads the whole
    /// server. `getArtist` and `getTopSongs` take no library, so their answers are filtered
    /// against this set. The read is cached for `SCOPE_TTL`, and concurrent callers wait for the
    /// one walk in flight. A failed read is not cached.
    async fn library_albums(&self) -> Result<Option<Arc<HashSet<String>>>> {
        if self.folders.is_empty() {
            return Ok(None);
        }
        let mut scope = self.scope.lock().await;
        if let Some((read, albums)) = scope.as_ref()
            && read.elapsed() < SCOPE_TTL
        {
            return Ok(Some(albums.clone()));
        }
        let albums = Arc::new(self.scoped_album_ids(&self.folders).await?);
        *scope = Some((Instant::now(), albums.clone()));
        Ok(Some(albums))
    }

    /// The songs of a similar-songs answer that are in the chosen library, since those endpoints
    /// take no library. `None` when the library's albums cannot be read.
    async fn held(&self, songs: Vec<Child>) -> Option<Vec<Track>> {
        let held = self.library_albums().await.ok()?;
        let mut tracks: Vec<Track> = songs
            .into_iter()
            .map(|song| self.song(song))
            .filter(|track| on_held(track, held.as_deref()))
            .collect();
        self.mark_subtitles(&mut tracks).await;
        Some(tracks)
    }

    /// Every album id in the given libraries, paged through the empty-query search that every
    /// OpenSubsonic server must answer with all of its data. Only an empty page ends the walk,
    /// since a short page can be a server cap rather than the end. A page that adds nothing
    /// means the server ignores offsets, and more than `SCOPE_PAGES` pages means the library is
    /// too large to verify. Both fail, because partial membership would hide albums the library
    /// holds.
    async fn scoped_album_ids(&self, folders: &[String]) -> Result<HashSet<String>> {
        let mut ids = HashSet::new();
        let mut offset = 0;
        for _ in 0..SCOPE_PAGES {
            let found = self
                .client
                .search3(
                    "",
                    &Search3Options::new()
                        .artist_count(0)
                        .album_count(SCOPE_PAGE)
                        .album_offset(offset)
                        .song_count(0)
                        .music_folder_ids(folders.iter().cloned()),
                )
                .await
                .map_err(bare)
                .context("cannot read the chosen library's contents")?;
            if found.album.is_empty() {
                return Ok(ids);
            }
            offset += found.album.len() as i32;
            let before = ids.len();
            ids.extend(found.album.into_iter().map(|album| album.id));
            if ids.len() == before {
                anyhow::bail!("the server repeats one page of the library's contents");
            }
        }
        anyhow::bail!("the chosen library is too large to verify")
    }

    /// The libraries the server lists for this account, sorted by name. Anything the account
    /// cannot read is the server's to leave out.
    pub async fn music_folders(&self) -> Result<Vec<Library>> {
        let mut folders = self
            .client
            .get_music_folders()
            .await
            .map_err(bare)
            .context("cannot load the libraries")?
            .into_iter()
            .map(|folder| Library {
                id: folder.id,
                name: folder.name,
            })
            .collect::<Vec<_>>();
        folders.sort_by_key(|folder| folder.name.clone().unwrap_or_default().to_lowercase());
        Ok(folders)
    }

    /// The server's Navidrome release, asked once per client: `Some(version)` when the ping
    /// names a Navidrome, `None` for any other server or one that cannot be asked.
    pub(crate) async fn navidrome_release(&self) -> Option<(u32, u32)> {
        *self
            .navidrome
            .get_or_init(|| async {
                let url = format!("{}/rest/ping?{}", self.server, self.signed);
                let answer: serde_json::Value = match self.http.get(url).send().await {
                    Ok(response) => response.json_within().await.unwrap_or_default(),
                    Err(error) => {
                        // the address signs the listener in, so it stays out of the log
                        let error = error.without_url();
                        log::info!("subsonic: cannot ask what the server is: {error:#}");
                        return None;
                    }
                };
                let response = &answer["subsonic-response"];
                match response["type"].as_str() == Some("navidrome") {
                    true => response["serverVersion"].as_str().and_then(release),
                    false => None,
                }
            })
            .await
    }

    /// Whether the server is a Navidrome that reads several libraries in one request, so an
    /// account can be limited to more than one. Any other server reads only the first.
    pub async fn reads_several_folders(&self) -> bool {
        self.navidrome_release()
            .await
            .is_some_and(|version| version >= NAVIDROME_LIBRARIES)
    }

    /// Whether the server is a Navidrome that takes playlist pictures. Only its own API does,
    /// and only from 0.61 on. A server that cannot be asked counts as not taking them.
    pub async fn takes_playlist_covers(&self) -> bool {
        self.navidrome_release()
            .await
            .is_some_and(|version| version >= NAVIDROME_COVERS)
    }

    /// Whether the server is a Navidrome that creates and edits smart playlists through its
    /// own API. Only its own API does: the Subsonic playlist calls carry no rules.
    pub async fn takes_smart_playlists(&self) -> bool {
        self.navidrome_release()
            .await
            .is_some_and(|version| version >= NAVIDROME_SMART)
    }

    /// Whether the server is a Navidrome that makes share links and lets this account make
    /// them. Navidrome reports its `EnableSharing` setting as the account's share role. Other
    /// servers are left out because some of them read every shared id as a song's, so an
    /// album's id could share an unrelated song.
    pub async fn takes_shares(&self) -> bool {
        if !self
            .navidrome_release()
            .await
            .is_some_and(|version| version >= NAVIDROME_SHARES)
        {
            return false;
        }
        match self.client.get_user(&self.username).await {
            Ok(user) => user.share_role == Some(true),
            Err(error) => {
                log::info!(
                    "subsonic: cannot ask whether the account may share: {}",
                    bare(error)
                );
                false
            }
        }
    }

    /// The url of a share of `id` this account already made that has not run out, so copying
    /// the same item's link again hands out the same link. Only Navidrome's own API names the
    /// item a share is of, and only the Subsonic one gives its public url. Any failure answers
    /// `None`, and the caller makes a new share.
    async fn kept_share(&self, id: &str) -> Option<String> {
        let response = self
            .navidrome_send(reqwest::Method::GET, "/api/share", None)
            .await
            .inspect_err(|error| log::info!("subsonic: cannot list navidrome shares: {error:#}"))
            .ok()?
            .error_for_status()
            .ok()?;
        let listed: Vec<serde_json::Value> = response.json_within().await.ok()?;
        let now = jiff::Timestamp::now();
        let kept = listed
            .iter()
            .filter(|share| {
                // Navidrome signs an account in under any spelling of its name.
                share["resourceIds"].as_str() == Some(id)
                    && share["username"]
                        .as_str()
                        .is_some_and(|user| user.eq_ignore_ascii_case(&self.username))
            })
            .filter(|share| {
                share["expiresAt"]
                    .as_str()
                    .and_then(|expires| expires.parse::<jiff::Timestamp>().ok())
                    .is_none_or(|expires| expires > now)
            })
            .filter_map(|share| share["id"].as_str())
            .collect::<HashSet<_>>();
        if kept.is_empty() {
            return None;
        }
        let shares = self
            .client
            .get_shares()
            .await
            .map_err(bare)
            .inspect_err(|error| log::info!("subsonic: cannot list shares: {error}"))
            .ok()?;
        shares
            .into_iter()
            .find(|share| kept.contains(share.id.as_str()) && !share.url.is_empty())
            .map(|share| share.url)
    }

    /// Signs in to Navidrome's own API and answers the token its requests carry and whose it is.
    async fn navidrome_login(&self) -> Result<(String, NavidromeAccount)> {
        let answer: serde_json::Value = self
            .http
            .post(format!("{}/auth/login", self.server))
            .json(&serde_json::json!({
                "username": self.username,
                "password": self.password,
            }))
            .send()
            .await
            .context("cannot reach navidrome's sign-in")?
            .error_for_status()
            .context("navidrome refused the sign-in")?
            .json_within()
            .await
            .context("navidrome's sign-in answered no json")?;
        let token = answer["token"]
            .as_str()
            .context("navidrome's sign-in answered no token")?;
        let account = NavidromeAccount {
            name: answer["name"].as_str().unwrap_or_default().to_owned(),
            admin: answer["isAdmin"].as_bool().unwrap_or(false),
        };
        Ok((token.to_owned(), account))
    }

    /// Who Navidrome says the listener is, signing in first when nothing has yet.
    pub(crate) async fn navidrome_account(&self) -> Result<NavidromeAccount> {
        self.navidrome_token(None).await?;
        Ok(self.sign_in.lock().await.account.clone())
    }

    /// Gets the account's token, renewing it only if it is the one the request rejected.
    async fn navidrome_token(
        &self,
        rejected: Option<&Arc<NavidromeToken>>,
    ) -> Result<Arc<NavidromeToken>> {
        let mut sign_in = self.sign_in.lock().await;
        if let Some(token) = sign_in
            .token
            .as_ref()
            .filter(|token| rejected.is_none_or(|rejected| !Arc::ptr_eq(token, rejected)))
        {
            return Ok(token.clone());
        }
        let now = Instant::now();
        if sign_in.retry_after.is_some_and(|deadline| now < deadline)
            || rejected.is_some_and(|token| !token.can_renew(now))
        {
            bail!("navidrome sign-in is waiting to retry");
        }
        sign_in.token = None;
        // Reserve the cooldown before awaiting, since a caller can cancel the sign-in.
        sign_in.retry_after = Some(now + NAVIDROME_SIGN_IN_COOLDOWN);
        let signed_in =
            match tokio::time::timeout(NAVIDROME_SIGN_IN_WAIT, self.navidrome_login()).await {
                Ok(signed_in) => signed_in,
                Err(_) => Err(anyhow!("navidrome sign-in took too long")),
            };
        let (value, account) = signed_in.inspect_err(|_| {
            sign_in.retry_after = Some(Instant::now() + NAVIDROME_SIGN_IN_COOLDOWN)
        })?;
        let token = NavidromeToken::new(value, rejected.is_some());
        sign_in.token = Some(token.clone());
        sign_in.account = account;
        sign_in.retry_after = None;
        Ok(token)
    }

    /// Sends a request to Navidrome's own API with headers or body configured by `prepare`.
    /// A reused token can lapse while the client is open, so a 401 signs in once more and
    /// retries the call.
    async fn navidrome_request(
        &self,
        method: reqwest::Method,
        path: &str,
        prepare: impl Fn(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response> {
        let build = |token: &str| {
            prepare(
                self.native
                    .request(method.clone(), format!("{}{path}", self.server))
                    .header("X-ND-Authorization", format!("Bearer {token}")),
            )
        };
        let token = self.navidrome_token(None).await?;
        let response = build(&token.value)
            .send()
            .await
            .context("cannot reach navidrome")?;
        if response.status() != reqwest::StatusCode::UNAUTHORIZED {
            token.observe(&response);
            return Ok(response);
        }
        let fresh = self.navidrome_token(Some(&token)).await?;
        let retry = build(&fresh.value)
            .send()
            .await
            .context("cannot reach navidrome")?;
        if retry.status() == reqwest::StatusCode::UNAUTHORIZED {
            let mut sign_in = self.sign_in.lock().await;
            if sign_in
                .token
                .as_ref()
                .is_some_and(|token| Arc::ptr_eq(token, &fresh))
            {
                // A token the API still rejects must not start another round of sign-ins.
                sign_in.token = None;
                sign_in.retry_after = Some(Instant::now() + NAVIDROME_SIGN_IN_COOLDOWN);
            }
        } else {
            fresh.observe(&retry);
        }
        Ok(retry)
    }

    /// Sends a request to Navidrome's own API with an optional json body. A reused token can
    /// lapse while the client is open, so a 401 signs in once more and retries the call.
    pub(crate) async fn navidrome_send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<reqwest::Response> {
        self.navidrome_request(method, path, |request| match &body {
            Some(body) => request.json(body),
            None => request,
        })
        .await
    }

    /// Marks the subtitle Navidrome joined onto the end of each track's name, so a list can draw
    /// it fainter. The Subsonic API names only the joined title, so the bare titles come from
    /// Navidrome's own API. A name that ends without a closing bracket cannot carry one and is
    /// never asked about. A failure leaves the tracks as they are.
    pub(crate) async fn mark_subtitles(&self, tracks: &mut [Track]) {
        let ids: Vec<String> = tracks
            .iter()
            .filter(|track| track.name.ends_with([')', ']', '}', '>']))
            .filter_map(Track::provider_id)
            .map(str::to_owned)
            .collect();
        if ids.is_empty() {
            return;
        }
        let Ok(bare) = tokio::time::timeout(SUBTITLE_DEADLINE, self.subtitled_titles(ids)).await
        else {
            log::debug!("subsonic: navidrome subtitles took too long");
            return;
        };
        for track in tracks {
            let Some(title) = track.provider_id().and_then(|id| bare.get(id)) else {
                continue;
            };
            if let Some(subtitle) = track.name.strip_prefix(title.as_str()).map(str::to_owned) {
                track.mark_subtitle(subtitle.trim_start());
            }
        }
    }

    /// The bare title of every song in `ids` that has a subtitle, by song id, read in batches.
    /// A server that joins no subtitles answers nothing, and a batch that fails is left out.
    async fn subtitled_titles(&self, ids: Vec<String>) -> HashMap<String, String> {
        if !self
            .navidrome_release()
            .await
            .is_some_and(|version| version >= NAVIDROME_SUBTITLES)
        {
            return HashMap::new();
        }
        // one sign-in up front, so a refused account costs one attempt at the rate-limited
        // endpoint rather than one per batch
        if let Err(error) = self.navidrome_token(None).await {
            log::debug!("subsonic: cannot sign in to read navidrome subtitles: {error:#}");
            return HashMap::new();
        }
        let reads: Vec<Result<Vec<(String, String)>>> =
            stream::iter(ids.chunks(SUBTITLE_BATCH).map(<[String]>::to_vec))
                .map(|batch| async move { self.bare_titles(&batch).await })
                .buffer_unordered(SUBTITLE_READS)
                .collect()
                .await;
        let mut bare = HashMap::new();
        for read in reads {
            match read {
                Ok(titles) => bare.extend(titles),
                Err(error) => log::debug!("subsonic: cannot read navidrome subtitles: {error:#}"),
            }
        }
        bare
    }

    /// The bare title of every song in `ids` that has a subtitle, by song id, from Navidrome's
    /// own API.
    async fn bare_titles(&self, ids: &[String]) -> Result<Vec<(String, String)>> {
        let query = ids
            .iter()
            .map(|id| format!("id={}", escape::component(id)))
            .collect::<Vec<_>>()
            .join("&");
        let path = format!("/api/song?{query}&_start=0&_end={}", ids.len());
        let songs: Vec<serde_json::Value> = self
            .navidrome_send(reqwest::Method::GET, &path, None)
            .await?
            .error_for_status()
            .context("navidrome refused the song lookup")?
            .json_within()
            .await
            .context("navidrome answered the song lookup with no json")?;
        Ok(songs
            .iter()
            .filter(|song| song["tags"]["subtitle"].is_array())
            .filter_map(|song| {
                Some((
                    song["id"].as_str()?.to_owned(),
                    song["title"].as_str()?.to_owned(),
                ))
            })
            .collect())
    }

    /// The playlist and its songs as the Subsonic API lists them, with no subtitles marked.
    async fn read_playlist(&self, playlist_id: &str) -> Result<PlaylistDetail> {
        let detail = self
            .client
            .get_playlist(playlist_id)
            .await
            .map_err(bare)
            .with_context(|| format!("cannot load the playlist {playlist_id}"))?;
        let tracks: Vec<Track> = detail
            .entry
            .iter()
            .map(|song| self.song(song.clone()))
            .collect();
        let cover = detail
            .cover_art
            .as_deref()
            .and_then(|id| self.cover_url(id, COVER));
        let mut playlist = wire::playlist(
            &detail.id,
            &detail.name,
            detail.owner.as_deref(),
            detail.public.unwrap_or(false),
            detail.song_count.unwrap_or(0).max(0) as u32,
            cover,
            &self.username,
        );
        playlist.read_only = detail.readonly.unwrap_or(false);
        if playlist.track_count == 0 {
            playlist.track_count = tracks.len() as u32;
        }
        if playlist.cover.is_none() {
            playlist.cover = tracks
                .iter()
                .find_map(|track| track.cover.as_deref().map(str::to_owned));
        }
        Ok(PlaylistDetail {
            playlist,
            tracks,
            continuation: None,
        })
    }

    /// The refusal a Navidrome playlist call answers with, spelled for the listener: a
    /// forbidden edit is another owner's playlist, a conflict a playlist the server keeps
    /// read-only, and an unprocessable body rules the server could not read.
    async fn playlist_refusal(response: reqwest::Response) -> anyhow::Error {
        let status = response.status();
        let reason = response.text_within().await.unwrap_or_default();
        let reason = reason.trim();
        let detail = match reason.is_empty() {
            true => String::new(),
            false => format!(": {reason}"),
        };
        match status.as_u16() {
            401 => anyhow::anyhow!("navidrome refused the account's sign-in{detail}"),
            403 => anyhow::anyhow!("navidrome refuses the change for this account{detail}"),
            404 => anyhow::anyhow!("navidrome no longer has the playlist{detail}"),
            409 => anyhow::anyhow!("navidrome keeps the playlist read-only{detail}"),
            422 => anyhow::anyhow!("navidrome could not read the rules{detail}"),
            _ => anyhow::anyhow!("navidrome refused the playlist with {status}{detail}"),
        }
    }

    /// The playlist as Navidrome's own API answers it: its rules, its owner and whether a
    /// file sync can overwrite an edit. A `rules` of null marks an ordinary playlist.
    fn read_smart_playlist(&self, value: &serde_json::Value) -> Result<SmartPlaylist> {
        let rules =
            match value["rules"].is_null() {
                true => None,
                false => Some(SmartRules::from_wire(&value["rules"]).map_err(|problem| {
                    anyhow::anyhow!("navidrome's rules do not read: {problem}")
                })?),
            };
        let owner = value["ownerName"].as_str().unwrap_or_default().to_owned();
        Ok(SmartPlaylist {
            id: value["id"]
                .as_str()
                .context("navidrome's playlist answer names no id")?
                .to_owned(),
            name: value["name"].as_str().unwrap_or_default().to_owned(),
            comment: value["comment"].as_str().unwrap_or_default().to_owned(),
            public: value["public"].as_bool().unwrap_or(false),
            // Navidrome signs an account in under any spelling of its name, so ownership
            // compares without case.
            owned: !owner.is_empty() && owner.eq_ignore_ascii_case(&self.username),
            rules,
            synced: value["sync"].as_bool().unwrap_or(false)
                && value["path"].as_str().is_some_and(|path| !path.is_empty()),
            track_count: value["songCount"].as_u64().unwrap_or(0) as u32,
            owner,
        })
    }

    /// Whether the server lists the OpenSubsonic extension `name`, asked once per client. A
    /// plain Subsonic server has no extension list and answers with an error, which counts as no.
    async fn lists(&self, name: &str) -> bool {
        self.extensions
            .get_or_init(|| async {
                match self
                    .client
                    .get_open_subsonic_extensions()
                    .await
                    .map_err(bare)
                {
                    Ok(extensions) => extensions
                        .into_iter()
                        .map(|extension| extension.name)
                        .collect(),
                    Err(error) => {
                        log::info!("subsonic: the server lists no extensions: {error:#}");
                        HashSet::new()
                    }
                }
            })
            .await
            .contains(name)
    }

    /// Replaces the songs of a playlist with `songs` in one `createPlaylist`. A server with the
    /// `formPost` extension gets them as a form body. Any other server gets the usual address,
    /// which a long playlist can push past what the server or a proxy in front of it accepts.
    async fn replace_songs(&self, playlist_id: &str, songs: &[&str]) -> Result<()> {
        if !self.lists(FORM_POST).await {
            self.client
                .create_playlist(Some(playlist_id), None, songs)
                .await
                .map_err(bare)
                .context("cannot reorder the playlist")?;
            return Ok(());
        }
        let mut form = format!(
            "{}&playlistId={}",
            self.signed,
            escape::component(playlist_id)
        );
        for song in songs {
            form.push_str("&songId=");
            form.push_str(&escape::component(song));
        }
        let answer: serde_json::Value = self
            .http
            .post(format!("{}/rest/createPlaylist", self.server))
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(form)
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .context("cannot reorder the playlist")?
            .error_for_status()
            .map_err(reqwest::Error::without_url)
            .context("the server refused the new order")?
            .json_within()
            .await
            .context("the new order answered no json")?;
        let response = &answer["subsonic-response"];
        if response["status"].as_str() != Some("ok") {
            let message = response["error"]["message"]
                .as_str()
                .unwrap_or("an unknown error");
            bail!("the server refused the new order: {message}");
        }
        Ok(())
    }

    fn cover_url(&self, id: &str, size: i32) -> Option<String> {
        Some(format!(
            "{}&id={}&size={size}",
            self.covers,
            escape::component(id)
        ))
    }

    fn cover(&self, art: Option<&str>, fallback: &str) -> Option<String> {
        self.cover_url(art.filter(|id| !id.is_empty()).unwrap_or(fallback), COVER)
    }

    fn cover_large(&self, art: Option<&str>, fallback: &str) -> Option<String> {
        self.cover_url(
            art.filter(|id| !id.is_empty()).unwrap_or(fallback),
            COVER_LARGE,
        )
    }

    pub(crate) fn song(&self, song: Child) -> Track {
        let cover = self.cover(song.cover_art.as_deref(), &song.id);
        wire::track(song, cover)
    }

    /// Everything the listener starred in the chosen libraries, dated by when they starred it.
    pub(crate) async fn starred(&self) -> Result<Starred> {
        let starred = self
            .client
            .get_starred2_in(&self.folder_refs())
            .await
            .map_err(bare)?;
        Ok(Starred {
            songs: starred
                .song
                .into_iter()
                .map(|song| {
                    let liked = iso_8601_to_epoch(song.starred.as_deref());
                    let mut track = self.song(song);
                    track.added_at = liked.or(track.added_at);
                    track
                })
                .collect(),
            albums: starred
                .album
                .into_iter()
                .map(|album| {
                    let liked = iso_8601_to_epoch(album.starred.as_deref());
                    let mut album = self.convert_album(album);
                    album.added_at = liked.or(album.added_at);
                    album
                })
                .collect(),
            artists: starred
                .artist
                .iter()
                .map(|artist| {
                    let cover = self.artist_cover(
                        artist.cover_art.as_deref(),
                        artist.artist_image_url.as_deref(),
                        &artist.id,
                        COVER,
                    );
                    SavedArtist {
                        added_at: iso_8601_to_epoch(artist.starred.as_deref()),
                        ..wire::saved_artist(artist, cover)
                    }
                })
                .collect(),
        })
    }

    fn convert_album(&self, source: AlbumId3) -> Album {
        let cover = self.cover(source.cover_art.as_deref(), &source.id);
        let large = self.cover_large(source.cover_art.as_deref(), &source.id);
        wire::album(source, cover, large)
    }

    fn detail_album(&self, detail: &AlbumWithSongsId3, tracks: usize) -> Album {
        let id = detail.id.clone();
        let cover = self.cover(detail.cover_art.as_deref(), &id);
        let large = self.cover_large(detail.cover_art.as_deref(), &id);
        let (artists, artist_refs) = wire::artists_of(
            detail.artist.clone(),
            detail.artist_id.clone(),
            detail.artists.as_ref(),
            detail.display_artist.clone(),
        );
        let year = detail.year.unwrap_or(0);
        Album {
            explicit: wire::explicit(detail.explicit_status.as_deref()),
            id: ItemId::provider(id),
            name: wire::album_name(&detail.name, detail.version.as_deref()),
            artists,
            artist_refs,
            cover,
            cover_large: large,
            release_type: wire::release_type(
                detail.release_types.as_deref(),
                detail.is_compilation,
            ),
            year,
            track_count: detail
                .song_count
                .map(|count| count.max(0) as u32)
                .unwrap_or(tracks as u32),
            release_date: wire::release_date(detail.release_date.as_ref(), year),
            label: wire::labels(detail.record_labels.as_deref()),
            copyrights: Vec::new(),
            added_at: iso_8601_to_epoch(detail.created.as_deref()),
        }
    }

    fn convert_playlist(&self, source: &opensubsonic::data::Playlist) -> Playlist {
        let cover = source
            .cover_art
            .as_deref()
            .and_then(|id| self.cover_url(id, COVER));
        Playlist {
            read_only: source.readonly.unwrap_or(false),
            ..wire::playlist(
                &source.id,
                &source.name,
                source.owner.as_deref(),
                source.public.unwrap_or(false),
                source.song_count.unwrap_or(0).max(0) as u32,
                cover,
                &self.username,
            )
        }
    }

    /// An artist's picture: the address the server names, or its cover art at `size`, the list size
    /// for a card and `COVER_LARGE` only for the artist page's own header. An address elsewhere is
    /// used only without cover art, since a server can name itself by one this app may not reach.
    fn artist_cover(
        &self,
        art: Option<&str>,
        image: Option<&str>,
        fallback: &str,
        size: i32,
    ) -> Option<String> {
        let art = art.filter(|id| !id.is_empty());
        let here = |url: &str| {
            url.strip_prefix(&self.server)
                .is_some_and(|rest| rest.starts_with('/'))
        };
        match image.filter(|url| music::stations::on_web(url)) {
            Some(url) if art.is_none() || here(url) => {
                if !here(url) {
                    music::picture::distrust(url);
                }
                Some(url.to_owned())
            }
            _ => self.cover_url(art.unwrap_or(fallback), size),
        }
    }

    /// Up to `count` songs the server ranks highest for the artist, which are none on a server that
    /// ranks nothing. Only songs on `held` albums stay, since `getTopSongs` takes no library.
    async fn ranked(&self, name: &str, count: i32, held: Option<&HashSet<String>>) -> Vec<Track> {
        let ranked = self.client.get_top_songs(name, Some(count)).await;
        let songs = ranked.unwrap_or_default().into_iter();
        songs
            .map(|song| self.song(song))
            .filter(|track| on_held(track, held))
            .collect()
    }

    /// The songs whose text matches `name`, which on Navidrome are all the songs of an artist of
    /// that name and those they guest on. A server may refuse the search or hold back pages, so a
    /// caller has to check the answer against the albums.
    async fn songs_naming(&self, name: &str) -> Result<Vec<Track>> {
        let mut paged = Paged::default();
        let mut tracks = Vec::new();
        let mut offset = 0;
        for _ in 0..NAME_PAGES {
            let options = self.scoped(
                Search3Options::new()
                    .artist_count(0)
                    .album_count(0)
                    .song_count(LIBRARY_PAGE)
                    .song_offset(offset),
            );
            let songs = match self.client.search3(name, &options).await.map_err(bare) {
                Ok(found) => found.song,
                Err(error @ opensubsonic::Error::Api(_)) => {
                    log::warn!(
                        "subsonic: the server refuses to search an artist's songs: {error:#}"
                    );
                    return Ok(tracks);
                }
                Err(error) => return Err(error).context("cannot search the songs of the artist"),
            };
            offset += songs.len() as i32;
            let ids: Vec<String> = songs.iter().map(|song| song.id.clone()).collect();
            let (fresh, turn) = paged.absorb(&ids);
            let songs = songs.into_iter().zip(fresh).filter(|(_, fresh)| *fresh);
            tracks.extend(songs.map(|(song, _)| self.song(song)));
            match turn {
                Turn::More => {}
                Turn::End => return Ok(tracks),
                Turn::Stalled => break,
            }
        }
        log::info!("subsonic: the search for {name} stopped after {offset} songs");
        Ok(tracks)
    }

    /// The album and its songs in the order it is heard, with no subtitles marked.
    async fn read_album(&self, album_id: &str) -> Result<AlbumDetail> {
        let detail = self
            .client
            .get_album(album_id)
            .await
            .map_err(bare)
            .with_context(|| format!("cannot load the album {album_id}"))?;
        let album = self.detail_album(&detail, detail.song.len());
        let mut tracks: Vec<Track> = detail
            .song
            .into_iter()
            .map(|song| self.song(song))
            .collect();
        album.date_tracks(&mut tracks);
        as_heard(&mut tracks);
        Ok(AlbumDetail {
            album,
            tracks,
            release_at: None,
        })
    }

    /// The other versions of the album the page shows, then up to `SUGGESTIONS` of the artist's
    /// other albums, each once. Both come from the artist's albums in the chosen library.
    async fn more_from_artist(
        &self,
        album_id: &str,
        artist_id: &str,
    ) -> Result<(Vec<Album>, Vec<Album>)> {
        let held = self.library_albums().await?;
        let detail = self
            .client
            .get_artist(artist_id)
            .await
            .map_err(bare)
            .with_context(|| format!("cannot load more from artist {artist_id}"))?;
        let mut releases: Vec<Album> = detail
            .album
            .into_iter()
            .filter(|album| held.as_ref().is_none_or(|held| held.contains(&album.id)))
            .map(|album| self.convert_album(album))
            .collect();
        let shown = ItemId::provider(album_id);
        let versions = editions::versions(&releases, &shown);
        releases
            .retain(|album| album.id != shown && !versions.iter().any(|held| held.id == album.id));
        let mut more = editions::distinct(releases);
        more.truncate(SUGGESTIONS);
        Ok((versions, more))
    }

    /// Up to `SUGGESTIONS` artists the server lists as similar, for the rail's artists tab.
    async fn similar_artists(&self, artist_id: &str) -> Result<Vec<SavedArtist>> {
        let info = self
            .client
            .get_artist_info2(artist_id, Some(SUGGESTIONS as i32), None)
            .await
            .map_err(bare)
            .with_context(|| format!("cannot load artists similar to {artist_id}"))?;
        Ok(info
            .similar_artist
            .into_iter()
            .filter(|artist| !artist.name.is_empty())
            .map(|artist| SavedArtist {
                cover: self.artist_cover(
                    artist.cover_art.as_deref(),
                    artist.artist_image_url.as_deref(),
                    &artist.id,
                    COVER,
                ),
                id: ItemId::provider(artist.id.clone()),
                name: artist.name.clone(),
                added_at: None,
            })
            .take(SUGGESTIONS)
            .collect())
    }

    /// A few albums each from the first similar artists, every one once, skipping the page's own
    /// album and anything outside the chosen library. This is the cross-artist half of the rail.
    /// One artist failing only shortens the rail, and an unreadable library leaves it empty.
    async fn similar_releases(&self, album_id: &str, similar: &[SavedArtist]) -> Vec<Album> {
        let held = match self.library_albums().await {
            Ok(held) => held,
            Err(error) => {
                log::warn!("subsonic: cannot scope similar releases: {error:#}");
                return Vec::new();
            }
        };
        let mut tasks = JoinSet::new();
        for artist in similar.iter().take(SIMILAR_ARTISTS) {
            let client = self.clone();
            let album_id = album_id.to_owned();
            let artist_id = artist.id.to_string();
            let held = held.clone();
            tasks.spawn(async move {
                let detail = match client.client.get_artist(&artist_id).await.map_err(bare) {
                    Ok(detail) => detail,
                    Err(error) => {
                        log::warn!("subsonic: cannot load similar artist {artist_id}: {error:#}");
                        return None;
                    }
                };
                let releases = detail
                    .album
                    .into_iter()
                    .filter(|album| held.as_ref().is_none_or(|held| held.contains(&album.id)))
                    .map(|album| client.convert_album(album))
                    .collect();
                Some(
                    editions::distinct(releases)
                        .into_iter()
                        .filter(|album| album.id.as_str() != album_id)
                        .take(SIMILAR_RELEASES)
                        .collect::<Vec<Album>>(),
                )
            });
        }
        let mut releases = Vec::new();
        while let Some(read) = tasks.join_next().await {
            if let Ok(Some(read)) = read {
                releases.extend(read);
            }
        }
        releases
    }
}

#[async_trait]
impl MusicApi for SubsonicClient {
    /// Sizes a track or album cover up for the player and the system media controls. The
    /// original is left to `cover_original`, so a whole scan never downloads for the player.
    fn cover_at(&self, cover: &str, size: CoverSize) -> Option<String> {
        match size {
            CoverSize::Large => cover_url_at(&self.covers, cover, CoverSize::Large),
            CoverSize::Full => None,
        }
    }

    fn cover_original(&self, cover: &str) -> Option<String> {
        cover_url_at(&self.covers, cover, CoverSize::Full)
    }

    fn share_url(&self, _kind: MediaKind, _id: &str) -> Option<String> {
        None
    }

    async fn profile(&self) -> Result<UserProfile> {
        self.client
            .ping()
            .await
            .map_err(bare)
            .context("cannot reach the subsonic server")?;
        Ok(wire::profile(self.username.clone()))
    }

    async fn artist(&self, artist_id: &str) -> Result<Artist> {
        let detail = self
            .client
            .get_artist(artist_id)
            .await
            .map_err(bare)
            .context("cannot load the artist")?;
        let name = detail.name.clone();
        let cover_large = self.artist_cover(
            detail.cover_art.as_deref(),
            detail.artist_image_url.as_deref(),
            artist_id,
            COVER_LARGE,
        );

        let biography = self
            .client
            .get_artist_info2(artist_id, None, None)
            .await
            .map_err(bare)
            .ok()
            .and_then(|info| info.biography)
            .filter(|bio| !bio.trim().is_empty())
            .map(fitted::prose);

        // Under a chosen library, the top songs and the artist's albums keep only what sits on
        // the library's own albums. This also drops the copy of an album that another library
        // holds too. If the library cannot be read the page fails rather than showing the whole
        // server.
        let held = self.library_albums().await?;
        let held = held.as_deref();
        let mut top_tracks = self.ranked(&name, TOP_SONGS, held).await;
        if top_tracks.is_empty()
            && let Ok(similar) = self
                .client
                .search3(&name, &self.scoped(Search3Options::new().song_count(10)))
                .await
        {
            top_tracks = similar
                .song
                .into_iter()
                .map(|song| self.song(song))
                .filter(|track| on_held(track, held))
                .collect();
        }
        self.mark_subtitles(&mut top_tracks).await;

        let albums = detail
            .album
            .into_iter()
            .filter(|album| held.is_none_or(|held| held.contains(&album.id)))
            .map(|album| self.convert_album(album))
            .collect();

        Ok(Artist {
            upcoming_release: None,
            name,
            cover_large,
            banner: None,
            biography,
            monthly_listeners: None,
            followers: None,
            top_tracks,
            albums: music::newest_first(albums),
        })
    }

    /// Keeps top songs first, then album tracks newest first because Subsonic has no further
    /// popularity ranking. Albums that fail to load are omitted.
    async fn artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        let artist = self.artist(artist_id).await?;
        let reads: Vec<_> = stream::iter(artist.albums)
            .map(|album| async move { (self.album_tracks(album.id.as_str()).await, album.name) })
            .buffered(ALBUM_READS)
            .collect()
            .await;
        let mut tracks = artist.top_tracks;
        for (read, album) in reads {
            match read {
                Ok(songs) => tracks.extend(songs),
                Err(error) => log::warn!("subsonic: cannot read the album {album}: {error:#}"),
            }
        }
        Ok(music::artist_songs(tracks, artist_id))
    }

    /// Every release and the songs the artist only guests on. A search for the name answers most of it in a few requests, and a release it does
    /// not hold whole is read on its own. A request that goes unanswered fails the list, since an
    /// app keeps the answer as complete.
    async fn all_artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        let held = self.library_albums().await?;
        let held = held.as_deref();
        let detail = self
            .client
            .get_artist(artist_id)
            .await
            .map_err(bare)
            .context("cannot load the artist")?;
        let releases = detail
            .album
            .into_iter()
            .filter(|album| held.is_none_or(|held| held.contains(&album.id)))
            .map(|album| self.convert_album(album))
            .collect();
        let releases = music::newest_first(releases);
        let named = self.songs_naming(&detail.name).await?;

        let places: HashMap<ItemId, usize> = releases
            .iter()
            .enumerate()
            .map(|(at, album)| (album.id.clone(), at))
            .collect();
        let place = |track: &Track| places.get(track.album_id.as_ref()?).copied();
        let mut found = vec![Vec::new(); releases.len()];
        let mut guested = Vec::new();
        for track in named {
            match place(&track) {
                Some(at) => found[at].push(track),
                None if names(&track.artist_refs, artist_id) && on_held(&track, held) => {
                    guested.push(track)
                }
                None => {}
            }
        }
        // a server may list the albums an artist only guests on as well
        let own = |album: &Album| {
            album.artist_refs.iter().all(|artist| artist.id.is_none())
                || names(&album.artist_refs, artist_id)
        };
        let songs: Vec<Vec<Track>> = stream::iter(releases.clone().into_iter().zip(found))
            .map(|(album, mut songs)| async move {
                if album.track_count == 0 || songs.len() < album.track_count as usize {
                    songs = self.read_album(album.id.as_str()).await?.tracks;
                    for song in &mut songs {
                        // a server may leave the album out of the songs it lists on it
                        song.album_id.get_or_insert_with(|| album.id.clone());
                    }
                }
                if !own(&album) {
                    album.date_tracks(&mut songs);
                    songs.retain(|song| names(&song.artist_refs, artist_id));
                }
                anyhow::Ok(songs)
            })
            .buffered(ALBUM_READS)
            .try_collect()
            .await?;
        guested.extend(songs.into_iter().flatten());
        let releases: Vec<Album> = releases.into_iter().filter(own).collect();
        let mut tracks = music::discography(guested, &releases);
        self.mark_subtitles(&mut tracks).await;
        Ok(tracks)
    }

    async fn artist_profile(&self, artist_id: &str) -> Result<ArtistProfile> {
        let artist = self.artist(artist_id).await?;
        Ok(ArtistProfile {
            name: artist.name,
            cover_large: artist.cover_large,
            biography: artist.biography,
        })
    }

    async fn artist_images(&self, ids: Vec<String>) -> Result<HashMap<String, String>> {
        let mut tasks = JoinSet::new();
        for id in ids.into_iter().take(PORTRAIT_LIMIT) {
            let client = self.clone();
            tasks.spawn(async move {
                let detail = client.client.get_artist(&id).await.ok()?;
                let cover = client.artist_cover(
                    detail.cover_art.as_deref(),
                    detail.artist_image_url.as_deref(),
                    &id,
                    COVER,
                )?;
                Some((id, cover))
            });
        }
        let mut images = HashMap::new();
        while let Some(result) = tasks.join_next().await {
            if let Ok(Some((id, image))) = result {
                images.insert(id, image);
            }
        }
        Ok(images)
    }

    async fn saved_tracks(&self) -> Result<Vec<Track>> {
        let mut tracks = self
            .starred()
            .await
            .context("cannot load the starred songs")?
            .songs;
        self.mark_subtitles(&mut tracks).await;
        Ok(tracks)
    }

    /// Every song on the server. An empty `search3` query lists the whole library on
    /// OpenSubsonic servers, a page at a time.
    async fn all_tracks(&self) -> Result<Vec<Track>> {
        let mut paged = Paged::default();
        let mut tracks = Vec::new();
        let mut offset = 0i32;
        loop {
            let page = self
                .client
                .search3(
                    "",
                    &self.scoped(
                        Search3Options::new()
                            .artist_count(0)
                            .album_count(0)
                            .song_count(LIBRARY_PAGE)
                            .song_offset(offset),
                    ),
                )
                .await
                .map_err(bare)
                .context("cannot load the songs")?;
            let fetched = page.song.len();
            let ids: Vec<String> = page.song.iter().map(|song| song.id.clone()).collect();
            let (fresh, turn) = paged.absorb(&ids);
            tracks.extend(
                page.song
                    .into_iter()
                    .zip(fresh)
                    .filter(|(_, fresh)| *fresh)
                    .map(|(song, _)| self.song(song)),
            );
            if fetched < LIBRARY_PAGE as usize {
                break;
            }
            if matches!(turn, Turn::Stalled) || tracks.len() >= MOST_ENTRIES {
                return Err(answer::endless());
            }
            offset += fetched as i32;
        }
        self.mark_subtitles(&mut tracks).await;
        Ok(tracks)
    }

    async fn set_track_saved(&self, track_id: &str, saved: bool) -> Result<()> {
        self.change_saved(saved, &[track_id], &[], &[])
            .await
            .with_context(|| format!("cannot change the star for {track_id}"))
    }

    async fn track(&self, track_id: &str) -> Result<Track> {
        let song = self
            .client
            .get_song(track_id)
            .await
            .map_err(bare)
            .with_context(|| format!("cannot load the song {track_id}"))?;
        let mut track = [self.song(song)];
        self.mark_subtitles(&mut track).await;
        let [track] = track;
        Ok(track)
    }

    /// The song's contributors, which only an OpenSubsonic server such as Navidrome lists.
    async fn credits(&self, track_id: &str) -> Result<Vec<music::Credit>> {
        let song = self
            .client
            .get_song(track_id)
            .await
            .map_err(bare)
            .with_context(|| format!("cannot load the song {track_id}"))?;
        Ok(wire::credits(
            song.contributors.as_deref().unwrap_or_default(),
        ))
    }

    /// Sends the position and state through `reportPlayback`, with scrobbling left to `played`.
    /// A server without the extension only hears that the track is playing, through the
    /// now-playing form of `scrobble`, since it has nowhere to put a position. It skips
    /// `Report::Progress`, since Navidrome moves the position on by itself and forwards every
    /// playing report to Last.fm and ListenBrainz as a new now playing.
    async fn report(&self, track_id: &str, report: Report, position: Duration) -> Result<()> {
        if !self.lists(PLAYBACK_REPORT).await {
            return match report {
                Report::Playing => self
                    .client
                    .scrobble(track_id, None, Some(false))
                    .await
                    .map_err(bare)
                    .with_context(|| format!("cannot report {track_id} as playing")),
                Report::Progress | Report::Paused | Report::Stopped => Ok(()),
            };
        }
        let state = match report {
            Report::Playing => "playing",
            Report::Progress => return Ok(()),
            Report::Paused => "paused",
            Report::Stopped => "stopped",
        };
        let millis = i64::try_from(position.as_millis()).unwrap_or(i64::MAX);
        self.client
            .report_playback(track_id, "song", millis, state, None, Some(true))
            .await
            .map_err(bare)
            .with_context(|| format!("cannot report {track_id} as {state}"))
    }

    /// Subsonic takes the start of the listen in milliseconds since the epoch.
    async fn played(&self, track_id: &str, at: SystemTime) -> Result<()> {
        let millis = at
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        self.client
            .scrobble(
                track_id,
                Some(i64::try_from(millis).unwrap_or(i64::MAX)),
                Some(true),
            )
            .await
            .map_err(bare)
            .with_context(|| format!("cannot record a play of {track_id}"))
    }

    async fn recently_played(&self) -> Result<Vec<Track>> {
        Ok(self.recently_played_page(None).await?.tracks)
    }

    /// Subsonic lists albums by when they were last played but not songs, so the songs are read
    /// from those albums. OpenSubsonic servers say when each song was last played, which makes
    /// one play per song. Any other server names no times and leaves the list empty.
    async fn recently_played_page(&self, from: Option<&str>) -> Result<Plays> {
        if from.is_some() {
            return Ok(Plays::default());
        }
        let options = AlbumListOptions::new().size(RECENT_ALBUMS);
        let albums = self
            .client
            .get_album_list2(AlbumListType::Recent, &self.scoped(options))
            .await
            .map_err(bare)
            .context("cannot load the recently played albums")?;
        let ids = albums.into_iter().map(|album| album.id).collect();
        let songs = self.songs_of(ids).await;
        Ok(Plays {
            tracks: self.last_played(&songs),
            next: None,
            dated: true,
        })
    }

    async fn playlists(&self) -> Result<Vec<Playlist>> {
        Ok(self
            .client
            .get_playlists(None)
            .await
            .map_err(bare)
            .context("cannot load the playlists")?
            .iter()
            .map(|playlist| self.convert_playlist(playlist))
            .collect())
    }

    async fn create_playlist(&self, name: &str) -> Result<String> {
        let created = self
            .client
            .create_playlist(None, Some(name), &[])
            .await
            .map_err(bare)
            .context("cannot create the playlist")?;
        Ok(created.id)
    }

    async fn rename_playlist(&self, playlist_id: &str, name: &str) -> Result<()> {
        self.client
            .update_playlist(playlist_id, &UpdatePlaylistOptions::new().name(name))
            .await
            .map_err(bare)
            .context("cannot rename the playlist")
    }

    async fn delete_playlist(&self, playlist_id: &str) -> Result<()> {
        self.client
            .delete_playlist(playlist_id)
            .await
            .map_err(bare)
            .context("cannot delete the playlist")
    }

    async fn remove_playlist_from_library(&self, _playlist_id: &str) -> Result<()> {
        Ok(())
    }

    async fn add_playlist_to_library(&self, _playlist_id: &str) -> Result<()> {
        Ok(())
    }

    async fn add_track_to_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        self.client
            .update_playlist(
                playlist_id,
                &UpdatePlaylistOptions::new().add_song(track_id),
            )
            .await
            .map_err(bare)
            .context("cannot add the track to the playlist")
    }

    async fn remove_track_from_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        let detail = self
            .client
            .get_playlist(playlist_id)
            .await
            .map_err(bare)
            .context("cannot load the playlist")?;
        let index = detail
            .entry
            .iter()
            .position(|song| song.id == track_id)
            .context("track is not in the playlist")? as i32;
        self.client
            .update_playlist(
                playlist_id,
                &UpdatePlaylistOptions::new().remove_index(index),
            )
            .await
            .map_err(bare)
            .context("cannot remove the track from the playlist")
    }

    async fn saved_albums(&self) -> Result<Vec<Album>> {
        Ok(self
            .starred()
            .await
            .context("cannot load the starred albums")?
            .albums)
    }

    async fn all_albums(&self) -> Result<Vec<Album>> {
        let mut paged = Paged::default();
        let mut albums = Vec::new();
        let mut offset = 0i32;
        loop {
            let page = self
                .client
                .get_album_list2(
                    AlbumListType::AlphabeticalByName,
                    &self.scoped(AlbumListOptions::new().size(LIBRARY_PAGE).offset(offset)),
                )
                .await
                .map_err(bare)
                .context("cannot load the albums")?;
            let fetched = page.len();
            let ids: Vec<String> = page.iter().map(|album| album.id.clone()).collect();
            let (fresh, turn) = paged.absorb(&ids);
            albums.extend(
                page.into_iter()
                    .zip(fresh)
                    .filter(|(_, fresh)| *fresh)
                    .map(|(album, _)| self.convert_album(album)),
            );
            if matches!(turn, Turn::End) {
                break;
            }
            if matches!(turn, Turn::Stalled) || albums.len() >= MOST_ENTRIES {
                return Err(answer::endless());
            }
            offset += fetched as i32;
        }
        Ok(albums)
    }

    async fn set_album_saved(&self, album_id: &str, saved: bool) -> Result<()> {
        self.change_saved(saved, &[], &[album_id], &[])
            .await
            .with_context(|| format!("cannot change the star for album {album_id}"))
    }

    async fn saved_artists(&self) -> Result<Vec<SavedArtist>> {
        Ok(self
            .starred()
            .await
            .context("cannot load the starred artists")?
            .artists)
    }

    async fn all_artists(&self) -> Result<Vec<SavedArtist>> {
        let artists = self
            .client
            .get_artists_in(&self.folder_refs())
            .await
            .map_err(bare)
            .context("cannot load the artists")?;
        Ok(artists
            .index
            .into_iter()
            .flat_map(|index| index.artist)
            .map(|artist| {
                let cover = self.artist_cover(
                    artist.cover_art.as_deref(),
                    artist.artist_image_url.as_deref(),
                    &artist.id,
                    COVER,
                );
                wire::saved_artist(&artist, cover)
            })
            .collect())
    }

    async fn set_artist_saved(&self, artist_id: &str, saved: bool) -> Result<()> {
        self.change_saved(saved, &[], &[], &[artist_id])
            .await
            .with_context(|| format!("cannot change the star for artist {artist_id}"))
    }

    async fn album(&self, album_id: &str) -> Result<AlbumDetail> {
        let mut detail = self.read_album(album_id).await?;
        self.mark_subtitles(&mut detail.tracks).await;
        Ok(detail)
    }

    async fn album_tracks(&self, album_id: &str) -> Result<Vec<Track>> {
        Ok(self.album(album_id).await?.tracks)
    }

    async fn album_catalogue(
        &self,
        album_id: &str,
        artist_id: Option<&str>,
    ) -> Result<AlbumCatalogue> {
        let Some(artist_id) = artist_id else {
            return Ok(AlbumCatalogue::default());
        };
        let (more_by, similar) = tokio::join!(
            self.more_from_artist(album_id, artist_id),
            self.similar_artists(artist_id),
        );
        // Nothing read at all is an error rather than an empty rail, so the catalog does not
        // keep the empty answer for the rest of the session.
        let (more_by, similar) = match (more_by, similar) {
            (Err(error), Err(_)) => return Err(error.context("cannot read any recommendations")),
            pair => pair,
        };
        if let Err(error) = &more_by {
            log::warn!("subsonic: cannot read more from this artist: {error:#}");
        }
        if let Err(error) = &similar {
            log::warn!("subsonic: cannot read similar artists: {error:#}");
        }
        let (versions, more_by) = more_by.unwrap_or_default();
        let similar = similar.unwrap_or_default();
        // An album two artists made is listed under both, and so are its versions.
        let mut seen: HashSet<ItemId> = versions.iter().map(|album| album.id.clone()).collect();
        let mut liked: Vec<Album> = more_by
            .into_iter()
            .filter(|album| seen.insert(album.id.clone()))
            .collect();
        if liked.len() < SUGGESTIONS && !similar.is_empty() {
            for album in self.similar_releases(album_id, &similar).await {
                if liked.len() >= SUGGESTIONS {
                    break;
                }
                if seen.insert(album.id.clone()) {
                    liked.push(album);
                }
            }
        }
        Ok(AlbumCatalogue {
            versions,
            also_like: liked,
            similar,
        })
    }

    async fn playlist(&self, playlist_id: &str) -> Result<PlaylistDetail> {
        let mut detail = self.read_playlist(playlist_id).await?;
        self.mark_subtitles(&mut detail.tracks).await;
        Ok(detail)
    }

    async fn playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>> {
        Ok(self.playlist(playlist_id).await?.tracks)
    }

    async fn playlist_covers(&self, playlist_id: &str, wanted: usize) -> Result<Vec<String>> {
        let tracks = self.read_playlist(playlist_id).await?.tracks;
        Ok(distinct_covers(&tracks, wanted))
    }

    async fn search(&self, query: &str) -> Result<Vec<Track>> {
        let found = self
            .client
            .search3(query, &self.scoped(Search3Options::new().song_count(50)))
            .await
            .map_err(bare)
            .context("cannot search")?;
        Ok(found.song.into_iter().map(|song| self.song(song)).collect())
    }

    async fn search_albums(&self, query: &str) -> Result<Vec<Album>> {
        let found = self
            .client
            .search3(query, &self.scoped(Search3Options::new().album_count(30)))
            .await
            .map_err(bare)
            .context("cannot search albums")?;
        Ok(found
            .album
            .into_iter()
            .map(|album| self.convert_album(album))
            .collect())
    }

    async fn search_artists(&self, query: &str) -> Result<Vec<SavedArtist>> {
        let found = self
            .client
            .search3(
                query,
                &self.scoped(
                    Search3Options::new()
                        .artist_count(30)
                        .album_count(0)
                        .song_count(0),
                ),
            )
            .await
            .map_err(bare)
            .context("cannot search artists")?;
        Ok(found
            .artist
            .iter()
            .map(|artist| {
                let cover = self.artist_cover(
                    artist.cover_art.as_deref(),
                    artist.artist_image_url.as_deref(),
                    &artist.id,
                    COVER,
                );
                wire::saved_artist(artist, cover)
            })
            .collect())
    }

    async fn search_playlists(&self, query: &str) -> Result<Vec<Playlist>> {
        let needle = query.to_lowercase();
        Ok(self
            .playlists()
            .await?
            .into_iter()
            .filter(|playlist| playlist.name.to_lowercase().contains(&needle))
            .collect())
    }

    async fn home(&self) -> Result<HomeFeed> {
        let random = self
            .client
            .get_random_songs(&self.scoped(RandomSongsOptions::new().size(HOME_SONGS)))
            .await
            .map_err(bare)
            .map(|songs| {
                songs
                    .into_iter()
                    .map(|song| self.song(song))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let added = self
            .album_list(
                AlbumListType::Newest,
                AlbumListOptions::new().size(HOME_ALBUMS),
            )
            .await;
        // `byYear` counts down when `fromYear` is the later year, so the newest releases come
        // first. 1900 is the floor Subsonic clients use for "every year".
        let this_year = i32::from(jiff::ZonedDateTime::now().year());
        let releases = self
            .album_list(
                AlbumListType::ByYear,
                AlbumListOptions::new()
                    .size(HOME_ALBUMS)
                    .from_year(this_year)
                    .to_year(1900),
            )
            .await;
        let frequent = self
            .album_list(
                AlbumListType::Frequent,
                AlbumListOptions::new().size(HOME_ALBUMS),
            )
            .await;

        let mut sections = Vec::new();
        if !added.is_empty() {
            sections.push(GenreSection {
                title: "home-recently-added".to_owned(),
                items: added.into_iter().map(GenreItem::Album).collect(),
                more: None,
            });
        }
        if !releases.is_empty() {
            sections.push(GenreSection {
                title: "home-newest-releases".to_owned(),
                items: releases.into_iter().map(GenreItem::Album).collect(),
                more: None,
            });
        }
        if !frequent.is_empty() {
            sections.push(GenreSection {
                title: "Most played albums".to_owned(),
                items: frequent.into_iter().map(GenreItem::Album).collect(),
                more: None,
            });
        }

        Ok(HomeFeed {
            listen_again: random
                .iter()
                .take(10)
                .cloned()
                .map(GenreItem::Track)
                .collect(),
            quick_picks: Some(random.into_iter().take(15).collect()),
            sections,
        })
    }

    async fn genres(&self) -> Result<Vec<Genre>> {
        let genres = self
            .client
            .get_genres()
            .await
            .map_err(bare)
            .context("cannot load the genres")?;
        Ok(genres.into_iter().map(source_genre).collect())
    }

    /// The genre's albums, songs and artists, complete. The single page of 50 albums a genre
    /// used to stop at hid the rest of a large library, and its songs and artists never made
    /// the page at all. A genre whose songs cannot be read fails the page, rather than showing
    /// an incomplete one as if it were whole; opening the genre again is the retry. The shelf
    /// titles are Fluent keys, which the page translates.
    async fn genre(&self, genre_id: &str) -> Result<GenreDetail> {
        let albums = self.genre_albums(genre_id).await?;
        let songs = self.genre_songs(genre_id).await?;
        let artists = genre_artists(&albums, &songs);

        let mut sections = Vec::new();
        if !albums.is_empty() {
            sections.push(GenreSection {
                title: "nav-albums".to_owned(),
                items: albums.into_iter().map(GenreItem::Album).collect(),
                more: None,
            });
        }
        if !songs.is_empty() {
            sections.push(GenreSection {
                title: "nav-songs".to_owned(),
                items: songs.into_iter().map(GenreItem::Track).collect(),
                more: None,
            });
        }
        if !artists.is_empty() {
            sections.push(GenreSection {
                title: "nav-artists".to_owned(),
                items: artists.into_iter().map(GenreItem::Artist).collect(),
                more: None,
            });
        }
        Ok(GenreDetail {
            name: genre_id.to_owned(),
            featured: Vec::new(),
            sections,
        })
    }

    /// The cover of one album filed under the genre, since Subsonic genres have no picture.
    async fn genre_cover(&self, genre_id: &str) -> Result<Option<String>> {
        let albums = self
            .client
            .get_album_list2(
                AlbumListType::ByGenre,
                &self.scoped(AlbumListOptions::new().size(1).genre(genre_id)),
            )
            .await
            .map_err(bare)
            .with_context(|| format!("cannot load the genre {genre_id}"))?;
        Ok(albums
            .into_iter()
            .find_map(|album| self.convert_album(album).cover))
    }
}

#[async_trait]
impl Radio for SubsonicClient {
    async fn track_radio(
        &self,
        track_id: &str,
        _from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        let similar = self
            .client
            .get_similar_songs2(track_id, Some(RADIO_COUNT))
            .await
            .map_err(bare);
        // a membership that cannot be read leaves the answer to the scoped fallback
        if let Ok(songs) = similar
            && !songs.is_empty()
            && let Some(songs) = self.held(songs).await
            && !songs.is_empty()
        {
            return Ok((songs, None));
        }
        let random = self
            .client
            .get_random_songs(&self.scoped(RandomSongsOptions::new().size(20)))
            .await
            .map_err(bare)
            .context("cannot load a radio fallback")?;
        let mut tracks: Vec<Track> = random
            .into_iter()
            .map(|song| self.song(song))
            .filter(|track| track.provider_id() != Some(track_id))
            .collect();
        self.mark_subtitles(&mut tracks).await;
        Ok((tracks, None))
    }
}

#[async_trait]
impl CollectionRadio for SubsonicClient {
    fn seeds(&self) -> &'static [RadioSeed] {
        crate::RADIO_SEEDS
    }

    /// The songs `getSimilarSongs` finds like a whole album or artist, kept to the chosen
    /// library. An answer with nothing in it leaves the radio to be blended.
    async fn collection_radio(
        &self,
        _seed: RadioSeed,
        id: &str,
        _from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        let songs = self
            .client
            .get_similar_songs(id, Some(RADIO_COUNT))
            .await
            .map_err(bare)
            .context("cannot load similar songs")?;
        Ok((self.held(songs).await.unwrap_or_default(), None))
    }
}

#[async_trait]
impl PlaylistOrder for SubsonicClient {
    /// Writes the playlist's whole order back through `createPlaylist`, which replaces the
    /// songs of the playlist it names, since Subsonic has no call that moves one.
    async fn reorder_playlist(
        &self,
        playlist_id: &str,
        seen: &[String],
        wanted: &[String],
    ) -> Result<()> {
        let detail = self
            .client
            .get_playlist(playlist_id)
            .await
            .map_err(bare)
            .context("cannot load the playlist")?;
        let held: Vec<&str> = detail.entry.iter().map(|song| song.id.as_str()).collect();
        let songs = reordered(&held, seen, wanted)?;
        self.replace_songs(playlist_id, &songs).await
    }
}

#[async_trait]
impl PlaylistVisibility for SubsonicClient {
    async fn set_playlist_public(&self, playlist_id: &str, public: bool) -> Result<()> {
        self.client
            .update_playlist(playlist_id, &UpdatePlaylistOptions::new().public(public))
            .await
            .map_err(bare)
            .context("cannot change the playlist visibility")
    }
}

#[async_trait]
impl PlaylistCovers for SubsonicClient {
    /// Goes through Navidrome's own API, since Subsonic has no way to upload a picture.
    /// Taking the picture off brings back the mosaic Navidrome draws.
    async fn edit_playlist_appearance(
        &self,
        playlist_id: &str,
        name: Option<&str>,
        image: Option<&[u8]>,
    ) -> Result<Option<String>> {
        let path = format!("/api/playlist/{}/image", escape::component(playlist_id));
        let (method, multipart) = match image {
            Some(image) => {
                let jpeg = cover::square_jpeg(image, PLAYLIST_COVER)?;
                let boundary = format!("sonora{:016x}", fastrand::u64(..));
                let mut body = format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"cover.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n"
                )
                .into_bytes();
                body.extend_from_slice(&jpeg);
                body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
                (
                    reqwest::Method::POST,
                    Some((format!("multipart/form-data; boundary={boundary}"), body)),
                )
            }
            None => (reqwest::Method::DELETE, None),
        };
        let response = self
            .navidrome_request(method, &path, |request| match &multipart {
                Some((content_type, body)) => request
                    .header("Content-Type", content_type.clone())
                    .body(body.clone()),
                None => request,
            })
            .await?;
        let status = response.status();
        if !status.is_success() {
            let reason = response.text_within().await.unwrap_or_default();
            anyhow::bail!(
                "navidrome refused the cover with {status}: {}",
                reason.trim()
            );
        }
        if let Some(name) = name {
            self.rename_playlist(playlist_id, name).await?;
        }
        Ok(music::features::current_cover(self, playlist_id).await)
    }
}

#[async_trait]
impl SmartPlaylists for SubsonicClient {
    /// Reads one playlist's rules and edit bookkeeping from Navidrome's own API, which the
    /// Subsonic playlist calls have no answer for.
    async fn smart_playlist(&self, playlist_id: &str) -> Result<SmartPlaylist> {
        let response = self
            .navidrome_send(
                reqwest::Method::GET,
                &format!("/api/playlist/{}", escape::component(playlist_id)),
                None,
            )
            .await?;
        if !response.status().is_success() {
            return Err(Self::playlist_refusal(response).await);
        }
        let value: serde_json::Value = response
            .json_within()
            .await
            .context("navidrome answered no json for the playlist")?;
        Ok(self.read_smart_playlist(&value)?)
    }

    /// Creates a smart playlist from rules, going through Navidrome's own API since the
    /// Subsonic create call carries none. The server owns the new playlist's id and owner.
    async fn create_smart_playlist(&self, name: &str, rules: &SmartRules) -> Result<String> {
        let problems = rules.problems();
        if !problems.is_empty() {
            anyhow::bail!("the rules are not ready to save: {}", describe(&problems));
        }
        let response = self
            .navidrome_send(
                reqwest::Method::POST,
                "/api/playlist",
                Some(serde_json::json!({
                    "name": name,
                    "rules": rules.to_wire(),
                })),
            )
            .await?;
        if !response.status().is_success() {
            return Err(Self::playlist_refusal(response).await);
        }
        let value: serde_json::Value = response
            .json_within()
            .await
            .context("navidrome answered no json for the new playlist")?;
        value["id"]
            .as_str()
            .map(str::to_owned)
            .context("navidrome answered no id for the new playlist")
    }

    /// Writes the fields `update` names through Navidrome's own API. The server changes only
    /// the fields the body carries, so a save never sends a field the edit did not touch, and
    /// rules the editor cannot show come back unchanged inside the tree.
    async fn update_smart_playlist(
        &self,
        playlist_id: &str,
        update: SmartPlaylistUpdate,
    ) -> Result<SmartPlaylist> {
        if update.is_empty() {
            anyhow::bail!("the edit changes nothing");
        }
        if let Some(rules) = &update.rules {
            let problems = rules.problems();
            if !problems.is_empty() {
                anyhow::bail!("the rules are not ready to save: {}", describe(&problems));
            }
        }
        let response = self
            .navidrome_send(
                reqwest::Method::PUT,
                &format!("/api/playlist/{}", escape::component(playlist_id)),
                Some(update.to_wire()),
            )
            .await?;
        if !response.status().is_success() {
            return Err(Self::playlist_refusal(response).await);
        }
        let value: serde_json::Value = response
            .json_within()
            .await
            .context("navidrome answered no json for the saved playlist")?;
        Ok(self.read_smart_playlist(&value)?)
    }
}

#[async_trait]
impl ServerShares for SubsonicClient {
    /// A share link from Navidrome, the one already made for `id` when there is one.
    async fn server_share(&self, _kind: MediaKind, id: &str) -> Result<String> {
        if let Some(url) = self.kept_share(id).await {
            return Ok(url);
        }
        self.client
            .create_share(&[id], None, None)
            .await
            .map_err(bare)
            .with_context(|| format!("cannot share {id}"))?
            .into_iter()
            .next()
            .map(|share| share.url)
            .filter(|url| !url.is_empty())
            .with_context(|| format!("the server made no share for {id}"))
    }
}

#[async_trait]
impl RadioStations for SubsonicClient {
    /// The server's stations. Navidrome names the image uploaded for one by `coverArt`, and an
    /// empty one when there is none.
    async fn radio_stations(&self) -> Result<Vec<RadioStation>> {
        let stations = self
            .client
            .get_internet_radio_stations()
            .await
            .map_err(bare)
            .context("cannot load the radio stations")?;
        Ok(stations
            .into_iter()
            .map(|station| RadioStation {
                server_cover: station
                    .cover_art
                    .filter(|art| !art.is_empty())
                    .and_then(|art| self.cover_url(&art, COVER)),
                id: station.id,
                name: {
                    let mut name = station.name;
                    fitted::name(&mut name);
                    name
                },
                address: station.stream_url,
                homepage: station.home_page_url.filter(|url| !url.trim().is_empty()),
                cover: None,
            })
            .collect())
    }

    async fn add_radio_station(&self, draft: &StationDraft) -> Result<()> {
        self.client
            .create_internet_radio_station(&draft.address, &draft.name, draft.homepage.as_deref())
            .await
            .map_err(bare)
            .context("cannot add the radio station")
    }

    async fn edit_radio_station(&self, id: &str, draft: &StationDraft) -> Result<()> {
        self.client
            .update_internet_radio_station(
                id,
                &draft.address,
                &draft.name,
                draft.homepage.as_deref(),
            )
            .await
            .map_err(bare)
            .context("cannot change the radio station")
    }

    async fn remove_radio_station(&self, id: &str) -> Result<()> {
        self.client
            .delete_internet_radio_station(id)
            .await
            .map_err(bare)
            .context("cannot remove the radio station")
    }
}

impl SubsonicClient {
    async fn change_saved(
        &self,
        saved: bool,
        ids: &[&str],
        album_ids: &[&str],
        artist_ids: &[&str],
    ) -> Result<()> {
        match saved {
            true => self
                .client
                .star(ids, album_ids, artist_ids)
                .await
                .map_err(bare)?,
            false => self
                .client
                .unstar(ids, album_ids, artist_ids)
                .await
                .map_err(bare)?,
        }
        Ok(())
    }

    /// The songs of the albums `ids`, unordered. An album that cannot be read is left out.
    pub(crate) async fn songs_of(&self, ids: Vec<String>) -> Vec<Child> {
        stream::iter(ids)
            .map(|id| async move { self.client.get_album(&id).await })
            .buffer_unordered(ALBUM_READS)
            .filter_map(|album| async {
                album
                    .map_err(|error| {
                        log::warn!("subsonic: cannot read a played album: {}", bare(error));
                    })
                    .ok()
            })
            .flat_map(|album| stream::iter(album.song))
            .collect()
            .await
    }

    /// Those of `songs` the server knows a play of, the one played last first and each dated by
    /// that play. Only an OpenSubsonic server says when.
    pub(crate) fn last_played(&self, songs: &[Child]) -> Vec<Track> {
        let mut played: Vec<(i64, &Child)> = songs
            .iter()
            .filter_map(|song| Some((iso_8601_to_epoch(song.played.as_deref())?, song)))
            .collect();
        played.sort_by_key(|(at, _)| Reverse(*at));
        played
            .into_iter()
            .map(|(at, song)| Track {
                added_at: Some(at),
                ..self.song(song.clone())
            })
            .collect()
    }

    /// One shelf of albums from `getAlbumList2` with the caller's options, its length among them.
    /// A failed request is an empty shelf, which the page leaves out.
    pub(crate) async fn album_list(
        &self,
        kind: AlbumListType,
        options: AlbumListOptions,
    ) -> Vec<Album> {
        self.client
            .get_album_list2(kind, &self.scoped(options))
            .await
            .map_err(bare)
            .inspect_err(|error| log::warn!("subsonic: cannot load a shelf of albums: {error}"))
            .map(|albums| {
                albums
                    .into_iter()
                    .map(|album| self.convert_album(album))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Every album filed under the genre, read page by page. `getAlbumList2` takes a genre, so
    /// no request beyond the paging is needed.
    async fn genre_albums(&self, genre_id: &str) -> Result<Vec<Album>> {
        let mut paged = Paged::default();
        let mut albums = Vec::new();
        let mut offset = 0i32;
        loop {
            let page = self
                .client
                .get_album_list2(
                    AlbumListType::ByGenre,
                    &self.scoped(
                        AlbumListOptions::new()
                            .size(LIBRARY_PAGE)
                            .offset(offset)
                            .genre(genre_id),
                    ),
                )
                .await
                .map_err(bare)
                .with_context(|| format!("cannot load the genre {genre_id}"))?;
            offset += page.len() as i32;
            let ids: Vec<String> = page.iter().map(|album| album.id.clone()).collect();
            let (fresh, turn) = paged.absorb(&ids);
            albums.extend(
                page.into_iter()
                    .zip(fresh)
                    .filter(|(_, fresh)| *fresh)
                    .map(|(album, _)| self.convert_album(album)),
            );
            match turn {
                Turn::More => {}
                Turn::End => return Ok(albums),
                Turn::Stalled => {
                    bail!("the server keeps answering the same page of the genre {genre_id}")
                }
            }
        }
    }

    /// Every song filed under the genre, read page by page. `getSongsByGenre` predates the
    /// client crate's coverage, so its url is signed by hand the way the cover urls are.
    async fn genre_songs(&self, genre_id: &str) -> Result<Vec<Track>> {
        let mut paged = Paged::default();
        let mut songs = Vec::new();
        let mut offset = 0i32;
        loop {
            let page = self.genre_songs_page(genre_id, offset).await?;
            offset += page.len() as i32;
            let ids: Vec<String> = page.iter().map(|song| song.id.clone()).collect();
            let (fresh, turn) = paged.absorb(&ids);
            songs.extend(
                page.into_iter()
                    .zip(fresh)
                    .filter(|(_, fresh)| *fresh)
                    .map(|(song, _)| self.song(song)),
            );
            match turn {
                Turn::More => {}
                Turn::End => return Ok(songs),
                Turn::Stalled => {
                    bail!("the server keeps answering the same page of the genre {genre_id}")
                }
            }
        }
    }

    /// One page of the genre's songs, answered as the client crate's own `Child` rows.
    async fn genre_songs_page(&self, genre_id: &str, offset: i32) -> Result<Vec<Child>> {
        let mut url = format!(
            "{}/rest/getSongsByGenre?{}&genre={}&count={LIBRARY_PAGE}&offset={offset}",
            self.server,
            self.signed,
            escape::component(genre_id),
        );
        for folder in &self.folders {
            url.push_str(&format!("&musicFolderId={folder}"));
        }
        let answer: serde_json::Value = self
            .http
            .get(url)
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .with_context(|| format!("cannot load the genre {genre_id}"))?
            .error_for_status()
            .map_err(reqwest::Error::without_url)
            .with_context(|| format!("the server refused the genre {genre_id}"))?
            .json_within()
            .await
            .with_context(|| format!("the genre {genre_id} answered no json"))?;
        let response = &answer["subsonic-response"];
        if response["status"].as_str() != Some("ok") {
            let message = response["error"]["message"]
                .as_str()
                .unwrap_or("an unknown error");
            bail!("the server refused the genre {genre_id}: {message}");
        }
        let songs = response["songsByGenre"]["song"].clone();
        match songs.is_null() {
            true => Ok(Vec::new()),
            false => serde_json::from_value(songs)
                .with_context(|| format!("cannot read the genre {genre_id}")),
        }
    }

    /// The account and server this client plays from. A track id only means something on its
    /// own server, so this tells apart two servers' tracks that share one.
    pub fn identity(&self) -> String {
        format!("{}@{}", self.username, self.server)
    }

    /// Opens the audio of a track through `http`, converted as `transcode` asks, and answers
    /// once the response headers are in. The body is still on its way.
    pub async fn open_stream(
        &self,
        http: &reqwest::Client,
        track_id: &str,
        transcode: Transcode,
    ) -> Result<reqwest::Response> {
        let bitrate = transcode.bitrate.and_then(|kbps| i32::try_from(kbps).ok());
        let format = transcode.codec.map(Codec::id);
        let mut options = StreamOptions::new();
        if let Some(bitrate) = bitrate {
            options = options.max_bit_rate(bitrate);
        }
        if let Some(format) = format {
            options = options.format(format);
        }
        let url = self
            .client
            .stream_url(track_id, &options)
            .context("cannot build the stream url")?;
        http.get(url)
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .context("cannot stream the track")?
            .error_for_status()
            .map_err(reqwest::Error::without_url)
            .context("the server refused the stream")
    }

    /// The lyrics the server holds for a track, by the OpenSubsonic `songLyrics` extension. A
    /// plain Subsonic server fails the call.
    pub(crate) async fn lyrics_by_song(
        &self,
        track_id: &str,
    ) -> Result<opensubsonic::data::LyricsList> {
        self.client
            .get_lyrics_by_song_id(track_id, Some(true))
            .await
            .map_err(bare)
            .context("cannot fetch the structured lyrics")
    }

    /// The plain lyrics a Subsonic server finds for an artist and title, the only form a server
    /// without the `songLyrics` extension offers.
    pub(crate) async fn lyrics_by_name(
        &self,
        artist: &str,
        title: &str,
    ) -> Result<opensubsonic::data::Lyrics> {
        self.client
            .get_lyrics(Some(artist), Some(title))
            .await
            .map_err(bare)
            .context("cannot fetch the lyrics")
    }

    /// The length and ReplayGain the server records for a track, whichever it has. The track
    /// gain wins, and the album gain stands in when that is all the server knows.
    pub async fn details(&self, track_id: &str) -> Details {
        let Ok(song) = self.client.get_song(track_id).await else {
            return Details::default();
        };
        let duration = song
            .duration
            .map(|seconds| music::length(Duration::from_secs(u64::try_from(seconds).unwrap_or(0))));
        let loudness = song.replay_gain.and_then(|gain| {
            let (gain, peak) = match gain.track_gain {
                Some(track) => (track, gain.track_peak),
                None => (gain.album_gain?, gain.album_peak),
            };
            Some(Loudness::replay_gain(
                gain as f32,
                peak.map(|peak| peak as f32),
            ))
        });
        let label = match song.artist.as_deref().map(str::trim) {
            Some(artist) if !artist.is_empty() => format!("{artist} - {}", song.title.trim()),
            _ => song.title.trim().to_owned(),
        };
        Details {
            duration,
            loudness,
            kbps: song.bit_rate.and_then(|kbps| u32::try_from(kbps).ok()),
            size: song.size.and_then(|size| u64::try_from(size).ok()),
            label: Some(label),
        }
    }
}

/// A signed cover url at another size, worked out from the url alone. Only the exact url
/// shape this client hands out is rewritten, since the prefix carries the server and the fixed
/// signature: a foreign or reshaped url is refused rather than pointed at another server or
/// cover. The original comes from asking `getCoverArt` without a size, so a whole
/// multi-megabyte scan only ever downloads for a full-size view, never for a list or the
/// player.
fn cover_url_at(covers: &str, cover: &str, size: CoverSize) -> Option<String> {
    let id = cover
        .strip_prefix(covers)?
        .strip_prefix("&id=")?
        .split('&')
        .next()?;
    if id.is_empty() {
        return None;
    }
    let sized = match size {
        CoverSize::Large => format!("&size={COVER_LARGE}"),
        CoverSize::Full => String::new(),
    };
    Some(format!("{covers}&id={id}{sized}"))
}

/// Shrinks the final size parameter on a cover URL built by this client, leaving room for wide
/// pictures and preserving the signature. Returns `None` if no smaller size applies.
pub fn thumbnail_at(url: &str, edge: u32) -> Option<String> {
    let (base, size) = url.rsplit_once("&size=")?;
    let (signed, id) = base.rsplit_once("&id=")?;
    if id.is_empty() || id.contains('&') || !signed.contains("/rest/getCoverArt?") {
        return None;
    }
    let side = music::cover::fitted_thumbnail_side(edge, size.parse().ok()?)?;
    Some(format!("{base}&size={side}"))
}

/// Whether a song sits on one of the chosen libraries' albums, or that no library is
/// chosen.
fn on_held(track: &Track, held: Option<&HashSet<String>>) -> bool {
    held.is_none_or(|held| {
        let album = track.album_id.as_ref().map(ItemId::as_str);
        album.is_some_and(|album| held.contains(album))
    })
}

/// Whether `artists` hold the artist by id, not only by a name.
fn names(artists: &[ArtistRef], artist_id: &str) -> bool {
    let mut ids = artists.iter().filter_map(|artist| artist.id.as_ref());
    ids.any(|id| id.as_str() == artist_id)
}

/// Puts the songs of an album in disc and track order, since a server answers in whatever order it
/// keeps.
fn as_heard(tracks: &mut [Track]) {
    tracks.sort_by(|a, b| {
        (a.disc_number, a.track_number)
            .cmp(&(b.disc_number, b.track_number))
            .then_with(|| a.name.cmp(&b.name))
    });
}

fn source_genre(source: SourceGenre) -> Genre {
    let mut name = source.name;
    let id = ItemId::provider(name.clone());
    fitted::name(&mut name);
    Genre {
        id,
        name,
        cover: None,
    }
}

/// The rule problems of one save, joined for an error message.
fn describe(problems: &[music::RuleProblem]) -> String {
    problems
        .iter()
        .map(|problem| format!("{}: {}", problem.path, problem.problem))
        .collect::<Vec<_>>()
        .join("; ")
}

/// The artists a genre's albums and songs credit, albums first, in the order they are first
/// named. Subsonic has no artists-of-a-genre endpoint, so the shelf derives membership from the
/// genre's complete album and song lists; it is not guaranteed to hold every artist the server
/// would file under the genre. An artist credit without an id would make a card that opens
/// nothing, and is left out.
fn genre_artists(albums: &[Album], songs: &[Track]) -> Vec<SavedArtist> {
    let mut seen = HashSet::new();
    let mut artists = Vec::new();
    let credits = albums
        .iter()
        .flat_map(|album| &album.artist_refs)
        .chain(songs.iter().flat_map(|song| song.artist_refs.iter()));
    for artist in credits {
        let Some(id) = artist.id.clone() else {
            continue;
        };
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        artists.push(SavedArtist {
            id,
            name: artist.name.clone(),
            cover: None,
            added_at: None,
        });
    }
    artists
}

/// The major and minor numbers of a version such as `0.61.0` or `0.61.0 (a1b2c3)`.
fn release(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.split(|letter: char| !letter.is_ascii_digit());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// Drops the request url from a transport error. Every Subsonic url carries the user name and a
/// token and salt that sign in to the server for as long as the password stands.
/// A client that never names the page it came from, since a signed address would hand the account to
/// wherever the server redirects.
fn unreferred() -> reqwest::Client {
    reqwest::Client::builder()
        .referer(false)
        .build()
        .unwrap_or_default()
}

/// A client that stays on the server it asks.
fn at_home() -> reqwest::Client {
    reqwest::Client::builder()
        .referer(false)
        .redirect(music::link::same_host())
        .build()
        .unwrap_or_default()
}

fn bare(error: opensubsonic::Error) -> opensubsonic::Error {
    match error {
        opensubsonic::Error::Http(error) => opensubsonic::Error::Http(error.without_url()),
        other => other,
    }
}

/// The playlist's songs in the order `wanted`, once the server's listing is confirmed to be
/// the one the listener saw and `wanted` holds the same songs.
fn reordered<'a>(held: &[&'a str], seen: &[String], wanted: &[String]) -> Result<Vec<&'a str>> {
    let listed: Vec<Option<&str>> = held.iter().map(|id| Some(*id)).collect();
    order::confirm(&listed, seen)?;
    let mut songs = held.to_vec();
    for (from, to) in order::moves(seen, wanted)? {
        order::move_item(&mut songs, from, to);
    }
    Ok(songs)
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;
    use std::mem::DropGuard;
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    const COVERS: &str = "https://navidrome.example/rest/getCoverArt?u=de%40ep.me&t=token&s=salt&v=1.16.1&c=sonora&f=json";

    /// Navidrome names its pictures by its share address, which may differ from the one signed in to.
    #[test]
    fn an_artist_picture_elsewhere_gives_way_to_the_servers_own_art() {
        let signature = Signature::default();
        let client = SubsonicClient::new(
            "http://nas.lan:4533/".into(),
            "ada".into(),
            "secret".into(),
            &signature,
            Vec::new(),
        )
        .unwrap();
        let picture = |art, image| client.artist_cover(art, Some(image), "1", 300).unwrap();
        let own = "http://nas.lan:4533/share/img/token";
        assert_eq!(picture(Some("ar-1"), own), own);
        let art = client.cover_url("ar-1", 300).unwrap();
        for elsewhere in ["http://nas.lan:45330/img", "https://share.example/img"] {
            assert_eq!(picture(Some("ar-1"), elsewhere), art);
            assert_eq!(picture(None, elsewhere), elsewhere);
        }
        let fallback = client.cover_url("1", 300).unwrap();
        assert_eq!(
            picture(None, r"file://\203.0.113.7\share\cover.png"),
            fallback
        );
    }

    #[test]
    fn cover_at_drops_the_size_for_the_original() {
        let large = format!("{COVERS}&id=al-1&size={COVER_LARGE}");
        assert_eq!(
            cover_url_at(COVERS, &large, CoverSize::Full).as_deref(),
            Some(format!("{COVERS}&id=al-1").as_str())
        );
    }

    #[test]
    fn cover_at_sizes_a_list_cover_up() {
        let small = format!("{COVERS}&id=al-1&size={COVER}");
        assert_eq!(
            cover_url_at(COVERS, &small, CoverSize::Large).as_deref(),
            Some(format!("{COVERS}&id=al-1&size={COVER_LARGE}").as_str())
        );
    }

    #[test]
    fn cover_at_keeps_an_escaped_cover_id() {
        let cover = format!("{COVERS}&id=al%2F1&size={COVER}");
        assert_eq!(
            cover_url_at(COVERS, &cover, CoverSize::Full).as_deref(),
            Some(format!("{COVERS}&id=al%2F1").as_str())
        );
    }

    #[test]
    fn cover_at_refuses_a_foreign_url() {
        let foreign = "https://other.example/rest/getCoverArt?u=de%40ep.me&t=token&s=salt&v=1.16.1&c=sonora&f=json&id=al-1&size=300";
        assert_eq!(cover_url_at(COVERS, foreign, CoverSize::Full), None);
    }

    #[test]
    fn cover_at_refuses_a_reshaped_url() {
        let no_id = format!("{COVERS}&size={COVER}");
        assert_eq!(cover_url_at(COVERS, &no_id, CoverSize::Full), None);
        let reordered = format!("{COVERS}&size={COVER}&id=al-1");
        assert_eq!(cover_url_at(COVERS, &reordered, CoverSize::Full), None);
        let empty_id = format!("{COVERS}&id=");
        assert_eq!(cover_url_at(COVERS, &empty_id, CoverSize::Full), None);
    }

    /// reqwest wants a rustls provider chosen before it builds a client.
    pub(super) fn crypto() {
        rustls::crypto::ring::default_provider()
            .install_default()
            .ok();
    }

    fn seen(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    #[test]
    fn sends_the_whole_order_with_the_track_moved() {
        let held = ["a", "b", "c", "a"];
        let shown = seen(&held);
        assert_eq!(
            reordered(&held, &shown, &seen(&["a", "c", "a", "b"])).unwrap(),
            ["a", "c", "a", "b"]
        );
        assert_eq!(
            reordered(&held, &shown, &seen(&["a", "a", "b", "c"])).unwrap(),
            ["a", "a", "b", "c"]
        );
    }

    #[test]
    fn refuses_a_move_the_server_listing_disagrees_with() {
        let held = ["a", "b", "c"];
        // a song added elsewhere would be dropped by the replacing write, so nothing is sent
        let moved = seen(&["b", "c", "a"]);
        assert!(reordered(&["a", "d", "b", "c"], &seen(&held), &moved).is_err());
        assert!(reordered(&held, &seen(&held), &seen(&["a", "b", "d"])).is_err());
        assert!(reordered(&held, &seen(&held), &seen(&["a", "b"])).is_err());
    }

    /// A stand-in Subsonic server that records the path and query of every request and answers
    /// each listing endpoint with an empty page. It exists to prove which calls carry the
    /// library scope, not to check conversion.
    struct Stub {
        server: String,
        requests: Arc<Mutex<Vec<String>>>,
        _task: DropGuard<tokio::task::JoinHandle<()>, fn(tokio::task::JoinHandle<()>)>,
    }

    impl Stub {
        async fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let recording = requests.clone();
            let task = tokio::spawn(async move {
                loop {
                    let Ok((socket, _)) = listener.accept().await else {
                        return;
                    };
                    let recording = recording.clone();
                    tokio::spawn(answer(socket, recording));
                }
            });
            Self {
                server: format!("http://127.0.0.1:{port}"),
                requests,
                _task: DropGuard::new(task, |task| task.abort()),
            }
        }

        fn client(&self, library: Option<i64>) -> SubsonicClient {
            crypto();
            SubsonicClient::new(
                self.server.clone(),
                "ada".to_owned(),
                "secret".to_owned(),
                &Signature::default(),
                library.into_iter().collect(),
            )
            .unwrap()
        }

        /// The endpoints asked so far, each with its query.
        fn asked(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }

    async fn answer(mut socket: tokio::net::TcpStream, recording: Arc<Mutex<Vec<String>>>) {
        let mut received = Vec::new();
        let mut chunk = [0u8; 4096];
        let request = loop {
            match socket.read(&mut chunk).await {
                Ok(0) => return,
                Ok(read) => {
                    received.extend_from_slice(&chunk[..read]);
                    if received.windows(4).any(|end| end == b"\r\n\r\n") {
                        break String::from_utf8_lossy(&received).into_owned();
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => continue,
                Err(_) => return,
            }
        };
        let Some(line) = request.lines().next() else {
            return;
        };
        let target = line.split_whitespace().nth(1).unwrap_or("/");
        recording.lock().unwrap().push(target.to_owned());
        let endpoint = target
            .split('?')
            .next()
            .unwrap_or("")
            .rsplit('/')
            .next()
            .unwrap_or("");
        let body = canned(endpoint, target);
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        socket.write_all(response.as_bytes()).await.ok();
    }

    /// The least JSON that keeps one endpoint's caller reading: listing endpoints answer
    /// empty pages, and the artist calls answer a two-library fixture — one song and album
    /// inside library 7, one outside — so the scoped artist page can be checked end to end.
    /// The fixture answers. Listing endpoints answer empty pages. The artist calls answer a
    /// two-library story: getArtist (unscoped by-id, like the real API) lists the same album
    /// twice - the library-7 copy `al-in` and the other library's copy `al-out`; getTopSongs
    /// (unscopeable, like the real API) offers one song from each. The scoped empty-query
    /// membership walk answers 500 filler albums on page one and `al-in` only on page two,
    /// so a walk that stops early or matches by name would lose it. Asking as library 13 is
    /// a server that cannot read its library: the scoped search fails with a real Subsonic
    /// error body.
    fn canned(endpoint: &str, target: &str) -> String {
        if endpoint == "search3" && target.contains("musicFolderId=13") {
            return String::from(
                r#"{"subsonic-response": {"status": "failed", "version": "1.16.1", "error": {"code": 0, "message": "cannot read the library"}}}"#,
            );
        }
        if endpoint == "search3" && target.contains("musicFolderId=8") {
            let offset = target
                .split('?')
                .nth(1)
                .unwrap_or_default()
                .split('&')
                .filter_map(|part| part.split_once('='))
                .find(|(key, _)| *key == "albumOffset")
                .and_then(|(_, value)| value.parse::<usize>().ok())
                .unwrap_or(0);
            let albums = match offset {
                0 => vec![serde_json::json!({"id":"short-1","name":"One"})],
                1 => vec![serde_json::json!({"id":"al-in","name":"Morning View"})],
                _ => Vec::new(),
            };
            return serde_json::json!({"subsonic-response": {"status":"ok","version":"1.16.1",
                "searchResult3":{"song":[],"artist":[],"album":albums}}})
            .to_string();
        }
        let inner = match endpoint {
            "getArtist" if target.contains("id=ar-2") => {
                r#""artist": {"id": "ar-2", "name": "Muse", "album": [{"id": "al-whole", "name": "Whole", "songCount": 2, "year": 2001}, {"id": "al-part", "name": "Part", "songCount": 2, "year": 2009}, {"id": "al-comp", "name": "Sampler", "songCount": 2, "year": 1999, "artistId": "ar-9", "artist": "Other"}]}"#.to_owned()
            }
            "getArtist" if target.contains("id=ar-3") => {
                r#""artist": {"id": "ar-3", "name": "Gone", "album": [{"id": "al-gone", "name": "Gone", "songCount": 2}]}"#.to_owned()
            }
            "getArtist" => {
                r#""artist": {"id": "ar-1", "name": "Incubus", "album": [{"id": "al-in", "name": "Morning View"}, {"id": "al-out", "name": "Morning View"}]}"#.to_owned()
            }
            "getAlbum" if target.contains("id=al-part") => {
                r#""album": {"id": "al-part", "name": "Part", "songCount": 2, "song": [{"id": "p-2", "isDir": false, "title": "Second", "track": 2, "artistId": "ar-2", "artist": "Muse"}, {"id": "p-1", "isDir": false, "title": "First", "track": 1, "artistId": "ar-2", "artist": "Muse"}]}"#.to_owned()
            }
            "getAlbum" if target.contains("id=al-comp") => {
                r#""album": {"id": "al-comp", "name": "Sampler", "songCount": 2, "artistId": "ar-9", "artist": "Other", "song": [{"id": "c-1", "isDir": false, "title": "Theirs", "track": 1, "artistId": "ar-9", "artist": "Other"}, {"id": "c-2", "isDir": false, "title": "Ours", "track": 2, "artistId": "ar-2", "artist": "Muse"}]}"#.to_owned()
            }
            "getTopSongs" if target.contains("artist=Muse") => {
                r#""topSongs": {"song": [{"id": "w-2", "isDir": false, "title": "Hit", "albumId": "al-whole", "artistId": "ar-2", "artist": "Muse"}]}"#.to_owned()
            }
            "search3" if target.contains("query=Muse") && target.contains("songOffset=0") => {
                r#""searchResult3": {"song": [{"id": "g-1", "isDir": false, "title": "Guest", "albumId": "al-else", "artist": "Other", "artists": [{"id": "ar-9", "name": "Other"}, {"id": "ar-2", "name": "Muse"}]}, {"id": "x-1", "isDir": false, "title": "Museum", "albumId": "al-else", "artistId": "ar-9", "artist": "Other"}, {"id": "p-1", "isDir": false, "title": "First", "track": 1, "albumId": "al-part", "artistId": "ar-2", "artist": "Muse"}, {"id": "w-2", "isDir": false, "title": "Hit", "track": 2, "albumId": "al-whole", "artistId": "ar-2", "artist": "Muse"}, {"id": "w-1", "isDir": false, "title": "Opener", "track": 1, "albumId": "al-whole", "artistId": "ar-2", "artist": "Muse"}]}"#.to_owned()
            }
            "getTopSongs" => {
                r#""topSongs": {"song": [{"id": "s-in", "isDir": false, "title": "Wish You Were Here", "albumId": "al-in"}, {"id": "s-out", "isDir": false, "title": "Wish You Were Here", "albumId": "al-out"}]}"#.to_owned()
            }
            "search3" if target.contains("query=&") => {
                let albums: Vec<String> = if target.contains("albumOffset=500") {
                    vec![String::from(r#"{"id": "al-in", "name": "Morning View"}"#)]
                } else if target.contains("albumOffset=501") {
                    Vec::new()
                } else {
                    (0..500)
                        .map(|n| format!(r#"{{"id": "al-fill-{n}", "name": "Filler {n}"}}"#))
                        .collect()
                };
                format!(
                    r#""searchResult3": {{"song": [], "album": [{}], "artist": []}}"#,
                    albums.join(", ")
                )
            }
            "getStarred2" => r#""starred2": {"song": [], "album": [], "artist": []}"#.to_owned(),
            "getAlbumList2" if target.contains("type=recent") => {
                r#""albumList2": {"album": [{"id": "al-in", "name": "Morning View"}, {"id": "al-out", "name": "Science"}]}"#.to_owned()
            }
            "getAlbum" if target.contains("id=al-in") => {
                r#""album": {"id": "al-in", "name": "Morning View", "song": [{"id": "s-old", "isDir": false, "title": "Mexico", "played": "2026-12-01T10:00:00Z"}, {"id": "s-never", "isDir": false, "title": "Warning"}]}"#.to_owned()
            }
            "getAlbum" if target.contains("id=al-out") => {
                r#""album": {"id": "al-out", "name": "Science", "song": [{"id": "s-new", "isDir": false, "title": "Vitamin", "played": "2026-12-02T10:00:00.5Z"}]}"#.to_owned()
            }
            "getAlbumList2" => r#""albumList2": {"album": []}"#.to_owned(),
            "getArtists" => r#""artists": {"index": []}"#.to_owned(),
            "search3" => r#""searchResult3": {"song": [], "album": [], "artist": []}"#.to_owned(),
            "getRandomSongs" => r#""randomSongs": {"song": []}"#.to_owned(),
            "getPlaylists" => r#""playlists": {"playlist": []}"#.to_owned(),
            "getGenres" => r#""genres": {"genre": []}"#.to_owned(),
            // Navidrome answers an empty `coverArt` for a station with no uploaded image
            "getInternetRadioStations" => {
                r#""internetRadioStations": {"internetRadioStation": [{"id": "ra-1", "name": "Arrow", "streamUrl": "https://arrow.example/stream", "coverArt": "ra-ra-1_6740a1f0"}, {"id": "ra-2", "name": "Plain", "streamUrl": "https://plain.example/stream", "coverArt": ""}]}"#.to_owned()
            }
            "getMusicFolders" => {
                r#""musicFolders": {"musicFolder": [{"id": 9, "name": "Everything"}, {"id": 7, "name": "Classical"}]}"#.to_owned()
            }
            _ => String::new(),
        };
        let mut whole =
            String::from(r#"{"subsonic-response": {"status": "ok", "version": "1.16.1""#);
        if !inner.is_empty() {
            whole.push_str(", ");
            whole.push_str(&inner);
        }
        whole.push_str("}}");
        whole
    }

    /// The endpoint names a scoped client asked about, in order.
    fn endpoints(asked: &[String]) -> Vec<String> {
        asked
            .iter()
            .map(|target| {
                target
                    .split('?')
                    .next()
                    .unwrap_or("")
                    .rsplit('/')
                    .next()
                    .unwrap_or("")
                    .to_owned()
            })
            .collect()
    }

    /// Whether one request's query limits it to the library.
    fn scoped_to(request: &str, folder: &str) -> bool {
        request
            .split('?')
            .nth(1)
            .unwrap_or("")
            .split('&')
            .any(|pair| pair == format!("musicFolderId={folder}"))
    }

    fn mentions_library(request: &str) -> bool {
        request.contains("musicFolderId=")
    }

    #[tokio::test]
    async fn a_station_shows_the_image_the_server_keeps() {
        let stub = Stub::start().await;
        let stations = stub.client(None).radio_stations().await.unwrap();
        let logo = stations[0].server_cover.as_deref().unwrap();
        assert!(logo.contains("/rest/getCoverArt") && logo.contains("id=ra-ra-1_6740a1f0"));
        assert_eq!(stations[0].cover, None);
        assert_eq!(stations[1].server_cover, None);
    }

    #[tokio::test]
    async fn the_history_lists_played_songs_newest_first() {
        let stub = Stub::start().await;
        let plays = stub.client(None).recently_played_page(None).await.unwrap();
        let heard: Vec<_> = plays
            .tracks
            .iter()
            .map(|track| (track.provider_id().unwrap(), track.added_at.unwrap()))
            .collect();
        assert_eq!(heard, [("s-new", 1_796_205_600), ("s-old", 1_796_119_200)]);
        assert!(plays.dated);
    }

    /// Every browsing, searching, starring, genre and home call the scope belongs on sends it.
    #[tokio::test]
    async fn a_scoped_client_limits_every_listing_call() {
        let stub = Stub::start().await;
        let client = stub.client(Some(7));

        client.saved_tracks().await.unwrap();
        client.saved_albums().await.unwrap();
        client.saved_artists().await.unwrap();
        client.all_tracks().await.unwrap();
        client.all_albums().await.unwrap();
        client.all_artists().await.unwrap();
        client.search("megalomaniac").await.unwrap();
        client.search_albums("megalomaniac").await.unwrap();
        client.search_artists("megalomaniac").await.unwrap();
        client.home().await.unwrap();
        client.genre("Rock").await.unwrap();
        client.genre_cover("Rock").await.unwrap();
        client.track_radio("song-1", None).await.unwrap();

        let asked = stub.asked();
        let endpoints = endpoints(&asked);
        // home asks for random songs and three album lists; the radio fallback asks for more
        // random songs after the similar-songs call fails its parse.
        let expected = [
            ("getStarred2", 3),
            ("search3", 4),
            ("getAlbumList2", 6),
            ("getSongsByGenre", 1),
            ("getArtists", 1),
            ("getRandomSongs", 2),
            ("getSimilarSongs2", 1),
        ];
        for (endpoint, count) in expected {
            assert_eq!(
                endpoints.iter().filter(|seen| *seen == endpoint).count(),
                count,
                "{endpoint} should be asked {count} times: {asked:?}"
            );
        }
        // getSimilarSongs2 has no musicFolderId parameter in the API; everything else here
        // does. getTopSongs has none either, which is why the client does not try to scope it.
        for request in &asked {
            let endpoint = request
                .split('?')
                .next()
                .unwrap_or("")
                .rsplit('/')
                .next()
                .unwrap_or("");
            if endpoint == "getSimilarSongs2" {
                continue;
            }
            assert!(
                scoped_to(request, "7"),
                "{endpoint} should carry the library scope: {request}"
            );
        }
    }

    /// A whole-server account sends no scope at all, so old servers never see a parameter
    /// they do not know.
    #[tokio::test]
    async fn an_unscoped_client_sends_no_library_parameter() {
        let stub = Stub::start().await;
        let client = stub.client(None);

        client.saved_tracks().await.unwrap();
        client.all_tracks().await.unwrap();
        client.all_albums().await.unwrap();
        client.all_artists().await.unwrap();
        client.search("megalomaniac").await.unwrap();
        client.search_albums("megalomaniac").await.unwrap();
        client.search_artists("megalomaniac").await.unwrap();
        client.home().await.unwrap();
        client.genre("Rock").await.unwrap();
        client.genre_cover("Rock").await.unwrap();

        for request in stub.asked() {
            assert!(
                !mentions_library(&request),
                "no call should carry a library scope: {request}"
            );
        }
    }

    /// The calls the API cannot scope stay unscoped even under a chosen library: playlists and
    /// by-id reads have no musicFolderId parameter to take.
    #[tokio::test]
    async fn playlist_calls_stay_unscoped() {
        let stub = Stub::start().await;
        let client = stub.client(Some(7));

        client.playlists().await.unwrap();

        for request in stub.asked() {
            assert!(
                !mentions_library(&request),
                "playlists have no scope to carry: {request}"
            );
        }
    }

    /// The API cannot scope getArtist or getTopSongs, so under a chosen library the artist
    /// page intersects both with the library's complete album set: the other library's copy
    /// of the album and its top track drop out, the library's own survive - including the
    /// album that only appears on the second page of the membership walk.
    #[tokio::test]
    async fn a_scoped_artist_page_keeps_only_the_librarys_copies() {
        let stub = Stub::start().await;
        let client = stub.client(Some(7));

        let artist = client.artist("ar-1").await.unwrap();

        assert_eq!(artist.top_tracks.len(), 1);
        assert_eq!(artist.top_tracks[0].provider_id(), Some("s-in"));
        assert_eq!(artist.albums.len(), 1);
        assert_eq!(artist.albums[0].id.as_str(), "al-in");
        let asked = stub.asked();
        assert!(
            asked.iter().any(|request| request.contains("search3")
                && request.contains("albumOffset=500")
                && scoped_to(request, "7")),
            "the membership walk should page past 500 albums: {asked:?}"
        );
        assert!(
            asked
                .iter()
                .any(|request| request.contains("albumOffset=501")),
            "the membership walk should stop only at an empty page: {asked:?}"
        );
    }

    #[tokio::test]
    async fn all_songs_of_an_artist_read_only_the_albums_the_search_leaves_open() {
        let stub = Stub::start().await;

        let songs = stub.client(None).all_artist_tracks("ar-2").await.unwrap();

        let ids: Vec<_> = songs.iter().filter_map(Track::provider_id).collect();
        assert_eq!(ids, ["p-1", "p-2", "w-1", "w-2", "c-2", "g-1"]);
        let asked = stub.asked();
        let albums: Vec<_> = asked
            .iter()
            .filter(|asked| asked.contains("/getAlbum?"))
            .collect();
        assert!(
            albums.len() == 2 && !albums.iter().any(|asked| asked.contains("id=al-whole")),
            "{albums:?}"
        );
    }

    #[tokio::test]
    async fn all_songs_of_an_artist_stay_inside_the_chosen_library() {
        let stub = Stub::start().await;
        let songs = stub.client(Some(7)).all_artist_tracks("ar-2").await;
        assert_eq!(songs.unwrap(), []);
    }

    #[tokio::test]
    async fn an_album_that_cannot_be_read_fails_the_list_of_every_song() {
        let stub = Stub::start().await;
        let songs = stub.client(None).all_artist_tracks("ar-3").await;
        assert!(songs.is_err(), "{songs:?}");
    }

    /// When the library's contents cannot be read, a scoped artist page fails visibly
    /// instead of quietly standing in with server-wide data.
    #[tokio::test]
    async fn a_scoped_artist_page_fails_visibly_when_membership_cannot_be_read() {
        let stub = Stub::start().await;
        let client = stub.client(Some(13));

        let result = client.artist("ar-1").await;

        assert!(
            result.is_err(),
            "a scoped artist page must not fall back to server-wide data"
        );
    }

    #[tokio::test]
    async fn scoped_membership_advances_by_rows_returned_when_the_server_caps_pages() {
        let stub = Stub::start().await;
        let client = stub.client(Some(8));
        let ids = client.scoped_album_ids(&["8".to_owned()]).await.unwrap();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains("al-in"));
        let asked = stub.asked();
        assert!(
            asked
                .iter()
                .any(|request| request.contains("albumOffset=1&"))
        );
        assert!(
            asked
                .iter()
                .any(|request| request.contains("albumOffset=2&"))
        );
    }

    /// Discovery lists the server's libraries named and sorted for the picker.
    #[tokio::test]
    async fn discovery_lists_the_libraries() {
        let stub = Stub::start().await;
        let client = stub.client(Some(7));

        let libraries = client.music_folders().await.unwrap();
        assert_eq!(
            libraries,
            vec![
                Library {
                    id: 7,
                    name: Some("Classical".to_owned()),
                },
                Library {
                    id: 9,
                    name: Some("Everything".to_owned()),
                },
            ]
        );
        // Discovery itself has no scope parameter.
        assert!(!mentions_library(&stub.asked()[0]));
    }

    fn ids(page: &[&str]) -> Vec<String> {
        page.iter().map(|id| id.to_string()).collect()
    }

    fn song(artists: Vec<(&str, Option<&str>)>) -> Track {
        Track {
            artist_refs: artists
                .into_iter()
                .map(|(name, id)| music::ArtistRef {
                    name: name.to_owned(),
                    id: id.map(str::to_owned).map(ItemId::provider),
                    channel: false,
                })
                .collect(),
            ..Track::default()
        }
    }

    fn album(id: &str, artists: Vec<(&str, Option<&str>)>) -> Album {
        Album {
            id: ItemId::provider(id),
            artist_refs: artists
                .into_iter()
                .map(|(name, id)| music::ArtistRef {
                    name: name.to_owned(),
                    id: id.map(str::to_owned).map(ItemId::provider),
                    channel: false,
                })
                .collect(),
            ..Album::default()
        }
    }

    #[test]
    fn paged_stops_on_an_empty_page() {
        let mut paged = Paged::default();
        let (fresh, turn) = paged.absorb(&ids(&["a", "b"]));
        assert_eq!(fresh, [true, true]);
        assert!(matches!(turn, Turn::More));
        let (_, turn) = paged.absorb(&ids(&[]));
        assert!(matches!(turn, Turn::End));
    }

    #[test]
    fn paged_flags_a_page_of_repeats_as_stalled() {
        let mut paged = Paged::default();
        let (_, turn) = paged.absorb(&ids(&["a", "b"]));
        assert!(matches!(turn, Turn::More));
        // A server that ignores the offset answers its first page again. That must surface as a
        // stall, never as a completed listing of its first page.
        let (fresh, turn) = paged.absorb(&ids(&["a", "b"]));
        assert_eq!(fresh, [false, false]);
        assert!(matches!(turn, Turn::Stalled));
    }

    #[test]
    fn paged_keeps_a_partly_fresh_page() {
        let mut paged = Paged::default();
        let (_, turn) = paged.absorb(&ids(&["a", "b", "c"]));
        assert!(matches!(turn, Turn::More));
        let (fresh, turn) = paged.absorb(&ids(&["c", "d"]));
        assert_eq!(fresh, [false, true]);
        assert!(matches!(turn, Turn::More));
    }

    #[test]
    fn paged_dedupes_across_pages() {
        let mut paged = Paged::default();
        let (fresh, _) = paged.absorb(&ids(&["a", "b"]));
        assert_eq!(fresh, [true, true]);
        let (fresh, _) = paged.absorb(&ids(&["b", "c", "c"]));
        assert_eq!(fresh, [false, true, false]);
    }

    #[test]
    fn genre_artists_names_each_artist_once_in_album_order() {
        let albums = vec![
            album("1", vec![("Ana", Some("ar-1")), ("Bo", Some("ar-2"))]),
            album("2", vec![("Bo", Some("ar-2")), ("Cid", Some("ar-3"))]),
            album("3", vec![("Ana", Some("ar-1"))]),
        ];
        let artists = genre_artists(&albums, &[]);
        let names: Vec<&str> = artists.iter().map(|artist| artist.name.as_str()).collect();
        assert_eq!(names, ["Ana", "Bo", "Cid"]);
        assert_eq!(artists[0].id.as_str(), "ar-1");
    }

    #[test]
    fn genre_artists_adds_song_credits_after_album_credits() {
        let albums = vec![album("1", vec![("Ana", Some("ar-1"))])];
        let songs = vec![
            song(vec![("Dee", Some("ar-4"))]),
            song(vec![("Ana", Some("ar-1"))]),
        ];
        let artists = genre_artists(&albums, &songs);
        let names: Vec<&str> = artists.iter().map(|artist| artist.name.as_str()).collect();
        assert_eq!(names, ["Ana", "Dee"]);
    }

    #[test]
    fn genre_artists_leaves_out_credits_without_an_id() {
        let albums = vec![album(
            "1",
            vec![
                ("Nameless", None),
                ("Empty", Some("")),
                ("Real", Some("ar-1")),
            ],
        )];
        let artists = genre_artists(&albums, &[]);
        assert_eq!(artists.len(), 1);
        assert_eq!(artists[0].name, "Real");
    }

    #[test]
    fn genre_artists_of_no_albums_and_no_songs_is_empty() {
        assert!(genre_artists(&[], &[]).is_empty());
    }
}

#[cfg(test)]
mod smart_tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use music::smart::{Condition, Operand, Operator, Rule, RuleGroup};
    use serde_json::{Value, json};

    use super::*;

    /// A canned Navidrome: one thread per request, routing on method and path, keeping what
    /// it was asked so a test can check the exact payload that went out.
    struct Server {
        url: String,
        requests: Arc<Mutex<Vec<(String, String, String)>>>,
    }

    impl Server {
        fn start(playlists: Vec<Value>) -> Self {
            Self::with_hook(playlists, |_, _| {})
        }

        fn gated(
            playlists: Vec<Value>,
            should_wait: impl Fn(&str, &str) -> bool + Send + 'static,
        ) -> (
            Self,
            tokio::sync::oneshot::Receiver<()>,
            std::sync::mpsc::Sender<()>,
        ) {
            let (seen, arrived) = tokio::sync::oneshot::channel();
            let (release, wait) = std::sync::mpsc::channel();
            let mut seen = Some(seen);
            let server = Self::with_hook(playlists, move |path, authorization| {
                if should_wait(path, authorization)
                    && let Some(seen) = seen.take()
                {
                    seen.send(()).ok();
                    wait.recv_timeout(Duration::from_secs(8)).ok();
                }
            });
            (server, arrived, release)
        }

        fn with_hook(
            playlists: Vec<Value>,
            mut before_response: impl FnMut(&str, &str) + Send + 'static,
        ) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
            let url = format!("http://{}", listener.local_addr().expect("the address"));
            let requests: Arc<Mutex<Vec<(String, String, String)>>> = Arc::default();
            let store: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(playlists));
            let thread = {
                let requests = requests.clone();
                std::thread::spawn(move || {
                    for stream in listener.incoming() {
                        let Ok(mut stream) = stream else { return };
                        let mut reader = BufReader::new(stream.try_clone().expect("a clone"));
                        let mut request_line = String::new();
                        if reader.read_line(&mut request_line).is_err() {
                            return;
                        }
                        let mut length = 0;
                        let mut authorization = String::new();
                        loop {
                            let mut header = String::new();
                            if reader.read_line(&mut header).is_err() || header == "\r\n" {
                                break;
                            }
                            if let Some((name, value)) = header.trim().split_once(':') {
                                match name.to_ascii_lowercase().as_str() {
                                    "content-length" => length = value.trim().parse().unwrap_or(0),
                                    "x-nd-authorization" => authorization = value.trim().to_owned(),
                                    _ => {}
                                }
                            }
                        }
                        let mut body = vec![0; length];
                        if reader.read_exact(&mut body).is_err() {
                            return;
                        }
                        let parts: Vec<&str> = request_line.split_whitespace().collect();
                        let (method, path) = (
                            parts.first().copied().unwrap_or_default().to_owned(),
                            parts.get(1).copied().unwrap_or_default().to_owned(),
                        );
                        let body = String::from_utf8_lossy(&body).to_string();
                        requests.lock().expect("the log").push((
                            method.clone(),
                            path.clone(),
                            body.clone(),
                        ));
                        before_response(&path, &authorization);
                        let (status, answer) = route(&method, &path, &body, &authorization, &store);
                        let answer = answer.to_string();
                        // A canceled client can close this connection before the gate opens.
                        let _ = write!(
                            stream,
                            "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                            answer.len()
                        );
                    }
                })
            };
            let _ = thread;
            Server { url, requests }
        }

        fn client(&self) -> SubsonicClient {
            super::tests::crypto();
            let signature = crate::auth::sign("judith", "secret");
            SubsonicClient::new(
                self.url.clone(),
                "judith".into(),
                "secret".into(),
                &signature,
                Vec::new(),
            )
            .expect("a client")
        }

        fn requests(&self) -> Vec<(String, String, String)> {
            self.requests.lock().expect("the log").clone()
        }
    }

    fn route(
        method: &str,
        path: &str,
        body: &str,
        authorization: &str,
        store: &Arc<Mutex<Vec<Value>>>,
    ) -> (u16, Value) {
        if path == "/auth/login" {
            let credentials: Value = serde_json::from_str(body).unwrap_or_default();
            return match credentials["password"].as_str() {
                Some("secret") => (
                    200,
                    json!({"token": "the-token", "id": "u1", "name": "Listener", "isAdmin": true}),
                ),
                _ => (401, json!({"error": "invalid credentials"})),
            };
        }
        if path.starts_with("/rest/ping") {
            return (
                200,
                json!({"subsonic-response": {
                    "status": "ok",
                    "type": "navidrome",
                    "serverVersion": "0.64.2"
                }}),
            );
        }
        if authorization != "Bearer the-token" {
            return (401, json!({"error": "unauthorized"}));
        }
        if path.starts_with("/api/song?") {
            return (
                200,
                json!([{"id": "song-1", "title": "Song", "tags": {"subtitle": ["Live"]}}]),
            );
        }
        let playlists = store.lock().expect("the store");
        if method == "POST" && path == "/api/playlist" {
            let asked: Value = serde_json::from_str(body).unwrap_or_default();
            return (200, json!({"id": "pl-new", "name": asked["name"]}));
        }
        if let Some(id) = path.strip_prefix("/api/playlist/") {
            if id == "refused" {
                return (401, json!({"error": "unauthorized"}));
            }
            let found = playlists
                .iter()
                .find(|playlist| playlist["id"] == id)
                .cloned();
            return match (method, found) {
                (_, None) => (404, json!({"error": "not found"})),
                ("GET", Some(playlist)) => (200, playlist),
                ("PUT", Some(playlist))
                    if playlist["ownerName"]
                        .as_str()
                        .is_some_and(|owner| owner.eq_ignore_ascii_case("judith")) =>
                {
                    let mut updated = playlist;
                    let changes: Value = serde_json::from_str(body).unwrap_or_default();
                    if let Some(fields) = changes.as_object() {
                        for (key, value) in fields {
                            updated[key] = value.clone();
                        }
                    }
                    (200, updated)
                }
                ("PUT", Some(_)) => (403, json!({"error": "permission denied"})),
                _ => (405, json!({"error": "method not allowed"})),
            };
        }
        (404, json!({"error": "no route"}))
    }

    fn smart_playlist_json() -> Value {
        json!({
            "id": "pl-1",
            "name": "Quiet mornings",
            "comment": "",
            "public": false,
            "ownerId": "u1",
            "ownerName": "Judith",
            "songCount": 12,
            "sync": false,
            "path": "",
            "rules": {
                "all": [
                    {"contains": {"title": "love"}},
                    {"gt": {"playcount": 3}}
                ],
                "sort": "dateloved",
                "order": "desc",
                "limit": 50
            }
        })
    }

    #[tokio::test]
    async fn the_capability_reads_the_ping_once() {
        let server = Server::start(Vec::new());
        let client = server.client();
        assert!(client.takes_smart_playlists().await);
        assert!(client.takes_playlist_covers().await);
        let pings = server
            .requests()
            .into_iter()
            .filter(|(_, path, _)| path.starts_with("/rest/ping"))
            .count();
        assert_eq!(pings, 1);
    }

    #[tokio::test]
    async fn a_smart_playlist_reads_with_its_rules() {
        let server = Server::start(vec![smart_playlist_json()]);
        let client = server.client();
        let playlist = client.smart_playlist("pl-1").await.expect("the playlist");
        assert_eq!(playlist.name, "Quiet mornings");
        assert!(playlist.owned, "ownership compares without case");
        assert!(!playlist.synced);
        assert_eq!(playlist.track_count, 12);
        let rules = playlist.rules.expect("the rules");
        assert_eq!(rules.sort.as_deref(), Some("dateloved"));
        assert_eq!(rules.limit, Some(50));
        assert_eq!(rules.group.rules().len(), 2);
        let (_, _, body) = &server.requests()[1];
        assert_eq!(server.requests()[0].1, "/auth/login");
        assert!(body.is_empty(), "a read sends no body: {body}");
    }

    #[tokio::test]
    async fn a_run_of_calls_signs_in_once() {
        let server = Server::start(vec![smart_playlist_json()]);
        let client = server.client();
        client.smart_playlist("pl-1").await.expect("the read");
        client
            .smart_playlist("pl-1")
            .await
            .expect("the second read");
        let logins = server
            .requests()
            .iter()
            .filter(|(_, path, _)| path == "/auth/login")
            .count();
        assert_eq!(
            logins, 1,
            "navidrome rate-limits its sign-in, so calls share one token"
        );
        assert_eq!(server.requests()[1].1, "/api/playlist/pl-1");
        assert_eq!(server.requests()[2].1, "/api/playlist/pl-1");
    }

    #[tokio::test]
    async fn concurrent_expired_requests_share_one_refresh() {
        let server = Server::start(vec![smart_playlist_json()]);
        let client = server.client();
        client.sign_in.lock().await.token =
            Some(NavidromeToken::new("expired-token".into(), false));
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let client = client.clone();
            tasks.spawn(async move { client.smart_playlist("pl-1").await });
        }
        while let Some(result) = tasks.join_next().await {
            result.expect("the task").expect("the refreshed read");
        }
        let logins = server
            .requests()
            .iter()
            .filter(|(_, path, _)| path == "/auth/login")
            .count();
        assert_eq!(logins, 1, "expired requests must share their refresh");
    }

    #[tokio::test]
    async fn a_failed_refresh_does_not_retry_login() {
        let server = Server::start(vec![smart_playlist_json()]);
        let mut client = server.client();
        client.password = "incorrect".into();
        client.sign_in.lock().await.token =
            Some(NavidromeToken::new("expired-token".into(), false));
        assert!(client.smart_playlist("pl-1").await.is_err());
        assert!(client.smart_playlist("pl-1").await.is_err());
        let logins = server
            .requests()
            .iter()
            .filter(|(_, path, _)| path == "/auth/login")
            .count();
        assert_eq!(logins, 1, "failed authentication must not loop");
    }

    #[tokio::test]
    async fn a_fresh_token_that_is_still_refused_starts_the_shared_cooldown() {
        let server = Server::start(Vec::new());
        let client = server.client();
        assert!(client.smart_playlist("refused").await.is_err());
        assert!(client.smart_playlist("refused").await.is_err());
        let requests = server.requests();
        assert_eq!(
            requests
                .iter()
                .map(|(_, path, _)| path.as_str())
                .collect::<Vec<_>>(),
            [
                "/auth/login",
                "/api/playlist/refused",
                "/auth/login",
                "/api/playlist/refused"
            ]
        );
    }

    #[tokio::test]
    async fn canceling_a_refreshed_request_does_not_allow_an_immediate_sign_in() {
        let (server, arrived, release) =
            Server::gated(vec![smart_playlist_json()], |path, auth| {
                path == "/api/playlist/refused" && auth == "Bearer the-token"
            });
        let client = server.client();
        client.sign_in.lock().await.token =
            Some(NavidromeToken::new("expired-token".into(), false));
        let background = {
            let client = client.clone();
            tokio::spawn(async move { client.smart_playlist("refused").await })
        };
        tokio::time::timeout(Duration::from_secs(3), arrived)
            .await
            .unwrap()
            .unwrap();
        background.abort();
        assert!(background.await.unwrap_err().is_cancelled());
        release.send(()).unwrap();

        let error = client.smart_playlist("refused").await.unwrap_err();
        assert!(error.to_string().contains("waiting to retry"));
        let logins = server
            .requests()
            .iter()
            .filter(|(_, path, _)| path == "/auth/login")
            .count();
        assert_eq!(
            logins, 1,
            "cancellation must not let another request immediately renew"
        );
        assert!(client.smart_playlist("pl-1").await.is_ok());
    }

    #[tokio::test]
    async fn native_account_details_are_kept_with_the_cached_token() {
        let server = Server::start(Vec::new());
        let client = server.client();
        for _ in 0..2 {
            let account = client.navidrome_account().await.unwrap();
            assert_eq!(account.name, "Listener");
            assert!(account.admin);
        }
        assert_eq!(server.requests().len(), 1);
        assert_eq!(server.requests()[0].1, "/auth/login");
    }

    #[tokio::test]
    async fn creating_a_smart_playlist_waits_for_a_valid_slow_native_sign_in() {
        let (server, arrived, release) = Server::gated(Vec::new(), |path, _| path == "/auth/login");
        let client = server.client();
        let writing = tokio::spawn(async move {
            let rules = SmartRules::from_wire(&json!({"all": [{"is": {"loved": true}}]})).unwrap();
            client.create_smart_playlist("Favorites", &rules).await
        });
        tokio::time::timeout(Duration::from_secs(3), arrived)
            .await
            .unwrap()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(4_200)).await;
        release.send(()).unwrap();
        assert_eq!(writing.await.unwrap().unwrap(), "pl-new");
        assert!(
            server
                .requests()
                .iter()
                .any(|(method, path, _)| { method == "POST" && path == "/api/playlist" })
        );
    }

    #[tokio::test]
    async fn concurrent_refusals_share_a_refresh_even_if_the_token_bytes_match() {
        let server = Server::start(Vec::new());
        let client = server.client();
        client.sign_in.lock().await.token = Some(NavidromeToken::new("the-token".into(), false));
        let reads = (0..12).map(|_| client.smart_playlist("refused"));
        assert!(
            futures::future::join_all(reads)
                .await
                .iter()
                .all(Result::is_err)
        );
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|(_, path, _)| path == "/auth/login")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn a_denied_sign_in_is_shared_by_rules_and_subtitles_until_it_can_be_retried() {
        let server = Server::start(vec![smart_playlist_json()]);
        let client = server.client();
        assert!(client.takes_smart_playlists().await);
        // Use the fixture's rejected credential to make the first native sign-in fail.
        let mut rejected = client.clone();
        rejected.password = "incorrect".into();
        let reads = (0..12).map(|_| rejected.smart_playlist("pl-1"));
        assert!(
            futures::future::join_all(reads)
                .await
                .iter()
                .all(Result::is_err)
        );
        assert!(client.smart_playlist("pl-1").await.is_err());
        assert!(
            client
                .subtitled_titles(vec!["song-1".into()])
                .await
                .is_empty()
        );
        let login_count = || {
            server
                .requests()
                .iter()
                .filter(|(_, path, _)| path == "/auth/login")
                .count()
        };
        assert_eq!(login_count(), 1);
        assert!(
            !server
                .requests()
                .iter()
                .any(|(_, path, _)| path.starts_with("/api/"))
        );

        client.sign_in.lock().await.retry_after = Some(Instant::now());
        let titles = client.subtitled_titles(vec!["song-1".into()]).await;
        assert_eq!(titles.get("song-1").map(String::as_str), Some("Song"));
        assert!(client.smart_playlist("pl-1").await.is_ok());
        assert_eq!(login_count(), 2);
    }

    #[tokio::test]
    async fn a_synced_playlist_is_marked_for_the_warning() {
        let mut synced = smart_playlist_json();
        synced["sync"] = json!(true);
        synced["path"] = json!("/music/playlists/quiet.nsp");
        let server = Server::start(vec![synced]);
        let playlist = server
            .client()
            .smart_playlist("pl-1")
            .await
            .expect("the playlist");
        assert!(playlist.synced);
    }

    #[tokio::test]
    async fn an_ordinary_playlist_reads_without_rules() {
        let mut plain = smart_playlist_json();
        plain["rules"] = Value::Null;
        let server = Server::start(vec![plain]);
        let playlist = server
            .client()
            .smart_playlist("pl-1")
            .await
            .expect("the playlist");
        assert_eq!(playlist.rules, None);
    }

    #[tokio::test]
    async fn a_create_sends_name_and_rules_nothing_else() {
        let server = Server::start(Vec::new());
        let client = server.client();
        let rules = SmartRules::from_wire(&json!({
            "all": [{"is": {"loved": true}}]
        }))
        .expect("the rules");
        let id = client
            .create_smart_playlist("Favorites", &rules)
            .await
            .expect("the id");
        assert_eq!(id, "pl-new");
        let (method, path, body) = &server.requests()[1];
        assert_eq!((method.as_str(), path.as_str()), ("POST", "/api/playlist"));
        let sent: Value = serde_json::from_str(body).expect("json");
        assert_eq!(
            sent,
            json!({"name": "Favorites", "rules": {"all": [{"is": {"loved": true}}]}})
        );
    }

    #[tokio::test]
    async fn an_update_sends_only_the_changed_fields() {
        let server = Server::start(vec![smart_playlist_json()]);
        let client = server.client();
        let update = SmartPlaylistUpdate {
            public: Some(true),
            ..SmartPlaylistUpdate::default()
        };
        let playlist = client
            .update_smart_playlist("pl-1", update)
            .await
            .expect("the save");
        assert!(playlist.public);
        let (method, path, body) = &server.requests()[1];
        assert_eq!(
            (method.as_str(), path.as_str()),
            ("PUT", "/api/playlist/pl-1")
        );
        let sent: Value = serde_json::from_str(body).expect("json");
        assert_eq!(sent, json!({"public": true}), "no rules re-sent: {sent}");
    }

    #[tokio::test]
    async fn a_rule_update_round_trips_through_the_server_answer() {
        let server = Server::start(vec![smart_playlist_json()]);
        let client = server.client();
        let rules = SmartRules::from_wire(&json!({
            "any": [{"is": {"loved": true}}],
            "sort": "random"
        }))
        .expect("the rules");
        let playlist = client
            .update_smart_playlist(
                "pl-1",
                SmartPlaylistUpdate {
                    rules: Some(rules),
                    ..SmartPlaylistUpdate::default()
                },
            )
            .await
            .expect("the save");
        let rules = playlist.rules.expect("the rules back");
        assert!(matches!(rules.group, RuleGroup::Any(_)));
        assert_eq!(rules.sort.as_deref(), Some("random"));
    }

    #[tokio::test]
    async fn editing_another_owners_playlist_is_forbidden() {
        let mut foreign = smart_playlist_json();
        foreign["ownerName"] = json!("someone-else");
        let server = Server::start(vec![foreign]);
        let client = server.client();
        let error = client
            .update_smart_playlist(
                "pl-1",
                SmartPlaylistUpdate {
                    name: Some("mine now".into()),
                    ..SmartPlaylistUpdate::default()
                },
            )
            .await
            .expect_err("the refusal");
        assert!(
            format!("{error:#}").contains("refuses the change for this account"),
            "the error reads for the listener: {error:#}"
        );
        let playlist = client.smart_playlist("pl-1").await.expect("the read");
        assert!(!playlist.owned);
    }

    #[tokio::test]
    async fn a_gone_playlist_says_so() {
        let server = Server::start(Vec::new());
        let error = server
            .client()
            .smart_playlist("pl-missing")
            .await
            .expect_err("the refusal");
        assert!(format!("{error:#}").contains("no longer has the playlist"));
    }

    #[tokio::test]
    async fn broken_rules_never_leave_the_client() {
        let server = Server::start(Vec::new());
        let client = server.client();
        let mut rules = SmartRules::new(RuleGroup::All(Vec::new()));
        let error = client
            .create_smart_playlist("Empty", &rules)
            .await
            .expect_err("the refusal");
        assert!(format!("{error:#}").contains("not ready to save"));
        rules.order = Some("sideways".into());
        rules.group.rules_mut().push(Rule::Condition(Condition {
            operator: Operator::Is,
            field: "loved".into(),
            value: Operand::Boolean(true),
        }));
        let error = client
            .update_smart_playlist(
                "pl-1",
                SmartPlaylistUpdate {
                    rules: Some(rules),
                    ..SmartPlaylistUpdate::default()
                },
            )
            .await
            .expect_err("the refusal");
        assert!(format!("{error:#}").contains("not ready to save"));
        // The checks run before any sign-in: no request carried broken rules.
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn a_refused_sign_in_reads_as_credentials() {
        let server = Server::start(Vec::new());
        let signature = crate::auth::sign("judith", "wrong");
        super::tests::crypto();
        let client = SubsonicClient::new(
            server.url.clone(),
            "judith".into(),
            "wrong".into(),
            &signature,
            Vec::new(),
        )
        .expect("a client");
        let error = client
            .smart_playlist("pl-1")
            .await
            .expect_err("the refusal");
        assert!(format!("{error:#}").contains("refused the sign-in"));
    }
}
