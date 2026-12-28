//! A listen on its way out: what a track makes of one, and the queues that tell a scrobbling service
//! and the provider that served the track what plays.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use music::features::{PublicService, ServiceIds};
use music::{Features, MediaKind, MusicApi, Report, Track};
use tokio::runtime::Handle;
use tokio::sync::mpsc;

use crate::{Account, KeyRefused, Play, Service, Source, SourceIds};

/// How often a playing track's position is repeated to its provider, as Plex's own players do,
/// so the server's playhead moves between a start, a pause, a seek and a stop.
pub const BEAT: Duration = Duration::from_secs(10);
/// How close to its end a track has to have been last heard for leaving it to count as having
/// played through, since the position is only read on ticks.
pub const NEAR_END: Duration = Duration::from_secs(3);

/// One state report on its way to the provider that served the track.
pub type Reported = (Arc<dyn MusicApi>, String, Report, Duration);
/// One change of what a service shows as playing, on its way to that service's queue.
pub type Told = (Account, Now);

/// What a service should show as playing right now.
pub enum Now {
    /// This play, at this position.
    Playing(Box<Play>, Duration),
    /// Nothing, after a pause or the end of playback.
    Stopped,
}

/// Turns a track into a listen. A track with no artist or no title is not submittable anywhere.
pub fn played(track: &Track, at: SystemTime, source: Option<Source>) -> Option<Play> {
    let artist = track
        .artist_refs
        .first()
        .map(|artist| artist.name.clone())
        .unwrap_or_else(|| track.artists.to_string());
    if artist.is_empty() || track.name.is_empty() {
        return None;
    }

    Some(Play {
        artist,
        title: track.name.clone(),
        album: (!track.album.is_empty()).then(|| track.album.to_string()),
        duration: track.duration,
        at,
        isrc: track.meta.isrc.clone().filter(|isrc| !isrc.is_empty()),
        artists: track
            .artist_refs
            .iter()
            .map(|artist| artist.name.clone())
            .filter(|name| !name.is_empty())
            .collect(),
        track_number: (track.track_number > 0).then_some(track.track_number),
        disc_number: (track.disc_number > 0).then_some(track.disc_number),
        source,
    })
}

/// Where `track` played, when it is a song of a public streaming service rather than a file or
/// a song of the listener's own server. A song with no public page, such as an upload to an
/// Apple Music library, counts as the listener's own.
pub fn source(
    track: &Track,
    client: &dyn MusicApi,
    features: &Features,
    provider: Option<&str>,
) -> Option<Source> {
    let id = track.id.as_ref()?.provider()?;
    let service = features.get::<PublicService>()?;
    let url = client.share_url(MediaKind::Track, id)?;
    let ids = match service.ids {
        ServiceIds::Page => SourceIds::None,
        ServiceIds::Spotify => SourceIds::Spotify {
            album: track
                .album_id
                .as_ref()
                .filter(|album| !album.is_empty())
                .and_then(|album| client.share_url(MediaKind::Album, album.as_str())),
            artists: track
                .artist_refs
                .iter()
                .filter_map(|artist| artist.id.as_ref())
                .filter_map(|artist| client.share_url(MediaKind::Artist, artist.as_str()))
                .collect(),
        },
        ServiceIds::YouTube => SourceIds::YouTube(id.to_owned()),
    };
    Some(Source {
        domain: service.domain.to_owned(),
        name: provider.unwrap_or_default().to_owned(),
        url,
        ids,
    })
}

/// Starts the task that sends state reports in the order they were queued. Before each one goes
/// out, a progress report that a newer one already overtook is dropped, so a slow server never
/// holds a pause or a stop behind positions that are out of date. It ends when the entity drops
/// its sender.
pub fn send_reports(runtime: &Handle) -> mpsc::UnboundedSender<Reported> {
    let (sender, mut queued) = mpsc::unbounded_channel::<Reported>();
    runtime.spawn(async move {
        let mut pending = VecDeque::new();
        while let Some(first) = queued.recv().await {
            pending.push_back(first);
            loop {
                while let Ok(next) = queued.try_recv() {
                    pending.push_back(next);
                }
                drop_overtaken(&mut pending, |(_, _, report, _)| *report);
                let Some((client, id, report, position)) = pending.pop_front() else {
                    break;
                };
                if let Err(error) = client.report(&id, report, position).await {
                    log::warn!("scrobble: cannot report the track to its provider: {error:#}");
                }
            }
        }
    });
    sender
}

/// Starts the task that tells one service what plays, one call at a time and in the order they
/// were queued, so a late answer can never bring back a status already taken back. Changes that
/// pile up behind a slow call collapse into the newest. It ends when the row drops its sender.
pub fn tell(
    runtime: &Handle,
    service: Arc<dyn Service>,
    verdicts: mpsc::UnboundedSender<Verdict>,
) -> mpsc::UnboundedSender<Told> {
    let (sender, mut queued) = mpsc::unbounded_channel::<Told>();
    runtime.spawn(async move {
        while let Some(mut told) = queued.recv().await {
            while let Ok(newer) = queued.try_recv() {
                told = newer;
            }
            let (account, now) = told;
            let answer = match &now {
                Now::Playing(play, position) => {
                    service.now_playing(&account, play, *position).await
                }
                Now::Stopped => service.stopped(&account).await,
            };
            if let Err(error) = &answer {
                log::warn!(
                    "scrobble: cannot tell {} what is playing: {error:#}",
                    service.id()
                );
            }
            judge(&verdicts, service.id(), &account, &answer);
        }
    });
    sender
}

/// Whether one answer from a service refused the API key. It carries the session it was sent
/// with, so an answer that arrives after the account was replaced is dropped.
pub struct Verdict {
    pub service: &'static str,
    pub session: String,
    pub refused: bool,
}

/// Tells the entity whether a service took the key, from the answer to one submission. Any other
/// failure says nothing about the key, so it sends nothing.
pub fn judge(
    verdicts: &mpsc::UnboundedSender<Verdict>,
    service: &'static str,
    account: &Account,
    answer: &anyhow::Result<()>,
) {
    let refused = match answer {
        Ok(()) => false,
        Err(error) if KeyRefused::in_error(error) => true,
        Err(_) => return,
    };
    let session = account.session.clone();
    verdicts
        .send(Verdict {
            service,
            session,
            refused,
        })
        .ok();
}

/// Drops every progress report that is not the last in `batch`, since a later report carries a
/// newer position. Starts, pauses and stops stay, in their order.
pub fn drop_overtaken<T>(batch: &mut VecDeque<T>, report: impl Fn(&T) -> Report) {
    let last = batch.len().saturating_sub(1);
    let mut index = 0;
    batch.retain(|item| {
        let keep = index == last || report(item) != Report::Progress;
        index += 1;
        keep
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overtaken_progress_is_dropped() {
        use Report::*;
        let mut batch = VecDeque::from([Playing, Progress, Progress, Paused, Playing, Progress]);
        drop_overtaken(&mut batch, |report| *report);
        assert_eq!(batch, [Playing, Paused, Playing, Progress]);

        let mut batch = VecDeque::from([Progress, Progress, Stopped]);
        drop_overtaken(&mut batch, |report| *report);
        assert_eq!(batch, [Stopped]);

        let mut batch = VecDeque::from([Progress]);
        drop_overtaken(&mut batch, |report| *report);
        assert_eq!(batch, [Progress]);
    }
}
