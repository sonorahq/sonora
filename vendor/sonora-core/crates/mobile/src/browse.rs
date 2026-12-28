//! The genres of a service and the pages of shelves behind them, behind the editors' picks and
//! behind the heading of a home shelf.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Result, anyhow};
use music::features::{EditorsPicks, NewReleases, ShelfPages};
use music::{GenreDetail, GenreItem};

use crate::models::{Copier, Genre, Item, Shelf};
use crate::opened::{Read, Recent};
use crate::session::Signed;
use crate::{CoreError, Sonora};

/// A page of shelves the app can open.
#[derive(Clone, Debug, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum BrowsePage {
    Genre {
        id: String,
        /// The genre's name where the listener came from a tile of it.
        title: Option<String>,
    },
    /// What the service's editors picked as new.
    Picks,
    /// A shelf of the home page in full, by the service's own id of it.
    Shelf { id: String },
}

impl BrowsePage {
    /// What the page is held under.
    fn key(&self) -> String {
        match self {
            // A service that does not name its genres gives the page the title it was asked with.
            Self::Genre { id, title } => {
                format!("genre {id} {}", title.as_deref().unwrap_or_default())
            }
            Self::Picks => "picks".to_owned(),
            Self::Shelf { id } => format!("shelf {id}"),
        }
    }
}

/// What there is of new music on a service.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Novelty {
    /// What its editors picked, and the releases of the artists the listener follows.
    Picks,
    /// Those releases alone.
    Releases,
    /// Only what the listener's own server holds, which can be ordered by when it came out.
    Library,
}

/// A card a page leads with and the word its editors put on it.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Featured {
    pub badge: String,
    pub item: Item,
}

/// A page of shelves as far as it is read.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct BrowseDetail {
    /// Empty when the service does not name the page.
    pub name: String,
    pub featured: Vec<Featured>,
    pub shelves: Vec<Shelf>,
    /// Whether the page holds nothing but further genres, which are shown as tiles.
    pub directory: bool,
}

/// Where the first shelves of a page land while the rest are on their way. Called from a
/// background thread.
#[uniffi::export(with_foreign)]
pub trait BrowseSink: Send + Sync {
    fn page(&self, page: BrowseDetail);
}

/// The genres each account lists, kept while its session lasts, and the pages opened last.
#[derive(Default)]
pub(crate) struct Browsed {
    listed: Mutex<Listed>,
    pages: Recent<Read<Arc<GenreDetail>>>,
}

/// The genres by the slug of the account, with the session that listed them.
type Listed = HashMap<String, (Arc<Signed>, Vec<music::Genre>)>;

impl Browsed {
    fn held(&self) -> MutexGuard<'_, Listed> {
        self.listed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn forget(&self, slug: &str) {
        self.held().remove(slug);
        self.pages.forget(slug);
    }

    /// A page `signed` read a short while ago.
    fn page(
        &self,
        slug: &str,
        signed: &Arc<Signed>,
        page: &BrowsePage,
    ) -> Option<Arc<GenreDetail>> {
        self.pages.look(slug, &page.key(), |read| {
            read.stands(signed).then(|| read.value.clone())
        })?
    }

    async fn genres(&self, slug: &str, signed: &Arc<Signed>) -> Result<Vec<music::Genre>> {
        if let Some((owner, genres)) = self.held().get(slug)
            && Arc::ptr_eq(owner, signed)
            && !genres.is_empty()
        {
            return Ok(genres.clone());
        }
        let genres = signed.api.genres().await?;
        self.held()
            .insert(slug.to_owned(), (signed.clone(), genres.clone()));
        Ok(genres)
    }

    /// Takes a genre out of the list once its page turned out to hold nothing.
    fn drop_genre(&self, slug: &str, id: &str) {
        if let Some((_, genres)) = self.held().get_mut(slug) {
            genres.retain(|genre| genre.id.as_str() != id);
        }
    }
}

