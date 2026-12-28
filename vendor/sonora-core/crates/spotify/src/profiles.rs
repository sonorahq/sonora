use std::collections::{HashMap, HashSet};

use crate::session::Session;
use anyhow::{Context as _, Result};
use async_trait::async_trait;

use crate::{SpotifyClient, auth::sign_in_error, collection, wire};
use music::features::{AccountFollows, Circles, Profiles};
use music::{
    Circle, Contributor, Follower, GenreItem, ItemId, Page, Pages, Playlist, SHELF, SavedArtist,
    UserDetail, UserProfile, UserShelf, UserShelfKind, escape,
};
use percent_encoding::percent_decode_str;
use spotiffi::proto::extended_metadata::{ExtensionKind, IdentityProfile};
use spotiffi::proto::user_profile_view::{
    ListedProfile, Profile, PublicPlaylist, RecentlyPlayedArtist,
};

const USER_PREFIX: &str = "spotify:user:";
const PLAYLIST_PREFIX: &str = "spotify:playlist:";
const ARTIST_PREFIX: &str = "spotify:artist:";
/// How many public playlists come along with a profile. The rest take a request of their own.
const PLAYLISTS: u32 = 50;
const PROFILE_BATCH: usize = 100;

pub(super) fn username(uri: &str) -> &str {
    uri.strip_prefix(USER_PREFIX).unwrap_or(uri)
}

#[async_trait]
impl Profiles for SpotifyClient {
    async fn user(&self, user_id: &str) -> Result<UserDetail> {
        read(&self.session, user_id).await
    }

    async fn account(&self, user_id: &str) -> Result<Contributor> {
        let id = username(user_id);
        contributors(&self.session, HashSet::from([id.to_owned()]))
            .await
            .remove(id)
            .with_context(|| format!("cannot read who {id} is"))
    }
}

#[async_trait]
impl Circles for SpotifyClient {
    /// Spotify hands out a whole list at once, so it arrives as a single page.
    async fn circle(&self, user_id: &str, circle: Circle) -> Result<Pages<Follower>> {
        let id = username(user_id);
        let api = self.session.api();
        let listed = match circle {
            Circle::Followers => api.followers(id).await,
            Circle::Following => api.following(id).await,
        }
        .map_err(sign_in_error)
        .with_context(|| format!("cannot read the accounts around {id}"))?;
        let items: Vec<_> = listed.profiles.into_iter().filter_map(follower).collect();
        let (sink, pages) = tokio::sync::mpsc::channel(1);
        let total = Some(items.len());
        sink.try_send(Ok(Page { total, items })).ok();
        Ok(pages)
    }
}

#[async_trait]
impl AccountFollows for SpotifyClient {
    async fn set_user_followed(&self, user_id: &str, followed: bool) -> Result<()> {
        let id = username(user_id);
        let uri = format!("{USER_PREFIX}{}", escape::component(id));
        self.session
            .api()
            .set_following(&[&uri], followed)
            .await
            .map_err(sign_in_error)
            .with_context(|| format!("cannot change whether {id} is followed"))
    }
}

async fn read(session: &Session, user_id: &str) -> Result<UserDetail> {
    let id = username(user_id);
    let mut found = session
        .api()
        .profile(id, PLAYLISTS, SHELF as u32)
        .await
        .map_err(sign_in_error)
        .with_context(|| format!("cannot read the profile of {id}"))?;
    let listed = found.public_playlists.len();
    if found.total_public_playlists_count > Some(listed as u64) {
        let rest = UserShelfKind::PLAYLISTS.saturating_sub(listed) as u32;
        match session
            .api()
            .public_playlists(id, listed as u32, rest)
            .await
        {
            Ok(more) => found.public_playlists.extend(more.public_playlists),
            Err(error) => log::warn!("spotify: cannot read every playlist of a profile: {error:#}"),
        }
    }
    Ok(detail(id, found, session.username()))
}

