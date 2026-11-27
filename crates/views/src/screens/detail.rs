use gpui::accesskit::{Role, Toggled};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Hsla, Pixels, Point, Render, ScrollHandle,
    SharedString, WeakEntity, Window, div, px,
};

use std::rc::Rc;

use i18n::t;
use music::{Album, AlbumDetail, Arrival, Playlist, ReleaseType, Track};
use router::{Destination, navigate};
use state::{
    AppSettings, Collection, Detail, DownloadsChanged, FilterValue, LibraryEvent, Origin, Outcome,
    Playback, Progress, Reorder, Shelf, Sonora, Toasts,
};
use ui::{
    ActiveTheme as _, ArrowRing, Button, InlineLink, InlineLinks, Menu, Picker, Popovers, Popup,
};
use ui::{
    ColumnSpec, FilterChange, Listing as _, MIN_CONTENT, Pending, Pin, PinKind, Scrollbar,
    Scroller, TableDelegate, TableEvent, TableState, Text, table,
};

use crate::shared::menus::{album_menu, playlist_menu};
use crate::shared::trouble;

use crate::chrome::tools::{self, Sliders};
use crate::chrome::{Chrome, Searchable, Toolbar, Tooled};
use crate::shared::album_grid::CardGrid;
use crate::shared::blend::Joined;
use crate::shared::cards;
use crate::shared::cover_viewer::CoverViewer;
use crate::shared::hero::{
    ACTION_GAP, HeroMetaStrip, HeroPlayButton, PageHero, copyright_notices, release_date_label,
};
use crate::shared::shelves::{Rail, RailSpec};
use crate::shared::tracks::{
    PlaybackStatus, TrackField, TrackSource, Tracks, drop_picked, playback_status, playlist_columns,
};
use crate::shared::{cells, page};

const SEARCH_FILTER: &str = "search-query";
const PINNED: [&str; 3] = ["cover", "title", "name"];

enum Saveable {
    Album(Album),
    Playlist(Playlist),
}

/// Which list the recommendation rail shows: releases, or artists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RailTab {
    Albums,
    Artists,
}

impl RailTab {
    fn id(self) -> &'static str {
        match self {
            Self::Albums => "rail-tab-albums",
            Self::Artists => "rail-tab-artists",
        }
    }

    fn label(self) -> SharedString {
        match self {
            Self::Albums => t!("nav-albums"),
            Self::Artists => t!("album-tab-artists"),
        }
    }
}

struct DetailTracks(Entity<Detail>);

impl Tracks for DetailTracks {
    fn tracks<'a>(&self, cx: &'a App) -> Joined<'a, Track> {
        self.0.read(cx).tracks().into()
    }

    fn is_loading(&self, cx: &App) -> bool {
        self.0.read(cx).is_loading()
    }

    /// As many rows as the header says the album or playlist holds, or a screenful when the
    /// page opened without a header or with a provider that reports no count.
    fn pending(&self, cx: &App) -> Option<Pending> {
        let detail = self.0.read(cx);
        if !detail.is_loading() {
            return None;
        }
        Some(
            match detail.header().map_or(0, |header| header.track_count) {
                0 => Pending::Screen,
                count => Pending::Rows(count as usize),
            },
        )
    }

    /// Your own playlist's songs come in the order its provider says. Anyone else's playlist is
    /// in its curator's order, and an album's never by when they were added.
    fn arrival(&self, cx: &App) -> Option<Arrival> {
        let detail = self.0.read(cx);
        if detail.kind() != Some(Collection::Playlist) || !detail.playlist()?.owned {
            return None;
        }
        let shelf = Shelf::of(detail.id()?);
        Sonora::global(cx)
            .session
            .read(cx)
            .capabilities_of(shelf)
            .playlist_arrival
    }
}

pub(crate) struct DetailView {
    detail: Entity<Detail>,
    playback: Entity<Playback>,
    playback_status: PlaybackStatus,
    width: Pixels,
    scrollbar: Entity<Scrollbar>,
    table: Entity<TableState<TrackSource>>,
    settings: Entity<AppSettings>,
    section: &'static str,
    sorted: Option<String>,
    /// The row the listener last moved and the track on it, kept picked across rebuilds.
    moved: Option<(usize, String)>,
    shown: Option<String>,
    context_menu: Option<Point<Pixels>>,
    cover_viewer: Entity<CoverViewer>,
    toolbar: Entity<Toolbar>,
    popovers: Popovers,
    sliders: Sliders,
    me: WeakEntity<Self>,
    /// The recommendation rail under the table.
    rails: Vec<Rail>,
    /// Which list the recommendation rail shows.
    rail_tab: RailTab,
}

