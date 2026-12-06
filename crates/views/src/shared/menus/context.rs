use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, ClickEvent, ClipboardItem, Entity, Pixels, SharedString, Window, div, px};
use i18n::t;
use music::features::{PlaylistVisibility, Radio, ServerShares, SmartPlaylists};
use music::{
    Album, GenreItem, ItemId, MediaKind, Playlist, RadioSeed, SavedArtist, Track, TrackId,
};
use router::{Destination, navigate};
use state::{
    Addition, Collection, Detail, History, Library, Origin, Outcome, Playback, Progress,
    QueuePlacement, Shelf, Sonora, Toasts,
};
use ui::{
    ActiveTheme as _, ArrowRing, Button, Menu, MenuItem, MenuPress, MenuSearch, Pin, PinKind,
    Scrollbar, SubmenuState,
};

use crate::shared::confirm::Confirm;
use crate::shared::local;
use crate::shared::pins::Pinned as _;
use crate::shared::playlist_editor::{Edit, PlaylistEditor};
use crate::shared::rating::rating;
use crate::shared::shelved::Shelved;
use crate::shared::smart_playlist::{SmartEdit, SmartPlaylistEditor};
use crate::shared::tag_editor::TagEditor;

/// The narrowest the menu of one song, album, artist or playlist gets, which is wide enough for
/// English. A locale with longer labels widens the menu to fit them.
const ITEM_MENU_WIDTH: Pixels = px(196.);

/// How narrow a menu over several selected tracks can get, since its labels carry the count.
const SELECTION_MENU_WIDTH: Pixels = px(248.);

/// Something a context menu can open on, wherever it was clicked.
#[derive(Clone)]
pub(crate) enum Item {
    Album(Album),
    Playlist(Playlist),
    Artist(SavedArtist),
    Track(Track),
    /// A folder of playlists, carried as its pin since it has no model of its own.
    Folder(Pin),
}

