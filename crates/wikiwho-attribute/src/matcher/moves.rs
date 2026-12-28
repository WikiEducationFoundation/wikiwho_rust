//! Recovery passes for text that the order-preserving alignment cannot match:
//! moved runs, renamed template fields and edited links.

use std::collections::HashSet;

use super::keys::{Key, Keys};
use super::ledger::{LINK_BOUNDARY, Ledger, MOVED, NONE};
use super::occurrences::TextIndex;
use super::{Residual, Span};
use crate::hash::{KeyTable, hash_ids};
use crate::vocab::{CLOSE_LINK, EQUALS, OPEN_LINK, PIPE, StrId, Vocab, punctuation_id};

const NGRAM_SIZES: [usize; 5] = [10, 8, 6, 4, 3];
const MAX_NGRAM: usize = 10;
const MIN_INFO: usize = 3;
const MIN_ANCHOR_INFO: usize = 4;
const MIN_RECOVERABLE: usize = 24;
const MIN_LINK_WINDOW: usize = 6;
const MAX_WINDOWS: usize = 300_000;
const UNDERSCORE: StrId = punctuation_id(b'_');

/// The two complete revisions, indexed the first time something is counted.
pub struct FullTexts<'a> {
    pub prev: [&'a [StrId]; 3],
    pub curr: [&'a [StrId]; 3],
    pub index: &'a mut (TextIndex, TextIndex),
    pub bound: usize,
    pub ready: bool,
}

impl FullTexts<'_> {
    fn get(&mut self) -> &(TextIndex, TextIndex) {
        if !self.ready {
            self.index.0.build(self.prev, self.bound);
            self.index.1.build(self.curr, self.bound);
            self.ready = true;
        }
        self.index
    }

    /// Whether `needle` occurs exactly once in each revision.
    fn unique(&mut self, needle: &[StrId]) -> bool {
        let (prev, curr) = self.get();
        prev.unique(needle) && curr.unique(needle)
    }
}

/// `prefix[i]` is the number of informative tokens before `i`.
pub fn informative_prefix(tokens: &[StrId], vocab: &Vocab) -> Vec<u32> {
    let mut total = 0;
    let mut prefix = Vec::with_capacity(tokens.len() + 1);
    prefix.push(0);
    for &t in tokens {
        total += u32::from(vocab.informative(t));
        prefix.push(total);
    }
    prefix
}

/// Start positions of `(prev, curr)` windows whose content occurs exactly once
/// among the windows of either side.
fn unique_ngrams(prev: (&[Key], &[u32]), curr: (&[Key], &[u32]), n: usize) -> Vec<(u32, u32)> {
    const MANY: u32 = NONE - 1;
    if prev.1.is_empty() || curr.1.is_empty() {
        return Vec::new();
    }
    let hash = |keys: &[Key], at: u32| hash_ids(&keys[at as usize..at as usize + n]);
    let swap = curr.1.len() < prev.1.len();
    let (small, large) = if swap { (curr, prev) } else { (prev, curr) };
    let mut table = KeyTable::with_capacity(small.1.len());
    let mut found: Vec<(u32, u32)> = Vec::with_capacity(small.1.len());
    for &at in small.1 {
        let (i, seen) = table.get_or_insert(hash(small.0, at), found.len() as u32);
        if seen {
            found[i as usize].0 = MANY;
        } else {
            found.push((at, NONE));
        }
    }
    for &at in large.1 {
        if let Some(i) = table.get(hash(large.0, at)) {
            let other = &mut found[i as usize].1;
            *other = if *other == NONE { at } else { MANY };
        }
    }
    found.retain(|&(a, b)| a < MANY && b < MANY);
    if swap {
        for pair in &mut found {
            *pair = (pair.1, pair.0);
        }
    }
    found
}

