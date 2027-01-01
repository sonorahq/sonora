use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, ClickEvent, Entity, Pixels, SharedString, Window, div, px};
use i18n::t;
use music::features::{
    FolderEdits, PlaylistVisibility, PublicService, Radio, ServerShares, ShareSettings,
    SmartPlaylists, Stations,
};
use music::universal::Lookup;
use music::{
    Album, Filed, GenreItem, ItemId, MediaKind, Playlist, RadioSeed, SavedArtist, SongRef, Station,
    Track, TrackId,
};
use router::{Destination, navigate};
use state::{
    Addition, Collection, Detail, History, Library, Origin, PinOrigin as _, Playback, Progress,
    QueuePlacement, Shelf, Sonora,
};
use ui::{
    ActiveTheme as _, ArrowRing, Button, Hint, Menu, MenuGrip, MenuItem, MenuSearch, Perch, Pin,
    PinKind, Scrollbar, Smooth as _, SubmenuState,
};

use crate::shared::blend::LOCAL_MARK;
use crate::shared::confirm::Confirm;
use crate::shared::copy_text;
use crate::shared::local;
use crate::shared::marks::ProviderMark;
use crate::shared::pins::Pinned as _;
use crate::shared::playlist_editor::{Edit, PlaylistEditor};
use crate::shared::share_editor::ShareEditor;
use crate::shared::shelved::Shelved;
use crate::shared::smart_playlist::{SmartEdit, SmartPlaylistEditor};
use crate::shared::tag_editor::TagEditor;

/// The narrowest the menu of one song, album, artist or playlist gets, which is wide enough for
/// English. A locale with longer labels widens the menu to fit them.
const ITEM_MENU_WIDTH: Pixels = px(196.);

/// How narrow a menu over several selected tracks can get, since its labels carry the count.
const SELECTION_MENU_WIDTH: Pixels = px(248.);

/// How wide a submenu of playlists, artists or folders is.
const SUBMENU_WIDTH: Pixels = px(220.);

/// How tall a submenu of playlists, artists or folders grows before it scrolls.
const SUBMENU_HEIGHT: Pixels = px(360.);

/// The icon of an entry that opens an album, artist, playlist or folder page.
const OPEN_ICON: &str = "icons/square-arrow-out-up-right.svg";

/// Something a context menu can open on, wherever it was clicked.
#[derive(Clone)]
pub(crate) enum Item {
    Album(Album),
    Playlist(Playlist),
    Artist(SavedArtist),
    Track(Track),
    /// A folder of playlists, carried as its pin since it has no model of its own.
    Folder(Pin),
    Station(Station),
}

impl Item {
    /// The item behind a shelf card; a genre has no menu.
    pub(crate) fn of(item: &GenreItem) -> Option<Self> {
        match item {
            GenreItem::Album(album) => Some(Self::Album(album.clone())),
            GenreItem::Playlist(playlist) => Some(Self::Playlist(playlist.clone())),
            GenreItem::Artist(artist) => Some(Self::Artist(artist.clone())),
            GenreItem::Track(track) => Some(Self::Track(track.clone())),
            GenreItem::Station(station) => Some(Self::Station(station.clone())),
            GenreItem::Genre(_) => None,
        }
    }

    /// The item's menu. A track's carries the playlist and artist submenus, whose state
    /// `menus` holds; the rest need only the playback.
    pub(crate) fn menu(
        &self,
        menus: &ItemMenu,
        playback: Entity<Playback>,
        opened_here: bool,
        cx: &App,
    ) -> Menu {
        match self {
            Self::Album(album) => album_menu(album.clone(), playback, menus, cx),
            Self::Playlist(playlist) => playlist_menu(playlist.clone(), playback, menus, cx),
            Self::Artist(artist) => artist_menu(
                artist.clone(),
                playback,
                opened_here,
                menus.link_submenu(),
                cx,
            ),
            Self::Track(track) => menus.for_track(track, cx),
            Self::Folder(pin) => folder_menu(pin, menus, cx),
            Self::Station(station) => station_menu(station, playback, cx),
        }
    }

