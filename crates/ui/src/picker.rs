use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Hsla, Pixels, SharedString, StyleRefinement, Window, px};

use crate::button::{Button, Scale};
use crate::menu::{Menu, MenuItem, TRIGGER_GAP};
use crate::popover::{Open, Popover, Popovers};
use crate::scrollbar::Scrollbar;
use crate::theme::ActiveTheme as _;

enum Face {
    Label(SharedString),
    Plain(SharedString),
    Icon(&'static str),
    Picture(AnyElement),
    Button(Box<Button>),
}

#[derive(IntoElement)]
pub struct Picker {
    style: StyleRefinement,
    key: &'static str,
    group: Popovers,
    face: Face,
    /// What a screen reader calls the trigger, read before the current choice.
    name: Option<SharedString>,
    /// A small element drawn before the current choice on the trigger.
    leading: Option<AnyElement>,
    tooltip: Option<&'static str>,
    above: bool,
    tint: Option<Hsla>,
    /// The colour of the status dot over the trigger's icon, `None` for no dot.
    status: Option<Hsla>,
    /// How far the trigger's icon is turned, in turns.
    turn: f32,
    selected: bool,
    scale: Scale,
    /// Draws a labelled trigger without its fill, like the icon buttons around it.
    ghost: bool,
    /// Whether the trigger takes the quieter fill, see [`Button::quiet`].
    quiet: bool,
    /// Whether an icon trigger is filled, see [`Picker::filled`].
    filled: bool,
    /// Whether an icon trigger keeps its padding's room, see [`Button::barred`].
    barred: bool,
    width: Pixels,
    /// Lets the menu grow past `width` to fit its widest row, so `width` is only its floor.
    fit: bool,
    left: bool,
    sticky: bool,
    disabled: bool,
    items: Vec<MenuItem>,
    menu: Option<Menu>,
    hold_items: Vec<MenuItem>,
    /// How tall the menu grows before it scrolls, as far as the window allows when `None`.
    scroll_after: Option<Pixels>,
    on_open: Option<Open>,
}

impl Picker {
    pub const NARROW: Pixels = px(170.);
    pub const REGULAR: Pixels = px(190.);
    pub const WIDE: Pixels = px(260.);

    pub fn new(key: &'static str, group: &Popovers, current: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            key,
            group: group.clone(),
            face: Face::Label(current.into()),
            name: None,
            leading: None,
            tooltip: None,
            above: false,
            tint: None,
            status: None,
            turn: 0.,
            selected: false,
            scale: Scale::Small,
            ghost: false,
            quiet: false,
            filled: false,
            barred: false,
            width: Self::REGULAR,
            fit: false,
            left: false,
            sticky: false,
            disabled: false,
            items: Vec::new(),
            menu: None,
            hold_items: Vec::new(),
            scroll_after: None,
            on_open: None,
        }
    }

    pub fn icon(key: &'static str, group: &Popovers, icon: &'static str) -> Self {
        Self {
            face: Face::Icon(icon),
            ..Self::new(key, group, "")
        }
    }

    /// An icon trigger that draws `picture` where the icon would be, such as an avatar.
    pub fn picture(key: &'static str, group: &Popovers, picture: impl IntoElement) -> Self {
        Self {
            face: Face::Picture(picture.into_any_element()),
            ..Self::new(key, group, "")
        }
    }

    /// A labelled trigger without the chevron, for a popover that holds a control rather than a
    /// list of choices.
    pub fn plain(key: &'static str, group: &Popovers, label: impl Into<SharedString>) -> Self {
        Self {
            face: Face::Plain(label.into()),
            ..Self::new(key, group, "")
        }
    }

    /// Opens from `button`, drawn as given at its own size, for a trigger that has to match the
    /// buttons around it.
    pub fn button(key: &'static str, group: &Popovers, button: Button) -> Self {
        Self {
            face: Face::Button(Box::new(button)),
            ..Self::new(key, group, "")
        }
    }

    /// Names the trigger for screen readers after the setting it changes, so the current choice
    /// is read as its description rather than as its name.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Draws `leading` before the current choice on the trigger, as the menu's items may draw
    /// one before theirs.
    pub fn leading(mut self, leading: impl IntoElement) -> Self {
        self.leading = Some(leading.into_any_element());
        self
    }

    pub fn tooltip(mut self, key: &'static str) -> Self {
        self.tooltip = Some(key);
        self
    }

    pub fn tooltip_above(mut self, key: &'static str) -> Self {
        self.tooltip = Some(key);
        self.above = true;
        self
    }

    pub fn tint(mut self, tint: Hsla) -> Self {
        self.tint = Some(tint);
        self
    }

    /// Marks the trigger with a dot of `color` over its icon's top left corner.
    pub fn status(mut self, color: Hsla) -> Self {
        self.status = Some(color);
        self
    }

