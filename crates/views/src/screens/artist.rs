use std::cell::Cell;
use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FontWeight, Pixels, Point, Render, ScrollEvent,
    ScrollHandle, SharedString, Task, WeakEntity, Window, div, point, px,
};

use crate::chrome::Chrome;
use crate::shared::blend::Joined;
use crate::shared::format;
use i18n::t;
use music::features::{ArtistBios, BannerShape, Playcounts};
use music::{ItemId, ReleaseType, SavedArtist, Track};
use state::{AppSettings, ArtistDetail, Origin, Playback, Shelf, Sonora};
use ui::ActiveTheme as _;
use ui::Listing as _;
use ui::{
    Button, CELL_PADDING, Card, Deck, Label, MIN_CONTENT, Modal, Mode, Pending, Picker, Pin,
    PinKind, Popovers, Popup, Scrollbar, Steady, TabBar, TableDelegate, TableEvent, TableState,
    Text, scrolled, snapped,
};

use crate::chrome::tools;
use crate::chrome::{Tool, Toolbar, Tooled};
use crate::shared::about::{AboutArtist, about_modal};
use crate::shared::album_grid::CardGrid;
use crate::shared::cards::{self, ReleaseFilter};
use crate::shared::countdown;
use crate::shared::cover_viewer::CoverViewer;
use crate::shared::hero::{HeroMetaStrip, HeroPlayButton, PageHero};
use crate::shared::menus::{ItemMenu, artist_menu};
use crate::shared::page::Page;
use crate::shared::picks::Picks;
use crate::shared::shelved::Shelved;
use crate::shared::shelves::{CardRail, PagedHead};
use crate::shared::stage::Stage;
use crate::shared::tracks::{
    PlaybackStatus, TrackSource, TrackTable as _, Tracks, playback_status,
};
use crate::shared::trouble;
use crate::shared::unfold::unfold;

const SECTION: &str = "artist";
const RELEASE_ROWS: usize = 2;
const LISTED: usize = 5;
const LISTED_MAX: usize = 10;
/// The favorites dialog gives two song columns enough room for titles and controls.
const FAVORITES_WIDTH: f32 = 5.;

/// The popular tracks the list can expand to. The table caps how many show, so the collapsed
/// list is the head of the expanded one.
struct ArtistTracks {
    detail: Entity<ArtistDetail>,
}

impl Tracks for ArtistTracks {
    fn tracks<'a>(&self, cx: &'a App) -> Joined<'a, Track> {
        let tracks = self.detail.read(cx).tracks();
        tracks[..LISTED_MAX.min(tracks.len())].into()
    }

    fn is_loading(&self, cx: &App) -> bool {
        self.detail.read(cx).is_loading()
    }

    /// As many rows as the list shows before it is expanded.
    fn pending(&self, cx: &App) -> Option<Pending> {
        self.is_loading(cx).then_some(Pending::Rows(LISTED))
    }
}

pub(crate) struct ArtistView {
    detail: Entity<ArtistDetail>,
    playback: Entity<Playback>,
    playback_status: PlaybackStatus,
    artist_id: Option<ItemId>,
    release_filter: ReleaseFilter,
    releases_expanded: bool,
    release_padding: Pixels,
    release_padding_offset: Pixels,
    width: Steady,
    scrollbar: Entity<Scrollbar>,
    about_bar: Entity<Scrollbar>,
    about_open: bool,
    favorites_open: bool,
    table: Entity<TableState<TrackSource>>,
    /// How many popular tracks the list shows, `LISTED` or `LISTED_MAX`.
    shown: usize,
    mode: Mode,
    popular: Rc<Vec<Track>>,
    /// Whether the popular table holds the keys the workspace walks lists with, which it lets go
    /// once the page turns out to have nothing to list.
    claimed: bool,
    track_menu: ItemMenu,
    track_context: Option<(usize, Point<Pixels>)>,
    settings: Entity<AppSettings>,
    toolbar: Entity<Toolbar>,
    me: WeakEntity<Self>,
    popovers: Popovers,
    /// Where the releases grid's leading edge landed last frame, in window coordinates, or
    /// none until it has been laid out once. `hold_releases` needs it to tell how deep the
    /// page is scrolled into the grid.
    release_lead: Rc<Cell<Option<Pixels>>>,
    /// The packing the grid was laid out with last frame, so a change of width can hold its
    /// place rather than slide the cards under the user.
    release_columns: usize,
    release_tile: Pixels,
    cover_viewer: Entity<CoverViewer>,
    countdown_tick: Option<Task<()>>,
}

