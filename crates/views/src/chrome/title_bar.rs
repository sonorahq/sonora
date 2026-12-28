use std::collections::HashMap;
use std::panic::Location;

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use gpui::Decorations;
use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AlignItems, AnyElement, App, Bounds, Display, Element, ElementId, GlobalElementId,
    InspectorElementId, JustifyContent, LayoutId, SharedString, Style, Window, div, point, px,
    relative, svg,
};
use gpui::{
    AnyView, Context, Entity, EventEmitter, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Rems, Render,
};
use ui::TrafficLightControls;
use ui::WindowControls;
use ui::{
    ActiveTheme as _, Badge, Button, Menu, MenuItem, Picker, Popovers, Popup, Slots, Spin,
    SubmenuState,
};

use crate::chrome::OutputPicker;
use crate::chrome::SidebarRight;
use crate::chrome::downloads::DownloadsButton;
use crate::chrome::jam;
use crate::chrome::panels::{self, Look};
use crate::screens::search::SearchView;
use crate::shared::account::own_page;
use crate::shared::marks::ProviderMark;
use i18n::t;
use input::{Refresh, ToggleSidebar};
use music::{Contributor, Identity};
use router::{Destination, Navigation, Screen, SettingsPage, navigate, open_settings};
use state::{
    AccountIcon, AppSettings, Item, ProviderInfo, Session, SessionState, Slot, Sonora, Source,
};

const SYSTEM_ZOOMS: bool = cfg!(target_os = "windows");
/// The rule between the current screen's controls and the account and sidebar segment.
const SEGMENT_RULE: Pixels = px(1.);
/// How large a provider's logo draws on the account button. A logo fills its whole box where the
/// icons beside it keep a margin, so it takes less than their 16 pixels.
const ACCOUNT_LOGO: Pixels = px(14.);
/// How wide the profile picture on the account button is.
const ACCOUNT_PICTURE: Pixels = px(20.);
/// The room between the back, forward and refresh buttons.
const HISTORY_GAP: Rems = Rems(0.25);
/// The branch a debug build was compiled from, as `build.rs` found it, or `None` when it found none.
/// An empty `SONORA_BRANCH` set for the build reaches rustc as it is, so it counts as none.
const BRANCH: Option<&str> = match option_env!("SONORA_BRANCH") {
    Some(branch) if !branch.is_empty() => Some(branch),
    _ => None,
};

/// Tells whether the page a refresh reloaded is still waiting for its data.
pub(crate) type Busy = Box<dyn Fn(&App) -> bool>;

/// The height of AppKit's traffic-light buttons in screen points, which the interface scale does
/// not enlarge.
#[cfg(target_os = "macos")]
const TRAFFIC_LIGHTS_SIZE: f32 = 14.;
/// The extra room round corners leave before the traffic lights, since their wider curve
/// otherwise crowds the close button.
#[cfg(target_os = "macos")]
const TRAFFIC_LIGHTS_ROUND_PAD: f32 = 4.;
/// The bar's bottom border, which sits inside its height and so out of the centring.
#[cfg(target_os = "macos")]
const TITLE_BAR_BORDER: f32 = 1.;
/// Where hidden traffic lights go: past the window's left edge, where nothing draws or hits them.
#[cfg(target_os = "macos")]
const TRAFFIC_LIGHTS_HIDDEN: f32 = -200.;
/// The width of the three traffic lights and the gap the title bar leaves after them, in screen
/// points like their height.
#[cfg(target_os = "macos")]
const TRAFFIC_LIGHTS_SPAN: f32 = 65.;

#[derive(Clone, PartialEq)]
pub(crate) struct TitleBarOptions {
    pub navigation: bool,
    pub sidebar_open: bool,
    pub sidebar_right: Option<bool>,
    pub border: bool,
    /// Gives the bar the chrome's colour, for a shell whose page lies on it as a sheet.
    pub sheet: bool,
    pub content: Option<AnyView>,
    /// Lets the fullscreen ambient background show through behind the controls.
    pub transparent: bool,
}

impl Default for TitleBarOptions {
    fn default() -> Self {
        Self {
            navigation: false,
            sidebar_open: false,
            sidebar_right: None,
            border: true,
            sheet: false,
            content: None,
            transparent: false,
        }
    }
}

