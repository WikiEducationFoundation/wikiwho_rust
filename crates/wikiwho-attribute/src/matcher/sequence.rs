//! Order-preserving alignment: `difflib.SequenceMatcher(autojunk=False)`, plus
//! the nearest-neighbour matching used where it leaves gaps.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

use super::keys::Key;
use super::ledger::Pair;
use super::occurrences::Occurrences;

/// A run of equal tokens, or any rectangle-clipped part of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub a: u32,
    pub b: u32,
    pub len: u32,
}

/// Reusable buffers for [`matching_blocks`].
#[derive(Debug, Default)]
pub struct SequenceScratch {
    /// The last row with a match in each column, and the run it is part of.
    column: Vec<(u32, u32)>,
    runs: Vec<Block>,
    queue: BinaryHeap<(u32, Reverse<(u32, u32)>)>,
}

/// `SequenceMatcher(None, a, b, autojunk=False).get_matching_blocks()`,
/// ascending and without the closing zero-length block.
///
/// `difflib` looks for the longest common block of a rectangle, then recurses
/// into the rectangles before and after it, rescanning every matching pair of
/// tokens each time. Rectangles do not depend on each other, so this takes the
/// longest run of matches in any of them instead, with the same result. Runs
/// that lost a part to an earlier one are found out when it is their turn: they
/// only got shorter, so they were not overdue. Once there are only single
/// matches, `difflib` goes through each rectangle and takes the first match of
/// each row. `in_b` must index `b` by `key.rotate_left(1)`.
pub fn matching_blocks(
    a: &[Key],
    b: &[Key],
    in_b: &Occurrences,
    s: &mut SequenceScratch,
    out: &mut Vec<Block>,
) {
    const SINGLE: u32 = u32::MAX;
    out.clear();
    s.column.clear();
    s.column.resize(b.len() + 1, (u32::MAX, SINGLE));
    for (i, key) in a.iter().enumerate() {
        let row = i as u32;
        // Right to left, so that column `j - 1` still describes the row above.
        for &j in in_b.get(key.rotate_left(1)).iter().rev() {
            let (last, mut run) = s.column[j as usize];
            if row == 0 || last != row - 1 {
                run = SINGLE;
            } else if run == SINGLE {
                run = s.runs.len() as u32;
                s.runs.push(Block { a: row - 1, b: j - 1, len: 2 });
            } else {
                s.runs[run as usize].len += 1;
            }
            s.column[j as usize + 1] = (row, run);
        }
    }

    // The longest first; among equals the first in `a`, then the first in `b`.
    s.queue.extend(s.runs.drain(..).map(|run| (run.len, Reverse((run.a, run.b)))));
    // Rectangles by their start in `a`: end in `a`, start and end in `b`. They
    // are in the same order in both.
    let mut rest = BTreeMap::from([(0, (a.len() as u32, 0u32, b.len() as u32))]);
    while let Some((len, Reverse((a, b)))) = s.queue.pop() {
        let mut home = None;
        for (&alo, &(ahi, blo, bhi)) in rest.range(..a + len).rev().take_while(|(_, r)| r.0 > a) {
            let skip = alo.saturating_sub(a).max(blo.saturating_sub(b));
            let end = len.min(ahi - a).min(bhi.saturating_sub(b));
            if end == skip + len {
                home = Some((alo, ahi, blo, bhi));
            } else if end > skip + 1 {
                s.queue.push((end - skip, Reverse((a + skip, b + skip))));
            }
        }
        if let Some((alo, ahi, blo, bhi)) = home {
            out.push(Block { a, b, len });
            rest.insert(alo, (a, blo, b));
            rest.insert(a + len, (ahi, b + len, bhi));
        }
    }
    for (alo, (ahi, mut blo, bhi)) in rest {
        for row in alo..ahi {
            if blo >= bhi {
                break;
            }
            let columns = in_b.get(a[row as usize].rotate_left(1));
            let next = columns.get(columns.partition_point(|&j| j < blo));
            if let Some(&column) = next.filter(|&&j| j < bhi) {
                out.push(Block { a: row, b: column, len: 1 });
                blo = column + 1;
            }
        }
    }
    out.sort_unstable_by_key(|m| m.a);
}

/// Reusable buffers for [`nearest`].
#[derive(Debug, Default)]
pub struct NearestScratch {
    index: Occurrences,
    /// Next free slot at or after, and at or before, each slot of the index.
    right: Vec<u32>,
    left: Vec<u32>,
}

/// Follow `next` to a fixed point, compressing the path.
fn find(next: &mut [u32], mut i: usize) -> usize {
    let mut root = i;
    while next[root] as usize != root {
        root = next[root] as usize;
    }
    while next[i] as usize != root {
        i = std::mem::replace(&mut next[i], root as u32) as usize;
    }
    root
}

