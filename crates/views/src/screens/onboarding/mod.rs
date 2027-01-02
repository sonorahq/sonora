//! The full-window setup that takes the place of a sign-in page: a music service, the Sonora
//! account, the look of the player bar, then a short guide to features that are easy to miss.
//!
//! [`Flow`] holds everything the pages need and [`pages::Pages`] draws them. The whole setup shows once.
//! After it, signing out of everything brings back only its first page.

mod bar;
mod controls;
mod features;
mod frame;
mod gallery;
mod glide;
mod joining;
mod lines;
mod motion;
mod pages;
mod picture;
mod scenery;
mod services;
mod sign_in;
mod words;

use std::time::Duration;

use gpui::prelude::*;
use gpui::{App, Context, Entity, Render, SharedString, Task, Window, div};
use router::{Destination, navigate};
use state::{Account, PlayerBarLayout, Session, SessionState, SigningIn, Sonora};
use ui::Input;

use crate::chrome::panels::Trial;
use crate::screens::customize;

use glide::Glide;
use pages::Pages;
use sign_in::ServiceSignIn;

/// How long the first page stays after a sign-in, with its way on lit. The app loads the library
/// in that time, which would make the change of page stutter.
const ARRIVAL: Duration = Duration::from_millis(300);
/// How long the setup takes to come over the app or to give way to it.
const LIFT: Duration = Duration::from_millis(480);

/// One page of the setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Signing in to a music service, or going on with local files.
    Service,
    /// Signing in to the listener's Sonora account, which can be skipped.
    Account,
    /// Picking the layout of the player bar, without which the setup does not go on.
    Bar,
    /// Arranging the title bar, the sidebar and the player bar.
    Panels,
    /// Listening together.
    Sessions,
    /// Quick search, the mini player and themes, one small picture each.
    More,
}

impl Step {
    const ALL: [Self; 6] = [
        Self::Service,
        Self::Account,
        Self::Bar,
        Self::Panels,
        Self::Sessions,
        Self::More,
    ];

    fn index(self) -> usize {
        self as usize
    }

    fn title(self) -> SharedString {
        i18n::translate(match self {
            Self::Service => "onboarding-service-title",
            Self::Account => "onboarding-account-title",
            Self::Bar => "onboarding-bar-title",
            Self::Panels => "onboarding-panels-title",
            Self::Sessions => "onboarding-sessions-title",
            Self::More => "onboarding-more-title",
        })
    }

    fn detail(self) -> SharedString {
        i18n::translate(match self {
            Self::Service => "onboarding-service-detail",
            Self::Account => "onboarding-account-detail",
            Self::Bar => "onboarding-bar-detail",
            Self::Panels => "onboarding-panels-detail",
            Self::Sessions => "onboarding-sessions-detail",
            Self::More => "onboarding-more-detail",
        })
    }
}

/// Where the listener's sign-in to their Sonora account stands.
#[derive(Clone, Debug)]
enum Joined {
    /// Not signed in, with the text of what went wrong last time.
    Out(Option<SharedString>),
    /// On the way, waiting for the server or for the browser.
    Signing(SigningIn),
    /// Signed in as this name, with their picture.
    In(SharedString, Option<SharedString>),
}

/// What the pages draw from and act on. It moves on by itself once a service or the account is
/// signed in.
struct Flow {
    step: Step,
    /// Whether the setup is up. It stays up after the sign-in until its last page is done.
    open: bool,
    /// Whether only the first page shows, since the listener went through the others before.
    brief: bool,
    /// How far the setup covers the app, from 0 to 1.
    lift: f32,
    /// The wait between a sign-in and the page after it.
    arrival: Option<Task<()>>,
    session: Entity<Session>,
    account: Entity<Account>,
    service: Entity<ServiceSignIn>,
    /// The address of the listener's own account server.
    server: Entity<Input>,
    /// Whether that field is asked for.
    custom: bool,
    /// Whether the listener picked a layout of the player bar in this setup.
    picked: bool,
    signed_in: bool,
    member: bool,
}

