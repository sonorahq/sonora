//! On-demand translations of the visible lyrics. Provider hits stay in their original language.

use std::collections::HashMap;
use std::mem::DropGuard;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use gpui::{AppContext as _, Context, Task};
use music::Lyrics as Sheet;
use sha2::{Digest as _, Sha256};
use tokio::task::AbortHandle;

use super::{Lyrics, LyricsState, join, translate};
use crate::{AppSettings, Io, LyricTranslator, Network, Outcome, Toast, Toasts};

const KEYCHAIN_URL: &str = "sonora://deepl";

/// Shared between the panel and Now Playing so the same sheet is only sent once.
pub(super) struct Translation {
    provider: LyricTranslator,
    target: String,
    task: Option<Task<()>>,
    /// A blank entry keeps the place of an instrumental or unchanged line. An empty
    /// vector means a lookup failed or missed offline, so redraws must not retry it.
    lines: Option<Vec<String>>,
}

/// Repeated lines such as choruses share one request slot. Blanks never leave the app.
struct Lines {
    unique: Vec<String>,
    slots: Vec<Option<usize>>,
}

impl Translation {
    pub(super) fn new(settings: &AppSettings) -> Self {
        Self {
            provider: settings.lyric_translator(),
            target: settings.lyric_translation_target(),
            task: None,
            lines: None,
        }
    }

    pub(super) fn configure(&mut self, settings: &AppSettings) -> bool {
        let target = settings.lyric_translation_target();
        let provider = settings.lyric_translator();
        let changed = self.target != target || self.provider != provider;
        self.target = target;
        self.provider = provider;
        changed
    }
}

impl Lyrics {
    /// Invalidates the pending request and the layout measurements of the previous sheet.
    pub(super) fn reset_translation(&mut self) {
        self.translation.task = None;
        self.translation.lines = None;
        self.revision = self.revision.wrapping_add(1);
    }

    /// One translation per primary verse or plain-text line, in source order.
    pub fn translations(&self) -> &[String] {
        self.translation.lines.as_deref().unwrap_or_default()
    }

    /// Wait for the winning lyric source. Prefetching the next song never submits its lyrics.
    pub fn needs_translation(&self) -> bool {
        self.translation.provider != LyricTranslator::Off
            && self.translation.lines.is_none()
            && self.translation.task.is_none()
            && self.saving_deepl_key.is_none()
            && (self.settled || self.picked)
            && self.state == LyricsState::Ready
            && self.current().is_some()
    }

