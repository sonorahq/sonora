//! Playlists the listener makes and changes. One change is made at a time, and a guest makes none.

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use music::cover::{self, Unusable};
use music::features::{FixedCovers, PlaylistCovers, PlaylistOrder, PlaylistVisibility};
use music::{Features, ItemId, TrackId};

use crate::library::Libraries;
use crate::models::Playlist;
use crate::opened::Opened;
use crate::session::Signed;
use crate::{CoreError, Sonora};

/// What the listener may do to one playlist.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct PlaylistRights {
    /// Whether songs can be added and removed.
    pub songs: bool,
    pub order: bool,
    /// Whether it can be renamed and deleted.
    pub edit: bool,
    pub cover: bool,
    /// Whether the cover can be taken off again.
    pub cover_off: bool,
    pub visibility: bool,
}

#[derive(Debug, uniffi::Error)]
pub enum PlaylistError {
    /// Another change is not done yet.
    Running,
    /// The account is a guest's.
    SignedOut,
    /// The service could not be reached.
    Offline,
    PictureTooLarge,
    NotAPicture,
    Failed {
        message: String,
    },
}

impl std::fmt::Display for PlaylistError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Running => f.write_str("another change is still running"),
            Self::SignedOut => f.write_str("nobody is signed in"),
            Self::Offline => f.write_str("the service could not be reached"),
            Self::PictureTooLarge => f.write_str("the picture is too large"),
            Self::NotAPicture => f.write_str("the file is not a picture"),
            Self::Failed { message } => f.write_str(message),
        }
    }
}

impl std::error::Error for PlaylistError {}

impl From<anyhow::Error> for PlaylistError {
    fn from(error: anyhow::Error) -> Self {
        match cover::unusable(&error) {
            Some(Unusable::TooLarge) => Self::PictureTooLarge,
            Some(Unusable::Unopenable | Unusable::NotAPicture) => Self::NotAPicture,
            None => match format!("{error:#}") {
                message if music::trouble::offline(&message) => Self::Offline,
                message => Self::Failed { message },
            },
        }
    }
}

/// What an edit does to a playlist's cover.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum CoverChange {
    Keep,
    /// Puts a JPEG, PNG or WebP picture on it.
    Replace {
        image: Vec<u8>,
    },
    Remove,
}

/// The cover of a playlist after an edit.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct EditedPlaylist {
    pub cover: Option<String>,
    /// Whether that cover can be taken off.
    pub cover_off: bool,
}

/// What the account may do to `playlist`, by what its provider offers and whose it is.
pub(crate) fn rights_of(playlist: &music::Playlist, signed: &Signed) -> PlaylistRights {
    match signed.account.authenticated {
        true => rights(playlist, &signed.features),
        false => PlaylistRights::default(),
    }
}

fn rights(playlist: &music::Playlist, features: &Features) -> PlaylistRights {
    let owned = playlist.owned;
    let songs = playlist.takes_tracks();
    let cover = owned && features.has::<dyn PlaylistCovers>();
    PlaylistRights {
        songs,
        order: songs && features.has::<dyn PlaylistOrder>(),
        edit: owned,
        cover,
        cover_off: cover && !features.has::<FixedCovers>() && playlist.cover_origin.removable(),
        visibility: owned && features.has::<dyn PlaylistVisibility>(),
    }
}

/// The ids in `ids` once each, in order.
fn distinct(ids: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter(|id| !id.is_empty() && seen.insert(id.clone()))
        .collect()
}

/// The songs of `seen` once every copy of the `removed` ones is gone, in the same order.
fn remaining(mut seen: Vec<String>, removed: &[String]) -> Vec<String> {
    seen.retain(|id| !removed.contains(id));
    seen
}

fn text(song: &music::Track) -> String {
    song.id.as_ref().map(TrackId::to_string).unwrap_or_default()
}

