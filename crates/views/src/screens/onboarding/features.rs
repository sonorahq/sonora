//! The features the last page of the setup names.

use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, Pixels, Window, div};
use i18n::t;
use state::Sonora;
use ui::{ActiveTheme as _, Kbd, Smooth as _};

use super::Step;
use super::words::{Voice, Words, quiet};

/// The corners of the light behind the shown feature, in the corners the theme gives a button.
const CORNER: f32 = 2.;
/// How strong that light is.
const LIT: f32 = 0.07;

type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The features one under the other, with a light behind the one whose picture shows. Their words
/// fill no more than `width`, and the light reaches past them.
#[derive(IntoElement)]
pub(super) struct Features {
    shown: usize,
    width: Pixels,
    pick: Option<Pick>,
}

impl Features {
    pub(super) fn new(shown: usize, width: Pixels) -> Self {
        Self {
            shown,
            width,
            pick: None,
        }
    }

    /// Runs with the number of the feature the listener wants to see.
    pub(super) fn on_pick(
        mut self,
        handler: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.pick = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Features {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let reach = theme.metrics.pad * 2.;
        let settings = Sonora::global(cx).settings.read(cx);
        let search = input::shown("toggle-powerbar", settings.keybinds()).map(|keys| {
            let keys = Kbd::spelled(&keys).to_string();
            t!("onboarding-search-detail", keys = keys)
        });
        let features = [
            (t!("onboarding-search-title"), search),
            (
                t!("onboarding-mini-title"),
                Some(t!("onboarding-mini-detail")),
            ),
            (
                t!("onboarding-themes-title"),
                Some(t!("onboarding-themes-detail")),
            ),
        ];
        let rows = features
            .into_iter()
            .enumerate()
            .map(|(index, (title, detail))| {
                let shown = index == self.shown;
                div()
                    .id(("onboarding-feature", index))
                    .role(Role::Tab)
                    .aria_label(title.clone())
                    .aria_selected(shown)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px(reach)
                    .py(reach * 0.75)
                    .smooth(theme.radius * CORNER)
                    .cursor_pointer()
                    .when(shown, |this| this.bg(theme.foreground.opacity(LIT)))
                    .when_some(self.pick.clone(), |this, pick| {
                        this.on_click(move |_, window, cx| pick(index, window, cx))
                    })
                    .child(Words::new(title, Voice::Name, self.width))
                    .children(detail.map(|detail| {
                        div().text_color(quiet(cx)).child(Words::new(
                            detail,
                            Voice::Note,
                            self.width,
                        ))
                    }))
            });
        div()
            .id("onboarding-features")
            .role(Role::TabList)
            .aria_label(Step::More.title())
            .mx(-reach)
            .flex()
            .flex_col()
            .gap_1()
            .children(rows)
    }
}