/// Starts of all `n`-token windows with enough lexical content which lie in one
/// of `spans` and cover only tokens for which `free` holds.
fn windows(spans: &[Span], n: usize, info: &[u32], free: impl Fn(usize) -> bool) -> Vec<u32> {
    let mut out = Vec::new();
    for &(start, end) in spans {
        let mut run = start;
        for i in start..end {
            if !free(i) {
                run = i + 1;
            } else if i + 1 >= run + n && (info[i + 1] - info[i + 1 - n]) as usize >= MIN_INFO {
                out.push((i + 1 - n) as u32);
            }
        }
    }
    out
}

/// Longest stretch of informative tokens, the first one on a tie.
fn content_core<'a>(run: &'a [StrId], vocab: &Vocab) -> &'a [StrId] {
    let mut best: &[StrId] = &[];
    for part in run.split(|&t| !vocab.informative(t)) {
        if part.len() > best.len() {
            best = part;
        }
    }
    best
}

/// First link in `tokens`, if two informative tokens stand right before it and
/// at least two inside.
fn link_anchor(tokens: &[StrId], vocab: &Vocab) -> Option<usize> {
    let open = tokens.iter().position(|&t| t == OPEN_LINK)?;
    let close = open + 1 + tokens[open + 1..].iter().position(|&t| t == CLOSE_LINK)?;
    let inside = tokens[open + 1..close].iter().filter(|&&t| vocab.informative(t)).count();
    (open >= 2 && tokens[open - 2..open].iter().all(|&t| vocab.informative(t)) && inside >= 2).then_some(open)
}

/// Whether `core` follows a `| name =` opener within `run`.
fn follows_field_opener(run: &[StrId], core: &[StrId], vocab: &Vocab) -> bool {
    run.windows(core.len()).enumerate().any(|(start, w)| {
        if w != core || start < 3 || run[start - 1] != EQUALS {
            return false;
        }
        let name = run[..start - 1].iter().rev().take_while(|&&t| vocab.informative(t)).count();
        name > 0 && name < start - 1 && run[start - 2 - name] == PIPE
    })
}

/// `_copy_safe_moved_run`
fn copy_safe(run: &[StrId], vocab: &Vocab, texts: &mut FullTexts) -> bool {
    let core = content_core(run, vocab);
    if core.len() >= MIN_ANCHOR_INFO || (core.len() >= MIN_INFO && follows_field_opener(run, core, vocab)) {
        return texts.unique(core);
    }
    link_anchor(run, vocab).is_some() && texts.unique(run)
}

/// `_has_unique_link_move_window`
fn in_unique_link_window(run: &[StrId], at: usize, vocab: &Vocab, texts: &mut FullTexts) -> bool {
    for n in (MIN_LINK_WINDOW..=run.len().min(MAX_NGRAM)).rev() {
        for start in (at + 1).saturating_sub(n)..=at.min(run.len() - n) {
            let needle = &run[start..start + n];
            let Some(open) = link_anchor(needle, vocab) else { continue };
            if (start + open - 2..start + open).contains(&at) && texts.unique(needle) {
                return true;
            }
        }
    }
    false
}

/// `_unique_moved_run_coverage`: tokens inside some window of three to ten
/// tokens, at least three of them informative, that is unique in both texts.
fn unique_coverage(run: &[StrId], info: &[u32], texts: &mut FullTexts) -> Vec<bool> {
    let (prev, curr) = texts.get();
    let mut covered = vec![false; run.len()];
    let (mut in_prev, mut in_curr) = (Vec::new(), Vec::new());
    for start in 0..run.len() {
        let longest = (run.len() - start).min(MAX_NGRAM);
        let informative = |n: usize| (info[start + n] - info[start]) as usize >= MIN_INFO;
        let Some(shortest) = (MIN_INFO..=longest).find(|&n| informative(n)) else { continue };
        prev.find(&run[start..start + shortest], &mut in_prev);
        curr.find(&run[start..start + shortest], &mut in_curr);
        // Growing the window can only thin the matches out, so the longest
        // window that is still unique covers all shorter ones.
        let mut best = 0;
        let mut n = shortest;
        loop {
            if in_prev.is_empty() || in_curr.is_empty() {
                break;
            }
            if in_prev.len() == 1 && in_curr.len() == 1 {
                best = n;
            }
            if n == longest {
                break;
            }
            in_prev.retain(|&p| prev.token(p + n as u32) == Some(run[start + n]));
            in_curr.retain(|&p| curr.token(p + n as u32) == Some(run[start + n]));
            n += 1;
        }
        covered[start..start + best].fill(true);
    }
    covered
}

