use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{Context, Pixels, Point, Render, SharedString, Window};
use serde::{Deserialize, Serialize};

use crate::drag::Ghost;

/// The id every liked songs pin carries.
const LIKED_ID: &str = "liked";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PinKind {
    Album,
    Artist,
    Playlist,
    /// A folder of playlists. It opens, and nothing plays it.
    Folder,
    Song,
    /// The listener's liked songs, which open the library's Songs page.
    Liked,
    /// A radio station, which has no page and tunes in when opened.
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
            Self::Station => "icons/radio.svg",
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
            Self::Station => "kind-station",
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
            LIKED_ID,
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

/// How a row drag handles its selection.
#[derive(Debug, Default)]
pub enum DragSelection {
    /// Carry only the pressed row, including when the source opts out of grouping.
    #[default]
    Single,
    /// Carry every selected row in table order.
    Group(Rc<[Pin]>),
    /// The selection belongs to a grouping scope but cannot be dragged as a whole.
    Ineligible,
}

/// The pin drag and the selection shared by GPUI's payload and its preview.
#[derive(Clone)]
pub struct DraggedPin {
    pub pin: Pin,
    from: Option<Spot>,
    position: Point<Pixels>,
    selection: Rc<RefCell<DragSelection>>,
    /// Whether the row's own list lets go of it on a drop here. Every copy of one drag shares it.
    discard: Rc<Cell<bool>>,
    /// Whether the pointer is over a place that takes the pin. Every copy of one drag shares it.
    taken: Rc<Cell<bool>>,
}

impl DraggedPin {
    pub(crate) fn new(pin: Pin, from: Option<Spot>) -> Self {
        Self {
            pin,
            from,
            position: Point::default(),
            selection: Rc::default(),
            discard: Rc::default(),
            taken: Rc::default(),
        }
    }

    /// Replaces the cached payload's selection at the start of each row gesture.
    pub(crate) fn begin(&self, selection: DragSelection) {
        *self.selection.borrow_mut() = selection;
    }

    /// Whether a target may handle this as an independent pin.
    pub fn is_single(&self) -> bool {
        matches!(*self.selection.borrow(), DragSelection::Single)
    }

    /// The complete ordered group, if all selected rows could be dragged together.
    pub fn group(&self) -> Option<Rc<[Pin]>> {
        match &*self.selection.borrow() {
            DragSelection::Group(pins) => Some(pins.clone()),
            _ => None,
        }
    }

    pub fn spot(&self, list: &str) -> Option<Spot> {
        self.from
            .filter(|spot| self.is_single() && spot.list == list)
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

    /// Whether letting go now discards the row from its list.
    pub fn discards(&self) -> bool {
        self.discard.get() && !self.taken.get()
    }

    pub(crate) fn at(mut self, position: Point<Pixels>) -> Self {
        self.position = position;
        self
    }

    /// The drag chip's label, additional-item count, artwork visibility, and operation badge.
    fn preview(
        &self,
        shift: bool,
    ) -> (
        SharedString,
        Option<SharedString>,
        bool,
        Option<&'static str>,
    ) {
        if matches!(*self.selection.borrow(), DragSelection::Ineligible) {
            return (i18n::t!("common-drag-ineligible"), None, false, None);
        }

        let group = self.group();
        let badge = match (self.is_single(), group.is_some(), self.discards()) {
            (_, true, _) => Some("icons/copy.svg"),
            (true, _, true) => Some("icons/trash-2.svg"),
            (true, _, false) => self.pin.origin.as_ref().map(|_| match shift {
                true => "icons/arrow-right-left.svg",
                false => "icons/copy.svg",
            }),
            _ => None,
        };
        let more = group.map(|pins| i18n::t!("common-more-count", count = pins.len() - 1));

        (self.pin.label(), more, true, badge)
    }
}

impl Render for DraggedPin {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (label, more, art, badge) = self.preview(window.modifiers().shift);
        Ghost::new(self.position, label)
            .when_some(more, Ghost::more_count)
            .when(art, |ghost| {
                ghost
                    .art(self.pin.cover.clone())
                    .fallback(self.pin.kind.icon())
                    .when(self.pin.kind.round(), Ghost::circle)
            })
            .when_some(badge, Ghost::badge)
    }
}

pub trait Pinnable: Sized {
    fn pin(self, pin: Pin) -> Self;
    fn pin_from(self, pin: Pin, spot: Spot) -> Self;
}

impl<T: StatefulInteractiveElement> Pinnable for T {
    fn pin(self, pin: Pin) -> Self {
        haul(self, DraggedPin::new(pin, None))
    }

    fn pin_from(self, pin: Pin, spot: Spot) -> Self {
        haul(self, DraggedPin::new(pin, Some(spot)))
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
    fn group_drag_preview_keeps_count_out_of_truncated_label() {
        let title = "A very long track title ".repeat(12);
        let pin = Pin::new(PinKind::Song, "song", title.clone());
        let dragged = DraggedPin::new(pin.clone(), None);
        dragged.begin(DragSelection::Group(Rc::from([
            pin,
            Pin::new(PinKind::Song, "other", "Other track"),
        ])));

        let (label, more, _, _) = dragged.preview(false);
        assert_eq!(
            label.as_ref(),
            title.as_str(),
            "only the title can truncate"
        );
        assert_eq!(more, Some(i18n::t!("common-more-count", count = 1)));
    }

    #[test]
    fn ineligible_drag_preview_is_label_only() {
        let pin = Pin::new(PinKind::Song, "song", "Pressed row")
            .cover(Some("cover".into()))
            .origin(Some(DragOrigin::new(())));
        let dragged = DraggedPin::new(pin, None);
        dragged.begin(DragSelection::Ineligible);
        dragged.mark_discard(true);

        let (label, more, art, badge) = dragged.preview(true);
        assert_eq!(label.as_ref(), "Can’t drag selection");
        assert_eq!(more, None);
        assert!(!art);
        assert_eq!(badge, None);
    }
}
