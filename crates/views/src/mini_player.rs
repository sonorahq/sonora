use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, Corners, Div, Entity, EntityId, FocusHandle, KeyDownEvent,
    MouseButton, MouseMoveEvent, Pixels, Render, SharedString, Stateful, StyleRefinement, Task,
    Window, WindowControlArea, canvas, div, point, px,
};
use i18n::t;
use input::{CloseWindow, ShowMainWindow, ShowMembers, WORKSPACE_CONTEXT};
use state::{Cover, Playback, PlaybackState, SideTab, Sonora};
use ui::{
    ActiveTheme as _, Artwork, Button, Entrance, Look, MenuItem, Picker, Popovers, Springs, Sprung,
    TabBar, Text, Theme, ThemeKind, VeilEdge, VeilRamp, Veiled as _, VisualizerStyle, veil,
};

use crate::chrome::{
    Aside, HasWallpaper, PlayerBar, Released, SessionsButton, Timeline, Wallpaper,
};
use crate::root::ui_font;
use crate::shared;
use crate::shared::adaptive::{Adaptive, Stage};
use crate::shared::ambient::Ambient;
use crate::shared::transport::{LikeButton, Transport};
use crate::shared::visualizer::{SpectrumLook, SpectrumView, VisualizerDrive};
use crate::shared::volume::{RisingVolume, VolumeHost, rising_volume};

const REST: Duration = Duration::from_secs(2);
/// How far the header rises and the controls sink as they fall asleep.
const SINK: f32 = 16.;
/// How hard the header and the controls blur on their way to sleep, and the least blur worth a
/// layer of its own.
const DOZE_BLUR: Pixels = px(6.);
const DOZE_BLUR_LEAST: Pixels = px(0.05);
/// How close a spring has to come to its target to count as landed.
const SPRING_REST: f32 = 0.001;

/// A separate view of the shared player with its own lyrics scroll position.
pub struct MiniPlayer {
    playback: Entity<Playback>,
    cover: Entity<Cover>,
    aside: Entity<Aside>,
    panel: Option<SideTab>,
    timeline: Entity<Timeline>,
    volume: RisingVolume,
    /// The Sessions picker under the elapsed clock.
    sessions: Entity<SessionsButton>,
    /// Whether the controls are going to sleep. The cover then fills the window, while a panel
    /// keeps the header and takes the room the controls leave.
    settled: bool,
    /// How far the controls have gone to sleep, from 0 awake to 1 asleep.
    idle: Sprung,
    /// The entrance of the tab just switched to, the one a page makes in the main window.
    entrance: Option<Entrance>,
    /// Where the window's own root and the space between the header and the controls last
    /// drew, which the cover grows between.
    root_bounds: Rc<Cell<Bounds<Pixels>>>,
    stage_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// How tall the tab bar and the controls stand awake, which a panel takes over as they
    /// sleep.
    dock: Rc<Cell<Pixels>>,
    /// Whether a Session or Jam dialog was asked for, which only the main window draws.
    dialog: bool,
    rest: Option<Task<()>>,
    focus: FocusHandle,
    grabbed: bool,
    ambient: Entity<Ambient>,
    wallpaper: Wallpaper,
    background: Option<gpui::WindowBackgroundAppearance>,
    visualizer: VisualizerDrive,
    spectrum: Entity<SpectrumView>,
    popovers: Popovers,
    #[cfg(target_os = "windows")]
    rounded: Option<ui::Rounding>,
    #[cfg(target_os = "windows")]
    always_on_top: Option<bool>,
}

impl HasWallpaper for MiniPlayer {
    fn wallpaper(&mut self) -> &mut Wallpaper {
        &mut self.wallpaper
    }
}

impl VolumeHost for MiniPlayer {
    fn volume(&mut self) -> &mut RisingVolume {
        &mut self.volume
    }
    fn playback(&self) -> &Entity<Playback> {
        &self.playback
    }
    fn released(&mut self, cx: &mut Context<Self>) {
        self.wake(cx);
    }
}

