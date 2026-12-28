//! The pages of YouTube channels. Every account that made a channel has one on YouTube Music, with
//! its playlists, its videos and what it plays most when it shares that. A channel that puts out
//! music has its artist page under the same id.
//!
//! YouTube tells nobody who subscribes to a channel or what it subscribes to, only how many do.

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use music::features::{AccountFollows, Profiles};
use music::{
    Contributor, GenreItem, ItemId, Playlist, SHELF, Track, UserDetail, UserShelf, UserShelfKind,
    escape,
};
use serde_json::{Value, json};
use ytmusic::nav::Nav as _;
use ytmusic::{Client, parse};

use crate::client::{YouTubeClient, name_owned_playlist};
use crate::{comments, genres, subscriptions, wire};

/// The shelves of a channel's page by the titles YouTube gives them, which come in English
/// whatever the app speaks, since every request asks for that.
const SONGS_ON_REPEAT: &str = "Songs on repeat";
const VIDEOS_ON_REPEAT: &str = "Videos on repeat";
const ARTISTS_ON_REPEAT: &str = "Artists on repeat";
const PLAYLISTS_ON_REPEAT: &str = "Playlists on repeat";
const VIDEOS: &str = "Videos";
const PLAYLISTS: &str = "Playlists";
/// What the title of the playlists starts with on the page of an artist, whose name follows.
const PLAYLISTS_BY: &str = "Playlists by ";
/// The tab of a youtube.com channel that searches it, by far the smallest answer that carries
/// what the channel says about itself.
const SEARCH_TAB: &str = "EgZzZWFyY2jyBgQKAloA";

#[async_trait]
impl Profiles for YouTubeClient {
    async fn user(&self, user_id: &str) -> Result<UserDetail> {
        let (page, about) = tokio::join!(self.channel_page(user_id), self.about(user_id));
        let page = page?;
        let mut user = channel(&page, user_id).context("youtube has no such channel")?;
        let own = self.is_own(user_id);
        if own || !self.is_authenticated() {
            user.followed = None;
        }
        user.about = about
            .inspect_err(|error| log::warn!("youtube: cannot read about a channel: {error:#}"))
            .unwrap_or_default();

        let mut tracks = repeated(&page);
        let played = tracks.len();
        let (uploads, playlists) = tokio::join!(
            self.whole(shelf(&page, VIDEOS), SHELF, parse::two_row_video),
            self.whole(
                shelf(&page, PLAYLISTS),
                UserShelfKind::PLAYLISTS,
                parse::two_row_playlist
            ),
        );
        tracks.extend(uploads);
        self.hydrate_durations(&mut tracks).await;
        let mut top: Vec<Track> = tracks.into_iter().map(wire::track).collect();
        let uploads = top.split_off(played);
        let playlists = playlists
            .into_iter()
            .map(|playlist| credit(wire::playlist(playlist, own, true), &user.who))
            .collect();
        let top_playlists: Vec<Playlist> =
            cards(shelf(&page, PLAYLISTS_ON_REPEAT), parse::two_row_playlist)
                .into_iter()
                .map(|playlist| {
                    let mut playlist = wire::playlist(playlist, false, true);
                    name_owned_playlist(&mut playlist, &self.account);
                    playlist
                })
                .collect();
        let shelves = [
            UserShelf::of(UserShelfKind::TopTracks, top, GenreItem::Track),
            UserShelf::of(
                UserShelfKind::TopArtists,
                cards(shelf(&page, ARTISTS_ON_REPEAT), genres::artist),
                GenreItem::Artist,
            ),
            UserShelf::of(
                UserShelfKind::TopPlaylists,
                top_playlists,
                GenreItem::Playlist,
            ),
            UserShelf::of(UserShelfKind::Uploads, uploads, GenreItem::Track),
            UserShelf::of(UserShelfKind::Playlists, playlists, GenreItem::Playlist),
        ];
        user.shelves = shelves.into_iter().flatten().collect();
        Ok(user)
    }

    async fn account(&self, user_id: &str) -> Result<Contributor> {
        let page = self.channel_page(user_id).await?;
        let user = channel(&page, user_id).context("youtube has no such channel")?;
        Ok(user.who)
    }

    async fn artist_page(&self, user_id: &str) -> Result<Option<ItemId>> {
        let page = self.channel_page(user_id).await?;
        Ok(channel(&page, user_id).and_then(|user| user.artist))
    }
}

#[async_trait]
impl AccountFollows for YouTubeClient {
    /// Following a channel is subscribing to it, the same call that follows an artist.
    async fn set_user_followed(&self, user_id: &str, followed: bool) -> Result<()> {
        subscriptions::set_saved(self.api(), user_id, followed).await
    }
}

impl YouTubeClient {
    async fn channel_page(&self, id: &str) -> Result<Value> {
        self.api()
            .execute("browse", Client::Music, json!({ "browseId": id }))
            .await
            .context("cannot read a youtube channel")
    }

