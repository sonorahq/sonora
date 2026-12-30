use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Window, div,
};
use i18n::t;
use music::features::TrackOpensDetails;
use router::Destination;
use state::{Playback, QueuePosition, Shelf, Sonora};
use ui::{ActiveTheme as _, Badge, ClippedText, Perch, Pinnable, Sparkle};

use crate::shared::ahead::LinkAhead as _;
use crate::shared::artist_links::ArtistLinks as _;
use crate::shared::pins::Pinned as _;
use crate::shared::transport::LikeButton;

/// Opens the track menu of the view that draws the details at the pointer's window position.
type OpenMenu<V> = fn(&mut V, Point<Pixels>, &mut Window, &mut Context<V>);

/// The playing track's title and artist links with its explicit badge and heart, the way the
/// player bar draws them beside its cover. A sparkle leads the title when smart shuffle
/// recommended the song. The fullscreen player draws the same block where the
/// bar has it, so the two read as one. Its two lines are spaced like a track row's stacked title
/// and artists. `centered` keeps the title centred without moving the
/// heart into it, and a right click on the title calls `open_menu`.
pub(crate) fn track_details<V: 'static>(
    track: Option<&music::Track>,
    playback: &Entity<Playback>,
    centered: bool,
    open_menu: OpenMenu<V>,
    cx: &mut Context<V>,
) -> gpui::Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let artists = theme.text(ui::Text::Small);
    let explicit = track.is_some_and(|track| track.explicit);
    let recommended = track.is_some()
        && playback
            .read(cx)
            .shown_queue(cx)
            .recommended(QueuePosition::Current, cx);
    let title = match track {
        Some(track) => {
            let name = SharedString::from(track.name.clone());
            let page = title_page(track, cx);
            div()
                .id("now-playing-track")
                .when_some(track.pin(), Pinnable::pin)
                .map(|this| match page {
                    Some(page) => this
                        .aria_label(name.clone())
                        .hover(|style| style.underline())
                        .link_ahead(page),
                    None => this.role(Role::Label).aria_value(name.clone()),
                })
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        window.prevent_default();
                        open_menu(this, event.position, window, cx);
                    }),
                )
                .child(
                    ClippedText::new("title", name)
                        .marquee()
                        .perch(Perch::Above),
                )
                .min_w_0()
        }
        None => div()
            .id("now-playing-album")
            .role(Role::Status)
            .aria_label(t!("player-nothing-playing"))
            .child(ClippedText::new("title", t!("player-nothing-playing")))
            .min_w_0()
            .text_color(muted),
    };
    let actions = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .when(explicit, |this| {
            this.child(div().flex_none().child(Badge::explicit()))
        })
        .child(LikeButton::new(track, playback, cx));
    let headline = match centered {
        true => {
            // Equal clearance on both sides keeps the title itself centered. Actions sit
            // outside its measured width and remain reachable even for a truncated title.
            let clearance = theme.metrics.control_small
                * match explicit {
                    true => 2.,
                    false => 1.,
                }
                + theme.metrics.pad;
            div().w_full().flex().justify_center().px(clearance).child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .min_h(theme.text(ui::Text::Body) * ui::STACKED_LEADING)
                    .when(recommended, |this| this.child(Sparkle::new()))
                    .child(title)
                    .child(
                        actions
                            .absolute()
                            .left(gpui::relative(1.))
                            .ml(theme.metrics.pad * 0.5)
                            .top_0()
                            .bottom_0(),
                    ),
            )
        }
        // The row is one line of the title tall, so the heart beside it reaches past it rather
        // than pushing the artist line down.
        false => div()
            .w_full()
            .flex()
            .min_w_0()
            .items_center()
            .h(theme.text(ui::Text::Body) * ui::STACKED_LEADING)
            .gap_1()
            .when(recommended, |this| this.child(Sparkle::new()))
            .child(title)
            .child(actions),
    };
    div()
        .flex()
        .flex_col()
        .line_height(gpui::relative(ui::STACKED_LEADING))
        .gap_1p5()
        // Both lines stretch to the block's width and centre their own content, since a line
        // centred by the block takes its whole text's width and runs past the block.
        .justify_center()
        .flex_1()
        .min_w_0()
        .child(headline)
        // A track with no artist, as a radio station is, keeps its title centred beside the cover
        .when_some(
            track.filter(|track| !track.artists.is_empty()),
            |this, track| {
                this.child(
                    ui::InlineLinks::artists(
                        "now-playing-artist",
                        &track.artist_refs,
                        track.artists.clone(),
                        muted,
                    )
                    .text_size(artists)
                    .when(centered, |this| this.justify_center())
                    .marquee(),
                )
            },
        )
}

/// The page the title of `track` opens: the song's own where its provider's songs stand on their
/// own or the song came out on no album, and its album otherwise. `None` for a song with neither,
/// such as a radio station's.
pub(crate) fn title_page(track: &music::Track, cx: &App) -> Option<Destination> {
    let id = track.id.as_ref().filter(|id| !id.is_station());
    let alone = id.is_some_and(|id| {
        Sonora::global(cx)
            .session
            .read(cx)
            .features_of(Shelf::of_track(id))
            .has::<TrackOpensDetails>()
    });
    match (&track.album_id, id) {
        (Some(album), _) if !alone => Some(Destination::Album(album.text().into())),
        (_, id) => id.map(|id| Destination::Song(id.to_string().into())),
    }
}
