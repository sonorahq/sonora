use std::collections::VecDeque;
use std::hash::{Hash as _, Hasher as _};
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Context, Entity, Task};
use logic::lyrics::{Reply, awaits_better, gather, ordered_with_romanizer};
use lyrics::LOCAL;
use lyrics::romanize::{Romanizer, Scripts};
use music::{LyricsHit, LyricsProvider, LyricsQuery, Track, TrackId, TrackKey, WritingSystem};

use crate::sheets::{Sheets, Unsaved};
use crate::{
    Aborting, AppSettings, Io, Playback, Queue, QueuePosition, Session, SessionEvent, join,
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
    /// Moves on when the sheet on show only gained text on its lines, as a translation does, and
    /// not [`Self::revision`], which moves when another sheet or other lines are put up. A view
    /// that keeps the reader's scroll through the first redraws its rows, not its place.
    decoration: u64,
    following: Option<TrackId>,
    following_query: Option<LyricsQuery>,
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
    /// The upcoming track observers last heard about, so one moved up the queue with its lyrics
    /// already ranked is translated ahead too.
    upcoming_told: Option<TrackId>,
    /// Rankings being made off the main thread for answers held in memory, by track and stamp.
    preparing: Vec<(TrackId, u64, Task<()>)>,
    romanizing: Option<Task<()>>,
    /// The stamp last given to an answer held in memory, which tells a ranking made ahead of it
    /// apart from one of an answer it replaced.
    stamp: u64,
    save: Option<Task<()>>,
    /// Moves the old lyrics.json into the cache database, once.
    _migration: Task<()>,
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
            let scripts = scripts_of(settings);
            let turned_on = !this.scripts.covers(scripts);
            this.scripts = scripts;
            if on == this.enabled
                && enabled == this.enabled_providers
                && priority == this.priority
                && worded_first == this.worded_first
                && local_online == this.local_online
                && offline == this.offline
            {
                if turned_on {
                    this.reromanize(cx);
                }
                return;
            }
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
            this.forget(cx);
            this.follow(cx);
        })
        .detach();
        let enabled = settings.read(cx).lyrics_enabled();
        let enabled_providers = settings.read(cx).lyrics_providers().to_vec();
        let priority = settings.read(cx).lyrics_provider_priority();
        let worded_first = settings.read(cx).lyrics_word_synced_first();
        let scripts = scripts_of(settings.read(cx));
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
            decoration: 0,
            following: None,
            following_query: None,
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
            upcoming_told: None,
            preparing: Vec::new(),
            romanizing: None,
            stamp: 0,
            save: None,
            _migration: migration,
        }
    }

    pub fn state(&self) -> &LyricsState {
        &self.state
    }

    pub fn following(&self) -> Option<&TrackId> {
        self.following.as_ref()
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
            let requested: Vec<&str> = providers.iter().map(|provider| provider.name()).collect();
            let mut hits = cached.held(&enabled, &providers);
            let mut answered = match providers.is_empty() {
                true => None,
                false => {
                    let mut search = Search::start(&io, providers, query.clone(), Vec::new());
                    while let Some((_, mut found)) = search.next().await {
                        hits.append(&mut found);
                    }
                    let answered = search
                        .answered()
                        .await
                        .map_err(|error| LyricsState::Failed(error.to_string()))?;
                    Some(answered)
                }
            };
            let all_failed = answered
                .as_ref()
                .is_some_and(|answered| answered.is_empty());
            if all_failed {
                hits = cached.held(&enabled, &[]);
            } else if let Some(answered) = &mut answered {
                hits.extend(cached.missing_language_hits(&enabled, &requested, &hits, answered));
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

    pub fn decoration(&self) -> u64 {
        self.decoration
    }

    pub fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.hits.len() || index == self.chosen {
            return;
        }
        self.chosen = index;
        self.picked = true;
        self.revision = self.revision.wrapping_add(1);
        cx.notify();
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
        let Some(id) = track.id.as_ref().filter(|id| !id.is_station()) else {
            return self.forget(cx);
        };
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
        self.following = Some(id.clone());
        self.chosen = 0;
        self.picked = false;
        self.settled = false;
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
            this.update(cx, |this, cx| {
                this.preparing
                    .retain(|(held, at, _)| *held != key || *at != stamp);
                this.remember(&key, stamp, shown);
                if this.following.as_ref() != Some(&key) {
                    cx.notify();
                }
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
                let Some(put) = romanized_onto(&this.hits, &shown, hits) else {
                    return;
                };
                for (now, lyrics) in this.hits.iter_mut().zip(put) {
                    now.lyrics = lyrics;
                }
                this.revision = this.revision.wrapping_add(1);
                cx.notify();
            })
            .ok();
        }));
    }

    /// The track the next song in the queue is and the sheet it will show first, once it has
    /// been looked up and ranked ahead of it. Nothing while that ranking is not what the
    /// settings make now, its source is turned off, or its lyrics may not be sent to a service.
    pub(crate) fn upcoming(&self, cx: &App) -> Option<(&TrackId, &LyricsHit)> {
        let queue = self.playback.read(cx).shown_queue(cx);
        let track = queue.track(QueuePosition::Upcoming(0), cx)?;
        let id = track.id.as_ref()?;
        let (held, found) = self.recent.iter().find(|(held, _)| held == id)?;
        let shown = found.shown.as_ref()?;
        if !self.ranks_now(&shown.ranking, &track, id, cx) || !self.may_translate(id, cx) {
            return None;
        }
        let settings = self.settings.read(cx);
        let hit = shown.hits.first()?;
        settings
            .lyrics_provider_enabled(hit.source)
            .then_some((held, hit))
    }

    /// Whether the language of `hit` is still being recovered from an older cached answer.
    pub(crate) fn language_pending(&self, id: &TrackId, hit: &LyricsHit) -> bool {
        self.recent
            .iter()
            .find(|(held, _)| held == id)
            .is_some_and(|(_, found)| found.language_pending(hit))
    }

    /// Whether the lyrics of `id` may be sent to a service to translate them now. Read from the
    /// settings entity, not from the copies this entity keeps, since the translator asks from
    /// its own observer of the settings.
    pub(crate) fn may_translate(&self, id: &TrackId, cx: &App) -> bool {
        let settings = self.settings.read(cx);
        may_send(
            id,
            settings.lyrics_enabled(),
            settings.offline_mode(),
            settings.lyrics_for_local_files(),
        )
    }

    /// Gives the lines of the sheet on screen their `translations`, in the order
    /// `translate::texts` lists them, as long as that sheet is still the one `identity` names
    /// and still reads `texts`, the lines they were made from. No translations clear the ones
    /// it has. That moves [`Self::decoration`] and leaves [`Self::revision`], since the lines
    /// stay the ones on screen.
    pub(crate) fn translated(
        &mut self,
        identity: &Identity,
        texts: &[String],
        translations: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(hit) = self.hits.get_mut(self.chosen) else {
            return;
        };
        let Some(following) = self.following.as_ref() else {
            return;
        };
        if Identity::new(following, hit) != *identity || translate::texts(&hit.lyrics) != texts {
            return;
        }
        let mut lyrics = hit.lyrics.clone();
        translate::fill(&mut lyrics, translations);
        if lyrics == hit.lyrics {
            return;
        }
        hit.lyrics = lyrics;
        self.decoration = self.decoration.wrapping_add(1);
        cx.notify();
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
        cx.background_executor().spawn(async move {
            store
                .get(&key, &known)
                .map(|(hits, answered)| Found::cached(hits, answered))
        })
    }

    /// One key per track. The stored answer covers every service that has replied, whichever
    /// are enabled now, and the selection is applied when it is shown. Services that replied
    /// empty are asked again while the stored answer holds nothing usable.
    fn key(&self, id: &TrackId, track: &Track, cx: &App) -> String {
        let key = match self.session.read(cx).track_slug(id) {
            Some(slug) => format!("{slug}:{id}:lyrics"),
            None => format!("{id}:lyrics"),
        };
        if !id.is_local() {
            return key;
        }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        (&track.name, &track.artists, &track.album, track.duration).hash(&mut hash);
        format!("{key}:{:x}", hash.finish())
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
        self.following = None;
        self.following_query = None;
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
        if !self.enabled {
            return;
        }
        let upcoming = self
            .playback
            .read(cx)
            .shown_queue(cx)
            .track(QueuePosition::Upcoming(0), cx)
            .and_then(|track| track.id);
        if upcoming != self.upcoming_told {
            self.upcoming_told = upcoming;
            cx.notify();
        }
        if self.task.is_some() || self.ahead_settled(cx) {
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
            let requested: Vec<&'static str> =
                providers.iter().map(|provider| provider.name()).collect();
            let mut pending = requested.clone();
            let mut search = Search::start(&io, providers, query, held);
            let background = cx.background_executor().clone();
            let mut romanizer = Romanizer::new(ranking.scripts);
            let mut hits = Vec::new();
            let mut ranked = Vec::new();
            let mut instrumental = false;
            let mut displayed: Option<LyricsHit> = None;
            let mut synced = false;

            while let Some((from, found)) = search.next().await {
                if let Some(source) = from.filter(|source| cached.language_reply(source, &found)) {
                    this.update(cx, |this, cx| {
                        if let Some((_, found)) = this
                            .recent
                            .iter_mut()
                            .find(|(held, found)| *held == id && found.stamp == cached.stamp)
                            && found.language_checked(&[source])
                        {
                            cx.notify();
                        }
                    })
                    .ok();
                }
                pending.retain(|name| Some(*name) != from);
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
                let (painted, anchor) = (ranked.clone(), displayed.clone());
                this.update(cx, |this, cx| {
                    if this.following.as_ref() != Some(&id) {
                        return;
                    }
                    this.paint(painted, anchor.as_ref(), waiting, ranking.scripts, cx);
                })
                .ok();
            }

            let mut answered = search.answered().await;
            if let Ok(answered) = &mut answered {
                let held = cached.missing_language_hits(&enabled, &requested, &hits, answered);
                if !held.is_empty() {
                    let mut combined = hits.clone();
                    combined.extend(held);
                    let order = ranking.clone();
                    (ranked, instrumental) = background
                        .spawn(async move {
                            let instrumental = lyrics::instrumental(&order.query, &combined);
                            let ranked = order.order(combined, &mut romanizer);
                            (ranked, instrumental)
                        })
                        .await;
                    displayed = ranked.first().cloned();
                }
            }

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
                        let mut cached = cached;
                        cached.language_checked(&requested);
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
                        } else {
                            cx.notify();
                        }
                    }
                    Err(error) => {
                        if let Some((_, found)) = this
                            .recent
                            .iter_mut()
                            .find(|(held, found)| *held == id && found.stamp == cached.stamp)
                        {
                            found.language_checked(&requested);
                        }
                        log::warn!("lyrics: cannot look up {}: {error:#}", track.name);
                        let reason = crate::blamed(&error, cx);
                        if current {
                            this.state = LyricsState::Failed(reason);
                        }
                        cx.notify();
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
        if !self.settled {
            log::debug!("lyrics: settling on the best answer");
            self.settled = true;
            self.pin(ranked, displayed);
            self.state = state_for(&self.hits, instrumental);
            self.catch_up(romanized, cx);
        }
        cx.notify();
        self.prefetch(cx);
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
}

