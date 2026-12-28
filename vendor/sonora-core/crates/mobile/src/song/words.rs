//! The desktop's own English for what a song's page names by a key of its translations.

use logic::credits::Role;

/// What the credits call `roles`, one after another.
pub(super) fn roles(roles: &[Role]) -> String {
    let words: Vec<&str> = roles
        .iter()
        .map(|role| match role {
            Role::Known(key) => known(key),
            Role::Named(name) => name,
        })
        .collect();
    words.join(", ")
}

fn known(key: &'static str) -> &'static str {
    match key {
        "song-performed-by" => "Performed by",
        "song-credits-performance" => "Performers",
        "song-credits-writing" => "Composition & lyrics",
        "song-credits-production" => "Production & engineering",
        "song-credits-sources" => "Sources",
        "song-role-main-artist" => "Main artist",
        "song-role-featured-artist" => "Featured artist",
        "song-role-performer" => "Performer",
        "song-role-remixer" => "Remixer",
        "song-role-actor" => "Actor",
        "song-role-conductor" => "Conductor",
        "song-role-orchestra" => "Orchestra",
        "song-role-composer" => "Composer",
        "song-role-lyricist" => "Lyricist",
        "song-role-writer" => "Writer",
        "song-role-arranger" => "Arranger",
        "song-role-producer" => "Producer",
        "song-role-co-producer" => "Co-producer",
        "song-role-mixing-engineer" => "Mixing engineer",
        "song-role-mastering-engineer" => "Mastering engineer",
        "song-role-recording-engineer" => "Recording engineer",
        "song-role-engineer" => "Engineer",
        "song-role-publisher" => "Publisher",
        "song-role-assistant-engineer" => "Assistant engineer",
        "song-role-executive-producer" => "Executive producer",
        "song-role-vocalist" => "Vocals",
        "song-role-background-vocalist" => "Background vocals",
        "song-role-programmer" => "Programming",
        "song-role-soloist" => "Soloist",
        "song-role-choir" => "Choir",
        "song-role-chorus-master" => "Chorus master",
        "song-role-concertmaster" => "Concertmaster",
        other => other,
    }
}

/// The name of the language `code` stands for, or the code of one Sonora has no word for.
pub(super) fn language(code: &str) -> &str {
    match code {
        "ar" => "Arabic",
        "de" => "German",
        "en" => "English",
        "es" => "Spanish",
        "fr" => "French",
        "hi" => "Hindi",
        "it" => "Italian",
        "ja" => "Japanese",
        "ko" => "Korean",
        "pt" => "Portuguese",
        "ru" => "Russian",
        "tr" => "Turkish",
        "uk" => "Ukrainian",
        "zh" => "Chinese",
        "zxx" => "No linguistic content",
        other => other,
    }
}
