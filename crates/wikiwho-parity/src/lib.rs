//! Comparing the analyzer with the Python reference.
//!
//! There are two sources of truth, both made by scripts that run the reference:
//!
//! * [`Dump`]: everything it found out about one real page history
//!   (`scripts/reference_dump.py`).
//! * [`Random`]: a large number of random page histories together with digests of
//!   the result (`scripts/reference_fuzz.py`).

pub mod markup;

use anyhow::{Context, Result, bail, ensure};
use md5::{Digest, Md5};
use serde_json::{Value, json};
use wikiwho_attribute::{Analyzer, Editor, NewRevision, Page, TokenId};
use wikiwho_mwclient::time;

/// Whether the analyzer is replaced between revisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resume {
    Never,
    /// Rebuild it from the bare page before every so many revisions, after
    /// writing the page to a file and reading it back, so to say.
    Every(usize),
}

impl Resume {
    pub fn apply(self, index: usize, analyzer: Analyzer) -> Result<Analyzer> {
        match self {
            Resume::Every(n) if index % n == n - 1 => {
                let page = wikiwho_storage::decode(&wikiwho_storage::encode(analyzer.page()))?;
                ensure!(&page == analyzer.page(), "storing the page changed it");
                Ok(Analyzer::resume(page))
            }
            _ => Ok(analyzer),
        }
    }
}

