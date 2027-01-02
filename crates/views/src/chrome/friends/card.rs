//! The card of a friend, a small version of their page on sono.rs: the banner, the picture, what they
//! play and what they played lately. A click on their row opens it beside the panel.

use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    Anchor, AnyElement, App, Context, Corners, Div, ElementId, HighlightStyle, MouseDownEvent,
    Pixels, SharedString, Stateful, Window, anchored, deferred, div, point, px, relative, svg,
};
use i18n::t;
use music::SongRef;
use state::{Friend, Glance, Person, PlayedSong, song_ref};
use ui::{
    ActiveTheme as _, Artwork, Avatar, Button, ClippedText, Dismiss, Emphasis, Emphasized as _,
    FORM_CONTEXT, FocusAfterFrame as _, FocusFallback, LEADING, Linger, Panorama, ReededGlass,
    Rising as _, Skeleton, Smooth as _, Text, clock, tabular,
};

use super::{Friends, State, plate};
use crate::chrome::comments::age as ago;

/// How wide the card is and how tall its banner, in controls.
const WIDTH: f32 = 10.;
const BANNER: f32 = 3.375;
/// The picture, in controls, how much of it lies over the banner, and the ring around it.
const PORTRAIT: f32 = 2.375;
const OVER: f32 = 0.55;
const RING: Pixels = px(5.);
/// The space between the edges of the card and what it holds.
const PAD: Pixels = px(16.);
/// How far a row that can be pressed lights up past its content.
const REACH: Pixels = px(8.);
/// The cover of the song at the top and those of the songs before it, in controls.
const COVER: f32 = 2.;
const PAST_COVER: f32 = 0.875;
/// How many of the latest songs show.
const PAST: usize = 3;
/// How many lines of what they wrote about themselves show.
const ABOUT: usize = 3;
/// The line that shows how far the song is, and how often it moves on.
const PROGRESS: Pixels = px(2.);
const BEAT: Duration = Duration::from_secs(1);

/// The card that is open.
pub(super) struct Opened {
    /// The name of the friend.
    pub(super) name: String,
    /// Where the top of the card belongs.
    top: Pixels,
    /// How far the row that opened it began from the right edge of the window.
    inset: Pixels,
    /// The id of that row if another press there closes the card.
    opener: Option<SharedString>,
}

/// The song in the first place of a card.
struct Lead<'a> {
    song: &'a PlayedSong,
    /// When it began, in milliseconds since the epoch.
    at: i64,
    /// Whether it plays now, and is not the last one they heard.
    live: bool,
}
/// The line around the card.
const EDGE: Pixels = px(1.);
/// How far the card stands from the panel and from the edges of the window, and how far the rows of the
/// panel are from its own edge.
const GAP: Pixels = px(8.);
const PANEL_INSET: Pixels = px(8.);

impl Friends {
    /// Closes the card if a press on the row called `row` opened it, and opens that of `person` beside
    /// the row otherwise.
    pub(super) fn toggle_card(
        &mut self,
        person: &Person,
        row: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.opened_by(row) {
            true => self.close_card(cx),
            false => self.open_card(person, row, Some(row.clone()), window, cx),
        }
    }

    /// Opens the card of `person` beside the row called `row`, and reads their page for it. A press on
    /// the row called `opener` closes it again.
    pub(super) fn open_card(
        &mut self,
        person: &Person,
        row: &SharedString,
        opener: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.rows.borrow().get(row).copied() else {
            return;
        };
        self.card = Some(Opened {
            name: person.name.clone(),
            top: row.top(),
            inset: window.viewport_size().width - row.left(),
            opener,
        });
        self.friends
            .update(cx, |friends, cx| friends.look_at(person, cx));
        self.card_focus.focus_after_frame(window, cx);
        // the line under the song moves on by itself
        self.beat = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
        cx.notify();
    }

    pub(super) fn close_card(&mut self, cx: &mut Context<Self>) {
        self.beat = None;
        if self.card.take().is_some() {
            cx.notify();
        }
    }

