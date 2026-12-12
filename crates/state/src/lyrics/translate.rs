use std::fmt;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::LyricTranslator;

const GOOGLE_URL: &str = "https://translate.googleapis.com/translate_a/single";
const DEEPL_FREE_URL: &str = "https://api-free.deepl.com/v2/translate";
const DEEPL_PRO_URL: &str = "https://api.deepl.com/v2/translate";
const GOOGLE_BATCH_BYTES: usize = 4_000;
const GOOGLE_MAX_REQUESTS: usize = 32;
const DEEPL_BATCH_LINES: usize = 50;
const MAX_LYRICS_BYTES: usize = 20_000;
const MAX_LYRICS_LINES: usize = 500;
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
const TRANSLATION_TIMEOUT: Duration = Duration::from_secs(35);

/// DeepL failures that the lyrics UI can explain with a localized message.
#[derive(Debug)]
pub(super) enum DeepLError {
    Missing,
    Rejected,
    Quota,
}

/// The DeepL text API accepts multiple independent strings in source order.
#[derive(Serialize)]
struct DeepLRequest<'a> {
    target_lang: &'a str,
    text: &'a [String],
}

/// The DeepL text API returns its translations in request order.
#[derive(Deserialize)]
struct DeepLResponse {
    translations: Vec<DeepLLine>,
}

/// One translated string from DeepL.
#[derive(Deserialize)]
struct DeepLLine {
    text: String,
}

impl fmt::Display for DeepLError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Missing => "DeepL API key is missing",
            Self::Rejected => "DeepL rejected the API key",
            Self::Quota => "DeepL API quota is exhausted",
        })
    }
}

impl std::error::Error for DeepLError {}

/// Translates nonempty lyric lines on the I/O runtime, returning one result in each input slot.
pub(super) async fn translate(
    provider: LyricTranslator,
    target: &str,
    lines: &[String],
    deepl_key: Option<String>,
) -> Result<Vec<String>> {
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    ensure!(
        lines.len() <= MAX_LYRICS_LINES
            && lines.iter().map(String::len).sum::<usize>() <= MAX_LYRICS_BYTES,
        "lyrics are too large to translate"
    );
    let client = music::tls::preconfigure(Client::builder())
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .context("cannot create lyrics translation client")?;

    tokio::time::timeout(TRANSLATION_TIMEOUT, async {
        match provider {
            LyricTranslator::Google => {
                drop(deepl_key);
                google(&client, target, lines).await
            }
            LyricTranslator::DeepL => deepl(&client, target, lines, deepl_key).await,
            LyricTranslator::Off => bail!("lyrics translation is disabled"),
        }
    })
    .await
    .context("lyrics translation timed out")?
}

/// Google has a web endpoint that accepts newline-separated text without an API key.
async fn google(client: &Client, target: &str, lines: &[String]) -> Result<Vec<String>> {
    let lines: Vec<_> = lines
        .iter()
        .map(|line| line.trim().replace(['\r', '\n'], " "))
        .collect();
    let mut batches = google_batches(&lines)?;
    batches.reverse();

    let mut translations = Vec::with_capacity(lines.len());
    let mut requests = 0;
    while let Some(batch) = batches.pop() {
        requests += 1;
        ensure!(
            requests <= GOOGLE_MAX_REQUESTS,
            "Google could not keep lyric lines aligned"
        );
        let text = batch.join("\n");
        let request = client.post(GOOGLE_URL).form(&[
            ("client", "gtx"),
            ("sl", "auto"),
            ("tl", target),
            ("dt", "t"),
            ("q", &text),
        ]);
        let response: Value = response_json(request, "Google").await?;
        if let Some(lines) = google_lines(&response, &text, batch.len()) {
            translations.extend(lines);
        } else if batch.len() > 1 {
            // A split preserves each line's slot if Google merged or moved a line break.
            let (left, right) = batch.split_at(batch.len() / 2);
            batches.push(right);
            batches.push(left);
        } else {
            bail!("Google returned an invalid lyric translation");
        }
    }
    Ok(translations)
}

/// Keeps newline-separated Google requests within a byte budget without cutting a lyric line.
fn google_batches(lines: &[String]) -> Result<Vec<&[String]>> {
    let mut batches = Vec::new();
    let mut start = 0;
    let mut size = 0;
    for (index, line) in lines.iter().enumerate() {
        ensure!(
            line.len() <= GOOGLE_BATCH_BYTES,
            "a lyric line is too long to translate with Google"
        );
        let separator = usize::from(index > start);
        if size + separator + line.len() > GOOGLE_BATCH_BYTES {
            batches.push(&lines[start..index]);
            start = index;
            size = line.len();
        } else {
            size += separator + line.len();
        }
    }
    if start < lines.len() {
        batches.push(&lines[start..]);
    }
    Ok(batches)
}

/// Uses both sides of Google's sentence pairs to verify the original line boundaries survived.
fn google_lines(response: &Value, source: &str, count: usize) -> Option<Vec<String>> {
    let mut original = String::new();
    let mut translated = String::new();
    for pair in response.get(0)?.as_array()? {
        let text = pair.get(0)?.as_str()?;
        if count > 1 {
            let input = pair.get(1)?.as_str()?;
            if input.bytes().filter(|&byte| byte == b'\n').count()
                != text.bytes().filter(|&byte| byte == b'\n').count()
            {
                return None;
            }
            original.push_str(input);
        }
        translated.push_str(text);
    }
    let translated = translated.trim();
    if count == 1 {
        return (!translated.is_empty()).then(|| vec![translated.to_owned()]);
    }
    let translations: Vec<_> = translated.lines().map(str::trim).collect();
    (original == source
        && translations.len() == count
        && translations.iter().all(|line| !line.is_empty()))
    .then(|| translations.into_iter().map(str::to_owned).collect())
}

