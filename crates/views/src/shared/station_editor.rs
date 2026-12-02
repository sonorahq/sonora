use gpui::prelude::*;
use gpui::{
    App, Context, Entity, FocusHandle, Global, PathPromptOptions, Render, Task, Window, div,
};
use i18n::t;
use music::StationDraft;
use state::{Listed, Sonora};
use ui::{ActiveTheme as _, Artwork, Button, Modal};
use ui::{Dismiss, FORM_CONTEXT, Field, Form, Input, Submit};

use crate::shared::station_menu::import;

/// What the station dialog is open for.
#[derive(Clone)]
pub(crate) enum StationEdit {
    Create,
    Change(Listed),
    Delete(Listed),
}

/// The dialog that adds a radio station, changes one or asks before removing it. It is one
/// window-wide entity, drawn by the root over whichever shell is up.
pub(crate) struct StationEditor {
    edit: Option<StationEdit>,
    name: Entity<Input>,
    address: Entity<Input>,
    homepage: Entity<Input>,
    cover: Entity<Input>,
    /// Whether Save was pressed with a field left wrong, so the fields say what is wrong.
    tried: bool,
    picking: Option<Task<()>>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
}

struct Installed(Entity<StationEditor>);

impl Global for Installed {}

impl StationEditor {
    pub fn entity(cx: &mut App) -> Entity<Self> {
        if cx.try_global::<Installed>().is_none() {
            let editor = cx.new(|cx| {
                let name = cx.new(|cx| Input::new("station-name-placeholder", cx));
                let address = cx.new(|cx| Input::new("station-address-placeholder", cx));
                let homepage = cx.new(|cx| Input::new("station-homepage-placeholder", cx));
                let cover = cx.new(|cx| Input::new("station-cover-placeholder", cx));
                // the logo preview and the field errors follow what is typed
                for input in [&name, &address, &cover] {
                    cx.observe(input, |_, _, cx| cx.notify()).detach();
                }
                Self {
                    edit: None,
                    name,
                    address,
                    homepage,
                    cover,
                    tried: false,
                    picking: None,
                    focus: cx.focus_handle(),
                    restore: None,
                }
            });
            cx.set_global(Installed(editor));
        }
        cx.global::<Installed>().0.clone()
    }

    pub fn open(edit: StationEdit, window: &mut Window, cx: &mut App) {
        let editor = Self::entity(cx);
        editor.update(cx, |this, cx| this.show(edit, window, cx));
    }

