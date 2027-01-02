//! The pictures of the guide. They are taken from the real app with a made-up library, in English
//! whatever the language is, and are recorded with the scripts of the onboarding lab.

use std::sync::{Arc, LazyLock};

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, Image, ImageFormat, ObjectFit, Pixels, StyleRefinement, Window, div, img};
use state::{PlayerBarIsland, PlayerBarLayout, Sonora};
use ui::{ActiveTheme as _, Film, Smooth as _};

/// The recording of the panels being rearranged, and its frame with the pointer on the item that opens
/// the page for it.
const PANELS: Recording = Recording {
    webp: include_bytes!("pictures/panels.webp"),
    still: 74,
};
/// The recording of a Session being started from the player bar, and its frame with the pointer on
/// the item that starts it.
const SESSION: Recording = Recording {
    webp: include_bytes!("pictures/session.webp"),
    still: 160,
};

/// A film of the app, and the number of the frame that stands for it under reduced motion.
struct Recording {
    webp: &'static [u8],
    still: usize,
}

/// What a page of the guide shows. All of them are 16 by 10.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Picture {
    /// The friends next to the library.
    Friends,
    /// The app with this layout of the player bar, which floats as an island when the flag is set.
    Bar(PlayerBarLayout, bool),
    /// The film of the panels being customized.
    Panels,
    /// The film of a Session being started from the player bar and joined by friends.
    Session,
    /// The quick search over the app.
    Search,
    /// The mini player on a desktop.
    Mini,
    /// The themes in Settings.
    Themes,
}

impl Picture {
    pub(super) const ALL: [Self; 13] = [
        Self::Friends,
        Self::Bar(PlayerBarLayout::Classic, false),
        Self::Bar(PlayerBarLayout::Centered, false),
        Self::Bar(PlayerBarLayout::Compact, false),
        Self::Bar(PlayerBarLayout::Minimal, false),
        Self::Bar(PlayerBarLayout::Classic, true),
        Self::Bar(PlayerBarLayout::Centered, true),
        Self::Bar(PlayerBarLayout::Minimal, true),
        Self::Panels,
        Self::Session,
        Self::Search,
        Self::Mini,
        Self::Themes,
    ];

    /// The app with the player bar the settings hold.
    pub(super) fn bar(cx: &App) -> Self {
        let settings = Sonora::global(cx).settings.read(cx);
        let island = settings.player_bar_island() != PlayerBarIsland::Off;
        Self::Bar(settings.player_bar_layout(), island)
    }

    /// Its place among [`Picture::ALL`].
    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|picture| *picture == self)
            .unwrap_or_default()
    }

    /// The Fluent key of what a screen reader says for it.
    fn label(self) -> &'static str {
        match self {
            Self::Friends => "onboarding-picture-friends",
            Self::Bar(..) => "onboarding-picture-bar",
            Self::Panels => "onboarding-picture-panels",
            Self::Session => "onboarding-picture-session",
            Self::Search => "onboarding-search-title",
            Self::Mini => "onboarding-mini-title",
            Self::Themes => "onboarding-themes-title",
        }
    }

    /// The film, or `None` for a picture that stands still.
    fn film(self) -> Option<Recording> {
        match self {
            Self::Panels => Some(PANELS),
            Self::Session => Some(SESSION),
            _ => None,
        }
    }

    /// The picture itself, or `None` for a film.
    fn still(self) -> Option<Arc<Image>> {
        macro_rules! webp {
            ($name:literal) => {{
                static IMAGE: LazyLock<Arc<Image>> = LazyLock::new(|| {
                    let bytes = include_bytes!(concat!("pictures/", $name, ".webp"));
                    Arc::new(Image::from_bytes(ImageFormat::WEBP, bytes.to_vec()))
                });
                Some(IMAGE.clone())
            }};
        }
        match self {
            Self::Friends => webp!("friends"),
            Self::Bar(layout, island) => match (layout, island) {
                (PlayerBarLayout::Classic, false) => webp!("bar-classic"),
                (PlayerBarLayout::Centered, false) => webp!("bar-centered"),
                // an island is as low as the compact bar, which the settings never hold beside one
                (PlayerBarLayout::Compact, _) => webp!("bar-compact"),
                (PlayerBarLayout::Minimal, false) => webp!("bar-minimal"),
                (PlayerBarLayout::Classic, true) => webp!("island-classic"),
                (PlayerBarLayout::Centered, true) => webp!("island-centered"),
                (PlayerBarLayout::Minimal, true) => webp!("island-minimal"),
            },
            Self::Panels | Self::Session => None,
            Self::Search => webp!("search"),
            Self::Mini => webp!("mini"),
            Self::Themes => webp!("themes"),
        }
    }
}

/// A [`Picture`] over the box its caller gives it.
#[derive(IntoElement)]
pub(super) struct Shot {
    picture: Picture,
    radius: Pixels,
    style: StyleRefinement,
}

impl Shot {
    pub(super) fn new(picture: Picture) -> Self {
        Self {
            picture,
            radius: Pixels::ZERO,
            style: StyleRefinement::default(),
        }
    }

    pub(super) fn corner_radius(mut self, radius: Pixels) -> Self {
        self.radius = radius;
        self
    }
}

impl Styled for Shot {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Shot {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            picture,
            radius,
            style,
        } = self;
        let mut shot = div()
            .id(("onboarding-picture", picture.index()))
            .role(Role::Image)
            .aria_label(i18n::translate(picture.label()))
            .smooth(radius)
            .bg(cx.theme().secondary)
            .children(picture.still().map(|image| {
                img(image)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .smooth(radius)
            }))
            .children(picture.film().map(|recording| {
                Film::new("onboarding-film", recording.webp)
                    .still(recording.still)
                    .corner_radius(radius)
                    .size_full()
            }));
        shot.style().refine(&style);
        shot
    }
}
