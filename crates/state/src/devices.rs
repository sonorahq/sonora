use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use account::MOST_NEXT;
use account::connect::{Companion, Login, There};
use account::place::Refused;
use gpui::{App, Context, Entity, Task};
use logic::connect::{
    HOLD, Held, RemoteWindow, Shift, Shifting, chosen, collection_of, current_id, hold_playing,
    jumped, lined_up, load, person, read_track, recent_queue, seeked, skipped_back,
    skipped_forward, started, untold,
};
use music::connect::{
    Collection, Command, Connect, Device, Elsewhere, Event, Invite, Jam, JamMember, Mode, Naming,
    QueuedTrack, RECENT_QUEUE_LIMIT as PREVIOUS, Request, Roster, Snapshot, Start,
    UPCOMING_QUEUE_LIMIT as UPCOMING,
};
use music::{Contributor, ItemId, Track, TrackId};
use rooms::seat::Seat;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use self::sonora::{Due, Source};
use crate::queue::Reach;
use crate::session::AccountRemoved;
use crate::{
    Account, AppSettings, ConnectName, Io, Library, Origin, Outcome, Playback, Queue, QueueKind,
    QueuePosition, QueueSections, Session, SessionEvent, Shelf, Toasts,
};

mod sonora;

pub(crate) use self::sonora::{DeviceNews, Edit};
pub use self::sonora::{DeviceNote, DevicePlace, DeviceRow};

/// How far the clock may stray from the last report before a position report is passed on,
/// the slack `Snapshot::change` allows.
const REPORT_SLACK: Duration = Duration::from_secs(2);
/// How many people read from their profiles are remembered. A Jam names a handful, and one
/// forgotten past this is only read again.
const KEPT_PEOPLE: usize = 256;
/// Resolving a queue should not fan out into a request for every track at once.
const QUEUE_READS: usize = 8;
const REMOTE_TRACKS: usize = 25;
/// How close a reported volume has to come to the one asked for to count as it.
const VOLUME_MATCH: f32 = 0.015;
/// How long a track change or seek asked of another device is shown before the device has
/// reported it. Soloist can take seconds to answer a start.
const SHIFT_HOLD: Duration = Duration::from_secs(10);
/// How long a handoff to another device may take before the app stops showing it under way.
const CONNECT_LIMIT: Duration = Duration::from_secs(20);
/// Where the revisions of a queue on another device start, far from those of the queue here.
const REMOTE_REVISIONS: u64 = 1 << 63;
/// How often the views are told that another device's playback moved on while it plays.
const TICK: Duration = Duration::from_millis(500);

/// A shift another device was asked for, with the timer that puts back what the device last
/// reported once `SHIFT_HOLD` has passed with no report confirming it.
struct Predicted {
    held: Held<Shift>,
    _expire: Task<()>,
}

/// A handoff to another device that the device has not taken up yet.
struct Connecting {
    device: String,
    /// Whether the device has to report playing to have taken it, which it only does for
    /// playback that played when it was handed.
    playing: bool,
    /// Where the music comes from.
    source: Source,
    /// Gives up on the handoff after `CONNECT_LIMIT`.
    _limit: Task<()>,
}

/// A seek another device asked for while a song was loading, kept until that song plays.
struct LateSeek {
    /// The id of the song it was asked for.
    track: Option<TrackId>,
    at: Duration,
    /// When it was asked, since a song that plays has moved on by the time it loads.
    asked: Instant,
}

/// The listener's devices as the app sees them: this app listed as a device, playback reported to the
/// other ones, their commands carried out, and the devices to hand playback to. They are those of the
/// provider's own network, when it has one, together with the listener's other Sonora apps.
pub struct Devices {
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    library: Entity<Library>,
    settings: Entity<AppSettings>,
    session: Entity<Session>,
    account: Entity<Account>,
    io: Io,
    link: Option<Arc<Connect>>,
    mode: Mode,
    /// The name last handed to the link.
    named: Option<Naming>,
    /// The devices in both networks and the one that has playback.
    roster: Roster,
    /// What the provider's own network last told.
    native: Roster,
    /// The listener's other connected Sonora apps.
    companions: Vec<Companion>,
    /// What one of them plays, or paused last.
    there: Option<There>,
    /// Takes the orders for them, each with the id of its app.
    orders: UnboundedSender<(i64, account::Order)>,
    /// The account in use and its slug.
    login: Option<Login>,
    slug: Option<&'static str>,
    /// Every account this device is signed in to, by slug.
    logins: Vec<(&'static str, Login)>,
    /// Whether this app has the playback that the listener's Sonora apps share.
    held: bool,
    /// The song and the player the other apps were last told of.
    told: Option<(TrackId, Arc<Snapshot>)>,
    /// The place this app has in a Sonora Session, and the last request about sessions it could not carry
    /// out, for the other apps.
    seat: Option<Seat>,
    refused: Option<Refused>,
    /// Music that waits for its account to open.
    due: Option<Due>,
    /// The paused song last taken over from an app that is gone.
    adopted: Option<(i64, String, Duration)>,
    /// Songs that came with playback from another app, by id.
    handed: HashMap<String, Track>,
    /// The songs in `listed` that another app told of without a cover and that are still to be read.
    sketched: HashSet<String>,
    /// Counts the changes to the order of the queue that is shown of another device.
    revision: u64,
    /// Reads the songs another app queued here without a cover.
    dressing: Option<Task<()>>,
    /// The group session the listener joined, if any.
    jam: Option<Jam>,
    /// The group session a link named, which the listener is being asked to join.
    invite: Option<Invite>,
    /// A Jam link asked about before there was a device network to look it up on.
    asked: Option<String>,
    /// Whether the listener started a Jam that is not up yet, so its code shows once it is.
    awaiting_code: bool,
    /// Whether the code that opens the Jam's link on a phone is on show.
    code: bool,
    /// Whether the dialog that takes a Jam link to join is open.
    joining: bool,
    /// Whether a request to leave or end the current Jam is awaiting confirmation.
    leaving: bool,
    /// The tracks on that device's queue that are read in, by id.
    listed: HashMap<String, Track>,
    listing: Option<Task<()>>,
    /// People who queued songs and are not in the Jam's member list, read from their profiles,
    /// by the id the queue names them by.
    people: HashMap<String, Arc<Contributor>>,
    /// Queued tracks and people whose read failed, by id. They are not asked for again until the
    /// other device moves to another track, so one that never reads cannot keep `list` going.
    unreadable: HashSet<String>,
    /// Whether this app took playback, which only the listener pressing play does. A track
    /// restored paused at launch must not pull playback off another device.
    claimed: bool,
    sent: Option<Arc<Snapshot>>,
    events: Option<Task<()>>,
    /// The handoff to another device under way, if any.
    connecting: Option<Connecting>,
    /// The volume and play state last asked of another device, until it reports them.
    held_volume: Option<Held<f32>>,
    held_playing: Option<Held<bool>>,
    /// The track, queue and position last asked of another device, until it reports them.
    held_shift: Option<Predicted>,
    /// The latest transfer or queue edit; a newer request cancels its predecessor.
    changing: Option<Task<()>>,
    /// Reads the songs a handover named that were not known yet, after playback started.
    filling: Option<Task<()>>,
    /// A seek another device asked for while the song was loading here. It is made once the
    /// song plays, unless another song has taken its place by then.
    seek_due: Option<LateSeek>,
    queuing: HashMap<String, Task<()>>,
    liking: HashMap<String, Task<()>>,
    /// Notifies `Playback::ticks` twice a second while another device plays, so its progress is
    /// redrawn.
    ticking: Option<Task<()>>,
}

impl Devices {
    pub fn new(
        playback: Entity<Playback>,
        queue: Entity<Queue>,
        library: Entity<Library>,
        settings: Entity<AppSettings>,
        session: Entity<Session>,
        account: Entity<Account>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::LocalChanged => {}
            SessionEvent::SignedIn
            | SessionEvent::SignedOut
            | SessionEvent::Reconnected
            | SessionEvent::WentOffline => {
                this.relink(cx);
                this.learn_logins(cx);
                this.merge(cx);
                this.start_due(cx);
                this.adopt(cx);
            }
        })
        .detach();
        cx.subscribe(&session, |this, _, _: &AccountRemoved, cx| {
            this.learn_logins(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&playback, |this, _, cx| {
            this.seek_late(cx);
            this.publish(cx);
        })
        .detach();
        // the report to the other devices also follows the position as it moves
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| {
            if this.mode == Mode::Publish && !this.steady(cx) || !this.steady_there(cx) {
                this.publish(cx);
            }
        })
        .detach();
        cx.observe(&queue, |this, _, cx| this.publish(cx)).detach();
        cx.observe(&settings, |this, _, cx| this.apply(cx)).detach();

        let this = cx.weak_entity();
        playback.update(cx, |playback, _| playback.set_devices(this));
        let orders = account.read(cx).orders();
        let io = Io::global(cx);
        let mut devices = Self {
            playback,
            queue,
            library,
            settings,
            session,
            account,
            io,
            link: None,
            mode: Mode::Off,
            named: None,
            roster: Roster::default(),
            native: Roster::default(),
            companions: Vec::new(),
            there: None,
            orders,
            login: None,
            slug: None,
            logins: Vec::new(),
            held: false,
            told: None,
            seat: None,
            refused: None,
            due: None,
            adopted: None,
            handed: HashMap::new(),
            sketched: HashSet::new(),
            revision: REMOTE_REVISIONS,
            dressing: None,
            jam: None,
            invite: None,
            asked: None,
            awaiting_code: false,
            code: false,
            joining: false,
            leaving: false,
            listed: HashMap::new(),
            listing: None,
            people: HashMap::new(),
            unreadable: HashSet::new(),
            claimed: false,
            sent: None,
            events: None,
            connecting: None,
            held_volume: None,
            held_playing: None,
            held_shift: None,
            changing: None,
            filling: None,
            seek_due: None,
            queuing: HashMap::new(),
            liking: HashMap::new(),
            ticking: None,
        };
        devices.follow_account(cx);
        devices.relink(cx);
        devices.learn_logins(cx);
        devices
    }

