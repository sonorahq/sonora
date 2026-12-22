use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use artwork::{ArtworkQuery, ArtworkSearch};
use discord_rich_presence::{DiscordIpc, activity};
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use music::features::PublicService;
use music::{ItemId, MediaKind, MusicProvider, Track, TrackId};
use tokio::sync::watch;

use crate::{
    AppSettings, Cover, Devices, DiscordBadge, DiscordDisplay, DiscordName, Io, Playback,
    Portraits, Session, SessionEvent, Shelf, join,
};

#[cfg(unix)]
mod socket;

#[cfg(not(unix))]
use discord_rich_presence::DiscordIpcClient as Client;
#[cfg(unix)]
use socket::Socket as Client;

const APPLICATION_ID: &str = "1547350467904806923";
const RETRY_DELAY: Duration = Duration::from_secs(3);
/// The longest wait between connection attempts while Discord is closed.
const RETRY_CAP: Duration = Duration::from_secs(30);
const SWITCH_DEBOUNCE: Duration = Duration::from_secs(1);
const MAX_START_DRIFT_SECONDS: u64 = 2;
const MAX_TEXT_UTF16_UNITS: usize = 128;
const MAX_IMAGE_UTF16_UNITS: usize = 300;
/// The longest link Discord takes behind a line or a picture of the status.
const MAX_LINK_UTF16_UNITS: usize = 256;
/// What the status says when it names the music rather than a service.
const MUSIC: &str = "Music";
/// The key of Sonora's icon among the images uploaded to the Discord application, and its
/// tooltip.
const SONORA_KEY: &str = "sonora";
const SONORA: &str = "Sonora";
/// Where the Sonora button sends a friend who presses it.
const SONORA_URL: &str = "https://sonorahq.org";
/// How long an uploaded cover is shown before it is uploaded again. The cover server keeps it for
/// three hours, so a status that runs longer never points at a picture that has gone.
const UPLOAD_FRESH: Duration = Duration::from_secs(150 * 60);
/// How many covers found by name, and how many uploads, are remembered. Past this a cover that
/// comes round again is only looked up again.
const KEPT_COVERS: usize = 128;

struct Attached {
    _discord: Entity<Discord>,
}

impl Global for Attached {}

pub(crate) fn attach(
    playback: Entity<Playback>,
    settings: Entity<AppSettings>,
    session: Entity<Session>,
    cover: Entity<Cover>,
    portraits: Entity<Portraits>,
    devices: Entity<Devices>,
    cx: &mut App,
) {
    let discord =
        cx.new(|cx| Discord::new(playback, settings, session, cover, portraits, devices, cx));
    cx.set_global(Attached { _discord: discord });
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Shown {
    #[default]
    Off,
    On(Box<Presence>),
}

#[derive(Clone, Debug, PartialEq)]
struct Presence {
    /// What the status calls itself, or `None` for Discord's own name, which is Sonora.
    listening: Option<String>,
    /// Which field Discord's member list shows after "Listening to".
    display: MemberList,
    badge: Option<Badge>,
    details: String,
    state: Option<String>,
    image: Option<String>,
    image_text: Option<String>,
    started_at: Option<i64>,
    ends_at: Option<i64>,
    buttons: Option<Vec<Button>>,
    links: Links,
}

/// The pages the lines and the cover of the status open when clicked: the song from its title,
/// the first artist from the artist line and the album from the cover.
#[derive(Clone, Debug, Default, PartialEq)]
struct Links {
    track: Option<String>,
    artist: Option<String>,
    album: Option<String>,
}

/// Which field the status shows after "Listening to" in Discord's member list. Discord's
/// profile card ignores this and keeps the activity's name, which is Sonora unless the chosen
/// status name overrides it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MemberList {
    Name,
    State,
    Details,
}

impl From<MemberList> for activity::StatusDisplayType {
    fn from(field: MemberList) -> Self {
        match field {
            MemberList::Name => Self::Name,
            MemberList::State => Self::State,
            MemberList::Details => Self::Details,
        }
    }
}

/// A link under the status. Discord shows at most two, and only to other people, so the user
/// never sees their own buttons.
#[derive(Clone, Debug, PartialEq)]
struct Button {
    label: String,
    url: String,
}

/// The small picture on the cover: an image key uploaded to the Discord application, such as a
/// provider slug, or the https url of an artist's picture, with its tooltip.
#[derive(Clone, Debug, PartialEq)]
struct Badge {
    image: String,
    text: String,
}

