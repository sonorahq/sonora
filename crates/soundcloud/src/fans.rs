//! Who played a track the most, and who of the people around the listener liked it, both read
//! from the GraphQL service behind the side column of the web player's track page.

use anyhow::Result;
use music::{Contributor, Fan, Fans};
use serde_json::{Value, json};

use crate::client::SoundCloudClient;
use crate::wire;

/// How large a fan's or liker's picture is fetched.
const FACE: &str = "t120x120";
/// What GraphQL names a user by, before their numeric id.
const USER_URN: &str = "soundcloud:users:";

const TOP_FANS: &str = "query TopFans($trackUrn: ID!) {
  topFans(input: {trackUrn: $trackUrn}) {
    firstPeriodDays
    hasArtistOptedOut
    allTime { fans { fan { urn username avatarUrl verified } totalPlays } }
    firstPeriod { fans { fan { urn username avatarUrl verified } totalPlays } }
  }
}";
const RELATED_LIKERS: &str = "query RelatedTrackLikers($allTracksInput: AllTracksInput!) {
  allTracks(allTracksInput: $allTracksInput) {
    relatedLikers { users { urn username avatarUrl followed } }
  }
}";

impl SoundCloudClient {
    /// The fans of the track `track`, a numeric id: who played it the most, of all time and in
    /// its first days out. `None` when its artist hides them or nobody is ranked yet.
    pub(crate) async fn top_fans(&self, track: &str) -> Result<Option<Fans>> {
        let urn = format!("soundcloud:tracks:{track}");
        let data = self
            .graph("TopFans", TOP_FANS, json!({ "trackUrn": urn }))
            .await?;
        Ok(fans(&data["topFans"]))
    }

    /// The people around the listener who liked the track `track`, a numeric id, the ones they
    /// follow first. GraphQL answers this only to a signed-in listener.
    pub(crate) async fn likers_around(&self, track: &str) -> Result<Vec<Contributor>> {
        let urn = format!("soundcloud:tracks:{track}");
        let input = json!({ "allTracksInput": { "trackKeys": [{ "urn": urn }] } });
        let data = self
            .graph("RelatedTrackLikers", RELATED_LIKERS, input)
            .await?;
        let users = data["allTracks"][0]["relatedLikers"]["users"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut likers: Vec<(bool, Contributor)> = users
            .iter()
            .filter_map(|user| Some((user["followed"].as_bool() == Some(true), person(user)?)))
            .collect();
        // a stable sort, so each half keeps the order SoundCloud gave
        likers.sort_by_key(|(followed, _)| !followed);
        Ok(likers.into_iter().map(|(_, person)| person).collect())
    }
}

/// The two boards of a `topFans` answer. `None` for an artist who hides them and for a track
/// nobody is ranked on yet.
fn fans(board: &Value) -> Option<Fans> {
    if board.is_null() || board["hasArtistOptedOut"].as_bool() == Some(true) {
        return None;
    }
    let ranked = |period: &Value| -> Vec<Fan> {
        period["fans"]
            .as_array()
            .map(|fans| fans.iter().filter_map(fan).collect())
            .unwrap_or_default()
    };
    let fans = Fans {
        top: ranked(&board["allTime"]),
        first: ranked(&board["firstPeriod"]),
        first_days: board["firstPeriodDays"]
            .as_u64()
            .and_then(|days| u32::try_from(days).ok())
            .unwrap_or_default(),
    };
    (!fans.top.is_empty() || !fans.first.is_empty()).then_some(fans)
}

/// One ranked fan and how many times they played the track.
fn fan(entry: &Value) -> Option<Fan> {
    let user = &entry["fan"];
    Some(Fan {
        who: person(user)?,
        plays: entry["totalPlays"].as_u64()?,
        verified: user["verified"].as_bool() == Some(true),
    })
}

/// A GraphQL user as the rest of the app knows people: by the numeric id at the end of their
/// urn, which is what `Destination::User` opens for SoundCloud.
fn person(user: &Value) -> Option<Contributor> {
    let id = user["urn"].as_str()?.strip_prefix(USER_URN)?;
    if !wire::is_number(id) {
        return None;
    }
    Some(Contributor {
        id: id.to_owned(),
        name: user["username"].as_str()?.to_owned(),
        avatar: user["avatarUrl"]
            .as_str()
            .and_then(|url| wire::picture(url, FACE)),
    })
}
