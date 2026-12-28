//! Lets go of engines without holding up whoever drops them.

use std::ops::Deref;

/// Drops what it holds on a thread of its own. An engine waits in its drop for its own thread to
/// end and for its audio output to close, which can take seconds.
pub(crate) struct Retiring<T: Send + 'static>(Option<T>);

impl<T: Send + 'static> Retiring<T> {
    pub fn new(held: T) -> Self {
        Self(Some(held))
    }
}

impl<T: Send + 'static> Deref for Retiring<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.0.as_ref().expect("only the drop empties it")
    }
}

impl<T: Send + 'static> Drop for Retiring<T> {
    fn drop(&mut self) {
        let held = self.0.take();
        let spawned = std::thread::Builder::new()
            .name("engine-retire".to_owned())
            .spawn(move || drop(held));
        if let Err(error) = spawned {
            log::warn!("player: cannot retire an engine on its own thread: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    /// Reports the thread it is dropped on, once it is allowed to go.
    struct Slow(mpsc::Receiver<()>, mpsc::Sender<std::thread::ThreadId>);

    impl Drop for Slow {
        fn drop(&mut self) {
            self.0.recv().ok();
            self.1.send(std::thread::current().id()).ok();
        }
    }

    #[test]
    fn a_slow_drop_holds_nobody_up() {
        let (go, wait) = mpsc::channel();
        let (dropped, on) = mpsc::channel();
        drop(Retiring::new(Slow(wait, dropped)));
        assert!(on.try_recv().is_err());
        go.send(()).unwrap();
        assert_ne!(on.recv().unwrap(), std::thread::current().id());
    }
}
