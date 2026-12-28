//! Parity with the Python reference on the HTML of real pages.
//!
//! `markup.jsonl.zst` was made with `scripts/reference_highlight.py`: articles
//! of the English Wikipedia as of 2026 (from the tests of
//! <https://github.com/wikimedia/WikiWho>), rendered by MediaWiki, two of them
//! by its newer parser as well. Their text is available under CC BY-SA 4.0; the
//! authors are in the page histories.

use wikiwho_parity::markup::{Page, matching, visible};

#[test]
fn words_get_the_same_tokens_as_in_the_reference() {
    let file = include_bytes!("markup.jsonl.zst");
    let text = String::from_utf8(zstd::decode_all(&file[..]).unwrap()).unwrap();
    let (mut same, mut different, mut more) = (0, 0, 0);
    for line in text.lines() {
        let page = Page::parse(line).unwrap();
        let marked = page.highlight();
        assert_eq!(remove_spans(&marked), page.html, "{}", page.title);
        let (expected, ours) = (visible(&page.expected), visible(&marked));
        for (i, j) in matching(&expected, &ours).unwrap() {
            match (expected[i].token, ours[j].token) {
                (Some(a), Some(b)) if a == b => same += 1,
                (Some(_), _) => different += 1,
                (None, Some(_)) => more += 1,
                (None, None) => {}
            }
        }
    }
    println!("{same} words are the same, {different} differ, {more} more have a token");
    assert!(same >= 14_000);
    assert!(different <= 3);
}

/// Undo the highlighting. Fails if elements and our spans overlap.
fn remove_spans(html: &str) -> String {
    let mut out = String::new();
    // For each open element, is it one of our spans?
    let mut open = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find("<span").into_iter().chain(rest.find("</span>")).min() {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let (tag, after) = rest.split_at(rest.find('>').unwrap() + 1);
        rest = after;
        let ours = match tag {
            "</span>" => open.pop().unwrap(),
            _ => {
                open.push(tag.starts_with("<span class=\"editor-token "));
                open[open.len() - 1]
            }
        };
        if !ours {
            out.push_str(tag);
        }
    }
    out + rest
}
