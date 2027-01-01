//! The listener's other Sonora apps in the device network. They stand in one list with the devices of the
//! provider, and all of them share one playback: whichever app starts to play has the others pause, and
//! those show and control it from then on.
//!
//! Sign-ins stay where they are. Music moves only to a device that is signed in to the same account.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use account::connect::{self as sonora, About, Access, Companion, Handover, Login, There, leads};
use account::place::{Arrival, Refused};
use account::{Order, SessionAsk, Song, Spot};
use gpui::{App, Context, EventEmitter, SharedString, Task};
use logic::connect::{Shifting, current_id};
use music::connect::{
    Command, Device, DeviceKind, Elsewhere, Mode, QueuedTrack, Request, Snapshot, Start,
    UPCOMING_QUEUE_LIMIT,
};
use music::{Track, TrackId};
use rooms::seat::Seat;

use super::{CONNECT_LIMIT, Connecting, Devices, REPORT_SLACK};
use crate::account::AccountNews;
use crate::queue::Reach;
use crate::{Outcome, QueuePlacement, QueuePosition, Toast, Toasts};

/// How many upcoming songs go to another app that cannot read the rest from a collection.
const LOOSE_LIMIT: usize = 500;

/// Where playback can be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DevicePlace {
    /// On this app, or on Soloist, which plays for it.
    Here,
    /// On the device with this id.
    Device(String),
}

/// One line of the device list.
#[derive(Clone, Debug)]
pub struct DeviceRow {
    pub place: DevicePlace,
    /// `None` for this computer.
    pub name: Option<SharedString>,
    pub kind: DeviceKind,
    /// Whether playback is there, playing or paused.
    pub current: bool,
    /// Whether playback is on its way there.
    pub pending: bool,
    /// Whether playback can move there or already is there.
    pub reachable: bool,
    pub note: Option<DeviceNote>,
}

/// What the device list says below the name of a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceNote {
    /// The music plays there right now.
    Playing,
    /// It is a Sonora app next to a device of the provider with the same name.
    Sonora,
    /// It is not signed in to the provider with this name, which the music is from.
    SignedOut(&'static str),
    /// It is signed in to another account with that provider.
    OtherAccount(&'static str),
    /// A file or a station only plays where it is.
    Fixed,
}

/// A change to the queue of another Sonora app.
pub(crate) enum Edit {
    Remove(String),
    /// Moves the songs together into the gap before the upcoming song with this index.
    Move(Vec<String>, usize),
    Clear,
}

/// What the listener's Sonora Session has to know of their devices, since all of them share one place in it.
/// It comes before the change of playback it is about.
pub(crate) enum DeviceNews {
    /// The other Sonora apps, or what they tell of themselves, changed.
    Changed,
    /// Playback is here now.
    Claimed(Arrival),
    /// Another Sonora app has playback now.
    LetGo,
    /// The provider's own network gave playback to another device, which may be a Sonora app.
    Released,
    /// Another app asks for something about sessions. It hears of a failure by the id.
    Asked { ask: SessionAsk, id: String },
    /// An order did not reach another app. `said` tells whether the listener was told so.
    Unreachable { device: i64, said: bool },
}

impl EventEmitter<DeviceNews> for Devices {}

/// Music another device sent for an account that has to be opened first.
pub(super) struct Due {
    login: Login,
    start: Start,
    /// Gives up on the account after [`CONNECT_LIMIT`].
    _limit: Task<()>,
}

/// Where the music comes from as it moves to another device.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Source {
    Here,
    /// A device of the provider's own network.
    Native(String),
    /// Another Sonora app.
    Sonora(i64),
}

/// The music that can move to another device.
struct Music {
    source: Source,
    /// The account it is from. `None` for an app that does not say.
    login: Option<Login>,
    /// The slug of the provider it is from.
    provider: String,
    state: Arc<Snapshot>,
    began: Option<i64>,
}

/// What a line of the device list depends on besides its own device.
struct Around {
    /// Whether the player here holds something that only plays here.
    fixed: bool,
    music: Option<Music>,
    current: DevicePlace,
}

impl Devices {
    /// Follows what the account tells of the other apps.
    pub(super) fn follow_account(&self, cx: &mut Context<Self>) {
        cx.subscribe(&self.account.clone(), |this, _, news, cx| match news {
            AccountNews::Devices => {
                let account = this.account.read(cx);
                this.companions = account.companions().to_vec();
                this.there = account.there().cloned();
                if let Some(there) = &this.there {
                    let (id, playing) = (there.device.id.clone(), there.state.playing);
                    this.arrived(&id, playing, cx);
                }
                this.merge(cx);
                this.adopt(cx);
                cx.emit(DeviceNews::Changed);
            }
            AccountNews::Order(order) => this.obey((**order).clone(), cx),
            AccountNews::Taken => this.let_go(cx),
            AccountNews::Rejoined => {
                (this.held, this.told) = (false, None);
                this.introduce(cx);
                this.account
                    .update(cx, |account, cx| account.tell(None, cx));
                this.hold(cx);
            }
            AccountNews::Unreachable(id) => this.lost(*id, cx),
        })
        .detach();
    }

    /// Learns which accounts this device is signed in to and tells the other apps.
    pub(super) fn learn_logins(&mut self, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        self.login = session.login(cx);
        self.slug = session.provider_slug();
        self.logins = session.logins(cx);
        self.introduce(cx);
    }

    /// Tells the other apps of the accounts here, and whether this app has the music it told of last.
    fn introduce(&self, cx: &App) {
        let mut listed = Vec::new();
        if let (Some(login), Some(link)) = (&self.login, &self.link) {
            let id = match self.mode {
                Mode::Publish => Some(link.device().to_owned()),
                // the provider lists Soloist, which plays for this app
                Mode::Observe => soloist::device_id(),
                Mode::Off => None,
            };
            listed.extend(id.map(|id| sonora::listing(&login.provider, &id)));
        }
        let about = About {
            logins: self.logins.iter().map(|(_, login)| login.clone()).collect(),
            listed,
            idle: !self.held,
            seat: self.seat.clone().map(Seat::told),
            refused: self.refused.clone(),
            sessions: true,
        };
        self.account.read(cx).introduce(about);
    }

