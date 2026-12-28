//! Links to the providers' pages, read into what they point at, and links that share an item.

use std::sync::Arc;

use anyhow::{Context as _, Result};
use logic::links;
use music::features::{Profiles, PublicService, ServerShares, Stations};
use music::link::{self, Linked};
use music::universal::{self, Lookup};
use music::{GenreItem, ItemId, MediaKind, MusicProvider, SavedArtist, SongRef};

use crate::models::Item;
use crate::session::{Accounts, Signed};
use crate::{CoreError, Sonora};

/// Something a link can share.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ItemKind {
    Track,
    Album,
    Artist,
    Playlist,
}

impl From<ItemKind> for MediaKind {
    fn from(kind: ItemKind) -> Self {
        match kind {
            ItemKind::Track => Self::Track,
            ItemKind::Album => Self::Album,
            ItemKind::Artist => Self::Artist,
            ItemKind::Playlist => Self::Playlist,
        }
    }
}

/// Where a link led.
// Only one is ever held at a time, and it is handed over right away.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum LinkAnswer {
    Item {
        item: Item,
    },
    /// The service it belongs to has no account here.
    SignIn {
        service: String,
    },
    /// Sonora has no page for it, or it could not be read.
    Nowhere,
    /// It names nothing and only brings the app forward.
    Bare,
}

/// The links an item can be shared by.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct ShareWays {
    /// The item's page on its service.
    pub page: Option<String>,
    /// Whether the server makes a link when asked, which `share_link` does.
    pub on_request: bool,
    /// Whether sono.rs may have a page for it, which `share_link` looks up.
    pub universal: bool,
}

/// What an address in Sonora's own scheme asks for.
#[derive(Debug, PartialEq)]
enum Own {
    Bare,
    Open(String),
    Unreadable,
}

/// Reads `text` as a `sonora:` link, or answers nothing when it is not one.
fn own(text: &str) -> Option<Own> {
    let address = link::address(text).filter(|address| address.scheme() == "sonora")?;
    let empty_path = matches!(address.path(), "" | "/");
    Some(match address.host_str() {
        None | Some("") if empty_path && address.query().is_none_or(str::is_empty) => Own::Bare,
        Some(host) if host.eq_ignore_ascii_case("open") => match link::query(&address, "url") {
            Some(target) => Own::Open(target),
            None if empty_path => Own::Bare,
            None => Own::Unreadable,
        },
        _ => Own::Unreadable,
    })
}

/// Whose link `text` is and what it points at.
fn read(
    providers: &[Arc<dyn MusicProvider>],
    text: &str,
) -> Option<(Arc<dyn MusicProvider>, Linked)> {
    providers
        .iter()
        .find_map(|provider| Some((provider.clone(), provider.link(text.trim())?)))
}

/// Follows a short link of `slug` to the first address of the same provider it leads to.
async fn follow(providers: &[Arc<dyn MusicProvider>], slug: &str, short: &str) -> Option<Linked> {
    let followed = link::follow(short).await?;
    std::iter::once(followed.address.as_str())
        .chain(link::addresses(&followed.page))
        .find_map(|address| {
            let (owner, linked) = read(providers, address)?;
            (owner.slug() == slug && linked != Linked::Short).then_some(linked)
        })
}

/// Reads the item a link points at, or nothing for what the phone has no page for.
async fn item(
    accounts: &Accounts,
    slug: &str,
    signed: &Signed,
    linked: Linked,
) -> Result<Option<Item>> {
    let api = &*signed.api;
    Ok(Some(match linked {
        Linked::Track(id) => {
            let track = api.track(&id).await?;
            Item::Track {
                track: accounts.copier(slug).track(&track),
            }
        }
        Linked::Album(id) => {
            let detail = api.album(&id).await?;
            Item::Album {
                album: accounts.copier(slug).album(&detail.album),
            }
        }
        Linked::Playlist(id) => {
            let detail = api.playlist(&id).await?;
            Item::Playlist {
                playlist: accounts.copier(slug).playlist(&detail.playlist),
            }
        }
        Linked::Artist(id) => {
            let artist = api.artist(&id).await?;
            let card = SavedArtist {
                id: ItemId::provider(&id),
                name: artist.name,
                cover: artist.cover_large,
                ..SavedArtist::default()
            };
            Item::Artist {
                artist: accounts.copier(slug).artist(&card),
            }
        }
        Linked::Station(id) => {
            let stations = signed
                .features
                .get::<dyn Stations>()
                .context("the provider plays no stations")?;
            let station = stations.station(&id).await?;
            return Ok(accounts.copier(slug).item(&GenreItem::Station(station)));
        }
        Linked::User(id) => {
            let Some(profiles) = signed.features.get::<dyn Profiles>() else {
                return Ok(None);
            };
            let account = profiles.account(&id).await?;
            Item::Account {
                account: accounts.copier(slug).account(&account),
            }
        }
        Linked::Jam(_) | Linked::Short => return Ok(None),
    }))
}

