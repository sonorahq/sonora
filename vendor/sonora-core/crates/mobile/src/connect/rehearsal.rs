//! Stands in for Spotify where nobody has an account it denies. Builds with debug assertions take
//! `SONORA_REHEARSE_DENIAL` from the environment, the slug of an account that is then denied every
//! song and gets a made up phone and speaker to play on. Release builds have none of this.

use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use music::connect::{
    Command, Connect, Device, DeviceKind, Elsewhere, Event, Repeat, Request, Roster, Snapshot,
};
use music::{
    PlaybackConfig, PlaybackEvent, PlaybackEvents, PlaybackFactory, Player, TrackId, Tuning,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// How long every song of the made up devices lasts.
pub(crate) const LENGTH: Duration = Duration::from_secs(180);
/// How long they take to do what they are told.
const LAG: Duration = Duration::from_millis(300);

static SLUG: LazyLock<Option<String>> =
    LazyLock::new(|| std::env::var("SONORA_REHEARSE_DENIAL").ok());
static LINK: LazyLock<Arc<Connect>> = LazyLock::new(|| Arc::new(world(vec![phone(), speaker()])));

/// The account that is denied for show.
pub(crate) fn slug() -> Option<&'static str> {
    SLUG.as_deref()
}

/// The device network of that account. It has to be called inside the runtime.
pub(crate) fn link() -> Arc<Connect> {
    LINK.clone()
}

pub(crate) fn phone() -> Device {
    Device {
        id: "phone".into(),
        name: "iPhone".into(),
        kind: DeviceKind::Phone,
        volume: 1.,
    }
}

pub(crate) fn speaker() -> Device {
    Device {
        id: "speaker".into(),
        name: "Kitchen".into(),
        kind: DeviceKind::Speaker,
        volume: 1.,
    }
}

/// Makes a device network that plays whatever list it is given to its end, as Spotify's apps do.
pub(crate) fn world(devices: Vec<Device>) -> Connect {
    let (link, requests, events) = Connect::new("sonora".into());
    tokio::spawn(
        World {
            devices,
            active: None,
            events,
        }
        .run(requests),
    );
    link
}

struct World {
    devices: Vec<Device>,
    active: Option<(Device, Snapshot)>,
    events: UnboundedSender<Event>,
}

impl World {
    async fn run(mut self, mut requests: UnboundedReceiver<Request>) {
        loop {
            let left = self
                .active
                .as_ref()
                .filter(|(_, state)| state.playing)
                .map(|(_, state)| LENGTH.saturating_sub(state.live_position()));
            let over = async {
                match left {
                    Some(left) => tokio::time::sleep(left).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                request = requests.recv() => match request {
                    Some(Request::Mode(_)) => {}
                    Some(Request::Control(device, command)) => {
                        tokio::time::sleep(LAG).await;
                        self.obey(&device, command);
                    }
                    Some(_) => continue,
                    None => return,
                },
                () = over => self.advance(),
            }
            let elsewhere = self.active.clone().map(|(device, state)| Elsewhere {
                device,
                state: Arc::new(state),
                ours: false,
            });
            self.events
                .send(Event::Roster(Roster {
                    devices: self.devices.clone(),
                    elsewhere,
                }))
                .ok();
        }
    }

    fn obey(&mut self, device: &str, command: Command) {
        if let Command::Start(start) = command {
            let Some(device) = self
                .devices
                .iter()
                .find(|known| known.id == device)
                .cloned()
            else {
                return;
            };
            let state = Snapshot {
                index: Some(0),
                duration: LENGTH,
                stamp: Some(SystemTime::now()),
                ..(*start.state).clone()
            };
            self.active = Some((device, state));
            return;
        }
        let Some((_, state)) = self
            .active
            .as_mut()
            .filter(|(active, _)| active.id == device)
        else {
            return;
        };
        state.position = state.live_position();
        state.stamp = Some(SystemTime::now());
        match command {
            Command::Play => state.playing = true,
            Command::Pause => state.playing = false,
            Command::Seek(at) => state.position = at,
            Command::Repeat(repeat) => state.repeat = Some(repeat),
            _ => {}
        }
    }

    fn advance(&mut self) {
        let Some((_, state)) = &mut self.active else {
            return;
        };
        state.position = Duration::ZERO;
        state.stamp = Some(SystemTime::now());
        if state.repeat == Some(Repeat::One) {
            return;
        }
        match state.upcoming.is_empty() {
            true => state.playing = false,
            false => {
                let next = state.upcoming.remove(0);
                state.previous.extend(state.track.replace(next));
                state.index = state.index.map(|index| index + 1);
            }
        }
    }
}

/// Starts engines that are denied every key.
pub(crate) struct Denied;

struct Refusing(UnboundedSender<PlaybackEvent>);

struct Refusals(UnboundedReceiver<PlaybackEvent>);

impl PlaybackFactory for Denied {
    fn start(&self, _config: PlaybackConfig) -> (Box<dyn Player>, Box<dyn PlaybackEvents>) {
        let (events, incoming) = unbounded_channel();
        (Box::new(Refusing(events)), Box::new(Refusals(incoming)))
    }
}

#[async_trait]
impl PlaybackEvents for Refusals {
    async fn next(&mut self) -> Option<PlaybackEvent> {
        self.0.recv().await
    }
}

impl Player for Refusing {
    fn load(&self, _: &TrackId, _: Duration, _: bool) -> anyhow::Result<()> {
        self.0.send(PlaybackEvent::Refused).ok();
        Ok(())
    }
    fn load_paused_at(&self, _: &TrackId, _: Duration) -> anyhow::Result<()> {
        Ok(())
    }
    fn preload(&self, _: &TrackId, _: bool) -> anyhow::Result<()> {
        Ok(())
    }
    fn unline(&self) {}
    fn play(&self) {}
    fn pause(&self) {}
    fn stop(&self) {}
    fn seek(&self, _: Duration) {}
    fn set_gain(&self, _: f32) {}
    fn retune(&self, _: Tuning) -> bool {
        true
    }
}
