use gpui::accesskit::Role;
use gpui::prelude::*;
use std::path::PathBuf;

use gpui::{
    AnyElement, App, Context, Div, Hsla, PathPromptOptions, Pixels, SharedString, Window, div, px,
    relative, svg,
};
use i18n::t;
use router::{Destination, navigate};
use state::{AccountIcon, Outcome, SYSTEM_FONT, Toasts};
use ui::{
    ActiveTheme as _, Button, GlassDial, Label, Look, MAX_FONT, MAX_GLASS, MAX_SCALE,
    MAX_TRANSPARENCY, MIN_FONT, MIN_SCALE, MenuItem, OptionCard, Pace, Picker, Rounding, RowSize,
    SCALE_STEP, Scrubber, Smooth as _, Stillness, Switch, Theme, ThemeKind,
};

use super::Row;
use super::rows::{Announced as _, Stepper, grid};
use super::{Group, SettingsView, Slot, TYPEFACES};
use crate::shared::popups::matches_query;
use crate::shared::row_button::RowButton as _;

/// The website's gallery of themes people made, whose install buttons hand a theme to Sonora.
const COMMUNITY_THEMES: &str = "https://sonorahq.org/themes";
/// How large a pack's sample glyphs draw on its card.
const SAMPLE: Pixels = px(14.);
const TYPEFACE_LIMIT: usize = 200;
const TYPEFACE_LEAD: usize = 2;
/// How many faces are previewed before a row has been measured.
const TYPEFACE_GUESS: usize = 24;
/// How many faces are loaded a frame.
const TYPEFACE_BATCH: usize = 3;
/// How tall the line between the text size and the typeface stands, as a share of a small
/// control.
const SEPARATOR: f32 = 0.7;
const ROW_SIZE: &str = "row-size";

impl SettingsView {
    /// The Appearance page: the theme, the icons and corners as cards, then how the interface
    /// reads and moves, and how the window looks on the desktop.
    pub(super) fn appearance_groups(&self, cx: &App) -> Vec<Group> {
        vec![
            Group::new("settings-theme")
                .cards(Slot::Theme)
                .rows([Slot::Adaptive, Slot::CommunityThemes]),
            Group::new("settings-icons").cards(Slot::Icons),
            Group::new("settings-corners").cards(Slot::Corners),
            Group::new("settings-group-interface").rows([
                Slot::Scale,
                Slot::Font,
                Slot::RowSize,
                Slot::Motion,
                Slot::Pace,
                Slot::AccountIcon,
                Slot::Panels,
            ]),
            Group::new("settings-group-window").rows(
                [Slot::BackgroundImage, Slot::Opacity, Slot::Blur]
                    .into_iter()
                    .chain(self.glass_slots(cx))
                    .chain(Self::decoration_slots()),
            ),
        ]
    }

    /// The look the theme is drawn from now, with the tint the adaptive theme put on it.
    pub(super) fn look(&self, cx: &Context<Self>) -> Look {
        Look {
            tint: cx.theme().tint,
            tint_secondary: cx.theme().tint_secondary,
            ..self.settings.read(cx).look()
        }
    }

    pub(super) fn typeface_entries(&self) -> Vec<SharedString> {
        let asked = self.typefaces.query();
        let installed = self.installed.as_deref().unwrap_or_default();

        std::iter::once(SharedString::from(SYSTEM_FONT))
            .chain(installed.iter().cloned())
            .filter(|name| {
                let label = match name.as_ref() == SYSTEM_FONT {
                    true => t!("settings-typeface-system"),
                    false => name.clone(),
                };
                matches_query(name, &label, &asked)
            })
            .take(TYPEFACE_LIMIT)
            .collect()
    }

    /// The picker of the typeface, which searches the installed faces and draws each one it
    /// lists in its own face.
    fn typeface_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.settings.read(cx).font().to_owned();
        let bundled = chosen == SYSTEM_FONT;
        let current = match bundled {
            true => t!("settings-typeface-system"),
            false => SharedString::from(chosen.clone()),
        };

        let picking = self.popovers.shows(TYPEFACES);
        let asked = self.typefaces.query();
        let installed = self.installed.as_deref().unwrap_or_default();

