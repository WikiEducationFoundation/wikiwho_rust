//! Which tokens of an edited passage are the old ones?
//!
//! [`Matcher::run`] is the reference's `_match_word_sequences`. Its input are
//! the *residual* tokens: those of all sentences that changed, in both the
//! previous and the current revision. Several passes propose matches between
//! them, each with its own confidence, and a [`Ledger`] settles the conflicts.

mod keys;
mod ledger;
mod moves;
mod occurrences;
mod sequence;
mod structural;

use crate::vocab::{
    CLOSE_COMMENT, CLOSE_LINK, CLOSE_TEMPLATE, OPEN_COMMENT, OPEN_LINK, OPEN_TEMPLATE, StrId, Vocab,
};
use keys::{Key, Keys};
pub use ledger::NONE;
use ledger::{EDGE, LOCAL, Ledger, Pair, SEQUENCE};
use moves::{FullTexts, informative_prefix};
use occurrences::{Occurrences, TextIndex};
use sequence::{Block, NearestScratch, SequenceScratch, matching_blocks, nearest};
use structural::StructuralScratch;

/// Above this many equal token pairs, alignment gives way to nearest-neighbour
/// matching over the whole passage.
const MAX_SEQUENCE_PAIRS: usize = 200_000;
/// Largest replaced region (in token pairs) in which leftovers are matched to
/// their nearest neighbours.
const MAX_LOCAL_PAIRS: usize = 10_000;
const MIN_DRIFT: usize = 50;
const DRIFT_RATIO: f64 = 0.10;
/// After a pure deletion of at least this many tokens ...
const STALE_REWRITE: usize = 24;
/// ... short words within this distance behind it are not carried over.
const STALE_WINDOW: usize = 64;

/// Half-open range.
type Span = (usize, usize);

/// A complete revision, in the three parts "before the edited region", "edited
/// region" and "after it".
#[derive(Debug, Clone, Copy, Default)]
pub struct Revision<'a> {
    /// Token strings in document order.
    pub values: [&'a [StrId]; 3],
    /// Number of tokens of each paragraph.
    pub paragraphs: [&'a [u32]; 3],
    /// Positions of the residual tokens in the revision, ascending. They all
    /// lie in the middle part.
    pub residual: &'a [u32],
}

impl<'a> Revision<'a> {
    fn paragraphs(&self) -> impl Iterator<Item = &'a [StrId]> {
        self.values.into_iter().zip(self.paragraphs).flat_map(|(mut values, lens)| {
            lens.iter().map(move |&len| {
                let (paragraph, rest) = values.split_at(len as usize);
                values = rest;
                paragraph
            })
        })
    }
}

/// Everything [`Matcher::run`] looks at.
#[derive(Clone, Copy)]
pub struct Input<'a> {
    pub vocab: &'a Vocab,
    /// Residual token strings.
    pub prev: &'a [StrId],
    pub curr: &'a [StrId],
    pub prev_revision: Revision<'a>,
    pub curr_revision: Revision<'a>,
    /// The current wikitext tokenized as a whole, which differs in corner cases
    /// from tokenizing its sentences one by one. Same three parts.
    pub curr_text: [&'a [StrId]; 3],
    /// Whether each residual token of `prev` was new in the previous revision.
    pub prev_is_new: &'a dyn Fn(usize) -> bool,
}

/// Residual tokens with their keys.
struct Residual<'a> {
    vocab: &'a Vocab,
    prev: &'a [StrId],
    curr: &'a [StrId],
    prev_keys: Vec<Key>,
    curr_keys: Vec<Key>,
    /// Informative tokens before each position.
    prev_info: Vec<u32>,
    curr_info: Vec<u32>,
}

/// Matching state that outlives a single revision: interned keys and buffers.
#[derive(Default)]
pub struct Matcher {
    keys: Keys,
    ledger: Ledger,
    in_curr: Occurrences,
    texts: (TextIndex, TextIndex),
    sequence: SequenceScratch,
    nearest: NearestScratch,
    structural: StructuralScratch,
    blocks: Vec<Block>,
    pairs: Vec<Pair>,
}

impl std::fmt::Debug for Matcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Matcher").finish_non_exhaustive()
    }
}

impl Matcher {
    /// Find, for each residual token of the current revision, the residual token
    /// of the previous one it continues, or [`NONE`].
    pub fn run(&mut self, input: &Input, matches: &mut Vec<u32>) {
        self.settle(input);
        std::mem::swap(matches, &mut self.ledger.prev_for_curr);
    }

