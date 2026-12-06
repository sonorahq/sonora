use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use music::{
    Features, InputSource, MusicApi, MusicProvider, PlaybackFactory, PromptSink, ProviderSession,
    Shape, SignIn, SignInFailure, SignInProblem, WebSignIn,
};

/// The provider accounts a host can use and the one currently signed in.
///
/// A session owns no UI state, settings database or network runtime. The host decides where the
/// remembered provider slug is kept and on which runtime `restore` and `sign_in` are awaited.
pub struct Session {
    providers: Vec<Arc<dyn MusicProvider>>,
    active: Option<usize>,
    account: Option<ProviderSession>,
}

/// What a host lists about one provider before signing in.
#[derive(Clone, Debug)]
pub struct ProviderInfo {
    pub slug: &'static str,
    pub name: &'static str,
    /// The provider family this account belongs to. It differs from `slug` only for providers
    /// that keep several accounts.
    pub kind: &'static str,
    pub sign_in_options: Vec<SignIn>,
    pub stored: bool,
    pub stored_guest: bool,
    pub account_name: Option<String>,
    pub location: Option<String>,
    pub active: bool,
    pub protected: bool,
    pub soloist: bool,
    pub keeps_several: bool,
    pub web_sign_in: Option<WebSignIn>,
}

impl Session {
    /// Builds a session over `providers`, expanding the extra stored accounts a provider exposes
    /// through `siblings` in the same order the desktop app uses.
    pub fn new(providers: Vec<Arc<dyn MusicProvider>>) -> Self {
        let providers = providers
            .into_iter()
            .flat_map(|provider| {
                let siblings = provider.siblings();
                std::iter::once(provider).chain(siblings)
            })
            .collect();
        Self {
            providers,
            active: None,
            account: None,
        }
    }

    /// Every provider account, in the order the host passed the providers.
    pub fn providers(&self) -> impl Iterator<Item = ProviderInfo> + '_ {
        self.providers
            .iter()
            .enumerate()
            .map(|(index, provider)| ProviderInfo {
                slug: provider.slug(),
                name: provider.name(),
                kind: provider.kind(),
                sign_in_options: provider.sign_in_options(),
                stored: provider.stored(),
                stored_guest: provider.stored_guest(),
                account_name: provider.account_name(),
                location: provider.location(),
                active: self.active == Some(index),
                protected: provider.protected(),
                soloist: provider.soloist(),
                keeps_several: provider.keeps_several(),
                web_sign_in: provider.web_sign_in(),
            })
    }

    /// The provider object named `slug`, for host-specific operations this crate does not wrap,
    /// such as choosing server libraries or scanning local folders.
    pub fn provider(&self, slug: &str) -> Option<Arc<dyn MusicProvider>> {
        self.providers
            .iter()
            .find(|provider| provider.slug() == slug)
            .cloned()
    }

    /// The active provider's slug, `None` before a restore or sign-in succeeds.
    pub fn active_slug(&self) -> Option<&'static str> {
        self.active.map(|index| self.providers[index].slug())
    }

    /// The signed-in provider session, `None` while signed out.
    pub fn account(&self) -> Option<&ProviderSession> {
        self.account.as_ref()
    }

    /// Takes the signed-in provider session out of this session, leaving it signed out. A host
    /// that keeps the account in its own state can then drive it directly.
    pub fn take_account(&mut self) -> Option<ProviderSession> {
        self.active = None;
        self.account.take()
    }

    /// The active account's API client.
    pub fn api(&self) -> Option<Arc<dyn MusicApi>> {
        self.account.as_ref().map(|account| account.api.clone())
    }

    /// The active account's playback factory.
    pub fn playback(&self) -> Option<Arc<dyn PlaybackFactory>> {
        self.account
            .as_ref()
            .map(|account| account.playback.clone())
    }

    /// What the active account's provider can do beyond listing and playing.
    pub fn features(&self) -> Option<&Features> {
        self.account.as_ref().map(|account| &account.features)
    }

    /// What the active account's library is made of.
    pub fn shape(&self) -> Option<Shape> {
        self.account.as_ref().map(|account| account.shape)
    }

    /// Restores the stored sign-in of the provider named `slug`.
    ///
    /// `Ok(false)` means the provider has nothing stored. A stored sign-in the provider rejects
    /// is an error instead, since the host has to ask for a fresh one. An existing active session
    /// is left untouched in either case, so a caller can try providers in order without losing
    /// the one that already restored.
    pub async fn restore(&mut self, slug: &str) -> Result<bool> {
        let index = self.index(slug)?;
        let provider = self.providers[index].clone();
        let stored = provider.stored();
        let Some(account) = provider
            .restore()
            .await
            .with_context(|| format!("cannot restore {}", provider.name()))?
        else {
            if stored {
                let error: anyhow::Error = SignInFailure(SignInProblem::Credentials).into();
                return Err(error.context(format!(
                    "the stored {} sign-in is no longer usable",
                    provider.name()
                )));
            }
            return Ok(false);
        };
        self.active = Some(index);
        self.account = Some(account);
        Ok(true)
    }

    /// Restores the first provider with a stored sign-in, in provider order.
    ///
    /// A provider whose restore fails does not stop later providers from being tried. If none
    /// restores and at least one failed, the failures are returned together; if none had anything
    /// stored, the answer is `Ok(None)`.
    pub async fn restore_any(&mut self) -> Result<Option<&'static str>> {
        let mut failures = Vec::new();
        for index in 0..self.providers.len() {
            if !self.providers[index].stored() {
                continue;
            }
            let slug = self.providers[index].slug();
            match self.restore(slug).await {
                Ok(true) => return Ok(Some(slug)),
                Ok(false) => {}
                Err(error) => failures.push(format!("{slug}: {error:#}")),
            }
        }
        if failures.is_empty() {
            return Ok(None);
        }
        bail!(
            "no stored provider session could be restored: {}",
            failures.join("; ")
        )
    }

    /// Signs the provider named `slug` in and makes it active.
    ///
    /// The prompt and input channel are the provider contract's own, so a terminal, native mobile
    /// UI or daemon can surface browser urls, device codes and account choices however it needs
    /// to.
    pub async fn sign_in(
        &mut self,
        slug: &str,
        method: SignIn,
        prompt: PromptSink,
        input: InputSource,
    ) -> Result<()> {
        let index = self.index(slug)?;
        let provider = self.providers[index].clone();
        let account = provider
            .sign_in(method, prompt, input)
            .await
            .with_context(|| format!("cannot sign in to {}", provider.name()))?;
        self.active = Some(index);
        self.account = Some(account);
        Ok(())
    }

    /// Signs out the active provider. Answers whether there was one.
    pub fn sign_out(&mut self) -> bool {
        let Some(index) = self.active else {
            return false;
        };
        self.providers[index].sign_out();
        self.active = None;
        self.account = None;
        true
    }

    fn index(&self, slug: &str) -> Result<usize> {
        self.providers
            .iter()
            .position(|provider| provider.slug() == slug)
            .with_context(|| format!("unknown music provider '{slug}'"))
    }
}