    /// Tells the other apps of the place this one has in a Sonora Session, `None` once it has none.
    pub(crate) fn tell_seat(&mut self, seat: Option<Seat>, cx: &mut Context<Self>) {
        self.seat = seat;
        self.introduce(cx);
    }

    /// Tells the other apps that a request of one of them about sessions did not work out.
    pub(crate) fn tell_refused(&mut self, refused: Refused, cx: &mut Context<Self>) {
        self.refused = Some(refused);
        self.introduce(cx);
    }

    /// The listener's other connected Sonora apps.
    pub(crate) fn companions(&self) -> &[Companion] {
        &self.companions
    }

    /// The id of the other Sonora app that has playback.
    pub(crate) fn leader(&self) -> Option<i64> {
        self.companion_playing().map(|(companion, _)| companion.id)
    }

    /// Whether this app has the playback that the listener's Sonora apps share.
    pub(crate) fn leads(&self) -> bool {
        self.held
    }

    /// Whether the provider's own network lists `companion` among `devices`.
    fn is_listed(&self, companion: &Companion, devices: &[Device]) -> bool {
        self.login
            .as_ref()
            .is_some_and(|login| companion.is_listed(&login.provider, devices))
    }

    /// The other Sonora apps to show and control as such. They take the place of what the provider's own network
    /// lists for them, since they tell and take more. In a Jam only the provider moves the music between its
    /// devices, so there they stay its own.
    fn direct(&self) -> impl Iterator<Item = &Companion> {
        self.companions.iter().filter(|companion| {
            self.jam.is_none() || !self.is_listed(companion, &self.native.devices)
        })
    }

    /// The Sonora app that stands in the list for this device of the provider's own network.
    fn twin(&self, device: &Device) -> Option<&Companion> {
        self.direct()
            .find(|companion| self.is_listed(companion, std::slice::from_ref(device)))
    }

    /// Whether what `there` plays is from the account in use here, so this app can show and control it.
    fn matches(&self, there: &There) -> bool {
        self.uses(there.login.as_ref(), &there.provider)
    }

    /// Whether the account in use here plays music of `login`, or of `provider` when an app does not say whose
    /// it is.
    fn uses(&self, login: Option<&Login>, provider: &str) -> bool {
        match (login, &self.login) {
            (Some(theirs), Some(own)) => theirs.fits(own),
            (None, Some(_)) => self
                .slug
                .is_some_and(|slug| account::same_service(slug, provider)),
            _ => false,
        }
    }

    /// Whether the app that had the music of `there` is gone or has none any more, so it goes on elsewhere.
    fn is_left(&self, there: &There) -> bool {
        let mut companions = self.companions.iter();
        let companion = companions.find(|own| own.id == there.id);
        !there.state.playing && !companion.is_some_and(Companion::holds_music)
    }

    /// The other Sonora app with playback, when it is connected.
    fn companion_playing(&self) -> Option<(&Companion, &There)> {
        let there = self.there.as_ref();
        let there = there.filter(|there| !self.held && !self.is_left(there))?;
        let companion = self.direct().find(|companion| companion.id == there.id)?;
        Some((companion, there))
    }

    /// The other Sonora app that a device list shows as `device`, when that one is no device of the provider.
    pub(super) fn steers_sonora(&self, device: &str) -> Option<i64> {
        let companion = self.direct().find(|own| own.device.id == device)?;
        Some(companion.id)
    }

    /// Puts the provider's devices and the other Sonora apps in one list, with the one playback to show.
    pub(super) fn merge(&mut self, cx: &mut Context<Self>) {
        let mut roster = self.native.clone();
        let own = self
            .companion_playing()
            .filter(|(_, there)| self.matches(there) && there.state.track.is_some())
            .map(|(companion, there)| Elsewhere {
                device: Device {
                    volume: there.device.volume,
                    ..companion.device.clone()
                },
                ours: false,
                state: there.state.clone(),
            });
        roster.devices.retain(|device| self.twin(device).is_none());
        // the app tells more of its player than the network does, and which account it plays from
        let twin = roster.elsewhere.as_ref();
        if let Some(twin) = twin.and_then(|native| self.twin(&native.device)) {
            let told = own
                .as_ref()
                .is_some_and(|own| own.device.id == twin.device.id);
            let login = self.login.as_ref();
            let foreign = login.is_some_and(|login| twin.access(login) != Access::Granted);
            // it is about to pause when this app has playback
            if self.held || told || foreign {
                roster.elsewhere = None;
            }
        }
        roster
            .devices
            .extend(self.direct().map(|companion| companion.device.clone()));
        // the apps share how the queue shuffles, so a start from here shuffles as the listener left it
        if let Some(shuffle) = own.as_ref().and_then(|own| own.state.shuffle) {
            self.queue
                .update(cx, |queue, cx| queue.set_shuffle_mode(shuffle, cx));
        }
        if let Some(own) = &own
            && let Some(listed) = roster
                .devices
                .iter_mut()
                .find(|device| device.id == own.device.id)
        {
            listed.volume = own.device.volume;
        }
        roster.elsewhere = match (roster.elsewhere.take(), own) {
            (Some(native), Some(own)) => match leads(&native.state, &own.state) {
                true => Some(native),
                false => Some(own),
            },
            (native, own) => native.or(own),
        };
        self.show_roster(roster, cx);
    }

