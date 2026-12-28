//! Contextual match keys (`_word_match_keys`).
//!
//! Ordinary tokens match by value. Wikitext punctuation matches by its local
//! syntax, so a `|` in a link never matches a `|` in an infobox, and the braces
//! of `{{cite web}}` never match those of `{{for-multi}}`.

use crate::hash::{KeyTable, mix};
use crate::vocab::{
    CLOSE_COMMENT, CLOSE_LINK, CLOSE_TEMPLATE, EQUALS, OPEN_COMMENT, OPEN_LINK, OPEN_TEMPLATE, PIPE, StrId,
    Vocab,
};

/// What a token matches by: its [`StrId`], or `COMPOSITE | index` for a
/// contextual key.
pub type Key = u32;

pub const COMPOSITE: Key = 1 << 31;

const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

/// Extra facts about the key of a `|` directly inside a template.
#[derive(Debug, Clone, Copy)]
struct TemplatePipe {
    /// Hash of the field name or argument number.
    field: u64,
    /// Hash of the template name as a token sequence.
    name: u64,
    /// Hash of the characters of the template name.
    glued: u64,
}

/// Interns contextual keys. Lives as long as its page, so equal keys keep
/// equal ids from one revision to the next.
#[derive(Debug, Clone, Default)]
pub struct Keys {
    table: KeyTable,
    pipes: Vec<Option<TemplatePipe>>,
    names: KeyTable,
    name_hashes: Vec<u64>,
    /// Some template name has been seen with two different tokenizations.
    spacing_variants: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Template,
    Link,
    Comment,
}

/// A construct that is open.
struct Frame {
    kind: Kind,
    /// Whether there is a template name or link target.
    named: bool,
    name: Hashes,
    /// Pipes seen so far.
    pipes: u64,
}

#[derive(Default)]
struct Stack {
    frames: Vec<Frame>,
    /// Number of frames of each kind.
    open: [usize; 3],
}

impl Stack {
    fn push(&mut self, kind: Kind, named: bool, name: Hashes) {
        self.open[kind as usize] += 1;
        self.frames.push(Frame { kind, named, name, pipes: 0 });
    }

    /// `_pop_construct`: close the innermost construct of this kind, along with
    /// anything left open inside it.
    fn pop(&mut self, kind: Kind) -> Option<Frame> {
        if self.open[kind as usize] == 0 {
            return None;
        }
        loop {
            let frame = self.frames.pop()?;
            self.open[frame.kind as usize] -= 1;
            if frame.kind == kind {
                return Some(frame);
            }
        }
    }
}

/// Hashes of a sequence of tokens and of its characters.
#[derive(Clone, Copy)]
struct Hashes {
    tokens: u64,
    glued: u64,
}

/// Memo for "the tokens from here up to the next stop token". Successive
/// questions about the same stretch are answered from the hashes of all its
/// suffixes, which keeps unbalanced markup from going quadratic.
#[derive(Default)]
struct Stretch {
    from: usize,
    stop: usize,
    /// `suffix[k]` is for `tokens[from + k..stop]`.
    suffix: Vec<Hashes>,
}

impl Stretch {
    /// End and hashes of the stretch beginning at `start`. The characters are
    /// only looked at if there is a vocabulary.
    fn at(
        &mut self,
        tokens: &[StrId],
        start: usize,
        vocab: Option<&Vocab>,
        is_stop: impl Fn(StrId) -> bool,
    ) -> (usize, Hashes) {
        if self.suffix.is_empty() || start < self.from || start > self.stop {
            self.from = start;
            self.stop = tokens[start..].iter().position(|&t| is_stop(t)).map_or(tokens.len(), |n| start + n);
            self.suffix.clear();
            self.suffix.resize(self.stop - start + 1, Hashes { tokens: SEED, glued: SEED });
            for i in (start..self.stop).rev() {
                let Hashes { tokens: rest, mut glued } = self.suffix[i - start + 1];
                if let Some(vocab) = vocab {
                    glued = vocab.get(tokens[i]).bytes().rev().fold(glued, |h, b| mix(h, u64::from(b)));
                }
                self.suffix[i - start] = Hashes { tokens: mix(rest, u64::from(tokens[i])), glued };
            }
        }
        (self.stop, self.suffix[start - self.from])
    }
}

