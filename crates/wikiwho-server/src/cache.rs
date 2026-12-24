//! Keeping things in memory for a while.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Nothing that we lock can be left in a bad state, so go on after a panic.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A map that forgets what has not been used for the longest time when the
/// total size of its values exceeds a limit.
#[derive(Debug)]
pub struct Cache<K, V> {
    limit: usize,
    state: Mutex<State<K, V>>,
}

#[derive(Debug)]
struct State<K, V> {
    entries: HashMap<K, Entry<V>>,
    size: usize,
    /// Number of accesses, by way of a clock.
    time: u64,
}

#[derive(Debug)]
struct Entry<V> {
    value: V,
    size: usize,
    used: u64,
}

impl<K: Hash + Eq + Clone, V: Clone> Cache<K, V> {
    pub fn new(limit: usize) -> Self {
        Self { limit, state: Mutex::new(State { entries: HashMap::new(), size: 0, time: 0 }) }
    }

    pub fn get(&self, key: &K) -> Option<V> {
        let mut state = lock(&self.state);
        state.time += 1;
        let time = state.time;
        let entry = state.entries.get_mut(key)?;
        entry.used = time;
        Some(entry.value.clone())
    }

    pub fn insert(&self, key: K, value: V, size: usize) {
        let mut state = lock(&self.state);
        state.time += 1;
        let entry = Entry { value, size, used: state.time };
        state.size += size;
        if let Some(old) = state.entries.insert(key, entry) {
            state.size -= old.size;
        }
        while state.size > self.limit {
            let oldest = state.entries.iter().min_by_key(|(_, entry)| entry.used).map(|(key, _)| key.clone());
            let Some(old) = oldest.and_then(|key| state.entries.remove(&key)) else { break };
            state.size -= old.size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forgets_what_was_not_used() {
        let cache = Cache::new(10);
        cache.insert("a", 1, 4);
        cache.insert("b", 2, 4);
        assert_eq!(cache.get(&"a"), Some(1));
        cache.insert("c", 3, 4);
        assert_eq!((cache.get(&"a"), cache.get(&"b"), cache.get(&"c")), (Some(1), None, Some(3)));
        cache.insert("a", 4, 7);
        assert_eq!((cache.get(&"a"), cache.get(&"c")), (Some(4), None));
        cache.insert("d", 5, 11);
        assert_eq!((cache.get(&"a"), cache.get(&"d")), (None, None), "too large for the cache");
    }
}
