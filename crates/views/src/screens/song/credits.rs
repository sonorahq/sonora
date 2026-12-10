//! The people credited on a song, as its page lists them.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, ElementId, FontWeight, SharedString, Window, div};
use i18n::t;
use music::{Credit, CreditSection, ItemId};
use router::{Destination, Link as _};
use state::{Peek, SongDetail, Spot};
use ui::{ActiveTheme as _, Avatar, Glowing as _, Initials, SMALL_INSET, Tails as _, Text};

use super::rail::Rail;
use crate::shared::ahead::rest;
use crate::shared::unfold::unfold;

/// How many rows of the credits show until all of them are asked for.
const ROWS: usize = 5;
/// How many rows past those the credits hold before they fold, so the button never stands in
/// for a row or two it could have shown in its own place.
const SPARE: usize = 2;

/// Who made the song, each of them once with everything they did on it. Whoever has a page of
/// their own is a row with their face that opens it, and everyone else stands below as names
/// over what they did, one line for all who did the same. Long credits fold to their first
/// rows until the listener asks for all of them, which is kept per song.
#[derive(IntoElement)]
pub(crate) struct Credits {
    /// What the fold's own state is kept under, which names the song.
    key: ElementId,
    people: Vec<Person>,
    others: Vec<Names>,
}

/// Someone with a page, which their row opens.
struct Person {
    name: SharedString,
    roles: SharedString,
    id: ItemId,
    portrait: Option<String>,
}

/// Everyone who did the same on the song and has no page.
struct Names {
    names: Vec<String>,
    roles: SharedString,
}

impl Credits {
    /// The credits of the song `detail` has open, or `None` when they would only repeat the one
    /// artist its hero already names.
    pub(crate) fn of(detail: &SongDetail) -> Option<Self> {
        let track = detail.track()?;
        let mut rows = credit_rows(detail.credits());
        // A provider that names its people without ids, as Apple Music and YouTube do, still
        // links the track's own artists to their pages.
        for row in rows.iter_mut().filter(|row| row.id.is_none()) {
            row.id = track
                .artist_refs
                .iter()
                .find(|artist| artist.name.eq_ignore_ascii_case(&row.name))
                .and_then(|artist| artist.id.clone());
        }
        // The track's own artists lead the performers, also when the provider lists only
        // writers, sources or session players.
        let role = match rows.is_empty() {
            true => t!("song-performed-by").to_string(),
            false => role_label("Main artist"),
        };
        let missing: Vec<CreditRow> = track
            .artist_refs
            .iter()
            .filter(|artist| {
                !rows.iter().any(|row| {
                    row.section == CreditSection::Performance
                        && match (&row.id, &artist.id) {
                            (Some(row), Some(artist)) => row == artist,
                            _ => row.name.eq_ignore_ascii_case(&artist.name),
                        }
                })
            })
            .map(|artist| CreditRow {
                section: CreditSection::Performance,
                name: artist.name.clone(),
                roles: vec![role.clone()],
                id: artist.id.clone(),
            })
            .collect();
        rows.splice(0..0, missing);

        // a credit that names no role says what it is by its section alone, and says so before
        // the rows of one person join, or the section would be lost among their other roles
        for row in rows.iter_mut().filter(|row| row.roles.is_empty()) {
            row.roles
                .push(i18n::lookup(section_key(row.section), None).to_string());
        }
        let rows = whole(rows);
        // one performer and nothing else they did only repeats the hero
        let repeats = matches!(
            rows.as_slice(),
            [row] if row.section == CreditSection::Performance && row.roles.len() <= 1
        );
        if rows.is_empty() || repeats {
            return None;
        }
        let portraits = detail.portraits();
        let mut people = Vec::new();
        let mut others: Vec<Names> = Vec::new();
        for row in rows {
            let roles: SharedString = row.roles.join(", ").into();
            let Some(id) = row.id else {
                match others.iter_mut().find(|line| line.roles == roles) {
                    Some(line) => line.names.push(row.name),
                    None => others.push(Names {
                        names: vec![row.name],
                        roles,
                    }),
                }
                continue;
            };
            people.push(Person {
                name: row.name.into(),
                roles,
                portrait: portraits.get(id.as_str()).cloned(),
                id,
            });
        }
        let key = match detail.id() {
            Some(id) => SharedString::from(format!("song-credits-{id}")).into(),
            None => ElementId::from("song-credits-fold"),
        };
        Some(Self {
            key,
            people,
            others,
        })
    }
}