impl ArtistView {
    pub(crate) fn new(
        detail: Entity<ArtistDetail>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        let width = MIN_CONTENT;
        let id = cx.entity_id();
        let scrollbar = cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id));
        let playlist_scrollbar = cx.new(|_| Scrollbar::inset().watching(id));
        let settings = Sonora::global(cx).settings.clone();
        let mode = settings.read(cx).view_or(SECTION, Mode::List);
        let columns = crate::shared::tracks::artist_columns(
            Sonora::global(cx)
                .session
                .read(cx)
                .features_of(Shelf::Streaming)
                .has::<Playcounts>(),
        );
        let table = cx.new(|cx| {
            let menu_scrollbar = cx.new(|_| Scrollbar::inset().watching(id));
            crate::shared::tracks::follow_downloads(cx);
            let source = TrackSource::new(
                columns,
                ArtistTracks {
                    detail: detail.clone(),
                },
                playback.clone(),
                menu_scrollbar,
                cx,
            )
            .from({
                let detail = detail.clone();
                move |cx: &App| {
                    let detail = detail.read(cx);
                    let name = detail.artist()?.name.clone();
                    Some(Origin::artist(detail.id()?.clone()).named(name))
                }
            })
            .with_liked(Sonora::global(cx).library.clone())
            .with_artist(detail.clone());
            let source = source.table(cx.weak_entity());
            let mut delegate = TableDelegate::new(source, width, cx).without_head();
            delegate.set_limit(Some(LISTED), cx);
            TableState::new(delegate, cx).follow(&scrollbar, cx)
        });

        cx.subscribe(&detail, |_, _, event, cx| {
            let state::ArtistDetailEvent::Gone(id) = event;
            if router::trail(cx).read(cx).current() == router::Destination::Artist(id.text().into())
            {
                router::replace(
                    router::Destination::Library(router::LibraryTab::Artists),
                    cx,
                );
            }
        })
        .detach();

        cx.observe(&detail, |this, detail, cx| {
            let artist_id = detail.read(cx).id().cloned();
            let switched = this.artist_id != artist_id;
            if switched {
                this.artist_id = artist_id;
                this.release_filter = ReleaseFilter::All;
                this.releases_expanded = false;
                this.release_padding = Pixels::ZERO;
                this.release_padding_offset = Pixels::ZERO;
                this.about_open = false;
                this.favorites_open = false;
                this.show(LISTED, cx);
                this.scrollbar.update(cx, |bar, cx| {
                    bar.set_max_offset(None, cx);
                    bar.scroll().set_offset(gpui::Point::default());
                });
            }
            // a page of releases arriving leaves where the listener stands in the popular tracks
            let tracks = detail.read(cx).tracks();
            let other = switched
                || !tracks
                    .iter()
                    .map(|track| &track.id)
                    .eq(this.popular.iter().map(|track| &track.id));
            this.popular = Rc::new(tracks.to_vec());
            if other {
                this.track_menu.reset(cx);
                this.track_context = None;
            }
            this.rebuild(cx);
            cx.notify();
        })
        .detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();

        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, |this, _, cx| {
            this.table.update(cx, |table, cx| table.refresh(cx));
            cx.notify();
        })
        .detach();
        let current_playback = playback_status(&playback, cx);
        let artist_id = detail.read(cx).id().cloned();
        cx.observe(&playback, |this, playback, cx| {
            if !this.playback_status.changed(&playback, cx) {
                return;
            }
            this.table.update(cx, |table, cx| table.refresh(cx));
            cx.notify();
        })
        .detach();
        cx.subscribe(&table, |this, _, event, cx| match event {
            TableEvent::DoubleClicked(display) => this.table.play(*display, cx),
            TableEvent::Activated(display) => this.table.play_or_toggle(*display, cx),
            TableEvent::Removed => this.table.drop_picked(cx),
            _ => {}
        })
        .detach();

        let me = cx.entity();
        let toolbar = Toolbar::tooled(&me, cx);
        let cover_viewer = cx.new(CoverViewer::new);
        // The hero portrait hides while the viewer shows it, until it lands back on it.
        cx.observe(&cover_viewer, |_, _, cx| cx.notify()).detach();

        Self {
            popular: Rc::new(detail.read(cx).tracks().to_vec()),
            claimed: false,
            detail,
            playback,
            playback_status: current_playback,
            artist_id,
            release_filter: ReleaseFilter::All,
            releases_expanded: false,
            release_padding: Pixels::ZERO,
            release_padding_offset: Pixels::ZERO,
            width: Steady::new(width),
            scrollbar,
            about_bar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id)),
            about_open: false,
            favorites_open: false,
            table,
            shown: LISTED,
            mode,
            track_menu: ItemMenu::new(playlist_scrollbar, cx),
            track_context: None,
            settings,
            toolbar,
            me: me.downgrade(),
            popovers: Popovers::default(),
            release_lead: Rc::new(Cell::new(None)),
            release_columns: 0,
            release_tile: Pixels::ZERO,
            cover_viewer,
            countdown_tick: None,
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.rebuild(cx);
        });
    }

    fn show(&mut self, count: usize, cx: &mut Context<Self>) {
        self.shown = count;
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_limit(Some(count), cx);
            cx.notify();
        });
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        match mode {
            Mode::List => self.table.clone().set_width(self.width.get(), cx),
            Mode::Grid => self
                .scrollbar
                .update(cx, |bar, cx| bar.clear_table_marker(cx)),
        }
        self.track_context = None;
        self.settings
            .update(cx, |settings, cx| settings.set_view(SECTION, mode, cx));
        cx.notify();
    }

    fn header(&self, cx: &Context<Self>) -> PageHero {
        let artist = self.detail.read(cx).artist();
        let title = artist
            .map(|artist| SharedString::from(artist.name.clone()))
            .unwrap_or_default();
        let listeners = artist
            .and_then(|artist| artist.monthly_listeners)
            .map(|count| {
                let value = format::count(count);
                t!("artist-monthly-listeners", count = count, value = &value)
            });
        let followers = artist.and_then(|artist| artist.followers).map(|count| {
            let value = format::count(count);
            t!("artist-followers", count = count, value = &value)
        });
        let overflow = self.saved_artist(cx).map(|artist| {
            Picker::icon("artist-overflow", &self.popovers, "icons/ellipsis.svg")
                .tooltip("common-more")
                .large()
                .filled()
                .left()
                .on_open(cx.listener(|this, _: &(), _, _| this.track_menu.link_submenu().reset()))
                .menu(artist_menu(
                    artist,
                    self.playback.clone(),
                    true,
                    self.track_menu.link_submenu(),
                    cx,
                ))
        });
        let silent = self.silent(cx);

        let cover = artist.and_then(|artist| artist.cover_large.clone());
        let pin = self.detail.read(cx).id().map(|id| {
            Pin::new(PinKind::Artist, id.to_string(), title.clone()).cover(cover.clone())
        });

        let view_cover = cover.clone().map(|cover| {
            let view = self.me.clone();
            let title = title.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| {
                    let owner = this.detail.read(cx).id().map(Shelved::item);
                    this.cover_viewer.update(cx, |viewer, cx| {
                        viewer.open(owner, title.clone(), cover.clone(), true, cx);
                    });
                })
                .ok();
            }
        });

        let banner = Sonora::global(cx).settings.read(cx).backdrops()
            && (artist.is_some_and(|artist| artist.banner.is_some()) || cover.is_some());
        PageHero::new("artist-hero", title)
            .pending(artist.is_none() && self.detail.read(cx).is_loading())
            .pin(pin)
            .when(banner, PageHero::shadowed)
            .cover(cover)
            .cover_away(self.cover_viewer.read(cx).is_open())
            .when_some(view_cover, |hero, on_cover| hero.on_cover_click(on_cover))
            .when(listeners.is_some() || followers.is_some(), |hero| {
                hero.meta(artist_meta(listeners, followers))
            })
            .when(!silent, |hero| {
                hero.action(
                    HeroPlayButton::new(
                        "play-artist",
                        self.popular.as_ref().clone(),
                        self.playback.clone(),
                    )
                    .load_origin(self.playing_from(cx)),
                )
                .action(
                    HeroPlayButton::shuffle(
                        "shuffle-artist",
                        self.popular.as_ref().clone(),
                        self.playback.clone(),
                    )
                    .load_origin(self.playing_from(cx)),
                )
            })
            .actions(self.favorite_button(cx))
            .actions(overflow)
            .circle()
    }

    /// Uses the artist's own banner when available, and a wash of the portrait otherwise.
    fn stage(&self, cx: &App) -> Stage {
        let stage = Stage::backdrop(&self.scrollbar);
        let detail = self.detail.read(cx);
        let artist = detail.artist();
        let Some(banner) = artist.and_then(|artist| artist.banner.clone()) else {
            return stage.cover(artist.and_then(|artist| artist.cover_large.clone()), None);
        };
        let shape = detail.id().and_then(|id| {
            Sonora::global(cx)
                .session
                .read(cx)
                .features_of(Shelf::of(id))
                .get::<BannerShape>()
        });
        stage.picture(banner, shape.as_deref().copied())
    }

    /// Whether the page is in and has nothing of the artist's own to play, as for an account
    /// that only listens, which then shows no popular tracks nor a way to play them. An artist
    /// with releases but no ranking, as when the provider failed to rank them, still plays.
    fn silent(&self, cx: &App) -> bool {
        let detail = self.detail.read(cx);
        // a catalogue still on its way may rank the popular tracks yet
        let settled = !detail.is_loading() && !detail.is_filling();
        detail.artist().is_some()
            && settled
            && self.popular.is_empty()
            && detail.albums().is_empty()
    }

    fn saved_artist(&self, cx: &App) -> Option<SavedArtist> {
        let detail = self.detail.read(cx);
        let artist = detail.artist()?;

        Some(SavedArtist {
            id: detail.id()?.to_owned(),
            name: artist.name.clone(),
            cover: artist.cover_large.clone(),
            ..Default::default()
        })
    }

    fn favorite_button(&self, cx: &App) -> Option<Button> {
        let theme = *cx.theme();
        let target = self.saved_artist(cx)?;
        // Without a provider holding the artist there is nothing for this to toggle.
        Sonora::global(cx)
            .session
            .read(cx)
            .client_of(Shelf::of(&target.id))?;
        let library = Sonora::global(cx).library.clone();
        let saved = library.read(cx).saved_artist(&target.id);

        let heart = Button::new("artist-toggle-library")
            .secondary()
            .icon(match saved {
                true => "icons/heart-filled.svg",
                false => "icons/heart.svg",
            })
            .tooltip(match saved {
                true => "menu-remove-from-library",
                false => "menu-add-to-library",
            })
            .disabled(library.read(cx).pending_artist(&target.id));

        Some(
            match saved {
                true => heart.tint(theme.primary),
                false => heart,
            }
            .on_click(move |_, _, cx| {
                // Over a catalog the heart only unstars, so it is the way back and needs no toast.
                library.update(cx, |library, cx| {
                    match saved && !library.shape(Shelf::of(&target.id)).is_catalog() {
                        true => library.toggle_artist(target.clone(), cx),
                        false => library.heart_artist(target.clone(), cx),
                    }
                });
            }),
        )
    }

    fn release_height(
        &self,
        filter: ReleaseFilter,
        expanded: bool,
        columns: usize,
        window: &Window,
        cx: &App,
    ) -> Pixels {
        let count = releases_in(self.detail.read(cx), filter).count();
        let visible = match expanded {
            true => count,
            false => count.min(columns * RELEASE_ROWS),
        };
        let rows = visible.div_ceil(columns.max(1));
        if rows == 0 {
            return Pixels::ZERO;
        }

        let grid = CardGrid::layout(self.width.get(), window, cx);
        let card = Card::tile_height(grid.card, window, cx);
        card * rows as f32 + release_gap(window) * rows.saturating_sub(1) as f32
    }

    fn set_release_view(
        &mut self,
        filter: ReleaseFilter,
        expanded: bool,
        columns: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let old = self.release_height(
            self.release_filter,
            self.releases_expanded,
            columns,
            window,
            cx,
        );
        let new = self.release_height(filter, expanded, columns, window, cx);
        let offset = scrolled(self.scrollbar.read(cx).scroll());
        self.release_padding = match old > new {
            true => self.release_padding + (old - new).min(offset),
            false => (self.release_padding - (new - old)).max(Pixels::ZERO),
        };
        self.release_padding_offset = offset;
        self.release_filter = filter;
        self.releases_expanded = expanded;
        cx.notify();
    }

    fn settle_release_padding(&mut self, offset: Pixels) {
        if offset < self.release_padding_offset {
            self.release_padding =
                (self.release_padding - (self.release_padding_offset - offset)).max(Pixels::ZERO);
        }
        self.release_padding_offset = offset;
    }

    fn release_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let upward = event
            .delta
            .pixel_delta(window.line_height(), window.viewport_size())
            .y;
        if upward <= Pixels::ZERO || self.release_padding <= Pixels::ZERO {
            return;
        }
        cx.notify();
    }

    /// How many releases the grid lists at a given packing: every one that passes the filter
    /// while it is expanded, and the first two rows of them while it is not.
    fn shown_releases(&self, columns: usize, cx: &App) -> usize {
        let count = releases_in(self.detail.read(cx), self.release_filter).count();

        match self.releases_expanded {
            true => count,
            false => count.min(columns * RELEASE_ROWS),
        }
    }

    /// Holds the releases grid still when the page changes width. A narrower page packs the
    /// cards into fewer columns and more rows, which slides whatever the user was looking at
    /// down the page; this moves the scroll by as much as the row under the top edge moved,
    /// so the same releases stay where they were. The row heights are uniform here, so the
    /// anchor is the first card of that row and nothing but the packing has to be remembered.
    fn hold_releases(&mut self, window: &Window, cx: &mut Context<Self>) {
        let grid = CardGrid::layout(self.width.get(), window, cx);
        let columns = grid.columns.max(1);
        let tile = Card::tile_height(grid.card, window, cx);
        let (was_columns, was_tile) = (self.release_columns, self.release_tile);
        self.release_columns = columns;
        self.release_tile = tile;
        if was_columns == 0 || (was_columns == columns && (was_tile - tile).abs() < px(0.5)) {
            return;
        }
        let Some(lead) = self.release_lead.get() else {
            return;
        };

        let scroll = self.scrollbar.read(cx).scroll().clone();
        let depth = scroll.bounds().origin.y - lead;
        if depth <= Pixels::ZERO {
            return;
        }
        let gap = release_gap(window);
        let before = self.shown_releases(was_columns, cx).div_ceil(was_columns);
        let (row, into) = Deck::at(&vec![was_tile; before], gap, depth);
        let share = match was_tile > Pixels::ZERO {
            true => into / was_tile,
            false => 0.,
        };

        let after = self.shown_releases(columns, cx).div_ceil(columns);
        let landed = (row * was_columns / columns).min(after.saturating_sub(1));
        let top = Deck::tops(&vec![tile; after], gap)
            .get(landed)
            .copied()
            .unwrap_or_default();
        let moved = top + tile * share - depth;
        if moved.abs() < px(0.5) {
            return;
        }

        let at = (-scroll.offset().y + moved).max(Pixels::ZERO);
        scroll.set_offset(point(Pixels::ZERO, -at));
    }

    /// Links to the album the provider highlights while its countdown is active. Once the
    /// countdown ends the page fetches the artist again, which brings the release into the
    /// discography.
    fn upcoming_release(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let release_at = self
            .detail
            .read(cx)
            .artist()
            .and_then(|artist| artist.upcoming_release.as_ref())
            .map(|release| release.release_at);
        let Some(remaining) = countdown::label(release_at, &mut self.countdown_tick, cx) else {
            if release_at.is_some() {
                let detail = self.detail.clone();
                cx.defer(move |cx| detail.update(cx, |detail, cx| detail.reload_released(cx)));
            }
            return None;
        };
        let release = self
            .detail
            .read(cx)
            .artist()
            .and_then(|artist| artist.upcoming_release.as_ref());
        let album = &release?.album;
        let opened = SharedString::from(album.id.text());
        let id = (gpui::ElementId::from("upcoming-release"), opened.clone());
        Some(
            div()
                .pt_6()
                .child(
                    Label::new(t!("release-countdown-heading"))
                        .title()
                        .heading("artist-countdown-heading", 2)
                        .pb_2(),
                )
                .child(
                    Card::new(id, album.name.clone())
                        .cover(album.cover.clone().or_else(|| album.cover_large.clone()))
                        .description(remaining.clone())
                        .meta(ui::ClippedText::new("meta", remaining))
                        .press(move |_, _, cx| {
                            router::navigate(router::Destination::Album(opened.clone()), cx)
                        }),
                )
                .into_any_element(),
        )
    }

    /// The Releases grid. The rows go into a `Deck`, so an artist with a long discography
    /// builds only the rows on screen once the list is expanded, and the section still takes
    /// the height `release_height` reports, which is what the collapse padding is measured
    /// against.
    fn releases(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = *cx.theme();
        let detail = self.detail.read(cx);
        let albums = detail.albums();
        // A discography still on its way reads as loading only while nothing of it is up.
        let waiting = detail.is_filling() || detail.has_more_releases();
        let loading = detail.is_loading() || (albums.is_empty() && waiting);
        if albums.is_empty() && !loading {
            return None;
        }
        let local = detail.id().is_some_and(ItemId::is_local);
        let filters = match loading {
            true => Vec::new(),
            false => cards::release_filters(
                local,
                albums
                    .iter()
                    .filter(|album| {
                        album.release_type == ReleaseType::Single || !detail.is_repeat(&album.id)
                    })
                    .map(|album| album.release_type),
            ),
        };

        let grid = CardGrid::layout(self.width.get(), window, cx);
        let gap = release_gap(window);
        let releases = match loading {
            true => div()
                .flex()
                .flex_col()
                .gap(gap)
                .children((0..RELEASE_ROWS).map(|row| {
                    CardGrid::new(grid).children((0..grid.columns).map(move |column| {
                        let index = row * grid.columns + column;
                        Card::skeleton(("artist-release-skeleton", index))
                            .tile(grid.card)
                            .into_any_element()
                    }))
                }))
                .into_any_element(),
            false => {
                let columns = grid.columns.max(1);
                let shown: Rc<[usize]> = releases_in(detail, self.release_filter)
                    .take(match self.releases_expanded {
                        true => usize::MAX,
                        false => columns * RELEASE_ROWS,
                    })
                    .collect();
                let rows = shown.len().div_ceil(columns);
                let total = shown.len();
                let height = Card::tile_height(grid.card, window, cx);
                let card = grid.card;
                let opened = cx.entity().downgrade();
                let lead = self.release_lead.clone();
                // the grid reads on as its last rows come into sight, while it shows them all or
                // has too few yet to fill the rows it shows folded, and only where the singles
                // still to come would show
                let reads_on = self.release_filter.matches(ReleaseType::Single)
                    && (self.releases_expanded || total < columns * RELEASE_ROWS);

                Deck::new("artist-releases-deck")
                    .rows(std::iter::repeat_n(height, rows))
                    .gap(gap)
                    .on_measure(move |top, _, _| lead.set(Some(top)))
                    .draw(move |row, _, cx| {
                        let Some(view) = opened.upgrade() else {
                            return div().into_any_element();
                        };
                        let start = row * columns;
                        let end = (start + columns).min(shown.len());
                        // The cards are built straight off the shelf's albums. A row is
                        // rebuilt on every frame a scroll asks for, so cloning a release,
                        // its credits and all of its strings to get here would be the whole
                        // cost of scrolling a long discography.
                        let detail = view.read(cx).detail.clone();
                        if reads_on && row + 2 >= rows && detail.read(cx).has_more_releases() {
                            cx.defer(move |cx| {
                                detail.update(cx, |detail, cx| detail.more_releases(cx))
                            });
                        }
                        let held = view.read(cx);
                        let listed = held.detail.read(cx).albums();
                        let cards = (start..end).filter_map(|seat| {
                            let album = listed.get(shown[seat])?;
                            let id = SharedString::from(format!("artist-release-{}", album.id));

                            Some(
                                cards::album_card(id, album, &held.playback, cx)
                                    .tile(card)
                                    .flat()
                                    .aria_position_in_set(seat + 1)
                                    .aria_size_of_set(total)
                                    .into_any_element(),
                            )
                        });

                        CardGrid::new(grid).children(cards).into_any_element()
                    })
                    .into_any_element()
            }
        };

        Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .pt_6()
                .child({
                    Label::new(t!("artist-releases"))
                        .heading("artist-releases-heading", 2)
                        .text_size(theme.text(Text::Title))
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!filters.is_empty(), |this| {
                    let chosen = self.release_filter;
                    let bar = TabBar::segmented(
                        "artist-release-filters",
                        filters.into_iter().map(|filter| (filter, filter.label())),
                        chosen,
                        cx.listener(move |this, filter: &ReleaseFilter, window, cx| {
                            if this.release_filter == *filter {
                                return;
                            }
                            this.set_release_view(*filter, false, grid.columns, window, cx);
                        }),
                    )
                    .name(t!("artist-releases"))
                    .max_w_full();
                    // The column would stretch the bar to its full width.
                    this.child(div().flex().child(bar))
                })
                .child(releases)
                // The label starts where the covers above it do, with its padding outside them.
                .children(
                    self.release_toggle(grid.columns, cx)
                        .map(|toggle| div().mx(-CELL_PADDING).child(toggle)),
                )
                .into_any_element(),
        )
    }

    fn release_toggle(&self, columns: usize, cx: &mut Context<Self>) -> Option<Button> {
        let count = releases_in(self.detail.read(cx), self.release_filter).count();
        let more = self.detail.read(cx).has_more_releases()
            && self.release_filter.matches(ReleaseType::Single);
        if count <= columns * RELEASE_ROWS && !more {
            return None;
        }
        let expanded = self.releases_expanded;

        Some(
            unfold("artist-releases-more", expanded).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.set_release_view(this.release_filter, !expanded, columns, window, cx);
                },
            )),
        )
    }

    /// The recommendation rail under the releases: what the artist guests on. A rail
    /// still on its way reads as skeletons only while nothing of it is up.
    fn recommended(&self, cx: &mut App) -> Vec<AnyElement> {
        let inset = cx.theme().metrics.inset;
        let detail = self.detail.read(cx);
        let filling = detail.is_filling();
        let appears = detail.appears_on().len();
        let playlists = detail.playlists().len();
        // the playlists the artist put together, where the provider keeps them apart
        let lists = (playlists > 0).then(|| {
            let opened = self.me.clone();
            CardRail::new(
                "artist-playlists",
                1,
                t!("artist-playlists"),
                self.width.get(),
            )
            .subject(&self.artist_id)
            .cards(playlists, move |index, _, cx| {
                let view = opened.upgrade()?;
                let held = view.read(cx);
                let playlist = held.detail.read(cx).playlists().get(index)?;
                let id = SharedString::from(format!("artist-playlist-{}", playlist.id));
                Some(cards::playlist_card(id, playlist, &held.playback, cx))
            })
            .into_any_element()
        });

        vec![
            lists,
            match appears {
                0 if filling => Some(
                    CardRail::new(
                        "artist-appears",
                        0,
                        t!("artist-appears-on"),
                        self.width.get(),
                    )
                    .into_any_element(),
                ),
                0 => None,
                _ => {
                    let opened = self.me.clone();
                    Some(
                        CardRail::new(
                            "artist-appears",
                            0,
                            t!("artist-appears-on"),
                            self.width.get(),
                        )
                        .subject(&self.artist_id)
                        .cards(appears, move |index, _, cx| {
                            let view = opened.upgrade()?;
                            let held = view.read(cx);
                            let album = held.detail.read(cx).appears_on().get(index)?;
                            let id = SharedString::from(format!("artist-appears-{}", album.id));
                            Some(cards::album_card(id, album, &held.playback, cx))
                        })
                        .into_any_element(),
                    )
                }
            },
        ]
        .into_iter()
        .flatten()
        .map(|rail| div().pt_6().mx(-inset).child(rail).into_any_element())
        .collect()
    }

    fn more_popular(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let expanded = self.shown > LISTED;
        // The button is as wide as the rows above it, so its label starts where theirs do.
        let gutter = cx.theme().metrics.inset - CELL_PADDING;
        (self.popular.len() > LISTED).then(|| {
            let more = unfold("artist-popular-more", expanded).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.show(
                        match expanded {
                            true => LISTED,
                            false => LISTED_MAX,
                        },
                        cx,
                    );
                },
            ));
            div().px(gutter).pt_2().child(more).into_any_element()
        })
    }

    fn playing_from(&self, cx: &App) -> Option<Origin> {
        let detail = self.detail.read(cx);
        let name = detail.artist()?.name.clone();

        Some(Origin::artist(detail.id()?.clone()).named(name))
    }

    fn popular(&self, cx: &mut Context<Self>) -> AnyElement {
        let tracks = self.popular.clone();
        let from = self.playing_from(cx);
        let queued = tracks.clone();
        let playback = self.playback.clone();
        let opened = cx.entity().downgrade();

        Picks::new(
            "artist-popular",
            tracks,
            self.playback.clone(),
            self.width.get(),
        )
        .title("artist-popular")
        .action(self.favorites_link(cx))
        .vacancy("artist-popular-empty")
        .detailed()
        .loading(self.detail.read(cx).is_loading())
        .subject(self.detail.read(cx).id())
        .on_context_menu(move |place, event, _, cx| {
            let Some(view) = opened.upgrade() else {
                return;
            };
            view.update(cx, |this, cx| {
                this.track_menu.reset(cx);
                this.track_context = Some((place, event.position));
                cx.notify();
            });
        })
        .on_start(move |place, cx| {
            playback.update(cx, |playback, cx| {
                playback.start(queued.as_ref().clone(), place, from.clone(), cx)
            });
        })
        .into_any_element()
    }

    /// Opens the listener's favorites for this artist without adding songs to the page.
    fn favorites_link(&self, cx: &mut Context<Self>) -> Option<Button> {
        let id = self.detail.read(cx).id()?;
        let count = Sonora::global(cx)
            .library
            .read(cx)
            .favorites_by_artist(id)
            .count();
        if count == 0 {
            return None;
        }
        Some(
            Button::new("artist-favorites")
                .small()
                .icon("icons/heart.svg")
                .label(t!("artist-favorite-songs-count", count = count))
                .trailing("icons/chevron-right.svg")
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| {
                    Modal::rewind("artist-favorites-dialog", cx);
                    this.favorites_open = true;
                    cx.notify();
                })),
        )
    }

    /// Keeps a large favorites collection in its own scrollable, virtualized list.
    fn favorites_dialog(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.favorites_open {
            return None;
        }
        let detail = self.detail.read(cx);
        let tracks = Rc::new(
            Sonora::global(cx)
                .library
                .read(cx)
                .favorites_by_artist(detail.id()?)
                .cloned()
                .collect::<Vec<_>>(),
        );
        let count = tracks.len();
        let from = self.playing_from(cx);
        let playback = self.playback.clone();
        let queued = tracks.clone();
        let start: crate::shared::track_card::StartHandler = Rc::new(move |place, cx| {
            playback.update(cx, |playback, cx| {
                playback.start(queued.as_ref().clone(), place, from.clone(), cx)
            });
        });
        let library = Sonora::global(cx).library.clone();
        let listed = tracks.clone();
        let remove: crate::shared::track_card::RemoveHandler = Rc::new(move |place, cx| {
            let Some(track) = listed.get(place).cloned() else {
                return;
            };
            library.update(cx, |library, cx| {
                library.save_tracks(vec![track], false, cx)
            });
        });
        let row_playback = self.playback.clone();
        let height = snapped(cx.theme().metrics.list_row, window);
        let columns = match Chrome::room(window, cx).fits(ui::Room::Roomy) {
            true => 2,
            false => 1,
        };
        let rows = Deck::new("artist-favorite-songs")
            .rows(std::iter::repeat_n(height, count.div_ceil(columns)))
            .draw(move |row, _, cx| {
                div()
                    .flex()
                    .gap_2()
                    .children((0..columns).map(|column| {
                        let place = row * columns + column;
                        div().flex_1().min_w_0().when(place < count, |this| {
                            this.child(
                                crate::shared::track_card::TrackCard::new(
                                    "artist-favorite-song",
                                    place,
                                    tracks.clone(),
                                    row_playback.clone(),
                                )
                                .detailed(true)
                                .start(Some(start.clone()))
                                .remove("menu-remove-from-library", remove.clone())
                                .render(cx),
                            )
                        })
                    }))
                    .into_any_element()
            });
        Some(
            Modal::new("artist-favorites-dialog", t!("artist-favorite-songs"))
                .w(cx.theme().metrics.cover * FAVORITES_WIDTH)
                .child(rows)
                .when(count == 0, |modal| {
                    modal.child(Label::new(t!("library-no-songs")).vacant())
                })
                .close_button()
                .on_dismiss(cx.listener(|this, _, _, cx| {
                    this.favorites_open = false;
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    /// The About section, left out when the artist's provider keeps no biographies.
    fn about(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let detail = self.detail.read(cx);
        let shelf = Shelf::of(detail.id()?);
        if !Sonora::global(cx)
            .session
            .read(cx)
            .features_of(shelf)
            .has::<ArtistBios>()
        {
            return None;
        }
        let artist = detail.artist()?;
        let about = AboutArtist::new("artist-about", artist.name.clone())
            .cover(artist.cover_large.clone())
            .biography(artist.biography.clone())
            .on_open(cx.listener(|this, _, _, cx| {
                this.about_open = true;
                cx.notify();
            }));

        Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .pt_6()
                .child(PagedHead::new("artist-about-section", t!("artist-about")))
                .child(div().flex().child(about))
                .into_any_element(),
        )
    }

    /// Closes the open artist dialog and says whether one was dismissed.
    pub(crate) fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.favorites_open {
            self.favorites_open = false;
            cx.notify();
            return true;
        }
        if !self.about_open {
            return false;
        }
        self.about_open = false;
        cx.notify();
        true
    }

    fn about_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.about_open {
            return None;
        }
        let artist = self.detail.read(cx).artist()?;

        Some(
            about_modal(
                artist.name.clone().into(),
                artist.biography.clone(),
                None,
                &self.about_bar,
                cx,
            )
            .action(
                Button::new("artist-about-close")
                    .label(t!("common-dismiss"))
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.about_open = false;
                        cx.notify();
                    })),
            )
            .on_dismiss(cx.listener(|this, _, _, cx| {
                this.about_open = false;
                cx.notify();
            }))
            .into_any_element(),
        )
    }

    /// The page an artist shows instead of its hero and its tables when it cannot be read: the
    /// No connection state as soon as the network is gone, whatever this page happens to hold,
    /// and the failure of its own load otherwise. Opening the same artist again is the retry.
    fn failure(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let id = self.detail.read(cx).id()?.to_owned();
        let reason = match trouble::unreachable(Shelf::of(&id), cx) {
            true => None,
            false => Some(self.detail.read(cx).error()?.to_owned()),
        };
        let detail = self.detail.clone();

        Some(
            trouble::lost(
                "artist-lost",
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

impl Tooled for ArtistView {
    fn toolbar(&self) -> Entity<Toolbar> {
        self.toolbar.clone()
    }

    fn tools(&self, _cx: &App) -> Vec<Tool> {
        let viewed = self.me.clone();

        vec![tools::views(&self.popovers, self.mode, move |mode, cx| {
            viewed.update(cx, |view, cx| view.set_mode(mode, cx)).ok();
        })]
    }
}

impl Render for ArtistView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let artist = self.detail.read(cx);
        let owner = artist.id().map(Shelved::item);
        let cover = artist
            .artist()
            .and_then(|artist| artist.cover_large.clone());
        self.cover_viewer.update(cx, |viewer, cx| {
            viewer.close_if_stale(owner.as_ref(), cover.as_deref(), window, cx)
        });
        if let Some(failure) = self.failure(cx) {
            CoverViewer::unseen(&self.cover_viewer, cx);
            return div()
                .id("artist-failure")
                .role(Role::Alert)
                .relative()
                .size_full()
                .child(failure)
                .into_any_element();
        }

        let theme = *cx.theme();
        let inset = theme.metrics.inset;
        let width = Page::inset_width(window, cx);
        let resized = self.width.follow(width);
        let scroll = self.scrollbar.read(cx).scroll().clone();
        self.settle_release_padding(scrolled(&scroll));
        self.hold_releases(window, cx);
        if resized {
            self.scrollbar
                .update(cx, |bar, cx| bar.set_max_offset(None, cx));
        }
        // an account with nothing of its own to play shows no popular tracks at all, and the
        // table that is not there takes no keys
        let silent = self.silent(cx);
        let listed = self.mode == Mode::List && !silent;
        if !listed && std::mem::take(&mut self.claimed) {
            ui::clear_listing(cx);
        }
        self.claimed = listed;

        let picked = self.track_context.and_then(|(place, position)| {
            self.popular
                .get(place)
                .cloned()
                .map(|track| (track, position))
        });
        let track_menu = picked.map(|(track, position)| {
            Popup::new(position, self.track_menu.for_track(&track, cx)).on_close(cx.listener(
                |this, _, _, cx| {
                    this.track_context = None;
                    cx.notify();
                },
            ))
        });

        let release_padding = self.release_padding;
        let tracks = (!silent && self.mode == Mode::Grid).then(|| self.popular(cx));
        let heading = match (listed, silent) {
            (true, _) => Some(
                PagedHead::new("artist-popular", t!("artist-popular"))
                    .action(self.favorites_link(cx))
                    .pb_3()
                    .into_any_element(),
            ),
            (_, true) => self.favorites_link(cx).map(|button| {
                div()
                    .flex()
                    .justify_end()
                    .pb_3()
                    .child(button)
                    .into_any_element()
            }),
            _ => None,
        };
        let upcoming = self.upcoming_release(cx);
        let grid = self.releases(window, cx);
        let about = self.about(cx);
        let rails = self.recommended(cx);
        let page = Page::new("artist-page", &self.scrollbar)
            .pt(inset)
            .pb(inset)
            .on_scroll(cx.listener(Self::release_scroll))
            .sticky_header(self.stage(cx), self.header(cx), window, cx)
            .child(div().px(inset).children(heading))
            .when(listed, |page| {
                page.table(&self.table).children(self.more_popular(cx))
            })
            .child(
                div()
                    .px(inset)
                    .children(tracks)
                    .children(upcoming)
                    .children(grid)
                    .children(rails)
                    .children(about),
            )
            .when(release_padding > Pixels::ZERO, |this| {
                this.child(div().h(release_padding).flex_none())
            });

        div()
            .relative()
            .size_full()
            .child(page)
            .when_some(track_menu, |this, menu| this.child(menu))
            .children(self.about_dialog(cx))
            .children(self.favorites_dialog(window, cx))
            .child(self.cover_viewer.clone())
            .into_any_element()
    }
}

/// The facts under the artist's name: the listener count, then the follower count. The follower
/// count takes its own id, so it keeps the same id whether or not a listener count is shown.
fn artist_meta(listeners: Option<SharedString>, followers: Option<SharedString>) -> HeroMetaStrip {
    let strip = HeroMetaStrip::new();
    let strip = match listeners {
        Some(listeners) => strip.text(listeners),
        None => strip,
    };
    match followers {
        Some(followers) => strip.item(Label::new(followers).spoken("artist-followers")),
        None => strip,
    }
}

/// Where the releases that pass `filter` stand among the artist's albums, newest first. A filter
/// that lets singles through leaves out what a page of them still to come would push down. An album
/// stands there once, as its plainest version, and the others are on that version's own page. The
/// whole list leaves out advance singles. The filter for singles shows every one of them, since not
/// every service lists a remix on the page of its song.
fn releases_in(detail: &ArtistDetail, filter: ReleaseFilter) -> impl Iterator<Item = usize> + '_ {
    let albums = match filter.matches(ReleaseType::Single) {
        true => detail.settled_albums(),
        false => detail.albums(),
    };
    albums
        .iter()
        .enumerate()
        .filter(move |(_, album)| filter.matches(album.release_type))
        .filter(move |(_, album)| match filter {
            ReleaseFilter::Singles => true,
            _ => !detail.is_repeat(&album.id),
        })
        .filter(move |(_, album)| filter != ReleaseFilter::All || !detail.is_advance(&album.id))
        .map(|(index, _)| index)
}

fn release_gap(window: &Window) -> Pixels {
    snapped(window.rem_size() * 1.5, window)
}
