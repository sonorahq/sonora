use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{App, Context, Entity, Task};
use logic::lyrics::{awaits_better, gather, ordered_with_romanizer, unsynced};
use lyrics::LOCAL;
use lyrics::romanize::{Romanizer, Scripts};
use music::{LyricsHit, LyricsProvider, LyricsQuery, Track, TrackId, TrackKey, WritingSystem};

use crate::sheets::{Sheets, Unsaved};
use crate::{
    AppSettings, Io, Outcome, Playback, Queue, QueuePosition, Session, SessionEvent, Toasts, join,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LyricsState {
    Idle,
    Loading,
    Ready,
    Instrumental,
    Missing,
    Failed(String),
}

const SAVE_DELAY: Duration = Duration::from_millis(800);

/// How long a rate-limited translation waits before its one retry, when the provider
/// named no wait of its own.
const TRANSLATE_RETRY_DELAY: Duration = Duration::from_secs(60);

/// The shortest and longest a rate-limited translation waits before its one retry.
const TRANSLATE_RETRY_MIN: Duration = Duration::from_secs(10);
const TRANSLATE_RETRY_MAX: Duration = Duration::from_secs(120);

/// How many tracks keep their answer in memory. The rest are read back from the cache database,
/// so this only has to cover the track playing, the next one and a few just played.
const RECENT: usize = 16;

pub struct Lyrics {
    state: LyricsState,
    hits: Vec<LyricsHit>,
    chosen: usize,
    picked: bool,
    settled: bool,
    revision: u64,
    following: Option<TrackId>,
    following_query: Option<LyricsQuery>,
    /// Counts the songs followed, so a station that moves on to its next song reads as a new
    /// one though its id stays the same.
    song: u64,
    /// The answers looked at most recently, newest first.
    recent: VecDeque<(TrackId, Found)>,
    store: Sheets,
    /// Answers found since the last save, written together once lookups go quiet.
    unsaved: Vec<Unsaved>,
    providers: Vec<Arc<dyn LyricsProvider>>,
    /// Whether lyrics are on at all. While off, nothing is looked up and the sheet stays empty.
    enabled: bool,
    enabled_providers: Vec<String>,
    /// The lookup permissions last applied, so changing either restarts the current sheet.
    local_online: bool,
    offline: bool,
    /// The order of the sources the answer on show was ranked by. A new order looks the track
    /// up again, from what is held, so the source now ranked first is the one shown.
    priority: Vec<String>,
    /// Whether the answer on show was ranked with word-by-word lyrics ahead of the source order.
    worded_first: bool,
    /// The writing systems the listener reads romanized. Sheets are romanized in these when they
    /// are ranked for the screen, and turning one on romanizes the sheets on screen again.
    scripts: Scripts,
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    session: Entity<Session>,
    settings: Entity<AppSettings>,
    io: Io,
    task: Option<Task<()>>,
    ahead: Option<Task<()>>,
    ahead_of: Option<TrackId>,
    /// Rankings being made off the main thread for answers held in memory, by track and stamp.
    preparing: Vec<(TrackId, u64, Task<()>)>,
    romanizing: Option<Task<()>>,
    /// The stamp last given to an answer held in memory, which tells a ranking made ahead of it
    /// apart from one of an answer it replaced.
    stamp: u64,
    save: Option<Task<()>>,
    http: Option<reqwest::Client>,
    translate_task: Option<Task<()>>,
    /// Aborts the translation request running on the IO runtime, so turning
    /// offline mode on stops sends already in flight, not only new ones.
    translate_abort: Arc<std::sync::Mutex<Option<tokio::task::AbortHandle>>>,
    /// Offline mode as the settings last said, readable from the IO runtime:
    /// a worker spawned in the same moment offline turns on checks this
    /// before it sends, closing the gap before its abort handle is kept.
    translate_offline: Arc<AtomicBool>,
    /// Counts every translation run. A run whose number no longer matches was
    /// superseded, and its answer is dropped without touching the slot.
    translate_generation: u64,
    /// The track and provider a translation failure was already toasted for, so a failure
    /// is reported once per track until the provider changes or another track plays.
    translate_failed_for: Option<(String, String)>,
    /// Whether translation is on, as the settings last said. Kept so a change to the
    /// translation settings alone does not look the track up again.
    translation_enabled: bool,
    /// The name of the translation provider, as the settings last said.
    translation_provider_name: String,
    /// Whether a key is saved for the translation provider, as the settings last
    /// said. A key saved while a provider waits for one starts its translation.
    translation_has_key: bool,
    /// Key saves landed, as the settings last said. A replacement key bumps it,
    /// so a sheet a rejected key failed on is tried again with the new one.
    translation_key_revision: u64,
    /// The custom server's address and model name, as the settings last said. An edit
    /// re-translates a sheet that has none yet, without clearing what is there.
    translation_base_url: String,
    translation_model: String,
    /// The language lyrics are translated into, as the settings last said. A change
    /// re-translates the sheets with the new language; the old language's translations
    /// stay kept under their own language and re-attach when it is chosen again.
    translation_target: String,
    /// Moves the old lyrics.json into the cache database, once.
    _migration: Task<()>,
}

/// Everything a settled translation attempt needs, carried as one value so the
/// settle functions stay under clippy's argument limit.
struct TranslationAttempt<'a> {
    outcome: anyhow::Result<music::Lyrics>,
    id: &'a str,
    /// The identity the translation is kept under: the track, or for a
    /// station the song it plays, never the station itself.
    cache_id: &'a str,
    hit: &'a LyricsHit,
    lyrics: &'a music::Lyrics,
    generation: u64,
    request: &'a music::translate::TranslateRequest,
    provider_name: &'a str,
    needs_key: bool,
    toast_key: Option<&'static str>,
}