impl MiniPlayer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sonora = Sonora::global(cx);
        let playback = sonora.playback.clone();
        let queue = sonora.queue.clone();
        let cover = sonora.cover.clone();
        let settings = sonora.settings.clone();
        let devices = sonora.devices.clone();
        let listening = sonora.listening.clone();
        let library = sonora.library.clone();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        cx.observe(&queue, |_, _, cx| cx.notify()).detach();
        cx.observe(&settings, |this, settings, cx| {
            let settings = settings.read(cx);
            if this.panel == Some(SideTab::Lyrics) && !settings.lyrics_enabled() {
                this.panel = None;
            }
            if !settings.mini_player_auto_hide() {
                this.settled = false;
                this.rest = None;
            }
            cx.notify();
        })
        .detach();
        cx.observe(&devices, |this, _, cx| this.follow_dialogs(cx))
            .detach();
        cx.observe(&listening, |this, _, cx| this.follow_dialogs(cx))
            .detach();
        // The heart follows the library.
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        // Only the main window draws a destination, so a link followed here brings it back.
        cx.subscribe(
            &router::trail(cx),
            |_, _, _: &router::NavigationEvent, cx| {
                cx.dispatch_action(&input::ShowMainWindow);
            },
        )
        .detach();
        cx.observe(&cover, |_, _, cx| cx.notify()).detach();
        let aside = cx.new(|cx| {
            let mut aside = Aside::new(queue.clone(), playback.clone(), SideTab::Lyrics, false, cx);
            aside.clear_corner(false, cx);
            aside
        });
        let timeline = cx.new(|cx| Timeline::new(playback.clone(), cx));
        cx.subscribe(&timeline, |this, _, _: &Released, cx| this.wake(cx))
            .detach();
        let adaptive = Adaptive::global(cx);
        adaptive.update(cx, |adaptive, cx| adaptive.set_stage(Stage::MiniPlayer, cx));

        ui::WindowBlur::update(window, cx);
        window
            .observe_window_appearance(|window, cx| {
                ui::WindowBlur::update(window, cx);
                let settings = Sonora::global(cx).settings.clone();
                let reported = ThemeKind::reported(cx);
                let changed = ThemeKind::assumed() != Some(reported);
                if changed {
                    ThemeKind::assume(reported);
                    settings.update(cx, |settings, cx| settings.set_system_theme(reported, cx));
                }
                if ThemeKind::from_id(settings.read(cx).theme()) != ThemeKind::System || !changed {
                    return;
                }
                let settings = settings.read(cx);
                let look = Look {
                    tint: cx.theme().tint,
                    ..settings.look()
                };
                let overrides = settings.theme_overrides();
                Theme::fade(look, &overrides, cx);
            })
            .detach();

        let ambient = cx.new(Ambient::new);
        ambient.update(cx, |ambient, _| ambient.enter());
        let visualizer = VisualizerDrive::default();
        let spectrum = cx.new(|_| SpectrumView::new(visualizer.clone()));
        visualizer.draw_through(spectrum.entity_id());

        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut player = Self {
            playback,
            cover,
            aside,
            panel: None,
            timeline,
            volume: RisingVolume::new("mini-volume"),
            sessions: cx.new(SessionsButton::new),
            settled: false,
            idle: Sprung::at(0.),
            entrance: None,
            root_bounds: Rc::default(),
            stage_bounds: Rc::default(),
            dock: Rc::default(),
            dialog: false,
            rest: None,
            focus,
            grabbed: false,
            ambient,
            wallpaper: Wallpaper::default(),
            background: None,
            visualizer,
            spectrum,
            popovers: Popovers::default(),
            #[cfg(target_os = "windows")]
            rounded: None,
            #[cfg(target_os = "windows")]
            always_on_top: None,
        };
        player.dialog = player.dialog_asked(cx);
        if settings.read(cx).mini_player_auto_hide() {
            player.wake(cx);
        }
        player
    }

    /// Restarts the idle delay after which the controls go to sleep on every tab. An active
    /// scrubber, volume slider, Sessions menu, customize menu or window drag holds them until it
    /// lets go.
    fn wake(&mut self, cx: &mut Context<Self>) {
        if self.settled {
            self.settled = false;
            cx.notify();
        }
        if !Sonora::global(cx).settings.read(cx).mini_player_auto_hide() {
            self.rest = None;
            return;
        }
        self.rest = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            this.update(cx, |this, cx| {
                this.rest = None;
                match this.busy(cx) {
                    true => this.wake(cx),
                    false => {
                        this.settled = true;
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
    }

    /// Whether something the pointer holds keeps the controls awake.
    fn busy(&self, cx: &App) -> bool {
        self.timeline.read(cx).dragging()
            || self.grabbed
            || self.volume.open()
            || self.sessions.read(cx).open()
            || self.popovers.any()
    }

    /// Whether a Session or Jam code or join dialog is up.
    fn dialog_asked(&self, cx: &App) -> bool {
        let sonora = Sonora::global(cx);
        let devices = sonora.devices.read(cx);
        let listening = sonora.listening.read(cx);
        devices.code_shown()
            || devices.join_shown()
            || listening.code_shown()
            || listening.join_shown()
    }

    /// Brings the main window back once the Sessions menu asks for a dialog, since only the main
    /// window draws them.
    fn follow_dialogs(&mut self, cx: &mut Context<Self>) {
        let asked = self.dialog_asked(cx);
        if asked && !self.dialog {
            cx.dispatch_action(&ShowMainWindow);
        }
        self.dialog = asked;
        cx.notify();
    }

    /// Switches to `panel`, or to the cover for `None`, which comes in the way a page does.
    fn show(&mut self, panel: Option<SideTab>, cx: &mut Context<Self>) {
        if panel != self.panel {
            self.entrance = (!cx.reduce_motion()).then(Entrance::start);
        }
        self.panel = panel;
        if let Some(tab) = panel {
            self.aside.update(cx, |aside, cx| aside.show(tab, cx));
        }
        self.wake(cx);
        cx.notify();
    }

    /// How much of the tab just shown is still hidden, from 1 as the switch starts to 0 once it
    /// ends.
    fn hidden(&mut self, window: &mut Window, cx: &App) -> f32 {
        if cx.reduce_motion() {
            self.entrance = None;
        }
        let Some(entrance) = self.entrance else {
            return 0.;
        };
        match entrance.running() {
            true => window.request_animation_frame(),
            false => self.entrance = None,
        }
        entrance.hidden()
    }

    /// Makes `element` a handle the window is dragged by, which a press on it starts.
    fn grip(&self, element: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        element
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.grabbed = true),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.grabbed = false;
                    this.wake(cx);
                }),
            )
            .on_mouse_down_out(cx.listener(|this, _, _, _| this.grabbed = false))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.grabbed = false;
                    this.wake(cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, window, _| {
                if this.grabbed {
                    this.grabbed = false;
                    window.start_window_move();
                }
            }))
    }

    fn track_details(&self, frosted: bool, cx: &App) -> Div {
        let theme = *cx.theme();
        let track = self.playback.read(cx).shown_track(cx);
        let title = track.as_ref().map_or_else(
            || t!("player-nothing-playing"),
            |track| track.name.clone().into(),
        );
        let secondary = match frosted {
            true => shared::quiet(&theme),
            false => theme.muted_foreground,
        };
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(div().truncate().child(title))
            .when_some(track, |this, track| {
                this.child(
                    div()
                        .truncate()
                        .text_size(theme.text(Text::Small))
                        .text_color(secondary)
                        .child(SharedString::from(track.artists)),
                )
            })
    }

    /// A flat sectioned menu inside the mini player to tweak its visualizer, background,
    /// transparency, artwork, pin state and control auto-hide.
    fn customize_menu(&self, cx: &mut Context<Self>) -> Picker {
        let theme = *cx.theme();
        let (
            chosen_visualizer,
            adaptive_on,
            neutral,
            ambient_on,
            transparent,
            show_artwork,
            always_on_top,
            auto_hide,
        ) = {
            let settings = Sonora::global(cx).settings.read(cx);
            let theme_id = settings.theme();
            (
                settings.mini_player_visualizer(),
                settings.adaptive_theme(),
                [ThemeKind::System, ThemeKind::Dark, ThemeKind::Light]
                    .into_iter()
                    .any(|kind| kind.id() == theme_id),
                settings.mini_player_ambient(),
                settings.look().transparent,
                settings.mini_player_show_artwork(),
                settings.mini_player_always_on_top(),
                settings.mini_player_auto_hide(),
            )
        };

        let mut items: Vec<MenuItem> = VisualizerStyle::ALL
            .into_iter()
            .map(|style| {
                MenuItem::new(
                    SharedString::from(format!("mini-customize-visualizer-{}", style.id())),
                    style.label(),
                )
                .icon("icons/audio-lines.svg")
                .selected(style == chosen_visualizer)
                .on_click(cx.listener(move |this, _, _, cx| {
                    Sonora::global(cx)
                        .settings
                        .clone()
                        .update(cx, |settings, cx| {
                            settings.set_mini_player_visualizer(style, cx);
                        });
                    this.wake(cx);
                    cx.notify();
                }))
            })
            .collect();

        items.push(MenuItem::separator("mini-customize-sep-appearance"));
        items.push(
            MenuItem::new("mini-customize-adaptive", t!("settings-adaptive"))
                .icon("icons/palette.svg")
                .selected(adaptive_on)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let adaptive = !adaptive_on;
                    let reset = adaptive && !neutral;
                    let settings_entity = Sonora::global(cx).settings.clone();
                    let look = settings_entity.read(cx).look();
                    let kind = match reset {
                        true => ThemeKind::Dark,
                        false => look.kind,
                    };
                    let overrides = settings_entity.update(cx, |settings, cx| {
                        settings.set_adaptive_theme(adaptive, cx);
                        if reset {
                            settings.set_theme(kind.id(), cx);
                        }
                        settings.theme_overrides()
                    });
                    if reset {
                        Theme::fade(Look { kind, ..look }, &overrides, cx);
                    }
                    this.wake(cx);
                    cx.notify();
                })),
        );
        items.push(
            MenuItem::new("mini-customize-ambient", t!("mini-player-ambient"))
                .icon("icons/sparkles.svg")
                .selected(ambient_on)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = !ambient_on;
                    Sonora::global(cx)
                        .settings
                        .clone()
                        .update(cx, |settings, cx| {
                            settings.set_mini_player_ambient(next, cx);
                        });
                    if next {
                        this.ambient.update(cx, |ambient, _| ambient.enter());
                    }
                    this.wake(cx);
                    cx.notify();
                })),
        );
        items.push(
            MenuItem::new("mini-customize-transparent", t!("mini-player-transparent"))
                .selected(transparent)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let settings_entity = Sonora::global(cx).settings.clone();
                    let look = settings_entity.read(cx).look();
                    let next_transparent = !transparent;
                    let transparency = match next_transparent && look.transparency <= 0.01 {
                        true => ui::BACKDROP_TRANSPARENCY,
                        false => look.transparency,
                    };
                    let overrides = settings_entity.update(cx, |settings, cx| {
                        settings.set_transparent(next_transparent, cx);
                        if transparency != look.transparency {
                            settings.set_transparency(transparency, cx);
                        }
                        settings.theme_overrides()
                    });
                    let current = *cx.theme();
                    Theme::set(
                        Look {
                            transparent: next_transparent,
                            transparency,
                            tint: current.tint,
                            tint_secondary: current.tint_secondary,
                            ..look
                        },
                        &overrides,
                        cx,
                    );
                    this.wake(cx);
                    cx.notify();
                })),
        );

        items.push(MenuItem::separator("mini-customize-sep-layout"));
        items.push(
            MenuItem::new("mini-customize-artwork", t!("mini-player-show-artwork"))
                .icon("icons/disc-3.svg")
                .selected(show_artwork)
                .on_click(cx.listener(move |this, _, _, cx| {
                    Sonora::global(cx)
                        .settings
                        .clone()
                        .update(cx, |settings, cx| {
                            settings.set_mini_player_show_artwork(!show_artwork, cx);
                        });
                    this.wake(cx);
                    cx.notify();
                })),
        );
        items.push(
            MenuItem::new(
                "mini-customize-always-on-top",
                t!("mini-player-always-on-top"),
            )
            .icon("icons/pin.svg")
            .selected(always_on_top)
            .on_click(cx.listener(move |this, _, _, cx| {
                Sonora::global(cx)
                    .settings
                    .clone()
                    .update(cx, |settings, cx| {
                        settings.set_mini_player_always_on_top(!always_on_top, cx);
                    });
                this.wake(cx);
                cx.notify();
            })),
        );
        items.push(
            MenuItem::new("mini-customize-auto-hide", t!("mini-player-auto-hide"))
                .selected(auto_hide)
                .on_click(cx.listener(move |this, _, _, cx| {
                    Sonora::global(cx)
                        .settings
                        .clone()
                        .update(cx, |settings, cx| {
                            settings.set_mini_player_auto_hide(!auto_hide, cx);
                        });
                    this.wake(cx);
                    cx.notify();
                })),
        );

        Picker::icon(
            "mini-customize",
            &self.popovers,
            "icons/sliders-horizontal.svg",
        )
        .tooltip("mini-player-customize")
        .sticky()
        .width(Picker::REGULAR)
        .tint(theme.muted_foreground)
        .items(items)
    }

    /// The title and artist, inset as far as the lyrics panel's own title, with the customize
    /// button, the heart and the close button, which brings the main window back, together at
    /// the far end. The title's part of the row drags the window.
    fn header(&self, frosted: bool, cx: &mut Context<Self>) -> Div {
        let theme = *cx.theme();
        let track = self.playback.read(cx).shown_track(cx);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .pt_3()
            .pb_2()
            .pl_4()
            .pr_2()
            .child(
                self.grip(
                    div()
                        .id("mini-drag")
                        .role(Role::Group)
                        .aria_label(t!("mini-player-title"))
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .min_h(theme.metrics.control_small)
                        .items_center()
                        .child(self.track_details(frosted, cx)),
                    cx,
                ),
            )
            .child(self.customize_menu(cx))
            .child(LikeButton::new(track.as_ref(), &self.playback, cx).frosted(frosted))
            .child(
                Button::new("mini-close")
                    .ghost()
                    .small()
                    .when(frosted, Button::frosted)
                    .icon("icons/x.svg")
                    .tooltip("app-close-window")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowMainWindow), cx)),
            )
    }

    fn modes(&self, frosted: bool, cx: &mut Context<Self>) -> Div {
        let theme = *cx.theme();
        let lyrics = Sonora::global(cx).settings.read(cx).lyrics_enabled();
        let tab = |id, icon, hint, panel| {
            let selected = self.panel == panel;
            Button::new(id)
                .ghost()
                .small()
                .when(frosted, Button::frosted)
                .icon(icon)
                .tooltip_above(hint)
                .selected(selected)
                .rounded(theme.radius)
                .tint(match selected {
                    true => theme.foreground,
                    false => theme.muted_foreground,
                })
                .on_click(cx.listener(move |this, _, _, cx| this.show(panel, cx)))
        };
        div().flex().flex_none().justify_center().p_2().child(
            TabBar::new("mini-modes")
                .when(frosted, TabBar::blurred)
                .name(t!("fullscreen-panels"))
                .rounded(theme.radius + theme.metrics.pad * 0.25)
                .items(
                    [
                        Some(tab(
                            "mini-artwork",
                            "icons/disc-3.svg",
                            "fullscreen-artwork",
                            None,
                        )),
                        lyrics.then(|| {
                            tab(
                                "mini-lyrics",
                                "icons/mic-vocal.svg",
                                "lyrics-title",
                                Some(SideTab::Lyrics),
                            )
                        }),
                        Some(tab(
                            "mini-queue",
                            "icons/list-music.svg",
                            "queue-title",
                            Some(SideTab::Queue),
                        )),
                    ]
                    .into_iter()
                    .flatten(),
                ),
        )
    }

    /// The same large cover as Now Playing, preserving embedded local artwork.
    fn cover_url(&self, cx: &App) -> Option<SharedString> {
        let track = self.playback.read(cx).shown_track(cx)?;
        let local = track.id.as_ref().is_some_and(music::TrackId::is_local)
            || track
                .cover
                .as_deref()
                .is_some_and(|url| url.starts_with("file://"));
        let url = match local {
            true => track.cover,
            false => track
                .album_id
                .as_ref()
                .and_then(|album| self.cover.read(cx).large_for(album))
                .map(Into::into)
                .or(track.cover),
        };
        url.map(Into::into)
    }

    /// The cover, `grown` of the way from its square framed between the header and the controls
    /// to a square that fills the whole window, which it covers once the controls sleep. It
    /// stands under the rest of the player and moves through layout. `None` until the window has
    /// been measured once.
    fn artwork(&self, grown: f32, cx: &App) -> Option<Div> {
        let theme = *cx.theme();
        let root = self.root_bounds.get();
        let stage = self.stage_bounds.get();
        if stage.size.width <= Pixels::ZERO || stage.size.height <= Pixels::ZERO {
            return None;
        }
        let framed =
            (stage.size.width.min(stage.size.height) - theme.metrics.pad * 2.).max(Pixels::ZERO);
        let framed_at = stage.origin - root.origin
            + point(
                (stage.size.width - framed) / 2.,
                (stage.size.height - framed) / 2.,
            );
        let fill = root.size.width.max(root.size.height);
        let fill_at = point(
            (root.size.width - fill) / 2.,
            (root.size.height - fill) / 2.,
        );
        let side = framed + (fill - framed) * grown;
        let at = framed_at + (fill_at - framed_at) * grown;
        Some(
            div().absolute().left(at.x).top(at.y).size(side).child(
                Artwork::new(self.cover_url(cx))
                    .size(side)
                    .flex_none()
                    // One decode at the size it fills, so growing never loads it afresh.
                    .sampled_at(fill)
                    .corner_radius(Artwork::rounding(cx) * (1. - grown)),
            ),
        )
    }

    /// The seek bar over the transport, with the Sessions button under the elapsed clock and the
    /// volume under the end clock, each centred on its clock's text, so the play button stays in
    /// the middle whatever stands beside it.
    fn controls(&self, frosted: bool, window: &Window, cx: &mut Context<Self>) -> Div {
        let (start, end) = self.timeline.read(cx).slots(window, cx);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .px_3()
            .pb_3()
            .child(self.timeline.clone())
            .child(
                div()
                    .relative()
                    .flex()
                    .w_full()
                    .justify_center()
                    .child(Transport::new(&self.playback))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(start)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(PlayerBar::tools_like(self.sessions.clone(), cx)),
                    )
                    .child(
                        div()
                            .absolute()
                            .right_0()
                            .top_0()
                            .bottom_0()
                            .w(end)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(rising_volume(&self.volume, &self.playback, frosted, cx)),
                    ),
            )
    }
}

