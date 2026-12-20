use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{Context, Entity, Task};
use music::LyricsHit;
use sha2::{Digest as _, Sha256};
use translate::{Language, Translator};

use crate::{AppSettings, Io, Lyrics, join};

/// How many translated songs the cache keeps.
const KEEP: usize = 2000;
/// Names the translator in the key a translation is kept under, so a translation made another
/// way is never taken for one of its own.
const VERSION: &str = "google/1";
/// How long a song whose translation failed waits before it is asked for again, so an endpoint
/// that refuses for a while is not asked over and over.
const RETRY: Duration = Duration::from_secs(60);

/// Translates the lyrics on screen into the listener's language through Google Translate, when
/// they ask for it. The song playing is translated first, then the next one in the queue, and
/// every translation is kept in the cache, so a song asks once.
pub struct Translations {
    lyrics: Entity<Lyrics>,
    settings: Entity<AppSettings>,
    io: Io,
    translator: Arc<Translator>,
    store: storage::Cache,
    working: Option<Working>,
    /// Translations made or read back this session, by the key of their job.
    held: HashMap<String, Vec<String>>,
    /// When each job that failed did, so it is not asked for again before `RETRY` has passed.
    failed: HashMap<String, Instant>,
    /// The lyrics revision a translation was last looked at for, and the language it goes into,
    /// so the sheet coming back translated does not start another.
    started: Option<(u64, Option<Language>)>,
}

/// A sheet to translate: its texts in the order `translate::texts` lists them, the language
/// they go into, and the key the translation is kept under.
#[derive(Clone)]
struct Job {
    texts: Vec<String>,
    into: Language,
    key: String,
}

/// The translation running, and the key of its job.
struct Working {
    key: String,
    _task: Task<()>,
}