    /// Leaves the result in the ledger.
    fn settle(&mut self, input: &Input) {
        let vocab = input.vocab;
        let (mut prev_keys, mut curr_keys) = (Vec::new(), Vec::new());
        self.keys.compute(input.prev, vocab, &mut prev_keys);
        self.keys.compute(input.curr, vocab, &mut curr_keys);
        let (prev_len, curr_len) = (input.prev.len(), input.curr.len());
        let (prefix, suffix) = common_edges(input.prev, input.curr, &prev_keys, &curr_keys);
        let ledger = &mut self.ledger;
        ledger.reset(prev_len, curr_len);
        ledger.propose((0..prefix as u32).map(|i| (i, i)), EDGE, 0);
        ledger.propose(
            (0..suffix).map(|i| ((curr_len - suffix + i) as u32, (prev_len - suffix + i) as u32)),
            EDGE,
            0,
        );
        let prev_mid = (prefix, prev_len - suffix);
        let curr_mid = (prefix, curr_len - suffix);
        if prev_mid.0 == prev_mid.1 || curr_mid.0 == curr_mid.1 {
            // Pure insertion or deletion. The passes below need something
            // unmatched on both sides and could only confirm the edges.
            if curr_len == prefix + suffix && prev_len >= prefix + suffix + STALE_REWRITE {
                drop_stale_words(input, prefix, &mut ledger.prev_for_curr);
            }
            return;
        }

        let r = Residual {
            vocab,
            prev: input.prev,
            curr: input.curr,
            prev_info: informative_prefix(input.prev, vocab),
            curr_info: informative_prefix(input.curr, vocab),
            prev_keys,
            curr_keys,
        };
        let bound = self.keys.slot_bound(vocab);
        let max_drift = MIN_DRIFT
            .max((DRIFT_RATIO * (prev_mid.1 - prev_mid.0).max(curr_mid.1 - curr_mid.0) as f64) as usize);
        let prev_slice = &r.prev_keys[prev_mid.0..prev_mid.1];
        let curr_slice = &r.curr_keys[curr_mid.0..curr_mid.1];
        self.in_curr.build(curr_slice.iter().map(|k| k.rotate_left(1)), bound);
        let estimate: usize = prev_slice.iter().map(|k| self.in_curr.get(k.rotate_left(1)).len()).sum();
        // Regions the alignment replaced, deleted or inserted.
        let (mut prev_spans, mut curr_spans): (Vec<Span>, Vec<Span>) = Default::default();
        let mut local = |ledger: &mut Ledger, prev: Span, curr: Span| {
            nearest(
                &r.prev_keys[prev.0..prev.1],
                &r.curr_keys[curr.0..curr.1],
                prev.0,
                curr.0,
                max_drift,
                bound,
                &mut self.nearest,
                &mut self.pairs,
            );
            ledger.propose(self.pairs.iter().copied(), LOCAL, 0);
        };
        if estimate <= MAX_SEQUENCE_PAIRS {
            matching_blocks(prev_slice, curr_slice, &self.in_curr, &mut self.sequence, &mut self.blocks);
            let end = Block { a: prev_slice.len() as u32, b: curr_slice.len() as u32, len: 0 };
            let (mut p, mut c) = (prev_mid.0, curr_mid.0);
            for block in self.blocks.iter().copied().chain([end]) {
                let (a, b) = (prev_mid.0 + block.a as usize, curr_mid.0 + block.b as usize);
                if p < a {
                    prev_spans.push((p, a));
                }
                if c < b {
                    curr_spans.push((c, b));
                }
                if p < a && c < b && (a - p) * (b - c) <= MAX_LOCAL_PAIRS {
                    local(ledger, (p, a), (c, b));
                }
                ledger.propose((0..block.len).map(|k| (b as u32 + k, a as u32 + k)), SEQUENCE, 0);
                (p, c) = (a + block.len as usize, b + block.len as usize);
            }
        } else {
            prev_spans.push(prev_mid);
            curr_spans.push(curr_mid);
            local(ledger, prev_mid, curr_mid);
        }

        let mut texts = FullTexts {
            prev: input.prev_revision.values,
            curr: input.curr_text,
            index: &mut self.texts,
            bound: vocab.len(),
            ready: false,
        };
        moves::moved_runs(&r, ledger, &mut texts, &prev_spans, &curr_spans);
        moves::numeric_fields(&r, ledger, &mut texts, &prev_spans, &curr_spans);
        moves::respaced_templates(&r, &self.keys, ledger, &mut texts);
        moves::link_boundaries(&r, ledger);
        structural::propose(
            &r,
            &input.prev_revision,
            &input.curr_revision,
            &mut self.keys,
            ledger,
            &mut self.structural,
        );
        ledger.resolve();
    }
}