/// `songs` in the order `wanted` names them. A song that is there twice is taken twice, and one
/// `wanted` leaves out is gone.
fn ordered(songs: Vec<music::Track>, wanted: &[String]) -> Vec<music::Track> {
    let mut held: HashMap<String, VecDeque<music::Track>> = HashMap::new();
    for song in songs {
        held.entry(text(&song)).or_default().push_back(song);
    }
    wanted
        .iter()
        .filter_map(|id| held.get_mut(id)?.pop_front())
        .collect()
}

#[uniffi::export]
impl Sonora {
    /// The ids of an album's songs, for adding the whole of it to a playlist.
    pub async fn album_track_ids(
        &self,
        provider: String,
        id: String,
    ) -> Result<Vec<String>, CoreError> {
        let signed = self.accounts.arrived(&provider).await?;
        self.run(async move {
            let tracks = signed.api.album_tracks(&id).await?;
            Ok(distinct(
                tracks
                    .iter()
                    .filter_map(|track| Some(track.id.as_ref()?.to_string()))
                    .collect(),
            ))
        })
        .await
    }

    /// Reads a playlist whose songs have changed and gives it its new picture where the library
    /// lists it. Many services draw it from the songs.
    pub async fn redraw_playlist(
        &self,
        provider: String,
        id: String,
    ) -> Result<Playlist, CoreError> {
        let signed = self.accounts.signed(&provider)?;
        let (accounts, pages) = (self.accounts.clone(), self.pages.clone());
        self.run(async move {
            let list = pages
                .opened
                .playlist(&accounts, &provider, &signed, &id)
                .await?
                .playlist
                .clone();
            if list.cover.is_some() {
                pages.library.amend_playlists(&provider, &signed, |lists| {
                    if let Some(row) = lists.iter_mut().find(|row| row.id == list.id) {
                        row.cover.clone_from(&list.cover);
                    }
                });
            }
            Ok(accounts.copier(&provider).playlist(&list))
        })
        .await
    }

    /// Those of `track_ids` the playlist holds already.
    pub async fn playlist_holds(
        &self,
        provider: String,
        id: String,
        track_ids: Vec<String>,
    ) -> Result<Vec<String>, CoreError> {
        let signed = self.accounts.arrived(&provider).await?;
        self.run(async move {
            let mut answers = signed.api.playlist_memberships(&[(id, 0)]).await;
            let held = answers
                .pop()
                .context("the provider did not answer")??
                .tracks;
            Ok(track_ids
                .into_iter()
                .filter(|id| held.contains(&TrackId::from(id.as_str())))
                .collect())
        })
        .await
    }

    /// Makes a playlist with `track_ids` in it.
    pub async fn create_playlist(
        &self,
        provider: String,
        name: String,
        track_ids: Vec<String>,
    ) -> Result<Playlist, PlaylistError> {
        let accounts = self.accounts.clone();
        let slug = provider.clone();
        self.change(
            provider,
            None,
            move |signed| async move {
                let ids = distinct(track_ids);
                let id = signed.api.create_playlist(&name).await?;
                if !ids.is_empty() {
                    signed.api.add_tracks_to_playlist(&id, &ids).await?;
                }
                // A service may take a moment before it lists what it just made.
                let made = match signed.api.playlist(&id).await {
                    Ok(detail) => detail.playlist,
                    Err(error) => {
                        log::warn!("playlists: the new playlist cannot be read yet: {error:#}");
                        music::Playlist {
                            id: ItemId::provider(&id),
                            name,
                            owned: true,
                            track_count: ids.len() as u32,
                            ..Default::default()
                        }
                    }
                };
                Ok(made)
            },
            |shelves, made| {
                shelves
                    .library
                    .amend_playlists(shelves.slug, shelves.signed, |lists| {
                        lists.retain(|list| list.id != made.id);
                        lists.insert(0, made.clone());
                    });
            },
        )
        .await
        .map(|made| accounts.copier(&slug).playlist(&made))
    }