/// `_recover_moved_word_runs`
pub fn moved_runs(
    r: &Residual,
    ledger: &mut Ledger,
    texts: &mut FullTexts,
    prev_spans: &[Span],
    curr_spans: &[Span],
) {
    let recoverable = r.prev.len() + r.curr.len();
    if prev_spans.is_empty() || curr_spans.is_empty() || recoverable < MIN_RECOVERABLE {
        return;
    }
    let mut sizes = &NGRAM_SIZES[..];
    while sizes.len() > 2 && recoverable * sizes.len() > MAX_WINDOWS {
        sizes = &sizes[..sizes.len() - 1];
    }
    let mut checked = HashSet::new();
    let mut proposals = 0usize;
    // The run most recently looked at, and `proposals` at that time.
    let mut last = ((0, 0, 0), usize::MAX);
    for &n in sizes {
        // The spans hold nothing this certain before the first proposal.
        let mut locked = Vec::new();
        if proposals > 0 {
            locked.resize(r.prev.len(), false);
            for (&p, &confidence) in ledger.prev_for_curr.iter().zip(&ledger.confidence) {
                if p != NONE && confidence >= MOVED {
                    locked[p as usize] = true;
                }
            }
        }
        let prev_windows = windows(prev_spans, n, &r.prev_info, |i| locked.is_empty() || !locked[i]);
        let curr_windows = windows(curr_spans, n, &r.curr_info, |i| ledger.confidence[i] < MOVED);
        let mut candidates: Vec<_> =
            unique_ngrams((&r.prev_keys, &prev_windows), (&r.curr_keys, &curr_windows), n)
                .into_iter()
                .map(|(p, c)| (p.abs_diff(c), p as usize, c as usize))
                .collect();
        candidates.sort_unstable_by(|a, b| b.cmp(a));

        for (_, prev, curr) in candidates {
            let ((p, c, len), at) = last;
            if at == proposals && prev >= p && prev + n <= p + len && prev + c == curr + p {
                continue; // Extends to the same run again.
            }
            if (0..n).any(|k| !ledger.can_move(curr + k, prev + k)) {
                continue;
            }
            // _extend_moved_run
            let fits = |p: usize, c: usize| r.prev_keys[p] == r.curr_keys[c] && ledger.can_move(c, p);
            let left = (1..=prev.min(curr)).take_while(|&k| fits(prev - k, curr - k)).count();
            let room = (r.prev.len() - prev).min(r.curr.len() - curr);
            let right = (n..room).take_while(|&k| fits(prev + k, curr + k)).count();
            let (prev, curr, len) = (prev - left, curr - left, left + n + right);
            last = ((prev, curr, len), proposals);
            if !checked.insert((prev, curr, len)) {
                continue;
            }
            let run = &r.curr[curr..curr + len];
            if !copy_safe(run, r.vocab, texts) {
                continue;
            }
            let confidence = MOVED + (len - n).min(4) as u8;
            let has_core = content_core(run, r.vocab).len() >= MIN_INFO;
            let covered: Vec<bool> = if has_core {
                unique_coverage(run, &r.curr_info[curr..=curr + len], texts)
            } else {
                (0..len).map(|at| in_unique_link_window(run, at, r.vocab, texts)).collect()
            };
            for at in (0..len).filter(|&at| covered[at]) {
                ledger.propose([((curr + at) as u32, (prev + at) as u32)], confidence, 0);
                proposals += 1;
            }
        }
    }
}

