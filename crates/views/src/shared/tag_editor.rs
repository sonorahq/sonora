use std::path::{Path, PathBuf};

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, Focusable as _, FontWeight, Global, PathPromptOptions, Render,
    SharedString, Task, Window, div, svg,
};
use i18n::t;
use music::{Track, TrackTags};
use state::{AppSettings, CoverEdit, Io, Outcome, Sonora, TagState, Tags, Toasts, cover_problem};
use ui::{
    ActiveTheme as _, Artwork, Button, Checkbox, Form, Input, LEADING, Label, Modal, ModalFocus,
    NextField, TabBar, Text,
};

use crate::shared::overlay::Overlay;

/// How large a text file loaded as lyrics may be.
const LYRICS_FILE_MAX: u64 = 4 * 1024 * 1024;
/// The extensions a lyrics file beside a track may carry, in the order they are tried, as the
/// local provider's lyrics lookup tries them. This mirrors that provider's `SIDECARS`.
const SIDECARS: [&str; 4] = ["ttml", "TTML", "lrc", "LRC"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sheet {
    Song,
    Album,
    Details,
    Lyrics,
}

impl Sheet {
    const ALL: [Self; 4] = [Self::Song, Self::Album, Self::Details, Self::Lyrics];

    fn key(self) -> &'static str {
        match self {
            Sheet::Song => "tags-sheet-song",
            Sheet::Album => "tags-sheet-album",
            Sheet::Details => "tags-sheet-details",
            Sheet::Lyrics => "tags-sheet-lyrics",
        }
    }

    fn rows(self) -> &'static [Row] {
        match self {
            Sheet::Song => &[
                Row::Fields(&[Field::Title]),
                Row::Names(Credit::Track),
                Row::Fields(&[Field::TrackNumber, Field::TrackTotal]),
                Row::Fields(&[Field::DiscNumber, Field::DiscTotal]),
            ],
            Sheet::Album => &[
                Row::Fields(&[Field::Album]),
                Row::Names(Credit::Album),
                Row::Fields(&[Field::Date, Field::Genre]),
                Row::Cover,
            ],
            Sheet::Details => &[
                Row::Fields(&[Field::Composer]),
                Row::Fields(&[Field::Publisher]),
                Row::Fields(&[Field::Isrc]),
                Row::Fill(Field::Comment),
            ],
            Sheet::Lyrics => &[
                Row::SidecarNotice,
                Row::Fill(Field::Lyrics),
                Row::LyricsFromFile,
            ],
        }
    }

    /// Whether any row fills the sheet.
    fn fills(self) -> bool {
        self.rows().iter().any(|row| matches!(row, Row::Fill(_)))
    }
}

/// One line of a sheet: single-value fields side by side, a list of artist names, the cover
/// editor, a multiline field filling the remaining vertical space, etc.
#[derive(Clone, Copy)]
enum Row {
    Fields(&'static [Field]),
    Names(Credit),
    Cover,
    Fill(Field),
    SidecarNotice,
    LyricsFromFile,
}

/// Whose artists a list of names holds: the track's own or the album's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Credit {
    Track,
    Album,
}

impl Credit {
    const ALL: [Self; 2] = [Self::Track, Self::Album];

    fn slot(self) -> usize {
        match self {
            Credit::Track => 0,
            Credit::Album => 1,
        }
    }

