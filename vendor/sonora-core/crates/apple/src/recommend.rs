//! What an artist or an album page fills in behind its own rows, from the views the web player
//! reads its own rails off: every album of an artist with its appears-on view, and the other
//! versions and related albums of an album with more from the same artist and its neighbours beside
//! them. A view that comes back empty leaves its rail off the page rather than failing it.

use std::collections::HashSet;
use std::pin::pin;

use anyhow::{Context as _, Result};
use futures::{StreamExt as _, TryStreamExt as _, stream};
use jiff::civil::Date;
use music::{
    Album, AlbumCatalogue, AlbumDetail, ArtistCatalogue, ItemId, MusicApi as _, ReleaseDate,
    SUGGESTIONS, SavedArtist, Track, editions, escape,
};

use crate::client::{ALBUM_ARTISTS, AppleClient, Missing};
use crate::wire;

/// How many similar artists lend their releases to a thin rail, and how many releases each
/// lends.
const SIMILAR_ARTISTS: usize = 6;
const SIMILAR_RELEASES: usize = 2;

/// The most albums one request may ask for, which is all Apple allows, and how many such pages
/// a discography may take.
const ALBUM_PAGE: usize = 100;
const ALBUM_PAGES: usize = 10;

/// The page size for Apple's ranked artist songs, and how many such pages one artist may take. The
/// longest ranking seen holds some thirteen thousand songs.
const SONG_PAGE: usize = 100;
const SONG_PAGES: usize = 200;

/// How many releases one request may ask for together with their songs, and how many such pages an
/// artist may take. Apple gives up on an answer after about four seconds, which a hundred classical
/// releases take. Composers alone have more than two thousand releases, and the most popular ones
/// come first.
const RELEASE_PAGE: usize = 50;
const RELEASE_PAGES: usize = 40;

/// The page size for the tracks of one album. Apple sends as many along with the album itself.
const TRACK_PAGE: usize = 300;
const TRACK_PAGES: usize = 20;

/// What the order of an artist's songs takes from their releases.
const RELEASE_FIELDS: &str = "contentRating,isCompilation,isSingle,name,releaseDate,trackCount";

/// How many requests of one listing are in flight at once.
const AT_ONCE: usize = 4;

/// Asks for a song with the names of its artists and nothing else around it. Apple otherwise sends
/// every album of every one of them, which makes an answer five times as long.
const SONG_ARTISTS: (&str, &str) = ("include[songs]", "artists");
const ARTIST_NAMES: (&str, &str) = ("fields[artists]", "name");
const ASKED_ONLY: (&str, &str) = ("omit[resource]", "autos");

/// A release with its songs, as far as an artist's list of songs needs it.
struct Release {
    album: Album,
    songs: Vec<Track>,
    /// How many tracks came along with the release when Apple keeps more of them back.
    cut_at: Option<usize>,
}

/// What the views of an album's own page say.
#[derive(Default)]
struct Neighbours {
    /// The album itself, when the catalog has it.
    page: Option<Album>,
    /// The other editions Apple groups with the album. It knows more than the names tell, such as
    /// an anthology or a live set under a name of its own, but leaves out remixes of a single.
    versions: Vec<Album>,
    related: Vec<Album>,
}

/// What an album page takes from its artist. Any list may hold the page's own album.
#[derive(Default)]
struct Releases {
    /// The releases Apple puts on the artist page, one edition of each album, often a deluxe one.
    shown: Vec<Album>,
    /// The artist's releases in every edition, the most popular first.
    listing: Vec<Album>,
    similar: Vec<SavedArtist>,
}

