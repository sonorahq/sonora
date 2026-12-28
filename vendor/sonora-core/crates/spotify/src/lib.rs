pub mod auth;

mod ai;
mod albums;
mod artists;
mod client;
mod collection;
mod connect;
mod credits;
mod feeds;
mod folders;
mod links;
mod lyrics;
mod playback;
mod playlists;
mod profiles;
mod search;
mod session;
mod smart;
mod streams;
mod wire;

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;

use crate::playback::Factory;
use music::features::{
    AccountFollows, AiMarks, ArtistBios, Circles, CollectionRadio, DownloadGap, Downloads,
    EditorsPicks, FolderEdits, IsrcLookup, Keeps, NewReleases, Pins, Playcounts, PlaylistCovers,
    PlaylistFolders, PlaylistOrder, PlaylistVisibility, Profiles, PublicService, Qualities, Radio,
    ServiceIds, SmartShuffle,
};
use music::{Features, MusicApi as _, MusicProvider, PlaybackFactory, ProviderSession, Shape};

pub use auth::AuthConfig;
pub use client::SpotifyClient;
pub use lyrics::SpotifyLyrics;
pub use spotiffi::auth::finish_renewals;

pub struct SpotifyProvider {
    account: Arc<auth::Account>,
    browser_confirmation: fn() -> String,
}

impl SpotifyProvider {
    /// The smallest copy of a Spotify cover, portrait or playlist picture that covers `edge` physical
    /// pixels, for the artwork cache. It is larger than the one the url names when that one is too
    /// small. `None` when the url already fits or Spotify's image server did not hand it out.
    pub fn thumbnail_at(cover: &str, edge: u32) -> Option<String> {
        wire::thumbnail_at(cover, edge)
    }

    /// The copy lists show of a cover or portrait whose url names a smaller one, as versions before
    /// kept them. `None` for every other url.
    pub fn listed_at(cover: &str) -> Option<String> {
        wire::listed_at(cover)
    }

    /// The large copy of an album cover, worked out without an account. `None` for a url Spotify's
    /// image server did not hand out.
    pub fn large_at(cover: &str) -> Option<String> {
        wire::cover_at(cover, music::CoverSize::Large)
    }

    pub fn new(config: AuthConfig) -> Self {
        Self {
            account: Arc::new(auth::Account::new(config)),
            browser_confirmation: String::new,
        }
    }

    pub fn from_env() -> Self {
        Self::new(AuthConfig::from_env())
    }

    /// Supplies the browser confirmation in the application's current language.
    pub fn with_browser_confirmation(mut self, message: fn() -> String) -> Self {
        self.browser_confirmation = message;
        self
    }

    /// Looks up lyrics with the same Spotify session as playback and browsing.
    pub fn lyrics(&self) -> SpotifyLyrics {
        SpotifyLyrics::with_account(self.account.clone())
    }

    async fn session(&self, session: session::Session) -> Result<ProviderSession> {
        let client = Arc::new(SpotifyClient::new(session.clone()));
        let profile = client.profile().await?;
        let marks = Arc::new(ai::Marks::new(session.clone()));
        let recommendations = Arc::new(smart::Recommendations::new(session.clone()));
        let playback = Arc::new(Factory::new(session));
        let features = Features::default()
            .fact(ArtistBios)
            .with::<dyn Radio>(client.clone())
            .with::<dyn CollectionRadio>(client.clone())
            .with::<dyn SmartShuffle>(recommendations)
            .with::<dyn NewReleases>(client.clone())
            .with::<dyn EditorsPicks>(client.clone())
            .with::<dyn Pins>(client.clone())
            .with::<dyn PlaylistCovers>(client.clone())
            .with::<dyn PlaylistOrder>(client.clone())
            .with::<dyn PlaylistVisibility>(client.clone())
            .with::<dyn PlaylistFolders>(client.clone())
            .with::<dyn FolderEdits>(client.clone())
            .with::<dyn IsrcLookup>(client.clone())
            .with::<dyn AiMarks>(marks)
            .with::<dyn Profiles>(client.clone())
            .with::<dyn Circles>(client.clone())
            .with::<dyn AccountFollows>(client.clone())
            .fact(Playcounts)
            .fact(Keeps)
            .fact(Downloads)
            .fact(DownloadGap(playback::DOWNLOAD_GAP))
            .fact(Qualities(playback::QUALITIES))
            .fact(PublicService {
                domain: "spotify.com",
                ids: ServiceIds::Spotify,
            });
        Ok(ProviderSession {
            profile,
            api: client,
            playback,
            shape: Shape::Saved,
            authenticated: true,
            features,
        })
    }
}

#[async_trait]
impl MusicProvider for SpotifyProvider {
    fn name(&self) -> &'static str {
        "Spotify"
    }

    fn slug(&self) -> &'static str {
        "spotify"
    }

    fn network_probe(&self) -> Option<futures::future::BoxFuture<'static, bool>> {
        Some(Box::pin(spotiffi::reachable()))
    }

    fn public_art(&self) -> bool {
        true
    }

    fn soloist(&self) -> bool {
        soloist::supported()
    }

    fn link(&self, link: &str) -> Option<music::link::Linked> {
        links::read(link)
    }

    fn sign_in_options(&self) -> Vec<music::SignIn> {
        vec![music::SignIn::Default]
    }

    fn abandon(&self) {
        self.account.cancel_login();
    }

    fn stored(&self) -> bool {
        self.account.config.stored()
    }

    /// Plays vault downloads directly through Sonora's shared audio engine.
    fn offline_playback(&self) -> Option<Arc<dyn PlaybackFactory>> {
        if !self.stored() {
            return None;
        }
        Some(playback::offline())
    }

    async fn restore(&self) -> Result<Option<ProviderSession>> {
        let Some(session) = self.account.session().await? else {
            return Ok(None);
        };
        self.session(session).await.map(Some)
    }

    async fn sign_in(
        &self,
        _method: music::SignIn,
        prompt: music::PromptSink,
        _input: music::InputSource,
    ) -> Result<ProviderSession> {
        let message = (self.browser_confirmation)();
        let session = self.account.login(prompt, &message).await?;
        self.session(session).await
    }

    /// Clears Sonora's Spotify login. Soloist keeps its separately paired login.
    fn sign_out(&self) {
        self.account.forget();
    }
}