impl RenderOnce for Credits {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let pad = theme.metrics.pad;
        let unfolded = window.use_keyed_state(self.key, cx, |_, _| false);
        let expanded = *unfolded.read(cx);
        let long = self.people.len() + self.others.len() > ROWS + SPARE;
        let shown = match long && !expanded {
            true => ROWS,
            false => usize::MAX,
        };
        // those with a page come first and so are the ones a fold keeps
        let named = shown.saturating_sub(self.people.len());
        let people = self
            .people
            .into_iter()
            .take(shown)
            .enumerate()
            .map(|(index, person)| {
                let Person {
                    name,
                    roles,
                    id,
                    portrait,
                } = person;
                let avatar = match portrait {
                    Some(portrait) => Avatar::new(Some(portrait))
                        .size(theme.metrics.thumb)
                        .into_any_element(),
                    None => Initials::new(name.clone(), theme.metrics.thumb).into_any_element(),
                };
                div()
                    .id(("song-credit", index))
                    // The link role comes from `Link`. The name is the credit's and its roles
                    // follow as the description.
                    .aria_label(name.clone())
                    .aria_description(roles.clone())
                    .flex()
                    .items_center()
                    .min_w_0()
                    .gap_3()
                    .px(pad)
                    .py(pad / 2.)
                    .rounded(theme.radius)
                    .cursor_pointer()
                    .child(avatar)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .tails()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(ui::ClippedText::new("name", name)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(theme.text(Text::Small))
                                    .text_color(theme.muted_foreground)
                                    .child(ui::ClippedText::new("roles", roles)),
                            ),
                    )
                    .link(Destination::Artist(id.text().into()))
                    .glowed(theme.secondary_hover)
                    .on_hover({
                        let peek = Peek::Artist(id);
                        move |resting, _, cx| rest(peek.clone(), Spot::Link, *resting, cx)
                    })
            });
        let others = self
            .others
            .into_iter()
            .take(named)
            .enumerate()
            .map(|(index, line)| {
                let names = SharedString::from(line.names.join(", "));
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap_0p5()
                    .px(pad)
                    .py(pad / 2.)
                    .child(
                        div()
                            .id(("song-credit-names", index))
                            .role(Role::Label)
                            .aria_value(names.clone())
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .child(names),
                    )
                    .child(
                        div()
                            .id(("song-credit-roles", index))
                            .role(Role::Label)
                            .aria_value(line.roles.clone())
                            .min_w_0()
                            .text_size(theme.text(Text::Small))
                            .text_color(theme.muted_foreground)
                            .child(line.roles),
                    )
            });

        div()
            .id("song-credits")
            .role(Role::Group)
            .aria_label(t!("song-credits"))
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                div()
                    .pb_2()
                    .child(Rail::head("song-credits-heading", t!("song-credits"))),
            )
            // the rows pad themselves for their hover, so they step out by as much and their
            // text lines up with the heading
            .child(
                div()
                    .flex()
                    .flex_col()
                    .mx(-pad)
                    .children(people)
                    .children(others),
            )
            .when(long, |this| {
                this.child(
                    div().flex().pt_1().child(
                        unfold("song-credits-more", expanded)
                            // the label lines up with the names above rather than the button's edge
                            .ml(-SMALL_INSET)
                            .on_click(move |_, _, cx| {
                                unfolded.update(cx, |unfolded, cx| {
                                    *unfolded = !*unfolded;
                                    cx.notify();
                                });
                            }),
                    ),
                )
            })
    }
}

/// One person in the credits, with the roles they hold: in one section as `credit_rows` reads
/// them, and on the whole song once `whole` has joined the sections.
struct CreditRow {
    /// The section the person is first credited in.
    section: CreditSection,
    name: String,
    /// The translated roles, each once.
    roles: Vec<String>,
    id: Option<ItemId>,
}

/// Joins the credits a provider lists once per role into one row per person and section,
/// sections in display order and people in the order the provider first names them.
fn credit_rows(credits: &[Credit]) -> Vec<CreditRow> {
    let mut people: Vec<(CreditSection, &str, Option<&ItemId>, Vec<&str>)> = Vec::new();
    for credit in credits {
        let section = credit.section();
        let role = credit.role.as_str();
        match people
            .iter_mut()
            // Two people of one name stay apart when the provider tells them apart by id.
            .find(|(at, name, id, _)| {
                *at == section
                    && name.eq_ignore_ascii_case(&credit.name)
                    && match (*id, credit.id.as_ref()) {
                        (Some(known), Some(new)) => known == new,
                        _ => true,
                    }
            }) {
            Some((_, _, id, roles)) => {
                *id = id.or(credit.id.as_ref());
                if !role.is_empty() && !roles.contains(&role) {
                    roles.push(role);
                }
            }
            None => people.push((
                section,
                &credit.name,
                credit.id.as_ref(),
                (!role.is_empty()).then_some(role).into_iter().collect(),
            )),
        }
    }
    people.sort_by_key(|(section, ..)| *section);
    people
        .into_iter()
        .map(|(section, name, id, roles)| CreditRow {
            section,
            name: name.to_owned(),
            // Two spellings of one role, such as `Mixer` and `Mixing engineer`, show once.
            roles: roles
                .into_iter()
                .map(role_label)
                .fold(Vec::new(), |mut shown, label| {
                    if !shown.contains(&label) {
                        shown.push(label);
                    }
                    shown
                }),
            id: id.cloned(),
        })
        .collect()
}

