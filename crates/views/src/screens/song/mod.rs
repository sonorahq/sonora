mod chips;
mod comments;
mod credits;
mod description;
mod fans;
mod fine_print;
mod place;
mod rail;
mod waveform;
mod yours;

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Div, Entity, MouseDownEvent, Pixels,
    Point, Render, SharedString, WeakEntity, Window, div, relative, rems,
};
use i18n::t;
use input::ToggleComments;
use music::features::Radio;
use music::{Lyrics, Track};
use router::Destination;
use state::{
    LyricsState, Origin, Outcome, Peek, Playback, PlaybackState, Shelf, SongDetail,
    SongPageChanged, Sonora, Spot, Toasts,
};
use ui::{
    ActiveTheme as _, Avatar, Button, Card, InlineLink, InlineLinks, Menu, MenuItem, Picker,
    Popovers, Popup, Room, Scrollbar, Text, clock,
};

use self::chips::Chips;
use self::comments::CommentsPreview;
use self::credits::Credits;
use self::description::Description;
use self::fans::FansBoard;
use self::fine_print::FinePrint;
use self::place::Place;
use self::rail::Rail;
use self::waveform::Waveform;
use self::yours::Yours;
use crate::chrome::Chrome;
use crate::shared::ahead::rest;
use crate::shared::artist_links::ArtistLinks as _;
use crate::shared::cover_viewer::CoverViewer;
use crate::shared::hero::{
    ACTION_GAP, HeroMetaStrip, HeroPlayButton, PageHero, copyright_notice, release_date_label,
};
use crate::shared::likers::liked_by;
use crate::shared::menus::ItemMenu;
use crate::shared::page::Page;
use crate::shared::picks::{Picks, Shape};
use crate::shared::pins::Pinned as _;
use crate::shared::shelved::{Shelved, routed};
use crate::shared::stage::Stage;
use crate::shared::text::short;
use crate::shared::trouble;

/// How much of the page's width the narrower column takes, beside the one that leads.
const SIDE: f32 = 0.36;
/// The gap between the page's two columns and between its sections, in rems.
const GUTTER: f32 = 2.5;
/// How narrow the line of who liked the song may get beside the hero's buttons, in rems,
/// before it wraps under them.
const LIKERS: f32 = 14.;
/// How many rows stand in for the page's lists while it loads.
const PENDING_ROWS: usize = 5;
/// How large the artist's face in the hero is against the small text it leads.
const ARTIST_FACE: f32 = 1.5;
/// How many rows a column of the songs like this one holds, fewer than a deck's usual five so
/// the section does not outweigh the page.
const SIMILAR_ROWS: usize = 3;
/// The icon of showing a local song's file in its folder.
const REVEAL_ICON: &str = "icons/folder-open.svg";

/// A song's own page. Under the hero one column leads with what the song belongs to, its album
/// or what its uploader wrote, and a narrower one beside it names who made it and who listens
/// to it. A section shows only when the provider gave something for it, and the facts few
/// listeners look for close the page as small print.
pub(crate) struct SongView {
    detail: Entity<SongDetail>,
    playback: Entity<Playback>,
    scrollbar: Entity<Scrollbar>,
    track_menu: ItemMenu,
    /// The song whose menu is open, and where the pointer asked for it.
    context_menu: Option<(Menued, Point<Pixels>)>,
    /// Which page of the songs like this one shows.
    similar_page: usize,
    /// How often the history holds the open song and when last, kept so the history is not
    /// searched every frame.
    plays: Option<(usize, i64)>,
    popovers: Popovers,
    cover_viewer: Entity<CoverViewer>,
    waveform: Entity<Waveform>,
    /// The songs of the open song's album, kept so the list of them is not copied every frame.
    album: Rc<Vec<Track>>,
    me: WeakEntity<Self>,
}

impl SongView {
    fn language_label(code: &str) -> SharedString {
        match code {
            "ar" => t!("language-ar"),
            "de" => t!("language-de"),
            "en" => t!("language-en"),
            "es" => t!("language-es"),
            "fr" => t!("language-fr"),
            "hi" => t!("language-hi"),
            "it" => t!("language-it"),
            "ja" => t!("language-ja"),
            "ko" => t!("language-ko"),
            "pt" => t!("language-pt"),
            "ru" => t!("language-ru"),
            "tr" => t!("language-tr"),
            "uk" => t!("language-uk"),
            "zh" => t!("language-zh"),
            "zxx" => t!("language-zxx"),
            _ => SharedString::from(code.to_owned()),
        }
    }