/// `_template_field_before_content`: the tokens of `name` in `| name = value`,
/// and the name normalized to its letters without a trailing number.
fn field_before<'a>(tokens: &'a [StrId], value: usize, vocab: &Vocab) -> Option<(&'a [StrId], String)> {
    if value < 3 || tokens[value - 1] != EQUALS {
        return None;
    }
    let end = value - 1;
    let pipe = tokens[..end].iter().rposition(|&t| !vocab.informative(t) && t != UNDERSCORE)?;
    if tokens[pipe] != PIPE || pipe + 1 == end {
        return None;
    }
    let raw = &tokens[pipe + 1..end];
    let joined: String = raw.iter().filter(|&&t| vocab.informative(t)).map(|&t| vocab.get(t)).collect();
    let name = joined.trim_end_matches(|c: char| c.is_ascii_digit());
    (!name.is_empty()).then(|| (raw, name.to_owned()))
}

/// `_recover_unique_short_numeric_template_fields`
pub fn numeric_fields(
    r: &Residual,
    ledger: &mut Ledger,
    texts: &mut FullTexts,
    prev_spans: &[Span],
    curr_spans: &[Span],
) {
    const LEN: usize = 3;
    let maximal = |tokens: &[StrId], start: usize| {
        (start == 0 || !r.vocab.informative(tokens[start - 1]))
            && tokens.get(start + LEN).is_none_or(|&t| !r.vocab.informative(t))
    };
    let mut candidates = Vec::new();
    for &(start, end) in curr_spans.iter().filter(|s| s.1 - s.0 == LEN) {
        let value = &r.curr[start..end];
        if !maximal(r.curr, start)
            || !value.iter().all(|&t| r.vocab.informative(t))
            || !value.iter().any(|&t| r.vocab.has_digit(t))
            || ledger.confidence[start..end].iter().any(|&c| c >= MOVED)
        {
            continue;
        }
        if let Some(field) = field_before(r.curr, start, r.vocab) {
            candidates.push((start, value, field));
        }
    }
    for (curr, value, (raw, name)) in candidates {
        let mut at = r
            .prev
            .windows(LEN)
            .enumerate()
            .filter(|&(i, w)| w == value && maximal(r.prev, i))
            .map(|(i, _)| i);
        let (Some(prev), None) = (at.next(), at.next()) else { continue };
        let Some((prev_raw, prev_name)) = field_before(r.prev, prev, r.vocab) else { continue };
        if prev_name != name || prev_raw == raw {
            continue;
        }
        let unmatched: usize =
            prev_spans.iter().map(|&(a, b)| b.min(prev + LEN).saturating_sub(a.max(prev))).sum();
        let locked = (prev..prev + LEN).any(|p| {
            let c = ledger.curr_for_prev[p];
            c != NONE && ledger.confidence[c as usize] >= MOVED
        });
        if unmatched < LEN - 1 || locked || !texts.unique(value) {
            continue;
        }
        for k in 0..LEN {
            ledger.propose([((curr + k) as u32, (prev + k) as u32)], MOVED, 0);
        }
    }
}

