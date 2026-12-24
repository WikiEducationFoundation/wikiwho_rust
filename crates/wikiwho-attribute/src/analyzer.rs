//! The revision-by-revision analysis (`class Wikiwho`).
//!
//! When a revision arrives, its paragraphs are looked up among all paragraphs the
//! page ever had, the sentences of new paragraphs among all sentences, and only
//! what is left goes through the [`Matcher`].
//!
//! The reference walks the whole page for each revision. Here only the edited
//! region is looked at: everything before and after it is known to keep its
//! paragraphs, except in rare situations which are detected (see
//! [`Analyzer::match_paragraphs`]) and then handled by walking the rest after all.

use std::collections::HashMap;
use std::ops::Range;

use crate::chars::push_lower;
use crate::hash::{Buckets, KeyTable, fingerprint, mix};
use crate::matcher::{Input, Matcher, NONE, Revision as MatcherRevision};
use crate::page::{Change, Editor, Page, ParagraphId, Revision, SentenceId, TokenId};
use crate::split::{self, SentenceScratch, normalize_newlines};
use crate::vocab::{StrId, Vocab};

// Rejection of mass deletions.
const PREVIOUS_LENGTH: usize = 1000;
const CURRENT_LENGTH: usize = 1000;
const CHANGE_PERCENTAGE: f64 = -0.40;
/// Rejection of repetitive insertions: average uses per distinct token.
const TOKEN_DENSITY_LIMIT: usize = 20;
/// Tokens that repeat legitimately. (The reference lists `==` as well, which is
/// not a token.)
const DENSITY_EXEMPT: [&str; 12] = ["<", ">", "tr", "td", "[", "]", "\"", "*", "{", "}", "|", "-"];

// An old sentence may return although a few of its tokens live elsewhere now.
const RESTORE_MIN_AVAILABLE: usize = 24;
const RESTORE_MAX_OCCUPIED: usize = 2;
const RESTORE_MIN_RATIO: usize = 4;

/// Up to this many items are searched one by one.
const FEW: usize = 8;

/// A revision to be analysed.
#[derive(Debug, Clone, Default)]
pub struct NewRevision {
    pub rev_id: u64,
    /// Seconds since 1970.
    pub timestamp: i64,
    pub editor: Editor,
    /// The edit is marked as minor and has a summary, which exempts it from the
    /// mass-deletion check.
    pub minor_with_comment: bool,
    pub text: String,
}

/// A stretch of wikitext up to and including a blank line, measured in ...
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Chunk {
    bytes: usize,
    paragraphs: usize,
    values: usize,
    flat: usize,
}

impl std::ops::AddAssign for Chunk {
    fn add_assign(&mut self, other: Self) {
        self.bytes += other.bytes;
        self.paragraphs += other.paragraphs;
        self.values += other.values;
        self.flat += other.flat;
    }
}

/// The latest accepted revision, laid out for comparison with the next one.
#[derive(Debug, Clone, Default)]
struct Current {
    /// Index of the revision.
    index: Option<u32>,
    /// Length in code points.
    length: usize,
    /// The wikitext and its chunks, unless the page was just loaded.
    text: Option<String>,
    chunks: Vec<Chunk>,
    paragraphs: Vec<ParagraphId>,
    /// Key and number of tokens of each paragraph.
    keys: Vec<u64>,
    lens: Vec<u32>,
    /// Strings of the tokens in document order.
    values: Vec<StrId>,
    /// The lowercase wikitext tokenized as a whole.
    flat: Vec<StrId>,
}

/// Leading or trailing part of the current revision that an edit left alone.
#[derive(Debug, Clone, Copy, Default)]
struct Extent {
    chunks: usize,
    size: Chunk,
}

/// A paragraph of the edited region.
#[derive(Debug, Clone, Copy)]
struct Piece {
    /// Range in `Edit::lower`.
    text: (usize, usize),
    /// Hash of the text.
    raw: u64,
    /// Identifies the paragraph: text hash and token strings.
    key: u64,
    /// Range in `Edit::sentences`; empty until needed.
    sentences: (usize, usize),
    /// The old paragraph it turned out to be, or `NONE`.
    paragraph: ParagraphId,
}

/// A sentence of the edited region: its tokens are a range of `Edit::tokens`.
#[derive(Debug, Clone, Copy)]
struct SentencePiece {
    key: u64,
    tokens: (usize, usize),
    /// The sentence it turned out to be, or `NONE` while unmatched.
    sentence: SentenceId,
}