/// The page of the account `id`, as the account `me` sees it.
fn detail(id: &str, found: Profile, me: &str) -> UserDetail {
    let name = match found.name.is_empty() {
        true => id.to_owned(),
        false => found.name,
    };
    // a profile also lists the playlists of others its account saved in public
    let (made, saved): (Vec<_>, Vec<_>) = found
        .public_playlists
        .into_iter()
        .filter_map(|playlist| listed(playlist, me))
        .partition(|playlist| playlist.owner_id.is_empty() || playlist.owner_id == id);
    let artists = found
        .recently_played_artists
        .into_iter()
        .filter_map(recent_artist)
        .collect();
    let shelves = [
        UserShelf::of(UserShelfKind::Playlists, made, GenreItem::Playlist),
        UserShelf::of(UserShelfKind::RecentArtists, artists, GenreItem::Artist),
        UserShelf::of(UserShelfKind::SavedPlaylists, saved, GenreItem::Playlist),
    ];

    UserDetail {
        handle: Some(found.social_handle).filter(|handle| !handle.is_empty() && *handle != name),
        about: Some(found.bio.trim().to_owned()).filter(|bio| !bio.is_empty()),
        who: Contributor {
            id: id.to_owned(),
            name,
            avatar: wire::playlist_image(&found.image_url),
        },
        url: Some(format!(
            "https://open.spotify.com/user/{}",
            escape::component(id)
        )),
        banner: None,
        followers: found.followers_count,
        following: found.following_count,
        followed: (id != me).then_some(found.is_following),
        artist: None,
        shelves: shelves.into_iter().flatten().collect(),
    }
}

/// Uses the username when the signed-in profile is unavailable.
pub async fn own(session: &Session) -> UserProfile {
    let id = session.username();
    let found = contributors(session, HashSet::from([id.to_owned()]))
        .await
        .remove(id);
    if let Some(profile) = &found {
        session.remember_display_name(&profile.name);
    }
    let (display_name, avatar) = found
        .map(|profile| (profile.name, profile.avatar))
        .unwrap_or_else(|| (id.to_owned(), None));
    UserProfile {
        display_name,
        avatar,
        id: id.to_owned(),
        page: Some(id.to_owned()),
    }
}

/// Loads compact names and avatars in metadata batches.
pub async fn contributors(session: &Session, ids: HashSet<String>) -> HashMap<String, Contributor> {
    let uris: Vec<_> = ids
        .into_iter()
        .filter(|id| !id.is_empty())
        .map(|id| format!("{USER_PREFIX}{id}"))
        .collect();
    let kind = ExtensionKind::UserProfile;
    collection::project_batch(session, &uris, &[kind], PROFILE_BATCH, true, |data, uri| {
        Some(contributor(uri, collection::take(data, kind, uri)?))
    })
    .await
    .unwrap_or_default()
    .into_values()
    .map(|profile| (profile.id.clone(), profile))
    .collect()
}

/// Projects the compact profile shared by playlist owners and contributors.
pub(super) fn contributor(uri: &str, profile: IdentityProfile) -> Contributor {
    let id = username(uri);
    let name = profile
        .name
        .as_ref()
        .map(|name| name.value.as_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(id)
        .to_owned();
    let avatar = profile
        .images
        .iter()
        .filter_map(|image| Some((image.width, wire::playlist_image(&image.url)?)))
        .max_by_key(|(width, _)| *width)
        .map(|(_, url)| url);
    Contributor {
        id: id.to_owned(),
        name,
        avatar,
    }
}

/// Resolves the displayed owner from the same profiles used for contributor credits.
pub(super) async fn playlist_owners<'a>(
    session: &Session,
    playlists: impl IntoIterator<Item = &'a mut Playlist>,
) {
    let playlists: Vec<_> = playlists.into_iter().collect();
    let own_name = session.display_name();
    let ids = playlists
        .iter()
        .filter(|playlist| own_name.is_none() || playlist.owner_id != session.username())
        .map(|playlist| playlist.owner_id.clone())
        .collect();
    let known = contributors(session, ids).await;
    for playlist in playlists {
        if let Some(name) = own_name.filter(|_| playlist.owner_id == session.username()) {
            name.clone_into(&mut playlist.owner);
        } else if let Some(owner) = known.get(&playlist.owner_id) {
            playlist.owner.clone_from(&owner.name);
        } else if playlist.owner.is_empty() {
            playlist.owner.clone_from(&playlist.owner_id);
        }
    }
}

