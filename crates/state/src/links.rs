//! Links handed to the app from outside, by the system or on the command line, opened on the
//! provider they belong to. Sonora's own `sonora:` links offer a theme to install, or name nothing
//! and only bring the window forward. Links going out are here too, when the provider's server
//! has to make one before it can be copied.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{App, ClipboardItem, Context, Entity, EventEmitter, Task};
use logic::links::{UNIVERSAL_KEPT, instant, universal_key};
use music::MediaKind;
use music::features::ServerShares;
use music::link::{self, Linked};
use music::universal::{self, Lookup};

use crate::settings::{is_own_link, read_theme_link};
use crate::{
    AppSettings, Devices, Io, Outcome, Session, SessionEvent, SessionState, Shelf, ThemeOffer,
    Toasts,
};

/// A page a link asked for, for the app to navigate to. It never carries a Jam or a short link.
pub struct Opened(pub Linked);

/// A link waiting for its provider to be the signed-in one.
struct Waiting {
    slug: &'static str,
    linked: Linked,
    /// Whether the session was already asked to switch to the provider, so a switch that ends
    /// somewhere else drops the link instead of asking again.
    switched: bool,
}

/// Opens links to any provider's pages and Jams. A link to a provider other than the current
/// one switches to it when it has an account stored, and opens once that provider is signed in.
/// A page comes out as an `Opened` event and a Jam goes to `Devices` to be asked about. A theme
/// link waits in `theme_offer` until the user installs it or turns it down.
pub struct Links {
    session: Entity<Session>,
    devices: Entity<Devices>,
    settings: Entity<AppSettings>,
    waiting: Option<Waiting>,
    following: Option<Task<()>>,
    /// The sono.rs links asked for so far, keyed by what found them, so a menu that fetches one
    /// as it opens has it ready by the click.
    universal: HashMap<String, Universal>,
    /// Only the latest copy request may write to the clipboard or report its failure.
    copying: Copying,
    theme: Option<ThemeOffer>,
}

/// The copy that is still waiting for an answer. Replacing a server copy drops its task,
/// while a universal lookup may finish and fill the cache without copying anything.
#[derive(Default)]
enum Copying {
    #[default]
    None,
    Server {
        _task: Task<()>,
    },
    Universal(String),
    Lyrics(Rc<()>),
}

impl Copying {
    /// The lyrics lookup belongs to the copy click, not to the time it finishes.
    /// Its task is held by the song page; dropping this token only discards the copy.
    fn begin_lyrics(&mut self) -> Rc<()> {
        let request = Rc::new(());
        *self = Self::Lyrics(request.clone());
        request
    }

    fn take_lyrics(&mut self, request: &Rc<()>) -> bool {
        let wanted = matches!(self, Self::Lyrics(current) if Rc::ptr_eq(current, request));
        if wanted {
            *self = Self::None;
        }
        wanted
    }

    /// A universal result may copy only while its key is still the one requested.
    fn take_universal(&mut self, key: &str) -> bool {
        let wanted = matches!(self, Self::Universal(current) if current == key);
        if wanted {
            *self = Self::None;
        }
        wanted
    }

    /// A pending copy from an old account must not outlive that account.
    fn session_changed(&mut self, event: &SessionEvent) {
        if matches!(event, SessionEvent::SignedOut | SessionEvent::WentOffline) {
            *self = Self::None;
        }
    }
}

/// A sono.rs link asked for.
enum Universal {
    /// Holds the lookup, which stops when it is dropped.
    Pending {
        _lookup: Task<()>,
    },
    Found(String),
    Missing,
}

impl EventEmitter<Opened> for Links {}