fn hex(digest: Md5) -> String {
    digest.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Digest of the tokens of a revision.
pub fn digest(tokens: impl Iterator<Item = TokenId>) -> String {
    let mut digest = Md5::new();
    for t in tokens {
        digest.update(t.to_le_bytes());
    }
    hex(digest)
}

/// What is known about a token, with revisions given by `name`.
fn describe(page: &Page, name: impl Fn(u32) -> u64) -> Vec<Value> {
    let all: Vec<TokenId> = (0..page.tokens.len() as u32).collect();
    let histories = page.histories(&all);
    let names = |indexes: &mut dyn Iterator<Item = u32>| -> Vec<u64> { indexes.map(&name).collect() };
    (0..all.len())
        .map(|i| {
            json!([
                i,
                name(histories.origin(i)),
                names(&mut histories.returns(i)),
                names(&mut histories.removals(i)),
                page.tokens.get(i as u32),
            ])
        })
        .collect()
}

/// A revision as returned by the MediaWiki API, in either of its formats.
/// `None` if the text is not public.
pub fn revision_from_api(r: &Value) -> Result<Option<NewRevision>> {
    let flag = |path: &str| r.pointer(path).is_some_and(|v| *v != Value::Bool(false));
    let hidden = ["/texthidden", "/textmissing", "/slots/main/texthidden", "/slots/main/textmissing"];
    if hidden.into_iter().any(flag) {
        return Ok(None);
    }
    let text = ["/*", "/content", "/slots/main/*", "/slots/main/content"]
        .iter()
        .find_map(|path| r.pointer(path)?.as_str());
    Ok(Some(NewRevision {
        rev_id: r["revid"].as_u64().context("revision without id")?,
        timestamp: r["timestamp"].as_str().and_then(time::parse).unwrap_or_default(),
        editor: Editor {
            user_id: r["userid"].as_u64(),
            name: r["user"].as_str().unwrap_or_default().to_owned(),
        },
        minor_with_comment: flag("/minor") && r["comment"].as_str().is_some_and(|c| !c.is_empty()),
        text: text.unwrap_or_default().to_owned(),
    }))
}

/// Read a page history: a list of revisions, an object containing one, or one
/// revision per line.
pub fn read_history(json: &str) -> Result<Vec<NewRevision>> {
    let revisions = match serde_json::from_str(json) {
        Ok(Value::Array(revisions)) => revisions,
        Ok(mut page) => match page["revisions"].take() {
            Value::Array(revisions) => revisions,
            _ => bail!("no revisions"),
        },
        Err(_) => json.lines().map(serde_json::from_str).collect::<Result<_, _>>()?,
    };
    revisions.iter().filter_map(|r| revision_from_api(r).transpose()).collect()
}

/// Output of `scripts/reference_dump.py`.
#[derive(Debug, Default)]
pub struct Dump {
    /// Time the reference took.
    pub milliseconds: f64,
    rejected: Vec<u64>,
    /// Id, number of tokens and digest of each accepted revision.
    revisions: Vec<(u64, usize, String)>,
    tokens: Vec<Value>,
}

/// Outcome of comparing a page with a [`Dump`].
#[derive(Debug, Default)]
pub struct Comparison {
    pub revisions: (usize, usize),
    pub tokens: (usize, usize),
    /// The first few differences.
    pub differences: Vec<String>,
}

impl Dump {
    pub fn parse(text: &str) -> Result<Self> {
        let mut dump = Self::default();
        for line in text.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            let list = |s: &str| -> Result<Vec<u64>> {
                Ok(s.split(',').filter(|s| !s.is_empty()).map(str::parse).collect::<Result<_, _>>()?)
            };
            match fields[..] {
                ["T", _] => {}
                ["E", milliseconds] => dump.milliseconds = milliseconds.parse()?,
                ["S", rev_id] => dump.rejected.push(rev_id.parse()?),
                ["R", rev_id, count, digest] => {
                    dump.revisions.push((rev_id.parse()?, count.parse()?, digest.to_owned()));
                }
                ["W", id, origin, _last, returns, removals, value] => dump.tokens.push(json!([
                    id.parse::<u64>()?,
                    origin.parse::<u64>()?,
                    list(returns)?,
                    list(removals)?,
                    serde_json::from_str::<Value>(value)?,
                ])),
                _ => bail!("cannot read {line:?}"),
            }
        }
        Ok(dump)
    }

    /// Compare with a page and the digests of its accepted revisions.
    pub fn compare(&self, page: &Page, digests: &[(u64, usize, String)]) -> Comparison {
        let mut result = Comparison::default();
        let mut compare = |what: &str, ours: &[Value], theirs: &[Value]| {
            let same = ours.iter().zip(theirs).filter(|(a, b)| a == b).count();
            let total = ours.len().max(theirs.len());
            let different = (0..total).filter(|&i| ours.get(i) != theirs.get(i));
            result.differences.extend(
                different
                    .take(3)
                    .map(|i| format!("{what} {i}: found {:?} instead of {:?}", ours.get(i), theirs.get(i))),
            );
            (same, total)
        };
        let revision = |(id, count, digest): &(u64, usize, String)| json!([id, count, digest]);
        let rejected: Vec<Value> =
            page.revisions.iter().filter(|r| r.change.is_none()).map(|r| json!(r.rev_id)).collect();
        let theirs: Vec<Value> = self.rejected.iter().map(|&id| json!(id)).collect();
        let (same_rejected, all_rejected) = compare("rejected revision", &rejected, &theirs);
        let ours: Vec<Value> = digests.iter().map(revision).collect();
        let theirs: Vec<Value> = self.revisions.iter().map(revision).collect();
        let (same, all) = compare("revision", &ours, &theirs);
        let ours = describe(page, |index| page.revisions[index as usize].rev_id);
        let tokens = compare("token", &ours, &self.tokens);
        result.revisions = (same + same_rejected, all + all_rejected);
        result.tokens = tokens;
        result
    }
}

/// One line of the output of `scripts/reference_fuzz.py`: a random history.
#[derive(Debug)]
pub struct Random {
    pub id: String,
    pub revisions: Vec<NewRevision>,
    /// Digest of the tokens of each revision, unless rejected.
    digests: Vec<Option<String>>,
    /// Digest of the description of all tokens.
    tokens: String,
}