/// Lengths of the common prefix and suffix. Neither may end inside a template,
/// link or comment that continues beyond it, so that contextual matching sees
/// the construct as a whole.
fn common_edges(prev: &[StrId], curr: &[StrId], prev_keys: &[Key], curr_keys: &[Key]) -> (usize, usize) {
    let equal = prev_keys.iter().zip(curr_keys).take_while(|(a, b)| a == b).count();
    let prefix = roll_back_prefix(prev, equal).min(roll_back_prefix(curr, equal));
    let suffix = prev_keys[prefix..]
        .iter()
        .rev()
        .zip(curr_keys[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    if suffix == 0 {
        return (prefix, 0);
    }
    let drop = suffix_drop(prev, prev.len() - suffix).max(suffix_drop(curr, curr.len() - suffix));
    (prefix, suffix - drop.min(suffix))
}

/// What a markup token does, if it opens or closes one of three constructs.
#[derive(Clone, Copy)]
enum Bracket {
    Open(usize),
    Close(usize),
}

fn bracket(token: StrId) -> Option<Bracket> {
    // Opening and closing tokens alternate at the start of the vocabulary.
    const _: () = assert!(
        OPEN_TEMPLATE == 0
            && CLOSE_TEMPLATE == 1
            && OPEN_LINK == 2
            && CLOSE_LINK == 3
            && OPEN_COMMENT == 4
            && CLOSE_COMMENT == 5
    );
    let kind = token as usize / 2;
    match token {
        OPEN_TEMPLATE | OPEN_LINK | OPEN_COMMENT => Some(Bracket::Open(kind)),
        CLOSE_TEMPLATE | CLOSE_LINK | CLOSE_COMMENT => Some(Bracket::Close(kind)),
        _ => None,
    }
}

/// Constructs that are open at some point (`_construct_stack_at`).
#[derive(Default)]
struct OpenConstructs {
    /// Kind and position.
    stack: Vec<(usize, usize)>,
    /// How many there are of each kind.
    counts: [usize; 3],
}

impl OpenConstructs {
    /// Continue with `tokens[range]`.
    fn advance(&mut self, tokens: &[StrId], range: std::ops::Range<usize>) {
        for i in range {
            match bracket(tokens[i]) {
                Some(Bracket::Open(kind)) => {
                    self.stack.push((kind, i));
                    self.counts[kind] += 1;
                }
                // Closes the last one of its kind and everything opened in it.
                Some(Bracket::Close(kind)) if self.counts[kind] > 0 => {
                    while self.pop().is_some_and(|(popped, _)| popped != kind) {}
                }
                _ => {}
            }
        }
    }

    fn pop(&mut self) -> Option<(usize, usize)> {
        let top = self.stack.pop();
        if let Some((kind, _)) = top {
            self.counts[kind] -= 1;
        }
        top
    }
}

/// `_construct_end_after_boundary`: where a construct that is open at `start`
/// ends.
fn construct_end(tokens: &[StrId], start: usize, kind: usize) -> Option<usize> {
    let mut depth = 1;
    for (i, &t) in tokens.iter().enumerate().skip(start) {
        match bracket(t) {
            Some(Bracket::Open(k)) if k == kind => depth += 1,
            Some(Bracket::Close(k)) if k == kind => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn roll_back_prefix(tokens: &[StrId], mut len: usize) -> usize {
    let mut open = OpenConstructs::default();
    open.advance(tokens, 0..len);
    // Going backwards from the end: how many constructs of each kind are open at
    // `at`, plus an unknown constant, and the lowest such number after it. If
    // that is lower, the innermost one ends somewhere.
    let (mut depth, mut lowest, mut at) = ([0i64; 3], [0i64; 3], tokens.len());
    while let Some((kind, start)) = open.pop() {
        while at > len {
            at -= 1;
            match bracket(tokens[at]) {
                Some(Bracket::Open(k)) => {
                    lowest[k] = lowest[k].min(depth[k]);
                    depth[k] -= 1;
                }
                Some(Bracket::Close(k)) => {
                    lowest[k] = lowest[k].min(depth[k]);
                    depth[k] += 1;
                }
                None => {}
            }
        }
        if lowest[kind] >= depth[kind] {
            break;
        }
        len = start;
    }
    len
}

fn suffix_drop(tokens: &[StrId], start: usize) -> usize {
    let mut open = OpenConstructs::default();
    open.advance(tokens, 0..start);
    let mut boundary = start;
    while let Some(&(kind, _)) = open.stack.last() {
        let Some(end) = construct_end(tokens, boundary, kind) else { break };
        open.advance(tokens, boundary..end);
        boundary = end;
    }
    boundary - start
}

/// `_demote_stale_suffix_edge_matches`: behind a large pure deletion, short old
/// words at the start of the unchanged rest are more likely to be glue that was
/// written anew.
fn drop_stale_words(input: &Input, suffix_start: usize, prev_for_curr: &mut [u32]) {
    let window = prev_for_curr.iter_mut().zip(input.curr).skip(suffix_start).take(STALE_WINDOW);
    for (prev, &token) in window {
        if input.vocab.low_authorship(token) && !(input.prev_is_new)(*prev as usize) {
            *prev = NONE;
        }
    }
}
