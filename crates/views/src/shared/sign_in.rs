//! What a provider's sign-in screen offers, the same on the login screen and in settings.

use gpui::SharedString;
use i18n::t;
use music::SignIn;

/// The choice of ways a provider can be signed in to.
pub(crate) trait SignInChoice: Sized {
    /// The ways a provider's screen lists out of `options`, guest mode last so it stands under
    /// the ways to sign in to an account. A provider already in guest mode, as `guest` says, is
    /// not offered it again, and a local path is not a way to sign in.
    fn offered(options: &[Self], guest: bool) -> Vec<Self>;

    /// How many buttons the method draws: the method itself, and the manual paste beside a
    /// cookie one. A provider that draws exactly one never opens the choice dialog.
    fn buttons(&self, web_sign_in: bool) -> usize;

    /// The word on a provider's row that has no account: one that offers guest mode says so
    /// too, so the way in without an account shows before the row is opened.
    fn offer(options: &[Self]) -> SharedString;
}

impl SignInChoice for SignIn {
    fn offered(options: &[Self], guest: bool) -> Vec<Self> {
        let mut methods: Vec<Self> = options
            .iter()
            .filter(|method| match method {
                Self::Default | Self::Secret | Self::Credentials { .. } => true,
                Self::Anonymous => !guest,
                Self::Path(_) => false,
            })
            .cloned()
            .collect();
        methods.sort_by_key(|method| matches!(method, Self::Anonymous));
        methods
    }

    fn buttons(&self, web_sign_in: bool) -> usize {
        let manual = matches!(self, Self::Secret);
        usize::from(!manual || web_sign_in) + usize::from(manual)
    }

    fn offer(options: &[Self]) -> SharedString {
        match options.contains(&Self::Anonymous) {
            true => t!("settings-provider-guest-sign-in"),
            false => t!("settings-provider-sign-in"),
        }
    }
}
