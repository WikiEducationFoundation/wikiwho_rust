//! Anyone can save a page like these. None may take much longer to analyse than
//! ordinary text of the same size.

use std::time::{Duration, Instant};

use wikiwho_attribute::{Analyzer, NewRevision};

const SIZE: usize = 300_000;

/// Analyse the texts one after the other, as revisions of a page.
fn check(name: &str, texts: &[String]) {
    let mut analyzer = Analyzer::new();
    for (i, text) in texts.iter().enumerate() {
        let start = Instant::now();
        analyzer.push(NewRevision { text: text.clone(), ..Default::default() });
        // A tenth of a second when optimized.
        assert!(start.elapsed() < Duration::from_secs(5), "{name}, revision {i}: {:?}", start.elapsed());
    }
}

fn insert(text: &str, new: &str) -> String {
    let middle = (text.len() / 2..).find(|&i| text.is_char_boundary(i)).unwrap();
    format!("{}{new}{}", &text[..middle], &text[middle..])
}

/// `count` items, each with its own number.
fn numbered(count: usize, item: impl Fn(usize) -> String) -> String {
    (0..count).map(item).collect()
}

/// The numbers below `count`, in an order without any pattern.
fn shuffled(count: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..count).collect();
    order.sort_unstable_by_key(|&i| (i as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29));
    order
}

#[test]
fn repeated_markup() {
    let pieces = [
        "[[",
        "{{",
        "{{a|",
        "<!--",
        "a\n\n",
        "| 0\n",
        "|-\n| 0 || 0\n",
        "<tr>",
        "<table",
        "\n{|",
        "http",
        "http://",
        "@@@@a",
        "<ref",
        "/ref>",
        "abc. ",
        ": ",
        "ab c\r\n",
        "x",
        "東京",
    ];
    std::thread::scope(|scope| {
        for piece in pieces {
            scope.spawn(move || {
                let text = piece.repeat(SIZE / piece.len());
                let vandalism = "x".repeat(1200);
                let edits = [insert(&text, " new words "), insert(&text, "}} ]] --> "), text.clone() + "@"];
                let [a, b, c] = edits;
                check(piece, &[text.clone(), a, b, vandalism, text, c]);
            });
        }
    });
}

#[test]
fn nested_markup() {
    let nested = |open: &str, close: &str| {
        let count = SIZE / 20;
        numbered(count, |i| format!("{open}t{i}|")) + &numbered(count, |i| format!("v{i}{close}"))
    };
    for (open, close) in [("{{", "}}"), ("[[", "]]"), ("[[", "}}"), ("{{", "| }}"), ("<!--", "-->")] {
        let text = nested(open, close);
        check(open, &[text.clone(), insert(&text, " new words "), insert(&text, "}} ]] --> "), text]);
    }
}

#[test]
fn everything_moved_or_changed() {
    let words = |i: usize| format!("w{} w{} w{} ", i % 5003, i * 7 % 9973, i * i % 20011);
    for end in [" ", "\n", ". ", "\n\n"] {
        let count = SIZE / 20;
        let ordered = numbered(count, |i| words(i) + end);
        let moved: String = shuffled(count).into_iter().map(|i| words(i) + end).collect();
        let changed = numbered(count, |i| words(i + 1_000_000) + end);
        check(end, &[ordered.clone(), moved, ordered, changed]);
    }
}

#[test]
fn every_template_and_link_changed() {
    let cite = |a: &str| {
        numbered(SIZE / 60, |i| {
            format!("{{{{cite web{a}|{a}url={a}http://a.b/{i}{a}|{a}title={a}t{} u{}}}}}\n", i % 977, i % 13)
        })
    };
    check("templates", &[cite(""), cite(" "), cite("")]);
    let link = |a: &str| numbered(SIZE / 30, |i| format!("[[Town {}{a}|T{}]] and ", i % 9973, i % 91));
    check("links", &[link(""), link(" (city)"), link("")]);
    let field = |a: usize| numbered(SIZE / 14, |i| format!("|p{}={}\n", i % 9973, i % 1000 + a));
    check("numbers", &[field(0), field(1), field(0)]);
}
