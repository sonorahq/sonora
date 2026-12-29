use std::cell::OnceCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use gpui::{App, Context, Entity};
use logic::library::Shelf;
use music::features::Pins as ProviderPins;
use music::{ItemId, PinTarget, PinTargetKind, Track, TrackId};
use ui::{Pin, PinKind};

use crate::library::{Library, LibraryEvent};
use crate::session::{Session, SessionEvent};
use crate::settings::AppSettings;
use crate::{Outcome, Target, Toast, Toasts};

/// The slug radio station pins are kept under. Sonora keeps its own stations whichever account
/// is signed in, and a station plays from its address alone, so its pin never leaves with one.
const STATIONS: &str = "radio";
/// How many pins that left with their playlist are held for an Undo. The toast that offers it
/// goes long before this many playlists are taken out.
const KEPT_PARTED: usize = 32;

/// An automatic order for the pinned list. No sort at all means the order the user dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinSort {
    Alphabetical,
    Kind,
}

impl PinSort {
    pub const ALL: [Self; 2] = [Self::Alphabetical, Self::Kind];

    /// The stored id. Anything else, the empty string included, means the dragged order.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|sort| sort.id() == id)
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Alphabetical => "alphabetical",
            Self::Kind => "kind",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Alphabetical => "nav-pins-alphabetical",
            Self::Kind => "nav-pins-kind",
        }
    }
}

/// The one pinned list, whatever provider each entry came from. Order is kept locally and covers
/// every entry at once, so a provider that cannot reorder its own pins still follows the drag, and
/// a streamed pin can sit between two local ones.
///
/// A provider that keeps pins of its own is told about every change, and the local list is put
/// back when it refuses.
pub struct Pins {
    settings: Entity<AppSettings>,
    library: Entity<Library>,
    session: Entity<Session>,
    /// What the provider last reported as pinned, by kind and id, so only a change since then
    /// is followed.
    mirrored: HashMap<(PinTargetKind, ItemId), Pin>,
    /// `entries` as last laid out. Cleared whenever the settings, the session or the library
    /// move, so a frame reads the list without rebuilding it.
    laid: OnceCell<Rc<Vec<Pin>>>,
    /// `library` as last laid out, cleared alongside `laid`.
    rest: OnceCell<Rc<Vec<Pin>>>,
    /// The digest of what the shelves last listed, so a library notify that changed nothing
    /// the sidebar shows does not rebuild it.
    seen: u64,
    /// Pins that left with a playlist taken out of the library, by playlist id, so an Undo
    /// that brings the playlist back brings its pin back to the same slot.
    parted: HashMap<ItemId, Parted>,
    /// The toast reporting the last unpin, and the pin it reports.
    unpinned: Option<(usize, Pin)>,
}

/// A pin as it was stored, with its provider and its slot in the dragged order.
#[derive(Clone)]
struct Parted {
    slug: &'static str,
    pin: Pin,
    gap: usize,
}

impl Pins {
    pub fn new(
        settings: Entity<AppSettings>,
        library: Entity<Library>,
        session: Entity<Session>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&library, |this, _, event, cx| match event {
            LibraryEvent::PlaylistGone(id) => {
                let pin = Pin::new(PinKind::Playlist, id.to_string(), "");
                if let Some(slug) = this.session.read(cx).slug_for(id) {
                    if let Some(parted) = this.part(slug, &pin, cx) {
                        if this.parted.len() >= KEPT_PARTED {
                            this.parted.clear();
                        }
                        this.parted.insert(id.clone(), parted);
                    }
                    this.settings
                        .update(cx, |settings, cx| settings.unpin(slug, &pin, cx));
                }
                this.mirrored.retain(|_, held| !held.same(&pin));
                this.changed(cx);
            }
            LibraryEvent::FolderGone(id) => {
                let pin = Pin::new(PinKind::Folder, id.to_string(), "");
                if let Some(slug) = this.session.read(cx).slug_for(id) {
                    this.settings
                        .update(cx, |settings, cx| settings.unpin(slug, &pin, cx));
                }
                this.mirrored.retain(|_, held| !held.same(&pin));
                this.changed(cx);
            }
            LibraryEvent::PlaylistBack(id) => {
                if let Some(parted) = this.parted.remove(id) {
                    this.restore(parted, cx);
                }
            }
            _ => {}
        })
        .detach();
        cx.observe(&library, |this, _, cx| {
            this.absorb(cx);
            let seen = this.fingerprint(cx);
            if this.seen != seen {
                this.seen = seen;
                this.changed(cx);
            }
        })
        .detach();
        cx.observe(&settings, |this, _, cx| this.changed(cx))
            .detach();
        cx.observe(&session, |this, _, cx| this.changed(cx))
            .detach();
        cx.subscribe(&session, |this, _, event, _| {
            if let SessionEvent::SignedOut = event {
                this.parted.clear();
            }
        })
        .detach();