pub(crate) enum TitleBarEvent {
    ToggleSidebarRight,
}

pub(crate) struct TitleBar {
    navigation: Entity<Navigation>,
    settings: Entity<AppSettings>,
    search: Entity<SearchView>,
    options: TitleBarOptions,
    grabbed: bool,
    /// Set by a refresh and dropped once the page has its data or the user moves on, so the
    /// refresh button turns for exactly that long.
    busy: Option<Busy>,
    /// The refresh icon's turn, which springs back to rest once `busy` is gone.
    spin: Spin,
    /// The place of the refresh button, which grows and folds as pages that reload come and go.
    slots: Slots,
    downloads: Entity<DownloadsButton>,
    /// The output device picker, drawn where the listener placed it along the bar.
    outputs: Entity<OutputPicker>,
    /// The account menu's group, so it closes when another of the bar's menus opens.
    popovers: Popovers,
    /// The account menu's submenu for each provider with several accounts, by the provider's
    /// slug, kept between frames so an open one stays open.
    providers: HashMap<&'static str, SubmenuState>,
    /// Where a right click on the bar opened its menu.
    context_menu: Option<Point<Pixels>>,
}

impl EventEmitter<TitleBarEvent> for TitleBar {}

impl TitleBar {
    pub fn new(search: Entity<SearchView>, cx: &mut Context<Self>) -> Self {
        let navigation = router::trail(cx);
        let settings = Sonora::global(cx).settings.clone();
        let popovers = Popovers::default();

        cx.observe(&navigation, |this, _, cx| {
            this.busy = None;
            cx.notify();
        })
        .detach();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        panels::watch_menu(cx);
        cx.observe(&Sonora::global(cx).session.clone(), |_, _, cx| cx.notify())
            .detach();
        // Radio placed in the bar shows once there is a station.
        cx.observe(&Sonora::global(cx).radio_stations.clone(), |_, _, cx| {
            cx.notify()
        })
        .detach();
        // and Comments while a song can carry them
        cx.observe(&Sonora::global(cx).comments.clone(), |_, _, cx| cx.notify())
            .detach();
        Self {
            navigation,
            settings,
            search,
            options: TitleBarOptions::default(),
            grabbed: false,
            busy: None,
            spin: Spin::default(),
            slots: Slots::new(HISTORY_GAP),
            downloads: cx.new(DownloadsButton::new),
            outputs: cx.new(|cx| OutputPicker::button(popovers.clone(), false, cx)),
            popovers,
            providers: HashMap::new(),
            context_menu: None,
        }
    }

    /// Turns the refresh button until `busy` says the reloaded page has its data.
    pub fn refreshing(&mut self, busy: Busy, cx: &mut Context<Self>) {
        self.busy = Some(busy);
        cx.notify();
    }

    pub fn set_options(&mut self, options: TitleBarOptions, cx: &mut Context<Self>) {
        if self.options == options {
            return;
        }
        self.options = options;
        cx.notify();
    }

    /// Turns the refresh icon while a reloaded page waits for its data, and answers how far it
    /// is turned now.
    fn turn(&mut self, window: &Window, cx: &mut Context<Self>) -> f32 {
        if self.busy.as_ref().is_some_and(|busy| !busy(cx)) {
            self.busy = None;
        }
        match self.busy.is_some() {
            true => self.spin.start(),
            false => self.spin.stop(),
        }
        self.spin.turn(window, cx)
    }

