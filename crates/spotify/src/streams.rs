//! Reports what Sonora's engine streamed, the way Spotify's own players do, so a play counts for
//! the account and shows up among its recently played. Soloist reports its own streams.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use music::{Cause, Stream};
use spotifyapis::id::track_uri;
use spotifyapis::proto::event_sender::{self, RawCoreStream};

use crate::connect::collection_uri;
use crate::session::Session;

/// The core build and player stack Spotify's desktop client 1.2.95 reports. The sender ignores a
/// stream without a plausible core version or a stack it knows, so Sonora names these.
const CORE_VERSION: i64 = 6_005_200_000_001_894;
const PLAYBACK_STACK: &str = "boombox";

/// Sends one finished stream as a `RawCoreStream`. A stream that played nothing is dropped, as
/// Spotify's players drop it, and so is one Soloist played, since the engine plays through
/// Soloist whenever it is ready and Soloist reports its streams itself. The DJ's spoken links
/// play through Sonora's engine even then, so they are still reported here.
pub(crate) async fn report(session: &Session, stream: Stream) -> Result<()> {
    let speech = session.dj_speech(&stream.track_id).is_some();
    if stream.played < Duration::from_millis(1)
        || (soloist::ready_for(session.username()) && !speech)
    {
        return Ok(());
    }
    let content_uri = match speech {
        true => stream.track_id.clone(),
        false => track_uri(&stream.track_id),
    };
    let (provider, decision_id, sequence_provider_ids) = match session.dj_report(&stream.track_id) {
        Some(report) => (
            report.provider,
            report.decision_id,
            match report.sequence_provider_id.is_empty() {
                true => Vec::new(),
                false => vec![report.sequence_provider_id],
            },
        ),
        None => (String::new(), String::new(), Vec::new()),
    };
    let event = RawCoreStream {
        reason_start: reason(stream.began, true).to_owned(),
        reason_end: reason(stream.stopped, false).to_owned(),
        playback_start_time: millis(stream.started),
        ms_played: i32::try_from(stream.played.as_millis()).unwrap_or(i32::MAX),
        shuffle: stream.shuffle,
        // a track played outside any collection is its own context, as Connect publishes it
        play_context: stream.context.as_ref().map_or_else(
            || content_uri.clone(),
            |context| collection_uri(context, session.username()),
        ),
        content_uri,
        provider,
        core_version: CORE_VERSION,
        playback_stack: PLAYBACK_STACK.to_owned(),
        decision_id,
        stream_id: std::iter::repeat_with(|| fastrand::u8(..))
            .take(16)
            .collect(),
        end_timestamp: millis(stream.ended),
        sequence_provider_ids,
    };
    event_sender::publish(session.api(), "RawCoreStream", &event).await?;
    log::debug!(
        "spotify: reported {} ms of {} ({} to {})",
        event.ms_played,
        event.content_uri,
        event.reason_start,
        event.reason_end
    );
    Ok(())
}

/// How Spotify names the way a stream began or ended.
fn reason(cause: Cause, start: bool) -> &'static str {
    match (cause, start) {
        (Cause::Finished, _) => "trackdone",
        (Cause::Skipped, _) => "fwdbtn",
        (Cause::Listener, true) => "playbtn",
        (Cause::Listener, false) => "endplay",
    }
}

fn millis(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
    })
}