    pub async fn add_to_playlist(
        &self,
        provider: String,
        id: String,
        track_ids: Vec<String>,
    ) -> Result<(), PlaylistError> {
        let ids = distinct(track_ids);
        let (changed, count) = (id.clone(), ids.len() as u32);
        self.change(
            provider,
            Some(id.clone()),
            move |signed| async move { signed.api.add_tracks_to_playlist(&id, &ids).await },
            move |shelves, ()| {
                // Where the service puts them is only known once it is asked again.
                shelves.opened.forget_playlist(shelves.slug, &changed);
                shelves.amend(&changed, |list| list.track_count += count);
            },
        )
        .await
    }

    /// Takes every copy of the songs out of the playlist.
    pub async fn remove_from_playlist(
        &self,
        provider: String,
        id: String,
        track_ids: Vec<String>,
    ) -> Result<(), PlaylistError> {
        let ids = distinct(track_ids);
        let (changed, gone) = (id.clone(), ids.clone());
        self.change(
            provider,
            Some(id.clone()),
            move |signed| async move { signed.api.remove_tracks_from_playlist(&id, &ids).await },
            move |shelves, ()| {
                let left = shelves.opened.amend_songs(shelves.slug, &changed, |songs| {
                    songs.retain(|song| !gone.contains(&text(song)));
                });
                shelves.amend(&changed, |list| {
                    let fewer = list.track_count.saturating_sub(gone.len() as u32);
                    list.track_count = left.map_or(fewer, |left| left as u32);
                });
            },
        )
        .await
    }

    /// Saves an edited list of songs: takes out `removed` and puts the rest in the order `wanted`.
    /// `seen` is the whole playlist as it stood before the edit.
    pub async fn arrange_playlist(
        &self,
        provider: String,
        id: String,
        seen: Vec<String>,
        removed: Vec<String>,
        wanted: Vec<String>,
    ) -> Result<(), PlaylistError> {
        let (changed, order) = (id.clone(), wanted.clone());
        self.change(
            provider,
            Some(id.clone()),
            move |signed| async move {
                let left = remaining(seen, &removed);
                if !removed.is_empty() {
                    signed
                        .api
                        .remove_tracks_from_playlist(&id, &distinct(removed.clone()))
                        .await?;
                }
                if left != wanted {
                    let order = signed
                        .features
                        .get::<dyn PlaylistOrder>()
                        .context("the order is fixed")?;
                    order.reorder_playlist(&id, &left, &wanted).await?;
                }
                Ok(())
            },
            move |shelves, ()| {
                shelves.opened.amend_songs(shelves.slug, &changed, |songs| {
                    *songs = ordered(std::mem::take(songs), &order)
                });
                shelves.amend(&changed, |list| list.track_count = order.len() as u32);
            },
        )
        .await
    }

    /// Renames a playlist, changes its cover or both. A `name` left out stays as it is.
    pub async fn edit_playlist(
        &self,
        provider: String,
        id: String,
        name: Option<String>,
        cover: CoverChange,
    ) -> Result<Option<EditedPlaylist>, PlaylistError> {
        let (changed, renamed) = (id.clone(), name.clone());
        self.change(
            provider,
            Some(id.clone()),
            move |signed| async move {
                let image = match cover {
                    CoverChange::Keep => {
                        if let Some(name) = name {
                            signed.api.rename_playlist(&id, &name).await?;
                        }
                        return Ok(None);
                    }
                    CoverChange::Replace { image } => Some(image),
                    CoverChange::Remove => None,
                };
                let covers = signed
                    .features
                    .get::<dyn PlaylistCovers>()
                    .context("the cover is fixed")?;
                let cover = covers
                    .edit_playlist_appearance(&id, name.as_deref(), image.as_deref())
                    .await?;
                let cover_off = image.is_some() && !signed.features.has::<FixedCovers>();
                Ok(Some(EditedPlaylist { cover, cover_off }))
            },
            move |shelves, edited| {
                shelves.edit(&changed, |list| {
                    if let Some(name) = &renamed {
                        list.name.clone_from(name);
                    }
                    if let Some(edited) = edited {
                        list.cover.clone_from(&edited.cover);
                    }
                });
            },
        )
        .await
    }

