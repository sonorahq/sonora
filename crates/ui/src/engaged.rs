use std::cell::Cell;
use std::marker::PhantomData;
use std::rc::Rc;

thread_local! {
    static HELD: Cell<usize> = const { Cell::new(0) };
}

/// A mark that the user is in the middle of something the window hears no input from, such as
/// reading a dialog or browsing in a file chooser. It counts until it is dropped, so whatever
/// would move the page on its own can ask [`Engaged::any`] first.
pub struct Engaged(PhantomData<Rc<()>>);

impl Engaged {
    pub fn hold() -> Self {
        HELD.with(|held| held.set(held.get() + 1));
        Self(PhantomData)
    }

    /// Whether anything holds a mark now.
    pub fn any() -> bool {
        HELD.with(Cell::get) > 0
    }

    /// Holds a mark until `answer` arrives, for a native dialog that is waited on.
    pub fn during<F: Future>(answer: F) -> impl Future<Output = F::Output> {
        let engaged = Self::hold();
        async move {
            let answer = answer.await;
            drop(engaged);
            answer
        }
    }
}

impl Drop for Engaged {
    fn drop(&mut self) {
        HELD.with(|held| held.set(held.get() - 1));
    }
}
