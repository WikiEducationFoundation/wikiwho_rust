//! Structural disambiguation of repeated text.
//!
//! When the same short phrase occurs several times in a page, position alone
//! can pair up the wrong occurrences. This pass finds paragraphs that
//! correspond beyond doubt, because they share long passages found nowhere
//! else, and aligns the gaps between those passages on their own.

use std::collections::{BTreeMap, HashSet};

use super::keys::{Key, Keys};
use super::ledger::{Ledger, NONE, STRUCTURAL};
use super::{Residual, Revision, Span};
use crate::hash::{KeyTable, mix};
use crate::vocab::{
    CLOSE_LINK, CLOSE_TEMPLATE, EQUALS, GREATER_THAN, LESS_THAN, OPEN_LINK, OPEN_TEMPLATE, PIPE, StrId, Vocab,
};

const MIN_ANCHOR_INFO: u32 = 4;
const MIN_WINDOW_INFO: u32 = 3;
/// A paragraph pair needs at least this many informative tokens in anchors.
const MIN_PAIR_INFO: u32 = 20;
const MIN_RUN_INFO: usize = 3;
const MAX_GAP_CELLS: usize = 50_000;

const SHORTEST_WINDOW: usize = 3;
const LONGEST_WINDOW: usize = 6;
const LONGEST_ANCHOR: usize = 10;

/// Marks for values that begin some window we are looking for.
#[derive(Debug, Default)]
pub struct StructuralScratch {
    marks: Vec<bool>,
}

/// A short sequence of values, identified by hash.
#[derive(Debug, Clone, Copy)]
struct Window {
    hash: u64,
    first: u32,
}

/// Call `f` with every window of three to six items that begins at the start
/// of `items`.
#[inline]
fn windows_at(items: &[u32], mut f: impl FnMut(usize, u64)) {
    let mut h = 0;
    for (i, &t) in items.iter().take(LONGEST_WINDOW).enumerate() {
        h = mix(h, u64::from(t));
        if i + 1 >= SHORTEST_WINDOW {
            f(i + 1, h);
        }
    }
}

/// Likewise for anchors, which are four, six, eight or ten items long.
#[inline]
fn anchors_at(items: &[u32], mut f: impl FnMut(usize, u64)) {
    let mut h = 1;
    for (i, pair) in items[..items.len().min(LONGEST_ANCHOR)].chunks_exact(2).enumerate() {
        h = mix(h, u64::from(pair[0]) | u64::from(pair[1]) << 32);
        if i > 0 {
            f(2 * i + 2, h);
        }
    }
}

/// Distinct windows with enough lexical content inside `runs` of `items`.
fn collect_windows(items: &[u32], info: &[u32], runs: &[Span]) -> (KeyTable, Vec<Window>) {
    let total: usize = runs.iter().map(|r| r.1 - r.0).sum();
    let mut table = KeyTable::with_capacity(4 * total);
    let mut found = Vec::new();
    for &(start, end) in runs {
        for at in start..end {
            windows_at(&items[at..end], |n, hash| {
                if info[at + n] - info[at] >= MIN_WINDOW_INFO
                    && !table.get_or_insert(hash, found.len() as u32).1
                {
                    found.push(Window { hash, first: items[at] });
                }
            });
        }
    }
    (table, found)
}

/// The windows of `wanted` that occur at least twice within paragraphs.
fn repeated<'a>(
    paragraphs: impl Iterator<Item = &'a [u32]>,
    wanted: Vec<Window>,
    marks: &mut Vec<bool>,
    bound: usize,
) -> Vec<Window> {
    if wanted.is_empty() {
        return wanted;
    }
    if marks.len() < bound {
        marks.resize(bound, false);
    }
    let slot = |v: u32| v.rotate_left(1) as usize;
    let mut table = KeyTable::with_capacity(wanted.len());
    for (i, w) in wanted.iter().enumerate() {
        table.get_or_insert(w.hash, i as u32);
        marks[slot(w.first)] = true;
    }
    let mut counts = vec![0u8; wanted.len()];
    for p in paragraphs {
        for (at, &first) in p.iter().enumerate() {
            if marks[slot(first)] {
                windows_at(&p[at..], |_, hash| {
                    if let Some(i) = table.get(hash) {
                        counts[i as usize] = counts[i as usize].saturating_add(1);
                    }
                });
            }
        }
    }
    for w in &wanted {
        marks[slot(w.first)] = false;
    }
    wanted.into_iter().zip(counts).filter(|&(_, n)| n > 1).map(|(w, _)| w).collect()
}