/// Every album of one artist, newest first, and its appears-on view, once a library id has been
/// turned into the catalog's. Uploaded albums from the user's library are merged into the
/// discography. The artist page itself holds only the first ten releases of each view and one
/// edition of each album. A discography that cannot be read leaves those on the page.
pub(crate) async fn artist_catalogue(
    client: &AppleClient,
    artist_id: &str,
) -> Result<ArtistCatalogue> {
    let catalog_id = match AppleClient::is_mine(artist_id) {
        true => {
            let Ok(catalog_id) = client.catalog_artist(artist_id).await else {
                return Ok(ArtistCatalogue::default());
            };
            catalog_id
        }
        false => client.catalog_artist(artist_id).await?,
    };
    let path = client.catalog(&format!("/artists/{}", escape::component(&catalog_id)));
    let releases = format!("{path}/albums");
    let (answered, albums, uploaded) = tokio::join!(
        client.get(&path, &[("views", "appears-on-albums"), ALBUM_ARTISTS]),
        album_pages(client, &releases, None),
        client.uploaded_albums(),
    );
    let body = answered?;
    let answered: wire::Answer = wire::answer(&body);
    let found = answered
        .data
        .first()
        .context("apple music has no such artist")?;
    let artist_name = found
        .attributes
        .as_ref()
        .and_then(|attributes| attributes.name.as_str())
        .unwrap_or_default();
    let albums = match albums {
        Ok((albums, _)) => albums,
        Err(error) => {
            log::warn!("apple: cannot read the discography of {catalog_id}: {error:#}");
            Vec::new()
        }
    };
    let uploaded = uploaded
        .into_iter()
        .filter(|album| released_by(album, &catalog_id, artist_name))
        .collect();
    let albums = wire::merge_albums(albums, uploaded);
    Ok(ArtistCatalogue {
        albums,
        appears_on: wire::view(found, "appears-on-albums")
            .iter()
            .filter_map(wire::album)
            .take(SUGGESTIONS)
            .collect(),
        ..Default::default()
    })
}

/// Reads the artist's releases for the feed, without the artist page's rails. Appearances are
/// read only when `appearances` asks for them. A library artist with no catalog page has none.
pub(crate) async fn artist_releases(
    client: &AppleClient,
    artist_id: &str,
    since: Date,
    appearances: bool,
) -> Result<(ArtistCatalogue, bool)> {
    let artist_id = match AppleClient::is_mine(artist_id) {
        true => match client.catalog_copy("artists", artist_id).await? {
            Some(catalog_id) => catalog_id,
            None => return Ok((ArtistCatalogue::default(), false)),
        },
        false => artist_id.to_owned(),
    };
    let path = client.catalog(&format!("/artists/{}", escape::component(&artist_id)));
    let releases = format!("{path}/albums");
    let guest = format!("{path}/view/appears-on-albums");
    let ((albums, older_albums), (appears_on, older_appearances)) =
        tokio::try_join!(album_pages(client, &releases, Some(since)), async {
            match appearances {
                true => album_pages(client, &guest, Some(since)).await,
                false => Ok((Vec::new(), false)),
            }
        },)?;
    Ok((
        ArtistCatalogue {
            albums,
            appears_on,
            ..Default::default()
        },
        older_albums || older_appearances,
    ))
}

/// Whether an uploaded album is by a catalog artist, going by the name when it has no catalog id.
fn released_by(album: &Album, catalog_id: &str, name: &str) -> bool {
    let mut artists = album.artist_refs.iter();
    artists.any(|artist| artist.id.as_ref().map(ItemId::as_str) == Some(catalog_id))
        || album.artists.eq_ignore_ascii_case(name)
}

/// Apple's ranked songs of an artist. A later page failure leaves the songs already read available
/// for playback. An artist who is in the library alone has the songs of their library albums.
pub(crate) async fn artist_tracks(client: &AppleClient, artist_id: &str) -> Result<Vec<Track>> {
    let Some(artist_id) = in_catalog(client, artist_id).await? else {
        return library_tracks(client, artist_id).await;
    };
    let (tracks, read) = ranked_tracks(client, &artist_id).await;
    match read {
        Err(error) if tracks.is_empty() => return Err(error),
        Err(error) => log::warn!("apple: cannot read more songs of {artist_id}: {error:#}"),
        Ok(()) => {}
    }
    Ok(music::artist_songs(tracks, &artist_id))
}