    /// The pin the item hauls when it is dragged, as its card or row does.
    pub(crate) fn pin(&self) -> Option<Pin> {
        match self {
            Self::Album(album) => album.pin(),
            Self::Playlist(playlist) => playlist.pin(),
            Self::Artist(artist) => artist.pin(),
            Self::Track(track) => track.pin(),
            Self::Folder(pin) => Some(pin.clone()),
            Self::Station(station) => station.pin(),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct TrackColumns {
    pub album: bool,
    pub artists: bool,
}

#[derive(Clone)]
pub(crate) struct ItemMenu {
    playlist_submenu: SubmenuState,
    /// The Move to folder submenu of a playlist or folder.
    folder_submenu: SubmenuState,
    artist_submenu: SubmenuState,
    /// The Copy link submenu of a song, with its universal link and its provider link.
    link_submenu: SubmenuState,
    /// The scrollbar of the one long submenu a menu holds, the playlists of a track or the
    /// folders a playlist or folder can move to.
    playlist_scrollbar: Entity<Scrollbar>,
    playlist_search: MenuSearch,
    folder_search: MenuSearch,
}

impl ItemMenu {
    pub fn new(playlist_scrollbar: Entity<Scrollbar>, cx: &mut App) -> Self {
        Self {
            playlist_submenu: SubmenuState::default(),
            folder_submenu: SubmenuState::default(),
            artist_submenu: SubmenuState::default(),
            link_submenu: SubmenuState::default(),
            playlist_scrollbar,
            playlist_search: MenuSearch::new("menu-search-playlists", cx),
            folder_search: MenuSearch::new("menu-search-folders", cx),
        }
    }

    pub fn reset(&self, cx: &App) {
        self.playlist_submenu.reset();
        self.folder_submenu.reset();
        self.playlist_search.reset();
        self.folder_search.reset();
        self.artist_submenu.reset();
        self.link_submenu.reset();
        self.playlist_scrollbar
            .read(cx)
            .scroll()
            .set_offset(gpui::Point::default());
    }

    pub fn for_track(&self, track: &Track, cx: &App) -> Menu {
        self.build(
            std::slice::from_ref(track),
            None,
            None,
            None,
            TrackColumns::default(),
            cx,
        )
    }

    pub fn for_table_tracks(&self, tracks: &[Track], columns: TrackColumns, cx: &App) -> Menu {
        self.build(tracks, None, None, None, columns, cx)
    }

    pub fn for_album_tracks(
        &self,
        tracks: &[Track],
        album_id: &ItemId,
        columns: TrackColumns,
        cx: &App,
    ) -> Menu {
        self.build(tracks, None, None, Some(album_id), columns, cx)
    }

    pub fn for_playlist_tracks(
        &self,
        tracks: &[Track],
        detail: Entity<Detail>,
        columns: TrackColumns,
        cx: &App,
    ) -> Menu {
        let ids: Vec<TrackId> = tracks.iter().filter_map(|track| track.id.clone()).collect();
        let count = tracks.len();
        // A playlist the listener cannot change offers no removal at all.
        if !detail.read(cx).takes_tracks() {
            return self.build(tracks, None, None, None, columns, cx);
        }
        let remove = MenuItem::new(
            "remove-from-playlist",
            t!("menu-remove-tracks-from-playlist", count = count),
        )
        .icon("icons/x.svg")
        .when_else(
            ids.is_empty() || !detail.read(cx).playlist_tracks_complete(),
            MenuItem::disabled,
            |item| {
                item.on_click(move |_, _, cx| {
                    detail.update(cx, |detail, cx| {
                        detail.remove_tracks_from_playlist(ids.clone(), cx)
                    });
                })
            },
        );
        self.build(tracks, Some(remove), None, None, columns, cx)
    }

    pub fn for_history_tracks(
        &self,
        tracks: &[Track],
        history: Entity<History>,
        columns: TrackColumns,
        cx: &App,
    ) -> Menu {
        let held = tracks.to_vec();
        let forget = MenuItem::new(
            "remove-from-history",
            t!("menu-remove-tracks-from-history", count = tracks.len()),
        )
        .icon("icons/trash-2.svg")
        .on_click(move |_, _, cx| {
            history.update(cx, |history, cx| {
                for track in &held {
                    history.remove(track, cx);
                }
            });
        });
        self.build(tracks, None, Some(forget), None, columns, cx)
    }

    /// The Save to submenu for `addition`: the `lead` rows, New playlist, then the playlists on
    /// `shelf` the listener can add to. The lead rows hide while a search narrows the playlists.
    /// A playlist holding every named track is checked, and picking it takes the tracks out
    /// again with the menu left open. An album is never checked, since its tracks are only read
    /// once it is added, and picking a playlist for it closes the menu.
    fn playlist_rows(
        &self,
        addition: Addition,
        shelf: Shelf,
        lead: Vec<MenuItem>,
        cx: &App,
    ) -> Menu {
        let library = Sonora::global(cx).library.clone();
        let playlists: Vec<Playlist> = library
            .read(cx)
            .state(shelf)
            .playlists()
            .iter()
            .filter(|playlist| playlist.takes_tracks())
            .cloned()
            .collect();
        let ids = match &addition {
            Addition::Tracks(ids) => ids.clone(),
            Addition::Album(_) => Vec::new(),
        };
        let album = matches!(addition, Addition::Album(_));
        let created = addition.clone();
        let new_playlist = MenuItem::new("new-playlist", t!("menu-new-playlist"))
            .icon("icons/plus.svg")
            .on_click(move |_, window, cx| {
                PlaylistEditor::open(
                    Edit::Create {
                        addition: created.clone(),
                        shelf,
                    },
                    window,
                    cx,
                );
            });
        if playlists.is_empty() {
            Menu::new("playlist-submenu")
                .w(SUBMENU_WIDTH)
                .items(lead)
                .item(new_playlist)
                .item(MenuItem::separator("playlist-separator"))
                .item(MenuItem::new("no-playlists", t!("menu-no-playlists")).disabled())
        } else {
            let query = self.playlist_search.query(cx);
            let searching = !query.is_empty();
            let found: Vec<Playlist> = playlists
                .into_iter()
                .filter(|playlist| playlist.name.to_lowercase().contains(&query))
                .collect();
            let unmatched = found.is_empty();
            Menu::new("playlist-submenu")
                .w(SUBMENU_WIDTH)
                .max_h(SUBMENU_HEIGHT)
                .scrollbar(self.playlist_scrollbar.clone())
                .search(self.playlist_search.clone())
                .when(!searching, |menu| {
                    menu.items(lead)
                        .item(new_playlist)
                        .item(MenuItem::separator("playlist-separator"))
                })
                .when(unmatched, |menu| {
                    menu.item(
                        MenuItem::new("no-matching-playlists", t!("search-no-matches")).disabled(),
                    )
                })
                .items(found.into_iter().map(|playlist| {
                    let held = !ids.is_empty()
                        && ids
                            .iter()
                            .all(|id| library.read(cx).holds(&playlist.id, id).unwrap_or(false));
                    let item =
                        MenuItem::new(format!("playlist-{}", playlist.id), playlist.name.clone())
                            .artwork(playlist.cover.clone())
                            .checked(held)
                            .when(!album, MenuItem::stays_open);
                    if album {
                        let library = library.clone();
                        let addition = addition.clone();
                        return item.on_click(move |_, _, cx| {
                            library.update(cx, |library, cx| {
                                library.add_tracks_to_playlist(
                                    playlist.id.clone(),
                                    addition.clone(),
                                    cx,
                                )
                            });
                        });
                    }
                    match ids.is_empty() {
                        true => item.disabled(),
                        false => {
                            let library = library.clone();
                            let track_ids = ids.clone();
                            item.on_click(move |_, _, cx| {
                                if held {
                                    library.update(cx, |library, cx| {
                                        library.remove_tracks_from_playlist(
                                            playlist.id.clone(),
                                            track_ids.clone(),
                                            cx,
                                        )
                                    });
                                    return;
                                }
                                let missing: Vec<TrackId> = track_ids
                                    .iter()
                                    .filter(|id| {
                                        !library.read(cx).holds(&playlist.id, id).unwrap_or(false)
                                    })
                                    .cloned()
                                    .collect();
                                if missing.is_empty() {
                                    return;
                                }
                                library.update(cx, |library, cx| {
                                    library.add_tracks_to_playlist(
                                        playlist.id.clone(),
                                        Addition::Tracks(missing),
                                        cx,
                                    )
                                });
                            })
                        }
                    }
                }))
        }
    }

    /// The Copy link submenu of one song. A station gets the plain Copy link item, since
    /// sono.rs knows only songs.
    fn track_link_item(&self, track: &Track, target: Option<Shelved>, cx: &App) -> MenuItem {
        match SongRef::of(track) {
            Some(song) => copy_link_menu(
                "copy-track-link",
                MediaKind::Track,
                target,
                Lookup::Song(song),
                self.link_submenu.clone(),
                cx,
            ),
            None => copy_link_item("copy-track-link", MediaKind::Track, target, cx),
        }
    }

    /// The state of the Copy link submenu, for a menu built outside this one such as an
    /// artist's.
    pub(crate) fn link_submenu(&self) -> SubmenuState {
        self.link_submenu.clone()
    }

    fn build(
        &self,
        tracks: &[Track],
        library_action: Option<MenuItem>,
        trailing: Option<MenuItem>,
        current_album: Option<&ItemId>,
        columns: TrackColumns,
        cx: &App,
    ) -> Menu {
        let Some(track) = tracks.first() else {
            return Menu::new("track-context-menu");
        };
        let count = tracks.len();
        let many = count > 1;
        let held: Vec<TrackId> = tracks.iter().filter_map(|track| track.id.clone()).collect();
        let imported = !held.is_empty() && held.iter().all(TrackId::is_local);
        let ids: Vec<TrackId> = match imported {
            true => held,
            false => held.into_iter().filter(|id| !id.plays_locally()).collect(),
        };
        let shelf = match imported {
            true => Shelf::Local,
            false => Shelf::Streaming,
        };
        let link = track.id.as_ref().map(Shelved::track);
        let copy = (!many).then(|| self.track_link_item(track, link, cx));
        let queued: Vec<Track> = tracks
            .iter()
            .filter(|track| track.playable)
            .cloned()
            .collect();
        let next = queue_item(
            "play-next",
            t!("menu-play-next", count = count.max(1)),
            "icons/list-start.svg",
            &queued,
            QueuePlacement::Next,
            cx,
        );
        let queue = queue_item(
            "add-to-queue",
            t!("menu-add-to-queue", count = count.max(1)),
            "icons/list-plus.svg",
            &queued,
            QueuePlacement::End,
            cx,
        );
        let last = queue_item(
            "play-last",
            t!("menu-play-last", count = count.max(1)),
            "icons/list-end.svg",
            &queued,
            QueuePlacement::Last,
            cx,
        );
        // A provider that lists no station tracks gets no station item at all, rather than one
        // that plays the seed and stops. The provider asked is the one holding the track.
        let stations = Sonora::global(cx)
            .session
            .read(cx)
            .features_of(shelf)
            .has::<dyn Radio>();
        let radio = (!many && stations).then(|| {
            let track = track.clone();
            MenuItem::new("song-radio", t!("menu-start-radio"))
                .icon("icons/radio.svg")
                .when_else(
                    track.id.is_some() && track.playable,
                    |item| {
                        item.on_click(move |_, _, cx| {
                            Sonora::global(cx)
                                .playback
                                .clone()
                                .update(cx, |playback, cx| playback.play_radio(&track, cx));
                        })
                    },
                    MenuItem::disabled,
                )
        });
        let album = (!many
            && !columns.album
            && (track.album_id.is_none() || track.album_id.as_ref() != current_album))
            .then(|| {
                MenuItem::new("go-to-album", t!("menu-go-to-album"))
                    .icon("icons/disc-3.svg")
                    .map(|item| match track.album_id.clone() {
                        Some(id) => item.on_click(move |_, _, cx| {
                            navigate(Destination::Album(id.text().into()), cx)
                        }),
                        None => item.disabled(),
                    })
            });

        let artists = track
            .artist_refs
            .iter()
            .filter_map(|artist| {
                let id = artist.id.clone()?;
                Some((artist.name.clone(), id))
            })
            .collect::<Vec<_>>();
        let artist = (!many && !columns.artists).then(|| {
            let item =
                MenuItem::new("go-to-artist", t!("menu-go-to-artist")).icon("icons/guitar.svg");
            match artists.len() {
                0 => item.disabled(),
                1 => {
                    let id = artists[0].1.clone();
                    item.on_click(move |_, _, cx| {
                        navigate(Destination::Artist(id.text().into()), cx)
                    })
                }
                _ => {
                    let artist_menu = Menu::new("artist-submenu")
                        .w(SUBMENU_WIDTH)
                        .max_h(SUBMENU_HEIGHT)
                        .items(artists.into_iter().map(|(name, id)| {
                            MenuItem::new(format!("artist-{id}"), name).on_click(move |_, _, cx| {
                                navigate(Destination::Artist(id.text().into()), cx)
                            })
                        }));
                    item.submenu(artist_menu, self.artist_submenu.clone())
                }
            }
        });

        let details = (!many).then(|| {
            MenuItem::new("view-details", t!("menu-view-details"))
                .icon("icons/info.svg")
                .map(|item| match track.id.clone() {
                    Some(id) => item.on_click(move |_, _, cx| {
                        navigate(Destination::Song(id.to_string().into()), cx)
                    }),
                    None => item.disabled(),
                })
        });

        let pinnable = (!many).then(|| track.pin()).flatten();
        let edit = (!many && imported).then(|| {
            let track = track.clone();
            MenuItem::new("edit-tags", t!("tags-edit-title"))
                .icon("icons/pencil.svg")
                .on_click(move |_, window, cx| TagEditor::open(track.clone(), window, cx))
        });

        let delete_files = imported.then(|| {
            let ids = ids.clone();
            MenuItem::new(
                "delete-track-files",
                t!("menu-delete-track-files", count = count.max(1)),
            )
            .icon("icons/trash-2.svg")
            .on_click(move |_, _, cx| Confirm::delete_track_files(ids.clone(), cx))
        });

        // Internet radio stations are no songs. They reach the queue only by being played, so
        // they get the station's own menu instead.
        if tracks
            .iter()
            .all(|track| track.id.as_ref().is_some_and(TrackId::is_station))
        {
            let stations = Sonora::global(cx).radio_stations.read(cx);
            let mut groups = match (many, stations.of(track)) {
                (false, Some(listed)) => crate::shared::station_menu::station_groups(listed),
                _ => Vec::new(),
            };
            groups.push(trailing.into_iter().collect());
            return sections(pin_shell("track-context-menu", pinnable, cx), groups);
        }
        let add_to_playlist = match ids.is_empty() {
            true => None,
            false => Some(
                MenuItem::new(
                    "add-to-playlist",
                    t!("menu-add-to-playlist", count = count.max(1)),
                )
                .icon("icons/square-plus.svg")
                .submenu(
                    self.playlist_rows(Addition::Tracks(ids.clone()), shelf, Vec::new(), cx),
                    self.playlist_submenu.clone(),
                ),
            ),
        };
        // a song of a provider that lets the listener repost goes to their followers from here
        let reposts = Sonora::global(cx).reposts.clone();
        let repost = track
            .id
            .clone()
            .filter(|id| !many && reposts.read(cx).can_repost(id, cx))
            .map(|id| {
                let label = match reposts.read(cx).reposted(&id) {
                    true => t!("menu-unrepost"),
                    false => t!("menu-repost"),
                };
                MenuItem::new("repost", label)
                    .icon("icons/repost.svg")
                    .on_click(move |_, _, cx| {
                        reposts.update(cx, |reposts, cx| reposts.toggle(&id, cx));
                    })
            });
        let tiles = track_tiles(tracks, &ids, shelf, imported, pinnable, cx);

        sections(
            item_shell("track-context-menu", tiles)
                .relative()
                .when(many, |menu| menu.min_w(SELECTION_MENU_WIDTH)),
            vec![
                add_to_playlist
                    .into_iter()
                    .chain(library_action)
                    .chain(repost)
                    .collect(),
                vec![next, queue, last],
                album.into_iter().chain(artist).chain(radio).collect(),
                details
                    .into_iter()
                    .chain(edit)
                    .chain(copy)
                    .chain(delete_files)
                    .collect(),
                trailing.into_iter().collect(),
            ],
        )
    }
}

/// A queue item for the playable tracks of a selection, on one placement path for one song and
/// several. It is disabled when there are none, or when they would queue behind a station.
fn queue_item(
    id: &'static str,
    label: SharedString,
    icon: &'static str,
    queued: &[Track],
    placement: QueuePlacement,
    cx: &App,
) -> MenuItem {
    let item = MenuItem::new(id, label).icon(icon);
    let playback = Sonora::global(cx).playback.read(cx);
    if queued.is_empty() || playback.mixes(queued, cx) {
        return item.disabled();
    }
    let queued = queued.to_vec();
    item.on_click(move |_, _, cx| {
        let playback = Sonora::global(cx).playback.clone();
        playback.update(cx, |playback, cx| {
            playback.enqueue_tracks(queued.clone(), None, placement, cx);
        });
    })
}

/// Joins the non-empty groups of a menu with a separator between each.
pub(crate) fn sections(menu: Menu, groups: Vec<Vec<MenuItem>>) -> Menu {
    groups
        .into_iter()
        .filter(|group| !group.is_empty())
        .enumerate()
        .fold(menu, |menu, (index, group)| {
            match index {
                0 => menu,
                _ => menu.item(MenuItem::separator(format!("section-{index}"))),
            }
            .items(group)
        })
}

/// Starts a menu whose only tile is the pin of `pin`, for an item with nothing else to toggle.
pub(crate) fn pin_shell(id: &'static str, pin: Option<Pin>, cx: &App) -> Menu {
    item_shell(id, pin.map(|pin| pin_tile(pin, cx)).into_iter().collect())
}

/// Starts the menu of one song, album, artist or playlist at the shared width, with `tiles` on
/// top when there are any.
fn item_shell(id: &'static str, tiles: Vec<Tile>) -> Menu {
    let menu = Menu::new(id).min_w(ITEM_MENU_WIDTH);
    match tiles.is_empty() {
        true => menu,
        false => menu.header_with(move |grip| Tiles(tiles, grip)),
    }
}

/// The entry that opens the page of the album or playlist a menu belongs to, named by the
/// Fluent `key`. It is left out while that page is the one on screen, as an artist's menu
/// leaves out its own.
fn open_item(destination: Destination, key: &'static str, cx: &App) -> Vec<MenuItem> {
    if router::trail(cx).read(cx).current() == destination {
        return Vec::new();
    }

    vec![
        MenuItem::new("open-page", i18n::lookup(key, None))
            .icon(OPEN_ICON)
            .on_click(move |_, _, cx| navigate(destination.clone(), cx)),
    ]
}

/// The entry that plays `origin` from its start, named by the Fluent `key`.
fn play_item(
    id: &'static str,
    key: &'static str,
    origin: Origin,
    playback: Entity<Playback>,
) -> MenuItem {
    MenuItem::new(id, i18n::lookup(key, None))
        .icon("icons/play.svg")
        .on_click(move |_, _, cx| {
            playback.update(cx, |playback, cx| playback.play_origin(origin.clone(), cx));
        })
}

/// One toggle of the tile row on top of an item menu. A tile with no click is drawn disabled.
struct Tile {
    id: &'static str,
    icon: &'static str,
    /// The Fluent key of the tooltip, which is also the name a screen reader announces.
    tip: &'static str,
    active: bool,
    /// Draws a download ring instead of the icon.
    ring: Option<Ring>,
    /// Closes the menu once the tile is picked.
    closes: bool,
    on_click: Option<TileClick>,
}

type TileClick = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

/// A download ring drawn in place of a tile's icon, `done` of the way round or turning when the
/// amount is unknown. A failed download draws it in the danger color.
#[derive(Clone, Copy)]
struct Ring {
    done: Option<f32>,
    failed: bool,
}

impl Tile {
    fn new(id: &'static str, icon: &'static str, tip: &'static str) -> Self {
        Self {
            id,
            icon,
            tip,
            active: false,
            ring: None,
            closes: false,
            on_click: None,
        }
    }

    fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    fn ring(mut self, done: Option<f32>, failed: bool) -> Self {
        self.ring = Some(Ring { done, failed });
        self
    }

    fn closes(mut self) -> Self {
        self.closes = true;
        self
    }

    fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl FluentBuilder for Tile {}

/// The row of toggles on top of an item menu: the favorite, the library where it is apart from
/// the favorites, the download and the pin. The tiles share the row evenly, only a tile that is on
/// has a fill, and picking one leaves the menu open unless the tile closes it. Letting go of the
/// press that opened the menu over a tile picks it, as it does over a row.
#[derive(IntoElement)]
struct Tiles(Vec<Tile>, MenuGrip);

impl RenderOnce for Tiles {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let tucked = ui::tucked(theme.panel_radius(), window);
        let grip = self.1;
        div()
            .flex()
            .flex_row()
            .w_full()
            .gap_1()
            .children(self.0.into_iter().map(|tile| {
                let Tile {
                    id,
                    icon,
                    tip,
                    active,
                    ring,
                    closes,
                    on_click,
                } = tile;
                let grip = grip.clone();
                Button::new(id)
                    .ghost()
                    .row()
                    .flex_1()
                    .min_w_0()
                    .smooth(tucked)
                    .tooltip_above(tip)
                    .toggled(active)
                    .when(active, |button| {
                        button.fill(theme.secondary_active, theme.secondary_hover)
                    })
                    .tint(match active {
                        true => theme.primary,
                        false => theme.popover_foreground,
                    })
                    .disabled(on_click.is_none())
                    .map(|button| match ring {
                        Some(Ring { done, failed }) => button.leading(
                            ArrowRing::new("tile-download-ring", done).color(match failed {
                                true => theme.danger,
                                false => theme.primary,
                            }),
                        ),
                        None => button.icon(icon),
                    })
                    .when_some(on_click, |button, click| {
                        let press = grip.press().cloned();
                        let pick: TileClick = Rc::new(move |window, cx| {
                            click(window, cx);
                            if closes {
                                grip.close(window, cx);
                            }
                        });
                        let released = pick.clone();
                        button
                            .on_click(move |_, window, cx| pick(window, cx))
                            .when_some(press, |button, press| {
                                button.on_mouse_up(press.button(), move |event, window, cx| {
                                    if press.release(event, cx).is_some() {
                                        released(window, cx);
                                    }
                                })
                            })
                    })
            }))
    }
}

/// The pin tile, lit while the item is pinned. Picking it closes the menu. It is disabled for an
/// item whose provider the app cannot name again after a restart.
fn pin_tile(pin: Pin, cx: &App) -> Tile {
    let pins = Sonora::global(cx).pins.clone();
    let known = pins.read(cx).slug_of(&pin, cx).is_some();
    let pinned = pins.read(cx).holds(&pin, cx);
    Tile::new(
        "tile-pin",
        "icons/pin.svg",
        match pinned {
            true => "nav-unpin",
            false => "nav-pin",
        },
    )
    .active(pinned)
    .closes()
    .when(known, |tile| {
        tile.on_click(move |_, cx| pins.update(cx, |pins, cx| pins.toggle(pin.clone(), cx)))
    })
}

/// The heart tile, filled and lit while `saved`.
fn heart_tile(saved: bool) -> Tile {
    heart_tile_tipped(
        saved,
        match saved {
            true => "menu-remove-from-library",
            false => "menu-add-to-library",
        },
    )
}

fn heart_tile_tipped(saved: bool, tip: &'static str) -> Tile {
    Tile::new(
        "tile-favorite",
        match saved {
            true => "icons/heart-filled.svg",
            false => "icons/heart.svg",
        },
        tip,
    )
    .active(saved)
}

/// The tiles of a track menu. Several tracks are favorited unless every one of them is already,
/// in which case they are all taken out, and the library and download tiles work the same way.
fn track_tiles(
    tracks: &[Track],
    ids: &[TrackId],
    shelf: Shelf,
    imported: bool,
    pin: Option<Pin>,
    cx: &App,
) -> Vec<Tile> {
    let sonora = Sonora::global(cx);
    let library = sonora.library.clone();
    let editable = sonora.session.read(cx).shape_of(shelf).editable();
    let state = library.read(cx);
    let actionable = |pending: fn(&Library, &TrackId) -> bool| -> Vec<Track> {
        tracks
            .iter()
            .filter(|track| track.id.as_ref().is_some_and(|id| !pending(state, id)))
            .cloned()
            .collect()
    };
    // A pending change already shows in the library, so the tiles light up for where the
    // tracks are headed and are only disabled until it lands, the way the track rows do.
    let named: Vec<&TrackId> = tracks
        .iter()
        .filter_map(|track| track.id.as_ref())
        .collect();
    let every = |test: fn(&Library, &TrackId) -> bool| {
        !named.is_empty() && named.iter().all(|id| test(state, id))
    };

    let favorable = actionable(Library::pending);
    let saved = every(Library::saved);
    let heart = heart_tile(saved).when(!favorable.is_empty(), |tile| {
        let library = library.clone();
        tile.on_click(move |_, cx| {
            library.update(cx, |library, cx| {
                if saved {
                    library.save_tracks(favorable.clone(), false, cx);
                    return;
                }
                let tracks = favorable
                    .iter()
                    .filter(|track| !track.id.as_ref().is_some_and(|id| library.saved(id)))
                    .cloned()
                    .collect();
                library.save_tracks(tracks, true, cx);
            });
        })
    });

    let shelved = editable.then(|| {
        let held = actionable(Library::pending_track_library);
        let present = every(Library::track_in_library);
        Tile::new("tile-library", "icons/library-big.svg", "menu-save-library")
            .active(present)
            .when(!held.is_empty(), |tile| {
                let library = library.clone();
                tile.on_click(move |_, cx| {
                    library.update(cx, |library, cx| {
                        for track in held.clone() {
                            let there = track
                                .id
                                .as_ref()
                                .is_some_and(|id| library.track_in_library(id));
                            if there == present {
                                library.set_track_in_library(track, !present, cx);
                            }
                        }
                    });
                })
            })
    });

    let download = (!ids.is_empty() && !imported)
        .then(|| track_download_tile(tracks, ids, cx))
        .flatten();

    [heart]
        .into_iter()
        .chain(shelved)
        .chain(download)
        .chain(pin.map(|pin| pin_tile(pin, cx)))
        .collect()
}

/// The download tile, drawn the way a detail page's download button is. It shows the plain
/// arrow until the download is asked for, then a ring that fills as it arrives, and a red ring
/// once it failed. Picking it starts the download, or retries a failed one, and once the
/// download is under way or in, picking it stops it and removes what arrived.
fn download_tile(
    progress: Option<Progress>,
    done: Option<f32>,
    start: impl Fn(&mut App) + 'static,
    remove: impl Fn(&mut App) + 'static,
) -> Tile {
    let tile = Tile::new(
        "tile-download",
        "icons/download.svg",
        match progress {
            None | Some(Progress::Failed) => "menu-download",
            Some(Progress::Waiting | Progress::Running) => "menu-downloading",
            Some(Progress::Done) => "menu-remove-download",
        },
    );
    match progress {
        None => tile.on_click(move |_, cx| start(cx)),
        Some(Progress::Failed) => tile
            .ring(Some(done.unwrap_or(0.)), true)
            .on_click(move |_, cx| start(cx)),
        Some(Progress::Waiting | Progress::Running) => tile
            .active(true)
            .ring(done, false)
            .on_click(move |_, cx| remove(cx)),
        Some(Progress::Done) => tile
            .active(true)
            .ring(Some(1.), false)
            .on_click(move |_, cx| remove(cx)),
    }
}

/// The download tile of a track selection. The selection reads as downloading while any track
/// is on its way, as in once every track is, and as failed when a track failed and none is
/// left running. Nothing shows for a provider that cannot download, unless something is there
/// to remove.
fn track_download_tile(tracks: &[Track], ids: &[TrackId], cx: &App) -> Option<Tile> {
    // downloads keep the provider's own ids, since nothing else downloads
    let ids: Vec<String> = ids
        .iter()
        .filter_map(TrackId::provider)
        .map(str::to_owned)
        .collect();
    if ids.is_empty() {
        return None;
    }
    let ids = ids.as_slice();
    let sonora = Sonora::global(cx);
    let downloads = sonora.downloads.clone();
    let state = downloads.read(cx);
    let states: Vec<Option<Progress>> = ids.iter().map(|id| state.track(id)).collect();
    let progress = match () {
        () if states.iter().all(|state| *state == Some(Progress::Done)) => Some(Progress::Done),
        () if states.contains(&Some(Progress::Running)) => Some(Progress::Running),
        () if states.contains(&Some(Progress::Waiting)) => Some(Progress::Waiting),
        () if states.contains(&Some(Progress::Failed)) => Some(Progress::Failed),
        () => None,
    };
    if progress.is_none() && !sonora.session.read(cx).downloads() {
        return None;
    }
    let done = match ids {
        [id] => state.fraction(id),
        _ => {
            let arrived: f32 = ids
                .iter()
                .map(|id| match state.has(id) {
                    true => 1.,
                    false => state.fraction(id).unwrap_or(0.),
                })
                .sum();
            Some(arrived / ids.len() as f32)
        }
    };
    let tracks = tracks.to_vec();
    let ids = ids.to_vec();
    let removing = downloads.clone();
    Some(download_tile(
        progress,
        done,
        move |cx| {
            downloads.update(cx, |downloads, cx| {
                downloads.download_tracks(tracks.clone(), cx)
            })
        },
        move |cx| removing.update(cx, |downloads, cx| downloads.remove_tracks(&ids, cx)),
    ))
}

/// The download tile of a whole album or playlist.
fn set_download_tile(saved: Saved, cx: &App) -> Option<Tile> {
    let (kind, id) = match &saved {
        Saved::Album(album) => (Collection::Album, album.id.clone()),
        Saved::Playlist(playlist) => (Collection::Playlist, playlist.id.clone()),
    };
    if id.is_local() {
        return None;
    }
    let sonora = Sonora::global(cx);
    let downloads = sonora.downloads.clone();
    let progress = downloads.read(cx).set(kind, &id);
    if progress.is_none() && !sonora.session.read(cx).downloads() {
        return None;
    }
    let done = Some(downloads.read(cx).share(kind, &id));
    let removing = downloads.clone();
    Some(download_tile(
        progress,
        done,
        move |cx| {
            downloads.update(cx, |downloads, cx| match &saved {
                Saved::Album(album) => downloads.download_album_by_id(album, cx),
                Saved::Playlist(playlist) => downloads.download_playlist_by_id(playlist, cx),
            })
        },
        move |cx| removing.update(cx, |downloads, cx| downloads.remove_set(kind, &id, cx)),
    ))
}

/// The tiles of an album menu: the favorite, the library where it is apart from the favorites,
/// the download and the pin.
fn album_tiles(album: &Album, cx: &App) -> Vec<Tile> {
    let sonora = Sonora::global(cx);
    let library = sonora.library.clone();
    let state = library.read(cx);
    let saved = state.saved_album(&album.id);
    let heart = heart_tile(saved).when(!state.pending_album(&album.id), |tile| {
        let album = album.clone();
        tile.on_click(move |_, cx| {
            let library = Sonora::global(cx).library.clone();
            library.update(cx, |library, cx| library.toggle_album(album.clone(), cx));
        })
    });

    let editable = sonora
        .session
        .read(cx)
        .shape_of(Shelf::of(&album.id))
        .editable();
    let shelved = editable.then(|| {
        let present = state.in_library(&album.id);
        Tile::new("tile-library", "icons/library-big.svg", "menu-save-library")
            .active(present)
            .when(!state.pending_library(&album.id), |tile| {
                let album = album.clone();
                let library = library.clone();
                tile.on_click(move |_, cx| {
                    library.update(cx, |library, cx| {
                        library.set_album_in_library(album.clone(), !present, cx)
                    });
                })
            })
    });

    [heart]
        .into_iter()
        .chain(shelved)
        .chain(set_download_tile(Saved::Album(album.clone()), cx))
        .chain(album.pin().map(|pin| pin_tile(pin, cx)))
        .collect()
}

/// An album's menu, laid out like a track's: the tiles on top, then playing the album, Add to
/// playlist, the queue and the link. `menus` holds the playlist submenu's state.
pub(crate) fn album_menu(
    album: Album,
    playback: Entity<Playback>,
    menus: &ItemMenu,
    cx: &App,
) -> Menu {
    let album_id = album.id.clone();
    let from = Origin::album(album_id.clone()).named(album.name.clone());
    let add_to_playlist = MenuItem::new(
        "add-album-to-playlist",
        t!("menu-add-to-playlist", count = 1),
    )
    .icon("icons/square-plus.svg")
    .submenu(
        menus.playlist_rows(
            Addition::Album(album_id.clone()),
            Shelf::of(&album_id),
            Vec::new(),
            cx,
        ),
        menus.playlist_submenu.clone(),
    );

    sections(
        item_shell("album-context-menu", album_tiles(&album, cx)),
        vec![
            vec![play_item(
                "play-album",
                "menu-play-album",
                from.clone(),
                playback.clone(),
            )],
            vec![add_to_playlist],
            radio_item(
                RadioSeed::Album,
                &album_id,
                album.name.clone(),
                &playback,
                cx,
            )
            .into_iter()
            .chain(collection_queue_items(from, playback, cx))
            .collect(),
            vec![copy_link_menu(
                "copy-album-link",
                MediaKind::Album,
                Some(Shelved::item(&album_id)),
                Lookup::Album {
                    artist: album
                        .artist_refs
                        .first()
                        .map(|artist| artist.name.clone())
                        .unwrap_or_else(|| album.artists.clone()),
                    title: album.name.clone(),
                },
                menus.link_submenu.clone(),
                cx,
            )],
        ],
    )
}

/// The tiles of an artist menu: the follow heart where the provider holding the artist can follow
/// artists, and the pin.
fn artist_tiles(artist: &SavedArtist, cx: &App) -> Vec<Tile> {
    let sonora = Sonora::global(cx);
    let follow = sonora
        .session
        .read(cx)
        .client_of(Shelf::of(&artist.id))
        .is_some()
        .then(|| {
            let state = sonora.library.read(cx);
            let saved = state.saved_artist(&artist.id);
            heart_tile(saved).when(!state.pending_artist(&artist.id), |tile| {
                let artist = artist.clone();
                tile.on_click(move |_, cx| {
                    let library = Sonora::global(cx).library.clone();
                    library.update(cx, |library, cx| library.toggle_artist(artist.clone(), cx));
                })
            })
        });
    follow
        .into_iter()
        .chain(artist.pin().map(|pin| pin_tile(pin, cx)))
        .collect()
}

/// An artist's menu: the tiles on top, then the artist page unless it is open already, playing
/// and queueing the artist, and the link. `links` holds the Copy link submenu's state.
pub(crate) fn artist_menu(
    artist: SavedArtist,
    playback: Entity<Playback>,
    opened_here: bool,
    links: SubmenuState,
    cx: &App,
) -> Menu {
    let artist_id = artist.id.clone();
    let opened = artist_id.clone();
    let played = Origin::artist(artist_id.clone()).named(artist.name.clone());

    let open = match opened_here {
        true => Vec::new(),
        false => vec![
            MenuItem::new("open-artist", t!("menu-go-to-artist"))
                .icon(OPEN_ICON)
                .on_click(move |_, _, cx| navigate(Destination::Artist(opened.text().into()), cx)),
        ],
    };

    sections(
        item_shell("artist-context-menu", artist_tiles(&artist, cx)),
        vec![
            open,
            vec![play_item(
                "play-artist",
                "menu-play-artist",
                played.clone(),
                playback.clone(),
            )]
            .into_iter()
            .chain(radio_item(
                RadioSeed::Artist,
                &artist_id,
                artist.name.clone(),
                &playback,
                cx,
            ))
            .chain(collection_queue_items(played, playback, cx))
            .collect(),
            vec![copy_link_menu(
                "copy-artist-link",
                MediaKind::Artist,
                Some(Shelved::item(&artist_id)),
                Lookup::Artist {
                    name: artist.name.clone(),
                },
                links,
                cx,
            )],
        ],
    )
}

/// The tiles of a playlist menu: the heart that keeps someone else's playlist in the library,
/// the download and the pin.
fn playlist_tiles(playlist: &Playlist, cx: &App) -> Vec<Tile> {
    let kept = (!playlist.owned).then(|| {
        let saved = Sonora::global(cx)
            .library
            .read(cx)
            .playlist(&playlist.id)
            .is_some();
        let playlist = playlist.clone();
        heart_tile_tipped(
            saved,
            match saved {
                true => "menu-remove-playlist-from-library",
                false => "menu-add-playlist-to-library",
            },
        )
        .on_click(move |_, cx| {
            let library = Sonora::global(cx).library.clone();
            library.update(cx, |library, cx| match saved {
                true => library.remove_playlist_from_library(playlist.id.clone(), cx),
                false => library.add_playlist_to_library(playlist.clone(), cx),
            });
        })
    });
    kept.into_iter()
        .chain(set_download_tile(Saved::Playlist(playlist.clone()), cx))
        .chain(playlist.pin().map(|pin| pin_tile(pin, cx)))
        .collect()
}

/// A playlist's menu: the tiles on top, then playing the playlist, the queue, the owner's edits
/// and the link.
fn playlist_menu(
    playlist: Playlist,
    playback: Entity<Playback>,
    menus: &ItemMenu,
    cx: &App,
) -> Menu {
    let from = Origin::playlist(playlist.id.clone()).named(playlist.name.clone());
    let radio = radio_item(
        RadioSeed::Playlist,
        &playlist.id,
        playlist.name.clone(),
        &playback,
        cx,
    );
    let copied = playlist.id.clone();
    let id = playlist.id.clone();
    let public = playlist.public;
    let imported = playlist.id.is_local();
    let tiles = playlist_tiles(&playlist, cx);
    let filing = Sonora::global(cx)
        .library
        .read(cx)
        .playlist(&playlist.id)
        .map(|kept| Filed::Playlist(kept.id.clone()));
    let filing = match filing {
        Some(entry) => move_to_folder_item(entry, menus, cx),
        // the heart above takes the playlist in and out of the library with the menu left open
        None => takes_folders(&Filed::Playlist(playlist.id.clone()), cx)
            .then(|| folder_item().disabled()),
    };
    let visibility_offered = Sonora::global(cx)
        .session
        .read(cx)
        .features_of(Shelf::Streaming)
        .has::<dyn PlaylistVisibility>();
    let visibility = (!imported && visibility_offered).then(|| {
        MenuItem::new(
            "playlist-visibility",
            match public {
                true => t!("menu-make-playlist-private"),
                false => t!("menu-make-playlist-public"),
            },
        )
        .icon("icons/user.svg")
        .on_click({
            let id = id.clone();
            move |_, _, cx| {
                let library = Sonora::global(cx).library.clone();
                library.update(cx, |library, cx| {
                    library.set_playlist_public(id.clone(), !public, cx)
                });
            }
        })
    });
    // Rules edit where the provider takes smart playlists and the account owns this one. A
    // provider that cannot turn a hand-filled playlist into a smart one offers it only on a
    // playlist it already fills from rules, which is one no track can be added to.
    let smart_rules = (playlist.owned
        && !imported
        && Sonora::global(cx)
            .session
            .read(cx)
            .features_of(Shelf::of(&playlist.id))
            .get::<dyn SmartPlaylists>()
            .is_some_and(|smart| smart.vocabulary().converts || playlist.read_only))
    .then(|| {
        MenuItem::new("smart-playlist-rules", t!("smart-rules-edit-title"))
            .icon("icons/list-plus.svg")
            .on_click({
                let playlist = playlist.clone();
                move |_, window, cx| {
                    SmartPlaylistEditor::open(
                        SmartEdit::Rules {
                            playlist: playlist.clone(),
                        },
                        window,
                        cx,
                    );
                }
            })
    });
    let actions = match playlist.owned {
        true => visibility
            .into_iter()
            .chain([MenuItem::new("edit-playlist", t!("playlist-edit-title"))
                .icon("icons/pencil.svg")
                .on_click({
                    let playlist = playlist.clone();
                    move |_, window, cx| {
                        PlaylistEditor::open(Edit::Details(playlist.clone()), window, cx);
                    }
                })])
            .chain(smart_rules)
            .chain([
                MenuItem::new("delete-playlist", t!("playlist-delete-title"))
                    .icon("icons/trash-2.svg")
                    .on_click({
                        let playlist = playlist.clone();
                        move |_, window, cx| {
                            PlaylistEditor::open(Edit::Delete(playlist.clone()), window, cx);
                        }
                    }),
            ])
            .chain(imported.then(|| {
                MenuItem::new("export-playlist", t!("menu-export-playlist"))
                    .icon("icons/square-arrow-out-up-right.svg")
                    .on_click(move |_, _, cx| local::export_playlist(playlist.clone(), cx))
            }))
            .collect(),
        false => Vec::new(),
    };

    sections(
        item_shell("playlist-context-menu", tiles),
        vec![
            vec![play_item(
                "play-playlist",
                "menu-play-playlist",
                from.clone(),
                playback.clone(),
            )],
            radio
                .into_iter()
                .chain(collection_queue_items(from, playback, cx))
                .collect(),
            filing.into_iter().collect(),
            actions,
            match imported {
                true => Vec::new(),
                false => copy_link_items(
                    "copy-playlist-link",
                    MediaKind::Playlist,
                    Some(Shelved::item(&copied)),
                    cx,
                ),
            },
        ],
    )
}

/// A provider's station's menu: its pin, playing it and its link. A station lists nothing, so
/// there is nothing of it to queue, and it is a radio already, so it starts no radio of its own.
fn station_menu(station: &Station, playback: Entity<Playback>, cx: &App) -> Menu {
    let from = Origin::station(station.id.clone()).named(station.name.clone());
    let link = Sonora::global(cx)
        .session
        .read(cx)
        .features_of(Shelf::of(&station.id))
        .get::<dyn Stations>()
        .and_then(|stations| stations.share_url(station.id.as_str()));
    let copy = MenuItem::new("copy-station-link", t!("menu-copy-link")).icon("icons/link.svg");
    let copy = match link {
        Some(url) => copy.on_click(move |_, _, cx| copy_text(url.clone(), "toast-link-copied", cx)),
        None => copy.disabled().tooltip("menu-copy-link-none"),
    };

    sections(
        pin_shell("station-context-menu", station.pin(), cx),
        vec![
            vec![play_item(
                "play-station",
                "menu-play-station",
                from,
                playback,
            )],
            vec![copy],
        ],
    )
}

/// The menu of the liked songs: playing them, the queue and the pin.
pub(crate) fn liked_menu(playback: Entity<Playback>, cx: &App) -> Menu {
    let pin = Pin::liked();
    let from = Origin::saved().named(pin.label());

    sections(
        item_shell("liked-context-menu", vec![pin_tile(pin, cx)]),
        vec![
            vec![play_item(
                "play-liked",
                "menu-play-playlist",
                from.clone(),
                playback.clone(),
            )],
            collection_queue_items(from, playback, cx),
        ],
    )
}

pub(crate) fn item_menu(
    pin: &Pin,
    tracks: &ItemMenu,
    playback: Entity<Playback>,
    cx: &App,
) -> Menu {
    let library = Sonora::global(cx).library.clone();
    let item = match pin.kind {
        PinKind::Album => Some(Item::Album(
            library
                .read(cx)
                .album(&state::pinned_item(pin))
                .cloned()
                .unwrap_or_else(|| pinned_album(pin)),
        )),
        PinKind::Playlist => library
            .read(cx)
            .playlist(&state::pinned_item(pin))
            .cloned()
            .map(Item::Playlist),
        PinKind::Artist => Some(Item::Artist(
            library
                .read(cx)
                .artist(&state::pinned_item(pin))
                .cloned()
                .unwrap_or_else(|| pinned_artist(pin)),
        )),
        PinKind::Song => saved_track(&state::pinned_track(pin), cx).map(Item::Track),
        PinKind::Folder => Some(Item::Folder(pin.clone())),
        PinKind::Station => Some(Item::Station(pinned_station(pin))),
        PinKind::Liked | PinKind::Radio => None,
    };
    let built = match (item, pin.kind) {
        (Some(item), _) => Some(item.menu(tracks, playback.clone(), false, cx)),
        (None, PinKind::Liked) => Some(liked_menu(playback.clone(), cx)),
        (None, PinKind::Radio) => Some(pinned_station_menu(pin, cx)),
        (None, _) => None,
    };

    built.unwrap_or_else(|| sparse_menu(pin, playback, cx))
}

/// The menu of a folder of playlists: its pin, the way to its page and, where the provider
/// changes folders, a new folder inside it, renaming, moving and deleting it. Nothing plays or
/// queues a folder, and it has no link of its own to copy.
fn folder_menu(pin: &Pin, menus: &ItemMenu, cx: &App) -> Menu {
    let id = state::pinned_item(pin);
    let shelf = Shelf::of(&id);
    let known = Sonora::global(cx)
        .library
        .read(cx)
        .outline(shelf)
        .folder(&id)
        .map(|folder| folder.name.clone());
    let edits = match (folder_edits(shelf, cx), known) {
        (Some(_), Some(name)) => {
            let (renamed, deleted) = ((id.clone(), name.clone()), (id.clone(), name));
            let moving = move_to_folder_item(Filed::Folder(id.clone()), menus, cx);
            [
                Some(new_folder_item(shelf, Some(id))),
                Some(
                    MenuItem::new("rename-folder", t!("folder-rename-title"))
                        .icon("icons/pencil.svg")
                        .on_click(move |_, window, cx| {
                            let (id, name) = renamed.clone();
                            PlaylistEditor::open(Edit::RenameFolder { id, name }, window, cx);
                        }),
                ),
                moving,
                Some(
                    MenuItem::new("delete-folder", t!("folder-delete-title"))
                        .icon("icons/trash-2.svg")
                        .on_click(move |_, window, cx| {
                            let (id, name) = deleted.clone();
                            PlaylistEditor::open(Edit::DeleteFolder { id, name }, window, cx);
                        }),
                ),
            ]
            .into_iter()
            .flatten()
            .collect()
        }
        _ => Vec::new(),
    };
    sections(
        pin_shell("folder-context-menu", Some(pin.clone()), cx),
        vec![
            open_item(Destination::from(pin), "menu-go-to-folder", cx),
            edits,
        ],
    )
}

/// The Move to folder entry of a playlist or folder in the library. Its submenu is shaped like a
/// track's Save to: a way out of every folder, New folder, which files the entry into the folder
/// it makes, then every folder on its shelf behind a search. A folder leaves out itself and the
/// folders inside it, and the entry is left out where the provider cannot move things.
fn move_to_folder_item(entry: Filed, menus: &ItemMenu, cx: &App) -> Option<MenuItem> {
    if !takes_folders(&entry, cx) {
        return None;
    }
    let shelf = Shelf::of(entry.id());
    let library = Sonora::global(cx).library.clone();
    let outline = library.read(cx).outline(shelf);
    let here = outline.parent(&entry).cloned();
    let targets: Vec<(ItemId, String)> = outline
        .folders()
        .into_iter()
        .filter(
            |folder| !matches!(&entry, Filed::Folder(moved) if outline.holds(moved, &folder.id)),
        )
        .map(|folder| {
            let path = outline.path(&folder.id);
            let names: Vec<&str> = path.iter().map(|step| step.name.as_str()).collect();
            (folder.id.clone(), names.join(" / "))
        })
        .collect();
    let filed = entry.clone();
    let place = move |folder: Option<ItemId>| {
        let library = library.clone();
        let entry = entry.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            library.update(cx, |library, cx| {
                library.move_to_folder(entry.clone(), folder.clone(), cx)
            });
        }
    };
    let new_folder = MenuItem::new("new-folder", t!("menu-new-folder"))
        .icon("icons/plus.svg")
        .on_click(move |_, window, cx| {
            let edit = Edit::CreateFolder {
                shelf,
                parent: None,
                filing: Some(filed.clone()),
            };
            PlaylistEditor::open(edit, window, cx);
        });
    let top = MenuItem::new("folder-top", t!("menu-folder-top"))
        .checked(here.is_none())
        .on_click(place(None));
    let query = menus.folder_search.query(cx);
    let searching = !query.is_empty();
    let found: Vec<(ItemId, String)> = targets
        .iter()
        .filter(|(_, name)| name.to_lowercase().contains(&query))
        .cloned()
        .collect();
    let rows = Menu::new("folder-submenu")
        .w(SUBMENU_WIDTH)
        .max_h(SUBMENU_HEIGHT)
        .scrollbar(menus.playlist_scrollbar.clone())
        .when(!targets.is_empty(), |menu| {
            menu.search(menus.folder_search.clone())
        })
        .when(!searching, |menu| {
            menu.item(top)
                .item(new_folder)
                .when(!targets.is_empty(), |menu| {
                    menu.item(MenuItem::separator("folder-separator"))
                })
        })
        .when(searching && found.is_empty(), |menu| {
            menu.item(MenuItem::new("no-matching-folders", t!("search-no-matches")).disabled())
        })
        .items(found.into_iter().map(|(id, name)| {
            MenuItem::new(format!("folder-{id}"), name)
                .checked(here.as_ref() == Some(&id))
                .on_click(place(Some(id)))
        }));
    Some(folder_item().submenu(rows, menus.folder_submenu.clone()))
}

/// The bare Move to folder row, before it gets its submenu or is greyed out.
fn folder_item() -> MenuItem {
    MenuItem::new("move-to-folder", t!("menu-move-to-folder")).icon("icons/folder.svg")
}

/// Whether the provider holding `entry` files it into folders.
fn takes_folders(entry: &Filed, cx: &App) -> bool {
    folder_edits(Shelf::of(entry.id()), cx).is_some_and(|folders| folders.files(entry))
}

/// The menu of a pinned station: the station's own while the Radio page lists it, else only the
/// pin, so a station that is gone can still be taken down.
fn pinned_station_menu(pin: &Pin, cx: &App) -> Menu {
    let track = Track {
        id: Some(state::pinned_track(pin)),
        ..Track::default()
    };
    match Sonora::global(cx).radio_stations.read(cx).of(&track) {
        Some(listed) => crate::shared::station_menu::station_menu(listed, cx),
        None => pin_shell("station-menu", Some(pin.clone()), cx),
    }
}

/// An album pinned from outside the library, such as from a song's row, rebuilt from what its
/// pin keeps so it still gets the full album menu.
fn pinned_album(pin: &Pin) -> Album {
    Album {
        id: state::pinned_item(pin),
        name: pin.title.clone(),
        cover: pin.cover.clone(),
        ..Default::default()
    }
}

/// A provider's station as its pin keeps it, which is all of it.
fn pinned_station(pin: &Pin) -> Station {
    Station {
        id: state::pinned_item(pin),
        name: pin.title.clone(),
        cover: pin.cover.clone(),
    }
}

pub(crate) fn pinned_artist(pin: &Pin) -> SavedArtist {
    SavedArtist {
        id: state::pinned_item(pin),
        name: pin.title.clone(),
        cover: pin.cover.clone(),
        ..Default::default()
    }
}

fn sparse_menu(pin: &Pin, playback: Entity<Playback>, cx: &App) -> Menu {
    let destination = Destination::from(pin);
    let copied = Shelved::pinned(pin);
    let kind = media_kind(pin.kind);
    let open = open_key(pin.kind).map(|key| {
        MenuItem::new("open-pin", i18n::lookup(key, None))
            .icon(match pin.kind {
                PinKind::Song => "icons/info.svg",
                _ => OPEN_ICON,
            })
            .on_click(move |_, _, cx| navigate(destination.clone(), cx))
    });

    sections(
        item_shell("pin-context-menu", vec![pin_tile(pin.clone(), cx)]),
        vec![
            open.into_iter().collect(),
            transport_items(pin, playback, cx),
            copy_link_items("copy-pin-link", kind, copied, cx),
        ],
    )
}

/// The Fluent key of the entry that opens a pin's page, worded the way the kind's full menu
/// words it. An album or playlist menu plays it instead, so it has none.
fn open_key(kind: PinKind) -> Option<&'static str> {
    match kind {
        PinKind::Album | PinKind::Playlist | PinKind::Liked | PinKind::Station => None,
        PinKind::Folder => Some("menu-go-to-folder"),
        PinKind::Artist => Some("menu-go-to-artist"),
        PinKind::Song => Some("menu-view-details"),
        PinKind::Radio => Some("nav-radio"),
    }
}

/// The three queue placements share both their labels and their loading path. They are greyed
/// out under an internet radio station, which never ends for a song to follow it.
fn collection_queue_items(origin: Origin, playback: Entity<Playback>, cx: &App) -> Vec<MenuItem> {
    let live = playback.read(cx).listen_mode().live();
    [
        (
            "play-collection-next",
            "menu-play-next",
            "icons/list-start.svg",
            QueuePlacement::Next,
        ),
        (
            "enqueue-collection",
            "menu-add-to-queue",
            "icons/list-plus.svg",
            QueuePlacement::End,
        ),
        (
            "play-collection-last",
            "menu-play-last",
            "icons/list-end.svg",
            QueuePlacement::Last,
        ),
    ]
    .into_iter()
    .map(|(id, label, icon, placement)| {
        let origin = origin.clone();
        let playback = playback.clone();
        let mut args = i18n::FluentArgs::new();
        args.set("count", 1);
        let item = MenuItem::new(id, i18n::lookup(label, Some(&args))).icon(icon);
        if live {
            return item.disabled();
        }
        item.on_click(move |_, _, cx| {
            playback.update(cx, |playback, cx| {
                playback.enqueue_collection(origin.clone(), placement, cx)
            });
        })
    })
    .collect()
}

fn transport_items(pin: &Pin, playback: Entity<Playback>, cx: &App) -> Vec<MenuItem> {
    let Some(played) = pin.plays() else {
        return Vec::new();
    };
    let seed = match pin.kind {
        PinKind::Album => Some(RadioSeed::Album),
        PinKind::Playlist => Some(RadioSeed::Playlist),
        PinKind::Artist => Some(RadioSeed::Artist),
        PinKind::Song | PinKind::Liked | PinKind::Radio | PinKind::Station | PinKind::Folder => {
            None
        }
    };
    let play = match pin.kind {
        PinKind::Song => Some(("menu-start-radio", "icons/radio.svg")),
        PinKind::Artist => Some(("menu-play-artist", "icons/play.svg")),
        PinKind::Album => Some(("menu-play-album", "icons/play.svg")),
        PinKind::Playlist | PinKind::Liked => Some(("menu-play-playlist", "icons/play.svg")),
        PinKind::Station => Some(("menu-play-station", "icons/play.svg")),
        PinKind::Radio | PinKind::Folder => None,
    };
    let mut items: Vec<MenuItem> = play
        .map(|(label, icon)| {
            play_item("play-pin", label, played.clone(), playback.clone()).icon(icon)
        })
        .into_iter()
        .collect();
    items.extend(seed.and_then(|seed| {
        radio_item(
            seed,
            &state::pinned_item(pin),
            pin.title.clone(),
            &playback,
            cx,
        )
    }));
    if !matches!(pin.kind, PinKind::Song | PinKind::Radio | PinKind::Station) {
        items.extend(collection_queue_items(played, playback, cx));
    }
    items
}

/// Starts the radio of the `seed` collection `id`, which goes on with songs like it. `None` where
/// the provider holding it seeds no radio at all.
fn radio_item(
    seed: RadioSeed,
    id: &ItemId,
    name: impl Into<Arc<str>>,
    playback: &Entity<Playback>,
    cx: &App,
) -> Option<MenuItem> {
    let stations = Sonora::global(cx)
        .session
        .read(cx)
        .features_of(Shelf::of(id))
        .has::<dyn Radio>();
    if !stations {
        return None;
    }
    let origin = Origin::collection_radio(seed, id.clone()).named(name);
    let playback = playback.clone();
    Some(
        MenuItem::new("start-radio", t!("menu-start-radio"))
            .icon("icons/radio.svg")
            .on_click(move |_, _, cx| {
                playback.update(cx, |playback, cx| playback.play_origin(origin.clone(), cx));
            }),
    )
}

fn media_kind(kind: PinKind) -> MediaKind {
    match kind {
        PinKind::Album => MediaKind::Album,
        PinKind::Artist => MediaKind::Artist,
        PinKind::Playlist => MediaKind::Playlist,
        PinKind::Song | PinKind::Radio => MediaKind::Track,
        PinKind::Liked | PinKind::Folder | PinKind::Station => MediaKind::Playlist,
    }
}

fn saved_track(id: &TrackId, cx: &App) -> Option<Track> {
    Sonora::global(cx)
        .library
        .read(cx)
        .state(Shelf::of_track(id))
        .tracks()
        .iter()
        .find(|track| track.id.as_ref() == Some(id))
        .cloned()
}

/// The Copy link submenu: the universal sono.rs link of what `lookup` names, which opens on any
/// service, and the link to `target` on its own provider. An item of a public service is looked
/// up by its link as soon as the submenu opens, so the click copies at once. A library of the
/// listener's own, on disk or on their own server, is looked up by name and only on the click,
/// so nothing of it leaves the machine unless the listener asks. A local item offers the path
/// of its file or folder in place of a provider link. `id` names the provider link's row.
fn copy_link_menu(
    id: &'static str,
    kind: MediaKind,
    target: Option<Shelved>,
    lookup: Lookup,
    state: SubmenuState,
    cx: &App,
) -> MenuItem {
    let shared = share_link(kind, target.as_ref(), cx).ok();
    let is_local = target.as_ref().is_some_and(|target| target.shelf.local());
    let public = target.as_ref().is_some_and(|target| {
        !target.shelf.local()
            && Sonora::global(cx)
                .session
                .read(cx)
                .features_of(target.shelf)
                .has::<PublicService>()
    });
    let address = shared.clone().filter(|_| public);
    let local = shared
        .filter(|_| is_local)
        .and_then(|link| link.strip_prefix("file://").map(str::to_owned));
    let prefetch = {
        let (lookup, address) = (lookup.clone(), address.clone());
        move |cx: &mut App| {
            let links = Sonora::global(cx).links.clone();
            let (lookup, address) = (lookup.clone(), address.clone());
            links.update(cx, |links, cx| {
                links.prefetch_universal(lookup, address, cx)
            });
        }
    };
    let universal = MenuItem::new("copy-universal-link", t!("menu-copy-link-universal"))
        .icon("icons/sono-rs.svg")
        .trailing(
            Hint::new("universal-link-hint", t!("menu-copy-link-universal-hint"))
                .perch(Perch::Above),
        )
        .on_click(move |_, _, cx| {
            let links = Sonora::global(cx).links.clone();
            let (lookup, address) = (lookup.clone(), address.clone());
            links.update(cx, |links, cx| links.share_universal(lookup, address, cx));
        });
    let provider = target
        .as_ref()
        .filter(|target| !target.shelf.local())
        .and_then(|_| {
            let session = Sonora::global(cx).session.read(cx);
            Some((session.provider_name()?, session.provider_slug()?))
        })
        .map(|(provider, slug)| {
            let item = MenuItem::new(id, provider).icon(ProviderMark::of(slug).logo());
            link_action(item, kind, target.clone(), cx)
        });
    let options = share_options_item(target.as_ref(), cx);
    let path = local.map(|path| {
        MenuItem::new("copy-local-path", t!("menu-copy-local-path"))
            .icon(LOCAL_MARK)
            .on_click(move |_, _, cx| copy_text(path.clone(), "toast-path-copied", cx))
    });
    let links = Menu::new("link-submenu")
        .w(SUBMENU_WIDTH)
        .when(public, |menu| menu.on_shown(prefetch))
        .item(universal)
        .items(provider)
        .items(options)
        .items(path);
    MenuItem::new("copy-link", t!("menu-copy-link"))
        .icon("icons/link.svg")
        .submenu(links, state)
}

/// The Copy link item. The link is made while the menu is built, so an item with no link shows
/// up disabled and says why on hover. A server that makes share links on request, such as
/// Navidrome with sharing on, makes one on click instead.
fn copy_link_item(
    id: &'static str,
    kind: MediaKind,
    target: Option<Shelved>,
    cx: &App,
) -> MenuItem {
    let item = MenuItem::new(id, t!("menu-copy-link")).icon("icons/link.svg");
    link_action(item, kind, target, cx)
}

/// The Copy link item, and under it the share options where the server takes them.
fn copy_link_items(
    id: &'static str,
    kind: MediaKind,
    target: Option<Shelved>,
    cx: &App,
) -> Vec<MenuItem> {
    let options = share_options_item(target.as_ref(), cx);
    std::iter::once(copy_link_item(id, kind, target, cx))
        .chain(options)
        .collect()
}

/// The item that asks how long a link to `target` works and whether it offers a download before
/// the server makes it, or `None` where the server takes no such terms.
fn share_options_item(target: Option<&Shelved>, cx: &App) -> Option<MenuItem> {
    let target = target.filter(|target| {
        !target.shelf.local()
            && Sonora::global(cx)
                .session
                .read(cx)
                .features_of(target.shelf)
                .has::<dyn ShareSettings>()
    })?;
    let id = target.id.clone();
    Some(
        MenuItem::new("share-options", t!("menu-share-options"))
            .icon("icons/sliders-horizontal.svg")
            .on_click(move |_, window, cx| ShareEditor::open(id.clone(), window, cx)),
    )
}

/// Makes `item` copy the link to `target`, or disables it with the reason when there is none.
fn link_action(item: MenuItem, kind: MediaKind, target: Option<Shelved>, cx: &App) -> MenuItem {
    let on_server = target
        .as_ref()
        .filter(|target| server_shares(target, cx))
        .map(|target| target.id.clone());
    match (share_link(kind, target.as_ref(), cx), on_server) {
        (Ok(url), _) => {
            item.on_click(move |_, _, cx| copy_text(url.clone(), "toast-link-copied", cx))
        }
        (Err(_), Some(target)) => item.on_click(move |_, _, cx| {
            let links = Sonora::global(cx).links.clone();
            links.update(cx, |links, cx| links.share(kind, target.clone(), cx));
        }),
        (Err(reason), None) => item.disabled().tooltip(reason),
    }
}

/// Whether the signed-in provider's server makes a share link to `target` on request.
fn server_shares(target: &Shelved, cx: &App) -> bool {
    !target.shelf.local()
        && Sonora::global(cx)
            .session
            .read(cx)
            .features_of(Shelf::Streaming)
            .has::<dyn ServerShares>()
}

/// The link that shares `target`, or the Fluent key of the reason there is none.
fn share_link(kind: MediaKind, target: Option<&Shelved>, cx: &App) -> Result<String, &'static str> {
    let Some(target) = target else {
        return Err("menu-copy-link-none");
    };
    let local = target.shelf.local();
    Sonora::global(cx)
        .session
        .read(cx)
        .client_of(target.shelf)
        .and_then(|client| client.share_url(kind, &target.id))
        .ok_or(match local {
            true => "menu-copy-link-local",
            false => "menu-copy-link-none",
        })
}