/// Maximal runs of unmatched residual tokens which are adjacent in the page and
/// share a paragraph, as ranges of residual positions.
fn unmatched_runs(rev: &Revision, partner: &[u32]) -> Vec<Span> {
    let mut runs = Vec::new();
    let mut lens = rev.paragraphs[1].iter();
    let mut paragraph_end = rev.values[0].len();
    let mut run = 0;
    let mut next = usize::MAX;
    for (k, &at) in rev.residual.iter().enumerate() {
        let at = at as usize;
        let mut broken = at != next || partner[k] != NONE;
        while at >= paragraph_end {
            let Some(&len) = lens.next() else { break };
            paragraph_end += len as usize;
            broken = true;
        }
        if broken {
            runs.push((run, k));
            run = k;
        }
        next = at + 1;
        if partner[k] != NONE {
            run = k + 1;
        }
    }
    runs.push((run, rev.residual.len()));
    runs.retain(|&(start, end)| end >= start + SHORTEST_WINDOW);
    runs
}

/// A complete revision with contextual keys.
struct Document {
    values: Vec<StrId>,
    keys: Vec<Key>,
    info: Vec<u32>,
    /// Token range of each paragraph.
    paragraphs: Vec<Span>,
    /// Paragraphs that contain residual tokens.
    targets: Vec<usize>,
}

impl Document {
    fn new(rev: &Revision, keys: &mut Keys, vocab: &Vocab) -> Self {
        let values = rev.values.concat();
        let mut k = Vec::new();
        keys.compute(&values, vocab, &mut k);
        let mut end = 0;
        let paragraphs: Vec<Span> = rev
            .paragraphs
            .iter()
            .flat_map(|part| part.iter())
            .map(|&len| {
                end += len as usize;
                (end - len as usize, end)
            })
            .collect();
        let mut targets: Vec<usize> = Vec::new();
        let mut rest = rev.residual;
        while let Some(&at) = rest.first() {
            let p = paragraphs.partition_point(|&(_, end)| end <= at as usize);
            targets.push(p);
            rest = &rest[rest.partition_point(|&at| (at as usize) < paragraphs[p].1)..];
        }
        let info = super::moves::informative_prefix(&values, vocab);
        Self { values, keys: k, info, paragraphs, targets }
    }

    fn key_paragraphs(&self) -> impl Iterator<Item = &[u32]> {
        self.paragraphs.iter().map(|&(start, end)| &self.keys[start..end])
    }

    /// Call `f(paragraph, position in paragraph, length, hash)` for each anchor
    /// window that begins with an item for which `wanted` holds.
    fn anchors(
        &self,
        paragraphs: impl Iterator<Item = usize>,
        wanted: impl Fn(Key) -> bool,
        mut f: impl FnMut(usize, usize, usize, u64),
    ) {
        for p in paragraphs {
            let (start, end) = self.paragraphs[p];
            for at in start..end {
                if wanted(self.keys[at]) {
                    anchors_at(&self.keys[at..end], |n, hash| {
                        if self.info[at + n] - self.info[at] >= MIN_ANCHOR_INFO {
                            f(p, at - start, n, hash);
                        }
                    });
                }
            }
        }
    }
}

/// A passage shared by a paragraph pair, in paragraph-relative positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Anchor {
    prev: Span,
    curr: Span,
    info: u32,
}

