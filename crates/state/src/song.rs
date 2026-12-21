use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Context, Entity, EventEmitter, Task};
use music::features::{AiMarks, Comments, Radio, Waveforms};
use music::{AlbumDetail, ArtistProfile, Comment, Contributor, Fans, Track, TrackId};
use tokio::task::AbortHandle;

use crate::catalog::SongPage;
use crate::{AppSettings, Io, LyricsState, Session, SessionEvent, Shelf, Sonora, Tally, join};

/// How many songs the page offers to play after the open one.
const SIMILAR_LIMIT: usize = 15;

/// How many of the song's comments the page shows before the panel that lists them all.
const COMMENTS_SHOWN: usize = 3;
/// How many pages of comments the page reads at the most to find them.
const COMMENT_PAGES: usize = 3;

/// Signals a change to the song page itself.
pub struct SongPageChanged;

pub struct SongDetail {
    id: Option<TrackId>,
    page: Option<Arc<SongPage>>,
    loading: bool,
    error: Option<String>,
    session: Entity<Session>,
    io: Io,
    task: Option<Task<()>>,
    request: Option<AbortHandle>,
    lyrics_task: Option<Task<()>>,
    /// The lookup permissions last seen, so a change that takes one away cancels the request.
    lyrics_permits: LyricsPermits,
    /// Who played the song the most, where its provider ranks fans.
    fans: Option<Fans>,
    /// The people the listener follows who liked the song.
    likers: Vec<Contributor>,
    /// How many listeners liked, reposted and commented on the song, where its provider counts
    /// them.
    tally: Option<Tally>,
    /// What the song's uploader wrote about it, where its provider keeps that.
    description: Option<String>,
    /// The record label the song names as its own, apart from its album's.
    label: Option<String>,
    audience_task: Option<Task<()>>,
    /// The songs the provider's radio plays after the open one.
    similar: Rc<Vec<Track>>,
    similar_task: Option<Task<()>>,
    /// The first comments on the song, as its provider ranks them.
    comments: Vec<Comment>,
    comments_task: Option<Task<()>>,
    /// How loud the song is along its length, where its provider draws that.
    waveform: Option<Rc<Vec<f32>>>,
    /// The comments pinned along the waveform, in the song's order.
    pinned: Rc<Vec<Comment>>,
    waveform_task: Option<Task<()>>,
}

impl EventEmitter<SongPageChanged> for SongDetail {}

/// The settings that decide whether a song's lyrics may be looked up.
#[derive(Clone, Copy)]
struct LyricsPermits {
    on: bool,
    offline: bool,
    local_files: bool,
}

impl LyricsPermits {
    fn of(settings: &AppSettings) -> Self {
        Self {
            on: settings.lyrics_enabled(),
            offline: settings.offline_mode(),
            local_files: settings.lyrics_for_local_files(),
        }
    }

    /// Moves to `now` and says whether that took away something a request for the song may rely
    /// on, judged against the permissions seen last.
    fn change(&mut self, now: Self, local: bool) -> bool {
        std::mem::replace(self, now).revoked_by(now, local)
    }

    /// Whether moving to `now` takes away something a request for the song may rely on. Only
    /// a lookup of a local file depends on the local files permission.
    fn revoked_by(self, now: Self, local: bool) -> bool {
        (self.on && !now.on)
            || (!self.offline && now.offline)
            || (local && self.local_files && !now.local_files)
    }
}

