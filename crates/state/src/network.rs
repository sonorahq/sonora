use std::time::Duration;

use gpui::{App, Context, Entity, EventEmitter, Task};

use crate::library::Shelf;
use crate::session::Session;
use crate::{AppSettings, Io, Outcome, Sonora, Toasts};

/// How long to wait before each check of whether the network is back. The last one repeats
/// for as long as the network stays gone.
const PROBE: [Duration; 4] = [
    Duration::from_secs(3),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(30),
];
/// How long a check may take before it counts as a failure.
const PATIENCE: Duration = Duration::from_secs(4);

/// Raised when the network came back, so a screen that gave up can load again.
pub struct Reconnected;

/// Raised when the proxy changed, so a connection kept open for long, which nothing else lets go
/// of, is opened again the new way.
pub struct Rerouted;

/// Whether the app can reach the network at all, as one answer for the whole app rather than
/// one per screen. It goes offline on the first failure that reads as a lost connection and
/// comes back either when something reaches the network or when its own check does. Offline
/// mode reads as a network that is gone for as long as the listener keeps it on.
pub struct Network {
    session: Entity<Session>,
    settings: Entity<AppSettings>,
    io: Io,
    lost: bool,
    /// Whether the listener turned offline mode on.
    offline: bool,
    probe: Option<Task<()>>,
    /// The saved proxy and what it leaves alone, as Settings held them when the way out was last
    /// taken from them.
    saved: (String, String),
    /// Whether the last proxy typed in Settings, or found saved there, could not be read, until
    /// one that can is saved.
    proxy_refused: bool,
}

impl EventEmitter<Reconnected> for Network {}
impl EventEmitter<Rerouted> for Network {}

impl Network {
    /// `state::init` has already sent connections through the saved proxy, before the session
    /// could open any, so this only follows the changes made after.
    pub fn new(
        session: Entity<Session>,
        settings: Entity<AppSettings>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        let offline = settings.read(cx).offline_mode();
        let saved = saved_way(&settings, cx);
        let proxy_refused = saved_proxy(&saved.0, &saved.1).is_none();
        if proxy_refused {
            Toasts::show(Outcome::Failed, "toast-proxy-unreadable", cx);
        }
        cx.observe(&settings, |this, _, cx| this.follow_proxy(cx))
            .detach();
        Self {
            session,
            settings,
            io,
            lost: false,
            offline,
            probe: None,
            saved,
            proxy_refused,
        }
    }

    pub fn global(cx: &App) -> Entity<Self> {
        Sonora::global(cx).network.clone()
    }

    /// Whether the network is gone, or offline mode is on. Every screen that needs one asks this
    /// rather than waiting for its own load to fail.
    pub fn lost(cx: &App) -> bool {
        match cx.try_global::<Sonora>() {
            Some(sonora) => {
                let network = sonora.network.read(cx);
                network.lost || network.offline
            }
            None => false,
        }
    }

    /// Whether the listener turned offline mode on, which a screen tells apart from a lost
    /// connection by offering to go online rather than to try again.
    pub fn offline(cx: &App) -> bool {
        cx.try_global::<Sonora>()
            .is_some_and(|sonora| sonora.network.read(cx).offline)
    }

    /// Whether offline mode keeps the lists of `shelf` to what was downloaded. Local files need
    /// no network, so their shelf keeps everything.
    pub fn downloads_only(shelf: Shelf, cx: &App) -> bool {
        !shelf.local() && Self::offline(cx)
    }

    /// Turns offline mode on or off and remembers it for the next launch. Going offline lets go of
    /// the live account. Going online with the network there raises [`Reconnected`], so every
    /// screen and the account load again.
    pub fn set_offline(&mut self, offline: bool, cx: &mut Context<Self>) {
        if self.offline == offline {
            return;
        }
        log::info!(
            "network: offline mode is {}",
            match offline {
                true => "on",
                false => "off",
            }
        );
        self.offline = offline;
        self.settings
            .update(cx, |settings, cx| settings.set_offline_mode(offline, cx));
        cx.notify();
        cx.refresh_windows();
        match offline {
            true => self
                .session
                .update(cx, |session, cx| session.go_offline(cx)),
            false if !self.lost => cx.emit(Reconnected),
            false => {}
        }
    }

    /// Whether the last proxy typed in Settings could not be read, so its field shows it.
    pub fn proxy_refused(&self) -> bool {
        self.proxy_refused
    }

    /// Saves the proxy typed in Settings, or, when the field is empty, goes back to the one the
    /// environment names. An address that cannot be read is turned down rather than saved.
    pub fn save_proxy(&mut self, typed: &str, cx: &mut Context<Self>) {
        let typed = typed.trim();
        self.proxy_refused = !typed.is_empty() && net::Proxy::parse(typed).is_none();
        cx.notify();
        if self.proxy_refused {
            return Toasts::show(Outcome::Failed, "toast-proxy-malformed", cx);
        }
        if self.settings.read(cx).proxy() == typed {
            return;
        }
        self.settings
            .update(cx, |settings, cx| settings.set_proxy(typed.to_owned(), cx));
        let key = match typed.is_empty() {
            true => "toast-proxy-cleared",
            false => "toast-proxy-saved",
        };
        Toasts::show(Outcome::Done, key, cx);
    }

