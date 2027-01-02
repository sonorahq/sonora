use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{Context, Pixels, Point, Render, SharedString, Window};
use serde::{Deserialize, Serialize};

use crate::drag::Ghost;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PinKind {
    Album,
    Artist,
    Playlist,
    /// A folder of playlists. It opens, and nothing plays it.
    Folder,
    Song,
    /// The listener's liked songs, which open the account's favorites in the library.
    Liked,
    /// A radio station, which has no page and tunes in when opened. Saved pins name it by its
    /// old name.
    #[serde(rename = "station")]
    Radio,
    /// A station of the streaming provider's own. It has no page either, and plays when opened.
    #[serde(rename = "provider-station")]
    Station,
}

impl PinKind {
    pub fn round(self) -> bool {
        matches!(self, Self::Artist)
    }

    /// The glyph that stands for the kind wherever it has no cover of its own: a pin's
    /// fallback, a library page's hero and empty state, the sidebar's menus.
    pub const fn icon(self) -> &'static str {
        match self {
            Self::Album => "icons/disc-3.svg",
            Self::Artist => "icons/guitar.svg",
            Self::Playlist => "icons/list-music.svg",
            Self::Folder => "icons/folder.svg",
            Self::Song => "icons/music.svg",
            Self::Liked => "icons/heart-filled.svg",
            Self::Radio | Self::Station => "icons/radio.svg",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Album => "kind-album",
            Self::Artist => "kind-artist",
            Self::Playlist => "kind-playlist",
            Self::Folder => "kind-folder",
            Self::Song => "kind-song",
            Self::Liked => "kind-playlist",
            Self::Radio => "kind-station",
            Self::Station => "kind-provider-station",
        }
    }
}

/// Where a dragged row was picked up, as the crate that started the drag names it. ui carries it
/// along and never looks inside, so that crate reads back the very value it put in.
#[derive(Clone)]
pub struct DragOrigin(Arc<dyn Any + Send + Sync>);

impl DragOrigin {
    pub fn new(origin: impl Any + Send + Sync) -> Self {
        Self(Arc::new(origin))
    }

    /// The value put in, when it is a `T`.
    pub fn get<T: Any>(&self) -> Option<&T> {
        self.0.downcast_ref()
    }
}

/// Two origins are the same when they are one value handed around, since ui cannot compare what
/// it never looks inside.
impl PartialEq for DragOrigin {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for DragOrigin {}

impl fmt::Debug for DragOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DragOrigin")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub kind: PinKind,
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    /// Where a dragged row was picked up, which ui never reads. Never stored.
    #[serde(skip)]
    pub origin: Option<DragOrigin>,
}

impl Pin {
    /// The id every liked songs pin carries.
    pub const LIKED_ID: &str = "liked";

