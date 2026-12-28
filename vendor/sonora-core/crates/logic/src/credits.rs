//! Who made a song, as its page lists them: each person once, grouped under what they did.

use music::{ArtistRef, Credit, CreditSection, ItemId};

/// What somebody did on a song.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Role {
    /// One with words of its own, as the Fluent key of the desktop app.
    Known(&'static str),
    /// Any other, as the provider wrote it.
    Named(String),
}

/// Somebody credited on a song. `id` is set when they have a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    pub id: Option<ItemId>,
}

/// Everyone credited with the same roles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub roles: Vec<Role>,
    pub people: Vec<Person>,
}

/// One person with the roles they hold, in one section and later on the whole song.
struct Row {
    /// The section the person is first credited in.
    section: CreditSection,
    name: String,
    /// Each role once.
    roles: Vec<Role>,
    id: Option<ItemId>,
}

impl Role {
    fn of(role: &str) -> Self {
        Self::Known(match role.to_ascii_lowercase().as_str() {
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
            _ => return Self::Named(role.to_owned()),
        })
    }

    /// What a credit that names no role says by its section alone.
    fn of_section(section: CreditSection) -> Self {
        Self::Known(match section {
            CreditSection::Performance => "song-credits-performance",
            CreditSection::Writing => "song-credits-writing",
            CreditSection::Production => "song-credits-production",
            CreditSection::Source => "song-credits-sources",
        })
    }
}

/// Everyone who made a song by `artists`, for which the provider lists `credits`, grouped by what
/// they did in the order the credits first name it. Empty when that would only repeat the one
/// artist the page names already.
pub fn groups(artists: &[ArtistRef], credits: &[Credit]) -> Vec<Group> {
    let mut rows = by_section(credits);
    // A provider that names its people without ids, as Apple Music and YouTube do, still
    // links the track's own artists to their pages.
    for row in rows.iter_mut().filter(|row| row.id.is_none()) {
        row.id = artists
            .iter()
            .find(|artist| artist.name.eq_ignore_ascii_case(&row.name))
            .and_then(|artist| artist.id.clone());
    }
    // The track's own artists lead the performers, also when the provider lists only
    // writers, sources or session players.
    let role = Role::Known(match rows.is_empty() {
        true => "song-performed-by",
        false => "song-role-main-artist",
    });
    let missing: Vec<Row> = artists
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
        .map(|artist| Row {
            section: CreditSection::Performance,
            name: artist.name.clone(),
            roles: vec![role.clone()],
            id: artist.id.clone(),
        })
        .collect();
    rows.splice(0..0, missing);

    // A credit without a role says what it is before the rows of one person join, or its
    // section would be lost among their other roles.
    for row in rows.iter_mut().filter(|row| row.roles.is_empty()) {
        row.roles.push(Role::of_section(row.section));
    }
    let rows = whole(rows);
    let repeats = matches!(
        rows.as_slice(),
        [row] if row.section == CreditSection::Performance && row.roles.len() <= 1
    );
    if repeats {
        return Vec::new();
    }
    let mut groups: Vec<Group> = Vec::new();
    for Row {
        name, roles, id, ..
    } in rows
    {
        let person = Person { name, id };
        match groups.iter_mut().find(|group| group.roles == roles) {
            Some(group) => group.people.push(person),
            None => groups.push(Group {
                roles,
                people: vec![person],
            }),
        }
    }
    groups
}

/// Joins the credits a provider lists once per role into one row per person and section,
/// sections in display order and people in the order the provider first names them.
fn by_section(credits: &[Credit]) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for credit in credits {
        let section = credit.section();
        // Two people of one name stay apart when the provider tells them apart by id.
        let known = rows.iter_mut().find(|row| {
            row.section == section
                && row.name.eq_ignore_ascii_case(&credit.name)
                && match (&row.id, &credit.id) {
                    (Some(known), Some(new)) => known == new,
                    _ => true,
                }
        });
        let row = match known {
            Some(row) => row,
            None => {
                rows.push(Row {
                    section,
                    name: credit.name.clone(),
                    roles: Vec::new(),
                    id: None,
                });
                rows.last_mut().expect("it was just pushed")
            }
        };
        row.id = row.id.take().or_else(|| credit.id.clone());
        // Two spellings of one role, such as `Mixer` and `Mixing engineer`, are one.
        let role = Role::of(&credit.role);
        if !credit.role.is_empty() && !row.roles.contains(&role) {
            row.roles.push(role);
        }
    }
    rows.sort_by_key(|row| row.section);
    rows
}

/// Joins the rows of someone credited in several sections into one, which keeps their place in
/// the first and takes the roles of the others after its own.
fn whole(rows: Vec<Row>) -> Vec<Row> {
    let mut joined: Vec<Row> = Vec::with_capacity(rows.len());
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

#[cfg(test)]
mod tests {
    use super::*;

    fn credit(name: &str, role: &str, id: Option<&str>) -> Credit {
        Credit {
            name: name.into(),
            role: role.into(),
            id: id.map(ItemId::provider),
            section: None,
        }
    }

    fn artist(name: &str, id: Option<&str>) -> ArtistRef {
        ArtistRef {
            name: name.into(),
            id: id.map(ItemId::provider),
            ..ArtistRef::default()
        }
    }

    fn listed(groups: &[Group]) -> Vec<(Vec<String>, Vec<&str>)> {
        groups
            .iter()
            .map(|group| {
                let roles = group.roles.iter().map(|role| match role {
                    Role::Known(key) => key.trim_start_matches("song-").to_owned(),
                    Role::Named(name) => name.clone(),
                });
                let people = group.people.iter().map(|person| person.name.as_str());
                (roles.collect(), people.collect())
            })
            .collect()
    }

    #[test]
    fn someone_credited_in_two_sections_is_listed_once() {
        let groups = groups(
            &[artist("Ada", Some("a"))],
            &[
                credit("Bo", "Mixer", None),
                credit("Ada", "Performer", Some("a")),
                credit("bo", "Mixing engineer", None),
                credit("Bo", "Writer", None),
                credit("Ada", "Writer", Some("a")),
                // a namesake with a page of their own is someone else
                credit("Bo", "Theremin", Some("b")),
            ],
        );
        let roles = |roles: &[&str]| roles.iter().map(|role| role.to_string()).collect();
        assert_eq!(
            listed(&groups),
            [
                (roles(&["role-performer", "role-writer"]), vec!["Ada"]),
                (roles(&["Theremin"]), vec!["Bo"]),
                (roles(&["role-writer", "role-mixing-engineer"]), vec!["Bo"]),
            ]
        );
    }

    #[test]
    fn the_songs_artists_lead_and_lend_their_pages() {
        let artists = [artist("Ada", Some("a")), artist("Cy", Some("c"))];
        let made = groups(&artists, &[credit("ada", "Producer", None)]);
        assert_eq!(made[0].people[0].id, Some(ItemId::provider("a")));
        assert_eq!(made[0].roles.len(), 2);
        assert_eq!(made[1].people[0].name, "Cy");

        // nothing but the one artist the page names already
        assert!(groups(&artists[..1], &[]).is_empty());
        assert_eq!(groups(&artists, &[])[0].people.len(), 2);
    }
}