    /// Rotates the trigger's icon by `turn` of a full turn, for an owner that animates it with
    /// `Spin`.
    pub fn turned(mut self, turn: f32) -> Self {
        self.turn = turn;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Drops the fill of a labelled trigger, for one that sits among ghost buttons.
    pub fn ghost(mut self) -> Self {
        self.ghost = true;
        self
    }

    /// Quiets the fill of a trigger that spans its row, see [`Button::quiet`].
    pub fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    /// Makes the trigger as tall as a regular button.
    pub fn large(mut self) -> Self {
        self.scale = Scale::Regular;
        self
    }

    /// Makes the trigger an icon of a bar, see [`Button::barred`].
    pub fn barred(mut self) -> Self {
        self.barred = true;
        self
    }

    /// Fills an icon trigger, for one that stands among filled buttons.
    pub fn filled(mut self) -> Self {
        self.filled = true;
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    /// Sizes the menu to its widest row, never narrower than the picker's width.
    pub fn fit(mut self) -> Self {
        self.fit = true;
        self
    }

    pub fn left(mut self) -> Self {
        self.left = true;
        self
    }

    pub fn sticky(mut self) -> Self {
        self.sticky = true;
        self
    }

    /// Holds the trigger still, so the menu cannot open, as while an earlier choice is applied.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.items.push(item);
        self
    }

    pub fn items(mut self, items: impl IntoIterator<Item = MenuItem>) -> Self {
        self.items.extend(items);
        self
    }

    /// Runs `handler` when a click or a long press opens the menu, as for reading afresh what it
    /// lists.
    pub fn on_open(mut self, handler: impl Fn(&(), &mut Window, &mut App) + 'static) -> Self {
        self.on_open = Some(Rc::new(handler));
        self
    }

    pub fn menu(mut self, menu: Menu) -> Self {
        self.menu = Some(menu);
        self
    }

    /// Shows these choices instead of the menu while a long press holds it open.
    pub fn hold_items(mut self, items: impl IntoIterator<Item = MenuItem>) -> Self {
        self.hold_items.extend(items);
        self
    }

    /// Caps the menu at `height` even where the window has room for more. The menu scrolls what
    /// does not fit either way. Ignored when a whole `menu` is given, which brings its own.
    pub fn scroll_after(mut self, height: Pixels) -> Self {
        self.scroll_after = Some(height);
        self
    }
}

impl Styled for Picker {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Picker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            style,
            key,
            group,
            face,
            name,
            leading,
            tooltip,
            above,
            tint,
            status,
            turn,
            selected,
            scale,
            ghost,
            quiet,
            filled,
            barred,
            width,
            fit,
            left,
            sticky,
            disabled,
            items,
            menu,
            hold_items,
            scroll_after,
            on_open,
        } = self;

        let theme = *cx.theme();
        let drop = scale.height(&theme.metrics) + TRIGGER_GAP;

        let given = matches!(face, Face::Button(_));
        let button = match face {
            Face::Button(button) => *button,
            Face::Label(current) => Button::new(SharedString::from(format!("{key}-picker")))
                .label(current)
                .trailing("icons/chevron-down.svg")
                .secondary(),
            Face::Plain(label) => Button::new(SharedString::from(format!("{key}-picker")))
                .label(label)
                .secondary(),
            Face::Icon(icon) => Button::new(SharedString::from(format!("{key}-picker")))
                .icon(icon)
                .ghost(),
            Face::Picture(picture) => Button::new(SharedString::from(format!("{key}-picker")))
                .leading(picture)
                .ghost(),
        };
        let button = button
            .when(!given, |button| button.scaled(scale))
            .when(barred, Button::barred)
            .when(filled, Button::secondary)
            .when(ghost, Button::ghost)
            .when(quiet, Button::quiet)
            .when_some(name.clone(), Button::name)
            .when_some(leading, Button::leading)
            .when_some(tooltip, |button, key| match above {
                true => button.tooltip_above(key),
                false => button.tooltip(key),
            })
            .when_some(tint, Button::tint)
            .when_some(status, Button::status)
            .turned(turn)
            .disabled(disabled);

        // A long list stops at the window's edge rather than past it.
        let view = window.current_view();
        let scrolling_menu = |id: String, window: &mut Window, cx: &mut App| {
            let scrollbar =
                window.use_keyed_state(SharedString::from(format!("{id}-scroll")), cx, |_, _| {
                    Scrollbar::inset().watching(view)
                });
            Menu::new(SharedString::from(id))
                .map(|menu| match fit {
                    true => menu.min_w(width),
                    false => menu.w(width),
                })
                .scrollbar(scrollbar)
                .when_some(scroll_after, |menu, height| menu.max_h(height))
        };
        let menu = menu.unwrap_or_else(|| scrolling_menu(format!("{key}-menu"), window, cx));
        let place_menu = |menu: Menu| {
            menu.top(drop)
                .when_some(name.clone(), Menu::name)
                .when_else(left, |menu| menu.left_0(), |menu| menu.right_0())
        };
        let hold_menu = (!hold_items.is_empty()).then(|| {
            place_menu(scrolling_menu(format!("{key}-hold-menu"), window, cx).items(hold_items))
        });

        let mut popover = Popover::new(key, group)
            .button(button)
            .selected(selected)
            .disabled(disabled)
            .menu(place_menu(menu.items(items)))
            .when_some(hold_menu, Popover::hold_menu)
            .when(!sticky, Popover::commands)
            .when_some(on_open, |popover, on_open| {
                popover.on_open(move |_, window, cx| on_open(&(), window, cx))
            });
        *popover.style() = style;
        popover
    }
}
