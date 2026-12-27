//! Where the name of an account leads. Every place that shows one asks here, so a name is a link
//! exactly where there is a page behind it.

use gpui::{App, SharedString};
use music::Contributor;
use music::features::Profiles;
use router::Destination;
use state::{Shelf, Sonora};

/// The glyph of an account without a picture.
pub(crate) const PERSON: &str = "icons/user.svg";

/// The page of the account `id` on the provider of `shelf`, or `None` when that provider keeps no
/// pages for accounts or the account goes by no id. A name without a page is plain text.
pub(crate) fn account_page(id: &str, shelf: Shelf, cx: &App) -> Option<Destination> {
    let kept = Sonora::global(cx)
        .session
        .read(cx)
        .features_of(shelf)
        .has::<dyn Profiles>();
    (kept && !id.is_empty()).then(|| Destination::User(SharedString::from(id.to_owned())))
}

/// The page of whoever `added` a song. Only the streaming provider knows its contributors, so
/// that is where their page is.
pub(crate) fn contributor_page(added: &Contributor, cx: &App) -> Option<Destination> {
    account_page(&added.id, Shelf::Streaming, cx)
}

/// The signed-in account's own page. A guest and an offline run have none.
pub(crate) fn own_page(cx: &App) -> Option<Destination> {
    let session = Sonora::global(cx).session.read(cx);
    account_page(session.own_page()?, Shelf::Streaming, cx)
}

/// Whether `id` names the signed-in account.
pub(crate) fn own_account(id: &str, cx: &App) -> bool {
    Sonora::global(cx).session.read(cx).own_page() == Some(id)
}
