//! Reports what Sonora played the way Deezer's web player does, so a play lands in the account's
//! listening history and counts towards its recaps and recommendations.

use std::time::UNIX_EPOCH;

use music::Stream;
use music::connect::Collection;
use serde_json::{Value, json};

use crate::wire;

/// The `log.listen` body for one finished play, or `None` for one that does not count as a listen.
pub(crate) fn listen(stream: &Stream) -> Option<Value> {
    if !stream.counts() {
        return None;
    }
    let started = stream
        .started
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let mut params = json!({
        "media": { "id": stream.track_id, "type": "song" },
        "type": 0,
        "stat": {
            "seek": 0,
            "pause": stream.stretches.len().saturating_sub(1),
            "sync": 0,
        },
        "lt": stream.played.as_secs(),
        "dev": { "v": agent::version(), "t": 0 },
        "ls": [],
        "ts_listen": started,
        "is_shuffle": stream.shuffle,
    });
    if let Some((page, id)) = page(stream) {
        params["ctxt"] = json!({ "t": page, "id": id });
    }
    Some(json!({ "params": params }))
}

/// The page the track was played from, when Deezer has one of its own for it. A Flow and a smart
/// tracklist are playlists only in Sonora.
fn page(stream: &Stream) -> Option<(&'static str, &str)> {
    match stream.context.as_ref()? {
        Collection::Album(id) => Some(("album_page", id)),
        Collection::Playlist(id) if id.starts_with(wire::FLOW) || id.starts_with(wire::SMART) => {
            None
        }
        Collection::Playlist(id) => Some(("playlist_page", id)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use music::Cause;

    use super::*;

    fn stream(played: u64, stopped: Cause, playlist: &str) -> Stream {
        Stream {
            track_id: "7".to_owned(),
            context: Some(Collection::Playlist(playlist.to_owned())),
            started: UNIX_EPOCH + Duration::from_secs(100),
            ended: UNIX_EPOCH + Duration::from_secs(200),
            played: Duration::from_secs(played),
            stretches: Vec::new(),
            began: Cause::Listener,
            stopped,
            shuffle: false,
        }
    }

    #[test]
    fn a_listen_names_when_it_began_and_the_playlist_it_came_from() {
        let listen = listen(&stream(40, Cause::Skipped, "12")).unwrap();
        let params = &listen["params"];
        assert_eq!(
            (&params["ts_listen"], &params["lt"]),
            (&json!(100), &json!(40))
        );
        assert_eq!(params["ctxt"], json!({ "t": "playlist_page", "id": "12" }));
    }

    #[test]
    fn a_flow_is_no_playlist_of_deezers() {
        let listen = listen(&stream(40, Cause::Skipped, "flow:default")).unwrap();
        assert!(listen["params"].get("ctxt").is_none());
    }

    #[test]
    fn a_short_play_counts_only_when_the_track_ran_out() {
        assert!(listen(&stream(12, Cause::Skipped, "12")).is_none());
        assert!(listen(&stream(12, Cause::Finished, "12")).is_some());
    }
}