/// Joins the rows of someone credited in several sections into one, which keeps their place in
/// the first and takes the roles of the others after its own.
fn whole(rows: Vec<CreditRow>) -> Vec<CreditRow> {
    let mut joined: Vec<CreditRow> = Vec::with_capacity(rows.len());
    for row in rows {
        let same = joined.iter_mut().find(|known| match (&known.id, &row.id) {
            (Some(known), Some(new)) => known == new,
            (None, None) => known.name.eq_ignore_ascii_case(&row.name),
            _ => false,
        });
        match same {
            Some(known) => {
                for role in row.roles {
                    if !known.roles.contains(&role) {
                        known.roles.push(role);
                    }
                }
            }
            None => joined.push(row),
        }
    }
    joined
}

/// The heading of a credits section.
fn section_key(section: CreditSection) -> &'static str {
    match section {
        CreditSection::Performance => "song-credits-performance",
        CreditSection::Writing => "song-credits-writing",
        CreditSection::Production => "song-credits-production",
        CreditSection::Source => "song-credits-sources",
    }
}

/// A role in the user's language when Sonora knows it, and as the provider wrote it otherwise,
/// which for Apple Music is already the storefront's language.
fn role_label(role: &str) -> String {
    let key = match role.to_ascii_lowercase().as_str() {
        "main artist" | "primary artist" => "song-role-main-artist",
        "featured artist" => "song-role-featured-artist",
        "performer" => "song-role-performer",
        "remixer" => "song-role-remixer",
        "actor" => "song-role-actor",
        "conductor" => "song-role-conductor",
        "orchestra" => "song-role-orchestra",
        "composer" => "song-role-composer",
        "lyricist" => "song-role-lyricist",
        "writer" | "songwriter" => "song-role-writer",
        "arranger" => "song-role-arranger",
        "producer" => "song-role-producer",
        "co-producer" | "co producer" => "song-role-co-producer",
        "mixer" | "mixing engineer" => "song-role-mixing-engineer",
        "mastering engineer" => "song-role-mastering-engineer",
        "recording engineer" => "song-role-recording-engineer",
        "engineer" => "song-role-engineer",
        "publisher" | "music publisher" => "song-role-publisher",
        "assistant engineer" => "song-role-assistant-engineer",
        "executive producer" => "song-role-executive-producer",
        "vocalist" | "vocals" | "lead vocalist" => "song-role-vocalist",
        "background vocalist" | "background vocals" => "song-role-background-vocalist",
        "programmer" | "programming" => "song-role-programmer",
        "soloist" => "song-role-soloist",
        "choir" | "chorus" => "song-role-choir",
        "chorus master" => "song-role-chorus-master",
        "concert master" | "concertmaster" => "song-role-concertmaster",
        _ => return role.to_owned(),
    };
    i18n::lookup(key, None).to_string()
}

#[cfg(test)]
mod tests {
    use music::{CreditSection, ItemId};

    use super::{CreditRow, whole};

    fn row(section: CreditSection, name: &str, role: &str, id: Option<&str>) -> CreditRow {
        CreditRow {
            section,
            name: name.to_owned(),
            roles: vec![role.to_owned()],
            id: id.map(ItemId::provider),
        }
    }

    #[test]
    fn someone_credited_in_two_sections_is_listed_once() {
        let rows = whole(vec![
            row(CreditSection::Performance, "Ada", "Performer", Some("a")),
            row(CreditSection::Writing, "Ada", "Writer", Some("a")),
            row(CreditSection::Writing, "Bo", "Writer", None),
            row(CreditSection::Production, "bo", "Producer", None),
            // a namesake with a page of their own is someone else
            row(CreditSection::Production, "Bo", "Producer", Some("b")),
        ]);

        let listed: Vec<_> = rows
            .iter()
            .map(|row| (row.name.as_str(), row.roles.join(", ")))
            .collect();
        assert_eq!(
            listed,
            [
                ("Ada", "Performer, Writer".to_owned()),
                ("Bo", "Writer, Producer".to_owned()),
                ("Bo", "Producer".to_owned()),
            ]
        );
    }
}