    /// Saves what the proxy leaves alone, as typed in Settings. An empty field goes back to the
    /// built-in list.
    pub fn save_no_proxy(&mut self, typed: &str, cx: &mut Context<Self>) {
        let before = self.settings.read(cx).no_proxy().to_owned();
        self.settings
            .update(cx, |settings, cx| settings.set_no_proxy(typed, cx));
        if self.settings.read(cx).no_proxy() != before {
            Toasts::show(Outcome::Done, "toast-no-proxy-saved", cx);
        }
    }

    /// Takes up the proxy saved in Settings, or what it leaves alone, once either changes, from
    /// a field or from a hand edit of the file. Every new connection goes the new way, the
    /// account's session is opened again so its clients let go of the connections they keep
    /// open, and a lost network is checked again at once through the new way out. The list alone
    /// changing while no proxy is saved changes no way out, as the environment's proxy keeps its
    /// own.
    fn follow_proxy(&mut self, cx: &mut Context<Self>) {
        let saved = saved_way(&self.settings, cx);
        let unchosen = saved.0.trim().is_empty() && self.saved.0.trim().is_empty();
        if saved == self.saved || unchosen {
            self.saved = saved;
            return;
        }
        self.saved = saved;
        self.proxy_refused = !choose_saved(&self.saved.0, &self.saved.1);
        cx.emit(Rerouted);
        cx.notify();
        if self.proxy_refused {
            Toasts::show(Outcome::Failed, "toast-proxy-unreadable", cx);
        }
        self.session.update(cx, |session, cx| {
            session.renew(cx);
            session.restore_if_offline(cx);
        });
        if self.lost {
            self.watch(cx);
        }
    }

    /// Notes a failed call. Only a reason that reads as a lost connection puts the app offline;
    /// anything the provider refused leaves it alone.
    pub fn failed(reason: &str, cx: &mut App) {
        if !music::trouble::offline(reason) {
            return;
        }
        let Some(network) = cx
            .try_global::<Sonora>()
            .map(|sonora| sonora.network.clone())
        else {
            return;
        };
        network.update(cx, |this, cx| {
            if this.lost {
                return;
            }
            log::warn!("network: the connection is gone: {reason}");
            this.lost = true;
            this.watch(cx);
            cx.notify();
            cx.refresh_windows();
        });
    }

    /// Notes that something reached the network, which is the quickest way back online.
    pub fn reached(cx: &mut App) {
        let Some(network) = cx
            .try_global::<Sonora>()
            .map(|sonora| sonora.network.clone())
        else {
            return;
        };
        network.update(cx, |this, cx| this.found(cx));
    }

    fn found(&mut self, cx: &mut Context<Self>) {
        if !self.lost {
            return;
        }
        log::info!("network: the connection is back");
        self.lost = false;
        self.probe = None;
        cx.notify();
        cx.refresh_windows();
        // In offline mode nothing is let back on the network until the listener goes online.
        if !self.offline {
            cx.emit(Reconnected);
        }
    }

    /// Runs the active provider's reachability check until it succeeds.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let io = self.io.clone();

        self.probe = Some(cx.spawn(async move |this, cx| {
            for tried in 0.. {
                let wait = PROBE[tried.min(PROBE.len() - 1)];
                cx.background_executor().timer(wait).await;

                let Ok(probe) = this.update(cx, |this, cx| this.session.read(cx).network_probe())
                else {
                    return;
                };
                let Some(probe) = probe else {
                    continue;
                };
                let reached = io
                    .spawn(async move {
                        matches!(tokio::time::timeout(PATIENCE, probe).await, Ok(true))
                    })
                    .await;
                if matches!(reached, Ok(true)) {
                    this.update(cx, |this, cx| this.found(cx)).ok();
                    return;
                }
            }
        }));
    }
}

/// The proxy saved in Settings and what it leaves alone.
fn saved_way(settings: &Entity<AppSettings>, cx: &App) -> (String, String) {
    let settings = settings.read(cx);
    (settings.proxy().to_owned(), settings.no_proxy().to_owned())
}

/// Sends every new connection through the proxy saved in Settings, past what `no_proxy` names, or
/// through the environment's when none is saved, and says whether it could read it. An address
/// edited by hand into the file that cannot be read lets nothing out until it is fixed, rather
/// than sending everything straight out, and Settings marks it.
pub(crate) fn choose_saved(proxy: &str, no_proxy: &str) -> bool {
    let Some(proxy) = saved_proxy(proxy, no_proxy) else {
        log::warn!(
            "network: the saved proxy is not an address Sonora can go through, so nothing goes out until it is fixed"
        );
        net::choose(Some(net::Proxy::nowhere()));
        return false;
    };
    net::choose(proxy);
    true
}

/// The proxy saved in Settings, past what `no_proxy` names, or `Some(None)` when none is saved
/// and the environment's stands. `None` when the saved address cannot be read.
fn saved_proxy(proxy: &str, no_proxy: &str) -> Option<Option<net::Proxy>> {
    match proxy.trim() {
        "" => Some(None),
        saved => net::Proxy::parse(saved).map(|proxy| Some(proxy.past(no_proxy))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_proxy_that_cannot_be_read_is_told_apart_from_none() {
        assert_eq!(saved_proxy("proxy.example:1080", net::DIRECT), None);
        assert_eq!(saved_proxy("https://proxy.example", net::DIRECT), None);
        assert_eq!(saved_proxy(" ", "music.example"), Some(None));
        assert_eq!(
            saved_proxy(" socks5h://proxy.example:1080 ", "music.example"),
            Some(
                net::Proxy::parse("socks5h://proxy.example:1080")
                    .map(|proxy| proxy.past("music.example"))
            )
        );
    }
}