/// Informative tokens, then all tokens.
type Score = (u32, usize);

/// `_compact_structural_anchor_chains`: for each paragraph pair, the heaviest
/// chain of passages which are unique in both revisions and keep their order.
/// Only pairs that involve a paragraph with residual tokens are of interest.
fn anchor_chains(
    prev: &Document,
    curr: &Document,
    marks: &mut Vec<bool>,
    bound: usize,
) -> BTreeMap<(usize, usize), (Vec<Anchor>, Score)> {
    #[derive(Clone, Copy, PartialEq)]
    enum Seen {
        Never,
        Once(usize, usize),
        Often,
    }
    impl Seen {
        fn add(&mut self, p: usize, at: usize) {
            *self = if *self == Seen::Never { Seen::Once(p, at) } else { Seen::Often };
        }
    }

    if marks.len() < bound {
        marks.resize(bound, false);
    }
    let slot = |key: Key| key.rotate_left(1) as usize;
    let mut table = KeyTable::default();
    let mut seen: Vec<(Seen, Seen, usize)> = Vec::new();
    let mut firsts = Vec::new();
    for doc in [prev, curr] {
        doc.anchors(
            doc.targets.iter().copied(),
            |_| true,
            |p, at, n, hash| {
                if !table.get_or_insert(hash, seen.len() as u32).1 {
                    seen.push((Seen::Never, Seen::Never, n));
                    let first = doc.keys[doc.paragraphs[p].0 + at];
                    if !std::mem::replace(&mut marks[slot(first)], true) {
                        firsts.push(first);
                    }
                }
            },
        );
    }
    prev.anchors(
        0..prev.paragraphs.len(),
        |k| marks[slot(k)],
        |p, at, _, hash| {
            if let Some(i) = table.get(hash) {
                seen[i as usize].0.add(p, at);
            }
        },
    );
    curr.anchors(
        0..curr.paragraphs.len(),
        |k| marks[slot(k)],
        |p, at, _, hash| {
            if let Some(i) = table.get(hash) {
                seen[i as usize].1.add(p, at);
            }
        },
    );
    for first in firsts {
        marks[slot(first)] = false;
    }

    // Join overlapping and touching anchors on the same diagonal.
    let mut raw: Vec<((usize, usize), isize, Span)> = seen
        .iter()
        .filter_map(|&(a, b, n)| match (a, b) {
            (Seen::Once(p, i), Seen::Once(c, j)) => Some(((p, c), i as isize - j as isize, (i, i + n))),
            _ => None,
        })
        .collect();
    raw.sort_unstable();
    let mut merged: Vec<((usize, usize), isize, Span)> = Vec::new();
    for (pair, diagonal, (start, end)) in raw {
        match merged.last_mut() {
            Some(last) if last.0 == pair && last.1 == diagonal && start <= last.2.1 => {
                last.2.1 = last.2.1.max(end);
            }
            _ => merged.push((pair, diagonal, (start, end))),
        }
    }
    let mut by_pair: BTreeMap<(usize, usize), Vec<Anchor>> = BTreeMap::new();
    for (pair, diagonal, (start, end)) in merged {
        let base = prev.paragraphs[pair.0].0;
        by_pair.entry(pair).or_default().push(Anchor {
            prev: (start, end),
            curr: (start.wrapping_add_signed(-diagonal), end.wrapping_add_signed(-diagonal)),
            info: prev.info[base + end] - prev.info[base + start],
        });
    }
    by_pair.into_iter().map(|(pair, anchors)| (pair, heaviest_chain(anchors))).collect()
}

