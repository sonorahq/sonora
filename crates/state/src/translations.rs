use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{App, Context, Entity, Task};
use music::{LyricsHit, TrackId};
use sha2::{Digest as _, Sha256};
use translate::{Engine, Language, Permission, Translator};

use crate::lyrics::Identity;
use crate::{AppSettings, Io, Lyrics, Session, SessionEvent, TranslationProvider, join};

/// How many translated songs the cache keeps.
const KEEP: usize = 2000;
/// How long a translation that failed waits before each of its retries, so an endpoint that
/// refuses for a while is not asked over and over. After the last one it is not asked again
/// until the sheet, the language or the settings change.
const BACKOFF: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(240),
];
/// How many translations made this session are held in memory. The cache keeps the rest.
const HELD: usize = 16;

/// Translates the lyrics into the listener's language through Google Translate, when they ask
/// for it, whether or not the lyrics are on screen. The song playing is translated first, then the
/// next one in the queue, and the last `KEEP` translations stay in the cache, so a song asks again
/// only once the cache dropped its own.
pub struct Translations {
    lyrics: Entity<Lyrics>,
    settings: Entity<AppSettings>,
    io: Io,
    translator: Arc<Translator>,
    store: storage::Cache,
    controller: Controller<Revoke<Task<()>>>,
    /// Wakes `follow` when the wait of a failed translation ends.
    retry: Option<Task<()>>,
}

/// A sheet to translate: its texts in the order `translate::texts` lists them, the language
/// they go into, the key the translation is kept under, and the sheet it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Job {
    texts: Vec<String>,
    into: Language,
    engine: Engine,
    key: String,
    identity: Identity,
}

/// A sheet that may be translated, as the lyrics hold it right now.
struct Sheet<'a> {
    id: &'a TrackId,
    hit: &'a LyricsHit,
    /// Whether the settings let this track's lyrics go to Google at this moment.
    sendable: bool,
}

/// What the translator decides on: the settings and the lyrics as they are when it looks.
struct Scene<'a> {
    /// Whether the listener asked for translated lyrics.
    translation: bool,
    /// The language to translate into, when there is one.
    target: Option<Language>,
    /// The translation backend configured in settings.
    engine: Engine,
    /// The sheet on screen.
    shown: Option<Sheet<'a>>,
    /// The first sheet of the next song in the queue.
    ahead: Option<Sheet<'a>>,
}

/// Translations to give the sheet on screen, as long as it still is the one they are for. No
/// translations take off any it has.
struct Put {
    identity: Identity,
    texts: Vec<String>,
    translations: Vec<String>,
}

/// What a decision asks the caller to do: put up a translation, start a job, and look again
/// after a wait.
#[derive(Default)]
struct Moves {
    put: Option<Put>,
    start: Option<Job>,
    /// When a sheet that may be sent waits for a retry, how long until its wait ends.
    wake: Option<Duration>,
}

/// A job that failed: how many times, and when it may be asked for again, which is never once
/// the retries are used up.
struct Failure {
    count: usize,
    retry_at: Option<Instant>,
}

/// The translation running, and the job it is for. Dropping it stops the request.
struct Working<G> {
    job: Job,
    _guard: G,
}

/// Revokes permission synchronously before dropping the task that owns a translation job.
struct Revoke<G> {
    permission: Permission,
    _task: G,
}

/// Decides what is translated and what is stopped, without GPUI. `G` is whatever ends the
/// running job when dropped.
struct Controller<G> {
    working: Option<Working<G>>,
    /// The last `HELD` translations made this session, newest first, by the key of their job,
    /// with the sheet each was made for. The key covers only the lines and the language, so
    /// another hit with the same lines does not take one over.
    held: VecDeque<(String, Identity, Vec<String>)>,
    /// The jobs a sheet on screen or next asks for that failed, by key, so each waits its
    /// `BACKOFF` before it is asked for again. One nobody asks for any more is forgotten.
    failed: HashMap<String, Failure>,
}