fn listed(found: PublicPlaylist, me: &str) -> Option<Playlist> {
    let id = found
        .uri
        .strip_prefix(PLAYLIST_PREFIX)
        .filter(|id| !id.is_empty() && !found.name.is_empty())?;
    let owner_id = account_id(&found.owner_uri);

    Some(Playlist {
        id: ItemId::provider(id),
        name: found.name,
        owner: match found.owner_name.is_empty() {
            true => owner_id.clone(),
            false => found.owner_name,
        },
        owned: owner_id == me,
        owner_id,
        public: true,
        cover: wire::playlist_image(&found.image_url),
        ..Playlist::default()
    })
}

fn recent_artist(found: RecentlyPlayedArtist) -> Option<SavedArtist> {
    Some(SavedArtist {
        id: ItemId::provider(found.uri.strip_prefix(ARTIST_PREFIX)?),
        name: found.name,
        cover: wire::playlist_image(&found.image_url),
        added_at: None,
    })
}

/// Reads a person or an artist out of the one list Spotify keeps both in.
fn follower(found: ListedProfile) -> Option<Follower> {
    let artist = found.uri.strip_prefix(ARTIST_PREFIX);
    let id = match artist {
        Some(id) => id.to_owned(),
        None => account_id(found.uri.strip_prefix(USER_PREFIX)?),
    };
    Some(Follower {
        artist: artist.map(ItemId::provider),
        who: Contributor {
            name: match found.name.is_empty() {
                true => id.clone(),
                false => found.name,
            },
            avatar: wire::playlist_image(&found.image_url),
            id,
        },
    })
}

/// The username an account's uri names. A uri escapes the characters an old username may hold,
/// and every other place gives the username plain.
fn account_id(uri: &str) -> String {
    percent_decode_str(username(uri))
        .decode_utf8_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_tells_its_own_playlists_from_the_saved_ones() {
        let playlist = |id: &str, owner: &str| PublicPlaylist {
            uri: format!("{PLAYLIST_PREFIX}{id}"),
            name: id.to_owned(),
            owner_uri: format!("{USER_PREFIX}{owner}"),
            ..PublicPlaylist::default()
        };
        let found = || Profile {
            public_playlists: vec![playlist("made", "old%20name"), playlist("saved", "other")],
            ..Profile::default()
        };
        let page = detail("old name", found(), "listener");
        let kinds: Vec<_> = page.shelves.iter().map(|shelf| shelf.kind).collect();
        assert_eq!(
            kinds,
            [UserShelfKind::Playlists, UserShelfKind::SavedPlaylists]
        );
        assert_eq!(page.followed, Some(false));
        assert_eq!(detail("old name", found(), "old name").followed, None);
    }

    #[test]
    fn a_followed_list_mixes_artists_and_people() {
        let listed = |uri: &str| {
            follower(ListedProfile {
                uri: uri.to_owned(),
                ..ListedProfile::default()
            })
        };
        let artist = listed("spotify:artist:a").unwrap();
        assert_eq!(artist.artist, Some(ItemId::provider("a")));
        let person = listed("spotify:user:b%2Fc").unwrap();
        assert_eq!((person.who.id.as_str(), person.artist), ("b/c", None));
        assert_eq!(listed("spotify:show:d"), None);
    }
}