    /// What a channel says about itself, which youtube.com shows and YouTube Music leaves out.
    async fn about(&self, id: &str) -> Result<Option<String>> {
        let page = self
            .api()
            .execute_with(
                "browse",
                Client::Web,
                json!({ "browseId": id, "params": SEARCH_TAB }),
                false,
            )
            .await?;
        Ok(parse::find_renderer(&page, "channelMetadataRenderer")
            .and_then(|channel| channel.str_at(&["description"]))
            .map(str::trim)
            .filter(|about| !about.is_empty())
            .map(str::to_owned))
    }

    /// Everything `read` accepts on a shelf, up to `most`. A shelf holds ten cards and leads to a
    /// page with the rest, and the ten stand when that page cannot be read.
    async fn whole<T>(
        &self,
        shelf: Option<&Value>,
        most: usize,
        read: fn(&Value) -> Option<T>,
    ) -> Vec<T> {
        let mut shown = cards(shelf, read);
        shown.truncate(most);
        let Some(more) = shelf.and_then(more) else {
            return shown;
        };
        match self.grid(more, most, read).await {
            Ok(mut all) if all.len() > shown.len() => {
                all.truncate(most);
                all
            }
            Ok(_) => shown,
            Err(error) => {
                log::warn!("youtube: cannot read a whole shelf of a channel: {error:#}");
                shown
            }
        }
    }

    /// The items of the page `endpoint` opens, read a page at a time until there are `most`.
    async fn grid<T>(
        &self,
        endpoint: &Value,
        most: usize,
        read: fn(&Value) -> Option<T>,
    ) -> Result<Vec<T>> {
        let mut asked = json!({
            "browseId": endpoint["browseId"],
            "params": endpoint["params"],
        });
        let mut items = Vec::new();
        loop {
            let page = self.api().execute("browse", Client::Music, asked).await?;
            let known = items.len();
            items.extend(
                parse::find_renderers(&page, "musicTwoRowItemRenderer")
                    .into_iter()
                    .filter_map(read),
            );
            let next = subscriptions::next_page(&page)
                .filter(|_| items.len() > known && items.len() < most);
            let Some(token) = next else {
                return Ok(items);
            };
            asked = json!({ "continuation": token });
        }
    }
}

/// Who a channel page is about, without its shelves. Only the page of an artist opens with a
/// picture across it, and any other channel with an avatar over its banner.
fn channel(page: &Value, id: &str) -> Option<UserDetail> {
    let person = parse::find_renderer(page, "musicVisualHeaderRenderer");
    let header = person.or_else(|| parse::find_renderer(page, "musicImmersiveHeaderRenderer"))?;
    let picture = |part: &str| wire::cover(&parse::thumbnails(header.get(part)?));
    let (avatar, banner) = match person {
        Some(_) => (
            picture("foregroundThumbnail"),
            picture("thumbnail").map(|url| wire::channel_banner(&url)),
        ),
        None => (picture("thumbnail"), None),
    };
    let name = header.run_text(&["title"])?;
    let subscription = header.at(&["subscriptionButton", "subscribeButtonRenderer"]);
    Some(UserDetail {
        handle: handle(page).filter(|handle| handle.to_lowercase() != name.to_lowercase()),
        who: Contributor {
            id: id.to_owned(),
            name,
            avatar,
        },
        url: Some(format!(
            "https://music.youtube.com/channel/{}",
            escape::component(id)
        )),
        banner,
        followers: subscription
            .and_then(|button| button.run_text(&["subscriberCountText"]))
            .as_deref()
            .and_then(comments::count),
        followed: subscription
            .and_then(|button| button.get("subscribed"))
            .and_then(Value::as_bool),
        artist: person.is_none().then(|| ItemId::provider(id)),
        ..UserDetail::default()
    })
}

/// The handle of the channel a page is about. The page of a person spells it out in the line
/// that describes it to search engines, and the page of an artist only has it in its address,
/// which is left alone when it is percent-encoded.
fn handle(page: &Value) -> Option<String> {
    let about = parse::find_renderer(page, "microformatDataRenderer")?;
    let described = about
        .str_at(&["description"])
        .and_then(|text| text.rsplit(" • ").next());
    let address = about
        .str_at(&["urlCanonical"])
        .and_then(|url| url.rsplit('/').next())
        .filter(|name| !name.contains('%'));
    [described, address]
        .into_iter()
        .flatten()
        .find_map(|name| name.strip_prefix('@'))
        .map(str::to_owned)
}

/// The shelf of a channel page under `title`.
fn shelf<'a>(page: &'a Value, title: &str) -> Option<&'a Value> {
    let titled = |shelf: &&Value| {
        genres::shelf_title(shelf).is_some_and(|name| {
            name == title || title == PLAYLISTS && name.starts_with(PLAYLISTS_BY)
        })
    };
    parse::find_renderers(page, "musicCarouselShelfRenderer")
        .into_iter()
        .find(titled)
}

