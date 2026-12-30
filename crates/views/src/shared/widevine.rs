//! The two questions before Google's Widevine module is installed: whether to download it,
//! then whether its terms are accepted. Both are `state::Drm`'s to ask; this only draws them.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, Context, Entity, Render, Window, div};
use i18n::t;
use state::{CdmState, Drm, Sonora};
use ui::{ActiveTheme as _, Button, Label, Modal, ModalFocus, Smooth as _, Text};

use crate::shared::overlay::Overlay;

pub(crate) struct WidevinePrompt {
    drm: Entity<Drm>,
    focus: ModalFocus,
}

impl WidevinePrompt {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let drm = Sonora::global(cx).drm.clone();
        cx.observe(&drm, |_, _, cx| cx.notify()).detach();
        Self {
            drm,
            focus: ModalFocus::new(cx),
        }
    }

    fn decline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.release(window, cx);
        self.drm.update(cx, |drm, cx| drm.dismiss(cx));
    }

    fn proceed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.drm.read(cx).state() {
            CdmState::Wanted => self.drm.update(cx, |drm, cx| drm.download(cx)),
            CdmState::Offered(_) => {
                self.focus.release(window, cx);
                self.drm.update(cx, |drm, cx| drm.accept(cx));
            }
            _ => {}
        }
    }
}

impl Overlay for WidevinePrompt {
    fn open(&self, _: &Window, cx: &App) -> bool {
        matches!(
            self.drm.read(cx).state(),
            CdmState::Wanted | CdmState::Offering | CdmState::Offered(_) | CdmState::Installing
        )
    }
}

impl Render for WidevinePrompt {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.drm.read(cx).state().clone();
        let open = matches!(
            state,
            CdmState::Wanted | CdmState::Offering | CdmState::Offered(_) | CdmState::Installing
        );
        if !open {
            self.focus.leave(window, cx);
            return div().into_any_element();
        }
        self.focus.enter(window, cx);

        let theme = *cx.theme();
        let small = theme.text(Text::Small);
        let wanted = match self.drm.read(cx).replacing() {
            true => t!("widevine-prompt-replace"),
            false => t!("widevine-prompt-wanted"),
        };
        let (detail, note, license, action) = match &state {
            CdmState::Wanted => (wanted, None, None, true),
            CdmState::Offering => (wanted, Some(t!("settings-downloading")), None, false),
            CdmState::Offered(terms) => (
                t!("widevine-prompt-terms", version = terms.version.as_str()),
                None,
                Some(terms.license.clone()),
                true,
            ),
            _ => (
                t!("widevine-prompt-terms", version = ""),
                Some(t!("settings-installing")),
                None,
                false,
            ),
        };
        let accepting = matches!(state, CdmState::Offered(_));
        let proceed = match accepting {
            true => t!("widevine-prompt-accept"),
            false => t!("widevine-prompt-download"),
        };
        let decline = match accepting {
            true => t!("widevine-prompt-decline"),
            false => t!("common-not-now"),
        };

        Modal::new("widevine-prompt", t!("settings-widevine"))
            .focus(self.focus.handle())
            .detail(detail)
            .when_some(license, |modal, license| {
                modal.child(
                    div()
                        .id("widevine-license")
                        .role(Role::Paragraph)
                        .aria_label(license.clone())
                        .p(theme.metrics.pad)
                        .smooth(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.secondary)
                        .text_size(small)
                        .text_color(theme.muted_foreground)
                        .child(license),
                )
            })
            .when_some(note, |modal, note| {
                modal.child(
                    Label::new(note)
                        .status("widevine-note")
                        .text_size(small)
                        .text_color(theme.muted_foreground),
                )
            })
            .action(
                Button::new("decline-widevine")
                    .ghost()
                    .label(decline)
                    .on_click(cx.listener(|this, _, window, cx| this.decline(window, cx))),
            )
            .action(
                Button::new("proceed-widevine")
                    .primary()
                    .label(proceed)
                    .disabled(!action)
                    .on_click(cx.listener(|this, _, window, cx| this.proceed(window, cx))),
            )
            .on_dismiss(cx.listener(|this, _, window, cx| this.decline(window, cx)))
            .on_submit(cx.listener(|this, _, window, cx| this.proceed(window, cx)))
            .into_any_element()
    }
}
