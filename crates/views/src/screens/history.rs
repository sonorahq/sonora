use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, Render, ScrollHandle, SharedString, Window, div};
use i18n::t;
use music::Track;
use state::{History, HistoryState, Playback, Sonora};
use ui::{
    ActiveTheme as _, Button, FilterChange, Label, Listing as _, Modal, Popovers, Scrollbar,
    TableDelegate, TableEvent, TableState,
};

use crate::chrome::tools::{self, Sliders};
use crate::chrome::{Searchable, Tool, Toolbar, Tooled};
use crate::shared::blend::Joined;
use crate::shared::hero::{HeroMetaStrip, PageHero};
use crate::shared::page::Page;
use crate::shared::stage::Stage;
use crate::shared::tracks::{HISTORY_COLUMNS, TrackSource, TrackTable as _, Tracks};

struct HistoryTracks(Entity<History>);

impl Tracks for HistoryTracks {
    fn tracks<'a>(&self, cx: &'a App) -> Joined<'a, Track> {
        self.0.read(cx).tracks().into()
    }

    fn is_loading(&self, cx: &App) -> bool {
        matches!(self.0.read(cx).state(), HistoryState::Loading)
    }
}

pub(crate) struct HistoryView {
    history: Entity<History>,
    scrollbar: Entity<Scrollbar>,
    table: Entity<TableState<TrackSource>>,
    toolbar: Entity<Toolbar>,
    popovers: Popovers,
    sliders: Sliders,
    clearing: bool,
}

impl HistoryView {
    pub(crate) fn new(
        history: Entity<History>,
        playback: Entity<Playback>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let width = Page::table_width(window, cx);
        let id = cx.entity_id();
        let scrollbar = cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id));
        let table = cx.new(|cx| {
            let menu = cx.new(|_| Scrollbar::inset().watching(id));
            crate::shared::tracks::follow_downloads(cx);
            let source = TrackSource::new(
                HISTORY_COLUMNS,
                HistoryTracks(history.clone()),
                playback.clone(),
                menu,
                cx,
            )
            .with_history(history.clone())
            .with_liked(Sonora::global(cx).library.clone())
            .table(cx.weak_entity());
            TableState::new(TableDelegate::new(source, width, cx), cx).follow(&scrollbar, cx)
        });

        let chrome = crate::chrome::Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        cx.observe(&history, |this, _, cx| {
            this.table.rebuild(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&playback, |this, _, cx| {
            this.table.refresh(cx);
            cx.notify();
        })
        .detach();
        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, |this, _, cx| {
            this.table.refresh(cx);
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

        let toolbar = Toolbar::searchable(&cx.entity(), cx);
        Self {
            history,
            scrollbar,
            table,
            toolbar,
            popovers: Popovers::default(),
            sliders: Sliders::for_tracks(id, cx),
            clearing: false,
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.history.update(cx, |history, cx| history.refresh(cx));
    }

    fn note(&self, cx: &App) -> Option<SharedString> {
        let history = self.history.read(cx);
        match history.state() {
            HistoryState::Loading => None,
            HistoryState::Failed => Some(t!("history-not-loaded")),
            _ if self.table.row_count(cx) > 0 => None,
            _ if self.table.filtering(cx) => Some(t!("library-no-matches")),
            _ => Some(t!("history-empty")),
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let (count, duration) = {
            let history = self.history.read(cx);
            let tracks = history.tracks();
            let duration: std::time::Duration = tracks.iter().map(|track| track.duration).sum();
            (tracks.len(), duration)
        };
        let strip = HeroMetaStrip::new()
            .text(t!("count-songs", count = count))
            .duration(duration);

        PageHero::new("history-hero", t!("nav-history"))
            .fallback("icons/rotate-ccw-clock.svg")
            .accent()
            .when(Stage::shown(cx), PageHero::shadowed)
            .top_bar(t!("kind-playlist"), self.toolbar.clone())
            .meta(strip)
            .actions(
                Button::new("clear-history")
                    .outline()
                    .icon("icons/trash-2.svg")
                    .label(t!("history-clear"))
                    .disabled(count == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clearing = true;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn confirmation(&self, cx: &mut Context<Self>) -> impl IntoElement {
        Modal::new("clear-history", t!("history-clear-title"))
            .detail(t!("history-clear-confirm"))
            .action(
                Button::new("cancel-clear-history")
                    .ghost()
                    .label(t!("common-cancel"))
                    .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
            )
            .action(
                Button::new("apply-clear-history")
                    .destructive()
                    .label(t!("common-delete"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.history.update(cx, |history, cx| history.clear(cx));
                        this.dismiss(cx);
                    })),
            )
            .on_dismiss(cx.listener(|this, _, _, cx| this.dismiss(cx)))
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.clearing = false;
        cx.notify();
    }

    /// Reads the provider's older plays once the page is scrolled to within a screen of its end,
    /// so the next ones are in before the list runs out. Not while a search narrows the list,
    /// whose end is always in sight and would read the whole history.
    fn read_on(&self, cx: &mut Context<Self>) {
        let scroll = self.scrollbar.read(cx).scroll();
        let left = scroll.max_offset().y + scroll.offset().y;
        if left >= scroll.bounds().size.height
            || self.table.filtering(cx)
            || !self.history.read(cx).has_more()
        {
            return;
        }
        let history = self.history.clone();
        cx.defer(move |cx| history.update(cx, |history, cx| history.more(cx)));
    }
}

impl Render for HistoryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inset = cx.theme().metrics.inset;
        self.read_on(cx);

        let note = self.note(cx);
        let page = Page::new("history-page", &self.scrollbar)
            .pt(inset)
            .pb(inset)
            .child(Stage::new(self.header(cx), &self.scrollbar).accent())
            .table(&self.table)
            .when_some(note, |this, note| {
                this.child(Label::new(note).vacant().status("history-empty"))
            });

        div()
            .size_full()
            .child(page)
            .when(self.clearing, |this| this.child(self.confirmation(cx)))
    }
}

impl Searchable for HistoryView {
    fn search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.table.set_query(query, cx);
        cx.notify();
    }

    fn hint() -> SharedString {
        "filter-history".into()
    }
}

impl Tooled for HistoryView {
    fn toolbar(&self) -> Entity<Toolbar> {
        self.toolbar.clone()
    }

    fn tools(&self, cx: &App) -> Vec<Tool> {
        let axes = self.table.filters(cx);
        if axes.is_empty() && !self.table.narrowed(cx) {
            return Vec::new();
        }
        let table = self.table.clone();
        let toolbar = self.toolbar.clone();
        vec![tools::filters(
            &self.popovers,
            &self.sliders,
            axes,
            move |change: FilterChange, cx| {
                table.filter(change, cx);
                toolbar.update(cx, |_, cx| cx.notify());
            },
            cx,
        )]
    }
}