impl Flow {
    fn new(session: Entity<Session>, cx: &mut Context<Self>) -> Self {
        let account = Sonora::global(cx).account.clone();
        let settings = Sonora::global(cx).settings.clone();
        // the page of the player bar draws what the settings hold
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        let service = cx.new(|cx| ServiceSignIn::new(session.clone(), cx));
        cx.observe(&service, |_, _, cx| cx.notify()).detach();
        cx.observe(&session, |this, _, cx| this.follow(cx)).detach();
        cx.observe(&account, |this, _, cx| this.follow(cx)).detach();
        // the listener is done with the customize page, or left it in another way
        cx.observe_global::<Trial>(|this, cx| {
            if Trial::of(cx) == Trial::Over {
                this.resume(cx);
            }
        })
        .detach();
        cx.observe(&router::trail(cx), |this, trail, cx| {
            let left = trail.read(cx).current() != Destination::Customize;
            if left && Trial::of(cx) == Trial::On {
                Trial::Off.begin(cx);
                this.resume(cx);
            }
        })
        .detach();
        let mut flow = Self {
            step: Step::Service,
            open: false,
            brief: false,
            lift: 0.,
            arrival: None,
            server: cx.new(|cx| Input::new("common-server-address", cx)),
            custom: false,
            picked: false,
            signed_in: signed_in(&session, cx),
            member: account.read(cx).member().is_some(),
            session,
            account,
            service,
        };
        // the session may have settled already, and then it tells nobody again
        flow.follow(cx);
        flow
    }

    /// Opens the setup once nobody is signed in and moves it on after a sign-in.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let signed_in = signed_in(&self.session, cx);
        let member = self.account.read(cx).member().is_some();
        let failed = matches!(
            self.session.read(cx).state(),
            SessionState::SignedOut | SessionState::Failed(_)
        );
        if failed && !self.open {
            self.brief = Sonora::global(cx).settings.read(cx).onboarded();
            (self.open, self.step) = (true, Step::Service);
            Trial::Off.begin(cx);
        }
        // whoever is signed in without the setup knows Sonora already
        if signed_in && !self.open && Trial::of(cx) == Trial::Off {
            onboarded(cx);
        }
        if signed_in && !self.signed_in && self.open && self.step == Step::Service {
            self.arrival = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(ARRIVAL).await;
                this.update(cx, |this, cx| this.arrive(cx)).ok();
            }));
        }
        if member && !self.member && self.step == Step::Account {
            self.step = Step::Bar;
        }
        (self.signed_in, self.member) = (signed_in, member);
        cx.notify();
    }

    /// Leaves the first page after a sign-in, unless the listener was quicker or signed out again.
    fn arrive(&mut self, cx: &mut Context<Self>) {
        if self.step != Step::Service || !self.signed_in {
            return;
        }
        match (self.brief, self.member) {
            (true, _) => self.finish(cx),
            (false, true) => self.go(Step::Bar, cx),
            (false, false) => self.go(Step::Account, cx),
        }
    }

    /// Whether what `step` asks for is done.
    fn ready(&self, step: Step, cx: &App) -> bool {
        match step {
            Step::Service => self.signed_in,
            Step::Account => self.account.read(cx).member().is_some(),
            Step::Bar => self.picked,
            _ => true,
        }
    }

    fn go(&mut self, step: Step, cx: &mut Context<Self>) {
        self.step = step;
        cx.notify();
    }

    /// Goes to the next page, or closes the setup on the last one.
    fn next(&mut self, cx: &mut Context<Self>) {
        match Step::ALL.get(self.step.index() + 1) {
            Some(step) => self.go(*step, cx),
            None => self.finish(cx),
        }
    }

    /// Goes to the page before. Nothing happens on the first one.
    fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.step.index().checked_sub(1) {
            self.go(Step::ALL[index], cx);
        }
    }

    /// Gives the player bar the picked layout, which lets the setup go on.
    fn pick_bar(&mut self, layout: PlayerBarLayout, cx: &mut Context<Self>) {
        self.picked = true;
        let settings = Sonora::global(cx).settings.clone();
        settings.update(cx, |settings, cx| {
            settings.set_player_bar_layout(layout, cx)
        });
        cx.notify();
    }

    /// Closes the setup for good. From now on only its first page comes back.
    fn finish(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        onboarded(cx);
        cx.notify();
    }

    /// Stands aside for the customize page. The setup goes on with its next page once the listener
    /// is done with that one.
    fn customize(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        Trial::On.begin(cx);
        cx.notify();
        navigate(Destination::Customize, cx);
    }

    /// Comes back after the customize page.
    fn resume(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        self.go(Step::Sessions, cx);
    }

    fn joined(&self, cx: &App) -> Joined {
        let account = self.account.read(cx);
        if let Some(member) = account.member() {
            return Joined::In(
                member.name.clone().into(),
                member.picture().map(SharedString::from),
            );
        }
        match account.signing() {
            Some(stage) => Joined::Signing(stage),
            None => Joined::Out(account.problem().map(i18n::translate)),
        }
    }

    /// Opens the browser to sign in to the Sonora account, on the typed server while its field is asked for.
    fn join(&mut self, cx: &mut Context<Self>) {
        let server = self.custom.then(|| self.server.read(cx).text().to_string());
        self.account
            .update(cx, |account, cx| account.sign_in(server.as_deref(), cx));
    }

    fn cancel_join(&mut self, cx: &mut Context<Self>) {
        self.account.update(cx, |account, cx| account.cancel(cx));
    }

    /// Shows the field for the listener's own account server, or hides it again.
    fn toggle_server(&mut self, cx: &mut Context<Self>) {
        self.custom = !self.custom;
        self.cancel_join(cx);
        cx.notify();
    }
}