    /// Whether the row called `id` opened the card that is open.
    pub(super) fn opened_by(&self, id: &SharedString) -> bool {
        let opener = self.card.as_ref().and_then(|card| card.opener.as_ref());
        opener == Some(id)
    }

    /// The open card, or nothing once its person is no longer a friend. It stays at the height it
    /// opened at while the row of the friend moves.
    pub(super) fn card(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.card.is_none() && self.card_focus.is_focused(window) {
            window.defer(cx, FocusFallback::release);
        }
        let Opened {
            name,
            top,
            inset,
            opener,
        } = self.card.as_ref()?;
        let opener = opener.clone();
        let left = window.viewport_size().width - *inset;
        let state = self.friends.read(cx);
        let friend = (state.circle().friends.iter())
            .find(|friend| friend.person.name == *name)?
            .clone();
        let theme = *cx.theme();
        let radius = theme.radius;
        let body = div()
            .id("friend-card")
            .role(Role::Dialog)
            .aria_label(name.clone())
            .track_focus(&self.card_focus)
            .key_context(FORM_CONTEXT)
            .on_action(cx.listener(|this, _: &Dismiss, _, cx| {
                cx.stop_propagation();
                this.close_card(cx);
            }))
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                // the row closes it by itself
                let rows = this.rows.borrow();
                let row = opener.as_ref().and_then(|row| rows.get(row).copied());
                drop(rows);
                if !row.is_some_and(|row| row.contains(&event.position)) {
                    this.close_card(cx);
                }
            }))
            .occlude()
            .w(theme.metrics.control * WIDTH)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .smooth(radius)
            .border(EDGE)
            .border_color(theme.border)
            .shadow_lg()
            .child(self.portrayed(&friend, cx))
            .rising("friend-card-rise");
        Some(
            deferred(
                anchored()
                    .anchor(Anchor::TopRight)
                    .position(point(left - PANEL_INSET - GAP, *top))
                    .snap_to_window_with_margin(GAP)
                    .child(Linger::new("friend-card-linger", body)),
            )
            .into_any_element(),
        )
    }

    /// What the card of `friend` shows.
    fn portrayed(&self, friend: &Friend, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let state = self.friends.read(cx);
        let person = &friend.person;
        // a page read before the profile became private no longer shows
        let glance = person.open.then(|| state.page(&person.name)).flatten();
        let failed = person.open && state.page_failed(&person.name);
        let waiting = person.open && glance.is_none() && !failed;
        let page = (person.open)
            .then(|| state.member())
            .flatten()
            .map(|member| member.page_of(&person.name));
        let lead = match self.shown(&person.name) {
            Some(playing) => Some(Lead {
                song: &playing.song,
                at: playing.started,
                live: true,
            }),
            None => glance
                .and_then(|glance| glance.recent.first())
                .map(|past| Lead {
                    song: &past.song,
                    at: past.at,
                    live: false,
                }),
        };
        let below = theme.metrics.control * PORTRAIT * (1. - OVER);
        let about = glance.map_or("", |glance| glance.profile.about.trim());
        let naming = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .text_size(theme.text(Text::Heading))
                    .emphasis(Emphasis::Title)
                    .child(ClippedText::new("card-name", person.name.clone())),
            )
            .when(!person.status.is_empty(), |this| {
                this.child(
                    plate(cx)
                        .px_2p5()
                        .py_1()
                        .smooth(theme.radius)
                        .text_size(theme.text(Text::Label))
                        .line_height(relative(LEADING))
                        .child(
                            div()
                                .min_w_0()
                                .line_clamp(2)
                                .text_ellipsis()
                                .child(person.status.clone()),
                        ),
                )
            })
            .when(!about.is_empty(), |this| {
                this.child(
                    div()
                        .text_size(theme.text(Text::Label))
                        .line_height(relative(LEADING))
                        .text_color(theme.muted_foreground)
                        .line_clamp(ABOUT)
                        .text_ellipsis()
                        .child(about.to_owned()),
                )
            });
        let past = match glance {
            Some(glance) => self.past(glance, lead.as_ref(), cx),
            None if waiting => (0..PAST).map(|at| pending(at, PAST_COVER, cx)).collect(),
            None => Vec::new(),
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .map(|this| match person.open {
                true => this
                    .child(self.banner(friend, glance, cx))
                    .child(
                        div()
                            .absolute()
                            .top(theme.metrics.control * (BANNER - PORTRAIT * OVER))
                            .left(PAD)
                            .child(portrait(state, person, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .h(below)
                            .pt_2p5()
                            .px(PAD)
                            .children(self.asking_along(person, cx)),
                    ),
                // an empty banner would look like one that did not load
                false => this.child(
                    div()
                        .flex()
                        .items_start()
                        .justify_between()
                        .pt(PAD)
                        .px(PAD)
                        .child(portrait(state, person, cx))
                        .children(self.asking_along(person, cx)),
                ),
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .px(PAD)
                    .pt_2()
                    .pb(PAD)
                    .child(naming)
                    .when(waiting && lead.is_none(), |this| {
                        this.child(pending(PAST, COVER, cx))
                    })
                    .children(lead.map(|lead| self.leader(&lead, cx)))
                    .when(!past.is_empty(), |this| {
                        this.child(
                            div()
                                .id("card-past")
                                .role(Role::List)
                                .aria_label(t!("friends-past"))
                                .flex()
                                .flex_col()
                                .children(past),
                        )
                    })
                    .when(!person.open, |this| this.child(private(cx)))
                    .when(failed, |this| {
                        this.child(
                            div()
                                .id("card-failed")
                                .role(Role::Status)
                                .aria_label(t!("friends-page-failed"))
                                .text_size(theme.text(Text::Label))
                                .text_color(theme.muted_foreground)
                                .child(t!("friends-page-failed")),
                        )
                    })
                    .children(page.map(|page| {
                        Button::new("friend-card-page")
                            .secondary()
                            .label(t!("friends-page"))
                            .beside(
                                svg()
                                    .path(icons::path("icons/external-link.svg"))
                                    .size_3p5()
                                    .text_color(theme.muted_foreground),
                            )
                            .on_click(move |_, _, cx| cx.open_url(&page))
                    })),
            )
            .into_any_element()
    }

    /// The wide picture at the top, or glass in the colour of the person where they have none, with the
    /// ring of their picture cut out of it. With an older server it is plain until the page is read.
    fn banner(&self, friend: &Friend, glance: Option<&Glance>, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let state = self.friends.read(cx);
        let control = theme.metrics.control;
        let (width, height) = (control * WIDTH - EDGE * 2., control * BANNER);
        let radius = theme.radius - EDGE;
        let ring = control * PORTRAIT + RING * 2.;
        let corners = Corners {
            top_left: radius,
            top_right: radius,
            ..Corners::default()
        };
        let person = &friend.person;
        // the address and the place of the banner, once it is known whether there is one
        let known = match friend.banner_y {
            Some(place) => Some(small_banner(state, friend).map(|banner| (banner, place))),
            None => glance.map(|glance| {
                let banner = state.member()?.banner(glance.profile.banner.as_ref()?);
                Some((banner, glance.profile.banner_y))
            }),
        };
        let bare = matches!(known, Some(None));
        let banner = known.flatten().map(|(banner, place)| {
            Panorama::new(banner, width, height)
                .place(f32::from(place) / 100.)
                .corners(corners)
        });
        let glass = bare.then(|| {
            let picture = picture_of(state, person);
            ReededGlass::new(person.name.clone(), picture, width, height).corners(corners)
        });
        div()
            .relative()
            .h(height)
            .overflow_hidden()
            .smooth_t(radius)
            .bg(theme.muted)
            .children(banner)
            .children(glass)
            .child(
                div()
                    .absolute()
                    .top(control * (BANNER - PORTRAIT * OVER) - RING)
                    .left(PAD - RING)
                    .size(ring)
                    .rounded_full()
                    .bg(theme.popover),
            )
    }

    /// The button that asks `person` into the listener's Session, or joins theirs if they asked first.
    /// It is missing for a friend without a Sonora app, who cannot join one.
    fn asking_along(&self, person: &Person, cx: &App) -> Option<Button> {
        let (friends, name) = (self.friends.clone(), person.name.clone());
        let state = friends.read(cx);
        let mut invites = state.circle().invites.iter();
        let joins = invites.any(|invite| invite.person.name == name);
        let invited = state.invited(&name);
        if !joins && !state.can_invite(&name) {
            return None;
        }
        let button = Button::new("friend-card-invite")
            .small()
            .disabled(state.changing(&name) || (invited && !joins));
        Some(match (joins, invited) {
            (true, _) => button
                .primary()
                .icon("icons/users-round-collaboration.svg")
                .label(t!("friends-join"))
                .on_click(move |_, _, cx| {
                    friends.update(cx, |friends, cx| friends.join(&name, cx));
                }),
            (false, true) => button
                .secondary()
                .icon("icons/check.svg")
                .label(t!("friends-invited")),
            (false, false) => button
                .secondary()
                .icon("icons/users-round-collaboration.svg")
                .name(t!("friends-invite"))
                .label(t!("friends-invite-send"))
                .tooltip("friends-invite")
                .on_click(move |_, _, cx| {
                    friends.update(cx, |friends, cx| friends.invite(&name, cx));
                }),
        })
    }

    /// The song they play now with how far it is, or the last one with how long ago it was.
    fn leader(&self, lead: &Lead, cx: &App) -> AnyElement {
        let theme = *cx.theme();
        let Lead { song, at, live } = *lead;
        let title = SharedString::from(song.name.clone());
        let far = live.then(|| far(at, song.duration_ms)).flatten();
        let time = |time| {
            div()
                .flex_none()
                .text_size(theme.text(Text::Small))
                .text_color(theme.muted_foreground)
                .font_features(tabular())
                .child(clock(time))
        };
        let mut beneath = credits(song.artists.iter().map(|artist| artist.name.as_str()));
        if !live {
            beneath = format!("{beneath} · {}", ago(Some(at / 1000)));
        }
        let row = pressable("card-lead", cx)
            .gap_3()
            .child(Artwork::new(song.cover.clone()).size(theme.metrics.control * COVER))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .min_w_0()
                            .emphasis(Emphasis::Title)
                            .child(ClippedText::new("card-title", title.clone())),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(theme.text(Text::Label))
                            .text_color(theme.muted_foreground)
                            .child(ClippedText::new("card-artists", beneath)),
                    )
                    .children(far.map(|(over, length)| {
                        let line = div()
                            .flex_1()
                            .h(PROGRESS)
                            .rounded_full()
                            .bg(theme.control)
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(over.div_duration_f32(length)))
                                    .rounded_full()
                                    .bg(theme.progress_bar),
                            );
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(time(over))
                            .child(line)
                            .child(time(length))
                    })),
            );
        self.linked(row, title, song_ref(song), cx)
    }

    /// The rows of the songs they played last, one of each album and none of the album of `lead`, so
    /// no cover shows twice.
    fn past(&self, glance: &Glance, lead: Option<&Lead>, cx: &App) -> Vec<AnyElement> {
        let theme = *cx.theme();
        let now = jiff::Timestamp::now().as_millisecond();
        let mut seen: Vec<_> = lead.map(|lead| release(lead.song)).into_iter().collect();
        let songs = glance.recent.iter().filter(|past| {
            let release = release(&past.song);
            let new = !seen.contains(&release);
            if new {
                seen.push(release);
            }
            new
        });
        songs
            .take(PAST)
            .enumerate()
            .map(|(at, past)| {
                let song = &past.song;
                let artists = credits(song.artists.iter().map(|artist| artist.name.as_str()));
                let line = format!("{}  {artists}", song.name);
                let quiet = HighlightStyle {
                    color: Some(theme.muted_foreground),
                    ..HighlightStyle::default()
                };
                let row = pressable(("card-past", at), cx)
                    .gap_2p5()
                    .text_size(theme.text(Text::Label))
                    .child(
                        Artwork::new(song.cover.clone()).size(theme.metrics.control * PAST_COVER),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            ClippedText::new("card-past-song", line.clone())
                                .highlights([(song.name.len()..line.len(), quiet)]),
                        ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(theme.text(Text::Small))
                            .text_color(theme.muted_foreground)
                            .font_features(tabular())
                            .child(age(now - past.at)),
                    );
                self.linked(row, line.into(), song_ref(song), cx)
            })
            .collect()
    }

    /// Makes `row` open the album of `song`, unless the listener's provider has no such song.
    pub(super) fn linked(
        &self,
        row: Stateful<Div>,
        name: SharedString,
        song: Option<SongRef>,
        cx: &App,
    ) -> AnyElement {
        let song = song.filter(|song| self.finder.read(cx).leads(song, cx));
        let lit = cx.theme().secondary_hover;
        match song {
            Some(song) => self
                .leading(row, name, &song)
                .hover(move |this| this.bg(lit))
                .into_any_element(),
            None => row.role(Role::Label).aria_label(name).into_any_element(),
        }
    }
}