    /// Called when a lyrics sheet is on screen. Local files respect the online lookup
    /// preference even if another track has already enabled translations.
    pub fn request_translation(&mut self, cx: &mut Context<Self>) {
        if !self.needs_translation() {
            return;
        }
        let Some(hit) = self.current() else { return };
        let sheet = hit.lyrics.clone();
        let online = !self.offline
            && !Network::lost(cx)
            && self
                .following
                .as_ref()
                .is_some_and(|id| self.online(id, cx));
        let provider = self.translation.provider;
        let target = self.translation.target.clone();
        let io = self.io.clone();
        self.translation.task = Some(cx.spawn(async move |this, cx| {
            let result = lookup(sheet, provider, target, online, io, cx).await;
            this.update(cx, |this, cx| {
                this.translation.task = None;
                match result {
                    Ok(lines) => {
                        if lines.iter().any(|line| !line.is_empty()) {
                            this.revision = this.revision.wrapping_add(1);
                        }
                        this.translation.lines = Some(lines);
                    }
                    Err(error) => {
                        this.translation.lines = Some(Vec::new());
                        this.translation_failed(error, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// A retry only applies to the song and settings that raised this message.
    fn translation_failed(&self, error: anyhow::Error, cx: &mut Context<Self>) {
        let message = match error.downcast_ref::<translate::DeepLError>() {
            Some(translate::DeepLError::Missing) => "toast-lyrics-deepl-missing",
            Some(translate::DeepLError::Rejected) => "toast-lyrics-deepl-rejected",
            Some(translate::DeepLError::Quota) => "toast-lyrics-deepl-quota",
            None => "toast-lyrics-translation-failed",
        };
        let revision = self.revision;
        let lyrics = cx.weak_entity();
        let toast = Toast::new(Outcome::Failed, message).action("trouble-retry", move |cx| {
            lyrics
                .update(cx, |this, cx| {
                    if this.revision == revision {
                        this.reset_translation();
                        cx.notify();
                    }
                })
                .ok();
        });
        Toasts::post(toast, cx);
    }

    /// Stores the listener's own key only in the system keychain. Nothing is written to TOML.
    pub fn set_deepl_key(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        if self.saving_deepl_key.is_some() {
            return;
        }
        let (save, success) = match key {
            Some(key) if key.trim().is_empty() => return,
            Some(key) => (
                cx.write_credentials(KEYCHAIN_URL, "DeepL", key.trim().as_bytes()),
                "toast-lyrics-key-saved",
            ),
            None => (
                cx.delete_credentials(KEYCHAIN_URL),
                "toast-lyrics-key-removed",
            ),
        };
        if self.translation.provider == LyricTranslator::DeepL {
            self.reset_translation();
        }
        self.saving_deepl_key = Some(cx.spawn(async move |this, cx| {
            let toast = match save.await {
                Ok(()) => Toast::new(Outcome::Done, success),
                Err(_) => Toast::new(Outcome::Failed, "toast-lyrics-key-failed"),
            };
            this.update(cx, |this, cx| {
                this.saving_deepl_key = None;
                Toasts::post(toast, cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

impl Lines {
    fn new(sheet: &Sheet) -> Self {
        let mut unique = Vec::new();
        let mut indices = HashMap::new();
        let mut slot = |line: &str| {
            let line = line.trim();
            if line.is_empty() || !line.chars().any(char::is_alphanumeric) {
                return None;
            }
            if let Some(&index) = indices.get(line) {
                return Some(index);
            }
            let index = unique.len();
            indices.insert(line.to_owned(), index);
            unique.push(line.to_owned());
            Some(index)
        };
        let slots = match sheet {
            Sheet::Synced { lines } => lines.iter().map(|line| slot(&line.text)).collect(),
            Sheet::Plain { text, .. } => text.lines().map(slot).collect(),
        };
        Self { unique, slots }
    }

    /// Cache the unique lines by exact content, provider and language. Edited lyrics
    /// invalidate the cache without storing original text, song IDs or API keys in the key.
    fn cache_key(&self, provider: LyricTranslator, target: &str) -> String {
        let name = match provider {
            LyricTranslator::Google => "google",
            LyricTranslator::DeepL => "deepl",
            LyricTranslator::Off => "off",
        };
        let mut hash = Sha256::new();
        for text in std::iter::once(target).chain(self.unique.iter().map(String::as_str)) {
            hash.update((text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        }
        let digest = URL_SAFE_NO_PAD.encode(hash.finalize());
        format!("lyrics-translation/v1/{name}/{digest}")
    }

    fn align(self, answer: &[String]) -> Result<Vec<String>> {
        ensure!(answer.len() == self.unique.len(), "misaligned translation");
        Ok(self
            .slots
            .into_iter()
            .map(|slot| match slot {
                Some(index) if self.unique[index] != answer[index] => answer[index].clone(),
                _ => String::new(),
            })
            .collect())
    }
}

/// A cache hit never needs network access or a keychain prompt.
async fn lookup(
    sheet: Sheet,
    provider: LyricTranslator,
    target: String,
    online: bool,
    io: Io,
    cx: &mut gpui::AsyncApp,
) -> Result<Vec<String>> {
    let cache = storage::Cache::standard();
    let reader = cache.clone();
    let locale = target.clone();
    let (lines, key, cached) = cx
        .background_spawn(async move {
            let lines = Lines::new(&sheet);
            let key = lines.cache_key(provider, &locale);
            let cached = reader
                .read(&key, |s| serde_json::from_str::<Vec<String>>(s).ok())
                .inspect_err(|error| log::warn!("lyrics: cannot read translation: {error:#}"))
                .ok()
                .flatten()
                .flatten()
                .filter(|answer| answer.len() == lines.unique.len());
            (lines, key, cached)
        })
        .await;
    if let Some(cached) = cached {
        return lines.align(&cached);
    }
    if !online || lines.unique.is_empty() {
        return Ok(Vec::new());
    }
    let credential = match provider {
        LyricTranslator::DeepL => cx
            .update(|cx| cx.read_credentials(KEYCHAIN_URL))
            .await?
            .map(|(_, bytes)| String::from_utf8(bytes))
            .transpose()?,
        _ => None,
    };
    let request = io.spawn(async move {
        let answer = translate::translate(provider, &target, &lines.unique, credential).await?;
        let aligned = lines.align(&answer)?;
        Ok((answer, aligned))
    });
    let _abort = DropGuard::new(request.abort_handle(), |handle: AbortHandle| handle.abort());
    let (answer, aligned) = join(request).await?;
    cx.background_spawn(async move {
        let saved = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if let Ok(value) = serde_json::to_string(&answer)
            && let Err(error) = cache.write(&key, &value, saved as i64)
        {
            log::warn!("lyrics: cannot cache translation: {error:#}");
        }
    })
    .await;
    Ok(aligned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use music::LyricsLine;

    #[test]
    fn repeated_lines_and_breaks_keep_their_slots_in_both_formats() {
        let text = "Rain falls\n\n♪\nSun\n Rain falls \n";
        let synced = Sheet::Synced {
            lines: text
                .lines()
                .map(|text| LyricsLine {
                    text: text.to_owned(),
                    ..LyricsLine::default()
                })
                .collect(),
        };
        let plain = Sheet::Plain {
            text: text.to_owned(),
            romanized: None,
        };
        for sheet in [plain, synced] {
            let lines = Lines::new(&sheet);
            assert_eq!(lines.unique, ["Rain falls", "Sun"]);
            assert_eq!(
                lines.align(&["Chove".into(), "Sun".into()]).unwrap(),
                ["Chove", "", "", "", "Chove"]
            );
        }
    }

    #[test]
    fn translation_cache_is_specific_to_text_language_and_service() {
        let song = |text: &str| {
            Lines::new(&Sheet::Plain {
                text: text.into(),
                romanized: None,
            })
        };
        let lines = song("One\nTwo");
        let key = lines.cache_key(LyricTranslator::DeepL, "pt-BR");
        assert_ne!(key, lines.cache_key(LyricTranslator::Google, "pt-BR"));
        assert_ne!(key, lines.cache_key(LyricTranslator::DeepL, "pt-PT"));
        assert_ne!(
            key,
            song("One\nThree").cache_key(LyricTranslator::DeepL, "pt-BR")
        );
        assert!(lines.align(&["Um".into()]).is_err());
    }
}