/// What sono.rs is asked for the universal link of an item by. An album or an artist with an
/// `address` is found by it alone, so its name is left empty rather than loaded.
async fn lookup(
    accounts: &Accounts,
    slug: &str,
    signed: &Signed,
    kind: ItemKind,
    id: &str,
    address: Option<&str>,
) -> Result<Lookup> {
    Ok(match kind {
        ItemKind::Album if address.is_some() => Lookup::Album {
            title: String::new(),
            artist: String::new(),
        },
        ItemKind::Artist if address.is_some() => Lookup::Artist {
            name: String::new(),
        },
        ItemKind::Track => {
            let known = accounts.pooled(slug, &[id.to_owned()]).pop();
            let track = match known {
                Some(track) => track,
                None => signed.api.track(id).await?,
            };
            Lookup::Song(SongRef::of(&track).context("the song has no name to look up")?)
        }
        ItemKind::Album => {
            let album = signed.api.album(id).await?.album;
            let artist = album
                .artist_refs
                .first()
                .map(|artist| artist.name.clone())
                .unwrap_or(album.artists);
            Lookup::Album {
                title: album.name,
                artist,
            }
        }
        ItemKind::Artist => Lookup::Artist {
            name: signed.api.artist(id).await?.name,
        },
        ItemKind::Playlist => anyhow::bail!("a playlist has no universal link"),
    })
}

/// The item `text` links to on `slug` itself, and the words to search for with it. Nothing for text
/// that is no such link, or whose page does not load.
pub(crate) async fn searched(
    accounts: &Accounts,
    slug: &str,
    text: &str,
) -> Option<(Item, String)> {
    let (provider, linked) = read(&accounts.providers(), text)?;
    if provider.slug() != slug {
        return None;
    }
    let signed = accounts.arrived(slug).await.ok()?;
    let linked = match linked {
        Linked::Short => follow(&accounts.providers(), slug, text.trim()).await?,
        linked => linked,
    };
    let found = async {
        // A search lists music, so an account that puts some out is found as the artist it is.
        let linked = links::as_music(linked, &signed.features).await?;
        item(accounts, slug, &signed, linked).await
    };
    let found = found
        .await
        .inspect_err(|error| log::warn!("links: a searched link failed: {error:#}"))
        .ok()??;
    let name = match &found {
        Item::Track { track } => format!("{} {}", track.name, track.artists),
        Item::Album { album } => album.name.clone(),
        Item::Playlist { playlist } => playlist.name.clone(),
        Item::Artist { artist } => artist.name.clone(),
        Item::Genre { genre } => genre.name.clone(),
        Item::Station { station } => station.name.clone(),
        Item::Account { account } => account.name.clone(),
    };
    Some((found, name))
}

#[uniffi::export]
impl Sonora {
    /// Whether `text` is a link to somewhere other than `provider`, which a search of that account
    /// cannot answer.
    pub fn leads_elsewhere(&self, provider: String, text: String) -> bool {
        own(&text).is_some()
            || read(&self.accounts.providers(), &text)
                .is_some_and(|(owner, _)| owner.slug() != provider)
    }

