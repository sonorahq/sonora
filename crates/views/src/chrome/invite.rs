//! The dialog that invites friends to the Sonora Session the listener is in. `state::Friends` says
//! when it is open and sends the invitations, and this only draws it.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, Render, Window, div};
use i18n::t;
use input::ShowFriends;
use state::{Friends, FriendsState, Person, Sonora};
use ui::{ActiveTheme as _, Button, ClippedText, Label, Modal, ModalFocus};

use crate::chrome::friends::face;
use crate::shared::overlay::Overlay;

/// How wide the dialog stands and how tall it grows before the friends scroll, in covers.
const WIDTH: f32 = 3.;
const HEIGHT: f32 = 4.;

/// The friends of the listener with a button each that invites them. It stays open after an
/// invitation, so several friends can be invited in a row.
pub(crate) struct SessionInvite {
    friends: Entity<Friends>,
    focus: ModalFocus,
}

impl SessionInvite {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let friends = Sonora::global(cx).friends.clone();
        cx.observe(&friends, |_, _, cx| cx.notify()).detach();
        Self {
            friends,
            focus: ModalFocus::new(cx),
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.release(window, cx);
        self.friends
            .update(cx, |friends, cx| friends.show_invite(false, cx));
    }

    /// Every friend who can be invited, by name. The account lists those who listen first, which would move the rows
    /// under the pointer.
    fn rows(&self, cx: &App) -> Vec<AnyElement> {
        let theme = cx.theme();
        let state = self.friends.read(cx);
        let mut people: Vec<&Person> = state.invitable().collect();
        people.sort_by_cached_key(|person| person.name.to_lowercase());
        let count = people.len();
        let rows = people.into_iter().enumerate();
        rows.map(|(index, person)| {
            let invited = state.invited(&person.name);
            let (friends, name) = (self.friends.clone(), person.name.clone());
            let invite = Button::new(("session-invite-send", index))
                .small()
                .secondary()
                // both labels stand in the same width, so the buttons line up
                .reserve([t!("friends-invite-send"), t!("friends-invited")])
                .map(|button| match invited {
                    true => button.label(t!("friends-invited")),
                    false => button
                        .name(t!("friends-invite-person", name = person.name.as_str()))
                        .label(t!("friends-invite-send")),
                })
                .disabled(invited || state.changing(&person.name))
                .on_click(move |_, _, cx| {
                    friends.update(cx, |friends, cx| friends.invite(&name, cx))
                });
            div()
                .id(("session-invite-friend", index))
                .role(Role::ListItem)
                .aria_label(person.name.clone())
                .aria_position_in_set(index + 1)
                .aria_size_of_set(count)
                .flex()
                .items_center()
                .gap_3()
                .h(theme.metrics.list_row)
                .child(face(state, person, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(ClippedText::new("name", person.name.clone())),
                )
                .child(div().flex_none().child(invite))
                .into_any_element()
        })
        .collect()
    }
}

impl Overlay for SessionInvite {
    fn open(&self, _: &Window, cx: &App) -> bool {
        self.friends.read(cx).invite_shown()
    }
}

impl Render for SessionInvite {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.friends.read(cx);
        if !state.invite_shown() {
            self.focus.leave(window, cx);
            return div().into_any_element();
        }
        let reading = state.state();
        let alone = state.circle().friends.is_empty();
        let nobody = state.invitable().next().is_none();
        self.focus.enter(window, cx);
        let cover = cx.theme().metrics.cover;

        let modal = Modal::new("session-invite", t!("friends-invite-menu"))
            .focus(self.focus.handle())
            .w(cover * WIDTH)
            .max_h(cover * HEIGHT)
            .close_button()
            .on_dismiss(cx.listener(|this, _, window, cx| this.close(window, cx)));
        let vacancy = match reading {
            FriendsState::Failed => Some(t!("friends-failed")),
            FriendsState::Ready if alone => Some(t!("friends-empty")),
            FriendsState::Ready if nobody => Some(t!("friends-invite-nobody")),
            FriendsState::Loading | FriendsState::Ready => None,
        };
        if let Some(vacancy) = vacancy {
            return modal
                .child(
                    Label::new(vacancy)
                        .vacant()
                        .status("session-invite-vacancy"),
                )
                .when(reading == FriendsState::Ready, |modal| {
                    modal.action(
                        Button::new("session-invite-add")
                            .primary()
                            .label(t!("friends-add"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close(window, cx);
                                window.dispatch_action(Box::new(ShowFriends), cx);
                            })),
                    )
                })
                .into_any_element();
        }
        modal
            .child(
                div()
                    .id("session-invite-friends")
                    .role(Role::List)
                    .aria_label(t!("friends-title"))
                    .flex()
                    .flex_col()
                    .children(self.rows(cx)),
            )
            .into_any_element()
    }
}