/// The edited region of the new revision, and scratch space. Reused.
#[derive(Debug, Default)]
struct Edit {
    lower: String,
    chunks: Vec<Chunk>,
    pieces: Vec<Piece>,
    sentences: Vec<SentencePiece>,
    tokens: Vec<StrId>,
    flat: Vec<StrId>,
    spans: Vec<split::Span>,
    sentence_scratch: SentenceScratch,
    // Middle part of the new `Current`.
    values: Vec<StrId>,
    lens: Vec<u32>,
    // Residual tokens, and where they are in either revision.
    prev: Vec<StrId>,
    prev_ids: Vec<TokenId>,
    prev_at: Vec<u32>,
    curr: Vec<StrId>,
    curr_at: Vec<u32>,
    /// For each token of `curr`, the token of `prev` it continues, or `NONE`.
    matches: Vec<u32>,
}

/// Adds revisions to a [`Page`].
#[derive(Debug, Default)]
pub struct Analyzer {
    page: Page,
    vocab: Vocab,
    /// String of each token.
    strings: Vec<StrId>,
    paragraph_keys: Vec<u64>,
    by_paragraph: Buckets,
    by_sentence: Buckets,
    /// Some paragraph with exactly this text, by its 64-bit hash. Saves looking
    /// into text seen before; incomplete for a page that was loaded.
    by_text: KeyTable,
    editors: HashMap<Editor, u32>,
    /// Whether each paragraph and each token is part of the latest accepted
    /// revision. While analysing the next one: of what is known of that.
    placed: Vec<bool>,
    present: Vec<bool>,
    /// The revision that last removed each token, or `NONE`.
    removed_in: Vec<u32>,
    current: Current,
    matcher: Matcher,
    edit: Edit,
}