    /// Whether the signed-in provider has a device network, wanted or not.
    pub fn supported(&self) -> bool {
        self.link.is_some()
    }

    /// Whether there is a network of devices: the one of the signed-in provider, if the listener wants it, or
    /// other Sonora apps of theirs.
    pub fn available(&self) -> bool {
        self.link.is_some() && self.mode != Mode::Off || !self.companions.is_empty()
    }

    /// Whether the device network has group sessions to start and join.
    pub fn jams(&self) -> bool {
        self.mode != Mode::Off && self.link.as_ref().is_some_and(|link| link.jams())
    }

    /// Whether this app's playback is what the account's other devices are being told about.
    pub fn publishing(&self) -> bool {
        self.mode == Mode::Publish && self.sent.is_some()
    }

    /// The listener's other devices.
    pub fn devices(&self) -> &[Device] {
        &self.roster.devices
    }

    /// The other device that has playback, if one does. `None` once this app took playback, even
    /// before the network's next roster stops naming the device it came from.
    pub fn elsewhere(&self) -> Option<&Elsewhere> {
        self.roster.elsewhere.as_ref().filter(|_| !self.claimed)
    }

    /// The other device that has playback, leaving out Soloist, which plays a Jam on this computer.
    pub fn away(&self) -> Option<&Elsewhere> {
        self.elsewhere().filter(|elsewhere| !elsewhere.ours)
    }

    /// The group session the listener is in, if any.
    pub fn jam(&self) -> Option<&Jam> {
        self.jam.as_ref()
    }

    /// The group session a link named, while the listener is asked whether to join it.
    pub fn invite(&self) -> Option<&Invite> {
        self.invite.as_ref()
    }

    /// Looks up the group session a shared link names. It shows up on `invite()` to be accepted
    /// or dismissed. A link asked about before the device network is up waits for it, and one
    /// asked about while the listener keeps the app off the device list only gets a toast.
    pub fn peek(&mut self, link: &str, cx: &mut Context<Self>) {
        let Some(link_to) = &self.link else {
            self.asked = Some(link.to_owned());
            return;
        };
        if self.mode == Mode::Off {
            return Toasts::show(Outcome::Info, "toast-jam-needs-connect", cx);
        }
        link_to.send(Request::Peek(link.to_owned()));
    }

    /// Joins the group session the invite names.
    pub fn accept(&mut self, cx: &mut Context<Self>) {
        if let (Some(invite), Some(link)) = (self.invite.take(), &self.link) {
            link.send(Request::Join(invite.link));
            self.leaving = false;
        }
        cx.notify();
    }

