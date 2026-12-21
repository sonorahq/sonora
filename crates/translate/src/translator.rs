use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde_json::Value;

use crate::Language;

/// The endpoint Chrome's translation extension asks, which needs no key. Google does not document
/// it, so it may change or start refusing without notice.
const ENDPOINT: &str = "https://clients5.google.com/translate_a/t";
/// How long one request may take, since the shared client sets no timeout.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Translates lyrics through Google Translate.
pub struct Translator {
    http: reqwest::Client,
}

impl Translator {
    /// Sends every request through `http`.
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }

    /// Translates `lines` into `into`, answering one line for each line given. The whole song goes
    /// in one request, so each line is read next to the ones around it. When the answer comes back
    /// with another number of lines, each line is asked for on its own instead, all in a second
    /// request. A blank line stays blank and a line sung again is translated once. Once `allowed`
    /// turns false no further request goes out, which a running task cannot promise on its own.
    pub async fn translate(
        &self,
        lines: &[&str],
        into: Language,
        allowed: &AtomicBool,
    ) -> Result<Vec<String>> {
        let (unique, places) = unique(lines);
        let mut translated = Vec::new();
        if !unique.is_empty() {
            let song = self.ask(&[&unique.join("\n")], into, allowed).await?;
            let whole: Option<Vec<String>> = song
                .first()
                .map(|text| text.lines().map(|line| line.trim().to_owned()).collect())
                .filter(|whole: &Vec<String>| whole.len() == unique.len());
            translated = match whole {
                Some(whole) => whole,
                None => self.ask(&unique, into, allowed).await?,
            };
            anyhow::ensure!(
                translated.len() == unique.len(),
                "google translate answered {} of {} lines",
                translated.len(),
                unique.len()
            );
        }
        Ok(places
            .iter()
            .map(|place| {
                place
                    .map(|at| polish(unique[at], &translated[at]))
                    .unwrap_or_default()
            })
            .collect())
    }

    /// Asks for each of `texts` in `into`, from whatever language Google finds them written in.
    async fn ask(
        &self,
        texts: &[&str],
        into: Language,
        allowed: &AtomicBool,
    ) -> Result<Vec<String>> {
        anyhow::ensure!(
            allowed.load(Ordering::Acquire),
            "translation is no longer allowed"
        );
        let form: Vec<(&str, &str)> = texts.iter().map(|text| ("q", *text)).collect();
        let answer: Value = self
            .http
            .post(ENDPOINT)
            .query(&[
                ("client", "dict-chrome-ex"),
                ("sl", "auto"),
                ("tl", into.code()),
            ])
            .form(&form)
            .timeout(TIMEOUT)
            .send()
            .await
            .context("cannot reach google translate")?
            .error_for_status()?
            .json()
            .await
            .context("cannot read the google translate answer")?;
        translations(&answer).context("google translate answered in an unknown shape")
    }
}

/// The translations in an answer: one `[text, detected language]` pair for each text asked for.
fn translations(answer: &Value) -> Option<Vec<String>> {
    answer
        .as_array()?
        .iter()
        .map(|pair| match pair {
            Value::Array(pair) => pair.first()?.as_str().map(str::to_owned),
            Value::String(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// The lines worth translating, each once, in the order they first come, and where each of
/// `lines` finds its translation among them, `None` for a blank line.
fn unique<'a>(lines: &[&'a str]) -> (Vec<&'a str>, Vec<Option<usize>>) {
    let mut unique: Vec<&str> = Vec::new();
    let places = lines
        .iter()
        .map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            Some(match unique.iter().position(|seen| *seen == line) {
                Some(at) => at,
                None => {
                    unique.push(line);
                    unique.len() - 1
                }
            })
        })
        .collect();
    (unique, places)
}

/// Makes a translated line look like a lyric line: no full stop unless its line had one, and a
/// capital first letter unless its line starts in lower case.
fn polish(original: &str, translated: &str) -> String {
    let ellipsis = translated.ends_with("..");
    let unstopped = match translated.strip_suffix(['.', '。']) {
        Some(bare) if !ellipsis && !original.ends_with(['.', '。']) => bare,
        _ => translated,
    };
    let lowered = original
        .chars()
        .find(|letter| letter.is_alphabetic())
        .is_some_and(char::is_lowercase);
    let mut letters = unstopped.chars();
    match (lowered, letters.next()) {
        (false, Some(first)) => first.to_uppercase().chain(letters).collect(),
        _ => unstopped.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_line_sung_again_is_translated_once() {
        let (unique, places) = unique(&["Hola", "", "Adiós ", "Hola"]);
        assert_eq!(unique, ["Hola", "Adiós"]);
        assert_eq!(places, [Some(0), None, Some(1), Some(0)]);
    }

    #[test]
    fn answers_give_one_translation_per_text() {
        let answer = json!([["llamó tu nombre", "ja"], ["Éramos jóvenes", "en"]]);
        assert_eq!(
            translations(&answer),
            Some(vec![
                "llamó tu nombre".to_owned(),
                "Éramos jóvenes".to_owned()
            ])
        );
        assert_eq!(
            translations(&json!(["Hola"])),
            Some(vec!["Hola".to_owned()])
        );
        assert_eq!(translations(&json!({"error": 1})), None);
    }

    #[test]
    fn translated_lines_read_like_lyric_lines() {
        assert_eq!(
            polish("君の名前を呼んだ", "llamó tu nombre."),
            "Llamó tu nombre"
        );
        assert_eq!(
            polish("I called your name.", "Llamé tu nombre."),
            "Llamé tu nombre."
        );
        assert_eq!(polish("and then", "y entonces..."), "y entonces...");
        assert_eq!(
            polish("I called your name", "君の名前を呼んだ。"),
            "君の名前を呼んだ"
        );
    }
}
