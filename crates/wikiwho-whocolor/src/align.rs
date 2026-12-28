//! Find out which words of two texts correspond.
//!
//! The texts are what an editor wrote and what MediaWiki made of it. Mostly
//! they are the same, but on both sides there can be a lot in between that the
//! other one lacks.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// Both ranges of a pair of gaps to be looked at.
type Gap = ((usize, usize), (usize, usize));

/// Gaps with at most this many pairs of words get compared completely.
const SMALL: usize = 250_000;
/// Sequences of so many words are looked for in larger ones, long ones first.
const LENGTHS: [usize; 4] = [6, 3, 2, 1];

/// For each word of `shown`, the index of the same word in `written`, if there
/// is one. They are in increasing order. `weights` says how much we would like
/// each of the `written` words to be found.
pub fn align(written: &[u64], weights: &[u8], shown: &[u64]) -> Vec<Option<u32>> {
    let mut found = vec![None; shown.len()];
    let mut aligner = Aligner { written, weights, shown, found: &mut found, table: Table::default() };
    let mut todo: Vec<(Gap, usize)> = vec![(((0, written.len()), (0, shown.len())), 0)];
    while let Some((gap, depth)) = todo.pop() {
        let ((a, a_end), (b, b_end)) = aligner.trim(gap);
        let (rows, columns) = (a_end - a, b_end - b);
        if rows == 0 || columns == 0 {
            continue;
        }
        if rows * columns <= SMALL {
            aligner.compare((a, a_end), (b, b_end));
        } else if depth < 20 {
            aligner.split(((a, a_end), (b, b_end)), |gap| todo.push((gap, depth + 1)));
        }
    }
    found
}

struct Aligner<'a> {
    written: &'a [u64],
    weights: &'a [u8],
    shown: &'a [u64],
    found: &'a mut [Option<u32>],
    table: Table,
}

