//! Hashing helpers.
//!
//! Two families live here on purpose. [`fingerprint`] is written to disk, so it
//! uses XXH3, whose output is a published, stable specification. Everything else
//! only ever lives in memory and is free to change.

use xxhash_rust::xxh3::xxh3_64;

/// Stable 64-bit hash of some text. Part of the storage format.
pub fn fingerprint(bytes: &[u8]) -> u64 {
    xxh3_64(bytes)
}

/// Mix two words into one (128-bit multiply, folded).
#[inline]
pub fn mix(a: u64, b: u64) -> u64 {
    let r = u128::from(a ^ 0x9e37_79b9_7f4a_7c15) * u128::from(b ^ 0xe703_7ed1_a0b4_28db);
    (r as u64) ^ ((r >> 64) as u64)
}

/// In-memory hash of a short byte string.
#[inline]
pub fn hash_bytes(b: &[u8]) -> u64 {
    #[inline]
    fn word(b: &[u8]) -> u64 {
        u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    }
    let n = b.len();
    if n <= 8 {
        let mut buf = [0u8; 8];
        buf[..n].copy_from_slice(b);
        return mix(u64::from_le_bytes(buf), n as u64);
    }
    let mut h = n as u64;
    let mut i = 0;
    while i + 8 < n {
        h = mix(h, word(&b[i..]));
        i += 8;
    }
    mix(h, word(&b[n - 8..]))
}

/// Hash of a sequence of ids, order- and length-sensitive.
#[inline]
pub fn hash_ids(ids: &[u32]) -> u64 {
    let mut h = 0x2545_f491_4f6c_dd1d ^ ids.len() as u64;
    let mut pairs = ids.chunks_exact(2);
    for p in &mut pairs {
        h = mix(h, u64::from(p[0]) | u64::from(p[1]) << 32);
    }
    if let [last] = pairs.remainder() {
        h = mix(h, u64::from(*last) | 1 << 63);
    }
    h
}

const EMPTY: u32 = u32::MAX;

/// Open-addressing map from 64-bit keys to `u32` values.
///
/// Keys are trusted to identify their content: with at most a few hundred
/// thousand entries per page, a 64-bit collision is not a practical concern.
#[derive(Debug, Clone, Default)]
pub struct KeyTable {
    slots: Vec<(u64, u32)>,
    len: usize,
}

impl KeyTable {
    pub fn with_capacity(n: usize) -> Self {
        let cap = (n * 2).next_power_of_two().max(16);
        Self { slots: vec![(0, EMPTY); cap], len: 0 }
    }

    #[inline]
    fn index(&self, key: u64) -> usize {
        // The capacity is a power of two; take the well-mixed high bits.
        (key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32) as usize & (self.slots.len() - 1)
    }

    #[inline]
    pub fn get(&self, key: u64) -> Option<u32> {
        if self.slots.is_empty() {
            return None;
        }
        let mut i = self.index(key);
        loop {
            let (k, v) = self.slots[i];
            if v == EMPTY {
                return None;
            }
            if k == key {
                return Some(v);
            }
            i = (i + 1) & (self.slots.len() - 1);
        }
    }

    pub fn contains(&self, key: u64) -> bool {
        self.get(key).is_some()
    }

    /// Return the value for `key`, inserting `value` first if it is absent.
    /// The flag is true when the key was already there.
    #[inline]
    pub fn get_or_insert(&mut self, key: u64, value: u32) -> (u32, bool) {
        if self.slots.len() < 16 || (self.len + 1) * 4 > self.slots.len() * 3 {
            self.grow();
        }
        let mut i = self.index(key);
        loop {
            let (k, v) = self.slots[i];
            if v == EMPTY {
                self.slots[i] = (key, value);
                self.len += 1;
                return (value, false);
            }
            if k == key {
                return (v, true);
            }
            i = (i + 1) & (self.slots.len() - 1);
        }
    }

    fn grow(&mut self) {
        let old = std::mem::take(&mut self.slots);
        let cap = (old.len() * 2).max(16);
        self.slots = vec![(0, EMPTY); cap];
        for (k, v) in old {
            if v != EMPTY {
                let mut i = self.index(k);
                while self.slots[i].1 != EMPTY {
                    i = (i + 1) & (cap - 1);
                }
                self.slots[i] = (k, v);
            }
        }
    }
}

const NIL: u32 = u32::MAX;

