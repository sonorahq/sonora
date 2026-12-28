//! What Sonora decides about listening, with no UI toolkit underneath.
//!
//! The desktop app wraps these types in GPUI entities, and the phone apps call them through their
//! native libraries, so all of them follow the same rules. Nothing here draws, spawns or notifies.

pub mod ai;
pub mod comments;
pub mod connect;
pub mod credits;
pub mod description;
pub mod discography;
pub mod downloads;
pub mod heard;
pub mod history;
pub mod home;
pub mod library;
pub mod links;
pub mod live;
pub mod lyrics;
pub mod matching;
pub mod origin;
pub mod outline;
pub mod overload;
pub mod pages;
pub mod playback;
pub mod potoken;
pub mod profile;
pub mod queue;
pub mod releases;
pub mod search;
pub mod sections;
pub mod session;
pub mod signal;
pub mod smart;
pub mod song;
pub mod station;
pub mod tables;
pub mod tally;
pub mod text;
pub mod waveform;
