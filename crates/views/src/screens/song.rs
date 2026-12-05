use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Entity, FontWeight, Pixels, Point, Render,
    SharedString, WeakEntity, Window, div, px,
};
use i18n::t;
use music::{Credit, Fan, Lyrics, Track};
use router::{Destination, Link as _};
use state::{LyricsState, Outcome, Playback, Shelf, SongDetail, SongPageChanged, Sonora, Toasts};
use ui::{
    ActiveTheme as _, Avatar, Button, Fact, Glowing as _, InfoCard, Initials, Popup, Scrollbar,
    Scroller, Skeleton, TabBar, Tails as _, Text, clock, tabular,
};

use crate::chrome::jam;
use crate::shared::about::{AboutArtist, about_modal};
use crate::shared::cells;
use crate::shared::cover_viewer::CoverViewer;
use crate::shared::hero::{
    HeroMetaStrip, HeroPlayButton, PageHero, copyright_notice, release_date_label,
};
use crate::shared::likers::liked_by;
use crate::shared::menus::ItemMenu;
use crate::shared::pins::Pinned as _;
use crate::shared::text::short;
use crate::shared::trouble;

const PANEL: Pixels = px(300.);
const TITLE_SKELETON: Pixels = px(240.);
const META_SKELETON: Pixels = px(180.);
const ACTION_SKELETON: Pixels = px(96.);
const FACT_SKELETON: Pixels = px(120.);
/// How wide a fan's place on the board is, in the small text it is set in, so one to five line up.
const PLACE: f32 = 1.2;
/// How strongly the Fans card's fill tints the page behind it, as `InfoCard` paints it, which the
/// faces of the likers' line are ringed in.
const CARD_TINT: f32 = 0.45;

pub(crate) struct SongView {
    detail: Entity<SongDetail>,
    playback: Entity<Playback>,
    scrollbar: Entity<Scrollbar>,
    about_bar: Entity<Scrollbar>,
    about_open: bool,
    track_menu: ItemMenu,
    context_menu: Option<Point<Pixels>>,
    cover_viewer: Entity<CoverViewer>,
    /// Whether the Fans card shows who played the song the most in its first days rather than
    /// of all time.
    first_fans: bool,
    me: WeakEntity<Self>,
}

impl SongView {
    fn language_label(code: &str) -> SharedString {
        match code {
            "ar" => t!("language-ar"),
            "de" => t!("language-de"),
            "en" => t!("language-en"),
            "es" => t!("language-es"),
            "fr" => t!("language-fr"),
            "hi" => t!("language-hi"),
            "it" => t!("language-it"),
            "ja" => t!("language-ja"),
            "ko" => t!("language-ko"),
            "pt" => t!("language-pt"),
            "ru" => t!("language-ru"),
            "tr" => t!("language-tr"),
            "uk" => t!("language-uk"),
            "zh" => t!("language-zh"),
            "zxx" => t!("language-zxx"),
            _ => SharedString::from(code.to_owned()),
        }
    }

    pub(crate) fn new(
        detail: Entity<SongDetail>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&detail, |this, _, _: &SongPageChanged, cx| {
            this.scrollbar
                .read(cx)
                .scroll()
                .set_offset(gpui::Point::default());
            this.about_open = false;
            this.first_fans = false;
        })
        .detach();
        cx.observe(&detail, |_, _, cx| cx.notify()).detach();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        let settings = Sonora::global(cx).settings.clone();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        let chrome = crate::chrome::Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let me = cx.entity_id();
        let playlist_scrollbar = cx.new(|_| Scrollbar::inset().watching(me));
        let cover_viewer = cx.new(CoverViewer::new);
        // The hero cover hides while the viewer shows it, until the cover lands back on it.
        cx.observe(&cover_viewer, |_, _, cx| cx.notify()).detach();