    pub fn new(kind: PinKind, id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            kind,
            id: id.into(),
            title: title.into(),
            cover: None,
            origin: None,
        }
    }

    /// The pin of the liked songs. Every provider shares the id, and the slug each pin is
    /// stored under keeps them apart.
    pub fn liked() -> Self {
        Self::new(
            PinKind::Liked,
            Self::LIKED_ID,
            i18n::lookup("library-liked-songs", None).to_string(),
        )
    }

    pub fn cover(mut self, cover: Option<String>) -> Self {
        self.cover = cover;
        self
    }

    pub fn origin(mut self, origin: Option<DragOrigin>) -> Self {
        self.origin = origin;
        self
    }

    pub fn same(&self, other: &Self) -> bool {
        self.kind == other.kind && self.id == other.id
    }

    /// The name to show. The liked songs are named in the current language rather than by the
    /// title stored when they were pinned.
    pub fn label(&self) -> SharedString {
        match self.kind {
            PinKind::Liked => i18n::lookup("library-liked-songs", None),
            _ => SharedString::from(self.title.clone()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub list: &'static str,
    pub index: usize,
    pub revision: u64,
}

impl Spot {
    pub fn new(list: &'static str, index: usize) -> Self {
        Self {
            list,
            index,
            revision: 0,
        }
    }

    pub fn revision(mut self, revision: u64) -> Self {
        self.revision = revision;
        self
    }
}

#[derive(Clone)]
pub struct DraggedPin {
    pub pin: Pin,
    from: Option<Spot>,
    position: Point<Pixels>,
    /// The selection a table drag picked up along with the pin, in table order and the pin among
    /// them. It is `None` for a pin dragged on its own. Every copy of one drag shares it.
    group: Rc<RefCell<Option<Rc<[Pin]>>>>,
    /// Whether the row's own list lets go of it on a drop here. Every copy of one drag shares it.
    discard: Rc<Cell<bool>>,
    /// Whether the pointer is over a place that takes the pin. Every copy of one drag shares it.
    taken: Rc<Cell<bool>>,
    /// Whether a drop here moves the selection within the list it left. Every copy of one drag
    /// shares it.
    moving: Rc<Cell<bool>>,
}

impl DraggedPin {
    pub(crate) fn new(pin: Pin, from: Option<Spot>) -> Self {
        Self {
            pin,
            from,
            position: Point::default(),
            group: Rc::default(),
            discard: Rc::default(),
            taken: Rc::default(),
            moving: Rc::default(),
        }
    }

    /// Sets the selection this drag carries as it starts. A row keeps one payload across
    /// drags, so every drag sets it again. Only songs travel together, since playlists and the
    /// queue are the only places that take a selection, so anything else goes alone.
    pub(crate) fn carry(&self, pins: impl Into<Rc<[Pin]>>) {
        let pins = pins.into();
        let songs = pins.len() > 1 && pins.iter().all(|pin| pin.kind == PinKind::Song);
        *self.group.borrow_mut() = songs.then_some(pins);
        self.moving.set(false);
    }

    /// Whether the drag carries a selection of several pins rather than the pin alone.
    pub fn is_group(&self) -> bool {
        self.group.borrow().is_some()
    }

    /// Every pin the drag carries, in the order of the list it left.
    pub fn pins(&self) -> Rc<[Pin]> {
        self.group
            .borrow()
            .clone()
            .unwrap_or_else(|| Rc::from([self.pin.clone()]))
    }

    /// Where the pin sits in `list`, when it was dragged from there. A selection answers with
    /// the spot of the row it was pressed on, so a list that moves rows can move the whole
    /// selection from it.
    pub fn spot(&self, list: &str) -> Option<Spot> {
        self.from.filter(|spot| spot.list == list)
    }

    /// Marks whether dropping here would discard the row, unless a place that takes the pin
    /// lies under the pointer.
    pub fn mark_discard(&self, discard: bool) {
        self.discard.set(discard);
    }

    /// Marks whether the pointer is over a place that takes the pin, which keeps the row in its
    /// list. Each listener writes only its own mark, so the order they run in does not matter.
    pub fn mark_taken(&self, taken: bool) {
        self.taken.set(taken);
    }

    /// Marks whether a drop at the pointer moves the selection within the list it left. Only
    /// that list writes it.
    pub fn mark_moving(&self, moving: bool) {
        self.moving.set(moving);
    }

    /// Whether letting go now discards the row from its list.
    pub fn discards(&self) -> bool {
        self.discard.get() && !self.taken.get()
    }

    pub(crate) fn at(mut self, position: Point<Pixels>) -> Self {
        self.position = position;
        self
    }
}

impl Render for DraggedPin {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let more = self.group.borrow().as_ref().map(|pins| pins.len() - 1);
        // A selection moves within the list it left and is copied anywhere else.
        let badge = match (self.discards(), more) {
            (true, _) => Some("icons/trash-2.svg"),
            (false, Some(_)) if self.moving.get() => Some("icons/arrow-right-left.svg"),
            (false, Some(_)) => Some("icons/copy.svg"),
            (false, None) => self
                .pin
                .origin
                .as_ref()
                .map(|_| match window.modifiers().shift {
                    true => "icons/arrow-right-left.svg",
                    false => "icons/copy.svg",
                }),
        };

        Ghost::new(self.position, self.pin.label())
            .when_some(more, |ghost, more| {
                ghost.more(i18n::t!("common-more-count", count = more))
            })
            .art(self.pin.cover.clone())
            .fallback(self.pin.kind.icon())
            .when(self.pin.kind.round(), Ghost::circle)
            .when_some(badge, Ghost::badge)
    }
}

pub trait Pinnable: Sized {
    fn pin(self, pin: Pin) -> Self;
    fn pin_from(self, pin: Pin, spot: Spot) -> Self;
    /// Like `pin_from`, but the drag carries `group`, the selection the pressed row belongs to,
    /// so a list that takes the drop moves all of it.
    fn pin_from_selection(self, pin: Pin, spot: Spot, group: Rc<[Pin]>) -> Self;
    /// Like `pin`, but the drag carries `group`, the selection the pressed row belongs to, from
    /// a list that copies rather than moves it.
    fn pin_selection(self, pin: Pin, group: Rc<[Pin]>) -> Self;
}

impl<T: StatefulInteractiveElement> Pinnable for T {
    fn pin(self, pin: Pin) -> Self {
        haul(self, DraggedPin::new(pin, None))
    }

    fn pin_from(self, pin: Pin, spot: Spot) -> Self {
        haul(self, DraggedPin::new(pin, Some(spot)))
    }

    fn pin_from_selection(self, pin: Pin, spot: Spot, group: Rc<[Pin]>) -> Self {
        let dragged = DraggedPin::new(pin, Some(spot));
        dragged.carry(group);
        haul(self, dragged)
    }

    fn pin_selection(self, pin: Pin, group: Rc<[Pin]>) -> Self {
        let dragged = DraggedPin::new(pin, None);
        dragged.carry(group);
        haul(self, dragged)
    }
}

fn haul<T: StatefulInteractiveElement>(element: T, dragged: DraggedPin) -> T {
    element.on_drag(dragged, |dragged, position, _, cx| {
        cx.new(|_| dragged.clone().at(position))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_songs_travel_together() {
        let song = |id: &str| Pin::new(PinKind::Song, id, id);
        let dragged = DraggedPin::new(song("a"), None);
        dragged.carry(vec![song("a"), song("b")]);
        assert_eq!(dragged.pins().len(), 2);

        let album = |id: &str| Pin::new(PinKind::Album, id, id);
        let dragged = DraggedPin::new(album("a"), None);
        dragged.carry(vec![album("a"), album("b")]);
        assert!(
            !dragged.is_group(),
            "an album selection drags the pressed album alone"
        );
        assert_eq!(dragged.pins().len(), 1);
    }

    #[test]
    fn saved_radio_pins_keep_their_kind() {
        let kind = |text: &str| serde_json::from_str::<PinKind>(text).unwrap();
        assert_eq!(kind(r#""station""#), PinKind::Radio);
        assert_eq!(kind(r#""provider-station""#), PinKind::Station);
    }
}
