//! Reports what Sonora played to the event collector Tidal's own players report to, so a play
//! shows up among the account's recently played and counts towards its history.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use music::Stream;
use music::connect::Collection;
use serde_json::{Value, json};

use crate::client::TidalClient;
use crate::wire;

const COLLECTOR: &str = "https://ec.tidal.com/api/event-batch";
const EVENT: &str = "playback_session";

/// The event for one finished play, or `None` for one too short to count.
pub(crate) fn event(stream: &Stream) -> Option<Value> {
    if !stream.counts() {
        return None;
    }
    let (first, last) = (stream.stretches.first()?, stream.stretches.last()?);
    let actions: Vec<Value> = stream
        .stretches
        .windows(2)
        .flat_map(|pair| {
            [
                action("PLAYBACK_STOP", pair[0].to, pair[0].ended),
                action("PLAYBACK_START", pair[1].from, pair[1].began),
            ]
        })
        .collect();
    let (source, source_id) = source(stream);
    Some(json!({
        "group": "play_log",
        "name": EVENT,
        "version": 2,
        "ts": millis(SystemTime::now()),
        "uuid": uuid(),
        "payload": {
            "playbackSessionId": uuid(),
            "productType": "TRACK",
            "requestedProductId": stream.track_id,
            "actualProductId": stream.track_id,
            "actualAssetPresentation": "FULL",
            "actualAudioMode": "STEREO",
            "actualQuality": null,
            "isPostPaywall": true,
            "sourceType": source,
            "sourceId": source_id,
            "startTimestamp": millis(first.began),
            "startAssetPosition": first.from.as_secs_f64(),
            "endTimestamp": millis(last.ended),
            "endAssetPosition": last.to.as_secs_f64(),
            "actions": actions,
        },
    }))
}

/// Posts one event in the shape of the SQS batch the collector takes. A refusal is only an error
/// here and never ends the session, which the collector has no say in.
pub(crate) async fn send(client: &TidalClient, event: &Value) -> Result<()> {
    let token = client.token(None, false).await?;
    let id = event["uuid"].as_str().unwrap_or_default();
    let headers = json!({
        "app-name": "Sonora",
        "app-version": agent::version(),
        "os-name": std::env::consts::OS,
        "consent-category": "NECESSARY",
        "requested-sent-timestamp": event["ts"],
        "authorization": token,
    });
    let entry = |field: &str| format!("SendMessageBatchRequestEntry.1.{field}");
    let response = client
        .http()
        .post(COLLECTOR)
        .bearer_auth(&token)
        .form(&[
            (entry("Id"), id),
            (entry("MessageBody"), &event.to_string()),
            (entry("MessageAttribute.1.Name"), "Name"),
            (entry("MessageAttribute.1.Value.StringValue"), EVENT),
            (entry("MessageAttribute.1.Value.DataType"), "String"),
            (entry("MessageAttribute.2.Name"), "Headers"),
            (
                entry("MessageAttribute.2.Value.StringValue"),
                &headers.to_string(),
            ),
            (entry("MessageAttribute.2.Value.DataType"), "String"),
        ])
        .send()
        .await
        .context("cannot reach tidal to report the play")?;
    let status = response.status();
    let answer = response.text().await.unwrap_or_default();
    // the batch is answered with a 200 even when it takes no event
    if !status.is_success() || !answer.contains("<SendMessageBatchResultEntry>") {
        bail!("tidal did not take the play ({status})");
    }
    log::debug!("tidal: reported {}", event["payload"]);
    Ok(())
}

/// What Tidal lists the play under. A track played outside any collection is listed by itself.
fn source(stream: &Stream) -> (&'static str, &str) {
    match &stream.context {
        Some(Collection::Album(id)) => ("ALBUM", id),
        Some(Collection::Playlist(id)) => match id.strip_prefix(wire::MIX) {
            Some(mix) => ("MIX", mix),
            None => ("PLAYLIST", id),
        },
        _ => ("ITEM", &stream.track_id),
    }
}

fn action(kind: &str, position: Duration, at: SystemTime) -> Value {
    json!({
        "actionType": kind,
        "assetPosition": position.as_secs_f64(),
        "timestamp": millis(at),
    })
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// A random version 4 UUID.
fn uuid() -> String {
    let bits = fastrand::u128(..) & !(0xf << 76) & !(0x3 << 62) | (0x4 << 76) | (0x2 << 62);
    let hex = format!("{bits:032x}");
    [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ]
    .join("-")
}

#[cfg(test)]
mod tests {
    use music::{Cause, Stretch};

    use super::*;

    fn stretch(from: u64, to: u64, began: u64) -> Stretch {
        let began = UNIX_EPOCH + Duration::from_secs(began);
        Stretch {
            from: Duration::from_secs(from),
            to: Duration::from_secs(to),
            began,
            ended: began + Duration::from_secs(to - from),
        }
    }

    fn stream(played: u64, stopped: Cause, stretches: Vec<Stretch>) -> Stream {
        Stream {
            track_id: "7".to_owned(),
            context: Some(Collection::Playlist("mix:abc".to_owned())),
            started: UNIX_EPOCH,
            ended: UNIX_EPOCH,
            played: Duration::from_secs(played),
            stretches,
            began: Cause::Listener,
            stopped,
            shuffle: false,
        }
    }

    #[test]
    fn a_pause_and_a_seek_are_told_between_the_start_and_the_end() {
        let stretches = vec![stretch(0, 20, 100), stretch(90, 110, 150)];
        let event = event(&stream(40, Cause::Skipped, stretches)).unwrap();
        let payload = &event["payload"];
        assert_eq!(payload["startTimestamp"], 100_000);
        assert_eq!(payload["endTimestamp"], 170_000);
        assert_eq!(payload["endAssetPosition"], 110.0);
        assert_eq!(
            payload["actions"],
            json!([
                {"actionType": "PLAYBACK_STOP", "assetPosition": 20.0, "timestamp": 120_000},
                {"actionType": "PLAYBACK_START", "assetPosition": 90.0, "timestamp": 150_000},
            ])
        );
        assert_eq!(
            (&payload["sourceType"], &payload["sourceId"]),
            (&json!("MIX"), &json!("abc"))
        );
    }

    #[test]
    fn a_short_play_is_told_only_when_the_track_ran_out() {
        let heard = || vec![stretch(0, 12, 0)];
        assert!(event(&stream(12, Cause::Skipped, heard())).is_none());
        assert!(event(&stream(12, Cause::Finished, heard())).is_some());
    }
}