#[derive(Default)]
struct Timing {
    listening_since: Option<i64>,
    track: Option<TrackId>,
    track_started_at: Option<i64>,
}

impl Timing {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn listening_since(&mut self) -> i64 {
        *self.listening_since.get_or_insert_with(unix_time)
    }

    fn track_started_at(&mut self, track: &Track, position: Duration) -> i64 {
        let measured = unix_time().saturating_sub(position.as_secs() as i64);
        let moved = self
            .track_started_at
            .is_none_or(|started_at| started_at.abs_diff(measured) > MAX_START_DRIFT_SECONDS);
        if moved || self.track != track.id {
            self.track = track.id.clone();
            self.track_started_at = Some(measured);
        }
        self.track_started_at.unwrap_or(measured)
    }
}

/// Watches playback and settings, and hands each new presence to the worker.
struct Discord {
    playback: Entity<Playback>,
    settings: Entity<AppSettings>,
    session: Entity<Session>,
    cover: Entity<Cover>,
    portraits: Entity<Portraits>,
    devices: Entity<Devices>,
    sender: watch::Sender<Shown>,
    timing: Timing,
    io: Io,
    artwork: ArtworkSearch,
    /// Covers found by name, and the queries that found nothing, so neither is asked twice.
    found: HashMap<ArtworkQuery, Option<String>>,
    /// The query whose search failed last, which counts as a miss until another search starts.
    failed: Option<ArtworkQuery>,
    /// Covers uploaded from the provider's own art, by server and source picture, with when they
    /// went up.
    uploaded: HashMap<String, (String, Instant)>,
    /// When a tick should refresh the uploaded cover in the current presence.
    upload_expires_at: Option<Instant>,
    /// The upload that failed last, which falls back to the search until another upload starts.
    upload_failed: Option<String>,
    /// The search or upload the last presence went without, taken by `look_up` once it is
    /// published.
    wanted: Option<Wanted>,
    /// The search or upload still running, so a presence published meanwhile does not start it
    /// twice.
    asked: Option<Wanted>,
    /// The artist whose picture the last presence went without, asked of `portraits` once it is
    /// published.
    portrait: Option<ItemId>,
    lookup: Option<Task<()>>,
    _worker: Task<()>,
}

/// What `look_up` is to fetch: a cover found by name, or failing that the provider's own one
/// uploaded where Discord can reach it.
#[derive(Clone, PartialEq, Eq)]
enum Wanted {
    Search(ArtworkQuery),
    Upload(Upload),
}

/// The provider's own cover at `source`, kept in `Discord::uploaded` under `key`. It has no
/// `Debug`, since `source` carries the credentials of a self-hosted server.
#[derive(Clone, PartialEq, Eq)]
struct Upload {
    key: String,
    source: String,
    /// The listener's own cover server as typed in the settings, empty for the official one.
    server: String,
}

impl Discord {
    fn new(
        playback: Entity<Playback>,
        settings: Entity<AppSettings>,
        session: Entity<Session>,
        cover: Entity<Cover>,
        portraits: Entity<Portraits>,
        devices: Entity<Devices>,
        cx: &mut Context<Self>,
    ) -> Self {
        let io = Io::global(cx);
        let (sender, receiver) = watch::channel(Shown::Off);
        let worker = io.spawn(run(receiver));
        let _worker = cx.spawn(async move |_, _| {
            if let Err(error) = worker.await {
                log::warn!("discord: the presence worker stopped: {error}");
            }
        });

        cx.observe(&playback, |this, _, cx| this.publish(cx))
            .detach();
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| {
            if this.drifted(cx)
                || this
                    .upload_expires_at
                    .is_some_and(|at| Instant::now() >= at)
            {
                this.publish(cx);
            }
        })
        .detach();
        cx.subscribe(&session, |this, _, event, cx| {
            if let SessionEvent::SignedOut = event {
                this.forget();
                this.publish(cx);
            }
        })
        .detach();
        cx.observe(&settings, |this, _, cx| this.publish(cx))
            .detach();
        cx.observe(&cover, |this, _, cx| this.publish(cx)).detach();
        cx.observe(&portraits, |this, _, cx| this.publish(cx))
            .detach();
        cx.observe(&devices, |this, _, cx| this.publish(cx))
            .detach();

