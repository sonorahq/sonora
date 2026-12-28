//! Searches a service and shows what is found as it lands, ranked against the library by the
//! desktop app's rules in `ranking`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Result, anyhow};
use music::{Album, Found, ItemId, Playlist, Track, TrackId};

use crate::library::{Libraries, Lists};
use crate::models::{Copier, Item, SearchResults};
use crate::ranking::{self, Catalog, Hit, Portraits, SearchRows};
use crate::session::{Accounts, Signed};
use crate::{CoreError, Sonora, links};

/// How long the listener has to stop typing before the service is asked.
const DEBOUNCE: Duration = Duration::from_millis(250);

/// Where the results of a search land as they come in. Every call carries all of them so far, so
/// each one replaces the last. Called from a background thread.
#[uniffi::export(with_foreign)]
pub trait SearchSink: Send + Sync {
    fn results(&self, results: SearchResults);
}

/// What the last search of an account left for the next.
#[derive(Default)]
struct Held {
    catalog: Catalog,
    /// The query every kind has answered, which is not asked again.
    served: Option<String>,
    portraits: Portraits,
}

/// What the searches of every account know, by slug.
pub(crate) struct Searches {
    library: Arc<Libraries>,
    held: Mutex<HashMap<String, Held>>,
}

impl Searches {
    pub fn new(library: Arc<Libraries>) -> Self {
        Self {
            library,
            held: Mutex::default(),
        }
    }

    fn held(&self) -> MutexGuard<'_, HashMap<String, Held>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Drops what the searches of an account left.
    pub fn forget(&self, slug: &str) {
        self.held().remove(slug);
    }

    /// Searches `slug` for `asked`. The library and what the last search found are ranked at
    /// once, then every kind the service answers with as it lands. It fails only when the service
    /// left nothing to list.
    pub async fn search(
        &self,
        accounts: &Accounts,
        slug: &str,
        signed: &Signed,
        asked: &str,
        sink: &dyn SearchSink,
    ) -> Result<()> {
        let query = asked.trim();
        let ranks = Ranks {
            accounts,
            slug,
            lists: self.library.lists(slug),
            query,
            sink,
        };
        let mut catalog = {
            let mut held = self.held();
            let held = held.entry(slug.to_owned()).or_default();
            if query.is_empty() {
                held.catalog = Catalog::default();
                held.served = None;
                sink.results(SearchResults::default());
                return Ok(());
            }
            ranks.show(&held.catalog, &held.portraits.urls);
            if held.served.as_deref() == Some(query) {
                return Ok(());
            }
            held.catalog.clone()
        };
        tokio::time::sleep(DEBOUNCE).await;

        let (preview, mut parts) = tokio::sync::mpsc::channel(4);
        let shown = async {
            let mut pending = catalog.clone();
            while let Some(part) = parts.recv().await {
                pending.put(part);
                ranks.show(
                    &pending,
                    &self
                        .held()
                        .entry(slug.to_owned())
                        .or_default()
                        .portraits
                        .urls,
                );
            }
        };
        let (found, ()) = futures::join!(signed.api.search_with_preview(query, preview), shown);

        // A kind that failed keeps what it showed before, and the query counts as served only
        // once every kind answered, so asking it again fetches the rest.
        let Found {
            tracks,
            albums,
            playlists,
            artists,
            mixed,
        } = found;
        let failure = [
            tracks.as_ref().err(),
            albums.as_ref().err(),
            playlists.as_ref().err(),
            artists.as_ref().err(),
        ]
        .into_iter()
        .flatten()
        .next()
        .map(|error| anyhow!("{error:#}"));
        let mut trouble = Vec::new();
        catalog = Catalog {
            tracks: ranking::salvaged(tracks, catalog.tracks, &mut trouble),
            albums: ranking::salvaged(albums, catalog.albums, &mut trouble),
            playlists: ranking::salvaged(playlists, catalog.playlists, &mut trouble),
            artists: ranking::salvaged(artists, catalog.artists, &mut trouble),
            mixed: mixed.filter(|_| trouble.is_empty()),
        };
        let wanted = {
            let mut held = self.held();
            let held = held.entry(slug.to_owned()).or_default();
            held.catalog = catalog.clone();
            held.served = trouble.is_empty().then(|| query.to_owned());
            faceless(
                &ranks.show(&catalog, &held.portraits.urls),
                &held.portraits.urls,
            )
        };
        if let Some(failure) = failure {
            log::warn!("search: a part failed: {failure:#}");
            if catalog.is_empty() {
                return Err(failure);
            }
        }
        if wanted.is_empty() {
            return Ok(());
        }
        let found = match signed.api.artist_images(wanted.clone()).await {
            Ok(found) => found,
            Err(error) => {
                log::warn!("search: no portraits: {error:#}");
                return Ok(());
            }
        };
        let mut held = self.held();
        let held = held.entry(slug.to_owned()).or_default();
        for id in wanted {
            if !found.contains_key(&id) {
                held.portraits.remember(id, String::new());
            }
        }
        for (id, url) in found {
            held.portraits.remember(id, url);
        }
        ranks.show(&catalog, &held.portraits.urls);
        Ok(())
    }
}

