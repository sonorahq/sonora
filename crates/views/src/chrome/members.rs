//! The Members panel of the right sidebar: who is in the Sonora Session or Spotify Jam the
//! listener is in, with the session's code and the way out of it. `state::Listening` and
//! `state::Devices` answer everything, and this only draws it.

use gpui::accesskit::Role;
use gpui::prelude::*;
use std::sync::Arc;

use gpui::{Context, Entity, Pixels, Render, SharedString, Window, div, px, svg};
use i18n::t;
use music::Contributor;
use music::connect::JamMember;
use router::Link as _;
use state::{Devices, Listening, Shelf, Sonora, member_account};
use ui::{ActiveTheme as _, Button, Glowing as _, Label, Smooth as _, Text, snapped};

use crate::chrome::{jam, session};
use crate::shared::account::account_page;

/// How many faces the summary shows before it counts the rest.
const FACES: usize = 6;
/// The ring round the face of whoever queued the song playing now, and the gap between it and
/// the face. Every face keeps the room for one, so the names line up whoever is ringed.
const PICK_RING: Pixels = px(1.5);
const PICK_GAP: Pixels = px(1.5);

/// What the panel lists: a Sonora Session first, since the two never play together, or else a
/// Jam on a provider with a device network the listener keeps on.
enum Gathering {
    Session {
        code: String,
        hosting: bool,
        reconnecting: bool,
    },
    Jam {
        owner: bool,
        link: Option<String>,
    },
}

pub(crate) struct Members {
    listening: Entity<Listening>,
    devices: Entity<Devices>,
}

impl Members {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let listening = Sonora::global(cx).listening.clone();
        let devices = Sonora::global(cx).devices.clone();
        cx.observe(&listening, |_, _, cx| cx.notify()).detach();
        cx.observe(&devices, |_, _, cx| cx.notify()).detach();
        // the face of whoever queued the song playing now is ringed, so a new song redraws
        let playback = Sonora::global(cx).playback.clone();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        Self { listening, devices }
    }

    /// The gathering the listener is in and the people in it, the host first.
    fn gathering(&self, cx: &gpui::App) -> Option<(Gathering, Vec<JamMember>)> {
        let listening = self.listening.read(cx);
        if let Some(room) = listening.room() {
            return Some((
                Gathering::Session {
                    code: room.code.clone(),
                    hosting: room.hosting(),
                    reconnecting: listening.reconnecting(),
                },
                session::people(room),
            ));
        }
        let devices = self.devices.read(cx);
        let jam = devices.jam().filter(|_| devices.available())?;
        Some((
            Gathering::Jam {
                owner: jam.owner,
                link: jam.link.clone(),
            },
            jam.members.clone(),
        ))
    }

    /// The buttons under the faces: the session's code to copy and the way out, or the Jam's.
    fn actions(&self, gathering: Gathering) -> Vec<Button> {
        let action = |id, icon, label| Button::new(id).ghost().small().icon(icon).label(label);
        match gathering {
            Gathering::Session { code, hosting, .. } => {
                let listening = self.listening.clone();
                vec![
                    // the code itself stays off screen, where anyone looking could read it
                    action("members-code", "icons/copy.svg", t!("devices-session-copy"))
                        .on_click(move |_, _, cx| session::copy_code(&code, cx)),
                    action(
                        "members-leave",
                        "icons/log-out.svg",
                        match hosting {
                            true => t!("devices-session-end"),
                            false => t!("devices-session-leave"),
                        },
                    )
                    .on_click(move |_, _, cx| {
                        listening.update(cx, |listening, cx| listening.leave(cx))
                    }),
                ]
            }
            Gathering::Jam { owner, link } => {
                let devices = self.devices.clone();
                let mut actions = Vec::new();
                if let Some(link) = link {
                    actions.push(
                        action("members-jam-copy", "icons/copy.svg", t!("devices-jam-copy"))
                            .on_click(move |_, _, cx| jam::copy_link(&link, cx)),
                    );
                }
                actions.push(
                    action(
                        "members-jam-leave",
                        "icons/log-out.svg",
                        match owner {
                            true => t!("devices-jam-end"),
                            false => t!("devices-jam-leave"),
                        },
                    )
                    .on_click(move |_, _, cx| devices.update(cx, |devices, cx| devices.leave(cx))),
                );
                actions
            }
        }
    }
}

impl Render for Members {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(snapped(theme.metrics.header, window))
            // The title starts where the queue's section labels do.
            .pl_4()
            .pr_2()
            .child(Label::new(t!("members-title")).eyebrow());
        let root = div()
            .id("members")
            .role(Role::Complementary)
            .aria_label(t!("members-title"))
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .child(header);

        let Some((gathering, people)) = self.gathering(cx) else {
            return root.child(
                Label::new(t!("members-empty"))
                    .vacant()
                    .spoken("members-empty")
                    .flex_1(),
            );
        };

        let count = people.len();
        let status = match &gathering {
            Gathering::Session {
                reconnecting: true, ..
            } => t!("devices-session-reconnecting"),
            Gathering::Session { .. } => t!("devices-session-people", count = count),
            Gathering::Jam { .. } => t!("devices-jam-people", count = count),
        };
        // whoever started the session or the Jam may send anyone else out of it
        let removable = matches!(
            gathering,
            Gathering::Session { hosting: true, .. } | Gathering::Jam { owner: true, .. }
        );
        let session = matches!(gathering, Gathering::Session { .. });
        let actions = self.actions(gathering);

