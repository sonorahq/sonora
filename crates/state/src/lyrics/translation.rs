//! On-demand translations of the visible lyrics. Provider hits stay in their original language.

use std::collections::HashMap;
use std::mem::DropGuard;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use gpui::{App, AppContext as _, Context, Task};
use music::Lyrics as Sheet;
use sha2::{Digest as _, Sha256};
use tokio::task::AbortHandle;

use super::{Lyrics, LyricsState, join, translate};
use crate::{AppSettings, Io, LyricTranslator, Network, Outcome, Toast, Toasts};

const KEYCHAIN_URL: &str = "sonora://deepl";

/// Shared between the panel and Now Playing so the same sheet is only sent once.
pub(super) struct Translation {
    provider: LyricTranslator,
    target: &'static str,
    revision: u64,
    state: TranslationState,
}

/// A disconnected sheet waits for the network. Other failures wait for an explicit retry.
enum TranslationState {
    Idle,
    Loading { _task: Task<()> },
    WaitingForNetwork,
    Ready(Vec<String>),
    Failed { toast: usize },
}

impl TranslationState {
    /// Only DeepL needs to wait for an outstanding credential change.
    fn can_start(&self, provider: LyricTranslator, key_busy: bool) -> bool {
        matches!(self, Self::Idle)
            && match provider {
                LyricTranslator::Off => false,
                LyricTranslator::DeepL => !key_busy,
                LyricTranslator::Google => true,
            }
    }

    /// A successful lookup or a provider error must not trigger another request on reconnect.
    fn reconnected(&mut self) -> bool {
        if matches!(self, Self::WaitingForNetwork) {
            *self = Self::Idle;
            return true;
        }
        false
    }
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
            revision: 0,
            state: TranslationState::Idle,
        }
    }

    /// Returns true when the current sheet needs a new translation.
    pub(super) fn configure(&mut self, settings: &AppSettings) -> bool {
        let provider = settings.lyric_translator();
        if provider == LyricTranslator::Off && self.provider == provider {
            return false;
        }
        let target = settings.lyric_translation_target();
        let changed = self.target != target || self.provider != provider;
        self.target = target;
        self.provider = provider;
        changed
    }
}

impl Lyrics {
    /// Drop any pending request and invalidate the annotations, leaving the source sheet alone.
    pub(super) fn reset_translation(&mut self, cx: &mut App) {
        // A repeated failure would otherwise reuse the old toast and its stale Retry action.
        if let TranslationState::Failed { toast } = self.translation.state {
            Toasts::close(toast, cx);
        }
        self.translation.state = TranslationState::Idle;
        self.translation.revision = self.translation.revision.wrapping_add(1);
    }

    pub fn translation_revision(&self) -> u64 {
        self.translation.revision
    }

    /// Only a visible sheet should issue the deferred request.
    pub(crate) fn resume_translation(&mut self, cx: &mut Context<Self>) {
        if self.translation.state.reconnected() {
            cx.notify();
        }
    }

    /// One translation per primary verse or plain-text line, in source order.
    pub fn translations(&self) -> &[String] {
        match &self.translation.state {
            TranslationState::Ready(lines) => lines,
            _ => &[],
        }
    }