    pub(crate) fn new(
        detail: Entity<SongDetail>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&detail, |this, detail, _: &SongPageChanged, cx| {
            this.scrollbar
                .read(cx)
                .scroll()
                .set_offset(gpui::Point::default());
            this.context_menu = None;
            this.similar_page = 0;
            this.count_plays(cx);
            this.album = Rc::new(
                detail
                    .read(cx)
                    .album()
                    .map(|album| album.tracks.clone())
                    .unwrap_or_default(),
            );
        })
        .detach();
        cx.observe(&detail, |_, _, cx| cx.notify()).detach();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        let downloads = Sonora::global(cx).downloads.clone();
        cx.observe(&downloads, |_, _, cx| cx.notify()).detach();
        let history = Sonora::global(cx).history.clone();
        cx.observe(&history, |this, _, cx| {
            this.count_plays(cx);
            cx.notify();
        })
        .detach();
        let reposts = Sonora::global(cx).reposts.clone();
        cx.observe(&reposts, |_, _, cx| cx.notify()).detach();
        // the comments button lights while the panel shows this song's comments
        let comments = Sonora::global(cx).comments.clone();
        cx.observe(&comments, |_, _, cx| cx.notify()).detach();
        let settings = Sonora::global(cx).settings.clone();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let me = cx.entity_id();
        let playlist_scrollbar = cx.new(|_| Scrollbar::inset().watching(me));
        let cover_viewer = cx.new(CoverViewer::new);
        // The hero cover hides while the viewer shows it, until the cover lands back on it.
        cx.observe(&cover_viewer, |_, _, cx| cx.notify()).detach();

        let waveform = cx.new(|cx| Waveform::new(detail.clone(), playback.clone(), cx));

