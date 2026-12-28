//! The internet radio stations Sonora keeps itself, the logos it keeps for a server's stations and
//! the order the listener put them in. Every call blocks on sqlite, so a caller runs it through
//! [`blocking`].

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use music::RadioStation;
use rusqlite::{Connection, params};
use storage::Database;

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

/// The logos kept under one account's keys, found by a range over the primary key.
const SCOPED_COVERS: &str =
    "SELECT station, cover FROM radio_station_covers WHERE station >= ?1 AND station < ?2";

pub fn open(database: &Database) -> Result<Connection> {
    database.open()
}

/// The stations Sonora keeps, in the order they were added.
pub fn read(database: &Database) -> Result<Vec<RadioStation>> {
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
                server_cover: None,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(stations)
}

/// Where the listener placed each station, by the key `RadioStations::order_key` gives it.
pub fn order(database: &Database) -> Result<HashMap<String, i64>> {
    let connection = open(database)?;
    let mut statement = connection.prepare("SELECT station, position FROM radio_station_order")?;
    let order = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    Ok(order)
}

/// Keeps the place of every station in `order`, in one transaction.
pub fn save_order(connection: &Connection, order: &[(String, i64)]) -> Result<()> {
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
pub fn save_all(connection: &Connection, stations: &[RadioStation]) -> Result<()> {
    let transaction = connection.unchecked_transaction()?;
    for station in stations {
        save(&transaction, station)?;
    }
    transaction
        .commit()
        .context("cannot save the radio stations")
}

/// Writes `station`, keeping the time it was first added.
pub fn save(connection: &Connection, station: &RadioStation) -> Result<()> {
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

/// Removes one of the stations Sonora keeps.
pub fn forget(connection: &Connection, id: &str) -> Result<()> {
    connection
        .execute("DELETE FROM radio_stations WHERE id = ?1", params![id])
        .context("cannot remove the radio station")?;
    Ok(())
}

/// Keeps the logo of a server's station, or forgets it for `None`.
pub fn keep_cover(connection: &Connection, key: &str, cover: Option<&str>) -> Result<()> {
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
pub fn covers(database: &Database, scope: &str) -> Result<HashMap<String, String>> {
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
pub async fn blocking<T: Send + 'static>(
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
pub fn cover_key(scope: &str, id: &str) -> String {
    format!("{scope}:{id}")
}