/// `_recover_unique_template_field_words`: contents of templates whose name
/// only changed its spacing, which changes the keys of all their separators.
pub fn respaced_templates(r: &Residual, keys: &Keys, ledger: &mut Ledger, texts: &mut FullTexts) {
    if r.prev.len() + r.curr.len() < MIN_RECOVERABLE || !keys.has_spacing_change(&r.prev_keys, &r.curr_keys) {
        return;
    }
    let open = |tokens: &[StrId], partner: &[u32]| {
        tokens.iter().zip(partner).any(|(&t, &p)| p == NONE && r.vocab.informative(t))
    };
    if !open(r.prev, &ledger.curr_for_prev) || !open(r.curr, &ledger.prev_for_curr) {
        return;
    }
    let mut indexed = 0;
    for n in NGRAM_SIZES {
        // _raw_context_ngram_sizes
        let count = (r.prev.len() + 1).saturating_sub(n) + (r.curr.len() + 1).saturating_sub(n);
        if count == 0 {
            continue;
        }
        if indexed + count > MAX_WINDOWS {
            break;
        }
        indexed += count;
        let prev_windows = windows(&[(0, r.prev.len())], n, &r.prev_info, |_| true);
        let curr_windows = windows(&[(0, r.curr.len())], n, &r.curr_info, |_| true);
        let mut candidates: Vec<_> = unique_ngrams((r.prev, &prev_windows), (r.curr, &curr_windows), n)
            .into_iter()
            .map(|(p, c)| (p.abs_diff(c), p as usize, c as usize))
            .collect();
        candidates.sort_unstable_by(|a, b| b.cmp(a));
        for (_, prev, curr) in candidates {
            let respaced = |k: &usize| {
                r.curr[curr + k] == PIPE && keys.respaced(r.prev_keys[prev + k], r.curr_keys[curr + k])
            };
            let (Some(first), Some(last)) = ((0..n).find(respaced), (0..n).rev().find(respaced)) else {
                continue;
            };
            if first == last || !texts.unique(&r.curr[curr..curr + n]) {
                continue;
            }
            for k in first + 1..last {
                if r.vocab.informative(r.curr[curr + k])
                    && ledger.prev_for_curr[curr + k] == NONE
                    && ledger.curr_for_prev[prev + k] == NONE
                {
                    ledger.propose([((curr + k) as u32, (prev + k) as u32)], MOVED, 0);
                }
            }
        }
    }
}

/// Positions of an internal link without a label.
#[derive(Clone, Copy)]
struct PlainLink {
    open: usize,
    target_end: usize,
    close: usize,
}

/// `_link_spans`, minus the links with a label or an empty target, which
/// boundary recovery ignores. In order of their closing brackets.
fn plain_links(tokens: &[StrId]) -> Vec<PlainLink> {
    let mut links = Vec::new();
    let mut stack = Vec::new();
    let mut stop = 0;
    for (i, &t) in tokens.iter().enumerate() {
        if t == OPEN_LINK {
            if stop <= i {
                stop = tokens[i + 1..]
                    .iter()
                    .position(|&t| t == PIPE || t == CLOSE_LINK)
                    .map_or(tokens.len(), |n| i + 1 + n);
            }
            stack.push((i, stop));
        } else if t == CLOSE_LINK
            && let Some((open, target_end)) = stack.pop()
            && target_end > open + 1
            && tokens.get(target_end) != Some(&PIPE)
        {
            links.push(PlainLink { open, target_end, close: i });
        }
    }
    links
}

/// `_recover_edited_link_boundaries`: `[[` and `]]` of a link whose target was
/// extended follow the words of the target.
pub fn link_boundaries(r: &Residual, ledger: &mut Ledger) {
    let prev_links = plain_links(r.prev);
    if prev_links.is_empty() {
        return;
    }
    let mut curr_links = plain_links(r.curr);
    curr_links.sort_by_key(|l| r.curr[l.open + 1]);
    for p in prev_links {
        let target = &r.prev[p.open + 1..p.target_end];
        let from = curr_links.partition_point(|l| r.curr[l.open + 1] < target[0]);
        for c in &curr_links[from..] {
            if r.curr[c.open + 1] != target[0] {
                break;
            }
            let extended = &r.curr[c.open + 1..c.target_end];
            let reused = target.len() * 2 >= extended.len()
                && extended.windows(target.len()).position(|w| w == target).is_some_and(|at| {
                    (1..=target.len()).all(|k| ledger.prev_for_curr[c.open + at + k] as usize == p.open + k)
                });
            if reused {
                ledger.propose(
                    [(c.open as u32, p.open as u32), (c.close as u32, p.close as u32)],
                    LINK_BOUNDARY,
                    0,
                );
                break;
            }
        }
    }
}
