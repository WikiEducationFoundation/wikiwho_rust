//! Compare the marked up HTML of two implementations of WhoColor, word by word.

use anyhow::{Context, Result};
use serde_json::Value;
use wikiwho_attribute::tokenize;

/// A visible word and the number of the token whose span it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    pub text: String,
    pub token: Option<u32>,
}

/// A page from `scripts/reference_highlight.py`.
#[derive(Debug, Clone)]
pub struct Page {
    pub title: String,
    pub tokens: Vec<String>,
    pub html: String,
    /// The HTML as marked up by the reference.
    pub expected: String,
}

impl Page {
    pub fn parse(line: &str) -> Result<Self> {
        let page: Value = serde_json::from_str(line)?;
        let string =
            |name: &str| page[name].as_str().map(str::to_owned).with_context(|| format!("no {name}"));
        let tokens = page["tokens"].as_array().context("no tokens")?;
        Ok(Self {
            title: string("title")?,
            tokens: tokens.iter().filter_map(|token| Some(token.as_str()?.to_owned())).collect(),
            html: string("html")?,
            expected: string("expected")?,
        })
    }

    pub fn highlight(&self) -> String {
        let tokens: Vec<&str> = self.tokens.iter().map(String::as_str).collect();
        wikiwho_whocolor::highlight(&self.html, &tokens, |_| "1")
    }
}

/// The visible words of a page. Knows nothing about the meaning of elements,
/// except that style sheets are not text.
pub fn visible(html: &str) -> Vec<Word> {
    let mut words = Vec::new();
    let mut spans: Vec<Option<u32>> = Vec::new();
    let mut rest = html;
    while !rest.is_empty() {
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = &comment[comment.find("-->").map_or(comment.len(), |n| n + 3)..];
        } else if rest.starts_with('<') {
            let mut quote = None;
            let end = rest.bytes().position(|b| {
                match quote {
                    None if matches!(b, b'"' | b'\'') => quote = Some(b),
                    Some(q) if q == b => quote = None,
                    _ => {}
                }
                b == b'>' && quote.is_none()
            });
            let (tag, after) = rest.split_at(end.map_or(rest.len(), |n| n + 1));
            rest = after;
            if tag.starts_with("<style") {
                rest = &rest[rest.find("</style>").unwrap_or(rest.len())..];
            } else if tag.starts_with("<span") {
                let id = tag.strip_prefix("<span class=\"editor-token").and_then(|tag| {
                    let id = &tag[tag.find("id=\"token-")? + 10..];
                    id[..id.find('"')?].parse().ok()
                });
                spans.push(id);
            } else if tag.starts_with("</span") {
                spans.pop();
            }
        } else {
            let (text, after) = rest.split_at(rest.find('<').unwrap_or(rest.len()));
            rest = after;
            let token = spans.iter().rev().find_map(|&span| span);
            let text = wikiwho_whocolor::decode(text).to_lowercase();
            tokenize(&text, |range| words.push(Word { text: text[range].to_owned(), token }));
        }
    }
    words
}

/// More edits than this would take too much memory.
const MOST_EDITS: isize = 8000;

/// Pairs of equal words, by Myers' algorithm. `None` if the texts are too
/// different.
pub fn matching(a: &[Word], b: &[Word]) -> Option<Vec<(usize, usize)>> {
    let (rows, columns) = (a.len() as isize, b.len() as isize);
    let same = |x: isize, y: isize| a[x as usize].text == b[y as usize].text;
    // How far we get on each diagonal `x - y` with a number of edits.
    let middle = rows + columns + 1;
    let mut ends = vec![0isize; 2 * middle as usize + 1];
    let previous = |ends: &[isize], first: isize, k: isize, edits: isize| {
        let end = |k: isize| ends[(k - first) as usize];
        if k == -edits || (k != edits && end(k - 1) < end(k + 1)) { k + 1 } else { k - 1 }
    };
    let mut history: Vec<Vec<isize>> = Vec::new();
    'search: for edits in 0..=rows + columns {
        if edits > MOST_EDITS {
            return None;
        }
        history.push(ends[(middle - edits - 1) as usize..=(middle + edits + 1) as usize].to_vec());
        for k in (-edits..=edits).step_by(2) {
            let from = previous(&ends, -middle, k, edits);
            let mut x = ends[(middle + from) as usize] + isize::from(from < k);
            while x < rows && x - k < columns && same(x, x - k) {
                x += 1;
            }
            ends[(middle + k) as usize] = x;
            if x >= rows && x - k >= columns {
                break 'search;
            }
        }
    }
    let (mut x, mut y) = (rows, columns);
    let mut pairs = Vec::new();
    for (edits, ends) in history.iter().enumerate().rev() {
        let edits = edits as isize;
        let from = previous(ends, -edits - 1, x - y, edits);
        let (from_x, from_y) = (ends[(from + edits + 1) as usize], ends[(from + edits + 1) as usize] - from);
        while x > from_x && y > from_y && x > 0 && y > 0 {
            (x, y) = (x - 1, y - 1);
            pairs.push((x as usize, y as usize));
        }
        (x, y) = (from_x, from_y);
    }
    pairs.reverse();
    debug_assert!(pairs.iter().all(|&(x, y)| a[x].text == b[y].text));
    Some(pairs)
}
