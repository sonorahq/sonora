//! Tells others what plays: the provider of the song, so its server shows it and counts the play,
//! and the scrobbling services the listener linked. When and what is told follows the desktop
//! app's `Scrobbling`, whose code is tied to its interface.

mod backlog;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use music::features::{PublicService, ServiceIds};
use music::{MediaKind, MusicApi, PlayedFrom, Report, Track};
use scrobble::{Account, Play, Service, Source, SourceIds, Threshold};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, watch};

pub(crate) use backlog::Backlog;

use crate::guard::{attempt, caught};
use crate::player::{Listener, Origin, OriginKind, PlayerNotice};
use crate::session::Signed;

/// How often the position of a playing song is repeated to its provider.
const BEAT: Duration = Duration::from_secs(10);

/// A scrobbling service as the settings have it.
pub(crate) struct Target {
    pub service: Arc<dyn Service>,
    /// Blank while the service is not linked.
    pub account: Account,
    /// Whether the listener left it switched on.
    pub on: bool,
}

/// What the settings say about scrobbling.
pub(crate) trait Scrobblers: Send + Sync {
    /// Every scrobbling service there is.
    fn targets(&self) -> Vec<Target>;
    /// What the listener knows a service as.
    fn name(&self, id: &'static str) -> &'static str;
    /// Whether plays from the account `slug` go to the services.
    fn scrobbles(&self, slug: &str) -> bool;
    fn threshold(&self) -> Threshold;
    /// Takes in how a request made with `account` went. Answers whether the service turned the API
    /// key down for the first time in a row.
    fn judged(&self, id: &str, account: &Account, outcome: &anyhow::Result<()>) -> bool;
}

/// One state report on its way to the provider that served the song.
type Reported = (Arc<dyn MusicApi>, String, Report, Duration);

/// What a service should show as playing: a play and where it is, or nothing.
type Told = (Account, Option<(Play, Duration)>);

/// The play under way.
struct Heard {
    slug: String,
    id: String,
    api: Arc<dyn MusicApi>,
    /// The listen it makes, or nothing for a song without a name or an artist.
    play: Option<Play>,
    at: SystemTime,
    /// Whether it was last reported as playing or as paused.
    playing: Option<bool>,
    /// When the provider last heard of it.
    told: Instant,
    /// Whether the provider was told that it counts as a listen.
    counted: bool,
    /// The services that have the listen.
    sent: HashSet<&'static str>,
}

/// The two tasks that serve one linked service. Both end when this is dropped.
struct Line {
    service: Arc<dyn Service>,
    /// What it should show. Changes that pile up behind a slow answer collapse into the newest.
    now: UnboundedSender<Told>,
    /// The account its waiting listens go to, or nothing while they are held back.
    given: watch::Sender<Option<Account>>,
    /// Asks for everything that waits to be sent now.
    wake: Arc<Notify>,
    /// The account that was last told of a play, until that is taken back.
    shown: Option<Account>,
}

impl Line {
    fn new(service: Arc<dyn Service>, backlog: Backlog, judge: Judge) -> Self {
        let (now, mut queued) = unbounded_channel::<Told>();
        let (given, account) = watch::channel(None);
        let wake = Arc::new(Notify::new());
        tokio::spawn(backlog::send(
            service.clone(),
            backlog,
            account,
            wake.clone(),
            judge.clone(),
        ));
        let teller = service.clone();
        tokio::spawn(async move {
            let service = teller;
            while let Some(mut told) = queued.recv().await {
                while let Ok(newer) = queued.try_recv() {
                    told = newer;
                }
                let (account, playing) = told;
                let answer = match &playing {
                    Some((play, position)) => {
                        caught(service.now_playing(&account, play, *position)).await
                    }
                    None => caught(service.stopped(&account)).await,
                };
                if let Err(error) = &answer {
                    log::warn!(
                        "reports: cannot tell {} what is playing: {error:#}",
                        service.id()
                    );
                }
                judge.hear(service.as_ref(), &account, &answer);
            }
        });
        Self {
            service,
            now,
            given,
            wake,
            shown: None,
        }
    }

