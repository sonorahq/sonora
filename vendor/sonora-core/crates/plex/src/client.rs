use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use engine::Loudness;
use music::answer::{self, Bounded as _, MOST_ENTRIES};
use music::features::{CollectionRadio, PlaylistOrder, Radio, SmartPlaylists};
use music::fitted;
use music::{
    Album, AlbumCatalogue, AlbumDetail, Artist, ArtistCatalogue, ArtistProfile, ArtistRef, Genre,
    GenreDetail, GenreItem, GenreSection, HomeFeed, ItemId, MediaKind, MusicApi, Page, Pages,
    Playlist, PlaylistDetail, RadioSeed, ReleaseType, Report, Rule, RuleVocabulary, SUGGESTIONS,
    SavedArtist, SignInFailure, SignInProblem, SmartPlaylist, SmartPlaylistUpdate, SmartRules,
    Track, TrackId, TrackMeta, UserProfile, distinct_covers, editions, escape,
};
use reqwest::Method;
use reqwest::header::{ACCEPT, HeaderMap, HeaderValue};

use crate::auth::{self, Credentials};
use crate::smart;
use crate::tv;
use crate::wire::{Container, Envelope, Item, Stream, Tag};

/// Plex's own name for the library every client reads and writes ratings and plays through.
const IDENTIFIER: &str = "com.plexapp.plugins.library";
/// The start of a picture url `image` makes, up to its width, and what follows its height. Plex
/// scales a picture to cover the square named and never hands out the original scan.
const TRANSCODE: &str = "/photo/:/transcode?width=";
const FILLED: &str = "&minSize=1&upscale=1&url=";
/// The numbers Plex gives the kinds of item a music library lists.
pub(crate) const ARTISTS: &str = "8";
pub(crate) const ALBUMS: &str = "9";
pub(crate) const TRACKS: &str = "10";
/// A rating of five stars, which is what a favorite is.
pub(crate) const FAVORITE: &str = "10";
const JSON: &str = "application/json";
/// What a request for a file or a lyrics sidecar accepts. Plex turns a lyrics stream into JSON
/// when asked for JSON.
const ANY: &str = "*/*";
const LIBRARY_PAGE: usize = 500;
const PORTRAIT_LIMIT: usize = 24;
/// How many tracks a station holds, and the same number as the server reads it.
const RADIO_SIZE: usize = 25;
const RADIO_COUNT: &str = "25";
const HOME_SONGS: &str = "25";
const HOME_ALBUMS: &str = "12";
/// How many items one request asks for by id.
const IDS: usize = 400;
const SIMILAR_ARTISTS: &str = "10";
/// Lists the songs of an artist by how often they were played, then newest album first and each
/// album as it is heard. Among unplayed songs Plex puts one that was rated or marked unplayed first,
/// and the ids settle every tie, so no song falls between two pages.
const ARTIST_ORDER: &str = "viewCount:desc,album.year:desc,album.originallyAvailableAt:desc,\
                            album.titleSort,album.id,track.absoluteIndex,track.id";
/// How long an ordinary request waits for the server. A stream has no such limit.
const TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT: Duration = Duration::from_secs(5);
/// How long a response may go without a byte before the server counts as gone. It limits the
/// silence, not the total, so a long download that keeps flowing is never cut short.
const STALL: Duration = Duration::from_secs(30);
/// What a stream of lyrics is in Plex's numbering.
const AUDIO_STREAM: u32 = 2;
const LYRICS_STREAM: u32 = 4;

/// What the server records about a track that playback wants before the decoder can tell.
#[derive(Clone, Debug, Default)]
pub struct Details {
    pub duration: Option<Duration>,
    /// The track's loudness, when the server has analysed it.
    pub loudness: Option<Loudness>,
    /// Where the file is served from, on the server.
    pub part: Option<String>,
    /// The artist and title, which a plain download's file is named after.
    pub label: Option<String>,
}

#[derive(Clone)]
pub struct PlexClient {
    pub(crate) inner: Arc<Inner>,
}

pub(crate) struct Inner {
    http: reqwest::Client,
    /// Talks to plex.tv, which can take longer to connect to than a server on the same network.
    pub(crate) tv: reqwest::Client,
    pub(crate) client_id: String,
    /// The slug of the account this client signs in as, which names the file a new address
    /// is kept in.
    slug: &'static str,
    pub(crate) stored: Credentials,
    /// The address of the server that last answered. It moves when the server does.
    uri: RwLock<String>,
    /// Set once the server refuses the token, so the session knows to sign in again.
    revoked: AtomicBool,
    /// The length of the track last reported, so a timeline update can carry it.
    reported: Mutex<Option<(String, u64)>>,
}

impl PlexClient {
    pub fn new(stored: Credentials, client_id: String, slug: &'static str) -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT)
            .read_timeout(STALL)
            .https_only(true)
            .redirect(music::link::same_host())
            .build()
            .context("cannot build the plex http client")?;
        let tv = reqwest::Client::builder()
            .https_only(true)
            .build()
            .context("cannot build the plex.tv http client")?;
        Ok(Self {
            inner: Arc::new(Inner {
                http,
                tv,
                client_id,
                slug,
                uri: RwLock::new(stored.server.uri.clone()),
                stored,
                revoked: AtomicBool::new(false),
                reported: Mutex::new(None),
            }),
        })
    }

    /// The account and server this client plays from. A track id only means something on its
    /// own server, so this tells apart two servers' tracks that share one.
    pub fn identity(&self) -> String {
        format!(
            "{}@{}",
            self.inner.stored.user.id, self.inner.stored.server.id
        )
    }

