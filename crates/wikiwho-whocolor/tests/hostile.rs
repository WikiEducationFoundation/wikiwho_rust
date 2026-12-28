//! Pages made to waste time.

use std::time::Instant;

use wikiwho_attribute::tokenize;
use wikiwho_whocolor::highlight;

/// As large as MediaWiki allows a page to be.
const SIZE: usize = 2 << 20;

fn check(wikitext: &str, html: &str) {
    let (text, page) = (wikitext.repeat(SIZE / wikitext.len()), html.repeat(SIZE / html.len()));
    let mut tokens = Vec::new();
    tokenize(&text, |range| tokens.push(&text[range]));
    let start = Instant::now();
    let marked = highlight(&page, &tokens, |_| "7");
    let time = start.elapsed();
    assert!(marked.len() >= page.len());
    // About ten times as long as it should take, even without optimizations.
    assert!(time.as_secs() < 10, "{wikitext:?} and {html:?} take {time:?}");
}

#[test]
fn markup_without_an_end() {
    let texts = [
        "[[",
        "{{",
        "[[a|",
        "{{a|",
        "{{a=",
        "[http://",
        "http://a.b/",
        "<ref>",
        "<ref name=a>",
        "<nowiki>",
        "<gallery>",
        "<!--",
        "<",
        "&",
        "&#",
        "'",
        "''a",
        "{{[[",
        "<ref>{{",
        "<b ",
        "]]",
        "}}",
        "<ref name=",
        "</ref>",
    ];
    std::thread::scope(|scope| {
        for text in texts {
            scope.spawn(move || check(text, "<p>a [[ {{ b <a href=\"/wiki/A\">a</a></p>"));
        }
    });
}

#[test]
fn deep_nesting() {
    let texts = [
        ("[[a|", "]]"),
        ("{{a|", "}}"),
        ("{{", "}}"),
        ("[http://a ", "]"),
        ("<ref>", "</ref>"),
        ("<gallery>", ""),
    ];
    std::thread::scope(|scope| {
        for (open, close) in texts {
            scope.spawn(move || {
                let depth = SIZE / (open.len() + close.len());
                let text = open.repeat(depth) + &close.repeat(depth) + "</gallery>";
                check(&text, "<div>a");
            });
        }
        for html in [
            "<div>",
            "</div>",
            "<div></b>",
            "<a href=\"",
            "<b a='",
            "<li id=\"cite_note-1\">",
            "<li id=\"cite_note-1\"><span class=\"reference-text\">a<ul>",
            "<li id=\"cite_note-1\"><span class=\"reference-text\">a<b class=\"toc\">",
            "&amp;",
            "<style>",
            "\t",
        ] {
            scope.spawn(move || check("a [[a]]<ref>{{a}} a</ref> ", html));
        }
    });
}

#[test]
fn the_same_again_and_again() {
    let notes = "<li id=\"cite_note-1\"><span class=\"reference-text\">a b <i>a</i></span></li>";
    std::thread::scope(|scope| {
        for (text, html) in [
            ("a ", "a "),
            ("a b ", "b a "),
            ("a b c d a c b ", "d a b a c c b "),
            ("a b c d e f g h ", "h g f e d c b a "),
            ("[[a]] ", "<a href=\"/wiki/A\">a</a> "),
            ("<ref>a</ref>", notes),
            ("<ref>{{a}} b {{c|a}}</ref>", notes),
            ("<ref name=1>a b</ref>", notes),
        ] {
            scope.spawn(move || check(text, html));
        }
    });
}

#[test]
fn many_different_footnotes() {
    // In the text they come in another order than in the list.
    let count = 20_000;
    let mut text = String::new();
    let mut html = String::new();
    for i in 0..count {
        let other = if i % 2 == 0 { i / 2 } else { (count + i) / 2 };
        text += &format!("<ref name=n{other}>{{{{a|b{i}}}}} c d{other}</ref>");
        html += &format!(
            "<li id=\"cite_note-n{i}-{i}\"><span class=\"reference-text\"><i>b</i> c d{i}</span></li>"
        );
    }
    check(&text, &html);

    // Many templates in one note, and one element with something of each of them.
    let note = "<li id=\"cite_note-1\"><span class=\"reference-text\">";
    let (mut text, mut many, mut one) = (String::from("<ref>"), String::from(note), format!("{note}<i>"));
    for i in 0..count {
        text += &format!("{{{{a|b{i}}}}} c{i} ");
        many += &format!("<i>b{i}</i> x c{i} ");
        one += &format!("b{i} ");
    }
    text += "</ref>";
    check(&text, &many);
    check(&text, &one);
}

#[test]
fn random_markup() {
    let written = [
        "a",
        "b ",
        "c.",
        ", ",
        "\n* ",
        "{{a|b=",
        "{{b}}",
        "{{c|a b}}",
        "}}",
        "[[a|",
        "[[b]]",
        "]]",
        "[http://a.b c]",
        "<ref>",
        "<ref name=a>",
        "<ref name=\"b\" />",
        "</ref>",
        "''",
        "<!--",
        "-->",
        "&amp;",
        "<nowiki>",
        "é",
    ];
    let shown = [
        "a",
        " b",
        "c.",
        ", ",
        "\n",
        "é",
        "&amp;",
        "<",
        "<ul>",
        "<li>",
        "</li>",
        "</ul>",
        "<i>",
        "</i>",
        "<b class=\"toc\">",
        "</b>",
        "<a href=\"/wiki/B\">",
        "<a class=\"external\" href=\"http://a.b\">",
        "</a>",
        "<link>",
        "<!-- a -->",
        "<li id=\"cite_note-1\">",
        "<li id=\"cite_note-a-2\">",
        "<span class=\"reference-text\">",
        "<span>",
        "</span>",
        "<cite>a, b.</cite>",
        "<style>",
        "</style>",
    ];
    let mut state = 1u64;
    let mut random = |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 20) as usize % below
    };
    for _ in 0..30_000 {
        let text: String = (0..random(40)).map(|_| written[random(written.len())]).collect();
        let html: String = (0..random(60)).map(|_| shown[random(shown.len())]).collect();
        let mut tokens = Vec::new();
        tokenize(&text, |range| tokens.push(&text[range]));
        let marked = highlight(&html, &tokens, |_| "7");
        // Without what was put in, it is the same.
        let mut pieces = marked.split("<span class=\"editor-token");
        let mut plain = pieces.next().unwrap_or_default().to_owned();
        let mut count = 0;
        for piece in pieces {
            plain += piece.split_once('>').expect("tags have an end").1;
            count += 1;
        }
        assert_eq!(plain.replace("</span>", ""), html.replace("</span>", ""), "{text:?} makes {marked:?}");
        assert_eq!(plain.matches("</span>").count(), html.matches("</span>").count() + count);
    }
}
