//! What the listener looked at last, kept so a page they come back to is up at once.

use std::borrow::Borrow;
use std::collections::VecDeque;
use std::time::Duration;

/// How long what a page read counts as new. An older one still shows at once and is read again
/// behind it.
pub(crate) const FRESH: Duration = Duration::from_secs(60);

/// The entries used last, at most `most` of them. A new one lets go of the one unused longest.
pub struct Recent<K, V> {
    /// The one used last stands at the back.
    kept: VecDeque<(K, V)>,
    most: usize,
}

impl<K: PartialEq, V> Recent<K, V> {
    pub fn new(most: usize) -> Self {
        Self {
            kept: VecDeque::new(),
            most,
        }
    }

    /// Keeps `value` under `key` as the entry used last, in place of the one there.
    pub fn put(&mut self, key: K, value: V) {
        self.remove(&key);
        self.kept.push_back((key, value));
        if self.kept.len() > self.most {
            self.kept.pop_front();
        }
    }

    pub fn get<Q: PartialEq + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        let (_, value) = self.kept.iter().find(|(kept, _)| kept.borrow() == key)?;
        Some(value)
    }

    pub fn get_mut<Q: PartialEq + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        let (_, value) = self
            .kept
            .iter_mut()
            .find(|(kept, _)| kept.borrow() == key)?;
        Some(value)
    }

    /// Takes the entry under `key` out.
    pub fn remove<Q: PartialEq + ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        let at = self
            .kept
            .iter()
            .position(|(kept, _)| kept.borrow() == key)?;
        self.kept.remove(at).map(|(_, value)| value)
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.kept.iter_mut().map(|(_, value)| value)
    }

    pub fn clear(&mut self) {
        self.kept.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_unused_longest_goes_first() {
        let mut recent = Recent::new(2);
        recent.put("a", 1);
        recent.put("b", 2);
        recent.put("a", 3);
        recent.put("c", 4);

        assert_eq!(recent.get(&"a"), Some(&3));
        assert_eq!(recent.get(&"b"), None);
        assert_eq!(recent.get(&"c"), Some(&4));
    }
}