        Self {
            playback,
            settings,
            session,
            cover,
            portraits,
            devices,
            sender,
            timing: Timing::default(),
            io,
            artwork: ArtworkSearch::new(),
            found: HashMap::new(),
            failed: None,
            uploaded: HashMap::new(),
            upload_expires_at: None,
            upload_failed: None,
            wanted: None,
            asked: None,
            portrait: None,
            lookup: None,
            _worker,
        }
    }

    /// Lets go of the covers found and uploaded, and of any lookup under way, as signing out
    /// does.
    fn forget(&mut self) {
        self.found = HashMap::new();
        self.uploaded = HashMap::new();
        self.failed = None;
        self.upload_failed = None;
        self.wanted = None;
        self.asked = None;
        self.portrait = None;
        self.lookup = None;
    }

    /// Whether the start time shown for a playing track has drifted beyond the allowed slack.
    fn drifted(&self, cx: &App) -> bool {
        let started_at = match &*self.sender.borrow() {
            Shown::On(presence) => presence.started_at,
            Shown::Off => None,
        };
        let Some(started_at) = started_at else {
            return false;
        };
        // without details the status counts from when listening began, not from the track
        if self.settings.read(cx).discord_without_details() {
            return false;
        }
        let playback = self.playback.read(cx);
        let position = match playback.steered(cx) {
            Some(_) => playback.shown_time(cx).0,
            None => playback.live_position(),
        };
        let measured = unix_time().saturating_sub(position.as_secs() as i64);
        started_at.abs_diff(measured) > MAX_START_DRIFT_SECONDS
    }

    fn publish(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown(cx);
        self.sender.send_if_modified(|current| {
            let changed = *current != shown;
            if changed {
                *current = shown;
            }
            changed
        });
        if let Some(artist) = self.portrait.take() {
            self.portraits
                .update(cx, |portraits, cx| portraits.want(&artist, cx));
        }
        self.look_up(cx);
    }

    /// Searches for the cover the last presence went without, or uploads the provider's own
    /// one, then publishes again with it. Replacing the previous task throws away the answer
    /// for a track that is no longer playing.
    fn look_up(&mut self, cx: &mut Context<Self>) {
        let Some(wanted) = self.wanted.take() else {
            return;
        };
        if self.asked.as_ref() == Some(&wanted) {
            return;
        }
        self.asked = Some(wanted.clone());
        match &wanted {
            Wanted::Search(_) => self.failed = None,
            Wanted::Upload(_) => self.upload_failed = None,
        }

        let search = self.artwork.clone();
        let io = self.io.clone();
        self.lookup = Some(match wanted {
            Wanted::Search(query) => cx.spawn(async move |this, cx| {
                let wanted = query.clone();
                let found = join(io.spawn(async move { search.find(&wanted).await })).await;

                this.update(cx, |this, cx| {
                    this.lookup = None;
                    this.asked = None;
                    match found {
                        Ok(cover) => keep(&mut this.found, query, cover),
                        Err(error) => {
                            log::warn!("discord: cannot look up the artwork: {error:#}");
                            this.failed = Some(query);
                        }
                    }
                    this.publish(cx);
                })
                .ok();
            }),
            Wanted::Upload(upload) => cx.spawn(async move |this, cx| {
                let source = upload.source.clone();
                let server = upload.server.clone();
                let uploaded =
                    join(io.spawn(async move { search.upload(&source, &server).await })).await;

                this.update(cx, |this, cx| {
                    this.lookup = None;
                    this.asked = None;
                    match uploaded {
                        Ok(url) => {
                            let now = Instant::now();
                            drop_stale(&mut this.uploaded, now);
                            keep(&mut this.uploaded, upload.key, (url, now));
                        }
                        Err(error) => {
                            log::warn!("discord: cannot upload the cover: {error:#}");
                            this.upload_failed = Some(upload.key);
                        }
                    }
                    this.publish(cx);
                })
                .ok();
            }),
        });
    }

    fn shown(&mut self, cx: &App) -> Shown {
        self.wanted = None;
        self.portrait = None;
        self.upload_expires_at = None;
        let settings = self.settings.read(cx);
        // nothing is read or built for a status that is turned off
        if !settings.discord_presence() {
            self.timing.reset();
            return Shown::Off;
        }
        let playback = self.playback.read(cx);
        // while another device has playback, the status is what plays there
        let (track, playing, position) = match playback.steered(cx) {
            Some(steered) => (
                playback.shown_track(cx).map(Cow::Owned),
                steered.state.playing,
                playback.shown_time(cx).0,
            ),
            None => (
                playback.track().map(Cow::Borrowed),
                playback.wants_playing(),
                playback.live_position(),
            ),
        };
        let Some(track) = track.as_deref() else {
            self.timing.reset();
            return Shown::Off;
        };
        // a paused status stays up when enabled, but without the timestamps, so nothing keeps counting

        let since = self.timing.listening_since();
        if !playing && !settings.discord_show_paused() {
            return Shown::Off;
        }
        // Spotify shows its own status on Discord while Connect plays, which a cast screen or a
        // Jellyfin session does not, and the setting is offered for Spotify alone
        let session = self.session.read(cx);
        let devices = self.devices.read(cx);
        if settings.discord_hide_on_connect()
            && session.provider_slug() == Some("spotify")
            && (devices.publishing() || devices.steered().is_some())
        {
            return Shown::Off;
        }

        let provider = track.id.as_ref().and_then(|id| session.provider_for(id));
        let hidden = settings.discord_without_details();
        let badge = self.badge(settings.discord_badge(), track, provider, hidden, cx);
        if hidden {
            return Shown::On(Box::new(Presence {
                listening: None,
                display: MemberList::Details,
                badge,
                details: anonymous_details(),
                state: None,
                image: None,
                image_text: None,
                started_at: playing.then_some(since),
                ends_at: None,
                buttons: buttons(settings, session, None),
                links: Links::default(),
            }));
        }

        let named = listening(
            settings.discord_name(),
            track,
            provider.map(|provider| provider.listening_to()),
        );
        let started_at = playing.then(|| self.timing.track_started_at(track, position));
        let duration = track.duration.as_secs() as i64;
        let public_art = provider.is_some_and(|provider| provider.public_art());
        let lookup =
            !track.id.as_ref().is_some_and(TrackId::is_local) || settings.artwork_for_local_files();
        let upload = !public_art && settings.discord_upload_covers();
        let display = member_list(settings.discord_display());
        Shown::On(Box::new(Presence {
            listening: named,
            display,
            badge,
            details: fit_text(&track.name).unwrap_or_else(anonymous_details),
            state: fit_text(&track.artists),
            image: self.artwork(track, public_art, lookup, upload, cx),
            image_text: settings
                .discord_show_album()
                .then(|| fit_text(&track.album))
                .flatten(),
            started_at,
            ends_at: started_at
                .filter(|_| duration > 0)
                .map(|started_at| started_at.saturating_add(duration)),
            buttons: buttons(settings, session, provider.zip(track.provider_id())),
            links: links(session, track),
        }))
    }

    /// The small picture `choice` asks for. The artist's picture is the first credited artist's,
    /// shown only when the provider's art is public and Discord can fetch it. While it is being
    /// asked for, when there is none, or when hidden details would give the artist away, the
    /// provider's badge stands in. An artist not yet asked about is left in `portrait`.
    fn badge(
        &mut self,
        choice: DiscordBadge,
        track: &Track,
        provider: Option<&dyn MusicProvider>,
        hidden: bool,
        cx: &App,
    ) -> Option<Badge> {
        let provider_badge = || {
            provider.map(|provider| Badge {
                image: provider.kind().to_owned(),
                text: provider.name().to_owned(),
            })
        };
        match choice {
            DiscordBadge::Off => None,
            DiscordBadge::Provider => provider_badge(),
            DiscordBadge::Sonora => Some(Badge {
                image: SONORA_KEY.to_owned(),
                text: SONORA.to_owned(),
            }),
            DiscordBadge::Artist => {
                let artist = (!hidden && provider.is_some_and(|provider| provider.public_art()))
                    .then(|| first_artist(track))
                    .flatten();
                let Some((id, name)) = artist else {
                    return provider_badge();
                };
                let picture = match self.portraits.read(cx).get(id) {
                    Some(picture) => picture.filter(|url| shareable(url)).map(str::to_owned),
                    None => {
                        self.portrait = Some(id.clone());
                        None
                    }
                };
                match picture {
                    Some(image) => Some(Badge {
                        image,
                        text: fit_text(name).unwrap_or_else(|| SONORA.to_owned()),
                    }),
                    None => provider_badge(),
                }
            }
        }
    }

    /// Cover art for the track. The provider's own art is used only when it is public, since
    /// Discord fetches the image through its own proxy, so a path on disk is unreachable and a
    /// self-hosted url would hand over the credentials that fetch it. Without it, the cover is
    /// the provider's own one or the local file's uploaded to a temporary public host when
    /// `upload` allows, since nothing else is sure to be the same picture. Otherwise, or when the
    /// upload failed, it is one found by name when `lookup` allows, and a url past Discord's length
    /// limit is skipped in favour of that lookup. A search or upload not yet
    /// made is left in `wanted` for `look_up`.
    fn artwork(
        &mut self,
        track: &Track,
        public_art: bool,
        lookup: bool,
        upload: bool,
        cx: &App,
    ) -> Option<String> {
        let own = public_art
            .then(|| {
                track
                    .album_id
                    .as_ref()
                    .and_then(|album| self.cover.read(cx).large_for(album))
                    .map(str::to_owned)
                    .or_else(|| track.cover.as_deref().map(str::to_owned))
                    .filter(|cover| shareable(cover))
            })
            .flatten();
        if own.is_some() {
            return own;
        }
        if upload && let Some(cover) = self.own_upload(track, cx) {
            return cover;
        }
        if !lookup {
            return None;
        }

        let query = ArtworkQuery::for_track(track)?;
        match self.found.get(&query) {
            Some(found) => found.clone(),
            None if self.failed.as_ref() == Some(&query) => None,
            None => {
                self.wanted = Some(Wanted::Search(query));
                None
            }
        }
    }

    /// Returns an uploaded cover and records its expiration, or queues an upload and returns
    /// `Some(None)`. A missing source or failed upload returns `None` for artwork lookup.
    fn own_upload(&mut self, track: &Track, cx: &App) -> Option<Option<String>> {
        // a provider url or a local file, neither of which leaves the machine, only the picture
        let album_cover = track
            .album_id
            .as_ref()
            .and_then(|album| self.cover.read(cx).large_for(album))
            .map(str::to_owned);
        let own_cover = track.cover.as_deref().map(str::to_owned);
        let source = match track.id.as_ref().is_some_and(TrackId::is_local) {
            true => own_cover,
            false => album_cover.or(own_cover),
        }
        .filter(|source| {
            ["https://", "http://", "file://"]
                .iter()
                .any(|scheme| source.starts_with(scheme))
        })?;
        let settings = self.settings.read(cx);
        let server = match settings.discord_cover_official() {
            true => String::new(),
            // with the official server off and no address saved, no cover leaves the machine
            false => Some(settings.discord_cover_server().trim())
                .filter(|server| !server.is_empty())?
                .to_owned(),
        };
        // an upload belongs to the server that took it and the picture it came from, since
        // tracks of one album may each carry their own art
        let key = format!("{server}\n{source}");
        if let Some((url, at)) = self.uploaded.get(&key)
            && at.elapsed() < UPLOAD_FRESH
        {
            self.upload_expires_at = Some(*at + UPLOAD_FRESH);
            return Some(Some(url.clone()));
        }
        if self.upload_failed.as_ref() == Some(&key) {
            return None;
        }
        self.wanted = Some(Wanted::Upload(Upload {
            key,
            source,
            server,
        }));
        Some(None)
    }
}

