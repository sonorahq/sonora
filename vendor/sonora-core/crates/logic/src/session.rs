//! Why a sign-in failed and how long to wait before the next try.

use std::time::Duration;

use anyhow::Error;
use music::{SignInFailure, SignInProblem};

/// How often a session is asked whether it is still alive.
pub const HEARTBEAT: Duration = Duration::from_secs(30);

/// How long to wait before each try to sign a lost session in again. The last one repeats.
pub const BACKOFF: [Duration; 5] = [
    Duration::ZERO,
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(60),
    Duration::from_secs(300),
];

/// Why a sign-in failed, as a listener is told and as a log keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub problem: Option<SignInProblem>,
    pub summary: String,
    pub detail: Option<String>,
}

impl Failure {
    pub fn new(error: &Error) -> Self {
        let reason = format!("{error:#}");
        let problem = error
            .downcast_ref::<SignInFailure>()
            .map(|failure| failure.0)
            .or_else(|| music::trouble::offline(&reason).then_some(SignInProblem::Network));
        let detail = error
            .chain()
            .skip(1)
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        Self {
            problem,
            summary: error.to_string(),
            detail: (!detail.is_empty()).then(|| detail.join(": ")),
        }
    }

    /// Whether the sign-in failed because there was no network, rather than because the account
    /// was refused. A provider that was only unreachable is still the user's.
    pub fn offline(&self) -> bool {
        self.problem == Some(SignInProblem::Network)
    }
}

/// The failure a session kept offline on purpose reports, which reads as a lost network.
pub fn offline_mode() -> Failure {
    Failure {
        problem: Some(SignInProblem::Network),
        summary: "offline mode is on".to_owned(),
        detail: None,
    }
}

/// How long to wait before each check of whether the network is back. The last one repeats
/// for as long as the network stays gone.
pub const PROBE: [Duration; 4] = [
    Duration::from_secs(3),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(30),
];

/// How long a check may take before it counts as a failure.
pub const PATIENCE: Duration = Duration::from_secs(4);
