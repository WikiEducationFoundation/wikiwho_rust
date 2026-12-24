//! What we send, in the format of the original service. See API.md.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use md5::{Digest, Md5};
use serde::ser::{Serialize, Serializer};
use wikiwho_attribute::{Editor, Histories, Page};
use wikiwho_mwclient::PageInfo;
use wikiwho_mwclient::time::format;

use crate::pages::{Analysis, Scope};

/// Which properties of tokens to include.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Properties {
    pub o_rev_id: bool,
    pub editor: bool,
    pub token_id: bool,
    pub inbound: bool,
    pub outbound: bool,
}

/// Says how much of the history was looked at. Only for pages that are not
/// stored, because the original service does not have those.
#[derive(serde::Serialize)]
struct Window {
    namespace: i64,
    ephemeral: bool,
    /// Whatever has its origin in this revision could be older. There is none
    /// if we have seen the whole history.
    window_start_rev_id: Option<u64>,
    window_revisions: usize,
}

impl Window {
    fn new(info: &PageInfo, analysis: &Analysis, scope: Scope) -> Option<Self> {
        let revisions = &analysis.page.revisions;
        let start = revisions.iter().find(|revision| revision.change.is_some()).map(|r| r.rev_id);
        (scope != Scope::Stored).then_some(Self {
            namespace: info.namespace,
            ephemeral: true,
            window_start_rev_id: start.filter(|_| !analysis.complete),
            window_revisions: revisions.len(),
        })
    }
}

/// A JSON object made of pairs, in this order.
struct Pairs<T>(T);

impl<K: Serialize, V: Serialize, T: Iterator<Item = (K, V)> + Clone> Serialize for Pairs<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.clone())
    }
}

/// The editors of a page. All lists go by their index in the page.
struct Editors {
    codes: Vec<String>,
    /// Names of CSS classes.
    classes: Vec<String>,
    names: Vec<String>,
    /// First index of the same editor. Those with an account can change their
    /// name.
    first: Vec<u32>,
}

impl Editors {
    fn new(page: &Page) -> Self {
        let codes: Vec<String> = page.editors.iter().map(Editor::to_string).collect();
        let mut known: HashMap<&str, (u32, usize)> = HashMap::new();
        for (i, code) in codes.iter().enumerate() {
            known.entry(code).or_insert((i as u32, i)).1 = i;
        }
        let first = codes.iter().map(|code| known[code.as_str()].0).collect();
        let is_anonymous = |code: &str| code.starts_with("0|");
        let classes = codes.iter().map(|code| if is_anonymous(code) { md5(code) } else { code.clone() });
        let names = codes.iter().map(|code| match known[code.as_str()].1 {
            _ if is_anonymous(code) => code.clone(),
            last => page.editors[last].name.clone(),
        });
        Self { first, classes: classes.collect(), names: names.collect(), codes }
    }
}

fn md5(text: &str) -> String {
    Md5::digest(text).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn to_json(value: &impl Serialize) -> Vec<u8> {
    // Fails only for maps with strange keys.
    serde_json::to_vec(value).unwrap_or_default()
}

/// Who added each token of a revision, and when it was removed and restored.
pub fn rev_content(
    info: &PageInfo,
    analysis: &Analysis,
    scope: Scope,
    index: usize,
    properties: Properties,
) -> Vec<u8> {
    #[derive(serde::Serialize)]
    struct Answer<R> {
        article_title: String,
        page_id: u64,
        #[serde(flatten)]
        window: Option<Window>,
        success: bool,
        message: Option<String>,
        revisions: [R; 1],
    }
    #[derive(serde::Serialize)]
    struct Content<'a> {
        editor: &'a str,
        time: String,
        tokens: Vec<Token<'a>>,
    }
    #[derive(serde::Serialize)]
    #[serde(rename_all = "snake_case")]
    struct Token<'a> {
        str: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        o_rev_id: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        editor: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        token_id: Option<u32>,
        #[serde(rename = "in", skip_serializing_if = "Option::is_none")]
        inbound: Option<Vec<u64>>,
        #[serde(rename = "out", skip_serializing_if = "Option::is_none")]
        outbound: Option<Vec<u64>>,
    }

    let page = &analysis.page;
    let editors = Editors::new(page);
    let ids = page.revision_tokens(index);
    let histories = page.histories(&ids);
    let rev_id = |index: u32| page.revisions[index as usize].rev_id;
    let editor = |index: u32| &*editors.codes[page.revisions[index as usize].editor as usize];
    let tokens = ids.iter().enumerate().map(|(i, &id)| Token {
        str: page.tokens.get(id),
        o_rev_id: properties.o_rev_id.then(|| rev_id(histories.origin(i))),
        editor: properties.editor.then(|| editor(histories.origin(i))),
        token_id: properties.token_id.then_some(id),
        inbound: properties.inbound.then(|| histories.returns(i).map(rev_id).collect()),
        outbound: properties.outbound.then(|| histories.removals(i).map(rev_id).collect()),
    });
    let revision = &page.revisions[index];
    let content =
        Content { editor: editor(index as u32), time: format(revision.timestamp), tokens: tokens.collect() };
    to_json(&Answer {
        article_title: info.title.replace(' ', "_"),
        page_id: info.id,
        window: Window::new(info, analysis, scope),
        success: true,
        message: None,
        revisions: [Pairs(std::iter::once((revision.rev_id, &content)))],
    })
}

