use gpui::{App, ClipboardItem, ClipboardKind, Global};

/// Notifies the app before a new explicit standard clipboard copy, without carrying its text.
/// A standalone UI has no observer and copies normally.
pub struct ClipboardCopy(fn(&mut App));

impl Global for ClipboardCopy {}

impl ClipboardCopy {
    /// Installs the observer for this app.
    pub fn observe(before: fn(&mut App), cx: &mut App) {
        cx.set_global(Self(before));
    }

    /// Copies new text after notifying the app to discard any earlier asynchronous copy.
    pub fn write(text: String, cx: &mut App) {
        if let Some(before) = cx.try_global::<Self>().map(|observer| observer.0) {
            before(cx);
        }
        cx.write_clipboard(ClipboardKind::Standard, ClipboardItem::new_string(text));
    }
}