        Self {
            settings,
            library,
            session,
            mirrored: HashMap::new(),
            laid: OnceCell::new(),
            rest: OnceCell::new(),
            seen: 0,
            parted: HashMap::new(),
            unpinned: None,
        }
    }

    /// Every pin of the providers in use, laid out the way the user asked for. The list is built
    /// once per change and shared afterwards.
    pub fn entries(&self, cx: &App) -> Rc<Vec<Pin>> {
        self.laid
            .get_or_init(|| {
                let slugs = self.slugs(cx);
                let mut pinned = self.settings.read(cx).pinned(&slugs);
                let shelved = self.shelved(true, cx);
                for pin in &mut pinned {
                    refresh(pin, &shelved);
                }
                self.lay_out(&mut pinned, cx);
                Rc::new(pinned)
            })
            .clone()
    }

    /// Everything the shelves in use hold that is not pinned: albums, artists and playlists, laid
    /// out the same way the pins above them are. Nothing else a provider lists belongs here,
    /// since the sidebar can only open these three. Built once per change, like `entries`.
    pub fn library(&self, cx: &App) -> Rc<Vec<Pin>> {
        self.rest
            .get_or_init(|| Rc::new(self.gather_library(cx)))
            .clone()
    }

    /// A digest of the albums, artists and playlists the shelves in use list, with the names
    /// and covers the sidebar shows for them.
    fn fingerprint(&self, cx: &App) -> u64 {
        let mut hasher = DefaultHasher::new();
        let library = self.library.read(cx);
        for shelf in [Shelf::Streaming, Shelf::Local] {
            if !self.session.read(cx).shelf_in_use(shelf) {
                continue;
            }
            let held = library.state(shelf);
            let outline = library.outline(shelf);
            for playlist in held.playlists() {
                let filed = outline.is_filed(&playlist.id);
                (&playlist.id, &playlist.name, &playlist.cover, filed).hash(&mut hasher);
            }
            outline.top().hash(&mut hasher);
            for folder in outline.folders() {
                (&folder.id, &folder.name, library.folder_cover(&folder.id)).hash(&mut hasher);
            }
            for album in held.albums() {
                (&album.id, &album.name, &album.cover_large, &album.cover).hash(&mut hasher);
            }
            for artist in held.artists() {
                (&artist.id, &artist.name, &artist.cover).hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    /// Drops both laid-out lists so the next read rebuilds them.
    fn forget(&mut self) {
        self.laid.take();
        self.rest.take();
    }

    /// Forgets the laid-out lists and tells the observers.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.forget();
        cx.notify();
    }

    fn gather_library(&self, cx: &App) -> Vec<Pin> {
        let pinned = self.dragged(cx);
        let mut rest = self.shelved(false, cx);
        rest.retain(|pin| !pinned.iter().any(|held| held.same(pin)));
        self.lay_out(&mut rest, cx);
        rest
    }

    /// Every album, artist, folder and playlist the shelves in use list, named and pictured as
    /// the library has them now, in shelf order. Without `filed` only top-level folders and the
    /// playlists outside a folder are listed, which keeps the sidebar short.
    fn shelved(&self, filed: bool, cx: &App) -> Vec<Pin> {
        let library = self.library.read(cx);
        let mut shelved = Vec::new();
        for shelf in [Shelf::Streaming, Shelf::Local] {
            if !self.session.read(cx).shelf_in_use(shelf) {
                continue;
            }
            let held = library.state(shelf);
            let outline = library.outline(shelf);
            let folders = match filed {
                true => outline.folders(),
                false => outline
                    .top()
                    .iter()
                    .filter_map(|id| outline.folder(id))
                    .collect(),
            };
            shelved.extend(folders.into_iter().map(|folder| {
                Pin::new(PinKind::Folder, folder.id.to_string(), &folder.name)
                    .cover(library.folder_cover(&folder.id))
            }));
            shelved.extend(
                held.playlists()
                    .iter()
                    .filter(|playlist| filed || !outline.is_filed(&playlist.id))
                    .map(|playlist| {
                        Pin::new(PinKind::Playlist, playlist.id.to_string(), &playlist.name)
                            .cover(playlist.cover.clone())
                    }),
            );
            shelved.extend(held.albums().iter().map(|album| {
                Pin::new(PinKind::Album, album.id.to_string(), &album.name)
                    .cover(album.cover_large.clone().or_else(|| album.cover.clone()))
            }));
            shelved.extend(held.artists().iter().map(|artist| {
                Pin::new(PinKind::Artist, artist.id.to_string(), &artist.name)
                    .cover(artist.cover.clone())
            }));
        }
        shelved
    }

    /// The pins in the order they are stored in, whatever the current sort shows.
    fn dragged(&self, cx: &App) -> Vec<Pin> {
        let slugs = self.slugs(cx);
        self.settings.read(cx).pinned(&slugs)
    }

    /// The slugs whose pins are shown: the accounts in use and the radio stations.
    fn slugs(&self, cx: &App) -> Vec<&'static str> {
        let mut slugs = self.session.read(cx).active_slugs();
        slugs.push(STATIONS);
        slugs
    }

    /// The slug `pin` is kept under, or `None` when no account in use holds it.
    pub fn slug_of(&self, pin: &Pin, cx: &App) -> Option<&'static str> {
        let session = self.session.read(cx);
        match pin.kind {
            PinKind::Radio => Some(STATIONS),
            PinKind::Song => session.track_slug(&pinned_track(pin)),
            PinKind::Liked => session.streaming_slug(),
            PinKind::Playlist
            | PinKind::Folder
            | PinKind::Album
            | PinKind::Artist
            | PinKind::Station => session.slug_for(&pinned_item(pin)),
        }
    }

    /// The automatic order in effect, or `None` for the order the user dragged.
    pub fn sort(&self, cx: &App) -> Option<PinSort> {
        self.settings.read(cx).sidebar_pin_sort()
    }

    pub fn reversed(&self, cx: &App) -> bool {
        self.settings.read(cx).sidebar_pin_reversed()
    }

    pub fn sorted(&self, cx: &App) -> bool {
        self.sort(cx).is_some()
    }

    /// Applies the automatic order, if there is one. Without one the list keeps the order it
    /// arrived in, which for the pins is the one the user dragged.
    fn lay_out(&self, pins: &mut [Pin], cx: &App) {
        match self.sort(cx) {
            Some(PinSort::Alphabetical) => pins.sort_by_cached_key(|pin| pin.title.to_lowercase()),
            Some(PinSort::Kind) => {
                pins.sort_by_cached_key(|pin| (rank(pin.kind), pin.title.to_lowercase()))
            }
            None => return,
        }
        if self.reversed(cx) {
            pins.reverse();
        }
    }

    /// Steps one order along: off, then down, then off again. Picking another order starts it
    /// from the top.
    pub fn choose(&mut self, sort: PinSort, cx: &mut Context<Self>) {
        let next = match (self.sort(cx) == Some(sort), self.reversed(cx)) {
            (true, false) => Some((sort, true)),
            (true, true) => None,
            (false, _) => Some((sort, false)),
        };
        let (sort, reversed) = match next {
            Some((sort, reversed)) => (Some(sort), reversed),
            None => (None, false),
        };
        self.settings.update(cx, |settings, cx| {
            settings.set_sidebar_pin_sort(sort, reversed, cx)
        });
        self.changed(cx);
    }

    pub fn holds(&self, pin: &Pin, cx: &App) -> bool {
        self.dragged(cx).iter().any(|held| held.same(pin))
    }

    pub fn toggle(&mut self, pin: Pin, cx: &mut Context<Self>) {
        match self.holds(&pin, cx) {
            true => self.unpin(pin, cx),
            false => self.place(pin, None, cx),
        }
    }

    /// Pins at `gap`, a slot counted among the pins already shown, or moves an existing pin there.
    /// `None` appends, and never moves a pin that is already in the list.
    pub fn place(&mut self, pin: Pin, gap: Option<usize>, cx: &mut Context<Self>) {
        let Some(slug) = self.slug_of(&pin, cx) else {
            return;
        };
        let pin = listed_station(pin, cx);
        let known = self.holds(&pin, cx);
        match gap {
            Some(_) => self.settle(cx),
            None if known => return,
            None => {}
        }
        let slugs = self.slugs(cx);
        self.settings.update(cx, |settings, cx| {
            settings.pin(slug, pin.clone(), gap, &slugs, cx)
        });
        if !known {
            self.tell(&pin, true, cx);
        }
        self.changed(cx);
    }

    /// Unpins and reports it in a toast whose Undo pins it back into the same slot.
    pub fn unpin(&mut self, pin: Pin, cx: &mut Context<Self>) {
        let Some(slug) = self.slug_of(&pin, cx) else {
            return;
        };
        let parted = self.part(slug, &pin, cx);
        self.settings
            .update(cx, |settings, cx| settings.unpin(slug, &pin, cx));
        self.tell(&pin, false, cx);
        self.changed(cx);

        let Some(parted) = parted else {
            return;
        };
        let pins = cx.weak_entity();
        let back = parted.clone();
        let toast = Toast::new(Outcome::Done, "toast-unpinned")
            .name(parted.pin.label())
            .target(target(&parted.pin))
            .undo(move |cx| {
                pins.update(cx, |this, cx| this.restore(back.clone(), cx))
                    .ok();
            });
        self.unpinned = Some((Toasts::post(toast, cx), parted.pin));
    }

    /// The stored pin matching `pin` with the slot it holds, or `None` when it is not pinned.
    fn part(&self, slug: &'static str, pin: &Pin, cx: &App) -> Option<Parted> {
        let dragged = self.dragged(cx);
        let gap = dragged.iter().position(|held| held.same(pin))?;
        Some(Parted {
            slug,
            pin: dragged[gap].clone(),
            gap,
        })
    }

    /// Carries the pin of the station `was`, an id, over to the station as it is `now`, in the
    /// same slot, or takes it down when `now` is `None`. Nothing happens when it is not pinned.
    pub fn restation(&mut self, was: &str, now: Option<&Track>, cx: &mut Context<Self>) {
        let old = Pin::new(PinKind::Radio, was, "");
        let Some(parted) = self.part(STATIONS, &old, cx) else {
            return;
        };
        let now = now.and_then(station_pin);
        let slugs = self.slugs(cx);
        self.settings.update(cx, |settings, cx| {
            settings.unpin(STATIONS, &old, cx);
            if let Some(now) = now {
                settings.pin(STATIONS, now, Some(parted.gap), &slugs, cx);
            }
        });
        self.changed(cx);
    }

    /// Pins a parted pin back into its slot, as an Undo does. Nothing happens when it is pinned
    /// already or its provider is no longer the live one.
    fn restore(&mut self, parted: Parted, cx: &mut Context<Self>) {
        let Parted { slug, pin, gap } = parted;
        if self.holds(&pin, cx) {
            return;
        }
        let slugs = self.slugs(cx);
        if self.slug_of(&pin, cx) != Some(slug) || !slugs.contains(&slug) {
            return;
        }
        self.settings.update(cx, |settings, cx| {
            settings.pin(slug, pin.clone(), Some(gap), &slugs, cx)
        });
        self.tell(&pin, true, cx);
        self.changed(cx);
    }

    /// Mirrors a change into the provider's own pins. Nothing happens for a provider that keeps
    /// none, or for an item it does not carry in its library.
    fn tell(&mut self, pin: &Pin, pinned: bool, cx: &mut Context<Self>) {
        let Some((kind, id)) = self.remote(pin, cx) else {
            return;
        };
        let mine = cx.entity();
        let pin = pin.clone();
        self.library.update(cx, |library, cx| {
            library.set_pinned(
                kind,
                id,
                pinned,
                move |kept, cx| {
                    if kept {
                        return;
                    }
                    mine.update(cx, |this, cx| this.revert(pin, pinned, cx));
                },
                cx,
            );
        });
    }

    /// Freezes the list the way it reads on screen and goes back to the dragged order, so a slot
    /// the user aimed at means the same thing in the store as it did on screen.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if !self.sorted(cx) {
            return;
        }
        let shown = self.entries(cx);
        let slugs = self.slugs(cx);
        self.settings.update(cx, |settings, cx| {
            settings.rearrange(&shown, &slugs, cx);
            settings.set_sidebar_pin_sort(None, false, cx);
        });
        self.forget();
    }

    /// Puts the local list back after the provider refused the change, and takes down the
    /// toast that reported an unpin the provider turned away.
    fn revert(&mut self, pin: Pin, attempted: bool, cx: &mut Context<Self>) {
        let Some(slug) = self.slug_of(&pin, cx) else {
            return;
        };
        if !attempted && let Some((toast, unpinned)) = self.unpinned.take() {
            match unpinned.same(&pin) {
                true => Toasts::close(toast, cx),
                false => self.unpinned = Some((toast, unpinned)),
            }
        }
        let slugs = self.slugs(cx);
        self.settings.update(cx, |settings, cx| match attempted {
            true => settings.unpin(slug, &pin, cx),
            false => settings.pin(slug, pin, None, &slugs, cx),
        });
        self.changed(cx);
    }

    /// The kind and id the provider pins `pin` under, when the provider keeps pins itself. A
    /// listed item keeps what it was listed with. A provider that keeps no pins, as YouTube
    /// does, answers `None`, and so does a pin of the music folder, so the pin stays a local one
    /// rather than failing on a call the provider cannot make.
    fn remote(&self, pin: &Pin, cx: &App) -> Option<(PinTargetKind, ItemId)> {
        let session = self.session.read(cx);
        let pins = session
            .features_of(Shelf::Streaming)
            .get::<dyn ProviderPins>()?;
        let kind = target_kind(pin.kind)?;
        let id = match kind {
            PinTargetKind::LikedSongs => ItemId::default(),
            _ => pinned_item(pin),
        };
        if id.is_local() {
            return None;
        }
        let listed = self
            .library
            .read(cx)
            .pin_targets()?
            .iter()
            .find(|item| pin_of(item).is_some_and(|listed| listed.same(pin)))
            .map(|item| (item.kind, item.id.clone()));
        listed.or_else(|| pins.pins(kind, id.as_str()).then_some((kind, id)))
    }

    /// Follows the provider's own pins: one it pinned elsewhere joins the local list, one it
    /// dropped elsewhere leaves it. Only a change since the last look counts, so a local pin the
    /// provider never held stays put, and the first look after signing in imports what is there.
    /// A dropped pin is found in `mirrored`, since a provider may stop listing it altogether.
    fn absorb(&mut self, cx: &mut Context<Self>) {
        if self.library.read(cx).pin_pending() {
            return;
        }
        let Some(items) = self.library.read(cx).pin_targets() else {
            self.mirrored.clear();
            return;
        };
        let now: Vec<((PinTargetKind, ItemId), Pin)> = items
            .iter()
            .filter(|item| item.pinned)
            .filter_map(|item| Some(((item.kind, item.id.clone()), pin_of(item)?)))
            .collect();
        if now.len() == self.mirrored.len()
            && now.iter().all(|(key, _)| self.mirrored.contains_key(key))
        {
            return;
        }
        let slugs = self.slugs(cx);
        let session = self.session.read(cx);
        let held = self.settings.read(cx).pinned(&slugs);
        let known = |pin: &Pin| held.iter().any(|known| known.same(pin));
        let arrived: Vec<_> = now
            .iter()
            .filter(|(key, pin)| !self.mirrored.contains_key(key) && !known(pin))
            .filter_map(|((_, id), pin)| Some((session.slug_for(id)?, pin.clone())))
            .collect();
        let left: Vec<_> = self
            .mirrored
            .iter()
            .filter(|(key, pin)| !now.iter().any(|(held, _)| held == *key) && known(pin))
            .filter_map(|((_, id), pin)| Some((session.slug_for(id)?, pin.clone())))
            .collect();
        self.mirrored = now.into_iter().collect();
        if arrived.is_empty() && left.is_empty() {
            return;
        }
        self.settings.update(cx, |settings, cx| {
            for (slug, pin) in left {
                settings.unpin(slug, &pin, cx);
            }
            for (slug, pin) in arrived {
                settings.pin(slug, pin, None, &slugs, cx);
            }
        });
        self.changed(cx);
    }
}

