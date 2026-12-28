//! What the app reads from a signed-in account and the few things it changes there.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use music::{ArtistCatalogue, Plays, editions};

use crate::history::Log;
use crate::home::HomeSink;
use crate::models::{
    AlbumDetail, AlbumMore, ArtistCard, ArtistDetail, ArtistMore, KeptAlbum, KeptArtist, PlayLog,
    Played, PlaylistDetail,
};
use crate::session::{Accounts, Signed};
use crate::{CoreError, Sonora};

/// How long a downloaded page waits for its account while that is still being opened.
const BRIEFLY: Duration = Duration::from_secs(2);

/// Where the parts of an artist's page land that a service has ready before the rest. Called
/// from a background thread.
#[uniffi::export(with_foreign)]
pub trait ArtistSink: Send + Sync {
    fn more(&self, more: ArtistMore);
}

fn album_detail(accounts: &Accounts, slug: &str, detail: &music::AlbumDetail) -> AlbumDetail {
    let copier = accounts.copier(slug);
    AlbumDetail {
        album: copier.album(&detail.album),
        tracks: copier.tracks(&detail.tracks),
    }
}

fn album_more(accounts: &Accounts, slug: &str, more: &music::AlbumCatalogue) -> AlbumMore {
    let copier = accounts.copier(slug);
    AlbumMore {
        versions: copier.albums(&more.versions),
        also_like: copier.albums(&more.also_like),
        similar: copier.artists(&more.similar),
    }
}

fn artist_detail(
    accounts: &Accounts,
    slug: &str,
    id: &str,
    artist: &music::Artist,
) -> ArtistDetail {
    // YouTube ranks a song and its video side by side.
    let popular = music::artist_songs(artist.top_tracks.clone(), id);
    let copier = accounts.copier(slug);
    ArtistDetail {
        provider: slug.to_owned(),
        id: id.to_owned(),
        name: artist.name.clone(),
        cover: artist.cover_large.as_deref().map(portrait),

        biography: artist.biography.clone(),
        monthly_listeners: artist.monthly_listeners,
        top_tracks: copier.tracks(&popular),
        albums: copier.albums(&artist.albums),
    }
}

/// What an artist's whole catalogue adds to the page.
fn artist_more(
    accounts: &Accounts,
    slug: &str,
    id: &str,
    own: &ArtistCatalogue,
    similar: Vec<ArtistCard>,
) -> ArtistMore {
    let popular = music::artist_songs(own.top_tracks.clone(), id);
    let copier = accounts.copier(slug);
    ArtistMore {
        top_tracks: copier.tracks(&popular),
        albums: copier.albums(&own.albums),
        appears_on: copier.albums(&editions::distinct(own.appears_on.clone())),
        playlists: copier.playlists(&own.playlists),
        similar,
        releases: None,
    }
}

/// An artist's picture as a square, which the phone draws it in. YouTube hands out a wide header
/// picture, and its image server cuts a square around the face when it is asked for one.
fn portrait(cover: &str) -> String {
    let square = || {
        let (base, options) = cover
            .rsplit_once('=')
            .filter(|(base, _)| base.contains(".googleusercontent.com/"))?;
        let side = |option: &str, edge: char| option.strip_prefix(edge)?.parse::<u32>().ok();
        let size = |edge: char| options.split('-').find_map(|option| side(option, edge));
        let (width, height) = (size('w')?, size('h')?);
        if width == height {
            return None;
        }
        let kept = options.split('-').filter(|option| {
            side(option, 'w').is_none()
                && side(option, 'h').is_none()
                && !matches!(*option, "c" | "p" | "n")
        });
        let short = width.min(height);
        let options: Vec<&str> = std::iter::once("p").chain(kept).collect();
        Some(format!("{base}=w{short}-h{short}-{}", options.join("-")))
    };
    square().unwrap_or_else(|| cover.to_owned())
}

/// The newest page of what the provider itself remembers was played.
pub(crate) async fn heard(signed: &Signed) -> Plays {
    signed
        .api
        .recently_played_page(None)
        .await
        .inspect_err(|error| log::warn!("recents: the provider's history failed: {error:#}"))
        .unwrap_or_default()
}