    fn show(&mut self, edit: StationEdit, window: &mut Window, cx: &mut Context<Self>) {
        let station = match &edit {
            StationEdit::Change(listed) => Some(listed.station.clone()),
            _ => None,
        };
        let station = station.unwrap_or_default();
        self.restore = window.focused(cx);
        self.tried = false;
        self.picking = None;
        for (input, text) in [
            (&self.name, station.name),
            (&self.address, station.address),
            (&self.homepage, station.homepage.unwrap_or_default()),
            (&self.cover, station.cover.unwrap_or_default()),
        ] {
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
        match edit {
            StationEdit::Delete(_) => window.focus(&self.focus, cx),
            _ => self.name.update(cx, |input, cx| input.focus(window, cx)),
        }
        self.edit = Some(edit);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit = None;
        self.picking = None;
        if let Some(focus) = self.restore.take() {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Asks for a picture on this computer and puts its path in the logo field.
    fn choose_cover(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        self.picking = Some(cx.spawn(async move |this, cx| {
            let picked = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            // a dialog closed without a picture frees the button for another try
            this.update(cx, |this, cx| {
                if let Some(path) = picked {
                    let picked = format!("file://{}", path.display());
                    this.cover
                        .update(cx, |input, cx| input.set_text(picked, cx));
                }
                this.picking = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// What the fields hold, once the name and the stream address are filled in properly.
    fn draft(&self, cx: &App) -> Option<StationDraft> {
        let text = |input: &Entity<Input>| input.read(cx).text().trim().to_owned();
        let optional = |input: &Entity<Input>| Some(text(input)).filter(|text| !text.is_empty());
        let draft = StationDraft {
            name: text(&self.name),
            address: text(&self.address),
            homepage: optional(&self.homepage),
            cover: optional(&self.cover),
        };
        (!draft.name.is_empty() && streamed(&draft.address)).then_some(draft)
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.clone() else {
            return;
        };
        let stations = Sonora::global(cx).radio_stations.clone();
        match edit {
            StationEdit::Delete(listed) => {
                stations.update(cx, |stations, cx| stations.remove(&listed, cx));
            }
            StationEdit::Create | StationEdit::Change(_) => {
                let Some(draft) = self.draft(cx) else {
                    self.tried = true;
                    let wrong = match self.name.read(cx).text().trim().is_empty() {
                        true => &self.name,
                        false => &self.address,
                    };
                    wrong.update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                    return;
                };
                stations.update(cx, |stations, cx| match &edit {
                    StationEdit::Change(listed) => stations.edit(listed, draft, cx),
                    _ => stations.add(draft, cx),
                });
            }
        }
        self.close(window, cx);
    }

    /// The fields of a station, saying what is wrong with them once Save was pressed.
    fn form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let name_missing = self.tried && self.name.read(cx).text().trim().is_empty();
        let address_wrong = self.tried && !streamed(self.address.read(cx).text().trim());
        let cover =
            Some(self.cover.read(cx).text().trim().to_owned()).filter(|cover| !cover.is_empty());

        // The logo keeps the modal's own inset from the fields, as it does from the edges
        div()
            .flex()
            .gap(theme.metrics.inset)
            .child(
                Artwork::new(cover)
                    .size(theme.metrics.cover)
                    .corner_radius(theme.radius)
                    .fallback("icons/radio.svg")
                    .flex_none(),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(
                        Form::new("station-form")
                            .field(
                                Field::new(&self.name, cx)
                                    .label(t!("station-name"))
                                    .error(name_missing.then(|| t!("station-name-missing"))),
                            )
                            .field(
                                Field::new(&self.address, cx)
                                    .label(t!("station-address"))
                                    .error(address_wrong.then(|| t!("station-address-wrong"))),
                            )
                            .field(Field::new(&self.homepage, cx).label(t!("station-homepage")))
                            .field(Field::new(&self.cover, cx).label(t!("station-cover"))),
                    )
                    .child(
                        div().flex().child(
                            Button::new("choose-station-cover")
                                .outline()
                                .small()
                                .icon("icons/image.svg")
                                .label(t!("station-cover-choose"))
                                .disabled(self.picking.is_some())
                                .on_click(cx.listener(|this, _, _, cx| this.choose_cover(cx))),
                        ),
                    ),
            )
    }
}

impl Render for StationEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(edit) = self.edit.clone() else {
            return div().into_any_element();
        };
        let theme = *cx.theme();
        let deleting = matches!(edit, StationEdit::Delete(_));
        let title = match &edit {
            StationEdit::Create => t!("station-create-title"),
            StationEdit::Change(_) => t!("station-edit-title"),
            StationEdit::Delete(_) => t!("station-delete-title"),
        };
        let detail = match &edit {
            StationEdit::Delete(listed) => {
                Some(t!("confirm-delete-named", name = &listed.station.name))
            }
            StationEdit::Create | StationEdit::Change(_) => None,
        };

        div()
            .absolute()
            .inset_0()
            .key_context(FORM_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                cx.stop_propagation();
                this.close(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Submit, window, cx| {
                cx.stop_propagation();
                this.apply(window, cx);
            }))
            .child(
                Modal::new("station-editor", title)
                    .w(theme.metrics.cover * 3.6)
                    .when_some(detail, Modal::detail)
                    .when(!deleting, |modal| modal.child(self.form(cx)))
                    // A list of stations comes in from a file rather than one at a time, on a
                    // row of its own as the playlist dialog offers its imports
                    .when(matches!(edit, StationEdit::Create), |modal| {
                        modal.child(
                            div().flex().child(
                                Button::new("import-stations-file")
                                    .outline()
                                    .small()
                                    .icon("icons/file-music.svg")
                                    .label(t!("menu-import-stations"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close(window, cx);
                                        import(cx);
                                    })),
                            ),
                        )
                    })
                    .action(
                        Button::new("cancel-station-edit")
                            .ghost()
                            .label(t!("common-cancel"))
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    )
                    .action(
                        Button::new("apply-station-edit")
                            .when_else(
                                deleting,
                                |button| button.destructive(),
                                |button| button.primary(),
                            )
                            .label(match deleting {
                                true => t!("common-delete"),
                                false => t!("common-save"),
                            })
                            .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
                    )
                    .on_dismiss(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .into_any_element()
    }
}

/// Whether `address` is a web address a station can stream from.
fn streamed(address: &str) -> bool {
    let lower = address.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")) && address.len() > 8
}