fn signed_in(session: &Entity<Session>, cx: &App) -> bool {
    matches!(
        session.read(cx).state(),
        SessionState::SignedIn(_) | SessionState::Offline(_)
    )
}

/// Remembers that the listener went through the setup.
fn onboarded(cx: &mut App) {
    let settings = Sonora::global(cx).settings.clone();
    settings.update(cx, |settings, cx| settings.set_onboarded(cx));
}

pub struct OnboardingView {
    flow: Entity<Flow>,
    pages: Entity<Pages>,
    /// How far the setup covers the app, `None` before the first frame.
    lift: Option<Glide>,
}

impl OnboardingView {
    pub fn new(session: Entity<Session>, cx: &mut Context<Self>) -> Self {
        let flow = cx.new(|cx| Flow::new(session, cx));
        cx.observe(&flow, |_, _, cx| cx.notify()).detach();
        let pages = cx.new(|cx| Pages::new(flow.clone(), cx));
        Self {
            flow,
            pages,
            lift: None,
        }
    }

    /// Whether the setup is up, or about to cover the window.
    pub fn open(&self, cx: &App) -> bool {
        self.flow.read(cx).open
    }

    /// Moves the setup over the app while it is `up` and off it otherwise, and answers how far it
    /// covers the app, from 0 to 1. The window's root asks once a frame, before it draws the setup.
    pub fn lift(&mut self, up: bool, window: &Window, cx: &mut Context<Self>) -> f32 {
        let target = f32::from(u8::from(up));
        let lift = self
            .lift
            .get_or_insert_with(|| Glide::at(target))
            .follow(target, LIFT, window, cx);
        self.flow.update(cx, |flow, _| flow.lift = lift);
        if lift == 1. && Trial::of(cx) == Trial::Over {
            cx.defer(|cx| {
                Trial::Off.begin(cx);
                customize::leave(cx);
            });
        }
        lift
    }

    /// How opaque the setup stands over the app when it covers it as far as `lift`.
    pub fn cover(lift: f32) -> f32 {
        glide::part(lift, 0., motion::FADE)
    }
}

impl Render for OnboardingView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let service = self.flow.read(cx).service.clone();
        div()
            .id("onboarding")
            .relative()
            .size_full()
            .child(self.pages.clone())
            .child(service)
    }
}