    /// Takes back what the service shows.
    fn hide(&mut self) {
        if let Some(account) = self.shown.take() {
            self.now.send((account, None)).ok();
        }
    }
}

/// Passes on what the answers of a service say about its key.
#[derive(Clone)]
pub(crate) struct Judge {
    scrobblers: Arc<dyn Scrobblers>,
    listener: Arc<dyn Listener>,
}

impl Judge {
    fn hear(&self, service: &dyn Service, account: &Account, answer: &anyhow::Result<()>) {
        if self.scrobblers.judged(service.id(), account, answer) {
            self.listener.notice(PlayerNotice::KeyRefused {
                service: self.scrobblers.name(service.id()).to_owned(),
            });
        }
    }
}

pub(crate) struct Reports {
    judge: Judge,
    backlog: Backlog,
    heard: Option<Heard>,
    /// The services that were linked since the start.
    lines: HashMap<&'static str, Line>,
    /// The way to the provider, opened by the first report.
    provider: Option<UnboundedSender<Reported>>,
}

impl Reports {
    pub fn new(
        scrobblers: Arc<dyn Scrobblers>,
        backlog: Backlog,
        listener: Arc<dyn Listener>,
    ) -> Self {
        Self {
            judge: Judge {
                scrobblers,
                listener,
            },
            backlog,
            heard: None,
            lines: HashMap::new(),
            provider: None,
        }
    }

    /// Reports that start over without a play under way. What waits to be sent stays.
    pub fn anew(self) -> Self {
        let mut fresh = Self::new(self.judge.scrobblers, self.backlog, self.judge.listener);
        attempt(|| fresh.changed());
        fresh
    }

    /// Notes that a song is heard. The one already noted goes on, so a pause does not make another
    /// play of it.
    pub fn begin(&mut self, slug: &str, signed: &Signed, track: &Track) {
        let Some(id) = track.provider_id() else {
            return;
        };
        if self
            .heard
            .as_ref()
            .is_some_and(|heard| heard.slug == slug && heard.id == id)
        {
            return;
        }
        let at = SystemTime::now();
        self.heard = Some(Heard {
            slug: slug.to_owned(),
            id: id.to_owned(),
            api: signed.api.clone(),
            play: listen(track, at, source(track, signed)),
            at,
            playing: None,
            told: Instant::now(),
            counted: false,
            sent: HashSet::new(),
        });
    }

    /// Follows the song after every change. `playing` is nothing while it loads, `jumped` says that
    /// a seek landed and `listened` is how long it was heard so far.
    pub fn follow(
        &mut self,
        playing: Option<bool>,
        jumped: bool,
        position: Duration,
        listened: Duration,
    ) {
        let (Some(heard), Some(playing)) = (&mut self.heard, playing) else {
            return;
        };
        if heard.playing != Some(playing) || jumped {
            heard.playing = Some(playing);
            self.report(
                if playing {
                    Report::Playing
                } else {
                    Report::Paused
                },
                position,
            );
            self.show(playing.then_some(position));
        } else if playing && heard.told.elapsed() >= BEAT {
            self.report(Report::Progress, position);
        }
        if playing {
            self.count(listened);
        }
    }

    /// Hands the listen to whoever has not had it, once enough of the song was heard.
    fn count(&mut self, listened: Duration) {
        let Some(heard) = &mut self.heard else { return };
        let Some(play) = &heard.play else { return };
        let threshold = self.judge.scrobblers.threshold();
        if !play.earned(listened, threshold) {
            return;
        }
        if !std::mem::replace(&mut heard.counted, true) {
            let (api, id, at) = (heard.api.clone(), heard.id.clone(), heard.at);
            tokio::spawn(async move {
                if let Err(error) = api.played(&id, at).await {
                    log::warn!("reports: cannot count the play: {error:#}");
                }
            });
        }
        // The services are looked up only while one of them may still lack the listen.
        if heard.sent.len() >= self.lines.len() || !self.judge.scrobblers.scrobbles(&heard.slug) {
            return;
        }
        for (id, line) in &self.lines {
            if heard.sent.contains(id) || line.given.borrow().is_none() {
                continue;
            }
            if line.service.earned(play, listened, threshold) {
                heard.sent.insert(id);
                self.backlog.push(id, play.clone());
                line.wake.notify_one();
            }
        }
    }

    /// Ends the play under way at `position`.
    pub fn end(&mut self, position: Duration) {
        if self
            .heard
            .as_ref()
            .is_some_and(|heard| heard.playing.is_some())
        {
            self.report(Report::Stopped, position);
        }
        self.heard = None;
        self.lines.values_mut().for_each(Line::hide);
    }

    /// Drops the play under way without a word to its provider when it is of `slug`, which signed
    /// out.
    pub fn forget(&mut self, slug: &str) {
        if self.heard.take_if(|heard| heard.slug == slug).is_some() {
            self.lines.values_mut().for_each(Line::hide);
        }
    }

    /// Takes in which services are linked and switched on, and sends what waits for them.
    pub fn changed(&mut self) {
        for Target {
            service,
            account,
            on,
        } in self.judge.scrobblers.targets()
        {
            let id = service.id();
            if !account.linked() {
                if let Some(line) = self.lines.get_mut(id) {
                    line.hide();
                    line.given.send_replace(None);
                }
                self.backlog.forget(id);
                continue;
            }
            let line = self
                .lines
                .entry(id)
                .or_insert_with(|| Line::new(service, self.backlog.clone(), self.judge.clone()));
            let account = on.then_some(account);
            if line.shown.is_some() && line.shown != account {
                line.hide();
            }
            line.given.send_if_modified(|given| {
                let changed = *given != account;
                *given = account;
                changed
            });
        }
    }