fn cards<T>(shelf: Option<&Value>, read: fn(&Value) -> Option<T>) -> Vec<T> {
    shelf
        .map(|shelf| shelf.items(&["contents"]).iter().filter_map(read).collect())
        .unwrap_or_default()
}

/// The page of the channel that lists a whole shelf. The videos of an artist lead to a playlist
/// instead, which is no list of cards.
fn more(shelf: &Value) -> Option<&Value> {
    shelf
        .at(&[
            "header",
            "musicCarouselShelfBasicHeaderRenderer",
            "moreContentButton",
            "buttonRenderer",
            "navigationEndpoint",
            "browseEndpoint",
        ])
        .filter(|endpoint| {
            endpoint
                .str_at(&["browseId"])
                .is_some_and(|id| id.starts_with("UC"))
        })
}

/// What the account plays most lately, the songs and then the videos.
fn repeated(page: &Value) -> Vec<ytmusic::Track> {
    let mut tracks: Vec<ytmusic::Track> = parse::find_renderers(page, "musicShelfRenderer")
        .into_iter()
        .filter(|shelf| shelf.run_text(&["title"]).as_deref() == Some(SONGS_ON_REPEAT))
        .flat_map(|shelf| shelf.items(&["contents"]))
        .filter_map(parse::list_item_track)
        .collect();
    for video in cards(shelf(page, VIDEOS_ON_REPEAT), parse::two_row_video) {
        if !tracks.iter().any(|track| track.video_id == video.video_id) {
            tracks.push(video);
        }
    }
    tracks
}

/// Names `who` on a playlist whose card credits nobody, as the listener's own cards do.
fn credit(mut playlist: Playlist, who: &Contributor) -> Playlist {
    if playlist.owner_id.is_empty() {
        playlist.owner = who.name.clone();
        playlist.owner_id = who.id.clone();
    }
    playlist
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Value {
        json!({ "runs": [{ "text": text }] })
    }

    fn pictures(url: &str) -> Value {
        json!({ "thumbnails": [{ "url": url, "width": 500, "height": 500 }] })
    }

    fn page(kind: &str, header: Value, described: &str, address: &str) -> Value {
        json!({
            "header": { kind: header },
            "microformat": { "microformatDataRenderer": {
                "description": described,
                "urlCanonical": format!("https://music.youtube.com/{address}"),
            } }
        })
    }

    #[test]
    fn only_a_page_with_an_artists_header_leads_to_an_artist() {
        let subscribe = json!({ "subscribeButtonRenderer": {
            "subscriberCountText": text("1.2K"),
            "subscribed": true,
        } });
        let person = page(
            "musicVisualHeaderRenderer",
            json!({
                "title": text("Someone"),
                "foregroundThumbnail": pictures("https://example.com/face"),
                "thumbnail": pictures("https://example.com/wide=w1000-h500"),
                "subscriptionButton": subscribe,
            }),
            "Profile • @some1",
            "@some1",
        );
        let person = channel(&person, "UCperson").unwrap();
        assert_eq!(person.who.id, "UCperson");
        assert_eq!(
            person.who.avatar.as_deref(),
            Some("https://example.com/face")
        );
        assert_eq!(
            person.banner.as_deref(),
            Some("https://example.com/wide=w2560-fcrop64=1,00005a57ffffa5a8")
        );
        assert_eq!(person.handle.as_deref(), Some("some1"));
        assert_eq!(
            (person.followers, person.followed),
            (Some(1200), Some(true))
        );
        assert_eq!(person.artist, None);

        let artist = page(
            "musicImmersiveHeaderRenderer",
            json!({
                "title": text("The Band"),
                "thumbnail": pictures("https://example.com/band"),
            }),
            "Artist • 5M monthly audience",
            "@%D0%B1",
        );
        let artist = channel(&artist, "UCband").unwrap();
        assert_eq!(
            artist.who.avatar.as_deref(),
            Some("https://example.com/band")
        );
        assert_eq!(artist.banner, None);
        assert_eq!(artist.handle, None);
        assert_eq!(artist.artist, Some(ItemId::provider("UCband")));

        assert_eq!(channel(&json!({ "microformat": {} }), "UCgone"), None);
    }

    #[test]
    fn a_shelf_leads_on_only_to_a_page_of_the_channel() {
        let shelf_of = |title: &str, id: &str| {
            json!({ "musicCarouselShelfRenderer": {
                "header": { "musicCarouselShelfBasicHeaderRenderer": {
                    "title": text(title),
                    "moreContentButton": { "buttonRenderer": { "navigationEndpoint": {
                        "browseEndpoint": { "browseId": id, "params": "rest" }
                    } } }
                } },
                "contents": []
            } })
        };
        let page = json!([
            shelf_of("Videos", "VLOLAKvideos"),
            shelf_of("Playlists by The Band", "UCband"),
        ]);

        assert!(more(shelf(&page, VIDEOS).unwrap()).is_none());
        assert!(more(shelf(&page, PLAYLISTS).unwrap()).is_some());
        assert!(shelf(&page, ARTISTS_ON_REPEAT).is_none());
    }
}
