use gpui::prelude::*;
use gpui::{App, SharedString, div};
use ui::ActiveTheme as _;
use ui::{Button, Emphasis, Emphasized as _, Label, Text};

use crate::shared::copy_text;

/// The code a device sign-in asks the listener to type on the provider's site, centred in
/// whatever holds it, with a button that copies it and says so in a toast. The login screen
/// and the settings dialog both show it.
pub(crate) fn device_code(code: String, cx: &App) -> impl IntoElement {
    let theme = *cx.theme();
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .w_full()
        .child(
            Label::new(SharedString::from(code.clone()))
                .spoken("device-code")
                .text_size(theme.text(Text::Title))
                .emphasis(Emphasis::Figures),
        )
        .child(
            Button::new("copy-code")
                .icon("icons/copy.svg")
                .tooltip("common-copy")
                .ghost()
                .small()
                .on_click(move |_, _, cx| copy_text(code.clone(), "toast-code-copied", cx)),
        )
}
