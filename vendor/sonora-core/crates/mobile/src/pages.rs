//! What the pages keep between two calls: the libraries, the playlists opened last, the feeds of
//! new releases, the song pages, the profiles and what the last search knew. One field of the core
//! holds it all, and a sign-out drops an account's share.

#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::Arc;

use music::SavedArtist;

use crate::browse::Browsed;
use crate::covers::Covers;
use crate::home::Homes;
use crate::library::Libraries;
use crate::opened::Opened;
use crate::profile::Profiles;
use crate::releases::Feeds;
use crate::search::Searches;
use crate::session::Signed;
use crate::song::seen::Songs;

pub(crate) struct Pages {
    pub library: Arc<Libraries>,
    pub releases: Arc<Feeds>,
    pub homes: Arc<Homes>,
    pub searches: Arc<Searches>,
    pub browsed: Arc<Browsed>,
    pub opened: Arc<Opened>,
    pub songs: Arc<Songs>,
    pub profiles: Arc<Profiles>,
}

impl Pages {
    /// Keeps what can be read again in `caches`, which the system may empty.
    pub fn new(caches: &Path, covers: Arc<Covers>) -> Self {
        let cache = storage::Cache::at(caches.join("cache.sqlite"));
        let library = Arc::new(Libraries::new(cache.clone(), covers.clone()));
        let releases = Arc::new(Feeds::new(cache.clone(), covers.clone()));
        let opened = Arc::new(Opened::new(cache.clone(), covers.clone()));
        Self {
            homes: Arc::new(Homes::new(cache, covers, library.clone(), releases.clone())),
            searches: Arc::new(Searches::new(library.clone())),
            library,
            releases,
            browsed: Arc::default(),
            opened,
            songs: Arc::default(),
            profiles: Arc::default(),
        }
    }

    /// Drops everything of an account that signed out.
    pub fn forget(&self, slug: &str) {
        self.homes.forget(slug);
        self.library.forget(slug);
        self.releases.forget(slug);
        self.searches.forget(slug);
        self.browsed.forget(slug);
        self.opened.forget(slug);
        self.songs.forget(slug);
        self.profiles.forget(slug);
    }

    /// Takes in a follow made on the page of the account that stands for `artist`.
    pub fn artist_followed(
        &self,
        slug: &str,
        signed: &Arc<Signed>,
        artist: SavedArtist,
        followed: bool,
    ) {
        let id = artist.id.clone();
        self.library.artist_followed(slug, signed, artist, followed);
        let artist = self.library.favorite_artist(slug, signed, id.as_str());
        self.releases
            .follow(slug, signed, id.as_str(), artist.filter(|_| followed));
    }
}