impl Analyzer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Continue with a page analysed before.
    pub fn resume(page: Page) -> Self {
        let mut vocab = Vocab::with_capacity(page.tokens.len() / 8);
        let strings: Vec<StrId> = page.tokens.iter().map(|s| vocab.intern(s)).collect();
        let mut sentence_keys = Vec::with_capacity(page.sentences.len());
        let mut by_sentence = Buckets::with_capacity(page.sentences.len());
        let mut restored = page.restored.iter().copied().peekable();
        for (id, tokens) in page.sentences.iter().enumerate() {
            let id = id as u32;
            let key = sentence_key(tokens.iter().map(|&t| strings[t as usize]));
            sentence_keys.push(key);
            if restored.next_if_eq(&id).is_some() {
                by_sentence.push_front(key, id);
            } else {
                by_sentence.push_back(key, id);
            }
        }
        let mut paragraph_keys = Vec::with_capacity(page.paragraphs.len());
        let mut by_paragraph = Buckets::with_capacity(page.paragraphs.len());
        for (id, sentences) in page.paragraphs.iter().enumerate() {
            let first = paragraph_key(page.paragraph_hashes[id]);
            let key = sentences.iter().fold(first, |key, &s| mix(key, sentence_keys[s as usize]));
            paragraph_keys.push(key);
            by_paragraph.push_back(key, id as u32);
        }

        let mut removed_in = vec![NONE; page.tokens.len()];
        page.replay(|index, gone, _| {
            for &t in gone {
                removed_in[t as usize] = index;
            }
        });

        let latest = page.latest();
        let paragraphs = latest.map(|i| page.revision_paragraphs(i)).unwrap_or_default();
        let mut current = Current {
            index: latest.map(|i| i as u32),
            length: page.length as usize,
            keys: paragraphs.iter().map(|&p| paragraph_keys[p as usize]).collect(),
            ..Current::default()
        };
        let mut placed = vec![false; page.paragraphs.len()];
        let mut present = vec![false; page.tokens.len()];
        for &p in &paragraphs {
            placed[p as usize] = true;
            let start = current.values.len();
            for t in page.paragraph_tokens(p) {
                present[t as usize] = true;
                current.values.push(strings[t as usize]);
            }
            current.lens.push((current.values.len() - start) as u32);
        }
        current.paragraphs = paragraphs;
        let editors = page.editors.iter().zip(0..).map(|(e, i)| (e.clone(), i)).collect();
        Self {
            page,
            vocab,
            strings,
            paragraph_keys,
            by_paragraph,
            by_sentence,
            by_text: KeyTable::default(),
            editors,
            placed,
            present,
            removed_in,
            current,
            matcher: Matcher::default(),
            edit: Edit::default(),
        }
    }

    pub fn page(&self) -> &Page {
        &self.page
    }

    pub fn into_page(self) -> Page {
        self.page
    }

    /// The tokens of the latest accepted revision, in order.
    pub fn tokens(&self) -> impl Iterator<Item = TokenId> + '_ {
        self.current.paragraphs.iter().flat_map(|&p| self.page.paragraph_tokens(p))
    }

    /// Analyse the next revision. Returns false if it was rejected as vandalism.
    pub fn push(&mut self, new: NewRevision) -> bool {
        let index = self.page.revisions.len() as u32;
        let editor = match self.editors.get(&new.editor) {
            Some(&i) => i,
            None => {
                let i = self.page.editors.len() as u32;
                self.page.editors.push(new.editor.clone());
                self.editors.insert(new.editor, i);
                i
            }
        };
        let accepted = if self.is_mass_deletion(&new.text, new.minor_with_comment)
            || (!self.page.rejected.is_empty()
                && self.page.rejected.contains(&fingerprint(new.text.as_bytes())))
        {
            Err(new.text)
        } else {
            self.analyse(index, new.text)
        };
        let (change, ok) = match accepted {
            Ok(change) => (Some(change), true),
            Err(text) => {
                self.page.rejected.push(fingerprint(text.as_bytes()));
                (None, false)
            }
        };
        self.page.revisions.push(Revision {
            rev_id: new.rev_id,
            timestamp: new.timestamp,
            editor,
            change,
            tokens_end: self.page.tokens.len() as u32,
        });
        ok
    }

    fn is_mass_deletion(&self, text: &str, exempt: bool) -> bool {
        // A code point takes at most four bytes.
        if exempt || self.current.length <= PREVIOUS_LENGTH || text.len() >= 4 * CURRENT_LENGTH {
            return false;
        }
        let (length, previous) = (text.chars().count(), self.current.length as f64);
        length < CURRENT_LENGTH && (length as f64 - previous) / previous <= CHANGE_PERCENTAGE
    }

    /// Work out the paragraphs of the new text. Gives the text back if it is
    /// rejected.
    fn analyse(&mut self, index: u32, text: String) -> Result<Change, String> {
        let normalized = normalize_newlines(&text);
        let mut edit = std::mem::take(&mut self.edit);
        let (mut head, mut tail) = match (&self.current.text, &normalized) {
            (Some(old), None) => self.current.unchanged(old, &text),
            _ => Default::default(),
        };
        let body = normalized.as_deref().unwrap_or(&text);
        loop {
            self.split(&body[head.size.bytes..body.len() - tail.size.bytes], &mut edit);
            if self.match_paragraphs(&mut edit, &head, &tail) {
                break;
            }
            // Something in the unchanged tail is affected after all.
            self.reset_presence();
            tail = Extent::default();
        }
        if normalized.is_some() {
            // The reference tokenizes the text as it is, carriage returns and all.
            head.size.flat = 0;
            tail.size.flat = 0;
            edit.flat.clear();
            let mut lower = String::with_capacity(text.len());
            push_lower(&text, &mut lower);
            split::tokens(&lower, &mut self.vocab, &mut edit.flat);
        }

        let accepted = self.match_sentences(index, &mut edit, &head, &tail);
        let result = if accepted {
            let middle: Vec<ParagraphId> = edit.pieces.iter().map(|p| p.paragraph).collect();
            let old = &self.current.paragraphs[self.current.region(&head, &tail)];
            let change = Change::between(head.size.paragraphs, old, &middle, tail.size.paragraphs);
            for &p in old {
                self.placed[p as usize] = false;
            }
            for &p in &middle {
                self.placed[p as usize] = true;
            }
            self.current.advance(&edit, &head, &tail, &middle, &self.paragraph_keys, &text);
            self.current.index = Some(index);
            self.page.length = self.current.length as u32;
            self.current.text = normalized.is_none().then_some(text);
            Ok(change)
        } else {
            self.reset_presence();
            Err(text)
        };
        self.edit = edit;
        result
    }

    /// Go back to the current revision after giving up halfway.
    fn reset_presence(&mut self) {
        self.placed.fill(false);
        self.present.fill(false);
        for &p in &self.current.paragraphs {
            self.placed[p as usize] = true;
            for &s in self.page.paragraphs.get(p) {
                for &t in self.page.sentences.get(s) {
                    self.present[t as usize] = true;
                }
            }
        }
    }

    /// Split the edited region into chunks and paragraphs.
    fn split(&mut self, region: &str, edit: &mut Edit) {
        edit.lower.clear();
        edit.chunks.clear();
        edit.pieces.clear();
        edit.sentences.clear();
        edit.tokens.clear();
        edit.flat.clear();
        let mut from = 0;
        while from < region.len() {
            let to = region[from..].find("\n\n").map_or(region.len(), |i| from + i + 2);
            let (start, flat) = (edit.lower.len(), edit.flat.len());
            push_lower(&region[from..to], &mut edit.lower);
            split::tokens(&edit.lower[start..], &mut self.vocab, &mut edit.flat);
            edit.spans.clear();
            split::paragraphs(&edit.lower, start, edit.lower.len(), &mut edit.spans);
            let first = edit.pieces.len();
            for i in 0..edit.spans.len() {
                let span = edit.spans[i];
                let raw = fingerprint(&edit.lower.as_bytes()[span.0..span.1]);
                let mut piece = Piece { text: span, raw, key: 0, sentences: (0, 0), paragraph: NONE };
                if let Some(p) = self.by_text.get(raw) {
                    piece.key = self.paragraph_keys[p as usize];
                    edit.pieces.push(piece);
                } else if tokenize(&mut self.vocab, edit_parts(edit), &mut piece) {
                    edit.pieces.push(piece);
                }
            }
            edit.chunks.push(Chunk {
                bytes: to - from,
                paragraphs: edit.pieces.len() - first,
                values: 0, // Known once the paragraphs are.
                flat: edit.flat.len() - flat,
            });
            from = to;
        }
    }

    /// Find old paragraphs for those of the edited region
    /// (`analyse_paragraphs_in_revision`).
    ///
    /// The reference goes through all paragraphs of the new text in order. Each
    /// takes the first one of its kind that is free, meaning that none of its
    /// tokens are in use yet: first among those of the previous revision, then
    /// among all others. For the paragraphs before the edited region that is
    /// always the very same paragraph again. The same goes for those after it,
    /// unless a paragraph in the region would take one of them, or tokens of one
    /// of them, or leaves one of their kind free. In that case this returns
    /// false, and the region must be extended to the end of the text.
    fn match_paragraphs(&mut self, edit: &mut Edit, head: &Extent, tail: &Extent) -> bool {
        let region = self.current.region(head, tail);
        let old = &self.current.paragraphs[region.clone()];
        let after = &self.current.keys[region.end..];
        let mut by_key = Buckets::with_capacity(old.len());
        for (i, &p) in old.iter().enumerate() {
            by_key.push_back(self.current.keys[region.start + i], i as u32);
            for &s in self.page.paragraphs.get(p) {
                for &t in self.page.sentences.get(s) {
                    self.present[t as usize] = false;
                }
            }
        }
        let after_set = (edit.pieces.len() > FEW).then(|| set(after));
        let mut searched = Searched::default();
        for piece in &mut edit.pieces {
            let is_free = |p: ParagraphId| {
                self.page
                    .paragraphs
                    .get(p)
                    .iter()
                    .all(|&s| self.page.sentences.get(s).iter().all(|&t| !self.present[t as usize]))
            };
            let mut found = None;
            while let Some(i) = by_key.first(piece.key) {
                // Once taken, tokens stay in use, so it need not be tried again.
                by_key.pop_front(piece.key);
                if is_free(old[i as usize]) {
                    found = Some(old[i as usize]);
                    break;
                }
            }
            if found.is_none() {
                if after_set
                    .as_ref()
                    .map_or_else(|| after.contains(&piece.key), |set| set.contains(piece.key))
                {
                    return false;
                }
                let mut conflict = false;
                found = searched.find(&self.by_paragraph, piece.key, |p| {
                    if is_free(p) {
                        Verdict::Take
                    } else if after.is_empty() || self.placed[p as usize] {
                        Verdict::Drop
                    } else {
                        // It may be free but for tokens that are after the region.
                        conflict = true;
                        Verdict::Take
                    }
                });
                if conflict {
                    return false;
                }
            }
            if let Some(p) = found {
                piece.paragraph = p;
                self.placed[p as usize] = true;
                for &s in self.page.paragraphs.get(p) {
                    for &t in self.page.sentences.get(s) {
                        self.present[t as usize] = true;
                    }
                }
            }
        }
        if after.is_empty() {
            return true;
        }
        let left = old.iter().zip(&self.current.keys[region]);
        let mut left =
            left.filter(|&(&p, _)| self.page.paragraph_tokens(p).all(|t| !self.present[t as usize]));
        match after_set {
            Some(set) => !left.any(|(_, &key)| set.contains(key)),
            None => !left.any(|(_, key)| after.contains(key)),
        }
    }

    /// Find old sentences for those of new paragraphs, and match what remains
    /// token by token (`analyse_sentences_in_paragraphs` and
    /// `analyse_words_in_sentences`). Returns false for vandalism.
    fn match_sentences(&mut self, index: u32, edit: &mut Edit, head: &Extent, tail: &Extent) -> bool {
        let region = self.current.region(head, tail);
        // Paragraphs that are gone, with the position of their first token.
        let mut gone: Vec<(ParagraphId, usize)> = Vec::new();
        let mut at = head.size.values;
        for i in region.clone() {
            let p = self.current.paragraphs[i];
            let len = self.current.lens[i] as usize;
            // Paragraphs without a single free token need no further attention.
            if self.page.paragraph_tokens(p).any(|t| !self.present[t as usize]) {
                gone.push((p, at));
            }
            at += len;
        }

        let mut old = Buckets::with_capacity(if edit.pieces.is_empty() { 0 } else { 4 * gone.len() });
        for &(p, _) in &gone {
            for &s in self.page.paragraphs.get(p) {
                old.push_back(self.sentence_key(s), s);
            }
        }
        let mut searched = Searched::default();
        let mut restored: Vec<(usize, Vec<TokenId>)> = Vec::new();
        for i in 0..edit.pieces.len() {
            if edit.pieces[i].paragraph != NONE {
                continue;
            }
            if edit.pieces[i].sentences.0 == edit.pieces[i].sentences.1 {
                let mut piece = edit.pieces[i];
                tokenize(&mut self.vocab, edit_parts(edit), &mut piece);
                edit.pieces[i] = piece;
            }
            for k in edit.pieces[i].sentences.0..edit.pieces[i].sentences.1 {
                let key = edit.sentences[k].key;
                let is_free =
                    |s: SentenceId| self.page.sentences.get(s).iter().all(|&t| !self.present[t as usize]);
                let mut found = None;
                while let Some(s) = old.first(key) {
                    old.pop_front(key);
                    if is_free(s) {
                        found = Some(s);
                        break;
                    }
                }
                let mut partial = None;
                if found.is_none() {
                    found = searched.find(&self.by_sentence, key, |s| {
                        let verdict = self.judge_sentence(s);
                        if verdict == Verdict::Take && !is_free(s) {
                            partial = Some(s);
                        }
                        verdict
                    });
                    if partial.is_some() {
                        found = None;
                    }
                }
                if let Some(s) = found {
                    edit.sentences[k].sentence = s;
                    for &t in self.page.sentences.get(s) {
                        self.present[t as usize] = true;
                    }
                } else if let Some(s) = partial {
                    // Tokens in use elsewhere are replaced with new ones.
                    let mut tokens = self.page.sentences.get(s).to_vec();
                    for t in &mut tokens {
                        if self.present[*t as usize] {
                            *t = self.new_token(self.strings[*t as usize]);
                        } else {
                            self.present[*t as usize] = true;
                        }
                    }
                    restored.push((k, tokens));
                }
            }
        }

        self.collect_residuals(edit, &gone, head, &restored);
        edit.matches.clear();
        if !edit.curr.is_empty() {
            if self.is_repetitive(&edit.curr) {
                return false;
            }
            if !edit.prev.is_empty() {
                let current = &self.current;
                let values_end = current.values.len() - tail.size.values;
                let flat_end = current.flat.len() - tail.size.flat;
                let new_from = self.new_tokens(current.index).start;
                let input = Input {
                    vocab: &self.vocab,
                    prev: &edit.prev,
                    curr: &edit.curr,
                    prev_revision: MatcherRevision {
                        values: three_parts(&current.values, head.size.values..values_end),
                        paragraphs: three_parts(&current.lens, region.clone()),
                        residual: &edit.prev_at,
                    },
                    curr_revision: MatcherRevision {
                        values: [
                            &current.values[..head.size.values],
                            &edit.values,
                            &current.values[values_end..],
                        ],
                        paragraphs: [&current.lens[..region.start], &edit.lens, &current.lens[region.end..]],
                        residual: &edit.curr_at,
                    },
                    curr_text: [&current.flat[..head.size.flat], &edit.flat, &current.flat[flat_end..]],
                    prev_is_new: &|i| edit.prev_ids[i] >= new_from,
                };
                self.matcher.run(&input, &mut edit.matches);
            }
        }
        self.commit(index, edit, &gone, &restored);
        true
    }

    /// Tokens created by a revision.
    fn new_tokens(&self, index: Option<u32>) -> Range<TokenId> {
        let Some(i) = index.map(|i| i as usize) else { return 0..0 };
        let start = if i == 0 { 0 } else { self.page.revisions[i - 1].tokens_end };
        start..self.page.revisions[i].tokens_end
    }

    fn new_token(&mut self, string: StrId) -> TokenId {
        self.strings.push(string);
        self.present.push(true);
        self.removed_in.push(NONE);
        self.page.tokens.push(self.vocab.get(string))
    }

    fn sentence_key(&self, s: SentenceId) -> u64 {
        sentence_key(self.page.sentences.get(s).iter().map(|&t| self.strings[t as usize]))
    }

    /// Whether an old sentence can be used again: if none of its tokens is in use
    /// yet, or with some conditions if only a few are
    /// (`_can_partially_restore_historical_sentence`).
    fn judge_sentence(&self, s: SentenceId) -> Verdict {
        let tokens = self.page.sentences.get(s);
        let mut occupied = 0;
        for &t in tokens {
            occupied += usize::from(self.present[t as usize]);
            if occupied > RESTORE_MAX_OCCUPIED {
                return Verdict::Drop;
            }
        }
        let available = tokens.len() - occupied;
        if occupied == 0 {
            return Verdict::Take;
        }
        if available < RESTORE_MIN_AVAILABLE || available < RESTORE_MIN_RATIO * occupied {
            return Verdict::Drop;
        }
        // The rest must have been removed together, and not just now.
        let mut removals =
            tokens.iter().filter(|&&t| !self.present[t as usize]).map(|&t| self.removed_in[t as usize]);
        let first = removals.next();
        let together =
            first != Some(NONE) && first != self.current.index && removals.all(|r| Some(r) == first);
        if together { Verdict::Take } else { Verdict::Pass }
    }

    /// `compute_avg_word_freq(text_curr) > TOKEN_DENSITY_LIMIT`
    fn is_repetitive(&mut self, tokens: &[StrId]) -> bool {
        if tokens.len() <= TOKEN_DENSITY_LIMIT {
            return false;
        }
        let exempt = DENSITY_EXEMPT.map(|s| self.vocab.intern(s));
        let mut sorted: Vec<StrId> = tokens.iter().copied().filter(|t| !exempt.contains(t)).collect();
        let total = sorted.len();
        sorted.sort_unstable();
        sorted.dedup();
        total > TOKEN_DENSITY_LIMIT * sorted.len()
    }

    /// Lay out the edited region of both revisions for the matcher.
    fn collect_residuals(
        &self,
        edit: &mut Edit,
        gone: &[(ParagraphId, usize)],
        head: &Extent,
        restored: &[(usize, Vec<TokenId>)],
    ) {
        edit.prev.clear();
        edit.prev_ids.clear();
        edit.prev_at.clear();
        for &(p, start) in gone {
            for (i, t) in self.page.paragraph_tokens(p).enumerate() {
                if !self.present[t as usize] {
                    edit.prev.push(self.strings[t as usize]);
                    edit.prev_ids.push(t);
                    edit.prev_at.push((start + i) as u32);
                }
            }
        }
        edit.values.clear();
        edit.lens.clear();
        edit.curr.clear();
        edit.curr_at.clear();
        let mut restored = restored.iter().map(|r| r.0).peekable();
        let mut pieces = edit.pieces.iter();
        for chunk in &mut edit.chunks {
            let chunk_start = edit.values.len();
            for piece in pieces.by_ref().take(chunk.paragraphs) {
                let start = edit.values.len();
                if piece.paragraph == NONE {
                    for k in piece.sentences.0..piece.sentences.1 {
                        let s = &edit.sentences[k];
                        let tokens = &edit.tokens[s.tokens.0..s.tokens.1];
                        if s.sentence == NONE && restored.next_if_eq(&k).is_none() {
                            let at = (head.size.values + edit.values.len()) as u32;
                            edit.curr.extend_from_slice(tokens);
                            edit.curr_at.extend(at..at + tokens.len() as u32);
                        }
                        edit.values.extend_from_slice(tokens);
                    }
                } else {
                    let tokens = self.page.paragraph_tokens(piece.paragraph);
                    edit.values.extend(tokens.map(|t| self.strings[t as usize]));
                }
                edit.lens.push((edit.values.len() - start) as u32);
            }
            chunk.values = edit.values.len() - chunk_start;
        }
    }

    /// Create the new tokens, sentences and paragraphs.
    fn commit(
        &mut self,
        index: u32,
        edit: &mut Edit,
        gone: &[(ParagraphId, usize)],
        restored: &[(usize, Vec<TokenId>)],
    ) {
        let mut next = 0;
        let mut restored = restored.iter().peekable();
        for i in 0..edit.pieces.len() {
            if edit.pieces[i].paragraph != NONE {
                continue;
            }
            for k in edit.pieces[i].sentences.0..edit.pieces[i].sentences.1 {
                let s = edit.sentences[k];
                if s.sentence != NONE {
                    continue;
                }
                let id = self.page.sentences.len() as u32;
                edit.sentences[k].sentence = id;
                if let Some((_, tokens)) = restored.next_if(|r| r.0 == k) {
                    self.page.sentences.push(tokens.iter().copied());
                    self.page.restored.push(id);
                    self.by_sentence.push_front(s.key, id);
                    continue;
                }
                let mut ids = Vec::with_capacity(s.tokens.1 - s.tokens.0);
                for at in s.tokens.0..s.tokens.1 {
                    let t = match edit.matches.get(next) {
                        Some(&prev) if prev != NONE => {
                            let t = edit.prev_ids[prev as usize];
                            self.present[t as usize] = true;
                            t
                        }
                        _ => self.new_token(edit.tokens[at]),
                    };
                    ids.push(t);
                    next += 1;
                }
                self.page.sentences.push(ids);
                self.by_sentence.push_back(s.key, id);
            }
        }
        for piece in &mut edit.pieces {
            if piece.paragraph == NONE {
                let sentences = &edit.sentences[piece.sentences.0..piece.sentences.1];
                let id = self.page.paragraphs.push(sentences.iter().map(|s| s.sentence));
                self.page.paragraph_hashes.push(piece.raw as u16);
                self.paragraph_keys.push(piece.key);
                self.by_paragraph.push_back(piece.key, id);
                self.placed.push(false);
                piece.paragraph = id;
            }
            self.by_text.get_or_insert(piece.raw, piece.paragraph);
        }
        for &(p, _) in gone {
            for &s in self.page.paragraphs.get(p) {
                for &t in self.page.sentences.get(s) {
                    if !self.present[t as usize] {
                        self.removed_in[t as usize] = index;
                    }
                }
            }
        }
    }
}

