//! Apple Music on the phone. The catalogue, the library and the sign-in are the desktop app's own
//! crate. Its playback is not: that one opens tracks with the Widevine module of a computer, which
//! iOS has none of, so on the phone Apple's own players play them (see `systemplayer.rs`).

use anyhow::Result;
use apple::AppleProvider;
use async_trait::async_trait;
use music::{InputSource, MusicProvider, PromptSink, ProviderSession, SignIn, WebSignIn};

use crate::systemplayer;

/// The slug of Apple Music's account.
pub(crate) const SLUG: &str = "apple";

/// The desktop's provider with its playback swapped.
pub(crate) struct PhoneApple(AppleProvider);

impl PhoneApple {
    pub fn new() -> Self {
        Self(AppleProvider::new())
    }
}

/// Gives a session Apple's players. The page behind them signs in with the token the provider just
/// stored or read.
fn on_the_phone(session: ProviderSession) -> ProviderSession {
    let token = apple::account().unwrap_or_default();
    ProviderSession {
        playback: systemplayer::factory(token),
        ..session
    }
}

#[async_trait]
impl MusicProvider for PhoneApple {
    fn name(&self) -> &'static str {
        self.0.name()
    }

    fn slug(&self) -> &'static str {
        SLUG
    }

    fn sign_in_options(&self) -> Vec<SignIn> {
        self.0.sign_in_options()
    }

    fn stored(&self) -> bool {
        self.0.stored()
    }

    fn reach(&self) -> Option<String> {
        self.0.reach()
    }

    fn public_art(&self) -> bool {
        self.0.public_art()
    }

    fn link(&self, link: &str) -> Option<music::link::Linked> {
        self.0.link(link)
    }

    fn web_sign_in(&self) -> Option<WebSignIn> {
        self.0.web_sign_in()
    }

    async fn restore(&self) -> Result<Option<ProviderSession>> {
        Ok(self.0.restore().await?.map(on_the_phone))
    }

    async fn sign_in(
        &self,
        method: SignIn,
        prompt: PromptSink,
        input: InputSource,
    ) -> Result<ProviderSession> {
        let session = self.0.sign_in(method, prompt, input).await?;
        // The listener is here now, and later a song may start with the phone locked.
        systemplayer::ask();
        Ok(on_the_phone(session))
    }

    /// Forgets the account, and stops the players that play with it.
    fn sign_out(&self) {
        self.0.sign_out();
        systemplayer::forget();
    }
}
