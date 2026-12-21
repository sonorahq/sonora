use music::{Lyrics, LyricsLine};

/// Every text of a sheet a translation goes with, in the order `fill` hands translations back:
/// each line, followed by its background lanes. Plain lyrics give one text per line.
pub fn texts(lyrics: &Lyrics) -> Vec<String> {
    match lyrics {
        Lyrics::Plain { text, .. } => text.lines().map(str::to_owned).collect(),
        Lyrics::Synced { lines } => lines
            .iter()
            .flat_map(|line| {
                std::iter::once(line.text.clone())
                    .chain(line.secondary.iter().map(|lane| lane.text.clone()))
            })
            .collect(),
    }
}

/// Gives each text `texts` listed the translation at the same place, leaving out translations
/// that read the same as their line. Fewer translations than texts, none at all included, clear
/// the rest.
pub fn fill(lyrics: &mut Lyrics, translated: Vec<String>) {
    let mut translated = translated.into_iter();
    match lyrics {
        Lyrics::Plain {
            text,
            translated: into,
            ..
        } => {
            let lines: Vec<String> = text
                .lines()
                .map(|line| kept(line, translated.next()).unwrap_or_default())
                .collect();
            *into = lines
                .iter()
                .any(|line| !line.is_empty())
                .then(|| lines.join("\n"));
        }
        Lyrics::Synced { lines } => {
            let mut filled: Vec<LyricsLine> = lines.to_vec();
            for line in &mut filled {
                line.translated = kept(&line.text, translated.next());
                for lane in &mut line.secondary {
                    lane.translated = kept(&lane.text, translated.next());
                }
            }
            *lines = filled.into();
        }
    }
}

/// The translations `lyrics` carries, in the order `texts` lists its texts and blank where a text
/// has none, so `fill` puts them back on a sheet with the same texts.
pub fn translations(lyrics: &Lyrics) -> Vec<String> {
    match lyrics {
        Lyrics::Plain {
            text, translated, ..
        } => {
            let mut given = translated.as_deref().unwrap_or_default().lines();
            text.lines()
                .map(|_| given.next().unwrap_or_default().to_owned())
                .collect()
        }
        Lyrics::Synced { lines } => lines
            .iter()
            .flat_map(|line| {
                std::iter::once(line.translated.clone().unwrap_or_default()).chain(
                    line.secondary
                        .iter()
                        .map(|lane| lane.translated.clone().unwrap_or_default()),
                )
            })
            .collect(),
    }
}

/// A translation worth showing under `original`: one that says something the line does not.
fn kept(original: &str, translated: Option<String>) -> Option<String> {
    translated.filter(|text| !text.trim().is_empty() && text.trim() != original.trim())
}

#[cfg(test)]
mod tests {
    use music::LyricsLane;

    use super::*;

    #[test]
    fn translations_land_on_their_lines_and_lanes() {
        let mut sheet = Lyrics::Synced {
            lines: vec![
                LyricsLine {
                    text: "君の名前を呼んだ".to_owned(),
                    secondary: vec![LyricsLane {
                        text: "呼んだ".to_owned(),
                        ..LyricsLane::default()
                    }],
                    ..LyricsLine::default()
                },
                LyricsLine {
                    text: "OK".to_owned(),
                    ..LyricsLine::default()
                },
            ]
            .into(),
        };
        assert_eq!(texts(&sheet), ["君の名前を呼んだ", "呼んだ", "OK"]);
        fill(
            &mut sheet,
            vec!["Llamé tu nombre".into(), "Llamé".into(), "OK".into()],
        );
        let Lyrics::Synced { lines } = &sheet else {
            unreachable!()
        };
        assert_eq!(lines[0].translated.as_deref(), Some("Llamé tu nombre"));
        assert_eq!(lines[0].secondary[0].translated.as_deref(), Some("Llamé"));
        assert_eq!(lines[1].translated, None);

        fill(&mut sheet, Vec::new());
        let Lyrics::Synced { lines } = &sheet else {
            unreachable!()
        };
        assert!(lines.iter().all(|line| line.translated.is_none()));
    }

    #[test]
    fn plain_translations_keep_one_line_per_line() {
        let mut sheet = Lyrics::Plain {
            text: "夜明けまで\n\nOK".to_owned(),
            romanized: None,
            translated: None,
        };
        fill(
            &mut sheet,
            vec!["Hasta el amanecer".into(), String::new(), "OK".into()],
        );
        let Lyrics::Plain { translated, .. } = &sheet else {
            unreachable!()
        };
        assert_eq!(translated.as_deref(), Some("Hasta el amanecer\n\n"));
    }

    #[test]
    fn translations_give_back_what_fill_put_on_a_synced_sheet() {
        let mut sheet = Lyrics::Synced {
            lines: vec![
                LyricsLine {
                    text: "君の名前を呼んだ".to_owned(),
                    secondary: vec![LyricsLane {
                        text: "呼んだ".to_owned(),
                        ..LyricsLane::default()
                    }],
                    ..LyricsLine::default()
                },
                LyricsLine {
                    text: "OK".to_owned(),
                    ..LyricsLine::default()
                },
            ]
            .into(),
        };
        fill(
            &mut sheet,
            vec!["Llamé tu nombre".into(), "Llamé".into(), "OK".into()],
        );

        let given = translations(&sheet);

        assert_eq!(given, ["Llamé tu nombre", "Llamé", ""]);
        let mut bare = sheet.clone();
        fill(&mut bare, Vec::new());
        fill(&mut bare, given);
        assert_eq!(bare, sheet);
    }

    #[test]
    fn translations_give_back_what_fill_put_on_a_plain_sheet() {
        let mut sheet = Lyrics::Plain {
            text: "夜明けまで\n\nOK\nもう一度".to_owned(),
            romanized: None,
            translated: None,
        };
        fill(
            &mut sheet,
            vec![
                "Hasta el amanecer".into(),
                String::new(),
                "OK".into(),
                "Otra vez".into(),
            ],
        );

        let given = translations(&sheet);

        assert_eq!(given, ["Hasta el amanecer", "", "", "Otra vez"]);
        let mut bare = sheet.clone();
        fill(&mut bare, Vec::new());
        assert!(translations(&bare).iter().all(String::is_empty));
        fill(&mut bare, given);
        assert_eq!(bare, sheet);
    }

    #[test]
    fn filling_keeps_a_romanization_on_either_sheet() {
        let romanized = Some(music::RomanizedText {
            text: "yoake".to_owned(),
            ..Default::default()
        });
        let mut synced = Lyrics::Synced {
            lines: vec![LyricsLine {
                text: "夜明け".to_owned(),
                romanized: romanized.clone(),
                ..LyricsLine::default()
            }]
            .into(),
        };
        let mut plain = Lyrics::Plain {
            text: "夜明け".to_owned(),
            romanized: romanized.clone(),
            translated: None,
        };

        fill(&mut synced, vec!["Amanecer".into()]);
        fill(&mut plain, vec!["Amanecer".into()]);

        let Lyrics::Synced { lines } = &synced else {
            unreachable!()
        };
        assert_eq!(lines[0].romanized, romanized);
        assert_eq!(lines[0].translated.as_deref(), Some("Amanecer"));
        let Lyrics::Plain {
            romanized: kept,
            translated,
            ..
        } = &plain
        else {
            unreachable!()
        };
        assert_eq!(*kept, romanized);
        assert_eq!(translated.as_deref(), Some("Amanecer"));
    }
}
