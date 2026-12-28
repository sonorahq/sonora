//! What Sonora keeps of the music it read and played, with no UI toolkit underneath: catalog pages,
//! library snapshots, lyrics sheets, the listening history, downloads, radio stations,
//! equalizer profiles, mosaic covers and the listens a scrobbling service has not taken yet.
//!
//! Calls that reach the disk block on sqlite, so an app runs them off its main thread.

pub mod backlog;
pub mod catalog;
pub mod downloads;
pub mod editors;
pub mod equalizer;
pub mod files;
pub mod genres;
pub mod history;
pub mod mosaic;
pub mod playlist_pages;
pub mod releases;
pub mod sheets;
pub mod snapshot;
pub mod stations;