/// Identifies a sentence by the strings of its tokens.
fn sentence_key(strings: impl Iterator<Item = StrId>) -> u64 {
    strings.fold(0x9f42_11c0_5bd3_e671, |key, s| mix(key, u64::from(s)))
}

/// Identifies a paragraph by its text, once mixed with the keys of its
/// sentences.
fn paragraph_key(hash: u16) -> u64 {
    u64::from(hash)
}

/// The buffers [`tokenize`] writes to, borrowed separately from the pieces.
type EditParts<'a> = (&'a str, &'a mut Vec<SentencePiece>, &'a mut Vec<StrId>, &'a mut SentenceScratch);

fn edit_parts(edit: &mut Edit) -> EditParts<'_> {
    (&edit.lower, &mut edit.sentences, &mut edit.tokens, &mut edit.sentence_scratch)
}

/// Split a paragraph into sentences and tokens, and derive its key. Returns
/// false if it has none at all, which takes a text made of `@@@@` markers.
fn tokenize(vocab: &mut Vocab, (lower, sentences, tokens, scratch): EditParts, piece: &mut Piece) -> bool {
    let first = sentences.len();
    let mut key = paragraph_key(piece.raw as u16);
    split::sentences(&lower[piece.text.0..piece.text.1], scratch, |s| {
        let start = tokens.len();
        split::tokens(s, vocab, tokens);
        let sentence = sentence_key(tokens[start..].iter().copied());
        key = mix(key, sentence);
        sentences.push(SentencePiece { key: sentence, tokens: (start, tokens.len()), sentence: NONE });
    });
    piece.key = key;
    piece.sentences = (first, sentences.len());
    sentences.len() > first
}