impl Translations {
    /// Follows the lyrics on screen and the translation settings from now on.
    pub fn new(
        lyrics: Entity<Lyrics>,
        settings: Entity<AppSettings>,
        session: Entity<Session>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&lyrics, |this, _, cx| this.follow(cx)).detach();
        cx.observe(&settings, |this, _, cx| this.follow(cx))
            .detach();
        cx.subscribe(&session, |this, _, event, _| {
            if matches!(event, SessionEvent::SignedOut) {
                this.controller.clear();
                this.retry = None;
            }
        })
        .detach();
        Self {
            lyrics,
            settings,
            io,
            translator: Arc::new(Translator::new(music::tls::client())),
            store: storage::Cache::standard(),
            controller: Controller::new(),
            retry: None,
        }
    }

    /// The interface languages lyrics can be translated into.
    pub fn languages() -> impl Iterator<Item = i18n::Language> {
        i18n::Language::ALL
            .into_iter()
            .filter(|language| Language::from_tag(language.id()).is_some())
    }

    /// Translates the sheet on screen, then the next song's, for as long as the settings let
    /// their lyrics go to Google, and stops what they no longer let. A translation that failed is
    /// looked at again when its wait ends.
    fn follow(&mut self, cx: &mut Context<Self>) {
        self.controller.discard_revoked(None);
        let moves = {
            let scene = scene(&self.lyrics, &self.settings, cx);
            self.controller.follow(&scene, Instant::now())
        };
        self.retry = moves.wake.map(|after| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(after).await;
                this.update(cx, |this, cx| this.follow(cx)).ok();
            })
        });
        if let Some(put) = moves.put {
            self.put(put, cx);
        }
        if let Some(job) = moves.start {
            self.start(job, cx);
        }
    }

    /// Translates `job`, from the cache when it holds it and through Google otherwise, in place
    /// of any translation running. Dropping the task aborts the request.
    fn start(&mut self, job: Job, cx: &mut Context<Self>) {
        let translator = self.translator.clone();
        let store = self.store.clone();
        let permission = Permission::default();
        self.settings.update(cx, |settings, _| {
            settings.guard_translation(permission.clone(), job.identity.clone())
        });
        let asking = self.io.spawn_aborting({
            let (job, permission) = (job.clone(), permission.clone());
            async move { translate_or_recall(&job, &translator, &store, &permission).await }
        });
        let asked = job.clone();
        let task = cx.spawn(async move |this, cx| {
            let finished = join(asking).await;
            this.update(cx, |this, cx| this.finish(&asked, finished, cx))
                .ok();
        });
        self.controller.running(
            job,
            Revoke {
                permission,
                _task: task,
            },
        );
    }

    /// Takes in what `job` came back with, if the settings and the sheet still want it.
    fn finish(&mut self, job: &Job, finished: anyhow::Result<Vec<String>>, cx: &mut Context<Self>) {
        if self.controller.discard_revoked(Some(job)) {
            self.follow(cx);
            return;
        }
        let put = {
            let scene = scene(&self.lyrics, &self.settings, cx);
            self.controller
                .finished(job, finished, &scene, Instant::now())
        };
        if let Some(put) = put {
            self.put(put, cx);
        }
        self.follow(cx);
    }

    fn put(&mut self, put: Put, cx: &mut Context<Self>) {
        self.lyrics.update(cx, |lyrics, cx| {
            lyrics.translated(&put.identity, &put.texts, put.translations, cx);
        });
    }
}

impl<'a> Scene<'a> {
    /// The sheet on screen and the next song's, each only when translation is on and the
    /// settings let its lyrics go to Google.
    fn live(&self) -> [Option<&Sheet<'a>>; 2] {
        [self.shown.as_ref(), self.ahead.as_ref()]
            .map(|sheet| sheet.filter(|sheet| self.translation && sheet.sendable))
    }
}

impl Sheet<'_> {
    fn identity(&self) -> Identity {
        Identity::new(self.id, self.hit)
    }

    /// The translation of this sheet into `target`, unless there is no language asked for or
    /// the source says the sheet is in it already, so its lyrics are not sent. A source that
    /// tags no language does not stop it. Only this sheet's own tag counts, not another hit's.
    fn job(&self, target: Option<Language>, engine: &Engine) -> Option<Job> {
        let into = target.filter(|into| {
            !self
                .hit
                .language
                .as_deref()
                .is_some_and(|tag| into.wrote(tag))
        })?;
        Some(Job::new(
            translate::texts(&self.hit.lyrics),
            into,
            engine.clone(),
            self.identity(),
        ))
    }

    fn put(&self, translations: Vec<String>) -> Put {
        Put {
            identity: self.identity(),
            texts: translate::texts(&self.hit.lyrics),
            translations,
        }
    }
}

impl<G> Controller<Revoke<G>> {
    /// Discards a cancelled job without treating cancellation as a retryable failure.
    fn discard_revoked(&mut self, job: Option<&Job>) -> bool {
        let revoked = self.working.as_ref().is_some_and(|working| {
            job.is_none_or(|job| working.job == *job) && working._guard.permission.is_revoked()
        });
        if revoked {
            self.working = None;
        }
        revoked
    }
}

impl<G> Controller<G> {
    fn new() -> Self {
        Self {
            working: None,
            held: VecDeque::new(),
            failed: HashMap::new(),
        }
    }

    /// Stops the translation running and forgets every one held and every one that failed.
    fn clear(&mut self) {
        self.working = None;
        self.held.clear();
        self.failed.clear();
    }

