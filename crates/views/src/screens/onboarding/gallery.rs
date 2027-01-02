//! The picture beside the words of a page.

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{App, Div, SpringConfig, Window, div};
use ui::{ActiveTheme as _, Smooth as _, Sprung};

use super::Step;
use super::frame::Frame;
use super::glide::part;
use super::motion::Moment;
use super::picture::{Picture, Shot};

/// How one picture takes over from another.
const SWAP: SpringConfig = ui::spring(0.3, 0.);
/// How long the last page shows one feature before the next one takes its turn.
const TURN: Duration = Duration::from_secs(6);
/// The corners of a picture, in the corners the theme gives a button.
const CORNER: f32 = 2.;
/// The pictures of the last page, in the order of its features.
const FEATURES: [Picture; 3] = [Picture::Search, Picture::Mini, Picture::Themes];

/// The pictures of the guide, one of which shows at a time.
pub(super) struct Gallery {
    /// The picture of the page. The first page has none and keeps the one before it.
    shown: Picture,
    /// How far each of [`Picture::ALL`] shows.
    shots: [Sprung; Picture::ALL.len()],
    /// Which feature the last page shows, and since when.
    feature: usize,
    turned: Instant,
}

impl Gallery {
    pub(super) fn new() -> Self {
        Self {
            shown: Picture::Friends,
            shots: [Sprung::at(0.); Picture::ALL.len()],
            feature: 0,
            turned: Instant::now(),
        }
    }

    /// The feature whose picture the last page shows.
    pub(super) fn feature(&self) -> usize {
        self.feature
    }

    /// Shows the picture of this feature and gives it its full time.
    pub(super) fn pick(&mut self, feature: usize) {
        (self.feature, self.turned) = (feature, Instant::now());
    }

    /// Lets the next feature of the last page show once the one before had its time.
    fn turn(&mut self, step: Step, cx: &App) {
        if step != Step::More || !ui::motion::animates(cx) {
            self.turned = Instant::now();
        } else if self.turned.elapsed() >= TURN {
            self.pick((self.feature + 1) % FEATURES.len());
        }
    }

    /// Steps the pictures and draws them in their place, or nothing on the first page and in a window
    /// too narrow for them. The first one follows the edge of the plateau into its place, and every
    /// other takes over from the one before.
    pub(super) fn draw(
        &mut self,
        moment: Moment,
        frame: Frame,
        window: &Window,
        cx: &App,
    ) -> Option<Div> {
        self.turn(moment.step, cx);
        self.shown = match moment.step {
            Step::Service => self.shown,
            Step::Account => Picture::Friends,
            Step::Bar => Picture::bar(cx),
            Step::Panels => Picture::Panels,
            Step::Sessions => Picture::Session,
            Step::More => FEATURES[self.feature],
        };
        let seen = moment.seen();
        let mut shots = Vec::new();
        for (picture, spring) in Picture::ALL.into_iter().zip(&mut self.shots) {
            let shown = picture == self.shown;
            let target = f32::from(u8::from(shown));
            if seen == 0. || moment.fresh {
                spring.jump(target);
            }
            let come = spring.follow(target, SWAP, 1e-3, window, cx).clamp(0., 1.);
            match shown {
                true => shots.push((picture, come)),
                // the one that comes covers the one that goes, which leaves it time to fade
                false if come > 0. => shots.insert(0, (picture, (come * 2.).min(1.))),
                false => {}
            }
        }
        if seen == 0. || !frame.paired {
            return None;
        }
        let theme = cx.theme();
        let corner = theme.radius * CORNER;
        // the player bar needs the room of a film, since what tells its layouts apart is small
        let wide = [Step::Bar, Step::Panels, Step::Sessions]
            .map(|step| moment.near(step))
            .iter()
            .sum::<f32>();
        let place = frame.picture(wide.min(1.));
        // the plateau makes room for the picture, so the picture never stands over it
        let plateau = frame.plateau(seen, moment.stretch);
        let picture = div()
            .absolute()
            .left(place.left().max(plateau.right() + frame.gap))
            .top(place.top())
            .w(place.size.width)
            .h(place.size.height)
            .opacity(part(seen, 0.3, 1.) * (1. - moment.stretch))
            .smooth(corner)
            .shadow_xl()
            .children(shots.into_iter().map(|(picture, come)| {
                div()
                    .absolute()
                    .inset_0()
                    .opacity(come)
                    .child(Shot::new(picture).size_full().corner_radius(corner))
            }))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .smooth(corner)
                    .border_1()
                    .border_color(theme.border),
            );
        Some(picture)
    }
}