    /// Wait for the winning lyric source. Prefetching the next song never submits its lyrics.
    pub fn needs_translation(&self) -> bool {
        self.translation
            .state
            .can_start(self.translation.provider, self.deepl_key_busy())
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
        let allowed = !self.offline
            && self
                .following
                .as_ref()
                .is_some_and(|id| self.online(id, cx));
        let provider = self.translation.provider;
        let target = self.translation.target;
        let io = self.io.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = lookup(sheet, provider, target, allowed, io, cx).await;
            this.update(cx, |this, cx| {
                this.translation.state = match result {
                    Ok(Some(lines)) => {
                        if !lines.is_empty() {
                            this.translation.revision = this.translation.revision.wrapping_add(1);
                        }
                        TranslationState::Ready(lines)
                    }
                    Ok(None) => TranslationState::WaitingForNetwork,
                    Err(error) if Network::lost(cx) && interrupted(&error) => {
                        TranslationState::WaitingForNetwork
                    }
                    Err(error) => TranslationState::Failed {
                        toast: this.translation_failed(error, cx),
                    },
                };
                cx.notify();
            })
            .ok();
        });
        self.translation.state = TranslationState::Loading { _task: task };
    }

    /// A retry only applies to the song and settings that raised this message.
    fn translation_failed(&self, error: anyhow::Error, cx: &mut Context<Self>) -> usize {
        let message = match error.downcast_ref::<translate::DeepLError>() {
            Some(translate::DeepLError::Missing) => "toast-lyrics-deepl-missing",
            Some(translate::DeepLError::Rejected) => "toast-lyrics-deepl-rejected",
            Some(translate::DeepLError::Quota) => "toast-lyrics-deepl-quota",
            None => "toast-lyrics-translation-failed",
        };
        let revision = self.translation.revision;
        let lyrics = cx.weak_entity();
        let toast = Toast::new(Outcome::Failed, message).action("trouble-retry", move |cx| {
            lyrics
                .update(cx, |this, cx| {
                    if this.translation.revision == revision {
                        this.reset_translation(cx);
                        cx.notify();
                    }
                })
                .ok();
        });
        Toasts::post(toast, cx)
    }

    pub fn deepl_key_busy(&self) -> bool {
        self.saving_deepl_key.is_some()
    }

    /// Only acknowledge the draft once the keychain has committed the change.
    pub fn set_deepl_key(
        &mut self,
        key: Option<&str>,
        on_success: impl FnOnce(&mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.deepl_key_busy() {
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
            self.reset_translation(cx);
        }
        self.saving_deepl_key = Some(cx.spawn(async move |this, cx| {
            let saved = save.await;
            this.update(cx, |this, cx| {
                this.saving_deepl_key = None;
                let toast = match saved {
                    Ok(()) => {
                        on_success(cx);
                        Toast::new(Outcome::Done, success)
                    }
                    Err(_) => Toast::new(Outcome::Failed, "toast-lyrics-key-failed"),
                };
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
        let name = provider.id();
        let mut hash = Sha256::new();
        for text in std::iter::once(target).chain(self.unique.iter().map(String::as_str)) {
            hash.update((text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        }
        let digest = URL_SAFE_NO_PAD.encode(hash.finalize());
        format!("lyrics-translation/v1/{name}/{digest}")
    }

    /// Keep empty slots for unchanged lines only when another line has an annotation.
    fn align(self, answer: &[String]) -> Result<Vec<String>> {
        ensure!(answer.len() == self.unique.len(), "misaligned translation");
        let aligned: Vec<_> = self
            .slots
            .into_iter()
            .map(|slot| match slot {
                Some(index) if self.unique[index] != answer[index] => answer[index].clone(),
                _ => String::new(),
            })
            .collect();
        match aligned.iter().all(String::is_empty) {
            true => Ok(Vec::new()),
            false => Ok(aligned),
        }
    }
}

/// A machine without a working keyring can still use a DeepL environment key.
/// Platform errors may include credential details, so keep the warning generic.
fn deepl_key(
    read: Result<Option<(String, Vec<u8>)>>,
    environment: impl Iterator<Item = String>,
) -> Option<String> {
    let stored = match read {
        Ok(None) => None,
        Ok(Some((_, bytes))) => String::from_utf8(bytes).ok(),
        Err(_) => {
            log::warn!("lyrics: could not read the DeepL key from the system keychain");
            None
        }
    };
    stored
        .into_iter()
        .chain(environment)
        .find(|key| !key.trim().is_empty())
}

/// A connection lost during I/O can be retried. Provider and response errors cannot.
fn interrupted(error: &anyhow::Error) -> bool {
    error.is::<tokio::time::error::Elapsed>()
        || error.downcast_ref::<reqwest::Error>().is_some_and(|error| {
            error.is_connect() || error.is_timeout() || error.is_body() || error.is_request()
        })
}

/// A cache hit never needs network access or a keychain prompt. Only a cache miss
/// blocked by a lost connection returns None, so only that case waits for recovery.
async fn lookup(
    sheet: Sheet,
    provider: LyricTranslator,
    target: &'static str,
    allowed: bool,
    io: Io,
    cx: &mut gpui::AsyncApp,
) -> Result<Option<Vec<String>>> {
    let cache = storage::Cache::standard();
    let reader = cache.clone();
    let (lines, key, cached) = cx
        .background_spawn(async move {
            let lines = Lines::new(&sheet);
            let key = lines.cache_key(provider, target);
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
        return lines.align(&cached).map(Some);
    }
    if !allowed || lines.unique.is_empty() {
        return Ok(Some(Vec::new()));
    }
    // The connection may have come back while the cache was being read.
    if cx.update(|cx| Network::lost(cx)) {
        return Ok(None);
    }
    let credential = match provider {
        LyricTranslator::DeepL => {
            let read = cx.update(|cx| cx.read_credentials(KEYCHAIN_URL)).await;
            // The system prompt can stay open while the network goes away.
            if cx.update(|cx| Network::lost(cx)) {
                return Ok(None);
            }
            deepl_key(
                read,
                ["DEEPL_AUTH_KEY", "DEEPL_API_KEY"]
                    .into_iter()
                    .filter_map(|name| std::env::var(name).ok()),
            )
        }
        _ => None,
    };
    let request = io.spawn(async move {
        let answer = translate::translate(provider, target, &lines.unique, credential).await?;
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
    Ok(Some(aligned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use music::LyricsLine;

    #[test]
    fn switching_to_google_during_a_key_write_does_not_delay_the_sheet() {
        let sheet = TranslationState::Idle;
        assert!(!sheet.can_start(LyricTranslator::DeepL, true));
        assert!(sheet.can_start(LyricTranslator::Google, true));
        assert!(!sheet.can_start(LyricTranslator::Off, true));
        assert!(sheet.can_start(LyricTranslator::DeepL, false));
        assert!(!TranslationState::Ready(vec![]).can_start(LyricTranslator::Google, false));
    }

    #[tokio::test]
    async fn a_timeout_can_wait_for_reconnection_but_a_provider_rejection_cannot() {
        let timeout = tokio::time::timeout(std::time::Duration::ZERO, std::future::pending::<()>())
            .await
            .unwrap_err();
        assert!(interrupted(
            &anyhow::Error::new(timeout).context("translation timed out")
        ));
        assert!(!interrupted(&translate::DeepLError::Quota.into()));
        assert!(!interrupted(&translate::DeepLError::Rejected.into()));
    }

    #[test]
    fn reconnect_retries_only_the_deferred_sheet_once() {
        let mut deferred = TranslationState::WaitingForNetwork;
        assert!(deferred.reconnected());
        assert!(matches!(deferred, TranslationState::Idle));
        assert!(!deferred.reconnected());

        let mut cached = TranslationState::Ready(vec!["Chove".into()]);
        assert!(!cached.reconnected());
        assert!(matches!(cached, TranslationState::Ready(lines) if lines == ["Chove"]));
        assert!(!TranslationState::Failed { toast: 1 }.reconnected());
    }

    #[test]
    fn keyring_failure_falls_back_to_the_first_usable_environment_key() {
        let environment = || [String::new(), "fallback".into()].into_iter();
        let unavailable = Err(anyhow::anyhow!("keyring unavailable"));
        assert_eq!(
            deepl_key(unavailable, environment()).as_deref(),
            Some("fallback")
        );
        let stored = Ok(Some(("DeepL".into(), b"stored".to_vec())));
        assert_eq!(deepl_key(stored, environment()).as_deref(), Some("stored"));
        assert!(deepl_key(Ok(None), std::iter::empty()).is_none());
    }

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
            assert!(Lines::new(&sheet).align(&lines.unique).unwrap().is_empty());
            assert!(
                Lines::new(&sheet)
                    .align(&[String::new(), "Sun".into()])
                    .unwrap()
                    .is_empty()
            );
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