/// Why a presence did not land. A refused payload is permanent; an unreachable socket is
/// worth trying again.
enum Failure {
    Unreachable(String),
    Refused(String),
}

async fn run(mut receiver: watch::Receiver<Shown>) {
    let mut client = Client::new(APPLICATION_ID);
    let mut shown = Shown::Off;
    let mut reported: Option<String> = None;
    let mut retry = RETRY_DELAY;

    while let Some(wanted) = next_presence(&mut receiver, &shown).await {
        // the socket blocks on both halves of a round trip, so it gets a thread of its own
        let attempted = tokio::task::spawn_blocking(move || {
            let result = send(&mut client, &wanted);
            (client, wanted, result)
        })
        .await;

        let Ok((used, wanted, result)) = attempted else {
            log::warn!("discord: the presence thread went away");
            return;
        };
        client = used;

        match result {
            Ok(()) => {
                shown = wanted;
                reported = None;
                retry = RETRY_DELAY;
            }
            // Offering the same refused payload again would only reconnect forever, so it
            // counts as shown and waits for the next change.
            Err(Failure::Refused(message)) => {
                complain(&mut reported, message);
                shown = wanted;
            }
            Err(Failure::Unreachable(message)) => {
                complain(&mut reported, message);
                tokio::select! {
                    changed = receiver.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                    () = tokio::time::sleep(retry) => {}
                }
                retry = backoff(retry);
            }
        }
    }
}