/// What the services have said about one track: every hit matched to it, unranked and from every
/// source, and the services that replied. The selection is applied when it is shown.
#[derive(Clone, Default)]
struct Found {
    hits: Vec<LyricsHit>,
    answered: Vec<&'static str>,
    /// Cached sources whose older answer must be checked for a language before it is sent for
    /// translation. They stop waiting after the source answers or fails in this lookup.
    language_pending: Vec<&'static str>,
    /// Given when the answer is held in memory, so a ranking made ahead is only kept with the
    /// answer it was made from.
    stamp: u64,
    /// The answer as last ranked for the screen, made off the main thread, so showing it again
    /// with the same settings costs nothing.
    shown: Option<Arc<Shown>>,
}

impl Found {
    /// Restores cached answers, retaining which older sources still need a language lookup.
    fn cached(hits: Vec<LyricsHit>, answered: Vec<&'static str>) -> Self {
        let language_pending = hits
            .iter()
            .filter(|hit| hit.language.is_none())
            .map(|hit| hit.source)
            .filter(|source| crate::sheets::GAINED.contains(source) && !answered.contains(source))
            .collect();
        Self {
            hits,
            answered,
            language_pending,
            ..Self::default()
        }
    }

    /// Whether a cached hit still needs its source checked for a language.
    fn language_pending(&self, hit: &LyricsHit) -> bool {
        hit.language.is_none() && self.language_pending.contains(&hit.source)
    }