        Self {
            waveform,
            detail,
            playback,
            scrollbar: cx.new(|_| Scrollbar::new(gpui::ScrollHandle::new()).watching(me)),
            track_menu: ItemMenu::new(playlist_scrollbar, cx),
            context_menu: None,
            similar_page: 0,
            plays: None,
            popovers: Popovers::default(),
            cover_viewer,
            album: Rc::default(),
            me: cx.weak_entity(),
        }
    }

    /// Counts the open song's plays in the history again.
    fn count_plays(&mut self, cx: &mut Context<Self>) {
        self.plays = self
            .detail
            .read(cx)
            .id()
            .and_then(|id| Sonora::global(cx).history.read(cx).plays_of(id));
    }

    /// The cover the hero shows for `track`: its album's large cover, or for a local track its
    /// own embedded art first.
    fn cover(&self, track: &Track, cx: &App) -> Option<String> {
        let album_cover = self
            .detail
            .read(cx)
            .album()
            .and_then(|album| album.album.cover_large.clone());
        // A local track's own embedded art is already full size and can differ from its album's,
        // which is only the first track's art, so it wins over the album's.
        let local = track.id.as_ref().is_some_and(music::TrackId::is_local)
            || track
                .cover
                .as_ref()
                .is_some_and(|url| url.starts_with("file://"));
        match local {
            true => track.cover.as_deref().map(str::to_owned).or(album_cover),
            false => album_cover.or_else(|| track.cover.as_deref().map(str::to_owned)),
        }
    }

    /// Opens the song's `large` cover in the viewer.
    fn open_cover_viewer(
        &mut self,
        owner: Option<Shelved>,
        title: SharedString,
        large: String,
        cx: &mut Context<Self>,
    ) {
        self.cover_viewer.update(cx, |viewer, cx| {
            viewer.open(owner, title, large, false, cx);
        });
    }

    /// The song's hero: who it is by, the album it is on, when it came out, how long it runs
    /// and how often it was played, over `actions`, its row of buttons.
    fn hero(&self, track: &Track, actions: Div, cx: &Context<Self>) -> PageHero {
        let theme = *cx.theme();
        let cover = self.cover(track, cx);

        // the lead artist's face, where the page found one, ahead of the names
        let portrait = track
            .artist_refs
            .first()
            .and_then(|artist| artist.id.as_ref())
            .and_then(|id| self.detail.read(cx).portraits().get(&id.to_string()))
            .cloned();
        let mut meta = HeroMetaStrip::new().item(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .min_w_0()
                .children(portrait.map(|portrait| {
                    Avatar::new(Some(portrait)).size(theme.text(Text::Small) * ARTIST_FACE)
                }))
                .child(InlineLinks::artists(
                    "song-artists",
                    &track.artist_refs,
                    track.artists.clone(),
                    theme.muted_foreground,
                )),
        );
        if let Some(album) = self.album_link(track, cx) {
            meta = meta.item(album);
        }
        if let Some(release) = self.release_label(track, cx) {
            meta = meta.text(release);
        }
        meta = meta.text(clock(track.duration));
        if let Some(streams) = self.detail.read(cx).playcount() {
            let shown = short(streams);
            meta = meta.text(t!(
                "song-streams-count",
                count = streams,
                shown = shown.as_ref()
            ));
        }

        let pin = track.pin().map(|pin| pin.cover(cover.clone()));
        let view = self.me.clone();
        let view_cover = cover.clone().map(|cover| {
            let view = self.me.clone();
            let owner = track.id.as_ref().map(Shelved::track);
            let title = SharedString::from(track.name.clone());
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| {
                    this.open_cover_viewer(owner.clone(), title.clone(), cover.clone(), cx);
                })
                .ok();
            }
        });

        PageHero::new("song-hero", track.name.clone())
            .pin(pin)
            .when(cover.is_some() && Stage::shown(cx), PageHero::shadowed)
            .cover(cover)
            .cover_away(self.cover_viewer.read(cx).is_open())
            .when_some(view_cover, |hero, on_cover| hero.on_cover_click(on_cover))
            .eyebrow(t!("song-eyebrow"))
            .meta(meta)
            .actions(actions)
            .explicit(track.explicit)
            .drag_start(move |event, window, cx| {
                window.prevent_default();
                view.update(cx, |this, cx| this.open_menu(Menued::Song, event, cx))
                    .ok();
            })
    }

    /// The hero's row of buttons, which play, like, repost and discuss the song, start its
    /// station and show a local song's file, and the line of who liked it when the row has no
    /// room for it, which then goes under the hero. The buttons the row has no room for leave
    /// it, the station and the repost first, since the song's menu offers both, as it then
    /// offers the file. Play, the heart and More always show. `panel` is whether the window has
    /// room for the right sidebar, which the comments open in.
    fn actions(
        &self,
        track: &Track,
        panel: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> (Div, Option<AnyElement>) {
        let gap = ACTION_GAP.to_pixels(window.rem_size());
        let play = HeroPlayButton::new("play-song", vec![track.clone()], self.playback.clone());
        let like = self.like_button(track, cx);

        let taken = play.width(window)
            + gap
            + Button::width(std::iter::empty::<SharedString>(), window)
            + like
                .as_ref()
                .map_or(Pixels::ZERO, |like| like.measure(window) + gap);
        let width = Page::content_width(window, cx.theme().metrics.inset * 2., cx);
        let mut spare = PageHero::room(width, window, cx) - taken;
        let mut fits = |button: Option<Button>| {
            let button = button?;
            let wide = button.measure(window) + gap;
            (wide <= spare).then(|| {
                spare -= wide;
                button
            })
        };
        // comments that cannot open, for want of the sidebar, are the first to leave
        let mut comments = self.comments_button(track, panel, cx);
        let opening = fits(comments.take_if(|_| panel));
        let repost = fits(self.repost_button(track, cx));
        let radio = fits(self.radio_button(track, cx));
        let comments = opening.or_else(|| fits(comments));
        let reveal = fits(Self::reveal_button(track));
        let overflow = Picker::icon("song-overflow", &self.popovers, "icons/ellipsis.svg")
            .tooltip("common-more")
            .large()
            .left()
            .menu(self.overflow(track, reveal.is_none(), cx));

        let mut likers = self.likers(track, cx);
        let beside = spare >= rems(LIKERS).to_pixels(window.rem_size()) + gap;
        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(ACTION_GAP)
            .child(play)
            .children(like)
            .children(repost)
            .children(comments)
            .children(radio)
            .children(reveal)
            .child(overflow)
            .children(likers.take_if(|_| beside).map(|line| {
                div()
                    .flex_1()
                    .min_w(rems(LIKERS))
                    .pl(ACTION_GAP)
                    .child(line)
            }));
        (row, likers)
    }

    /// The song's album as the link that opens it, or `None` for a song that came out on none.
    fn album_link(&self, track: &Track, cx: &Context<Self>) -> Option<InlineLinks> {
        let id = track.album_id.as_ref()?;
        let name = self.album_name(track, cx)?;
        Some(
            InlineLinks::new(
                "song-album",
                [InlineLink::new(name.clone(), Some(id.text().into()))],
                name,
                cx.theme().muted_foreground,
            )
            .on_click(|id, cx| router::navigate(Destination::Album(id), cx))
            .on_rest(|id, resting, cx| rest(Peek::Album(routed(&id)), Spot::Link, resting, cx)),
        )
    }

    /// What the song's album is called, as the album itself says once it has been read.
    fn album_name(&self, track: &Track, cx: &Context<Self>) -> Option<SharedString> {
        let name = match self.detail.read(cx).album() {
            Some(detail) => detail.album.name.trim(),
            None => track.album.trim(),
        };
        (!name.is_empty()).then(|| SharedString::from(name.to_owned()))
    }

    /// The menu behind the hero's More button: the song's own, then what only its page offers.
    /// `revealing` adds showing a local song's file, for when its button left the row.
    fn overflow(&self, track: &Track, revealing: bool, cx: &Context<Self>) -> Menu {
        let menu = self.track_menu.for_track(track, cx);
        let reveal = local_file(track).filter(|_| revealing).map(|path| {
            MenuItem::new("song-reveal", t!("song-show-in-folder"))
                .icon(REVEAL_ICON)
                .on_click(move |_, _, cx| cx.reveal_path(&path))
        });
        let copy = Sonora::global(cx)
            .settings
            .read(cx)
            .lyrics_enabled()
            .then(|| self.copy_lyrics(cx));
        if reveal.is_none() && copy.is_none() {
            return menu;
        }
        menu.item(MenuItem::separator("song-page-actions"))
            .items(reveal)
            .items(copy)
    }

    /// The menu's line that copies the song's lyrics, greyed while they are still being found.
    fn copy_lyrics(&self, cx: &Context<Self>) -> MenuItem {
        let detail = self.detail.clone();
        let loading = detail.read(cx).lyrics_loading();
        let copy = MenuItem::new(
            "song-copy-lyrics",
            match loading {
                true => t!("lyrics-loading"),
                false => t!("lyrics-copy"),
            },
        )
        .icon("icons/copy.svg")
        .on_click(move |_, _, cx| {
            detail.update(cx, |detail, cx| {
                detail.load_lyrics(
                    |result, cx| match result {
                        Ok(sheet) => copy_lyrics(sheet, cx),
                        Err(LyricsState::Instrumental) => {
                            Toasts::show(Outcome::Info, "lyrics-instrumental", cx)
                        }
                        Err(LyricsState::Failed(_)) => {
                            Toasts::show(Outcome::Failed, "lyrics-failed", cx)
                        }
                        Err(_) => Toasts::show(Outcome::Info, "lyrics-missing", cx),
                    },
                    cx,
                );
            });
        });
        match loading {
            true => copy.disabled(),
            false => copy,
        }
    }

    /// The button that shows a local song's file in the system's file manager. `None` for a song
    /// that is not a file on disk.
    fn reveal_button(track: &Track) -> Option<Button> {
        let path = local_file(track)?;
        Some(
            Button::new("song-reveal")
                .outline()
                .icon(REVEAL_ICON)
                .label(t!("song-show-in-folder"))
                .on_click(move |_, _, cx| cx.reveal_path(&path)),
        )
    }

    /// The heart that likes the song, filled while the listener does, with how many listeners
    /// did where the provider counts them.
    fn like_button(&self, track: &Track, cx: &Context<Self>) -> Option<Button> {
        let theme = *cx.theme();
        let id = track.id.clone()?;
        let library = Sonora::global(cx).library.clone();
        let (saved, busy) = {
            let library = library.read(cx);
            (library.saved(&id), library.pending(&id))
        };
        let likes = self
            .detail
            .read(cx)
            .tally()
            .and_then(|tally| tally.likes(&id, cx));
        let target = track.clone();
        let heart = Button::new("song-toggle-library")
            .outline()
            .icon(match saved {
                true => "icons/heart-filled.svg",
                false => "icons/heart.svg",
            })
            .when_some(likes, |heart, likes| {
                heart
                    .label(short(likes))
                    .name(t!("comments-likes", count = likes))
            })
            .tooltip(match saved {
                true => "menu-remove-from-library",
                false => "menu-add-to-library",
            })
            .disabled(busy)
            .on_click(move |_, _, cx| {
                library.update(cx, |library, cx| library.toggle(target.clone(), cx));
            });
        Some(match saved {
            true => heart.tint(theme.primary),
            false => heart,
        })
    }

    /// The button that reposts the song to the listener's followers, lit while they have, with
    /// how many listeners did. It shows where the provider counts reposts or takes one.
    fn repost_button(&self, track: &Track, cx: &Context<Self>) -> Option<Button> {
        let theme = *cx.theme();
        let id = track.id.clone()?;
        let reposts = Sonora::global(cx).reposts.clone();
        let (open, reposted) = {
            let reposts = reposts.read(cx);
            (reposts.can_repost(&id, cx), reposts.reposted(&id))
        };
        let count = self
            .detail
            .read(cx)
            .tally()
            .and_then(|tally| tally.reposts(&id, cx));
        if !open && count.is_none() {
            return None;
        }
        let button = Button::new("song-repost")
            .outline()
            .icon("icons/repost.svg")
            .when_some(count, |button, count| {
                button
                    .label(short(count))
                    .name(t!("comments-reposts", count = count))
            })
            .tooltip(match reposted {
                true => "comments-unrepost",
                false => "comments-repost",
            })
            .disabled(!open)
            .on_click(move |_, _, cx| {
                reposts.update(cx, |reposts, cx| reposts.toggle(&id, cx));
            });
        Some(match reposted {
            true => button.tint(theme.primary),
            false => button,
        })
    }

    /// The button that plays the provider's station of the song, where it seeds one and the
    /// song itself can be played.
    fn radio_button(&self, track: &Track, cx: &Context<Self>) -> Option<Button> {
        let id = track.id.as_ref().filter(|_| track.playable)?;
        let session = Sonora::global(cx).session.read(cx);
        if !session.features_of(Shelf::of_track(id)).has::<dyn Radio>() {
            return None;
        }
        let playback = self.playback.clone();
        let seed = track.clone();
        Some(
            Button::new("song-radio")
                .outline()
                .icon("icons/radio.svg")
                .tooltip("menu-start-radio")
                .on_click(move |_, _, cx| {
                    playback.update(cx, |playback, cx| playback.play_radio(&seed, cx));
                }),
        )
    }

    /// Who of the people the listener follows liked the song, the line that follows the
    /// hero's buttons, or stands under the hero where they leave it too little room.
    fn likers(&self, track: &Track, cx: &Context<Self>) -> Option<AnyElement> {
        let shelf = Shelf::of_track(track.id.as_ref()?);
        let likers = self.detail.read(cx).likers();
        liked_by("song-likers", likers, shelf, cx.theme().background, cx)
    }

    /// The button that opens the song's comments in the right sidebar, pressed while they show
    /// there, with how many there are. It shows where the provider keeps comments on the song,
    /// and opens them only while the window has room for the sidebar, as `panel` says.
    fn comments_button(&self, track: &Track, panel: bool, cx: &Context<Self>) -> Option<Button> {
        let id = track.id.clone()?;
        let thread = Sonora::global(cx).comments.clone();
        let shown = {
            let thread = thread.read(cx);
            if !thread.supports(&id, cx) {
                return None;
            }
            thread.wanted() && thread.track() == Some(&id)
        };
        let count = self
            .detail
            .read(cx)
            .tally()
            .and_then(|tally| tally.comments());
        let song = track.clone();
        let button = Button::new("song-comments")
            .outline()
            .icon("icons/message-circle.svg")
            .when_some(count, |button, count| {
                button
                    .label(short(count))
                    .name(t!("comments-count", count = count))
            })
            .tooltip("comments-title")
            .selected(shown)
            .expanded(shown)
            .disabled(!panel)
            .on_click(move |_, window, cx| {
                let (wanted, shown) = {
                    let thread = thread.read(cx);
                    (thread.wanted(), thread.track() == song.id.as_ref())
                };
                if !(wanted && shown) {
                    thread.update(cx, |thread, cx| thread.choose(song.clone(), cx));
                }
                // the sidebar opens on them, or closes when it shows them already
                if !wanted || shown {
                    window.dispatch_action(Box::new(ToggleComments), cx);
                }
            });
        Some(button)
    }

    fn menu(&self, cx: &mut Context<Self>) -> Option<Popup> {
        let (song, position) = self.context_menu?;
        let detail = self.detail.read(cx);
        let track = match song {
            Menued::Song => detail.track(),
            Menued::Album(place) => self.album.get(place),
            Menued::Similar(place) => detail.similar().get(place),
        }
        .cloned()?;

        Some(
            Popup::new(position, self.track_menu.for_track(&track, cx)).on_close(cx.listener(
                |this, _, _, cx| {
                    this.context_menu = None;
                    cx.notify();
                },
            )),
        )
    }

    /// Formats the track date, using the album date when it supplies compatible detail.
    fn release_label(&self, track: &Track, cx: &Context<Self>) -> Option<SharedString> {
        let album = self
            .detail
            .read(cx)
            .album()
            .and_then(|detail| detail.album.release_date);
        track.release_date_with(album).map(release_date_label)
    }

    /// Where the song stands on its album, or `None` for a song that came out alone or whose
    /// album does not list it.
    fn place(&self, track: &Track, cx: &Context<Self>) -> Option<Place> {
        if self.album.len() < 2 {
            return None;
        }
        let album = track.album_id.clone()?;
        let name = self.album_name(track, cx)?;
        let id = track.id.as_ref()?;
        let at = self
            .album
            .iter()
            .position(|listed| listed.id.as_ref() == Some(id))?;
        let view = self.me.clone();
        Some(
            Place::new(self.album.clone(), at, album, name, self.playback.clone()).on_context_menu(
                move |place, event, _, cx| {
                    view.update(cx, |this, cx| {
                        this.open_menu(Menued::Album(place), event, cx)
                    })
                    .ok();
                },
            ),
        )
    }

    /// The songs the provider's radio plays after this one, a deck `width` wide that plays as
    /// that station does. `None` where the provider seeds no radio or found nothing to play.
    fn similar(&self, track: &Track, width: Pixels, cx: &Context<Self>) -> Option<Picks> {
        let detail = self.detail.read(cx);
        let tracks = detail.similar().clone();
        let loading = detail.similar_loading();
        if tracks.is_empty() && !loading {
            return None;
        }
        let pages = Shape::deep(width, tracks.len(), SIMILAR_ROWS).pages;
        let origin = track
            .id
            .as_ref()
            .map(|seed| Origin::radio(seed).named(track.name.clone()));
        let queued = tracks.clone();
        let playback = self.playback.clone();
        let view = self.me.clone();

        Some(
            Picks::new(
                "song-similar",
                tracks,
                self.playback.clone(),
                width,
                self.similar_page,
            )
            .title("song-similar")
            .rows(SIMILAR_ROWS)
            .detailed()
            .credited()
            .loading(loading)
            .on_previous(cx.listener(move |this, _, _, cx| {
                // back from the page that shows, which a deck grown wider leaves below the
                // one last chosen
                let shown = this.similar_page.min(pages.saturating_sub(1));
                this.similar_page = shown.saturating_sub(1);
                this.context_menu = None;
                cx.notify();
            }))
            .on_next(cx.listener(move |this, _, _, cx| {
                this.similar_page = (this.similar_page + 1).min(pages.saturating_sub(1));
                this.context_menu = None;
                cx.notify();
            }))
            .on_context_menu(move |place, event, _, cx| {
                view.update(cx, |this, cx| {
                    this.open_menu(Menued::Similar(place), event, cx)
                })
                .ok();
            })
            .on_start(move |place, cx| {
                playback.update(cx, |playback, cx| {
                    playback.start(queued.as_ref().clone(), place, origin.clone(), cx)
                });
            }),
        )
    }

    /// Opens the menu of `song` where the pointer asked for it.
    fn open_menu(&mut self, song: Menued, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.track_menu.reset(cx);
        self.context_menu = Some((song, event.position));
        cx.notify();
    }

    /// What the song's uploader wrote about it.
    fn description(&self, track: &Track, cx: &Context<Self>) -> Option<Description> {
        let detail = self.detail.read(cx);
        let text = detail.description()?;
        let name = t!("song-description");
        let key = SharedString::from(format!("song-description-{}", detail.id()?));
        let (playback, song) = (self.playback.clone(), track.clone());
        Some(
            Description::new(key, name, text)?.moments(track.duration, move |at, cx| {
                play_from(&playback, &song, at, cx)
            }),
        )
    }

    /// The first comments on the song, over the button that opens them all in the right
    /// sidebar while the window has room for it, as `panel` says.
    fn comments(&self, track: &Track, panel: bool, cx: &Context<Self>) -> Option<CommentsPreview> {
        let detail = self.detail.read(cx);
        let total = detail.tally().and_then(|tally| tally.comments());
        let preview = CommentsPreview::of(detail)?.total(total);
        let (playback, played) = (self.playback.clone(), track.clone());
        let preview = preview.on_moment(move |at, cx| play_from(&playback, &played, at, cx));
        if !panel {
            return Some(preview);
        }
        let thread = Sonora::global(cx).comments.clone();
        let song = track.clone();
        Some(preview.on_open(move |_, window, cx| {
            let shown = {
                let thread = thread.read(cx);
                thread.wanted() && thread.track() == song.id.as_ref()
            };
            if shown {
                return;
            }
            let wanted = thread.read(cx).wanted();
            thread.update(cx, |thread, cx| thread.choose(song.clone(), cx));
            if !wanted {
                window.dispatch_action(Box::new(ToggleComments), cx);
            }
        }))
    }

    /// The small print that closes the page: what kind of song it is, and its label, tempo,
    /// language, ISRC and copyright where the provider gave them.
    fn fine_print(&self, track: &Track, chips: Chips, cx: &Context<Self>) -> FinePrint {
        let detail = self.detail.read(cx);
        let album = detail.album();
        let meta = &track.meta;
        // the album's label, else one the song names as its own
        let label = album
            .and_then(|detail| detail.album.label_name())
            .or_else(|| detail.label())
            .map(|label| SharedString::from(label.to_owned()));
        // the album's artist is worth naming only when the song is by someone else, as on a
        // compilation
        let own = match track.artist_refs.is_empty() {
            true => track.album_artist == track.artists,
            false => track
                .artist_refs
                .iter()
                .any(|artist| *artist.name == *track.album_artist),
        };
        let album_artist = (!track.album_artist.is_empty() && !own)
            .then(|| SharedString::from(track.album_artist.to_string()));
        let languages = (!meta.languages.is_empty()).then(|| {
            SharedString::from(
                meta.languages
                    .iter()
                    .map(|language| Self::language_label(language))
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        });
        let notice = album
            .and_then(|album| album.album.copyright_lines().first().copied())
            .map(copyright_notice);

        FinePrint::new()
            .chips(chips)
            .fact("song-fact-label", t!("song-label"), label)
            .fact(
                "song-fact-album-artist",
                t!("song-album-artist"),
                album_artist,
            )
            .fact(
                "song-fact-tempo",
                t!("song-tempo"),
                meta.bpm
                    .map(|bpm| t!("unit-bpm", value = f64::from(bpm.round()))),
            )
            .fact("song-fact-language", t!("song-language"), languages)
            .fact(
                "song-fact-isrc",
                t!("tags-isrc"),
                meta.isrc.clone().map(SharedString::from),
            )
            .notice(notice)
    }

    /// The page while its song is still being read: the hero and a few rows as skeletons, where
    /// the real ones will stand.
    fn loading(&self, cx: &Context<Self>) -> [AnyElement; 2] {
        let inset = cx.theme().metrics.inset;
        let hero = PageHero::new("song-hero", "")
            .eyebrow(t!("song-eyebrow"))
            .pending(true);
        [
            Stage::new(hero, &self.scrollbar)
                .cover(None, None)
                .into_any_element(),
            div()
                .px(inset)
                .flex()
                .flex_col()
                .gap_1()
                .children((0..PENDING_ROWS).map(|row| Card::skeleton(("song-pending", row))))
                .into_any_element(),
        ]
    }

    /// The hero with the cover washed down to its colours behind it. A song with no cover goes
    /// without.
    fn stage(&self, track: &Track, actions: Div, cx: &Context<Self>) -> Stage {
        let stage = Stage::new(self.hero(track, actions, cx), &self.scrollbar);
        match self.cover(track, cx) {
            Some(cover) => stage.cover(Some(cover), None),
            None => stage,
        }
    }
}

impl SongView {
    /// The page a song shows instead of its hero when it cannot be read: the No connection
    /// state as soon as the network is gone, and the failure of its own load otherwise.
    /// Opening the same song again is the retry.
    fn failure(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let id = self.detail.read(cx).id()?.to_owned();
        let reason = match trouble::unreachable(Shelf::of_track(&id), cx) {
            true => None,
            false => Some(self.detail.read(cx).error()?.to_owned()),
        };
        let detail = self.detail.clone();

        Some(
            trouble::lost(
                "song-lost",
                t!("trouble-not-loaded"),
                reason.as_deref(),
                move |_, _, cx| {
                    let id = id.clone();
                    detail.update(cx, |detail, cx| detail.open(&id, cx));
                },
                cx,
            )
            .size_full()
            .into_any_element(),
        )
    }
}

impl Render for SongView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.detail.read(cx).track().map(|track| {
            let owner = track.id.as_ref().map(Shelved::track);
            (owner, self.cover(track, cx))
        });
        let (owner, cover) = shown.unwrap_or_default();
        self.cover_viewer.update(cx, |viewer, cx| {
            viewer.close_if_stale(owner.as_ref(), cover.as_deref(), window, cx)
        });
        if let Some(failure) = self.failure(cx) {
            CoverViewer::unseen(&self.cover_viewer, cx);
            return div()
                .id("song-failure")
                .role(Role::Alert)
                .relative()
                .size_full()
                .child(failure)
                .into_any_element();
        }

        let inset = cx.theme().metrics.inset;
        let (track, loading) = {
            let detail = self.detail.read(cx);
            (detail.track().cloned(), detail.is_loading())
        };
        let panel = crate::chrome::SidebarRight::available(window);
        let wide = Chrome::room(window, cx).fits(Room::Wide);
        let gutter = rems(GUTTER).to_pixels(window.rem_size());

        div()
            .relative()
            .size_full()
            .child(
                Page::new("song-page", &self.scrollbar)
                    .hold()
                    .pt(inset)
                    .pb(inset)
                    .when(loading && track.is_none(), |page| {
                        page.children(self.loading(cx))
                    })
                    .when_some(track, |page, track| {
                        let detail = self.detail.read(cx);
                        let place = self.place(&track, cx);
                        let rail = Rail::new([
                            Credits::of(detail).map(IntoElement::into_any_element),
                            track
                                .id
                                .as_ref()
                                .and_then(|id| Yours::of(id, self.plays, cx))
                                .map(IntoElement::into_any_element),
                            FansBoard::of(detail).map(IntoElement::into_any_element),
                        ]);
                        let side: Vec<AnyElement> = match rail.is_empty() {
                            true => Vec::new(),
                            false => vec![rail.into_any_element()],
                        };
                        // A song on no album leaves the leading column short beside a tall
                        // narrow one, so the songs like it join that column. Under an album's
                        // songs they take the page's whole width instead.
                        let full = Page::framed_width(window, cx);
                        let beside = wide && place.is_none() && !side.is_empty();
                        let similar = self.similar(
                            &track,
                            match beside {
                                true => (full - gutter) * (1. - SIDE),
                                false => full,
                            },
                            cx,
                        );
                        let (leading, closing) = match beside {
                            true => (similar, None),
                            false => (None, similar),
                        };
                        // Where the uploader both tagged the song and wrote about it, the
                        // chips close what they wrote, as one thing said about the song. Any
                        // other song keeps them at the foot of the page.
                        let chips = Chips::new()
                            .with(&track.genres)
                            .with(&track.meta.moods)
                            .with(&track.meta.tags);
                        let description = self.description(&track, cx);
                        let closes = description.is_some()
                            && !track.meta.tags.is_empty()
                            && !chips.is_empty();
                        let (tags, chips) = match closes {
                            true => (Some(chips), Chips::new()),
                            false => (None, chips),
                        };
                        let about = description.map(|description| {
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .gap_4()
                                .child(description)
                                .children(tags)
                        });
                        let main: Vec<AnyElement> = [
                            place.map(IntoElement::into_any_element),
                            about.map(IntoElement::into_any_element),
                            self.comments(&track, panel, cx)
                                .map(IntoElement::into_any_element),
                            leading.map(IntoElement::into_any_element),
                        ]
                        .into_iter()
                        .flatten()
                        .collect();
                        let fine_print = self.fine_print(&track, chips, cx);
                        // while the waveform is read its bars stand at rest, so nothing
                        // under it moves as it arrives
                        let waveform = (detail.waveform().is_some() || detail.waveform_loading())
                            .then(|| self.waveform.clone());
                        let (actions, likers) = self.actions(&track, panel, window, cx);
                        // the line of who liked the song keeps close to the waveform, as part
                        // of what its listeners made of it
                        let listeners = (likers.is_some() || waveform.is_some()).then(|| {
                            div()
                                .flex()
                                .flex_col()
                                .gap_4()
                                .children(likers)
                                .children(waveform)
                        });
                        page.child(self.stage(&track, actions, cx)).child(
                            div()
                                .px(inset)
                                .flex()
                                .flex_col()
                                .gap(rems(GUTTER))
                                .children(listeners)
                                .children(columns(main, side, wide))
                                .children(closing)
                                .when(!fine_print.is_empty(), |this| this.child(fine_print)),
                        )
                    }),
            )
            .children(self.menu(cx))
            .child(self.cover_viewer.clone())
            .into_any_element()
    }
}