        let devices = self.devices.clone();
        let listening = self.listening.clone();
        let picker = picked_by(cx).map(|added| added.id.clone());
        let ring = snapped(PICK_RING, window);
        let ring_gap = snapped(PICK_GAP, window);
        let rows = people.iter().enumerate().map(|(index, member)| {
            let picked = picker.as_deref() == Some(member_account(member));
            let id = member.id.clone();
            // the listener reads as "You", the way the list in a Jam names them
            let shown: SharedString = match member.you {
                true => t!("devices-jam-you"),
                false => SharedString::from(jam::name(member).to_owned()),
            };
            // the mark on the face is read out with the name
            let spoken = match member.provider.as_deref() {
                Some(slug) => {
                    let service = Sonora::global(cx)
                        .session
                        .read(cx)
                        .account(slug)
                        .map_or(slug, |(name, _)| name);
                    t!(
                        "members-listens-on",
                        name = shown.as_ref(),
                        service = service
                    )
                }
                None => shown.clone(),
            };
            // a Sonora Session names people by ids of its own, which lead to no account
            let page = match session {
                true => None,
                false => account_page(member_account(member), Shelf::Streaming, cx),
            };
            let devices = devices.clone();
            let listening = listening.clone();
            div()
                .id(SharedString::from(format!("member-{}", member.id)))
                .role(Role::ListItem)
                .aria_label(spoken)
                .aria_position_in_set(index + 1)
                .aria_size_of_set(count)
                .when(picked, |this| this.aria_description(t!("members-picked")))
                .flex()
                .items_center()
                .gap_2()
                .h(theme.metrics.row)
                .px_2()
                .smooth(theme.radius)
                .child(
                    div()
                        .flex_none()
                        .p(ring_gap)
                        .rounded_full()
                        .border(ring)
                        .border_color(match picked {
                            true => theme.primary,
                            false => gpui::transparent_black(),
                        })
                        .child(
                            div()
                                .relative()
                                .child(jam::face(member, theme.metrics.control_small))
                                .when_some(member.provider.as_deref(), |this, slug| {
                                    this.child(jam::mark(
                                        slug,
                                        theme.metrics.control_small,
                                        theme.sidebar,
                                        window,
                                        cx,
                                    ))
                                }),
                        ),
                )
                .child(
                    div().flex().flex_1().min_w_0().child(
                        div()
                            .id("member-name")
                            .min_w_0()
                            .when_some(page, |this, page| {
                                this.aria_label(shown.clone())
                                    .hover(|style| style.underline())
                                    .link(page)
                            })
                            .child(ui::ClippedText::new("name", shown)),
                    ),
                )
                .when(picked, |this| {
                    this.child(
                        svg()
                            .flex_none()
                            .path(icons::path("icons/music.svg"))
                            .size(theme.text(Text::Small))
                            .text_color(theme.primary),
                    )
                })
                .when(member.host, |this| {
                    this.child(jam::badge(
                        ("member-host", index),
                        t!("devices-jam-host"),
                        &theme,
                    ))
                })
                .when(removable && !member.host && !member.you, |this| {
                    this.child(
                        Button::new(("member-remove", index))
                            .small()
                            .name(t!("devices-jam-remove-member", name = jam::name(member)))
                            .label(t!("devices-jam-remove"))
                            .on_click(move |_, _, cx| match session {
                                true => listening.read(cx).kick(&id),
                                false => devices.read(cx).kick(&id),
                            }),
                    )
                })
                .glowed(theme.secondary_hover)
        });

        root.child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .items_center()
                .gap_2()
                .p_3()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .id("members-faces")
                        .role(Role::Label)
                        .aria_value(status.clone())
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1()
                        .max_w_full()
                        .child(jam::faces(
                            &people,
                            FACES,
                            theme.metrics.control,
                            0.,
                            window,
                            &theme,
                        ))
                        .child(
                            div()
                                .max_w_full()
                                .min_w_0()
                                .text_size(theme.text(Text::Small))
                                .text_color(theme.muted_foreground)
                                .child(ui::ClippedText::new("status", status)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .children(actions),
                ),
        )
        .child(
            div()
                .id("members-list")
                .role(Role::List)
                .aria_label(t!("members-title"))
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_2()
                .children(rows),
        )
    }
}

/// The people in the Sonora Session or Jam the listener is in, the host first, or none.
pub(crate) fn gathered(cx: &gpui::App) -> Vec<JamMember> {
    let sonora = Sonora::global(cx);
    if let Some(room) = sonora.listening.read(cx).room() {
        return session::people(room);
    }
    let devices = sonora.devices.read(cx);
    devices
        .jam()
        .filter(|_| devices.available())
        .map(|jam| jam.members.clone())
        .unwrap_or_default()
}

/// Who queued the song playing now, while the listener shares playback with someone else in a
/// Sonora Session or a Jam. Alone, the song is always the listener's own and names nobody.
pub(crate) fn picked_by(cx: &gpui::App) -> Option<Arc<Contributor>> {
    if gathered(cx).len() < 2 {
        return None;
    }
    Sonora::global(cx).playback.read(cx).shown_adder(cx)
}
