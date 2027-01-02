use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Hsla, Pixels, Point, Render, ScrollHandle,
    SharedString, Task, WeakEntity, Window, div,
};

use i18n::t;
use music::features::PlaylistArrival;
use music::{Album, AlbumDetail, Arrival, ItemId, Playlist, ReleaseType, Track};
use router::navigate;
use state::{
    AppSettings, Collection, Detail, DownloadsChanged, LibraryEvent, Origin, Outcome, Playback,
    PlaybackStatus, Progress, Reorder, Shelf, Sonora, Toasts,
};
use ui::{
    ActiveTheme as _, ArrowRing, Button, Card, InlineLink, InlineLinks, Label, Menu, Picker,
    Popovers, Popup, SortAxis,
};
use ui::{
    ColumnSpec, FilterChange, Listing as _, MIN_CONTENT, Pending, Pin, PinKind, Scrollbar,
    TableDelegate, TableEvent, TableState, Text, runtime, total,
};

use crate::shared::account::account_page;
use crate::shared::artist_links::ArtistLinks as _;
use crate::shared::menus::Item;
use crate::shared::trouble;

use crate::chrome::tools::{self, Sliders};
use crate::chrome::{Chrome, Searchable, Tool, Toolbar, Tooled};
use crate::shared::blend::Joined;
use crate::shared::cards;
use crate::shared::countdown;
use crate::shared::cover_viewer::CoverViewer;
use crate::shared::hero::{
    ACTION_GAP, HeroMetaStrip, HeroPlayButton, PageHero, copyright_notices, release_date_label,
};
use crate::shared::page::Page;
use crate::shared::shelved::Shelved;
use crate::shared::shelves::CardRail;
use crate::shared::stage::Stage;
use crate::shared::table_memory::TableMemory;
use crate::shared::tracks::{TrackField, TrackSource, TrackTable as _, Tracks, playlist_columns};

enum Saveable {
    Album(Album),
    Playlist(Playlist),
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

    /// The songs of a playlist the listener fills by hand come in the order its provider says.
    /// Blends and other lists whose order comes from recommendations, a curator or rules use
    /// the dates on the rows when the provider supplies them.
    fn arrival(&self, cx: &App) -> Option<Arrival> {
        let detail = self.0.read(cx);
        if detail.kind() != Some(Collection::Playlist) {
            return None;
        }
        let playlist = detail.playlist()?;
        if playlist.blend || !playlist.takes_tracks() {
            return None;
        }
        let shelf = Shelf::of(detail.id()?);
        Sonora::global(cx)
            .session
            .read(cx)
            .features_of(shelf)
            .get::<PlaylistArrival>()
            .map(|arrival| arrival.0)
    }

    /// A provider that lists playlists in the order songs were added dates none of their rows,
    /// so the loading page keeps no room for a Date added column it would drop on arrival.
    fn dates_rows(&self, cx: &App) -> bool {
        let detail = self.0.read(cx);
        if detail.kind() != Some(Collection::Playlist)
            || detail.playlist().is_some_and(|playlist| playlist.blend)
        {
            return true;
        }
        let Some(id) = detail.id() else {
            return true;
        };
        !Sonora::global(cx)
            .session
            .read(cx)
            .features_of(Shelf::of(id))
            .has::<PlaylistArrival>()
    }
}