impl Render for MiniPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let me = cx.entity_id();
        let (scale, font_name, ambient, show_artwork, auto_hide, style) = {
            let settings = Sonora::global(cx).settings.read(cx);
            (
                settings.interface_scale(),
                settings.font().to_owned(),
                settings.mini_player_ambient(),
                settings.mini_player_show_artwork(),
                settings.mini_player_auto_hide(),
                settings.mini_player_visualizer(),
            )
        };
        window.set_rem_size(theme.font_size);
        window.set_zoom(scale, cx);

        let backed = self.wallpaper.follow(window, cx);
        ui::Backed::set(backed, cx);
        let appearance = ui::backdrop(theme.blur_window, theme.transparent && !backed);
        if self.background != Some(appearance) {
            self.background = Some(appearance);
            window.set_background_appearance(appearance);
        }

        #[cfg(target_os = "windows")]
        {
            let (rounding, on_top) = {
                let settings = Sonora::global(cx).settings.read(cx);
                let rounding = match window.is_fullscreen() {
                    true => ui::Rounding::Square,
                    false => settings.window_rounding(),
                };
                (rounding, settings.mini_player_always_on_top())
            };
            if self.rounded != Some(rounding) {
                self.rounded = Some(rounding);
                state::apply_window_rounding(window, rounding, cx);
            }
            if self.always_on_top != Some(on_top) {
                self.always_on_top = Some(on_top);
                state::apply_always_on_top(window, on_top, cx);
            }
        }

        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let radius = crate::chrome::window_radius(Sonora::global(cx).settings.read(cx), cx, window);
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        window.set_client_corner_radii(gpui::Corners::all(radius.unwrap_or_default()));
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let radius: Option<Pixels> = None;

        let font = ui_font(&font_name, i18n::language() == i18n::Language::Persian);
        let target = match self.settled && auto_hide {
            true => 1.,
            false => 0.,
        };
        let idle = self
            .idle
            .follow(target, Springs::RESPONSIVE, SPRING_REST, window, cx)
            .clamp(0., 1.);
        let hidden = self.hidden(window, cx);
        // A panel keeps the header awake and takes the room the controls leave as they sleep,
        // while the cover grows over all of it.
        let header_idle = match self.panel {
            Some(_) => 0.,
            None => idle,
        };
        let dock_room = match (self.panel, idle > 0.) {
            (Some(_), true) => Some(self.dock.get() * (1. - idle)),
            _ => None,
        };
        // The aside is untitled here, so its follow and return buttons are ours to draw, low
        // over the panel's foot.
        let perch = match self.panel.is_some() {
            true => self.aside.update(cx, |aside, cx| aside.perch(window, cx)),
            false => None,
        }
        .map(|perch| perch.bottom(theme.metrics.pad));

        let visualizer_on = style.shown() && self.playback.read(cx).steered(cx).is_none();
        match visualizer_on
            .then(|| self.playback.read(cx).spectrum(cx))
            .flatten()
        {
            Some(spectrum) => {
                let playing = matches!(
                    self.playback.read(cx).state(),
                    PlaybackState::Playing | PlaybackState::Loading
                );
                self.visualizer.show(me, spectrum, playing, window);
            }
            None => self.visualizer.hide(me, window),
        }
        let visualizer_presence = self.visualizer.presence();
        let root_h = self.root_bounds.get().size.height;
        let share = match show_artwork && self.panel.is_none() {
            true => 0.48,
            false => 0.65,
        };
        let visualizer_max = (root_h * share).max(px(72.));
        let visualizer_tint = match ambient {
            true => theme.tint.map(|tint| theme.primary_of(tint)),
            false => None,
        };
        let mut spectrum_layers: Vec<AnyElement> = Vec::new();
        if visualizer_presence > 0. {
            let look = SpectrumLook {
                max: visualizer_max,
                style,
                tint: visualizer_tint,
                corner: radius,
            };
            let changed = self
                .spectrum
                .update(cx, |spectrum, _| spectrum.set_look(look));
            let place = StyleRefinement::default()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(visualizer_max);
            spectrum_layers.push(match changed {
                true => div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(visualizer_max)
                    .child(self.spectrum.clone())
                    .into_any_element(),
                false => self
                    .spectrum
                    .clone()
                    .cached(place)
                    .island()
                    .into_any_element(),
            });
        }
        let veiled = 1. - idle;
        if visualizer_presence > 0. && veiled > 0. && shared::effects() {
            let band = (self.dock.get() + px(24.)).min(root_h * 0.42).max(px(48.));
            spectrum_layers.push(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(band)
                    .opacity(veiled * (visualizer_presence * 10.).min(1.))
                    .child(veil(
                        VeilEdge::Bottom,
                        VeilRamp::Steep,
                        band,
                        px(10.),
                        theme.background,
                        radius.map_or_else(Corners::default, Corners::all),
                        window,
                    ))
                    .into_any_element(),
            );
        }

        let artwork = match self.panel {
            None if show_artwork => self.artwork(idle, cx).map(|cover| cover.entering(hidden)),
            _ => None,
        };
        let panel = self.panel.map(|_| {
            div()
                .relative()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .entering(hidden)
                .child(self.aside.clone())
        });
        let paged = !ambient && !backed;
        let root_bounds = self.root_bounds.clone();
        let stage_bounds = self.stage_bounds.clone();
        let dock = self.dock.clone();
        let root = div()
            .id("mini-player")
            .role(Role::Window)
            .aria_label(t!("mini-player-title"))
            .relative()
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .when(paged, |this| this.bg(theme.background))
            .text_color(theme.foreground)
            .font(font)
            .text_size(theme.font_size)
            .key_context(WORKSPACE_CONTEXT)
            .track_focus(&self.focus)
            // Closing the mini player brings the main window back, from the button, the close
            // shortcut or Escape alike.
            .on_action(|_: &CloseWindow, window, cx| {
                window.dispatch_action(Box::new(ShowMainWindow), cx)
            })
            // The Members panel lives in the main window.
            .on_action(|_: &ShowMembers, window, cx| {
                window.dispatch_action(Box::new(ShowMainWindow), cx)
            })
            .on_hover(cx.listener(|this, hovering: &bool, _, cx| {
                if !hovering {
                    this.timeline.update(cx, |timeline, cx| timeline.leave(cx));
                }
                this.wake(cx);
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.timeline
                    .update(cx, |timeline, cx| timeline.hover(event.position, cx));
                this.wake(cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    if this.popovers.any() {
                        this.popovers.close();
                        cx.notify();
                        return;
                    }
                    window.dispatch_action(Box::new(ShowMainWindow), cx);
                    return;
                }
                this.wake(cx);
            }))
            .when(backed, |this| {
                this.child(
                    self.wallpaper
                        .layer(radius, (!ambient).then_some(theme.background), cx),
                )
            })
            .when(ambient, |this| this.child(self.ambient.clone()))
            .child(
                canvas(
                    move |bounds, window, _| keep(&root_bounds, bounds, me, window),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(spectrum_layers)
            .children(artwork)
            .child(dozing(self.header(ambient, cx), header_idle, -1.))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(
                        canvas(
                            move |bounds, window, _| keep(&stage_bounds, bounds, me, window),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .children(panel)
                    .children(perch),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .when_some(dock_room, |this, room| this.max_h(room).overflow_hidden())
                    .child(dozing(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .child(
                                canvas(
                                    move |bounds, window, _| {
                                        keep(&dock, bounds.size.height, me, window)
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .child(self.modes(ambient, cx))
                            .child(self.controls(ambient, window, cx)),
                        idle,
                        1.,
                    )),
            )
            .child(ui::lingers());
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let root = root.child(ui::WindowFrame::new());
        root
    }
}

/// Moves `element` `by` of the way to sleep, from 0 awake to 1 asleep: it drifts toward
/// `toward`, -1 for up and 1 for down, fades and blurs, and is out of the pointer's way once
/// it is all the way. Awake it takes no style at all, so it rounds the same as without one.
fn dozing<E: Styled + FluentBuilder>(element: E, by: f32, toward: f32) -> E {
    if by <= 0. {
        return element;
    }
    let blur = DOZE_BLUR * by;
    element
        .relative()
        .top(px(SINK) * by * toward)
        .opacity(1. - by)
        .when(
            blur > DOZE_BLUR_LEAST && by < 1. && shared::effects(),
            |this| this.blur(blur),
        )
        .when(by >= 1., |this| this.invisible())
}

/// Keeps `value` in `cell` and renders `owner` next frame when it moved, since the player reads
/// these cells as it renders, a frame after they were measured.
fn keep<T: Copy + PartialEq + 'static>(
    cell: &Cell<T>,
    value: T,
    owner: EntityId,
    window: &mut Window,
) {
    if cell.replace(value) != value {
        window.on_next_frame(move |_, cx| cx.notify(owner));
    }
}