    fn base(&self) -> String {
        self.inner
            .uri
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn headers(&self) -> HeaderMap {
        let mut headers = tv::identity(&self.inner.client_id);
        if let Ok(token) = HeaderValue::from_str(&self.inner.stored.server.token) {
            headers.insert("x-plex-token", token);
        }
        headers
    }

    /// Looks for the server again through plex.tv, for when the address that worked has stopped
    /// answering: the server moved, or the listener left the network it was on.
    async fn reroute(&self) -> Result<()> {
        let stored = &self.inner.stored;
        let servers = tv::servers(&self.inner.tv, &self.inner.client_id, &stored.token).await?;
        let server = servers
            .into_iter()
            .find(|server| server.client_identifier == stored.server.id)
            .context("the plex account no longer has this server")?;
        let uri = tv::reach(
            &self.inner.http,
            &self.inner.client_id,
            &stored.server.token,
            &server.connections,
        )
        .await?;
        log::info!("plex: reached {} at {uri}", stored.server.name);
        if let Some(mut remembered) = auth::load(self.inner.slug)
            && remembered.server.id == stored.server.id
            && remembered.server.uri != uri
        {
            remembered.server.uri = uri.clone();
            if let Err(error) = auth::store(self.inner.slug, &remembered) {
                log::warn!("plex: cannot keep the new address: {error:#}");
            }
        }
        *self
            .inner
            .uri
            .write()
            .unwrap_or_else(PoisonError::into_inner) = uri;
        Ok(())
    }

    /// Sends one request to the server, asking for `accept`. A server that does not answer is looked
    /// for again once, and a refused token marks the session revoked.
    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        timeout: Option<Duration>,
        accept: &'static str,
    ) -> Result<reqwest::Response> {
        let mut rerouted = false;
        let mut headers = self.headers();
        headers.insert(ACCEPT, HeaderValue::from_static(accept));
        loop {
            let mut request = self
                .inner
                .http
                .request(method.clone(), format!("{}{path}", self.base()))
                .headers(headers.clone())
                .query(query);
            if let Some(timeout) = timeout {
                request = request.timeout(timeout);
            }
            let response = match request.send().await {
                Ok(response) => response,
                Err(error)
                    if !rerouted
                        && (error.is_connect() || (error.is_timeout() && method.is_safe())) =>
                {
                    rerouted = true;
                    log::info!("plex: the server did not answer for {path}: {error}");
                    self.reroute().await?;
                    continue;
                }
                Err(error) => {
                    return Err(error).with_context(|| format!("cannot reach plex for {path}"));
                }
            };
            if response.status() == reqwest::StatusCode::UNAUTHORIZED {
                self.inner.revoked.store(true, Ordering::Relaxed);
                return Err(SignInFailure(SignInProblem::Credentials))
                    .with_context(|| format!("plex refused the token for {path}"));
            }
            return response
                .error_for_status()
                .with_context(|| format!("plex refused {path}"));
        }
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<reqwest::Response> {
        self.send(method, path, query, Some(TIMEOUT), JSON).await
    }

    async fn container(&self, path: &str, query: &[(&str, &str)]) -> Result<Container> {
        let envelope: Envelope = self
            .request(Method::GET, path, query)
            .await?
            .json_within()
            .await
            .with_context(|| format!("cannot read the plex answer for {path}"))?;
        Ok(envelope.container)
    }

    pub(crate) async fn items(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<Item>> {
        Ok(self.container(path, query).await?.metadata)
    }

    /// The first item of a listing, which is what asking for one thing by its key gives.
    async fn one(&self, path: &str) -> Result<Item> {
        self.items(path, &[])
            .await?
            .into_iter()
            .next()
            .with_context(|| format!("plex has nothing at {path}"))
    }

    async fn metadata(&self, id: &str) -> Result<Item> {
        self.one(&format!("/library/metadata/{}", escape::component(id)))
            .await
    }

    /// One page of a listing, `LIBRARY_PAGE` items from `start`.
    async fn page(&self, path: &str, query: &[(&str, &str)], start: usize) -> Result<Container> {
        let start = start.to_string();
        let size = LIBRARY_PAGE.to_string();
        let mut paged = query.to_vec();
        paged.push(("X-Plex-Container-Start", start.as_str()));
        paged.push(("X-Plex-Container-Size", size.as_str()));
        self.container(path, &paged).await
    }

    /// Every item of a listing, read a page at a time.
    async fn listing(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<Item>> {
        let mut items = Vec::new();
        loop {
            let page = self.page(path, query, items.len()).await?;
            let fetched = page.metadata.len();
            let total = page.total_size;
            items.extend(page.metadata);
            let ended = fetched == 0 || total.is_some_and(|total| items.len() >= total);
            if ended {
                return Ok(items);
            }
            if items.len() >= MOST_ENTRIES {
                return Err(answer::endless());
            }
        }
    }

    /// A listing that reaches the screen a page at a time. `convert` runs on each item of a page
    /// as it arrives.
    fn paged<T: Send + 'static>(
        &self,
        path: String,
        query: Vec<(&'static str, String)>,
        convert: fn(&Self, Item) -> T,
    ) -> Pages<T> {
        let (sender, receiver) = tokio::sync::mpsc::channel(2);
        let client = self.clone();
        tokio::spawn(async move {
            let mut start = 0;
            loop {
                let borrowed: Vec<(&str, &str)> = query
                    .iter()
                    .map(|(key, value)| (*key, value.as_str()))
                    .collect();
                let page = match client.page(&path, &borrowed, start).await {
                    Ok(page) => page,
                    Err(error) => {
                        sender.send(Err(error)).await.ok();
                        return;
                    }
                };
                let fetched = page.metadata.len();
                let total = page.total_size;
                let items = page
                    .metadata
                    .into_iter()
                    .map(|item| convert(&client, item))
                    .collect();
                // The receiver is gone once the listing is no longer wanted.
                if sender.send(Ok(Page { total, items })).await.is_err() {
                    return;
                }
                start += fetched;
                let ended = fetched == 0 || total.is_some_and(|total| start >= total);
                if ended {
                    return;
                }
                if start >= MOST_ENTRIES {
                    sender.send(Err(answer::endless())).await.ok();
                    return;
                }
            }
        });
        receiver
    }

    pub(crate) fn section(&self, tail: &str) -> String {
        format!("/library/sections/{}{tail}", self.inner.stored.section.key)
    }

    /// Reads everything a paged listing has.
    async fn drain<T>(mut pages: Pages<T>) -> Result<Vec<T>> {
        let mut all = Vec::new();
        while let Some(page) = pages.recv().await {
            all.extend(page?.items);
        }
        Ok(all)
    }

    /// The address a playlist call names tracks by.
    fn uri_of(&self, ids: &[&str]) -> String {
        format!(
            "server://{}/{IDENTIFIER}/library/metadata/{}",
            self.inner.stored.server.id,
            ids.join(",")
        )
    }

    /// A picture from the server at `size`, scaled by the server so a cover is never the
    /// original scan.
    fn image(&self, path: Option<&str>, size: u32) -> Option<String> {
        let path = path.filter(|path| !path.is_empty())?;
        Some(format!(
            "{}{TRANSCODE}{size}&height={size}{FILLED}{}&X-Plex-Token={}",
            self.base(),
            escape::component(path),
            escape::component(&self.inner.stored.server.token),
        ))
    }

    pub(crate) fn track(&self, item: Item) -> Track {
        let album_artist = item.grandparent_title.clone().unwrap_or_default();
        let artist_refs = match album_artist.is_empty() {
            true => Vec::new(),
            false => vec![ArtistRef {
                name: album_artist.clone(),
                id: item
                    .grandparent_rating_key
                    .clone()
                    .filter(|id| !id.is_empty())
                    .map(ItemId::provider),
                channel: false,
            }],
        };
        let artists = item
            .original_title
            .clone()
            .filter(|credited| !credited.is_empty())
            .unwrap_or_else(|| album_artist.clone());
        let cover = self.image(
            item.parent_thumb
                .as_deref()
                .or(item.thumb.as_deref())
                .or(item.grandparent_thumb.as_deref()),
            300,
        );
        Track {
            id: Some(TrackId::Provider(item.rating_key)),
            name: item.title,
            playable: true,
            artists: artists.into(),
            album_artist: album_artist.into(),
            artist_refs: artist_refs.into(),
            album: item.parent_title.unwrap_or_default().into(),
            album_id: item
                .parent_rating_key
                .filter(|id| !id.is_empty())
                .map(ItemId::provider),
            cover: cover.map(Into::into),
            duration: music::length(Duration::from_millis(item.duration.unwrap_or(0))),
            added_at: item.added_at,
            popularity: 0,
            explicit: false,
            track_number: item.index.unwrap_or(0),
            disc_number: item.parent_index.unwrap_or(1).max(1),
            meta: TrackMeta {
                playcount: item.view_count,
                ..TrackMeta::default()
            }
            .into(),
            ..Default::default()
        }
        .fitted()
    }

    pub(crate) fn album(&self, item: Item) -> Album {
        let artist = item.parent_title.clone().unwrap_or_default();
        let artist_refs = match artist.is_empty() {
            true => Vec::new(),
            false => vec![ArtistRef {
                name: artist.clone(),
                id: item
                    .parent_rating_key
                    .clone()
                    .filter(|id| !id.is_empty())
                    .map(ItemId::provider),
                channel: false,
            }],
        };
        let year = item.year.unwrap_or(0);
        Album {
            explicit: false,
            cover: self.image(item.thumb.as_deref(), 300),
            cover_large: self.image(item.thumb.as_deref(), 600),
            release_type: release_type(&item),
            release_date: item
                .originally_available_at
                .as_deref()
                .and_then(music::ReleaseDate::parse)
                .or_else(|| music::ReleaseDate::from_parts(year, 0, 0)),
            label: item.studio.clone().unwrap_or_default(),
            id: ItemId::provider(item.rating_key),
            name: item.title,
            artists: artist,
            artist_refs,
            year,
            track_count: item.leaf_count.unwrap_or(0),
            copyrights: Vec::new(),
            added_at: item.added_at,
        }
        .fitted()
    }

    pub(crate) fn artist_card(&self, item: Item) -> SavedArtist {
        SavedArtist {
            cover: self.image(item.thumb.as_deref(), 300),
            id: ItemId::provider(item.rating_key),
            name: item.title,
            added_at: item.added_at,
        }
        .fitted()
    }

    fn playlist_card(&self, item: Item) -> Playlist {
        let owner = self.inner.stored.user.name.clone();
        Playlist {
            revision: None,
            cover: self.image(item.composite.as_deref(), 300),
            id: ItemId::provider(item.rating_key),
            name: item.title,
            owner_id: self.inner.stored.user.id.clone(),
            owner,
            owned: true,
            collaborative: false,
            blend: false,
            public: false,
            cover_origin: music::CoverOrigin::Unknown,
            track_count: item.leaf_count.unwrap_or(0),
            modified_at: item.updated_at,
            read_only: item.smart || item.content.is_some(),
        }
        .fitted()
    }

    /// Sets how the listener rates an item. Five stars is a favorite, and `-1` takes a rating
    /// away.
    async fn rate(&self, id: &str, rating: &str) -> Result<()> {
        self.request(
            Method::PUT,
            "/:/rate",
            &[("key", id), ("identifier", IDENTIFIER), ("rating", rating)],
        )
        .await?;
        Ok(())
    }

    async fn change_saved(&self, id: &str, saved: bool) -> Result<()> {
        let rating = match saved {
            true => FAVORITE,
            false => "-1",
        };
        self.rate(id, rating).await
    }

    /// The query that lists what the listener has given five stars, of one kind of item.
    fn rated(kind: &'static str) -> [(&'static str, &'static str); 2] {
        [("type", kind), ("userRating", FAVORITE)]
    }

    /// The tracks of an album, in the order the album is heard.
    async fn album_items(&self, album_id: &str) -> Result<Vec<Track>> {
        let mut tracks: Vec<Track> = self
            .listing(
                &format!("/library/metadata/{}/children", escape::component(album_id)),
                &[],
            )
            .await?
            .into_iter()
            .map(|item| self.track(item))
            .collect();
        tracks.sort_by(|a, b| {
            (a.disc_number, a.track_number)
                .cmp(&(b.disc_number, b.track_number))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(tracks)
    }

    /// Every song on the releases of an artist in `ARTIST_ORDER`.
    async fn songs_of(&self, artist_id: &str) -> Result<Vec<Track>> {
        let query = [
            ("type", TRACKS),
            ("artist.id", artist_id),
            ("sort", ARTIST_ORDER),
        ];
        let songs = self
            .listing(&self.section("/all"), &query)
            .await
            .context("cannot load the songs of the artist")?;
        Ok(songs.into_iter().map(|item| self.track(item)).collect())
    }

    /// The releases of an artist, with the kind and the number of tracks of each. They are read from
    /// the library section, since the children of an artist can leave out singles, EPs, live albums
    /// and compilations. An artist of another library, which a playlist can lead to, has nothing
    /// there and is read by its children.
    async fn artist_albums(&self, artist_id: &str) -> Result<Vec<Album>> {
        let mut items = self
            .listing(
                &self.section("/all"),
                &[("type", ALBUMS), ("artist.id", artist_id)],
            )
            .await?;
        if items.is_empty() {
            let children = format!(
                "/library/metadata/{}/children",
                escape::component(artist_id)
            );
            items = self.listing(&children, &[]).await?;
        }
        if let Err(error) = self.complete(&mut items).await {
            log::warn!("plex: cannot read the kinds of the artist's releases: {error:#}");
        }
        Ok(items.into_iter().map(|item| self.album(item)).collect())
    }

    /// Puts everything the server knows of `items` in their place. A listing leaves out how many
    /// tracks an album has and whether it is a single, which Plex only says of items asked for by
    /// their ids. Those go in batches, since a proxy in front of the server may refuse a long address.
    async fn complete(&self, items: &mut [Item]) -> Result<()> {
        for batch in items.chunks_mut(IDS) {
            let ids: Vec<_> = batch
                .iter()
                .map(|item| escape::component(&item.rating_key))
                .collect();
            let mut whole: HashMap<String, Item> = self
                .items(&format!("/library/metadata/{}", ids.join(",")), &[])
                .await?
                .into_iter()
                .map(|item| (item.rating_key.clone(), item))
                .collect();
            for item in batch {
                if let Some(found) = whole.remove(&item.rating_key) {
                    *item = found;
                }
            }
        }
        Ok(())
    }

    /// The tracks of an artist that have been played the most.
    async fn popular_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        Ok(self
            .items(
                &self.section("/all"),
                &[
                    ("type", TRACKS),
                    ("artist.id", artist_id),
                    ("sort", ARTIST_ORDER),
                    ("X-Plex-Container-Start", "0"),
                    ("X-Plex-Container-Size", "10"),
                ],
            )
            .await?
            .into_iter()
            .map(|item| self.track(item))
            .collect())
    }

    /// The other versions of the album the page is on, then up to `SUGGESTIONS` of the artist's
    /// other releases, each album once.
    async fn more_from_artist(
        &self,
        album_id: &str,
        artist_id: &str,
    ) -> Result<(Vec<Album>, Vec<Album>)> {
        let mut releases = self.artist_albums(artist_id).await?;
        let shown = ItemId::provider(album_id);
        let versions = editions::versions(&releases, &shown);
        releases
            .retain(|album| album.id != shown && !versions.iter().any(|held| held.id == album.id));
        let mut more = editions::distinct(releases);
        more.truncate(SUGGESTIONS);
        Ok((versions, more))
    }

    /// Artists the server lists as similar, when it has analysed the library.
    async fn similar_artists(&self, artist_id: &str) -> Result<Vec<SavedArtist>> {
        Ok(self
            .items(
                &format!("/library/metadata/{}/similar", escape::component(artist_id)),
                &[("count", SIMILAR_ARTISTS)],
            )
            .await?
            .into_iter()
            .filter(|item| !item.title.is_empty() && !item.rating_key.is_empty())
            .map(|item| self.artist_card(item))
            .take(SUGGESTIONS)
            .collect())
    }

    async fn random_tracks(&self, count: &str) -> Result<Vec<Track>> {
        Ok(self
            .items(
                &self.section("/all"),
                &[
                    ("type", TRACKS),
                    ("sort", "random"),
                    ("X-Plex-Container-Start", "0"),
                    ("X-Plex-Container-Size", count),
                ],
            )
            .await?
            .into_iter()
            .map(|item| self.track(item))
            .collect())
    }

    /// A listing of the section's albums, tracks or artists, ordered by `sort`, that the
    /// listener has played, newest first when the order is by play.
    pub(crate) async fn ordered(&self, kind: &str, sort: &str, count: &str) -> Result<Vec<Item>> {
        self.items(
            &self.section("/all"),
            &[
                ("type", kind),
                ("sort", sort),
                ("X-Plex-Container-Start", "0"),
                ("X-Plex-Container-Size", count),
            ],
        )
        .await
    }

    /// Up to a station's worth of the library's tracks that match `filter`, in random order. A
    /// filter the server refuses gives none.
    async fn shuffled(&self, filter: &[(&str, &str)]) -> Vec<Item> {
        let mut query = vec![
            ("type", TRACKS),
            ("sort", "random"),
            ("X-Plex-Container-Start", "0"),
            ("X-Plex-Container-Size", RADIO_COUNT),
        ];
        query.extend_from_slice(filter);
        self.items(&self.section("/all"), &query)
            .await
            .unwrap_or_else(|error| {
                log::info!("plex: cannot pick station tracks: {error:#}");
                Vec::new()
            })
    }

    /// The station `picked` makes, without repeats or anything in `seen`, filled up to a station's
    /// worth with random tracks of the library.
    async fn filled(&self, mut picked: Vec<Item>, mut seen: HashSet<String>) -> Result<Vec<Track>> {
        picked.retain(|item| seen.insert(item.rating_key.clone()));
        if picked.len() < RADIO_SIZE {
            let random = self
                .ordered(TRACKS, "random", RADIO_COUNT)
                .await
                .context("cannot load a radio fallback")?;
            picked.extend(
                random
                    .into_iter()
                    .filter(|item| seen.insert(item.rating_key.clone())),
            );
        }
        picked.truncate(RADIO_SIZE);
        Ok(picked.into_iter().map(|item| self.track(item)).collect())
    }

    /// A station seeded by `track_id` that needs no Plex Pass, the station of the seed's artist.
    async fn kin_tracks(&self, track_id: &str) -> Result<Vec<Item>> {
        let seed = self.metadata(track_id).await?;
        let artist_id = seed
            .grandparent_rating_key
            .filter(|id| !id.is_empty())
            .context("the track has no artist")?;
        self.artist_kin(&artist_id).await
    }

    /// The station of `artist_id` that needs no Plex Pass. It plays one track of the artist after
    /// every two of related artists: those Plex calls similar or that share a style with the
    /// artist's, or failing both, those that share a genre.
    async fn artist_kin(&self, artist_id: &str) -> Result<Vec<Item>> {
        let artist_id = artist_id.to_owned();
        let similar_path = format!(
            "/library/metadata/{}/similar",
            escape::component(&artist_id)
        );
        let (artist, similar) = tokio::join!(
            self.metadata(&artist_id),
            self.items(&similar_path, &[("count", SIMILAR_ARTISTS)]),
        );
        let artist = artist?;
        let similar = similar
            .unwrap_or_default()
            .into_iter()
            .map(|item| item.rating_key)
            .filter(|id| !id.is_empty() && *id != artist_id)
            .collect::<Vec<_>>()
            .join(",");
        let styles = tag_ids(&artist.style);
        let genres = tag_ids(&artist.genre);
        let alike = async {
            match similar.is_empty() {
                true => Vec::new(),
                false => self.shuffled(&[("artist.id", similar.as_str())]).await,
            }
        };
        let styled = async {
            match styles.is_empty() {
                true => Vec::new(),
                false => {
                    self.shuffled(&[
                        ("artist.style", styles.as_str()),
                        ("artist.id!", &artist_id),
                    ])
                    .await
                }
            }
        };
        let own_filter = [("artist.id", artist_id.as_str())];
        let (own, alike, styled) = tokio::join!(self.shuffled(&own_filter), alike, styled,);
        let mut related: Vec<Item> = alike.into_iter().chain(styled).collect();
        if related.is_empty() && !genres.is_empty() {
            related = self
                .shuffled(&[
                    ("artist.genre", genres.as_str()),
                    ("artist.id!", &artist_id),
                ])
                .await;
        }
        Ok(interleave(own, related))
    }

    /// What the server records about a track: its length, its loudness where the server has
    /// measured it, and where its file is served from.
    pub async fn details(&self, track_id: &str) -> Result<Details> {
        let item = self.metadata(track_id).await?;
        Ok(details_of(&item))
    }

    /// Opens the file of a track and answers once the response headers are in. The body is
    /// still on its way, and the server sends the file as it is, with no conversion.
    pub async fn open_stream(&self, part: &str) -> Result<reqwest::Response> {
        self.send(Method::GET, part, &[], None, ANY).await
    }

    /// The lyrics the server holds for a track, as the text of the first lyrics stream, and
    /// whether that text is timed.
    pub(crate) async fn lyrics_text(&self, track_id: &str) -> Result<Option<String>> {
        let item = self.metadata(track_id).await?;
        let stream = item
            .media
            .iter()
            .flat_map(|media| &media.part)
            .flat_map(|part| &part.stream)
            .find(|stream| stream.stream_type == Some(LYRICS_STREAM) && stream.id.is_some());
        let Some(id) = stream.and_then(|stream| stream.id) else {
            return Ok(None);
        };
        let text = self
            .send(
                Method::GET,
                &format!("/library/streams/{id}"),
                &[],
                Some(TIMEOUT),
                ANY,
            )
            .await?
            .text_within()
            .await
            .context("cannot read the lyrics")?;
        Ok(Some(text))
    }

    /// The length of a track in milliseconds, kept for the one reported last so a timeline
    /// update does not ask for it every time.
    async fn length_of(&self, track_id: &str) -> u64 {
        let known = self
            .inner
            .reported
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some((id, length)) = known
            && id == track_id
        {
            return length;
        }
        let length = match self.metadata(track_id).await {
            Ok(item) => item.duration.unwrap_or(0),
            Err(error) => {
                log::warn!("plex: cannot read the length of {track_id}: {error:#}");
                0
            }
        };
        *self
            .inner
            .reported
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((track_id.to_owned(), length));
        length
    }
}

#[async_trait]
impl MusicApi for PlexClient {
    /// A server that refused the token is no use until the listener signs in again.
    fn alive(&self) -> bool {
        !self.inner.revoked.load(Ordering::Relaxed)
    }

    fn share_url(&self, _kind: MediaKind, _id: &str) -> Option<String> {
        None
    }

    /// Asks the server for the library, which is what tells a good session from a dead one.
    async fn profile(&self) -> Result<UserProfile> {
        self.request(
            Method::GET,
            &format!("/library/sections/{}", self.inner.stored.section.key),
            &[],
        )
        .await
        .context("cannot reach the plex server")?;
        let user = &self.inner.stored.user;
        Ok(UserProfile {
            id: user.id.clone(),
            page: Some(user.id.clone()),
            display_name: user.name.clone(),
            avatar: user.avatar.clone(),
        })
    }

    async fn artist(&self, artist_id: &str) -> Result<Artist> {
        let (item, albums, top_tracks) = tokio::join!(
            self.metadata(artist_id),
            self.artist_albums(artist_id),
            self.popular_tracks(artist_id),
        );
        let item = item.context("cannot load the artist")?;
        Ok(Artist {
            upcoming_release: None,
            cover_large: self.image(item.thumb.as_deref(), 600),
            banner: None,
            followers: None,
            biography: item
                .summary
                .filter(|text| !text.trim().is_empty())
                .map(fitted::prose),
            name: item.title,
            monthly_listeners: None,
            top_tracks: top_tracks.unwrap_or_default(),
            albums: music::newest_first(albums.context("cannot load the albums of the artist")?),
        })
    }

    async fn artist_catalogue(
        &self,
        _artist_id: &str,
        _known: &[Track],
    ) -> Result<ArtistCatalogue> {
        Ok(ArtistCatalogue::default())
    }

    /// Every song of the artist's releases in `ARTIST_ORDER`, so it begins with the popular ones the
    /// artist page shows.
    async fn artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        Ok(music::artist_songs(
            self.songs_of(artist_id).await?,
            artist_id,
        ))
    }

    async fn all_artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        let (songs, albums) =
            tokio::try_join!(self.songs_of(artist_id), self.artist_albums(artist_id))
                .context("cannot load the releases of the artist")?;
        Ok(music::discography(songs, &music::newest_first(albums)))
    }

    async fn artist_profile(&self, artist_id: &str) -> Result<ArtistProfile> {
        let item = self
            .metadata(artist_id)
            .await
            .context("cannot load the artist")?;
        Ok(ArtistProfile {
            cover_large: self.image(item.thumb.as_deref(), 600),
            biography: item
                .summary
                .filter(|text| !text.trim().is_empty())
                .map(fitted::prose),
            name: item.title,
        })
    }

    async fn artist_images(&self, ids: Vec<String>) -> Result<HashMap<String, String>> {
        let wanted: Vec<String> = ids
            .iter()
            .take(PORTRAIT_LIMIT)
            .map(|id| escape::component(id))
            .collect();
        if wanted.is_empty() {
            return Ok(HashMap::new());
        }
        let items = self
            .items(&format!("/library/metadata/{}", wanted.join(",")), &[])
            .await?;
        Ok(items
            .into_iter()
            .filter_map(|item| {
                let image = self.image(item.thumb.as_deref(), 300)?;
                Some((item.rating_key, image))
            })
            .collect())
    }

    async fn saved_tracks(&self) -> Result<Vec<Track>> {
        let query = Self::rated(TRACKS);
        Ok(self
            .listing(&self.section("/all"), &query)
            .await
            .context("cannot load the favorite songs")?
            .into_iter()
            .map(|item| self.track(item))
            .collect())
    }

    async fn all_tracks(&self) -> Result<Vec<Track>> {
        Self::drain(self.all_tracks_paged().await?).await
    }

    async fn all_tracks_paged(&self) -> Result<Pages<Track>> {
        Ok(self.paged(
            self.section("/all"),
            vec![("type", TRACKS.to_owned())],
            Self::track,
        ))
    }

    async fn set_track_saved(&self, track_id: &str, saved: bool) -> Result<()> {
        self.change_saved(track_id, saved)
            .await
            .with_context(|| format!("cannot change the rating of {track_id}"))
    }

    async fn track(&self, track_id: &str) -> Result<Track> {
        let item = self
            .metadata(track_id)
            .await
            .with_context(|| format!("cannot load the song {track_id}"))?;
        Ok(self.track(item))
    }

    /// Plex lists no one on a track beyond its artists, so the song page credits them alone.
    async fn credits(&self, _track_id: &str) -> Result<Vec<music::Credit>> {
        Ok(Vec::new())
    }

    /// Tells the server where the listener is in the track, which is what shows it as playing on
    /// the server's dashboard. Plex counts the listen itself through `played`.
    async fn report(&self, track_id: &str, report: Report, position: Duration) -> Result<()> {
        let state = match report {
            Report::Playing | Report::Progress => "playing",
            Report::Paused => "paused",
            Report::Stopped => "stopped",
        };
        let key = format!("/library/metadata/{track_id}");
        let time = u64::try_from(position.as_millis())
            .unwrap_or(u64::MAX)
            .to_string();
        let duration = self.length_of(track_id).await.to_string();
        self.request(
            Method::GET,
            "/:/timeline",
            &[
                ("ratingKey", track_id),
                ("key", key.as_str()),
                ("identifier", IDENTIFIER),
                ("state", state),
                ("time", time.as_str()),
                ("duration", duration.as_str()),
            ],
        )
        .await
        .with_context(|| format!("cannot report {track_id} as {state}"))?;
        Ok(())
    }

    /// Counts a play. Plex stamps it with the moment it hears of it, so when the listen began is
    /// not sent.
    async fn played(&self, track_id: &str, _at: SystemTime) -> Result<()> {
        self.request(
            Method::GET,
            "/:/scrobble",
            &[("key", track_id), ("identifier", IDENTIFIER)],
        )
        .await
        .with_context(|| format!("cannot record a play of {track_id}"))?;
        Ok(())
    }

    async fn recently_played(&self) -> Result<Vec<Track>> {
        Ok(self
            .ordered(TRACKS, "lastViewedAt:desc", "50")
            .await
            .context("cannot load the recently played songs")?
            .into_iter()
            .filter(|item| item.last_viewed_at.is_some())
            .map(|item| self.track(item))
            .collect())
    }

    async fn playlists(&self) -> Result<Vec<Playlist>> {
        Ok(self
            .items("/playlists", &[("playlistType", "audio")])
            .await
            .context("cannot load the playlists")?
            .into_iter()
            .map(|item| self.playlist_card(item))
            .collect())
    }

    /// Plex has no empty playlist to make: a playlist is born with a track in it. One track of
    /// the library starts it, and is taken out again at once.
    async fn create_playlist(&self, name: &str) -> Result<String> {
        let seed = self
            .random_tracks("1")
            .await
            .context("cannot start the playlist")?
            .into_iter()
            .next()
            .and_then(|track| track.provider_id().map(str::to_owned))
            .context("the library has no song to start a playlist with")?;
        let uri = self.uri_of(&[seed.as_str()]);
        let created: Envelope = self
            .request(
                Method::POST,
                "/playlists",
                &[
                    ("type", "audio"),
                    ("title", name),
                    ("smart", "0"),
                    ("uri", &uri),
                ],
            )
            .await
            .context("cannot create the playlist")?
            .json_within()
            .await
            .context("cannot read the new playlist")?;
        let id = created
            .container
            .metadata
            .into_iter()
            .next()
            .map(|item| item.rating_key)
            .context("plex did not say which playlist it made")?;
        self.request(Method::DELETE, &format!("/playlists/{id}/items"), &[])
            .await
            .context("cannot empty the new playlist")?;
        Ok(id)
    }

    async fn rename_playlist(&self, playlist_id: &str, name: &str) -> Result<()> {
        self.request(
            Method::PUT,
            &format!("/playlists/{}", escape::component(playlist_id)),
            &[("title", name)],
        )
        .await
        .context("cannot rename the playlist")?;
        Ok(())
    }

    async fn delete_playlist(&self, playlist_id: &str) -> Result<()> {
        self.request(
            Method::DELETE,
            &format!("/playlists/{}", escape::component(playlist_id)),
            &[],
        )
        .await
        .context("cannot delete the playlist")?;
        Ok(())
    }

    async fn remove_playlist_from_library(&self, _playlist_id: &str) -> Result<()> {
        Ok(())
    }

    async fn add_playlist_to_library(&self, _playlist_id: &str) -> Result<()> {
        Ok(())
    }

    async fn add_track_to_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        let uri = self.uri_of(&[track_id]);
        self.request(
            Method::PUT,
            &format!("/playlists/{}/items", escape::component(playlist_id)),
            &[("uri", &uri)],
        )
        .await
        .context("cannot add the track to the playlist")?;
        Ok(())
    }

    async fn remove_track_from_playlist(&self, playlist_id: &str, track_id: &str) -> Result<()> {
        let items = self
            .listing(
                &format!("/playlists/{}/items", escape::component(playlist_id)),
                &[],
            )
            .await
            .context("cannot load the playlist")?;
        let entry = items
            .iter()
            .find(|item| item.rating_key == track_id)
            .and_then(|item| item.playlist_item_id)
            .context("track is not in the playlist")?;
        self.request(
            Method::DELETE,
            &format!(
                "/playlists/{}/items/{entry}",
                escape::component(playlist_id)
            ),
            &[],
        )
        .await
        .context("cannot remove the track from the playlist")?;
        Ok(())
    }

    async fn saved_albums(&self) -> Result<Vec<Album>> {
        let query = Self::rated(ALBUMS);
        Ok(self
            .listing(&self.section("/all"), &query)
            .await
            .context("cannot load the favorite albums")?
            .into_iter()
            .map(|item| self.album(item))
            .collect())
    }

    async fn all_albums(&self) -> Result<Vec<Album>> {
        Self::drain(self.all_albums_paged().await?).await
    }

    async fn all_albums_paged(&self) -> Result<Pages<Album>> {
        Ok(self.paged(
            self.section("/all"),
            vec![("type", ALBUMS.to_owned())],
            Self::album,
        ))
    }

    async fn set_album_saved(&self, album_id: &str, saved: bool) -> Result<()> {
        self.change_saved(album_id, saved)
            .await
            .with_context(|| format!("cannot change the rating of album {album_id}"))
    }

    async fn saved_artists(&self) -> Result<Vec<SavedArtist>> {
        let query = Self::rated(ARTISTS);
        Ok(self
            .listing(&self.section("/all"), &query)
            .await
            .context("cannot load the favorite artists")?
            .into_iter()
            .map(|item| self.artist_card(item))
            .collect())
    }

    async fn all_artists(&self) -> Result<Vec<SavedArtist>> {
        Self::drain(self.all_artists_paged().await?).await
    }

    async fn all_artists_paged(&self) -> Result<Pages<SavedArtist>> {
        Ok(self.paged(
            self.section("/all"),
            vec![("type", ARTISTS.to_owned())],
            Self::artist_card,
        ))
    }

    async fn set_artist_saved(&self, artist_id: &str, saved: bool) -> Result<()> {
        self.change_saved(artist_id, saved)
            .await
            .with_context(|| format!("cannot change the rating of artist {artist_id}"))
    }

    async fn album(&self, album_id: &str) -> Result<AlbumDetail> {
        let (item, tracks) = tokio::join!(self.metadata(album_id), self.album_items(album_id));
        let item = item.with_context(|| format!("cannot load the album {album_id}"))?;
        let tracks = tracks.with_context(|| format!("cannot load the tracks of {album_id}"))?;
        let mut album = self.album(item);
        if album.track_count == 0 {
            album.track_count = tracks.len() as u32;
        }
        Ok(AlbumDetail {
            album,
            tracks,
            release_at: None,
        })
    }

    async fn album_tracks(&self, album_id: &str) -> Result<Vec<Track>> {
        self.album_items(album_id).await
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
            log::warn!("plex: cannot read more from this artist: {error:#}");
        }
        if let Err(error) = &similar {
            log::debug!("plex: no similar artists: {error:#}");
        }
        let (versions, also_like) = more_by.unwrap_or_default();
        Ok(AlbumCatalogue {
            versions,
            also_like,
            similar: similar.unwrap_or_default(),
        })
    }

