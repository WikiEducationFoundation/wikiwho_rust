//! WhoColor: show who wrote what in the HTML of a wiki page.
//!
//! The original (<https://github.com/wikimedia/WhoColor>) adds a `<span>` around
//! every token of the wikitext and has MediaWiki render the result. That takes
//! as long as saving the page, and can break it. We take the HTML that readers
//! see, which MediaWiki has at hand, and look for the tokens in there. The
//! spans are the same.

mod align;
mod html;
mod notes;
mod source;
mod words;

use align::align;
pub use html::decode;

/// Part of the HTML that belongs to a token, from where to where.
type Span = (u32, u32, u32);

/// Add a `<span>` around each part of `html` that comes from one of the
/// `tokens`. Its id is the number of the token, and its class what `class`
/// returns for that.
pub fn highlight<'a>(html: &str, tokens: &[&str], class: impl Fn(u32) -> &'a str) -> String {
    let page = html::read(html);
    let source = source::read(tokens, &page.urls);
    let mut spans = Vec::new();
    let found = matches(&page.main, &source.main);
    mark(&page, &page.main, &source.main, &found, &mut spans);
    for (shown, written) in notes::pairs(&page.notes, &source.notes) {
        notes::mark(html, &page, shown, written, &mut spans);
    }
    spans.sort_unstable();
    // A token can have several words, if there is a non-breaking space.
    spans.dedup_by(|next, last| {
        let same = next.2 == last.2 && next.0 == last.1;
        if same {
            last.1 = next.1;
        }
        same
    });
    write(html, &spans, class)
}

/// For each shown word, the index of the written one that it comes from.
fn matches(shown: &[html::Word], written: &[source::Word]) -> Vec<Option<u32>> {
    // The parameters of a template can be used in any way, or not at all.
    let weight = |word: &source::Word| match (words::is_word(word.hash), word.template) {
        (true, None) => 8,
        (true, Some(_)) => 4,
        (false, None) => 2,
        (false, Some(_)) => 1,
    };
    let weights: Vec<u8> = written.iter().map(weight).collect();
    let written: Vec<u64> = written.iter().map(|word| word.hash).collect();
    let shown: Vec<u64> = shown.iter().map(|word| word.hash).collect();
    align(&written, &weights, &shown)
}

/// Collect the spans for words with known origin.
fn mark(
    page: &html::Html,
    shown: &[html::Word],
    written: &[source::Word],
    found: &[Option<u32>],
    spans: &mut Vec<Span>,
) {
    let origin = |i: Option<u32>| i.map(|i| &written[i as usize]);
    let mut at = 0;
    while at < shown.len() {
        let word = &shown[at];
        // What was written as a link gets a single span.
        if let Some(link) = word.link {
            let length = shown[at..].iter().take_while(|word| word.link == Some(link)).count();
            let mut origins = found[at..at + length].iter().filter_map(|&i| origin(i));
            if let Some(token) = origins.find_map(|word| word.link) {
                let link = page.links[link as usize];
                spans.push((link.lead, link.end, token));
                at += length;
                continue;
            }
        }
        if let Some(source) = origin(found[at])
            && word.start < word.end
        {
            spans.push((word.lead, word.end, source.token));
        }
        at += 1;
    }
}

fn write<'a>(html: &str, spans: &[Span], class: impl Fn(u32) -> &'a str) -> String {
    let mut out = String::with_capacity(html.len() + spans.len() * 80);
    let mut at = 0;
    for &(start, end, token) in spans {
        let (start, end) = (start as usize, end as usize);
        if start < at {
            continue;
        }
        out.push_str(&html[at..start]);
        out.push_str("<span class=\"editor-token token-editor-");
        out.push_str(class(token));
        out.push_str("\" id=\"token-");
        out.push_str(&token.to_string());
        out.push_str("\">");
        out.push_str(&html[start..end]);
        out.push_str("</span>");
        at = end;
    }
    out.push_str(&html[at..]);
    out
}
