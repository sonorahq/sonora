//! The place in a Sonora Session that all of the listener's devices share. The device that plays is in the
//! session, the others show it, and whichever takes the music over takes the place in the session too.
//! `account::place` has the rules of it, which the phone apps follow as well.

use std::time::Duration;

use account::SessionAsk;
use account::place::{Answer, Arrival, Place, Refused};
use gpui::{App, Context, SharedString};
use rooms::room::{CODE_LENGTH, Held, Room};
use rooms::seat::{Seat, Ticket, Token, Wait};
use rooms::wire::{Reason, Request};

use super::Listening;
use crate::devices::DeviceNews;
use crate::{Outcome, Toasts};

/// How often what the other devices have yet to tell is looked at.
const LOOK: Duration = Duration::from_secs(1);
/// How long a pause that the provider's own network asked for waits for a word of the Sonora app that caused
/// it. Without one the listener moved to another kind of device, and the session hears of the pause.
const WORD: Duration = Duration::from_secs(3);

impl Listening {
    /// Takes in what became of playback here, and what the listener's other devices tell and ask.
    pub(super) fn on_devices(&mut self, news: &DeviceNews, cx: &mut Context<Self>) {
        match news {
            DeviceNews::Changed => self.mind_place(cx),
            DeviceNews::Claimed(arrival) => self.arrive(arrival.clone(), cx),
            DeviceNews::LetGo => {
                self.aside = self.room.is_some();
                self.doubting = None;
                cx.notify();
            }
            DeviceNews::Released => self.doubt(cx),
            DeviceNews::Asked { ask, id } => self.serve(ask.clone(), id.clone(), cx),
            DeviceNews::Unreachable { device, said } => {
                if self.place.unreached().is_some() {
                    if !said {
                        self.devices
                            .update(cx, |devices, cx| devices.say_lost(*device, cx));
                    }
                    cx.notify();
                }
            }
        }
    }

    /// Goes on in the session here, since the music is here now.
    fn arrive(&mut self, arrival: Arrival, cx: &mut Context<Self>) {
        self.doubting = None;
        if self.room.is_some() {
            let was_aside = std::mem::take(&mut self.aside);
            if self.arrival.is_some() {
                self.arrival = Some(arrival);
            } else if was_aside {
                self.come_back(arrival, cx);
            }
            return;
        }
        // a start or a join under way brings a session of its own
        if self.asking {
            return;
        }
        let Some(seat) = self.place.take() else {
            return;
        };
        log::info!("listening {}: taking the place over", seat.room.tag());
        let code = seat.room.code.clone();
        self.ticket = Some(seat.ticket);
        self.room = Some(seat.room);
        self.arrival = Some(arrival);
        if let Some(request) = self.join_request(code, cx) {
            self.connect(request, cx);
        }
    }

    /// Goes on in the session this app never left while another device had the music.
    fn come_back(&mut self, arrival: Arrival, cx: &mut Context<Self>) {
        self.baseline = None;
        match self.shared.clone().filter(|state| {
            let playback = self.playback.read(cx);
            arrival.follows(
                state,
                self.playing_id(cx).as_ref(),
                playback.wants_playing(),
            )
        }) {
            Some(state) => {
                self.settle(cx);
                self.waiting = Some(state);
                self.catch_up(cx);
            }
            None => {
                self.waiting = None;
                let playback = self.playback.read(cx);
                (self.seeks, self.ends, self.fails) =
                    (playback.seeks(), playback.ends(), playback.fails());
                self.publish(cx);
            }
        }
        cx.notify();
    }

