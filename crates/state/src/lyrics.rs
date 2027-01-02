use std::collections::VecDeque;
use std::hash::{Hash as _, Hasher as _};
use std::sync::Arc;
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
use crate::{AppSettings, Io, Playback, Queue, QueuePosition, Session, SessionEvent, join};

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
    /// Moves the old lyrics.json into the cache database, once.
    _migration: Task<()>,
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
            let scripts = settings.lyrics_reading().scripts;
            let turned_on = !this.scripts.covers(scripts);
            this.scripts = scripts;
            if on == this.enabled
                && enabled == this.enabled_providers
                && priority == this.priority
                && preference == this.preference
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
            this.preference = preference;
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
        let preference = settings.read(cx).lyrics_preference();
        let scripts = settings.read(cx).lyrics_reading().scripts;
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
    /// song, shows none. Nothing is held or stored, because the station's id stands for every
    /// song it plays.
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
        cx.background_executor().spawn(async move {
            store.get(&key, &known).map(|(hits, answered)| Found {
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
                this.update(cx, |this, cx| {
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
        self.prefetch(cx);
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