fn heaviest_chain(mut anchors: Vec<Anchor>) -> (Vec<Anchor>, Score) {
    anchors.sort_unstable();
    let mut best: Vec<(Score, Option<usize>)> = Vec::with_capacity(anchors.len());
    for (i, a) in anchors.iter().enumerate() {
        let len = a.prev.1 - a.prev.0;
        let mut top = ((a.info, len), None);
        for (j, b) in anchors[..i].iter().enumerate() {
            if b.prev.1 <= a.prev.0 && b.curr.1 <= a.curr.0 {
                let score = (best[j].0.0 + a.info, best[j].0.1 + len);
                if score > top.0 {
                    top = (score, Some(j));
                }
            }
        }
        best.push(top);
    }
    let last = (0..anchors.len()).max_by_key(|&i| {
        (best[i].0, std::cmp::Reverse(anchors[i].prev.0), std::cmp::Reverse(anchors[i].curr.0))
    });
    let mut chain = Vec::new();
    let mut at = last;
    while let Some(i) = at {
        chain.push(anchors[i]);
        at = best[i].1;
    }
    chain.reverse();
    (chain, last.map_or((0, 0), |i| best[i].0))
}

/// `_unique_best_structural_pairs`: pairs in which each paragraph is the other's
/// clear favourite. A paragraph with a second serious contender was split or
/// merged and has no single counterpart.
fn certified_pairs(chains: &BTreeMap<(usize, usize), (Vec<Anchor>, Score)>) -> Vec<(usize, usize)> {
    let mut by_prev: BTreeMap<usize, Vec<(Score, usize)>> = BTreeMap::new();
    let mut by_curr: BTreeMap<usize, Vec<(Score, usize)>> = BTreeMap::new();
    for (&(p, c), &(_, score)) in chains {
        by_prev.entry(p).or_default().push((score, c));
        by_curr.entry(c).or_default().push((score, p));
    }
    let favourite = |entries: &mut Vec<(Score, usize)>| {
        entries.sort_unstable_by(|a, b| b.cmp(a));
        match entries[..] {
            [first, second, ..] if first.0 == second.0 || second.0.0 >= MIN_PAIR_INFO => None,
            [first, ..] => Some(first.1),
            [] => None,
        }
    };
    let for_prev: BTreeMap<_, _> = by_prev.iter_mut().map(|(&p, e)| (p, favourite(e))).collect();
    let for_curr: BTreeMap<_, _> = by_curr.iter_mut().map(|(&c, e)| (c, favourite(e))).collect();
    chains.keys().copied().filter(|&(p, c)| for_prev[&p] == Some(c) && for_curr[&c] == Some(p)).collect()
}

/// `_lcs_token_pairs`: the order-preserving alignment with the most matches,
/// then the fewest separate runs, the most informative matches and the least
/// displacement. Full ties go to the earlier alignment.
fn align(prev: &[Key], curr: &[Key], both_informative: impl Fn(usize, usize) -> bool) -> Vec<(usize, usize)> {
    const MATCHED: u8 = 1; // How the matched state here was reached.
    const FROM_PREV: u8 = 2; // The gapped state skipped a token of `prev` ...
    const AFTER_MATCH: u8 = 4; // ... right after a match.
    /// `matches << 40 - runs << 20 + informative`, then minus displacement.
    type Value = (i64, i64);
    const IMPOSSIBLE: Value = (i64::MIN / 2, 0);

    let (rows, columns) = (prev.len() + 1, curr.len() + 1);
    if rows == 1 || columns == 1 || prev.len() * curr.len() > MAX_GAP_CELLS {
        return Vec::new();
    }
    let (row_scale, column_scale) = ((curr.len() - 1).max(1), (prev.len() - 1).max(1));
    let mut back = vec![0u8; rows * columns];
    let mut above = vec![(IMPOSSIBLE, IMPOSSIBLE); columns]; // (matched, gapped)
    let mut row = above.clone();
    // On a tie the gapped state already contains an earlier match.
    let best = |(matched, gapped): (Value, Value)| {
        if matched > gapped { (matched, AFTER_MATCH) } else { (gapped, 0) }
    };
    for i in 0..rows {
        for j in 0..columns {
            let mut step = 0;
            let mut gapped = IMPOSSIBLE;
            if i == 0 && j == 0 {
                gapped = (0, 0);
            }
            if j > 0 {
                let (value, state) = best(row[j - 1]);
                gapped = value;
                step = state;
            }
            if i > 0 {
                let (value, state) = best(above[j]);
                if j == 0 || value >= gapped {
                    gapped = value;
                    step = FROM_PREV | state;
                }
            }
            let mut matched = IMPOSSIBLE;
            if i > 0 && j > 0 && prev[i - 1] == curr[j - 1] {
                let (extended, started) = above[j - 1];
                let started = (started.0 - (1 << 20), started.1);
                let informative = i64::from(both_informative(i - 1, j - 1));
                let displacement = ((i - 1) * row_scale).abs_diff((j - 1) * column_scale) as i64;
                let from = if extended >= started {
                    step |= MATCHED;
                    extended
                } else {
                    started
                };
                matched = (from.0 + (1 << 40) + informative, from.1 - displacement);
            }
            back[i * columns + j] = step;
            row[j] = (matched, gapped);
        }
        std::mem::swap(&mut above, &mut row);
    }

    let mut pairs = Vec::new();
    let (mut i, mut j) = (rows - 1, columns - 1);
    let mut matched = best(above[j]).1 != 0;
    while i > 0 || j > 0 {
        let step = back[i * columns + j];
        if matched {
            i -= 1;
            j -= 1;
            pairs.push((i, j));
            matched = step & MATCHED != 0;
        } else {
            matched = step & AFTER_MATCH != 0;
            if step & FROM_PREV != 0 {
                i -= 1;
            } else {
                j -= 1;
            }
        }
    }
    pairs.reverse();
    pairs
}