/// The songs of an artist's releases and of the listener's uploads by them, with the ones Apple ranks
/// among their songs and no release holds. An artist who is in the library alone has the songs of
/// their library albums. The caller keeps the answer as complete, so a catalog part
/// that cannot be read fails the whole list. Uploads that cannot be read are only left out, since
/// not every account has a cloud library to ask.
pub(crate) async fn all_artist_tracks(client: &AppleClient, artist_id: &str) -> Result<Vec<Track>> {
    let Some(artist_id) = in_catalog(client, artist_id).await? else {
        return library_tracks(client, artist_id).await;
    };
    let ((mut tracks, ranked), releases, uploads) = tokio::join!(
        ranked_tracks(client, &artist_id),
        releases(client, &artist_id),
        uploads(client, &artist_id),
    );
    let mut releases = releases?;
    releases.extend(uploads.unwrap_or_else(|error| {
        log::warn!("apple: cannot read the uploads of {artist_id}: {error:#}");
        Vec::new()
    }));
    match ranked {
        Err(error) if error.is::<Missing>() && !releases.is_empty() => {}
        ranked => ranked?,
    }
    let mut albums = Vec::with_capacity(releases.len());
    for release in releases {
        albums.push(release.album);
        tracks.extend(release.songs);
    }
    Ok(music::discography(
        music::credited(tracks, &artist_id),
        &albums,
    ))
}

/// The catalog id of an artist, or nothing for one the listener has in the library alone.
async fn in_catalog(client: &AppleClient, artist_id: &str) -> Result<Option<String>> {
    match AppleClient::is_mine(artist_id) {
        true => client.catalog_copy("artists", artist_id).await,
        false => Ok(Some(artist_id.to_owned())),
    }
}

/// The songs Apple ranks for a catalog artist, and whether all of them could be read.
async fn ranked_tracks(client: &AppleClient, artist_id: &str) -> (Vec<Track>, Result<()>) {
    let path = client.catalog(&format!(
        "/artists/{}/view/top-songs",
        escape::component(artist_id)
    ));
    let query = [
        ("include[songs]", "artists,albums"),
        ("fields[albums]", "name"),
        ARTIST_NAMES,
        ASKED_ONLY,
    ];
    let song = |row: &wire::Resource<'_>| wire::song(row, client.root_genre());
    let (tracks, read) = paged(client, &path, &query, 0, (SONG_PAGE, SONG_PAGES), song).await;
    (tracks, read.context("cannot read the artist's top songs"))
}

/// Every release of a catalog artist with its songs. Apple sends the songs along with the releases,
/// and only those of a box set take requests of their own.
async fn releases(client: &AppleClient, artist_id: &str) -> Result<Vec<Release>> {
    let path = client.catalog(&format!("/artists/{}/albums", escape::component(artist_id)));
    let query = [
        ("include", "tracks"),
        ("fields[albums]", RELEASE_FIELDS),
        SONG_ARTISTS,
        ARTIST_NAMES,
        ASKED_ONLY,
    ];
    let pages = (RELEASE_PAGE, RELEASE_PAGES);
    let release = |row: &wire::Resource<'_>| release(row, client.root_genre());
    let (releases, read) = paged(client, &path, &query, 0, pages, release).await;
    match read {
        Err(error) if error.is::<Missing>() => {}
        read => read.context("cannot read the songs of the artist's albums")?,
    }
    stream::iter(releases)
        .map(|release| finished(client, release))
        .buffered(AT_ONCE)
        .try_collect()
        .await
}

/// One row of an artist's albums with the songs that came along.
fn release(row: &wire::Resource<'_>, root: &str) -> Option<Release> {
    let tracks = &row.relationships.tracks;
    // a release Apple tells nothing else about still has its songs
    let id = ItemId::provider(row.id.as_str()?);
    let album = wire::album(row).unwrap_or_else(|| Album {
        id,
        ..Album::default()
    });
    let mut songs: Vec<Track> = tracks
        .rows()
        .iter()
        .filter_map(|row| album_song(row, root))
        .collect();
    file(&mut songs, &album.id);
    Some(Release {
        album,
        songs,
        cut_at: tracks.next.is_present().then(|| tracks.rows().len()),
    })
}

/// Reads the songs Apple kept back from a release with more tracks than it sends along.
async fn finished(client: &AppleClient, mut release: Release) -> Result<Release> {
    if let Some(from) = release.cut_at.take() {
        let id = escape::component(release.album.id.as_str());
        let path = client.catalog(&format!("/albums/{id}/tracks"));
        let query = [SONG_ARTISTS, ARTIST_NAMES, ASKED_ONLY];
        let pages = (TRACK_PAGE, TRACK_PAGES);
        let song = |row: &wire::Resource<'_>| album_song(row, client.root_genre());
        let (mut songs, read) = paged(client, &path, &query, from, pages, song).await;
        read.with_context(|| format!("cannot read every song of album {}", release.album.id))?;
        file(&mut songs, &release.album.id);
        release.songs.extend(songs);
    }
    Ok(release)
}

