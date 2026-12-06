//! A song's credits as Spotify's desktop credits dialog lists them.

use music::{Credit, CreditSection, ItemId};
use spotifyapis::proto::track_credits::TrackCredits;

/// Spotify's credits dialog as song page credits, one per role, then its sources.
pub(crate) fn credits(found: TrackCredits) -> Vec<Credit> {
    let mut credits = Vec::new();
    for group in found.role_credits {
        let title = group.role_title.to_ascii_lowercase();
        let section = match title.as_str() {
            "writers" => CreditSection::Writing,
            "producers" => CreditSection::Production,
            "performers" => CreditSection::Performance,
            other => CreditSection::of(other),
        };
        for artist in group.artists {
            let name = artist.name.trim();
            if name.is_empty() {
                continue;
            }
            let id = artist
                .uri
                .strip_prefix("spotify:artist:")
                .filter(|id| !id.is_empty())
                .map(ItemId::provider);
            let roles = match artist.subroles.is_empty() {
                true => vec![String::new()],
                false => artist.subroles,
            };
            credits.extend(roles.into_iter().map(|role| Credit {
                name: name.to_owned(),
                role: Credit::role_name(&role),
                id: id.clone(),
                section: Some(section),
            }));
        }
    }
    credits.extend(
        found
            .source_names
            .into_iter()
            .filter(|name| !name.trim().is_empty())
            .map(|name| Credit {
                name,
                section: Some(CreditSection::Source),
                ..Credit::default()
            }),
    );
    credits
}