/// A row whose content keeps the edge of the card while its highlight reaches past it.
fn pressable(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .mx(-REACH)
        .px(REACH)
        .py_1()
        .smooth(cx.theme().radius - REACH / 2.)
}

/// A row that keeps the place of a song with a cover of `cover` controls until the page is read.
fn pending(at: usize, cover: f32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let cover = theme.metrics.control * cover;
    pressable(("card-pending", at), cx)
        .gap_2p5()
        .child(
            Skeleton::new()
                .size(cover)
                .smooth(theme.cover_radius(cover)),
        )
        .child(Skeleton::new().h(theme.text(Text::Tiny)).w(relative(0.5)))
        .into_any_element()
}

/// Says that a profile is private, in the row its history would begin with.
fn private(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    div()
        .id("card-private")
        .role(Role::Label)
        .aria_label(t!("friends-private"))
        .flex()
        .items_center()
        .gap_2()
        .text_size(theme.text(Text::Label))
        .text_color(muted)
        .child(
            svg()
                .path(icons::path("icons/lock.svg"))
                .size(theme.text(Text::Large))
                .text_color(muted),
        )
        .child(t!("friends-private"))
}

/// The large picture of `person`, or the face their name picks.
fn portrait(friends: &State, person: &Person, cx: &App) -> AnyElement {
    let size = cx.theme().metrics.control * PORTRAIT;
    Avatar::person(person.name.clone(), picture_of(friends, person))
        .size(size)
        .into_any_element()
}