    /// The Fluent key of the label above the list.
    fn label(self) -> &'static str {
        match self {
            Credit::Track => "tags-artists",
            Credit::Album => "tags-album-artists",
        }
    }

    /// The Fluent key each input of the list is named by.
    fn input(self) -> &'static str {
        match self {
            Credit::Track => "tags-artist",
            Credit::Album => "tags-album-artist",
        }
    }

    fn add_id(self) -> &'static str {
        match self {
            Credit::Track => "tag-artist-add",
            Credit::Album => "tag-album-artist-add",
        }
    }

    fn remove_id(self) -> &'static str {
        match self {
            Credit::Track => "tag-artist-remove",
            Credit::Album => "tag-album-artist-remove",
        }
    }

    fn read(self, tags: &TrackTags) -> &[String] {
        match self {
            Credit::Track => &tags.artists,
            Credit::Album => &tags.album_artists,
        }
    }

    fn write(self, tags: &mut TrackTags, names: Vec<String>) {
        match self {
            Credit::Track => tags.artists = names,
            Credit::Album => tags.album_artists = names,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Title,
    TrackNumber,
    TrackTotal,
    DiscNumber,
    DiscTotal,
    Album,
    Date,
    Genre,
    Composer,
    Publisher,
    Isrc,
    Comment,
    Lyrics,
}

impl Field {
    const ALL: [Self; 13] = [
        Self::Title,
        Self::TrackNumber,
        Self::TrackTotal,
        Self::DiscNumber,
        Self::DiscTotal,
        Self::Album,
        Self::Date,
        Self::Genre,
        Self::Composer,
        Self::Publisher,
        Self::Isrc,
        Self::Comment,
        Self::Lyrics,
    ];

    fn slot(self) -> usize {
        Self::ALL
            .iter()
            .position(|field| *field == self)
            .unwrap_or_default()
    }

    fn key(self) -> &'static str {
        match self {
            Field::Title => "tags-title",
            Field::TrackNumber => "tags-track",
            Field::TrackTotal => "tags-track-total",
            Field::DiscNumber => "tags-disc",
            Field::DiscTotal => "tags-disc-total",
            Field::Album => "tags-album",
            Field::Date => "tags-year",
            Field::Genre => "tags-genre",
            Field::Composer => "tags-composer",
            Field::Publisher => "tags-publisher",
            Field::Isrc => "tags-isrc",
            Field::Comment => "tags-comment",
            Field::Lyrics => "tags-lyrics",
        }
    }

    /// Whether this is a multiline field that fills its sheet.
    fn multiline(self) -> bool {
        matches!(self, Field::Comment | Field::Lyrics)
    }

    /// Whether to save the text exactly as typed, without trimming it.
    fn verbatim(self) -> bool {
        matches!(self, Field::Lyrics)
    }

    /// Whether to label the field.
    fn labelled(self) -> bool {
        matches!(self, Field::Comment)
    }

    fn read(self, tags: &TrackTags) -> &str {
        match self {
            Field::Title => &tags.title,
            Field::TrackNumber => &tags.track_number,
            Field::TrackTotal => &tags.track_total,
            Field::DiscNumber => &tags.disc_number,
            Field::DiscTotal => &tags.disc_total,
            Field::Album => &tags.album,
            Field::Date => &tags.date,
            Field::Genre => &tags.genre,
            Field::Composer => &tags.composer,
            Field::Publisher => &tags.publisher,
            Field::Isrc => &tags.isrc,
            Field::Comment => &tags.comment,
            Field::Lyrics => &tags.lyrics,
        }
    }

    fn write(self, tags: &mut TrackTags, value: String) {
        let held = match self {
            Field::Title => &mut tags.title,
            Field::TrackNumber => &mut tags.track_number,
            Field::TrackTotal => &mut tags.track_total,
            Field::DiscNumber => &mut tags.disc_number,
            Field::DiscTotal => &mut tags.disc_total,
            Field::Album => &mut tags.album,
            Field::Date => &mut tags.date,
            Field::Genre => &mut tags.genre,
            Field::Composer => &mut tags.composer,
            Field::Publisher => &mut tags.publisher,
            Field::Isrc => &mut tags.isrc,
            Field::Comment => &mut tags.comment,
            Field::Lyrics => &mut tags.lyrics,
        };
        *held = value;
    }
}