    /// The refresh button, which grows into its place on a page that reloads and folds away on
    /// one that does not.
    fn refresh(
        &mut self,
        slot: Slot,
        turn: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let refreshes = self.navigation.read(cx).current().refreshes();
        let id = SharedString::from(format!("{}-refresh", slot.id()));
        let button = panels::face(Item::Refresh, slot, slot.variant(), id.clone(), cx)
            .turned(turn)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(Refresh), cx));
        self.slots.slot(id, refreshes, button, window, cx)
    }

    /// The items of one of the bar's slots: working controls, or tiles while the bars are
    /// arranged.
    fn items(
        &mut self,
        slot: Slot,
        turn: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let base = div()
            .id(SharedString::from(format!("titlebar-{}", slot.id())))
            .flex()
            .when(slot == Slot::TitleCenter, |this| this.min_w_0())
            .when(slot != Slot::TitleCenter, |this| this.flex_none())
            .items_center()
            .gap(panels::spacing(window))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if panels::tiled(cx) {
            let tiles = panels::tiles(slot, slot.variant(), window, cx);
            return panels::frame(slot, base, window, cx)
                .children(tiles)
                .into_any_element();
        }
        let drawn = panels::items(slot, cx)
            .into_iter()
            .map(|item| {
                let element = match item {
                    Item::Refresh => self.refresh(slot, turn, window, cx),
                    Item::Search if panels::look(item, slot) != Look::Button => {
                        let width = panels::field_width(cx);
                        Some(
                            self.search
                                .update(cx, |search, cx| search.title_field(width, window, cx)),
                        )
                    }
                    Item::Outputs => Some(self.outputs.clone().into_any_element()),
                    item => panels::control(item, slot, slot.variant(), window, cx),
                };
                (item, element)
            })
            .collect();
        base.role(Role::Toolbar)
            .aria_label(i18n::lookup(slot.key(), None))
            .children(panels::lay_out(slot, 0, drawn, cx))
            .into_any_element()
    }

    /// What stands at the fixed place of a sidebar's button: its tile while the bars are
    /// arranged, the working `button` while the slot holds it, and nothing once it was taken out.
    fn toggle_place(
        &mut self,
        slot: Slot,
        turn: f32,
        window: &Window,
        cx: &mut Context<Self>,
        button: impl FnOnce(&Self, &mut Context<Self>) -> AnyElement,
    ) -> Option<AnyElement> {
        if panels::tiled(cx) {
            return Some(self.items(slot, turn, window, cx));
        }
        let item = slot.only()?;
        if !panels::items(slot, cx).contains(&item) {
            return None;
        }
        Some(panels::pickable(slot, 0, item, button(self, cx)))
    }

    /// Opens the bar's menu at `position`. The bars have nothing to offer while they are being
    /// arranged.
    fn open_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if panels::tiled(cx) || !self.options.navigation {
            return;
        }
        self.context_menu = Some(position);
        cx.notify();
    }

    /// The menu a right click on the bar opened: the sidebars to show or hide, and the way to the
    /// customize page.
    fn menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<Popup> {
        let position = self.context_menu?;
        let mut items = Vec::new();
        items.push(
            MenuItem::new("toolbar-sidebar", t!("toolbar-sidebar"))
                .checked(self.options.sidebar_open)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleSidebar), cx)),
        );
        if let Some(open) = self
            .options
            .sidebar_right
            .filter(|_| SidebarRight::available(window))
        {
            items.push(
                MenuItem::new("toolbar-sidebar-right", t!("toolbar-sidebar-right"))
                    .checked(open)
                    .on_click(
                        cx.listener(|_, _, _, cx| cx.emit(TitleBarEvent::ToggleSidebarRight)),
                    ),
            );
        }
        items.push(MenuItem::separator("toolbar-rule"));
        items.push(
            MenuItem::new("toolbar-customize", t!("panels-customize"))
                .icon("icons/pencil.svg")
                .on_click(|_, _, cx| navigate(Destination::Customize, cx)),
        );
        let menu = Menu::new("toolbar-menu")
            .name(t!("toolbar-menu"))
            .items(items);
        Some(
            Popup::new(position, menu).on_close(cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                cx.notify();
            })),
        )
    }

    fn lyrics_toggle(&self, open: bool, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .items_center()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new("sidebar-right-toggle")
                    .ghost()
                    .small()
                    .barred()
                    .icon(match open {
                        true => "icons/panel-right-close.svg",
                        false => "icons/panel-right-open.svg",
                    })
                    .tooltip("nav-sidebar-right")
                    .aria_expanded(open)
                    .on_click(
                        cx.listener(|_, _, _, cx| cx.emit(TitleBarEvent::ToggleSidebarRight)),
                    ),
            )
    }

    /// Keeps one submenu state for every provider that keeps an account per server and has one,
    /// or whose sign-in reaches several accounts or channels, and drops the states of providers
    /// that no longer do.
    fn keep_provider_menus(&mut self, cx: &App) {
        let kinds: Vec<&'static str> = Sonora::global(cx)
            .session
            .read(cx)
            .providers()
            .filter(|info| info.spare || info.several || info.identities.len() > 1)
            .map(|info| info.kind)
            .collect();
        self.providers.retain(|kind, _| kinds.contains(kind));
        for kind in kinds {
            self.providers.entry(kind).or_default();
        }
    }

    /// The account button with the icon chosen in the settings. The default icon also shows when
    /// the chosen one has nothing to show: the logo while Offline is the source, and the picture
    /// for a guest or before the account is signed in.
    fn account_picker(&self, cx: &App) -> Picker {
        let session = Sonora::global(cx).session.read(cx);
        let picture = match self.settings.read(cx).account_icon() {
            AccountIcon::Default => None,
            AccountIcon::Provider => session
                .provider_slug()
                .filter(|_| !session.local_only())
                .map(|slug| {
                    let mark = ProviderMark::of(slug);
                    svg()
                        .path(icons::path(mark.logo()))
                        .size(ACCOUNT_LOGO * mark.evened())
                        .flex_none()
                        .text_color(cx.theme().foreground)
                        .into_any_element()
                }),
            AccountIcon::Profile => match session.state() {
                SessionState::SignedIn(profile) if !session.local_only() && !session.guest() => {
                    let who = Contributor {
                        id: profile.page.clone().unwrap_or_else(|| profile.id.clone()),
                        name: profile.display_name.clone(),
                        avatar: profile.avatar.clone(),
                    };
                    Some(jam::adder_face(&who, ACCOUNT_PICTURE))
                }
                _ => None,
            },
        };
        match picture {
            Some(picture) => Picker::picture("account", &self.popovers, picture),
            None => Picker::icon("account", &self.popovers, "icons/circle-user-round.svg"),
        }
    }

    /// The account button and the menu it opens: the connected services to switch between, a
    /// stored guest session, offline, a way to manage them, then Settings. Guest mode
    /// itself starts from its provider's sign-in.
    fn account(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let session = Sonora::global(cx).session.clone();
        let mut infos: Vec<ProviderInfo> = Vec::new();
        let mut offline = None;
        for source in session.read(cx).sources() {
            match source {
                Source::Account(info) => infos.push(info),
                Source::Offline { active, .. } => offline = Some(active),
            }
        }
        let guest = || {
            infos.iter().find(|info| info.guest).map(|info| {
                switch_item(&session, info.slug, t!("login-guest-title"), info.active)
                    .icon("icons/hat-glasses.svg")
            })
        };
        let stored: Vec<&ProviderInfo> = infos
            .iter()
            .filter(|info| info.stored && !info.guest)
            .collect();
        let mut groups: Vec<Vec<&ProviderInfo>> = Vec::new();
        for &info in &stored {
            match groups.iter_mut().find(|group| group[0].kind == info.kind) {
                Some(group) => group.push(info),
                None => groups.push(vec![info]),
            }
        }
        let spares: Vec<(&'static str, &'static str)> = infos
            .iter()
            .filter(|info| info.spare)
            .map(|info| (info.kind, info.slug))
            .collect();
        // A provider with accounts on several servers opens a submenu of them, each under the
        // name that tells it apart, and a way to add another. A sign-in that reaches several
        // accounts or channels lists those. One with a single account switches at once, like
        // any other provider.
        let mut services: Vec<MenuItem> = Vec::new();
        for group in groups {
            let (kind, name) = (group[0].kind, group[0].name);
            let spare = spares
                .iter()
                .find(|(spared, _)| *spared == kind)
                .map(|(_, slug)| *slug);
            let channels: Vec<MenuItem> = group
                .iter()
                .filter(|info| info.identities.len() > 1)
                .flat_map(|info| {
                    info.identities
                        .iter()
                        .map(|identity| identity_item(&session, info.slug, identity, info.active))
                })
                .collect();
            let Some(state) = self
                .providers
                .get(kind)
                .filter(|_| group.len() > 1 || !channels.is_empty())
                .cloned()
            else {
                services.extend(group.into_iter().map(|info| {
                    switch_item(&session, info.slug, info.name.into(), info.active)
                        .icon(ProviderMark::of(info.slug).logo())
                }));
                continue;
            };
            let active = group.iter().any(|info| info.active);
            let accounts = group.iter().filter(|_| group.len() > 1).map(|info| {
                let label = crate::shared::account_label(info)
                    .unwrap_or_else(|| SharedString::from(info.name));
                switch_item(&session, info.slug, label, info.active)
            });
            let add = spare.map(|spare| {
                MenuItem::new(
                    SharedString::from(format!("account-{kind}-add")),
                    t!("settings-provider-add-server"),
                )
                .icon("icons/plus.svg")
                .on_click(move |_, _, cx| crate::screens::settings::add_server(spare, cx))
            });
            let rule = add
                .as_ref()
                .map(|_| MenuItem::separator(SharedString::from(format!("account-{kind}-rule"))));
            services.push(
                MenuItem::new(SharedString::from(format!("account-{kind}-group")), name)
                    .icon(ProviderMark::of(kind).logo())
                    .selected(active)
                    .submenu(
                        Menu::new(SharedString::from(format!("account-{kind}-menu")))
                            .w(Picker::REGULAR)
                            .name(name)
                            .items(accounts)
                            .items(channels)
                            .items(rule)
                            .items(add),
                        state,
                    ),
            );
        }
        services.extend(guest());
        services.extend(offline.map(|active| offline_item(&session, active)));
        // the account's own page leads the menu, on a provider that keeps one
        let own = own_page(cx).map(|page| {
            MenuItem::new("account-view", t!("account-view"))
                .icon("icons/user.svg")
                .on_click(move |_, _, cx| navigate(page.clone(), cx))
        });
        let own_rule = own
            .as_ref()
            .map(|_| MenuItem::separator("account-view-rule"));

        div()
            .flex()
            .flex_none()
            .items_center()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                self.account_picker(cx)
                    .barred()
                    .tooltip("tool-account")
                    .name(t!("tool-account"))
                    // a row that opens a submenu carries a tick and a chevron beside the
                    // provider's name, so the menu widens just enough for them
                    .fit()
                    .items(own)
                    .items(own_rule)
                    .items(services)
                    .item(MenuItem::separator("account-services"))
                    .item(
                        MenuItem::new("account-manage", t!("account-manage"))
                            .icon("icons/user-round.svg")
                            .on_click(|_, _, cx| {
                                navigate(Destination::Settings(SettingsPage::Accounts), cx)
                            }),
                    )
                    .item(MenuItem::separator("account-pages"))
                    .item(
                        MenuItem::new("account-settings", t!("nav-settings"))
                            .icon("icons/settings.svg")
                            .on_click(|_, _, cx| open_settings(cx)),
                    ),
            )
    }

    /// The thin upright rule that sets the account and sidebar segment apart from the controls
    /// of the current screen.
    fn segment_rule(cx: &App) -> impl IntoElement {
        let theme = cx.theme();

        div()
            .flex_none()
            .w(SEGMENT_RULE)
            .h(theme.metrics.control_small / 2.)
            .mx_1()
            .bg(theme.border)
    }

    fn toggle(&self) -> impl IntoElement {
        let icon = match self.options.sidebar_open {
            true => "icons/panel-left-close.svg",
            false => "icons/panel-left-open.svg",
        };

        div()
            .flex()
            .flex_none()
            .items_center()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new("sidebar-toggle")
                    .ghost()
                    .small()
                    .barred()
                    .icon(icon)
                    .tooltip("nav-sidebar")
                    .aria_expanded(self.options.sidebar_open)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleSidebar), cx)),
            )
    }
}