/// How many tools the list of an album or a playlist has: search, filters and sorting.
const DETAIL_TOOLS: f32 = 3.;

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
    /// The first row of the run the listener last moved, or of the song they came for, and the
    /// tracks on it, kept picked across rebuilds.
    moved: Option<(usize, Vec<music::TrackId>)>,
    shown: Option<ItemId>,
    /// The favorites among the rows as the table last read them, see
    /// `TrackSource::favorites_stamp`.
    favorites: u64,
    context_menu: Option<Point<Pixels>>,
    cover_viewer: Entity<CoverViewer>,
    countdown_tick: Option<Task<()>>,
    toolbar: Entity<Toolbar>,
    popovers: Popovers,
    sliders: Sliders,
    me: WeakEntity<Self>,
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
            let mut delegate = TableDelegate::new(source, width, cx).with_column_menu(&["title"]);
            delegate.set_layout(saved, cx);
            TableState::new(delegate, cx).follow(&scrollbar, cx)
        });

        cx.observe(&detail, |this, detail, cx| {
            let shown = detail.read(cx).id().cloned();
            if this.shown != shown {
                this.shown = shown;
                this.moved = None;
                this.scrollbar
                    .read(cx)
                    .scroll()
                    .set_offset(gpui::Point::default());
                this.restore_sorting(cx);
                // The rows belong to another detail now, so its filters must not leak across.
                this.table.filter(FilterChange::Reset, cx);
                this.restore_filters(cx);
            }
            this.retune(cx);
            this.rebuild(cx);
            this.point_out(cx);
            cx.notify();
        })
        .detach();
        let finder = Sonora::global(cx).song_finder.clone();
        cx.observe(&finder, |this, _, cx| this.point_out(cx))
            .detach();

        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, move |this, _, cx| {
            // The library also reports changes that leave these rows alone, and sorting a long
            // playlist again for each of those would be wasted.
            if show_liked {
                let favorites = this.table.read(cx).delegate().source().favorites_stamp(cx);
                let changed = this.favorites != favorites;
                this.favorites = favorites;
                this.table.update(cx, |table, cx| match changed {
                    true => table.rebuild(cx),
                    false => table.refresh(cx),
                });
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
                if trail.read(cx).current() != router::Destination::Playlist(id.text().into()) {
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
                    == router::Destination::Album(id.text().into())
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

        let current_playback = PlaybackStatus::of(playback.read(cx), cx);
        cx.observe(&playback, |this, playback, cx| {
            if !this.playback_status.follow(playback.read(cx), cx) {
                return;
            }
            this.table.update(cx, |table, cx| table.refresh(cx));
            cx.notify();
        })
        .detach();

        cx.subscribe(&table, |this, _, event, cx| match event {
            TableEvent::DoubleClicked(display) => {
                if !this.detail.read(cx).previewing_playlist() {
                    this.table.play(*display, cx);
                }
            }
            TableEvent::Activated(display) => {
                if !this.detail.read(cx).previewing_playlist() {
                    this.table.play_or_toggle(*display, cx);
                }
            }
            TableEvent::Removed => this.table.drop_picked(cx),
            TableEvent::Moved { from, to } => this.move_track(*from, *to, cx),
            TableEvent::MovedMany { rows, gap } => this.move_tracks(rows.clone(), *gap, cx),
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

        let me = cx.entity();
        let toolbar = Toolbar::searchable(&me, cx);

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
            shown: None,
            favorites: 0,
            context_menu: None,
            cover_viewer,
            countdown_tick: None,
            toolbar,
            popovers: Popovers::default(),
            sliders: Sliders::default(),
            me: me.downgrade(),
        };
        view.restore_filters(cx);
        view
    }

    fn retune(&mut self, cx: &mut Context<Self>) {
        if self.section != "playlist" {
            return;
        }

        let detail = self.detail.read(cx);
        let blend = detail.playlist().is_some_and(|list| list.blend);
        let shared = detail
            .tracks()
            .iter()
            .any(|track| track.meta.added_by.is_some());
        let columns = playlist_columns(blend, shared);

        self.table.update(cx, |table, cx| {
            if table.delegate_mut().source_mut().set_columns(columns) {
                table.rebuild(cx);
            }
        });
    }

    /// Deals the Random sort a new order, so a refresh of the page reshuffles it.
    pub(crate) fn reshuffle(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, _| {
            table.delegate_mut().source_mut().reshuffle();
        });
        self.rebuild(cx);
        cx.notify();
    }

    /// Rebuilds the rows with nothing picked, except the rows the listener just moved, which
    /// stay picked while the pick and the tracks are still on them, so the next Alt+arrow or
    /// drag moves them on.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let tracks = self.detail.read(cx).tracks();
        let picked = self.table.read(cx).delegate().picked();
        let moved = self.moved.take().filter(|(at, ids)| {
            picked.iter().copied().eq(*at..at + ids.len())
                && ids.iter().enumerate().all(|(offset, id)| {
                    tracks.get(at + offset).and_then(|track| track.id.as_ref()) == Some(id)
                })
        });
        self.table.update(cx, |table, cx| {
            let delegate = table.delegate_mut();
            delegate.clear_selection();
            if let Some((at, ids)) = &moved {
                delegate.select_span(*at, at + ids.len() - 1);
            }
            table.rebuild(cx);
        });
        self.moved = moved;
    }

    /// Picks the song the listener came to the album for and scrolls to it, once its rows are here.
    fn point_out(&mut self, cx: &mut Context<Self>) {
        let finder = Sonora::global(cx).song_finder.clone();
        let detail = self.detail.read(cx);
        let Some((id, tracks)) = detail
            .album()
            .map(|album| (album.id.clone(), detail.tracks()))
        else {
            return;
        };
        let tracks = tracks.to_vec();
        let row = finder.update(cx, |finder, _| finder.point_out(&id, &tracks));
        let Some(row) = row else {
            return;
        };
        let track = tracks[row].id.clone();
        // the rows are built again as the rest of the page arrives
        self.moved = track.map(|track| (row, vec![track]));
        self.table.update(cx, |table, cx| {
            table.delegate_mut().point_out(row);
            cx.notify();
        });
        cx.notify();
    }

    /// Moves a playlist row, and picks it at its new place once the move has started.
    fn move_track(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let started = self
            .detail
            .update(cx, |detail, cx| detail.move_track(from, to, cx));
        if !started {
            return;
        }
        self.keep_moved(to, 1, cx);
    }

    /// Moves a playlist selection, and picks the moved rows at their new place once the move
    /// has started.
    fn move_tracks(&mut self, rows: Vec<usize>, gap: usize, cx: &mut Context<Self>) {
        let landed = self
            .detail
            .update(cx, |detail, cx| detail.move_tracks(&rows, gap, cx));
        if let Some(at) = landed {
            self.keep_moved(at, rows.len(), cx);
        }
    }

    /// Picks the `count` rows that landed at `at` and remembers their tracks, so a rebuild
    /// keeps them picked.
    fn keep_moved(&mut self, at: usize, count: usize, cx: &mut Context<Self>) {
        if count == 0 {
            return;
        }
        let last = at + count - 1;
        let ids = self
            .detail
            .read(cx)
            .tracks()
            .iter()
            .skip(at)
            .take(count)
            .map(|track| track.id.clone())
            .collect::<Option<Vec<_>>>()
            .filter(|ids| ids.len() == count);
        self.moved = ids.map(|ids| (at, ids));
        self.table.update(cx, |table, cx| {
            table.delegate_mut().select_span(at, last);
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

        let sorting = TableMemory::of(&key).sorting(&self.settings, cx);
        self.table.clone().set_sorting(sorting, cx);
    }

    fn persist(&mut self, cx: &mut Context<Self>) {
        let key = self.sort_key(cx);
        let memory = TableMemory {
            layout: self.section,
            sort: &key,
        };
        memory.store(&self.settings, &self.table, cx);
    }

    fn sift(&mut self, change: FilterChange, cx: &mut Context<Self>) {
        self.table.filter(change, cx);
        self.persist(cx);
        cx.notify();
    }

    /// Fills filter axes the storage names for the detail on show. See `LibraryView::restore`.
    fn restore_filters(&mut self, cx: &mut Context<Self>) {
        let key = self.sort_key(cx);
        TableMemory::of(&key).restore(&self.settings, &self.table, cx);
    }

    fn header(&self, window: &mut Window, cx: &Context<Self>) -> PageHero {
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
        let duration = total(listed.iter().map(|track| track.duration));
        let eyebrow = match kind {
            Collection::Playlist => t!("kind-playlist"),
            Collection::Album => i18n::lookup(cards::release_key(release), None),
        };

        let mut strip = HeroMetaStrip::new();
        if let Some(artist) = artist {
            strip = strip.lead(move |color| {
                InlineLinks::artists("detail-artist", &artist_refs, artist, color)
            });
        }
        if let Some(owner) = owner {
            let shelf = self
                .detail
                .read(cx)
                .id()
                .map_or(Shelf::Streaming, Shelf::of);
            let page = account_page(&owner.id, shelf, cx);
            let link = page.as_ref().map(|_| SharedString::from(owner.id));
            strip = strip.item(
                InlineLinks::new(
                    SharedString::new_static("detail-owner"),
                    [InlineLink::new(owner.name.clone(), link)],
                    owner.name,
                    muted,
                )
                .when_some(page, |links, page| {
                    links.on_click(move |_, cx| navigate(page.clone(), cx))
                })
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
        if !duration.is_zero() {
            strip = strip.text(runtime(duration));
        }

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
                let step = theme.metrics.control + gap;
                // The list's tools share the row with the buttons.
                let tools = step * DETAIL_TOOLS + theme.metrics.pad * 2.;
                let room =
                    PageHero::room(self.width - theme.metrics.inset * 2., window, cx) - tools;
                ((room - play.width(window, cx) - step) / step)
                    .floor()
                    .max(0.) as usize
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
        let spared = menu.is_some();
        let overflow = menu.map(|menu| {
            Picker::icon("detail-overflow", &self.popovers, "icons/ellipsis.svg")
                .tooltip("common-more")
                .large()
                .filled()
                .left()
                .menu(menu.lead(folded))
        });

        let cover = header.and_then(|header| header.cover.clone());
        let detail = self.detail.read(cx);
        let pin = match kind {
            Collection::Album => detail.album().map(|album| &album.id),
            Collection::Playlist => detail.id(),
        }
        .map(|id| {
            let kind = match kind {
                Collection::Album => PinKind::Album,
                Collection::Playlist => PinKind::Playlist,
            };
            Pin::new(kind, id.to_string(), title.clone()).cover(cover.clone())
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
            .when(cover.is_some() && Stage::shown(cx), PageHero::shadowed)
            .cover(cover)
            .cover_preview(header.and_then(|header| header.cover_preview.clone()))
            .cover_away(self.cover_viewer.read(cx).is_open())
            .when_some(view_cover, |hero, on_cover| hero.on_cover_click(on_cover))
            .eyebrow(eyebrow)
            .meta(strip)
            .play(play)
            .actions(shuffle)
            .map(|hero| match spared {
                true => hero.resting_actions(library).resting_actions(download),
                false => hero.actions(library).actions(download),
            })
            .actions(overflow)
            .tools(self.toolbar.clone())
            .drag_start(move |event, window, cx| {
                window.prevent_default();
                view.update(cx, |this, cx| {
                    this.context_menu = Some(event.position);
                    cx.notify();
                })
                .ok();
            })
    }

    /// Opens the album's or the playlist's `large` cover in the viewer.
    fn open_cover_viewer(&mut self, title: SharedString, large: String, cx: &mut Context<Self>) {
        let owner = self.detail.read(cx).id().map(Shelved::item);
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
            .secondary()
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
        let id = detail.id()?.clone();
        if id.is_local() {
            return None;
        }
        let kind = detail.header()?.kind;
        let progress = downloads.read(cx).set(kind, &id);
        if progress.is_none() && !sonora.session.read(cx).downloads() {
            return None;
        }
        let album = detail.album().cloned();
        let playlist = detail.playlist().cloned();
        let page = self.detail.clone();
        let share = downloads.read(cx).share(kind, &id);
        let ring = |done: f32, color: Hsla| {
            ArrowRing::new("detail-download-ring", Some(done)).color(color)
        };
        let button = Button::new("detail-download").secondary();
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
                        downloads.download_album(
                            AlbumDetail {
                                album,
                                tracks,
                                release_at: None,
                            },
                            cx,
                        );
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

    /// The rails under the table, on album pages only: the other versions of the album, related
    /// releases, then similar artists, each shown while its list holds something. While nothing
    /// of them is up yet, a pending releases rail stands in for all.
    fn recommended(&self, cx: &mut App) -> Vec<AnyElement> {
        let width = self.width - cx.theme().metrics.inset * 2.;
        let detail = self.detail.read(cx);
        let Some(album) = detail.album() else {
            return Vec::new();
        };
        let title = match detail.more_by() && !album.artists.is_empty() {
            true => t!("album-more-by", artist = album.artists.clone()),
            false => t!("album-also-like"),
        };
        let filling = detail.is_filling();
        let versions = detail.versions().len();
        let albums = detail.also_like().len();
        let artists = detail.similar().len();
        if versions == 0 && albums == 0 && artists == 0 {
            return match filling {
                true => vec![CardRail::new("detail-also-like", 0, title, width).into_any_element()],
                false => Vec::new(),
            };
        }

        let subject = &album.id;
        let mut rails = Vec::new();
        if versions > 0 {
            let opened = self.me.clone();
            rails.push(
                CardRail::new("detail-versions", 2, t!("album-versions"), width)
                    .subject(subject)
                    .cards(versions, move |position, _, cx| {
                        let view = opened.upgrade()?;
                        let held = view.read(cx);
                        let album = held.detail.read(cx).versions().get(position)?;
                        let id = SharedString::from(format!("detail-version-{}", album.id));
                        // a clean and an explicit master often have one name between them
                        Some(
                            cards::album_card(id, album, &held.playback, cx)
                                .when(album.explicit, Card::explicit),
                        )
                    })
                    .into_any_element(),
            );
        }
        if albums > 0 {
            let opened = self.me.clone();
            rails.push(
                CardRail::new("detail-also-like", 0, title, width)
                    .subject(subject)
                    .cards(albums, move |position, _, cx| {
                        let view = opened.upgrade()?;
                        let held = view.read(cx);
                        let album = held.detail.read(cx).also_like().get(position)?;
                        let id = SharedString::from(format!("detail-also-like-{}", album.id));
                        Some(cards::album_card(id, album, &held.playback, cx))
                    })
                    .into_any_element(),
            );
        }
        if artists > 0 {
            let opened = self.me.clone();
            rails.push(
                CardRail::new("detail-similar", 1, t!("album-similar-artists"), width)
                    .subject(subject)
                    .cards(artists, move |position, _, cx| {
                        let view = opened.upgrade()?;
                        let held = view.read(cx);
                        let artist = held.detail.read(cx).similar().get(position)?;
                        let id = SharedString::from(format!("detail-similar-{}", artist.id));
                        Some(cards::artist_card(id, artist, &held.playback, cx))
                    })
                    .into_any_element(),
            );
        }
        rails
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
                .px(theme.metrics.inset)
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
                        .map(|(index, notice)| Label::new(notice).spoken(("detail-notice", index))),
                )
                .into_any_element(),
        )
    }

    fn menu(&self, cx: &App) -> Option<Menu> {
        let detail = self.detail.read(cx);
        let id = detail.id()?.to_owned();
        let header = detail.header()?;

        let item = match header.kind {
            Collection::Album => Item::Album(detail.album()?.clone()),
            Collection::Playlist => {
                let saved = Sonora::global(cx).library.read(cx).playlist(&id).cloned();
                Item::Playlist(saved.or_else(|| detail.playlist().cloned())?)
            }
        };
        let menus = self.table.read(cx).delegate().source().menu();
        Some(item.menu(menus, self.playback.clone(), false, cx))
    }
}

impl Render for DetailView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let detail = self.detail.read(cx);
        let owner = detail.id().map(Shelved::item);
        let cover = detail.header().and_then(|header| header.cover.clone());
        self.cover_viewer.update(cx, |viewer, cx| {
            viewer.close_if_stale(owner.as_ref(), cover.as_deref(), window, cx)
        });
        if let Some(failure) = self.failure(cx) {
            CoverViewer::unseen(&self.cover_viewer, cx);
            return div()
                .id("detail-failure")
                .role(Role::Alert)
                .relative()
                .size_full()
                .child(failure)
                .into_any_element();
        }

        let inset = cx.theme().metrics.inset;
        self.width = Page::table_width(window, cx);

        let context_menu = self.context_menu.and_then(|position| {
            let menu = self.menu(cx)?;
            Some(
                Popup::new(position, menu).on_close(cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    cx.notify();
                })),
            )
        });

        let rails = self.recommended(cx);
        let stage = self.stage(cx);
        let release_at = self
            .detail
            .read(cx)
            .header()
            .and_then(|header| header.release_at);
        let countdown = countdown::left(release_at, &mut self.countdown_tick, cx);
        if release_at.is_some() && countdown.is_none() {
            let detail = self.detail.clone();
            cx.defer(move |cx| detail.update(cx, |detail, cx| detail.reload_released_album(cx)));
        }
        let countdown = countdown.map(|left| countdown::pill("album-release-countdown", left, cx));

        div()
            .relative()
            .size_full()
            .child(
                Page::new("detail-page", &self.scrollbar)
                    .hold()
                    .pt(inset)
                    .pb(inset)
                    .sticky_header(stage, self.header(window, cx), window, cx)
                    // The countdown keeps its place while it is away, so the table stays the
                    // page's third child and its rows are measured from the same child each frame.
                    .child(div().when_some(countdown, |this, pill| {
                        this.child(div().flex().px(inset).pb_6().child(pill))
                    }))
                    .table(&self.table)
                    .children(self.notices(cx))
                    .child(
                        div()
                            .px(inset)
                            .pt_10()
                            .flex()
                            .flex_col()
                            .gap_10()
                            .children(rails.into_iter().map(|rail| div().mx(-inset).child(rail))),
                    ),
            )
            .when_some(context_menu, |this, menu| this.child(menu))
            .child(self.cover_viewer.clone())
            .into_any_element()
    }
}

impl DetailView {
    /// The hero with its cover washed down to its colours behind it. The banner's room is kept
    /// while the header loads, so the skeleton stands where the hero will, and a header with no
    /// cover goes without.
    fn stage(&self, cx: &Context<Self>) -> Stage {
        let header = self.detail.read(cx).header();
        let cover = header.map(|header| header.cover.clone());
        let preview = header.and_then(|header| header.cover_preview.clone());
        Stage::backdrop(&self.scrollbar).map(|stage| match cover {
            Some(None) => stage,
            cover => stage.cover(cover.flatten(), preview),
        })
    }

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
        let reason = match trouble::unreachable(Shelf::of(&id), cx) {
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
        cx.notify();
    }

    fn hint() -> SharedString {
        "filter-album".into()
    }
}

impl DetailView {
    fn sorts(&self, cx: &App) -> Vec<SortAxis> {
        self.table.sortables(cx)
    }

    fn set_sort(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.table.clone().cycle_sort(key, cx);
        cx.notify();
    }
}

impl Tooled for DetailView {
    fn toolbar(&self) -> Entity<Toolbar> {
        self.toolbar.clone()
    }

    fn tools(&self, cx: &App) -> Vec<Tool> {
        let sifted = self.me.clone();
        let sorted = self.me.clone();

        vec![
            tools::filters(
                &self.popovers,
                &self.sliders,
                self.table.filters(cx),
                move |change, cx| {
                    sifted.update(cx, |view, cx| view.sift(change, cx)).ok();
                },
                cx,
            ),
            tools::sorts(
                &self.popovers,
                self.sorts(cx),
                move |key, cx| {
                    sorted.update(cx, |view, cx| view.set_sort(key, cx)).ok();
                },
                cx,
            ),
        ]
    }
}