/// `_compact_structural_run_has_boundary_context`: enough informative tokens,
/// and no markup construct cut in half.
fn well_formed(prev_gap: &[StrId], curr_gap: &[StrId], run: &[(usize, usize)], vocab: &Vocab) -> bool {
    let informative: Vec<usize> = (0..run.len())
        .filter(|&k| vocab.informative(prev_gap[run[k].0]) && vocab.informative(curr_gap[run[k].1]))
        .collect();
    match informative[..] {
        [first, _, last] if first == 0 || last + 1 == run.len() => return false,
        [] | [_] | [_, _] => return false,
        _ => {}
    }
    let (first, last) = (run[0], run[run.len() - 1]);
    // A run that opens a template field must reach the end of its value.
    let cuts_field = |gap: &[StrId], from: usize, to: usize| {
        gap[from] == PIPE
            && gap[from + 1..=to].contains(&EQUALS)
            && gap.get(to + 1).is_some_and(|&t| t != PIPE && t != CLOSE_TEMPLATE)
    };
    if cuts_field(prev_gap, first.0, last.0) || cuts_field(curr_gap, first.1, last.1) {
        return false;
    }
    let values = &curr_gap[first.1..=last.1];
    let opening = values.iter().take_while(|&&t| t == EQUALS).count();
    let closing = values.iter().rev().take_while(|&&t| t == EQUALS).count();
    if (opening >= 2) != (closing >= 2) || (opening >= 2 && opening != closing) {
        return false;
    }
    let mut stack = Vec::new();
    for &t in values {
        match t {
            OPEN_TEMPLATE | OPEN_LINK | LESS_THAN => stack.push(t),
            // Each closing token directly follows its opening one in the vocabulary.
            CLOSE_TEMPLATE | CLOSE_LINK | GREATER_THAN if stack.pop() != Some(t - 1) => return false,
            _ => {}
        }
    }
    stack.is_empty()
}

/// Residual tokens of `rev` that make up `span`, if all of it is residual.
fn residual_span(rev: &Revision, start: usize, len: usize) -> Option<usize> {
    let k = rev.residual.partition_point(|&at| (at as usize) < start);
    let part = rev.residual.get(k..k + len)?;
    (part[0] as usize == start && part[len - 1] as usize == start + len - 1).then_some(k)
}