fn play_log(accounts: &Accounts, slug: &str, log: &Log) -> PlayLog {
    let copier = accounts.copier(slug);
    let plays = log
        .plays
        .iter()
        .map(|track| Played {
            track: copier.track(track),
            at: track.added_at,
        })
        .collect();
    PlayLog {
        plays,
        more: log.more,
    }
}

/// A page of the account `slug` as its service gives it, or the downloaded copy when the service
/// is out of reach. While the account is still being opened, a copy waits for it only `BRIEFLY`.
pub(crate) async fn kept<T>(
    accounts: &Accounts,
    slug: &str,
    fresh: impl Future<Output = Result<T>>,
    copy: impl Fn() -> Option<T>,
) -> Result<T> {
    if tokio::time::timeout(BRIEFLY, accounts.opened(slug))
        .await
        .is_err()
        && let Some(copy) = copy()
    {
        return Ok(copy);
    }
    let error = match fresh.await {
        Ok(page) => return Ok(page),
        Err(error) => error,
    };
    match music::trouble::offline(&format!("{error:#}")) {
        true => copy().ok_or(error),
        false => Err(error),
    }
}

impl Sonora {
    /// Whose plays a page of the account signed in to `provider` shows.
    fn played_as(&self, provider: &str) -> Result<String, CoreError> {
        self.accounts.scope(provider).ok_or(CoreError::NotSignedIn)
    }
}

#[uniffi::export]
impl Sonora {
    /// Reads the home page of `provider` into `sink` and returns once the provider has answered.
    /// What takes longer, such as another try after nothing came, lands in the sink later. It fails
    /// only when there is nothing to show.
    pub async fn home(&self, provider: String, sink: Arc<dyn HomeSink>) -> Result<(), CoreError> {
        let (accounts, homes) = (self.accounts.clone(), self.pages.homes.clone());
        let signed = accounts.arrived(&provider).await?;
        self.run(async move { homes.read(accounts, provider, signed, sink).await })
            .await
    }

    pub async fn album(&self, provider: String, id: String) -> Result<AlbumDetail, CoreError> {
        let (accounts, downloads) = (self.accounts.clone(), self.downloads.clone());
        let opened = self.pages.opened.clone();
        self.run(async move {
            let fresh = async {
                let signed = accounts.arrived(&provider).await?;
                opened.catalog(&provider, &signed).pages.album(&id).await
            };
            let detail = kept(&accounts, &provider, fresh, || {
                downloads.album(&provider, &id).map(Arc::new)
            })
            .await?;
            Ok(album_detail(&accounts, &provider, &detail))
        })
        .await
    }

    /// An album's page that was read a short while ago, or nothing. It asks nobody, so a page can
    /// call it before it draws.
    pub fn kept_album(&self, provider: String, id: String) -> Option<KeptAlbum> {
        let signed = self.accounts.signed(&provider).ok()?;
        let catalog = self.pages.opened.catalog(&provider, &signed);
        let detail = catalog.pages.peek_album(&id)?;
        // The page asks by the first artist the album names.
        let artist = detail
            .album
            .artist_refs
            .iter()
            .find_map(|artist| artist.id.as_ref());
        let more = catalog.peek_beside(&id, artist.map(|id| id.as_str()));
        Some(KeptAlbum {
            detail: album_detail(&self.accounts, &provider, &detail),
            more: more.map(|more| album_more(&self.accounts, &provider, &more)),
        })
    }

    /// An artist's page that was read a short while ago, or nothing. It asks nobody, so a page can
    /// call it before it draws.
    pub fn kept_artist(&self, provider: String, id: String) -> Option<KeptArtist> {
        let (accounts, opened) = (&self.accounts, &self.pages.opened);
        let signed = accounts.signed(&provider).ok()?;
        let catalog = opened.catalog(&provider, &signed);
        let artist = catalog.pages.peek_artist(&id)?;
        let more = catalog.pages.peek_artist_catalogue(&id).map(|own| {
            let similar = catalog.peek_similar(&id).unwrap_or_default();
            let similar = accounts.copier(&provider).artists(&similar);
            artist_more(accounts, &provider, &id, &own, similar)
        });
        Some(KeptArtist {
            detail: artist_detail(accounts, &provider, &id, &artist),
            more,
            releases: opened.releases(accounts, &provider, &signed, &id),
        })
    }