impl Render for TitleBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keep_provider_menus(cx);
        panels::animate(window, cx);
        let turn = self.turn(window, cx);
        let start = self.items(Slot::TitleStart, turn, window, cx);
        let center = self.items(Slot::TitleCenter, turn, window, cx);
        let end = self.items(Slot::TitleEnd, turn, window, cx);
        let sidebar_right = self
            .options
            .sidebar_right
            .filter(|_| SidebarRight::available(window));
        let left_toggle = self.toggle_place(Slot::LeftToggle, turn, window, cx, |this, _| {
            this.toggle().into_any_element()
        });
        let right_toggle = sidebar_right.and_then(|open| {
            self.toggle_place(Slot::RightToggle, turn, window, cx, move |this, cx| {
                this.lyrics_toggle(open, cx).into_any_element()
            })
        });
        self.slots.settle();
        let menu = self.menu(window, cx);
        let theme = cx.theme();
        let height = ui::snapped(theme.metrics.title_bar, window);
        let navigation = self.options.navigation;
        let content = self.options.content.clone();
        let window_fullscreen = window.is_fullscreen();
        let settings = self.settings.read(cx);
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let controls =
            matches!(window.window_decorations(), Decorations::Client { .. }) && !window_fullscreen;
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let controls = settings.window_controls() && !window_fullscreen;
        // Fullscreen hides the traffic lights, so the toggle sits as far from the left edge as
        // the right sidebar's toggle does from the right.
        let inset =
            traffic_lights_inset(settings, height, window.zoom()).filter(|_| !window_fullscreen);
        let decorated = cfg!(not(target_os = "macos")) && controls;
        let leading = decorated && settings.controls_on_left();
        #[cfg(not(target_os = "macos"))]
        let traffic_light = settings
            .traffic_light_controls()
            .then(|| settings.traffic_light_reversed());
        #[cfg(target_os = "macos")]
        let traffic_light = None;
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let radius = crate::chrome::window_radius(settings, cx, window);
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let radius: Option<Pixels> = None;

        div()
            .id("title-bar")
            .role(Role::Banner)
            .flex()
            .items_center()
            .w_full()
            .h(height)
            .flex_none()
            .when_some(radius, |this, radius| this.rounded_t(radius))
            // A sheet's bar is chrome, which paints its own part of any window. The page colour
            // a see-through window gets from the root, under every shell without a sheet.
            .when(
                !self.options.transparent && (self.options.sheet || !theme.transparent),
                |this| {
                    this.bg(match self.options.sheet {
                        true => theme.sidebar,
                        false => theme.background,
                    })
                },
            )
            // The height is a border box, so a bar that drops its border centres its controls
            // one pixel lower than one that keeps it. The edge is always an edge; only its
            // colour goes, and fullscreen's controls land where the workspace's do.
            .border_b_1()
            .border_color(match self.options.border {
                true => theme.title_bar_border,
                false => gpui::transparent_black(),
            })
            .window_control_area(gpui::WindowControlArea::Drag)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(
                    |this, event: &MouseDownEvent, window, _| match event.click_count {
                        1 => this.grabbed = true,
                        2 if !SYSTEM_ZOOMS => titlebar_double_click(window),
                        _ => {}
                    },
                ),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.grabbed = false),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.open_menu(event.position, cx);
                }),
            )
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, _| this.grabbed = false))
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, window, _| {
                if this.grabbed {
                    this.grabbed = false;
                    window.start_window_move();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .map(|this| match (leading, inset) {
                        (true, _) => this.pl_2(),
                        (false, Some(inset)) => this.pl(inset),
                        (false, None) => this.pl_3(),
                    })
                    // The sidebar toggle sits as close to the history buttons as they sit to
                    // each other.
                    .map(|this| match navigation {
                        true => this.pr_1(),
                        false => this.pr_3(),
                    })
                    .gap_1()
                    .when(leading, |this| {
                        this.child(window_controls(true, traffic_light))
                    })
                    .when(navigation, |this| this.children(left_toggle)),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap(panels::spacing(window))
                    .items_center()
                    .when(navigation, |this| this.child(start))
                    .when(dev_badge_shown(), |this| {
                        this.child(div().min_w_0().child(dev_badge()))
                    })
                    .when_else(
                        navigation,
                        |this| this.child(Centred { child: center }),
                        |this| this.child(div().flex_1()),
                    )
                    .when(navigation, |this| {
                        this.child(
                            div()
                                .flex_none()
                                .occlude()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(self.downloads.clone()),
                        )
                    })
                    .map(|this| match (navigation, content) {
                        (true, Some(content)) => this.child(content).child(Self::segment_rule(cx)),
                        (_, content) => this.children(content),
                    })
                    .map(|this| match navigation || sidebar_right.is_some() {
                        true => this.pr_1(),
                        false => this.pr_3(),
                    }),
            )
            .when(navigation || sidebar_right.is_some(), |this| {
                this.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .pr_3()
                        // The end slot stands right beside the account button, past the rule after
                        // the current screen's controls, so it stays put as they come and go.
                        .when(navigation, |this| this.child(end).child(self.account(cx)))
                        .children(right_toggle),
                )
            })
            .when(decorated && !leading, |this| {
                this.child(
                    div()
                        .flex_none()
                        .when(
                            cfg!(target_os = "windows") && traffic_light.is_none(),
                            |this| this.h_full().self_stretch(),
                        )
                        .when(
                            !cfg!(target_os = "windows") || traffic_light.is_some(),
                            |this| this.pr_2(),
                        )
                        .child(window_controls(false, traffic_light)),
                )
            })
            .children(menu)
            .children(panels::item_menu(
                &[
                    Slot::TitleStart,
                    Slot::TitleCenter,
                    Slot::TitleEnd,
                    Slot::LeftToggle,
                    Slot::RightToggle,
                ],
                cx,
            ))
    }
}

