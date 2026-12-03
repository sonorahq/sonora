use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use gpui::{App, AppContext as _, Context, Entity, Task};
use music::{MusicApi, RadioStation, StationDraft, Track, TrackId};
use rusqlite::{Connection, params};
use storage::Database;

use crate::{Io, Outcome, Session, SessionEvent, Sonora, Toast, Toasts, join, settled};

/// The logos kept under one account's keys, found by a range over the primary key.
const SCOPED_COVERS: &str =
    "SELECT station, cover FROM radio_station_covers WHERE station >= ?1 AND station < ?2";

/// Who keeps a station: Sonora itself, in its own database, or the server of the account in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keeper {
    Sonora,
    Server,
}

/// A station as the Radio page lists it, with who keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub station: RadioStation,
    pub keeper: Keeper,
}

impl Listed {
    /// An id that tells this station apart from every other listed one, across both keepers.
    pub fn key(&self) -> String {
        let keeper = match self.keeper {
            Keeper::Sonora => "own",
            Keeper::Server => "server",
        };
        format!("{keeper}-{}", self.station.id)
    }
}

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
    fn server_client(&self, cx: &App) -> Option<(Arc<dyn MusicApi>, String)> {
        let session = self.session.read(cx);
        if !session.capabilities().radio_stations {
            return None;
        }
        let scope = session.provider_slug()?.to_owned();
        Some((session.client()?, scope))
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

fn open(database: &Database) -> Result<Connection> {
    database.open()
}

fn read(database: &Database) -> Result<Vec<RadioStation>> {
    let connection = open(database)?;
    let mut statement = connection.prepare(
        "SELECT id, name, address, homepage, cover FROM radio_stations ORDER BY added_at, rowid",
    )?;
    let stations = statement
        .query_map([], |row| {
            Ok(RadioStation {
                id: row.get(0)?,
                name: row.get(1)?,
                address: row.get(2)?,
                homepage: row.get(3)?,
                cover: row.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(stations)
}

/// Where the listener placed each station, by the key `RadioStations::order_key` gives it.
fn order(database: &Database) -> Result<HashMap<String, i64>> {
    let connection = open(database)?;
    let mut statement = connection.prepare("SELECT station, position FROM radio_station_order")?;
    let order = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    Ok(order)
}

/// Keeps the place of every station in `order`, in one transaction.
fn save_order(connection: &Connection, order: &[(String, i64)]) -> Result<()> {
    let transaction = connection.unchecked_transaction()?;
    for (station, position) in order {
        transaction.execute(
            "INSERT INTO radio_station_order (station, position) VALUES (?1, ?2)
             ON CONFLICT (station) DO UPDATE SET position = excluded.position",
            params![station, position],
        )?;
    }
    transaction
        .commit()
        .context("cannot keep the order of the radio stations")
}

/// Writes every station of `stations` in one transaction, so an import lands whole or not at all.
fn save_all(connection: &Connection, stations: &[RadioStation]) -> Result<()> {
    let transaction = connection.unchecked_transaction()?;
    for station in stations {
        save(&transaction, station)?;
    }
    transaction
        .commit()
        .context("cannot save the radio stations")
}

/// Writes `station`, keeping the time it was first added.
fn save(connection: &Connection, station: &RadioStation) -> Result<()> {
    connection
        .execute(
            "INSERT INTO radio_stations (id, name, address, homepage, cover, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (id) DO UPDATE SET
                name = excluded.name,
                address = excluded.address,
                homepage = excluded.homepage,
                cover = excluded.cover",
            params![
                station.id,
                station.name,
                station.address,
                station.homepage,
                station.cover,
                now()
            ],
        )
        .context("cannot save the radio station")?;
    Ok(())
}

fn forget(connection: &Connection, id: &str) -> Result<()> {
    connection
        .execute("DELETE FROM radio_stations WHERE id = ?1", params![id])
        .context("cannot remove the radio station")?;
    Ok(())
}

/// Keeps the logo of a server's station, or forgets it for `None`.
fn keep_cover(connection: &Connection, key: &str, cover: Option<&str>) -> Result<()> {
    match cover {
        Some(cover) => connection.execute(
            "INSERT INTO radio_station_covers (station, cover) VALUES (?1, ?2)
             ON CONFLICT (station) DO UPDATE SET cover = excluded.cover",
            params![key, cover],
        ),
        None => connection.execute(
            "DELETE FROM radio_station_covers WHERE station = ?1",
            params![key],
        ),
    }
    .context("cannot keep the station logo")?;
    Ok(())
}

/// The logos kept for the stations of the account `scope`, by station id.
fn covers(database: &Database, scope: &str) -> Result<HashMap<String, String>> {
    let connection = open(database)?;
    let prefix = cover_key(scope, "");
    // every key of the scope sorts from `scope:` up to just before `scope;`
    let past = format!("{scope};");
    let mut statement = connection.prepare(SCOPED_COVERS)?;
    let covers = statement
        .query_map(params![prefix, past], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .filter_map(|row| {
            let (station, cover) = row.ok()?;
            Some((station.strip_prefix(&prefix)?.to_owned(), cover))
        })
        .collect();
    Ok(covers)
}

/// Runs a database call off the async workers.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .context("the radio station task failed")?
}

/// The time in seconds since the Unix epoch, which orders stations by when they were added.
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

/// What the logo of the server's station `id` is kept under, for the account `scope`.
fn cover_key(scope: &str, id: &str) -> String {
    format!("{scope}:{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn station(id: &str, name: &str) -> RadioStation {
        RadioStation {
            id: id.to_owned(),
            name: name.to_owned(),
            address: format!("https://radio.example/{id}"),
            homepage: None,
            cover: None,
        }
    }

    #[test]
    fn an_import_is_saved_whole_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::at(dir.path().join("state.sqlite"));
        let connection = open(&database).unwrap();
        save_all(&connection, &[station("a", "One"), station("b", "Two")]).unwrap();
        assert_eq!(read(&database).unwrap().len(), 2);

        connection
            .execute_batch(
                "CREATE TRIGGER refuse BEFORE INSERT ON radio_stations WHEN NEW.name = 'Bad'
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )
            .unwrap();
        let failed = save_all(&connection, &[station("c", "Three"), station("d", "Bad")]);
        assert!(failed.is_err());
        let ids: Vec<String> = read(&database)
            .unwrap()
            .into_iter()
            .map(|station| station.id)
            .collect();
        assert_eq!(ids, ["a", "b"]);
    }

    #[test]
    fn an_accounts_logos_are_found_through_the_key_index() {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::at(dir.path().join("state.sqlite"));
        let connection = open(&database).unwrap();
        for (key, cover) in [
            ("navidrome:1", "one.png"),
            ("navidrome:2", "two.png"),
            ("navidrome2:3", "other.png"),
            ("navidrom:4", "near.png"),
        ] {
            keep_cover(&connection, key, Some(cover)).unwrap();
        }

        let found = covers(&database, "navidrome").unwrap();
        assert_eq!(
            found,
            HashMap::from([
                ("1".to_owned(), "one.png".to_owned()),
                ("2".to_owned(), "two.png".to_owned()),
            ])
        );

        let plan: Vec<String> = connection
            .prepare(&format!("EXPLAIN QUERY PLAN {SCOPED_COVERS}"))
            .unwrap()
            .query_map(params!["navidrome:", "navidrome;"], |row| row.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let plan = plan.join("\n");
        assert!(
            plan.contains("SEARCH radio_station_covers USING INDEX"),
            "{plan}"
        );
    }
}
