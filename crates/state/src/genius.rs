//! The listener's Genius account and the passages for the current song. Changing
//! sheets for the same track only realigns the passages already in memory.

use std::mem::DropGuard;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use gpui::{Context, Entity, Task};
use i18n::t;
use lyrics::annotations::{Explanations, align};
use music::{Annotation, AnnotationAccount, AnnotationSource, LyricsQuery, credentials};
use tokio::task::AbortHandle;

use crate::{Io, Lyrics, Network, Session, SessionEvent, join};

/// What the account row can show without exposing any credentials.
pub enum GeniusState<'a> {
    Off,
    Connecting,
    Connected(&'a str),
    Failed(&'static str),
}

/// An optional account, independent of the service playing the song.
pub struct Genius {
    source: Arc<dyn AnnotationSource>,
    lyrics: Entity<Lyrics>,
    account: Option<AnnotationAccount>,
    linking: Option<Task<()>>,
    failure: Option<&'static str>,
    song: Option<Song>,
}

/// A lookup belongs to one song, while its line numbers belong to just one sheet revision.
struct Song {
    query: LyricsQuery,
    loading: Option<Task<()>>,
    notes: Vec<Arc<Annotation>>,
    revision: u64,
    rows: Explanations,
}

impl Genius {
    pub(crate) fn new(
        source: Arc<dyn AnnotationSource>,
        lyrics: &Entity<Lyrics>,
        session: &Entity<Session>,
        network: &Entity<Network>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(lyrics, |this, _, cx| this.follow(cx)).detach();
        cx.observe(network, |this, _, cx| {
            if Network::offline(cx) {
                this.linking = None;
                cx.notify();
            }
            this.follow(cx);
        })
        .detach();
        cx.subscribe(session, |this, _, event, cx| {
            if matches!(event, SessionEvent::SignedOut) {
                this.song = None;
                cx.notify();
            }
        })
        .detach();

        let account = std::fs::read(file())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<AnnotationAccount>(&bytes).ok())
            .filter(|account| !account.token.is_empty());
        Self {
            source,
            lyrics: lyrics.clone(),
            account,
            linking: None,
            failure: None,
            song: None,
        }
    }

    pub fn state(&self) -> GeniusState<'_> {
        match (&self.account, &self.linking, self.failure) {
            (Some(account), _, _) => GeniusState::Connected(&account.name),
            (_, Some(_), _) => GeniusState::Connecting,
            (_, _, Some(key)) => GeniusState::Failed(key),
            _ => GeniusState::Off,
        }
    }

    pub fn redirect_uri(&self) -> &'static str {
        self.source.redirect_uri()
    }

    /// The browser only returns a code. Keep the token once Genius confirms whose it is.
    pub fn connect(&mut self, client_id: String, secret: String, cx: &mut Context<Self>) {
        if self.account.is_some() || self.linking.is_some() || Network::offline(cx) {
            return;
        }
        self.failure = None;
        let source = self.source.clone();
        let message = t!("settings-genius-return").to_string();
        let request = Io::global(cx).spawn(async move {
            source
                .connect(client_id.trim(), secret.trim(), &message)
                .await
        });
        let abort = DropGuard::new(request.abort_handle(), |handle: AbortHandle| handle.abort());
        self.linking = Some(cx.spawn(async move |this, cx| {
            let _abort = abort;
            let result = join(request).await;
            this.update(cx, |this, cx| {
                this.linking = None;
                match result.and_then(remember) {
                    Ok(account) => {
                        this.account = Some(account);
                        this.follow(cx);
                    }
                    Err(error) => {
                        log::warn!("genius: cannot connect: {error}");
                        this.failure = Some("settings-genius-failed");
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Stop the browser listener or forget the linked account and its current explanations.
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.linking = None;
        self.song = None;
        self.failure = None;
        if self.account.take().is_some() {
            credentials::remove(&file());
        }
        cx.notify();
    }

    /// Never show a previous sheet's explanations, even for one frame during a source change.
    pub fn explanations(&self, revision: u64) -> Option<&Explanations> {
        let song = self.song.as_ref()?;
        (song.revision == revision && !song.rows.is_empty()).then_some(&song.rows)
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let lyrics = self.lyrics.read(cx);
        let Some(query) = lyrics.annotation_query(cx).filter(|_| !Network::lost(cx)) else {
            if self.song.take().is_some() {
                cx.notify();
            }
            return;
        };
        let Some(account) = &self.account else { return };
        let revision = lyrics.revision();
        if let Some(song) = &mut self.song
            && song.query.asks_same(query)
        {
            if song.revision != revision
                && let Some(hit) = lyrics.current()
            {
                song.revision = revision;
                song.rows = align(&hit.lyrics, &song.notes);
                cx.notify();
            }
            return;
        }

        let source = self.source.clone();
        let token = account.token.clone();
        let search = query.clone();
        let request =
            Io::global(cx).spawn(async move { source.annotations(&token, &search).await });
        let abort = DropGuard::new(request.abort_handle(), |handle: AbortHandle| handle.abort());
        let query = query.clone();
        let loading = cx.spawn(async move |this, cx| {
            let _abort = abort;
            let result = join(request).await;
            this.update(cx, |this, cx| this.received(result, cx)).ok();
        });
        self.song = Some(Song {
            query,
            loading: Some(loading),
            notes: Vec::new(),
            revision,
            rows: Explanations::new(),
        });
        cx.notify();
    }

    /// A failed lookup never changes the lyrics. A revoked token needs a new sign-in.
    fn received(&mut self, result: Result<Vec<Annotation>>, cx: &mut Context<Self>) {
        let Some(song) = &mut self.song else { return };
        song.loading = None;
        let lyrics = self.lyrics.read(cx);
        if !lyrics
            .annotation_query(cx)
            .is_some_and(|query| song.query.asks_same(query))
        {
            return;
        }
        match result {
            Ok(notes) => {
                song.notes = notes.into_iter().map(Arc::new).collect();
                if let Some(hit) = lyrics.current() {
                    song.revision = lyrics.revision();
                    song.rows = align(&hit.lyrics, &song.notes);
                }
            }
            Err(error) => {
                if error
                    .downcast_ref::<reqwest::Error>()
                    .and_then(reqwest::Error::status)
                    == Some(reqwest::StatusCode::UNAUTHORIZED)
                {
                    self.disconnect(cx);
                    self.failure = Some("settings-genius-expired");
                } else {
                    log::debug!("genius: cannot load annotations");
                }
            }
        }
        cx.notify();
    }
}

fn file() -> PathBuf {
    credentials::dir("genius").join(credentials::FILE)
}

fn remember(account: AnnotationAccount) -> Result<AnnotationAccount> {
    credentials::write(&file(), &serde_json::to_vec(&account)?)?;
    Ok(account)
}