    /// Decides what to do with the scene as it is: stops what the settings no longer allow or
    /// no sheet asks for, gives the sheet on screen a translation held for it, and picks the
    /// job to start, the sheet on screen's first and the next song's when nothing else runs.
    /// It looks at the whole scene each time, so asking again once a wait ends needs only a call.
    fn follow(&mut self, scene: &Scene, now: Instant) -> Moves {
        if !scene.translation {
            self.working = None;
            self.failed.clear();
            return Moves::default();
        }
        let [shown, ahead] = scene.live();
        let wanted_shown = shown.and_then(|sheet| sheet.job(scene.target, &scene.engine));
        let wanted_ahead = ahead.and_then(|sheet| sheet.job(scene.target, &scene.engine));
        let wanted = [wanted_shown.as_ref(), wanted_ahead.as_ref()];
        // a job nobody asks for any more starts over, with all its retries, if asked again
        self.failed
            .retain(|key, _| wanted.iter().flatten().any(|job| job.key == *key));
        // whatever started a job, it stops once no sheet that may be sent asks for it
        if self.working.as_ref().is_some_and(|working| {
            Some(&working.job) != wanted_shown.as_ref()
                && Some(&working.job) != wanted_ahead.as_ref()
        }) {
            self.working = None;
        }
        let mut moves = Moves::default();
        if let Some(sheet) = shown {
            match &wanted_shown {
                None => moves.put = Some(sheet.put(Vec::new())),
                Some(job) => match self.holds(job) {
                    Some(held) => moves.put = Some(sheet.put(held.clone())),
                    None => {
                        // a translation into the language asked for before goes, rather than
                        // wait under it, and so does one that waits for a retry
                        moves.put = Some(sheet.put(Vec::new()));
                        if !self.waits(&job.key, now) && !self.runs(job) {
                            moves.start = Some(job.clone());
                        }
                    }
                },
            }
        }
        if moves.start.is_none()
            && self.working.is_none()
            && let Some(job) = wanted_ahead.as_ref()
            && !self.waits(&job.key, now)
            && self.holds(job).is_none()
        {
            moves.start = Some(job.clone());
        }
        moves.wake = wanted
            .into_iter()
            .flatten()
            .filter(|job| self.holds(job).is_none())
            .filter_map(|job| self.failed.get(&job.key)?.retry_at)
            .filter(|retry_at| *retry_at > now)
            .map(|retry_at| retry_at - now)
            .min();
        moves
    }

    /// Records that `job` runs, in place of any other, for as long as `guard` lives.
    fn running(&mut self, job: Job, guard: G) {
        self.working = Some(Working { job, _guard: guard });
    }

    /// Takes in what `job` came back with. A result is kept and put up only while translation is
    /// on and a sheet that may be sent asks for this very job, for the same language, source and
    /// song. Any other result is dropped, since it was asked for before something changed.
    fn finished(
        &mut self,
        job: &Job,
        outcome: anyhow::Result<Vec<String>>,
        scene: &Scene,
        now: Instant,
    ) -> Option<Put> {
        if self
            .working
            .as_ref()
            .is_some_and(|working| working.job == *job)
        {
            self.working = None;
        }
        let [shown, ahead] = scene.live();
        let asks = |sheet: Option<&Sheet>| {
            sheet
                .and_then(|sheet| sheet.job(scene.target, &scene.engine))
                .is_some_and(|wanted| wanted == *job)
        };
        let for_shown = asks(shown);
        if !for_shown && !asks(ahead) {
            return None;
        }
        match outcome {
            Ok(translations) => {
                self.failed.remove(&job.key);
                self.held
                    .retain(|(key, identity, _)| !(*key == job.key && *identity == job.identity));
                self.held
                    .push_front((job.key.clone(), job.identity.clone(), translations.clone()));
                self.held.truncate(HELD);
                shown
                    .filter(|_| for_shown)
                    .map(|sheet| sheet.put(translations))
            }
            Err(error) => {
                log::warn!("translation: cannot translate the lyrics: {error:#}");
                let count = self.failed.get(&job.key).map_or(0, |failed| failed.count) + 1;
                let retry_at = BACKOFF.get(count - 1).map(|wait| now + *wait);
                self.failed
                    .insert(job.key.clone(), Failure { count, retry_at });
                None
            }
        }
    }

    /// Whether the job under `key` failed and its wait is not over, or its retries are used up.
    fn waits(&self, key: &str, now: Instant) -> bool {
        self.failed
            .get(key)
            .is_some_and(|failed| failed.retry_at.is_none_or(|retry_at| now < retry_at))
    }

    /// The translation held for `job`, when it was made for the same sheet.
    fn holds(&self, job: &Job) -> Option<&Vec<String>> {
        self.held
            .iter()
            .find(|(key, identity, _)| *key == job.key && *identity == job.identity)
            .map(|(.., translations)| translations)
    }