impl Item {
    /// The item behind a shelf card; a genre has no menu.
    pub(crate) fn of(item: &GenreItem) -> Option<Self> {
        match item {
            GenreItem::Album(album) => Some(Self::Album(album.clone())),
            GenreItem::Playlist(playlist) => Some(Self::Playlist(playlist.clone())),
            GenreItem::Artist(artist) => Some(Self::Artist(artist.clone())),
            GenreItem::Track(track) => Some(Self::Track(track.clone())),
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
            Self::Playlist(playlist) => playlist_menu(playlist.clone(), playback, cx),
            Self::Artist(artist) => artist_menu(artist.clone(), playback, opened_here, cx),
            Self::Track(track) => menus.for_track(track, cx),
            Self::Folder(pin) => folder_menu(pin, cx),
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
    artist_submenu: SubmenuState,
    playlist_scrollbar: Entity<Scrollbar>,
    playlist_search: MenuSearch,
}

impl ItemMenu {
    pub fn new(playlist_scrollbar: Entity<Scrollbar>, cx: &mut App) -> Self {
        Self {
            playlist_submenu: SubmenuState::default(),
            artist_submenu: SubmenuState::default(),
            playlist_scrollbar,
            playlist_search: MenuSearch::new("menu-search-playlists", cx),
        }
    }

    pub fn reset(&self, cx: &App) {
        self.playlist_submenu.reset();
        self.playlist_search.reset();
        self.artist_submenu.reset();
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
        // A playlist that picks its own tracks offers no removal at all.
        if detail
            .read(cx)
            .playlist()
            .is_some_and(|playlist| playlist.read_only)
        {
            return self.build(tracks, None, None, None, columns, cx);
        }
        let remove = match ids.is_empty() || !detail.read(cx).playlist_tracks_complete() {
            true => MenuItem::new(
                "remove-from-playlist",
                t!("menu-remove-tracks-from-playlist", count = count),
            )
            .icon("icons/x.svg")
            .disabled(),
            false => MenuItem::new(
                "remove-from-playlist",
                t!("menu-remove-tracks-from-playlist", count = count),
            )
            .icon("icons/x.svg")
            .on_click(move |_, _, cx| {
                detail.update(cx, |detail, cx| {
                    detail.remove_tracks_from_playlist(ids.clone(), cx)
                });
            }),
        };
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
        let ratings = Sonora::global(cx).ratings.read(cx);
        let playlists: Vec<Playlist> = library
            .read(cx)
            .state(shelf)
            .playlists()
            .iter()
            .filter(|playlist| playlist.takes_tracks())
            .filter(|playlist| {
                !ratings.is_rating_playlist(playlist.id.as_str()) && playlist.rating().is_none()
            })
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
                .w(gpui::px(220.))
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
                .w(gpui::px(220.))
                .max_h(gpui::px(360.))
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
        let copy = (!many).then(|| copy_link_item("copy-track-link", MediaKind::Track, link, cx));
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
        let radio = match (many || !stations, track.id.is_some() && track.playable) {
            (true, _) => None,
            (false, true) => {
                let track = track.clone();
                Some(
                    MenuItem::new("song-radio", t!("menu-start-radio"))
                        .icon("icons/radio.svg")
                        .on_click(move |_, _, cx| {
                            let playback = Sonora::global(cx).playback.clone();
                            playback.update(cx, |playback, cx| playback.play_radio(&track, cx));
                        }),
                )
            }
            (false, false) => Some(
                MenuItem::new("song-radio", t!("menu-start-radio"))
                    .icon("icons/radio.svg")
                    .disabled(),
            ),
        };
        let rated = (!many && Sonora::global(cx).ratings.read(cx).can_rate(track, cx))
            .then(|| track.clone());
        let album = match (many, columns.album, track.album_id.clone()) {
            (true, _, _) | (false, true, _) => None,
            (false, false, Some(id)) if Some(&id) == current_album => None,
            (false, false, Some(id)) => Some(
                MenuItem::new("go-to-album", t!("menu-go-to-album"))
                    .icon("icons/disc-3.svg")
                    .on_click(move |_, _, cx| navigate(Destination::Album(id.text().into()), cx)),
            ),
            (false, false, None) => Some(
                MenuItem::new("go-to-album", t!("menu-go-to-album"))
                    .icon("icons/disc-3.svg")
                    .disabled(),
            ),
        };

        let artists = track
            .artist_refs
            .iter()
            .filter_map(|artist| {
                let id = artist.id.clone()?;
                Some((artist.name.clone(), id))
            })
            .collect::<Vec<_>>();
        let artist = match (many, columns.artists, artists.len()) {
            (true, _, _) | (false, true, _) => None,
            (false, false, 0) => Some(
                MenuItem::new("go-to-artist", t!("menu-go-to-artist"))
                    .icon("icons/guitar.svg")
                    .disabled(),
            ),
            (false, false, 1) => {
                let id = artists[0].1.clone();
                Some(
                    MenuItem::new("go-to-artist", t!("menu-go-to-artist"))
                        .icon("icons/guitar.svg")
                        .on_click(move |_, _, cx| {
                            navigate(Destination::Artist(id.text().into()), cx)
                        }),
                )
            }
            (false, false, _) => {
                let artist_menu = Menu::new("artist-submenu")
                    .w(gpui::px(220.))
                    .max_h(gpui::px(360.))
                    .items(artists.into_iter().map(|(name, id)| {
                        MenuItem::new(format!("artist-{id}"), name).on_click(move |_, _, cx| {
                            navigate(Destination::Artist(id.text().into()), cx)
                        })
                    }));
                Some(
                    MenuItem::new("go-to-artist", t!("menu-go-to-artist"))
                        .icon("icons/guitar.svg")
                        .submenu(artist_menu, self.artist_submenu.clone()),
                )
            }
        };

        let details = match (many, track.id.clone()) {
            (true, _) => None,
            (false, Some(id)) => Some(
                MenuItem::new("view-details", t!("menu-view-details"))
                    .icon("icons/info.svg")
                    .on_click(move |_, _, cx| {
                        navigate(Destination::Song(id.to_string().into()), cx)
                    }),
            ),
            (false, None) => Some(
                MenuItem::new("view-details", t!("menu-view-details"))
                    .icon("icons/info.svg")
                    .disabled(),
            ),
        };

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
        let tiles = track_tiles(tracks, &ids, shelf, imported, pinnable, cx);

        sections(
            Menu::new("track-context-menu")
                .min_w(ITEM_MENU_WIDTH)
                .header_with_press(move |press| Tiles {
                    tiles,
                    press,
                    track: rated.map(Box::new),
                    track_menu: true,
                })
                .relative()
                .when(many, |menu| menu.min_w(SELECTION_MENU_WIDTH)),
            vec![
                add_to_playlist.into_iter().chain(library_action).collect(),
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
fn sections(menu: Menu, groups: Vec<Vec<MenuItem>>) -> Menu {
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
        false => menu.header_with_press(move |press| Tiles {
            tiles,
            press,
            track: None,
            track_menu: false,
        }),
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
            .icon("icons/info.svg")
            .on_click(move |_, _, cx| navigate(destination.clone(), cx)),
    ]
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

    fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl FluentBuilder for Tile {}

/// The row of toggles on top of an item menu: the favorite, the library where it is apart from
/// the favorites, the download and the pin. The tiles share the row evenly, only a tile that is on
/// has a fill, and they leave the menu open when picked. Letting go of the press that opened the
/// menu over a tile picks it, as it does over a row.
#[derive(IntoElement)]
struct Tiles {
    tiles: Vec<Tile>,
    press: Option<MenuPress>,
    track: Option<Box<Track>>,
    track_menu: bool,
}

impl RenderOnce for Tiles {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let tucked = ui::tucked(theme.radius, window);
        let Tiles {
            tiles,
            press,
            track,
            track_menu,
        } = self;
        let hover = track_menu.then(|| window.use_state(cx, |_, _| None::<u8>));
        let sonora = Sonora::global(cx);
        let preview = track.as_ref().and_then(|track| {
            sonora
                .ratings
                .read(cx)
                .preview_like(track.provider_id()?, *hover.as_ref()?.read(cx))
        });
        let hide_heart = track_menu && !sonora.settings.read(cx).star_ratings().hearts;
        let row = div().flex().flex_row().w_full().gap_1().children(
            tiles
                .into_iter()
                .filter(|tile| !hide_heart || tile.id != "tile-favorite")
                .map(|mut tile| {
                    if tile.id == "tile-favorite"
                        && let Some(saved) = preview
                    {
                        tile = Tile {
                            on_click: tile.on_click,
                            ..heart_tile(saved)
                        };
                    }
                    Button::new(tile.id)
                        .ghost()
                        .flex_1()
                        .min_w_0()
                        .rounded(tucked)
                        .tooltip_above(tile.tip)
                        .toggled(tile.active)
                        .when(tile.active, |button| {
                            button.fill(theme.secondary_active, theme.secondary_hover)
                        })
                        .tint(match tile.active {
                            true => theme.primary,
                            false => theme.popover_foreground,
                        })
                        .disabled(tile.on_click.is_none())
                        .map(|button| match tile.ring {
                            Some(Ring { done, failed }) => button.leading(
                                ArrowRing::new("tile-download-ring", done).color(match failed {
                                    true => theme.danger,
                                    false => theme.primary,
                                }),
                            ),
                            None => button.icon(tile.icon),
                        })
                        .when_some(tile.on_click, |button, click| {
                            let released = click.clone();
                            button
                                .on_click(move |_, window, cx| click(window, cx))
                                .when_some(press.clone(), |button, press| {
                                    button.on_mouse_up(press.button(), move |event, window, cx| {
                                        if press.release(event, cx).is_some() {
                                            released(window, cx);
                                        }
                                    })
                                })
                        })
                }),
        );
        match hover {
            None => row,
            Some(hover) => div().flex().flex_col().gap_1().child(row).when_some(
                rating("menu-rating", track.as_deref(), None, false),
                |header, stars| {
                    header.child(div().flex().justify_center().child(stars.stars_only(hover)))
                },
            ),
        }
    }
}

/// The pin tile, lit while the item is pinned. It is disabled for an item whose provider the
/// app cannot name again after a restart.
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
    .when(known, |tile| {
        tile.on_click(move |_, cx| pins.update(cx, |pins, cx| pins.toggle(pin.clone(), cx)))
    })
}

/// The heart tile, filled and lit while `saved`.
fn heart_tile(saved: bool) -> Tile {
    Tile::new(
        "tile-favorite",
        match saved {
            true => "icons/heart-filled.svg",
            false => "icons/heart.svg",
        },
        match saved {
            true => "menu-remove-from-library",
            false => "menu-add-to-library",
        },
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

/// An album's menu, laid out like a track's: the tiles on top, then the album's page unless it
/// is open already, Add to playlist, the queue and the link. `menus` holds the playlist
/// submenu's state.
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
            open_item(
                Destination::Album(album_id.text().into()),
                "menu-go-to-album",
                cx,
            ),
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
            vec![copy_link_item(
                "copy-album-link",
                MediaKind::Album,
                Some(Shelved::item(&album_id)),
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
/// and queueing the artist, and the link.
pub(crate) fn artist_menu(
    artist: SavedArtist,
    playback: Entity<Playback>,
    opened_here: bool,
    cx: &App,
) -> Menu {
    let artist_id = artist.id.clone();
    let opened = artist_id.clone();
    let played = Origin::artist(artist_id.clone()).named(artist.name.clone());
    let queued_from = played.clone();
    let playing = playback.clone();

    let open = match opened_here {
        true => Vec::new(),
        false => vec![
            MenuItem::new("open-artist", t!("menu-go-to-artist"))
                .icon("icons/info.svg")
                .on_click(move |_, _, cx| navigate(Destination::Artist(opened.text().into()), cx)),
        ],
    };

    sections(
        item_shell("artist-context-menu", artist_tiles(&artist, cx)),
        vec![
            open,
            vec![
                MenuItem::new("play-artist", t!("menu-play-artist"))
                    .icon("icons/play.svg")
                    .on_click(move |_, _, cx| {
                        playing.update(cx, |playback, cx| playback.play_origin(played.clone(), cx));
                    }),
            ]
            .into_iter()
            .chain(radio_item(
                RadioSeed::Artist,
                &artist_id,
                artist.name.clone(),
                &playback,
                cx,
            ))
            .chain(collection_queue_items(queued_from, playback, cx))
            .collect(),
            vec![copy_link_item(
                "copy-artist-link",
                MediaKind::Artist,
                Some(Shelved::item(&artist_id)),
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
        Tile::new(
            "tile-favorite",
            match saved {
                true => "icons/heart-filled.svg",
                false => "icons/heart.svg",
            },
            match saved {
                true => "menu-remove-playlist-from-library",
                false => "menu-add-playlist-to-library",
            },
        )
        .active(saved)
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

/// A playlist's menu: the tiles on top, then the playlist's page unless it is open already, the
/// queue, the owner's edits and the link.
pub(crate) fn playlist_menu(playlist: Playlist, playback: Entity<Playback>, cx: &App) -> Menu {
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
            open_item(
                Destination::Playlist(id.text().into()),
                "menu-go-to-playlist",
                cx,
            ),
            radio
                .into_iter()
                .chain(collection_queue_items(from, playback, cx))
                .collect(),
            actions,
            match imported {
                true => Vec::new(),
                false => vec![copy_link_item(
                    "copy-playlist-link",
                    MediaKind::Playlist,
                    Some(Shelved::item(&copied)),
                    cx,
                )],
            },
        ],
    )
}

/// The menu of the liked songs: their page unless it is open already, the queue and the pin.
pub(crate) fn liked_menu(playback: Entity<Playback>, cx: &App) -> Menu {
    let pin = Pin::liked();
    let from = Origin::saved().named(pin.label());

    sections(
        item_shell("liked-context-menu", vec![pin_tile(pin.clone(), cx)]),
        vec![
            open_item(Destination::from(&pin), "menu-go-to-playlist", cx),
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
    let built = match pin.kind {
        PinKind::Album => Some(album_menu(
            library
                .read(cx)
                .album(&state::pinned_item(pin))
                .cloned()
                .unwrap_or_else(|| pinned_album(pin)),
            playback.clone(),
            tracks,
            cx,
        )),
        PinKind::Playlist => library
            .read(cx)
            .playlist(&state::pinned_item(pin))
            .cloned()
            .map(|playlist| playlist_menu(playlist, playback.clone(), cx)),
        PinKind::Artist => Some(artist_menu(
            library
                .read(cx)
                .artist(&state::pinned_item(pin))
                .cloned()
                .unwrap_or_else(|| pinned_artist(pin)),
            playback.clone(),
            false,
            cx,
        )),
        PinKind::Song => {
            saved_track(&state::pinned_track(pin), cx).map(|track| tracks.for_track(&track, cx))
        }
        PinKind::Liked => Some(liked_menu(playback.clone(), cx)),
        PinKind::Station => Some(pinned_station_menu(pin, cx)),
        PinKind::Folder => Some(folder_menu(pin, cx)),
    };

    built.unwrap_or_else(|| sparse_menu(pin, playback, cx))
}

/// The menu of a folder of playlists: its pin and the way to its page. Nothing plays or queues
/// a folder, and it has no link of its own to copy.
pub(crate) fn folder_menu(pin: &Pin, cx: &App) -> Menu {
    sections(
        pin_shell("folder-context-menu", Some(pin.clone()), cx),
        vec![open_item(
            Destination::from(pin),
            open_key(PinKind::Folder),
            cx,
        )],
    )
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
    let open = MenuItem::new("open-pin", i18n::lookup(open_key(pin.kind), None))
        .icon("icons/info.svg")
        .on_click(move |_, _, cx| navigate(destination.clone(), cx));

    sections(
        item_shell("pin-context-menu", vec![pin_tile(pin.clone(), cx)]),
        vec![
            vec![open],
            transport_items(pin, playback, cx),
            vec![copy_link_item("copy-pin-link", kind, copied, cx)],
        ],
    )
}

/// The Fluent key of the entry that opens a pin's page, worded the way the kind's full menu
/// words it.
fn open_key(kind: PinKind) -> &'static str {
    match kind {
        PinKind::Album => "menu-go-to-album",
        PinKind::Playlist => "menu-go-to-playlist",
        PinKind::Folder => "menu-go-to-folder",
        PinKind::Artist => "menu-go-to-artist",
        PinKind::Song => "menu-view-details",
        PinKind::Liked => "menu-go-to-playlist",
        PinKind::Station => "nav-radio",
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
    let Some(played) = Origin::of_pin(pin) else {
        return Vec::new();
    };
    let seed = match pin.kind {
        PinKind::Album => Some(RadioSeed::Album),
        PinKind::Playlist => Some(RadioSeed::Playlist),
        PinKind::Artist => Some(RadioSeed::Artist),
        PinKind::Song | PinKind::Liked | PinKind::Station | PinKind::Folder => None,
    };
    let mut items = match pin.kind {
        PinKind::Song | PinKind::Artist => {
            let playing = playback.clone();
            let origin = played.clone();
            let (label, icon) = match pin.kind {
                PinKind::Song => ("menu-start-radio", "icons/radio.svg"),
                _ => ("menu-play-artist", "icons/play.svg"),
            };
            vec![
                MenuItem::new("play-pin", i18n::lookup(label, None))
                    .icon(icon)
                    .on_click(move |_, _, cx| {
                        playing.update(cx, |playback, cx| playback.play_origin(origin.clone(), cx));
                    }),
            ]
        }
        _ => Vec::new(),
    };
    items.extend(seed.and_then(|seed| {
        radio_item(
            seed,
            &state::pinned_item(pin),
            pin.title.clone(),
            &playback,
            cx,
        )
    }));
    if !matches!(pin.kind, PinKind::Song | PinKind::Station) {
        items.extend(collection_queue_items(played, playback, cx));
    }
    items
}

/// Starts the radio of the `seed` collection `id`, which goes on with songs like it. `None` where
/// the provider holding it seeds no radio at all.
fn radio_item(
    seed: RadioSeed,
    id: &ItemId,
    name: impl Into<SharedString>,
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
        PinKind::Song | PinKind::Station => MediaKind::Track,
        PinKind::Liked | PinKind::Folder => MediaKind::Playlist,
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
    let on_server = target
        .as_ref()
        .filter(|target| server_shares(target, cx))
        .map(|target| target.id.clone());
    match (share_link(kind, target.as_ref(), cx), on_server) {
        (Ok(url), _) => item.on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
            Toasts::show(Outcome::Done, "toast-link-copied", cx);
        }),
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

/// The menu behind the playlists of the library page, which creates a playlist on `shelf`,
/// a smart one where its provider takes them, or imports a playlist file or a folder of music
/// into the local shelf.
pub(crate) fn new_playlist_menu(
    shelf: Shelf,
    on_create: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Menu {
    // A provider with smart playlists offers a rules-first playlist next to the plain one.
    let smart = !shelf.local()
        && Sonora::global(cx)
            .session
            .read(cx)
            .features_of(shelf)
            .has::<dyn SmartPlaylists>();
    // An import lands on the local shelf, which only exists once a music folder is configured.
    let importable = !Sonora::global(cx).session.read(cx).local_paths().is_empty();
    Menu::new("playlist-background-menu")
        .item(
            MenuItem::new("create-playlist", t!("menu-new-playlist"))
                .icon("icons/plus.svg")
                .on_click(on_create),
        )
        .items(smart.then(|| {
            MenuItem::new("create-smart-playlist", t!("smart-rules-create-title"))
                .icon("icons/list-plus.svg")
                .on_click(move |_, window, cx| {
                    SmartPlaylistEditor::open(SmartEdit::Create { shelf }, window, cx);
                })
        }))
        .items(importable.then(|| {
            MenuItem::new("import-playlist", t!("menu-import-playlist"))
                .icon("icons/file-music.svg")
                .on_click(|_, _, cx| local::import_playlist(cx))
        }))
        .items(importable.then(|| {
            MenuItem::new("playlist-from-folder", t!("menu-playlist-from-folder"))
                .icon("icons/folder-open.svg")
                .on_click(|_, _, cx| local::playlist_from_folder(cx))
        }))
}

/// The whole album or playlist a download tile acts on.
enum Saved {
    Album(Album),
    Playlist(Playlist),
}
