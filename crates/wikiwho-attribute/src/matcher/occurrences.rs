//! Positions of every value in a sequence, grouped by value.

/// Index of a `u32` sequence. Rebuilding reuses the allocations and costs time
/// proportional to the sequences involved, not to the range of the ids.
#[derive(Debug, Clone, Default)]
pub struct Occurrences {
    /// `positions[start..end]` for each id.
    range: Vec<(u32, u32)>,
    positions: Vec<u32>,
    used: Vec<u32>,
}

impl Occurrences {
    /// Index `ids`, all of which must be below `bound`.
    pub fn build(&mut self, ids: impl Iterator<Item = u32> + Clone, bound: usize) {
        for id in self.used.drain(..) {
            self.range[id as usize] = (0, 0);
        }
        if self.range.len() < bound {
            self.range.resize(bound, (0, 0));
        }
        let mut n = 0;
        for id in ids.clone() {
            let r = &mut self.range[id as usize];
            if r.1 == 0 {
                self.used.push(id);
            }
            r.1 += 1;
            n += 1;
        }
        let mut at = 0;
        for &id in &self.used {
            let r = &mut self.range[id as usize];
            let count = r.1;
            *r = (at, at);
            at += count;
        }
        self.positions.clear();
        self.positions.resize(n, 0);
        for (i, id) in ids.enumerate() {
            let r = &mut self.range[id as usize];
            self.positions[r.1 as usize] = i as u32;
            r.1 += 1;
        }
    }

    /// Range of `id` within [`Self::positions`].
    #[inline]
    pub fn range(&self, id: u32) -> (usize, usize) {
        let (a, b) = self.range.get(id as usize).copied().unwrap_or((0, 0));
        (a as usize, b as usize)
    }

    /// Ascending positions of `id`.
    #[inline]
    pub fn get(&self, id: u32) -> &[u32] {
        let (a, b) = self.range(id);
        &self.positions[a..b]
    }

    pub fn positions(&self) -> &[u32] {
        &self.positions
    }
}

/// A text in which short token sequences are counted.
#[derive(Debug, Clone, Default)]
pub struct TextIndex {
    text: Vec<u32>,
    index: Occurrences,
}

impl TextIndex {
    pub fn build(&mut self, parts: [&[u32]; 3], bound: usize) {
        self.text.clear();
        for p in parts {
            self.text.extend_from_slice(p);
        }
        self.index.build(self.text.iter().copied(), bound);
    }

    /// Collect the start positions of `needle`.
    pub fn find(&self, needle: &[u32], out: &mut Vec<u32>) {
        out.clear();
        self.visit(needle, |start| {
            out.push(start);
            true
        });
    }

    /// Whether `needle` occurs exactly once.
    pub fn unique(&self, needle: &[u32]) -> bool {
        let mut n = 0;
        self.visit(needle, |_| {
            n += 1;
            n < 2
        });
        n == 1
    }

    fn visit(&self, needle: &[u32], mut f: impl FnMut(u32) -> bool) {
        // Start from the needle's rarest token.
        let rarest = needle.iter().enumerate().min_by_key(|&(_, &t)| {
            let (a, b) = self.index.range(t);
            b - a
        });
        let Some((offset, &token)) = rarest else { return };
        for &p in self.index.get(token) {
            let Some(start) = (p as usize).checked_sub(offset) else { continue };
            if self.text.get(start..start + needle.len()) == Some(needle) && !f(start as u32) {
                return;
            }
        }
    }

    /// Token at `position`, if there is one.
    pub fn token(&self, position: u32) -> Option<u32> {
        self.text.get(position as usize).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_by_value_survive_rebuilds() {
        let mut o = Occurrences::default();
        o.build([5, 1, 5, 5, 2].into_iter(), 6);
        assert_eq!(o.get(5), [0, 2, 3]);
        assert_eq!(o.get(2), [4]);
        assert!(o.get(0).is_empty() && o.get(99).is_empty());
        o.build([1, 7].into_iter(), 8);
        assert!(o.get(5).is_empty());
        assert_eq!(o.get(7), [1]);
    }

    #[test]
    fn needles_are_counted_across_parts() {
        let mut t = TextIndex::default();
        t.build([&[1, 2], &[3, 1], &[2, 3, 1, 2]], 4);
        assert!(!t.unique(&[1, 2, 3]));
        assert!(t.unique(&[3, 1, 2, 3]));
        assert!(!t.unique(&[3, 3]));
        let mut at = vec![];
        t.find(&[1, 2], &mut at);
        assert_eq!(at, [0, 3, 6]);
    }
}