/// One track of a catalog album, unless it is a music video.
fn album_song(row: &wire::Resource<'_>, root: &str) -> Option<Track> {
    match row.kind.as_str() {
        Some("songs") => wire::song(row, root),
        _ => None,
    }
}

/// Files songs under the album they were read from, which the rows themselves do not name.
fn file(songs: &mut [Track], album: &ItemId) {
    for song in songs {
        song.album_id = Some(album.clone());
    }
}

/// The listener's uploaded albums by a catalog artist with their songs. The library files every
/// song of an album under the artist of that album, so its songs are credited to the catalog artist.
async fn uploads(client: &AppleClient, artist_id: &str) -> Result<Vec<Release>> {
    let albums = client.uploaded_albums().await;
    if albums.is_empty() {
        return Ok(Vec::new());
    }
    let name = client.artist_name(artist_id).await?;
    let own = albums
        .into_iter()
        .filter(|album| released_by(album, artist_id, &name));
    stream::iter(own)
        .map(|album| async move {
            let mut songs = client.album_tracks(album.id.as_str()).await?;
            for song in &mut songs {
                credit(song, artist_id);
            }
            file(&mut songs, &album.id);
            Ok(Release {
                album,
                songs,
                cut_at: None,
            })
        })
        .buffered(AT_ONCE)
        .try_collect()
        .await
}

/// Points a song that names its artist by a library id at the artist's catalog page.
fn credit(song: &mut Track, artist_id: &str) {
    let mut artists = song.artist_refs.to_vec();
    for artist in &mut artists {
        if let Some(id) = &mut artist.id
            && AppleClient::is_mine(id.as_str())
        {
            *id = ItemId::provider(artist_id);
        }
    }
    song.artist_refs = artists.into();
}

/// The songs on the library albums of an artist the catalog has no page for. The library files an
/// album under one artist, so all of its songs belong here whoever they credit.
async fn library_tracks(client: &AppleClient, artist_id: &str) -> Result<Vec<Track>> {
    let artist = escape::component(artist_id);
    let path = format!("/me/library/artists/{artist}/albums");
    // the listing leaves out what is on some albums, so each is read by its id
    let id = |row: &wire::Resource<'_>| row.id.as_str().map(str::to_owned);
    let pages = (ALBUM_PAGE, ALBUM_PAGES);
    let (listed, read) = paged(client, &path, &[], 0, pages, id).await;
    read.context("cannot read the artist's library albums")?;
    let details: Vec<AlbumDetail> = stream::iter(listed)
        .map(|id| async move { client.album(&id).await })
        .buffered(AT_ONCE)
        .try_collect()
        .await?;
    let (mut tracks, mut albums) = (Vec::new(), Vec::new());
    for mut detail in details {
        file(&mut detail.tracks, &detail.album.id);
        tracks.extend(detail.tracks);
        albums.push(detail.album);
    }
    Ok(music::discography(tracks, &albums))
}