        let mut entries = Vec::new();
        if picking {
            entries.push((
                SharedString::from(SYSTEM_FONT),
                t!("settings-typeface-system"),
            ));
            entries.extend(installed.iter().map(|name| (name.clone(), name.clone())));
            entries = entries
                .into_iter()
                .filter(|(id, label)| matches_query(id, label, &asked))
                .take(TYPEFACE_LIMIT)
                .collect();
        }

        let barren = picking && entries.is_empty();
        let count = entries.len();
        let cursor = self.typefaces.cursor(count);
        let submitted = entries
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();

        let mut items = Vec::new();
        let mut waiting = false;

        if picking {
            let scroll = self.typefaces.scroll(cx);
            let row = scroll
                .bounds_for_item(0)
                .map(|item| item.size.height)
                .filter(|height| *height > px(0.));
            let first = row.map_or(cursor, |row| {
                ((-scroll.offset().y) / row).floor().max(0.) as usize
            });
            let shown = row.map_or(TYPEFACE_GUESS, |row| {
                (self.typefaces.height() / row).ceil() as usize
            });
            let previewed = first.saturating_sub(TYPEFACE_LEAD)..first + shown + TYPEFACE_LEAD;

            let mut budget = TYPEFACE_BATCH;
            let mut faced = self.typeface_faced.borrow_mut();

            // forget the faces that scrolled out of view, so scrolling back spends
            // the per-frame budget on them again rather than facing them all at once
            faced.retain(|name| {
                entries
                    .iter()
                    .enumerate()
                    .any(|(place, (id, _))| id == name && previewed.contains(&place))
            });

            items = entries
                .into_iter()
                .enumerate()
                .map(|(place, (id, label))| {
                    let name = id.clone();
                    let preview = name.clone();
                    let wanted = name.as_ref() != SYSTEM_FONT && previewed.contains(&place);
                    let shows = match (wanted, faced.contains(&name)) {
                        (false, _) => false,
                        (true, true) => true,
                        (true, false) => match budget {
                            0 => {
                                waiting = true;
                                false
                            }
                            _ => {
                                budget -= 1;
                                faced.insert(name.clone());
                                true
                            }
                        },
                    };
                    MenuItem::new(id, label)
                        .highlighted(place == cursor)
                        .checked(chosen == name.as_ref())
                        .when(shows, |item| item.face(preview))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let name = name.to_string();
                            this.settings
                                .update(cx, |settings, cx| settings.set_font(name, cx));
                            this.popovers.close();
                            cx.notify();
                        }))
                })
                .collect::<Vec<_>>();
            drop(faced);
        }

        if waiting {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(16))
                    .await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
        }

        let picker = Picker::new(TYPEFACES, &self.popovers, current)
            .name(t!("settings-typeface"))
            .width(Picker::WIDE)
            .menu(self.typefaces.menu("typefaces-menu", Picker::WIDE))
            .items(items)
            .when(self.loading_fonts, |picker| {
                picker.item(
                    MenuItem::new("typeface-loading", t!("settings-typeface-loading")).disabled(),
                )
            })
            .when(barren && !self.loading_fonts, |picker| {
                picker
                    .item(MenuItem::new("typeface-empty", t!("settings-typeface-none")).disabled())
            });

        let keys = self.typefaces.controls(
            picker,
            count,
            move |this, place, _, cx| {
                let Some(name) = submitted.get(place) else {
                    return;
                };
                this.settings
                    .update(cx, |settings, cx| settings.set_font(name.to_string(), cx));
                this.popovers.close();
                cx.notify();
            },
            cx,
        );

        keys.into_any_element()
    }

    /// The blur as one row of chips: the window over the desktop, where the platform can blur
    /// it, the glass that takes that blur's place, where the platform can draw one, and the menus
    /// and floating controls over the app. The window's blur and glass need something to show
    /// through, so their chips are off and held while the window is opaque, unless the compositor
    /// can make the window see-through on its own.
    pub(super) fn blur_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let look = self.look(cx);
        let overrides = self.settings.read(cx).theme_overrides();
        let backed = self.settings.read(cx).background_image().is_some();
        let opaque = (!look.transparent || backed) && !ui::COMPOSITOR_OPACITY;
        let window = ui::WindowBlur::supported(cx).then(|| {
            let overrides = overrides.clone();
            Button::new("blur-window")
                .icon("icons/monitor.svg")
                .chip(
                    t!("settings-blur-window-short"),
                    Some(t!("settings-blur-window")),
                    look.blur_window && look.glass.is_none() && !opaque,
                    cx,
                )
                .disabled(opaque)
                .tooltip(match ui::COMPOSITOR_OPACITY {
                    true => "settings-blur-window-compositor-detail",
                    false => "settings-blur-window-detail",
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    // The glass stands in for the blur, so choosing the blur puts it away.
                    let blur_window = look.glass.is_some() || !look.blur_window;
                    this.settings.update(cx, |settings, cx| {
                        settings.set_blur_window(blur_window, cx);
                        settings.set_window_glass(false, cx);
                    });
                    Theme::set(
                        Look {
                            blur_window,
                            glass: None,
                            ..look
                        },
                        &overrides,
                        cx,
                    );
                    cx.notify();
                }))
        });
        let glass = ui::WINDOW_GLASS.then(|| {
            let overrides = overrides.clone();
            Button::new("window-glass")
                .icon("icons/sparkles.svg")
                .chip(
                    t!("settings-glass-short"),
                    Some(t!("settings-glass")),
                    look.glass.is_some() && !opaque,
                    cx,
                )
                .disabled(opaque)
                .tooltip("settings-glass-detail")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.update(cx, |settings, cx| {
                        settings.set_window_glass(look.glass.is_none(), cx);
                    });
                    Theme::set(this.look(cx), &overrides, cx);
                    cx.notify();
                }))
        });
        let interface = Button::new("blur")
            .icon("icons/blend.svg")
            .chip(
                t!("settings-blur-ui-short"),
                Some(t!("settings-blur")),
                look.blur,
                cx,
            )
            .tooltip("settings-blur-detail")
            .on_click(cx.listener(move |this, _, _, cx| {
                let blur = !look.blur;
                this.settings
                    .update(cx, |settings, cx| settings.set_blur(blur, cx));
                Theme::set(Look { blur, ..look }, &overrides, cx);
                cx.notify();
            }));

        Row::new(
            t!("settings-blur-title"),
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(window.into_iter().chain(glass).chain([interface])),
        )
        .into_any_element()
    }

    /// How large the whole interface draws, stepped by a tenth of the display's own scale.
    pub(super) fn scale_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let scale = self.settings.read(cx).interface_scale();
        let step = |delta: f32| {
            let wanted = (scale + delta).clamp(MIN_SCALE, MAX_SCALE);
            (wanted != scale).then_some(wanted)
        };

        let stepper = Stepper::new(
            Label::new(percent(scale))
                .steady([percent(MIN_SCALE), percent(MAX_SCALE)])
                .spoken("settings-scale-value"),
            [
                (
                    "scale-smaller",
                    t!("settings-scale-smaller"),
                    step(-SCALE_STEP),
                ),
                (
                    "scale-larger",
                    t!("settings-scale-larger"),
                    step(SCALE_STEP),
                ),
            ],
        )
        .group("settings-scale", t!("settings-scale"))
        .on_step(cx.listener(move |this, wanted: &f32, window, cx| {
            let scale = *wanted;
            this.settings
                .update(cx, |settings, cx| settings.set_interface_scale(scale, cx));
            window.set_zoom(this.settings.read(cx).interface_scale(), cx);
            cx.notify();
        }));

        Row::new(t!("settings-scale"), stepper).into_any_element()
    }

    /// The text in one row: the size's stepper, then the typeface's picker.
    pub(super) fn font_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let look = self.look(cx);
        let overrides = self.settings.read(cx).theme_overrides();
        let typeface = self.typeface_picker(cx);

        let step = |delta: f32| {
            let wanted = (look.font + delta).clamp(MIN_FONT, MAX_FONT);
            (wanted != look.font).then_some(wanted)
        };

        let size = Stepper::new(
            Label::new(font_px(look.font))
                .steady([font_px(MIN_FONT), font_px(MAX_FONT)])
                .spoken("settings-font-value"),
            [
                ("font-smaller", t!("settings-font-smaller"), step(-1.)),
                ("font-larger", t!("settings-font-larger"), step(1.)),
            ],
        )
        .group("settings-font-size", t!("settings-font"))
        .on_step(cx.listener(move |this, wanted: &f32, _, cx| {
            let font = *wanted;
            this.settings
                .update(cx, |settings, cx| settings.set_font_size(font, cx));
            Theme::set(Look { font, ..look }, &overrides, cx);
            cx.notify();
        }));
        let actions = div()
            .flex()
            .items_center()
            .gap_3()
            .child(size)
            .child(ui::Separator::vertical().h(theme.metrics.control_small * SEPARATOR))
            .child(typeface);

        Row::new(t!("settings-typeface"), actions).into_any_element()
    }

    /// One card per icon pack, its thumbnail drawn with five of the pack's own glyphs.
    pub(super) fn icon_cards(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let chosen = self.settings.read(cx).icons().to_owned();
        let current = icons::pack(&chosen).unwrap_or_else(icons::active);
        let packs = icons::packs().collect::<Vec<_>>();
        let count = packs.len();

        grid(count as u16, window, cx)
            .children(packs.into_iter().enumerate().map(|(place, pack)| {
                OptionCard::new(pack.id)
                    .choice(pack.title(), pack.id == current.id, place, count)
                    .thumb_height(theme.metrics.list_row * 1.1)
                    .thumb(centred(samples(pack, theme.foreground)))
                    .label(pack.title())
                    .selected(pack.id == current.id)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings
                            .update(cx, |settings, cx| settings.set_icons(pack.id, cx));
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }

    /// One card per corner rounding, its thumbnail the corner of a surface drawn at that radius.
    pub(super) fn corner_cards(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let look = self.look(cx);
        let overrides = self.settings.read(cx).theme_overrides();

        grid(Rounding::ALL.len() as u16, window, cx)
            .children(
                Rounding::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(place, rounding)| {
                        let overrides = overrides.clone();
                        OptionCard::new(rounding.id())
                            .choice(
                                rounding.label(),
                                look.rounding == rounding,
                                place,
                                Rounding::ALL.len(),
                            )
                            .thumb(corner(rounding, cx))
                            .label(rounding.label())
                            .selected(look.rounding == rounding)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.update(cx, |settings, cx| {
                                    settings.set_rounding(rounding.id(), cx);
                                });
                                Theme::set(Look { rounding, ..look }, &overrides, cx);
                                cx.notify();
                            }))
                    }),
            )
            .into_any_element()
    }

    /// The image behind the window: a button that picks one, and once there is one its file's
    /// name, a button that picks another and one that takes it away.
    pub(super) fn background_image_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let name = self
            .settings
            .read(cx)
            .background_image()
            .map(|path| match path.file_name() {
                Some(name) => SharedString::from(name.to_string_lossy().into_owned()),
                None => SharedString::from(path.to_string_lossy().into_owned()),
            });
        let label = match name {
            Some(_) => t!("settings-background-image-change"),
            None => t!("settings-background-image-choose"),
        };
        let choose = Button::new("background-image-choose")
            .label(label)
            .small()
            .secondary()
            .on_click(cx.listener(|this, _, window, cx| this.choose_background_image(window, cx)));

        let control = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .when_some(name, |this, name| {
                this.child(
                    Label::new(name)
                        .spoken("settings-background-image-name")
                        .min_w_0()
                        .max_w(theme.metrics.cover)
                        .truncate()
                        .text_color(theme.muted_foreground),
                )
                .child(
                    Button::new("background-image-remove")
                        .ghost()
                        .small()
                        .icon("icons/x.svg")
                        .tint(theme.muted_foreground)
                        .tooltip("settings-background-image-remove")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.background_task = None;
                            this.set_background_image(None, cx);
                        })),
                )
            })
            .child(choose);

        Row::new(t!("settings-background-image"), control).into_any_element()
    }

    /// Asks for an image file and lays it behind the window once it decodes. A file that does
    /// not decode is refused with a toast and leaves the current background as it was.
    fn choose_background_image(&mut self, window: &Window, cx: &mut Context<Self>) {
        let room = crate::chrome::wallpaper::room(window, cx);
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        self.background_task = Some(cx.spawn(async move |this, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Err(error)) => {
                    log::warn!("settings: cannot open the file dialog: {error:#}");
                    cx.update(|cx| Toasts::show(Outcome::Failed, "toast-file-dialog-failed", cx));
                    None
                }
                _ => None,
            };
            let Some(path) = path else {
                return;
            };
            let decoded = cx
                .update(|cx| crate::chrome::wallpaper::decode_pick(path.clone(), room, cx))
                .await;
            this.update(cx, |this, cx| match decoded {
                Ok(image) => {
                    crate::chrome::wallpaper::hand_over(path.clone(), image, cx);
                    this.set_background_image(Some(path), cx);
                }
                Err(error) => {
                    log::warn!(
                        "settings: cannot show {} behind the window: {error}",
                        path.display()
                    );
                    Toasts::show(Outcome::Failed, "toast-background-image-failed", cx);
                }
            })
            .ok();
        }));
    }

    /// Stores the background image and draws the theme again, since the window is thinned over
    /// an image by the image's own transparency.
    fn set_background_image(&mut self, image: Option<PathBuf>, cx: &mut Context<Self>) {
        let overrides = self.settings.update(cx, |settings, cx| {
            settings.set_background_image(image, cx);
            settings.theme_overrides()
        });
        Theme::set(self.look(cx), &overrides, cx);
        cx.notify();
    }

    pub(super) fn opacity_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let look = self.look(cx);
        let overrides = self.settings.read(cx).theme_overrides();
        let transparency = match look.transparent {
            true => look.transparency,
            false => 0.,
        };
        let value = 1. - transparency / MAX_TRANSPARENCY;
        let percent = ((1. - transparency) * 100.).round() as i64;

        let control = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("settings-opacity-slider")
                    .role(Role::Group)
                    .aria_label(t!("settings-opacity"))
                    .w(theme.metrics.cover)
                    .child(
                        Scrubber::new(&self.opacity, value)
                            .name(t!("settings-opacity"))
                            .value(t!("unit-percent", value = percent))
                            .colors(theme.progress_bar, theme.muted, theme.foreground)
                            .on_move(cx.listener(move |this, fraction: &f32, _, cx| {
                                let transparency = (1. - *fraction) * MAX_TRANSPARENCY;
                                let transparent = transparency > 0.;
                                this.settings.update(cx, |settings, cx| {
                                    settings.set_transparent(transparent, cx);
                                    settings.set_transparency(transparency, cx);
                                });
                                Theme::set(
                                    Look {
                                        transparent,
                                        transparency,
                                        ..look
                                    },
                                    &overrides,
                                    cx,
                                );
                            })),
                    ),
            )
            .child(
                Label::new(t!("unit-percent", value = percent))
                    .spoken("settings-opacity-value")
                    .flex_none()
                    .w(theme.metrics.control * 1.5)
                    .whitespace_nowrap()
                    .text_right(),
            );

        Row::new(t!("settings-opacity"), control).into_any_element()
    }

    /// The dials of the glass, listed only while it is behind the window.
    fn glass_slots(&self, cx: &App) -> impl Iterator<Item = Slot> + use<> {
        let look = self.settings.read(cx).look();
        let backed = self.settings.read(cx).background_image().is_some();
        let shown = look.glass.is_some() && look.transparent && !backed;
        GlassDial::ALL
            .into_iter()
            .filter(move |_| shown)
            .map(Slot::Glass)
    }

    pub(super) fn glass_row(&self, dial: GlassDial, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let overrides = self.settings.read(cx).theme_overrides();
        let (name, _) = dial_text(dial);
        let value = dial.read(self.settings.read(cx).glass_look()) / MAX_GLASS;

        let control = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id(("settings-glass-slider", dial as usize))
                    .role(Role::Group)
                    .aria_label(name.clone())
                    .w(theme.metrics.cover)
                    .child(
                        Scrubber::new(&self.glass[dial as usize], value)
                            .name(name.clone())
                            .value(percent(value))
                            .colors(theme.progress_bar, theme.muted, theme.foreground)
                            .on_move(cx.listener(move |this, fraction: &f32, _, cx| {
                                this.settings.update(cx, |settings, cx| {
                                    settings.set_glass_dial(dial, *fraction * MAX_GLASS, cx);
                                });
                                Theme::set(this.look(cx), &overrides, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                Label::new(percent(value))
                    .spoken(("settings-glass-value", dial as usize))
                    .flex_none()
                    .w(theme.metrics.control * 1.5)
                    .whitespace_nowrap()
                    .text_right(),
            );

        Row::new(name, control).into_any_element()
    }

    pub(super) fn community_themes_row(&self, cx: &mut Context<Self>) -> AnyElement {
        Button::new("community-themes")
            .label(t!("settings-theme-explore"))
            .outward(cx)
            .on_click(|_, _, cx| cx.open_url(COMMUNITY_THEMES))
            .into_any_element()
    }

    pub(super) fn adaptive_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let (on, neutral) = {
            let settings = self.settings.read(cx);
            let theme = settings.theme();
            (
                settings.adaptive_theme(),
                [ThemeKind::System, ThemeKind::Dark, ThemeKind::Light]
                    .into_iter()
                    .any(|kind| kind.id() == theme),
            )
        };
        let look = self.look(cx);

        Row::switch(
            t!("settings-adaptive"),
            Switch::new("adaptive-theme", on).on_click(cx.listener(move |this, _, _, cx| {
                let adaptive = !on;
                let reset = adaptive && !neutral;
                let kind = match reset {
                    true => ThemeKind::Dark,
                    false => look.kind,
                };
                let overrides = this.settings.update(cx, |settings, cx| {
                    settings.set_adaptive_theme(adaptive, cx);
                    if reset {
                        settings.set_theme(kind.id(), cx);
                    }
                    settings.theme_overrides()
                });
                if reset {
                    Theme::fade(Look { kind, ..look }, &overrides, cx);
                }
            })),
        )
        .into_any_element()
    }

    /// The rows about the window's own frame, which differ by platform.
    fn decoration_slots() -> Vec<Slot> {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let slots = vec![Slot::ServerSideDecorations, Slot::Side];
        #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "macos")))]
        let slots = vec![Slot::Decorations, Slot::Side];
        #[cfg(target_os = "macos")]
        let slots = vec![Slot::Decorations];
        slots
    }

    /// How tall table rows stand, one of three heights.
    pub(super) fn row_size_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let look = self.look(cx);
        let overrides = self.settings.read(cx).theme_overrides();

        let choices = ui::TabBar::segmented(
            ROW_SIZE,
            RowSize::ALL.map(|rows| (rows, rows.label())),
            look.rows,
            cx.listener(move |this, rows: &RowSize, _, cx| {
                let rows = *rows;
                this.settings
                    .update(cx, |settings, cx| settings.set_row_size(rows, cx));
                Theme::set(Look { rows, ..look }, &overrides, cx);
                cx.notify();
            }),
        )
        .flex_none();

        Row::tabs(t!("settings-row-size"), choices).into_any_element()
    }

    /// What the account button in the title bar shows, as one segmented control.
    pub(super) fn account_icon_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.settings.read(cx).account_icon();
        let choices = ui::TabBar::segmented(
            "account-icon",
            AccountIcon::ALL.map(|icon| (icon, i18n::lookup(icon.key(), None))),
            chosen,
            cx.listener(|this, icon: &AccountIcon, _, cx| {
                let icon = *icon;
                this.settings
                    .update(cx, |settings, cx| settings.set_account_icon(icon, cx));
            }),
        )
        .flex_none();
        Row::new(
            t!("settings-account-icon"),
            choices.name(t!("settings-account-icon")).into_any_element(),
        )
        .detail(t!("settings-account-icon-detail"))
        .into_any_element()
    }

    /// The way into the customize page, where the bars are arranged.
    pub(super) fn panels_row(&self, cx: &mut Context<Self>) -> AnyElement {
        Button::new("customize-panels")
            .label(t!("panels-customize"))
            .drill(cx)
            .on_click(|_, _, cx| navigate(Destination::Customize, cx))
            .into_any_element()
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(super) fn server_side_decorations_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let enabled = self.settings.read(cx).server_side_decorations();

        Row::switch(
            t!("settings-server-side-decorations"),
            Switch::new("server-side-decorations", enabled).on_click(cx.listener(
                move |this, _, window, cx| {
                    let decorations = this.settings.update(cx, |settings, cx| {
                        settings.set_server_side_decorations(!enabled, cx);
                        settings.window_decorations()
                    });
                    window.request_decorations(decorations);
                },
            )),
        )
        .into_any_element()
    }

    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    pub(super) fn decorations_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.settings.read(cx).window_controls();

        Row::switch(
            t!("settings-window-controls"),
            Switch::new("window-controls", on).on_click(cx.listener(move |this, _, _, cx| {
                this.settings
                    .update(cx, |settings, cx| settings.set_window_controls(!on, cx));
            })),
        )
        .into_any_element()
    }

    /// Whether Sonora draws the window's controls itself, which the side only shapes while it
    /// does. On Linux and FreeBSD it reads the decorations the window got, as the title bar does,
    /// since a compositor may answer a request for server-side ones with the client's own.
    #[cfg(not(target_os = "macos"))]
    fn own_controls(&self, window: &Window, cx: &App) -> bool {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let shown = {
            let _ = cx;
            matches!(
                window.window_decorations(),
                gpui::Decorations::Client { .. }
            )
        };
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let shown = {
            let _ = window;
            self.settings.read(cx).window_controls()
        };
        shown
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn side_row(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let left = self.settings.read(cx).controls_on_left();
        let shown = self.own_controls(window, cx);

        let sides = ui::TabBar::segmented(
            "controls-side",
            [(true, t!("common-left")), (false, t!("common-right"))],
            left,
            cx.listener(move |this, left: &bool, _, cx| {
                if !shown {
                    return;
                }
                let left = *left;
                this.settings
                    .update(cx, |settings, cx| settings.set_controls_on_left(left, cx));
            }),
        )
        .flex_none()
        .when(!shown, |bar| bar.opacity(0.4));

        super::Row::tabs(t!("settings-controls-side"), sides)
            .disabled(!shown)
            .into_any_element()
    }

    pub(super) fn motion_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.settings.read(cx).stillness();

        let choices = ui::TabBar::segmented(
            "motion",
            Stillness::ALL.map(|choice| (choice, choice.label())),
            current,
            cx.listener(|this, choice: &Stillness, _, cx| {
                let choice = *choice;
                this.settings
                    .update(cx, |settings, cx| settings.set_stillness(choice, cx));
                cx.notify();
            }),
        )
        .flex_none();

        Row::tabs(t!("settings-motion"), choices).into_any_element()
    }

    pub(super) fn pace_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.settings.read(cx).pace();

        let choices = ui::TabBar::segmented(
            "pace",
            Pace::ALL.map(|choice| (choice, choice.label())),
            current,
            cx.listener(|this, choice: &Pace, _, cx| {
                let choice = *choice;
                this.settings
                    .update(cx, |settings, cx| settings.set_pace(choice, cx));
                cx.notify();
            }),
        )
        .flex_none();

        Row::tabs(t!("settings-pace"), choices).into_any_element()
    }
}

