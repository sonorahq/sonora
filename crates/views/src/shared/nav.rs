use gpui::prelude::*;
use gpui::{ElementId, Hsla};
use router::NavEntry;
use ui::Button;

/// A navigation row as the sidebars draw it: a ghost button with its label at the start, in
/// `tint`, that takes `accent` while hovered or pressed and lets it fade once the pointer
/// leaves. The caller adds the icon and lights the row it considers current with
/// `.lit(true, accent)`.
pub(crate) fn nav_row(
    id: impl Into<ElementId>,
    key: &'static str,
    tint: Hsla,
    accent: Hsla,
) -> Button {
    Button::new(id)
        .ghost()
        .row()
        .label(i18n::lookup(key, None))
        .tint(tint)
        .gap_2p5()
        .justify_start()
        .lit(false, accent)
        .active(move |style| style.bg(accent))
}

/// A navigation row reduced to its icon, named by a tooltip beside it.
pub(crate) fn nav_icon(
    id: impl Into<ElementId>,
    key: &'static str,
    icon: &'static str,
    tint: Hsla,
    accent: Hsla,
) -> Button {
    Button::new(id)
        .ghost()
        .row()
        .icon(icon)
        .tooltip_trailing(key)
        .tint(tint)
        // Its fill hugs the icon rather than spanning the rail.
        .self_center()
        .lit(false, accent)
        .active(move |style| style.bg(accent))
}

/// Whether the app offers `entry` at all. New Releases exists only while the provider can list
/// the releases of followed artists, and New only while it has a page of what is new, so the
/// sidebar and the settings never name them otherwise.
pub(crate) fn entry_offered(entry: NavEntry, cx: &gpui::App) -> bool {
    match entry {
        NavEntry::New => {
            let session = state::Sonora::global(cx).session.read(cx);
            session
                .features_of(state::Shelf::Streaming)
                .has::<dyn music::features::EditorsPicks>()
                && !session.local_only()
        }
        NavEntry::Releases => {
            let session = state::Sonora::global(cx).session.read(cx);
            session
                .features_of(state::Shelf::Streaming)
                .has::<dyn music::features::NewReleases>()
                && !session.local_only()
        }
        _ => true,
    }
}

/// Whether there is any radio station to play, which brings Radio into the sidebar.
pub(crate) fn any_stations(cx: &gpui::App) -> bool {
    state::Sonora::global(cx).radio_stations.read(cx).any()
}