    pub async fn set_playlist_public(
        &self,
        provider: String,
        id: String,
        public: bool,
    ) -> Result<(), PlaylistError> {
        let changed = id.clone();
        self.change(
            provider,
            Some(id.clone()),
            move |signed| async move {
                let visibility = signed
                    .features
                    .get::<dyn PlaylistVisibility>()
                    .context("the visibility is fixed")?;
                visibility.set_playlist_public(&id, public).await
            },
            move |shelves, ()| shelves.edit(&changed, |list| list.public = public),
        )
        .await
    }

    pub async fn delete_playlist(&self, provider: String, id: String) -> Result<(), PlaylistError> {
        let gone = id.clone();
        self.change(
            provider,
            Some(id.clone()),
            move |signed| async move { signed.api.delete_playlist(&id).await },
            move |shelves, ()| {
                shelves.opened.forget_playlist(shelves.slug, &gone);
                shelves
                    .library
                    .amend_playlists(shelves.slug, shelves.signed, |lists| {
                        lists.retain(|list| list.id.as_str() != gone);
                    });
            },
        )
        .await
    }
}

/// The lists the pages show, which take in each change once the provider made it.
struct Shelves<'a> {
    slug: &'a str,
    signed: &'a Arc<Signed>,
    library: &'a Arc<Libraries>,
    opened: &'a Opened,
}

impl Shelves<'_> {
    /// Changes a playlist where the library lists it.
    fn amend(&self, id: &str, amend: impl FnOnce(&mut music::Playlist)) {
        self.library
            .amend_playlists(self.slug, self.signed, |lists| {
                if let Some(list) = lists.iter_mut().find(|list| list.id.as_str() == id) {
                    amend(list);
                    list.revision = None;
                }
            });
    }

    /// Changes a playlist where the library lists it and on its own page.
    fn edit(&self, id: &str, edit: impl Fn(&mut music::Playlist)) {
        self.opened.amend(self.slug, id, &edit);
        self.amend(id, edit);
    }
}