    /// Finds what a link points at. Nothing is opened, the item says which account it belongs to.
    pub async fn open_link(&self, text: String) -> Result<LinkAnswer, CoreError> {
        let accounts = self.accounts.clone();
        self.run(async move {
            let text = match own(&text) {
                Some(Own::Bare) => return Ok(LinkAnswer::Bare),
                Some(Own::Unreadable) => return Ok(LinkAnswer::Nowhere),
                Some(Own::Open(target)) => target,
                None => text,
            };
            let Some((provider, mut linked)) = read(&accounts.providers(), &text) else {
                return Ok(LinkAnswer::Nowhere);
            };
            let slug = provider.slug();
            accounts.opened(slug).await;
            let Some(signed) = accounts.member(slug)? else {
                return Ok(LinkAnswer::SignIn {
                    service: provider.name().to_owned(),
                });
            };
            if linked == Linked::Short {
                match follow(&accounts.providers(), slug, text.trim()).await {
                    Some(found) => linked = found,
                    None => return Ok(LinkAnswer::Nowhere),
                }
            }
            let found = item(&accounts, slug, &signed, linked).await?;
            Ok(found.map_or(LinkAnswer::Nowhere, |item| LinkAnswer::Item { item }))
        })
        .await
    }

    /// How an item can be shared, without asking anyone.
    pub fn share_ways(&self, provider: String, kind: ItemKind, id: String) -> ShareWays {
        let Ok(signed) = self.accounts.signed(&provider) else {
            return ShareWays::default();
        };
        let page = signed.api.share_url(kind.into(), &id);
        ShareWays {
            on_request: page.is_none() && signed.features.has::<dyn ServerShares>(),
            page,
            universal: kind != ItemKind::Playlist,
        }
    }

    /// Makes a link that has to be asked for: the sono.rs one with `universal`, or one of the
    /// server's own. The page of a sono.rs link is prepared behind it for whoever opens it.
    pub async fn share_link(
        &self,
        provider: String,
        kind: ItemKind,
        id: String,
        universal: bool,
    ) -> Result<String, CoreError> {
        let accounts = self.accounts.clone();
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            if !universal {
                let shares = signed
                    .features
                    .get::<dyn ServerShares>()
                    .context("the server shares nothing")?;
                return shares.server_share(kind.into(), &id).await;
            }
            // Only the page of a public service means anything to sono.rs.
            let public = signed.features.has::<PublicService>();
            let address = public
                .then(|| signed.api.share_url(kind.into(), &id))
                .flatten();
            let lookup =
                lookup(&accounts, &provider, &signed, kind, &id, address.as_deref()).await?;
            let link = universal::resolve(lookup, address).await?;
            tokio::spawn(universal::warm(link.clone()));
            Ok(link)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_of_its_own_opens_what_it_carries() {
        let inner = "https://music.youtube.com/watch?v=abc";
        let link = "sonora://open?url=https%3A%2F%2Fmusic.youtube.com%2Fwatch%3Fv%3Dabc";
        assert_eq!(own(link), Some(Own::Open(inner.into())));
        assert_eq!(own("sonora://OPEN?url=x"), Some(Own::Open("x".into())));
        assert_eq!(own(inner), None);
        assert_eq!(own("sonora is a player"), None);
    }

    #[test]
    fn a_bare_link_only_raises_the_app() {
        for link in ["sonora:", "sonora://", "sonora://open", "sonora://open/"] {
            assert_eq!(own(link), Some(Own::Bare), "{link}");
        }
        for link in ["sonora://theme/abc", "sonora://open/album"] {
            assert_eq!(own(link), Some(Own::Unreadable), "{link}");
        }
    }

    #[test]
    fn links_are_read_by_the_provider_they_belong_to() {
        let providers: Vec<Arc<dyn MusicProvider>> = vec![
            Arc::new(youtube::YouTubeProvider::new()),
            Arc::new(deezer::DeezerProvider::new()),
        ];
        let read =
            |text: &str| read(&providers, text).map(|(owner, linked)| (owner.slug(), linked));
        assert_eq!(
            read(" https://music.youtube.com/watch?v=dQw4w9WgXcQ "),
            Some(("youtube", Linked::Track("dQw4w9WgXcQ".into())))
        );
        assert_eq!(
            read("https://www.deezer.com/en/album/302127"),
            Some(("deezer", Linked::Album("302127".into())))
        );
        assert_eq!(read("never gonna give you up"), None);
    }
}
