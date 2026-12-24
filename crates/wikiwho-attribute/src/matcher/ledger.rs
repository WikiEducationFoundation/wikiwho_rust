//! Competing match proposals and their resolution (`_MatchCandidateLedger`).

/// "No such token."
pub const NONE: u32 = u32::MAX;

/// Match confidence is a precedence ladder for competing claims on a token.
pub const LOCAL: u8 = 20;
pub const SEQUENCE: u8 = 90;
pub const LINK_BOUNDARY: u8 = 92;
pub const STRUCTURAL: u8 = 94;
pub const MOVED: u8 = 95;
pub const EDGE: u8 = 100;

/// Structural runs entangled with more token endpoints than this are dropped.
const MAX_CONFLICT_TOKENS: usize = 512;
/// A structural reassignment must not gain fewer matches than this, unless it
/// gains none at all.
const MIN_GAIN: usize = 3;

/// `(curr, prev)` token positions.
pub type Pair = (u32, u32);

#[derive(Debug, Clone, Copy)]
struct Candidate {
    confidence: u8,
    /// Range in `Ledger::pairs`.
    start: u32,
    end: u32,
    /// Only used to rank structural runs.
    support: u32,
    displacement: u32,
}

#[derive(Debug, Default)]
pub struct Ledger {
    candidates: Vec<Candidate>,
    pairs: Vec<Pair>,
    structural: usize,
    /// Candidates that could change the provisional outcome, that is anything
    /// but edges, equal blocks and local matches, which never overlap.
    contested: bool,
    /// Provisional view, for generators which look at earlier evidence.
    pub prev_for_curr: Vec<u32>,
    pub confidence: Vec<u8>,
    pub curr_for_prev: Vec<u32>,
}

impl Ledger {
    pub fn reset(&mut self, prev_len: usize, curr_len: usize) {
        self.candidates.clear();
        self.pairs.clear();
        self.structural = 0;
        self.contested = false;
        self.prev_for_curr.clear();
        self.prev_for_curr.resize(curr_len, NONE);
        self.confidence.clear();
        self.confidence.resize(curr_len, 0);
        self.curr_for_prev.clear();
        self.curr_for_prev.resize(prev_len, NONE);
    }

    /// Record one proposal covering all of `pairs`.
    pub fn propose(&mut self, pairs: impl IntoIterator<Item = Pair>, confidence: u8, support: u32) {
        let start = self.pairs.len();
        self.pairs.extend(pairs);
        let end = self.pairs.len();
        if start == end {
            return;
        }
        let displacement = if confidence == STRUCTURAL {
            self.structural += 1;
            self.pairs[start..].iter().map(|&(c, p)| c.abs_diff(p)).min().unwrap_or(0)
        } else {
            0
        };
        self.contested |= !matches!(confidence, EDGE | SEQUENCE | LOCAL);
        self.candidates.push(Candidate {
            confidence,
            start: start as u32,
            end: end as u32,
            support,
            displacement,
        });
        for i in start..end {
            let (curr, prev) = self.pairs[i];
            self.assign(curr, prev, confidence);
        }
    }

    /// `_assign_word_match`. Note that a rejected claim may still have released
    /// the previous token which `curr` used to hold; the reference does so too.
    fn assign(&mut self, curr: u32, prev: u32, confidence: u8) {
        let (c, p) = (curr as usize, prev as usize);
        let old_prev = self.prev_for_curr[c];
        if old_prev != NONE {
            if self.confidence[c] >= confidence {
                return;
            }
            if self.curr_for_prev[old_prev as usize] == curr {
                self.curr_for_prev[old_prev as usize] = NONE;
            }
        }
        let old_curr = self.curr_for_prev[p];
        if old_curr != NONE {
            if self.confidence[old_curr as usize] >= confidence {
                return;
            }
            self.prev_for_curr[old_curr as usize] = NONE;
            self.confidence[old_curr as usize] = 0;
        }
        self.prev_for_curr[c] = prev;
        self.confidence[c] = confidence;
        self.curr_for_prev[p] = curr;
    }

    /// `_can_assign_moved_match`
    pub fn can_move(&self, curr: usize, prev: usize) -> bool {
        self.confidence[curr] < MOVED
            && match self.curr_for_prev[prev] {
                NONE => true,
                old => self.confidence[old as usize] < MOVED,
            }
    }

    fn pairs_of(&self, c: &Candidate) -> &[Pair] {
        &self.pairs[c.start as usize..c.end as usize]
    }

    /// Settle all proposals; the result is left in `prev_for_curr`.
    pub fn resolve(&mut self) {
        if !self.contested {
            return;
        }
        // Stable sort: by falling confidence, then in order of proposal.
        let mut order: Vec<usize> =
            (0..self.candidates.len()).filter(|&i| self.candidates[i].confidence != STRUCTURAL).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(self.candidates[i].confidence));

        let (curr_len, prev_len) = (self.prev_for_curr.len(), self.curr_for_prev.len());
        let mut plain = Assignment::new(curr_len, prev_len);
        for &i in &order {
            plain.claim(self, &self.candidates[i]);
        }
        if self.structural == 0 {
            self.prev_for_curr = plain.prev_for_curr;
            return;
        }