    async fn playlist(&self, playlist_id: &str) -> Result<PlaylistDetail> {
        let id = escape::component(playlist_id);
        let item_path = format!("/playlists/{id}");
        let entries_path = format!("/playlists/{id}/items");
        let (item, entries) = tokio::join!(self.one(&item_path), self.listing(&entries_path, &[]));
        let item = item.with_context(|| format!("cannot load the playlist {playlist_id}"))?;
        let tracks: Vec<Track> = entries
            .with_context(|| format!("cannot load the tracks of {playlist_id}"))?
            .into_iter()
            .map(|item| self.track(item))
            .collect();
        let mut playlist = self.playlist_card(item);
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

    async fn playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>> {
        Ok(self.playlist(playlist_id).await?.tracks)
    }

    async fn playlist_covers(&self, playlist_id: &str, wanted: usize) -> Result<Vec<String>> {
        let tracks = self.playlist_tracks(playlist_id).await?;
        Ok(distinct_covers(&tracks, wanted))
    }

    async fn search(&self, query: &str) -> Result<Vec<Track>> {
        Ok(self
            .items(
                &self.section("/search"),
                &[
                    ("type", TRACKS),
                    ("query", query),
                    ("X-Plex-Container-Start", "0"),
                    ("X-Plex-Container-Size", "50"),
                ],
            )
            .await
            .context("cannot search")?
            .into_iter()
            .map(|item| self.track(item))
            .collect())
    }

    async fn search_artists(&self, query: &str) -> Result<Vec<SavedArtist>> {
        Ok(self
            .items(
                &self.section("/search"),
                &[
                    ("type", ARTISTS),
                    ("query", query),
                    ("X-Plex-Container-Start", "0"),
                    ("X-Plex-Container-Size", "30"),
                ],
            )
            .await
            .context("cannot search artists")?
            .into_iter()
            .map(|item| self.artist_card(item))
            .collect())
    }

    async fn search_albums(&self, query: &str) -> Result<Vec<Album>> {
        Ok(self
            .items(
                &self.section("/search"),
                &[
                    ("type", ALBUMS),
                    ("query", query),
                    ("X-Plex-Container-Start", "0"),
                    ("X-Plex-Container-Size", "30"),
                ],
            )
            .await
            .context("cannot search albums")?
            .into_iter()
            .map(|item| self.album(item))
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
        let (recent, added, released, random) = tokio::join!(
            self.ordered(TRACKS, "lastViewedAt:desc", HOME_SONGS),
            self.ordered(ALBUMS, "addedAt:desc", HOME_ALBUMS),
            self.ordered(ALBUMS, "originallyAvailableAt:desc", HOME_ALBUMS),
            self.random_tracks(HOME_SONGS),
        );
        let listen_again: Vec<GenreItem> = recent
            .unwrap_or_default()
            .into_iter()
            .filter(|item| item.last_viewed_at.is_some())
            .take(10)
            .map(|item| GenreItem::Track(self.track(item)))
            .collect();
        let played = self
            .ordered(ALBUMS, "lastViewedAt:desc", HOME_ALBUMS)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|item| item.last_viewed_at.is_some())
            .map(|item| GenreItem::Album(self.album(item)))
            .collect::<Vec<_>>();
        let albums = |items: Result<Vec<Item>>| -> Vec<GenreItem> {
            items
                .unwrap_or_default()
                .into_iter()
                .map(|item| GenreItem::Album(self.album(item)))
                .collect()
        };
        let (added, released) = (albums(added), albums(released));

        let mut sections = Vec::new();
        if !released.is_empty() {
            sections.push(GenreSection {
                title: "home-newest-releases".to_owned(),
                items: released,
                more: None,
            });
        }
        if !added.is_empty() {
            sections.push(GenreSection {
                title: "home-recently-added".to_owned(),
                items: added,
                more: None,
            });
        }
        if !played.is_empty() {
            sections.push(GenreSection {
                title: "home-recently-played".to_owned(),
                items: played,
                more: None,
            });
        }
        let random = random.unwrap_or_default();
        Ok(HomeFeed {
            listen_again,
            quick_picks: Some(random.into_iter().take(15).collect()),
            sections,
        })
    }

    async fn genres(&self) -> Result<Vec<Genre>> {
        let genres = self
            .container(&self.section("/genre"), &[("type", ALBUMS)])
            .await
            .context("cannot load the genres")?;
        Ok(genres
            .directory
            .into_iter()
            .map(|genre| {
                let mut name = genre.title;
                fitted::name(&mut name);
                Genre {
                    id: ItemId::provider(genre.key),
                    name,
                    cover: None,
                }
            })
            .collect())
    }

    async fn genre(&self, genre_id: &str) -> Result<GenreDetail> {
        let name = self
            .genres()
            .await
            .ok()
            .and_then(|genres| {
                genres
                    .into_iter()
                    .find(|genre| genre.id.as_str() == genre_id)
            })
            .map_or_else(|| genre_id.to_owned(), |genre| genre.name);
        let albums = self
            .items(
                &self.section("/all"),
                &[
                    ("type", ALBUMS),
                    ("genre", genre_id),
                    ("X-Plex-Container-Start", "0"),
                    ("X-Plex-Container-Size", "50"),
                ],
            )
            .await
            .with_context(|| format!("cannot load the genre {genre_id}"))?;
        let items: Vec<GenreItem> = albums
            .into_iter()
            .map(|item| GenreItem::Album(self.album(item)))
            .collect();
        Ok(GenreDetail {
            featured: Vec::new(),
            sections: match items.is_empty() {
                true => Vec::new(),
                false => vec![GenreSection {
                    title: name.clone(),
                    items,
                    more: None,
                }],
            },
            name,
        })
    }
}

#[async_trait]
impl Radio for PlexClient {
    /// The tracks that sound like `track_id`. A server with Plex Pass that has analysed the
    /// library answers that itself. Without it the station mixes the track's artist with related
    /// artists from the library, and random tracks fill what is still missing.
    async fn track_radio(
        &self,
        track_id: &str,
        _from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        let nearest = self
            .items(
                &format!("/library/metadata/{}/nearest", escape::component(track_id)),
                &[("limit", RADIO_COUNT)],
            )
            .await;
        if let Ok(items) = nearest
            && !items.is_empty()
        {
            return Ok((
                items.into_iter().map(|item| self.track(item)).collect(),
                None,
            ));
        }
        let picked = self.kin_tracks(track_id).await.unwrap_or_else(|error| {
            log::info!("plex: cannot mix a station for {track_id}: {error:#}");
            Vec::new()
        });
        let seen = HashSet::from([track_id.to_owned()]);
        Ok((self.filled(picked, seen).await?, None))
    }
}

#[async_trait]
impl CollectionRadio for PlexClient {
    fn seeds(&self) -> &'static [RadioSeed] {
        &[RadioSeed::Artist]
    }