/// The artists among `hits` nobody has looked up a portrait for.
fn faceless(hits: &[Hit], known: &HashMap<String, String>) -> Vec<String> {
    hits.iter()
        .filter_map(|hit| match hit {
            Hit::Artist(artist) if artist.cover.is_none() => {
                artist.id.as_ref().map(ItemId::to_string)
            }
            _ => None,
        })
        .filter(|id| !known.contains_key(id))
        .collect()
}

/// Ranks what one search has so far and hands it on.
struct Ranks<'a> {
    accounts: &'a Accounts,
    slug: &'a str,
    lists: Lists,
    query: &'a str,
    sink: &'a dyn SearchSink,
}

impl Ranks<'_> {
    fn show(&self, catalog: &Catalog, portraits: &HashMap<String, String>) -> Vec<Hit> {
        let mine: HashSet<&TrackId> = self
            .lists
            .songs
            .iter()
            .filter_map(|track| track.id.as_ref())
            .collect();
        let rows = SearchRows {
            tracks: &[self.lists.songs.as_slice()] as &[&[Track]],
            albums: &[self.lists.albums.as_slice()] as &[&[Album]],
            playlists: &[self.lists.playlists.as_slice()] as &[&[Playlist]],
        };
        let hits = ranking::rank_kept(
            rows,
            &|id| mine.contains(id),
            catalog,
            portraits,
            self.query,
        );
        // The copier hands its songs to the accounts as it goes, and the app may play one at once.
        let shown = results(&self.accounts.copier(self.slug), &hits);
        self.sink.results(shown);
        hits
    }
}

fn results(copier: &Copier<'_>, hits: &[Hit]) -> SearchResults {
    let mut results = SearchResults::default();
    for hit in hits {
        let item = match hit {
            Hit::Song(track) => Item::Track {
                track: copier.track(track),
            },
            Hit::Album(album) => Item::Album {
                album: copier.album(album),
            },
            Hit::Playlist(playlist) => Item::Playlist {
                playlist: copier.playlist(playlist),
            },
            // An artist known only by a name in a song's credits has no page to open.
            Hit::Artist(artist) => match copier.found(artist) {
                Some(artist) => Item::Artist { artist },
                None => continue,
            },
        };
        if results.best.is_none() {
            results.best = Some(item.clone());
        }
        match item {
            Item::Track { track } => results.tracks.push(track),
            Item::Album { album } => results.albums.push(album),
            Item::Playlist { playlist } => results.playlists.push(playlist),
            Item::Artist { artist } => results.artists.push(artist),
            Item::Genre { .. } | Item::Station { .. } | Item::Account { .. } => {}
        }
    }
    results
}

/// Puts the item a searched link points at in front of whatever its name finds.
struct Led {
    item: Item,
    sink: Arc<dyn SearchSink>,
}

impl SearchSink for Led {
    fn results(&self, mut results: SearchResults) {
        results.lead_with(self.item.clone());
        self.sink.results(results);
    }
}

#[uniffi::export]
impl Sonora {
    /// Searches `provider` and returns when the last of it has landed in `sink`. The next search
    /// stops this one, which then fails, and an empty query forgets what the last one found. A link
    /// to something of the provider finds that and what is named like it.
    pub async fn search(
        &self,
        provider: String,
        query: String,
        sink: Arc<dyn SearchSink>,
    ) -> Result<(), CoreError> {
        let (accounts, searches) = (self.accounts.clone(), self.pages.searches.clone());
        let signed = accounts.arrived(&provider).await?;
        self.run_search(provider.clone(), async move {
            let (sink, query): (Arc<dyn SearchSink>, String) =
                match links::searched(&accounts, &provider, &query).await {
                    Some((item, name)) => (Arc::new(Led { item, sink }), name),
                    None => (sink, query),
                };
            searches
                .search(&accounts, &provider, &signed, &query, sink.as_ref())
                .await
        })
        .await
    }
}