impl SongDetail {
    pub fn new(session: Entity<Session>, io: Io, cx: &mut Context<Self>) -> Self {
        // counts that landed before every repost was read learn the listener's own once it is
        cx.observe(&Sonora::global(cx).reposts.clone(), |this, reposts, cx| {
            let Some(track) = this.track().and_then(|track| track.id.clone()) else {
                return;
            };
            let reposts = reposts.read(cx);
            if let Some(tally) = this.tally.as_mut()
                && tally.learn_reposts(&track, reposts)
            {
                cx.notify();
            }
        })
        .detach();
        // a request already sent cannot be taken back, but no other goes out after a revocation
        let settings = Sonora::global(cx).settings.clone();
        let lyrics_permits = LyricsPermits::of(settings.read(cx));
        cx.observe(&settings, |this, settings, cx| {
            let now = LyricsPermits::of(settings.read(cx));
            let local = this.id.as_ref().is_some_and(TrackId::is_local);
            if this.lyrics_permits.change(now, local) {
                this.cancel_lyrics(cx);
            }
        })
        .detach();
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn => {
                if let Some(id) = this.id.clone().filter(|id| !id.is_local()) {
                    this.clear();
                    this.open(&id, cx);
                }
            }
            SessionEvent::SignedOut => {
                this.clear();
                Self::page_changed(cx);
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline => {}
            SessionEvent::LocalChanged => {
                if let Some(id) = this.id.clone().filter(TrackId::is_local) {
                    this.clear();
                    this.open(&id, cx);
                }
            }
        })
        .detach();
        Self {
            id: None,
            page: None,
            loading: false,
            error: None,
            session,
            io,
            task: None,
            request: None,
            lyrics_task: None,
            lyrics_permits,
            fans: None,
            likers: Vec::new(),
            tally: None,
            description: None,
            label: None,
            audience_task: None,
            similar: Rc::default(),
            similar_task: None,
            comments: Vec::new(),
            comments_task: None,
            waveform: None,
            pinned: Rc::default(),
            waveform_task: None,
        }
    }

    pub fn id(&self) -> Option<&TrackId> {
        self.id.as_ref()
    }

    pub fn track(&self) -> Option<&Track> {
        self.page.as_ref().map(|page| &page.track)
    }
    /// Everyone the provider credits on the open song. Empty while it loads and when the
    /// provider credits nobody beyond the track's artists.
    pub fn credits(&self) -> &[music::Credit] {
        self.page
            .as_ref()
            .map(|page| page.credits.as_slice())
            .unwrap_or_default()
    }
    pub fn album(&self) -> Option<&AlbumDetail> {
        self.page.as_ref()?.album.as_deref()
    }
    pub fn artist(&self) -> Option<&ArtistProfile> {
        self.page.as_ref()?.artist.as_deref()
    }
    pub fn portraits(&self) -> &HashMap<String, String> {
        self.page
            .as_ref()
            .map(|page| &page.portraits)
            .unwrap_or_else(|| empty_portraits())
    }
    pub fn playcount(&self) -> Option<u64> {
        self.page.as_ref().and_then(|page| page.playcount)
    }
    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// Who played the song the most, where its provider ranks fans and its artist shows them.
    pub fn fans(&self) -> Option<&Fans> {
        self.fans.as_ref()
    }

    /// The people the listener follows who liked the song.
    pub fn likers(&self) -> &[Contributor] {
        &self.likers
    }

    /// How many listeners liked, reposted and commented on the song, once its provider has
    /// counted them.
    pub fn tally(&self) -> Option<&Tally> {
        self.tally.as_ref()
    }

    /// What the song's uploader wrote about it, where its provider keeps that.
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// The record label the song names as its own, where its provider keeps one apart from
    /// the album's.
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// The songs the provider's radio plays after the open one, the start of its station. Empty
    /// until they are read and where the provider seeds no radio.
    pub fn similar(&self) -> &Rc<Vec<Track>> {
        &self.similar
    }

    /// Whether the songs like the open one are still being read.
    pub fn similar_loading(&self) -> bool {
        self.similar_task.is_some()
    }

    /// The first comments on the open song, in the order its provider ranks them and without
    /// their replies. Empty until they are read and where the provider keeps no comments.
    pub fn comments(&self) -> &[Comment] {
        &self.comments
    }

    /// Whether the first comments on the open song are still being read, which only happens
    /// where its provider keeps comments.
    pub fn comments_loading(&self) -> bool {
        self.comments_task.is_some()
    }

    /// How loud the open song is at evenly spaced moments from its start to its end, each from
    /// 0 to 1, where its provider draws a waveform.
    pub fn waveform(&self) -> Option<&Rc<Vec<f32>>> {
        self.waveform.as_ref()
    }

    /// Whether the open song's waveform is still being read, which only happens where its
    /// provider draws one.
    pub fn waveform_loading(&self) -> bool {
        self.waveform_task.is_some()
    }

    /// The comments pinned along the open song's waveform, in the song's order.
    pub fn pinned(&self) -> &Rc<Vec<Comment>> {
        &self.pinned
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn lyrics_loading(&self) -> bool {
        self.lyrics_task.is_some()
    }

    /// Finds the open song's lyrics on demand. Leaving or clearing the page cancels the request.
    pub fn load_lyrics(
        &mut self,
        done: impl FnOnce(Result<music::Lyrics, LyricsState>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let sonora = Sonora::global(cx);
        if self.lyrics_loading() || !sonora.settings.read(cx).lyrics_enabled() {
            return;
        }
        let (Some(id), Some(track)) = (self.id(), self.track()) else {
            return;
        };
        let lookup = sonora.lyrics.read(cx).for_song(id, track, cx);
        self.lyrics_task = Some(cx.spawn(async move |this, cx| {
            let result = lookup.await;
            this.update(cx, |this, cx| {
                this.lyrics_task = None;
                if Sonora::global(cx).settings.read(cx).lyrics_enabled() {
                    done(result, cx);
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn cancel_lyrics(&mut self, cx: &mut Context<Self>) {
        if self.lyrics_task.take().is_some() {
            cx.notify();
        }
    }

    pub fn open(&mut self, id: &TrackId, cx: &mut Context<Self>) {
        if self.id.as_ref() == Some(id) && (self.loading || self.page.is_some()) {
            return;
        }
        self.clear();
        self.id = Some(id.clone());
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of_track(id)) else {
            Self::page_changed(cx);
            return;
        };
        if let Some(page) = catalog.peek_song(&id.to_string()) {
            self.page = Some(page);
            self.read_listening(cx);
            Self::page_changed(cx);
            return;
        }
        self.load(id.clone(), false, cx);
    }

    /// Drops the page and fetches it again from the provider, past the catalog cache, so it
    /// shows its loading state until the new one lands.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else {
            return;
        };
        self.clear();
        self.id = Some(id.clone());
        self.load(id, true, cx);
    }

    /// Fetches the song page. A `fresh` load drops the cached page first, so the provider is
    /// asked again.
    fn load(&mut self, id: TrackId, fresh: bool, cx: &mut Context<Self>) {
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of_track(&id)) else {
            Self::page_changed(cx);
            return;
        };

        self.loading = true;
        Self::page_changed(cx);
        let request = self.io.spawn({
            let id = id.clone();
            async move {
                if fresh {
                    catalog.invalidate_song(&id.to_string()).await;
                }
                catalog.song(&id.to_string()).await
            }
        });
        self.request = Some(request.abort_handle());
        self.task = Some(cx.spawn(async move |this, cx| {
            let loaded = join(request).await;
            this.update(cx, |this, cx| {
                if this.id.as_ref() != Some(&id) {
                    return;
                }
                this.loading = false;
                this.request = None;
                match crate::settled(loaded, cx) {
                    Ok(page) => {
                        this.page = Some(page);
                        this.read_listening(cx);
                    }
                    Err(reason) => this.error = Some(reason),
                }
                Self::page_changed(cx);
            })
            .ok();
        }));
    }

    /// Reads everything about the open song that stays out of its page in the catalog, since
    /// it changes with every play, like and comment.
    fn read_listening(&mut self, cx: &mut Context<Self>) {
        self.read_audience(cx);
        self.read_similar(cx);
        self.read_comments(cx);
        self.read_waveform(cx);
    }

    /// Reads who played the open song the most, who of the people the listener follows liked it,
    /// and its counts, description and label. None of it is part of the page, which the catalog
    /// keeps, since it changes with every play, like and comment.
    fn read_audience(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else {
            return;
        };
        let Some(track) = self.track().and_then(Track::provider_id).map(str::to_owned) else {
            return;
        };
        let Some(client) = self.session.read(cx).client_of(Shelf::of_track(&id)) else {
            return;
        };
        let read = self.io.spawn(async move {
            let (fans, likers, notes) = tokio::join!(
                client.fans(&track),
                client.followed_likers(&track),
                client.track_notes(&track)
            );
            anyhow::Ok((fans, likers, notes))
        });
        self.audience_task = Some(cx.spawn(async move |this, cx| {
            let Ok((fans, likers, notes)) = join(read).await else {
                return;
            };
            this.update(cx, |this, cx| {
                if this.id.as_ref() != Some(&id) {
                    return;
                }
                match fans {
                    Ok(fans) => this.fans = fans,
                    Err(error) => log::warn!("song: cannot read the song's fans: {error:#}"),
                }
                match likers {
                    Ok(likers) => this.likers = likers,
                    Err(error) => log::warn!("song: cannot read who liked the song: {error:#}"),
                }
                match notes {
                    Ok(notes) => {
                        let track = this.track().and_then(|track| track.id.clone());
                        this.tally = track.map(|track| Tally::new(notes.engagement, &track, cx));
                        this.description = notes.description;
                        this.label = notes.label;
                    }
                    Err(error) => log::warn!("song: cannot read the song's counts: {error:#}"),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Reads the start of the open song's station, which is what the page offers to play after
    /// it. The station changes from one asking to the next, so it stays out of the catalog too.
    fn read_similar(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else {
            return;
        };
        let features = self.session.read(cx).features_of(Shelf::of_track(&id));
        let Some(radio) = features.get::<dyn Radio>() else {
            return;
        };
        let marks = Sonora::global(cx)
            .settings
            .read(cx)
            .skip_ai_music()
            .then(|| features.get::<dyn AiMarks>())
            .flatten();
        let seed = id.clone();
        self.similar_task = Some(self.io.load(
            async move {
                let (mut tracks, _) = radio.track_radio(&seed.to_string(), None).await?;
                tracks.retain(|track| track.playable && track.id.as_ref() != Some(&seed));
                crate::ai_filter::drop_marked(marks, &mut tracks).await;
                tracks.truncate(SIMILAR_LIMIT);
                anyhow::Ok(tracks)
            },
            move |this: &mut Self, loaded, cx| {
                if this.id.as_ref() != Some(&id) {
                    return;
                }
                this.similar_task = None;
                match loaded {
                    Ok(tracks) => this.similar = Rc::new(tracks),
                    Err(error) => log::warn!("song: cannot read songs like the song: {error:#}"),
                }
                cx.notify();
            },
            cx,
        ));
    }

    /// Reads the first of the open song's comments, which the page shows ahead of the panel
    /// that lists them all.
    fn read_comments(&mut self, cx: &mut Context<Self>) {
        let (Some(id), Some(track)) = (self.id.clone(), self.track().cloned()) else {
            return;
        };
        let features = self.session.read(cx).features_of(Shelf::of_track(&id));
        let Some(comments) = features.get::<dyn Comments>() else {
            return;
        };
        self.comments_task = Some(self.io.load(
            async move {
                let mut pages = comments.comments(&track).await?;
                // replies fill a page too, so the comments to show may start on a later one
                let mut shown = Vec::new();
                for _ in 0..COMMENT_PAGES {
                    let page = match pages.recv().await.transpose() {
                        Ok(Some(page)) => page,
                        Ok(None) => break,
                        // a later page that fails leaves what the earlier ones gave
                        Err(error) if !shown.is_empty() => {
                            log::warn!("song: cannot read more of the song's comments: {error:#}");
                            break;
                        }
                        Err(error) => return Err(error),
                    };
                    shown.extend(page.items.into_iter().filter(|it| it.parent.is_none()));
                    if shown.len() >= COMMENTS_SHOWN {
                        break;
                    }
                }
                anyhow::Ok(shown)
            },
            move |this: &mut Self, loaded, cx| {
                if this.id.as_ref() != Some(&id) {
                    return;
                }
                this.comments_task = None;
                match loaded {
                    Ok(comments) => {
                        this.comments = comments
                            .into_iter()
                            .filter(|comment| comment.parent.is_none())
                            .take(COMMENTS_SHOWN)
                            .collect();
                    }
                    Err(error) => log::warn!("song: cannot read the song's comments: {error:#}"),
                }
                cx.notify();
            },
            cx,
        ));
    }

    /// Reads how loud the open song is along its length, where its provider draws a waveform,
    /// and the comments it pins along that.
    fn read_waveform(&mut self, cx: &mut Context<Self>) {
        let (Some(id), Some(track)) = (self.id.clone(), self.track().cloned()) else {
            return;
        };
        let features = self.session.read(cx).features_of(Shelf::of_track(&id));
        let (Some(waveforms), Some(listed)) = (features.get::<dyn Waveforms>(), id.provider())
        else {
            return;
        };
        let listed = listed.to_owned();
        let comments = features.get::<dyn Comments>();
        self.waveform_task = Some(self.io.load(
            async move {
                let pinned = async {
                    match comments {
                        Some(comments) => comments.timed_comments(&track).await,
                        None => Ok(None),
                    }
                };
                let (levels, pinned) = tokio::join!(waveforms.waveform(&listed), pinned);
                anyhow::Ok((levels?, pinned))
            },
            move |this: &mut Self, loaded, cx| {
                if this.id.as_ref() != Some(&id) {
                    return;
                }
                this.waveform_task = None;
                match loaded {
                    Ok((levels, pinned)) => {
                        this.waveform = levels.map(Rc::new);
                        match pinned {
                            Ok(pinned) => {
                                let mut pinned = pinned.unwrap_or_default();
                                pinned.retain(|comment| comment.at.is_some());
                                pinned.sort_by_key(|comment| comment.at);
                                this.pinned = Rc::new(pinned);
                            }
                            Err(error) => {
                                log::warn!("song: cannot read the waveform's comments: {error:#}")
                            }
                        }
                    }
                    Err(error) => log::warn!("song: cannot read the song's waveform: {error:#}"),
                }
                cx.notify();
            },
            cx,
        ));
    }

    fn page_changed(cx: &mut Context<Self>) {
        cx.emit(SongPageChanged);
        cx.notify();
    }

    fn clear(&mut self) {
        self.task = None;
        self.lyrics_task = None;
        if let Some(request) = self.request.take() {
            request.abort();
        }
        self.id = None;
        self.page = None;
        self.loading = false;
        self.error = None;
        self.fans = None;
        self.likers.clear();
        self.tally = None;
        self.description = None;
        self.label = None;
        self.audience_task = None;
        self.similar = Rc::default();
        self.similar_task = None;
        self.comments.clear();
        self.comments_task = None;
        self.waveform = None;
        self.pinned = Rc::default();
        self.waveform_task = None;
    }
}

fn empty_portraits() -> &'static HashMap<String, String> {
    static EMPTY: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(HashMap::new)
}

#[cfg(test)]
mod tests {
    use super::LyricsPermits;

    const ALLOWED: LyricsPermits = LyricsPermits {
        on: true,
        offline: false,
        local_files: true,
    };

    #[test]
    fn turning_lyrics_off_or_going_offline_revokes_the_lookup_of_any_song() {
        for local in [false, true] {
            let off = LyricsPermits {
                on: false,
                ..ALLOWED
            };
            let offline = LyricsPermits {
                offline: true,
                ..ALLOWED
            };
            assert!(ALLOWED.revoked_by(off, local));
            assert!(ALLOWED.revoked_by(offline, local));
        }
    }

    #[test]
    fn losing_the_local_files_permission_revokes_only_the_lookup_of_a_local_file() {
        let denied = LyricsPermits {
            local_files: false,
            ..ALLOWED
        };

        assert!(ALLOWED.revoked_by(denied, true));
        assert!(!ALLOWED.revoked_by(denied, false));
    }

    #[test]
    fn each_change_is_judged_against_the_last_one_seen() {
        let off = LyricsPermits {
            on: false,
            ..ALLOWED
        };
        let mut seen = ALLOWED;

        assert!(seen.change(off, false));
        // the same settings arriving again, as any other setting changes, cancel nothing
        assert!(!seen.change(off, false));
        assert!(!seen.change(ALLOWED, false));
        assert!(seen.change(off, false));
    }

    #[test]
    fn a_change_that_grants_or_keeps_permissions_revokes_nothing() {
        let off = LyricsPermits {
            on: false,
            offline: true,
            local_files: false,
        };

        assert!(!ALLOWED.revoked_by(ALLOWED, true));
        assert!(!off.revoked_by(ALLOWED, true));
        assert!(!off.revoked_by(off, true));
    }
}