/// The menu behind the playlists of the library page, which creates a playlist on `shelf` or
/// whatever `more_playlist_items` offers there.
pub(crate) fn new_playlist_menu(
    shelf: Shelf,
    on_create: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Menu {
    Menu::new("playlist-background-menu")
        .item(
            MenuItem::new("create-playlist", t!("menu-new-playlist"))
                .icon("icons/plus.svg")
                .on_click(on_create),
        )
        .items(more_playlist_items(shelf, cx))
}

/// What the library page creates on `shelf` besides a plain playlist, as far as it can: a smart
/// one, a folder to file them in, and with a music folder at hand the playlists read from a file
/// or a folder.
pub(crate) fn more_playlist_items(shelf: Shelf, cx: &App) -> Vec<MenuItem> {
    let session = Sonora::global(cx).session.read(cx);
    // A provider with smart playlists offers a rules-first playlist next to the plain one.
    let smart = !shelf.local() && session.features_of(shelf).has::<dyn SmartPlaylists>();
    let importable = !session.local_paths().is_empty();
    let folders = folder_edits(shelf, cx).is_some();
    let smart = smart.then(|| {
        MenuItem::new("create-smart-playlist", t!("smart-rules-create-title"))
            .icon("icons/list-plus.svg")
            .on_click(move |_, window, cx| {
                SmartPlaylistEditor::open(SmartEdit::Create { shelf }, window, cx);
            })
    });
    let folder = folders.then(|| new_folder_item(shelf, None));
    let imports = importable.then(|| {
        [
            MenuItem::new("import-playlist", t!("menu-import-playlist"))
                .icon("icons/file-music.svg")
                .on_click(|_, _, cx| crate::shared::local::import_playlist(cx)),
            MenuItem::new("playlist-from-folder", t!("menu-playlist-from-folder"))
                .icon("icons/folder-open.svg")
                .on_click(|_, _, cx| crate::shared::local::playlist_from_folder(cx)),
        ]
    });
    smart
        .into_iter()
        .chain(folder)
        .chain(imports.into_iter().flatten())
        .collect()
}

/// How the provider of `shelf` changes playlist folders, or `None` where it cannot.
fn folder_edits(shelf: Shelf, cx: &App) -> Option<Arc<dyn FolderEdits>> {
    Sonora::global(cx)
        .session
        .read(cx)
        .features_of(shelf)
        .get::<dyn FolderEdits>()
}

/// The entry that asks for the name of a new folder inside `parent`, or at the top level.
fn new_folder_item(shelf: Shelf, parent: Option<ItemId>) -> MenuItem {
    MenuItem::new("create-folder", t!("menu-new-folder"))
        .icon("icons/folder-plus.svg")
        .on_click(move |_, window, cx| {
            let parent = parent.clone();
            let edit = Edit::CreateFolder {
                shelf,
                parent,
                filing: None,
            };
            PlaylistEditor::open(edit, window, cx);
        })
}

/// The whole album or playlist a download tile acts on.
enum Saved {
    Album(Album),
    Playlist(Playlist),
}