fn detail(copier: &Copier<'_>, page: &GenreDetail) -> BrowseDetail {
    let mut items = page
        .sections
        .iter()
        .flat_map(|section| &section.items)
        .peekable();
    BrowseDetail {
        name: page.name.clone(),
        featured: page
            .featured
            .iter()
            .filter_map(|featured| {
                Some(Featured {
                    badge: featured.badge.clone(),
                    item: copier.item(&featured.item)?,
                })
            })
            .collect(),
        directory: page.featured.is_empty()
            && items.peek().is_some()
            && items.all(|item| matches!(item, GenreItem::Genre(_))),
        shelves: copier.shelves(&page.sections),
    }
}

#[uniffi::export]
impl Sonora {
    /// The genres of a service, or none where it lists none. A genre whose page turned out empty
    /// is left out.
    pub async fn genres(&self, provider: String) -> Result<Vec<Genre>, CoreError> {
        let (accounts, browsed) = (self.accounts.clone(), self.pages.browsed.clone());
        let signed = accounts.arrived(&provider).await?;
        self.run(async move {
            let genres = browsed.genres(&provider, &signed).await?;
            let copier = accounts.copier(&provider);
            Ok(genres.iter().map(|genre| copier.genre(genre)).collect())
        })
        .await
    }

    /// Tells what the page of new music can be made of. A guest is told of the releases, which ask for
    /// a sign-in.
    pub async fn novelty(&self, provider: String) -> Result<Novelty, CoreError> {
        let accounts = self.accounts.clone();
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            Ok(if signed.features.has::<dyn EditorsPicks>() {
                Novelty::Picks
            } else if signed.features.has::<dyn NewReleases>() || !signed.account.catalog {
                Novelty::Releases
            } else {
                Novelty::Library
            })
        })
        .await
    }

    /// A page of shelves that was read a short while ago, or nothing. It asks nobody, so a page can
    /// call it before it draws.
    pub fn kept_browse(&self, provider: String, page: BrowsePage) -> Option<BrowseDetail> {
        let signed = self.accounts.signed(&provider).ok()?;
        let read = self.pages.browsed.page(&provider, &signed, &page)?;
        Some(detail(&self.accounts.copier(&provider), &read))
    }

    /// Reads a page of shelves anew. What is ready before the rest lands in `sink`.
    pub async fn browse(
        &self,
        provider: String,
        page: BrowsePage,
        sink: Arc<dyn BrowseSink>,
    ) -> Result<BrowseDetail, CoreError> {
        let (accounts, browsed) = (self.accounts.clone(), self.pages.browsed.clone());
        let signed = accounts.arrived(&provider).await?;
        self.run(async move {
            let unsupported = || anyhow!("{provider} has no such page");
            let read = match &page {
                BrowsePage::Picks => {
                    let picks = signed
                        .features
                        .get::<dyn EditorsPicks>()
                        .ok_or_else(unsupported)?;
                    picks.editors_picks().await?
                }
                BrowsePage::Shelf { id } => {
                    let pages = signed
                        .features
                        .get::<dyn ShelfPages>()
                        .ok_or_else(unsupported)?;
                    pages.shelf_page(id).await?
                }
                BrowsePage::Genre { id, title } => {
                    let (preview, mut ready) = tokio::sync::mpsc::channel(1);
                    let shown = async {
                        while let Some(part) = ready.recv().await {
                            // The copier hands its songs to the accounts as it goes, and the app
                            // may play one at once.
                            let page = detail(&accounts.copier(&provider), &part);
                            sink.page(page);
                        }
                    };
                    let whole = signed.api.genre_with_preview(id, title.as_deref(), preview);
                    let (whole, ()) = futures::join!(whole, shown);
                    let whole = whole?;
                    if whole.sections.is_empty() {
                        browsed.drop_genre(&provider, id);
                    }
                    whole
                }
            };
            let answer = detail(&accounts.copier(&provider), &read);
            match answer.featured.is_empty() && answer.shelves.is_empty() {
                true => drop(browsed.pages.take(&provider, &page.key())),
                false => {
                    let read = Read::new(&signed, Arc::new(read));
                    browsed.pages.put(&provider, &page.key(), read);
                }
            }
            Ok(answer)
        })
        .await
    }
}
