//! Sonora Sessions: the protocol of the session server, the link to it and the work of finding a
//! song shared from another service on the listener's own. No UI toolkit underneath.

pub mod clock;
pub mod link;
pub mod matches;
pub mod room;
pub mod server;
pub mod wire;