/// Returns the next useful presence. Replacements are debounced until the listener settles on a
/// track, while turning presence off remains immediate.
async fn next_presence(receiver: &mut watch::Receiver<Shown>, shown: &Shown) -> Option<Shown> {
    loop {
        let wanted = receiver.borrow_and_update().clone();
        if &wanted == shown {
            receiver.changed().await.ok()?;
            continue;
        }
        if matches!(wanted, Shown::Off) {
            return Some(wanted);
        }

        tokio::select! {
            biased;

            changed = receiver.changed() => {
                changed.ok()?;
            }
            () = tokio::time::sleep(SWITCH_DEBOUNCE) => {
                return Some(wanted);
            }
        }
    }
}

/// The wait before the next try after one more failed to reach Discord.
fn backoff(retry: Duration) -> Duration {
    (retry * 2).min(RETRY_CAP)
}

/// Puts `value` under `key`, first letting another entry go once `map` holds `KEPT_COVERS`.
/// Which one goes does not matter, since any of them is only a lookup saved.
fn keep<K: Clone + Eq + Hash, V>(map: &mut HashMap<K, V>, key: K, value: V) {
    if map.len() >= KEPT_COVERS && !map.contains_key(&key) {
        let evicted = map.keys().next().cloned();
        if let Some(evicted) = evicted {
            map.remove(&evicted);
        }
    }
    map.insert(key, value);
}