impl Lyrics {
    pub fn new(
        playback: Entity<Playback>,
        queue: Entity<Queue>,
        session: Entity<Session>,
        settings: Entity<AppSettings>,
        providers: Vec<Arc<dyn LyricsProvider>>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playback, |this, _, cx| {
            this.follow(cx);
            this.prefetch(cx);
        })
        .detach();
        // a lookup ahead that waited on the current track's is started on a later tick
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| {
            this.follow(cx);
            this.prefetch(cx);
        })
        .detach();
        cx.observe(&queue, |this, _, cx| this.prefetch(cx)).detach();
        cx.subscribe(&session, |this, _, event, cx| {
            if !matches!(event, SessionEvent::LocalChanged) {
                return;
            }
            this.recent.retain(|(id, _)| !id.is_local());
            this.ahead = None;
            this.ahead_of = None;
            if this.following.as_ref().is_some_and(TrackId::is_local) {
                this.forget(cx);
                this.follow(cx);
            }
        })
        .detach();
        cx.observe(&settings, |this, settings, cx| {
            let settings = settings.read(cx);
            let on = settings.lyrics_enabled();
            let enabled = settings.lyrics_providers();
            let priority = settings.lyrics_provider_priority();
            let worded_first = settings.lyrics_word_synced_first();
            let local_online = settings.lyrics_for_local_files();
            let offline = settings.offline_mode();
            this.translate_offline.store(offline, Ordering::SeqCst);
            let scripts = scripts_of(settings);
            let turned_on = !this.scripts.covers(scripts);
            this.scripts = scripts;
            let translation_on = settings.lyrics_translation_enabled();
            let translation_provider = settings.translation_provider();
            let translation_provider_name = translation_provider.name().to_owned();
            let translation_has_key = settings.translation_key_saved(translation_provider);
            let translation_key_revision = settings.translation_key_revision();
            let translation_base_url = settings.translation_base_url().to_owned();
            let translation_model = settings.translation_model().to_owned();
            let translation_target = settings.translation_target();
            let lyrics_changed = on != this.enabled
                || enabled != this.enabled_providers
                || priority != this.priority
                || worded_first != this.worded_first
                || local_online != this.local_online
                || offline != this.offline;
            let provider_changed = translation_provider_name != this.translation_provider_name;
            let target_changed = translation_target != this.translation_target;
            let key_flipped = !this.translation_has_key && translation_has_key;
            let key_replaced = translation_key_revision != this.translation_key_revision;
            let base_or_model_changed = translation_base_url != this.translation_base_url
                || translation_model != this.translation_model;
            let translation_changed = translation_on != this.translation_enabled
                || provider_changed
                || target_changed
                || translation_has_key != this.translation_has_key
                || key_replaced
                || base_or_model_changed;
            if !lyrics_changed && !translation_changed {
                if turned_on {
                    this.reromanize(cx);
                }
                return;
            }
            this.translation_enabled = translation_on;
            this.translation_provider_name = translation_provider_name;
            this.translation_has_key = translation_has_key;
            this.translation_key_revision = translation_key_revision;
            this.translation_base_url = translation_base_url;
            this.translation_model = translation_model;
            this.translation_target = translation_target;
            if lyrics_changed {
                this.enabled = on;
                this.enabled_providers = enabled.to_vec();
                this.priority = priority;
                this.worded_first = worded_first;
                this.local_online = local_online;
                this.offline = offline;
                this.task = None;
                this.ahead = None;
                this.ahead_of = None;
                this.preparing.clear();
                this.translate_task = None;
                this.abort_translation();
                this.translate_generation = this.translate_generation.wrapping_add(1);
                this.translate_failed_for = None;
                // A translation identity change in the same breath still
                // clears the old setup's translations from what is held.
                if provider_changed || target_changed || base_or_model_changed || key_replaced {
                    this.clear_translations(cx);
                }
                this.forget(cx);
                this.follow(cx);
                return;
            }
            // Only the translation settings changed, so the lyrics on screen stay, and
            // any translation already running is superseded: its answer belongs to
            // settings that no longer hold.
            this.translate_generation = this.translate_generation.wrapping_add(1);
            this.translate_task = None;
            this.abort_translation();
            // A new provider, language, server, model, or key invalidates what
            // is held even while translation is off or no key is saved yet:
            // otherwise switching back on would show the old setup's words.
            let identity_changed =
                provider_changed || target_changed || base_or_model_changed || key_replaced;
            if identity_changed {
                this.clear_translations(cx);
                this.translate_failed_for = None;
            }
            if !translation_on {
                // Switching translation off only hides the translated lanes until it is
                // switched back on.
                cx.notify();
                return;
            }
            // Picking a provider whose key is not saved yet must not attempt a
            // translation: the key field is still empty and Save has not been
            // pressed, so the attempt could only warn about the missing key. The
            // attempt runs once a key is saved, or right away for a provider that
            // needs none.
            let key_ready = !translation_provider.needs_key() || translation_has_key;
            if identity_changed || key_flipped {
                // Sheets already kept for the new setup re-attach from the
                // cache instead of spending a request; the rest translate
                // again when an attempt can actually run.
                if key_ready {
                    this.maybe_translate(cx);
                } else {
                    this.reattach_translations(cx);
                }
            } else if key_ready {
                // Translation was switched on, or the custom server's address or
                // model changed: the sheet on screen is translated if it has none
                // yet, and what is already translated is left alone.
                this.maybe_translate(cx);
            } else {
                // Switched on under a provider whose key is not saved yet:
                // what is already kept for it still shows.
                this.reattach_translations(cx);
            }
        })
        .detach();
        let enabled = settings.read(cx).lyrics_enabled();
        let enabled_providers = settings.read(cx).lyrics_providers().to_vec();
        let priority = settings.read(cx).lyrics_provider_priority();
        let worded_first = settings.read(cx).lyrics_word_synced_first();
        let translation_enabled = settings.read(cx).lyrics_translation_enabled();
        let translation_provider = settings.read(cx).translation_provider();
        let translation_provider_name = translation_provider.name().to_owned();
        let translation_has_key = settings
            .read(cx)
            .translation_key_saved(translation_provider);
        let translation_key_revision = settings.read(cx).translation_key_revision();
        let translation_base_url = settings.read(cx).translation_base_url().to_owned();
        let translation_model = settings.read(cx).translation_model().to_owned();
        let translation_target = settings.read(cx).translation_target();
        let scripts = scripts_of(settings.read(cx));
        let offline_mode = settings.read(cx).offline_mode();
        let store = Sheets::new(storage::Cache::standard());
        let moving = store.clone();
        let migration = cx
            .background_executor()
            .spawn(async move { moving.migrate() });
        Self {
            state: LyricsState::Idle,
            hits: Vec::new(),
            chosen: 0,
            picked: false,
            settled: false,
            revision: 0,
            following: None,
            following_query: None,
            song: 0,
            recent: VecDeque::new(),
            store,
            unsaved: Vec::new(),
            providers,
            enabled,
            enabled_providers,
            local_online: settings.read(cx).lyrics_for_local_files(),
            offline: settings.read(cx).offline_mode(),
            priority,
            worded_first,
            scripts,
            playback,
            queue,
            session,
            settings,
            io,
            task: None,
            ahead: None,
            ahead_of: None,
            preparing: Vec::new(),
            romanizing: None,
            stamp: 0,
            save: None,
            http: music::translate::translation_client().ok(),
            translate_task: None,
            translate_abort: Arc::default(),
            translate_offline: Arc::new(AtomicBool::new(offline_mode)),
            translate_generation: 0,
            translate_failed_for: None,
            translation_enabled,
            translation_provider_name,
            translation_has_key,
            translation_key_revision,
            translation_base_url,
            translation_model,
            translation_target,
            _migration: migration,
        }
    }

    pub fn state(&self) -> &LyricsState {
        &self.state
    }

    pub fn following(&self) -> Option<&TrackId> {
        self.following.as_ref()
    }

    /// Changes whenever the sheet starts following another song, a station's next one included.
    pub fn song(&self) -> u64 {
        self.song
    }

    pub fn hits(&self) -> &[LyricsHit] {
        &self.hits
    }

    pub fn current(&self) -> Option<&LyricsHit> {
        self.hits.get(self.chosen)
    }

    /// Looks up the lyrics for a song without changing the sheet the player follows.
    pub(crate) fn for_song(
        &self,
        id: &TrackId,
        track: &Track,
        cx: &App,
    ) -> Task<Result<music::Lyrics, LyricsState>> {
        let query = self.query(track, id, cx);
        if self.following.as_ref() == Some(id)
            && self
                .following_query
                .as_ref()
                .is_some_and(|following| following.asks_same(&query))
            && self.state == LyricsState::Ready
            && let Some(hit) = self.current()
        {
            return Task::ready(Ok(hit.lyrics.clone()));
        }

        let settings = self.settings.read(cx);
        let priority = settings.lyrics_provider_priority();
        let worded_first = settings.lyrics_word_synced_first();
        let scripts = scripts_of(settings);
        let (enabled, asked) = self.sources(id, cx);
        let cached = match self.recent.iter().find(|(held, _)| held == id) {
            Some((_, found)) => Task::ready(Some(found.clone())),
            None => self.stored(id, track, cx),
        };
        let io = self.io.clone();

        cx.background_executor().spawn(async move {
            let cached = cached.await.unwrap_or_default();
            let providers = cached.pending(asked, &query, &enabled);
            let mut hits = cached.held(&enabled, &providers);
            let all_failed = match providers.is_empty() {
                true => false,
                false => {
                    let (sender, mut incoming) = tokio::sync::mpsc::unbounded_channel();
                    let search = query.clone();
                    let worker = io.spawn(async move { gather(providers, search, sender).await });
                    while let Some((_, mut found)) = incoming.recv().await {
                        hits.append(&mut found);
                    }
                    join(worker)
                        .await
                        .map_err(|error| LyricsState::Failed(error.to_string()))?
                        .is_empty()
                }
            };
            if all_failed {
                hits = cached.held(&enabled, &[]);
            }

            let instrumental = lyrics::instrumental(&query, &hits);
            let mut romanizer = Romanizer::new(scripts);
            let ranked =
                ordered_with_romanizer(&query, hits, &priority, worded_first, &mut romanizer);
            let state = state_for(&ranked, instrumental);
            if all_failed && state == LyricsState::Missing {
                return Err(LyricsState::Failed(
                    "all lyrics providers failed".to_owned(),
                ));
            }
            ranked.into_iter().next().map(|hit| hit.lyrics).ok_or(state)
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.hits.len() || index == self.chosen {
            return;
        }
        self.chosen = index;
        self.picked = true;
        self.revision = self.revision.wrapping_add(1);
        cx.notify();
        self.maybe_translate(cx);
    }

    pub fn active_line(&self, cx: &Context<Self>) -> Option<usize> {
        let music::Lyrics::Synced { lines } = &self.current()?.lyrics else {
            return None;
        };
        let playback = self.playback.read(cx);
        let position = playback.shown_time(cx).0;
        lyrics::active(lines, position)
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.enabled {
            return self.forget(cx);
        }
        // playback ticks twice a second, almost always with the same track
        if self.still_following(cx) {
            return;
        }
        let shown = self.playback.read(cx).shown_track(cx);
        let Some(track) = shown.as_ref() else {
            return self.forget(cx);
        };
        let Some(id) = track.id.as_ref() else {
            return self.forget(cx);
        };
        if id.is_station() {
            return self.follow_station(track, id, cx);
        }
        let query = self.query(track, id, cx);
        if self.following.as_ref() == Some(id) {
            if self
                .following_query
                .as_ref()
                .is_some_and(|following| following.asks_same(&query))
            {
                return;
            }
            self.task = None;
            self.ahead = None;
            self.ahead_of = None;
            self.recent.retain(|(held, _)| held != id);
        }
        self.following_query = Some(query);
        let (track, id) = (track.clone(), id.to_owned());
        if self.following.as_ref() != Some(&id) {
            self.song = self.song.wrapping_add(1);
        }
        self.following = Some(id.clone());
        self.chosen = 0;
        self.picked = false;
        self.settled = false;
        self.translate_task = None;
        self.abort_translation();
        self.translate_generation = self.translate_generation.wrapping_add(1);
        self.translate_failed_for = None;
        self.revision = self.revision.wrapping_add(1);

        let query = self.query(&track, &id, cx);
        // A file's own lyrics are never cached, so an edit to its tags shows on the next play.
        if !self.reads_file(&id, cx)
            && let Some(found) = self.recall(&id)
            && found.usable(&query, &self.enabled_providers)
        {
            let covered = self
                .asked(&id, cx)
                .iter()
                .all(|provider| found.covers(provider));
            let ahead = match self.ahead_of.as_ref() == Some(&id) {
                true => {
                    self.ahead_of = None;
                    self.ahead.take()
                }
                false => None,
            };
            self.show(&id, &found, &query, cx);
            // A source that has not answered yet, such as one that failed last time, is asked
            // again behind the held answer, which stays up unless that source beats it. The
            // lookup ranks the held answer along with what arrives, so it takes over from a
            // ranking `show` started.
            if !covered {
                self.settled = false;
                self.task = Some(ahead.unwrap_or_else(|| self.fetch(id, track, cx)));
            }
            return;
        }
        self.load(id, track, cx);
    }

    /// Looks up the song a playing station says it plays and shows its lyrics unsynced, since
    /// nothing tells how far into the song the stream is. A station that names no artist, or no
    /// song, shows none. Nothing is held under the station, because its id stands for every
    /// song it plays; a translation is kept under the song itself.
    fn follow_station(&mut self, track: &Track, id: &TrackId, cx: &mut Context<Self>) {
        let Some(query) = station_query(track) else {
            return self.forget(cx);
        };
        if self.following.as_ref() == Some(id)
            && self
                .following_query
                .as_ref()
                .is_some_and(|following| following.asks_same(&query))
        {
            return;
        }
        self.following = Some(id.clone());
        self.following_query = Some(query.clone());
        self.song = self.song.wrapping_add(1);
        // The previous song's translation speaks for words no longer on
        // screen; stop it so this song's can start when its lyrics land.
        self.translate_task = None;
        self.abort_translation();
        self.translate_generation = self.translate_generation.wrapping_add(1);
        self.translate_failed_for = None;
        self.hits.clear();
        self.chosen = 0;
        self.picked = false;
        self.settled = false;
        self.revision = self.revision.wrapping_add(1);
        self.state = LyricsState::Loading;
        cx.notify();

        let (_, asked) = self.sources(id, cx);
        let ranking = self.ranking(query.clone());
        let scripts = ranking.scripts;
        let (io, id, song) = (self.io.clone(), id.clone(), self.song);
        self.task = Some(cx.spawn(async move |this, cx| {
            let (sender, mut incoming) = tokio::sync::mpsc::unbounded_channel();
            let search = query.clone();
            let worker = io.spawn(async move { gather(asked, search, sender).await });
            let mut hits = Vec::new();
            while let Some((_, mut found)) = incoming.recv().await {
                hits.append(&mut found);
            }
            let answered = join(worker).await;
            let (ranked, instrumental) = cx
                .background_executor()
                .spawn(async move {
                    let instrumental = lyrics::instrumental(&query, &hits);
                    let mut romanizer = Romanizer::new(ranking.scripts);
                    let ranked = unsynced(&query, hits, &ranking.priority, &mut romanizer);
                    (ranked, instrumental)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.song != song || !this.finished(&id) {
                    return;
                }
                if let Err(error) = answered {
                    log::warn!("lyrics: cannot look up the station's song: {error:#}");
                    this.state = LyricsState::Failed(crate::blamed(&error, cx));
                    return cx.notify();
                }
                crate::Network::reached(cx);
                this.settled = true;
                this.pin(ranked, None);
                this.state = state_for(&this.hits, instrumental);
                this.catch_up(scripts, cx);
                cx.notify();
                // A station's song translates like any other; it is kept
                // under the song, not the station (see
                // `translation_cache_id`), so the next song the station
                // plays never inherits this one's translation.
                this.reattach_translations(cx);
                this.maybe_translate(cx);
            })
            .ok();
        }));
    }

    /// Checks the local track against the current query without cloning it. Steered tracks
    /// return false so [`Self::follow`] can compare their snapshots.
    fn still_following(&self, cx: &App) -> bool {
        let (Some(following), Some(query)) =
            (self.following.as_ref(), self.following_query.as_ref())
        else {
            return false;
        };
        let playback = self.playback.read(cx);
        if playback.steered(cx).is_some() {
            return false;
        }
        let Some(track) = playback.track() else {
            return false;
        };
        track
            .id
            .as_ref()
            .is_some_and(|id| !id.is_station() && *id == *following)
            && asks(
                query,
                track,
                self.session.read(cx).track_slug(following),
                following,
            )
    }

    /// Puts the held answer on screen as ranked for the current settings. Without that ranking
    /// it ranks one off the main thread and keeps a ranking of the same sources up meanwhile.
    fn show(&mut self, id: &TrackId, found: &Found, query: &LyricsQuery, cx: &mut Context<Self>) {
        let ranking = self.ranking(query.clone());
        if let Some(shown) = found.shown.as_ref().filter(|shown| {
            shown.ranking.query.asks_same(&ranking.query)
                && shown.ranking.enabled == ranking.enabled
        }) {
            if shown.ranking.ranks_like(&ranking) {
                log::debug!("lyrics: showing the answer ranked ahead");
                return self.put(shown, cx);
            }
            self.hits = shown.hits.clone();
            self.state = state_for(&self.hits, shown.instrumental);
        } else {
            self.hits.clear();
            self.state = LyricsState::Loading;
        }
        cx.notify();
        let (hits, stamp, id) = (found.hits.clone(), found.stamp, id.to_owned());
        self.task = Some(cx.spawn(async move |this, cx| {
            let shown = cx
                .background_executor()
                .spawn(async move { Arc::new(ranking.show(&hits)) })
                .await;
            this.update(cx, |this, cx| {
                // Translations were cleared while this ranking was being
                // made: its copies belong to the old setup.
                let current = this
                    .recent
                    .iter()
                    .find(|(held, _)| held == &id)
                    .is_some_and(|(_, found)| found.stamp == stamp);
                let shown = if current {
                    shown
                } else {
                    let mut shown = (*shown).clone();
                    for hit in &mut shown.hits {
                        drop_translations(&mut hit.lyrics);
                    }
                    Arc::new(shown)
                };
                this.remember(&id, stamp, shown.clone());
                if this.finished(&id) {
                    this.put(&shown, cx);
                }
            })
            .ok();
        }));
    }

    /// Puts a settled ranking on screen.
    fn put(&mut self, shown: &Shown, cx: &mut Context<Self>) {
        self.task = None;
        self.settled = true;
        let before = self.current().map(|hit| hit.lyrics.clone());
        self.pin(shown.hits.clone(), None);
        // A replay ranks an untranslated copy over the translated sheet that
        // was on screen: keep its translation instead of dropping it and
        // spending another request.
        if let Some(before) = before.filter(translated)
            && let Some(hit) = self.hits.get_mut(self.chosen)
            && !translated(&hit.lyrics)
            && lyrics::fingerprint(&hit.lyrics) == lyrics::fingerprint(&before)
            && let Some(merged) = attach_translation(&hit.lyrics, &before)
        {
            hit.lyrics = merged;
        }
        self.state = state_for(&self.hits, shown.instrumental);
        cx.notify();
        self.catch_up(shown.ranking.scripts, cx);
        self.reattach_translations(cx);
        self.maybe_translate(cx);
        self.prefetch(cx);
    }

    /// Ranks the answer held for `id` off the main thread and keeps the ranking with it, so the
    /// track shows its lyrics the moment it starts, whether it comes up next or is played again.
    fn prepare(&mut self, id: &TrackId, query: &LyricsQuery, cx: &mut Context<Self>) {
        let ranking = self.ranking(query.clone());
        let Some((_, found)) = self.recent.iter().find(|(held, _)| held == id) else {
            return;
        };
        let stamp = found.stamp;
        let ranked = found
            .shown
            .as_ref()
            .is_some_and(|shown| shown.ranking.ranks_like(&ranking));
        let ranking_now = self
            .preparing
            .iter()
            .any(|(held, at, _)| held == id && *at == stamp);
        if ranked || ranking_now {
            return;
        }
        let (hits, key) = (found.hits.clone(), id.to_owned());
        let task = cx.spawn(async move |this, cx| {
            let shown = cx
                .background_executor()
                .spawn(async move { Arc::new(ranking.show(&hits)) })
                .await;
            this.update(cx, |this, _| {
                this.preparing
                    .retain(|(held, at, _)| *held != key || *at != stamp);
                this.remember(&key, stamp, shown);
            })
            .ok();
        });
        self.preparing.push((id.to_owned(), stamp, task));
    }

    /// Keeps a ranking with the answer held for `id`, unless another answer took its place.
    fn remember(&mut self, id: &TrackId, stamp: u64, shown: Arc<Shown>) {
        if let Some((_, found)) = self
            .recent
            .iter_mut()
            .find(|(held, found)| held == id && found.stamp == stamp)
        {
            found.shown = Some(shown);
        }
    }

    /// What a ranking for the screen is made with now, for `query`: the settings this entity
    /// follows, which its settings observer keeps current.
    fn ranking(&self, query: LyricsQuery) -> Ranking {
        Ranking {
            query,
            enabled: self.enabled_providers.clone(),
            priority: self.priority.clone(),
            worded_first: self.worded_first,
            scripts: self.scripts,
        }
    }

    /// Whether `ranking` is what [`Self::ranking`] makes now for `track` under `id`, compared
    /// field by field instead of built.
    fn ranks_now(&self, ranking: &Ranking, track: &Track, id: &TrackId, cx: &App) -> bool {
        ranking.enabled == self.enabled_providers
            && ranking.priority == self.priority
            && ranking.worded_first == self.worded_first
            && ranking.scripts == self.scripts
            && asks(
                &ranking.query,
                track,
                self.session.read(cx).track_slug(id),
                id,
            )
    }

    /// Romanizes the sheets on screen again when they were ranked for fewer scripts than the
    /// listener reads now, which happens when one is turned on while they are ranked.
    fn catch_up(&mut self, romanized: Scripts, cx: &mut Context<Self>) {
        if !romanized.covers(self.scripts) {
            self.reromanize(cx);
        }
    }

    /// Romanizes the current sheets in the background. Applies the result only when the same
    /// sheets are still on screen and at least one gained a romanization.
    fn reromanize(&mut self, cx: &mut Context<Self>) {
        if self.hits.is_empty() {
            return;
        }
        let shown = self.hits.clone();
        let mut hits = shown.clone();
        let scripts = self.scripts;
        self.romanizing = Some(cx.spawn(async move |this, cx| {
            let hits = cx
                .background_executor()
                .spawn(async move {
                    Romanizer::new(scripts).hits(&mut hits);
                    hits
                })
                .await;
            this.update(cx, |this, cx| {
                // Merge, never replace: a translation that landed while this
                // ran stays, and only the romanization is copied over, onto
                // the same words it was made from.
                let mut fresh = false;
                for (now, (then, romanized)) in
                    this.hits.iter_mut().zip(shown.iter().zip(hits.iter()))
                {
                    if lyrics::fingerprint(&now.lyrics) != lyrics::fingerprint(&then.lyrics) {
                        continue;
                    }
                    if let Some(merged) = merge_romanization(&now.lyrics, &romanized.lyrics)
                        && merged != now.lyrics
                    {
                        now.lyrics = merged;
                        fresh = true;
                    }
                }
                if !fresh {
                    return;
                }
                this.revision = this.revision.wrapping_add(1);
                cx.notify();
            })
            .ok();
        }));
    }

    /// The answer held in memory for `id`, which becomes the most recently used.
    fn recall(&mut self, id: &TrackId) -> Option<Found> {
        let index = self.recent.iter().position(|(held, _)| held == id)?;
        let entry = self.recent.remove(index)?;
        let found = entry.1.clone();
        self.recent.push_front(entry);
        Some(found)
    }

    fn recalls(&self, id: &TrackId) -> bool {
        self.recent.iter().any(|(held, _)| held == id)
    }

    /// Holds `found` in memory as the newest answer, letting the oldest go past `RECENT`, and
    /// returns the stamp it is held under.
    fn hold(&mut self, id: TrackId, mut found: Found) -> u64 {
        self.stamp += 1;
        found.stamp = self.stamp;
        self.recent.retain(|(held, _)| *held != id);
        self.recent.push_front((id, found));
        self.recent.truncate(RECENT);
        self.stamp
    }

    /// Reads the answer stored for `id` off the main thread.
    fn stored(&self, id: &TrackId, track: &Track, cx: &App) -> Task<Option<Found>> {
        let key = self.key(id, track, cx);
        let local = id.is_local();
        let known: Vec<&'static str> = self
            .providers
            .iter()
            .map(|provider| provider.name())
            .collect();
        let store = self.store.clone();
        cx.background_executor().spawn(async move {
            // Records written before the local key became the file path alone carry
            // a metadata hash after it; find the newest of those rather than lose
            // lyrics that are already stored.
            let found = store
                .get(&key, &known)
                .or_else(|| local.then(|| store.get_prefix(&format!("{key}:"), &known))?);
            found.map(|(mut hits, answered)| {
                // Rows written before translations moved under their own key
                // can carry one in the track's row, in whatever language was
                // chosen then. Drop it: the stored translation for the setup
                // now chosen re-attaches by its own key.
                for hit in &mut hits {
                    drop_translations(&mut hit.lyrics);
                }
                Found {
                    hits,
                    answered,
                    stamp: 0,
                    shown: None,
                }
            })
        })
    }

    /// One key per track. The stored answer covers every service that has replied, whichever
    /// are enabled now, and the selection is applied when it is shown. Services that replied
    /// empty are asked again while the stored answer holds nothing usable.
    fn key(&self, id: &TrackId, _track: &Track, cx: &App) -> String {
        // A local track's id already names its file, so the key is the path alone.
        // Hashing the title, artists, album, and exact duration into it made the
        // key change whenever the duration was rounded differently after a
        // restart -- and `DefaultHasher` is seeded per process, so the key never
        // survived a restart at all and stored lyrics were never found again.
        lyrics_key(self.session.read(cx).track_slug(id), id)
    }

    /// The providers a lookup for `id` may ask. The file's own lyrics are read only for a local
    /// file, and the services only when its metadata may go online.
    fn asked(&self, id: &TrackId, cx: &App) -> Vec<Arc<dyn LyricsProvider>> {
        let online = self.online(id, cx);
        let reads_file = self.reads_file(id, cx);
        let settings = self.settings.read(cx);
        self.providers
            .iter()
            .filter(|provider| settings.lyrics_provider_enabled(provider.name()))
            .filter(|provider| match provider.name() == LOCAL {
                true => reads_file,
                false => online,
            })
            .cloned()
            .collect()
    }

    /// Sources whose cached sheets may be shown and sources this lookup may contact.
    fn sources(&self, id: &TrackId, cx: &App) -> (Vec<&'static str>, Vec<Arc<dyn LyricsProvider>>) {
        let settings = self.settings.read(cx);
        let enabled = self
            .providers
            .iter()
            .map(|provider| provider.name())
            .filter(|name| settings.lyrics_provider_enabled(name))
            .collect();
        let mut asked = self.asked(id, cx);
        if crate::Network::offline(cx) {
            asked.retain(|provider| provider.name() == LOCAL);
        }
        (enabled, asked)
    }

    fn query(&self, track: &Track, id: &TrackId, cx: &App) -> LyricsQuery {
        let key = self
            .session
            .read(cx)
            .provider_for(id)
            .map(|provider| TrackKey {
                provider: provider.slug(),
                kind: provider.kind(),
                id: id.to_string(),
            });
        query_for(track, key)
    }

    /// Whether the services may be asked about this track, which a local file only allows when
    /// the user lets its metadata go online.
    fn online(&self, id: &TrackId, cx: &App) -> bool {
        !id.is_local() || self.settings.read(cx).lyrics_for_local_files()
    }

    fn reads_file(&self, id: &TrackId, cx: &App) -> bool {
        id.is_local() && self.settings.read(cx).lyrics_provider_enabled(LOCAL)
    }

    /// Ends a lookup's bookkeeping; true when it was for the track on screen.
    fn finished(&mut self, id: &TrackId) -> bool {
        let current = self.following.as_ref() == Some(id);
        if current {
            self.task = None;
        }
        if self.ahead_of.as_ref() == Some(id) {
            self.ahead_of = None;
        }
        current
    }

    fn forget(&mut self, cx: &mut Context<Self>) {
        if self.following.is_none() {
            return;
        }
        self.task = None;
        self.translate_task = None;
        self.abort_translation();
        self.translate_generation = self.translate_generation.wrapping_add(1);
        self.translate_failed_for = None;
        self.following = None;
        self.following_query = None;
        self.song = self.song.wrapping_add(1);
        self.hits.clear();
        self.chosen = 0;
        self.picked = false;
        self.settled = false;
        self.revision = self.revision.wrapping_add(1);
        self.state = LyricsState::Idle;
        cx.notify();
    }

    fn load(&mut self, id: TrackId, track: Track, cx: &mut Context<Self>) {
        self.hits.clear();
        self.state = LyricsState::Loading;
        cx.notify();

        if self.ahead_of.as_ref() == Some(&id) && self.ahead.is_some() {
            self.task = self.ahead.take();
            self.ahead_of = None;
            return;
        }
        self.task = Some(self.fetch(id, track, cx));
    }

    fn prefetch(&mut self, cx: &mut Context<Self>) {
        if !self.enabled || self.task.is_some() || self.ahead_settled(cx) {
            return;
        }
        let queue = self.playback.read(cx).shown_queue(cx);
        let Some(track) = queue.track(QueuePosition::Upcoming(0), cx) else {
            return;
        };
        let Some(id) = track.id.clone().filter(|id| !id.is_station()) else {
            return;
        };
        if self.ahead_of.as_ref() == Some(&id) {
            return;
        }
        if self.recalls(&id) {
            // an answer held from an earlier play is ranked ahead like one looked up for it,
            // except a file's own lyrics, which are read again on every play
            if !self.reads_file(&id, cx) {
                let query = self.query(&track, &id, cx);
                self.prepare(&id, &query, cx);
            }
            return;
        }
        self.ahead_of = Some(id.clone());
        self.ahead = Some(self.fetch(id, track, cx));
    }

    /// Checks the local queue for an upcoming track that still needs a lookup or ranking.
    /// Steered queues return false so [`Self::prefetch`] can read their snapshots.
    fn ahead_settled(&self, cx: &App) -> bool {
        if self.playback.read(cx).steered(cx).is_some() {
            return false;
        }
        let Some(track) = self.queue.read(cx).upcoming().next() else {
            return true;
        };
        let Some(id) = track.id.as_ref().filter(|id| !id.is_station()) else {
            return true;
        };
        self.ahead_of.as_ref().is_some_and(|ahead| id == ahead)
            || self.recent.iter().any(|(held, found)| {
                id == held
                    && (found
                        .shown
                        .as_ref()
                        .is_some_and(|shown| self.ranks_now(&shown.ranking, track, held, cx))
                        || self.reads_file(held, cx)
                        || self
                            .preparing
                            .iter()
                            .any(|(at, stamp, _)| at == held && *stamp == found.stamp))
            })
    }

    /// Looks in memory and on disk before asking providers for missing answers or fresh file
    /// tags. Ranks cached and incoming sheets together in the background as replies arrive.
    fn fetch(&mut self, id: TrackId, track: Track, cx: &mut Context<Self>) -> Task<()> {
        let (enabled, asked) = self.sources(&id, cx);
        let key = self.key(&id, &track, cx);
        let remembered = self.recall(&id);
        let stored = remembered.is_none().then(|| self.stored(&id, &track, cx));
        let query = self.query(&track, &id, cx);
        let ranking = Arc::new(self.ranking(query.clone()));
        let request = self.settings.read(cx).translation_request();
        let identity = (request.cache_identity(), request.target.clone());
        let provider_names: Vec<&'static str> = self
            .providers
            .iter()
            .map(|provider| provider.name())
            .collect();
        let store = self.store.clone();
        let io = self.io.clone();
        cx.spawn(async move |this, cx| {
            let cached = match stored {
                Some(stored) => stored.await,
                None => remembered,
            };
            let mut cached = cached;
            if let Some(found) = cached.as_mut() {
                let (mut held, id, query) = (found.clone(), id.clone(), query.clone());
                let identity = identity.clone();
                // the copy shown below has to carry the stamp, so its ranking is kept with it
                let stamp = this.update(cx, |this, cx| {
                    // The setup may have moved while the stored answer was
                    // read: a translation from the old setup is not held
                    // again under the new one.
                    let current = this.settings.read(cx).translation_request();
                    if (current.cache_identity(), current.target) != identity {
                        strip_translations(&mut held.hits);
                        if let Some(shown) = held.shown.as_mut() {
                            strip_translations(&mut Arc::make_mut(shown).hits);
                        }
                    }
                    let stamp = this.hold(id.clone(), held);
                    // An answer read ahead of its song is ranked for the screen at once, so a
                    // skip to it finds it ready while a source is still being asked.
                    if this.following.as_ref() != Some(&id) {
                        this.prepare(&id, &query, cx);
                    }
                    stamp
                });
                if let Ok(stamp) = stamp {
                    found.stamp = stamp;
                }
            }
            let cached = cached.unwrap_or_default();
            let providers = cached.pending(asked, &query, &enabled);
            if providers.is_empty() {
                let mut cached = cached;
                this.update(cx, |this, cx| {
                    let current = this.settings.read(cx).translation_request();
                    if (current.cache_identity(), current.target) != identity {
                        strip_translations(&mut cached.hits);
                        if let Some(shown) = cached.shown.as_mut() {
                            strip_translations(&mut Arc::make_mut(shown).hits);
                        }
                    }
                    match this.finished(&id) {
                        true => {
                            log::debug!("lyrics: showing the stored answer");
                            this.show(&id, &cached, &query, cx);
                        }
                        false => this.prepare(&id, &query, cx),
                    }
                })
                .ok();
                return;
            }

            // The cached hits from enabled sources go in first, as if they had just arrived.
            let held = cached.held(&enabled, &providers);
            let (sender, mut incoming) = tokio::sync::mpsc::unbounded_channel();
            if !held.is_empty() {
                sender.send((None, held)).ok();
            }
            let requested: Vec<&'static str> =
                providers.iter().map(|provider| provider.name()).collect();
            let mut pending = requested.clone();
            let worker = io.spawn(async move { gather(providers, query, sender).await });
            let background = cx.background_executor().clone();
            let mut romanizer = Romanizer::new(ranking.scripts);
            let mut hits = Vec::new();
            let mut ranked = Vec::new();
            let mut instrumental = false;
            let mut displayed: Option<LyricsHit> = None;
            let mut synced = false;

            while let Some((from, mut found)) = incoming.recv().await {
                pending.retain(|name| Some(*name) != from);
                // A sheet carries no translation of its own: re-attach one stored for these
                // exact words in the language now chosen, before the sheet is painted, so a
                // restart never shows the untranslated sheet or spends a request.
                for hit in found.iter_mut().filter(|hit| !translated(&hit.lyrics)) {
                    let store = store.clone();
                    let known = provider_names.clone();
                    let track_id = id.to_string();
                    let sheet = hit.lyrics.clone();
                    let request = request.clone();
                    let stored = cx
                        .background_executor()
                        .spawn(async move {
                            stored_translation(&store, &track_id, &sheet, &request, &known)
                        })
                        .await;
                    let Some(stored) = stored else {
                        continue;
                    };
                    // The setup may have moved while the database was read: only a
                    // translation for the setup now chosen is attached.
                    let current = this
                        .update(cx, |this, cx| {
                            let request = this.settings.read(cx).translation_request();
                            (request.cache_identity(), request.target)
                        })
                        .ok();
                    if current.as_ref() != Some(&identity) {
                        continue;
                    }
                    if translated(&stored) {
                        hit.lyrics = stored;
                    }
                }
                // Reshaping a karaoke sheet and romanizing what survives the ranking can take
                // milliseconds, so it never runs on the main thread. The romanizer goes along,
                // so a sheet seen in an earlier ranking is not romanized again.
                let order = ranking.clone();
                (hits, ranked, instrumental, romanizer) = background
                    .spawn(async move {
                        let mut hits = hits;
                        hits.extend(found);
                        let instrumental = lyrics::instrumental(&order.query, &hits);
                        let ranked = order.order(hits.clone(), &mut romanizer);
                        (hits, ranked, instrumental, romanizer)
                    })
                    .await;
                let Some(best) = ranked.first().cloned() else {
                    continue;
                };
                if !synced || best.lyrics.synced() {
                    synced = best.lyrics.synced();
                    displayed = Some(best);
                }
                let waiting = displayed.as_ref().is_some_and(|displayed| {
                    awaits_better(
                        &ranking.query,
                        displayed,
                        &pending,
                        &ranking.priority,
                        ranking.worded_first,
                    )
                });
                let (mut painted, mut anchor) = (ranked.clone(), displayed.clone());
                let identity = identity.clone();
                this.update(cx, |this, cx| {
                    if this.following.as_ref() != Some(&id) {
                        return;
                    }
                    // A ranking captured under an older setup must not publish
                    // its translations after the setup moved.
                    let current = this.settings.read(cx).translation_request();
                    if (current.cache_identity(), current.target) != identity {
                        strip_translations(&mut painted);
                        if let Some(anchor) = anchor.as_mut() {
                            drop_translations(&mut anchor.lyrics);
                        }
                    }
                    this.paint(painted, anchor.as_ref(), waiting, ranking.scripts, cx);
                })
                .ok();
            }

            let answered = join(worker).await;

            this.update(cx, |this, cx| {
                let mut cached = cached;
                let current_request = this.settings.read(cx).translation_request();
                if (current_request.cache_identity(), current_request.target) != identity {
                    strip_translations(&mut ranked);
                    // Retained sheets from before the change are held again
                    // below; their old translations must not come back with
                    // them and show under the new setup.
                    strip_translations(&mut cached.hits);
                    if let Some(displayed) = displayed.as_mut() {
                        drop_translations(&mut displayed.lyrics);
                    }
                }
                let current = this.finished(&id);
                match answered {
                    Ok(answered) => {
                        crate::Network::reached(cx);
                        // Failed requests can leave old sheets in the cache that this ranking
                        // did not see.
                        let reusable = !this.reads_file(&id, cx)
                            && !cached.hits.iter().any(|hit| {
                                enabled.contains(&hit.source)
                                    && requested.contains(&hit.source)
                                    && !answered.contains(&hit.source)
                            });
                        let stamp = this.keep(id.clone(), key, cached, &hits, answered, cx);
                        match stamp {
                            Some(stamp) if reusable => this.remember(
                                &id,
                                stamp,
                                Arc::new(Shown {
                                    hits: ranked.clone(),
                                    instrumental,
                                    ranking: ranking.as_ref().clone(),
                                }),
                            ),
                            // An answer a source left out of is still ranked for the screen
                            // with everything held, and that source is asked again when it
                            // shows.
                            Some(_) if !this.reads_file(&id, cx) => {
                                this.prepare(&id, &ranking.query, cx);
                            }
                            _ => {}
                        }
                        if current {
                            this.settle(
                                ranked,
                                displayed.as_ref(),
                                instrumental,
                                ranking.scripts,
                                cx,
                            );
                        }
                    }
                    Err(error) => {
                        log::warn!("lyrics: cannot look up {}: {error:#}", track.name);
                        let reason = crate::blamed(&error, cx);
                        if current {
                            this.state = LyricsState::Failed(reason);
                            cx.notify();
                        }
                    }
                }
            })
            .ok();
        })
    }

    /// Shows the first synced sheet as replies arrive. A synced sheet settles the lookup when
    /// no pending source can beat it.
    fn paint(
        &mut self,
        ranked: Vec<LyricsHit>,
        displayed: Option<&LyricsHit>,
        waiting: bool,
        romanized: Scripts,
        cx: &mut Context<Self>,
    ) {
        if self.settled {
            return;
        }
        let synced = self
            .prospect(&ranked, displayed)
            .is_some_and(|hit| hit.lyrics.synced());
        if !synced || (waiting && !self.hits.is_empty()) {
            return;
        }
        match waiting {
            false => {
                log::debug!("lyrics: settling on a synced answer as it arrives");
                self.settled = true;
            }
            true => log::debug!("lyrics: showing the first synced answer while the rest arrive"),
        }
        self.apply(ranked, displayed, cx);
        self.catch_up(romanized, cx);
    }

    fn apply(
        &mut self,
        ranked: Vec<LyricsHit>,
        displayed: Option<&LyricsHit>,
        cx: &mut Context<Self>,
    ) {
        self.pin(ranked, displayed);
        if !self.hits.is_empty() {
            self.state = LyricsState::Ready;
        }
        cx.notify();
    }

    /// The hit a ranking would put on screen.
    fn prospect<'a>(
        &'a self,
        ranked: &'a [LyricsHit],
        displayed: Option<&'a LyricsHit>,
    ) -> Option<&'a LyricsHit> {
        let anchor = match self.picked {
            true => self.hits.get(self.chosen),
            false => displayed,
        };
        anchor
            .and_then(|anchor| ranked.iter().find(|hit| same(hit, anchor)))
            .or_else(|| ranked.first())
    }

    /// Stores fresh answers and retains the previous answers from failed sources.
    /// Returns the cache stamp when the lookup can be held in memory.
    fn keep(
        &mut self,
        id: TrackId,
        key: String,
        mut found: Found,
        hits: &[LyricsHit],
        answered: Vec<&'static str>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        // A file's own lyrics are read again on every play, so they are never kept.
        if !self.online(&id, cx) {
            return None;
        }
        let answered: Vec<&'static str> =
            answered.into_iter().filter(|name| *name != LOCAL).collect();
        if !answered.is_empty() {
            found.shown = None;
            found.hits.retain(|hit| !answered.contains(&hit.source));
            found.hits.extend(
                hits.iter()
                    .filter(|hit| answered.contains(&hit.source))
                    .map(|hit| {
                        let mut hit = hit.clone();
                        drop_translations(&mut hit.lyrics);
                        hit
                    }),
            );
            for name in answered {
                if !found.answered.contains(&name) {
                    found.answered.push(name);
                }
            }
            if !found.hits.is_empty() {
                // The track's own row never carries a translation: retained
                // hits may hold one, and saved there it would outlive the
                // language and provider it belongs to. Translations live
                // under their own key.
                let stripped: Vec<LyricsHit> = found
                    .hits
                    .iter()
                    .map(|hit| {
                        let mut hit = hit.clone();
                        drop_translations(&mut hit.lyrics);
                        hit
                    })
                    .collect();
                self.unsaved
                    .push(Sheets::unsaved(key, &stripped, &found.answered));
                self.schedule_save(cx);
            }
        }
        Some(self.hold(id, found))
    }

    /// Puts up the answer once every source has replied. Unless a word-by-word sheet already
    /// settled the question, this is the best there is and nothing may replace it afterwards.
    fn settle(
        &mut self,
        ranked: Vec<LyricsHit>,
        displayed: Option<&LyricsHit>,
        instrumental: bool,
        romanized: Scripts,
        cx: &mut Context<Self>,
    ) {
        if !self.settled {
            log::debug!("lyrics: settling on the best answer");
            self.settled = true;
            self.pin(ranked, displayed);
            self.state = state_for(&self.hits, instrumental);
            self.catch_up(romanized, cx);
        }
        cx.notify();
        self.maybe_translate(cx);
        self.prefetch(cx);
    }

    /// Stops the translation request running on the IO runtime, if any.
    /// Dropping the outer task alone would leave it sending.
    fn abort_translation(&self) {
        if let Ok(mut slot) = self.translate_abort.lock()
            && let Some(handle) = slot.take()
        {
            handle.abort();
        }
    }

    /// Translates the lyrics on screen, once per track, when translation is on and the
    /// current sheet carries no translation yet. A translation already kept for these
    /// words in this language is re-attached with no request, so switching languages
    /// or replaying a track never spends a request twice. A translation that arrives
    /// is kept with the sheet, so the track is not translated again; a failed one is
    /// neither kept nor, unless the request never completed, tried again, and a failure
    /// is toasted about once per track, naming the key only when the failure is about
    /// the key. A run the provider rate-limits waits out the asked-for wait and tries
    /// once more, and only for the same track, sheet, and settings it started with.
    fn maybe_translate(&mut self, cx: &mut Context<Self>) {
        if self.translate_task.is_some() {
            return;
        }
        let Some(id_track) = self.following.clone() else {
            return;
        };
        let id = id_track.to_string();
        if self.state == LyricsState::Instrumental {
            return;
        }
        let Some(hit) = self.current().cloned() else {
            return;
        };
        if translated(&hit.lyrics) {
            return;
        }
        let settings = self.settings.read(cx);
        if !settings.lyrics_translation_enabled() {
            return;
        }
        // Offline mode sends nothing, even while the network is reachable;
        // a translation already kept still re-attaches from the cache.
        if settings.offline_mode() {
            self.reattach_translations(cx);
            return;
        }
        let provider = settings.translation_provider();
        // A provider whose key is not saved yet is never attempted: the attempt could
        // only warn about the missing key, and the settings observer starts it once
        // the key is saved. A translation already kept for this provider still
        // re-attaches from the cache, so picking the provider shows it at once
        // instead of waiting for a replay or the key.
        if !may_send_translation(
            provider.needs_key(),
            settings.translation_key_saved(provider),
        ) {
            self.reattach_translations(cx);
            return;
        }
        // A local file's lyrics go to a translation service only when the
        // listener lets local files be looked up online. A translation already
        // kept still re-attaches from the cache; only the send is gated.
        if !self.online(&id_track, cx) {
            self.reattach_translations(cx);
            return;
        }
        let provider_name = provider.name().to_owned();
        let needs_key = provider.needs_key();
        let toast_key = match &provider {
            music::translate::Provider::Gemini => Some("toast-translation-failed-gemini"),
            music::translate::Provider::OpenAI => Some("toast-translation-failed-openai"),
            music::translate::Provider::OpenAiCompatible => {
                Some("toast-translation-failed-openai-compatible")
            }
            music::translate::Provider::Google => None,
        };
        let request = settings.translation_request();
        let mut first_request = request;
        // Kept under the song, not the station: a station's id stands for
        // every song it plays, so a translation kept under it would be
        // shared by them all. The cache lookup below moves its own copy;
        // the run that settles the attempt keeps this one.
        let cache_id = translation_cache_id(&id_track, self.following_query.as_ref());
        let worker_cache_id = cache_id.clone();
        let provider_names: Vec<&'static str> = self
            .providers
            .iter()
            .map(|provider| provider.name())
            .collect();
        let io = self.io.clone();
        let abort_slot = self.translate_abort.clone();
        let offline_flag = self.translate_offline.clone();
        let retry_offline_flag = self.translate_offline.clone();
        let http = self.http.clone();
        let store = self.store.clone();
        let lyrics = hit.lyrics.clone();
        let first_lyrics = lyrics.clone();
        self.translate_generation = self.translate_generation.wrapping_add(1);
        let generation = self.translate_generation;
        self.translate_task = Some(cx.spawn(async move |this, cx| {
            // The request runs on the tokio runtime, the way the lyrics lookups
            // run theirs: hyper's DNS lookup panics with "there is no reactor
            // running" when polled on GPUI's executor, and that panic aborts the
            // whole process. A failure here only ever shows the original lyrics.
            // The provider's key is read from the OS keychain here, on the app
            // thread's terms, and handed to the request; it is never saved in
            // settings and never logged. A keychain that will not answer leaves
            // the run keyless, which the failure message names as a key problem.
            if let Some(url) = first_request.provider.keychain_url() {
                let read = cx.update(|cx| cx.read_credentials(url)).await;
                if let Ok(Some((_, key))) = read {
                    first_request.api_key = String::from_utf8(key).ok();
                }
            }
            // Classified with the key the request actually carried, so an
            // unreadable answer is not misread as a missing key.
            let outcome_request = first_request.clone();
            let worker = io.spawn(async move {
                // A translation already kept for these words in this language is
                // re-attached with no request: switching languages, or replaying a
                // track, never spends a request twice.
                if let Some(stored) = stored_translation(
                    &store,
                    &worker_cache_id,
                    &first_lyrics,
                    &first_request,
                    &provider_names,
                ) {
                    return Ok(stored);
                }
                if offline_flag.load(Ordering::SeqCst) {
                    anyhow::bail!("offline mode");
                }
                let http = match http {
                    Some(http) => http,
                    None => music::translate::translation_client()?,
                };
                let outcome =
                    music::translate::translate_sheet(&first_lyrics, &first_request, &http).await;
                match outcome {
                    Ok(translated) => Ok(translated),
                    Err(error) => {
                        // A request that never completed is worth one more try, on a
                        // fresh connection: the endpoint may only have been
                        // unreachable for a moment. A rejected request or an
                        // unreadable answer would fail again, so those are not retried.
                        if music::translate::classify_error(&error, &first_request).is_retryable() {
                            match music::translate::translation_client() {
                                Ok(http) => {
                                    music::translate::translate_sheet(
                                        &first_lyrics,
                                        &first_request,
                                        &http,
                                    )
                                    .await
                                }
                                Err(error) => Err(error),
                            }
                        } else {
                            Err(error)
                        }
                    }
                }
            });
            if let Ok(mut slot) = abort_slot.lock() {
                *slot = Some(worker.abort_handle());
            }
            let outcome = join(worker).await;
            let retry = this.update(cx, |this, cx| {
                this.finish_translation_attempt(
                    TranslationAttempt {
                        outcome,
                        id: &id,
                        cache_id: &cache_id,
                        hit: &hit,
                        lyrics: &lyrics,
                        generation,
                        request: &outcome_request,
                        provider_name: &provider_name,
                        needs_key,
                        toast_key,
                    },
                    cx,
                )
            });
            let Ok(Some(wait)) = retry else {
                return;
            };
            // The wait runs on this outer task, so the sheet is re-checked on the
            // entity's thread before the second request is spent.
            cx.background_executor().timer(wait).await;
            let attempt = this.update(cx, |this, cx| {
                this.wake_delayed_retry(generation, &id, &lyrics, &outcome_request, cx)
            });
            let Ok(Some(request)) = attempt else {
                return;
            };
            let mut request = request;
            if let Some(url) = request.provider.keychain_url() {
                let read = cx.update(|cx| cx.read_credentials(url)).await;
                if let Ok(Some((_, key))) = read {
                    request.api_key = String::from_utf8(key).ok();
                }
            }
            let kind_request = request.clone();
            let retry_lyrics = lyrics.clone();
            let worker = io.spawn(async move {
                if retry_offline_flag.load(Ordering::SeqCst) {
                    anyhow::bail!("offline mode");
                }
                let http = music::translate::translation_client()?;
                music::translate::translate_sheet(&retry_lyrics, &request, &http).await
            });
            if let Ok(mut slot) = abort_slot.lock() {
                *slot = Some(worker.abort_handle());
            }
            let outcome = join(worker).await;
            this.update(cx, |this, cx| {
                this.finish_delayed_attempt(
                    TranslationAttempt {
                        outcome,
                        id: &id,
                        cache_id: &cache_id,
                        hit: &hit,
                        lyrics: &lyrics,
                        generation,
                        request: &kind_request,
                        provider_name: &provider_name,
                        needs_key,
                        toast_key,
                    },
                    cx,
                )
            })
            .ok();
        }));
    }

    /// Settles a first translation attempt on the entity's thread. A rate limit
    /// schedules the one delayed retry and answers how long to wait, with no toast
    /// yet; anything else is settled here and answers `None`. A run the world has
    /// moved past is dropped, and the sheet on screen is handed a fresh attempt.
    fn finish_translation_attempt(
        &mut self,
        attempt: TranslationAttempt<'_>,
        cx: &mut Context<Self>,
    ) -> Option<Duration> {
        if let Some(reason) = self.translation_skip_reason(
            attempt.generation,
            attempt.id,
            attempt.lyrics,
            attempt.request,
            cx,
        ) {
            if reason != "superseded" {
                self.translate_task = None;
                log::debug!("lyrics: discarding a translation: {reason}");
                self.maybe_translate(cx);
            }
            return None;
        }
        match attempt.outcome {
            Ok(translated) => {
                self.translate_task = None;
                self.keep_translation(
                    attempt.cache_id,
                    attempt.id,
                    attempt.hit.clone(),
                    translated,
                    cx,
                );
            }
            Err(error) => {
                let kind = music::translate::classify_error(&error, attempt.request);
                if kind.is_rate_limited() {
                    let wait = music::translate::failure_delay(&error)
                        .unwrap_or(TRANSLATE_RETRY_DELAY)
                        .clamp(TRANSLATE_RETRY_MIN, TRANSLATE_RETRY_MAX);
                    log::debug!("lyrics: rate-limited; retrying once in {}s", wait.as_secs());
                    return Some(wait);
                }
                self.translate_task = None;
                // Only the failure's kind is logged: a provider error can name
                // the request it failed on, and a key must never reach the log.
                log::warn!(
                    "lyrics: translation with {} failed: {}",
                    attempt.provider_name,
                    kind.token()
                );
                self.toast_translation_failure(
                    attempt.cache_id,
                    attempt.provider_name,
                    attempt.needs_key,
                    attempt.toast_key,
                    kind,
                    cx,
                );
            }
        }
        None
    }

    /// Wakes a delayed retry: re-checks the track, sheet, and settings before the
    /// second request is spent, and rebuilds the request from the settings now
    /// held. Answers `None` when the retry is skipped, with the slot settled and
    /// the sheet on screen handed a fresh attempt, or superseded, with the slot
    /// left to the run that superseded it.
    fn wake_delayed_retry(
        &mut self,
        generation: u64,
        id: &str,
        lyrics: &music::Lyrics,
        request: &music::translate::TranslateRequest,
        cx: &mut Context<Self>,
    ) -> Option<music::translate::TranslateRequest> {
        match self.translation_skip_reason(generation, id, lyrics, request, cx) {
            Some("superseded") => {
                log::debug!("lyrics: skipping delayed translation retry: superseded");
                None
            }
            Some(reason) => {
                self.translate_task = None;
                log::debug!("lyrics: skipping delayed translation retry: {reason}");
                self.maybe_translate(cx);
                None
            }
            None => {
                let settings = self.settings.read(cx);
                Some(settings.translation_request())
            }
        }
    }

    /// Settles the delayed retry. It never schedules another: a second rate limit
    /// is toasted about like any other failure.
    fn finish_delayed_attempt(&mut self, attempt: TranslationAttempt<'_>, cx: &mut Context<Self>) {
        if let Some(reason) = self.translation_skip_reason(
            attempt.generation,
            attempt.id,
            attempt.lyrics,
            attempt.request,
            cx,
        ) {
            if reason != "superseded" {
                self.translate_task = None;
                log::debug!("lyrics: discarding a retried translation: {reason}");
                self.maybe_translate(cx);
            }
            return;
        }
        self.translate_task = None;
        match attempt.outcome {
            Ok(translated) => {
                self.keep_translation(
                    attempt.cache_id,
                    attempt.id,
                    attempt.hit.clone(),
                    translated,
                    cx,
                )
            }
            Err(error) => {
                // Only the failure's kind is logged: a provider error can name
                // the request it failed on, and a key must never reach the log.
                let kind = music::translate::classify_error(&error, attempt.request);
                log::warn!(
                    "lyrics: translation with {} failed: {}",
                    attempt.provider_name,
                    kind.token()
                );
                self.toast_translation_failure(
                    attempt.cache_id,
                    attempt.provider_name,
                    attempt.needs_key,
                    attempt.toast_key,
                    kind,
                    cx,
                );
            }
        }
    }

    /// Why a translation run no longer speaks for the sheet on screen, if it does
    /// not: superseded by a newer run, or the track, sheet, provider, language, or
    /// settings moved while it ran. `None` means the run still speaks for it.
    fn translation_skip_reason(
        &self,
        generation: u64,
        id: &str,
        lyrics: &music::Lyrics,
        request: &music::translate::TranslateRequest,
        cx: &Context<Self>,
    ) -> Option<&'static str> {
        if self.translate_generation != generation {
            return Some("superseded");
        }
        if self
            .following
            .as_ref()
            .is_none_or(|following| *following != *id)
        {
            return Some("track-changed");
        }
        let Some(current) = self.current() else {
            return Some("sheet-changed");
        };
        // Romanization landing meanwhile is the same sheet, not a change:
        // the words are the identity.
        if lyrics::fingerprint(&current.lyrics) != lyrics::fingerprint(lyrics) {
            return Some("sheet-changed");
        }
        if translated(&current.lyrics) {
            return Some("already-translated");
        }
        let settings = self.settings.read(cx);
        if settings.translation_provider() != request.provider {
            return Some("provider-changed");
        }
        if settings.translation_target() != request.target {
            return Some("language-changed");
        }
        if !settings.lyrics_translation_enabled() {
            return Some("disabled");
        }
        if settings.offline_mode() {
            return Some("offline");
        }
        let current = settings.translation_request();
        if current.cache_identity() != request.cache_identity() {
            return Some("setup-changed");
        }
        if request.provider.needs_key() && !settings.translation_key_saved(request.provider) {
            return Some("no-key");
        }
        None
    }

    /// Toasts about a translation failure once per track and provider, naming the
    /// key only when the failure is about the key, the model when the provider
    /// says the model is not there, and the connection for anything else, so a
    /// network failure never looks like a wrong key.
    fn toast_translation_failure(
        &mut self,
        id: &str,
        provider_name: &str,
        needs_key: bool,
        toast_key: Option<&'static str>,
        kind: music::translate::FailureKind,
        cx: &mut Context<Self>,
    ) {
        let toasted = self
            .translate_failed_for
            .as_ref()
            .is_some_and(|failed| failed.0 == id && failed.1 == provider_name);
        if toasted {
            return;
        }
        let key = if kind == music::translate::FailureKind::Status(404) {
            Some("toast-translation-failed-model")
        } else if needs_key && kind.is_key_error() {
            toast_key
        } else {
            Some("toast-translation-failed-network")
        };
        if let Some(key) = key {
            self.translate_failed_for = Some((id.to_owned(), provider_name.to_owned()));
            Toasts::show(Outcome::Failed, key, cx);
        }
    }

    /// Keeps a translated sheet where the untranslated one was: on screen and in the
    /// answers held in memory, and, under its own key for this track, these words,
    /// and this language, in the cache database, so the same words re-attach it on
    /// the next play with no request, and another language keeps its own translation
    /// apart. The track's own row keeps the untranslated lyrics.
    fn keep_translation(
        &mut self,
        cache_id: &str,
        id: &str,
        untranslated: LyricsHit,
        translated: music::Lyrics,
        cx: &mut Context<Self>,
    ) {
        let request = self.settings.read(cx).translation_request();
        let mut stored = untranslated.clone();
        stored.lyrics = translated.clone();
        let pending = Sheets::unsaved(
            translation_key(cache_id, &untranslated.lyrics, &request),
            &[stored],
            &[untranslated.source],
        );
        let mut changed = false;
        if let Some(hit) = self.hits.iter_mut().find(|hit| same(hit, &untranslated)) {
            hit.lyrics =
                attach_translation(&hit.lyrics, &translated).unwrap_or_else(|| translated.clone());
            changed = true;
        }
        if let Some((_, found)) = self
            .recent
            .iter_mut()
            .find(|(held, _)| *held == *id)
            && let Some(hit) = found.hits.iter_mut().find(|hit| same(hit, &untranslated))
        {
            hit.lyrics = attach_translation(&hit.lyrics, &translated).unwrap_or(translated);
            changed = true;
        }
        self.unsaved.push(pending);
        self.schedule_save(cx);
        if changed {
            self.revision = self.revision.wrapping_add(1);
            cx.notify();
            // The listener may have picked another sheet while this one was translating;
            // that one still wants translating.
            if self.current().is_some_and(|hit| !same(hit, &untranslated)) {
                self.maybe_translate(cx);
            }
        }
    }

    /// Drops every translation held in memory, so the sheets are translated again with
    /// the provider or language now chosen. Sheets already saved in the cache database
    /// keep the old provider's translations, under their own language, until the track
    /// is translated again.
    fn clear_translations(&mut self, cx: &mut Context<Self>) {
        for hit in &mut self.hits {
            drop_translations(&mut hit.lyrics);
        }
        for (_, found) in &mut self.recent {
            // A ranking still being made from these hits keeps its own copy;
            // a new stamp keeps it from being remembered over the cleared
            // answer.
            self.stamp = self.stamp.wrapping_add(1);
            found.stamp = self.stamp;
            for hit in &mut found.hits {
                drop_translations(&mut hit.lyrics);
            }
            if let Some(shown) = found.shown.as_mut() {
                for hit in &mut Arc::make_mut(shown).hits {
                    drop_translations(&mut hit.lyrics);
                }
            }
        }
        self.revision = self.revision.wrapping_add(1);
        cx.notify();
    }

    /// Re-attaches translations stored for the sheets now on screen, in the language now
    /// chosen, so a stored answer never shows untranslated when a translation is already
    /// kept. The sheets paint first; a stored translation follows on the next tick.
    fn reattach_translations(&mut self, cx: &mut Context<Self>) {
        let Some(following) = self.following.clone() else {
            return;
        };
        let cache_id = translation_cache_id(&following, self.following_query.as_ref());
        let id = following.to_string();
        let request = self.settings.read(cx).translation_request();
        let identity = (request.cache_identity(), request.target.clone());
        let wanted: Vec<LyricsHit> = self
            .hits
            .iter()
            .filter(|hit| !translated(&hit.lyrics))
            .cloned()
            .collect();
        if wanted.is_empty() {
            return;
        }
        let provider_names: Vec<&'static str> = self
            .providers
            .iter()
            .map(|provider| provider.name())
            .collect();
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let mut attached: Vec<(LyricsHit, music::Lyrics)> = Vec::new();
            for hit in &wanted {
                let store = store.clone();
                let known = provider_names.clone();
                let track_id = cache_id.clone();
                let sheet = hit.lyrics.clone();
                let request = request.clone();
                let stored = cx
                    .background_executor()
                    .spawn(async move {
                        stored_translation(&store, &track_id, &sheet, &request, &known)
                    })
                    .await;
                if let Some(stored) = stored {
                    attached.push((hit.clone(), stored));
                }
            }
            if attached.is_empty() {
                return;
            }
            this.update(cx, |this, cx| {
                if this
                    .following
                    .as_ref()
                    .is_none_or(|following| *following != *id)
                {
                    return;
                }
                // The setup may have moved while the database was read: only a
                // translation for the provider, server, model, and language
                // now chosen is attached.
                let current = this.settings.read(cx).translation_request();
                if (current.cache_identity(), current.target) != identity {
                    return;
                }
                let mut changed = false;
                for (untranslated, lyrics) in attached {
                    if let Some(hit) = this.hits.iter_mut().find(|hit| same(hit, &untranslated))
                        && !translated(&hit.lyrics)
                    {
                        hit.lyrics = attach_translation(&hit.lyrics, &lyrics)
                            .unwrap_or_else(|| lyrics.clone());
                        changed = true;
                    }
                    if let Some((_, found)) = this
                        .recent
                        .iter_mut()
                        .find(|(held, _)| held.to_string() == id)
                        && let Some(hit) =
                            found.hits.iter_mut().find(|hit| same(hit, &untranslated))
                        && !translated(&hit.lyrics)
                    {
                        hit.lyrics = attach_translation(&hit.lyrics, &lyrics).unwrap_or(lyrics);
                    }
                }
                if changed {
                    this.revision = this.revision.wrapping_add(1);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn pin(&mut self, ranked: Vec<LyricsHit>, displayed: Option<&LyricsHit>) {
        let anchor = match self.picked {
            true => self.hits.get(self.chosen).cloned(),
            false => displayed.cloned(),
        };
        let before = self.current().map(|hit| hit.lyrics.clone());
        let mut hits = ranked;
        let held = keep_displayed_first(&mut hits, anchor.as_ref());
        self.hits = hits;
        self.chosen = 0;
        self.picked &= held;
        if before.as_ref() != self.current().map(|hit| &hit.lyrics) {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Writes the unsaved answers once lookups have gone quiet for `SAVE_DELAY`. A write that
    /// has begun always finishes, even when another answer reschedules the save.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let Ok((store, unsaved)) = this.update(cx, |this, _| {
                (this.store.clone(), std::mem::take(&mut this.unsaved))
            }) else {
                return;
            };
            cx.background_executor()
                .spawn(async move { store.save(unsaved) })
                .detach();
        }));
    }
}

