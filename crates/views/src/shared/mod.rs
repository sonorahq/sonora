pub(crate) mod about;
pub(crate) mod account;
pub(crate) mod adaptive;
pub(crate) mod ahead;
pub(crate) mod album_grid;
pub(crate) mod ambient;
pub(crate) mod animation;
pub(crate) mod artist_links;
pub(crate) mod banner;
pub(crate) mod blend;
pub(crate) mod cards;
pub(crate) mod cells;
pub(crate) mod confirm;
pub(crate) mod countdown;
pub(crate) mod cover_viewer;
pub(crate) mod description;
pub(crate) mod device_code;
pub(crate) mod device_menu;
pub(crate) mod equalizer;
pub(crate) mod format;
pub(crate) mod hero;
pub(crate) mod hits;
pub(crate) mod likers;
pub(crate) mod local;
pub(crate) mod marks;
pub(crate) mod menus;
pub(crate) mod nav;
pub(crate) mod now_playing;
pub(crate) mod overlay;
pub(crate) mod page;
pub(crate) mod part;
pub(crate) mod person_row;
pub(crate) mod picks;
pub(crate) mod pins;
pub(crate) mod places;
pub(crate) mod playlist_editor;
pub(crate) mod popups;
pub(crate) mod powerbar;
pub(crate) mod row_button;
pub(crate) mod seek;
pub(crate) mod shell_swap;
pub(crate) mod shelved;
pub(crate) mod shelves;
pub(crate) mod sign_in;
pub(crate) mod smart_playlist;
pub(crate) mod soloist;
pub(crate) mod stage;
pub(crate) mod station_editor;
pub(crate) mod station_menu;
pub(crate) mod steps;
pub(crate) mod table_memory;
pub(crate) mod tag_editor;
pub(crate) mod text;
pub(crate) mod theme_miniature;
pub(crate) mod track_card;
pub(crate) mod tracks;
pub(crate) mod transport;
pub(crate) mod trouble;
pub(crate) mod unfold;
pub(crate) mod visualizer;
pub(crate) mod volume;
pub(crate) mod widevine;

pub(crate) use ui::effects;

/// How much of the foreground text keeps where the theme would grey it over the ambient field.
/// The theme's grey is about that share of white over the page colour.
const QUIET: f32 = 0.56;

/// What tells an account apart from its provider's other accounts in a list, numbered when
/// another account of the provider goes by the same label. Never the server's address.
pub(crate) fn account_label(info: &state::ProviderInfo) -> Option<gpui::SharedString> {
    let label = info.label.as_ref()?;
    Some(match info.number {
        Some(number) => i18n::t!("account-label-numbered", label = label, number = number),
        None => gpui::SharedString::from(label.clone()),
    })
}

/// The foreground at `QUIET`, in place of the theme's grey for text over the ambient field:
/// unsung lyrics, quieter lanes and the artist line. A flat grey stands apart from the colours
/// behind it, while translucent light takes them on.
pub(crate) fn quiet(theme: &ui::Theme) -> gpui::Hsla {
    theme.foreground.opacity(QUIET)
}

/// Copies `text` to the clipboard and announces it with the Fluent `toast` key. A universal link
/// still on its way is dropped, so it cannot overwrite this copy when it arrives.
pub(crate) fn copy_text(text: impl Into<String>, toast: &'static str, cx: &mut gpui::App) {
    let links = state::Sonora::global(cx).links.clone();
    links.update(cx, |links, _| links.supersede_copy());
    cx.write_clipboard(
        gpui::ClipboardKind::Standard,
        gpui::ClipboardItem::new_string(text.into()),
    );
    state::Toasts::show(state::Outcome::Done, toast, cx);
}