fn three_parts<T>(all: &[T], middle: Range<usize>) -> [&[T]; 3] {
    [&all[..middle.start], &all[middle.clone()], &all[middle.end..]]
}

fn set(keys: &[u64]) -> KeyTable {
    let mut set = KeyTable::with_capacity(keys.len());
    for &key in keys {
        set.get_or_insert(key, 0);
    }
    set
}

/// What to do with an old paragraph or sentence that has the right content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Take,
    /// Not usable at the moment.
    Pass,
    /// Of no use for this revision any more.
    Drop,
}

/// Searches the list of everything with the same content, without looking twice
/// at what has turned out to be of no use. Good for a single revision.
#[derive(Debug, Default)]
struct Searched {
    /// Where to begin, for lists with many useless items at the start.
    /// [`NONE`]: there is nothing left.
    starts: HashMap<u64, u32>,
}

impl Searched {
    fn find(&mut self, lists: &Buckets, key: u64, mut judge: impl FnMut(u32) -> Verdict) -> Option<u32> {
        let start = if self.starts.is_empty() { None } else { self.starts.get(&key).copied() };
        let mut at = start.map_or_else(|| lists.first(key), |item| Some(item).filter(|&i| i != NONE));
        // The number of useless items at the start and the first one after them.
        let (mut useless, mut after) = (0, None);
        let found = loop {
            let Some(item) = at else { break None };
            let verdict = judge(item);
            if verdict == Verdict::Take {
                break Some(item);
            }
            if verdict == Verdict::Drop && after.is_none() {
                useless += 1;
            } else {
                after = after.or(Some(item));
            }
            at = lists.next(item);
        };
        if useless > FEW {
            self.starts.insert(key, after.or(found).unwrap_or(NONE));
        }
        found
    }
}