/// Uses the listener's API key and the official endpoint for its subscription.
async fn deepl(
    client: &Client,
    target: &str,
    lines: &[String],
    key: Option<String>,
) -> Result<Vec<String>> {
    let (url, auth) = deepl_auth(key)?;
    let target_lang = deepl_target(target);

    let mut translations = Vec::with_capacity(lines.len());
    for text in lines.chunks(DEEPL_BATCH_LINES) {
        let request = client
            .post(url)
            .header(AUTHORIZATION, auth.clone())
            .json(&DeepLRequest {
                target_lang: &target_lang,
                text,
            });
        let response: DeepLResponse = response_json(request, "DeepL").await?;
        ensure!(
            response.translations.len() == text.len()
                && response
                    .translations
                    .iter()
                    .all(|line| !line.text.trim().is_empty()),
            "DeepL returned an invalid lyric translation"
        );
        translations.extend(
            response
                .translations
                .into_iter()
                .map(|line| line.text.trim().to_owned()),
        );
    }
    Ok(translations)
}

/// Uses the stored key before checking the process environment and marks the auth header sensitive.
fn deepl_auth(key: Option<String>) -> Result<(&'static str, HeaderValue)> {
    let key = key
        .into_iter()
        .chain(
            ["DEEPL_AUTH_KEY", "DEEPL_API_KEY"]
                .into_iter()
                .filter_map(|name| std::env::var(name).ok()),
        )
        .find(|key| !key.trim().is_empty())
        .ok_or(DeepLError::Missing)?;
    let key = key.trim();
    let mut auth = HeaderValue::from_str(&format!("DeepL-Auth-Key {key}"))
        .map_err(|_| DeepLError::Rejected)?;
    auth.set_sensitive(true);
    let url = if key.ends_with(":fx") {
        DEEPL_FREE_URL
    } else {
        DEEPL_PRO_URL
    };
    Ok((url, auth))
}

/// DeepL uses script tags for Chinese and prefers a regional variant for bare English or Portuguese.
fn deepl_target(target: &str) -> String {
    match target.to_ascii_uppercase().as_str() {
        "ZH" | "ZH-CN" => "ZH-HANS".into(),
        "ZH-TW" => "ZH-HANT".into(),
        "EN" => "EN-US".into(),
        "PT" => "PT-BR".into(),
        other => other.into(),
    }
}

/// Checks status and limits the body without exposing service payloads in errors.
async fn response_json<T: DeserializeOwned>(request: RequestBuilder, service: &str) -> Result<T> {
    let mut response = request
        .send()
        .await
        .map_err(reqwest::Error::without_url)
        .with_context(|| format!("cannot reach {service} lyrics translation"))?;
    let status = response.status();
    match status {
        StatusCode::TOO_MANY_REQUESTS => bail!("{service} lyrics translation is rate limited"),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN if service == "DeepL" => {
            return Err(DeepLError::Rejected.into());
        }
        _ if status.as_u16() == 456 && service == "DeepL" => {
            return Err(DeepLError::Quota.into());
        }
        _ if !status.is_success() => bail!("{service} lyrics translation failed (HTTP {status})"),
        _ => {}
    }

    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)
        .with_context(|| format!("cannot read {service} lyrics translation"))?
    {
        ensure!(
            body.len() + chunk.len() <= MAX_RESPONSE_BYTES,
            "{service} lyrics translation response is too large"
        );
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body)
        .map_err(|_| anyhow!("{service} returned an invalid lyrics translation response"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn google_reassembles_sentences_in_each_lyric_line() {
        let response = json!([[
            ["Olá! ", "Hello! "],
            ["Tudo bem?\n", "How are you?\n"],
            ["Sim.", "Yes."]
        ]]);
        assert_eq!(
            google_lines(&response, "Hello! How are you?\nYes.", 2).unwrap(),
            ["Olá! Tudo bem?", "Sim."]
        );
    }

    #[test]
    fn google_rejects_shifted_breaks_even_when_line_count_matches() {
        let response = json!([[
            ["Olá!", "Hello!\n"],
            [" Tudo bem?\nSim.", "How are you? Yes."]
        ]]);
        assert!(google_lines(&response, "Hello!\nHow are you? Yes.", 2).is_none());
    }

    #[test]
    fn google_batch_limit_includes_line_separators() {
        let lines = ["a".repeat(GOOGLE_BATCH_BYTES - 1), "b".to_owned()];
        let batches = google_batches(&lines).unwrap();
        assert_eq!(batches, [&lines[..1], &lines[1..]]);
    }

    #[test]
    fn deepl_uses_regional_and_script_variants() {
        assert_eq!(deepl_target("pt-BR"), "PT-BR");
        assert_eq!(deepl_target("pt-PT"), "PT-PT");
        assert_eq!(deepl_target("zh-TW"), "ZH-HANT");
        assert_eq!(deepl_target("zh-CN"), "ZH-HANS");
    }

    #[test]
    fn deepl_keeps_auth_sensitive_and_uses_the_correct_host() {
        let (url, header) = deepl_auth(Some(" free-test-key:fx ".into())).unwrap();
        assert_eq!(url, DEEPL_FREE_URL);
        assert_eq!(header, "DeepL-Auth-Key free-test-key:fx");
        assert!(header.is_sensitive());
        assert_eq!(
            deepl_auth(Some("pro-test-key".into())).unwrap().0,
            DEEPL_PRO_URL
        );
        assert!(
            deepl_auth(Some("invalid\nkey".into()))
                .unwrap_err()
                .is::<DeepLError>()
        );
    }
}