/// Reads a listing from the row `from` on, `size` rows to a page and at most `most` pages. The rows
/// read before a failure come back beside it, and an empty listing fails with [`Missing`]. The first
/// page goes alone, since most listings end there.
async fn paged<T>(
    client: &AppleClient,
    path: &str,
    query: &[(&str, &str)],
    from: usize,
    (size, most): (usize, usize),
    read: impl Fn(&wire::Resource<'_>) -> Option<T>,
) -> (Vec<T>, Result<()>) {
    let limit = size.to_string();
    let ask = |page: usize| {
        let offset = (from + page * size).to_string();
        let limit = &limit;
        async move {
            let mut query = query.to_vec();
            query.extend([("limit", limit.as_str()), ("offset", offset.as_str())]);
            client.get(path, &query).await
        }
    };
    let first = stream::once(ask(0));
    let rest = stream::iter(1..most).map(ask).buffered(AT_ONCE);
    let mut answers = pin!(first.chain(rest));
    let mut rows = Vec::new();
    while let Some(answered) = answers.next().await {
        let body = match answered {
            Ok(body) => body,
            Err(error) => return (rows, Err(error)),
        };
        let outline = wire::outline(&body);
        rows.extend(outline.read(&read));
        if outline.data.is_empty() || !outline.next.is_present() {
            return (rows, Ok(()));
        }
    }
    log::warn!("apple: {path} goes on after {most} pages of {size}");
    (rows, Ok(()))
}

/// The page's own album with its other versions and related albums. A library album is first looked
/// up in the catalog, since Apple leaves views out on the way from the library, and one that is
/// not in the catalog has nothing.
async fn neighbours(client: &AppleClient, album_id: &str) -> Result<Neighbours> {
    let mut id = album_id.to_owned();
    if AppleClient::is_mine(album_id) {
        let path = format!("/me/library/albums/{}/catalog", escape::component(album_id));
        let body = match client.get(&path, &[]).await {
            Err(error) if error.is::<Missing>() => return Ok(Neighbours::default()),
            answered => answered.context("cannot find the album in the catalog")?,
        };
        let answered: wire::Answer = wire::answer(&body);
        let Some(copy) = answered.data.first().and_then(|found| found.id.as_str()) else {
            return Ok(Neighbours::default());
        };
        id = copy.to_owned();
    }
    let body = client
        .get(
            &client.catalog(&format!("/albums/{}", escape::component(&id))),
            &[("views", "other-versions,related-albums"), ALBUM_ARTISTS],
        )
        .await
        .context("cannot read the related albums")?;
    let answered: wire::Answer = wire::answer(&body);
    let found = answered
        .data
        .first()
        .context("apple music has no such album")?;
    let albums = |view| {
        wire::view(found, view)
            .iter()
            .filter_map(wire::album)
            .collect()
    };
    Ok(Neighbours {
        page: wire::album(found),
        versions: albums("other-versions"),
        related: albums("related-albums"),
    })
}

/// The artist's own releases, with the artists Apple lists as similar beside them. The listing
/// takes a request of its own, made only when `every_edition` asks for it, and stays empty when
/// that request fails.
async fn more_from_artist(
    client: &AppleClient,
    artist_id: &str,
    every_edition: bool,
) -> Result<Releases> {
    let catalog_id = match client.catalog_artist(artist_id).await {
        Ok(id) => id,
        Err(_) if AppleClient::is_mine(artist_id) => {
            return library_more_from_artist(client, artist_id).await;
        }
        Err(error) => return Err(error),
    };
    let path = client.catalog(&format!("/artists/{}", escape::component(&catalog_id)));
    let views = [
        ("views", "full-albums,singles,similar-artists"),
        ALBUM_ARTISTS,
    ];
    let (answered, listing) = tokio::join!(client.get(&path, &views), async {
        match every_edition {
            true => popular_releases(client, &path).await,
            false => Ok(Vec::new()),
        }
    });
    let body = answered.context("cannot read more from this artist")?;
    let answered: wire::Answer = wire::answer(&body);
    let found = answered
        .data
        .first()
        .context("apple music has no such artist")?;
    let shown = wire::view(found, "full-albums")
        .iter()
        .chain(wire::view(found, "singles").iter())
        .filter_map(wire::album)
        .collect();
    let similar = wire::view(found, "similar-artists")
        .iter()
        .filter_map(wire::similar_artist)
        .collect();
    let listing = listing.unwrap_or_else(|error| {
        log::warn!("apple: cannot read every edition by {catalog_id}: {error:#}");
        Vec::new()
    });
    Ok(Releases {
        shown,
        listing,
        similar,
    })
}

/// The first page of every edition of an artist's releases, which Apple sorts by popularity.
/// `artist` is the catalog path of the artist.
async fn popular_releases(client: &AppleClient, artist: &str) -> Result<Vec<Album>> {
    let limit = ALBUM_PAGE.to_string();
    let body = match client
        .get(
            &format!("{artist}/albums"),
            &[("limit", &limit), ALBUM_ARTISTS],
        )
        .await
    {
        Err(error) if error.is::<Missing>() => return Ok(Vec::new()),
        answered => answered?,
    };
    Ok(wire::outline(&body).read(&wire::album))
}

/// The library-only releases of an artist that has no catalog equivalent.
async fn library_more_from_artist(client: &AppleClient, artist_id: &str) -> Result<Releases> {
    let body = match client
        .get(
            &format!(
                "/me/library/artists/{}/albums",
                escape::component(artist_id)
            ),
            &[("include", "catalog,artists"), ALBUM_ARTISTS],
        )
        .await
    {
        Ok(body) => body,
        Err(error) if error.is::<Missing>() => return Ok(Releases::default()),
        Err(error) => {
            return Err(error).context("cannot read library albums from this artist");
        }
    };
    let listing = wire::outline(&body).read(&wire::library_album);
    Ok(Releases {
        shown: listing.clone(),
        listing,
        similar: Vec::new(),
    })
}

/// A few releases by one similar artist, skipping the page's own album.
async fn releases_by(client: &AppleClient, album_id: &str, artist_id: &str) -> Result<Vec<Album>> {
    let body = client
        .get(
            &client.catalog(&format!("/artists/{}", escape::component(artist_id))),
            &[("views", "full-albums,singles"), ALBUM_ARTISTS],
        )
        .await
        .with_context(|| format!("cannot read releases by similar artist {artist_id}"))?;
    let answered: wire::Answer = wire::answer(&body);
    let found = answered
        .data
        .first()
        .with_context(|| format!("apple music has no such artist {artist_id}"))?;
    Ok(wire::view(found, "full-albums")
        .iter()
        .chain(wire::view(found, "singles").iter())
        .filter_map(wire::album)
        .filter(|album| album.id.as_str() != album_id)
        .take(SIMILAR_RELEASES)
        .collect())
}

/// A few releases each from the first similar artists: the cross-artist half of the rail
/// when the related view comes back thin. One artist failing only shortens the rail.
async fn similar_releases(client: &AppleClient, album_id: &str, similar: &[String]) -> Vec<Album> {
    let reads = similar
        .iter()
        .take(SIMILAR_ARTISTS)
        .map(|artist_id| releases_by(client, album_id, artist_id));
    let mut releases = Vec::new();
    for read in futures::future::join_all(reads).await {
        match read {
            Ok(read) => releases.extend(read),
            Err(error) => log::warn!("apple: {error:#}"),
        }
    }
    releases
}

/// The other versions of one album and a rail of what to play next: the artist's own releases,
/// then the related albums, topped up from similar artists while the rail is thin. Either half
/// failing only empties its own half and the page keeps the other.
pub(crate) async fn album_catalogue(
    client: &AppleClient,
    album_id: &str,
    artist_id: Option<&str>,
) -> Result<AlbumCatalogue> {
    // A library album spends the request for the listing on finding its catalog copy instead, and
    // goes by Apple's own list of versions.
    let every_edition = !AppleClient::is_mine(album_id);
    let more = async {
        match artist_id {
            Some(artist_id) => more_from_artist(client, artist_id, every_edition).await,
            None => Ok(Releases::default()),
        }
    };
    let (neighbours, more) = tokio::join!(neighbours(client, album_id), more);
    // Nothing read at all is an error rather than an empty rail, so the catalog does not keep
    // the empty answer for the rest of the session.
    let (neighbours, more) = match (neighbours, more) {
        (Err(error), Err(_)) => return Err(error.context("cannot read any recommendations")),
        (Err(error), _) if artist_id.is_none() => return Err(error),
        pair => pair,
    };
    let neighbours = neighbours.unwrap_or_else(|error| {
        log::warn!("apple: cannot read the related albums: {error:#}");
        Neighbours::default()
    });
    let more = more.unwrap_or_else(|error| {
        log::warn!("apple: cannot read more from this artist: {error:#}");
        Releases::default()
    });
    let similar = more.similar.clone();
    let own = match &neighbours.page {
        Some(page) => page.id.clone(),
        None => ItemId::provider(album_id),
    };
    let mut catalogue = arrange(&own, neighbours, more);
    if catalogue.also_like.len() < SUGGESTIONS && !similar.is_empty() {
        let similar_ids: Vec<String> = similar.iter().map(|artist| artist.id.to_string()).collect();
        let releases = similar_releases(client, own.as_str(), &similar_ids).await;
        let versions = &catalogue.versions;
        let fresh = releases
            .into_iter()
            .filter(|album| !versions.iter().any(|version| version.id == album.id));
        catalogue.also_like.extend(fresh);
        catalogue.also_like = rail(catalogue.also_like);
    }
    Ok(catalogue)
}

/// Sorts what was read for the page of album `id` into its other versions and the rail under
/// them. Apple's own list of versions wins and the names add what it leaves out.
fn arrange(id: &ItemId, neighbours: Neighbours, more: Releases) -> AlbumCatalogue {
    let mut seen = HashSet::new();
    let every: Vec<Album> = neighbours
        .page
        .iter()
        .chain(&neighbours.versions)
        .chain(&more.listing)
        .chain(&more.shown)
        .filter(|album| seen.insert(album.id.clone()))
        .cloned()
        .collect();
    let name = every
        .iter()
        .find(|album| album.id == *id)
        .map_or("", |album| album.name.as_str());
    let named = editions::versions(&every, id);
    let mut versions = editions::merged(name, neighbours.versions, named);
    versions.retain(|album| album.id != *id);
    let mut taken: HashSet<ItemId> = versions.iter().map(|album| album.id.clone()).collect();
    taken.insert(id.clone());

    // The artist page may show a deluxe edition, so each release gives way to its plainest one.
    let repeats = editions::repeats(&every);
    let plainest = |album: Album| match repeats.contains(&album.id) {
        true => editions::versions(&every, &album.id)
            .into_iter()
            .next()
            .unwrap_or(album),
        false => album,
    };
    let also_like = more
        .shown
        .into_iter()
        .map(plainest)
        .chain(neighbours.related)
        .filter(|album| !taken.contains(&album.id))
        .collect();
    AlbumCatalogue {
        versions,
        also_like: rail(also_like),
        similar: more.similar.into_iter().take(SUGGESTIONS).collect(),
    }
}

/// The first of `albums` that fit a rail, each album once.
fn rail(mut albums: Vec<Album>) -> Vec<Album> {
    let mut seen = HashSet::new();
    albums.retain(|album| seen.insert(album.id.clone()));
    let mut albums = editions::distinct(albums);
    albums.truncate(SUGGESTIONS);
    albums
}

/// A feed read asks for descending dates so it can stop after the page crossing the cutoff.
/// The artist page retains its normal discography limit.
async fn album_pages(
    client: &AppleClient,
    path: &str,
    since: Option<Date>,
) -> Result<(Vec<Album>, bool)> {
    let page_size = if since.is_some() { 25 } else { ALBUM_PAGE };
    let limit = page_size.to_string();
    let mut albums = Vec::new();
    for page in 0.. {
        if since.is_none() && page == ALBUM_PAGES {
            break;
        }
        let offset = (page * page_size).to_string();
        let mut query = vec![
            ("limit", limit.as_str()),
            ("offset", &offset),
            ALBUM_ARTISTS,
        ];
        if since.is_some() {
            query.push(("sort", "-releaseDate"));
        }
        let answered = client.get(path, &query).await;
        let body = match answered {
            Err(error) if error.is::<Missing>() => break,
            answered => answered.with_context(|| format!("cannot read apple albums at {path}"))?,
        };
        let outline = wire::outline(&body);
        let mut page = outline.read(&wire::album);
        let has_next = outline.next.is_present() && !outline.data.is_empty();
        if let Some(since) = since
            && has_next
            && page.iter().any(|album| {
                album
                    .release_date
                    .and_then(ReleaseDate::full_day)
                    .is_some_and(|day| day < since)
            })
        {
            page.retain(|album| {
                album
                    .release_date
                    .and_then(ReleaseDate::full_day)
                    .is_some_and(|day| day >= since)
            });
            albums.extend(page);
            return Ok((albums, true));
        }
        albums.extend(page);
        if !has_next {
            break;
        }
    }
    Ok((albums, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::Stub;

    fn album(id: &str, name: &str, tracks: u32) -> Album {
        Album {
            id: ItemId::provider(id),
            name: name.into(),
            year: 2024,
            track_count: tracks,
            ..Album::default()
        }
    }

    fn ids(albums: &[Album]) -> Vec<&str> {
        albums.iter().map(|album| album.id.as_str()).collect()
    }

    /// Apple files an anthology under the album although its name does not say so, and its artist
    /// page shows the deluxe edition of the others.
    #[test]
    fn versions_join_apples_list_with_the_names_and_leave_the_rail() {
        let page = album("page", "Poets", 16);
        let anthology = album("anthology", "Poets: The Anthology", 31);
        let live = album("live", "Poets (Live)", 9);
        let folklore = album("folklore", "Folklore", 16);
        let deluxe = album("deluxe", "Folklore (Deluxe Version)", 17);
        let catalogue = arrange(
            &page.id,
            Neighbours {
                page: Some(page.clone()),
                versions: vec![anthology.clone()],
                related: vec![live.clone(), folklore.clone()],
            },
            Releases {
                shown: vec![
                    anthology,
                    deluxe.clone(),
                    page.clone(),
                    album("lover", "Lover", 18),
                ],
                listing: vec![deluxe, live, folklore],
                similar: Vec::new(),
            },
        );
        assert_eq!(ids(&catalogue.versions), ["anthology", "live"]);
        assert_eq!(ids(&catalogue.also_like), ["folklore", "lover"]);
    }

    fn names(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|track| track.name.as_str()).collect()
    }

    /// One release whose track list goes on past the two tracks sent along.
    const BOX_SET: &str = r#"{"data":[{"id":"7","type":"albums","attributes":{"name":"Box","releaseDate":"1990-05-01"},"relationships":{"tracks":{"next":"/v1/catalog/us/albums/7/tracks?offset=2","data":[
        {"id":"1","type":"songs","attributes":{"name":"One","playParams":{"id":"1"}}},
        {"id":"2","type":"music-videos","attributes":{"name":"Video","playParams":{"id":"2"}}}]}}}]}"#;

    #[tokio::test]
    async fn a_box_set_is_read_to_its_end() {
        let rest = r#"{"data":[{"id":"3","type":"songs","attributes":{"name":"Three"}}]}"#;
        let stub = Stub::start(vec![(200, BOX_SET), (200, rest)]).await;
        let releases = releases(&stub.client(), "5").await.unwrap();
        let songs = &releases[0].songs;
        assert_eq!(names(songs), ["One", "Three"]);
        assert!(
            songs
                .iter()
                .all(|song| song.album_id == Some(ItemId::provider("7")))
        );
        let asked = stub.asked();
        assert!(asked[1].contains("/albums/7/tracks") && asked[1].contains("offset=2"));

        let stub = Stub::start(vec![(200, BOX_SET), (400, "{}")]).await;
        assert!(super::releases(&stub.client(), "5").await.is_err());
    }

    /// Playback starts with the songs it has, while the page of every song must not take them for
    /// all of them.
    #[tokio::test]
    async fn a_ranking_cut_short_plays_but_is_not_every_song() {
        let page = r#"{"next":"/more","data":[{"id":"1","type":"songs","attributes":{"name":"One","playParams":{"id":"1"}}}]}"#;
        let stub = Stub::start(vec![(200, page), (400, "{}")]).await;
        let played = artist_tracks(&stub.client(), "5").await.unwrap();
        assert_eq!(names(&played), ["One"]);

        let stub = Stub::start(vec![(200, page), (400, "{}")]).await;
        let (songs, read) = ranked_tracks(&stub.client(), "5").await;
        assert_eq!(names(&songs), ["One"]);
        assert!(read.is_err());
    }

    /// The library names the artist of an upload by an id of its own, which would drop the song
    /// from the catalog artist's list.
    #[tokio::test]
    async fn an_upload_is_credited_to_the_catalog_artist() {
        let albums = r#"{"data":[
            {"id":"l.A","type":"library-albums","attributes":{"name":"Demo","artistName":"Kino","trackCount":1}},
            {"id":"l.B","type":"library-albums","attributes":{"name":"Other","artistName":"Akvarium","trackCount":1}}]}"#;
        let artist = r#"{"data":[{"id":"5","type":"artists","attributes":{"name":"Kino"}}]}"#;
        let album = r#"{"data":[{"id":"l.A","type":"library-albums","attributes":{"name":"Demo","artistName":"Kino","trackCount":1},"relationships":{"tracks":{"data":[
            {"id":"i.A","type":"library-songs","attributes":{"name":"Tape","playParams":{"id":"i.A"}},"relationships":{"artists":{"data":[{"id":"r.A","type":"library-artists","attributes":{"name":"Kino"}}]}}}]}}}]}"#;
        let stub = Stub::start(vec![(200, albums), (200, artist), (200, album)]).await;
        let uploads = uploads(&stub.client(), "5").await.unwrap();
        assert_eq!(uploads.len(), 1);
        let songs = music::artist_songs(uploads[0].songs.clone(), "5");
        assert_eq!(names(&songs), ["Tape"]);
    }
}