impl Links {
    pub fn new(
        session: Entity<Session>,
        devices: Entity<Devices>,
        settings: Entity<AppSettings>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&session, |this, _, cx| this.advance(cx))
            .detach();
        cx.subscribe(&session, |this, _, event: &SessionEvent, _| {
            this.copying.session_changed(event);
        })
        .detach();
        Self {
            session,
            devices,
            settings,
            waiting: None,
            following: None,
            universal: HashMap::new(),
            copying: Copying::None,
            theme: None,
        }
    }

    /// Recognizes provider links and Sonora links without opening them or fetching short links.
    pub fn recognizes(&self, text: &str, cx: &App) -> bool {
        is_own_link(text) || self.session.read(cx).read_link(text).is_some()
    }

    /// Opens provider links, browser handoffs and theme offers, returning whether the link was handled.
    /// A bare Sonora link opens nothing and leaves a pending link alone, since the caller raises the
    /// window. Any other recognized link cancels the previous resolution and waiting destination.
    pub fn open(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if !self.recognizes(text, cx) {
            return false;
        }
        // A bare link opens nothing, so it must not cancel a pending link.
        if is_bare_own_link(text) {
            return true;
        }
        self.following = None;
        self.waiting = None;
        if let Some(address) = link::address(text).filter(|address| {
            address.scheme() == "sonora"
                && address
                    .host_str()
                    .is_some_and(|host| host.eq_ignore_ascii_case("open"))
        }) {
            if let Some(target) = link::query(&address, "url")
                && self.session.read(cx).read_link(&target).is_some()
            {
                return self.open(&target, cx);
            }
            Toasts::show(Outcome::Failed, "toast-link-unreadable", cx);
            return true;
        }
        if is_own_link(text) {
            match read_theme_link(text) {
                Ok(offer) => {
                    self.theme = Some(offer);
                    cx.notify();
                }
                Err(error) => {
                    log::warn!("links: cannot read a theme link: {error:#}");
                    Toasts::show(Outcome::Failed, "toast-theme-link-unreadable", cx);
                }
            }
            return true;
        }
        let Some((slug, linked)) = self.session.read(cx).read_link(text) else {
            return false;
        };
        match linked {
            Linked::Short => self.follow(slug, text.trim().to_owned(), cx),
            linked => self.arrive(slug, linked, cx),
        }
        true
    }

    /// Asks the signed-in provider's server for a public link to `id` and copies it. A newer
    /// request replaces one still running, and a failure shows as a toast.
    pub fn share(&mut self, kind: MediaKind, id: String, cx: &mut Context<Self>) {
        self.supersede_copy();
        let shares = self
            .session
            .read(cx)
            .features_of(Shelf::Streaming)
            .get::<dyn ServerShares>();
        let Some(shares) = shares else {
            return Toasts::show(Outcome::Failed, "toast-share-failed", cx);
        };
        let work = async move { shares.server_share(kind, &id).await };
        let task = Io::global(cx).load(
            work,
            |this: &mut Self, made, cx| {
                this.copying = Copying::None;
                match made {
                    Ok(url) => {
                        cx.write_clipboard(
                            gpui::ClipboardKind::Standard,
                            ClipboardItem::new_string(url),
                        );
                        Toasts::show(Outcome::Done, "toast-link-copied", cx);
                    }
                    Err(error) => {
                        log::warn!("links: cannot make a share link: {error:#}");
                        Toasts::show(Outcome::Failed, "toast-share-failed", cx);
                    }
                }
            },
            cx,
        );
        self.copying = Copying::Server { _task: task };
    }

    /// Drops the copy a click is waiting for, so a copy made since wins. A universal lookup
    /// still fills the cache when its answer arrives.
    pub fn supersede_copy(&mut self) {
        self.copying = Copying::None;
    }

    /// Owns a clipboard copy while the song page looks up its lyrics.
    pub(crate) fn begin_lyrics_copy(&mut self) -> Rc<()> {
        self.copying.begin_lyrics()
    }

    /// Only the current lyrics request may publish its result, including a failure.
    pub(crate) fn take_lyrics_copy(&mut self, request: &Rc<()>) -> bool {
        self.copying.take_lyrics(request)
    }

    /// Starts looking up the sono.rs link of `lookup` unless it is known or on its way, by its
    /// provider link `address` when there is one and by name otherwise. A song whose ISRC is
    /// known and that has no address needs no lookup.
    pub fn prefetch_universal(
        &mut self,
        lookup: Lookup,
        address: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if instant(&lookup, address.as_deref()).is_some() {
            return;
        }
        let key = universal_key(&lookup, address.as_deref());
        if self.universal.contains_key(&key) {
            return;
        }
        self.ask_universal(key, lookup, address, cx);
    }

    /// Copies the sono.rs link of `lookup`. A link already found is copied at once, and one
    /// still on its way is copied when it arrives. A miss shows as a toast.
    pub fn share_universal(
        &mut self,
        lookup: Lookup,
        address: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.supersede_copy();
        if let Some(url) = instant(&lookup, address.as_deref()) {
            return copy_link(url, cx);
        }
        let key = universal_key(&lookup, address.as_deref());
        match self.universal.get(&key) {
            Some(Universal::Found(url)) => copy_link(url.clone(), cx),
            Some(Universal::Pending { .. }) => self.copying = Copying::Universal(key),
            Some(Universal::Missing) | None => {
                self.copying = Copying::Universal(key.clone());
                self.ask_universal(key, lookup, address, cx);
            }
        }
    }

    fn ask_universal(
        &mut self,
        key: String,
        lookup: Lookup,
        address: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.universal.len() >= UNIVERSAL_KEPT {
            self.universal
                .retain(|_, asked| matches!(asked, Universal::Pending { .. }));
        }
        let asked = key.clone();
        let task = Io::global(cx).load(
            universal::resolve(lookup, address),
            move |this: &mut Self, found, cx| {
                let wanted = this.copying.take_universal(&asked);
                let answer = match found {
                    Ok(url) => {
                        if wanted {
                            copy_link(url.clone(), cx);
                        }
                        Universal::Found(url)
                    }
                    Err(error) => {
                        log::warn!("links: sono.rs cannot find it: {error:#}");
                        if wanted {
                            Toasts::show(Outcome::Failed, "toast-universal-link-failed", cx);
                        }
                        Universal::Missing
                    }
                };
                this.universal.insert(asked, answer);
            },
            cx,
        );
        self.universal
            .insert(key, Universal::Pending { _lookup: task });
    }

    /// Fetches a short link and opens what its address or its page leads to on `slug`.
    fn follow(&mut self, slug: &'static str, short: String, cx: &mut Context<Self>) {
        let fetch = Io::global(cx).spawn(async move { link::follow(&short).await });
        self.following = Some(cx.spawn(async move |this, cx| {
            let followed = fetch.await.ok().flatten();
            this.update(cx, |this, cx| {
                this.following = None;
                let found = followed.and_then(|followed| {
                    let session = this.session.read(cx);
                    std::iter::once(followed.address.as_str())
                        .chain(link::addresses(&followed.page))
                        .find_map(|address| {
                            let (owner, linked) = session.read_link(address)?;
                            (owner == slug && linked != Linked::Short).then_some(linked)
                        })
                });
                match found {
                    Some(linked) => this.arrive(slug, linked, cx),
                    None => Toasts::show(Outcome::Failed, "toast-link-unreadable", cx),
                }
            })
            .ok();
        }));
    }

    fn arrive(&mut self, slug: &'static str, linked: Linked, cx: &mut Context<Self>) {
        self.waiting = Some(Waiting {
            slug,
            linked,
            switched: false,
        });
        self.advance(cx);
    }

    /// Opens the waiting link once its provider is signed in, asks the session to switch to that
    /// provider when it is not, and drops the link when there is no account to switch to.
    fn advance(&mut self, cx: &mut Context<Self>) {
        let Some(waiting) = &self.waiting else {
            return;
        };
        let session = self.session.read(cx);
        if session.is_pending() {
            return;
        }
        let here = session.provider_slug() == Some(waiting.slug);
        let ready = matches!(
            session.state(),
            SessionState::SignedIn(_) | SessionState::Offline(_)
        );
        if here && ready {
            if let Some(waiting) = self.waiting.take() {
                self.deliver(waiting.linked, cx);
            }
            return;
        }
        if waiting.switched {
            self.waiting = None;
            return;
        }
        let slug = waiting.slug;
        match session.account(slug) {
            Some((_, true)) => {
                if let Some(waiting) = &mut self.waiting {
                    waiting.switched = true;
                }
                self.session
                    .update(cx, |session, cx| session.switch(slug, cx));
            }
            Some((name, false)) => {
                self.waiting = None;
                Toasts::about(Outcome::Info, "toast-link-sign-in", name, cx);
            }
            None => self.waiting = None,
        }
    }

    /// The theme a link offered, while the user has not answered it.
    pub fn theme_offer(&self) -> Option<&ThemeOffer> {
        self.theme.as_ref()
    }

    pub fn decline_theme(&mut self, cx: &mut Context<Self>) {
        if self.theme.take().is_some() {
            cx.notify();
        }
    }

    /// Installs and selects the offered theme and says whether it worked. A failure is logged
    /// and shown as a toast.
    pub fn install_theme(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(offer) = self.theme.take() else {
            return false;
        };
        cx.notify();
        let installed = self
            .settings
            .update(cx, |settings, cx| settings.install_theme(&offer, cx));
        match installed {
            Ok(id) => {
                log::info!("links: installed theme {id}");
                true
            }
            Err(error) => {
                log::warn!("links: cannot install theme: {error:#}");
                Toasts::about(
                    Outcome::Failed,
                    "toast-theme-install-failed",
                    offer.family.name,
                    cx,
                );
                false
            }
        }
    }

    fn deliver(&mut self, linked: Linked, cx: &mut Context<Self>) {
        match linked {
            Linked::Jam(jam) => self
                .devices
                .update(cx, |devices, cx| devices.peek(&jam, cx)),
            Linked::Short => {}
            linked => cx.emit(Opened(linked)),
        }
    }
}