/// Five glyphs drawn from `pack`, the way its card shows it.
fn samples(pack: &'static icons::Pack, tint: Hsla) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .children(icons::SAMPLES.iter().map(|name| {
            svg()
                .path(icons::shown(pack, name))
                .size(SAMPLE)
                .flex_none()
                .text_color(tint)
        }))
}

pub(super) fn usable_fonts(text_system: std::sync::Arc<gpui::TextSystem>) -> Vec<SharedString> {
    let mut names = text_system.all_font_names();
    names.sort_unstable();
    names.dedup();

    names
        .into_iter()
        .filter(|name| !name.starts_with('.') && name != crate::root::HANGUL_FONT)
        .map(SharedString::from)
        .collect()
}

/// The top left corner of a surface drawn at `rounding`'s radius, the rest of it cut off by
/// the thumbnail.
fn corner(rounding: Rounding, cx: &App) -> Div {
    let theme = cx.theme();

    div().size_full().relative().child(
        div()
            .absolute()
            .top(relative(0.3))
            .left(relative(0.25))
            .w_full()
            .h_full()
            .smooth(rounding.radius())
            .border_2()
            .border_color(theme.muted_foreground)
            .bg(theme.secondary),
    )
}

/// `content` in the middle of a thumbnail.
fn centred(content: impl IntoElement) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(content)
}

/// What a dial of the glass is called and what it does.
pub(super) fn dial_text(dial: GlassDial) -> (SharedString, SharedString) {
    match dial {
        GlassDial::Frost => (
            t!("settings-glass-frost"),
            t!("settings-glass-frost-detail"),
        ),
        GlassDial::Tint => (t!("settings-glass-tint"), t!("settings-glass-tint-detail")),
        GlassDial::Refraction => (
            t!("settings-glass-refraction"),
            t!("settings-glass-refraction-detail"),
        ),
        GlassDial::Saturation => (
            t!("settings-glass-saturation"),
            t!("settings-glass-saturation-detail"),
        ),
    }
}

/// A share of one, such as an interface scale, as the percent its control shows.
fn percent(scale: f32) -> SharedString {
    t!("unit-percent", value = (scale * 100.).round() as i64)
}

/// A font size as the pixels its stepper shows.
fn font_px(font: f32) -> SharedString {
    t!("unit-px", value = font.round() as i64)
}