    /// Shows the songs the other Sonora app told of until the provider has told more of those without a cover.
    pub(super) fn take_songs(&mut self) {
        let shown = self.roster.elsewhere.as_ref();
        let shown = shown.map(|elsewhere| elsewhere.device.id.as_str());
        let there = self.there.as_ref();
        let Some(there) = there.filter(|there| shown == Some(there.device.id.as_str())) else {
            return;
        };
        for (id, track) in &there.tracks {
            if !self.listed.contains_key(id) {
                self.listed.insert(id.clone(), track.clone());
                if track.cover.is_none() {
                    self.sketched.insert(id.clone());
                }
            }
        }
    }

    /// Claims playback for this app once it plays, which pauses every other one, and tells them what it plays.
    pub(super) fn hold(&mut self, cx: &mut Context<Self>) {
        if self.changing.is_some() {
            return;
        }
        if !self.held && self.playback.read(cx).wants_playing() {
            self.claim(false, cx);
        }
        let track = self.playback.read(cx).track();
        let id = track.and_then(|track| track.id.clone());
        // with nothing left to play here the other apps show what was paused before it
        if self.held && id.is_none() && self.current_id(cx).is_none() {
            self.held = false;
            self.introduce(cx);
            self.merge(cx);
        }
        let Some(id) = id.filter(|id| self.held && !id.is_station()) else {
            if self.told.take().is_some() {
                self.account
                    .update(cx, |account, cx| account.tell(None, cx));
            }
            return;
        };
        // the queue is a step ahead of the player for a moment as songs change
        if self.current_id(cx).as_ref() != Some(&id) {
            return;
        }
        let Some(now) = self.snapshot(cx) else { return };
        let known = self
            .told
            .as_ref()
            .is_some_and(|(told, before)| *told == id && now.change(before).is_none());
        if known {
            return;
        }
        let now = Arc::new(now);
        let login = self.login.clone().filter(|_| !id.plays_locally());
        self.told = Some((id, now.clone()));
        self.account
            .update(cx, |account, cx| account.tell(Some((now, login)), cx));
    }

    /// Takes playback from every other Sonora app. `handed` says that it goes on here with what one of them
    /// or the listener handed over, rather than with what was here.
    pub(super) fn claim(&mut self, handed: bool, cx: &mut Context<Self>) {
        let there = self.there.as_ref();
        let song = there.and_then(|there| current_id(&there.state));
        cx.emit(DeviceNews::Claimed(Arrival {
            song: song.map(|id| TrackId::Provider(id.to_owned())),
            handed,
        }));
        self.held = true;
        self.introduce(cx);
        self.account.read(cx).take();
        self.merge(cx);
    }

    /// Whether the other Sonora apps know where the song is by now, within the allowed slack.
    pub(super) fn steady_there(&self, cx: &App) -> bool {
        let playback = self.playback.read(cx);
        match &self.told {
            Some((_, told)) => {
                told.playing == playback.wants_playing()
                    && playback.live_position().abs_diff(told.live_position()) <= REPORT_SLACK
            }
            None => !self.held,
        }
    }

    /// Lets go of playback, since another Sonora app has it now.
    fn let_go(&mut self, cx: &mut Context<Self>) {
        self.held = false;
        cx.emit(DeviceNews::LetGo);
        self.introduce(cx);
        if self.playback.read(cx).wants_playing() || self.changing.is_some() || self.claimed {
            self.run(Command::Released, cx);
        }
        self.merge(cx);
    }

    /// Keeps what an app that is gone or was opened anew left paused, so the listener goes on with it here. Every connected app
    /// does so, and the one where play is pressed takes it.
    pub(super) fn adopt(&mut self, cx: &mut Context<Self>) {
        let Some(there) = self.there.clone() else {
            return;
        };
        let left = self.account.read(cx).knows_devices() && self.is_left(&there);
        if !left
            || self.held
            || self.changing.is_some()
            || self.native.elsewhere.is_some()
            || self.playback.read(cx).wants_playing()
            || there.state.track.is_none()
            || !self.matches(&there)
        {
            return;
        }
        let key = (there.id, there.title.clone(), there.state.position);
        if self.adopted.replace(key.clone()) == Some(key) {
            return;
        }
        self.hand(&there.tracks);
        self.goes_on(&there.state, there.began, cx);
        self.change(
            Start {
                state: there.state,
                preserve_queue: true,
                restart: true,
            },
            Reach::Handed,
            false,
            cx,
        );
    }

    /// Remembers songs another device sent, so they need no reading. One without a cover is read all the
    /// same, as only the listener's own server has it.
    fn hand(&mut self, tracks: &HashMap<String, Track>) {
        self.handed = tracks
            .iter()
            .filter(|(_, track)| track.cover.is_some())
            .map(|(id, track)| (id.clone(), track.clone()))
            .collect();
    }

    fn goes_on(&self, state: &Snapshot, began: Option<i64>, cx: &mut Context<Self>) {
        if let (Some(row), Some(began)) = (&state.track, began) {
            let id = TrackId::Provider(row.id.clone());
            self.account
                .update(cx, |account, cx| account.goes_on(id, began, cx));
        }
    }

    /// The song `id` as other devices are told of it.
    fn song(&self, id: &str, cx: &App) -> Option<Song> {
        let slug = self.slug?;
        let listed = self.listed.get(id);
        let held = || {
            let mut tracks = self.queue.read(cx).tracks();
            tracks.find(|track| track.provider_id() == Some(id))
        };
        listed.or_else(held).map(|track| account::song(slug, track))
    }

    /// Sends `command` to another Sonora app, and says whether `device` is one.
    pub(super) fn order(&self, device: &str, command: &Command) -> bool {
        let Some(id) = self.steers_sonora(device) else {
            return false;
        };
        let state = self.roster.elsewhere.as_ref();
        let state = state.filter(|elsewhere| elsewhere.device.id == device);
        let state = state.map(|elsewhere| elsewhere.state.clone());
        let song = |id: &str| {
            let slug = self.slug?;
            Some(match self.listed.get(id) {
                Some(track) => account::song(slug, track),
                None => Song {
                    provider: slug.to_owned(),
                    track: id.to_owned(),
                    ..Song::default()
                },
            })
        };
        if let Some(order) = sonora::order(command, &state.unwrap_or_default(), song) {
            self.orders.send((id, order)).ok();
        }
        true
    }

