//! Keeps a panic in one piece of work from ending everything around it. The hook the core sets at
//! its start has logged the panic by the time these answer.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use anyhow::{Result, anyhow};
use futures::FutureExt as _;

/// How long a task that broke off waits before it starts over.
const PAUSE: Duration = Duration::from_secs(5);

/// Runs `work` and answers nothing when it panicked. What it was changing may be half changed.
pub(crate) fn attempt<T>(work: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).ok()
}

/// Waits for `work`, with a panic in it as one more way to fail.
pub(crate) async fn caught<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    AssertUnwindSafe(work)
        .catch_unwind()
        .await
        .unwrap_or_else(|_| Err(anyhow!("the work broke off")))
}

/// Runs a task that is meant to last as long as the app, and starts it over when it panicked.
pub(crate) async fn lasting<W: Future<Output = ()>>(name: &str, mut work: impl FnMut() -> W) {
    while AssertUnwindSafe(work()).catch_unwind().await.is_err() {
        log::error!("core: {name} broke off and starts over");
        tokio::time::sleep(PAUSE).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_lasting_task_starts_over_until_it_ends_by_itself() {
        let mut runs = 0;
        lasting("the test", || {
            runs += 1;
            let run = runs;
            async move { assert!(run > 2, "broken on purpose") }
        })
        .await;
        assert_eq!(runs, 3);
    }

    #[tokio::test]
    async fn a_panic_is_one_more_way_to_fail() {
        assert!(
            caught(async {
                if true {
                    panic!("broken on purpose")
                } else {
                    Ok(())
                }
            })
            .await
            .is_err()
        );
        assert_eq!(caught(async { Ok(1) }).await.unwrap(), 1);
        assert_eq!(
            attempt(|| if true { panic!("broken on purpose") } else { 1 }),
            None
        );
    }
}
