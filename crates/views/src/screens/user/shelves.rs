//! An account's shelves in the shape the app draws the shelves of Home and genres from.

use logic::profile::title;
use music::{GenreSection, UserDetail};

/// The shelves of `user` in its provider's order, each titled by the Fluent key of its kind.
pub(super) fn sections(user: &UserDetail) -> Vec<GenreSection> {
    user.shelves
        .iter()
        .map(|shelf| GenreSection {
            title: title(shelf.kind).to_owned(),
            items: shelf.items.clone(),
            ..GenreSection::default()
        })
        .collect()
}