    /// Whether `job` is the one running.
    fn runs(&self, job: &Job) -> bool {
        self.working
            .as_ref()
            .is_some_and(|working| working.job == *job)
    }
}

impl Job {
    fn new(texts: Vec<String>, into: Language, engine: Engine, identity: Identity) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(engine.cache_version());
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
        Self {
            texts,
            into,
            engine,
            key,
            identity,
        }
    }
}

impl<G> Drop for Revoke<G> {
    fn drop(&mut self) {
        self.permission.revoke();
    }
}

/// The translator's scene now, read from the settings and the lyrics themselves rather than
/// from anything either copied, so a permission taken away is seen at once.
fn scene<'a>(lyrics: &'a Entity<Lyrics>, settings: &Entity<AppSettings>, cx: &'a App) -> Scene<'a> {
    let settings = settings.read(cx);
    let locale = settings
        .translation_language()
        .unwrap_or_else(i18n::language);
    let engine = match settings.translation_provider() {
        TranslationProvider::Google => Engine::Google,
        TranslationProvider::DeepL => Engine::DeepL {
            api_key: settings.deepl_api_key().to_owned(),
        },
    };
    let engine_ready = match &engine {
        Engine::Google => true,
        Engine::DeepL { api_key } => !api_key.trim().is_empty(),
    };
    let lyrics = lyrics.read(cx);
    let sheet = |id: &'a TrackId, hit: &'a LyricsHit| Sheet {
        id,
        hit,
        sendable: engine_ready && lyrics.may_translate(id, cx) && !lyrics.language_pending(id, hit),
    };
    let translation = settings.translated_lyrics();
    Scene {
        translation,
        target: Language::from_tag(locale.id()),
        engine,
        shown: translation
            .then(|| lyrics.following().zip(lyrics.current()))
            .flatten()
            .map(|(id, hit)| sheet(id, hit)),
        ahead: translation
            .then(|| lyrics.upcoming(cx))
            .flatten()
            .map(|(id, hit)| sheet(id, hit)),
    }
}

