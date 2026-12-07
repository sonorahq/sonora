use std::time::{Duration, Instant};

use gpui::{Context, Entity, Task};
use music::features::SearchHistory as ProviderHistory;
use music::{GenreItem, Searched, SearchedKind};

use crate::search::{AlbumHit, ArtistHit, PlaylistHit};
use crate::settings::AppSettings;
use crate::{Hit, Io, Session, SessionEvent, Shelf, join};

/// How long a read of the provider's history is trusted before the search page asks again.
const FRESH: Duration = Duration::from_secs(60);

/// Keeps Sonora's search history and the one the streaming provider keeps on its servers the
/// same. A pick or a removal here is sent to the provider, and the provider's list replaces the
/// streaming picks whenever the search page opens, so a search made in the provider's own app
/// shows up here too. Without the feature the history stays Sonora's own.
pub struct SearchHistory {
    session: Entity<Session>,
    settings: Entity<AppSettings>,
    io: Io,
    load: Option<Task<()>>,
    loaded_at: Option<Instant>,
    /// The last change sent to the provider. Each change waits for the one before it, so the
    /// provider sees them in the order they were made.
    write: Option<Task<()>>,
}

impl SearchHistory {
    pub fn new(
        session: Entity<Session>,
        settings: Entity<AppSettings>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, _| match event {
            SessionEvent::SignedIn | SessionEvent::SignedOut => {
                this.load = None;
                this.write = None;
                this.loaded_at = None;
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();
        Self {
            session,
            settings,
            io,
            load: None,
            loaded_at: None,
            write: None,
        }
    }

    /// Reads the provider's history again unless a read is under way or one landed within the
    /// last minute. The entity notifies once the picks are replaced.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.load.is_some() || self.loaded_at.is_some_and(|at| at.elapsed() < FRESH) {
            return;
        }
        let session = self.session.read(cx);
        let (Some(history), Some(slug)) = (provider(session), session.streaming_slug()) else {
            return;
        };
        let pending = self.write.take();
        let io = self.io.clone();
        self.load = Some(cx.spawn(async move |this, cx| {
            if let Some(pending) = pending {
                pending.await;
            }
            let read = join(io.spawn(async move { history.searched().await })).await;
            this.update(cx, |this, cx| {
                this.load = None;
                let entries = match read {
                    Ok(entries) => entries,
                    Err(error) => {
                        log::warn!("search history: {error:#}");
                        return;
                    }
                };
                this.loaded_at = Some(Instant::now());
                let entries = picks(entries, jiff::Timestamp::now().as_millisecond());
                this.settings
                    .update(cx, |settings, cx| settings.mirror_picks(slug, entries, cx));
                cx.notify();
            })
            .ok();
        }));
    }

    /// Tells the provider the listener picked `hit` out of a search.
    pub(crate) fn remember(&mut self, hit: &Hit, cx: &mut Context<Self>) {
        self.send(hit, true, cx);
    }

    /// Tells the provider to drop `hit` from its history.
    pub(crate) fn forget(&mut self, hit: &Hit, cx: &mut Context<Self>) {
        self.send(hit, false, cx);
    }

    fn send(&mut self, hit: &Hit, keep: bool, cx: &mut Context<Self>) {
        if hit.is_local() {
            return;
        }
        let Some(history) = provider(self.session.read(cx)) else {
            return;
        };
        let (Some(kind), Some(id)) = (kind(hit), hit.id().map(|id| id.into_owned())) else {
            return;
        };
        let previous = self.write.take();
        let io = self.io.clone();
        self.write = Some(cx.spawn(async move |_, _| {
            if let Some(previous) = previous {
                previous.await;
            }
            let sent = join(io.spawn(async move {
                match keep {
                    true => history.remember_searched(kind, &id).await,
                    false => history.forget_searched(kind, &id).await,
                }
            }))
            .await;
            if let Err(error) = sent {
                log::warn!("search history: {error:#}");
            }
        }));
    }
}

fn provider(session: &Session) -> Option<std::sync::Arc<dyn ProviderHistory>> {
    session
        .features_of(Shelf::Streaming)
        .get::<dyn ProviderHistory>()
}

fn kind(hit: &Hit) -> Option<SearchedKind> {
    match hit {
        Hit::Song(_) => Some(SearchedKind::Song),
        Hit::Album(_) => Some(SearchedKind::Album),
        Hit::Artist(_) => Some(SearchedKind::Artist),
        Hit::Playlist(_) => Some(SearchedKind::Playlist),
        Hit::Station(_) => None,
    }
}

/// Turns the provider's entries into picks with a time each, newest first. An entry the
/// provider gave no time sits just below the one before it, counting down from `now`.
fn picks(entries: Vec<Searched>, now: i64) -> Vec<(Hit, i64)> {
    let mut last = now;
    entries
        .into_iter()
        .filter_map(|entry| {
            last = entry.at.unwrap_or(last - 1);
            Some((hit(entry.item)?, last))
        })
        .collect()
}

fn hit(item: GenreItem) -> Option<Hit> {
    Some(match item {
        GenreItem::Track(track) => Hit::Song(Box::new(track)),
        GenreItem::Album(album) => Hit::Album(AlbumHit {
            id: album.id,
            name: album.name,
            artists: album.artists,
            artist_refs: album.artist_refs,
            cover: album.cover,
            year: album.year,
        }),
        GenreItem::Artist(artist) => Hit::Artist(ArtistHit {
            name: artist.name,
            id: Some(artist.id),
            cover: artist.cover,
            saved: 0,
        }),
        GenreItem::Playlist(playlist) => Hit::Playlist(PlaylistHit {
            id: playlist.id,
            name: playlist.name,
            owner: playlist.owner,
            cover: playlist.cover,
        }),
        GenreItem::Genre(_) => return None,
    })
}
