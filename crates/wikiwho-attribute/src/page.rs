//! The analysed history of a page, as plain data.
//!
//! A page is a list of paragraphs, a paragraph a list of sentences and a
//! sentence a list of tokens. All of them are numbered in order of creation and
//! never change; a revision merely selects paragraphs. This is all there is to
//! know about a page: which revision introduced a token follows from its number,
//! and when it was removed and brought back from the revisions it is part of.

use std::fmt;

pub type TokenId = u32;
pub type SentenceId = u32;
pub type ParagraphId = u32;

/// Variable-length lists of ids, stored back to back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lists {
    ends: Vec<u32>,
    items: Vec<u32>,
}

impl Lists {
    pub fn with_capacity(lists: usize, items: usize) -> Self {
        Self { ends: Vec::with_capacity(lists), items: Vec::with_capacity(items) }
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    #[inline]
    pub fn get(&self, id: u32) -> &[u32] {
        let i = id as usize;
        let start = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        &self.items[start..self.ends[i] as usize]
    }

    /// Append a list and return its id.
    pub fn push(&mut self, items: impl IntoIterator<Item = u32>) -> u32 {
        self.items.extend(items);
        self.ends.push(self.items.len() as u32);
        self.ends.len() as u32 - 1
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &[u32]> {
        (0..self.len() as u32).map(|i| self.get(i))
    }

    /// Total length of all lists.
    pub fn total(&self) -> usize {
        self.items.len()
    }
}

/// Strings, stored back to back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Strings {
    text: String,
    ends: Vec<u32>,
}

impl Strings {
    pub fn with_capacity(strings: usize, bytes: usize) -> Self {
        Self { text: String::with_capacity(bytes), ends: Vec::with_capacity(strings) }
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    #[inline]
    pub fn get(&self, id: u32) -> &str {
        let i = id as usize;
        let start = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        &self.text[start..self.ends[i] as usize]
    }

    /// Append a string and return its id.
    pub fn push(&mut self, s: &str) -> u32 {
        self.text.push_str(s);
        self.ends.push(self.text.len() as u32);
        self.ends.len() as u32 - 1
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &str> {
        (0..self.len() as u32).map(|i| self.get(i))
    }

    /// Total length of all strings.
    pub fn total(&self) -> usize {
        self.text.len()
    }
}

/// Who made a revision. Both parts are empty when the name is suppressed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Editor {
    /// Zero for anonymous editors, `None` if unknown.
    pub user_id: Option<u64>,
    pub name: String,
}

/// The way WikiWho refers to editors: by their user id, or if there is none by
/// `0|` and their name.
impl fmt::Display for Editor {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.user_id {
            Some(0) => write!(f, "0|{}", self.name),
            Some(id) => write!(f, "{id}"),
            None => Ok(()),
        }
    }
}

/// An analysed revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub rev_id: u64,
    pub timestamp: i64,
    /// Index into [`Page::editors`].
    pub editor: u32,
    /// `None` for revisions rejected as vandalism, which leave no trace in the
    /// attribution, or else how the list of paragraphs changed.
    pub change: Option<Change>,
    /// Number of tokens created up to and including this revision.
    pub tokens_end: u32,
}

/// The paragraphs of a revision, relative to the previous accepted one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Change {
    /// Paragraphs kept at the start ...
    pub head: u32,
    /// ... and at the end of the list,
    pub tail: u32,
    /// and those now in between.
    pub middle: Vec<ParagraphId>,
}

impl Change {
    /// The change from `old` to `new`, which are preceded by `head` and followed
    /// by `tail` unchanged paragraphs.
    pub fn between(head: usize, old: &[ParagraphId], new: &[ParagraphId], tail: usize) -> Self {
        let same = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let (old, new, head) = (&old[same..], &new[same..], head + same);
        if old.is_empty() && new.is_empty() {
            // Nothing happened. Let there be only one way to say so.
            return Self { head: (head + tail) as u32, ..Self::default() };
        }
        let same = old.iter().rev().zip(new.iter().rev()).take_while(|(a, b)| a == b).count();
        let middle = new[..new.len() - same].to_vec();
        Self { head: head as u32, tail: (tail + same) as u32, middle }
    }

    /// The replaced part of the previous list, which had `len` paragraphs.
    pub fn region(&self, len: usize) -> std::ops::Range<usize> {
        self.head as usize..len - self.tail as usize
    }
}

/// The analysed history of one page. Built by an [`Analyzer`](crate::Analyzer).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    pub tokens: Strings,
    /// Tokens of each sentence.
    pub sentences: Lists,
    /// Sentences put together again from the remains of an old one, in order.
    /// They take precedence over their equals when looking for a match.
    pub restored: Vec<SentenceId>,
    /// Sentences of each paragraph.
    pub paragraphs: Lists,
    /// Hash of the exact text of each paragraph. Tells apart those that only
    /// differ in white space.
    pub paragraph_hashes: Vec<u16>,
    pub revisions: Vec<Revision>,
    pub editors: Vec<Editor>,
    /// Content hashes of the rejected revisions, in order.
    pub rejected: Vec<u64>,
    /// Length in code points of the latest accepted revision.
    pub length: u32,
}