    /// The artist's station, which mixes the artist with related artists the way a track's
    /// station does without Plex Pass. Plex keeps none for an album or a playlist, so theirs is
    /// blended, and an artist with no related tracks at all is blended too.
    async fn collection_radio(
        &self,
        _seed: RadioSeed,
        id: &str,
        _from: Option<&str>,
    ) -> Result<(Vec<Track>, Option<String>)> {
        let picked = self.artist_kin(id).await?;
        if picked.is_empty() {
            return Ok((Vec::new(), None));
        }
        Ok((self.filled(picked, HashSet::new()).await?, None))
    }
}

#[async_trait]
impl PlaylistOrder for PlexClient {
    /// Moves one entry at a time with Plex's move call, which puts an entry after the one it
    /// names, or first when it names none.
    async fn reorder_playlist(
        &self,
        playlist_id: &str,
        seen: &[String],
        wanted: &[String],
    ) -> Result<()> {
        let id = escape::component(playlist_id);
        let items = self
            .listing(&format!("/playlists/{id}/items"), &[])
            .await
            .context("cannot load the playlist")?;
        let listed: Vec<Option<&str>> = items
            .iter()
            .map(|item| Some(item.rating_key.as_str()))
            .collect();
        music::order::confirm(&listed, seen)?;
        let mut entries: Vec<i64> = items
            .iter()
            .map(|item| {
                item.playlist_item_id
                    .context("the playlist names no entry to move")
            })
            .collect::<Result<_>>()?;
        for (from, to) in music::order::moves(seen, wanted)? {
            music::order::move_item(&mut entries, from, to);
            let after = to.checked_sub(1).map(|before| entries[before].to_string());
            let query: Vec<(&str, &str)> = after
                .iter()
                .map(|after| ("after", after.as_str()))
                .collect();
            self.request(
                Method::PUT,
                &format!("/playlists/{id}/items/{}/move", entries[to]),
                &query,
            )
            .await
            .context("cannot move the track")?;
        }
        Ok(())
    }
}