/// `_nearest_word_matches`: give each token of `curr`, in order, the closest
/// unused equal token of `prev`, preferring the earlier one on a tie.
///
/// Distances compare positions in the enclosing texts, where the slices start
/// at `prev_offset` and `curr_offset`. Emits `(curr, prev)` in those terms.
#[allow(clippy::too_many_arguments)]
pub fn nearest(
    prev: &[Key],
    curr: &[Key],
    prev_offset: usize,
    curr_offset: usize,
    max_drift: usize,
    bound: usize,
    s: &mut NearestScratch,
    out: &mut Vec<Pair>,
) {
    out.clear();
    s.index.build(prev.iter().map(|k| k.rotate_left(1)), bound);
    s.right.clear();
    s.right.extend(0..=prev.len() as u32);
    // Shifted by one, so that zero can mean "none".
    s.left.clear();
    s.left.extend(0..=prev.len() as u32);
    for (i, key) in curr.iter().enumerate() {
        let (start, end) = s.index.range(key.rotate_left(1));
        if start == end {
            continue;
        }
        let here = curr_offset + i;
        let positions = &s.index.positions()[start..end];
        let split = start + positions.partition_point(|&p| prev_offset + (p as usize) < here);
        let mut best: Option<(usize, usize)> = None;
        let left = find(&mut s.left, split);
        if left > start {
            let slot = left - 1;
            best = Some((here - (prev_offset + s.index.positions()[slot] as usize), slot));
        }
        let slot = find(&mut s.right, split);
        if slot < end {
            let distance = prev_offset + s.index.positions()[slot] as usize - here;
            if best.is_none_or(|(d, _)| distance < d) {
                best = Some((distance, slot));
            }
        }
        let Some((_, slot)) = best.filter(|&(d, _)| d <= max_drift) else { continue };
        s.right[slot] = slot as u32 + 1;
        s.left[slot + 1] = slot as u32;
        out.push((here as u32, (prev_offset + s.index.positions()[slot] as usize) as u32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `difflib` transcribed: the longest block of a rectangle, then recursion.
    fn oracle(a: &[Key], b: &[Key], alo: usize, ahi: usize, blo: usize, bhi: usize, out: &mut Vec<Block>) {
        let mut best = (alo, blo, 0);
        for i in alo..ahi {
            for j in blo..bhi {
                let k = (0..).take_while(|&k| i + k < ahi && j + k < bhi && a[i + k] == b[j + k]).count();
                if k > best.2 {
                    best = (i, j, k);
                }
            }
        }
        let (i, j, k) = best;
        if k > 0 {
            oracle(a, b, alo, i, blo, j, out);
            out.push(Block { a: i as u32, b: j as u32, len: k as u32 });
            oracle(a, b, i + k, ahi, j + k, bhi, out);
        }
    }

    fn random(seed: &mut u64, len: usize, alphabet: u64) -> Vec<Key> {
        (0..len)
            .map(|_| {
                *seed = crate::hash::mix(*seed, 12345);
                (*seed >> 20) as u32 % alphabet as u32
            })
            .collect()
    }

    #[test]
    fn blocks_match_difflib() {
        let (mut index, mut scratch, mut out) = Default::default();
        let mut seed = 7;
        for round in 0..3000 {
            let alphabet = [2, 3, 8, 40][round % 4];
            let a = random(&mut seed, round % 37, alphabet);
            let mut b = random(&mut seed, round % 29, alphabet);
            if round % 3 == 0 {
                b.extend_from_slice(&a[a.len() / 3..]);
            }
            Occurrences::build(&mut index, b.iter().map(|k| k.rotate_left(1)), 100);
            matching_blocks(&a, &b, &index, &mut scratch, &mut out);
            let mut expected = vec![];
            oracle(&a, &b, 0, a.len(), 0, b.len(), &mut expected);
            assert_eq!(out, expected, "{a:?} {b:?}");
        }
    }

    #[test]
    fn nearest_matches_a_plain_search() {
        let (mut scratch, mut out) = Default::default();
        let mut seed = 99;
        for round in 0..3000 {
            let alphabet = [1, 2, 5, 30][round % 4];
            let prev = random(&mut seed, round % 41, alphabet);
            let curr = random(&mut seed, round % 31, alphabet);
            let (po, co) = (round % 7, round % 11);
            let drift = [2, 5, 50][round % 3];
            nearest(&prev, &curr, po, co, drift, 100, &mut scratch, &mut out);
            let mut used = vec![false; prev.len()];
            let mut expected = vec![];
            for (i, k) in curr.iter().enumerate() {
                let best = (0..prev.len())
                    .filter(|&p| !used[p] && prev[p] == *k)
                    .map(|p| ((po + p).abs_diff(co + i), p))
                    .min()
                    .filter(|&(d, _)| d <= drift);
                if let Some((_, p)) = best {
                    used[p] = true;
                    expected.push(((co + i) as u32, (po + p) as u32));
                }
            }
            assert_eq!(out, expected);
        }
    }
}
