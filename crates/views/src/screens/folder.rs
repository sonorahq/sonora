use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, Pixels, Render, ScrollHandle, SharedString, Window};
use gpui::{div, px};
use i18n::t;
use music::{ItemId, Playlist};
use router::{Destination, navigate};
use state::{Filed, Folder, FolderShuffle, Library, Playback, Shelf};
use ui::{ActiveTheme as _, Button, PinKind, Scrollbar, Scroller, Vacancy};

use crate::chrome::Chrome;
use crate::shared::album_grid::CardGrid;
use crate::shared::cards;
use crate::shared::cells;
use crate::shared::hero::{HeroMetaStrip, PageHero};
use crate::shared::shelved::routed;

/// How far a width has to move before the grid is packed again.
const STEADY: Pixels = px(0.5);

/// One folder of playlists: the folders and playlists directly inside it as cards, and a
/// Shuffle over everything below it. The folder comes from the library's outline, so the page
/// loads nothing of its own until Shuffle is pressed.
pub(crate) struct FolderView {
    library: Entity<Library>,
    playback: Entity<Playback>,
    shuffle: Entity<FolderShuffle>,
    scrollbar: Entity<Scrollbar>,
    id: Option<ItemId>,
    width: Pixels,
}

impl FolderView {
    pub(crate) fn new(
        library: Entity<Library>,
        playback: Entity<Playback>,
        shuffle: Entity<FolderShuffle>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        cx.observe(&shuffle, |_, _, cx| cx.notify()).detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let id = cx.entity_id();

        Self {
            library,
            playback,
            shuffle,
            scrollbar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id)),
            id: None,
            width: Pixels::ZERO,
        }
    }

    /// Shows the folder `id`, the text form its route carries, from the top.
    pub(crate) fn open(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = routed(id);
        if self.id.as_ref() == Some(&id) {
            return;
        }
        self.id = Some(id);
        self.scrollbar
            .read(cx)
            .scroll()
            .set_offset(gpui::Point::default());
        cx.notify();
    }

    fn folder<'a>(&self, cx: &'a App) -> Option<&'a Folder> {
        let id = self.id.as_ref()?;
        self.library.read(cx).outline(Shelf::of(id)).folder(id)
    }

    fn header(&self, folder: &Folder, cx: &App) -> AnyElement {
        let library = self.library.read(cx);
        let outline = library.outline(Shelf::of(&folder.id));
        let path = outline.path(&folder.id);
        let inside: Vec<ItemId> = outline
            .playlists_in(&folder.id)
            .into_iter()
            .filter(|id| library.playlist(id).is_some())
            .cloned()
            .collect();

        let mut strip = HeroMetaStrip::new();
        if let [above @ .., _] = path.as_slice()
            && !above.is_empty()
        {
            strip = strip.item(trail(above, cx));
        }
        let pin = cards::folder_pin(folder, cx);

        PageHero::new("folder-hero", folder.name.clone())
            .cover(pin.cover.clone())
            .fallback(PinKind::Folder.icon())
            .glyph(PinKind::Folder.icon())
            .eyebrow(t!("kind-folder"))
            .pin(Some(pin))
            .meta(strip.text(cards::holding(folder)))
            .actions(self.shuffle_button(Shelf::of(&folder.id), inside, cx))
            .into_any_element()
    }

    /// Reads every playlist below the folder and shuffles them together. The button waits while
    /// the read runs.
    fn shuffle_button(&self, shelf: Shelf, inside: Vec<ItemId>, cx: &App) -> AnyElement {
        let gathering = self.shuffle.read(cx).gathering();
        let shuffle = self.shuffle.clone();

        div()
            .flex()
            .child(
                Button::new("folder-shuffle")
                    .label(t!("player-shuffle"))
                    .icon("icons/shuffle.svg")
                    .primary()
                    .disabled(gathering || inside.is_empty())
                    .on_click(move |_, _, cx| {
                        let inside = inside.clone();
                        shuffle.update(cx, |shuffle, cx| shuffle.play(shelf, inside, cx));
                    }),
            )
            .into_any_element()
    }

    /// The folders and playlists directly inside, folders first, a grid row at a time.
    fn cards(&self, folder: &Folder, window: &Window, cx: &App) -> AnyElement {
        let library = self.library.read(cx);
        let outline = library.outline(Shelf::of(&folder.id));
        let folders: Vec<&Folder> = folder
            .entries
            .iter()
            .filter_map(|entry| match entry {
                Filed::Folder(id) => outline.folder(id),
                Filed::Playlist(_) => None,
            })
            .collect();
        let playlists: Vec<&Playlist> = folder
            .entries
            .iter()
            .filter_map(|entry| match entry {
                Filed::Playlist(id) => library.playlist(id),
                Filed::Folder(_) => None,
            })
            .collect();
        let total = folders.len() + playlists.len();
        let grid = CardGrid::layout(self.width, window);

        let mut cards = Vec::with_capacity(total);
        for inner in folders {
            let id = SharedString::from(format!("folder-folder-{}", inner.id));
            cards.push(cards::folder_card(id, inner, &self.playback, cx));
        }
        for playlist in playlists {
            let id = SharedString::from(format!("folder-playlist-{}", playlist.id));
            cards.push(cards::playlist_card(id, playlist, &self.playback, cx));
        }
        let mut cards = cards.into_iter().enumerate().map(|(seat, card)| {
            card.tile(grid.card)
                .flat()
                .aria_position_in_set(seat + 1)
                .aria_size_of_set(total)
                .into_any_element()
        });

        let mut rows = Vec::new();
        loop {
            let row: Vec<AnyElement> = cards.by_ref().take(grid.columns.max(1)).collect();
            if row.is_empty() {
                break;
            }
            rows.push(CardGrid::new(grid).children(row));
        }
        div()
            .flex()
            .flex_col()
            .gap_6()
            .children(rows)
            .into_any_element()
    }
}