/// A station's pin named and pictured as the station list has it, or as it played before any
/// song was laid over it, since a pin taken from the player carries the song the station played
/// then. Any other pin comes back as it was.
fn listed_station(pin: Pin, cx: &App) -> Pin {
    if pin.kind != PinKind::Radio {
        return pin;
    }
    let sonora = crate::Sonora::global(cx);
    let id = pinned_track(&pin);
    let track = Track {
        id: Some(id.clone()),
        ..Track::default()
    };
    let listed = sonora
        .radio_stations
        .read(cx)
        .of(&track)
        .map(|listed| listed.station.track());
    listed
        .or_else(|| sonora.playback.read(cx).bare_station(&id))
        .and_then(|station| station_pin(&station))
        .map(|bare| bare.origin(pin.origin.clone()))
        .unwrap_or(pin)
}

/// The pin of a radio station's track, or `None` for any other track.
pub fn station_pin(track: &Track) -> Option<Pin> {
    let id = track.id.as_ref().filter(|id| id.is_station())?.to_string();
    Some(
        Pin::new(PinKind::Radio, id, track.name.clone())
            .cover(track.cover.as_deref().map(str::to_owned)),
    )
}

/// Brings a stored pin's title and cover up to date with the library row it stands for, so a
/// cover changed since it was pinned shows. A pin the library does not list, such as a station
/// or a row not loaded yet, keeps what was stored. So does a row with no title, or with no cover
/// unless it is a local playlist or a folder, since a streaming playlist has none until its
/// mosaic is drawn while the other two with nothing pictured inside truly have none.
fn refresh(pin: &mut Pin, shelved: &[Pin]) {
    let Some(live) = shelved.iter().find(|live| live.same(pin)) else {
        return;
    };
    if !live.title.is_empty() {
        pin.title.clone_from(&live.title);
    }
    let local_playlist = pin.kind == PinKind::Playlist && pinned_item(pin).is_local();
    if live.cover.is_some() || local_playlist || pin.kind == PinKind::Folder {
        pin.cover.clone_from(&live.cover);
    }
}