#[async_trait]
impl SmartPlaylists for PlexClient {
    /// Reads a smart playlist's rules from the filter url Plex keeps in its `content`. A
    /// playlist filled by hand has none, and Plex cannot give it any.
    async fn smart_playlist(&self, playlist_id: &str) -> Result<SmartPlaylist> {
        let item = self
            .one(&format!("/playlists/{}", escape::component(playlist_id)))
            .await
            .with_context(|| format!("cannot load the playlist {playlist_id}"))?;
        let (path, mut rules) = item
            .content
            .as_deref()
            .map(smart::read)
            .transpose()?
            .flatten()
            .context("plex fills this playlist by hand, so it has no rules")?;
        self.name_tags(&path, &mut rules).await;
        Ok(SmartPlaylist {
            id: item.rating_key,
            name: item.title,
            comment: item.summary.unwrap_or_default(),
            public: false,
            owner: self.inner.stored.user.name.clone(),
            owned: true,
            rules: Some(rules),
            synced: false,
            track_count: item.leaf_count.unwrap_or(0),
        })
    }

    /// Makes a smart playlist over the signed-in music library.
    async fn create_smart_playlist(&self, name: &str, rules: &SmartRules) -> Result<String> {
        let uri = self.filter_uri(&self.section("/all"), rules)?;
        let created: Envelope = self
            .request(
                Method::POST,
                "/playlists",
                &[
                    ("type", "audio"),
                    ("title", name),
                    ("smart", "1"),
                    ("uri", &uri),
                ],
            )
            .await
            .context("cannot create the smart playlist")?
            .json_within()
            .await
            .context("cannot read the new smart playlist")?;
        created
            .container
            .metadata
            .into_iter()
            .next()
            .map(|item| item.rating_key)
            .context("plex did not say which playlist it made")
    }

