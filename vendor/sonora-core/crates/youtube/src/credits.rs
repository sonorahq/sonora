//! A song's credits as YouTube Music's Song credits dialog lists them. The dialog has a few
//! sections, such as `Written by`, each naming its people one per line.

use music::{Credit, CreditSection, ItemId};
use serde_json::Value;
use ytmusic::{nav::Nav as _, parse::find_renderers};

/// What the dialog of `video_id` is browsed by.
pub(crate) fn browse_id(video_id: &str) -> String {
    format!("MPTC{video_id}")
}

/// Reads the dialog into one credit per person and section. A video without credits answers a
/// dialog with no sections, which reads as none.
pub(crate) fn credits(response: &Value) -> Vec<Credit> {
    find_renderers(response, "dismissableDialogContentSectionRenderer")
        .into_iter()
        .flat_map(|section| {
            let title = section.run_text(&["title"]).unwrap_or_default();
            let (role, section_of) = role(title.trim());
            section.runs(&["subtitle"]).iter().filter_map(move |run| {
                let name = run.str_at(&["text"])?.trim();
                (!name.is_empty()).then(|| Credit {
                    name: name.to_owned(),
                    role: role.clone(),
                    id: run
                        .str_at(&["navigationEndpoint", "browseEndpoint", "browseId"])
                        .map(ItemId::provider),
                    section: Some(section_of),
                })
            })
        })
        .collect()
}

/// The role and section of a dialog section, by the English title YouTube gives it, since the
/// client always asks in English.
fn role(title: &str) -> (String, CreditSection) {
    match title {
        "Performed by" => ("Performer".to_owned(), CreditSection::Performance),
        "Written by" => ("Writer".to_owned(), CreditSection::Writing),
        "Produced by" => ("Producer".to_owned(), CreditSection::Production),
        title if title.ends_with("provided by") => (String::new(), CreditSection::Source),
        title => {
            let role = title.strip_suffix(" by").unwrap_or(title);
            (Credit::role_name(role), CreditSection::of(role))
        }
    }
}