/// The metadata editor for one local track. Single-value fields each keep one input, and the
/// track and album artists keep one input per name so either can credit several.
pub(crate) struct TagEditor {
    tags: Entity<Tags>,
    settings: Entity<AppSettings>,
    inputs: Vec<Entity<Input>>,
    /// One input per name for each credit, indexed by `Credit::slot`. A list is never empty, so a
    /// track with no artist still shows a field.
    names: [Vec<Entity<Input>>; 2],
    /// The sidecar lyrics file beside the open track, when it has one. Its lyrics win over the
    /// embedded ones, so the lyrics sheet says so above the field.
    sidecar: Option<PathBuf>,
    sheet: Sheet,
    filled: bool,
    cover: CoverEdit,
    picking_cover: Option<Task<()>>,
    picking_lyrics: Option<Task<()>>,
    focus: ModalFocus,
}

struct Installed(Entity<TagEditor>);

impl Global for Installed {}

impl TagEditor {
    pub fn entity(cx: &mut App) -> Entity<Self> {
        if cx.try_global::<Installed>().is_none() {
            let sonora = Sonora::global(cx);
            let session = sonora.session.clone();
            let library = sonora.library.clone();
            let settings = sonora.settings.clone();
            let editor = cx.new(|cx| {
                let io = Io::global(cx);
                let tags = cx.new(|cx| Tags::new(session, library, settings.clone(), io, cx));
                cx.observe(&tags, |_, _, cx| cx.notify()).detach();
                cx.observe(&settings, |_, _, cx| cx.notify()).detach();
                let inputs = Field::ALL.map(|field| field_input(field, cx)).to_vec();

                Self {
                    tags,
                    settings,
                    inputs,
                    names: Credit::ALL.map(|credit| vec![name_input(credit, cx)]),
                    sidecar: None,
                    sheet: Sheet::Song,
                    filled: false,
                    cover: CoverEdit::Keep,
                    picking_cover: None,
                    picking_lyrics: None,
                    focus: ModalFocus::new(cx),
                }
            });
            cx.set_global(Installed(editor));
        }
        cx.global::<Installed>().0.clone()
    }

    pub fn open(track: Track, window: &mut Window, cx: &mut App) {
        let editor = Self::entity(cx);
        editor.update(cx, |this, cx| this.show(track, window, cx));
    }

    fn show(&mut self, track: Track, window: &mut Window, cx: &mut Context<Self>) {
        self.sidecar = track
            .id
            .as_ref()
            .and_then(|id| id.local())
            .and_then(sidecar_lyrics);
        self.sheet = Sheet::Song;
        self.filled = false;
        self.cover = CoverEdit::Keep;
        self.picking_cover = None;
        self.picking_lyrics = None;
        self.focus.take_own(window, cx);
        self.tags.update(cx, |tags, cx| tags.open(track, cx));
        // A track the tags cannot open leaves the editor closed and out of the tree, so it gives
        // the focus back here rather than in a render that never comes.
        if self.tags.read(cx).track().is_none() {
            self.focus.leave(window, cx);
        }
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picking_cover = None;
        self.picking_lyrics = None;
        self.sidecar = None;
        self.tags.update(cx, |tags, cx| tags.close(cx));
        self.focus.release(window, cx);
        cx.notify();
    }

    fn fill(&mut self, tags: &TrackTags, cx: &mut Context<Self>) {
        for field in Field::ALL {
            let value = field.read(tags).to_owned();
            self.input(field)
                .update(cx, |input, cx| input.set_text(value, cx));
        }
        for credit in Credit::ALL {
            let names = match credit.read(tags) {
                [] => vec![String::new()],
                names => names.to_vec(),
            };
            self.names[credit.slot()] = names
                .into_iter()
                .map(|name| {
                    let input = name_input(credit, cx);
                    input.update(cx, |input, cx| input.set_text(name, cx));
                    input
                })
                .collect();
        }
        self.filled = true;
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        if self.picking_cover.is_some() || self.lyrics_busy() {
            return;
        }
        let TagState::Ready(held) = self.tags.read(cx).state() else {
            return;
        };
        let mut edited = held.as_ref().clone();
        for field in Field::ALL {
            let text = self.input(field).read(cx).text();
            let value = match field.verbatim() {
                true => text.to_owned(),
                false => text.trim().to_owned(),
            };
            field.write(&mut edited, value);
        }
        for credit in Credit::ALL {
            let names = self.names[credit.slot()]
                .iter()
                .map(|input| input.read(cx).text().trim().to_owned())
                .filter(|name| !name.is_empty())
                .collect();
            credit.write(&mut edited, names);
        }
        let cover = self.cover.clone();
        self.tags
            .update(cx, |tags, cx| tags.save(edited, cover, cx));
        cx.notify();
    }

