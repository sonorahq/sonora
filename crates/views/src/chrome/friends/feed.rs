//! The songs the friends played lately, below everyone in the Friends panel.

use std::collections::HashSet;

use gpui::prelude::*;
use gpui::{AnyElement, Context, MouseButton, MouseDownEvent, SharedString, Window, div};
use state::{Echo, Sonora, song_ref};
use ui::{ActiveTheme as _, Artwork, ClippedText, Text, snapped};

use super::card::{age, release};
use super::{COVER, Friends, cornered, face_sized};
use crate::chrome::jam;
use crate::chrome::sidebar_left::section_toggle;

impl Friends {
    /// The rows of `feed` with their keys. What a friend plays now stands in their own row already, so
    /// the latest entry of a friend is left out while they are still on the same album.
    pub(super) fn echoes(&self, feed: &[Echo]) -> Vec<(SharedString, Echo)> {
        let mut met = HashSet::new();
        let echoes = feed.iter().filter(|echo| {
            let name = echo.person.name.as_str();
            let now = self.shown(name).filter(|_| met.insert(name));
            now.is_none_or(|now| release(&now.song) != release(&echo.past.song))
        });
        echoes.map(|echo| (key(echo), echo.clone())).collect()
    }

    /// The title of the section, which folds its rows away and brings them back.
    pub(super) fn feed_toggle(&self, cx: &mut Context<Self>) -> AnyElement {
        let settings = Sonora::global(cx).settings.clone();
        let open = settings.read(cx).friends_feed_open();
        section_toggle("friends-feed-toggle", "friends-past", open, cx)
            .on_click(cx.listener(move |_, _, _, cx| {
                settings.update(cx, |settings, cx| settings.set_friends_feed_open(!open, cx));
                cx.notify();
            }))
            .into_any_element()
    }

    /// Draws the songs in `echoes`. Each opens its album, and the menu of a right click leads to
    /// the card of the friend.
    pub(super) fn feed(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = *cx.theme();
        let now = jiff::Timestamp::now().as_millisecond();
        // smaller than the friends above, who are what the panel is for
        let size = theme.metrics.control;
        let small = snapped(size * COVER, window);
        let rows = self.echoes.rows.rows().into_iter().map(|(echo, _)| {
            let (person, song) = (&echo.person, &echo.past.song);
            let player = face_sized(self.friends.read(cx), person, small);
            let cover = div()
                .relative()
                .flex_none()
                .child(Artwork::new(song.cover.clone()).size(size))
                .child(cornered(player, small, small / 2., window, cx));
            let beneath = div()
                .flex()
                .gap_1()
                .text_size(theme.text(Text::Tiny))
                .text_color(theme.muted_foreground)
                .child(
                    div()
                        .min_w_0()
                        .child(ClippedText::new("echo-friend", person.name.clone())),
                )
                .child(
                    div()
                        .flex_none()
                        .child(format!("· {}", age(now - echo.past.at))),
                );
            let naming = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .text_size(theme.text(Text::Label))
                .text_color(theme.muted_foreground)
                .child(ClippedText::new("echo-song", song.name.clone()))
                .child(beneath);
            let id = SharedString::from(format!("echo-{}", key(&echo)));
            let (pressed, row) = (person.clone(), id.clone());
            let row = jam::panel_row(id.clone(), cx)
                .gap_3()
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.open_menu(&pressed, event.position, Some(row.clone()), cx);
                    }),
                )
                .child(cover)
                .child(naming);
            let spoken = format!("{} · {}", song.name, person.name);
            let row = self.linked(row, spoken.into(), song_ref(song), cx);
            self.opening(id, row)
        });
        rows.collect()
    }
}

/// What tells an entry from the others for as long as it is on show.
fn key(echo: &Echo) -> SharedString {
    let Echo { person, past } = echo;
    format!("{}-{}-{}", person.name, past.at, past.song.name).into()
}