    /// Stops waiting for sources asked in a completed lookup, even when they failed or returned
    /// no language, so an unavailable source cannot suppress translation indefinitely.
    fn language_checked(&mut self, requested: &[&str]) -> bool {
        let before = self.language_pending.len();
        self.language_pending
            .retain(|source| !requested.contains(source));
        self.language_pending.len() != before
    }

    /// Releases an older cached source as soon as its reply has no language, without waiting for
    /// other sources. A tagged reply stays pending until the fresh ranking replaces the old one.
    fn language_reply(&self, source: &str, hits: &[LyricsHit]) -> bool {
        self.language_pending.contains(&source) && hits.iter().all(|hit| hit.language.is_none())
    }

    /// Older hits survive a language refresh that failed or returned no replacement. An empty
    /// answer stays uncovered so it can be refreshed again and is not saved as a new answer.
    fn missing_language_hits(
        &self,
        enabled: &[&str],
        requested: &[&str],
        hits: &[LyricsHit],
        answered: &mut Vec<&'static str>,
    ) -> Vec<LyricsHit> {
        let held: Vec<LyricsHit> = self
            .hits
            .iter()
            .filter(|hit| hit.language.is_none() && crate::sheets::GAINED.contains(&hit.source))
            .filter(|hit| !self.answered.contains(&hit.source))
            .filter(|hit| enabled.contains(&hit.source) && requested.contains(&hit.source))
            .filter(|hit| !hits.iter().any(|fresh| fresh.source == hit.source))
            .cloned()
            .collect();
        answered.retain(|source| !held.iter().any(|hit| hit.source == *source));
        held
    }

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
struct Shown {
    hits: Vec<LyricsHit>,
    instrumental: bool,
    ranking: Ranking,
}

/// Which sheet a translation is for: the track, the source that gave the sheet and the language
/// that source tags it in. The lines alone do not tell, since two sources can share them while
/// only one says they are in the listener's language already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Identity {
    track: TrackId,
    source: &'static str,
    language: Option<String>,
}