/// Which of the page's songs a menu is open for.
#[derive(Clone, Copy)]
enum Menued {
    /// The open song itself.
    Song,
    /// The song at this place on its album.
    Album(usize),
    /// The song at this place among those like it.
    Similar(usize),
}

/// The page's two columns: `main`, which leads, and the narrower `side` beside it. On a page
/// too narrow for both, or with only one of them filled, everything stands in one column, the
/// leading sections first. `None` when neither holds anything.
fn columns(main: Vec<AnyElement>, side: Vec<AnyElement>, wide: bool) -> Option<Div> {
    let column = || div().flex().flex_col().min_w_0().gap(rems(GUTTER));
    match (main.is_empty(), side.is_empty()) {
        (true, true) => None,
        (false, false) if wide => Some(
            div()
                .flex()
                .items_start()
                .gap(rems(GUTTER))
                .child(column().flex_1().children(main))
                .child(column().flex_none().w(relative(SIDE)).children(side)),
        ),
        _ => Some(column().children(main).children(side)),
    }
}

/// Plays `song` from `at`: a seek while it is the song playing, which also takes it off a
/// pause, and a start from there otherwise.
fn play_from(playback: &Entity<Playback>, song: &Track, at: Duration, cx: &mut App) {
    playback.update(cx, |playback, cx| {
        match playback.track().map(|track| &track.id) == Some(&song.id) {
            true => {
                playback.seek(at, cx);
                if *playback.state() == PlaybackState::Paused {
                    playback.resume(cx);
                }
            }
            false => playback.start_from(song.clone(), at, cx),
        }
    });
}

/// Where a local song's file is on disk, or `None` for a song a provider streams.
fn local_file(track: &Track) -> Option<PathBuf> {
    Some(track.id.as_ref()?.local()?.to_owned())
}

/// Copies the original text of the whole sheet, including any backing vocals.
fn copy_lyrics(lyrics: Lyrics, cx: &mut App) {
    let text = match lyrics {
        Lyrics::Plain { text, .. } => text,
        Lyrics::Synced { lines } => lines
            .iter()
            .flat_map(|line| {
                std::iter::once(line.text.as_str())
                    .chain(line.secondary.iter().map(|lane| lane.text.as_str()))
            })
            .collect::<Vec<_>>()
            .join("\n"),
    };
    if text.trim().is_empty() {
        Toasts::show(Outcome::Info, "lyrics-missing", cx);
        return;
    }
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    Toasts::show(Outcome::Done, "toast-lyrics-copied", cx);
}