    /// Writes new rules over the library the playlist already filters, and a new name or
    /// description. Plex has no public playlists, so a visibility change is dropped.
    async fn update_smart_playlist(
        &self,
        playlist_id: &str,
        update: SmartPlaylistUpdate,
    ) -> Result<SmartPlaylist> {
        anyhow::ensure!(!update.is_empty(), "the edit changes nothing");
        let path = format!("/playlists/{}", escape::component(playlist_id));
        if let Some(rules) = &update.rules {
            let item = self
                .one(&path)
                .await
                .with_context(|| format!("cannot load the playlist {playlist_id}"))?;
            let (library, _) = item
                .content
                .as_deref()
                .map(smart::read)
                .transpose()?
                .flatten()
                .context("plex cannot give rules to a playlist filled by hand")?;
            let uri = self.filter_uri(&library, rules)?;
            self.request(Method::PUT, &format!("{path}/items"), &[("uri", &uri)])
                .await
                .context("cannot save the rules")?;
        }
        let mut details = Vec::new();
        if let Some(name) = &update.name {
            details.push(("title", name.as_str()));
        }
        if let Some(comment) = &update.comment {
            details.push(("summary", comment.as_str()));
        }
        if !details.is_empty() {
            self.request(Method::PUT, &path, &details)
                .await
                .context("cannot rename the playlist")?;
        }
        self.smart_playlist(playlist_id).await
    }