impl Identity {
    pub(crate) fn new(track: &TrackId, hit: &LyricsHit) -> Self {
        Self {
            track: track.clone(),
            source: hit.source,
            language: hit.language.clone(),
        }
    }

    pub(crate) fn source(&self) -> &'static str {
        self.source
    }

    pub(crate) fn is_local(&self) -> bool {
        self.track.is_local()
    }
}

/// Whether the lyrics of `id` may leave the device for a service: only while lyrics are on and
/// Sonora is online, and a local file's only when the listener lets its metadata go online.
fn may_send(id: &TrackId, lyrics: bool, offline: bool, local_search: bool) -> bool {
    lyrics && !offline && (!id.is_local() || local_search)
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

/// `lyrics` without the translation it carries, which arrives on a sheet of its own accord.
fn untranslated(lyrics: &music::Lyrics) -> music::Lyrics {
    let mut bare = lyrics.clone();
    translate::fill(&mut bare, Vec::new());
    bare
}

/// The lyrics a romanization finished in the background puts on the sheets on screen, or none
/// when it must not be applied. `shown` is what it was started from and `romanized` what it made
/// of it. They apply only while `now` still reads as `shown` apart from translations, which
/// arrive meanwhile and which they keep, and only when at least one sheet gained a romanization.
fn romanized_onto(
    now: &[LyricsHit],
    shown: &[LyricsHit],
    romanized: Vec<LyricsHit>,
) -> Option<Vec<music::Lyrics>> {
    let current = now.len() == shown.len()
        && now
            .iter()
            .zip(shown)
            .all(|(now, then)| untranslated(&now.lyrics) == untranslated(&then.lyrics));
    // a script turned on that no sheet on screen is written in changes nothing, and must not
    // put the sheet up again
    let fresh = romanized
        .iter()
        .zip(shown)
        .any(|(romanized, then)| untranslated(&romanized.lyrics) != untranslated(&then.lyrics));
    if !current || !fresh || romanized.len() != now.len() {
        return None;
    }
    let put = romanized.into_iter().zip(now).map(|(romanized, now)| {
        let mut lyrics = romanized.lyrics;
        translate::fill(&mut lyrics, translate::translations(&now.lyrics));
        lyrics
    });
    Some(put.collect())
}

fn state_for(hits: &[LyricsHit], instrumental: bool) -> LyricsState {
    match (hits.is_empty(), instrumental) {
        (false, _) => LyricsState::Ready,
        (true, true) => LyricsState::Instrumental,
        (true, false) => LyricsState::Missing,
    }
}

/// A lookup of providers running on tokio. Dropping it, as happens when the `Task` that owns it
/// is dropped, aborts the requests still in flight.
struct Search {
    replies: tokio::sync::mpsc::UnboundedReceiver<Reply>,
    worker: Aborting<anyhow::Result<Vec<&'static str>>>,
}

impl Search {
    /// Asks `providers` for `query`. `held` hits, if any, are the first reply.
    fn start(
        io: &Io,
        providers: Vec<Arc<dyn LyricsProvider>>,
        query: LyricsQuery,
        held: Vec<LyricsHit>,
    ) -> Self {
        let (sender, replies) = tokio::sync::mpsc::unbounded_channel();
        if !held.is_empty() {
            sender.send((None, held)).ok();
        }
        let worker = io.spawn_aborting(gather(providers, query, sender));
        Self { replies, worker }
    }

    /// The next reply, or none once every provider has answered or failed.
    async fn next(&mut self) -> Option<Reply> {
        self.replies.recv().await
    }

    /// The providers that answered. Call it once [`Self::next`] has run out.
    async fn answered(self) -> anyhow::Result<Vec<&'static str>> {
        join(self.worker).await
    }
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
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use music::{
        Lyrics as Sheet, LyricsHit, LyricsLine, LyricsProvider, LyricsQuery, LyricsWord, TrackId,
    };
    use tokio::sync::oneshot;
    use tokio::time::timeout;

    use super::{Found, Search, keep_displayed_first, may_send, romanized_onto};
    use crate::Io;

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
    fn cached_lyrics_wait_for_their_source_to_refresh_the_language() {
        let cached = hit(lyrics::LRC_RED, lyrics::plain("line"));
        let found = Found::cached(vec![cached.clone()], vec!["LRCLIB"]);

        assert!(found.language_pending(&cached));
        assert!(!found.language_pending(&hit("LRCLIB", lyrics::plain("line"))));
        let mut tagged = cached;
        tagged.language = Some("es".to_owned());
        assert!(!found.language_pending(&tagged));
    }

    #[test]
    fn a_completed_or_failed_refresh_allows_unknown_language() {
        let cached = hit(lyrics::UNISON, lyrics::plain("line"));
        let mut found = Found::cached(vec![cached.clone()], Vec::new());
        assert!(found.language_pending(&cached));

        found.language_checked(&[lyrics::UNISON]);

        assert!(!found.language_pending(&cached));
        let answered = Found::cached(vec![cached.clone()], vec![lyrics::UNISON]);
        assert!(!answered.language_pending(&cached));
    }

    #[test]
    fn a_source_without_a_language_releases_its_lyrics_without_waiting_for_other_sources() {
        let cached = hit(lyrics::LRC_RED, lyrics::plain("line"));
        let mut found = Found::cached(vec![cached.clone()], Vec::new());
        let mut tagged = cached.clone();
        tagged.language = Some("es".to_owned());

        assert!(!found.language_reply(lyrics::LRC_RED, &[tagged]));
        assert!(found.language_pending(&cached));
        assert!(!found.language_reply(lyrics::UNISON, &[]));
        assert!(found.language_reply(lyrics::LRC_RED, &[]));
        assert!(found.language_checked(&[lyrics::LRC_RED]));
        assert!(!found.language_pending(&cached));
    }

    #[test]
    fn older_lyrics_survive_a_failed_or_empty_refresh_even_with_another_hit() {
        let cached = hit(lyrics::LRC_RED, lyrics::plain("line"));
        let other = hit("LRCLIB", lyrics::plain("other"));
        let mut found = Found::cached(vec![cached.clone(), other.clone()], Vec::new());
        let requested = &[lyrics::LRC_RED];
        let enabled = &[lyrics::LRC_RED, "LRCLIB"];

        let mut answered = vec![lyrics::LRC_RED, "LRCLIB"];
        assert_eq!(
            found.missing_language_hits(
                enabled,
                requested,
                std::slice::from_ref(&other),
                &mut answered
            ),
            std::slice::from_ref(&cached)
        );
        assert_eq!(answered, ["LRCLIB"]);
        found.language_checked(requested);
        assert_eq!(
            found.missing_language_hits(enabled, requested, &[other], &mut answered),
            std::slice::from_ref(&cached)
        );
        assert!(
            found
                .missing_language_hits(enabled, requested, &[cached], &mut answered)
                .is_empty()
        );
        assert!(
            found
                .missing_language_hits(&[], requested, &[], &mut answered)
                .is_empty()
        );
    }

    #[test]
    fn restored_synced_lyrics_outrank_an_available_plain_sheet() {
        let cached = hit(
            lyrics::LRC_RED,
            Sheet::Synced {
                lines: vec![LyricsLine {
                    text: "a timed lyric".to_owned(),
                    ..Default::default()
                }]
                .into(),
            },
        );
        let plain = hit("LRCLIB", lyrics::plain("another lyric"));
        let found = Found::cached(vec![cached, plain.clone()], vec!["LRCLIB"]);
        let mut hits = vec![plain];
        let mut answered = vec!["LRCLIB"];
        hits.extend(found.missing_language_hits(
            &[lyrics::LRC_RED, "LRCLIB"],
            &[lyrics::LRC_RED],
            &hits,
            &mut answered,
        ));
        let query = LyricsQuery {
            title: "title".into(),
            artist: "artist".into(),
            ..Default::default()
        };

        let ranked = lyrics::rank(&query, hits);
        assert_eq!(ranked.first().map(|hit| hit.source), Some(lyrics::LRC_RED));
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

    /// A provider whose request never ends. It tells when its request starts and, through
    /// `alive`, when the provider is dropped, which happens once the request is aborted.
    struct Silent {
        started: Mutex<Option<oneshot::Sender<()>>>,
        _alive: oneshot::Sender<()>,
    }

    #[async_trait]
    impl LyricsProvider for Silent {
        fn name(&self) -> &'static str {
            "silent"
        }

        async fn search(&self, _: &LyricsQuery) -> anyhow::Result<Vec<LyricsHit>> {
            if let Some(started) = self.started.lock().unwrap().take() {
                started.send(()).ok();
            }
            std::future::pending().await
        }
    }

    /// A real `Search` waiting on a `Silent` provider.
    struct Waiting {
        io: Io,
        search: Search,
        gone: oneshot::Receiver<()>,
    }

    impl Waiting {
        fn start() -> Self {
            let io = Io::new().unwrap();
            let (started, requested) = oneshot::channel();
            let (alive, gone) = oneshot::channel();
            let provider = Silent {
                started: Mutex::new(Some(started)),
                _alive: alive,
            };
            let providers: Vec<Arc<dyn LyricsProvider>> = vec![Arc::new(provider)];
            let search = Search::start(&io, providers, LyricsQuery::default(), Vec::new());
            let request = io
                .handle()
                .block_on(async { timeout(WAIT, requested).await });
            assert!(matches!(request, Ok(Ok(()))), "the request never started");
            Self { io, search, gone }
        }
    }

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn dropping_the_worker_stops_a_request_whose_replies_are_still_wanted() {
        let Waiting { io, search, gone } = Waiting::start();
        let Search { worker, replies } = search;

        drop(worker);

        let waited = io.handle().block_on(async { timeout(WAIT, gone).await });
        assert!(matches!(waited, Ok(Err(_))), "the request is still alive");
        drop(replies);
    }

    /// `fetch` and `for_song` own their `Search` in the future of the `Task` the caller keeps,
    /// so dropping that `Task` drops it.
    #[test]
    fn dropping_a_search_in_flight_stops_its_request() {
        let Waiting {
            io,
            mut search,
            gone,
        } = Waiting::start();
        let task = io.spawn(async move {
            while search.next().await.is_some() {}
            search.answered().await
        });

        task.abort();

        let waited = io.handle().block_on(async { timeout(WAIT, gone).await });
        assert!(matches!(waited, Ok(Err(_))), "the request is still alive");
    }

    #[test]
    fn held_hits_are_replied_before_any_provider_answers() {
        let io = Io::new().unwrap();
        let held = vec![hit("held", lyrics::plain("line"))];
        let mut search = Search::start(&io, Vec::new(), LyricsQuery::default(), held.clone());

        let (first, answered) = io.handle().block_on(async {
            let first = search.next().await;
            (first, search.answered().await)
        });

        assert_eq!(first, Some((None, held)));
        assert!(answered.unwrap().is_empty());
    }

    #[test]
    fn lyrics_leave_the_device_only_while_lyrics_are_on_and_online_and_a_file_may_look_up() {
        let song = TrackId::Provider("song".to_owned());
        let file = TrackId::Local("/music/song.flac".into());

        assert!(may_send(&song, true, false, false));
        assert!(!may_send(&song, false, false, true), "lyrics off");
        assert!(!may_send(&song, true, true, true), "offline");
        assert!(may_send(&file, true, false, true));
        assert!(!may_send(&file, true, false, false), "file without lookup");
    }

    fn line(text: &str) -> LyricsLine {
        LyricsLine {
            text: text.to_owned(),
            ..Default::default()
        }
    }

    fn roman(text: &str) -> Option<music::RomanizedText> {
        Some(music::RomanizedText {
            text: text.to_owned(),
            ..Default::default()
        })
    }

    /// A synced sheet of two lines, the second with a lane, in the stage a test asks for.
    fn synced(romanized: bool, translated: bool) -> LyricsHit {
        let mut lines = vec![line("夜明け"), line("OK")];
        lines[1].secondary.push(music::LyricsLane {
            text: "もう".to_owned(),
            ..Default::default()
        });
        if romanized {
            lines[0].romanized = roman("yoake");
            lines[1].secondary[0].romanized = roman("mou");
        }
        if translated {
            lines[0].translated = Some("Amanecer".to_owned());
            lines[1].secondary[0].translated = Some("Ya".to_owned());
        }
        hit(
            "source",
            Sheet::Synced {
                lines: lines.into(),
            },
        )
    }

    fn plain(romanized: bool, translated: bool) -> LyricsHit {
        hit(
            "source",
            Sheet::Plain {
                text: "夜明け\nOK".to_owned(),
                romanized: romanized.then(|| music::RomanizedText {
                    text: "yoake\n".to_owned(),
                    ..Default::default()
                }),
                translated: translated.then(|| "Amanecer\n".to_owned()),
            },
        )
    }

    #[test]
    fn a_romanization_finished_after_a_translation_keeps_it_on_a_synced_sheet() {
        let shown = [synced(false, false)];
        // the translation arrived as a new sheet, which is how `fill` puts it
        let now = [synced(false, true)];

        let put = romanized_onto(&now, &shown, vec![synced(true, false)]);

        assert_eq!(put, Some(vec![synced(true, true).lyrics]));
    }

    #[test]
    fn a_romanization_finished_after_a_translation_keeps_it_on_a_plain_sheet() {
        let shown = [plain(false, false)];
        let now = [plain(false, true)];

        let put = romanized_onto(&now, &shown, vec![plain(true, false)]);

        assert_eq!(put, Some(vec![plain(true, true).lyrics]));
    }

    #[test]
    fn a_romanization_started_from_a_translated_sheet_still_applies() {
        let shown = [synced(false, true)];

        let put = romanized_onto(&shown, &shown, vec![synced(true, true)]);

        assert_eq!(put, Some(vec![synced(true, true).lyrics]));
    }

    #[test]
    fn a_romanization_of_another_sheet_is_not_applied() {
        let shown = [synced(false, false)];
        let mut other = synced(false, true);
        let Sheet::Synced { lines } = &mut other.lyrics else {
            unreachable!()
        };
        let mut edited = lines.to_vec();
        edited[1].text = "OKAY".to_owned();
        *lines = edited.into();

        let put = romanized_onto(&[other], &shown, vec![synced(true, false)]);

        assert_eq!(put, None);
    }

    #[test]
    fn a_romanization_that_adds_nothing_is_not_applied() {
        let shown = [synced(false, false)];
        let now = [synced(false, true)];

        let put = romanized_onto(&now, &shown, vec![synced(false, false)]);

        assert_eq!(put, None);
    }
}