/// Lets go of the uploads too old to show again, which `own_upload` would upload anew anyway.
fn drop_stale(uploaded: &mut HashMap<String, (String, Instant)>, now: Instant) {
    uploaded.retain(|_, (_, at)| now.saturating_duration_since(*at) < UPLOAD_FRESH);
}

/// Says what went wrong once, however long it goes on going wrong.
fn complain(reported: &mut Option<String>, failure: String) {
    if reported.as_ref() == Some(&failure) {
        return;
    }

    log::warn!("discord: cannot show the presence: {failure}");
    *reported = Some(failure);
}

/// Offers one presence to Discord, reconnecting once for a socket that has gone stale. The
/// client connects lazily, so the first offer of a session always takes this second path.
fn send(client: &mut Client, shown: &Shown) -> Result<(), Failure> {
    match offer(client, shown) {
        Err(Failure::Unreachable(_)) => {
            client
                .connect()
                .map_err(|error| Failure::Unreachable(error.to_string()))?;
            offer(client, shown)
        }
        result => result,
    }
}

fn offer(client: &mut Client, shown: &Shown) -> Result<(), Failure> {
    match activity(shown) {
        Some(activity) => client.set_activity(activity),
        None => client.clear_activity(),
    }
    .map_err(|error| Failure::Unreachable(error.to_string()))?;

    let (_, answer) = client
        .recv()
        .map_err(|error| Failure::Unreachable(error.to_string()))?;
    if answer.get("evt").and_then(|event| event.as_str()) != Some("ERROR") {
        return Ok(());
    }

    let message = answer
        .pointer("/data/message")
        .and_then(|message| message.as_str())
        .unwrap_or("discord turned the activity down");
    Err(Failure::Refused(message.to_owned()))
}

/// The activity to send, or nothing when the presence is to be cleared.
fn activity(shown: &Shown) -> Option<activity::Activity<'_>> {
    let Shown::On(presence) = shown else {
        return None;
    };

    let mut activity = activity::Activity::new()
        .activity_type(activity::ActivityType::Listening)
        .status_display_type(presence.display.into())
        .details(presence.details.as_str());
    if let Some(listening) = presence.listening.as_deref() {
        activity = activity.name(listening);
    }
    if let Some(url) = presence.links.track.as_deref() {
        activity = activity.details_url(url);
    }
    if let Some(state) = presence.state.as_deref() {
        activity = activity.state(state);
        if let Some(url) = presence.links.artist.as_deref() {
            activity = activity.state_url(url);
        }
    }
    if let Some(assets) = assets(presence) {
        activity = activity.assets(assets);
    }
    if let Some(buttons) = presence.buttons.as_deref() {
        let buttons = buttons
            .iter()
            .map(|button| activity::Button::new(button.label.as_str(), button.url.as_str()))
            .collect();
        activity = activity.buttons(buttons);
    }

    let Some(started_at) = presence.started_at else {
        return Some(activity);
    };

    let mut timestamps = activity::Timestamps::new().start(started_at);
    if let Some(ends_at) = presence.ends_at {
        timestamps = timestamps.end(ends_at);
    }
    Some(activity.timestamps(timestamps))
}

/// The artwork half of an activity, when there is any.
fn assets(presence: &Presence) -> Option<activity::Assets<'_>> {
    let image = presence.image.as_deref();
    let text = presence.image_text.as_deref();
    let badge = presence.badge.as_ref();
    if image.is_none() && text.is_none() && badge.is_none() {
        return None;
    }

    let mut assets = activity::Assets::new();
    if let Some(image) = image {
        assets = assets.large_image(image);
        if let Some(url) = presence.links.album.as_deref() {
            assets = assets.large_url(url);
        }
    }
    if let Some(text) = text {
        assets = assets.large_text(text);
    }
    if let Some(badge) = badge {
        assets = assets
            .small_image(badge.image.as_str())
            .small_text(badge.text.as_str());
    }
    Some(assets)
}