/// The address of the small banner of `friend`, if they have one.
pub(super) fn small_banner(friends: &State, friend: &Friend) -> Option<String> {
    Some(friends.member()?.small_banner(friend.banner.as_ref()?))
}

/// The address of the picture of `person`, if they have one.
fn picture_of(friends: &State, person: &Person) -> Option<String> {
    Some(friends.member()?.face(person.face.as_ref()?))
}

/// How far a song that began at `started` is and how long it is, or nothing if its length is unknown.
fn far(started: i64, length: u64) -> Option<(Duration, Duration)> {
    let over = jiff::Timestamp::now().as_millisecond() - started;
    let over = (over.max(0) as u64).min(length);
    (length > 0).then(|| (Duration::from_millis(over), Duration::from_millis(length)))
}

/// What tells the release of `song` from others: its artist with the album, or with the title when
/// the album is unknown.
pub(super) fn release(song: &PlayedSong) -> (&str, &str) {
    let artist = (song.artists.first()).map_or("", |artist| artist.name.as_str());
    let name = match song.album.is_empty() {
        true => &song.name,
        false => &song.album,
    };
    (artist, name)
}

fn credits<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.collect::<Vec<_>>().join(", ")
}

/// How long ago something was, in its largest unit.
pub(super) fn age(milliseconds: i64) -> SharedString {
    let minutes = (milliseconds / 60_000).max(1);
    match minutes {
        ..60 => t!("friends-age-minutes", count = minutes),
        60..1440 => t!("friends-age-hours", count = minutes / 60),
        1440..10080 => t!("friends-age-days", count = minutes / 1440),
        _ => t!("friends-age-weeks", count = minutes / 10080),
    }
}