    fn vocabulary(&self) -> RuleVocabulary {
        smart::VOCABULARY
    }
}

impl PlexClient {
    /// The address a smart playlist is made from: `library`, such as
    /// `/library/sections/1/all`, filtered by `rules`.
    fn filter_uri(&self, library: &str, rules: &SmartRules) -> Result<String> {
        Ok(format!(
            "server://{}/{IDENTIFIER}{library}?{}",
            self.inner.stored.server.id,
            smart::query(rules)?
        ))
    }

    /// Swaps the ids a tag rule names for the tags' names, since a filter made elsewhere may
    /// name a genre by its id and the listener knows it by name. Plex takes either back. An
    /// id with no name in the listing stays as it is.
    async fn name_tags(&self, library: &str, rules: &mut SmartRules) {
        fn walk(rules: &mut [Rule], visit: &mut dyn FnMut(&mut music::Condition)) {
            for rule in rules {
                match rule {
                    Rule::All(inner) | Rule::Any(inner) => walk(inner, visit),
                    Rule::Condition(condition) => visit(condition),
                    Rule::Unknown(_) => {}
                }
            }
        }
        let numbered = |condition: &music::Condition| match &condition.value {
            music::Operand::Text(text) => {
                !text.is_empty() && text.split(',').all(|id| id.parse::<u64>().is_ok())
            }
            _ => false,
        };
        let mut listings = Vec::new();
        walk(rules.group.rules_mut(), &mut |condition| {
            if let Some(listing) = smart::tag_listing(&condition.field)
                && numbered(condition)
                && !listings.contains(&listing)
            {
                listings.push(listing);
            }
        });
        let section = library.strip_suffix("/all").unwrap_or(library);
        let mut names = HashMap::new();
        for listing in listings {
            match self
                .container(&format!("{section}/{listing}"), &[("type", ALBUMS)])
                .await
            {
                Ok(found) => names.extend(
                    found
                        .directory
                        .into_iter()
                        // Plex reads a comma in a filter as "or", so a name holding one
                        // keeps its id.
                        .filter(|tag| !tag.title.contains(','))
                        .map(|tag| ((listing, tag.key), tag.title)),
                ),
                Err(error) => log::warn!("plex: cannot name the {listing} tags: {error:#}"),
            }
        }
        walk(rules.group.rules_mut(), &mut |condition| {
            let Some(listing) = smart::tag_listing(&condition.field) else {
                return;
            };
            if !numbered(condition) {
                return;
            }
            if let music::Operand::Text(text) = &mut condition.value {
                *text = text
                    .split(',')
                    .map(|id| {
                        names
                            .get(&(listing, id.to_owned()))
                            .cloned()
                            .unwrap_or_else(|| id.to_owned())
                    })
                    .collect::<Vec<_>>()
                    .join(",");
            }
        });
    }
}