    /// The input holding `field`'s text.
    fn input(&self, field: Field) -> &Entity<Input> {
        &self.inputs[field.slot()]
    }

    /// Whether picking a lyrics file is under way, while the lyrics field is off.
    fn lyrics_busy(&self) -> bool {
        self.picking_lyrics.is_some()
    }

    /// Adds an empty field below the others of `credit` and puts the caret in it.
    fn add_name(&mut self, credit: Credit, window: &mut Window, cx: &mut Context<Self>) {
        let input = name_input(credit, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        self.names[credit.slot()].push(input);
        cx.notify();
    }

    /// Drops the field at `slot` of `credit`, keeping the last one so the list never goes empty.
    fn remove_name(&mut self, credit: Credit, slot: usize, cx: &mut Context<Self>) {
        let names = &mut self.names[credit.slot()];
        if names.len() > 1 && slot < names.len() {
            names.remove(slot);
            cx.notify();
        }
    }

    /// Asks for a picture and shows it in the preview once it passes a quick check. A file that
    /// fails says why in a toast and leaves the cover as it was.
    fn choose_cover(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        self.picking_cover = Some(cx.spawn(async move |this, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = path else {
                this.update(cx, |this, cx| {
                    this.picking_cover = None;
                    cx.notify();
                })
                .ok();
                return;
            };
            let checked = cx
                .background_spawn({
                    let path = path.clone();
                    async move { music::cover::check_file(&path, true) }
                })
                .await;
            this.update(cx, |this, cx| {
                match checked {
                    Ok(()) => this.cover = CoverEdit::Replace(path),
                    Err(unusable) => {
                        Toasts::show(Outcome::Failed, cover_problem(unusable, true), cx)
                    }
                }
                this.picking_cover = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn remove_cover(&mut self, cx: &mut Context<Self>) {
        self.picking_cover = None;
        self.cover = CoverEdit::Remove;
        cx.notify();
    }

    /// Reads a text file the user picks into the lyrics field.
    fn lyrics_from_file(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        self.picking_lyrics = Some(cx.spawn(async move |this, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = path else {
                this.update(cx, |this, cx| {
                    this.picking_lyrics = None;
                    cx.notify();
                })
                .ok();
                return;
            };
            let text = cx
                .background_spawn(async move { read_lyrics_file(&path) })
                .await;
            this.update(cx, |this, cx| {
                match text {
                    Ok(text) => this
                        .input(Field::Lyrics)
                        .update(cx, |input, cx| input.set_text(text, cx)),
                    Err(problem) => {
                        log::warn!("tags: cannot read the lyrics file: {problem}");
                        Toasts::show(Outcome::Failed, problem, cx);
                    }
                }
                this.picking_lyrics = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn sheets(&self, cx: &Context<Self>) -> impl IntoElement {
        div().flex().child(self.bar(cx))
    }

    /// The cover preview with the buttons that pick a new picture or take it off. The remove
    /// button shows only while the file has a picture to take off.
    fn cover_editor(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let embedded = self.tags.read(cx).cover().map(SharedString::from);
        let preview = match &self.cover {
            CoverEdit::Keep => embedded,
            CoverEdit::Replace(path) => Some(format!("file://{}", path.display()).into()),
            CoverEdit::Remove => None,
        };
        let removable = match &self.cover {
            CoverEdit::Keep => preview.is_some(),
            CoverEdit::Replace(_) => true,
            CoverEdit::Remove => false,
        };
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                Label::new(t!("tags-cover"))
                    .text_size(theme.text(Text::Body))
                    .line_height(theme.text(Text::Body))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.metrics.pad)
                    .child(
                        Artwork::new(preview)
                            .size(theme.metrics.cover)
                            .corner_radius(theme.radius)
                            .flex_none(),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_start()
                            .gap_2()
                            .child(
                                Button::new("choose-tag-cover")
                                    .secondary()
                                    .small()
                                    .icon("icons/image.svg")
                                    .label(t!("tags-cover-choose"))
                                    .disabled(self.picking_cover.is_some())
                                    .on_click(cx.listener(|this, _, _, cx| this.choose_cover(cx))),
                            )
                            .when(removable, |row| {
                                row.child(
                                    Button::new("remove-tag-cover")
                                        .ghost()
                                        .small()
                                        .icon("icons/image-off.svg")
                                        .label(t!("tags-cover-remove"))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.remove_cover(cx)),
                                        ),
                                )
                            }),
                    ),
            )
    }

    fn bar(&self, cx: &Context<Self>) -> TabBar {
        TabBar::segmented(
            "tag-editor-sheets",
            Sheet::ALL.map(|sheet| (sheet, i18n::lookup(sheet.key(), None))),
            self.sheet,
            cx.listener(|this, sheet: &Sheet, _, cx| {
                this.sheet = *sheet;
                Modal::rewind("tag-editor", cx);
                cx.notify();
            }),
        )
        .name(t!("tags-edit-title"))
    }

    /// The fields of the sheet on show as one form, so Tab walks them in order. Enter and Escape go
    /// on to the dialog around it.
    fn form(&self, cx: &Context<Self>) -> Form {
        self.sheet.rows().iter().fold(
            Form::new("tag-editor-form").flex_1().min_h_0(),
            |form, row| match row {
                Row::Fields(fields) => form.row(fields.iter().map(|field| {
                    ui::Field::new(self.input(*field), cx).label(i18n::lookup(field.key(), None))
                })),
                Row::Names(credit) => form.fields(self.name_fields(*credit, cx)),
                Row::Cover => form.child(self.cover_editor(cx)),
                Row::Fill(field) => {
                    let form = form.child(self.fill_editor(*field, cx));
                    match self.input(*field).read(cx).disabled() {
                        true => form,
                        false => form.placed([self.input(*field).read(cx).focus_handle(cx)]),
                    }
                }
                Row::SidecarNotice => match &self.sidecar {
                    Some(sidecar) => form.child(sidecar_notice(sidecar.clone(), cx)),
                    None => form,
                },
                Row::LyricsFromFile => form.child(self.lyrics_from_file_row(cx)),
            },
        )
    }

    /// A field that fills the rest of its sheet.
    fn fill_editor(&self, field: Field, cx: &Context<Self>) -> impl IntoElement {
        div().flex().flex_col().flex_1().min_h_0().w_full().child({
            let editor = ui::Field::new(self.input(field), cx).fills();
            match field.labelled() {
                true => editor.label(i18n::lookup(field.key(), None)),
                false => editor,
            }
        })
    }

    /// The button for loading lyrics from a file.
    fn lyrics_from_file_row(&self, cx: &Context<Self>) -> impl IntoElement {
        div().flex().flex_wrap().gap_2().child(
            Button::new("lyrics-from-file")
                .secondary()
                .small()
                .icon("icons/file-music.svg")
                .label(t!("tags-lyrics-from-file"))
                .disabled(self.lyrics_busy())
                .on_click(cx.listener(|this, _, _, cx| this.lyrics_from_file(cx))),
        )
    }

    /// The fields of `credit`, one per name, with a button to add another beside the label and
    /// one to remove each field while there is more than one.
    fn name_fields(&self, credit: Credit, cx: &Context<Self>) -> Vec<ui::Field> {
        let names = &self.names[credit.slot()];
        let removable = names.len() > 1;
        names
            .iter()
            .enumerate()
            .map(|(slot, input)| {
                ui::Field::new(input, cx)
                    .when(slot == 0, |field| {
                        field.label(i18n::lookup(credit.label(), None)).aside(
                            Button::new(credit.add_id())
                                .icon("icons/plus.svg")
                                .tooltip("tags-add-artist")
                                .small()
                                .ghost()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.add_name(credit, window, cx)
                                })),
                        )
                    })
                    .when(removable, |field| {
                        field.end(
                            Button::new((credit.remove_id(), slot))
                                .icon("icons/x.svg")
                                .tooltip("tags-remove-artist")
                                .small()
                                .ghost()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_name(credit, slot, cx)
                                })),
                        )
                    })
            })
            .collect()
    }

    /// Puts the caret in the first field of the sheet on show, for a Tab pressed while the dialog
    /// itself holds the focus.
    fn focus_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.sheet.rows().iter().find_map(|row| match row {
            Row::Fields(fields) => fields.first().map(|field| self.input(*field)),
            Row::Names(credit) => self.names[credit.slot()].first(),
            Row::Cover | Row::SidecarNotice | Row::LyricsFromFile => None,
            Row::Fill(field) => match self.input(*field).read(cx).disabled() {
                true => None,
                false => Some(self.input(*field)),
            },
        });
        if let Some(first) = first {
            first.update(cx, |input, cx| input.focus(window, cx));
        }
    }
}