/// The buttons the settings ask for, or nothing when there are none. The provider button links
/// the track itself, so `track` is `None` when the details are hidden and the link would give
/// them away, and a provider without a public page for the track gets no button either.
fn buttons(
    settings: &AppSettings,
    session: &Session,
    track: Option<(&dyn MusicProvider, &str)>,
) -> Option<Vec<Button>> {
    let mut buttons = Vec::new();
    if settings.discord_provider_button()
        && session.features_of(Shelf::Streaming).has::<PublicService>()
        && let Some((provider, id)) = track
        && let Some(url) = session
            .client_of(Shelf::Streaming)
            .and_then(|client| client.share_url(MediaKind::Track, id))
            .filter(|url| linkable(url))
    {
        buttons.push(Button {
            label: format!("Listen on {}", provider.name()),
            url,
        });
    }
    if settings.discord_sonora_button() {
        buttons.push(Button {
            label: "Get Sonora".to_string(),
            url: SONORA_URL.to_string(),
        });
    }
    (!buttons.is_empty()).then_some(buttons)
}

/// The pages behind the status lines, for a song of a public streaming service. A song of the
/// listener's own server or a file gets none, since its page means nothing to anyone else, and a
/// link Discord would refuse is left out rather than losing the whole status.
fn links(session: &Session, track: &Track) -> Links {
    let Some(id) = track.provider_id() else {
        return Links::default();
    };
    let Some(client) = session
        .client_of(Shelf::Streaming)
        .filter(|_| session.features_of(Shelf::Streaming).has::<PublicService>())
    else {
        return Links::default();
    };
    let page = |kind: MediaKind, id: &str| client.share_url(kind, id).filter(|url| linkable(url));
    Links {
        track: page(MediaKind::Track, id),
        artist: first_artist(track)
            .and_then(|(artist, _)| page(MediaKind::Artist, artist.as_str())),
        album: track
            .album_id
            .as_ref()
            .filter(|album| !album.is_empty())
            .and_then(|album| page(MediaKind::Album, album.as_str())),
    }
}

/// Whether Discord takes `url` as the link of a status line or picture.
fn linkable(url: &str) -> bool {
    url.starts_with("https://") && url.encode_utf16().count() <= MAX_LINK_UTF16_UNITS
}

/// The id and name of the track's first credited artist that has an artist page.
fn first_artist(track: &Track) -> Option<(&ItemId, &str)> {
    track
        .artist_refs
        .iter()
        .filter(|artist| !artist.channel)
        .find_map(|artist| Some((artist.id.as_ref()?, artist.name.as_str())))
}

/// Whether Discord can show the image at `url`: it fetches only https, and refuses a url past
/// its length limit.
fn shareable(url: &str) -> bool {
    url.starts_with("https://") && url.encode_utf16().count() <= MAX_IMAGE_UTF16_UNITS
}

/// What the status calls itself for `name`, or `None` to leave Discord's own name, which is
/// Sonora. `provider` is what the provider the track came from calls listening to it, and is
/// `None` for a radio station, which no provider plays. A value the track leaves empty, such as
/// an album artist the provider does not name, says Music rather than borrowing another field.
fn listening(name: DiscordName, track: &Track, provider: Option<&str>) -> Option<String> {
    let music = || Some(MUSIC.to_owned());
    match name {
        DiscordName::Sonora => None,
        DiscordName::Provider => provider.map(str::to_owned),
        DiscordName::Music => music(),
        DiscordName::Title => fit_text(&track.name).or_else(music),
        DiscordName::Artist => fit_text(&track.artists).or_else(music),
        DiscordName::AlbumArtist => fit_text(&track.album_artist).or_else(music),
        DiscordName::ArtistTitle => {
            let artists = track.artists.trim();
            let title = track.name.trim();
            fit_text(&match (artists.is_empty(), title.is_empty()) {
                (false, false) => format!("{artists} - {title}"),
                (false, true) => artists.to_owned(),
                (true, false) => title.to_owned(),
                (true, true) => MUSIC.to_owned(),
            })
        }
    }
}