/// How often did editors undo what others did to a token?
fn conflicts(histories: &Histories, i: usize, editor: impl Fn(u32) -> u32) -> u32 {
    let mut score = 0;
    // Who restored it last?
    let mut before = None;
    let mut returns = histories.returns(i);
    for removal in histories.removals(i) {
        let remover = editor(removal);
        score += u32::from(before.is_some_and(|before| before != remover));
        if let Some(back) = returns.next() {
            let restorer = editor(back);
            score += u32::from(restorer != remover);
            before = Some(restorer);
        }
    }
    score
}

/// The HTML of a revision, with a `<span>` around each token that tells who
/// added it, and more about each token.
pub fn whocolor(
    info: &PageInfo,
    analysis: &Analysis,
    scope: Scope,
    index: usize,
    html: &str,
    title: &str,
) -> Vec<u8> {
    #[derive(serde::Serialize)]
    struct Answer<'a, R> {
        extended_html: String,
        /// Name, class and percentage of tokens.
        present_editors: Vec<(&'a str, &'a str, f64)>,
        tokens: Vec<Token<'a>>,
        /// Time, previous revision, class and name of the editor by revision.
        revisions: R,
        biggest_conflict_score: u32,
        #[serde(flatten)]
        window: Option<Window>,
        success: bool,
        rev_id: u64,
        page_title: &'a str,
    }
    /// Conflict score, text, origin, returns, removals, class and age.
    type Token<'a> = (u32, &'a str, u64, Vec<u64>, Vec<u64>, &'a str, f64);

    let page = &analysis.page;
    let editors = Editors::new(page);
    let ids = page.revision_tokens(index);
    let histories = page.histories(&ids);
    let rev_id = |index: u32| page.revisions[index as usize].rev_id;
    let editor = |index: u32| editors.first[page.revisions[index as usize].editor as usize];
    let class = |i: usize| &*editors.classes[editor(histories.origin(i)) as usize];

    let strings: Vec<&str> = ids.iter().map(|&id| page.tokens.get(id)).collect();
    let extended_html = wikiwho_whocolor::highlight(html, &strings, |i| class(i as usize));

    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let tokens = strings.iter().enumerate().map(|(i, token)| {
        let origin = &page.revisions[histories.origin(i) as usize];
        (
            conflicts(&histories, i, editor),
            *token,
            origin.rev_id,
            histories.returns(i).map(rev_id).collect(),
            histories.removals(i).map(rev_id).collect(),
            class(i),
            (now - origin.timestamp) as f64,
        )
    });
    let tokens: Vec<Token> = tokens.collect();

    // Those with most tokens first, or if equal in order of appearance.
    let mut counts: Vec<(u32, usize)> = Vec::new();
    let mut place = vec![usize::MAX; page.editors.len()];
    for i in 0..ids.len() {
        let editor = editor(histories.origin(i));
        let place = &mut place[editor as usize];
        if *place == usize::MAX {
            *place = counts.len();
            counts.push((editor, 0));
        }
        counts[*place].1 += 1;
    }
    counts.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
    let present_editors = counts.into_iter().map(|(editor, count)| {
        let editor = editor as usize;
        (&*editors.names[editor], &*editors.classes[editor], count as f64 * 100.0 / ids.len() as f64)
    });

    let accepted = page.revisions.iter().filter(|revision| revision.change.is_some());
    let parents = std::iter::once(0).chain(accepted.clone().map(|revision| revision.rev_id));
    let revisions = accepted.zip(parents).map(|(revision, parent)| {
        let editor = revision.editor as usize;
        (
            revision.rev_id,
            (format(revision.timestamp), parent, &editors.classes[editor], &editors.names[editor]),
        )
    });

    to_json(&Answer {
        extended_html,
        present_editors: present_editors.collect(),
        biggest_conflict_score: tokens.iter().map(|token| token.0).max().unwrap_or(0),
        tokens,
        revisions: Pairs(revisions),
        window: Window::new(info, analysis, scope),
        success: true,
        rev_id: page.revisions[index].rev_id,
        page_title: title,
    })
}