fn keep_displayed_first(hits: &mut Vec<LyricsHit>, displayed: Option<&LyricsHit>) -> bool {
    let Some(index) =
        displayed.and_then(|displayed| hits.iter().position(|hit| same(hit, displayed)))
    else {
        return false;
    };
    let displayed = hits.remove(index);
    hits.insert(0, displayed);
    true
}

fn same(left: &LyricsHit, right: &LyricsHit) -> bool {
    left.source == right.source
        && left.title == right.title
        && left.artist == right.artist
        && left.album == right.album
        && left.duration == right.duration
        && left.lyrics.worded() == right.lyrics.worded()
        // The words themselves are part of the identity: two sheets from one
        // source with the same metadata but different lyrics are different
        // sheets, and a translation must land on the one it was made from.
        && lyrics::fingerprint(&left.lyrics) == lyrics::fingerprint(&right.lyrics)
}

/// The identity a translation is kept under. A station's id stands for
/// every song it plays, so its song is named by the query that found its
/// lyrics -- title and artist, length-prefixed so one song's title cannot
/// run into another's artist -- and the same song on another station
/// re-attaches the same translation. Any other track is itself.
fn translation_cache_id(id: &TrackId, query: Option<&LyricsQuery>) -> String {
    match (id.is_station(), query) {
        (true, Some(query)) => {
            let title = query.title.trim().to_lowercase();
            let artist = query.artist.trim().to_lowercase();
            format!(
                "radio-song:{}:{}:{}:{}",
                title.len(),
                title,
                artist.len(),
                artist
            )
        }
        _ => id.to_string(),
    }
}

