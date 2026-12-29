use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use archive::stations::{
    Keeper, Listed, blocking, cover_key, covers, forget, keep_cover, open, order, read, save,
    save_all, save_order,
};
use gpui::{App, AppContext as _, Context, Entity, Task};
use music::features::RadioStations as ServerStations;
use music::{RadioStation, StationDraft, Track, TrackId};
use rusqlite::Connection;
use storage::Database;

use crate::{Io, Outcome, Session, SessionEvent, Shelf, Sonora, Toast, Toasts, join, settled};

/// The internet radio stations the listener can tune in to: the ones Sonora keeps, which play
/// with any provider, followed by the ones the signed-in server keeps. A new station goes to
/// the server when the provider keeps stations and to Sonora otherwise.
///
/// A server keeps no logo, so the logo of a server's station is kept here, beside its id. The
/// order the listener drags the stations into is kept here too, for both kinds.
pub struct RadioStations {
    own: Vec<RadioStation>,
    server: Vec<RadioStation>,
    /// Where the listener placed each station, by `order_key`. A station never moved goes after
    /// the ones that were, in the order it was added.
    order: HashMap<String, i64>,
    /// The account the server's stations belong to, which keeps their places apart from another
    /// account's.
    scope: Option<String>,
    listed: Rc<Vec<Listed>>,
    /// The listed stations as tracks, in the same order, for a table of them and the queue.
    tracks: Vec<Track>,
    /// Whether the stations Sonora keeps have been read, so the page knows an empty list is
    /// really empty.
    read: bool,
    loading: bool,
    error: Option<String>,
    session: Entity<Session>,
    database: Database,
    io: Io,
    task: Option<Task<()>>,
    server_task: Option<Task<()>>,
    /// The last write to the database, which the next one waits for, so changes land in the
    /// order they were made and a quick edit never outlives the delete after it.
    writing: Option<Task<()>>,
}

impl RadioStations {
    pub fn new(
        session: Entity<Session>,
        database: Database,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn | SessionEvent::Reconnected => this.fetch_server(cx),
            SessionEvent::SignedOut => {
                this.server_task = None;
                this.server.clear();
                this.loading = false;
                this.error = None;
                this.scope = None;
                this.relist(cx);
            }
            SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();

        let mut stations = Self {
            own: Vec::new(),
            server: Vec::new(),
            order: HashMap::new(),
            scope: None,
            listed: Rc::new(Vec::new()),
            tracks: Vec::new(),
            read: false,
            loading: false,
            error: None,
            session,
            database,
            io,
            task: None,
            server_task: None,
            writing: None,
        };
        stations.read_own(cx);
        stations
    }

    /// Every station, Sonora's own first.
    pub fn stations(&self) -> Rc<Vec<Listed>> {
        self.listed.clone()
    }

    /// Every station as a track, in the order `stations` lists them.
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// The station a track of `tracks` plays, if it is still listed.
    pub fn of(&self, track: &Track) -> Option<&Listed> {
        let index = self.tracks.iter().position(|held| held.id == track.id)?;
        self.listed.get(index)
    }

    /// Whether there is any station to show, which is what puts Radio in the sidebar.
    pub fn any(&self) -> bool {
        !self.listed.is_empty()
    }

    pub fn is_loading(&self) -> bool {
        !self.read || self.loading
    }