impl Keys {
    /// Upper bound of `key.rotate_left(1)` over every key handed out so far.
    pub fn slot_bound(&self, vocab: &Vocab) -> usize {
        2 * vocab.len().max(self.pipes.len()) + 2
    }

    fn intern(&mut self, hash: u64) -> Key {
        let (index, found) = self.table.get_or_insert(hash, self.pipes.len() as u32);
        if !found {
            self.pipes.push(None);
        }
        COMPOSITE | index
    }

    fn intern_pipe(&mut self, field: u64, Hashes { tokens: name, glued }: Hashes) -> Key {
        let known = self.pipes.len();
        let key = self.intern(mix(mix(name, field), 6));
        if self.pipes.len() > known {
            let (seen, found) = self.names.get_or_insert(glued, self.name_hashes.len() as u32);
            if !found {
                self.name_hashes.push(name);
            } else if self.name_hashes[seen as usize] != name {
                self.spacing_variants = true;
            }
            self.pipes[known] = Some(TemplatePipe { field, name, glued });
        }
        key
    }

    /// Fill `out` with the key of each token.
    pub fn compute(&mut self, tokens: &[StrId], vocab: &Vocab, out: &mut Vec<Key>) {
        out.clear();
        out.extend_from_slice(tokens);
        let mut stack = Stack::default();
        let (mut names, mut links, mut fields) = (Stretch::default(), Stretch::default(), Stretch::default());
        // Last `{{`, `|` or `}}`, and the running hash of what follows it.
        let mut before: Option<usize> = None;
        let mut before_hash = SEED;
        let mut before_end = 0;
        for (i, &token) in tokens.iter().enumerate() {
            if token > EQUALS {
                continue;
            }
            match token {
                OPEN_TEMPLATE => {
                    let is_stop = |t| t == PIPE || t == CLOSE_TEMPLATE;
                    let (end, name) = names.at(tokens, i + 1, Some(vocab), is_stop);
                    if end > i + 1 {
                        out[i] = self.intern(mix(name.tokens, 1));
                    }
                    stack.push(Kind::Template, end > i + 1, name);
                }
                CLOSE_TEMPLATE => {
                    if let Some(f) = stack.pop(Kind::Template).filter(|f| f.named) {
                        out[i] = self.intern(mix(f.name.tokens, 2));
                    }
                }
                OPEN_LINK => {
                    let (end, name) = links.at(tokens, i + 1, None, |t| t == PIPE || t == CLOSE_LINK);
                    if end > i + 1 {
                        out[i] = self.intern(mix(name.tokens, 3));
                    }
                    stack.push(Kind::Link, end > i + 1, name);
                }
                CLOSE_LINK => {
                    if let Some(f) = stack.pop(Kind::Link).filter(|f| f.named) {
                        out[i] = self.intern(mix(f.name.tokens, 4));
                    }
                }
                OPEN_COMMENT => stack.push(Kind::Comment, false, Hashes { tokens: 0, glued: 0 }),
                CLOSE_COMMENT => {
                    stack.pop(Kind::Comment);
                }
                PIPE => match stack.frames.last_mut() {
                    Some(f) if f.kind == Kind::Link => {
                        let (_, option) = links.at(tokens, i + 1, None, |t| t == PIPE || t == CLOSE_LINK);
                        let h = mix(mix(f.name.tokens, option.tokens), f.pipes);
                        f.pipes += 1;
                        out[i] = self.intern(mix(h, 5));
                    }
                    Some(f) if f.kind == Kind::Template => {
                        let is_stop = |t| t == EQUALS || t == PIPE || t == CLOSE_TEMPLATE;
                        let (end, field) = fields.at(tokens, i + 1, None, is_stop);
                        let named = end > i + 1 && tokens.get(end) == Some(&EQUALS);
                        let field = if named { mix(field.tokens, 6) } else { mix(f.pipes, 7) };
                        f.pipes += 1;
                        let name = f.name;
                        out[i] = self.intern_pipe(field, name);
                    }
                    _ => {}
                },
                _ => {
                    // '=': the field name between it and the preceding '|'.
                    if let (Some(f), Some(p)) = (stack.frames.last(), before)
                        && f.kind == Kind::Template
                        && tokens[p] == PIPE
                        && i > p + 1
                    {
                        for &t in &tokens[before_end..i] {
                            before_hash = mix(before_hash, u64::from(t));
                        }
                        before_end = i;
                        out[i] = self.intern(mix(mix(f.name.tokens, before_hash), 8));
                    }
                }
            }
            if matches!(token, OPEN_TEMPLATE | CLOSE_TEMPLATE | PIPE) {
                before = Some(i);
                before_hash = SEED;
                before_end = i + 1;
            }
        }
    }