impl Current {
    /// Paragraphs between `head` and `tail`.
    fn region(&self, head: &Extent, tail: &Extent) -> Range<usize> {
        head.size.paragraphs..self.paragraphs.len() - tail.size.paragraphs
    }

    /// Leading and trailing chunks that `new` has in common with the current
    /// text.
    fn unchanged(&self, old: &str, new: &str) -> (Extent, Extent) {
        let (mut head, mut tail) = (Extent::default(), Extent::default());
        let same = common_prefix(old.as_bytes(), new.as_bytes());
        let whole = same == old.len() && same == new.len();
        for (i, &chunk) in self.chunks.iter().enumerate() {
            // The last chunk has no blank line to separate it from additions.
            if head.size.bytes + chunk.bytes > same || (i + 1 == self.chunks.len() && !whole) {
                break;
            }
            head.size += chunk;
            head.chunks += 1;
        }
        let limit = old.len().min(new.len()) - head.size.bytes;
        let same = common_suffix(old.as_bytes(), new.as_bytes(), limit);
        for &chunk in self.chunks[head.chunks..].iter().rev() {
            let bytes = tail.size.bytes + chunk.bytes;
            // It must begin a chunk in the new text, too.
            let start = &new.as_bytes()[..new.len() - bytes.min(new.len())];
            if bytes > same || !(start.is_empty() || start.ends_with(b"\n\n")) {
                break;
            }
            tail.size += chunk;
            tail.chunks += 1;
        }
        (head, tail)
    }