impl Aligner<'_> {
    /// Match the words at both ends of a gap as long as they are the same.
    fn trim(&mut self, ((mut a, mut a_end), (mut b, mut b_end)): Gap) -> Gap {
        while a < a_end && b < b_end && self.written[a] == self.shown[b] {
            self.found[b] = Some(a as u32);
            (a, b) = (a + 1, b + 1);
        }
        while a < a_end && b < b_end && self.written[a_end - 1] == self.shown[b_end - 1] {
            (a_end, b_end) = (a_end - 1, b_end - 1);
            self.found[b_end] = Some(a_end as u32);
        }
        ((a, a_end), (b, b_end))
    }

    /// Divide a large gap at sequences of words that occur once on each side.
    fn split(&mut self, ((a, a_end), (b, b_end)): Gap, mut todo: impl FnMut(Gap)) {
        for length in LENGTHS {
            let pairs = self.unique(((a, a_end), (b, b_end)), length);
            if pairs.is_empty() {
                continue;
            }
            let (mut a, mut b) = (a, b);
            for (x, y) in longest_chain(&pairs) {
                let (x, y) = (x as usize, y as usize);
                if x < a || y < b {
                    // Overlaps with the previous one. Is it a continuation?
                    if (x + length).checked_sub(a) == (y + length).checked_sub(b) && x + length > a {
                        while a < x + length {
                            self.found[b] = Some(a as u32);
                            (a, b) = (a + 1, b + 1);
                        }
                    }
                    continue;
                }
                todo(((a, x), (b, y)));
                for i in 0..length {
                    self.found[y + i] = Some((x + i) as u32);
                }
                (a, b) = (x + length, y + length);
            }
            todo(((a, a_end), (b, b_end)));
            return;
        }
    }

    /// Positions of the sequences that occur once on each side, in the order
    /// of the second one.
    fn unique(&mut self, ((a, a_end), (b, b_end)): Gap, length: usize) -> Vec<(u32, u32)> {
        if a_end - a < length || b_end - b < length {
            return Vec::new();
        }
        self.table.clear();
        for (i, words) in self.written[a..a_end].windows(length).enumerate() {
            let entry = self.table.entry(combine(words)).or_default();
            entry.0 += 1;
            entry.1 = (a + i) as u32;
        }
        for (i, words) in self.shown[b..b_end].windows(length).enumerate() {
            if let Some(entry) = self.table.get_mut(&combine(words)) {
                entry.2 += 1;
                entry.3 = (b + i) as u32;
            }
        }
        let unique = self.table.values().filter(|entry| entry.0 == 1 && entry.2 == 1);
        let mut pairs: Vec<_> = unique.map(|entry| (entry.1, entry.3)).collect();
        pairs.sort_unstable_by_key(|pair| pair.1);
        pairs
    }

    /// Find the best way to match the words of a small gap. Every word counts
    /// according to its weight, plus a bonus if it directly follows another one.
    fn compare(&mut self, (a, a_end): (usize, usize), (b, b_end): (usize, usize)) {
        let (written, shown) = (&self.written[a..a_end], &self.shown[b..b_end]);
        let width = shown.len() + 1;
        // For each pair of positions, the best score up to there if the words
        // before both match, if the last one on the shown side has a match, and
        // in any case. We need the previous row only, but all the decisions.
        let mut matched = vec![0u32; width];
        let mut attached = vec![0u32; width];
        let mut best = vec![0u32; width];
        let mut decisions = vec![0u8; width * (written.len() + 1)];
        for (i, &word) in written.iter().enumerate() {
            let row = &mut decisions[(i + 1) * width..][..width];
            let weight = u32::from(self.weights[a + i]);
            // Values of the previous row, one column to the left.
            let mut before = (matched[0], attached[0], best[0]);
            for (j, &other) in shown.iter().enumerate() {
                let above = (matched[j + 1], attached[j + 1], best[j + 1]);
                let mut decision = 0;
                let mut score = 0;
                if word == other {
                    let options = [
                        (if before.0 > 0 { before.0 + 6 } else { 0 }, FOLLOWS),
                        (if before.1 > 0 { before.1 + 2 } else { 0 }, ATTACHED),
                        (before.2, 0),
                    ];
                    let (previous, from) =
                        options.into_iter().fold((0, 0), |a, b| if b.0 > a.0 { b } else { a });
                    score = previous + weight;
                    decision |= from;
                }
                matched[j + 1] = score;
                if score > attached[j + 1] {
                    attached[j + 1] = score;
                    decision |= ATTACHED_HERE;
                }
                let up_or_left = above.2.max(best[j]);
                if score >= up_or_left && score > 0 {
                    best[j + 1] = score;
                    decision |= BEST_HERE;
                } else {
                    best[j + 1] = up_or_left;
                    if best[j] > above.2 {
                        decision |= BEST_LEFT;
                    }
                }
                row[j + 1] = decision;
                before = above;
            }
        }
        // Walk back along the best path.
        let (mut i, mut j) = (written.len(), shown.len());
        let mut state = 0;
        while i > 0 && j > 0 {
            let decision = decisions[i * width + j];
            let here = match state {
                FOLLOWS => true,
                ATTACHED => decision & ATTACHED_HERE != 0,
                _ => decision & BEST_HERE != 0,
            };
            if here {
                self.found[b + j - 1] = Some((a + i - 1) as u32);
                state = decision & (FOLLOWS | ATTACHED);
                (i, j) = (i - 1, j - 1);
            } else if state == 0 && decision & BEST_LEFT != 0 {
                j -= 1;
            } else {
                i -= 1;
            }
        }
    }
}

/// The match before this one is of the previous words on both sides,
const FOLLOWS: u8 = 1;
/// or of the previous word on the shown side.
const ATTACHED: u8 = 2;
/// The best score for each case is the one of this pair of words,
const ATTACHED_HERE: u8 = 4;
const BEST_HERE: u8 = 8;
/// or comes from the left instead of from above.
const BEST_LEFT: u8 = 16;

fn combine(words: &[u64]) -> u64 {
    words.iter().fold(0, |hash, &word| (hash ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29))
}

/// The longest selection of pairs, ordered by the second number, in which both
/// numbers increase.
fn longest_chain(pairs: &[(u32, u32)]) -> Vec<(u32, u32)> {
    // For each length, the chain with the smallest end, as index of its last
    // pair. And for each pair the one before it.
    let mut ends: Vec<usize> = Vec::new();
    let mut previous = vec![usize::MAX; pairs.len()];
    for (i, pair) in pairs.iter().enumerate() {
        let length = ends.partition_point(|&end| pairs[end].0 < pair.0);
        if length > 0 {
            previous[i] = ends[length - 1];
        }
        if length == ends.len() {
            ends.push(i);
        } else {
            ends[length] = i;
        }
    }
    let mut chain = Vec::with_capacity(ends.len());
    let mut next = ends.last().copied();
    while let Some(i) = next {
        chain.push(pairs[i]);
        next = Some(previous[i]).filter(|&i| i != usize::MAX);
    }
    chain.reverse();
    chain
}

/// Occurrences on both sides: how often and where the last one was.
type Table = HashMap<u64, (u32, u32, u32, u32), BuildHasherDefault<Trust>>;

/// The keys are hashes already.
#[derive(Default)]
struct Trust(u64);

impl Hasher for Trust {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(b);
        }
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = n;
    }
}