        Self {
            detail,
            playback,
            scrollbar: cx.new(|_| Scrollbar::new(gpui::ScrollHandle::new()).watching(me)),
            about_bar: cx.new(|_| Scrollbar::new(gpui::ScrollHandle::new()).watching(me)),
            about_open: false,
            track_menu: ItemMenu::new(playlist_scrollbar, cx),
            context_menu: None,
            cover_viewer,
            first_fans: false,
            me: cx.weak_entity(),
        }
    }

    /// The cover the hero shows for `track`: its album's large cover, or for a local track its
    /// own embedded art first.
    fn cover(&self, track: &Track, cx: &App) -> Option<String> {
        let album_cover = self
            .detail
            .read(cx)
            .album()
            .and_then(|album| album.album.cover_large.clone());
        // A local track's own embedded art is already full size and can differ from its album's,
        // which is only the first track's art, so it wins over the album's.
        let local = track.id.as_ref().is_some_and(music::TrackId::is_local)
            || track
                .cover
                .as_ref()
                .is_some_and(|url| url.starts_with("file://"));
        match local {
            true => track.cover.clone().or(album_cover),
            false => album_cover.or_else(|| track.cover.clone()),
        }
    }

    /// Opens the song's `large` cover in the viewer.
    fn open_cover_viewer(
        &mut self,
        owner: Option<String>,
        title: SharedString,
        large: String,
        cx: &mut Context<Self>,
    ) {
        self.cover_viewer.update(cx, |viewer, cx| {
            viewer.open(owner, title, large, false, cx);
        });
    }

    fn hero(&self, track: &Track, cx: &Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let cover = self.cover(track, cx);
        let release = self.release_label(track, cx);

        let mut meta = HeroMetaStrip::new().item(cells::artist_links(
            "song-artists",
            track.artist_refs.clone(),
            track.artists.clone(),
            theme.muted_foreground,
        ));
        if let Some(release) = release {
            meta = meta.text(release);
        }
        meta = meta.text(clock(track.duration));

        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(HeroPlayButton::new(
                "play-song",
                vec![track.clone()],
                self.playback.clone(),
            ))
            .when_some(track.album_id.clone(), |this, album_id| {
                this.child(
                    Button::new("open-album")
                        .label(t!("song-view-album"))
                        .outline()
                        .on_click(move |_, _, cx| {
                            router::navigate(Destination::Album(album_id.clone().into()), cx);
                        }),
                )
            })
            .when(
                Sonora::global(cx).settings.read(cx).lyrics_enabled(),
                |this| this.child(self.copy_lyrics_button(cx)),
            );

        let pin = track.pin().map(|pin| pin.cover(cover.clone()));
        let view = self.me.clone();
        let view_cover = cover.clone().map(|cover| {
            let view = self.me.clone();
            let owner = track.id.as_ref().map(ToString::to_string);
            let title = SharedString::from(track.name.clone());
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| {
                    this.open_cover_viewer(owner.clone(), title.clone(), cover.clone(), cx);
                })
                .ok();
            }
        });

        PageHero::new("song-hero", track.name.clone())
            .pin(pin)
            .cover(cover)
            .cover_away(self.cover_viewer.read(cx).is_open())
            .when_some(view_cover, |hero, on_cover| hero.on_cover_click(on_cover))
            .eyebrow(t!("song-eyebrow"))
            .meta(meta)
            .actions(actions)
            .explicit(track.explicit)
            .drag_start(move |event, window, cx| {
                window.prevent_default();
                view.update(cx, |this, cx| {
                    this.track_menu.reset(cx);
                    this.context_menu = Some(event.position);
                    cx.notify();
                })
                .ok();
            })
            .into_any_element()
    }

    fn copy_lyrics_button(&self, cx: &Context<Self>) -> Button {
        let detail = self.detail.clone();
        let loading = detail.read(cx).lyrics_loading();
        Button::new("copy-song-lyrics")
            .icon("icons/copy.svg")
            .label(match loading {
                true => t!("lyrics-loading"),
                false => t!("lyrics-copy"),
            })
            .outline()
            .disabled(loading)
            .on_click(move |_, _, cx| {
                detail.update(cx, |detail, cx| {
                    detail.load_lyrics(
                        |result, cx| match result {
                            Ok(sheet) => copy_lyrics(sheet, cx),
                            Err(LyricsState::Instrumental) => {
                                Toasts::show(Outcome::Info, "lyrics-instrumental", cx)
                            }
                            Err(LyricsState::Failed(_)) => {
                                Toasts::show(Outcome::Failed, "lyrics-failed", cx)
                            }
                            Err(_) => Toasts::show(Outcome::Info, "lyrics-missing", cx),
                        },
                        cx,
                    );
                });
            })
    }

    fn menu(&self, cx: &mut Context<Self>) -> Option<Popup> {
        let position = self.context_menu?;
        let track = self.detail.read(cx).track().cloned()?;

        Some(
            Popup::new(position, self.track_menu.for_track(&track, cx)).on_close(cx.listener(
                |this, _, _, cx| {
                    this.context_menu = None;
                    cx.notify();
                },
            )),
        )
    }

    /// Formats the track date, using the album date when it supplies compatible detail.
    fn release_label(&self, track: &Track, cx: &Context<Self>) -> Option<SharedString> {
        let album = self
            .detail
            .read(cx)
            .album()
            .and_then(|detail| detail.album.release_date);
        track.release_date_with(album).map(release_date_label)
    }

    fn overview(&self, track: &Track, cx: &Context<Self>) -> AnyElement {
        let album = self.detail.read(cx).album();
        let album_name = album
            .map(|detail| detail.album.name.clone())
            .unwrap_or_else(|| track.album.clone());
        let release = self
            .release_label(track, cx)
            .unwrap_or_else(|| t!("common-unknown"));
        let label = album
            .and_then(|detail| detail.album.label_name().map(str::to_owned))
            .map(SharedString::from)
            .unwrap_or_else(|| t!("common-not-provided"));
        let number = match (track.disc_number, track.track_number) {
            (disc, number) if disc > 1 => t!("song-disc-track", disc = disc, track = number),
            (_, number) if number > 0 => t!("song-track", track = number),
            _ => t!("common-not-provided"),
        };
        let streams = self
            .detail
            .read(cx)
            .playcount()
            .map(cells::count)
            .unwrap_or_else(|| t!("common-not-available"));
        let facts = [
            (
                "song-fact-album",
                t!("song-album"),
                SharedString::from(album_name),
            ),
            ("song-fact-released", t!("song-released"), release),
            ("song-fact-streams", t!("song-streams"), streams),
            ("song-fact-position", t!("song-position"), number),
            ("song-fact-label", t!("song-label"), label),
            (
                "song-fact-popularity",
                t!("song-popularity"),
                t!("unit-percent", value = track.popularity),
            ),
        ];
        InfoCard::new(t!("song-about"))
            .spoken("song-about-card")
            .stretch()
            .child(
                div().flex().flex_col().children(
                    facts
                        .into_iter()
                        .chain(
                            (!track.album_artist.is_empty() && track.album_artist != track.artists)
                                .then(|| {
                                    (
                                        "song-fact-album-artist",
                                        t!("song-album-artist"),
                                        SharedString::from(track.album_artist.clone()),
                                    )
                                }),
                        )
                        .chain(track.isrc.as_ref().map(|isrc| {
                            (
                                "song-fact-isrc",
                                t!("tags-isrc"),
                                SharedString::from(isrc.clone()),
                            )
                        }))
                        .enumerate()
                        .map(|(index, (id, name, value))| {
                            Fact::new(name, value).spoken(id).striped(index % 2 == 1)
                        }),
                ),
            )
            .into_any_element()
    }

    fn credits(&self, track: &Track, cx: &Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let rows: Vec<_> = if track.credits.is_empty() {
            track
                .artist_refs
                .iter()
                .map(|artist| Credit {
                    name: artist.name.clone(),
                    role: t!("song-performed-by").to_string(),
                    id: artist.id.clone(),
                })
                .collect()
        } else {
            track.credits.clone()
        };
        let portraits = self.detail.read(cx).portraits().clone();
        InfoCard::new(t!("song-credits"))
            .spoken("song-credits-card")
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(rows.into_iter().enumerate().map(|(index, credit)| {
                        let portrait = credit.id.as_ref().and_then(|id| portraits.get(id)).cloned();
                        let avatar = match portrait {
                            Some(portrait) => Avatar::new(Some(portrait))
                                .size(theme.metrics.thumb)
                                .into_any_element(),
                            None => Initials::new(credit.name.clone(), theme.metrics.thumb)
                                .into_any_element(),
                        };
                        let name = SharedString::from(credit.name.clone());
                        let role = SharedString::from(credit.role.clone());
                        // A linked row speaks as one link, so its lines stay anonymous, while an
                        // unlinked row has no node of its own and exposes each line instead.
                        let linked = credit.id.is_some();
                        let line = |id: (&'static str, usize), text: SharedString| match linked {
                            true => div().id(id).child(text),
                            false => ui::spoken(id, text),
                        };
                        let row = div()
                            .flex()
                            .items_center()
                            .min_w_0()
                            .gap_3()
                            .px(theme.metrics.pad)
                            .py(theme.metrics.pad / 2.)
                            .rounded(theme.radius)
                            .child(avatar)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        line(("song-credit-name", index), name.clone())
                                            .min_w_0()
                                            .truncate()
                                            .tails()
                                            .font_weight(FontWeight::MEDIUM),
                                    )
                                    .child(
                                        line(("song-credit-role", index), role.clone())
                                            .min_w_0()
                                            .text_size(theme.text(Text::Small))
                                            .text_color(theme.muted_foreground),
                                    ),
                            );

                        match credit.id {
                            Some(id) => row
                                .id(("song-credit", index))
                                // The link role comes from `Link`. The name is the credit's
                                // and its role follows as the description.
                                .aria_label(name)
                                .aria_description(role)
                                .cursor_pointer()
                                .rounded(theme.radius)
                                .link(Destination::Artist(id.into()))
                                .glowed(theme.secondary_hover)
                                .into_any_element(),
                            None => row.into_any_element(),
                        }
                    })),
            )
            .into_any_element()
    }

    /// Who played the song the most, of all time or in its first days as the tabs pick, and who
    /// around the listener liked it. Only a provider that ranks fans or tells who liked a song
    /// fills it, so the card is left out for the rest.
    fn fans(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = *cx.theme();
        let detail = self.detail.read(cx);
        let shelf = Shelf::of(detail.id()?);
        let fans = detail.fans().cloned();
        let likers = detail.likers().to_vec();
        let likes = detail.likes();
        if fans.is_none() && likers.is_empty() {
            return None;
        }

        let (top, first) = fans
            .as_ref()
            .map(|fans| (!fans.top.is_empty(), !fans.first.is_empty()))
            .unwrap_or_default();
        let showing_first = first && (self.first_fans || !top);
        let tab = |id: &'static str, label: SharedString, choice: bool| {
            Button::new(id)
                .small()
                .ghost()
                .label(label)
                .selected(showing_first == choice)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.first_fans = choice;
                    cx.notify();
                }))
        };
        let tabs = (top && first).then(|| {
            TabBar::new("song-fans-boards")
                .name(t!("song-fans-boards"))
                .flex_none()
                .items([
                    tab("song-fans-top", t!("song-fans-top"), false),
                    tab("song-fans-first", t!("song-fans-first"), true),
                ])
        });
        let board = fans.as_ref().map(|fans| match showing_first {
            true => (
                &fans.first,
                t!("song-fans-first-caption", days = fans.first_days),
            ),
            false => (&fans.top, t!("song-fans-top-caption")),
        });
        let ring = theme.background.blend(theme.secondary.opacity(CARD_TINT));

        Some(
            InfoCard::new(t!("song-fans"))
                .spoken("song-fans-card")
                .stretch()
                .when_some(board, |card, (fans, caption)| {
                    card.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            // the board's tabs sit beside what it ranks, so the card's title
                            // lines up with those of the cards beside it
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .min_w_0()
                                    .child(
                                        ui::spoken("song-fans-caption", caption)
                                            .min_w_0()
                                            .truncate()
                                            .px(theme.metrics.pad)
                                            .text_size(theme.text(Text::Small))
                                            .text_color(theme.muted_foreground),
                                    )
                                    .children(tabs),
                            )
                            .children(
                                fans.iter()
                                    .enumerate()
                                    .map(|(place, fan)| Self::fan(place, fan, shelf, cx)),
                            ),
                    )
                })
                .children(liked_by("song-likers", &likers, likes, shelf, ring, cx))
                .into_any_element(),
        )
    }

    /// One row of the Fans card: the fan's place on the board, face and name, and how many times
    /// they played the song. It opens their page.
    fn fan(place: usize, fan: &Fan, shelf: Shelf, cx: &App) -> AnyElement {
        let theme = *cx.theme();
        let name = SharedString::from(fan.who.name.clone());
        let shown = short(fan.plays);
        let plays = t!("song-fan-plays", count = fan.plays, shown = shown.as_ref());
        div()
            .id(("song-fan", place))
            // the link role comes from `Link`, with the plays read after the name
            .aria_label(name.clone())
            .aria_description(plays.clone())
            .flex()
            .items_center()
            .min_w_0()
            .gap_3()
            .px(theme.metrics.pad)
            .py(theme.metrics.pad / 2.)
            .rounded(theme.radius)
            .child(
                div()
                    .flex_none()
                    .w(theme.text(Text::Small) * PLACE)
                    .text_size(theme.text(Text::Small))
                    .text_color(theme.muted_foreground)
                    .font_features(tabular())
                    .child(SharedString::from((place + 1).to_string())),
            )
            .child(jam::adder_face(&fan.who, theme.metrics.thumb))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(name),
                    )
                    .when(fan.verified, |this| {
                        this.child(
                            gpui::svg()
                                .flex_none()
                                .size(theme.text(Text::Small))
                                .path(icons::path("icons/circle-check.svg"))
                                .text_color(theme.primary),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(theme.text(Text::Small))
                    .text_color(theme.muted_foreground)
                    .font_features(tabular())
                    .child(plays),
            )
            .cursor_pointer()
            .link(cells::account(fan.who.id.clone(), shelf, cx))
            .glowed(theme.secondary_hover)
            .into_any_element()
    }

    fn discovery(track: &Track) -> AnyElement {
        let genres = match track.genres.is_empty() {
            true => t!("common-not-available"),
            false => SharedString::from(track.genres.join(", ")),
        };
        let languages = match track.languages.is_empty() {
            true => t!("common-not-provided"),
            false => SharedString::from(
                track
                    .languages
                    .iter()
                    .map(|language| Self::language_label(language))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        };
        InfoCard::new(t!("song-details"))
            .spoken("song-details-card")
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(Fact::new(t!("song-genres"), genres).spoken("song-fact-genres"))
                    .when_some(track.bpm, |this, bpm| {
                        this.child(
                            Fact::new(
                                t!("song-tempo"),
                                t!("unit-bpm", value = f64::from(bpm.round())),
                            )
                            .spoken("song-fact-tempo"),
                        )
                    })
                    .when(!track.tags.is_empty(), |this| {
                        this.child(
                            Fact::new(t!("song-tags"), track.tags.join(", "))
                                .spoken("song-fact-tags"),
                        )
                    })
                    .when(!track.moods.is_empty(), |this| {
                        this.child(
                            Fact::new(t!("song-moods"), track.moods.join(", "))
                                .spoken("song-fact-moods"),
                        )
                    })
                    .child(
                        Fact::new(t!("song-language"), languages)
                            .spoken("song-fact-language")
                            .striped(true),
                    )
                    .child(
                        Fact::new(
                            t!("song-content"),
                            match track.explicit {
                                true => t!("song-explicit"),
                                false => t!("song-clean"),
                            },
                        )
                        .spoken("song-fact-content"),
                    ),
            )
            .into_any_element()
    }

    fn loading(&self, cx: &Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let line = || Skeleton::new().w_full().h(theme.metrics.pad);
        let panel = || {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .min_w(PANEL)
                .flex_1()
                .p(theme.metrics.pad)
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .child(Skeleton::new().w(FACT_SKELETON).h(theme.metrics.pad))
                .children((0..5).map(|_| line()))
        };

        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_5()
                    .child(Skeleton::new().size(theme.metrics.cover))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .flex_1()
                            .min_w_0()
                            .child(Skeleton::new().w(FACT_SKELETON).h(theme.metrics.pad))
                            .child(Skeleton::new().w(TITLE_SKELETON).h(theme.metrics.control))
                            .child(Skeleton::new().w(META_SKELETON).h(theme.metrics.pad))
                            .child(Skeleton::new().w(ACTION_SKELETON).h(theme.metrics.control)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_stretch()
                    .gap_5()
                    .child(panel())
                    .child(panel()),
            )
            .into_any_element()
    }

    fn artist_profile(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let detail = self.detail.read(cx);
        let artist = detail.artist()?;

        Some(
            AboutArtist::new("song-artist-profile", artist.name.clone())
                .cover(artist.cover_large.clone())
                .biography(artist.biography.clone())
                .on_open(cx.listener(|this, _, _, cx| {
                    this.about_open = true;
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    /// Closes the About the artist dialog when it is open, and says whether it was.
    pub(crate) fn escape(&mut self, cx: &mut Context<Self>) -> bool {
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

        let detail = self.detail.read(cx);
        let artist = detail.artist()?;
        let artist_id = detail.track()?.artist_refs.first()?.id.clone();

        Some(
            about_modal(
                artist.name.clone().into(),
                artist.biography.clone(),
                artist_id.map(Into::into),
                &self.about_bar,
                cx,
            )
            .action(
                Button::new("song-about-close")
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
}

impl SongView {
    /// The page a song shows instead of its hero when it cannot be read: the No connection
    /// state as soon as the network is gone, and the failure of its own load otherwise.
    /// Opening the same song again is the retry.
    fn failure(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let id = self.detail.read(cx).id()?.to_owned();
        let reason = match trouble::unreachable(&id, cx) {
            true => None,
            false => Some(self.detail.read(cx).error()?.to_owned()),
        };
        let detail = self.detail.clone();

        Some(
            trouble::lost(
                "song-lost",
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

impl Render for SongView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.detail.read(cx).track().map(|track| {
            let owner = track.id.as_ref().map(ToString::to_string);
            (owner, self.cover(track, cx))
        });
        let (owner, cover) = shown.unwrap_or_default();
        self.cover_viewer.update(cx, |viewer, cx| {
            viewer.close_if_stale(owner.as_deref(), cover.as_deref(), window, cx)
        });
        if let Some(failure) = self.failure(cx) {
            return div()
                .id("song-failure")
                .role(Role::Alert)
                .relative()
                .size_full()
                .child(failure)
                .into_any_element();
        }

        let theme = *cx.theme();
        let (track, loading) = {
            let detail = self.detail.read(cx);
            (detail.track().cloned(), detail.is_loading())
        };

        div()
            .relative()
            .size_full()
            .child(
                Scroller::new("song-page", &self.scrollbar)
                    .hold()
                    .bottom_inset(crate::chrome::Chrome::track_bottom(cx))
                    .top_inset(crate::chrome::Chrome::sheet_corners(cx).top_right)
                    .map(|page| {
                        crate::chrome::Chrome::sides(theme.metrics.inset, window, cx).pad(page)
                    })
                    .py(theme.metrics.inset)
                    .when(loading && track.is_none(), |this| {
                        this.child(self.loading(cx))
                    })
                    .when_some(track, |this, track| {
                        this.child(self.hero(&track, cx))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_stretch()
                                    .gap_5()
                                    .child(
                                        div()
                                            .min_w(PANEL)
                                            .flex_1()
                                            .child(self.overview(&track, cx)),
                                    )
                                    .child(
                                        div()
                                            .min_w(PANEL)
                                            .flex_1()
                                            .flex()
                                            .flex_col()
                                            .gap_5()
                                            .child(self.credits(&track, cx))
                                            .child(Self::discovery(&track)),
                                    )
                                    .children(
                                        self.fans(cx)
                                            .map(|fans| div().min_w(PANEL).flex_1().child(fans)),
                                    ),
                            )
                            .when_some(self.artist_profile(cx), |this, profile| {
                                this.child(div().pt_5().child(profile))
                            })
                            .when_some(
                                self.detail.read(cx).album().and_then(|album| {
                                    album
                                        .album
                                        .copyright_lines()
                                        .first()
                                        .map(|&line| line.to_owned())
                                }),
                                |this, copyright| {
                                    this.child(
                                        ui::spoken("song-copyright", copyright_notice(&copyright))
                                            .pt_5()
                                            .min_w_0()
                                            .text_size(theme.text(Text::Tiny))
                                            .text_color(theme.muted_foreground),
                                    )
                                },
                            )
                    }),
            )
            .children(self.menu(cx))
            .children(self.about_dialog(cx))
            .child(self.cover_viewer.clone())
            .into_any_element()
    }
}

/// Copies the original text of the whole sheet, including any backing vocals.
fn copy_lyrics(lyrics: Lyrics, cx: &mut App) {
    let text = match lyrics {
        Lyrics::Plain { text, .. } => text,
        Lyrics::Synced { lines } => lines
            .iter()
            .flat_map(|line| {
                std::iter::once(line.text.as_str())
                    .chain(line.secondary.iter().map(|lane| lane.text.as_str()))
            })
            .collect::<Vec<_>>()
            .join("\n"),
    };
    if text.trim().is_empty() {
        Toasts::show(Outcome::Info, "lyrics-missing", cx);
        return;
    }
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    Toasts::show(Outcome::Done, "toast-lyrics-copied", cx);
}