/// The page a pin's toast links its name to.
fn target(pin: &Pin) -> Option<Target> {
    let id = pin.id.clone().into();
    Some(match pin.kind {
        PinKind::Liked | PinKind::Radio | PinKind::Station | PinKind::Folder => return None,
        PinKind::Playlist => Target::Playlist(id),
        PinKind::Album => Target::Album(id),
        PinKind::Artist => Target::Artist(id),
        PinKind::Song => Target::Song(id),
    })
}

fn rank(kind: PinKind) -> u8 {
    match kind {
        PinKind::Liked => 0,
        PinKind::Folder => 1,
        PinKind::Playlist => 2,
        PinKind::Album => 3,
        PinKind::Artist => 4,
        PinKind::Song => 5,
        PinKind::Station => 6,
        PinKind::Radio => 7,
    }
}

/// The pin a provider's pin target stands for, or `None` for a row Sonora cannot open on its own,
/// such as a folder or a podcast.
fn pin_of(item: &PinTarget) -> Option<Pin> {
    let kind = match item.kind {
        PinTargetKind::LikedSongs => return Some(Pin::liked().cover(item.cover.clone())),
        PinTargetKind::Playlist => PinKind::Playlist,
        PinTargetKind::Album => PinKind::Album,
        PinTargetKind::Artist => PinKind::Artist,
        _ => return None,
    };
    Some(Pin::new(kind, item.id.to_string(), item.name.clone()).cover(item.cover.clone()))
}