    /// Sends what waits, as when the network is back.
    pub fn wake(&self) {
        self.lines.values().for_each(|line| line.wake.notify_one());
    }

    /// Shows the play to the services at a position, or takes it back.
    fn show(&mut self, position: Option<Duration>) {
        let Some(heard) = &self.heard else { return };
        let telling = heard
            .play
            .as_ref()
            .zip(position)
            .filter(|_| self.judge.scrobblers.scrobbles(&heard.slug));
        for line in self.lines.values_mut() {
            let account = line.given.borrow().clone();
            match (telling, account) {
                (Some((play, position)), Some(account)) => {
                    line.shown = Some(account.clone());
                    line.now
                        .send((account, Some((play.clone(), position))))
                        .ok();
                }
                _ => line.hide(),
            }
        }
    }

    fn report(&mut self, report: Report, position: Duration) {
        let Some(heard) = &mut self.heard else { return };
        heard.told = Instant::now();
        let reported = (heard.api.clone(), heard.id.clone(), report, position);
        self.provider
            .get_or_insert_with(send_reports)
            .send(reported)
            .ok();
    }
}

/// Tells the provider that a song started, so the play is in the account's own history.
pub(crate) fn started(signed: Arc<Signed>, id: String, origin: Option<&Origin>) {
    let origin = origin
        .filter(|origin| matches!(origin.kind, OriginKind::Playlist | OriginKind::Station))
        .cloned();
    tokio::spawn(async move {
        let from = origin.as_ref().map(|origin| match origin.kind {
            OriginKind::Station => PlayedFrom::Station(&origin.id),
            _ => PlayedFrom::Playlist(&origin.id),
        });
        if let Err(error) = signed.api.report_play(&id, from).await {
            log::warn!("reports: cannot tell the provider of the play: {error:#}");
        }
    });
}

/// Starts the task that sends state reports in their order, one at a time. A position that a newer
/// report overtook is dropped, so a slow server never holds a pause back.
fn send_reports() -> UnboundedSender<Reported> {
    let (sender, mut queued) = unbounded_channel::<Reported>();
    tokio::spawn(async move {
        let mut pending = VecDeque::new();
        while let Some(first) = queued.recv().await {
            pending.push_back(first);
            loop {
                while let Ok(next) = queued.try_recv() {
                    pending.push_back(next);
                }
                drop_overtaken(&mut pending, |(_, _, report, _)| *report);
                let Some((api, id, report, position)) = pending.pop_front() else {
                    break;
                };
                if let Err(error) = caught(api.report(&id, report, position)).await {
                    log::warn!("reports: cannot tell the provider what plays: {error:#}");
                }
            }
        }
    });
    sender
}

/// Drops every progress report that is not the last of `batch`.
fn drop_overtaken<T>(batch: &mut VecDeque<T>, report: impl Fn(&T) -> Report) {
    let last = batch.len().saturating_sub(1);
    let mut index = 0;
    batch.retain(|item| {
        let keep = index == last || report(item) != Report::Progress;
        index += 1;
        keep
    });
}

/// The listen a song makes. One without an artist or a name counts nowhere.
fn listen(track: &Track, at: SystemTime, source: Option<Source>) -> Option<Play> {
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

/// The public page of a song on a streaming service. A song of the listener's own server has none.
fn source(track: &Track, signed: &Signed) -> Option<Source> {
    let id = track.provider_id()?;
    let service = signed.features.get::<PublicService>()?;
    let url = signed.api.share_url(MediaKind::Track, id)?;
    let ids = match service.ids {
        ServiceIds::Page => SourceIds::None,
        ServiceIds::Spotify => SourceIds::Spotify {
            album: track
                .album_id
                .as_ref()
                .filter(|album| !album.is_empty())
                .and_then(|album| signed.api.share_url(MediaKind::Album, album.as_str())),
            artists: track
                .artist_refs
                .iter()
                .filter_map(|artist| artist.id.as_ref())
                .filter_map(|artist| signed.api.share_url(MediaKind::Artist, artist.as_str()))
                .collect(),
        },
        ServiceIds::YouTube => SourceIds::YouTube(id.to_owned()),
    };
    Some(Source {
        domain: service.domain.to_owned(),
        name: signed.account.service.clone(),
        url,
        ids,
    })
}

#[cfg(test)]
mod tests;