impl DetailView {
    pub(crate) fn new(
        detail: Entity<Detail>,
        playback: Entity<Playback>,
        columns: &'static [ColumnSpec<TrackField>],
        show_liked: bool,
        section: &'static str,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = Sonora::global(cx).settings.clone();
        let saved = settings.read(cx).table(section);
        let width = MIN_CONTENT;

        let id = cx.entity_id();
        let scrollbar = cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id));
        let table = cx.new(|cx| {
            let playlist_scrollbar = cx.new(|_| Scrollbar::inset().watching(id));
            crate::shared::tracks::follow_downloads(cx);
            let source = TrackSource::new(
                columns,
                DetailTracks(detail.clone()),
                playback.clone(),
                playlist_scrollbar,
                cx,
            );
            let source = match show_liked {
                true => source.with_liked(Sonora::global(cx).library.clone()),
                false => source,
            };
            let source = match section == "playlist" {
                true => source.with_playlist(detail.clone()),
                false => source,
            };
            let source = match section == "album" {
                true => source.with_album(detail.clone()),
                false => source,
            };
            let source = source.from({
                let detail = detail.clone();
                move |cx: &App| {
                    let detail = detail.read(cx);
                    match (detail.album(), detail.playlist()) {
                        (Some(album), _) => {
                            Some(Origin::album(album.id.clone()).named(album.name.clone()))
                        }
                        (_, Some(list)) => {
                            Some(Origin::playlist(list.id.clone()).named(list.name.clone()))
                        }
                        _ => None,
                    }
                }
            });
            let source = source.table(cx.weak_entity());
            let mut delegate = TableDelegate::new(source, width, cx).with_column_menu(&PINNED);
            delegate.set_layout(saved, cx);
            TableState::new(delegate, cx).follow(&scrollbar, cx)
        });

        cx.observe(&detail, |this, detail, cx| {
            let shown = detail.read(cx).id().map(str::to_owned);
            if this.shown != shown {
                this.shown = shown;
                this.moved = None;
                this.restore_search(cx);
                this.rails.clear();
                this.rail_tab = RailTab::Albums;
                this.scrollbar
                    .read(cx)
                    .scroll()
                    .set_offset(gpui::Point::default());
                this.restore_sorting(cx);
                // The rows belong to another detail now, so its filters must not leak across.
                this.table.filter(FilterChange::Reset, cx);
            }
            this.retune(cx);
            this.rebuild(cx);
            if !detail.read(cx).is_loading() {
                this.restore_filters(cx);
            }
            cx.notify();
        })
        .detach();

        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, move |this, _, cx| {
            if show_liked {
                this.table.update(cx, |table, cx| table.refresh(cx));
            }
            cx.notify();
        })
        .detach();

        if section == "playlist" {
            let library = Sonora::global(cx).library.clone();
            cx.subscribe(&library, |_, _, event, cx| {
                let LibraryEvent::PlaylistGone(id) = event else {
                    return;
                };
                let trail = router::trail(cx);
                if trail.read(cx).current() != router::Destination::Playlist(id.clone().into()) {
                    return;
                }
                match trail.read(cx).can_go_back() {
                    true => router::back(cx),
                    false => router::navigate(
                        router::Destination::Library(router::LibraryTab::Playlists),
                        cx,
                    ),
                }
            })
            .detach();
        }

        if section == "album" {
            cx.subscribe(&detail, |_, _, event, cx| {
                let state::DetailEvent::AlbumGone(id) = event;
                if router::trail(cx).read(cx).current()
                    == router::Destination::Album(id.clone().into())
                {
                    router::replace(router::Destination::Library(router::LibraryTab::Albums), cx);
                }
            })
            .detach();
        }

        // Progress only redraws the download button. A filtered table rebuilds when what it
        // shows may have changed, since a rebuild drops the open menu and the selection.
        let downloads = Sonora::global(cx).downloads.clone();
        cx.observe(&downloads, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&downloads, |this, _, _: &DownloadsChanged, cx| {
            if this.table.narrowed(cx) {
                this.rebuild(cx);
            }
            cx.notify();
        })
        .detach();

        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();

        let current_playback = playback_status(&playback, cx);
        cx.observe(&playback, |this, playback, cx| {
            let current = playback_status(&playback, cx);
            if this.playback_status == current {
                return;
            }
            this.playback_status = current;
            this.table.update(cx, |table, cx| table.refresh(cx));
            cx.notify();
        })
        .detach();

        cx.subscribe(&table, |this, _, event, cx| match event {
            TableEvent::DoubleClicked(display) => {
                if !this.detail.read(cx).previewing_playlist() {
                    page::play(&this.table, &this.playback, *display, cx);
                }
            }
            TableEvent::Activated(display) => {
                if !this.detail.read(cx).previewing_playlist() {
                    page::play_or_toggle(&this.table, &this.playback, *display, cx);
                }
            }
            TableEvent::Removed => drop_picked(&this.table, cx),
            TableEvent::Moved { from, to } => this.move_track(*from, *to, cx),
            TableEvent::MoveRefused => {
                let key = match this.detail.read(cx).reorder(cx) {
                    Reorder::Ruled => "toast-playlist-reorder-ruled",
                    _ => "toast-playlist-reorder-unsupported",
                };
                Toasts::show(Outcome::Info, key, cx)
            }
            _ => this.persist(cx),
        })
        .detach();

        let cover_viewer = cx.new(CoverViewer::new);
        // The hero cover hides while the viewer shows it, until the cover lands back on it.
        cx.observe(&cover_viewer, |_, _, cx| cx.notify()).detach();

        let shown = detail.read(cx).id().map(str::to_owned);
        let me = cx.entity();
        let toolbar = Toolbar::searchable(&me, cx);
        if section == "playlist" {
            toolbar.update(cx, |toolbar, cx| toolbar.set_hint("filter-track-list", cx));
        }

        let mut view = Self {
            detail,
            playback,
            playback_status: current_playback,
            width,
            scrollbar,
            table,
            settings,
            section,
            sorted: None,
            moved: None,
            shown,
            context_menu: None,
            cover_viewer,
            toolbar,
            popovers: Popovers::default(),
            sliders: Sliders::for_tracks(id, cx),
            me: me.downgrade(),
            rails: Vec::new(),
            rail_tab: RailTab::Albums,
        };
        view.restore_search(cx);
        view.table.update(cx, |table, cx| table.refresh(cx));
        if !view.detail.read(cx).is_loading() {
            view.restore_filters(cx);
        }
        view
    }

    /// Restores the playlist's saved query without treating it as an edit.
    fn restore_search(&mut self, cx: &mut Context<Self>) {
        let query = match (self.section, self.detail.read(cx).id()) {
            ("playlist", Some(id)) => self
                .settings
                .read(cx)
                .filters(&format!("playlist:{id}"))
                .and_then(|filters| match filters.get(SEARCH_FILTER) {
                    Some(FilterValue::Text(query)) => Some(query.clone()),
                    _ => None,
                })
                .unwrap_or_default(),
            _ => String::new(),
        };
        self.table
            .update(cx, |table, cx| table.delegate_mut().set_query(&query, cx));
        self.toolbar
            .update(cx, |toolbar, cx| toolbar.switch_query(&query, cx));
    }

    fn retune(&mut self, cx: &mut Context<Self>) {
        if self.section != "playlist" {
            return;
        }

        let detail = self.detail.read(cx);
        let blend = detail.playlist().is_some_and(|list| list.blend);
        let shared = detail.tracks().iter().any(|track| track.added_by.is_some());
        let columns = playlist_columns(blend, shared);

        self.table.update(cx, |table, cx| {
            if table.delegate_mut().source_mut().set_columns(columns) {
                table.rebuild(cx);
            }
        });
    }

    /// Rebuilds the rows with nothing picked, except a row the listener just moved, which
    /// stays picked while the pick and the track are still on it, so the next Alt+arrow moves
    /// it on.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let tracks = self.detail.read(cx).tracks();
        let picked = self.table.read(cx).delegate().selected();
        let moved = self.moved.take().filter(|(row, id)| {
            picked == Some(*row) && tracks.get(*row).and_then(|track| track.id.as_ref()) == Some(id)
        });
        self.table.update(cx, |table, cx| {
            let delegate = table.delegate_mut();
            delegate.clear_selection();
            if let Some((row, _)) = &moved {
                delegate.select(*row);
            }
            table.rebuild(cx);
        });
        self.moved = moved;
    }

    /// Moves a playlist row, and picks it at its new place once the move has started.
    fn move_track(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let started = self
            .detail
            .update(cx, |detail, cx| detail.move_track(from, to, cx));
        if !started {
            return;
        }
        let id = self
            .detail
            .read(cx)
            .tracks()
            .get(to)
            .and_then(|track| track.id.clone());
        self.moved = id.map(|id| (to, id));
        self.table.update(cx, |table, cx| {
            table.delegate_mut().select(to);
            cx.notify();
        });
    }

    fn sort_key(&self, cx: &App) -> String {
        match self.detail.read(cx).id() {
            Some(id) if self.section == "playlist" => format!("{}:{id}", self.section),
            _ => self.section.to_owned(),
        }
    }

    fn restore_sorting(&mut self, cx: &mut Context<Self>) {
        let key = self.sort_key(cx);
        if self.sorted.as_deref() == Some(key.as_str()) {
            return;
        }
        self.sorted = Some(key.clone());

        let sorting = self.settings.read(cx).sorting(&key);
        self.table.clone().set_sorting(sorting.flatten(), cx);
    }

    fn persist(&mut self, cx: &mut Context<Self>) {
        let key = self.sort_key(cx);
        page::store(
            &self.settings.clone(),
            &self.table.clone(),
            self.section,
            &key,
            cx,
        );
    }

    fn sift(&mut self, change: FilterChange, cx: &mut Context<Self>) {
        page::filter(&self.settings, &self.table, &self.sort_key(cx), change, cx);
        self.persist(cx);
        cx.notify();
    }

    /// Fills filter axes the storage names for the detail on show. See `LibraryView::restore`.
    fn restore_filters(&mut self, cx: &mut Context<Self>) {
        let key = self.sort_key(cx);
        page::restore(&self.settings.clone(), &self.table, &key, cx);
    }

    fn header(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let header = self.detail.read(cx).header();
        let kind = header
            .map(|header| header.kind)
            .or_else(|| self.detail.read(cx).kind())
            .unwrap_or(Collection::Album);
        let release = header
            .and_then(|header| header.release)
            .unwrap_or(ReleaseType::Album);
        let title = header
            .map(|header| SharedString::from(header.title.clone()))
            .unwrap_or_default();
        let artist = header.and_then(|header| header.artist.clone());
        let artist_refs = header
            .map(|header| header.artist_refs.clone())
            .unwrap_or_default();
        let owner = header.and_then(|header| header.owner.clone());
        let release_date = header.and_then(|header| header.release_date);
        let owner_name = header.and_then(|header| header.owner_name.clone());
        let track_count = header.map(|header| header.track_count).unwrap_or(0);
        let listed = self.detail.read(cx).tracks();
        let duration: std::time::Duration = listed.iter().map(|track| track.duration).sum();
        let eyebrow = match kind {
            Collection::Playlist => t!("kind-playlist"),
            Collection::Album => i18n::lookup(cards::release_key(release), None),
        };

        let mut strip = HeroMetaStrip::new();
        if let Some(artist) = artist {
            strip = strip.item(cells::artist_links(
                "detail-artist",
                artist_refs,
                artist,
                muted,
            ));
        }
        if let Some(owner) = owner {
            strip = strip.item(
                InlineLinks::new(
                    SharedString::new_static("detail-owner"),
                    [InlineLink::new(owner.name.clone(), Some(owner.id.into()))],
                    owner.name,
                    muted,
                )
                .on_click(|id, cx| navigate(Destination::User(id), cx))
                .truncate(),
            );
        }
        if let Some(release_date) = release_date {
            strip = strip.text(release_date_label(release_date));
        }
        if let Some(owner_name) = owner_name {
            strip = strip.text(owner_name);
        }
        if track_count > 0 {
            strip = strip.text(t!("count-songs", count = track_count));
        }
        strip = strip.duration(duration);

        let mut play = HeroPlayButton::listed("play-detail", &self.table, self.playback.clone());
        let mut shuffle =
            HeroPlayButton::shuffle_listed("shuffle-detail", &self.table, self.playback.clone());
        if self.detail.read(cx).previewing_playlist() {
            play = play.load_origin(None);
            shuffle = shuffle.load_origin(None);
        }
        let menu = self.menu(cx);
        // Buttons whose action the overflow menu also offers fold into it from the right when
        // the row runs out of room, Download first and Shuffle last. Play and More always show.
        let mut spare = match menu.is_some() {
            true => {
                let gap = ACTION_GAP.to_pixels(window.rem_size());
                let step = Button::width(std::iter::empty::<SharedString>(), window) + gap;
                let room = PageHero::room(self.width - theme.metrics.inset * 2., window, cx);
                ((room - play.width(window) - step) / step).floor().max(0.) as usize
            }
            false => usize::MAX,
        };
        let mut fits = || match spare {
            0 => false,
            _ => {
                spare -= 1;
                true
            }
        };
        let (shuffle, folded) = match fits() {
            true => (Some(shuffle), None),
            false => (None, Some(shuffle.shuffle_item(cx))),
        };
        let library = self.library_button(cx).filter(|_| fits());
        let download = self.download_button(cx).filter(|_| fits());
        let overflow = menu.map(|menu| {
            Picker::icon("detail-overflow", &self.popovers, "icons/ellipsis.svg")
                .tooltip("common-more")
                .large()
                .left()
                .menu(menu.lead(folded))
        });
        let actions = div()
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(ACTION_GAP)
            .child(play)
            .children(shuffle)
            .children(library)
            .children(download)
            .children(overflow);

        let cover = header.and_then(|header| header.cover.clone());
        let detail = self.detail.read(cx);
        let pin = match kind {
            Collection::Album => detail.album().map(|album| album.id.as_str()),
            Collection::Playlist => detail.id(),
        }
        .map(|id| {
            let kind = match kind {
                Collection::Album => PinKind::Album,
                Collection::Playlist => PinKind::Playlist,
            };
            Pin::new(kind, id, title.clone()).cover(cover.clone())
        });

        let view = self.me.clone();
        let view_cover = cover.clone().map(|cover| {
            let view = self.me.clone();
            let title = title.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| {
                    this.open_cover_viewer(title.clone(), cover.clone(), cx);
                })
                .ok();
            }
        });
        PageHero::new("detail-hero", title)
            .pending(header.is_none() && self.detail.read(cx).is_loading())
            .pin(pin)
            .cover(cover)
            .cover_preview(header.and_then(|header| header.cover_preview.clone()))
            .cover_away(self.cover_viewer.read(cx).is_open())
            .when_some(view_cover, |hero, on_cover| hero.on_cover_click(on_cover))
            .top_bar(eyebrow, self.toolbar.clone())
            .meta(strip)
            .actions(actions)
            .drag_start(move |event, window, cx| {
                window.prevent_default();
                view.update(cx, |this, cx| {
                    this.context_menu = Some(event.position);
                    cx.notify();
                })
                .ok();
            })
            .into_any_element()
    }

    /// Opens the album's or the playlist's `large` cover in the viewer.
    fn open_cover_viewer(&mut self, title: SharedString, large: String, cx: &mut Context<Self>) {
        let owner = self.detail.read(cx).id().map(str::to_owned);
        self.cover_viewer.update(cx, |viewer, cx| {
            viewer.open(owner, title, large, false, cx);
        });
    }

    fn library_button(&self, cx: &App) -> Option<Button> {
        let theme = *cx.theme();
        let library = Sonora::global(cx).library.clone();
        let detail = self.detail.read(cx);
        let id = detail.id()?.to_owned();

        let (target, saved, busy) = match detail.header()?.kind {
            Collection::Album => {
                let album = detail.album()?.clone();
                let saved = library.read(cx).saved_album(&album.id);
                let busy = library.read(cx).pending_album(&album.id);
                (Saveable::Album(album), saved, busy)
            }
            Collection::Playlist => {
                let known = library.read(cx).playlist(&id).cloned();
                let playlist = known.clone().or_else(|| detail.playlist().cloned())?;
                if playlist.owned {
                    return None;
                }
                (Saveable::Playlist(playlist), known.is_some(), false)
            }
        };

        let heart = Button::new("detail-toggle-library")
            .outline()
            .icon(match saved {
                true => "icons/heart-filled.svg",
                false => "icons/heart.svg",
            })
            .tooltip(match saved {
                true => "menu-remove-from-library",
                false => "menu-add-to-library",
            })
            .disabled(busy);

        Some(
            match saved {
                true => heart.tint(theme.primary),
                false => heart,
            }
            .on_click(move |_, _, cx| {
                library.update(cx, |library, cx| match &target {
                    // Over a catalog the heart only unstars, so it is the way back and needs no
                    // toast.
                    Saveable::Album(album)
                        if saved && !library.shape(Shelf::of(&album.id)).is_catalog() =>
                    {
                        library.toggle_album(album.clone(), cx)
                    }
                    Saveable::Album(album) => library.heart_album(album.clone(), cx),
                    Saveable::Playlist(playlist) if saved => {
                        library.remove_playlist_from_library(playlist.id.clone(), cx)
                    }
                    Saveable::Playlist(playlist) => {
                        library.add_playlist_to_library(playlist.clone(), cx)
                    }
                });
            }),
        )
    }

    /// Downloads the album or playlist for offline play, or removes its download. It shows for a
    /// provider whose tracks can be downloaded, and for one that is offline with this page
    /// downloaded.
    fn download_button(&self, cx: &App) -> Option<Button> {
        let theme = *cx.theme();
        let sonora = Sonora::global(cx);
        let downloads = sonora.downloads.clone();
        let detail = self.detail.read(cx);
        let id = detail.id()?.to_owned();
        if music::is_local_id(&id) {
            return None;
        }
        let kind = detail.header()?.kind;
        let progress = downloads.read(cx).set(kind, &id);
        if progress.is_none() && !sonora.session.read(cx).capabilities().downloads {
            return None;
        }
        let album = detail.album().cloned();
        let playlist = detail.playlist().cloned();
        let page = self.detail.clone();
        let share = downloads.read(cx).share(kind, &id);
        let ring = |done: f32, color: Hsla| {
            ArrowRing::new("detail-download-ring", Some(done)).color(color)
        };
        let button = Button::new("detail-download").outline();
        Some(
            match progress {
                None => button.icon("icons/download.svg").tooltip("menu-download"),
                Some(Progress::Failed) => button
                    .leading(ring(share, theme.danger))
                    .tooltip("menu-download"),
                Some(Progress::Waiting | Progress::Running) => button
                    .leading(ring(share, theme.primary))
                    .tooltip("menu-downloading"),
                Some(Progress::Done) => button
                    .leading(ring(1., theme.primary))
                    .tooltip("menu-remove-download"),
            }
            .on_click(move |_, _, cx| {
                downloads.update(cx, |downloads, cx| match (progress, &album, &playlist) {
                    (None | Some(Progress::Failed), Some(_), _) => {
                        // Both come from the page as it is now, so a render never copies the
                        // whole track list and the album always goes with its own tracks.
                        let page = page.read(cx);
                        let Some(album) = page.album().cloned() else {
                            return;
                        };
                        let tracks = page.tracks().to_vec();
                        downloads.download_album(AlbumDetail { album, tracks }, cx);
                    }
                    (None | Some(Progress::Failed), None, Some(playlist)) => {
                        downloads.download_playlist_by_id(playlist, cx);
                    }
                    (None | Some(Progress::Failed), None, None) => {}
                    _ => downloads.remove_set(kind, &id, cx),
                })
            }),
        )
    }

    /// The recommendation rail under the table, on album pages only: related releases
    /// under the albums tab, similar artists under the artists tab. The tabs show while
    /// both lists hold something. A rail still on its way reads as skeletons only while
    /// nothing of it is up.
    fn recommended(
        &self,
        window: &Window,
        notify: &Rc<dyn Fn(&mut App)>,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let grid = CardGrid::layout(self.width - cx.theme().metrics.inset * 2., window);
        let card = grid.card;
        let columns = grid.columns.max(1);
        let detail = self.detail.read(cx);
        if detail.album().is_none() {
            return Vec::new();
        }
        let filling = detail.is_filling();
        let albums = detail.also_like().len();
        let artists = detail.similar().len();
        if albums == 0 && artists == 0 {
            return match filling {
                true => vec![Rail::pending(
                    t!("album-also-like"),
                    card,
                    columns,
                    window,
                    cx,
                )],
                false => Vec::new(),
            };
        }
        // A tab without a list behind it is not one the page can be on.
        let tab = match self.rail_tab {
            RailTab::Albums if albums == 0 => RailTab::Artists,
            RailTab::Artists if artists == 0 => RailTab::Albums,
            tab => tab,
        };

        let opened = self.me.clone();
        let tabs = match albums > 0 && artists > 0 {
            false => None,
            true => {
                let opened = opened.clone();
                Some(
                    div()
                        .flex()
                        .gap_1()
                        .children([RailTab::Albums, RailTab::Artists].into_iter().map(|tab| {
                            let opened = opened.clone();
                            Button::new(tab.id())
                                .label(tab.label())
                                .small()
                                .outline()
                                .selected(tab == self.rail_tab)
                                .aria_toggled(Toggled::from(tab == self.rail_tab))
                                .on_click(move |_, _, cx| {
                                    opened
                                        .update(cx, |this, cx| {
                                            if this.rail_tab == tab {
                                                return;
                                            }
                                            this.rail_tab = tab;
                                            for rail in &this.rails {
                                                rail.rewind();
                                            }
                                            cx.notify();
                                        })
                                        .ok();
                                })
                        }))
                        .into_any_element(),
                )
            }
        };
        let count = match tab {
            RailTab::Albums => albums,
            RailTab::Artists => artists,
        };
        vec![self.rails[0].render(
            RailSpec {
                tag: "detail-also-like",
                place: 0,
                title: t!("album-also-like"),
                count,
                tile: card,
                columns,
                tabs,
            },
            window,
            cx,
            notify,
            move |position, _, cx| {
                let Some(view) = opened.upgrade() else {
                    return div().into_any_element();
                };
                let held = view.read(cx);
                let detail = held.detail.read(cx);
                match tab {
                    RailTab::Albums => {
                        let Some(album) = detail.also_like().get(position) else {
                            return div().into_any_element();
                        };
                        let id = SharedString::from(format!("detail-also-like-{}", album.id));
                        cards::album_card(id, album, &held.playback, cx)
                            .tile(card)
                            .flat()
                            .aria_position_in_set(position + 1)
                            .aria_size_of_set(count)
                            .into_any_element()
                    }
                    RailTab::Artists => {
                        let Some(artist) = detail.similar().get(position) else {
                            return div().into_any_element();
                        };
                        let id = SharedString::from(format!("detail-similar-{}", artist.id));
                        cards::artist_card(id, artist, &held.playback, cx)
                            .tile(card)
                            .flat()
                            .aria_position_in_set(position + 1)
                            .aria_size_of_set(count)
                            .into_any_element()
                    }
                }
            },
        )]
    }

    /// The album's copyright and label lines under the table, or nothing on a playlist and on
    /// an album whose provider names neither.
    fn notices(&self, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let notices = copyright_notices(self.detail.read(cx).album()?);
        if notices.is_empty() {
            return None;
        }
        Some(
            div()
                .px(theme.metrics.pad * 2.)
                .pt_2()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .text_size(theme.text(Text::Tiny))
                .text_color(theme.muted_foreground)
                .children(
                    notices
                        .into_iter()
                        .enumerate()
                        .map(|(index, notice)| ui::spoken(("detail-notice", index), notice)),
                )
                .into_any_element(),
        )
    }

    fn menu(&self, cx: &App) -> Option<Menu> {
        let detail = self.detail.read(cx);
        let id = detail.id()?.to_owned();
        let header = detail.header()?;

        Some(match header.kind {
            Collection::Album => {
                let menus = self.table.read(cx).delegate().source().menu();
                album_menu(detail.album()?.clone(), self.playback.clone(), menus, cx)
            }
            Collection::Playlist => {
                let saved = Sonora::global(cx).library.read(cx).playlist(&id).cloned();
                let playlist = saved.or_else(|| detail.playlist().cloned())?;
                playlist_menu(playlist, self.playback.clone(), cx)
            }
        })
    }
}