/// The album, artist, playlist or provider's station a stored pin stands for. The settings keep a pin's id as text,
/// so this and [`pinned_track`] are where that text is read back.
pub fn pinned_item(pin: &Pin) -> ItemId {
    ItemId::read(pin.id.as_str())
}

/// The song or station a stored pin stands for.
pub fn pinned_track(pin: &Pin) -> TrackId {
    TrackId::from(pin.id.as_str())
}

/// The provider's kind for a pin, or `None` for a song, a station or a folder, which no
/// provider pins. Apple keeps no stations in the library its pins come from.
fn target_kind(kind: PinKind) -> Option<PinTargetKind> {
    match kind {
        PinKind::Playlist => Some(PinTargetKind::Playlist),
        PinKind::Album => Some(PinTargetKind::Album),
        PinKind::Artist => Some(PinTargetKind::Artist),
        PinKind::Liked => Some(PinTargetKind::LikedSongs),
        PinKind::Song | PinKind::Radio | PinKind::Station | PinKind::Folder => None,
    }
}

#[cfg(test)]
mod tests {
    use super::pin_of;
    use music::{ItemId, PinTarget, PinTargetKind};
    use ui::PinKind;

    fn item(id: &str, kind: PinTargetKind) -> PinTarget {
        PinTarget {
            id: ItemId::provider(id),
            name: "name".into(),
            subtitle: "subtitle".into(),
            cover: None,
            kind,
            pinned: false,
        }
    }

    #[test]
    fn a_library_row_keeps_its_id() {
        let pin = pin_of(&item("4aB", PinTargetKind::Album)).unwrap();
        assert_eq!(pin.kind, PinKind::Album);
        assert_eq!(pin.id, "4aB");
        assert!(pin_of(&item("4aB", PinTargetKind::Show)).is_none());
    }
}