impl Overlay for TagEditor {
    fn open(&self, _: &Window, cx: &App) -> bool {
        self.tags.read(cx).track().is_some()
    }
}

impl Render for TagEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tags = self.tags.read(cx);
        let Some(track) = tags.track().cloned() else {
            self.focus.leave(window, cx);
            return div().into_any_element();
        };
        let theme = *cx.theme();
        let saving = tags.saving();
        let keep_dates = self.settings.read(cx).keep_tag_dates();
        let ready = matches!(tags.state(), TagState::Ready(_));
        let trouble = match tags.state() {
            TagState::Failed(reason) => Some(reason.clone()),
            _ => None,
        };
        let pending = match (ready, self.filled) {
            (true, false) => match tags.state() {
                TagState::Ready(tags) => Some(tags.as_ref().clone()),
                _ => None,
            },
            _ => None,
        };
        if let Some(pending) = pending {
            self.fill(&pending, cx);
        }
        let lyrics_busy = self.lyrics_busy();
        self.input(Field::Lyrics)
            .update(cx, |input, cx| input.set_disabled(lyrics_busy, cx));

        div()
            .absolute()
            .inset_0()
            .on_action(cx.listener(|this, _: &NextField, window, cx| {
                cx.stop_propagation();
                this.focus_first(window, cx);
            }))
            .child(
                Modal::new("tag-editor", t!("tags-edit-title"))
                    .when(self.sheet.fills(), |modal| modal.fill())
                    .focus(self.focus.handle())
                    .w(theme.metrics.cover * 3.2)
                    .h(theme.metrics.cover * 4.3)
                    .detail(SharedString::from(track.name))
                    .when(ready, |modal| {
                        modal.child(self.sheets(cx)).child(self.form(cx))
                    })
                    .when_some(trouble, |modal, trouble| {
                        let trouble = SharedString::from(trouble);
                        modal.child(
                            div()
                                .id("tag-editor-trouble")
                                .role(Role::Alert)
                                .aria_label(trouble.clone())
                                .text_size(theme.text(Text::Small))
                                .text_color(theme.danger)
                                .child(trouble),
                        )
                    })
                    .aside(
                        Checkbox::new("keep-tag-dates", keep_dates)
                            .label(t!("tags-keep-dates"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.update(cx, |settings, cx| {
                                    settings.set_keep_tag_dates(!keep_dates, cx)
                                })
                            })),
                    )
                    .action(
                        Button::new("cancel-tag-edit")
                            .ghost()
                            .label(t!("common-cancel"))
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    )
                    .action(
                        Button::new("save-tag-edit")
                            .primary()
                            .label(t!("common-save"))
                            .disabled(
                                !ready || saving || lyrics_busy || self.picking_cover.is_some(),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.apply(cx))),
                    )
                    .on_dismiss(cx.listener(|this, _, window, cx| this.close(window, cx)))
                    .on_submit(cx.listener(|this, _, _, cx| this.apply(cx))),
            )
            .into_any_element()
    }
}