    /// Has another Sonora app start `start`, and says whether `device` is one. `tracks` are songs it names.
    pub(super) fn order_start(
        &self,
        device: &str,
        start: &Start,
        tracks: &[Track],
        cx: &App,
    ) -> bool {
        let Some(id) = self.steers_sonora(device) else {
            return false;
        };
        let song = |id: &str| {
            let track = tracks.iter().find(|track| track.provider_id() == Some(id));
            let track = track.or_else(|| self.listed.get(id))?;
            Some(account::song(self.slug?, track))
        };
        // the queue there comes in the order that is shown here from now on
        let start = Start {
            state: Arc::new(Snapshot {
                shuffle: Some(self.queue.read(cx).shuffle_mode()),
                ..bounded(&start.state)
            }),
            preserve_queue: true,
            restart: true,
        };
        let order = sonora::hand_over(&start, self.login.clone(), None, song);
        self.orders.send((id, order)).ok();
        true
    }

    /// Plays the row of the queue there that a jump names, and says whether `device` is a Sonora app.
    pub(super) fn order_jump(&self, pick: &crate::RemoteQueuePick) -> bool {
        let Some(id) = self.steers_sonora(&pick.device) else {
            return false;
        };
        let wanted = &pick.track;
        let state = self.elsewhere().map(|elsewhere| elsewhere.state.clone());
        let order = state.and_then(|state| {
            sonora::jump(&state, |row| match wanted.uid.is_empty() {
                true => row.id == wanted.id,
                false => row.uid == wanted.uid,
            })
        });
        if let Some(order) = order {
            self.orders.send((id, order)).ok();
        }
        true
    }

    /// Whether the queue on show belongs to another Sonora app, which lets this one change it. An app that
    /// only tells of its songs cannot be told which occurrence is meant.
    pub(crate) fn edits(&self) -> bool {
        self.steered().is_some_and(|remote| {
            self.steers_sonora(&remote.device.id).is_some()
                && remote.state.tracks().all(|row| !row.uid.is_empty())
        })
    }

    /// Changes the queue of the Sonora app that is on show, and says whether there is one. The caller notifies
    /// playback.
    pub(crate) fn edit(&mut self, edit: Edit, cx: &mut Context<Self>) -> bool {
        let Some(remote) = self.steered().filter(|_| self.edits()) else {
            return false;
        };
        let device = remote.device.id;
        let Some(id) = self.steers_sonora(&device) else {
            return false;
        };
        let mut upcoming = remote.state.upcoming.clone();
        let place =
            |upcoming: &[QueuedTrack], uid: &str| upcoming.iter().position(|row| row.uid == uid);
        let mut orders = Vec::new();
        match edit {
            Edit::Remove(uid) => {
                if let Some(place) = place(&upcoming, &uid) {
                    orders.push(Order::Remove {
                        place,
                        track: upcoming.remove(place).id,
                        uid: Some(uid),
                    });
                }
            }
            Edit::Move(uids, mut gap) => {
                for uid in uids {
                    let Some(from) = place(&upcoming, &uid) else {
                        continue;
                    };
                    let row = upcoming.remove(from);
                    orders.push(Order::Move {
                        from,
                        gap,
                        track: row.id.clone(),
                        uid: Some(uid),
                    });
                    let to = if gap > from { gap - 1 } else { gap };
                    let to = to.min(upcoming.len());
                    upcoming.insert(to, row);
                    // the next song goes right after this one
                    gap = to + 1;
                }
            }
            Edit::Clear => {
                // similar songs stay, as they do in the queue there
                upcoming.retain(|row| row.suggested);
                orders.push(Order::Clear);
            }
        }
        if orders.is_empty() {
            return false;
        }
        for order in orders {
            self.orders.send((id, order)).ok();
        }
        self.predict(
            &device,
            Shifting::Edit,
            |state| {
                Some(Snapshot {
                    upcoming,
                    ..state.clone()
                })
            },
            cx,
        );
        true
    }

    /// Queues the songs among `tracks` at `placement` on the Sonora app that is on show, and says whether there
    /// is one.
    pub(crate) fn queue_there(&self, tracks: &[Track], placement: QueuePlacement) -> bool {
        let id = self
            .steered()
            .and_then(|remote| self.steers_sonora(&remote.device.id));
        let (Some(id), Some(slug)) = (id, self.slug) else {
            return false;
        };
        let songs: Vec<Song> = tracks
            .iter()
            .filter(|track| track.provider_id().is_some())
            .map(|track| account::song(slug, track))
            .collect();
        let (spot, gap) = match placement {
            QueuePlacement::Next => (Spot::Next, None),
            QueuePlacement::End => (Spot::End, None),
            QueuePlacement::Last => (Spot::Last, None),
            QueuePlacement::Gap(gap) => (Spot::End, Some(gap)),
        };
        if !songs.is_empty() {
            self.orders
                .send((id, Order::Queue { songs, spot, gap }))
                .ok();
        }
        true
    }