    /// What goes under an album's songs. `artist_id` is the album's artist where it names one.
    pub async fn album_more(
        &self,
        provider: String,
        id: String,
        artist_id: Option<String>,
    ) -> Result<AlbumMore, CoreError> {
        let (accounts, opened) = (self.accounts.clone(), self.pages.opened.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let more = opened
                .catalog(&provider, &signed)
                .beside(&id, artist_id.as_deref())
                .await?;
            Ok(album_more(&accounts, &provider, &more))
        })
        .await
    }

    /// Every song of a playlist in its own order, read anew, for an editor to change.
    pub async fn playlist_tracks(
        &self,
        provider: String,
        id: String,
    ) -> Result<Vec<crate::Track>, CoreError> {
        let accounts = self.accounts.clone();
        self.run(async move {
            let tracks = accounts
                .arrived(&provider)
                .await?
                .api
                .playlist_tracks(&id)
                .await?;
            Ok(accounts.copier(&provider).tracks(&tracks))
        })
        .await
    }

    /// The playlist's header and its first tracks. `finish_playlist` reads the rest.
    pub async fn playlist(
        &self,
        provider: String,
        id: String,
    ) -> Result<PlaylistDetail, CoreError> {
        let (accounts, downloads) = (self.accounts.clone(), self.downloads.clone());
        let opened = self.pages.opened.clone();
        self.run(async move {
            let fresh = async {
                opened
                    .playlist(
                        &accounts,
                        &provider,
                        &*accounts.arrived(&provider).await?,
                        &id,
                    )
                    .await
            };
            let detail = kept(&accounts, &provider, fresh, || {
                opened.downloaded(&accounts, &downloads, &provider, &id)
            })
            .await?;
            let copier = accounts.copier(&provider);
            Ok(PlaylistDetail {
                playlist: copier.playlist(&detail.playlist),
                tracks: copier.tracks(&detail.tracks),
            })
        })
        .await
    }

    pub async fn artist(&self, provider: String, id: String) -> Result<ArtistDetail, CoreError> {
        let (accounts, opened) = (self.accounts.clone(), self.pages.opened.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let artist = opened.catalog(&provider, &signed).pages.artist(&id).await?;
            Ok(artist_detail(&accounts, &provider, &id, &artist))
        })
        .await
    }

    /// The whole discography of an artist and who is like them. The providers name similar
    /// artists on an album, so `album_id`, one of the artist's own, is what they are asked by. The
    /// releases as the page lists them come through `sink` alone, always once.
    pub async fn artist_more(
        &self,
        provider: String,
        id: String,
        known: Vec<String>,
        album_id: Option<String>,
        sink: Arc<dyn ArtistSink>,
    ) -> Result<ArtistMore, CoreError> {
        let (accounts, opened) = (self.accounts.clone(), self.pages.opened.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let catalog = opened.catalog(&provider, &signed);
            let known = accounts.pooled(&provider, &known);
            let similar = catalog.similar(&id, album_id.as_deref());
            let (preview, mut batches) = tokio::sync::mpsc::channel(1);
            let shown = async {
                while let Some(batch) = batches.recv().await {
                    sink.more(artist_more(&accounts, &provider, &id, &batch, Vec::new()));
                }
            };
            // Who is like the artist can take longer, and the releases do not wait for it.
            let whole = async {
                let own = catalog
                    .pages
                    .artist_catalogue(&id, &known, preview)
                    .await
                    .inspect_err(|error| log::warn!("artist: no catalogue: {error:#}"))
                    .unwrap_or_default();
                let releases = opened
                    .open_releases(&accounts, &provider, &signed, &id)
                    .await
                    .inspect_err(|error| log::warn!("artist: no releases: {error:#}"));
                sink.more(ArtistMore {
                    releases: Some(releases.unwrap_or_default()),
                    ..artist_more(&accounts, &provider, &id, &own, Vec::new())
                });
                own
            };
            let (own, similar, ()) = futures::join!(whole, similar, shown);
            let similar = similar
                .inspect_err(|error| log::warn!("artist: nobody similar: {error:#}"))
                .unwrap_or_default();
            let similar = accounts.copier(&provider).artists(&similar);
            Ok(artist_more(&accounts, &provider, &id, &own, similar))
        })
        .await
    }

    /// The plays made here, newest first, for the page to show while `recents` asks the provider.
    pub async fn kept_recents(&self, provider: String) -> Result<PlayLog, CoreError> {
        let (accounts, history) = (self.accounts.clone(), self.history.clone());
        let scope = self.played_as(&provider)?;
        self.run(async move {
            let plays = history.logged(&scope).await?;
            Ok(play_log(&accounts, &provider, &Log { plays, more: false }))
        })
        .await
    }

    /// Every play the phone knows of, newest first: the ones made here, and those the provider
    /// remembers after them where it does not say when they were.
    pub async fn recents(&self, provider: String) -> Result<PlayLog, CoreError> {
        let (accounts, history) = (self.accounts.clone(), self.history.clone());
        let signed = accounts.arrived(&provider).await?;
        let scope = self.played_as(&provider)?;
        self.run(async move {
            let log = history.opened(&scope, heard(&signed).await).await?;
            Ok(play_log(&accounts, &provider, &log))
        })
        .await
    }

    /// `recents` with the provider's next page of older plays read into it.
    pub async fn older_plays(&self, provider: String) -> Result<PlayLog, CoreError> {
        let (accounts, history) = (self.accounts.clone(), self.history.clone());
        let signed = accounts.arrived(&provider).await?;
        let scope = self.played_as(&provider)?;
        self.run(async move {
            let page = match history.next_page(&scope) {
                Some(next) => signed.api.recently_played_page(Some(&next)).await,
                None => Ok(Plays::default()),
            };
            let page = page.unwrap_or_else(|error| {
                log::warn!("recents: cannot load older plays: {error:#}");
                Plays::default()
            });
            let log = history.read_on(&scope, heard(&signed).await, page).await?;
            Ok(play_log(&accounts, &provider, &log))
        })
        .await
    }

    /// Removes one play, which only a play with a time can be.
    pub async fn remove_play(
        &self,
        provider: String,
        track_id: String,
        at: i64,
    ) -> Result<(), CoreError> {
        let (history, scope) = (self.history.clone(), self.played_as(&provider)?);
        self.run(async move { history.remove_play(&scope, &track_id, at).await })
            .await
    }

    /// Removes every play of the account from this device.
    pub async fn clear_history(&self, provider: String) -> Result<(), CoreError> {
        let (history, scope) = (self.history.clone(), self.played_as(&provider)?);
        self.run(async move { history.clear(&scope).await }).await
    }

    /// The large picture of a song's cover, as the desktop finds it: worked out from the address
    /// where the provider can, else read from the song's album. Nothing when there is no larger one.
    pub async fn song_cover(
        &self,
        provider: String,
        cover: String,
        album_id: Option<String>,
    ) -> Result<Option<String>, CoreError> {
        let accounts = self.accounts.clone();
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            if let Some(large) = signed.api.cover_at(&cover, music::CoverSize::Large) {
                return Ok(Some(large));
            }
            match album_id {
                Some(album) => Ok(signed.api.album(&album).await?.album.cover_large),
                None => Ok(None),
            }
        })
        .await
    }

    /// A larger picture of a cover the core handed out, worked out from its address alone.
    /// Answers the cover itself when the provider cannot do that.
    pub fn cover_large(&self, provider: String, cover: String) -> String {
        let large = match self.accounts.signed(&provider) {
            Ok(signed) if self.network.reachable() => {
                signed.api.cover_at(&cover, music::CoverSize::Large)
            }
            _ => self.downloads.large_cover(&provider, &cover),
        };
        large.unwrap_or(cover)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_portrait_is_asked_for_as_a_square() {
        let at =
            |options: &str| portrait(&format!("https://lh3.googleusercontent.com/face={options}"));
        let square = |options: &str| format!("https://lh3.googleusercontent.com/face={options}");
        assert_eq!(at("w2880-h1200-p-l90-rj"), square("w1200-h1200-p-l90-rj"));
        assert_eq!(at("w1440-h600-l90-rj"), square("w600-h600-p-l90-rj"));
        assert_eq!(at("w544-h544-p-l90-rj"), square("w544-h544-p-l90-rj"));
        assert_eq!(
            portrait("https://a.example/artist.jpg?w=1"),
            "https://a.example/artist.jpg?w=1"
        );
    }
}