impl Render for DetailView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let detail = self.detail.read(cx);
        let owner = detail.id().map(str::to_owned);
        let cover = detail.header().and_then(|header| header.cover.clone());
        self.cover_viewer.update(cx, |viewer, cx| {
            viewer.close_if_stale(owner.as_deref(), cover.as_deref(), window, cx)
        });
        if let Some(failure) = self.failure(cx) {
            return div()
                .id("detail-failure")
                .role(Role::Alert)
                .relative()
                .size_full()
                .child(failure)
                .into_any_element();
        }

        self.table.claim(cx);
        let inset = cx.theme().metrics.inset;
        let framed = page::framed(window, cx);
        let width = page::bleed_width(window, cx);
        if (width - self.width).abs() >= px(0.5) {
            self.width = width;
            self.table.set_width(width, cx);
        }

        let viewport = match framed {
            true => page::past_border(page::viewport(&self.scrollbar, inset, window, cx)),
            false => page::viewport(&self.scrollbar, inset, window, cx),
        };
        self.table
            .update(cx, |table, _| table.set_viewport(viewport));

        let context_menu = self.context_menu.and_then(|position| {
            let menu = self.menu(cx)?;
            Some(
                Popup::new(position, menu).on_close(cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    cx.notify();
                })),
            )
        });

        while self.rails.is_empty() {
            self.rails.push(Rail::new(cx.entity_id()));
        }
        for rail in &self.rails {
            rail.sync();
        }
        let weak = cx.entity().downgrade();
        let notify: Rc<dyn Fn(&mut App)> = Rc::new(move |cx: &mut App| {
            weak.update(cx, |_, cx| cx.notify()).ok();
        });
        let rails = self.recommended(window, &notify, cx);

        div()
            .relative()
            .size_full()
            .child(
                Scroller::new("detail-page", &self.scrollbar)
                    .hold()
                    .bottom_inset(crate::chrome::Chrome::track_bottom(cx))
                    .top_inset(page::below_head(window, cx))
                    .px(crate::chrome::Chrome::margin(window, cx))
                    .pt(inset)
                    .pb(inset)
                    .child(div().px(inset).child(self.header(window, cx)))
                    .child(page::bleed(table(&self.table), framed, cx))
                    .children(self.notices(cx))
                    .child(div().px(inset).pt_10().children(rails)),
            )
            .when_some(context_menu, |this, menu| this.child(menu))
            .child(self.cover_viewer.clone())
            .into_any_element()
    }
}

