use std::future::{Future, poll_fn};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde_json::Value;

use crate::Language;

/// The endpoint Chrome's translation extension asks, which needs no key. Google does not document
/// it, so it may change or start refusing without notice.
const ENDPOINT: &str = "https://clients5.google.com/translate_a/t";
/// DeepL API endpoints for Free (`:fx` keys) and Pro accounts.
const DEEPL_FREE_ENDPOINT: &str = "https://api-free.deepl.com/v2/translate";
const DEEPL_PRO_ENDPOINT: &str = "https://api.deepl.com/v2/translate";
/// Maximum number of texts DeepL accepts in a single translate request.
const DEEPL_BATCH_LIMIT: usize = 50;
/// How long one request may take, since the shared client sets no timeout.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Which translation backend translates a song's lyrics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Engine {
    #[default]
    Google,
    DeepL {
        api_key: String,
    },
}

impl Engine {
    /// Cache key version prefix so translations from different engines are kept apart.
    pub fn cache_version(&self) -> &'static str {
        match self {
            Self::Google => "google/1",
            Self::DeepL { .. } => "deepl/1",
        }
    }
}

/// Permission for a translation job to start requests. Revocation is shared by its clones.
#[derive(Clone, Debug, Default)]
pub struct Permission(Arc<Mutex<bool>>);

/// Translates lyrics through Google Translate.
pub struct Translator {
    http: reqwest::Client,
}

impl Permission {
    /// Stops the job from starting another request; a request already started cannot be recalled.
    pub fn revoke(&self) {
        *self.0.lock().unwrap_or_else(|error| error.into_inner()) = true;
    }

    /// Whether this job has been stopped; an unavailable permission fails closed.
    pub fn is_revoked(&self) -> bool {
        self.0.lock().map_or(true, |revoked| *revoked)
    }

    /// Orders every poll of a request against revocation; no lock is held across an await.
    async fn run<F: Future>(&self, request: F) -> Result<F::Output> {
        let mut request = std::pin::pin!(request);
        poll_fn(|cx| {
            let revoked = match self.0.lock() {
                Ok(revoked) => revoked,
                Err(_) => {
                    return Poll::Ready(Err(anyhow::anyhow!("translation permission unavailable")));
                }
            };
            if *revoked {
                return Poll::Ready(Err(anyhow::anyhow!("translation is no longer allowed")));
            }
            request.as_mut().poll(cx).map(Ok)
        })
        .await
    }
}

