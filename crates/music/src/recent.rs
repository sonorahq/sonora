use std::collections::{HashMap, VecDeque};

/// A bounded map that evicts the entry with the oldest write when full.
pub struct Recent<V> {
    kept: usize,
    entries: HashMap<String, V>,
    /// Keys ordered from oldest to newest write.
    order: VecDeque<String>,
}

impl<V> Recent<V> {
    pub fn new(kept: usize) -> Self {
        Self {
            kept,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Looks up a value without changing the order of writes.
    pub fn get(&self, key: &str) -> Option<&V> {
        self.entries.get(key)
    }

    /// Keeps `value` under `key` as the newest entry, letting the oldest go past the cap.
    pub fn insert(&mut self, key: String, value: V) {
        if self.entries.insert(key.clone(), value).is_some()
            && let Some(at) = self.order.iter().position(|kept| *kept == key)
        {
            self.order.remove(at);
        }
        self.order.push_back(key);
        while self.order.len() > self.kept {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
    }
}
