use logic::credits::groups;
use music::{ArtistRef, Credit};

use super::*;

#[test]
fn a_description_comes_apart_into_what_can_be_pressed() {
    let text = " Drop at 1:23, buy at https://example.com/a. 9:59 \n";
    let parts = described(text, Duration::from_secs(200));
    let joined: String = parts
        .iter()
        .map(|part| match part {
            DescriptionPart::Text { text }
            | DescriptionPart::Link { text, .. }
            | DescriptionPart::Moment { text, .. } => text.as_str(),
        })
        .collect();
    assert_eq!(joined, text.trim());
    assert_eq!(
        parts[1],
        DescriptionPart::Moment {
            text: "1:23".into(),
            at_ms: 83_000
        }
    );
    assert_eq!(
        parts[3],
        DescriptionPart::Link {
            text: "https://example.com/a".into(),
            url: "https://example.com/a".into()
        }
    );
    assert!(described("  ", Duration::ZERO).is_empty());
}

/// The credits name roles by the keys of the desktop's translations, and one without words here
/// would show as the key itself.
#[test]
fn every_role_the_credits_know_has_words() {
    let roles = [
        "main artist",
        "featured artist",
        "performer",
        "remixer",
        "actor",
        "conductor",
        "orchestra",
        "composer",
        "lyricist",
        "writer",
        "arranger",
        "producer",
        "co-producer",
        "mixer",
        "mastering engineer",
        "recording engineer",
        "engineer",
        "publisher",
        "assistant engineer",
        "executive producer",
        "vocals",
        "background vocals",
        "programming",
        "soloist",
        "choir",
        "chorus master",
        "concertmaster",
    ];
    let credits: Vec<Credit> = roles
        .iter()
        .map(|role| Credit {
            name: role.to_string(),
            role: role.to_string(),
            ..Credit::default()
        })
        .chain(
            [
                music::CreditSection::Performance,
                music::CreditSection::Writing,
                music::CreditSection::Production,
                music::CreditSection::Source,
            ]
            .map(|section| Credit {
                name: format!("{section:?}"),
                section: Some(section),
                ..Credit::default()
            }),
        )
        .collect();
    let artists = [ArtistRef {
        name: "Ada".into(),
        ..ArtistRef::default()
    }];
    let groups = groups(&artists, &credits);
    assert_eq!(groups.len(), roles.len() + 4);
    for group in groups {
        let words = words::roles(&group.roles);
        assert!(!words.contains("song-"), "{words} has no words");
    }
}
