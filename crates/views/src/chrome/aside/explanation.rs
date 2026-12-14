//! Explanations use GPUI's hoverable tooltip so the listener can scroll a long note
//! or visit its source without changing what a click on the lyrics does.

use std::sync::Arc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{Context, Div, FontWeight, SharedString, Stateful, Window, div};
use i18n::t;
use lyrics::annotations::Explanations;
use music::Annotation;
use ui::{ActiveTheme as _, Button, Label, Text};

/// The matched passages under one lyric line, built only after the hover delay.
struct Explanation {
    notes: Vec<Arc<Annotation>>,
}

/// Preserve any backing vocals and romanization in the spoken description of the line.
pub(super) trait Explained {
    fn explained(
        self,
        explanations: Option<&Explanations>,
        index: usize,
        spoken: String,
        window: &Window,
    ) -> Self;
}

impl Explained for Stateful<Div> {
    fn explained(
        mut self,
        explanations: Option<&Explanations>,
        index: usize,
        mut spoken: String,
        window: &Window,
    ) -> Self {
        if let Some(notes) = explanations.and_then(|rows| rows.get(&index)) {
            if window.is_a11y_active() {
                for note in notes {
                    if !spoken.is_empty() {
                        spoken.push('\n');
                    }
                    spoken.push_str(&t!(
                        "lyrics-genius-description",
                        fragment = note.fragment.as_str(),
                        explanation = note.body.as_str()
                    ));
                }
            }
            let notes = notes.clone();
            self = self.hoverable_tooltip(move |_, cx| {
                cx.new(|_| Explanation {
                    notes: notes.clone(),
                })
                .into()
            });
        }
        self.when(!spoken.is_empty(), |line| {
            line.aria_description(SharedString::from(spoken))
        })
    }
}

impl Render for Explanation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let viewport = window.viewport_size();
        let width = (theme.text(Text::Body) * 26.).min(viewport.width - theme.metrics.inset);
        div()
            .id("genius-explanation")
            .role(Role::Tooltip)
            .aria_label(t!("lyrics-genius"))
            .occlude()
            .w(width)
            .max_h(viewport.height * 0.45)
            .overflow_y_scroll()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .shadow_md()
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_size(theme.text(Text::Body))
            .children(self.notes.iter().map(|note| {
                let url = note.url.clone();
                div()
                    .id(SharedString::from(url.clone()))
                    .pb_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                Label::new(t!("lyrics-genius"))
                                    .spoken("genius-source")
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(
                                Button::new("genius-open")
                                    .small()
                                    .ghost()
                                    .icon("icons/external-link.svg")
                                    .tooltip("lyrics-genius-open")
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                            ),
                    )
                    .when(self.notes.len() > 1, |this| {
                        this.child(
                            div()
                                .text_size(theme.text(Text::Small))
                                .text_color(theme.muted_foreground)
                                .pb_1()
                                .child(SharedString::from(note.fragment.clone())),
                        )
                    })
                    .child(SharedString::from(note.body.clone()))
            }))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui::{Modifiers, TestAppContext, point};

    use super::*;

    struct Line {
        notes: Explanations,
        clicked: bool,
    }

    impl Render for Line {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .id("line")
                .size_full()
                .on_click(cx.listener(|this, _, _, _| this.clicked = true))
                .explained(Some(&self.notes), 0, String::new(), window)
        }
    }

    #[gpui::test]
    async fn hovering_explains_the_line_and_clicking_still_seeks(cx: &mut TestAppContext) {
        let shown = Rc::new(Cell::new(false));
        let observed = shown.clone();
        cx.update(|cx| {
            cx.set_global(ui::Theme::dark());
            cx.observe_new::<Explanation>(move |tip, _, _| {
                observed.set(tip.notes[0].body == "A long journey");
            })
            .detach();
        });
        let note = Arc::new(Annotation {
            fragment: "Across the sea".into(),
            body: "A long journey".into(),
            url: "https://genius.com/1".into(),
        });
        let (line, cx) = cx.add_window_view(|_, _| Line {
            notes: Explanations::from([(0, vec![note])]),
            clicked: false,
        });
        let inset = ui::Theme::dark().metrics.inset;
        let at = point(inset, inset);
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.run_until_parked();
        cx.dispatcher.advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert!(shown.get());
        cx.simulate_click(at, Modifiers::none());
        assert!(line.read_with(cx, |line, _| line.clicked));
    }
}
