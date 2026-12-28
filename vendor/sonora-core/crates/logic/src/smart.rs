//! The rules of smart shuffle, which mixes songs a shuffled collection lacks in with its own.
//! [`crate::queue::Order`] decides where they go, and this decides where they come from.

use anyhow::{Context as _, Result};
use music::features::{CollectionRadio, Radio, SmartShuffle};
use music::{Features, MusicApi, RadioSeed, Track};

use crate::station::{self, dry_after, ran_dry};

/// What recommendations are drawn for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mixed {
    /// A playlist by its provider's id.
    Playlist(String),
    /// Songs by their provider's ids, for a collection no provider builds a radio from, such as
    /// the saved songs.
    Songs(Vec<String>),
}

/// Where the next recommendations come from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// The provider's own recommendations, or the radio when it has none.
    #[default]
    Provider,
    /// The collection's radio, from its start or from a continuation.
    Radio(Option<station::Next>),
}

/// How far the recommendations for one collection have been drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Supply {
    next: Option<Source>,
    /// How many draws in a row brought nothing new.
    dry: u8,
    /// Whether anything new came since the supply last started from its beginning.
    fruitful: bool,
}

impl Default for Supply {
    fn default() -> Self {
        Self {
            next: Some(Source::default()),
            dry: 0,
            fruitful: false,
        }
    }
}

impl Supply {
    /// A supply there is nothing to draw from.
    pub fn spent() -> Self {
        Self {
            next: None,
            ..Self::default()
        }
    }

    /// What to draw from next, or `None` once nothing new is left.
    pub fn next(&self) -> Option<&Source> {
        self.next.as_ref()
    }

    /// Notes a draw that brought `fresh` songs the queue had not heard and goes on at `next`. A
    /// supply that ran out starts over, since the radio is seeded differently each time, unless
    /// the whole of it brought nothing new.
    pub fn landed(&mut self, fresh: usize, next: Option<Source>) {
        self.dry = dry_after(self.dry, fresh);
        self.fruitful |= fresh > 0;
        self.next = match next {
            _ if ran_dry(self.dry) => None,
            None if self.fruitful => {
                self.fruitful = false;
                Some(Source::default())
            }
            next => next,
        };
    }
}

/// Whether a provider with `features` can recommend songs to mix in.
pub fn offered(features: &Features) -> bool {
    features.has::<dyn SmartShuffle>() || features.has::<dyn Radio>()
}

/// Draws recommendations for `mixed` from `source`, with where the next ones come from. The
/// provider's own come first, and the radio of the collection follows them or stands in when
/// there are none.
pub async fn draw(
    client: &dyn MusicApi,
    features: &Features,
    mixed: &Mixed,
    source: Source,
) -> Result<(Vec<Track>, Option<Source>)> {
    let from = match source {
        Source::Radio(from) => from,
        Source::Provider => {
            if let Mixed::Playlist(id) = mixed
                && let Some(tracks) = recommended(features, id).await
            {
                let next = features.has::<dyn Radio>().then_some(Source::Radio(None));
                return Ok((tracks, next));
            }
            None
        }
    };
    let radio = features
        .get::<dyn Radio>()
        .context("the provider seeds no radio")?;
    let (tracks, next) = match mixed {
        Mixed::Playlist(id) => {
            let native = features.get::<dyn CollectionRadio>();
            station::collection_radio(
                client,
                &*radio,
                native.as_deref(),
                RadioSeed::Playlist,
                id,
                from.as_ref(),
            )
            .await?
        }
        Mixed::Songs(songs) => station::songs_radio(&*radio, songs, from.as_ref()).await?,
    };
    Ok((tracks, next.map(|next| Source::Radio(Some(next)))))
}

/// The provider's own recommendations for a playlist, or `None` when it has none to give.
async fn recommended(features: &Features, playlist_id: &str) -> Option<Vec<Track>> {
    let smart = features.get::<dyn SmartShuffle>()?;
    match smart.recommendations(playlist_id).await {
        Ok(tracks) => Some(tracks).filter(|tracks| !tracks.is_empty()),
        Err(error) => {
            log::warn!("smart shuffle: no recommendations for {playlist_id}: {error:#}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Source, Supply};
    use crate::station::DRY_LIMIT;

    #[test]
    fn a_supply_that_ran_out_starts_over_once_it_brought_something() {
        let mut supply = Supply::default();
        supply.landed(5, Some(Source::Radio(None)));
        supply.landed(0, None);
        assert_eq!(supply.next(), Some(&Source::Provider));
        supply.landed(0, None);
        assert_eq!(supply.next(), None);
    }

    #[test]
    fn a_supply_that_keeps_bringing_nothing_is_let_go() {
        let mut supply = Supply::default();
        for _ in 0..DRY_LIMIT {
            assert!(supply.next().is_some());
            supply.landed(0, Some(Source::Radio(None)));
        }
        assert_eq!(supply.next(), None);
    }
}