/// The kind of an album. Plex tells an EP or a single by the format and a compilation by the
/// subformat, and says neither of an album nobody gave a kind.
fn release_type(item: &Item) -> ReleaseType {
    let kinds = item.format.iter().chain(&item.subformat);
    ReleaseType::from_musicbrainz(kinds.map(|kind| kind.tag.as_str()), false)
}

/// The length, loudness, file and label of a track, from what the server says about it.
fn details_of(item: &Item) -> Details {
    let part = item.media.iter().flat_map(|media| &media.part).next();
    let audio = part
        .into_iter()
        .flat_map(|part| &part.stream)
        .find(|stream| stream.stream_type == Some(AUDIO_STREAM));
    let artist = item
        .original_title
        .as_deref()
        .or(item.grandparent_title.as_deref())
        .map(str::trim)
        .filter(|artist| !artist.is_empty());
    let label = match artist {
        Some(artist) => format!("{artist} - {}", item.title.trim()),
        None => item.title.trim().to_owned(),
    };
    Details {
        duration: item.duration.map(Duration::from_millis),
        loudness: audio.and_then(loudness_of),
        part: part
            .map(|part| part.key.clone())
            .filter(|key| !key.is_empty()),
        label: Some(label),
    }
}

/// The loudness Plex measured for a stream. It is LUFS when the server has analysed it, and a
/// ReplayGain from the file's tags when it has only read those, the track's before the album's.
fn loudness_of(stream: &Stream) -> Option<Loudness> {
    if let Some(lufs) = stream.loudness {
        return Some(Loudness {
            lufs,
            peak: stream.peak.filter(|peak| *peak > 0.0),
        });
    }
    let (gain, peak) = match stream.gain {
        Some(track) => (track, stream.peak),
        None => (stream.album_gain?, stream.album_peak),
    };
    Some(Loudness::replay_gain(gain, peak))
}

/// The ids of `tags` joined by commas, which a filter reads as any one of them.
fn tag_ids(tags: &[Tag]) -> String {
    tags.iter()
        .filter_map(|tag| tag.id)
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// Puts one of `own` after every two of `related`, then whatever is left of either.
fn interleave(own: Vec<Item>, related: Vec<Item>) -> Vec<Item> {
    let mut own = own.into_iter();
    let mut related = related.into_iter();
    let mut mixed = Vec::new();
    loop {
        let round: Vec<Item> = related
            .next()
            .into_iter()
            .chain(related.next())
            .chain(own.next())
            .collect();
        if round.is_empty() {
            return mixed;
        }
        mixed.extend(round);
    }
}

/// Chooses a smaller square size that still covers `edge` for a transcode URL built by `image`.
/// Returns `None` if the URL has no supported size or cannot shrink.
pub fn thumbnail_at(url: &str, edge: u32) -> Option<String> {
    let (server, query) = url.split_once(TRANSCODE)?;
    let (width, rest) = query.split_once("&height=")?;
    let (height, rest) = rest.split_once(FILLED)?;
    if width != height {
        return None;
    }
    let side = music::cover::thumbnail_side(edge, width.parse().ok()?)?;
    Some(format!(
        "{server}{TRANSCODE}{side}&height={side}{FILLED}{rest}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_albums_kind_comes_from_its_format_and_its_subformat() {
        let kind = |format: &str, subformat: &str| {
            let item = serde_json::json!({
                "ratingKey": "50",
                "title": "MTV Unplugged in New York",
                "leafCount": 14,
                "Format": [{ "id": 52, "filter": "format=52", "tag": format }],
                "Subformat": [{ "id": 53, "filter": "subformat=53", "tag": subformat }],
            });
            release_type(&serde_json::from_value(item).unwrap())
        };
        assert_eq!(kind("Album", "Live"), ReleaseType::Album);
        assert_eq!(kind("Album", "Compilation"), ReleaseType::Compilation);
        assert_eq!(kind("EP", "Live"), ReleaseType::Ep);
        assert_eq!(release_type(&Item::default()), ReleaseType::Album);
    }
}
