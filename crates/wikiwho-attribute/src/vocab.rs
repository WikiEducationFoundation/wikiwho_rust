//! Interned token strings.
//!
//! Every distinct token string of a page gets a small integer id, so the
//! matcher compares and copies `u32`s instead of strings. Properties the
//! algorithm keeps asking about are computed once, when a string is first seen.

use crate::chars::{is_alnum, is_alpha, is_digit};
use crate::hash::hash_bytes;
use crate::page::Strings;

/// Interned string id, unique within one page.
pub type StrId = u32;

// Fixed ids. The markup tokens come first so that `id < MARKUP` identifies the
// few strings whose meaning depends on their context.
pub const OPEN_TEMPLATE: StrId = 0;
pub const CLOSE_TEMPLATE: StrId = 1;
pub const OPEN_LINK: StrId = 2;
pub const CLOSE_LINK: StrId = 3;
pub const OPEN_COMMENT: StrId = 4;
pub const CLOSE_COMMENT: StrId = 5;
pub const PIPE: StrId = 6;
pub const EQUALS: StrId = 7;
pub const LESS_THAN: StrId = 8;
pub const GREATER_THAN: StrId = 9;

/// Strings every vocabulary starts with: the multi-character markup tokens and
/// all ASCII punctuation.
const BUILTIN: [&str; 38] = [
    "{{", "}}", "[[", "]]", "<!--", "-->", "|", "=", "<", ">", ".", ",", ";", ":", "?", "!", "-", "_", "/",
    "\\", "(", ")", "[", "]", "{", "}", "*", "#", "@", "&", "+", "%", "~", "$", "^", "\"", "'", "`",
];

/// Id of an ASCII punctuation character.
pub const fn punctuation_id(byte: u8) -> StrId {
    let mut i = PIPE as usize;
    while i < BUILTIN.len() {
        if BUILTIN[i].as_bytes()[0] == byte {
            return i as StrId;
        }
        i += 1;
    }
    panic!("not ASCII punctuation")
}

const INFORMATIVE: u8 = 1;
const LOW_AUTHORSHIP: u8 = 2;
const HAS_DIGIT: u8 = 4;

#[derive(Debug, Clone)]
pub struct Vocab {
    strings: Strings,
    flags: Vec<u8>,
    /// Open addressing; `(hash high bits, id + 1)`, zero when free.
    slots: Vec<(u32, u32)>,
}

impl Default for Vocab {
    fn default() -> Self {
        Self::with_capacity(0)
    }
}

impl Vocab {
    pub fn with_capacity(strings: usize) -> Self {
        let cap = ((strings + BUILTIN.len()) * 2).next_power_of_two().max(256);
        let mut v = Self {
            strings: Strings::with_capacity(strings + BUILTIN.len(), strings * 8),
            flags: Vec::with_capacity(strings + BUILTIN.len()),
            slots: vec![(0, 0); cap],
        };
        for s in BUILTIN {
            v.intern(s);
        }
        v
    }

    pub fn len(&self) -> usize {
        self.strings.len()
    }

    #[inline]
    pub fn get(&self, id: StrId) -> &str {
        self.strings.get(id)
    }

    #[inline]
    pub fn intern(&mut self, s: &str) -> StrId {
        let h = hash_bytes(s.as_bytes());
        let tag = (h >> 32) as u32;
        let mask = self.slots.len() - 1;
        let mut i = h as usize & mask;
        loop {
            let (t, id1) = self.slots[i];
            if id1 == 0 {
                break;
            }
            if t == tag && self.get(id1 - 1) == s {
                return id1 - 1;
            }
            i = (i + 1) & mask;
        }
        self.insert(s, tag, i)
    }

    #[cold]
    fn insert(&mut self, s: &str, tag: u32, slot: usize) -> StrId {
        let id = self.strings.push(s);
        self.flags.push(classify(s, (id as usize) < BUILTIN.len()));
        self.slots[slot] = (tag, id + 1);
        if (self.len() + 1) * 2 > self.slots.len() {
            self.rehash(self.slots.len() * 2);
        }
        id
    }

    fn rehash(&mut self, capacity: usize) {
        self.slots = vec![(0, 0); capacity];
        for id in 0..self.len() as u32 {
            let h = hash_bytes(self.get(id).as_bytes());
            let mut i = h as usize & (capacity - 1);
            while self.slots[i].1 != 0 {
                i = (i + 1) & (capacity - 1);
            }
            self.slots[i] = ((h >> 32) as u32, id + 1);
        }
    }

    /// `_is_informative_move_token`: carries some lexical content.
    #[inline]
    pub fn informative(&self, id: StrId) -> bool {
        self.flags[id as usize] & INFORMATIVE != 0
    }

    /// `_is_low_authorship_edge_token`: one or two letters.
    #[inline]
    pub fn low_authorship(&self, id: StrId) -> bool {
        self.flags[id as usize] & LOW_AUTHORSHIP != 0
    }

    /// Contains a character for which `str.isdigit()` holds.
    #[inline]
    pub fn has_digit(&self, id: StrId) -> bool {
        self.flags[id as usize] & HAS_DIGIT != 0
    }
}

fn classify(s: &str, builtin: bool) -> u8 {
    if builtin {
        return 0;
    }
    let mut flags = 0;
    if s.chars().any(is_alnum) {
        flags |= INFORMATIVE;
    }
    if s.chars().any(is_digit) {
        flags |= HAS_DIGIT;
    }
    if s.chars().all(is_alpha) && s.chars().nth(2).is_none() {
        flags |= LOW_AUTHORSHIP;
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_have_fixed_ids() {
        let mut v = Vocab::default();
        for (i, s) in BUILTIN.iter().enumerate() {
            assert_eq!(v.intern(s), i as u32);
            assert!(!v.informative(i as u32));
        }
        assert_eq!(v.get(PIPE), "|");
        assert_eq!(v.get(EQUALS), "=");
        assert_eq!(v.get(LESS_THAN), "<");
        assert_eq!(v.get(GREATER_THAN), ">");
        for b in (0u8..128).filter(u8::is_ascii_punctuation) {
            assert_eq!(v.get(punctuation_id(b)).as_bytes(), [b]);
        }
    }

    #[test]
    fn interning_is_stable_across_growth() {
        let mut v = Vocab::default();
        let ids: Vec<_> = (0..5000).map(|i| v.intern(&format!("w{i}"))).collect();
        for (i, id) in ids.iter().enumerate() {
            assert_eq!(v.intern(&format!("w{i}")), *id);
            assert_eq!(v.get(*id), format!("w{i}"));
        }
        assert_eq!(v.len(), 5000 + BUILTIN.len());
    }

    #[test]
    fn flags() {
        let mut v = Vocab::default();
        let mut f = |s| {
            let i = v.intern(s);
            (v.informative(i), v.low_authorship(i), v.has_digit(i))
        };
        assert_eq!(f("of"), (true, true, false));
        assert_eq!(f("the"), (true, false, false));
        assert_eq!(f("a1"), (true, false, true));
        assert_eq!(f("“"), (false, false, false));
        assert_eq!(f("की"), (true, false, false));
        assert_eq!(f("²"), (true, false, true));
    }
}