/// Where AppKit's traffic lights sit for the current settings and a title bar of `height`,
/// measured from the window's top-left corner. They are centred in the bar and kept as far from
/// the left edge as from the top, which centres them in the corner, with a little more room for
/// round corners. Hidden controls are moved off the window, since AppKit rebuilds them. `zoom`
/// is the window's interface scale, which grows the bar but not AppKit's buttons.
#[cfg(target_os = "macos")]
pub fn traffic_lights(settings: &AppSettings, height: Pixels, zoom: f32) -> gpui::Point<Pixels> {
    let left = match settings.window_controls() {
        true => traffic_lights_left(settings, height, zoom),
        false => gpui::px(TRAFFIC_LIGHTS_HIDDEN),
    };
    gpui::point(left, traffic_lights_offset(height, zoom))
}

#[cfg(target_os = "macos")]
fn traffic_lights_left(settings: &AppSettings, height: Pixels, zoom: f32) -> Pixels {
    let pad = match settings.window_rounding() {
        ui::Rounding::Round => gpui::px(TRAFFIC_LIGHTS_ROUND_PAD / zoom),
        _ => Pixels::ZERO,
    };
    traffic_lights_offset(height, zoom) + pad
}

#[cfg(target_os = "macos")]
fn traffic_lights_offset(height: Pixels, zoom: f32) -> Pixels {
    let room = height - gpui::px(TITLE_BAR_BORDER + TRAFFIC_LIGHTS_SIZE / zoom);
    room / 2.
}