impl Translator {
    /// Sends every request through `http`.
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }

    /// Translates `lines` into `into` through Google Translate.
    pub async fn translate(
        &self,
        lines: &[&str],
        into: Language,
        permission: &Permission,
    ) -> Result<Vec<String>> {
        self.translate_with(&Engine::Google, lines, into, permission)
            .await
    }

    /// Translates `lines` into `into` using `engine`, answering one line for each line given.
    /// A blank line stays blank and a line sung again is translated once. Revoking `permission`
    /// prevents any further request from starting, but cannot recall one already started.
    pub async fn translate_with(
        &self,
        engine: &Engine,
        lines: &[&str],
        into: Language,
        permission: &Permission,
    ) -> Result<Vec<String>> {
        let (unique, places) = unique(lines);
        let mut translated = Vec::new();
        if !unique.is_empty() {
            translated = match engine {
                Engine::Google => {
                    let song = self.ask(&[&unique.join("\n")], into, permission).await?;
                    let whole: Option<Vec<String>> = song
                        .first()
                        .map(|text| text.lines().map(|line| line.trim().to_owned()).collect())
                        .filter(|whole: &Vec<String>| whole.len() == unique.len());
                    match whole {
                        Some(whole) => whole,
                        None => self.ask(&unique, into, permission).await?,
                    }
                }
                Engine::DeepL { api_key } => {
                    self.ask_deepl(api_key, &unique, into, permission).await?
                }
            };
            anyhow::ensure!(
                translated.len() == unique.len(),
                "translator answered {} of {} lines",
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

    /// Translates `texts` through the DeepL API in batches of up to [`DEEPL_BATCH_LIMIT`].
    async fn ask_deepl(
        &self,
        api_key: &str,
        texts: &[&str],
        into: Language,
        permission: &Permission,
    ) -> Result<Vec<String>> {
        let key = api_key.trim();
        anyhow::ensure!(!key.is_empty(), "deepl api key is empty");
        let target = into
            .deepl_code()
            .with_context(|| format!("deepl does not support target language {}", into.tag()))?;
        let endpoint = deepl_endpoint(key);
        let mut all = Vec::with_capacity(texts.len());
        for chunk in texts.chunks(DEEPL_BATCH_LIMIT) {
            let body = serde_json::json!({
                "text": chunk,
                "target_lang": target,
            });
            let request = self
                .http
                .post(endpoint)
                .header("Authorization", format!("DeepL-Auth-Key {key}"))
                .json(&body)
                .timeout(TIMEOUT);
            let answer: Value = permission
                .run(async { request.send().await })
                .await?
                .context("cannot reach deepl")?
                .error_for_status()?
                .json()
                .await
                .context("cannot read the deepl answer")?;
            let batch =
                deepl_translations(&answer).context("deepl answered in an unknown shape")?;
            anyhow::ensure!(
                batch.len() == chunk.len(),
                "deepl answered {} of {} lines",
                batch.len(),
                chunk.len()
            );
            all.extend(batch);
        }
        Ok(all)
    }

    /// Asks for each of `texts` in `into`, from whatever language Google finds them written in.
    async fn ask(
        &self,
        texts: &[&str],
        into: Language,
        permission: &Permission,
    ) -> Result<Vec<String>> {
        let form: Vec<(&str, &str)> = texts.iter().map(|text| ("q", *text)).collect();
        let request = self
            .http
            .post(ENDPOINT)
            .query(&[
                ("client", "dict-chrome-ex"),
                ("sl", "auto"),
                ("tl", into.code()),
            ])
            .form(&form)
            .timeout(TIMEOUT);
        let answer: Value = permission
            .run(async { request.send().await })
            .await?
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

/// DeepL Free keys end in `:fx`; all other keys use the Pro endpoint.
fn deepl_endpoint(api_key: &str) -> &'static str {
    match api_key.trim().ends_with(":fx") {
        true => DEEPL_FREE_ENDPOINT,
        false => DEEPL_PRO_ENDPOINT,
    }
}

/// The translated lines from a DeepL `/v2/translate` JSON response.
fn deepl_translations(answer: &Value) -> Option<Vec<String>> {
    answer
        .get("translations")?
        .as_array()?
        .iter()
        .map(|entry| entry.get("text")?.as_str().map(str::to_owned))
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
    fn revoked_permission_blocks_the_next_request() {
        use std::future::Future as _;
        use std::task::{Context, Poll, Waker};

        let permission = Permission::default();
        let sends = std::cell::Cell::new(0);
        let mut cx = Context::from_waker(Waker::noop());
        let mut first = std::pin::pin!(permission.run(async { sends.set(sends.get() + 1) }));
        assert!(matches!(first.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
        permission.revoke();
        let mut second = std::pin::pin!(permission.run(async { sends.set(sends.get() + 1) }));
        assert!(matches!(second.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
        assert_eq!(sends.get(), 1);
    }

    #[test]
    fn revocation_stops_a_pending_request_before_it_is_polled_again() {
        use std::future::Future as _;
        use std::task::{Context, Poll, Waker};

        let permission = Permission::default();
        let polls = std::cell::Cell::new(0);
        let request = std::future::poll_fn(|_| {
            polls.set(polls.get() + 1);
            Poll::<()>::Pending
        });
        let mut guarded = std::pin::pin!(permission.run(request));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(guarded.as_mut().poll(&mut cx).is_pending());
        permission.revoke();
        assert!(matches!(
            guarded.as_mut().poll(&mut cx),
            Poll::Ready(Err(_))
        ));
        assert_eq!(polls.get(), 1);
    }

    #[test]
    fn revocation_is_ordered_after_an_in_progress_dispatch() {
        let permission = Permission::default();
        let dispatch = permission.clone();
        let checking = permission.clone();
        let (entered, entered_rx) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            use std::future::Future as _;
            use std::task::{Context, Poll, Waker};

            let request = std::future::poll_fn(|_| {
                assert!(matches!(
                    checking.0.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                ));
                entered.send(()).unwrap();
                release_rx.recv().unwrap();
                Poll::Ready(())
            });
            let mut guarded = std::pin::pin!(dispatch.run(request));
            assert!(matches!(
                guarded
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop())),
                Poll::Ready(Ok(()))
            ));
        });
        entered_rx.recv().unwrap();
        let revoke = permission.clone();
        let cancel = std::thread::spawn(move || revoke.revoke());
        release.send(()).unwrap();
        worker.join().unwrap();
        cancel.join().unwrap();
        assert!(permission.is_revoked());
    }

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

    #[test]
    fn deepl_endpoint_picks_free_or_pro_from_key_suffix() {
        assert_eq!(deepl_endpoint("abc-123:fx"), DEEPL_FREE_ENDPOINT);
        assert_eq!(deepl_endpoint("abc-123:fx "), DEEPL_FREE_ENDPOINT);
        assert_eq!(deepl_endpoint("abc-123"), DEEPL_PRO_ENDPOINT);
    }

    #[test]
    fn deepl_answers_give_one_translation_per_text() {
        let answer = json!({
            "translations": [
                { "detected_source_language": "JA", "text": "Called your name" },
                { "detected_source_language": "JA", "text": "Until dawn" }
            ]
        });
        assert_eq!(
            deepl_translations(&answer),
            Some(vec!["Called your name".to_owned(), "Until dawn".to_owned(),])
        );
        assert_eq!(deepl_translations(&json!({"message": "error"})), None);
    }
}