    /// Drops the invite without joining.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.invite = None;
        cx.notify();
    }

    /// Removes a member, by `JamMember::id`, from the group session the listener owns.
    pub fn kick(&self, member: &str) {
        if let Some(link) = &self.link {
            link.send(Request::Kick(member.to_owned()));
        }
    }

    /// Starts a group session on this app. Its link to share is on `jam()` once it is up, and its
    /// code is shown then.
    pub fn start_jam(&mut self) {
        if let Some(link) = &self.link {
            link.send(Request::Start);
            self.awaiting_code = true;
            self.leaving = false;
        }
    }

    /// Whether the code of the Jam's link is on show, which only a Jam with a link can have.
    pub fn code_shown(&self) -> bool {
        self.code && self.jam.as_ref().is_some_and(|jam| jam.link.is_some())
    }

    /// Shows or hides the code of the Jam's link.
    pub fn show_code(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.code = shown;
        cx.notify();
    }

    /// Whether the dialog that takes a Jam link to join is open.
    pub fn join_shown(&self) -> bool {
        self.joining
    }

    /// Opens or closes the dialog that takes a Jam link to join.
    pub fn show_join(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.joining = shown;
        cx.notify();
    }

    /// Leaves the group session, or ends it when the listener started it.
    /// Keeps the Jam visible until the provider confirms the change.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        let Some(link) = self
            .link
            .as_ref()
            .filter(|_| !self.leaving && self.jam.is_some())
        else {
            return;
        };
        link.send(Request::Leave);
        self.leaving = true;
        cx.notify();
    }

    /// The other device playback is on, which the player shows and steers instead of this app's
    /// own engine. `None` while playback is here or nowhere, including the moment between this app
    /// taking playback and the network saying so.
    pub fn steered(&self) -> Option<Elsewhere> {
        if !self.available() || self.claimed {
            return None;
        }
        self.elsewhere().cloned()
    }

    /// Whether the metadata for `id` is read in.
    fn readable(&self, id: &str) -> bool {
        self.listed.contains_key(id)
    }

    /// Addresses the provider's queue through its metadata cache without copying the play order.
    pub(crate) fn queue_tracks(&self, position: QueuePosition) -> Option<Track> {
        let listed = self.queue_row(position)?;
        let mut track = self.listed.get(&listed.id)?.clone();
        let added_by = listed.added_by.as_deref().and_then(|id| self.known(id));
        track.meta.edit(|meta| meta.added_by = added_by);
        Some(track)
    }

    /// Whether [`Self::queue_tracks`] has a song at `position`, without copying it.
    pub(crate) fn has_queue_track(&self, position: QueuePosition) -> bool {
        self.queue_row(position)
            .is_some_and(|listed| self.listed.contains_key(&listed.id))
    }

    /// Whether the provider mixed the remote queue's song at `position` in as a recommendation.
    pub(crate) fn queue_recommended(&self, position: QueuePosition) -> bool {
        self.queue_row(position)
            .is_some_and(|listed| listed.recommended)
    }

    /// The remote queue's row at `position`, where past places count readable rows only.
    fn queue_row(&self, position: QueuePosition) -> Option<&QueuedTrack> {
        let remote = &self.elsewhere()?.state;
        match position {
            QueuePosition::Past(at) => remote
                .previous
                .iter()
                .filter(|row| self.readable(&row.id))
                .nth(at),
            QueuePosition::Current => remote.track.as_ref(),
            QueuePosition::Upcoming(at) => remote.upcoming.get(at),
        }
    }

    pub(crate) fn queue_jump(&self, position: QueuePosition) -> Option<crate::RemoteQueuePick> {
        let forward = match position {
            QueuePosition::Past(_) => false,
            QueuePosition::Upcoming(_) => true,
            QueuePosition::Current => return None,
        };
        let remote = self.steered()?;
        let track = self.queue_row(position)?;
        // another Sonora app goes back to any row that it told the occurrence of
        let sonora = self.steers_sonora(&remote.device.id).is_some();
        if !sonora {
            self.link.as_ref().filter(|link| link.queue_jump())?;
        }
        let unsure = !sonora && (track.queued || remote.state.context.is_none());
        if !forward && (track.uid.is_empty() || unsure) {
            return None;
        }
        Some(crate::RemoteQueuePick {
            device: remote.device.id,
            context: remote.state.context.clone(),
            track: track.clone(),
            forward,
        })
    }

    /// Jumps to a row of another device's queue and shows it playing until the device reports it.
    pub(crate) fn jump_queue(&mut self, pick: &crate::RemoteQueuePick, cx: &mut Context<Self>) {
        if !self.order_jump(pick) {
            let Some(link) = self.link.clone().filter(|link| link.queue_jump()) else {
                return;
            };
            link.send(Request::Jump {
                device: pick.device.clone(),
                track: pick.track.clone(),
                forward: pick.forward,
            });
        }
        self.predict(
            &pick.device,
            Shifting::Play,
            |state| jumped(state, &pick.track, pick.forward),
            cx,
        );
    }

    pub(crate) fn queue_uid(&self, position: QueuePosition) -> Option<String> {
        let uid = &self.queue_row(position)?.uid;
        (!uid.is_empty()).then(|| uid.clone())
    }

    /// Changes whenever the queue on the other device has its songs in another order.
    pub(crate) fn queue_revision(&self) -> u64 {
        self.revision
    }

    /// Counts readable rows, stopping upcoming at the first gap so Next never names a later song.
    pub(crate) fn queue_sections(&self) -> QueueSections {
        let remote = self
            .elsewhere()
            .map(|remote| &remote.state)
            .expect("remote queue requires remote playback");
        QueueSections::new(
            remote
                .previous
                .iter()
                .filter(|row| self.readable(&row.id))
                .count(),
            remote
                .track
                .as_ref()
                .is_some_and(|track| self.readable(&track.id)),
            remote
                .upcoming
                .iter()
                .take_while(|row| self.readable(&row.id))
                .map(QueueKind::of),
        )
    }

    /// The listener as the Jam's members list them, so a song they queue names them.
    pub(crate) fn you(&self) -> Option<Arc<Contributor>> {
        let member = self
            .jam
            .as_ref()?
            .members
            .iter()
            .find(|member| member.you)?;
        Some(Arc::new(credited(member)))
    }

    /// Remembers the people read from their profiles, starting over once `KEPT_PEOPLE` are
    /// known.
    fn meet(&mut self, people: impl IntoIterator<Item = (String, Arc<Contributor>)>) {
        let people = people.into_iter();
        if self.people.len() + people.size_hint().0 > KEPT_PEOPLE {
            self.people.clear();
        }
        self.people.extend(people);
    }

    /// The person a provider id names, by the Jam's members or a profile already read, when
    /// either knows them.
    fn known(&self, id: &str) -> Option<Arc<Contributor>> {
        let member = self
            .jam
            .iter()
            .flat_map(|jam| &jam.members)
            .find(|member| member.id == id || member.username == id);
        match member {
            Some(member) => Some(Arc::new(credited(member))),
            None => self.people.get(id).cloned(),
        }
    }

    /// Whether this app follows the account's devices without being one of them, as it does
    /// while Soloist plays for it.
    pub fn observes(&self) -> bool {
        self.mode == Mode::Observe
    }

    /// Brings what the other device plays into this app, which then plays it through Soloist.
    /// Soloist is never offered as a device, so this stands in for a transfer to it. In a Jam the
    /// provider makes the transfer itself, since the queue is not this app's to load.
    pub fn take_back(&mut self, cx: &mut Context<Self>) {
        let Some(remote) = self.steered() else {
            return;
        };
        if let (Some(link), Some(_)) = (&self.link, &self.jam) {
            return link.send(Request::Transfer(link.device().to_owned()));
        }
        if remote.state.playing {
            self.control(&remote.device.id, Command::Pause);
        }
        self.start(
            Start {
                state: remote.state,
                preserve_queue: true,
                restart: true,
            },
            cx,
        );
    }

    /// Whether Sonora itself is registered as a transfer target.
    pub fn can_transfer_here(&self) -> bool {
        self.mode == Mode::Publish
    }

    /// Moves playback onto this app from whichever device has it.
    pub fn transfer_here(&mut self, cx: &mut Context<Self>) {
        if self.can_transfer_here()
            && let Some(link) = &self.link
        {
            link.send(Request::Transfer(link.device().to_owned()));
        }
        if self.connecting.take().is_some() {
            cx.notify();
        }
    }

    /// Moves playback onto another device, which shows as connecting until it has taken it. The
    /// device that has playback already keeps it as it is.
    pub fn transfer(&mut self, device: &str, cx: &mut Context<Self>) {
        let Some(link) = self.link.clone() else {
            return;
        };
        if self
            .elsewhere()
            .is_some_and(|elsewhere| elsewhere.device.id == device)
        {
            return;
        }
        match self.mode {
            // Soloist plays for this app, or nothing plays. A transfer from Soloist would carry
            // only what Soloist holds, so the device starts this app's queue and this app pauses.
            Mode::Observe if self.elsewhere().is_none() => {
                if let Some(state) = self.snapshot(cx) {
                    let start = Start {
                        state: Arc::new(state.handed_over()),
                        preserve_queue: true,
                        restart: true,
                    };
                    self.here(cx, |playback, cx| playback.pause(cx));
                    link.send(Request::Control(device.to_owned(), Command::Start(start)));
                }
            }
            _ => {
                // a song that was loaded and never played is not reported, so picking a device
                // counts as taking it, which reports it ahead of the transfer that carries it
                // there. With nothing loaded there is nothing to take, and the device picked is
                // where what comes next plays.
                if self.mode == Mode::Publish
                    && self.elsewhere().is_none()
                    && !self.claimed
                    && self.queue.read(cx).current().is_some()
                {
                    self.claimed = true;
                    self.publish(cx);
                }
                link.send(Request::Transfer(device.to_owned()));
            }
        }
        let playing = self.sent.as_ref().is_some_and(|sent| sent.playing);
        let source = match self.elsewhere() {
            Some(elsewhere) => Source::Native(elsewhere.device.id.clone()),
            None => Source::Here,
        };
        self.connect_to(device.to_owned(), playing, source, cx);
    }

    /// The device a handoff is under way to, until it has taken playback.
    pub fn connecting(&self) -> Option<&str> {
        self.connecting
            .as_ref()
            .map(|connecting| connecting.device.as_str())
    }

    /// Sends a command to another device.
    pub fn control(&self, device: &str, command: Command) {
        if self.order(device, &command) {
            return;
        }
        if let Some(link) = &self.link {
            link.send(Request::Control(device.to_owned(), command));
        }
    }

    /// Changes the device's volume and shows the requested level until its next report arrives.
    /// The caller notifies playback, since playback may already be updating when this runs.
    pub(crate) fn set_volume(&mut self, device: &str, level: f32, cx: &mut Context<Self>) {
        self.control(device, Command::Volume(level));
        self.held_volume = Some(Held::new(device, level));
        if let Some(listed) = self
            .roster
            .devices
            .iter_mut()
            .find(|listed| listed.id == device)
        {
            listed.volume = level;
        }
        if let Some(elsewhere) = self
            .roster
            .elsewhere
            .as_mut()
            .filter(|e| e.device.id == device)
        {
            elsewhere.device.volume = level;
        }
        cx.notify();
    }

    /// Plays or pauses another device and shows it so until its next report says otherwise.
    /// The caller notifies playback, since playback may already be updating when this runs.
    pub(crate) fn set_playing(&mut self, device: &str, playing: bool, cx: &mut Context<Self>) {
        self.control(
            device,
            match playing {
                true => Command::Play,
                false => Command::Pause,
            },
        );
        self.held_playing = Some(Held::new(device, playing));
        if let Some(elsewhere) = self
            .roster
            .elsewhere
            .as_mut()
            .filter(|elsewhere| elsewhere.device.id == device)
        {
            hold_playing(&mut elsewhere.state, playing);
        }
        if let Some(Predicted { held, .. }) = self
            .held_shift
            .as_mut()
            .filter(|shift| shift.held.device == device)
        {
            hold_playing(&mut held.value.state, playing);
        }
        self.tick(cx);
        cx.notify();
    }

    /// Seeks another device and shows it there until its next report says so.
    /// The caller notifies playback, since playback may already be updating when this runs.
    pub(crate) fn seek_device(&mut self, device: &str, at: Duration, cx: &mut Context<Self>) {
        self.control(device, Command::Seek(at));
        self.predict(device, Shifting::Seek, |state| Some(seeked(state, at)), cx);
    }

    /// Skips another device to its next track, or back to the one before, and shows that track
    /// until the device reports it. The caller notifies playback.
    pub(crate) fn skip_device(&mut self, device: &str, forward: bool, cx: &mut Context<Self>) {
        match forward {
            true => {
                self.control(device, Command::Next);
                self.predict(device, Shifting::Skip, skipped_forward, cx);
            }
            false => {
                self.control(device, Command::Previous);
                self.predict(device, Shifting::Skip, skipped_back, cx);
            }
        }
    }

    /// Starts playback on another device and shows its track at once. `tracks` are the songs the
    /// start names, so the player can show them before the device reports them.
    /// The caller notifies playback.
    pub(crate) fn start_device(
        &mut self,
        device: &str,
        start: Start,
        tracks: &[Track],
        cx: &mut Context<Self>,
    ) {
        for track in tracks {
            if let Some(id) = track.provider_id() {
                self.listed
                    .entry(id.to_owned())
                    .or_insert_with(|| track.clone());
            }
        }
        let asked = start.state.clone();
        if !self.order_start(device, &start, tracks, cx) {
            self.control(device, Command::Start(start));
        }
        self.predict(device, Shifting::Play, |state| started(state, &asked), cx);
    }

    /// Shows the playback `predict` expects of `device` after a command until the device reports
    /// it. When `predict` cannot tell, an earlier prediction for the device is dropped, since the
    /// command replaces what it asked. `plays` says the command starts playback, as a start or a
    /// jump does, which overrides any play or pause asked before it.
    fn predict(
        &mut self,
        device: &str,
        kind: Shifting,
        predict: impl FnOnce(&Snapshot) -> Option<Snapshot>,
        cx: &mut Context<Self>,
    ) {
        if kind == Shifting::Play
            && self
                .held_playing
                .as_ref()
                .is_some_and(|held| held.device == device)
        {
            self.held_playing = None;
        }
        let Some(elsewhere) = self
            .roster
            .elsewhere
            .as_mut()
            .filter(|elsewhere| elsewhere.device.id == device)
        else {
            return;
        };
        let Some(mut state) = predict(&elsewhere.state) else {
            if self
                .held_shift
                .as_ref()
                .is_some_and(|shift| shift.held.device == device)
            {
                self.restore_report(cx);
            }
            return;
        };
        let reported = self
            .held_shift
            .as_ref()
            .filter(|shift| shift.held.device == device)
            .map_or_else(
                || elsewhere.state.clone(),
                |shift| shift.held.value.reported.clone(),
            );
        let shown_moved = current_id(&state) != current_id(&elsewhere.state);
        if shown_moved || state.duration.is_zero() {
            state.duration = current_id(&state)
                .and_then(|id| self.listed.get(id))
                .map_or(Duration::ZERO, |track| track.duration);
        }
        let state = Arc::new(state);
        elsewhere.state = state.clone();
        self.revision += 1;
        let before = self.held_shift.as_ref();
        let before = before.filter(|shift| shift.held.holds_for(device, SHIFT_HOLD));
        let before = before.map(|shift| &shift.held.value);
        let shift = Shift::new(kind, state, reported, before);
        let expire = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHIFT_HOLD).await;
            this.update(cx, |this, cx| {
                this.restore_report(cx);
                this.redraw(cx);
            })
            .ok();
        });
        self.held_shift = Some(Predicted {
            held: Held::new(device, shift),
            _expire: expire,
        });
        if shown_moved {
            self.listing = None;
            self.unreadable.clear();
            self.list(cx);
        }
        self.tick(cx);
        cx.notify();
    }

    /// Drops the held prediction and puts back what the device last reported. A prediction that
    /// went unconfirmed for `SHIFT_HOLD`, or that a command it cannot predict overtook, ends here.
    /// It notifies only this entity, since playback may already be updating when this runs.
    fn restore_report(&mut self, cx: &mut Context<Self>) {
        let Some(Predicted { held, .. }) = self.held_shift.take() else {
            return;
        };
        if let Some(elsewhere) = self
            .roster
            .elsewhere
            .as_mut()
            .filter(|elsewhere| elsewhere.device.id == held.device)
        {
            elsewhere.state = held.value.reported.clone();
            self.revision += 1;
        }
        // the songs read for the prediction replaced those of the report, so read them again
        self.listing = None;
        self.unreadable.clear();
        self.list(cx);
        self.tick(cx);
        cx.notify();
    }

    /// Shows what was last asked of another device over what it reports, until it reports it
    /// or the hold runs out.
    fn apply_held(&mut self, roster: &mut Roster) {
        if self
            .held_volume
            .as_ref()
            .is_some_and(|held| held.asked.elapsed() >= HOLD)
        {
            self.held_volume = None;
        }
        if let Some(held) = &self.held_volume {
            let reported = roster
                .devices
                .iter()
                .chain(roster.elsewhere.as_ref().map(|elsewhere| &elsewhere.device))
                .find(|device| device.id == held.device)
                .map(|device| device.volume);
            match reported {
                Some(level) if (level - held.value).abs() < VOLUME_MATCH => {
                    self.held_volume = None;
                }
                _ => {
                    let level = held.value;
                    let device = held.device.clone();
                    for listed in roster
                        .devices
                        .iter_mut()
                        .chain(
                            roster
                                .elsewhere
                                .as_mut()
                                .map(|elsewhere| &mut elsewhere.device),
                        )
                        .filter(|listed| listed.id == device)
                    {
                        listed.volume = level;
                    }
                }
            }
        }
        let reported_playing = roster
            .elsewhere
            .as_ref()
            .map(|elsewhere| elsewhere.state.playing);
        let shift = self.held_shift.as_mut().and_then(|Predicted { held, .. }| {
            let elsewhere = roster.elsewhere.as_mut()?;
            held.holds_for(&elsewhere.device.id, SHIFT_HOLD)
                .then_some((&mut held.value, elsewhere))
        });
        match shift {
            Some((shift, elsewhere)) => match shift.landed(&elsewhere.state) {
                true => self.held_shift = None,
                false => elsewhere.state = shift.over(&elsewhere.state),
            },
            None => self.held_shift = None,
        }
        let playing = self.held_playing.as_ref().and_then(|held| {
            let elsewhere = roster.elsewhere.as_mut()?;
            held.holds(&elsewhere.device.id)
                .then_some((held.value, elsewhere))
        });
        match playing {
            Some((playing, _)) if reported_playing == Some(playing) => {
                self.held_playing = None;
            }
            Some((playing, elsewhere)) if elsewhere.state.playing != playing => {
                hold_playing(&mut elsewhere.state, playing)
            }
            Some(_) => {}
            None => self.held_playing = None,
        }
    }

    /// Seeks here as another device asked. A seek into a song that is still loading leaves
    /// playback showing it as loading for good, so that one waits for the song to play.
    fn seek(&mut self, at: Duration, cx: &mut Context<Self>) {
        match self.playback.read(cx).is_loading() {
            true => {
                self.seek_due = Some(LateSeek {
                    track: self.current_id(cx),
                    at,
                    asked: Instant::now(),
                })
            }
            false => self.here(cx, |playback, cx| playback.seek(at, cx)),
        }
    }

    /// The id of the song that plays or loads here.
    fn current_id(&self, cx: &App) -> Option<TrackId> {
        self.queue
            .read(cx)
            .current()
            .and_then(|track| track.id.clone())
    }

    /// Makes the seek that waited for the song to load, from as far on as the song it follows
    /// has got since.
    fn seek_late(&mut self, cx: &mut Context<Self>) {
        let Some(due) = &self.seek_due else {
            return;
        };
        // the seek was meant for the song that was loading, not for one that came after it
        if due.track != self.current_id(cx) {
            self.seek_due = None;
            return;
        }
        let playback = self.playback.read(cx);
        if playback.is_loading() {
            return;
        }
        let playing = playback.wants_playing();
        let Some(due) = self.seek_due.take() else {
            return;
        };
        let at = match playing {
            true => due.at + due.asked.elapsed(),
            false => due.at,
        };
        self.here(cx, |playback, cx| playback.seek(at, cx));
    }

    /// Has playback act on this app's own engine, as another device asked, rather than steer
    /// whichever device has playback.
    fn here(
        &self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Playback, &mut Context<Playback>),
    ) {
        self.playback
            .update(cx, |playback, cx| playback.locally(cx, act));
    }

    /// Takes the device network of the signed-in provider, or lets go of the last one when
    /// there is none or the session was replaced.
    fn relink(&mut self, cx: &mut Context<Self>) {
        let link = self
            .session
            .read(cx)
            .client()
            .and_then(|client| client.connect());
        let same = match (&self.link, &link) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            // the next provider names other songs by the same ids
            (None, None) => self.slug == self.session.read(cx).provider_slug(),
            _ => false,
        };
        if same {
            return;
        }

        self.reset(link);
        if let Some(events) = self.link.as_ref().and_then(|link| link.events()) {
            self.events = Some(self.listen(events, cx));
        }
        self.apply(cx);
        if let Some(asked) = self.asked.take()
            && self.link.is_some()
        {
            self.peek(&asked, cx);
        }
        cx.notify();
    }

    /// Drops everything owned by the previous provider connection.
    fn reset(&mut self, link: Option<Arc<Connect>>) {
        self.link = link;
        self.mode = Mode::Off;
        self.named = None;
        self.roster = Roster::default();
        self.native = Roster::default();
        self.handed.clear();
        self.sketched.clear();
        self.dressing = None;
        self.jam = None;
        self.invite = None;
        self.awaiting_code = false;
        self.code = false;
        self.joining = false;
        self.leaving = false;
        self.listed.clear();
        self.listing = None;
        self.people.clear();
        self.unreadable.clear();
        self.claimed = false;
        self.sent = None;
        self.events = None;
        self.changing = None;
        self.filling = None;
        self.queuing.clear();
        self.liking.clear();
        self.ticking = None;
        self.connecting = None;
        self.held_volume = None;
        self.held_playing = None;
        self.held_shift = None;
    }

    /// Follows the device network. While Soloist plays for this app the app only observes it,
    /// since Soloist is the account's device on this computer.
    pub(crate) fn apply(&mut self, cx: &mut Context<Self>) {
        let Some(link) = self.link.clone() else {
            return;
        };
        let settings = self.settings.read(cx);
        let wanted = if link.jams()
            && self
                .session
                .read(cx)
                .soloist_account()
                .is_some_and(soloist::ready_for)
        {
            Mode::Observe
        } else if !settings.spotify_connect() {
            Mode::Off
        } else {
            Mode::Publish
        };
        let naming = match settings.spotify_connect_name() {
            ConnectName::Sonora => Naming::App,
            ConnectName::Both => Naming::AppOnComputer,
            ConnectName::Computer => Naming::Computer,
            ConnectName::Custom => {
                Naming::Custom(settings.spotify_connect_custom_name().to_owned())
            }
        };
        if self.named.as_ref() != Some(&naming) {
            link.send(Request::Rename(naming.clone()));
            self.named = Some(naming);
        }
        if wanted == self.mode {
            return;
        }
        if wanted == Mode::Off {
            let named = self.named.take();
            let events = self.events.take();
            self.reset(Some(link.clone()));
            self.named = named;
            self.events = events;
        }
        if wanted == Mode::Observe {
            self.claimed = false;
        }
        self.sent = None;
        self.mode = wanted;
        link.send(Request::Mode(wanted));
        self.learn_logins(cx);
        self.merge(cx);
        if wanted == Mode::Publish {
            self.publish(cx);
        }
        cx.notify();
    }

    fn listen(&mut self, mut events: UnboundedReceiver<Event>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                if this
                    .update(cx, |this, cx| {
                        let queued = std::iter::once(event)
                            .chain(std::iter::from_fn(|| events.try_recv().ok()));
                        this.on_events(queued, cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    /// Applies already-delivered events together without delaying commands or scheduling a timer.
    fn on_events(&mut self, events: impl Iterator<Item = Event>, cx: &mut Context<Self>) {
        let mut library_changed = false;
        let mut list_changed = false;
        let mut playlists = HashMap::new();
        for event in events {
            match event {
                Event::Roster(roster) => {
                    self.native = roster;
                    self.merge(cx);
                }
                Event::Command(command) => self.run(command, cx),
                Event::Liked { track, liked } => self.liked(track, liked, cx),
                Event::LibraryChanged => library_changed = true,
                Event::PlaylistListChanged => list_changed = true,
                Event::PlaylistChanged { id, revision } => {
                    playlists.insert(ItemId::provider(id), revision);
                }
                Event::Jam(mut jam) => {
                    if self.leaving && jam.is_none() {
                        self.leaving = false;
                        let message = match self.jam.as_ref().is_some_and(|jam| jam.owner) {
                            true => "toast-jam-ended",
                            false => "toast-jam-left",
                        };
                        Toasts::show(Outcome::Done, message, cx);
                    }
                    // an update to a Jam the listener owns can come without its link or its owner,
                    // which would take the code off screen and bring it back with its entrance played
                    // again, so both carry over from what was known
                    if let (Some(jam), Some(known)) = (jam.as_mut(), self.jam.as_ref())
                        && known.owner
                        && jam.link.is_none()
                    {
                        jam.owner = true;
                        jam.link = known.link.clone();
                    }
                    // a Jam the listener started shows its code once, as it comes up
                    if self.awaiting_code && jam.as_ref().is_some_and(|jam| jam.link.is_some()) {
                        self.awaiting_code = false;
                        self.code = true;
                    }
                    if jam.is_none() {
                        self.code = false;
                    }
                    let (began, ended) = (
                        self.jam.is_none() && jam.is_some(),
                        self.jam.is_some() && jam.is_none(),
                    );
                    self.jam = jam;
                    if self.observes() && began {
                        // a song still loading here would start over what the Jam plays
                        self.changing = None;
                        self.filling = None;
                    }
                    if ended {
                        self.keep_jam(cx);
                    }
                    if began || ended {
                        self.merge(cx);
                    }
                    cx.notify();
                }
                Event::Invite(invite) => {
                    if invite.is_none() {
                        Toasts::show(Outcome::Failed, "toast-jam-unreadable", cx);
                    }
                    self.invite = invite;
                    cx.notify();
                }
                Event::LeaveFailed => {
                    self.leaving = false;
                    Toasts::show(Outcome::Failed, "toast-jam-leave-failed", cx);
                    cx.notify();
                }
                Event::TransferFailed(device) => {
                    if self.connecting() == Some(device.as_str()) {
                        self.connecting = None;
                        cx.notify();
                    }
                    Toasts::show(Outcome::Failed, "toast-transfer-failed", cx);
                }
                Event::JamFailed => {
                    self.awaiting_code = false;
                    Toasts::show(Outcome::Failed, "toast-jam-failed", cx);
                }
            }
        }
        if library_changed || list_changed || !playlists.is_empty() {
            self.library.update(cx, |library, cx| {
                library.changed_elsewhere(playlists, library_changed, list_changed, cx)
            });
        }
    }

    /// Has this app's own queue carry on with the songs a Jam that ended left playing here.
    fn keep_jam(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self
            .elsewhere()
            .filter(|elsewhere| elsewhere.ours)
            .map(|elsewhere| elsewhere.state.clone())
        else {
            return;
        };
        self.start(
            Start {
                state,
                preserve_queue: true,
                restart: true,
            },
            cx,
        );
    }

    /// Takes over the devices to show and the one that has playback.
    fn show_roster(&mut self, mut roster: Roster, cx: &mut Context<Self>) {
        self.apply_held(&mut roster);
        // what an ended Jam left playing stays on show until this app's queue has loaded it
        if roster.elsewhere.is_none()
            && self.changing.is_some()
            && let Some(left) = self.roster.elsewhere.as_ref().filter(|left| left.ours)
        {
            roster.elsewhere = Some(left.clone());
        }
        let reported_volume = match (self.roster.elsewhere.as_ref(), roster.elsewhere.as_ref()) {
            (Some(had), Some(wanted))
                if had.device.id == wanted.device.id
                    && had.device.volume != wanted.device.volume =>
            {
                Some((wanted.device.id.clone(), wanted.device.volume))
            }
            _ => None,
        };
        let wanted = roster
            .elsewhere
            .as_ref()
            .and_then(|elsewhere| elsewhere.state.track.as_ref())
            .map(|track| &track.id);
        let had = self
            .roster
            .elsewhere
            .as_ref()
            .and_then(|elsewhere| elsewhere.state.track.as_ref())
            .map(|track| &track.id);
        let moved = wanted != had;
        let started =
            roster.elsewhere.as_ref().is_some_and(|now| {
                now.state.playing
                    && !self.roster.elsewhere.as_ref().is_some_and(|before| {
                        before.state.playing && before.device.id == now.device.id
                    })
            });
        // while observing, another device taking playback, even paused, is what takes it back
        let switched = self.mode == Mode::Observe
            && roster.elsewhere.as_ref().is_some_and(|now| {
                self.roster
                    .elsewhere
                    .as_ref()
                    .is_none_or(|before| before.device.id != now.device.id)
            });
        let rows = |roster: &Roster| -> Vec<String> {
            let state = roster.elsewhere.as_ref().map(|elsewhere| &elsewhere.state);
            let tracks = state.into_iter().flat_map(|state| state.tracks());
            tracks
                .map(|row| format!("{} {}", row.uid, row.id))
                .collect()
        };
        if rows(&self.roster) != rows(&roster) {
            self.revision += 1;
        }
        self.roster = roster;
        if let Some(elsewhere) = &self.roster.elsewhere {
            let (device, playing) = (elsewhere.device.id.clone(), elsewhere.state.playing);
            self.arrived(&device, playing, cx);
        }
        if let Some((device, level)) = reported_volume {
            self.playback.update(cx, |playback, _| {
                playback.reported_steered_volume(&device, level)
            });
        }
        // playback taken for a local file, or for Soloist while observing, is never reported, so
        // the network never releases it, and another device starting to play is what takes it
        // back
        let released = (started || switched)
            && self.claimed
            && (self.mode == Mode::Observe || self.playback.read(cx).local_active());
        // Soloist plays the Jam on its own, so this app's engine no longer waits on a start it sent
        let jamming = switched && self.roster.elsewhere.as_ref().is_some_and(|now| now.ours);
        if released || jamming {
            self.claimed = false;
            cx.emit(DeviceNews::Released);
            self.here(cx, |playback, cx| playback.pause(cx));
        }
        // what failed to read is asked for again once the other device plays something else
        if moved {
            self.listing = None;
            self.unreadable.clear();
        }
        if self.roster.elsewhere.as_ref().is_none() {
            self.listing = None;
        }
        let retained: HashSet<_> = self
            .roster
            .elsewhere
            .as_ref()
            .into_iter()
            .flat_map(|remote| remote.state.tracks())
            .map(|track| track.id.as_str())
            .collect();
        self.listed.retain(|id, _| retained.contains(id.as_str()));
        self.sketched.retain(|id| retained.contains(id.as_str()));
        // a Jam started here goes on with this app's queue, whose songs need no reading
        if switched {
            let held = self.queue.read(cx).tracks().filter_map(|track| {
                let id = track.provider_id().filter(|id| retained.contains(id))?;
                Some((id.to_owned(), track.clone()))
            });
            self.listed.extend(held);
        }
        self.take_songs();
        self.list(cx);
        self.tick(cx);
        self.redraw(cx);
    }

    /// The album, playlist or other collection the other device is playing from. `None` when
    /// nothing plays or the song was queued by hand. The name comes from the song for an album and
    /// from the library for a playlist, so it can be missing.
    pub(crate) fn origin(&self, cx: &App) -> Option<Origin> {
        let state = &self.elsewhere()?.state;
        let playing = state.track.as_ref().filter(|row| !row.queued)?;
        let (origin, name) = match state.context.as_ref()? {
            Collection::Album(id) => (
                Origin::album(ItemId::provider(id.as_str())),
                self.listed
                    .get(&playing.id)
                    .filter(|track| {
                        track.album_id.as_ref().map(ItemId::as_str) == Some(id.as_str())
                    })
                    .map(|track| &*track.album),
            ),
            Collection::Playlist(id) => (
                Origin::playlist(ItemId::provider(id.as_str())),
                self.library
                    .read(cx)
                    .playlist(&ItemId::provider(id.as_str()))
                    .map(|playlist| playlist.name.as_str()),
            ),
            Collection::Saved => (Origin::saved(), None),
            Collection::Radio(id) => (Origin::radio(&TrackId::Provider(id.clone())), None),
            Collection::CollectionRadio(seed, id) => (
                Origin::collection_radio(*seed, ItemId::provider(id.as_str())),
                None,
            ),
        };
        Some(match name {
            Some(name) => origin.named(name),
            None => origin,
        })
    }

    /// Resolves the active song, history and upcoming tracks through one cache and task.
    /// Missing metadata is retried on the next song, with bounded batches for queue reads.
    fn list(&mut self, cx: &mut Context<Self>) {
        if self.listing.is_some() {
            return;
        }
        let session = self.session.read(cx);
        let Some(client) = session.client() else {
            return;
        };
        let features = session.features_of(Shelf::Streaming).clone();
        let Some(remote) = self.roster.elsewhere.as_ref() else {
            return;
        };
        let state = &remote.state;
        // The playing song comes first, so it is read in the same concurrent batch.
        let window = || {
            state
                .track
                .iter()
                .chain(state.upcoming.iter().take(REMOTE_TRACKS))
                .chain(&state.previous)
        };
        let mut seen = HashSet::new();
        let missing = window()
            .map(|listed| &listed.id)
            .filter(|id| !self.readable(id) || self.sketched.contains(*id))
            .filter(|id| !self.unreadable.contains(*id) && seen.insert(*id))
            .take(QUEUE_READS)
            .cloned()
            .collect::<Vec<_>>();
        let strangers = window()
            .filter_map(|listed| listed.added_by.clone())
            .filter(|adder| self.known(adder).is_none() && !self.unreadable.contains(adder))
            .collect::<HashSet<_>>();
        if missing.is_empty() && strangers.is_empty() {
            return;
        }
        let asked = missing
            .iter()
            .chain(&strangers)
            .cloned()
            .collect::<Vec<_>>();
        self.listing = Some(self.io.load(
            async move {
                let read = client.tracks_by_id(&missing).await.unwrap_or_else(|error| {
                    log::warn!("connect: cannot read queue tracks: {error:#}");
                    HashMap::new()
                });
                let mut people = Vec::new();
                for adder in strangers {
                    people.extend(person(&features, adder).await);
                }
                Ok((read, people))
            },
            move |this, read, cx| {
                this.listing = None;
                // a read that never finished counts as failed, so it is not asked for at once
                let (read, people) = read.unwrap_or_default();
                this.listed.extend(read);
                for id in &asked {
                    this.sketched.remove(id);
                }
                this.meet(people);
                let unreadable: Vec<_> = asked
                    .into_iter()
                    .filter(|id| !this.readable(id) && !this.people.contains_key(id))
                    .collect();
                this.unreadable.extend(unreadable);
                this.list(cx);
                this.redraw(cx);
            },
            cx,
        ));
    }

    /// Tells the views, and everything that follows playback such as the lyrics, that what the
    /// other device plays has changed or moved on.
    fn redraw(&self, cx: &mut Context<Self>) {
        cx.notify();
        self.playback.update(cx, |_, cx| cx.notify());
    }

    /// Whether another device has playback that is moving on.
    fn moving(&self) -> bool {
        self.available() && self.elsewhere().is_some_and(|e| e.state.playing)
    }

    /// Redraws a remote device's advancing clock until playback stops or moves here. Only the
    /// observers of `Playback::ticks` hear each tick.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if !self.moving() {
            self.ticking = None;
        } else if self.ticking.is_none() {
            self.ticking = Some(cx.spawn(async move |this, cx| {
                while this
                    .update(cx, |this, cx| {
                        if this.moving() {
                            let ticks = this.playback.read(cx).ticks().clone();
                            ticks.update(cx, |_, cx| cx.notify());
                        } else {
                            this.ticking = None;
                        }
                        this.moving()
                    })
                    .unwrap_or(false)
                {
                    cx.background_executor().timer(TICK).await;
                }
            }));
        }
    }

    /// Carries out what another device asked of this one.
    pub(crate) fn run(&mut self, command: Command, cx: &mut Context<Self>) {
        match command {
            Command::Play => self.here(cx, |playback, cx| playback.resume(cx)),
            Command::Pause => self.here(cx, |playback, cx| playback.pause(cx)),
            Command::Next => self.here(cx, |playback, cx| playback.next(cx)),
            Command::Previous => self.here(cx, |playback, cx| playback.previous(cx)),
            Command::SelectQueue(uid) => {
                self.here(cx, |playback, cx| playback.play_queue(&uid, cx))
            }
            Command::Seek(at) => self.seek(at, cx),
            Command::Volume(level) => self.here(cx, |playback, cx| playback.set_volume(level, cx)),
            Command::Shuffle(mode) => self
                .queue
                .update(cx, |queue, cx| queue.set_shuffle_mode(mode, cx)),
            Command::Repeat(mode) => self.here(cx, |playback, cx| playback.set_repeat(mode, cx)),
            Command::Autoplay(on) => self.here(cx, |playback, cx| playback.set_autoplay(on, cx)),
            Command::Enqueue { id, added_by } => self.enqueue(id, added_by, cx),
            Command::Start(start) => self.start(start, cx),
            Command::SetQueue { upcoming } => self.set_queue(upcoming, cx),
            Command::Released => {
                // another device took over, so this one stops without calling playback back
                self.changing = None;
                self.filling = None;
                self.claimed = false;
                cx.emit(DeviceNews::Released);
                self.here(cx, |playback, cx| playback.pause(cx));
                self.publish(cx);
            }
        }
    }

    fn enqueue(&mut self, id: String, added_by: Option<String>, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let Some(client) = session.client() else {
            return;
        };
        let features = session.features_of(Shelf::Streaming).clone();
        let key = id.clone();
        let slot = id.clone();
        // someone known now stays named, even if the people kept start over during the read
        let known = added_by.as_deref().and_then(|adder| self.known(adder));
        let stranger = added_by.clone().filter(|_| known.is_none());
        let task = self.io.load(
            read_track(client, features, id, stranger),
            move |this, found, cx| {
                this.queuing.remove(&key);
                match found {
                    Ok((mut track, person)) => {
                        this.meet(person);
                        let added_by =
                            known.or_else(|| added_by.as_deref().and_then(|id| this.known(id)));
                        track.meta.edit(|meta| meta.added_by = added_by);
                        this.here(cx, |playback, cx| playback.enqueue(track, cx))
                    }
                    Err(error) => log::warn!("connect: cannot queue {key}: {error:#}"),
                }
            },
            cx,
        );
        self.queuing.insert(slot, task);
    }

    /// Shows a like made in another of the account's apps, reading the track in first when it
    /// was liked rather than unliked.
    fn liked(&mut self, id: String, liked: bool, cx: &mut Context<Self>) {
        // an unlike also calls off a like of the same track still being read in
        self.liking.remove(&id);
        if !liked {
            return self.library.update(cx, |library, cx| {
                library.liked_elsewhere(&TrackId::Provider(id), None, cx)
            });
        }
        // a like this app made comes back the same way, with nothing left to show
        if self.library.read(cx).saved(&TrackId::Provider(id.clone())) {
            return;
        }
        let Some(client) = self.session.read(cx).client() else {
            return;
        };
        let slot = id.clone();
        let wanted = id.clone();
        let task = self.io.load(
            async move { client.track(&wanted).await },
            move |this, found, cx| {
                this.liking.remove(&id);
                match found {
                    Ok(track) => this.library.update(cx, |library, cx| {
                        library.liked_elsewhere(&TrackId::Provider(id), Some(track), cx)
                    }),
                    Err(error) => {
                        log::warn!("connect: cannot read the liked track {id}: {error:#}")
                    }
                }
            },
            cx,
        );
        self.liking.insert(slot, task);
    }

    /// Accepts queue edits made in another Spotify client without resetting the current song.
    /// The history stays as it is here, since an edit only ever changes what is still to play.
    fn set_queue(&mut self, upcoming: Vec<QueuedTrack>, cx: &mut Context<Self>) {
        let Some(state) = self.snapshot(cx) else {
            return;
        };
        // the edit was made on the last report, and one made on an older queue would undo what
        // changed here since, so it gives way to the report of what this queue holds now. An
        // observing app reports nothing, and its edits come from the engine that plays its queue.
        let reported = self
            .sent
            .as_deref()
            .is_some_and(|sent| sent.same_queue(&state));
        if !reported && !self.observes() {
            log::debug!("connect: dropping a queue edit made on an older report");
            self.sent = None;
            self.publish(cx);
            return;
        }
        // the engine that plays an observing app's queue knows its songs only up to the first one
        // it cannot play, so its edit stands for those and everything after them stays in place
        let upcoming_reach = match self.observes() {
            true => lined_up(self.queue.read(cx)),
            false => UPCOMING,
        };
        self.change(
            Start {
                state: Arc::new(Snapshot { upcoming, ..state }),
                preserve_queue: true,
                restart: false,
            },
            Reach::Reported {
                past: PREVIOUS,
                upcoming: upcoming_reach,
            },
            true,
            cx,
        );
    }

    /// Applies a resolved remote queue window without restarting playback.
    fn apply_window(
        &mut self,
        (past, current, next): RemoteWindow,
        reach: Reach,
        cx: &mut Context<Self>,
    ) {
        self.queue.update(cx, |queue, cx| {
            queue.replace_remote(past, current, next, reach, cx)
        });
    }

    /// Plays what another device handed over from where it left off, or applies its edit to the
    /// queue, once what it names has loaded. Nothing is applied if the listener changed the queue
    /// here while it loaded: a handover gives way to any change, and an edit to one that moved the
    /// songs the report showed. Songs already in the queue are not read from the provider again.
    pub(crate) fn start(&mut self, start: Start, cx: &mut Context<Self>) {
        let reach = match start.restart {
            true => Reach::Handed,
            false => Reach::Reported {
                past: PREVIOUS,
                upcoming: UPCOMING,
            },
        };
        self.change(start, reach, true, cx);
    }

    /// Carries out [`Devices::start`], with `reach` saying how much of this queue the change
    /// stands for. Without `takes` a restarted song stays paused and no other device is told to stop.
    fn change(&mut self, start: Start, reach: Reach, takes: bool, cx: &mut Context<Self>) {
        let Some(client) = self.session.read(cx).client() else {
            return;
        };
        self.filling = None;
        let features = self.session.read(cx).features_of(Shelf::Streaming).clone();
        let state = start.state.clone();
        let restart = start.restart;
        let revision = self.queue.read(cx).revision();
        let shown = self.snapshot(cx);
        let known = self.known_tracks(cx);
        let (before, behind) = match restart {
            true => untold(self.queue.read(cx), &state, MOST_NEXT, |_, _| true),
            false => Default::default(),
        };
        let songs = self.library.read(cx).whole_songs(Shelf::Streaming);
        self.changing = Some(self.io.load(
            load(client, features, start, known, songs),
            move |this, loaded, cx| {
                this.changing = None;
                // this app's queue has what an ended Jam left playing now, or cannot have it
                if this.jam.is_none() && this.roster.elsewhere.take_if(|left| left.ours).is_some() {
                    this.redraw(cx);
                }
                let moved = match restart {
                    true => this.queue.read(cx).revision() != revision,
                    false => match (this.snapshot(cx), &shown) {
                        (Some(now), Some(shown)) => !now.same_queue(shown),
                        _ => true,
                    },
                };
                if moved {
                    this.publish(cx);
                    return;
                }
                match loaded {
                    Ok((tracks, index, origin, window, gaps)) => {
                        if restart {
                            if takes {
                                this.claimed = true;
                                this.claim(true, cx);
                            }
                            let queue = this.queue.clone();
                            this.here(cx, |playback, cx| {
                                if let Some(shuffle) = state.shuffle {
                                    queue.update(cx, |queue, cx| {
                                        queue.set_shuffle_mode(shuffle, cx);
                                    });
                                }
                                if let Some(repeat) = state.repeat {
                                    playback.set_repeat(repeat, cx);
                                }
                                let at = state.live_position();
                                // a start that is paused at once would show where the song stood here before
                                match takes && state.playing {
                                    true => playback.start_at(tracks, index, origin, at, cx),
                                    false => playback.keep_at(tracks, index, origin, at, cx),
                                }
                            });
                        }
                        if let Some((mut past, current, mut next)) = window {
                            past.splice(..0, before);
                            next.extend(behind);
                            this.apply_window((past, current, next), reach, cx);
                        }
                        if gaps {
                            this.fill(state.clone(), cx);
                        }
                    }
                    Err(error) => {
                        log::warn!("connect: cannot apply playback change: {error:#}");
                        this.sent = None;
                        this.publish(cx);
                    }
                }
                cx.notify();
            },
            cx,
        ));
    }

    /// Puts the songs a handover named into the queue once they are read, unless the queue
    /// changed meanwhile, as playback moving on or the listener editing it does.
    fn fill(&mut self, state: Arc<Snapshot>, cx: &mut Context<Self>) {
        let Some(client) = self.session.read(cx).client() else {
            return;
        };
        let features = self.session.read(cx).features_of(Shelf::Streaming).clone();
        let held = chosen(self.queue.read(cx));
        let start = Start {
            state,
            preserve_queue: true,
            restart: false,
        };
        let known = self.known_tracks(cx);
        let songs = self.library.read(cx).whole_songs(Shelf::Streaming);
        self.filling = Some(self.io.load(
            load(client, features, start, known, songs),
            move |this, loaded, cx| {
                this.filling = None;
                cx.notify();
                if chosen(this.queue.read(cx)) != held {
                    return log::debug!(
                        "connect: the queue changed while its missing songs loaded"
                    );
                }
                match loaded {
                    Ok((.., Some(window), _)) => this.apply_window(window, Reach::Handed, cx),
                    Ok(_) => {}
                    Err(error) => {
                        log::warn!("connect: cannot read the handed-over queue: {error:#}")
                    }
                }
            },
            cx,
        ));
    }

    /// Whether songs a handover named are still being read into the queue.
    pub(crate) fn filling(&self) -> bool {
        self.filling.is_some()
    }

    /// The songs this app holds already, so a start does not read them from the provider again.
    fn known_tracks(&self, cx: &App) -> HashMap<String, Track> {
        let mut known = self.listed.clone();
        known.retain(|id, _| !self.sketched.contains(id));
        for (id, track) in &self.handed {
            known.entry(id.clone()).or_insert_with(|| track.clone());
        }
        known.extend(
            self.queue
                .read(cx)
                .tracks()
                .filter_map(|track| Some((track.provider_id()?.to_owned(), track.clone()))),
        );
        known
    }

    /// Tells the account's other apps what plays, when something does that this app took.
    fn publish(&mut self, cx: &mut Context<Self>) {
        self.hold(cx);
        if self.mode == Mode::Observe {
            if !self.claimed
                && self.playback.read(cx).local_active()
                && self.playback.read(cx).wants_playing()
            {
                self.claimed = true;
                self.pause_elsewhere();
            }
            return;
        }
        if self.changing.is_some() || self.mode != Mode::Publish {
            return;
        }
        let Some(link) = self.link.clone() else {
            return;
        };
        let Some(now) = self.now_playing(cx) else {
            if self.sent.take().is_some() {
                link.send(Request::Publish(None));
                cx.notify();
            }
            return;
        };
        let Some(reason) = self
            .sent
            .as_ref()
            .map_or(Some("first report"), |sent| now.change(sent))
        else {
            return;
        };
        log::debug!(
            "connect: reporting {} at {:?} because of the {reason}",
            now.track.as_ref().map_or("", |track| &track.id),
            now.position
        );
        self.sent = Some(now.clone());
        link.send(Request::Publish(Some(now)));
        cx.notify();
    }

    /// Checks whether the position still agrees with the last Connect snapshot within the allowed slack.
    /// The playback and queue observers publish other changes.
    fn steady(&self, cx: &App) -> bool {
        let Some(sent) = self.sent.as_ref() else {
            return false;
        };
        let playback = self.playback.read(cx);
        sent.playing == playback.wants_playing()
            && playback.live_position().abs_diff(sent.live_position()) <= REPORT_SLACK
    }

    /// The local queue and playback as a snapshot, regardless of who has playback.
    fn snapshot(&self, cx: &App) -> Option<Snapshot> {
        let playback = self.playback.read(cx);
        let queue = self.queue.read(cx);
        let track = queue.current()?;
        let context = queue.context_origin().and_then(collection_of);
        Some(Snapshot {
            track: queue.connect_current(),
            previous: recent_queue(queue),
            upcoming: queue.connect_upcoming().take(UPCOMING).collect(),
            index: context.is_some().then(|| queue.place()).flatten(),
            context,
            playing: playback.wants_playing(),
            position: playback.live_position(),
            duration: track.duration,
            volume: playback.volume(),
            shuffle: Some(queue.shuffle_mode()),
            repeat: Some(playback.repeat(cx)),
            autoplay: playback.autoplay(cx),
            stamp: Some(SystemTime::now()),
        })
    }

    /// What this app plays, for the report to the other devices, once it took playback. Playing
    /// anything here takes it, a local file too, though a local file is never reported.
    fn now_playing(&mut self, cx: &App) -> Option<Arc<Snapshot>> {
        let playback = self.playback.read(cx);
        let track = playback.track()?;
        let id = track.id.clone()?;
        let current = self
            .queue
            .read(cx)
            .current()
            .and_then(|current| current.id.clone());
        if current.as_ref() != Some(&id) {
            return None;
        }
        // a file or a station plays only here, so it is never published to the other devices
        let local = id.plays_locally();
        let playing = playback.wants_playing();
        if playing && !self.claimed {
            self.claimed = true;
            if local {
                self.pause_elsewhere();
            }
        }
        if !self.claimed || local {
            return None;
        }
        Some(Arc::new(self.snapshot(cx)?))
    }

    /// Pauses the other device that has playback while it plays. A report takes playback off it
    /// on its own, but a local file sends none and would otherwise play over it.
    fn pause_elsewhere(&self) {
        let playing = self
            .roster
            .elsewhere
            .as_ref()
            .filter(|elsewhere| elsewhere.state.playing);
        if let (Some(link), Some(elsewhere)) = (&self.link, playing) {
            link.send(Request::Control(
                elsewhere.device.id.clone(),
                Command::Pause,
            ));
        }
    }
}

/// The account a Jam's `member` listens with, which opens their profile. The member's own id only
/// names them within the Jam when it differs.
pub fn member_account(member: &JamMember) -> &str {
    match member.username.is_empty() {
        true => &member.id,
        false => &member.username,
    }
}

/// `member` as a song they queued credits them.
fn credited(member: &JamMember) -> Contributor {
    Contributor {
        id: member_account(member).to_owned(),
        name: member.name.clone(),
        avatar: member.image.clone(),
    }
}
