use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use archive::sheets::{Sheets, Unsaved};
use gpui::{App, Context, Entity, Task};
use logic::lyrics::found::{
    Found, LyricsState, Ranking, Shown, asks, keep_displayed_first, query_for, same, state_for,
    station_query, unchanged,
};
use logic::lyrics::{awaits_better, gather, ordered_with_romanizer, unsynced};
use lyrics::romanize::{Romanizer, Scripts};
use lyrics::{LOCAL, Preference};
use music::{LyricsHit, LyricsProvider, LyricsQuery, Track, TrackId, TrackKey};

use crate::account::{Account, AccountNews};
use crate::translate::{Provider, TranslateRequest, Translation};
use crate::{
    AppSettings, Io, Outcome, Playback, Queue, QueuePosition, Session, SessionEvent, Toasts, join,
};

const SAVE_DELAY: Duration = Duration::from_millis(800);

/// How long a rate-limited translation waits before its one retry, when the provider
/// named no wait of its own.
const TRANSLATE_RETRY_DELAY: Duration = Duration::from_secs(60);

/// The shortest and longest a rate-limited translation waits before its one retry.
const TRANSLATE_RETRY_MIN: Duration = Duration::from_secs(10);
const TRANSLATE_RETRY_MAX: Duration = Duration::from_secs(120);

/// The format version of the lyrics rows in the cache database, as
/// `archive::sheets` writes them. Translation rows share the table and the
/// version, so one trim keeps both.
const SHEETS_VERSION: u32 = 7;