/// `_propose_structural_word_matches`
pub fn propose(
    r: &Residual,
    prev: &Revision,
    curr: &Revision,
    keys: &mut Keys,
    ledger: &mut Ledger,
    s: &mut StructuralScratch,
) {
    // Something short must be unmatched on both sides, and repeated in both
    // revisions. This settles nearly every edit without looking any further.
    let prev_runs = unmatched_runs(prev, &ledger.curr_for_prev);
    let curr_runs = unmatched_runs(curr, &ledger.prev_for_curr);
    if prev_runs.is_empty() || curr_runs.is_empty() {
        return;
    }
    let (table, _) = collect_windows(r.prev, &r.prev_info, &prev_runs);
    let (_, mut shared) = collect_windows(r.curr, &r.curr_info, &curr_runs);
    shared.retain(|w| table.get(w.hash).is_some());
    let bound = keys.slot_bound(r.vocab);
    let shared = repeated(prev.paragraphs(), shared, &mut s.marks, bound);
    if repeated(curr.paragraphs(), shared, &mut s.marks, bound).is_empty() {
        return;
    }

    let prev_doc = Document::new(prev, keys, r.vocab);
    let curr_doc = Document::new(curr, keys, r.vocab);
    let bound = keys.slot_bound(r.vocab);
    let chains = anchor_chains(&prev_doc, &curr_doc, &mut s.marks, bound);

    struct Gap {
        support: u32,
        prev: Span,
        curr: Span,
        shared: Vec<Window>,
    }
    let mut gaps = Vec::new();
    for pair in certified_pairs(&chains) {
        let (chain, score) = &chains[&pair];
        if score.0 < MIN_PAIR_INFO {
            continue;
        }
        let (prev_start, prev_end) = prev_doc.paragraphs[pair.0];
        let (curr_start, curr_end) = curr_doc.paragraphs[pair.1];
        let mut from = (prev_start, curr_start);
        let ends = chain
            .iter()
            .map(|a| {
                (
                    (prev_start + a.prev.0, curr_start + a.curr.0),
                    (prev_start + a.prev.1, curr_start + a.curr.1),
                )
            })
            .chain([((prev_end, curr_end), (prev_end, curr_end))]);
        for (to, next) in ends {
            let (p, c) = ((from.0, to.0), (from.1, to.1));
            from = next;
            let (table, found) = collect_windows(&prev_doc.keys, &prev_doc.info, &residual_runs(prev, p));
            if found.is_empty() {
                continue;
            }
            let (_, mut shared) = collect_windows(&curr_doc.keys, &curr_doc.info, &residual_runs(curr, c));
            shared.retain(|w| table.get(w.hash).is_some());
            if !shared.is_empty() {
                gaps.push(Gap { support: score.0, prev: p, curr: c, shared });
            }
        }
    }
    let mut candidates: Vec<Window> = gaps.iter().flat_map(|g| g.shared.iter().copied()).collect();
    candidates.sort_unstable_by_key(|w| w.hash);
    candidates.dedup_by_key(|w| w.hash);
    let candidates = repeated(prev_doc.key_paragraphs(), candidates, &mut s.marks, bound);
    let ambiguous: HashSet<u64> = repeated(curr_doc.key_paragraphs(), candidates, &mut s.marks, bound)
        .into_iter()
        .map(|w| w.hash)
        .collect();

    for gap in gaps {
        if !gap.shared.iter().any(|w| ambiguous.contains(&w.hash)) {
            continue;
        }
        let prev_gap = &prev_doc.values[gap.prev.0..gap.prev.1];
        let curr_gap = &curr_doc.values[gap.curr.0..gap.curr.1];
        let pairs =
            align(&prev_doc.keys[gap.prev.0..gap.prev.1], &curr_doc.keys[gap.curr.0..gap.curr.1], |p, c| {
                r.vocab.informative(prev_gap[p]) && r.vocab.informative(curr_gap[c])
            });
        for run in pairs.chunk_by(|a, b| b.0 == a.0 + 1 && b.1 == a.1 + 1) {
            let informative = run.iter().filter(|p| r.vocab.informative(prev_gap[p.0])).count();
            if informative < MIN_RUN_INFO || !well_formed(prev_gap, curr_gap, run, r.vocab) {
                continue;
            }
            let start = gap.prev.0 + run[0].0;
            let end = start + run.len();
            let mut is_ambiguous = false;
            for at in start..end {
                windows_at(&prev_doc.keys[at..end], |n, hash| {
                    is_ambiguous |= prev_doc.info[at + n] - prev_doc.info[at] >= MIN_WINDOW_INFO
                        && ambiguous.contains(&hash);
                });
            }
            if !is_ambiguous {
                continue;
            }
            let (Some(p), Some(c)) = (
                residual_span(prev, start, run.len()),
                residual_span(curr, gap.curr.0 + run[0].1, run.len()),
            ) else {
                continue;
            };
            ledger.propose(
                (0..run.len()).map(|k| ((c + k) as u32, (p + k) as u32)),
                STRUCTURAL,
                gap.support + informative as u32,
            );
        }
    }
}