impl Translations {
    /// Follows the lyrics on screen and the translation settings from now on.
    pub fn new(
        lyrics: Entity<Lyrics>,
        settings: Entity<AppSettings>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&lyrics, |this, _, cx| this.follow(cx)).detach();
        cx.observe(&settings, |this, _, cx| this.follow(cx))
            .detach();
        Self {
            lyrics,
            settings,
            io,
            translator: Arc::new(Translator::new(music::tls::client())),
            store: storage::Cache::standard(),
            working: None,
            held: HashMap::new(),
            failed: HashMap::new(),
            started: None,
        }
    }

    /// The interface languages lyrics can be translated into.
    pub fn languages() -> impl Iterator<Item = i18n::Language> {
        i18n::Language::ALL
            .into_iter()
            .filter(|language| Language::from_tag(language.id()).is_some())
    }

    /// Translates the sheet on screen, then the next song's, while translation is on and Sonora
    /// is not offline.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings.read(cx);
        if !settings.translated_lyrics() || settings.offline_mode() {
            self.working = None;
            self.started = None;
            self.failed.clear();
            return;
        }
        let locale = settings
            .translation_language()
            .unwrap_or_else(i18n::language);
        let target = Language::from_tag(locale.id());
        let lyrics = self.lyrics.read(cx);
        let revision = lyrics.revision();
        if self.started != Some((revision, target)) {
            self.started = Some((revision, target));
            if let Some(shown) = lyrics.current().map(|hit| hit.lyrics.clone()) {
                let spoken = spoken(lyrics.hits());
                self.show(&shown, spoken.as_deref(), target, cx);
            }
        }
        self.look_ahead(target, cx);
    }

    /// Translates the sheet on screen, or takes any translation off it when no language is asked
    /// for or a source says the song is in that language already, so its lyrics are not sent.
    fn show(
        &mut self,
        shown: &music::Lyrics,
        spoken: Option<&str>,
        target: Option<Language>,
        cx: &mut Context<Self>,
    ) {
        let texts = translate::texts(shown);
        let wanted = target.filter(|into| !spoken.is_some_and(|tag| into.wrote(tag)));
        let Some(into) = wanted else {
            self.working = None;
            return self.put(&texts, Vec::new(), cx);
        };
        let job = Job::new(texts, into);
        if let Some(translations) = self.held.get(&job.key).cloned() {
            return self.put(&job.texts, translations, cx);
        }
        // the next song's translation goes on as this song's once it starts playing
        if self.waits(&job.key)
            || self
                .working
                .as_ref()
                .is_some_and(|working| working.key == job.key)
        {
            return;
        }
        // a translation into the language asked for before goes, rather than wait under it
        self.put(&job.texts, Vec::new(), cx);
        self.start(job, cx);
    }

    /// Translates the next song's sheet while nothing else is being translated, so it shows
    /// translated as soon as the song starts.
    fn look_ahead(&mut self, target: Option<Language>, cx: &mut Context<Self>) {
        if self.working.is_some() {
            return;
        }
        let Some(into) = target else {
            return;
        };
        let Some(hits) = self.lyrics.read(cx).upcoming(cx) else {
            return;
        };
        if spoken(hits).is_some_and(|tag| into.wrote(&tag)) {
            return;
        }
        let job = Job::new(translate::texts(&hits[0].lyrics), into);
        if self.waits(&job.key) || self.held.contains_key(&job.key) {
            return;
        }
        self.start(job, cx);
    }

    /// Translates `job`, from the cache when it holds it and through Google otherwise, in place
    /// of any translation running, and puts it up when the sheet on screen is the one it is for.
    fn start(&mut self, job: Job, cx: &mut Context<Self>) {
        let translator = self.translator.clone();
        let store = self.store.clone();
        let asking = self.io.spawn({
            let job = job.clone();
            async move { translate_or_recall(&job, &translator, &store).await }
        });
        let key = job.key.clone();
        let task = cx.spawn(async move |this, cx| {
            let finished = join(asking).await;
            this.update(cx, |this, cx| {
                if this
                    .working
                    .as_ref()
                    .is_some_and(|working| working.key == job.key)
                {
                    this.working = None;
                }
                match finished {
                    Ok(translations) => {
                        this.held.insert(job.key.clone(), translations.clone());
                        this.put(&job.texts, translations, cx);
                    }
                    Err(error) => {
                        log::warn!("translation: cannot translate the lyrics: {error:#}");
                        this.failed.insert(job.key.clone(), Instant::now());
                    }
                }
                this.follow(cx);
            })
            .ok();
        });
        self.working = Some(Working { key, _task: task });
    }

    /// Whether the job under `key` failed too recently to be asked for again.
    fn waits(&self, key: &str) -> bool {
        self.failed
            .get(key)
            .is_some_and(|failed| failed.elapsed() < RETRY)
    }

    /// Gives the sheet on screen `translations`, as long as it still reads `texts`. No
    /// translations take off any it has.
    fn put(&mut self, texts: &[String], translations: Vec<String>, cx: &mut Context<Self>) {
        self.lyrics
            .update(cx, |lyrics, cx| lyrics.translated(texts, translations, cx));
    }
}

impl Job {
    fn new(texts: Vec<String>, into: Language) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(VERSION);
        hasher.update([0]);
        hasher.update(into.tag());
        for text in &texts {
            hasher.update([0]);
            hasher.update(text);
        }
        let key = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Self { texts, into, key }
    }
}

/// The translation of `job`: the one kept in the cache when there is one, or a new one from
/// Google, which is kept. The cache is read and written on blocking threads, off the runtime.
async fn translate_or_recall(
    job: &Job,
    translator: &Translator,
    store: &storage::Cache,
) -> anyhow::Result<Vec<String>> {
    let reading = {
        let (store, key) = (store.clone(), job.key.clone());
        tokio::task::spawn_blocking(move || store.translation(&key))
    };
    let kept = reading
        .await?
        .inspect_err(|error| log::warn!("translation: cannot read the cache: {error:#}"))
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_str::<Vec<String>>(&value).ok());
    if let Some(kept) = kept {
        return Ok(kept);
    }
    let lines: Vec<&str> = job.texts.iter().map(String::as_str).collect();
    let translations = translator.translate(&lines, job.into).await?;
    let stored = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64);
    let value = serde_json::to_string(&translations)?;
    let (store, key) = (store.clone(), job.key.clone());
    tokio::task::spawn_blocking(move || {
        if let Err(error) = store.keep_translation(&key, stored, &value, KEEP) {
            log::warn!("translation: cannot keep the translation: {error:#}");
        }
    });
    Ok(translations)
}

/// The language a song's lyrics are in, from the first of its answers whose source says.
fn spoken(hits: &[LyricsHit]) -> Option<String> {
    hits.iter().find_map(|hit| hit.language.clone())
}
