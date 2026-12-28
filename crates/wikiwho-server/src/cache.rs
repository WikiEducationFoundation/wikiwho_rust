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

impl<K: Hash + Eq, V: Clone> Cache<K, V> {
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
        if state.size > self.limit {
            state.shrink(self.limit);
        }
    }

    pub fn remove(&self, key: &K) {
        let mut state = lock(&self.state);
        if let Some(old) = state.entries.remove(key) {
            state.size -= old.size;
        }
    }

    pub fn retain(&self, keep: impl Fn(&K, &V) -> bool) {
        let mut state = lock(&self.state);
        state.entries.retain(|key, entry| keep(key, &entry.value));
        state.size = state.entries.values().map(|entry| entry.size).sum();
    }
}

impl<K, V> State<K, V> {
    /// Forget old entries, a few more than necessary, because we need to look at
    /// all of them.
    fn shrink(&mut self, limit: usize) {
        let mut ages: Vec<(u64, usize)> = self.entries.values().map(|e| (e.used, e.size)).collect();
        ages.sort_unstable();
        let newest = ages.len() - 1;
        let mut forgotten = 0;
        for (i, (used, size)) in ages.into_iter().enumerate() {
            // The newest one can stay even if there is no room for others.
            let enough = if i < newest { limit - limit / 10 } else { limit };
            if self.size <= enough {
                break;
            }
            self.size -= size;
            forgotten = used;
        }
        self.entries.retain(|_, entry| entry.used > forgotten);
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
        cache.insert("d", 5, 10);
        assert_eq!((cache.get(&"a"), cache.get(&"d")), (None, Some(5)), "just fits");
        cache.insert("e", 6, 11);
        assert_eq!((cache.get(&"d"), cache.get(&"e")), (None, None), "too large for the cache");
    }

    #[test]
    fn size_is_right_after_every_change() {
        let cache = Cache::new(100);
        let check = || {
            let state = lock(&cache.state);
            assert_eq!(state.size, state.entries.values().map(|entry| entry.size).sum::<usize>());
            assert!(state.size <= 100);
            state.entries.len()
        };
        for i in 0..1000_usize {
            cache.insert(i % 37, i, i * 31 % 23);
            cache.get(&(i * 7 % 37));
            cache.remove(&(i * 5 % 41));
            check();
        }
        cache.insert(1, 1001, 1);
        cache.insert(2, 1002, 1);
        cache.retain(|&key, &value| key == 2 && value == 1002);
        assert_eq!((check(), cache.get(&2)), (1, Some(1002)));
    }
}