    /// Replace the edited region.
    fn advance(
        &mut self,
        edit: &Edit,
        head: &Extent,
        tail: &Extent,
        middle: &[ParagraphId],
        keys: &[u64],
        text: &str,
    ) {
        fn splice<T: Copy>(all: &mut Vec<T>, head: usize, tail: usize, middle: impl Iterator<Item = T>) {
            let end = all.len() - tail;
            all.splice(head..end, middle);
        }
        let (h, t) = (&head.size, &tail.size);
        let count = |s: &str| s.chars().count();
        self.length = match &self.text {
            Some(old) if h.bytes + t.bytes > 0 => {
                self.length + count(&text[h.bytes..text.len() - t.bytes])
                    - count(&old[h.bytes..old.len() - t.bytes])
            }
            _ => count(text),
        };
        splice(&mut self.values, h.values, t.values, edit.values.iter().copied());
        splice(&mut self.flat, h.flat, t.flat, edit.flat.iter().copied());
        splice(&mut self.lens, h.paragraphs, t.paragraphs, edit.lens.iter().copied());
        splice(&mut self.keys, h.paragraphs, t.paragraphs, middle.iter().map(|&p| keys[p as usize]));
        splice(&mut self.paragraphs, h.paragraphs, t.paragraphs, middle.iter().copied());
        splice(&mut self.chunks, head.chunks, tail.chunks, edit.chunks.iter().copied());
    }
}

fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    const N: usize = 64;
    let blocks = a.chunks_exact(N).zip(b.chunks_exact(N)).take_while(|(x, y)| x == y).count() * N;
    blocks + a[blocks..].iter().zip(&b[blocks..]).take_while(|(x, y)| x == y).count()
}

fn common_suffix(a: &[u8], b: &[u8], limit: usize) -> usize {
    const N: usize = 64;
    let (a, b) = (&a[a.len() - limit..], &b[b.len() - limit..]);
    let blocks = a.rchunks_exact(N).zip(b.rchunks_exact(N)).take_while(|(x, y)| x == y).count() * N;
    let (a, b) = (&a[..a.len() - blocks], &b[..b.len() - blocks]);
    blocks + a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count()
}
