use gpui::prelude::*;
use gpui::{App, Context, Entity, FocusHandle, Global, Render, SharedString, Window, div};
use i18n::t;
use music::TrackId;
use music::features::FileDeletion;
use state::{Io, Outcome, Shelf, Sonora, Toasts, equalizer_profile_label};
use ui::{Button, Dismiss, FORM_CONTEXT, Modal, Submit};

/// An action that asks first, either because it cannot be taken back or because it leaves the
/// app for the browser. A removal that its toast can undo runs straight away and never comes
/// through here.
#[derive(Clone)]
pub(crate) enum Kind {
    DeleteTrackFiles(usize),
    Widevine,
    Soloist,
    /// Every download, of every provider.
    Downloads,
    /// An equalizer profile, by its stored name.
    EqualizerProfile(SharedString),
    /// A web page that opens in the browser, by its address.
    Website(SharedString),
    /// A comment the listener wrote, which goes for everyone.
    Comment,
}

impl Kind {
    fn title(&self) -> gpui::SharedString {
        match self {
            Self::DeleteTrackFiles(_) => t!("confirm-delete-track-files-title"),
            Self::Widevine => t!("confirm-uninstall-widevine-title"),
            Self::Soloist => t!("confirm-remove-soloist-title"),
            Self::Downloads => t!("confirm-remove-downloads-title"),
            Self::EqualizerProfile(_) => t!("equalizer-delete"),
            Self::Website(_) => t!("confirm-open-website-title"),
            Self::Comment => t!("confirm-delete-comment-title"),
        }
    }

    fn detail(&self) -> gpui::SharedString {
        match *self {
            Self::DeleteTrackFiles(count) => t!("confirm-delete-track-files", count = count),
            Self::Widevine => t!("confirm-uninstall-widevine"),
            Self::Soloist => t!("confirm-remove-soloist"),
            Self::Downloads => t!("confirm-remove-downloads"),
            Self::EqualizerProfile(ref name) => {
                let name = equalizer_profile_label(name);
                t!("confirm-delete-named", name = &name)
            }
            Self::Website(ref url) => t!("confirm-open-website", url = url.as_ref()),
            Self::Comment => t!("confirm-delete-comment"),
        }
    }

    /// Whether the action destroys something, which paints its button red.
    fn destructive(&self) -> bool {
        !matches!(self, Self::Website(_))
    }

    fn action(&self) -> gpui::SharedString {
        match self {
            Self::Widevine => t!("settings-widevine-uninstall"),
            Self::Soloist => t!("settings-soloist-remove"),
            Self::Downloads => t!("settings-downloads-remove"),
            Self::DeleteTrackFiles(_) | Self::EqualizerProfile(_) | Self::Comment => {
                t!("common-delete")
            }
            Self::Website(_) => t!("confirm-continue"),
        }
    }
}

type Apply = Box<dyn FnOnce(&mut App)>;

struct Pending {
    kind: Kind,
    apply: Apply,
}

/// The one confirmation dialog of the app, drawn over every screen while an action waits for an
/// answer.
pub(crate) struct Confirm {
    pending: Option<Pending>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    grab: bool,
}

struct Installed(Entity<Confirm>);

impl Global for Installed {}

impl Confirm {
    pub fn entity(cx: &mut App) -> Entity<Self> {
        if cx.try_global::<Installed>().is_none() {
            let confirm = cx.new(|cx| Self {
                pending: None,
                focus: cx.focus_handle(),
                restore: None,
                grab: false,
            });
            cx.set_global(Installed(confirm));
        }
        cx.global::<Installed>().0.clone()
    }

    pub fn ask(kind: Kind, apply: impl FnOnce(&mut App) + 'static, cx: &mut App) {
        let confirm = Self::entity(cx);
        confirm.update(cx, |this, cx| {
            this.pending = Some(Pending {
                kind,
                apply: Box::new(apply),
            });
            this.grab = true;
            cx.notify();
        });
    }

    /// Asks before opening `url` in the browser, so a click never leaves the app unannounced.
    pub fn website(url: impl Into<SharedString>, cx: &mut App) {
        let url = url.into();
        let open = url.clone();
        Self::ask(Kind::Website(url), move |cx| cx.open_url(&open), cx);
    }

    pub fn delete_track_files(ids: Vec<TrackId>, cx: &mut App) {
        if ids.is_empty() {
            return;
        }
        Self::ask(
            Kind::DeleteTrackFiles(ids.len()),
            move |cx| {
                let sonora = Sonora::global(cx);
                let Some(files) = sonora
                    .session
                    .read(cx)
                    .features_of(Shelf::Local)
                    .get::<dyn FileDeletion>()
                else {
                    return;
                };
                let library = sonora.library.clone();
                let playback = sonora.playback.clone();
                let io = Io::global(cx);
                cx.spawn(async move |cx| {
                    let result = io
                        .spawn(async move {
                            let mut failed = 0;
                            let mut deleted = Vec::new();
                            for id in ids {
                                match files.delete_track_file(&id.to_string()).await {
                                    Ok(()) => deleted.push(id),
                                    Err(error) => {
                                        failed += 1;
                                        log::warn!(
                                            "local: cannot delete track file {id}: {error:#}"
                                        );
                                    }
                                }
                            }
                            (failed, deleted)
                        })
                        .await;

                    if let Ok((_, ref deleted)) = result {
                        library.update(cx, |library, cx| library.hide_local_tracks(deleted, cx));
                        playback.update(cx, |playback, cx| playback.remove_from_queue(deleted, cx));
                    }
                    match result {
                        Ok((failed, _)) if failed > 0 => {
                            cx.update(|cx| {
                                Toasts::show(Outcome::Failed, "toast-local-delete-failed", cx);
                            });
                        }
                        Err(error) => {
                            log::warn!("local: deletion task failed: {error}");
                            cx.update(|cx| {
                                Toasts::show(Outcome::Failed, "toast-local-delete-failed", cx);
                            });
                        }
                        Ok(_) => {}
                    }
                })
                .detach();
            },
            cx,
        );
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending = None;
        self.grab = false;
        if let Some(focus) = self.restore.take() {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        self.grab = false;
        if let Some(focus) = self.restore.take() {
            window.focus(&focus, cx);
        }
        (pending.apply)(cx);
        cx.notify();
    }
}

impl Render for Confirm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(pending) = self.pending.as_ref() else {
            return div().into_any_element();
        };
        if self.grab {
            self.restore = window.focused(cx);
            ui::focus_after_frame(&self.focus, window, cx);
            self.grab = false;
        }

        let title = pending.kind.title();
        let detail = pending.kind.detail();
        let action = pending.kind.action();
        let destructive = pending.kind.destructive();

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
                Modal::new("confirm-remove", title)
                    .detail(detail)
                    .action(
                        Button::new("cancel-confirm")
                            .ghost()
                            .label(t!("common-cancel"))
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    )
                    .action(
                        Button::new("apply-confirm")
                            .map(|button| match destructive {
                                true => button.destructive(),
                                false => button.primary(),
                            })
                            .label(action)
                            .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
                    )
                    .on_dismiss(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .into_any_element()
    }
}