/// Whether a translation may be sent: a provider that needs a key sends
/// nothing until one is saved. Kept translations re-attach either way.
fn may_send_translation(needs_key: bool, has_key: bool) -> bool {
    !needs_key || has_key
}

/// Whether a sheet already carries a translation: any translated line, or a translated
/// plain text.
fn translated(lyrics: &music::Lyrics) -> bool {
    match lyrics {
        music::Lyrics::Plain { translated, .. } => translated.is_some(),
        music::Lyrics::Synced { lines } => lines.iter().any(|line| line.translated.is_some()),
    }
}

/// The cache key for a track's stored answer. A local track's id names its file,
/// so the key is the path and nothing that can round differently between plays.
fn lyrics_key(slug: Option<&str>, id: &TrackId) -> String {
    match slug {
        Some(slug) => format!("{slug}:{id}:lyrics"),
        None => format!("{id}:lyrics"),
    }
}

/// A translation already stored for this track in the request's language, attached
/// to `lyrics`. The exact words are tried first, under the provider and model that
/// made them; when they miss -- the sheet on screen came from the file's own tags
/// while the translation was made from another source's sheet -- the newest
/// translation stored for the same track and language is attached line by line
/// instead, so a restart offline still shows it.
fn stored_translation(
    store: &Sheets,
    id: &str,
    lyrics: &music::Lyrics,
    request: &music::translate::TranslateRequest,
    known: &[&'static str],
) -> Option<music::Lyrics> {
    let key = translation_key(id, lyrics, request);
    if let Some((stored, _)) = store.get(&key, known)
        && let Some(stored) = stored.into_iter().next()
        && translated(&stored.lyrics)
    {
        // Onto the sheet on screen, so corrected timestamps and wording stay.
        return attach_translation(lyrics, &stored.lyrics);
    }
    // The fallback keeps the provider setup and the words themselves as part
    // of the identity: another provider's translation, or one made from
    // edited lyrics, is never reused by position.
    let prefix = format!("translation:{id}:");
    let suffix = format!(":{}:{}", request.cache_identity(), request.target_tag());
    let print = lyrics::fingerprint(lyrics);
    store
        .matching(&prefix, &suffix, known)
        .into_iter()
        .flat_map(|(hits, _)| hits)
        .find(|hit| translated(&hit.lyrics) && lyrics::fingerprint(&hit.lyrics) == print)
        .and_then(|hit| attach_translation(lyrics, &hit.lyrics))
}

/// `lyrics` carrying the translated lines of `stored`, matched by position. The
/// two sheets can differ in wording and timing; the translation still belongs
/// to the same track, and showing it under the lines on screen beats hiding it.
/// Copies only the romanization from `romanized` onto `current`, keeping any
/// translation `current` already carries. `None` when the shapes cannot line
/// up.
fn merge_romanization(current: &music::Lyrics, romanized: &music::Lyrics) -> Option<music::Lyrics> {
    match (current, romanized) {
        (
            music::Lyrics::Plain {
                text, translated, ..
            },
            music::Lyrics::Plain { romanized, .. },
        ) => Some(music::Lyrics::Plain {
            text: text.clone(),
            romanized: romanized.clone(),
            translated: translated.clone(),
        }),
        (music::Lyrics::Synced { lines }, music::Lyrics::Synced { lines: kept })
            if lines.len() == kept.len() =>
        {
            let mut lines = lines.to_vec();
            for (line, kept) in lines.iter_mut().zip(kept.iter()) {
                if line.romanized.is_none() {
                    line.romanized = kept.romanized.clone();
                }
                for (lane, kept_lane) in line.secondary.iter_mut().zip(kept.secondary.iter()) {
                    if lane.romanized.is_none() {
                        lane.romanized = kept_lane.romanized.clone();
                    }
                }
            }
            Some(music::Lyrics::Synced {
                lines: lines.into(),
            })
        }
        _ => None,
    }
}

fn attach_translation(lyrics: &music::Lyrics, stored: &music::Lyrics) -> Option<music::Lyrics> {
    match (lyrics, stored) {
        (
            music::Lyrics::Plain {
                text, romanized, ..
            },
            music::Lyrics::Plain { translated, .. },
        ) => Some(music::Lyrics::Plain {
            text: text.clone(),
            romanized: romanized.clone(),
            translated: translated.clone(),
        }),
        (music::Lyrics::Synced { lines }, music::Lyrics::Synced { lines: kept })
            if lines.len() == kept.len()
                && lines.iter().zip(kept.iter()).all(|(line, kept)| {
                    // The fingerprint ignores line boundaries, so a re-split
                    // sheet could pair translations with differently worded
                    // lines. Only punctuation and case may differ.
                    let words = |text: &str| -> String {
                        text.chars()
                            .filter(|c| c.is_alphanumeric())
                            .flat_map(char::to_lowercase)
                            .collect()
                    };
                    words(&line.text) == words(&kept.text)
                }) =>
        {
            let mut lines = lines.to_vec();
            for (line, kept) in lines.iter_mut().zip(kept.iter()) {
                if line.translated.is_none() {
                    line.translated = kept.translated.clone();
                }
            }
            Some(music::Lyrics::Synced {
                lines: lines.into(),
            })
        }
        // Plain against synced cannot align line by line; leave the sheet on
        // screen unchanged and let it translate again.
        _ => None,
    }
}

/// The cache key for a translation: the track, a hash of the words themselves, and the
/// language it was translated into. The words are the identity here, not the track: an
/// edit to a file's tags changes the words, so the old translation no longer matches
/// and the track is translated again. The language is the identity too: each language
/// keeps its own translation, so switching back re-attaches the old one with no new
/// request. The hash is FNV-1a, hand-rolled because `DefaultHasher` is seeded at random
/// per process and would not find the same row after a restart.
fn translation_key(
    id: &str,
    lyrics: &music::Lyrics,
    request: &music::translate::TranslateRequest,
) -> String {
    let print = lyrics::fingerprint(lyrics);
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in id.as_bytes().iter().chain(print.as_bytes()) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!(
        "translation:{id}:{hash:016x}:{}:{}",
        request.cache_identity(),
        request.target_tag()
    )
}

/// Drops every translation in `hits`, leaving the lyrics themselves alone.
fn strip_translations(hits: &mut [LyricsHit]) {
    for hit in hits {
        drop_translations(&mut hit.lyrics);
    }
}

/// Drops a sheet's translation, leaving the lyrics themselves alone.
fn drop_translations(lyrics: &mut music::Lyrics) {
    match lyrics {
        music::Lyrics::Plain { translated, .. } => *translated = None,
        music::Lyrics::Synced { lines } => {
            for line in Arc::make_mut(lines) {
                line.translated = None;
            }
        }
    }
}

/// What the services have said about one track: every hit matched to it, unranked and from every
/// source, and the services that replied. The selection is applied when it is shown.
#[derive(Clone, Default)]
struct Found {
    hits: Vec<LyricsHit>,
    answered: Vec<&'static str>,
    /// Given when the answer is held in memory, so a ranking made ahead is only kept with the
    /// answer it was made from.
    stamp: u64,
    /// The answer as last ranked for the screen, made off the main thread, so showing it again
    /// with the same settings costs nothing.
    shown: Option<Arc<Shown>>,
}

impl Found {
    /// Sources that still need asking. Retry empty answers when none can be shown.
    fn pending(
        &self,
        mut asked: Vec<Arc<dyn LyricsProvider>>,
        query: &LyricsQuery,
        enabled: &[&str],
    ) -> Vec<Arc<dyn LyricsProvider>> {
        if self.usable(query, enabled) {
            asked.retain(|provider| !self.covers(provider));
        }
        asked
    }

    /// Enabled sheets whose sources will not be asked for a fresh answer.
    fn held(&self, enabled: &[&str], pending: &[Arc<dyn LyricsProvider>]) -> Vec<LyricsHit> {
        self.hits
            .iter()
            .filter(|hit| enabled.contains(&hit.source))
            .filter(|hit| !pending.iter().any(|provider| provider.name() == hit.source))
            .cloned()
            .collect()
    }

    /// Whether an enabled source has lyrics that can be shown, or confirms an instrumental.
    fn usable(&self, query: &LyricsQuery, enabled: &[impl AsRef<str>]) -> bool {
        self.hits.iter().any(|hit| {
            enabled.iter().any(|name| name.as_ref() == hit.source)
                && (lyrics::eligible(query, hit)
                    || (hit.instrumental && lyrics::matched(query, hit)))
        })
    }

    /// Whether `provider` has replied. Callers only reuse that answer while an enabled source
    /// holds something usable. A file's own lyrics are never covered, since they are read again
    /// on every play.
    fn covers(&self, provider: &Arc<dyn LyricsProvider>) -> bool {
        provider.name() != LOCAL && self.answered.contains(&provider.name())
    }
}

/// What ranks hits for the screen besides the hits: the track asked about, the sources the
/// listener has on and their order, whether word-by-word lyrics come first, and the scripts read
/// romanized.
#[derive(Clone, PartialEq)]
struct Ranking {
    query: LyricsQuery,
    enabled: Vec<String>,
    priority: Vec<String>,
    worded_first: bool,
    scripts: Scripts,
}

impl Ranking {
    /// Whether `other` ranks the same way for a query that asks the same, so a ranking made
    /// before the decoder corrected the song's length still stands.
    fn ranks_like(&self, other: &Ranking) -> bool {
        self.query.asks_same(&other.query)
            && self.enabled == other.enabled
            && self.priority == other.priority
            && self.worded_first == other.worded_first
            && self.scripts == other.scripts
    }

    /// `hits` in the order and shape they are shown in.
    fn order(&self, hits: Vec<LyricsHit>, romanizer: &mut Romanizer) -> Vec<LyricsHit> {
        ordered_with_romanizer(
            &self.query,
            hits,
            &self.priority,
            self.worded_first,
            romanizer,
        )
    }

    /// What `held` has from the enabled sources, ranked for the screen.
    fn show(&self, held: &[LyricsHit]) -> Shown {
        let hits: Vec<LyricsHit> = held
            .iter()
            .filter(|hit| self.enabled.iter().any(|name| name == hit.source))
            .cloned()
            .collect();
        let instrumental = lyrics::instrumental(&self.query, &hits);
        Shown {
            hits: self.order(hits, &mut Romanizer::new(self.scripts)),
            instrumental,
            ranking: self.clone(),
        }
    }
}

/// A held answer ranked for the screen, whether it says the track is instrumental, and what it
/// was ranked with.
#[derive(Clone)]
struct Shown {
    hits: Vec<LyricsHit>,
    instrumental: bool,
    ranking: Ranking,
}

/// The writing systems the listener reads romanized, none while romanization is off.
fn scripts_of(settings: &AppSettings) -> Scripts {
    match settings.romanized_lyrics() {
        true => {
            let scripts = settings.romanization_scripts();
            WritingSystem::ALL
                .into_iter()
                .filter(|system| scripts.contains(*system))
                .collect()
        }
        false => Scripts::NONE,
    }
}

/// Whether `query` asks what [`query_for`] makes of `track` with the key of `provider` and `id`,
/// compared field by field instead of built and with the length's slack of
/// [`LyricsQuery::fits_length`].
fn asks(query: &LyricsQuery, track: &Track, provider: Option<&'static str>, id: &TrackId) -> bool {
    query.title == track.name
        && *query.artist == *track.artists
        && query.album.as_deref() == (!track.album.is_empty()).then_some(&*track.album)
        && query.fits_length(track.duration)
        && match (&query.track, provider) {
            (Some(key), Some(provider)) => key.provider == provider && *id == *key.id,
            (None, None) => true,
            _ => false,
        }
}

fn state_for(hits: &[LyricsHit], instrumental: bool) -> LyricsState {
    match (hits.is_empty(), instrumental) {
        (false, _) => LyricsState::Ready,
        (true, true) => LyricsState::Instrumental,
        (true, false) => LyricsState::Missing,
    }
}

/// What to ask about the song a station track says it plays, or `None` while it names no song
/// with its artist. A station lists none, so an artist means a song is on air. The album holds
/// the station's name and a station has no length, so both are left out.
fn station_query(track: &Track) -> Option<LyricsQuery> {
    (!track.artists.is_empty()).then(|| LyricsQuery {
        title: track.name.clone(),
        artist: track.artists.to_string(),
        ..LyricsQuery::default()
    })
}

fn query_for(track: &Track, key: Option<TrackKey>) -> LyricsQuery {
    LyricsQuery {
        title: track.name.clone(),
        artist: track.artists.to_string(),
        album: (!track.album.is_empty()).then(|| track.album.to_string()),
        duration: track.duration,
        track: key,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use music::{Lyrics as Sheet, LyricsHit, LyricsLine, LyricsWord};

    use music::TrackId;

    use super::{
        attach_translation, drop_translations, keep_displayed_first, lyrics_key,
        may_send_translation, merge_romanization, same, strip_translations, translated,
        translation_cache_id,
    };

    fn hit(source: &'static str, lyrics: Sheet) -> LyricsHit {
        LyricsHit {
            source,
            lyrics,
            title: "title".to_owned(),
            artist: "artist".to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn a_displayed_karaoke_result_stays_selected_after_final_ranking() {
        let plain = hit("plain", lyrics::plain("line"));
        let displayed = hit(
            "karaoke",
            Sheet::Synced {
                lines: vec![LyricsLine {
                    end: Some(Duration::from_secs(1)),
                    text: "line".to_owned(),
                    words: Some(vec![LyricsWord {
                        start: Duration::ZERO,
                        end: Duration::from_secs(1),
                        text: "line".to_owned(),
                    }]),
                    ..Default::default()
                }]
                .into(),
            },
        );
        let mut final_ranking = vec![plain, displayed.clone()];

        keep_displayed_first(&mut final_ranking, Some(&displayed));

        assert_eq!(final_ranking.first(), Some(&displayed));
    }

    #[test]
    fn sheets_with_different_words_are_not_the_same_sheet() {
        let one = hit("source", lyrics::plain("first words"));
        let two = hit("source", lyrics::plain("other words"));
        assert!(!same(&one, &two));
        assert!(same(&one, &one.clone()));
    }

    #[test]
    fn dropping_a_translation_leaves_the_words() {
        let mut sheet = Sheet::Plain {
            text: "words".to_owned(),
            romanized: None,
            translated: Some("ترجمه".to_owned()),
        };
        drop_translations(&mut sheet);
        assert!(!translated(&sheet));
    }

    #[test]
    fn stripping_translations_leaves_every_sheet_untranslated() {
        // A setup change mid-fetch strips the sheets it captured, retained
        // ones included, so no old translation is held or shown again.
        let mut hits = vec![
            hit("a", lyrics::plain("hello")),
            hit("b", lyrics::plain("world")),
        ];
        for hit in &mut hits {
            if let music::Lyrics::Plain { translated, .. } = &mut hit.lyrics {
                *translated = Some("سلام".into());
            }
        }
        assert!(hits.iter().all(|hit| translated(&hit.lyrics)));
        strip_translations(&mut hits);
        assert!(hits.iter().all(|hit| !translated(&hit.lyrics)));
    }

    #[test]
    fn a_station_song_is_kept_under_the_song_not_the_station() {
        let query = |title: &str, artist: &str| music::LyricsQuery {
            title: title.to_owned(),
            artist: artist.to_owned(),
            ..Default::default()
        };
        let one = TrackId::Station("https://station-one.example/stream".into());
        let two = TrackId::Station("https://station-two.example/stream".into());
        let song = query("Blue Suede Shoes", "Carl Perkins");
        // The same song on another station is the same translation, and
        // neither station's own id is anywhere in the identity.
        assert_eq!(
            translation_cache_id(&one, Some(&song)),
            translation_cache_id(&two, Some(&song))
        );
        assert!(!translation_cache_id(&one, Some(&song)).contains("station-one"));
        // The next song the station plays is a different identity, even
        // when title and artist would run together unseparated.
        assert_ne!(
            translation_cache_id(&one, Some(&song)),
            translation_cache_id(&one, Some(&query("Blue", "Suede Shoes Carl Perkins")))
        );
        // Case and stray spaces in what the station names change nothing.
        assert_eq!(
            translation_cache_id(&one, Some(&song)),
            translation_cache_id(&one, Some(&query(" blue suede shoes ", "CARL PERKINS")))
        );
        // Any other track is itself.
        let track = TrackId::Provider("abc".into());
        assert_eq!(translation_cache_id(&track, Some(&song)), track.to_string());
    }

    #[test]
    fn a_keyless_provider_sends_nothing_but_kept_translations_still_show() {
        assert!(!may_send_translation(true, false));
        assert!(may_send_translation(true, true));
        assert!(may_send_translation(false, false));
    }

    #[test]
    fn a_local_key_is_the_file_path_alone() {
        // The same file played from the library and from a restored queue can
        // report durations that differ in the last fraction of a second; the
        // key must not notice, or stored lyrics are never found after a restart.
        let id = TrackId::Local("/music/Hot Stuff.mp3".into());
        assert_eq!(
            lyrics_key(Some("local"), &id),
            "local:local:/music/Hot Stuff.mp3:lyrics"
        );
    }

    #[test]
    fn a_translation_attaches_to_a_differing_sheet() {
        let sheet = |texts: &[&str], translated: &[Option<&str>]| Sheet::Synced {
            lines: texts
                .iter()
                .zip(translated)
                .map(|(text, translated)| LyricsLine {
                    text: (*text).to_owned(),
                    translated: translated.map(str::to_owned),
                    ..Default::default()
                })
                .collect::<Vec<_>>()
                .into(),
        };
        // The file's own sheet and the stored sheet word the same song
        // differently; the stored translation still attaches by position.
        let embedded = sheet(&["line one", "line two"], &[None, None]);
        let stored = sheet(&["Line one!", "Line two!"], &[Some("خط یک"), Some("خط دو")]);
        let attached = attach_translation(&embedded, &stored).unwrap();
        assert!(translated(&attached));
        let Sheet::Synced { lines } = attached else {
            panic!("a synced sheet stays synced");
        };
        assert_eq!(lines[0].text, "line one");
        assert_eq!(lines[0].translated.as_deref(), Some("خط یک"));
        assert_eq!(lines[1].translated.as_deref(), Some("خط دو"));
    }
    #[test]
    fn romanization_and_translation_merge_instead_of_replacing() {
        let mut line = LyricsLine {
            text: "東京".to_owned(),
            translated: Some("Tokyo".to_owned()),
            ..Default::default()
        };
        let current = Sheet::Synced {
            lines: vec![line.clone()].into(),
        };
        line.translated = None;
        line.romanized = Some(music::RomanizedText {
            text: "Toukyou".to_owned(),
            writing_system: music::WritingSystem::Japanese,
        });
        let romanized = Sheet::Synced {
            lines: vec![line].into(),
        };
        let merged = merge_romanization(&current, &romanized).unwrap();
        let Sheet::Synced { lines } = merged else {
            panic!("synced");
        };
        assert_eq!(lines[0].translated.as_deref(), Some("Tokyo"));
        assert_eq!(
            lines[0].romanized.as_ref().map(|r| r.text.as_str()),
            Some("Toukyou")
        );
    }
}