impl Render for FolderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pad = cx.theme().metrics.inset;
        let room = cells::content_width(window, pad * 2., cx);
        if (room - self.width).abs() >= STEADY {
            self.width = room;
        }

        let shelf = self.id.as_ref().map(Shelf::of);
        let arriving = shelf.is_some_and(|shelf| self.library.read(cx).outlining(shelf, cx));
        let body = match self.folder(cx) {
            None if arriving => vec![
                PageHero::new("folder-hero", "")
                    .pending(true)
                    .into_any_element(),
            ],
            None => vec![
                Vacancy::new(t!("folder-missing"))
                    .icon(PinKind::Folder.icon())
                    .into_any_element(),
            ],
            Some(folder) if folder.entries.is_empty() => vec![
                self.header(folder, cx),
                Vacancy::new(t!("folder-empty"))
                    .icon(PinKind::Folder.icon())
                    .into_any_element(),
            ],
            Some(folder) => vec![self.header(folder, cx), self.cards(folder, window, cx)],
        };

        // The radio page's frame: centred in the page margin and clear of the player bar
        Scroller::new("folder-page", &self.scrollbar)
            .bottom_inset(Chrome::track_bottom(cx))
            .map(|page| Chrome::sides(Pixels::ZERO, window, cx).pad(page))
            .py(pad)
            .child(div().px(pad).flex().flex_col().gap_6().children(body))
    }
}

/// The folders above the one on show, outermost first, each a way back up.
fn trail(path: &[&Folder], cx: &App) -> AnyElement {
    let theme = *cx.theme();
    div()
        .flex()
        .items_center()
        .gap_1()
        .children(path.iter().enumerate().flat_map(|(place, step)| {
            let opened = SharedString::from(step.id.text());
            let name = SharedString::from(step.name.clone());
            let link = div()
                .id(("folder-trail", place))
                .role(Role::Link)
                .aria_label(name.clone())
                .cursor_pointer()
                .hover(move |style| style.text_color(theme.foreground))
                .child(name)
                .on_click(move |_, _, cx| navigate(Destination::Folder(opened.clone()), cx))
                .into_any_element();
            let slash = (place > 0).then(|| div().child("/").into_any_element());
            slash.into_iter().chain([link])
        }))
        .into_any_element()
}