    fn pipe(&self, key: Key) -> Option<&TemplatePipe> {
        if key & COMPOSITE == 0 {
            return None;
        }
        self.pipes[(key & !COMPOSITE) as usize].as_ref()
    }

    /// `_pipe_key_changed_only_by_template_spacing`
    pub fn respaced(&self, prev: Key, curr: Key) -> bool {
        match (self.pipe(prev), self.pipe(curr)) {
            (Some(p), Some(c)) => p.field == c.field && p.name != c.name && p.glued == c.glued,
            _ => false,
        }
    }

    /// `_has_template_name_spacing_change`
    pub fn has_spacing_change(&self, prev: &[Key], curr: &[Key]) -> bool {
        if !self.spacing_variants {
            return false;
        }
        let names = |keys: &[Key]| {
            let mut v: Vec<_> =
                keys.iter().filter_map(|&k| self.pipe(k)).map(|p| (p.glued, p.name)).collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let (prev, curr) = (names(prev), names(curr));
        prev.iter().any(|&(glued, name)| {
            let from = curr.partition_point(|c| c.0 < glued);
            curr[from..].iter().take_while(|c| c.0 == glued).any(|c| c.1 != name)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::split::tokens;

    fn keys(state: &mut (Vocab, Keys), text: &str) -> Vec<Key> {
        let mut ids = vec![];
        tokens(text, &mut state.0, &mut ids);
        let mut out = vec![];
        state.1.compute(&ids, &state.0, &mut out);
        out
    }

    #[test]
    fn markup_matches_by_context() {
        let s = &mut (Vocab::default(), Keys::default());
        let a = keys(s, "{{cite web|url=x|7}} [[foo|bar]] = |");
        let b = keys(s, "{{cite web|7|url=x}} [[foo|baz]] = |");
        // {{ cite web | url = x | 7 }} [[ foo | bar ]] = |
        // 0  1    2   3 4   5 6 7 8 9  10 11  12 13 14 15 16
        assert_eq!(a[0], b[0]);
        assert_eq!(a[9], b[9]);
        assert_eq!(a[3], b[5], "named fields match wherever they stand");
        assert_eq!(a[5], b[7]);
        assert_ne!(a[7], b[3], "positional arguments match by number");
        assert_ne!(a[12], b[12], "link options match by content");
        assert_eq!(a[10], b[10]);
        assert_eq!(a[15], EQUALS);
        assert_eq!(a[16], PIPE);
        assert_ne!(a[0], keys(s, "{{cite book|x}}")[0]);
    }

    #[test]
    fn unbalanced_markup_is_linear() {
        let s = &mut (Vocab::default(), Keys::default());
        let start = std::time::Instant::now();
        keys(s, &"{{ ".repeat(200_000));
        keys(s, &"[[ ".repeat(200_000));
        keys(s, &format!("{{{{a|{}", "= ".repeat(200_000)));
        keys(s, &format!("{}{}", "[[a ".repeat(200_000), "b }} ".repeat(200_000)));
        keys(s, &format!("{}{}", "{{a ".repeat(200_000), "| }} ".repeat(200_000)));
        assert!(start.elapsed().as_secs() < 5);
    }

    #[test]
    fn respaced_template_names() {
        let s = &mut (Vocab::default(), Keys::default());
        let a = keys(s, "{{info box|a=1|2}}");
        assert!(!s.1.has_spacing_change(&a, &a));
        let b = keys(s, "{{infobox|a=1|2}}");
        assert!(s.1.has_spacing_change(&a, &b));
        assert!(!s.1.has_spacing_change(&a, &a));
        assert!(s.1.respaced(a[3], b[2]));
        assert!(!s.1.respaced(a[3], b[6]));
    }
}