/// The sidecar lyrics file beside the track at `path`, when one sits there as a file: the
/// first of [`SIDECARS`] present, which is the one the lyrics lookup reads first.
fn sidecar_lyrics(path: &Path) -> Option<PathBuf> {
    SIDECARS
        .iter()
        .map(|extension| path.with_extension(extension))
        .find(|sidecar| sidecar.is_file())
}

/// A note above the lyrics field that the sidecar lyrics file beside the track may take priority
/// over the lyrics embedded in it, with a link that opens the file in the default text editor.
fn sidecar_notice(sidecar: PathBuf, cx: &App) -> impl IntoElement {
    let theme = *cx.theme();
    let kind = sidecar
        .extension()
        .and_then(|extension| extension.to_str())
        .map_or_else(
            || "LRC".to_owned(),
            |extension| extension.to_ascii_uppercase(),
        );
    let note = t!("tags-lyrics-sidecar", kind = kind.as_str());
    let label = t!("tags-lyrics-sidecar-open", kind = kind.as_str());
    // The height of the note's first line, so the icon centres on it rather than sitting on
    // the line box's top edge.
    let line = theme.text(Text::Small) * LEADING;
    div()
        .flex()
        .items_start()
        .gap_2()
        .child(
            div().flex().flex_none().items_center().h(line).child(
                svg()
                    .path(icons::path("icons/info.svg"))
                    .size(theme.text(Text::Body))
                    .flex_none()
                    .text_color(theme.muted_foreground),
            ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(theme.text(Text::Small))
                        .line_height(line)
                        .text_color(theme.muted_foreground)
                        .child(note),
                )
                .child(
                    div()
                        .id("tags-lyrics-sidecar-open")
                        .role(Role::Link)
                        .aria_label(label.clone())
                        .self_start()
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .text_size(theme.text(Text::Small))
                        .text_color(theme.foreground)
                        .hover(|style| style.underline())
                        .on_click(move |_, _, _cx| {
                            if let Err(error) = open::that_detached(&sidecar) {
                                log::warn!("tags: cannot open {}: {error}", sidecar.display());
                            }
                        })
                        .child(label)
                        .child(
                            svg()
                                .path(icons::path("icons/square-arrow-out-up-right.svg"))
                                .size(theme.text(Text::Small))
                                .flex_none()
                                .text_color(theme.foreground),
                        ),
                ),
        )
}

/// Reads a file as UTF-8 lyrics with `\n` line breaks, or answers the Fluent key of why it
/// cannot be read.
fn read_lyrics_file(path: &Path) -> Result<String, &'static str> {
    let size = std::fs::metadata(path)
        .map_err(|_| "toast-lyrics-unreadable")?
        .len();
    if size > LYRICS_FILE_MAX {
        return Err("toast-lyrics-too-large");
    }
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text.replace("\r\n", "\n")),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
            Err("toast-lyrics-not-text")
        }
        Err(_) => Err("toast-lyrics-unreadable"),
    }
}

fn name_input(credit: Credit, cx: &mut Context<TagEditor>) -> Entity<Input> {
    cx.new(|cx| Input::new(credit.input(), cx))
}

/// Creates a field's input. Multiline fields fill the rest of the sheet.
fn field_input(field: Field, cx: &mut Context<TagEditor>) -> Entity<Input> {
    cx.new(|cx| match field.multiline() {
        true => Input::new(field.key(), cx).multiline().fills(),
        false => Input::new(field.key(), cx),
    })
}