    /// Holds a pause back that may come from another Sonora app taking the music over, until that app or
    /// [`WORD`] tells.
    fn doubt(&mut self, cx: &mut Context<Self>) {
        let connected = !self.devices.read(cx).companions().is_empty();
        if self.room.is_none() || self.aside || !connected {
            return;
        }
        self.aside = true;
        self.doubting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WORD).await;
            this.update(cx, |this, cx| {
                this.doubting = None;
                if this.devices.read(cx).leader().is_none() {
                    this.aside = false;
                    this.publish(cx);
                }
            })
            .ok();
        }));
    }

    /// Brings the session on show in line with what the other devices tell of theirs.
    pub(super) fn mind_place(&mut self, cx: &mut Context<Self>) {
        if self.account.read(cx).member().is_none() {
            self.place = Place::default();
            self.looking = None;
            return cx.notify();
        }
        // what is known of the devices may be out of date while the connection is made again
        let (answer, overtaken) = match self.account.read(cx).knows_devices() {
            true => {
                let devices = self.devices.read(cx);
                let (companions, leader) = (devices.companions(), devices.leader());
                let answer = self.place.follow(companions, leader);
                let own = self.ticket.as_ref().filter(|_| self.room.is_some());
                let overtaken = own.is_some_and(|own| {
                    Place::is_overtaken(own, companions, leader, devices.leads())
                });
                (answer, overtaken)
            }
            false => (None, false),
        };
        if overtaken {
            self.pass_seat(cx);
        }
        match answer {
            Some(Answer::Refused(refused)) => {
                self.say_denied(refused.reason, refused.provider, cx);
            }
            Some(Answer::Silent) => {
                Toasts::show(Outcome::Failed, "toast-session-failed", cx);
            }
            None => {}
        }
        cx.notify();
    }

    /// Tells the other devices of the place here once it changed, and keeps looking at what they have yet to
    /// tell. Runs after every change of this entity.
    pub(super) fn tell_place(&mut self, cx: &mut Context<Self>) {
        // the others hear of the place once the server let this app have it
        let seat = self.seat().filter(|_| self.was.is_some());
        if self.seated != seat {
            self.seated = seat.clone();
            if let Some(seat) = &seat {
                self.place.settle(&seat.ticket);
            }
            self.devices
                .update(cx, |devices, cx| devices.tell_seat(seat, cx));
        }
        if self.room().is_none() && !self.asking() {
            self.code_shown = false;
        }
        if !self.place.waits() {
            self.looking = None;
        } else if self.looking.is_none() {
            self.looking = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(LOOK).await;
                    if this.update(cx, |this, cx| this.mind_place(cx)).is_err() {
                        return;
                    }
                }
            }));
        }
    }

    /// The place this app has in a session, for the other devices.
    fn seat(&self) -> Option<Seat> {
        Some(Seat {
            ticket: self.ticket.clone()?,
            room: self.room.clone()?,
            reconnecting: self.retry.is_some() || self.asking,
            wait: self.hold.as_ref().map(|hold| Wait {
                song: hold.song.to_string(),
                looking: matches!(hold.waiting, Held::Looking),
            }),
        })
    }

    /// Leaves the place to the device that has it now. The session goes on, and it still shows here.
    pub(super) fn pass_seat(&mut self, cx: &mut Context<Self>) {
        if let Some(seat) = self.seat() {
            log::info!("listening {}: another device goes on", seat.room.tag());
            self.place.pass(seat);
        }
        self.reset(cx);
    }

    /// Drops the session, which is over for all of the listener's devices.
    pub(super) fn end_session(&mut self, cx: &mut Context<Self>) {
        if let Some(ticket) = self.ticket.take() {
            self.place.leave(ticket);
        }
        self.reset(cx);
    }

    /// Makes up what the place in the next session goes by, on the server the settings name.
    pub(super) fn new_ticket(&mut self, cx: &mut Context<Self>) -> Option<Token> {
        match Ticket::new(self.server(cx)) {
            Ok(ticket) => {
                let token = ticket.token.clone();
                self.ticket = Some(ticket);
                Some(token)
            }
            Err(error) => {
                log::warn!("listening: {error:#}");
                self.deny(Reason::Invalid, None, "toast-session-failed", cx);
                None
            }
        }
    }

    /// Says that a start or a join did not work out, to the device that asked for it or with the toast `key`
    /// here.
    pub(super) fn deny(
        &mut self,
        reason: Reason,
        provider: Option<String>,
        key: &'static str,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.asked_by.take() else {
            let outcome = match key {
                "toast-session-needs-provider" | "toast-session-join-needs-provider" => {
                    Outcome::Info
                }
                _ => Outcome::Failed,
            };
            return Toasts::show(outcome, key, cx);
        };
        let refused = Refused {
            id,
            reason,
            provider,
        };
        self.devices
            .update(cx, |devices, cx| devices.tell_refused(refused, cx));
    }

    /// Does what another device asks for about sessions, and tells it when that does not work out.
    fn serve(&mut self, ask: SessionAsk, id: String, cx: &mut Context<Self>) {
        if self.asking && matches!(ask, SessionAsk::Start | SessionAsk::Join { .. }) {
            let earlier = self.asked_by.replace(id);
            self.deny(Reason::Busy, None, "toast-session-failed", cx);
            self.asked_by = earlier;
            return;
        }
        match ask {
            SessionAsk::Start => {
                self.asked_by = Some(id);
                self.start_here(cx);
            }
            SessionAsk::Join { code } => {
                self.asked_by = Some(id);
                self.join_here(code, cx);
            }
            SessionAsk::Leave => self.leave_here(cx),
            SessionAsk::Kick { member } => self.kick_here(&member),
            SessionAsk::Unknown => {
                log::warn!("listening: a newer app asked for something unknown");
            }
        }
        // one that is under way answers later
        if !self.asking {
            self.asked_by = None;
        }
    }

    /// Has the device that is in the session, or the one with the music, do `ask`. Answers false when that is
    /// up to this app.
    fn pass_on(&mut self, ask: SessionAsk, cx: &mut Context<Self>) -> bool {
        if self.room.is_some() || self.asking {
            return false;
        }
        let devices = self.devices.read(cx);
        let Some(target) = self.place.target(devices.companions(), devices.leader()) else {
            return false;
        };
        let order = self.place.ask(ask);
        self.account.read(cx).orders().send((target, order)).ok();
        cx.notify();
        true
    }

    /// The session the listener is in, on this device or on another one.
    pub fn room(&self) -> Option<&Room> {
        let there = || self.place.seat().map(|seat| &seat.room);
        self.room.as_ref().or_else(there)
    }

    /// Whether a start or join is on its way.
    pub fn asking(&self) -> bool {
        (self.asking || self.place.is_asking()) && self.room().is_none()
    }

    /// Whether the connection dropped and is being made again.
    pub fn reconnecting(&self) -> bool {
        match (&self.room, self.place.seat()) {
            (Some(_), _) => self.retry.is_some() || self.asking,
            (None, Some(seat)) => seat.reconnecting || self.place.is_away(),
            (None, None) => false,
        }
    }

    /// The session's song that playback is held for where the listener's music plays, and what the hold waits
    /// for. The controls go dim and say as much.
    pub fn held(&self) -> Option<(SharedString, Held)> {
        if self.room.is_some() {
            let hold = self.hold.as_ref().filter(|_| !self.aside)?;
            return Some((hold.song.clone(), hold.waiting));
        }
        let wait = self.place.seat()?.wait.as_ref()?;
        let held = match wait.looking {
            true => Held::Looking,
            false => Held::MovingOn,
        };
        Some((wait.song.clone().into(), held))
    }

    /// Whether moving to another song is held too. Only the listener hosting the session can move it off a
    /// song their service does not have, so for everyone else the whole transport waits.
    pub fn held_from_moving_on(&self) -> bool {
        self.held().is_some() && !self.room().is_some_and(Room::hosting)
    }

    /// Starts a session on the current provider, where the listener's music plays. Its code shows once the
    /// server hands it out.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.room().is_some() || self.asking || self.place.is_asking() {
            return;
        }
        if !self.pass_on(SessionAsk::Start, cx) {
            self.start_here(cx);
        }
        self.code_shown = self.asking || self.place.is_asking();
    }

    /// Joins the session `code` names, on the device with the listener's music.
    pub fn join(&mut self, code: &str, cx: &mut Context<Self>) {
        let code: String = code.chars().filter(char::is_ascii_digit).collect();
        let same = self.room().is_some_and(|room| room.code == code);
        if code.len() != CODE_LENGTH || same || self.asking || self.place.is_asking() {
            return;
        }
        if !self.pass_on(SessionAsk::Join { code: code.clone() }, cx) {
            self.join_here(code, cx);
        }
    }

    /// Leaves the session with all of the listener's devices, which ends it for everyone when they host it.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if self.room.is_some() || self.asking {
            return self.leave_here(cx);
        }
        if self.place.is_asking() {
            self.place.give_up();
            return cx.notify();
        }
        let Some(hosting) = self.place.seat().map(|seat| seat.room.hosting()) else {
            return;
        };
        if !self.pass_on(SessionAsk::Leave, cx) {
            self.place.forget_seat();
        }
        self.say_left(hosting, cx);
        cx.notify();
    }

    /// Removes the member `id` from the session the listener hosts. The server ignores it from anyone who does
    /// not host.
    pub fn kick(&mut self, id: &str, cx: &mut Context<Self>) {
        let ask = SessionAsk::Kick {
            member: id.to_owned(),
        };
        if !self.pass_on(ask, cx) {
            self.kick_here(id);
        }
    }

    pub(super) fn say_left(&self, hosting: bool, cx: &mut Context<Self>) {
        let key = match hosting {
            true => "toast-session-ended",
            false => "toast-session-left",
        };
        Toasts::show(Outcome::Done, key, cx);
    }

    fn kick_here(&self, id: &str) {
        let hosting = self.room.as_ref().is_some_and(Room::hosting);
        if let (true, Some(link)) = (hosting, &self.link) {
            log::info!(
                "listening {}: removing {} from the session",
                self.tag(),
                self.named(id)
            );
            link.send(Request::Kick {
                member: id.to_owned(),
            });
        }
    }

    /// The song that plays or loads here.
    pub(super) fn playing_id(&self, cx: &App) -> Option<music::TrackId> {
        let current = self.queue.read(cx).current();
        current.and_then(|track| track.id.clone())
    }
}