impl DetailView {
    /// The page an album or a playlist shows instead of its header and its table when it cannot
    /// be read: the No connection state as soon as the network is gone, whatever rows this page
    /// happens to hold, and the failure of its own load otherwise. A downloaded album or
    /// playlist opens from its kept copy instead, network or not.
    fn failure(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let detail = self.detail.read(cx);
        let id = detail.id()?.to_owned();
        let kept = detail.kind().is_some_and(|kind| {
            Sonora::global(cx)
                .downloads
                .read(cx)
                .set(kind, &id)
                .is_some()
        });
        if kept && detail.error().is_none() {
            return None;
        }
        let reason = match trouble::unreachable(&id, cx) {
            true => None,
            false => Some(self.detail.read(cx).error()?.to_owned()),
        };
        let detail = self.detail.clone();

        Some(
            trouble::lost(
                "detail-lost",
                t!("trouble-not-loaded"),
                reason.as_deref(),
                move |_, _, cx| {
                    detail.update(cx, |detail, cx| detail.reload(cx));
                },
                cx,
            )
            .size_full()
            .into_any_element(),
        )
    }
}

impl Searchable for DetailView {
    fn search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_query(query, cx);
            table.refresh(cx);
        });
        if self.section == "playlist" && self.detail.read(cx).id().is_some() {
            let key = self.sort_key(cx);
            self.settings.update(cx, |settings, cx| {
                let mut filters = settings.filters(&key).unwrap_or_default();
                if query.is_empty() {
                    filters.remove(SEARCH_FILTER);
                } else {
                    filters.insert(SEARCH_FILTER.into(), FilterValue::Text(query.into()));
                }
                settings.set_filters(&key, filters, cx);
            });
        }
        cx.notify();
    }

    fn hint() -> SharedString {
        "filter-album".into()
    }
}

impl Tooled for DetailView {
    fn toolbar(&self) -> Entity<Toolbar> {
        self.toolbar.clone()
    }

    fn tools(&self, cx: &App) -> Vec<AnyElement> {
        let axes = self.table.filters(cx);
        // Empty results must still offer a way to clear their filters.
        if axes.is_empty() && !self.table.narrowed(cx) {
            return Vec::new();
        }
        let filtered = self.me.clone();
        vec![tools::filters(
            &self.popovers,
            &self.sliders,
            axes,
            move |change, cx| {
                filtered.update(cx, |view, cx| view.sift(change, cx)).ok();
            },
            cx,
        )]
    }
}