impl Sonora {
    /// Runs one change to the playlists of `provider`, unless another one is under way, and brings
    /// the lists in step with `after`. The playlist `id` is read anew when the change fails, since
    /// a part of it may have gone through.
    async fn change<T, F, W, A>(
        &self,
        provider: String,
        id: Option<String>,
        work: F,
        after: A,
    ) -> Result<T, PlaylistError>
    where
        T: Send + 'static,
        F: FnOnce(Arc<Signed>) -> W + Send + 'static,
        W: Future<Output = Result<T>> + Send + 'static,
        A: FnOnce(Shelves<'_>, &T) + Send + 'static,
    {
        let signed = self
            .accounts
            .arrived(&provider)
            .await
            .map_err(|_| PlaylistError::SignedOut)?;
        if !signed.account.authenticated {
            return Err(PlaylistError::SignedOut);
        }
        let turn = self
            .changes
            .clone()
            .try_lock_owned()
            .map_err(|_| PlaylistError::Running)?;
        let (library, opened) = (self.pages.library.clone(), self.pages.opened.clone());
        let downloads = self.downloads.clone();
        let answer = self
            .run(async move {
                let _turn = turn;
                let done = work(signed.clone()).await;
                match (&done, id) {
                    (Ok(done), _) => {
                        downloads.touched(&provider);
                        after(
                            Shelves {
                                slug: &provider,
                                signed: &signed,
                                library: &library,
                                opened: &opened,
                            },
                            done,
                        )
                    }
                    (Err(_), Some(id)) => opened.forget_playlist(&provider, &id),
                    // It may be there without its songs.
                    (Err(_), None) => library.reread_playlists(&provider, &signed),
                }
                Ok(done.map_err(|error| {
                    log::warn!("playlists: a change failed: {error:#}");
                    PlaylistError::from(error)
                }))
            })
            .await;
        answer.unwrap_or_else(|error| {
            Err(PlaylistError::Failed {
                message: error.to_string(),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use music::CoverOrigin;

    use super::*;

    /// A provider with every playlist feature.
    struct Able;

    #[async_trait]
    impl PlaylistCovers for Able {
        async fn edit_playlist_appearance(
            &self,
            _: &str,
            _: Option<&str>,
            _: Option<&[u8]>,
        ) -> Result<Option<String>> {
            unreachable!()
        }
    }

    #[async_trait]
    impl PlaylistOrder for Able {
        async fn reorder_playlist(&self, _: &str, _: &[String], _: &[String]) -> Result<()> {
            unreachable!()
        }
    }

    #[async_trait]
    impl PlaylistVisibility for Able {
        async fn set_playlist_public(&self, _: &str, _: bool) -> Result<()> {
            unreachable!()
        }
    }

    fn able() -> Features {
        Features::default()
            .with::<dyn PlaylistCovers>(Arc::new(Able))
            .with::<dyn PlaylistOrder>(Arc::new(Able))
            .with::<dyn PlaylistVisibility>(Arc::new(Able))
    }

    fn own() -> music::Playlist {
        music::Playlist {
            owned: true,
            ..Default::default()
        }
    }

    fn texts(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    #[test]
    fn a_playlist_of_ones_own_takes_every_change_its_provider_makes() {
        let all = PlaylistRights {
            songs: true,
            order: true,
            edit: true,
            cover: true,
            cover_off: true,
            visibility: true,
        };
        assert_eq!(rights(&own(), &able()), all);
        let bare = PlaylistRights {
            songs: true,
            edit: true,
            ..Default::default()
        };
        assert_eq!(rights(&own(), &Features::default()), bare);
    }

    #[test]
    fn somebody_elses_playlist_takes_songs_only_together() {
        let theirs = music::Playlist::default();
        assert_eq!(rights(&theirs, &able()), PlaylistRights::default());
        let shared = music::Playlist {
            collaborative: true,
            ..theirs
        };
        assert_eq!(
            rights(&shared, &able()),
            PlaylistRights {
                songs: true,
                order: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn a_playlist_with_rules_keeps_its_songs() {
        let ruled = rights(
            &music::Playlist {
                read_only: true,
                ..own()
            },
            &able(),
        );
        assert!(!ruled.songs && !ruled.order);
        assert!(ruled.edit);
    }

    #[test]
    fn only_a_picture_of_ones_own_comes_off() {
        let given = music::Playlist {
            cover_origin: CoverOrigin::Provider,
            ..own()
        };
        assert!(!rights(&given, &able()).cover_off);
        assert!(!rights(&own(), &able().fact(FixedCovers)).cover_off);
    }

    #[test]
    fn a_removed_song_goes_with_every_copy() {
        let seen = texts(&["a", "b", "a", "c"]);
        assert_eq!(remaining(seen, &texts(&["a"])), texts(&["b", "c"]));
        assert_eq!(distinct(texts(&["a", "", "b", "a"])), texts(&["a", "b"]));
    }

    #[test]
    fn an_edited_list_is_put_in_order_from_what_is_held() {
        let songs = ["a", "b", "a", "c"];
        let held = songs
            .map(|id| music::Track {
                id: Some(TrackId::from(id)),
                ..Default::default()
            })
            .to_vec();
        let now: Vec<_> = ordered(held, &texts(&["c", "a", "a"]))
            .iter()
            .map(text)
            .collect();
        assert_eq!(now, ["c", "a", "a"]);
    }

    #[test]
    fn a_picture_that_does_not_fit_is_told_from_a_refusal() {
        let too_large = anyhow::Error::from(Unusable::TooLarge).context("the cover");
        assert!(matches!(
            PlaylistError::from(too_large),
            PlaylistError::PictureTooLarge
        ));
        assert!(matches!(
            PlaylistError::from(anyhow::anyhow!("no")),
            PlaylistError::Failed { .. }
        ));
        let away = anyhow::anyhow!("connection refused").context("could not write the playlist");
        assert!(matches!(PlaylistError::from(away), PlaylistError::Offline));
    }
}