    /// Where the music is that a move takes along. `None` while there is none, or when it only plays here.
    fn music(&self, cx: &App) -> Option<Music> {
        if let Some(elsewhere) = self.elsewhere() {
            let there = self.there.as_ref();
            let there = there.filter(|there| there.device.id == elsewhere.device.id);
            return Some(Music {
                source: match there {
                    Some(there) => Source::Sonora(there.id),
                    None => Source::Native(elsewhere.device.id.clone()),
                },
                login: self.login.clone(),
                provider: self.slug?.to_owned(),
                state: elsewhere.state.clone(),
                began: there.and_then(|there| there.began),
            });
        }
        if let Some(there) = self.outside() {
            return there.state.track.is_some().then(|| Music {
                source: Source::Sonora(there.id),
                login: there.login.clone(),
                provider: there.provider.clone(),
                state: there.state.clone(),
                began: there.began,
            });
        }
        let mut state = self.snapshot(cx).filter(|state| state.track.is_some())?;
        if state.context.is_none() {
            let queue = self.queue.read(cx);
            state.upcoming = queue.connect_upcoming().take(LOOSE_LIMIT).collect();
        }
        let id = self.current_id(cx)?;
        Some(Music {
            source: Source::Here,
            login: self.login.clone(),
            provider: self.slug?.to_owned(),
            began: self.account.read(cx).began(&id, cx),
            state: Arc::new(state),
        })
    }

    /// The app that plays music of another provider or account, which this one neither shows nor controls.
    fn outside(&self) -> Option<&There> {
        let (_, there) = self.companion_playing()?;
        (there.state.playing && !(self.matches(there) && there.state.track.is_some()))
            .then_some(there)
    }

    /// Whether playback is on another device, shown here or not.
    pub fn plays_away(&self) -> bool {
        self.away().is_some() || self.outside().is_some()
    }

    /// The kind of the device that has playback, when it is another one.
    pub fn away_kind(&self) -> Option<DeviceKind> {
        if let Some(away) = self.away() {
            return Some(away.device.kind);
        }
        self.outside()?;
        let (companion, _) = self.companion_playing()?;
        Some(companion.device.kind)
    }

