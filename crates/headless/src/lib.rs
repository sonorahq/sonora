//! GPUI-free building blocks for embedding Sonora's providers and playback.
//!
//! The desktop app keeps its orchestration in `state` because every entity there redraws windows,
//! saves settings and posts toasts. A terminal UI, an Android host or a daemon needs the same
//! provider contracts without that toolkit. This crate holds the small pieces of that boundary:
//! `Session` chooses and signs in a provider, and `Engine` owns the player and event stream a
//! signed-in provider hands over.
//!
//! The crate names no concrete provider on purpose. The host binary chooses them and passes them
//! in as `Arc<dyn MusicProvider>`, exactly as the desktop's `main` does.

mod player;
mod session;

pub use logic;
pub use music;

pub use player::{Engine, POSITION_INTERVAL, flat_config};
pub use session::{ProviderInfo, Session};