/// Which field Discord shows after "Listening to" in the member list. Name follows the status
/// name sent for the profile card, so a custom status name shows there too; Artist and Title
/// pick the lines under it instead.
fn member_list(display: DiscordDisplay) -> MemberList {
    match display {
        DiscordDisplay::Name => MemberList::Name,
        DiscordDisplay::Artist => MemberList::State,
        DiscordDisplay::Title => MemberList::Details,
    }
}

/// What the status says when the track is deliberately left out of it.
fn anonymous_details() -> String {
    let text = "Listening to music".to_string();
    fit_text(&text).unwrap_or(text)
}

/// Cuts a value to what Discord accepts in a text field, or drops it if nothing is left.
/// A lone character is padded with a non-breaking space, which Discord counts as the second
/// unit it insists on and draws as nothing.
fn fit_text(value: &str) -> Option<String> {
    let mut units = 0;
    let mut fitted = String::new();
    for character in value.trim().chars() {
        units += character.len_utf16();
        if units > MAX_TEXT_UTF16_UNITS {
            break;
        }
        fitted.push(character);
    }

    let mut fitted = fitted.trim_end().to_owned();
    match fitted.chars().count() {
        0 => None,
        1 => {
            fitted.push('\u{a0}');
            Some(fitted)
        }
        _ => Some(fitted),
    }
}

fn unix_time() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(artists: &str, album_artist: &str) -> Track {
        Track {
            name: "Blue Monday".to_owned(),
            artists: artists.into(),
            album_artist: album_artist.into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_album_artist_names_the_status() {
        let track = track("New Order, Arthur Baker", "New Order");
        let name = listening(DiscordName::AlbumArtist, &track, Some("Spotify"));
        assert_eq!(name.as_deref(), Some("New Order"));
    }

    #[test]
    fn a_missing_album_artist_says_music_rather_than_the_track_artists() {
        let track = track("New Order, Arthur Baker", "  ");
        let name = listening(DiscordName::AlbumArtist, &track, Some("Spotify"));
        assert_eq!(name.as_deref(), Some(MUSIC));
    }

    #[test]
    fn the_track_artists_still_name_the_status() {
        let track = track("New Order, Arthur Baker", "New Order");
        let name = listening(DiscordName::Artist, &track, Some("Spotify"));
        assert_eq!(name.as_deref(), Some("New Order, Arthur Baker"));
        let both = listening(DiscordName::ArtistTitle, &track, Some("Spotify"));
        assert_eq!(
            both.as_deref(),
            Some("New Order, Arthur Baker - Blue Monday")
        );
    }

    #[test]
    fn the_member_list_picks_its_own_field() {
        let track = track("New Order, Arthur Baker", "New Order");
        assert_eq!(member_list(DiscordDisplay::Name), MemberList::Name);
        assert_eq!(member_list(DiscordDisplay::Artist), MemberList::State);
        assert_eq!(member_list(DiscordDisplay::Title), MemberList::Details);
        // the member list fields carry the same lines the card shows
        assert_eq!(
            fit_text(&track.artists).as_deref(),
            Some("New Order, Arthur Baker")
        );
        assert_eq!(fit_text(&track.name).as_deref(), Some("Blue Monday"));
    }

    #[test]
    fn the_activity_leaves_the_name_and_picks_the_member_list_field() {
        let presence = |listening: Option<String>, display: MemberList| {
            Shown::On(Box::new(Presence {
                listening,
                display,
                badge: None,
                details: "Blue Monday".to_owned(),
                state: Some("New Order, Arthur Baker".to_owned()),
                image: None,
                image_text: None,
                started_at: None,
                ends_at: None,
                buttons: None,
                links: Links::default(),
            }))
        };
        let artist =
            serde_json::to_value(activity(&presence(None, MemberList::State)).unwrap()).unwrap();
        assert!(artist.get("name").is_none());
        assert_eq!(artist["status_display_type"], 1);
        let title =
            serde_json::to_value(activity(&presence(None, MemberList::Details)).unwrap()).unwrap();
        assert_eq!(title["status_display_type"], 2);
        let custom = serde_json::to_value(
            activity(&presence(Some("New Order".to_owned()), MemberList::Name)).unwrap(),
        )
        .unwrap();
        assert_eq!(custom["name"], "New Order");
        assert_eq!(custom["status_display_type"], 0);
    }

    #[test]
    fn a_radio_station_is_named_without_a_provider() {
        let track = track("Bobby West", "");
        let name = listening(DiscordName::Artist, &track, None);
        assert_eq!(name.as_deref(), Some("Bobby West"));
        assert_eq!(listening(DiscordName::Provider, &track, None), None);
    }
}
