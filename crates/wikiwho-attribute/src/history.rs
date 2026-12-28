//! Reading a page: what a revision consisted of, and when tokens came and went.

use crate::matcher::NONE;
use crate::page::{Page, ParagraphId, SentenceId, TokenId};

/// When some tokens were created, removed and brought back. Revisions are given
/// by their index in [`Page::revisions`].
#[derive(Debug, Clone, Default)]
pub struct Histories {
    origin: Vec<u32>,
    /// End of each token's range in `events`.
    ends: Vec<u32>,
    /// Alternating removals and returns: a token is present from the start.
    events: Vec<u32>,
}

impl Histories {
    /// The revision that introduced the `i`-th token.
    pub fn origin(&self, i: usize) -> u32 {
        self.origin[i]
    }

    fn events(&self, i: usize) -> &[u32] {
        let start = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        &self.events[start..self.ends[i] as usize]
    }

    /// The revisions that removed the `i`-th token, in order.
    pub fn removals(&self, i: usize) -> impl ExactSizeIterator<Item = u32> + '_ {
        self.events(i).iter().step_by(2).copied()
    }

    /// The revisions that brought it back, in order.
    pub fn returns(&self, i: usize) -> impl ExactSizeIterator<Item = u32> + '_ {
        self.events(i).get(1..).unwrap_or(&[]).iter().step_by(2).copied()
    }
}

/// Finds the items on only one side of a replacement.
struct Sides {
    /// The side on which each item was last seen, as `2 * round + side`.
    marks: Vec<u32>,
}

impl Sides {
    fn new(items: usize) -> Self {
        Self { marks: vec![NONE; items] }
    }

    /// Reduce `gone` and `came` to the items that are not in the other. An item
    /// occurs at most once in each.
    fn difference(&mut self, round: u32, gone: &mut Vec<u32>, came: &mut Vec<u32>) {
        let (old, new) = (2 * round, 2 * round + 1);
        for &item in came.iter() {
            self.marks[item as usize] = new;
        }
        gone.retain(|&item| std::mem::replace(&mut self.marks[item as usize], old) != new);
        came.retain(|&item| self.marks[item as usize] == new);
    }
}

impl Page {
    /// Index of the latest accepted revision.
    pub fn latest(&self) -> Option<usize> {
        self.revisions.iter().rposition(|r| r.change.is_some())
    }

    pub fn paragraph_tokens(&self, id: ParagraphId) -> impl Iterator<Item = TokenId> + '_ {
        self.paragraphs.get(id).iter().flat_map(|&s| self.sentences.get(s).iter().copied())
    }

    /// The paragraphs of an accepted revision; empty for a rejected one.
    pub fn revision_paragraphs(&self, index: usize) -> Vec<ParagraphId> {
        if self.revisions[index].change.is_none() {
            return Vec::new();
        }
        let mut paragraphs = Vec::new();
        for change in self.revisions[..=index].iter().filter_map(|r| r.change.as_ref()) {
            paragraphs.splice(change.region(paragraphs.len()), change.middle.iter().copied());
        }
        paragraphs
    }

    /// The tokens of an accepted revision, in order.
    pub fn revision_tokens(&self, index: usize) -> Vec<TokenId> {
        self.revision_paragraphs(index).into_iter().flat_map(|p| self.paragraph_tokens(p)).collect()
    }

    /// Report, for each accepted revision, the tokens it removed and the tokens
    /// it added, whether new or brought back.
    pub(crate) fn replay(&self, mut report: impl FnMut(u32, &[TokenId], &[TokenId])) {
        let mut paragraphs: Vec<ParagraphId> = Vec::new();
        let mut paragraph_sides = Sides::new(self.paragraphs.len());
        let mut sentence_sides = Sides::new(self.sentences.len());
        let mut token_sides = Sides::new(self.tokens.len());
        let (mut gone, mut came) = (Vec::new(), Vec::new());
        for (index, revision) in self.revisions.iter().enumerate() {
            let Some(change) = &revision.change else { continue };
            let index = index as u32;
            let region = change.region(paragraphs.len());
            gone.clear();
            gone.extend_from_slice(&paragraphs[region.clone()]);
            came.clear();
            came.extend_from_slice(&change.middle);
            paragraphs.splice(region, change.middle.iter().copied());

            paragraph_sides.difference(index, &mut gone, &mut came);
            let sentences = |of: &[ParagraphId]| -> Vec<SentenceId> {
                of.iter().flat_map(|&p| self.paragraphs.get(p)).copied().collect()
            };
            (gone, came) = (sentences(&gone), sentences(&came));
            sentence_sides.difference(index, &mut gone, &mut came);
            let tokens = |of: &[SentenceId]| -> Vec<TokenId> {
                of.iter().flat_map(|&s| self.sentences.get(s)).copied().collect()
            };
            (gone, came) = (tokens(&gone), tokens(&came));
            token_sides.difference(index, &mut gone, &mut came);
            report(index, &gone, &came);
        }
    }

    /// The whole history of some tokens, including what happened to them after
    /// the revision they were taken from.
    pub fn histories(&self, tokens: &[TokenId]) -> Histories {
        let mut slot = vec![NONE; self.tokens.len()];
        for (i, &t) in tokens.iter().enumerate() {
            slot[t as usize] = i as u32;
        }
        let mut events: Vec<(u32, u32)> = Vec::new();
        self.replay(|index, gone, came| {
            let first_new = if index == 0 { 0 } else { self.revisions[index as usize - 1].tokens_end };
            let returned = came.iter().filter(|&&t| t < first_new);
            let slots = gone.iter().chain(returned).map(|&t| slot[t as usize]);
            events.extend(slots.filter(|&i| i != NONE).map(|i| (i, index)));
        });

        // Group the events by token, keeping their order.
        let mut ends = vec![0u32; tokens.len() + 1];
        for &(i, _) in &events {
            ends[i as usize + 1] += 1;
        }
        for i in 1..ends.len() {
            ends[i] += ends[i - 1];
        }
        let mut grouped = vec![0; events.len()];
        for &(i, revision) in &events {
            let at = &mut ends[i as usize];
            grouped[*at as usize] = revision;
            *at += 1;
        }
        ends.pop();
        let origin =
            tokens.iter().map(|&t| self.revisions.partition_point(|r| r.tokens_end <= t) as u32).collect();
        Histories { origin, ends, events: grouped }
    }
}