/// The translation of `job`: the one kept in the cache when there is one, or a new one from
/// Google, which is kept. The cache is read and written on blocking threads, off the runtime.
async fn translate_or_recall(
    job: &Job,
    translator: &Translator,
    store: &storage::Cache,
    permission: &Permission,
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
    let translations = translator
        .translate_with(&job.engine, &lines, job.into, permission)
        .await?;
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

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use anyhow::anyhow;
    use music::{LyricsHit, TrackId};
    use tokio::sync::oneshot;
    use translate::Language;

    use super::{Controller, HELD, Scene, Sheet};
    use crate::{Aborting, Io};

    fn spanish() -> Language {
        Language::from_tag("es").unwrap()
    }

    fn french() -> Language {
        Language::from_tag("fr").unwrap()
    }

    fn track(name: &str) -> TrackId {
        TrackId::Provider(name.to_owned())
    }

    fn hit(source: &'static str, language: Option<&str>) -> LyricsHit {
        LyricsHit {
            source,
            language: language.map(str::to_owned),
            lyrics: lyrics::plain("hello\nworld"),
            ..Default::default()
        }
    }

    fn sheet<'a>(id: &'a TrackId, hit: &'a LyricsHit) -> Sheet<'a> {
        Sheet {
            id,
            hit,
            sendable: true,
        }
    }

    fn scene<'a>(shown: Option<Sheet<'a>>, ahead: Option<Sheet<'a>>) -> Scene<'a> {
        Scene {
            translation: true,
            target: Some(spanish()),
            engine: translate::Engine::Google,
            shown,
            ahead,
        }
    }

    /// A translation that never ends by itself, and a receiver that fails once its future is
    /// dropped, which only happens when the guard aborts it.
    fn running(io: &Io) -> (Aborting<()>, oneshot::Receiver<()>) {
        let (probe, dropped) = oneshot::channel::<()>();
        let guard = io.spawn_aborting(async move {
            let _probe = probe;
            std::future::pending::<()>().await
        });
        (guard, dropped)
    }

    fn aborted(io: &Io, dropped: oneshot::Receiver<()>) -> bool {
        let waited = io
            .handle()
            .block_on(async { tokio::time::timeout(Duration::from_secs(5), dropped).await });
        matches!(waited, Ok(Err(_)))
    }

    /// Starts the translation the scene asks for, with a guard standing in for Google.
    fn started(
        controller: &mut Controller<Aborting<()>>,
        scene: &Scene,
        io: &Io,
    ) -> (super::Job, oneshot::Receiver<()>) {
        let job = controller.follow(scene, Instant::now()).start.unwrap();
        let (guard, dropped) = running(io);
        controller.running(job.clone(), guard);
        (job, dropped)
    }

    #[test]
    fn removing_a_job_revokes_its_permission_synchronously() {
        let (id, hit) = (track("a"), hit("lrclib", None));
        let mut live = scene(Some(sheet(&id, &hit)), None);
        let mut controller = Controller::new();
        let job = controller.follow(&live, Instant::now()).start.unwrap();
        let permission = translate::Permission::default();
        controller.running(
            job,
            super::Revoke {
                permission: permission.clone(),
                _task: (),
            },
        );

        live.translation = false;
        controller.follow(&live, Instant::now());
        assert!(permission.is_revoked());
    }

    #[test]
    fn a_revoked_job_can_restart_without_a_failure_backoff() {
        let (id, hit) = (track("a"), hit("lrclib", None));
        let live = scene(Some(sheet(&id, &hit)), None);
        let mut controller = Controller::new();
        let job = controller.follow(&live, Instant::now()).start.unwrap();
        let permission = translate::Permission::default();
        controller.running(
            job.clone(),
            super::Revoke {
                permission: permission.clone(),
                _task: (),
            },
        );

        permission.revoke();
        assert!(controller.discard_revoked(Some(&job)));
        assert!(controller.failed.is_empty());
        assert_eq!(controller.follow(&live, Instant::now()).start, Some(job));
    }

    #[test]
    fn revoking_a_permission_aborts_the_translation_of_the_song_and_of_the_next_one() {
        // translation off is one permission. Lyrics off, offline and a local file whose lookup is
        // off all make the sheet unsendable, so they share the second case.
        for next in [false, true] {
            for translation in [false, true] {
                let io = Io::new().unwrap();
                let (id, hit) = (track("a"), hit("lrclib", None));
                let mut live = scene(Some(sheet(&id, &hit)), None);
                if next {
                    live = scene(None, Some(sheet(&id, &hit)));
                }
                let mut controller = Controller::new();
                let (_, dropped) = started(&mut controller, &live, &io);

                match translation {
                    false => live.translation = false,
                    true => {
                        let sheet = live.shown.as_mut().or(live.ahead.as_mut()).unwrap();
                        sheet.sendable = false;
                    }
                }
                let moves = controller.follow(&live, Instant::now());

                assert!(moves.start.is_none() && moves.put.is_none());
                assert!(
                    aborted(&io, dropped),
                    "still running: next={next}, translation off={}",
                    !translation
                );
            }
        }
    }

    #[test]
    fn a_result_that_arrives_after_a_revocation_is_not_applied() {
        let io = Io::new().unwrap();
        let (id, hit) = (track("a"), hit("lrclib", None));
        let mut live = scene(Some(sheet(&id, &hit)), None);
        let mut controller = Controller::new();
        let (job, _dropped) = started(&mut controller, &live, &io);

        live.translation = false;
        let put = controller.finished(
            &job,
            Ok(vec!["hola".into(), "mundo".into()]),
            &live,
            Instant::now(),
        );

        assert!(put.is_none());
        assert!(controller.held.is_empty());
    }

    #[test]
    fn a_result_that_arrives_after_the_target_changed_is_not_applied() {
        let io = Io::new().unwrap();
        let (id, hit) = (track("a"), hit("lrclib", None));
        let mut live = scene(Some(sheet(&id, &hit)), None);
        let mut controller = Controller::new();
        let (job, _dropped) = started(&mut controller, &live, &io);

        live.target = Some(french());
        let put = controller.finished(
            &job,
            Ok(vec!["hola".into(), "mundo".into()]),
            &live,
            Instant::now(),
        );

        assert!(put.is_none());
        assert!(controller.held.is_empty());
    }

    #[test]
    fn a_result_for_another_hit_with_the_same_text_is_not_applied() {
        let id = track("a");
        let asked = hit("lrclib", None);
        // same lines, as another source has them, or as the same one tags them in another language
        for now in [hit("netease", None), hit("lrclib", Some("fr"))] {
            let io = Io::new().unwrap();
            let mut controller = Controller::new();
            let (job, _dropped) =
                started(&mut controller, &scene(Some(sheet(&id, &asked)), None), &io);

            let live = scene(Some(sheet(&id, &now)), None);
            let put = controller.finished(
                &job,
                Ok(vec!["hola".into(), "mundo".into()]),
                &live,
                Instant::now(),
            );

            assert!(
                put.is_none(),
                "applied to {:?} {:?}",
                now.source,
                now.language
            );
            assert!(controller.held.is_empty());
        }
    }

    #[test]
    fn a_result_for_the_hit_on_screen_is_applied_and_held() {
        let io = Io::new().unwrap();
        let (id, hit) = (track("a"), hit("lrclib", None));
        let live = scene(Some(sheet(&id, &hit)), None);
        let mut controller = Controller::new();
        let (job, _dropped) = started(&mut controller, &live, &io);

        let put = controller
            .finished(
                &job,
                Ok(vec!["hola".into(), "mundo".into()]),
                &live,
                Instant::now(),
            )
            .unwrap();

        assert_eq!(put.translations, ["hola", "mundo"]);
        assert_eq!(*controller.holds(&job).unwrap(), ["hola", "mundo"]);
        assert!(controller.working.is_none());
    }

    #[test]
    fn a_held_translation_is_not_put_on_another_hit_with_the_same_text() {
        let id = track("a");
        let asked = hit("lrclib", None);
        // same lines, as another source has them, or as the same one tags them in another language
        for now in [hit("netease", None), hit("lrclib", Some("fr"))] {
            let io = Io::new().unwrap();
            let live = scene(Some(sheet(&id, &asked)), None);
            let mut controller = Controller::new();
            let (job, _dropped) = started(&mut controller, &live, &io);
            controller
                .finished(
                    &job,
                    Ok(vec!["hola".into(), "mundo".into()]),
                    &live,
                    Instant::now(),
                )
                .unwrap();

            let other = scene(Some(sheet(&id, &now)), None);
            let moves = controller.follow(&other, Instant::now());

            let put = moves.put.unwrap();
            assert!(
                put.translations.is_empty(),
                "put on {:?} {:?}",
                now.source,
                now.language
            );
            assert!(
                moves.start.is_some(),
                "the hit is not translated for itself"
            );
        }
    }

    #[test]
    fn two_sheets_with_the_same_lines_of_different_tracks_are_both_held_without_looping() {
        let io = Io::new().unwrap();
        let (shown_id, ahead_id, hit) = (track("a"), track("b"), hit("lrclib", None));
        let live = scene(Some(sheet(&shown_id, &hit)), Some(sheet(&ahead_id, &hit)));
        let mut controller = Controller::new();
        let now = Instant::now();

        let (shown_job, _dropped) = started(&mut controller, &live, &io);
        controller.finished(
            &shown_job,
            Ok(vec!["hola".into(), "mundo".into()]),
            &live,
            now,
        );
        let (ahead_job, _dropped) = started(&mut controller, &live, &io);
        controller.finished(
            &ahead_job,
            Ok(vec!["hola".into(), "mundo".into()]),
            &live,
            now,
        );
        let moves = controller.follow(&live, now);

        assert_ne!(shown_job.identity, ahead_job.identity);
        assert!(moves.start.is_none(), "a held sheet is asked for again");
        assert_eq!(moves.put.unwrap().translations, ["hola", "mundo"]);
    }

    #[test]
    fn the_next_songs_result_is_held_until_that_song_is_on_screen() {
        let io = Io::new().unwrap();
        let (id, hit) = (track("b"), hit("lrclib", None));
        let mut controller = Controller::new();
        let (job, _dropped) = started(&mut controller, &scene(None, Some(sheet(&id, &hit))), &io);

        let put = controller.finished(
            &job,
            Ok(vec!["hola".into(), "mundo".into()]),
            &scene(None, Some(sheet(&id, &hit))),
            Instant::now(),
        );
        assert!(put.is_none());

        let moves = controller.follow(&scene(Some(sheet(&id, &hit)), None), Instant::now());
        assert!(moves.start.is_none());
        assert_eq!(moves.put.unwrap().translations, ["hola", "mundo"]);
    }

    #[test]
    fn a_sheet_its_source_tags_in_the_target_language_is_not_sent() {
        let (id, tagged) = (track("a"), hit("lrclib", Some("es-MX")));
        let mut controller: Controller<Aborting<()>> = Controller::new();

        let moves = controller.follow(&scene(Some(sheet(&id, &tagged)), None), Instant::now());

        assert!(moves.start.is_none());
        assert!(moves.put.unwrap().translations.is_empty());
    }

    #[test]
    fn a_sheet_its_source_tags_in_another_language_is_sent() {
        let (id, tagged) = (track("a"), hit("lrclib", Some("ja")));
        let mut controller: Controller<Aborting<()>> = Controller::new();

        let moves = controller.follow(&scene(Some(sheet(&id, &tagged)), None), Instant::now());

        assert!(moves.start.is_some());
    }

    #[test]
    fn a_sheet_whose_source_tags_no_language_is_sent() {
        let (id, untagged) = (track("a"), hit("lrclib", None));
        let mut controller: Controller<Aborting<()>> = Controller::new();

        let moves = controller.follow(&scene(Some(sheet(&id, &untagged)), None), Instant::now());

        assert!(moves.start.is_some());
    }

    #[test]
    fn the_next_song_waits_while_one_translation_runs() {
        let io = Io::new().unwrap();
        let (now, next) = (
            (track("a"), hit("lrclib", None)),
            (track("b"), hit("lrclib", None)),
        );
        let mut live = scene(Some(sheet(&now.0, &now.1)), None);
        let mut controller = Controller::new();
        started(&mut controller, &live, &io);

        live.ahead = Some(sheet(&next.0, &next.1));

        assert!(controller.follow(&live, Instant::now()).start.is_none());
    }

    /// Starts the job the controller asks for at `at`, if any, with a guard standing in for Google.
    fn retried(
        controller: &mut Controller<Aborting<()>>,
        scene: &Scene,
        io: &Io,
        at: Instant,
    ) -> Option<super::Job> {
        let job = controller.follow(scene, at).start?;
        controller.running(job.clone(), running(io).0);
        Some(job)
    }

    #[test]
    fn a_failed_translation_is_asked_for_again_when_its_wait_ends_without_any_other_notice() {
        let io = Io::new().unwrap();
        let (id, hit) = (track("a"), hit("lrclib", None));
        let live = scene(Some(sheet(&id, &hit)), None);
        let mut controller = Controller::new();
        let (job, _dropped) = started(&mut controller, &live, &io);
        let t0 = Instant::now();
        controller.finished(&job, Err(anyhow!("refused")), &live, t0);

        let early = controller.follow(&live, t0 + Duration::from_secs(59));
        let due = controller.follow(&live, t0 + Duration::from_secs(60));

        assert!(early.start.is_none());
        assert_eq!(due.start, Some(job));
    }

    #[test]
    fn a_translation_that_keeps_failing_is_asked_for_three_more_times_and_then_stops() {
        let io = Io::new().unwrap();
        let (id, hit) = (track("a"), hit("lrclib", None));
        let live = scene(Some(sheet(&id, &hit)), None);
        let mut controller = Controller::new();
        let (job, _dropped) = started(&mut controller, &live, &io);
        let mut at = Instant::now();
        controller.finished(&job, Err(anyhow!("refused")), &live, at);

        for wait in [60, 120, 240] {
            let wait = Duration::from_secs(wait);
            assert!(
                retried(
                    &mut controller,
                    &live,
                    &io,
                    at + wait - Duration::from_secs(1)
                )
                .is_none()
            );
            at += wait;
            assert_eq!(retried(&mut controller, &live, &io, at), Some(job.clone()));
            controller.finished(&job, Err(anyhow!("refused")), &live, at);
        }

        let later = at + Duration::from_secs(24 * 60 * 60);
        assert!(retried(&mut controller, &live, &io, later).is_none());
    }

    #[test]
    fn a_translation_that_stopped_is_asked_for_again_once_the_sheet_changes() {
        let io = Io::new().unwrap();
        let (id, hit) = (track("a"), hit("lrclib", None));
        let (other_id, other) = (
            track("b"),
            LyricsHit {
                lyrics: lyrics::plain("other\nlines"),
                ..self::hit("lrclib", None)
            },
        );
        let live = scene(Some(sheet(&id, &hit)), None);
        let mut controller = Controller::new();
        let (job, _dropped) = started(&mut controller, &live, &io);
        let t0 = Instant::now();
        let mut at = t0;
        controller.finished(&job, Err(anyhow!("refused")), &live, at);
        for wait in [60, 120, 240] {
            at += Duration::from_secs(wait);
            retried(&mut controller, &live, &io, at).unwrap();
            controller.finished(&job, Err(anyhow!("refused")), &live, at);
        }
        assert!(controller.follow(&live, at).start.is_none());

        // another sheet, and back
        let elsewhere = scene(Some(sheet(&other_id, &other)), None);
        controller.follow(&elsewhere, at);
        assert!(controller.failed.is_empty());
        assert_eq!(controller.follow(&live, at).start, Some(job));
    }

    #[test]
    fn a_new_target_takes_the_old_translation_off_and_starts_over_even_after_it_failed_before() {
        let io = Io::new().unwrap();
        let (id, hit) = (track("a"), hit("lrclib", None));
        let mut live = scene(Some(sheet(&id, &hit)), None);
        let mut controller = Controller::new();
        let (spanish_job, _dropped) = started(&mut controller, &live, &io);
        let t0 = Instant::now();
        controller.finished(
            &spanish_job,
            Ok(vec!["hola".into(), "mundo".into()]),
            &live,
            t0,
        );
        live.target = Some(french());
        let (french_job, _dropped) = started(&mut controller, &live, &io);
        controller.finished(&french_job, Err(anyhow!("refused")), &live, t0);

        live.target = Some(spanish());
        let back = controller.follow(&live, t0 + Duration::from_secs(1));
        assert_eq!(back.put.unwrap().translations, ["hola", "mundo"]);
        live.target = Some(french());
        let again = controller.follow(&live, t0 + Duration::from_secs(2));

        assert!(again.put.unwrap().translations.is_empty());
        assert_eq!(again.start, Some(french_job));
    }

    #[test]
    fn changing_the_target_stops_the_running_translation_and_starts_the_new_one() {
        let io = Io::new().unwrap();
        let (id, hit) = (track("a"), hit("lrclib", None));
        let mut live = scene(Some(sheet(&id, &hit)), None);
        let mut controller = Controller::new();
        let (old, dropped) = started(&mut controller, &live, &io);

        live.target = Some(french());
        let moves = controller.follow(&live, Instant::now());

        assert_ne!(moves.start.as_ref(), Some(&old));
        assert_eq!(moves.start.unwrap().into, french());
        assert!(aborted(&io, dropped));
    }

    #[test]
    fn the_translations_held_stay_under_a_limit_and_keep_the_newest() {
        let io = Io::new().unwrap();
        let id = track("a");
        let mut controller = Controller::new();
        let mut newest = None;
        for n in 0..HELD + 5 {
            let sheet_hit = LyricsHit {
                lyrics: lyrics::plain(format!("line {n}")),
                ..hit("lrclib", None)
            };
            let live = scene(Some(sheet(&id, &sheet_hit)), None);
            let (job, _dropped) = started(&mut controller, &live, &io);
            controller.finished(&job, Ok(vec!["hola".into()]), &live, Instant::now());
            newest = Some(job);
        }

        assert_eq!(controller.held.len(), HELD);
        assert!(controller.holds(&newest.unwrap()).is_some());
    }

    #[test]
    fn a_failed_translation_asks_to_be_woken_when_its_wait_ends_and_not_after_it_stopped() {
        let io = Io::new().unwrap();
        let (id, hit) = (track("a"), hit("lrclib", None));
        let mut live = scene(Some(sheet(&id, &hit)), None);
        let mut controller = Controller::new();
        let (job, _dropped) = started(&mut controller, &live, &io);
        let mut at = Instant::now();
        controller.finished(&job, Err(anyhow!("refused")), &live, at);

        let waiting = controller.follow(&live, at + Duration::from_secs(10));
        assert_eq!(waiting.wake, Some(Duration::from_secs(50)));

        // a wait for a language nobody asks for any more wakes nothing, and starts over
        live.target = Some(french());
        assert_eq!(controller.follow(&live, at).wake, None);
        live.target = Some(spanish());
        let (job, _dropped) = started(&mut controller, &live, &io);
        controller.finished(&job, Err(anyhow!("refused")), &live, at);

        for wait in [60, 120, 240] {
            at += Duration::from_secs(wait);
            let due = controller.follow(&live, at);
            assert_eq!(due.wake, None);
            controller.running(due.start.unwrap(), running(&io).0);
            controller.finished(&job, Err(anyhow!("refused")), &live, at);
        }
        assert_eq!(controller.follow(&live, at).wake, None);
    }

    #[test]
    fn signing_out_stops_the_translation_and_forgets_what_it_held_and_what_failed() {
        let io = Io::new().unwrap();
        let id = track("a");
        let with = |text: &str| LyricsHit {
            lyrics: lyrics::plain(text),
            ..hit("lrclib", None)
        };
        let (held, failed, running_hit) = (with("one"), with("two"), with("three"));
        let mut controller = Controller::new();
        let live = scene(Some(sheet(&id, &held)), None);
        let (job, _dropped) = started(&mut controller, &live, &io);
        controller.finished(&job, Ok(vec!["hola".into()]), &live, Instant::now());
        let live = scene(Some(sheet(&id, &failed)), None);
        let (job, _dropped) = started(&mut controller, &live, &io);
        controller.finished(&job, Err(anyhow!("refused")), &live, Instant::now());
        let live = scene(Some(sheet(&id, &failed)), Some(sheet(&id, &running_hit)));
        let (_, dropped) = started(&mut controller, &live, &io);
        assert!(!controller.held.is_empty() && !controller.failed.is_empty());

        controller.clear();

        assert!(aborted(&io, dropped));
        assert!(controller.held.is_empty() && controller.failed.is_empty());
    }

    #[test]
    fn a_failed_result_is_remembered_and_not_applied() {
        let io = Io::new().unwrap();
        let (id, hit) = (track("a"), hit("lrclib", None));
        let live = scene(Some(sheet(&id, &hit)), None);
        let mut controller = Controller::new();
        let (job, _dropped) = started(&mut controller, &live, &io);

        let put = controller.finished(&job, Err(anyhow!("refused")), &live, Instant::now());

        assert!(put.is_none() && controller.held.is_empty());
        assert!(controller.failed.contains_key(&job.key));
    }
}