/// Ordered lists of items grouped by key: the reference's
/// `{hash: [object, object, ...]}` dictionaries.
#[derive(Debug, Clone, Default)]
pub struct Buckets {
    table: KeyTable,
    /// `(first, last)` item of each list.
    ends: Vec<(u32, u32)>,
    /// Successor of each item within its list.
    next: Vec<u32>,
}

impl Buckets {
    pub fn with_capacity(n: usize) -> Self {
        Self { table: KeyTable::with_capacity(n), ends: Vec::with_capacity(n), next: Vec::with_capacity(n) }
    }

    fn slot(&mut self, item: u32) {
        if self.next.len() <= item as usize {
            self.next.resize(item as usize + 1, NIL);
        }
    }

    /// `d.setdefault(key, []).append(item)`
    pub fn push_back(&mut self, key: u64, item: u32) {
        self.slot(item);
        let (list, found) = self.table.get_or_insert(key, self.ends.len() as u32);
        if found {
            let last = std::mem::replace(&mut self.ends[list as usize].1, item);
            self.next[last as usize] = item;
        } else {
            self.ends.push((item, item));
        }
    }

    /// `d.setdefault(key, []).insert(0, item)`
    pub fn push_front(&mut self, key: u64, item: u32) {
        self.slot(item);
        let (list, found) = self.table.get_or_insert(key, self.ends.len() as u32);
        if found {
            self.next[item as usize] = std::mem::replace(&mut self.ends[list as usize].0, item);
        } else {
            self.ends.push((item, item));
        }
    }

    /// The first item stored under `key`.
    pub fn first(&self, key: u64) -> Option<u32> {
        self.table.get(key).map(|list| self.ends[list as usize].0).filter(|&item| item != NIL)
    }

    /// The item after `item` in its list.
    pub fn next(&self, item: u32) -> Option<u32> {
        Some(self.next[item as usize]).filter(|&next| next != NIL)
    }

    /// Remove the first item stored under `key`.
    pub fn pop_front(&mut self, key: u64) {
        if let Some(list) = self.table.get(key) {
            let first = &mut self.ends[list as usize].0;
            if *first != NIL {
                *first = self.next[*first as usize];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_table_grows_and_finds() {
        let mut t = KeyTable::default();
        assert_eq!(t.get(1), None);
        for k in 0..10_000u64 {
            assert_eq!(t.get_or_insert(k * 7, k as u32), (k as u32, false));
        }
        for k in 0..10_000u64 {
            assert_eq!(t.get(k * 7), Some(k as u32));
            assert_eq!(t.get_or_insert(k * 7, 0), (k as u32, true));
        }
        assert_eq!(t.get(3), None);
    }

    #[test]
    fn buckets_keep_list_order() {
        let mut b = Buckets::default();
        b.push_back(9, 0);
        b.push_back(9, 2);
        b.push_back(5, 1);
        b.push_front(9, 3);
        let get = |b: &Buckets, key| -> Vec<u32> {
            std::iter::successors(b.first(key), |&item| b.next(item)).collect()
        };
        assert_eq!(get(&b, 9), [3, 0, 2]);
        assert_eq!(get(&b, 5), [1]);
        assert_eq!(get(&b, 6), []);
        b.push_back(9, 4);
        assert_eq!(get(&b, 9), [3, 0, 2, 4]);
        b.pop_front(9);
        assert_eq!(get(&b, 9), [0, 2, 4]);
        b.pop_front(5);
        b.pop_front(5);
        assert_eq!(get(&b, 5), []);
    }

    #[test]
    fn byte_hash_depends_on_every_byte_and_length() {
        let text = b"the quick brown fox jumps over";
        let mut seen = std::collections::HashSet::new();
        for n in 0..=text.len() {
            assert!(seen.insert(hash_bytes(&text[..n])));
            for i in 0..n {
                let mut t = text[..n].to_vec();
                t[i] ^= 1;
                assert!(seen.insert(hash_bytes(&t)));
            }
        }
        assert_ne!(hash_ids(&[1, 2]), hash_ids(&[1, 2, 0]));
        assert_ne!(hash_ids(&[1]), hash_ids(&[1, 0]));
    }

    #[test]
    fn fingerprint_is_the_published_xxh3() {
        // Reference vectors for XXH3_64bits with seed 0. If this fails, every
        // stored page would silently stop recognising its own paragraphs.
        assert_eq!(fingerprint(b""), 0x2d06_8005_38d3_94c2);
        assert_eq!(fingerprint(b"a"), 0xe6c6_32b6_1e96_4e1f);
    }
}