    /// The slug of the account slot here that plays music of `login`, or of the provider alone when an older
    /// app does not say whose it is.
    fn slot_for(&self, login: Option<&Login>, provider: &str) -> Option<&'static str> {
        let fits = |slug: &str, own: &Login| match login {
            Some(login) => own.fits(login),
            None => account::same_service(slug, provider),
        };
        if let (Some(slug), Some(own)) = (self.slug, &self.login)
            && fits(slug, own)
        {
            return Some(slug);
        }
        // an account not opened yet can be any, so the one that is known to be right goes first
        let mut slots = self.logins.iter();
        let slot = slots
            .find(|(_, own)| Some(own) == login)
            .or_else(|| self.logins.iter().find(|(slug, own)| fits(slug, own)))?;
        Some(slot.0)
    }

    /// Why music of `login` does not play here.
    fn access(&self, login: Option<&Login>, provider: &str) -> Access {
        match login {
            Some(login) => sonora::access(self.logins.iter().map(|(_, own)| own), login),
            None if self.slot_for(None, provider).is_some() => Access::Granted,
            None => Access::SignedOut,
        }
    }

    fn note(&self, access: Access, login: Option<&Login>, cx: &App) -> Option<DeviceNote> {
        let kind = login.map(|login| login.provider.as_str());
        let name = kind.and_then(|kind| self.session.read(cx).name_of(kind));
        match access {
            Access::Granted => None,
            Access::SignedOut => name.map(DeviceNote::SignedOut),
            Access::OtherAccount => name.map(DeviceNote::OtherAccount),
        }
    }

    /// The device list: this computer, the devices of the provider and the listener's other Sonora apps.
    /// Empty while there is nothing besides this computer to choose.
    pub fn rows(&self, cx: &App) -> Vec<DeviceRow> {
        if !self.available() {
            return Vec::new();
        }
        let away = self.away();
        let current = match (away, self.outside()) {
            (Some(away), _) => {
                let twin = self.twin(&away.device);
                let device = twin.map_or(&away.device, |twin| &twin.device);
                DevicePlace::Device(device.id.clone())
            }
            (None, Some(there)) => DevicePlace::Device(there.device.id.clone()),
            (None, None) => DevicePlace::Here,
        };
        let local = self.playback.read(cx).track();
        let local = local.and_then(|track| track.id.as_ref());
        let around = Around {
            fixed: current == DevicePlace::Here && local.is_some_and(TrackId::plays_locally),
            music: self.music(cx),
            current,
        };
        let mut rows = Vec::new();
        // while Soloist plays for this app, only another device gives it something to take back
        if self.can_transfer_here()
            || !self.companions.is_empty()
            || around.current != DevicePlace::Here
        {
            rows.push(self.row_here(&around, cx));
        }
        rows.extend(self.roster.devices.iter().map(|device| {
            let companion = self.direct().find(|own| own.device.id == device.id);
            match companion {
                Some(companion) => self.row_of(companion, device, &around, cx),
                None => self.row_native(device, &around, cx),
            }
        }));
        rows
    }

    fn row_here(&self, around: &Around, cx: &App) -> DeviceRow {
        let current = around.current == DevicePlace::Here;
        let music = around.music.as_ref();
        let access = match (current, music) {
            (true, _) => Access::Granted,
            (false, Some(music)) => self.access(music.login.as_ref(), &music.provider),
            (false, None) => Access::SignedOut,
        };
        let fixed = !current && music.is_none();
        DeviceRow {
            place: DevicePlace::Here,
            name: None,
            kind: DeviceKind::Computer,
            current,
            pending: false,
            reachable: access == Access::Granted,
            note: match fixed {
                true => Some(DeviceNote::Fixed),
                false => self.note(access, music.and_then(|music| music.login.as_ref()), cx),
            },
        }
    }

    fn row_native(&self, device: &Device, around: &Around, cx: &App) -> DeviceRow {
        let place = DevicePlace::Device(device.id.clone());
        // the provider's devices only play music of the account in use
        let foreign = around
            .music
            .as_ref()
            .filter(|music| !self.uses(music.login.as_ref(), &music.provider));
        let access = match foreign {
            Some(_) => Access::OtherAccount,
            None => Access::Granted,
        };
        let same_provider = foreign.is_some_and(|music| {
            music.login.as_ref().map(|login| &login.provider)
                == self.login.as_ref().map(|login| &login.provider)
        });
        let note = match same_provider {
            true => self.note(access, foreign.and_then(|music| music.login.as_ref()), cx),
            false => None,
        };
        DeviceRow {
            current: around.current == place,
            pending: self.connecting() == Some(device.id.as_str()),
            place,
            name: Some(device.name.clone().into()),
            kind: device.kind,
            reachable: access == Access::Granted,
            note,
        }
    }

    fn row_of(
        &self,
        companion: &Companion,
        device: &Device,
        around: &Around,
        cx: &App,
    ) -> DeviceRow {
        let place = DevicePlace::Device(device.id.clone());
        let current = around.current == place;
        let music = around.music.as_ref();
        let login = music.and_then(|music| music.login.as_ref());
        let access = match (music, current) {
            // it is there already, and showing it here takes the same account here
            (Some(music), true) => self.access(login, &music.provider),
            (Some(_), false) => login.map_or(Access::Granted, |login| companion.access(login)),
            (None, _) => Access::Granted,
        };
        let twin = self
            .native
            .devices
            .iter()
            .filter(|native| self.twin(native).is_none())
            .any(|native| native.name.eq_ignore_ascii_case(&device.name));
        let plays = current
            && self
                .there
                .as_ref()
                .is_some_and(|there| there.id == companion.id && there.state.playing);
        let fixed = (!current && around.fixed).then_some(DeviceNote::Fixed);
        DeviceRow {
            place,
            name: Some(device.name.clone().into()),
            kind: device.kind,
            current,
            pending: self.connecting() == Some(device.id.as_str()),
            reachable: music.is_some() && access == Access::Granted,
            // why the music there cannot come here stands beside this computer
            note: plays.then_some(DeviceNote::Playing).or_else(|| {
                fixed
                    .or_else(|| self.note(access, login, cx))
                    .or_else(|| twin.then_some(DeviceNote::Sonora))
            }),
        }
    }

    /// Moves playback to `place`. A device that has it already keeps it, and this app follows it by opening the
    /// account the music there is from.
    pub fn move_to(&mut self, place: &DevicePlace, cx: &mut Context<Self>) {
        let companion = |id: &str| self.direct().find(|own| own.device.id == id).cloned();
        match place {
            DevicePlace::Here => self.bring_here(cx),
            DevicePlace::Device(id) => match companion(id) {
                Some(companion) => self.send_to(&companion, cx),
                None => self.transfer_native(id, cx),
            },
        }
    }

    /// Goes on here with what another device plays, from where it is there.
    fn bring_here(&mut self, cx: &mut Context<Self>) {
        let Some(music) = self.music(cx) else {
            return;
        };
        match &music.source {
            Source::Here => {}
            Source::Native(_) => match self.can_transfer_here() {
                true => self.transfer_here(cx),
                false => self.take_back(cx),
            },
            Source::Sonora(_) => {
                let tracks = self.there.as_ref().map(|there| there.tracks.clone());
                let tracks = tracks.unwrap_or_default();
                let start = Start {
                    state: music.state.clone(),
                    preserve_queue: true,
                    restart: true,
                };
                self.connecting = None;
                self.receive(start, &music, &tracks, cx);
            }
        }
    }

    /// Has the Sonora app `companion` go on with the music, or follows it when the music is there.
    fn send_to(&mut self, companion: &Companion, cx: &mut Context<Self>) {
        let Some(music) = self.music(cx) else {
            return;
        };
        if music.source == Source::Sonora(companion.id) {
            if self.outside().is_some()
                && let Some(slug) = self.slot_for(music.login.as_ref(), &music.provider)
            {
                self.session
                    .update(cx, |session, cx| session.switch(slug, cx));
            }
            return;
        }
        let granted = music
            .login
            .as_ref()
            .is_none_or(|login| companion.access(login) == Access::Granted);
        if !granted {
            return;
        }
        let start = Start {
            state: Arc::new(music.state.handed_over()),
            preserve_queue: true,
            restart: true,
        };
        let there = self.there.as_ref();
        let there = there.filter(|there| music.source == Source::Sonora(there.id));
        let song = |id: &str| match there {
            Some(there) => {
                let track = self.listed.get(id).or_else(|| there.tracks.get(id))?;
                Some(account::song(&music.provider, track))
            }
            None => self.song(id, cx),
        };
        let order = sonora::hand_over(&start, music.login.clone(), music.began, song);
        self.orders.send((companion.id, order)).ok();
        self.connect_to(
            companion.device.id.clone(),
            music.state.playing,
            music.source,
            cx,
        );
    }

    /// Has a device of the provider's own network go on with the music.
    fn transfer_native(&mut self, device: &str, cx: &mut Context<Self>) {
        let music = self.music(cx);
        let Some(music) = music.filter(|music| matches!(music.source, Source::Sonora(_))) else {
            return self.transfer(device, cx);
        };
        let Some(link) = &self.link else { return };
        if !self.uses(music.login.as_ref(), &music.provider) {
            return;
        }
        // the provider does not know of the music on the other app, so its device starts it anew
        let start = Start {
            state: Arc::new(music.state.handed_over()),
            preserve_queue: true,
            restart: true,
        };
        link.send(Request::Control(device.to_owned(), Command::Start(start)));
        self.connect_to(device.to_owned(), music.state.playing, music.source, cx);
    }

    /// Shows playback on its way to `device` until it has it or [`CONNECT_LIMIT`] has passed.
    pub(super) fn connect_to(
        &mut self,
        device: String,
        playing: bool,
        source: Source,
        cx: &mut Context<Self>,
    ) {
        let limit = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CONNECT_LIMIT).await;
            this.update(cx, |this, cx| {
                let gone = this.connecting.take();
                if let Some(gone) = gone
                    && let Some(id) = this.steers_sonora(&gone.device)
                {
                    this.say_lost(id, cx);
                }
                cx.notify();
            })
            .ok();
        });
        self.connecting = Some(Connecting {
            device,
            playing,
            source,
            _limit: limit,
        });
        cx.notify();
    }

    /// Takes in that `device` has playback, which ends a move there and pauses the device it came from.
    pub(super) fn arrived(&mut self, device: &str, playing: bool, cx: &mut Context<Self>) {
        let came = self
            .connecting
            .take_if(|moving| moving.device == device && (playing || !moving.playing));
        let Some(came) = came else { return };
        let sonora = self.steers_sonora(device).is_some();
        match came.source {
            // the network of a provider pauses its own devices
            Source::Native(from) if sonora => {
                if let Some(link) = &self.link {
                    link.send(Request::Control(from, Command::Pause));
                }
            }
            Source::Sonora(from) if !sonora => {
                self.orders.send((from, Order::Pause)).ok();
            }
            _ => {}
        }
        cx.notify();
    }

    /// Takes in that an order did not reach the Sonora app `id`.
    fn lost(&mut self, id: i64, cx: &mut Context<Self>) {
        let device = self.companions.iter().find(|own| own.id == id);
        let Some(device) = device.map(|own| own.device.id.clone()) else {
            return cx.emit(DeviceNews::Unreachable {
                device: id,
                said: false,
            });
        };
        let moving = self.connecting.take_if(|moving| moving.device == device);
        let shown = self.elsewhere();
        let said = moving.is_some() || shown.is_some_and(|there| there.device.id == device);
        if said {
            self.say_lost(id, cx);
        }
        cx.emit(DeviceNews::Unreachable { device: id, said });
        cx.notify();
    }

    pub(crate) fn say_lost(&self, id: i64, cx: &mut Context<Self>) {
        let name = self.companions.iter().find(|own| own.id == id);
        let name = name.map(|own| own.device.name.clone());
        Toasts::post(
            Toast::new(Outcome::Failed, "toast-account-device-lost").name(name.unwrap_or_default()),
            cx,
        );
    }

    /// Starts music another device had, once the account it is from is open here.
    fn receive(
        &mut self,
        start: Start,
        music: &Music,
        tracks: &HashMap<String, Track>,
        cx: &mut Context<Self>,
    ) {
        let login = music.login.as_ref();
        let Some(slug) = self.slot_for(login, &music.provider) else {
            return log::warn!("connect: no account here plays what another device sent");
        };
        self.goes_on(&start.state, music.began, cx);
        if self.slug == Some(slug) && self.login.is_some() {
            self.hand(tracks);
            return self.start(start, cx);
        }
        let slot = self.logins.iter().find(|(own, _)| *own == slug);
        let Some(login) = login.or_else(|| slot.map(|(_, login)| login)).cloned() else {
            return;
        };
        let limit = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CONNECT_LIMIT).await;
            this.update(cx, |this, _| this.due = None).ok();
        });
        self.due = Some(Due {
            login,
            start,
            _limit: limit,
        });
        self.session
            .update(cx, |session, cx| session.switch(slug, cx));
    }

    /// Starts the music that waited for its account, unless another one was opened.
    pub(super) fn start_due(&mut self, cx: &mut Context<Self>) {
        let Some(own) = &self.login else { return };
        let Some(due) = self.due.take() else { return };
        match due.login.fits(own) {
            true => self.start(due.start, cx),
            false => log::warn!("connect: the music sent here is from another account"),
        }
    }

    /// Does what another Sonora app asks of this one.
    fn obey(&mut self, order: Order, cx: &mut Context<Self>) {
        match order {
            Order::Resume => self.run(Command::Play, cx),
            Order::Pause => self.run(Command::Pause, cx),
            Order::Next => self.run(Command::Next, cx),
            Order::Previous => self.run(Command::Previous, cx),
            Order::Seek { position_ms } => {
                self.run(Command::Seek(Duration::from_millis(position_ms)), cx);
            }
            Order::Shuffle { on } => self.run(Command::Shuffle(on.into()), cx),
            Order::Repeat { repeat } => {
                self.run(Command::Repeat(sonora::repeat_here(repeat)), cx);
            }
            Order::Autoplay { on } => self.run(Command::Autoplay(on), cx),
            Order::Volume { percent } => {
                self.run(Command::Volume(f32::from(percent.min(100)) / 100.), cx);
            }
            Order::Start {
                songs,
                index,
                position_ms,
                shuffled,
                began,
                state,
            } => {
                let at = Duration::from_millis(position_ms);
                let handed = state.and_then(|state| Handover::read(&state, at));
                match handed {
                    Some(handed) => self.take_over(handed, &songs, began, cx),
                    None => self.play_songs(&songs, index, at, shuffled, began, cx),
                }
            }
            Order::Queue { songs, spot, gap } => {
                let tracks = self.playable(&songs);
                let placement = match (gap, spot) {
                    (Some(gap), _) => QueuePlacement::Gap(self.gap(gap, cx)),
                    (None, Spot::Next) => QueuePlacement::Next,
                    (None, Spot::End) => QueuePlacement::End,
                    (None, Spot::Last) => QueuePlacement::Last,
                };
                self.here(cx, |playback, cx| {
                    playback.place(tracks, None, placement, cx);
                });
                self.dress(&songs, cx);
            }
            Order::Jump { place, track, uid } => {
                let uid = self.occurrence(place, &track, uid, cx);
                // a pick of the current song toggles playback here, but the other device wants it to play
                let current = uid
                    .as_ref()
                    .and_then(|uid| self.queue.read(cx).position(uid))
                    == Some(QueuePosition::Current);
                match uid {
                    Some(_) if current => self.run(Command::Play, cx),
                    Some(uid) => self.run(Command::SelectQueue(uid), cx),
                    None => {}
                }
            }
            Order::Remove { place, track, uid } => {
                let uid = self.occurrence(place, &track, uid, cx);
                let position = uid.and_then(|uid| self.queue.read(cx).position(&uid));
                if let Some(position @ QueuePosition::Upcoming(_)) = position {
                    self.queue
                        .update(cx, |queue, cx| queue.remove_for(Some(position), cx));
                }
            }
            Order::Move {
                from,
                gap,
                track,
                uid,
            } => {
                let gap = self.gap(gap, cx);
                if let Some(uid) = self.occurrence(from, &track, uid, cx) {
                    self.here(cx, |playback, cx| {
                        playback.move_queued(&uid, gap, cx);
                    });
                }
            }
            Order::Clear => self
                .queue
                .update(cx, |queue, cx| queue.remove_for(None, cx)),
            Order::Session { ask, id } => cx.emit(DeviceNews::Asked { ask, id }),
            Order::Unknown => log::warn!("connect: a newer app asked for something unknown"),
        }
    }

    /// Goes on with the whole player another device handed over.
    fn take_over(
        &mut self,
        handed: Handover,
        songs: &[Song],
        began: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let provider = songs.first().map(|song| song.provider.clone());
        let tracks = songs.iter().filter_map(|song| {
            let track = account::track(song);
            Some((track.provider_id()?.to_owned(), track))
        });
        let music = Music {
            source: Source::Here,
            provider: provider.unwrap_or_default(),
            login: handed.login,
            state: handed.start.state.clone(),
            began,
        };
        self.receive(handed.start, &music, &tracks.collect(), cx);
    }

    /// Plays the songs an app sent that tells of nothing else, as a phone does.
    fn play_songs(
        &mut self,
        songs: &[Song],
        index: usize,
        at: Duration,
        shuffled: bool,
        began: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let Some(chosen) = songs.get(index) else {
            return;
        };
        if self.slot_for(None, &chosen.provider) != self.slug || self.slug.is_none() {
            return log::warn!("connect: no account in use plays what another device sent");
        }
        let id = account::track(chosen).id;
        let tracks = self.playable(songs);
        let index = tracks.iter().position(|track| track.id == id);
        if let (Some(id), Some(began)) = (id, began) {
            self.account
                .update(cx, |account, cx| account.goes_on(id, began, cx));
        }
        self.here(cx, |playback, cx| match (shuffled, index) {
            (true, _) => playback.shuffle_any(tracks, None, cx),
            (false, Some(index)) => playback.start_at(tracks, index, None, at, cx),
            (false, None) => {}
        });
        self.dress(songs, cx);
    }

    /// The tracks of `songs` that the account in use plays.
    fn playable(&self, songs: &[Song]) -> Vec<Track> {
        songs
            .iter()
            .filter(|song| {
                self.slug
                    .is_some_and(|slug| account::same_service(slug, &song.provider))
            })
            .map(account::track)
            .filter(|track| track.playable)
            .collect()
    }

    /// Asks the provider for the songs that came without a cover and puts its copies in the queue. No device is
    /// told the covers of a listener's own server, so each asks that server itself.
    fn dress(&mut self, songs: &[Song], cx: &mut Context<Self>) {
        let bare: Vec<String> = self
            .playable(songs)
            .iter()
            .filter(|track| track.cover.is_none())
            .filter_map(|track| track.provider_id().map(str::to_owned))
            .collect();
        let Some(client) = self.session.read(cx).client().filter(|_| !bare.is_empty()) else {
            return;
        };
        self.dressing = Some(self.io.load(
            async move { client.tracks_by_id(&bare).await },
            |this: &mut Self, found, cx| {
                let found = match found {
                    Ok(found) => found,
                    Err(error) => {
                        return log::warn!("connect: cannot look up queued songs: {error:#}");
                    }
                };
                let known = |id: &TrackId| found.get(id.provider()?);
                this.queue.update(cx, |queue, cx| queue.refresh(known, cx));
                this.playback.update(cx, |playback, cx| {
                    for track in found.values() {
                        playback.refresh_track(track, cx);
                    }
                });
            },
            cx,
        ));
    }

    /// The occurrence in the queue here that another device means, by its `uid`, by its `place` among the
    /// songs it was told of, or by the song alone when the queue has moved on since.
    fn occurrence(
        &self,
        place: usize,
        track: &str,
        uid: Option<String>,
        cx: &App,
    ) -> Option<String> {
        let queue = self.queue.read(cx);
        if let Some(uid) = uid {
            return queue.position(&uid).map(|_| uid);
        }
        let id = TrackId::from(track);
        let told = self
            .upcoming_told(cx)
            .nth(place)
            .filter(|(_, track)| track.id.as_ref() == Some(&id))
            .map(|(index, _)| index);
        let index = told.or_else(|| queue.upcoming_index(&id))?;
        queue.uid(QueuePosition::Upcoming(index)).map(str::to_owned)
    }

    /// The gap in the queue here that another device counts as `gap`, which knows nothing of the songs that
    /// only play here.
    fn gap(&self, gap: usize, cx: &App) -> usize {
        let mut last = 0;
        for (told, (index, _)) in self.upcoming_told(cx).enumerate() {
            if told == gap {
                return index;
            }
            last = index + 1;
        }
        last
    }

    /// The upcoming songs that other devices are told of, with their index in the queue.
    fn upcoming_told<'a>(&self, cx: &'a App) -> impl Iterator<Item = (usize, &'a Track)> {
        let upcoming = self.queue.read(cx).upcoming().enumerate();
        upcoming.filter(|(_, track)| track.provider_id().is_some())
    }
}

/// `state` with as many upcoming songs as an order carries. The other app reads the rest of a collection from
/// the provider.
fn bounded(state: &Snapshot) -> Snapshot {
    let limit = match state.context {
        Some(_) => UPCOMING_QUEUE_LIMIT,
        None => LOOSE_LIMIT,
    };
    let mut state = state.clone();
    state.upcoming.truncate(limit);
    state
}
