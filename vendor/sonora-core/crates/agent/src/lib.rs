//! How Sonora introduces itself to the services it talks to: the version of the app that runs and
//! the user agents made of it.

use std::sync::{LazyLock, OnceLock};

const HOME: &str = "https://github.com/sonorahq/sonora";

static APP: OnceLock<&'static str> = OnceLock::new();
static NAMED: LazyLock<String> = LazyLock::new(|| format!("sonora/{} ({HOME})", version()));
static REACHABLE: LazyLock<String> =
    LazyLock::new(|| format!("sonora/{} ({HOME}; team@sonorahq.org)", version()));

/// Tells every service the version of the app that runs, which an app with releases of its own
/// does before anything else. Only the first call counts.
pub fn introduce(version: &'static str) {
    APP.set(version).ok();
}

/// The version the app introduced itself with, or that of these crates when it did not.
pub fn version() -> &'static str {
    APP.get().copied().unwrap_or(env!("CARGO_PKG_VERSION"))
}

/// The user agent for a service that wants to know who asks.
pub fn named() -> &'static str {
    &NAMED
}

/// The user agent for a service whose terms ask for a contact as well.
pub fn reachable() -> &'static str {
    &REACHABLE
}