/// Maximal residual-only stretches of `span`, in page positions.
fn residual_runs(rev: &Revision, span: Span) -> Vec<Span> {
    let from = rev.residual.partition_point(|&at| (at as usize) < span.0);
    let to = rev.residual.partition_point(|&at| (at as usize) < span.1);
    rev.residual[from..to]
        .chunk_by(|a, b| a + 1 == *b)
        .map(|run| (run[0] as usize, run[0] as usize + run.len()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All order-preserving alignments, scored as the reference defines it.
    fn exhaustive(prev: &[u32], curr: &[u32]) -> (i64, i64, i64, i64) {
        fn go(
            prev: &[u32],
            curr: &[u32],
            i: usize,
            j: usize,
            last: Option<(usize, usize)>,
            score: (i64, i64, i64, i64),
            best: &mut (i64, i64, i64, i64),
        ) {
            *best = (*best).max(score);
            for a in i..prev.len() {
                for b in j..curr.len() {
                    if prev[a] == curr[b] {
                        let joined = last == Some((a.wrapping_sub(1), b.wrapping_sub(1)));
                        let d = (a * (curr.len() - 1).max(1)).abs_diff(b * (prev.len() - 1).max(1)) as i64;
                        let s = (
                            score.0 + 1,
                            score.1 - i64::from(!joined),
                            score.2 + i64::from(prev[a] > 1),
                            score.3 - d,
                        );
                        go(prev, curr, a + 1, b + 1, Some((a, b)), s, best);
                    }
                }
            }
        }
        let mut best = (0, 0, 0, 0);
        go(prev, curr, 0, 0, None, (0, 0, 0, 0), &mut best);
        best
    }

    #[test]
    fn alignment_is_optimal() {
        let mut seed = 3u64;
        for round in 0..2000usize {
            let mut random = |n: usize| -> Vec<u32> {
                (0..n)
                    .map(|_| {
                        seed = mix(seed, 77);
                        (seed >> 9) as u32 % 4
                    })
                    .collect()
            };
            let (prev, curr) = (random(1 + round % 7), random(1 + round % 6));
            let pairs = align(&prev, &curr, |p, _| prev[p] > 1);
            let mut score = (0, 0, 0, 0);
            for (k, &(a, b)) in pairs.iter().enumerate() {
                let joined = k > 0 && pairs[k - 1] == (a.wrapping_sub(1), b.wrapping_sub(1));
                assert_eq!(prev[a], curr[b]);
                score.0 += 1;
                score.1 -= i64::from(!joined);
                score.2 += i64::from(prev[a] > 1);
                score.3 -= (a * (curr.len() - 1).max(1)).abs_diff(b * (prev.len() - 1).max(1)) as i64;
            }
            assert_eq!(score, exhaustive(&prev, &curr), "{prev:?} {curr:?} {pairs:?}");
        }
    }
}