/// Debug builds neither read nor write the stored sheets, as
/// `archive::sheets` has it, and translations follow the same rule.
const PASSING: bool = cfg!(debug_assertions);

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
    /// The cache database itself, where translation rows live beside the sheets.
    cache: storage::Cache,
    /// Answers found since the last save, written together once lookups go quiet.
    unsaved: Vec<Unsaved>,
    /// Translations found since the last save, as `(key, json)` rows.
    unsaved_translations: Vec<(String, String)>,
    /// The translations held in memory, by the fingerprint of the words they
    /// were made from. A translation stands beside its sheet rather than in
    /// it, since the sheet is sonora-core's and carries none; the words are
    /// the identity, so the same words from another source share it.
    translations: HashMap<String, Translation>,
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
    /// The kind of lyrics the answer on show was ranked with ahead of the source order.
    preference: Preference,
    /// The writing systems the listener reads romanized. Sheets are romanized in these when they
    /// are ranked for the screen, and turning one on romanizes the sheets on screen again.
    scripts: Scripts,
    /// The source another device shows for this song while the music plays there.
    there: Option<String>,
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    session: Entity<Session>,
    settings: Entity<AppSettings>,
    account: Entity<Account>,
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
    outcome: anyhow::Result<Translation>,
    id: &'a str,
    /// The identity the translation is kept under: the track, or for a
    /// station the song it plays, never the station itself.
    cache_id: &'a str,
    hit: &'a LyricsHit,
    lyrics: &'a music::Lyrics,
    generation: u64,
    request: &'a TranslateRequest,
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
        account: Entity<Account>,
        providers: Vec<Arc<dyn LyricsProvider>>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playback, |this, _, cx| {
            this.follow(cx);
            this.match_there(cx);
            this.prefetch(cx);
        })
        .detach();
        // a lookup ahead that waited on the current track's is started on a later tick
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| {
            this.follow(cx);
            this.match_there(cx);
            this.prefetch(cx);
        })
        .detach();
        cx.observe(&queue, |this, _, cx| this.prefetch(cx)).detach();
        cx.subscribe(&account, |this, _, news, cx| {
            if matches!(news, AccountNews::Devices) {
                this.match_there(cx);
            }
        })
        .detach();
        cx.observe_self(|this, cx| this.tell(cx)).detach();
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
            let preference = settings.lyrics_preference();
            let local_online = settings.lyrics_for_local_files();
            let offline = settings.offline_mode();
            this.translate_offline.store(offline, Ordering::SeqCst);
            let scripts = settings.lyrics_reading().scripts;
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
                || preference != this.preference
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
                this.preference = preference;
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
        let preference = settings.read(cx).lyrics_preference();
        let scripts = settings.read(cx).lyrics_reading().scripts;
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
        let offline_mode = settings.read(cx).offline_mode();
        let cache = storage::Cache::standard();
        let store = Sheets::new(cache.clone());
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
            cache,
            unsaved: Vec::new(),
            unsaved_translations: Vec::new(),
            translations: HashMap::new(),
            providers,
            enabled,
            enabled_providers,
            local_online: settings.read(cx).lyrics_for_local_files(),
            offline: settings.read(cx).offline_mode(),
            priority,
            preference,
            scripts,
            there: None,
            playback,
            queue,
            session,
            settings,
            account,
            io: Io::global(cx),
            task: None,
            ahead: None,
            ahead_of: None,
            preparing: Vec::new(),
            romanizing: None,
            stamp: 0,
            save: None,
            http: crate::translate::translation_client().ok(),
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

    /// The translation held for the sheet on show, by its words, when one has
    /// landed or re-attached. Whether it is drawn is the settings' say.
    pub fn current_translation(&self) -> Option<&Translation> {
        self.translations.get(&fingerprint(&self.current()?.lyrics))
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
        let preference = settings.lyrics_preference();
        let scripts = settings.lyrics_reading().scripts;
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
                ordered_with_romanizer(&query, hits, &priority, preference, &mut romanizer);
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
        self.there = self.source_there(cx);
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
        self.pin(shown.hits.clone(), None);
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
            preference: self.preference,
            scripts: self.scripts,
        }
    }

    /// Whether `ranking` is what [`Self::ranking`] makes now for `track` under `id`, compared
    /// field by field instead of built.
    fn ranks_now(&self, ranking: &Ranking, track: &Track, id: &TrackId, cx: &App) -> bool {
        ranking.enabled == self.enabled_providers
            && ranking.priority == self.priority
            && ranking.preference == self.preference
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
                let current = this.hits.len() == shown.len()
                    && this
                        .hits
                        .iter()
                        .zip(&shown)
                        .all(|(now, then)| unchanged(&now.lyrics, &then.lyrics));
                // a script turned on that no sheet on screen is written in changes nothing, and
                // must not put the sheet up again
                let fresh = hits
                    .iter()
                    .zip(&shown)
                    .any(|(romanized, then)| !unchanged(&romanized.lyrics, &then.lyrics));
                if !current || !fresh {
                    return;
                }
                for (now, romanized) in this.hits.iter_mut().zip(hits) {
                    now.lyrics = romanized.lyrics;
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
        let known: Vec<&'static str> = self
            .providers
            .iter()
            .map(|provider| provider.name())
            .collect();
        let store = self.store.clone();
        let cache = self.cache.clone();
        let local = id.is_local();
        cx.background_executor().spawn(async move {
            // Records written before the local key became the file path alone carry
            // a metadata hash after it; find the newest of those rather than lose
            // lyrics that are already stored.
            let found = store
                .get(&key, &known)
                .or_else(|| local.then(|| stored_prefix(&cache, &key, &known))?);
            found.map(|(hits, answered)| Found {
                hits,
                answered,
                stamp: 0,
                shown: None,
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
        self.there = None;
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
        let cache = self.cache.clone();
        let io = self.io.clone();
        cx.spawn(async move |this, cx| {
            let cached = match stored {
                Some(stored) => stored.await,
                None => remembered,
            };
            let mut cached = cached;
            if let Some(found) = cached.as_mut() {
                let (held, id, query) = (found.clone(), id.clone(), query.clone());
                // the copy shown below has to carry the stamp, so its ranking is kept with it
                let stamp = this.update(cx, |this, cx| {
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
                this.update(cx, |this, cx| match this.finished(&id) {
                    true => {
                        log::debug!("lyrics: showing the stored answer");
                        this.show(&id, &cached, &query, cx);
                    }
                    false => this.prepare(&id, &query, cx),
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

            while let Some((from, found)) = incoming.recv().await {
                pending.retain(|name| Some(*name) != from);
                // A sheet carries no translation of its own: re-attach one stored for these
                // exact words in the language now chosen, before the sheet is painted, so a
                // restart never shows the untranslated sheet or spends a request.
                let mut attached: Vec<(String, Translation)> = Vec::new();
                for hit in &found {
                    let cache = cache.clone();
                    let track_id = id.to_string();
                    let sheet = hit.lyrics.clone();
                    let request = request.clone();
                    let stored = cx
                        .background_executor()
                        .spawn(
                            async move { stored_translation(&cache, &track_id, &sheet, &request) },
                        )
                        .await;
                    if let Some(stored) = stored {
                        attached.push((fingerprint(&hit.lyrics), stored));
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
                        ranking.preference,
                    )
                });
                let (painted, anchor) = (ranked.clone(), displayed.clone());
                let identity = identity.clone();
                this.update(cx, |this, cx| {
                    // The setup may have moved while the database was read: only a
                    // translation for the setup now chosen is attached. A lookup
                    // ahead of its song still attaches, keyed by the words.
                    let current = this.settings.read(cx).translation_request();
                    if (current.cache_identity(), current.target) == identity {
                        for (print, translation) in attached {
                            this.translations.entry(print).or_insert(translation);
                        }
                    }
                    if this.following.as_ref() != Some(&id) {
                        return;
                    }
                    this.paint(painted, anchor.as_ref(), waiting, ranking.scripts, cx);
                })
                .ok();
            }

            let answered = join(worker).await;

            this.update(cx, |this, cx| {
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
        let awaited = self.awaited(&ranked);
        if self.settled && !awaited {
            return;
        }
        let synced = self
            .prospect(&ranked, displayed)
            .is_some_and(|hit| hit.lyrics.synced());
        if !synced || (waiting && !self.hits.is_empty() && !awaited) {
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

    /// The best hit of the source another device shows, while the music plays there.
    fn of_there<'a>(&self, ranked: &'a [LyricsHit]) -> Option<&'a LyricsHit> {
        let source = self.there.as_deref()?;
        ranked.iter().find(|hit| hit.source == source)
    }

    /// Reads which source the device that plays shows this song's lyrics of.
    fn source_there(&self, cx: &App) -> Option<String> {
        let source = self
            .account
            .read(cx)
            .lyrics_there(self.following.as_ref()?)?;
        self.playback.read(cx).steered(cx)?;
        Some(source.to_owned())
    }

    /// Whether `ranked` brings the source another device shows, which is not on screen here yet.
    fn awaited(&self, ranked: &[LyricsHit]) -> bool {
        !self.picked
            && self.of_there(ranked).is_some_and(|there| {
                self.current()
                    .is_none_or(|shown| shown.source != there.source)
            })
    }

    /// Goes over to the source the device that plays shows, unless the listener picked one here.
    fn match_there(&mut self, cx: &mut Context<Self>) {
        let there = self.source_there(cx);
        if self.there == there {
            return;
        }
        self.there = there;
        if self.awaited(&self.hits) {
            let hits = self.hits.clone();
            self.pin(hits, None);
            return cx.notify();
        }
        // a source that answered after the sheet settled is only in the answer held
        let held = self
            .recent
            .iter()
            .find(|(id, _)| self.following.as_ref() == Some(id));
        if self.task.is_none()
            && let Some(shown) = held.and_then(|(_, found)| found.shown.clone())
            && self.awaited(&shown.hits)
        {
            self.put(&shown, cx);
        }
    }

    /// Tells the account which source the settled lyrics are from, for the other devices to show the same.
    fn tell(&self, cx: &mut Context<Self>) {
        let shown = self.current().filter(|_| self.settled || self.picked);
        let lyrics = self.following.clone().zip(shown.map(|hit| hit.source));
        self.account
            .update(cx, |account, cx| account.shows_lyrics(lyrics, cx));
    }

    /// The hit a ranking would put on screen.
    fn prospect<'a>(
        &'a self,
        ranked: &'a [LyricsHit],
        displayed: Option<&'a LyricsHit>,
    ) -> Option<&'a LyricsHit> {
        let there = self.of_there(ranked);
        let anchor = match self.picked {
            true => self.hits.get(self.chosen),
            false => there.or(displayed),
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
                    .cloned(),
            );
            for name in answered {
                if !found.answered.contains(&name) {
                    found.answered.push(name);
                }
            }
            if !found.hits.is_empty() {
                self.unsaved
                    .push(Sheets::unsaved(key, &found.hits, &found.answered));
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
        if !self.settled || self.awaited(&ranked) {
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
        if self.translations.contains_key(&fingerprint(&hit.lyrics)) {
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
            Provider::Gemini => Some("toast-translation-failed-gemini"),
            Provider::OpenAI => Some("toast-translation-failed-openai"),
            Provider::OpenAiCompatible => Some("toast-translation-failed-openai-compatible"),
            Provider::Google => None,
        };
        let request = settings.translation_request();
        let mut first_request = request;
        // Kept under the song, not the station: a station's id stands for
        // every song it plays, so a translation kept under it would be
        // shared by them all. The cache lookup below moves its own copy;
        // the run that settles the attempt keeps this one.
        let cache_id = translation_cache_id(&id_track, self.following_query.as_ref());
        let worker_cache_id = cache_id.clone();
        let io = self.io.clone();
        let abort_slot = self.translate_abort.clone();
        let offline_flag = self.translate_offline.clone();
        let retry_offline_flag = self.translate_offline.clone();
        let http = self.http.clone();
        let cache = self.cache.clone();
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
                if let Some(stored) =
                    stored_translation(&cache, &worker_cache_id, &first_lyrics, &first_request)
                {
                    return Ok(stored);
                }
                if offline_flag.load(Ordering::SeqCst) {
                    anyhow::bail!("offline mode");
                }
                let http = match http {
                    Some(http) => http,
                    None => crate::translate::translation_client()?,
                };
                let outcome =
                    crate::translate::translate_sheet(&first_lyrics, &first_request, &http).await;
                match outcome {
                    Ok(translated) => Ok(translated),
                    Err(error) => {
                        // A request that never completed is worth one more try, on a
                        // fresh connection: the endpoint may only have been
                        // unreachable for a moment. A rejected request or an
                        // unreadable answer would fail again, so those are not retried.
                        if crate::translate::classify_error(&error, &first_request).is_retryable() {
                            match crate::translate::translation_client() {
                                Ok(http) => {
                                    crate::translate::translate_sheet(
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
                let http = crate::translate::translation_client()?;
                crate::translate::translate_sheet(&retry_lyrics, &request, &http).await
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
                self.keep_translation(attempt.cache_id, attempt.hit.clone(), translated, cx);
            }
            Err(error) => {
                let kind = crate::translate::classify_error(&error, attempt.request);
                if kind.is_rate_limited() {
                    let wait = crate::translate::failure_delay(&error)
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
        request: &TranslateRequest,
        cx: &mut Context<Self>,
    ) -> Option<TranslateRequest> {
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
                self.keep_translation(attempt.cache_id, attempt.hit.clone(), translated, cx)
            }
            Err(error) => {
                // Only the failure's kind is logged: a provider error can name
                // the request it failed on, and a key must never reach the log.
                let kind = crate::translate::classify_error(&error, attempt.request);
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
        request: &TranslateRequest,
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
        if fingerprint(&current.lyrics) != fingerprint(lyrics) {
            return Some("sheet-changed");
        }
        if self
            .translations
            .contains_key(&fingerprint(&current.lyrics))
        {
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
        kind: crate::translate::FailureKind,
        cx: &mut Context<Self>,
    ) {
        let toasted = self
            .translate_failed_for
            .as_ref()
            .is_some_and(|failed| failed.0 == id && failed.1 == provider_name);
        if toasted {
            return;
        }
        let key = if kind == crate::translate::FailureKind::Status(404) {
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

    /// Keeps a translation where its sheet is: held by the sheet's words, and,
    /// under its own key for this track, these words, and this language, in
    /// the cache database, so the same words re-attach it on the next play
    /// with no request, and another language keeps its own translation apart.
    /// The track's own row keeps the untranslated lyrics.
    fn keep_translation(
        &mut self,
        cache_id: &str,
        untranslated: LyricsHit,
        translation: Translation,
        cx: &mut Context<Self>,
    ) {
        let request = self.settings.read(cx).translation_request();
        let key = translation_key(cache_id, &untranslated.lyrics, &request);
        if let Some(row) = translation_row(&untranslated.lyrics, &translation) {
            self.unsaved_translations.push((key, row));
            self.schedule_save(cx);
        }
        self.translations
            .insert(fingerprint(&untranslated.lyrics), translation);
        let changed = self.hits.iter().any(|hit| same_sheet(hit, &untranslated));
        if changed {
            self.revision = self.revision.wrapping_add(1);
            cx.notify();
            // The listener may have picked another sheet while this one was translating;
            // that one still wants translating.
            if self
                .current()
                .is_some_and(|hit| !same_sheet(hit, &untranslated))
            {
                self.maybe_translate(cx);
            }
        }
    }

    /// Drops every translation held in memory, so the sheets are translated again with
    /// the provider or language now chosen. Sheets already saved in the cache database
    /// keep the old provider's translations, under their own language, until the track
    /// is translated again.
    fn clear_translations(&mut self, cx: &mut Context<Self>) {
        self.translations.clear();
        for (_, found) in &mut self.recent {
            // A ranking still being made from these hits keeps its own copy;
            // a new stamp keeps it from being remembered over the cleared
            // answer.
            self.stamp = self.stamp.wrapping_add(1);
            found.stamp = self.stamp;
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
            .filter(|hit| !self.translations.contains_key(&fingerprint(&hit.lyrics)))
            .cloned()
            .collect();
        if wanted.is_empty() {
            return;
        }
        let cache = self.cache.clone();
        cx.spawn(async move |this, cx| {
            let mut attached: Vec<(String, Translation)> = Vec::new();
            for hit in &wanted {
                let cache = cache.clone();
                let track_id = cache_id.clone();
                let sheet = hit.lyrics.clone();
                let request = request.clone();
                let stored = cx
                    .background_executor()
                    .spawn(async move { stored_translation(&cache, &track_id, &sheet, &request) })
                    .await;
                if let Some(stored) = stored {
                    attached.push((fingerprint(&hit.lyrics), stored));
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
                for (print, translation) in attached {
                    if this
                        .hits
                        .iter()
                        .any(|hit| fingerprint(&hit.lyrics) == print)
                        && !this.translations.contains_key(&print)
                    {
                        this.translations.insert(print, translation);
                        changed = true;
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
            false => self.of_there(&ranked).or(displayed).cloned(),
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
            let Ok((store, cache, unsaved, translations)) = this.update(cx, |this, _| {
                (
                    this.store.clone(),
                    this.cache.clone(),
                    std::mem::take(&mut this.unsaved),
                    std::mem::take(&mut this.unsaved_translations),
                )
            }) else {
                return;
            };
            cx.background_executor()
                .spawn(async move {
                    store.save(unsaved);
                    save_translations(&cache, translations);
                })
                .detach();
        }));
    }
}

/// Whether two hits are the same sheet: the same source and metadata, and the
/// same words. The words themselves are part of the identity: two sheets from
/// one source with the same metadata but different lyrics are different
/// sheets, and a translation must land on the one it was made from.
fn same_sheet(left: &LyricsHit, right: &LyricsHit) -> bool {
    same(left, right) && fingerprint(&left.lyrics) == fingerprint(&right.lyrics)
}

/// What two sheets share when they are the same lyrics: their letters and
/// digits, lowercased, behind what kind of sheet they are. The same print
/// sonora-core works out for its own matching, spelled out here because a
/// translation is keyed by it and core does not hand it out. A translation
/// never changes it: the same words keep the same print whatever language
/// they were translated into, and a romanization landing changes nothing.
fn fingerprint(lyrics: &music::Lyrics) -> String {
    let trim = |print: &mut String, text: &str| {
        print.extend(
            text.chars()
                .filter(|letter| letter.is_alphanumeric())
                .flat_map(char::to_lowercase),
        );
    };
    match lyrics {
        music::Lyrics::Plain { text, .. } => {
            let mut print = String::with_capacity(text.len() + 6);
            print.push_str("plain:");
            trim(&mut print, text);
            print
        }
        music::Lyrics::Synced { lines } => {
            let worded = lines.iter().any(music::LyricsLine::worded);
            let texts = || {
                lines.iter().flat_map(|line| {
                    std::iter::once(line.text.as_str()).chain(
                        line.secondary
                            .iter()
                            .map(|secondary| secondary.text.as_str()),
                    )
                })
            };
            let mut print = String::with_capacity(texts().map(str::len).sum::<usize>() + 13);
            print.push_str(match worded {
                true => "synced:true:",
                false => "synced:false:",
            });
            for text in texts() {
                trim(&mut print, text);
            }
            print
        }
    }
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

/// The cache key for a track's stored answer. A local track's id names its file,
/// so the key is the path and nothing that can round differently between plays.
fn lyrics_key(slug: Option<&str>, id: &TrackId) -> String {
    match slug {
        Some(slug) => format!("{slug}:{id}:lyrics"),
        None => format!("{id}:lyrics"),
    }
}

/// The cache key for a translation: the track, a hash of the words themselves, and the
/// language it was translated into. The words are the identity here, not the track: an
/// edit to a file's tags changes the words, so the old translation no longer matches
/// and the track is translated again. The language is the identity too: each language
/// keeps its own translation, so switching back re-attaches the old one with no new
/// request. The hash is FNV-1a, hand-rolled because `DefaultHasher` is seeded at random
/// per process and would not find the same row after a restart.
fn translation_key(id: &str, lyrics: &music::Lyrics, request: &TranslateRequest) -> String {
    let print = fingerprint(lyrics);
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

/// A translation as it is kept in the cache database, with the words it was
/// made from, so a sheet that words the same song differently can still be
/// told apart from the one the translation belongs to.
#[derive(serde::Serialize, serde::Deserialize)]
struct KeptTranslation {
    /// The fingerprint of the sheet the translation was made from.
    print: String,
    /// Whether that sheet was synced, as against plain text.
    synced: bool,
    /// Its lines, in order.
    texts: Vec<String>,
    /// The translation itself, a line for each of `texts`.
    lines: Vec<Option<String>>,
}

/// The lines of a sheet, as a translation counts them: a synced sheet's
/// lines, or the lines of a plain sheet's text.
fn sheet_texts(lyrics: &music::Lyrics) -> Vec<String> {
    match lyrics {
        music::Lyrics::Synced { lines } => lines.iter().map(|line| line.text.clone()).collect(),
        music::Lyrics::Plain { text, .. } => text.lines().map(str::to_owned).collect(),
    }
}

/// A translation row's json for `translation` of `lyrics`, or `None` when it
/// cannot be written, which only loses the keeping, never the showing.
fn translation_row(lyrics: &music::Lyrics, translation: &Translation) -> Option<String> {
    let kept = KeptTranslation {
        print: fingerprint(lyrics),
        synced: lyrics.synced(),
        texts: sheet_texts(lyrics),
        lines: translation.lines().to_vec(),
    };
    serde_json::to_string(&kept)
        .inspect_err(|error| log::warn!("lyrics: cannot serialize a translation: {error}"))
        .ok()
}

/// Writes translation rows beside the sheets, under the same version and
/// capacity, so one trim keeps the newest of both.
fn save_translations(cache: &storage::Cache, rows: Vec<(String, String)>) {
    if PASSING || rows.is_empty() {
        return;
    }
    let stored = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let stored = i64::try_from(stored).unwrap_or(i64::MAX);
    let entries = rows.into_iter().map(|(key, row)| (key, stored, row));
    if let Err(error) = cache.keep_lyrics(SHEETS_VERSION, entries, 500) {
        log::warn!("lyrics: cannot save the cached translations: {error:#}");
    }
}

/// Every lyrics row whose key starts with `prefix` and ends with `suffix`,
/// newest first, as `(key, json)`. A prefix is how an older key shape for
/// the same track is found again after the key itself changed.
fn lyrics_rows(cache: &storage::Cache, prefix: &str, suffix: &str) -> Vec<(String, String)> {
    if PASSING {
        return Vec::new();
    }
    let read = || -> anyhow::Result<Vec<(String, String)>> {
        let connection = cache.open()?;
        let mut statement = connection.prepare_cached(
            "SELECT key, value FROM lyrics WHERE version = ?
             AND substr(key, 1, length(?)) = ?
             AND substr(key, length(key) - length(?) + 1) = ?
             ORDER BY stored DESC",
        )?;
        let rows = statement.query_map(
            rusqlite::params![SHEETS_VERSION, prefix, prefix, suffix, suffix],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    };
    read()
        .inspect_err(|error| log::warn!("lyrics: cannot read the cached sheet: {error:#}"))
        .unwrap_or_default()
}

/// A translation already stored for this track in the request's language, for
/// `lyrics`. The exact words are tried first, under the provider and model
/// that made them; when they miss -- the sheet on screen came from the
/// file's own tags while the translation was made from another source's
/// sheet -- the newest translation stored for the same track, setup, and
/// language whose words print the same is attached line by line instead, so
/// a restart offline still shows it. The fallback keeps the provider setup
/// and the words themselves as part of the identity: another provider's
/// translation, or one made from edited lyrics, is never reused by position.
fn stored_translation(
    cache: &storage::Cache,
    id: &str,
    lyrics: &music::Lyrics,
    request: &TranslateRequest,
) -> Option<Translation> {
    if PASSING {
        return None;
    }
    let key = translation_key(id, lyrics, request);
    if let Ok(Some(row)) = cache.lyrics(&key, SHEETS_VERSION)
        && let Some(kept) = read_translation(&row)
        && let Some(translation) = attachable(lyrics, &kept)
    {
        return Some(translation);
    }
    let prefix = format!("translation:{id}:");
    let suffix = format!(":{}:{}", request.cache_identity(), request.target_tag());
    let print = fingerprint(lyrics);
    lyrics_rows(cache, &prefix, &suffix)
        .into_iter()
        .filter_map(|(_, row)| read_translation(&row))
        .find(|kept| kept.print == print)
        .and_then(|kept| attachable(lyrics, &kept))
}

/// The translation `kept` holds for `lyrics`, when it can stand under its
/// lines: the same kind of sheet, and for a synced sheet the same line
/// count with only punctuation and case differing line by line, since the
/// fingerprint ignores line boundaries and a re-split sheet could otherwise
/// pair translations with differently worded lines. A translation of blanks
/// attaches to nothing: the sheet is sent, or left unsent by the same-script
/// guard, exactly as it was before it was kept.
fn attachable(lyrics: &music::Lyrics, kept: &KeptTranslation) -> Option<Translation> {
    let translation = Translation::new(kept.lines.clone());
    if !translation.any() || kept.synced != lyrics.synced() {
        return None;
    }
    if kept.synced {
        let texts = sheet_texts(lyrics);
        let words = |text: &str| -> String {
            text.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect()
        };
        let lines_up = texts.len() == kept.texts.len()
            && texts
                .iter()
                .zip(&kept.texts)
                .all(|(line, kept)| words(line) == words(kept));
        if !lines_up {
            return None;
        }
    }
    Some(translation)
}

/// A kept translation read back from its row. Rows written before the
/// translation stood beside the sheet hold a whole sheet with the
/// translation in it; those are read too, so a kept translation survives
/// the move.
fn read_translation(row: &str) -> Option<KeptTranslation> {
    if let Ok(kept) = serde_json::from_str::<KeptTranslation>(row) {
        return Some(kept);
    }
    let value: serde_json::Value = serde_json::from_str(row).ok()?;
    let sheet = value.get("hits")?.as_array()?.first()?.get("lyrics")?;
    if let Some(lines) = sheet.get("Synced").and_then(|synced| synced.get("lines")) {
        let lines = lines.as_array()?;
        let texts: Vec<String> = lines
            .iter()
            .map(|line| line.get("text")?.as_str().map(str::to_owned))
            .collect::<Option<_>>()?;
        let translated: Vec<Option<String>> = lines
            .iter()
            .map(|line| {
                line.get("translated")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        // The print of a synced sheet names whether it was worded; a kept
        // sheet's lines say so by carrying word timings.
        let worded = lines.iter().any(|line| {
            line.get("words")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|words| !words.is_empty())
                || line
                    .get("secondary")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|lanes| {
                        lanes.iter().any(|lane| {
                            lane.get("words")
                                .and_then(serde_json::Value::as_array)
                                .is_some_and(|words| !words.is_empty())
                        })
                    })
        });
        let mut print = match worded {
            true => "synced:true:".to_owned(),
            false => "synced:false:".to_owned(),
        };
        for text in &texts {
            print.extend(
                text.chars()
                    .filter(|letter| letter.is_alphanumeric())
                    .flat_map(char::to_lowercase),
            );
        }
        return Some(KeptTranslation {
            print,
            synced: true,
            texts,
            lines: translated,
        });
    }
    let plain = sheet.get("Plain")?;
    let text = plain.get("text")?.as_str()?;
    let translated = plain.get("translated")?.as_str()?;
    let mut print = "plain:".to_owned();
    print.extend(
        text.chars()
            .filter(|letter| letter.is_alphanumeric())
            .flat_map(char::to_lowercase),
    );
    Some(KeptTranslation {
        print,
        synced: false,
        texts: text.lines().map(str::to_owned).collect(),
        lines: translated
            .lines()
            .map(|line| (!line.is_empty()).then(|| line.to_owned()))
            .collect(),
    })
}

/// The newest answer stored under a key starting with `{key}:`, which is how
/// a local track's answer written before its key became the file path alone
/// is found again. The row is read in the shape `archive::sheets` writes.
fn stored_prefix(
    cache: &storage::Cache,
    key: &str,
    known: &[&'static str],
) -> Option<(Vec<LyricsHit>, Vec<&'static str>)> {
    let (_, row) = lyrics_rows(cache, &format!("{key}:"), "")
        .into_iter()
        .next()?;
    let kept: KeptAnswer = serde_json::from_str(&row)
        .inspect_err(|error| log::warn!("lyrics: cannot read the cached sheet: {error}"))
        .ok()?;
    let answered = kept
        .answered
        .iter()
        .filter_map(|source| known.iter().copied().find(|name| name == source))
        .collect();
    let hits = kept
        .hits
        .into_iter()
        .filter_map(|held| held.hit(known))
        .collect();
    Some((hits, answered))
}

/// One track's stored answer, as `archive::sheets` writes it.
#[derive(serde::Deserialize)]
struct KeptAnswer {
    #[serde(default)]
    answered: Vec<String>,
    #[serde(default)]
    hits: Vec<HeldAnswer>,
}

#[derive(serde::Deserialize)]
struct HeldAnswer {
    source: String,
    #[serde(default)]
    trust: u32,
    lyrics: music::Lyrics,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    title: String,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    album: Option<String>,
    #[serde(default)]
    duration: Option<Duration>,
    #[serde(default)]
    isrc: Option<music::Isrc>,
    #[serde(default)]
    writers: Vec<String>,
    #[serde(default)]
    attribution: Option<music::LyricsAttribution>,
}

impl HeldAnswer {
    fn hit(self, known: &[&'static str]) -> Option<LyricsHit> {
        let source = known.iter().copied().find(|name| *name == self.source)?;
        Some(LyricsHit {
            source,
            trust: self.trust,
            lyrics: self.lyrics,
            instrumental: self.instrumental,
            title: self.title,
            artist: self.artist,
            album: self.album,
            duration: self.duration,
            isrc: self.isrc,
            writers: self.writers,
            attribution: self.attribution,
        })
    }
}

#[cfg(test)]
mod tests {
    use music::{Lyrics as Sheet, LyricsLine};

    use super::{
        attachable, fingerprint, lyrics_key, may_send_translation, read_translation, same_sheet,
        translation_cache_id,
    };
    use crate::translate::Translation;

    fn hit(source: &'static str, lyrics: Sheet) -> super::LyricsHit {
        super::LyricsHit {
            source,
            lyrics,
            title: "title".to_owned(),
            artist: "artist".to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn sheets_with_different_words_are_not_the_same_sheet() {
        let one = hit("source", lyrics::plain("first words"));
        let two = hit("source", lyrics::plain("other words"));
        assert!(!same_sheet(&one, &two));
        assert!(same_sheet(&one, &one.clone()));
    }

    #[test]
    fn a_station_song_is_kept_under_the_song_not_the_station() {
        let query = |title: &str, artist: &str| music::LyricsQuery {
            title: title.to_owned(),
            artist: artist.to_owned(),
            ..Default::default()
        };
        let one = super::TrackId::Station("https://station-one.example/stream".into());
        let two = super::TrackId::Station("https://station-two.example/stream".into());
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
        let track = super::TrackId::Provider("abc".into());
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
        let id = super::TrackId::Local("/music/Hot Stuff.mp3".into());
        assert_eq!(
            lyrics_key(Some("local"), &id),
            "local:local:/music/Hot Stuff.mp3:lyrics"
        );
    }

    #[test]
    fn a_translation_attaches_to_a_differing_sheet() {
        let sheet = |texts: &[&str]| Sheet::Synced {
            lines: texts
                .iter()
                .map(|text| LyricsLine {
                    text: (*text).to_owned(),
                    ..Default::default()
                })
                .collect::<Vec<_>>()
                .into(),
        };
        // The file's own sheet and the stored sheet word the same song
        // differently; the stored translation still attaches by position.
        let embedded = sheet(&["line one", "line two"]);
        let kept = super::KeptTranslation {
            print: fingerprint(&sheet(&["Line one!", "Line two!"])),
            synced: true,
            texts: vec!["Line one!".to_owned(), "Line two!".to_owned()],
            lines: vec![Some("خط یک".to_owned()), Some("خط دو".to_owned())],
        };
        let attached = attachable(&embedded, &kept).unwrap();
        assert_eq!(attached.line(0), Some("خط یک"));
        assert_eq!(attached.line(1), Some("خط دو"));
        // A re-split sheet does not take another sheet's translation.
        let resplit = sheet(&["line", "one line two"]);
        assert!(attachable(&resplit, &kept).is_none());
        // A translation of blanks attaches to nothing.
        let blank = super::KeptTranslation {
            lines: vec![None, None],
            ..kept
        };
        assert!(attachable(&embedded, &blank).is_none());
    }

    #[test]
    fn a_translation_kept_in_the_sheet_still_reads_back() {
        // Rows written before the translation stood beside the sheet hold the
        // whole sheet; the translation in it is not lost in the move.
        let row = r#"{"stored":1,"answered":["lrclib"],"hits":[{"source":"lrclib",
            "lyrics":{"Synced":{"lines":[
                {"start":{"secs":0,"nanos":0},"text":"line one","translated":"خط یک"},
                {"start":{"secs":4,"nanos":0},"text":"line two","translated":"خط دو"}]}},
            "title":"title","artist":"artist"}]}"#;
        let kept = read_translation(row).unwrap();
        assert!(kept.synced);
        assert_eq!(kept.texts, ["line one", "line two"]);
        assert_eq!(Translation::new(kept.lines).line(1), Some("خط دو"));
    }
}
