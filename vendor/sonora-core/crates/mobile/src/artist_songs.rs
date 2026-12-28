//! The page that lists every song of an artist, or the listener's favorites among them.

use music::{ItemId, Track};

use crate::arrange::{self, Arrangement, Likes, SongContext};
use crate::library::{ListState, SongList};
use crate::{CoreError, Sonora};

/// The listener's favorites that name the artist `id`.
fn favorites<'a>(liked: &'a [Track], id: &'a str) -> impl Iterator<Item = &'a Track> {
    liked.iter().filter(move |track| {
        let mut artists = track.artist_refs.iter();
        artists.any(|artist| artist.id.as_ref().map(ItemId::as_str) == Some(id))
    })
}

#[uniffi::export]
impl Sonora {
    /// The songs of an artist, sorted and filtered, newest release first when no order is chosen.
    /// The list is empty and `loading` until `finish_artist_songs` is through, since songs that
    /// came in one by one would push the rest around. A list narrowed down to the listener's
    /// favorites has those from the start.
    pub async fn artist_songs(
        &self,
        provider: String,
        id: String,
        wanted: Arrangement,
    ) -> Result<SongList, CoreError> {
        let (accounts, library) = (self.accounts.clone(), self.pages.library.clone());
        let opened = self.pages.opened.clone();
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let catalog = opened.catalog(&provider, &signed);
            let known = catalog.pages.peek_artist_songs(&id);
            let releases = catalog.pages.peek_artist_releases(&id);
            let liked = library.known_likes(&provider, &signed).await;
            // a guest has no favorites to narrow the list down to
            let likes_songs = signed.account.authenticated;
            let arranged = tokio::task::spawn_blocking(move || {
                let whole = known.is_some();
                let songs = match whole || (wanted.sieve.favorites && likes_songs) {
                    true => {
                        let songs = known.map_or_else(Vec::new, |songs| songs.as_ref().clone());
                        music::with_favorites(songs, favorites(&liked, &id), &releases)
                    }
                    false => Vec::new(),
                };
                let likes: Likes<_> = favorites(&liked, &id)
                    .filter_map(|track| Some((track.id.clone()?, track.added_at)))
                    .collect();
                let context = SongContext {
                    arrival: None,
                    likes: likes_songs.then_some(&likes),
                };
                let state = ListState {
                    total: songs.len() as u32,
                    loading: !whole,
                    catalog: false,
                    choices: arrange::song_choices(&songs, &context),
                };
                let rows: Vec<Track> = arrange::songs(&songs, &wanted, &context)
                    .into_iter()
                    .map(|row| songs[row].clone())
                    .collect();
                SongList {
                    headings: arrange::song_headings(&rows, &wanted),
                    rows: accounts.copier(&provider).tracks(&rows),
                    state,
                }
            });
            Ok(arranged.await?)
        })
        .await
    }

    /// Reads every song of an artist, which `artist_songs` then has at hand for a while. Some
    /// services take a request for each album.
    pub async fn finish_artist_songs(&self, provider: String, id: String) -> Result<(), CoreError> {
        let (accounts, opened) = (self.accounts.clone(), self.pages.opened.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let catalog = opened.catalog(&provider, &signed);
            catalog.pages.artist_songs(&id).await.map(drop)
        })
        .await
    }
}