    /// Why the server's stations could not be read, when they could not.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Reads the server's stations again, and Sonora's own with them.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.read_own(cx);
        self.fetch_server(cx);
    }

    /// Moves the station at `from` so it lands at `to`, counted after the move, and keeps the
    /// order every station now stands in.
    pub fn move_station(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let mut listed = (*self.listed).clone();
        if from >= listed.len() || to >= listed.len() || from == to {
            return;
        }
        let moved = listed.remove(from);
        listed.insert(to, moved);
        let order: Vec<(String, i64)> = listed
            .iter()
            .enumerate()
            .map(|(position, listed)| (self.order_key(listed), position as i64))
            .collect();
        self.order.extend(order.iter().cloned());
        self.relist(cx);
        self.write(cx, move |connection| save_order(connection, &order));
    }

    /// Adds a station where new ones go: to the server of the account in use when it keeps
    /// stations, and to Sonora otherwise.
    pub fn add(&mut self, draft: StationDraft, cx: &mut Context<Self>) {
        self.add_all(vec![draft], cx);
    }

    /// Replaces what the listener can change of `listed`, where it is kept.
    pub fn edit(&mut self, listed: &Listed, draft: StationDraft, cx: &mut Context<Self>) {
        let mut now = listed.station.clone();
        now.name = draft.name.clone();
        now.address = draft.address.clone();
        now.homepage = draft.homepage.clone();
        now.cover = draft.cover.clone();
        match listed.keeper {
            Keeper::Sonora => {
                repin(&listed.station.track(), Some(&now.track()), cx);
                let station = RadioStation {
                    id: listed.station.id.clone(),
                    name: draft.name,
                    address: draft.address,
                    homepage: draft.homepage,
                    cover: draft.cover,
                    server_cover: None,
                };
                if let Some(kept) = self.own.iter_mut().find(|kept| kept.id == station.id) {
                    *kept = station.clone();
                }
                self.relist(cx);
                self.write(cx, move |connection| save(connection, &station));
            }
            Keeper::Server => {
                let Some((client, scope)) = self.server_client(cx) else {
                    return;
                };
                let (was, now) = (listed.station.track(), now.track());
                let id = listed.station.id.clone();
                if let Some(kept) = self.server.iter_mut().find(|kept| kept.id == id) {
                    kept.name = draft.name.clone();
                    kept.address = draft.address.clone();
                    kept.homepage = draft.homepage.clone();
                    kept.cover = draft.cover.clone();
                }
                self.relist(cx);
                let io = self.io.clone();
                let database = self.database.clone();
                cx.spawn(async move |this, cx| {
                    let changed = join(io.spawn(async move {
                        client.edit_radio_station(&id, &draft).await?;
                        let key = cover_key(&scope, &id);
                        blocking(move || {
                            keep_cover(&open(&database)?, &key, draft.cover.as_deref())
                        })
                        .await
                    }))
                    .await;
                    this.update(cx, |this, cx| {
                        // the pin follows only an edit the server kept
                        if changed.is_ok() {
                            repin(&was, Some(&now), cx);
                        }
                        this.changed(changed, "toast-station-not-saved", cx);
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// Removes `listed` from wherever it is kept.
    pub fn remove(&mut self, listed: &Listed, cx: &mut Context<Self>) {
        match listed.keeper {
            Keeper::Sonora => {
                repin(&listed.station.track(), None, cx);
                let id = listed.station.id.clone();
                self.own.retain(|kept| kept.id != id);
                self.relist(cx);
                self.write(cx, move |connection| forget(connection, &id));
            }
            Keeper::Server => {
                let Some((client, scope)) = self.server_client(cx) else {
                    return;
                };
                let was = listed.station.track();
                let id = listed.station.id.clone();
                self.server.retain(|kept| kept.id != id);
                self.relist(cx);
                let io = self.io.clone();
                let database = self.database.clone();
                cx.spawn(async move |this, cx| {
                    let removed = join(io.spawn(async move {
                        client.remove_radio_station(&id).await?;
                        let key = cover_key(&scope, &id);
                        blocking(move || keep_cover(&open(&database)?, &key, None)).await
                    }))
                    .await;
                    this.update(cx, |this, cx| {
                        if removed.is_ok() {
                            repin(&was, None, cx);
                        }
                        this.changed(removed, "toast-station-not-removed", cx);
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// Adds every station of an `.m3u` or `.pls` file, where new stations go.
    pub fn import(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let read = cx.background_spawn(async move {
            std::fs::read(&path)
                .map(|bytes| music::stations::read_list(&String::from_utf8_lossy(&bytes)))
                .with_context(|| format!("cannot read {}", path.display()))
        });
        cx.spawn(async move |this, cx| {
            let drafts = read.await;
            this.update(cx, |this, cx| match drafts {
                Ok(drafts) if drafts.is_empty() => {
                    Toasts::show(Outcome::Failed, "toast-stations-none-found", cx);
                }
                Ok(drafts) => {
                    Toasts::post(
                        Toast::new(Outcome::Done, "toast-stations-imported").count(drafts.len()),
                        cx,
                    );
                    this.add_all(drafts, cx);
                }
                Err(error) => {
                    log::warn!("radio: {error:#}");
                    Toasts::post(
                        Toast::new(Outcome::Failed, "toast-stations-not-imported")
                            .detail(format!("{error:#}")),
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    /// Writes every station to `path`, as a `.pls` file when its name ends so and an `.m3u` else.
    pub fn export(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let stations: Vec<RadioStation> = self
            .listed
            .iter()
            .map(|listed| listed.station.clone())
            .collect();
        // a name ending in .pls asks for that format, anything else gets an .m3u
        let pls = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pls"));
        let written = cx.background_spawn(async move {
            let list = match pls {
                true => music::stations::write_pls(&stations),
                false => music::stations::write_list(&stations),
            };
            std::fs::write(&path, list).with_context(|| format!("cannot write {}", path.display()))
        });
        cx.spawn(async move |_, cx| {
            let outcome = written.await;
            cx.update(|cx| match outcome {
                Ok(()) => Toasts::show(Outcome::Done, "toast-stations-exported", cx),
                Err(error) => {
                    log::warn!("radio: {error:#}");
                    Toasts::post(
                        Toast::new(Outcome::Failed, "toast-stations-not-exported")
                            .detail(format!("{error:#}")),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    /// Adds `drafts` to the server when it keeps stations, else to Sonora's own. A server says
    /// nothing of the id it gave a new station, so its logo is matched up once the list is read
    /// back, by its address.
    fn add_all(&mut self, drafts: Vec<StationDraft>, cx: &mut Context<Self>) {
        match self.server_client(cx) {
            None => {
                let added: Vec<RadioStation> = drafts
                    .into_iter()
                    .map(|draft| RadioStation {
                        id: format!("{:016x}", fastrand::u64(..)),
                        name: draft.name,
                        address: draft.address,
                        homepage: draft.homepage,
                        cover: draft.cover,
                        server_cover: None,
                    })
                    .collect();
                self.own.extend(added.iter().cloned());
                self.relist(cx);
                self.write(cx, move |connection| save_all(connection, &added));
            }
            Some((client, scope)) => {
                let known: Vec<String> = self.server.iter().map(|kept| kept.id.clone()).collect();
                let io = self.io.clone();
                let database = self.database.clone();
                cx.spawn(async move |this, cx| {
                    let added = join(io.spawn(async move {
                        for draft in &drafts {
                            client.add_radio_station(draft).await?;
                        }
                        let listed = client.radio_stations().await?;
                        let covers: Vec<(String, String)> = listed
                            .iter()
                            .filter(|kept| !known.contains(&kept.id))
                            .filter_map(|station| {
                                let cover = drafts
                                    .iter()
                                    .find(|draft| draft.address == station.address)?
                                    .cover
                                    .clone()?;
                                Some((cover_key(&scope, &station.id), cover))
                            })
                            .collect();
                        if covers.is_empty() {
                            return anyhow::Ok(());
                        }
                        blocking(move || {
                            let connection = open(&database)?;
                            let transaction = connection.unchecked_transaction()?;
                            for (key, cover) in &covers {
                                keep_cover(&transaction, key, Some(cover))?;
                            }
                            transaction
                                .commit()
                                .context("cannot keep the station logos")
                        })
                        .await
                    }))
                    .await;
                    this.update(cx, |this, cx| {
                        this.changed(added, "toast-station-not-saved", cx);
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// Reports a change the server refused, and reads its stations back either way, so the
    /// page shows what the server really holds.
    fn changed(&mut self, outcome: Result<()>, key: &'static str, cx: &mut Context<Self>) {
        if let Err(error) = outcome {
            log::warn!("radio: {error:#}");
            Toasts::post(
                Toast::new(Outcome::Failed, key).detail(format!("{error:#}")),
                cx,
            );
        }
        self.fetch_server(cx);
    }

    /// The client of the account in use and the scope its logos are kept under, when that
    /// account keeps stations on its server.
    fn server_client(&self, cx: &App) -> Option<(Arc<dyn ServerStations>, String)> {
        let session = self.session.read(cx);
        let stations = session
            .features_of(Shelf::Streaming)
            .get::<dyn ServerStations>()?;
        let scope = session.provider_slug()?.to_owned();
        session.client()?;
        Some((stations, scope))
    }

    fn read_own(&mut self, cx: &mut Context<Self>) {
        let database = self.database.clone();
        let read = cx.background_spawn(async move { Ok((read(&database)?, order(&database)?)) });
        self.task = Some(cx.spawn(async move |this, cx| {
            let read: Result<_> = read.await;
            this.update(cx, |this, cx| {
                this.read = true;
                match read {
                    Ok((own, order)) => {
                        this.own = own;
                        this.order = order;
                    }
                    Err(error) => log::warn!("radio: cannot read the stations: {error:#}"),
                }
                this.relist(cx);
            })
            .ok();
        }));
    }

    fn fetch_server(&mut self, cx: &mut Context<Self>) {
        let Some((client, scope)) = self.server_client(cx) else {
            self.scope = None;
            self.server_task = None;
            self.loading = false;
            self.error = None;
            self.server.clear();
            self.relist(cx);
            return;
        };
        self.scope = Some(scope.clone());
        self.loading = true;
        self.error = None;
        cx.notify();
        let io = self.io.clone();
        let database = self.database.clone();
        self.server_task = Some(cx.spawn(async move |this, cx| {
            let loaded = join(io.spawn(async move { client.radio_stations().await })).await;
            let covers = cx
                .background_spawn(async move { covers(&database, &scope) })
                .await
                .inspect_err(|error| log::warn!("radio: cannot read the station logos: {error:#}"))
                .unwrap_or_default();
            this.update(cx, |this, cx| {
                this.loading = false;
                match settled(loaded, cx) {
                    Ok(mut stations) => {
                        for station in &mut stations {
                            station.cover = covers.get(&station.id).cloned();
                        }
                        this.server = stations;
                    }
                    Err(reason) => this.error = Some(reason),
                }
                this.relist(cx);
            })
            .ok();
        }));
    }

    fn relist(&mut self, cx: &mut Context<Self>) {
        let own = self.own.iter().map(|station| Listed {
            station: station.clone(),
            keeper: Keeper::Sonora,
        });
        let server = self.server.iter().map(|station| Listed {
            station: station.clone(),
            keeper: Keeper::Server,
        });
        let mut listed: Vec<Listed> = own.chain(server).collect();
        listed.sort_by_key(|listed| {
            self.order
                .get(&self.order_key(listed))
                .copied()
                .unwrap_or(i64::MAX)
        });
        self.listed = Rc::new(listed);
        self.tracks = self
            .listed
            .iter()
            .map(|listed| listed.station.track())
            .collect();
        cx.notify();
    }

    /// What a station's place is kept under: Sonora's own by id, a server's by its account too.
    fn order_key(&self, listed: &Listed) -> String {
        match (listed.keeper, &self.scope) {
            (Keeper::Sonora, _) => format!("sonora:{}", listed.station.id),
            (Keeper::Server, Some(scope)) => cover_key(scope, &listed.station.id),
            (Keeper::Server, None) => format!("server:{}", listed.station.id),
        }
    }

    /// Runs `change` against the database off the main thread. A failure is logged and toasted,
    /// and the list keeps what the listener did until the next launch.
    fn write(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&Connection) -> Result<()> + Send + 'static,
    ) {
        let database = self.database.clone();
        let before = self.writing.take();
        self.writing = Some(cx.spawn(async move |_, cx| {
            if let Some(before) = before {
                before.await;
            }
            let written = cx
                .background_spawn(async move { change(&open(&database)?) })
                .await;
            if let Err(error) = written {
                log::warn!("radio: cannot save the stations: {error:#}");
                cx.update(|cx| Toasts::show(Outcome::Failed, "toast-station-not-saved", cx));
            }
        }));
    }
}

/// Carries a pin of the station `was` over to what it is `now`, or takes it down once it is gone.
fn repin(was: &Track, now: Option<&Track>, cx: &mut App) {
    let Some(id) = was.id.as_ref().map(TrackId::to_string) else {
        return;
    };
    let pins = Sonora::global(cx).pins.clone();
    pins.update(cx, |pins, cx| pins.restation(&id, now, cx));
}