/// How far past the traffic lights the title bar's content starts while macOS shows them, or
/// `None` when it takes the same padding as the right edge.
fn traffic_lights_inset(settings: &AppSettings, height: Pixels, zoom: f32) -> Option<Pixels> {
    #[cfg(target_os = "macos")]
    if settings.window_controls() {
        let span = gpui::px(TRAFFIC_LIGHTS_SPAN / zoom);
        return Some(traffic_lights_left(settings, height, zoom) + span);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (settings, height, zoom);
    None
}

/// Whether the title bar shows the dev badge. A debug build shows it unless `SONORA_DEV_BADGE=0`
/// hides it, for screenshots that should look like a release.
fn dev_badge_shown() -> bool {
    static SHOWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(debug_assertions)
        && *SHOWN.get_or_init(|| std::env::var("SONORA_DEV_BADGE").as_deref() != Ok("0"))
}

/// The tag a debug build carries in its title bar, so it is never mistaken for a release. It names
/// the branch the build came from, or says "dev" when the build saw no branch. A long branch is cut
/// off at the badge's edge, which gives way before the bar's other controls do.
fn dev_badge() -> impl IntoElement {
    let (label, text) = match BRANCH {
        Some(branch) => (
            t!("app-dev-build-branch", branch = branch),
            SharedString::new_static(branch),
        ),
        None => (t!("app-dev-build"), t!("app-dev-badge")),
    };
    div()
        .id("dev-badge")
        .role(Role::Label)
        .aria_value(label)
        .min_w_0()
        .ml_1()
        .child(Badge::text(text).justify_start().overflow_hidden())
}

/// Opens the screen chosen as the startup page in Settings, where a newly switched provider lands.
fn open_startup(cx: &mut App) {
    let startup = Sonora::global(cx).settings.read(cx).startup().to_owned();
    let screen = Screen::from_id(&startup).unwrap_or(Screen::Home);
    navigate(screen.destination(), cx);
}

/// The window controls Sonora draws. `traffic_light` holds whether the dots are reversed when
/// they are drawn as traffic lights, and is `None` for the plain controls.
fn window_controls(leading: bool, traffic_light: Option<bool>) -> AnyElement {
    match traffic_light {
        Some(reversed) => TrafficLightControls::new(leading)
            .reversed(reversed)
            .into_any_element(),
        None => WindowControls::new(leading).into_any_element(),
    }
}

/// Runs the title bar's double-click action. macOS performs the action set in System Settings;
/// the window zooms everywhere else, since there is no such preference.
fn titlebar_double_click(window: &Window) {
    #[cfg(target_os = "macos")]
    window.titlebar_double_click();
    #[cfg(not(target_os = "macos"))]
    window.zoom_window();
}

/// The account menu row that switches to the account `slug`, and opens the start screen once the
/// switch takes.
fn switch_item(
    session: &Entity<Session>,
    slug: &'static str,
    label: SharedString,
    active: bool,
) -> MenuItem {
    let session = session.clone();
    MenuItem::new(SharedString::from(format!("account-{slug}")), label)
        .selected(active)
        .on_click(move |_, _, cx| {
            let before = session.read(cx).provider_slug();
            session.update(cx, |session, cx| session.switch(slug, cx));
            if session.read(cx).provider_slug() != before {
                open_startup(cx);
            }
        })
}

/// The account menu row that makes the sign-in of `slug` act as `identity`, one of its accounts
/// or channels, and opens the start screen once that changes who is listening. It is ticked
/// only while `slug` is the account in use.
fn identity_item(
    session: &Entity<Session>,
    slug: &'static str,
    identity: &Identity,
    in_use: bool,
) -> MenuItem {
    let session = session.clone();
    let id = identity.account.id.clone();
    let switches = !identity.active;
    MenuItem::new(
        SharedString::from(format!("account-{slug}-{id}")),
        identity.account.name.clone(),
    )
    .selected(in_use && identity.active)
    .on_click(move |_, _, cx| {
        let before = session.read(cx).provider_slug();
        let switched = session.update(cx, |session, cx| session.switch_identity(slug, &id, cx));
        match switched {
            Ok(()) if switches || session.read(cx).provider_slug() != before => open_startup(cx),
            Ok(()) => {}
            Err(error) => log::warn!("account: cannot switch the {slug} account: {error:#}"),
        }
    })
}

/// The account menu's offline entry. Picking it with no music folder chosen asks for one first.
fn offline_item(session: &Entity<Session>, active: bool) -> MenuItem {
    let session = session.clone();
    MenuItem::new("account-offline", t!("login-offline-title"))
        .icon(crate::shared::blend::LOCAL_MARK)
        .selected(active)
        .on_click(move |_, _, cx| {
            if session.read(cx).local_only() {
                return;
            }
            match session.read(cx).local_paths().is_empty() {
                true => crate::shared::local::choose_offline_folder(open_startup, cx),
                false => {
                    session.update(cx, |session, cx| session.use_local(cx));
                    open_startup(cx);
                }
            }
        })
}

/// The title bar's center slot. It fills the room between the side controls and draws its items
/// at the middle of the window, or as near to it as that room allows. The shift is taken from the
/// frame's own layout, so the items never lag a frame behind when the side controls change.
/// It also tells the bars that room, which a field drawn there while they are arranged keeps to.
/// While the bars are arranged it keeps room on either side for the ring the slot draws around a
/// field.
struct Centred {
    child: AnyElement,
}

impl Element for Centred {
    type RequestLayoutState = LayoutId;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let child = self.child.request_layout(window, cx);
        let mut style = Style {
            display: Display::Flex,
            flex_grow: 1.,
            flex_shrink: 1.,
            flex_basis: relative(0.).into(),
            align_items: Some(AlignItems::Center),
            justify_content: Some(JustifyContent::Center),
            ..Style::default()
        };
        style.min_size.width = px(0.).into();
        (window.request_layout(style, [child], cx), child)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        panels::centre_room(bounds.size.width, window, cx);
        let laid = window.layout_bounds(*child);
        let inset = panels::centre_inset(window, cx);
        let middle = window.pixel_snap((window.viewport_size().width - laid.size.width) / 2.);
        let first = bounds.left() + inset;
        let last = (bounds.right() - laid.size.width - inset).max(first);
        let shift = window.pixel_snap(middle.clamp(first, last)) - laid.left();
        window.with_element_offset(point(shift, Pixels::ZERO), |window| {
            self.child.prepaint(window, cx)
        });
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _child: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