impl Random {
    pub fn parse(line: &str) -> Result<Self> {
        let v: Value = serde_json::from_str(line)?;
        let mut revisions = Vec::new();
        let mut text: Vec<char> = Vec::new();
        for (i, r) in v["revisions"].as_array().context("no revisions")?.iter().enumerate() {
            // Characters shared with the previous text at the start and end, and
            // those in between.
            let count = |i: usize| r[i].as_u64().map(|n| n as usize).context("number expected");
            let (start, end) = (count(0)?, count(1)?);
            let middle = r[2].as_str().context("text expected")?;
            let tail = text.split_off(text.len() - end);
            text.truncate(start);
            text.extend(middle.chars().chain(tail));
            revisions.push(NewRevision {
                rev_id: i as u64 + 1,
                timestamp: 0,
                editor: Editor::default(),
                minor_with_comment: r[3] == 1,
                text: text.iter().collect(),
            });
        }
        let digests = v["expected"].as_array().context("no digests")?;
        Ok(Self {
            id: v["id"].as_str().context("no id")?.to_owned(),
            revisions,
            digests: digests.iter().map(|d| d.as_str().map(str::to_owned)).collect(),
            tokens: v["tokens"].as_str().context("no digest")?.to_owned(),
        })
    }

    /// Analyse the history in several ways. Fails at the first difference.
    /// Storing the page after each revision takes most of the time, so that is
    /// done for a part of the pages.
    pub fn check(&self, number: usize) -> Result<()> {
        let often = [1, 3, 4, 5, 6, 7, 8, 9][number % 8];
        for resume in [Resume::Never, Resume::Every(often)] {
            self.check_with(resume).with_context(|| format!("page {} ({resume:?})", self.id))?;
        }
        Ok(())
    }

    fn check_with(&self, resume: Resume) -> Result<()> {
        let mut analyzer = Analyzer::new();
        for (i, (revision, digest)) in self.revisions.iter().zip(&self.digests).enumerate() {
            analyzer = resume.apply(i, analyzer)?;
            let accepted = analyzer.push(revision.clone());
            let found = accepted.then(|| self::digest(analyzer.tokens()));
            ensure!(found == *digest, "different tokens in revision {} of {}", i + 1, self.revisions.len());
        }
        let mut digest = Md5::new();
        for token in describe(analyzer.page(), |index| u64::from(index) + 1) {
            digest.update(token.to_string());
            digest.update("\n");
        }
        ensure!(hex(digest) == self.tokens, "different token histories");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn histories_in_all_formats() {
        let old = json!([
            {"revid": 1, "timestamp": "2020-01-01T00:00:00Z", "userid": 5, "user": "A", "comment": "", "*": "One"},
            {"revid": 2, "timestamp": "2020-01-01T00:00:01Z", "userhidden": "", "comment": "", "texthidden": ""},
            {"revid": 3, "timestamp": "2020-01-01T00:00:02Z", "userid": 0, "user": "::1", "comment": "c",
             "minor": "", "*": "Two"},
        ]);
        let slots = |slot: Value| json!({ "main": slot });
        let new = [
            json!({"revid": 1, "timestamp": "2020-01-01T00:00:00Z", "userid": 5, "user": "A", "comment": "",
                   "minor": false, "slots": slots(json!({"content": "One"}))}),
            json!({"revid": 2, "timestamp": "2020-01-01T00:00:01Z", "userhidden": true, "comment": "",
                   "minor": false, "slots": slots(json!({"texthidden": true}))}),
            json!({"revid": 3, "timestamp": "2020-01-01T00:00:02Z", "userid": 0, "user": "::1", "comment": "c",
                   "minor": true, "slots": slots(json!({"content": "Two"}))}),
        ];
        let lines = new.iter().map(|r| format!("{r}\n")).collect::<String>();
        for history in
            [old.to_string(), json!({ "revisions": old }).to_string(), json!(new).to_string(), lines]
        {
            let revisions = read_history(&history).unwrap();
            let summary: Vec<_> = revisions
                .iter()
                .map(|r| (r.rev_id, r.timestamp % 60, r.editor.to_string(), r.minor_with_comment, &*r.text))
                .collect();
            let expected = [(1, 0, "5".to_owned(), false, "One"), (3, 2, "0|::1".to_owned(), true, "Two")];
            assert_eq!(summary, expected, "{history}");
        }
    }
}
