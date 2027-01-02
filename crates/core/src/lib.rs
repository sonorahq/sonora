//! What Sonora decides about listening, with no UI toolkit underneath and no window in front of
//! it: the play order, the playback authority and the library the headless web server plays from.
//!
//! The desktop app keeps its own GPUI entities and talks to the same [`logic`] rules; this crate
//! is the shared side a browser, a phone or a second process drives over JSON.

pub mod queue;
pub mod session;

pub use queue::{Entry, Intent, IntentError, Origin, Position, Snapshot, Whence};
pub use session::{GRACE, Session};
