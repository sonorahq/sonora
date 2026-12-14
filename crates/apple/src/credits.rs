//! A song's credits as Apple's `/songs/{id}/credits` lists them for the web player's credits
//! sheet: categories of people, each with the roles they held, already in the storefront's
//! language.

use music::{Credit, CreditSection};
use serde::Deserialize;

/// The categories of an answer, such as `performer` or `composer-and-lyrics`.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Answer {
    data: Vec<Category>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Category {
    attributes: CategoryAttributes,
    relationships: CategoryRelationships,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CategoryAttributes {
    kind: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CategoryRelationships {
    #[serde(rename = "credit-artists")]
    credit_artists: People,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct People {
    data: Vec<Person>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Person {
    attributes: PersonAttributes,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PersonAttributes {
    name: String,
    role_names: Vec<String>,
}

/// Reads an answer into one credit per person and role. A credit carries no id, since Apple
/// names its people by identities that are not artist pages.
pub(crate) fn credits(body: &str) -> Vec<Credit> {
    let answer: Answer = serde_json::from_str(body).unwrap_or_default();
    let mut credits = Vec::new();
    for category in answer.data {
        let section = match category.attributes.kind.as_str() {
            "performer" => CreditSection::Performance,
            "composer-and-lyrics" => CreditSection::Writing,
            "production-and-engineering" => CreditSection::Production,
            other => CreditSection::of(other),
        };
        for person in category.relationships.credit_artists.data {
            let PersonAttributes { name, role_names } = person.attributes;
            if name.trim().is_empty() {
                continue;
            }
            let roles = match role_names.is_empty() {
                true => vec![String::new()],
                false => role_names,
            };
            credits.extend(roles.into_iter().map(|role| Credit {
                name: name.clone(),
                role,
                id: None,
                section: Some(section),
            }));
        }
    }
    credits
}