        let split = order.partition_point(|&i| self.candidates[i].confidence > STRUCTURAL);
        let mut best = Assignment::new(curr_len, prev_len);
        for &i in &order[..split] {
            best.claim(self, &self.candidates[i]);
        }
        for i in self.eligible_structural(&order[split..]) {
            let c = self.candidates[i];
            // A run is accepted whole or not at all.
            let fits = self.pairs_of(&c).iter().all(|&(curr, prev)| {
                let (p, c) = (best.prev_for_curr[curr as usize], best.curr_for_prev[prev as usize]);
                (p == NONE || p == prev) && (c == NONE || c == curr)
            });
            if fits {
                best.claim(self, &c);
            }
        }
        for &i in &order[split..] {
            best.claim(self, &self.candidates[i]);
        }
        let worthwhile = best.matches == plain.matches || best.matches >= plain.matches + MIN_GAIN;
        self.prev_for_curr = if worthwhile { best.prev_for_curr } else { plain.prev_for_curr };
    }

    /// Structural candidates whose conflict component is small enough to judge,
    /// in order of preference.
    fn eligible_structural(&self, lower: &[usize]) -> Vec<usize> {
        let structural: Vec<usize> =
            (0..self.candidates.len()).filter(|&i| self.candidates[i].confidence == STRUCTURAL).collect();
        // Who claims each token.
        let mut by_curr: Vec<Vec<usize>> = vec![Vec::new(); self.prev_for_curr.len()];
        let mut by_prev: Vec<Vec<usize>> = vec![Vec::new(); self.curr_for_prev.len()];
        for &i in structural.iter().chain(lower) {
            for &(curr, prev) in self.pairs_of(&self.candidates[i]) {
                by_curr[curr as usize].push(i);
                by_prev[prev as usize].push(i);
            }
        }
        let mut visited = vec![false; self.candidates.len()];
        let mut eligible = Vec::new();
        for &first in &structural {
            if visited[first] {
                continue;
            }
            let mut seen = std::collections::HashSet::from([first]);
            let mut pending = vec![first];
            let mut component = Vec::new();
            let mut currs = std::collections::HashSet::new();
            let mut prevs = std::collections::HashSet::new();
            while let Some(i) = pending.pop() {
                component.push(i);
                for &(curr, prev) in self.pairs_of(&self.candidates[i]) {
                    currs.insert(curr);
                    prevs.insert(prev);
                    for &n in by_curr[curr as usize].iter().chain(&by_prev[prev as usize]) {
                        if seen.insert(n) {
                            pending.push(n);
                        }
                    }
                }
            }
            component.retain(|&i| self.candidates[i].confidence == STRUCTURAL);
            for &i in &component {
                visited[i] = true;
            }
            if currs.len() + prevs.len() <= MAX_CONFLICT_TOKENS {
                eligible.append(&mut component);
            }
        }
        eligible.sort_unstable_by_key(|&i| {
            let c = &self.candidates[i];
            (std::cmp::Reverse(c.support), c.displacement, i)
        });
        eligible
    }
}

struct Assignment {
    prev_for_curr: Vec<u32>,
    curr_for_prev: Vec<u32>,
    matches: usize,
}

impl Assignment {
    fn new(curr_len: usize, prev_len: usize) -> Self {
        Self { prev_for_curr: vec![NONE; curr_len], curr_for_prev: vec![NONE; prev_len], matches: 0 }
    }

    /// Grant each pair whose tokens are both still free.
    fn claim(&mut self, ledger: &Ledger, candidate: &Candidate) {
        for &(curr, prev) in ledger.pairs_of(candidate) {
            let (c, p) = (curr as usize, prev as usize);
            if self.prev_for_curr[c] == NONE && self.curr_for_prev[p] == NONE {
                self.prev_for_curr[c] = prev;
                self.curr_for_prev[p] = curr;
                self.matches += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ledger() -> Ledger {
        let mut l = Ledger::default();
        l.reset(8, 8);
        l
    }

    #[test]
    fn higher_confidence_wins_whatever_the_order() {
        let mut l = ledger();
        l.propose([(0, 0), (1, 1)], SEQUENCE, 0);
        l.propose([(2, 1)], MOVED, 0);
        assert_eq!(l.prev_for_curr[..3], [0, NONE, 1]);
        l.propose([(1, 2)], MOVED, 0);
        l.resolve();
        assert_eq!(l.prev_for_curr[..3], [0, 2, 1]);
    }

    #[test]
    fn structural_runs_are_atomic() {
        let mut l = ledger();
        l.propose([(0, 0)], EDGE, 0);
        l.propose([(1, 4), (2, 5), (3, 6)], SEQUENCE, 0);
        l.propose([(0, 3), (1, 1), (2, 2)], STRUCTURAL, 30);
        l.resolve();
        assert_eq!(l.prev_for_curr[..4], [0, 4, 5, 6], "conflicts with an edge");

        let mut l = ledger();
        l.propose([(1, 4), (2, 5), (3, 6)], SEQUENCE, 0);
        l.propose([(1, 1), (2, 2), (3, 3)], STRUCTURAL, 30);
        l.resolve();
        assert_eq!(l.prev_for_curr[1..4], [1, 2, 3]);
    }
}