/// Whether a Sonora link names nothing to open: the bare scheme, or `sonora://open` without a `url`.
fn is_bare_own_link(text: &str) -> bool {
    if !is_own_link(text) {
        return false;
    }
    let Some(address) = link::address(text) else {
        return false;
    };
    let empty_path = matches!(address.path(), "" | "/");
    match address.host_str() {
        None | Some("") => empty_path && address.query().is_none_or(str::is_empty),
        Some(host) => {
            host.eq_ignore_ascii_case("open")
                && empty_path
                && link::query(&address, "url").is_none()
        }
    }
}

/// Copies a universal link and has sono.rs prepare its page, so whoever opens it does not wait.
fn copy_link(url: String, cx: &mut App) {
    Io::global(cx).spawn(universal::warm(url.clone()));
    cx.write_clipboard(
        gpui::ClipboardKind::Standard,
        ClipboardItem::new_string(url),
    );
    Toasts::show(Outcome::Done, "toast-link-copied", cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_latest_universal_copy_can_take_its_answer() {
        let mut copying = Copying::Universal("one".into());
        assert!(!copying.take_universal("two"));
        assert!(matches!(copying, Copying::Universal(ref key) if key == "one"));
        copying = Copying::Universal("two".into());
        assert!(!copying.take_universal("one"));
        assert!(copying.take_universal("two"));
        assert!(!copying.take_universal("two"));
    }

    #[test]
    fn only_the_latest_lyrics_copy_can_take_its_answer() {
        let mut copying = Copying::default();
        let old = copying.begin_lyrics();
        // Another copy can begin even if a prior lyrics lookup is still running.
        let new = copying.begin_lyrics();
        assert!(!copying.take_lyrics(&old));
        assert!(copying.take_lyrics(&new));
        assert!(!copying.take_lyrics(&new));

        let lyrics = copying.begin_lyrics();
        copying = Copying::Universal("share".into());
        assert!(!copying.take_lyrics(&lyrics));
        assert!(copying.take_universal("share"));

        copying = Copying::Universal("cached lookup".into());
        let lyrics = copying.begin_lyrics();
        assert!(!copying.take_universal("cached lookup"));
        assert!(copying.take_lyrics(&lyrics));

        let lyrics = copying.begin_lyrics();
        // A new immediate standard clipboard copy supersedes the pending one.
        copying = Copying::None;
        assert!(!copying.take_lyrics(&lyrics));

        for event in [SessionEvent::SignedOut, SessionEvent::WentOffline] {
            let lyrics = copying.begin_lyrics();
            copying.session_changed(&SessionEvent::LocalChanged);
            assert!(matches!(copying, Copying::Lyrics(_)));
            copying.session_changed(&event);
            assert!(!copying.take_lyrics(&lyrics));
        }
    }

    #[gpui::test]
    fn lyrics_and_server_copies_follow_click_order(cx: &mut gpui::TestAppContext) {
        use std::cell::Cell;
        use std::rc::Rc;

        for succeeds in [true, false] {
            // An earlier server task is dropped when the lyrics click starts,
            // not when the result arrives.
            let (send, receive) = futures::channel::oneshot::channel();
            let applied = Rc::new(Cell::new(None));
            let result = applied.clone();
            let mut copying = Copying::Server {
                _task: cx.foreground_executor().spawn(async move {
                    result.set(receive.await.ok());
                }),
            };
            cx.run_until_parked();
            let lyrics = copying.begin_lyrics();
            let _ = send.send(succeeds);
            cx.run_until_parked();
            assert_eq!(applied.get(), None);
            assert!(copying.take_lyrics(&lyrics));

            // The old lyrics result (success or failure) must not take or drop
            // a newer server task, even if it arrives before the server result.
            let lyrics = copying.begin_lyrics();
            let (send, receive) = futures::channel::oneshot::channel();
            let applied = Rc::new(Cell::new(None));
            let result = applied.clone();
            copying = Copying::Server {
                _task: cx.foreground_executor().spawn(async move {
                    result.set(receive.await.ok());
                }),
            };
            cx.run_until_parked();
            assert!(!copying.take_lyrics(&lyrics));
            assert!(matches!(copying, Copying::Server { .. }));
            send.send(succeeds).unwrap();
            cx.run_until_parked();
            assert_eq!(applied.get(), Some(succeeds));
        }
    }

    #[gpui::test]
    fn replacing_a_server_copy_drops_its_callback(cx: &mut gpui::TestAppContext) {
        use std::cell::Cell;
        use std::rc::Rc;

        // The request can finish successfully or fail after a newer copy. Neither answer
        // should reach the foreground callback that copies or posts a toast.
        for succeeds in [true, false] {
            let (send, receive) = futures::channel::oneshot::channel();
            let applied = Rc::new(Cell::new(None));
            let result = applied.clone();
            let mut copying = Copying::Server {
                _task: cx.foreground_executor().spawn(async move {
                    result.set(receive.await.ok());
                }),
            };
            cx.run_until_parked();
            assert!(matches!(copying, Copying::Server { .. }));
            copying = Copying::Universal("new".into());
            assert!(copying.take_universal("new"));
            let _ = send.send(succeeds);
            cx.run_until_parked();
            assert_eq!(applied.get(), None);
        }

        let applied = Rc::new(Cell::new(None));
        let result = applied.clone();
        let (send, receive) = futures::channel::oneshot::channel();
        let _copying = Copying::Server {
            _task: cx.foreground_executor().spawn(async move {
                result.set(receive.await.ok());
            }),
        };
        send.send(true).unwrap();
        cx.run_until_parked();
        assert_eq!(applied.get(), Some(true));
    }

    #[gpui::test]
    fn an_account_change_discards_pending_copies(cx: &mut gpui::TestAppContext) {
        use std::cell::Cell;
        use std::rc::Rc;

        for event in [SessionEvent::SignedOut, SessionEvent::WentOffline] {
            let applied = Rc::new(Cell::new(false));
            let result = applied.clone();
            let (send, receive) = futures::channel::oneshot::channel();
            let mut copying = Copying::Server {
                _task: cx.foreground_executor().spawn(async move {
                    if receive.await.is_ok() {
                        result.set(true);
                    }
                }),
            };
            cx.run_until_parked();
            copying.session_changed(&SessionEvent::LocalChanged);
            assert!(matches!(copying, Copying::Server { .. }));
            copying.session_changed(&event);
            assert!(matches!(copying, Copying::None));
            let _ = send.send(());
            cx.run_until_parked();
            assert!(!applied.get());

            let mut copying = Copying::Universal("old account".into());
            copying.session_changed(&event);
            assert!(!copying.take_universal("old account"));
        }
    }

    #[test]
    fn only_a_sonora_link_with_nothing_to_open_is_bare() {
        for link in [
            "sonora:",
            "sonora://",
            "sonora:///",
            "SONORA://",
            "sonora://open",
            "sonora://open?url=",
            "SONORA://OPEN?url=",
        ] {
            assert!(is_bare_own_link(link), "{link}");
            // `recognizes` must accept these, or `follow` treats them as files.
            assert!(is_own_link(link), "{link}");
        }
        for link in [
            "sonora://open?url=https%3A%2F%2Fopen.spotify.com%2Ftrack%2Fabc",
            "sonora://theme/abc",
            "sonora:open",
        ] {
            assert!(!is_bare_own_link(link), "{link}");
        }
    }
}
