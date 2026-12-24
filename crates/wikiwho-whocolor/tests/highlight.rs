//! What gets a span, and which one. The rules are those of the reference.

use wikiwho_attribute::{Analyzer, NewRevision};
use wikiwho_whocolor::highlight;

fn tokens(wikitext: &str) -> Vec<String> {
    let mut analyzer = Analyzer::new();
    analyzer.push(NewRevision { rev_id: 1, text: wikitext.to_owned(), ..NewRevision::default() });
    let page = analyzer.page();
    page.revision_tokens(0).into_iter().map(|token| page.tokens.get(token).to_owned()).collect()
}

/// Mark up a page, and write `{text|token}` instead of a `<span>`, or
/// `{text|{{cite}` if a template has made it.
fn marked(wikitext: &str, html: &str) -> String {
    let tokens = tokens(wikitext);
    let tokens: Vec<&str> = tokens.iter().map(String::as_str).collect();
    let mut rest = &highlight(html, &tokens, |_| "7")[..];
    let mut out = String::new();
    let mut open = Vec::new();
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let (tag, after) = rest[at..].split_at(rest[at..].find('>').unwrap() + 1);
        rest = after;
        if let Some(id) = tag.strip_prefix("<span class=\"editor-token token-editor-7\" id=\"token-") {
            let token: usize = id.strip_suffix("\">").unwrap().parse().unwrap();
            let name = if tokens[token] == "{{" { tokens[token + 1] } else { "" };
            open.push(Some(format!("{}{name}", tokens[token])));
            out.push('{');
        } else {
            let ours = match tag {
                "</span>" => open.pop().unwrap(),
                _ => {
                    if tag.starts_with("<span") {
                        open.push(None);
                    }
                    None
                }
            };
            match ours {
                Some(token) => out += &format!("|{token}}}"),
                None => out.push_str(tag),
            }
        }
    }
    assert!(open.is_empty());
    out + rest
}

#[test]
fn text_gets_one_span_per_token() {
    assert_eq!(
        marked(
            "The ''quick'' brown &ndash; fox (&amp; co.)",
            "<p>The <i>quick</i> brown – fox (&amp; co.)\n</p>"
        ),
        "<p>{The|the} <i>{quick|quick}</i>{ brown|brown}{ –|&}{ fox|fox}{ (|(}{&amp;|&}{ co|co}{.|.}{)|)}\n</p>",
    );
}

#[test]
fn links_and_images_get_one_span() {
    assert_eq!(
        marked(
            "See [[Red fox|the ''fox'' itself]], [https://example.org/a?b=c a page] or [[den]]s.",
            "<p>See <a href=\"/wiki/Red_fox\" title=\"Red fox\">the <i>fox</i> itself</a>, \
             <a rel=\"nofollow\" class=\"external text\" href=\"https://example.org/a?b=c\">a page</a> or \
             <a href=\"/wiki/Den\" title=\"Den\">dens</a>.</p>",
        ),
        "<p>{See|see}{ <a href=\"/wiki/Red_fox\" title=\"Red fox\">the <i>fox</i> itself</a>|[[}{,|,}\
         { <a rel=\"nofollow\" class=\"external text\" href=\"https://example.org/a?b=c\">a page</a>|[}{ or|or}\
         { <a href=\"/wiki/Den\" title=\"Den\">dens</a>|[[}{.|.}</p>",
    );
    assert_eq!(
        marked(
            "[[File:Fox.jpg|thumb|A [[fox]], asleep]] Foxes sleep.",
            "<figure typeof=\"mw:File/Thumb\"><a href=\"/wiki/File:Fox.jpg\"><img src=\"x\"></a>\
             <figcaption>A <a href=\"/wiki/Fox\">fox</a>, asleep</figcaption></figure>\n<p>Foxes sleep.</p>",
        ),
        "{<figure typeof=\"mw:File/Thumb\"><a href=\"/wiki/File:Fox.jpg\"><img src=\"x\"></a>\
         <figcaption>A <a href=\"/wiki/Fox\">fox</a>, asleep</figcaption></figure>|[[}\n\
         <p>{Foxes|foxes}{ sleep|sleep}{.|.}</p>",
    );
}

#[test]
fn what_nobody_wrote_there_gets_none() {
    // The text of a template, the table of contents and links to edit.
    assert_eq!(
        marked(
            "{{Short description|Animal}}\n== Diet ==\nBerries {{citation needed|date=May 2026}}.<!-- and? -->",
            "<div class=\"shortdescription\">Animal</div><div id=\"toc\" class=\"toc\"><a href=\"#Diet\">Diet</a></div>\n\
             <h2>Diet<span class=\"mw-editsection\">[<a href=\"/w/index.php?title=Fox\">edit</a>]</span></h2>\n\
             <p>Berries [<i>citation needed</i>].</p>",
        ),
        "<div class=\"shortdescription\">{Animal|animal}</div>\
         <div id=\"toc\" class=\"toc\"><a href=\"#Diet\">Diet</a></div>\n\
         <h2>{Diet|diet}<span class=\"mw-editsection\">[<a href=\"/w/index.php?title=Fox\">edit</a>]</span></h2>\n\
         <p>{Berries|berries} [<i>citation needed</i>]{.|.}</p>",
    );
}

fn note(id: &str, body: &str) -> String {
    format!(
        "<li id=\"cite_note-{id}\"><span class=\"mw-cite-backlink\"><b>^</b></span> \
         <span class=\"reference-text\">{body}</span></li>"
    )
}

#[test]
fn footnotes_are_found_in_the_list() {
    let mark = "<sup class=\"reference\"><a href=\"#cite_note-1\">[1]</a></sup>";
    // A template gets a single span, even if there is something next to it.
    assert_eq!(
        marked(
            "Foxes<ref>{{cite book|title=Foxes|last=Doe}}</ref> eat<ref name=\"Roe 9\">See Roe. {{ISBN|123}}</ref> \
             mice.<ref>Doe, page 7.</ref> {{reflist}}",
            &format!(
                "<p>Foxes{mark} eat{mark} mice.{mark}</p><ol class=\"references\">{}{}{}</ol>",
                note("1", "Doe. <i>Foxes</i>."),
                note("Roe_9-2", "See Roe. <a href=\"/wiki/ISBN\">ISBN</a> 123."),
                note("3", "Doe, page 7."),
            ),
        ),
        format!(
            "<p>{{Foxes|foxes}}{mark}{{ eat|eat}}{mark}{{ mice|mice}}{{.|.}}{mark}</p><ol class=\"references\">{}{}{}</ol>",
            note("1", "{Doe. <i>Foxes</i>.|{{cite}"),
            note("Roe_9-2", "{See|see}{ Roe|roe}{.|.} {<a href=\"/wiki/ISBN\">ISBN</a> 123.|{{isbn}"),
            note("3", "{Doe|doe}{,|,}{ page|page}{ 7|7}{.|.}"),
        ),
    );
}

/// There are notes with these names and contents. What is marked in them?
fn check_notes(wikitext: &str, notes: &[(&str, &str)]) {
    let expected: String = notes.iter().map(|(id, body)| note(id, body)).collect();
    let mut html = String::new();
    let mut rest = &expected[..];
    // The marks are the only things in braces.
    while let Some(at) = rest.find(['{', '|']) {
        html += &rest[..at];
        rest = &rest[at + if rest[at..].starts_with('{') { 1 } else { rest[at..].find('}').unwrap() + 1 }..];
    }
    assert_eq!(marked(wikitext, &(html + rest)), expected);
}

#[test]
fn the_same_source_cited_twice() {
    // "From the original" is what the template writes, so it does not mean the
    // note with the reason.
    let source = "{<cite>Doe. Foxes and their dens. Archived from the original.</cite>|{{cite}";
    check_notes(
        "<ref>{{cite web|title=Foxes and their dens|last=Doe}}</ref>\
         <ref>{{cite web|title=Foxes and their dens|last=Doe}} {{verify|reason=not from the original}}</ref>",
        &[("1", source), ("2", &format!("{source} {{<sup>[check]</sup>|{{{{verify}}"))],
    );
}

#[test]
fn several_sources_in_a_footnote() {
    // Authors are often written last, but shown first.
    check_notes(
        "<ref>Both:\n* {{book|title=Dens, a list|last=Doe|first=Al}}\n\
         * {{news|title=Foxes; an essay|last=Roe|first=Bo|url=http://a.org/x.y.z}} {{public domain}}</ref>",
        &[(
            "1",
            "{Both|both}{:|:}<ul><li>{<link><cite>Doe, Al. Dens, a list.</cite>|{{book}</li>\n\
             <li>{<link><cite>Roe, Bo; Foxes; an essay.</cite>|{{news}\
             { This was in the <a href=\"/wiki/Public_domain\">public domain</a>.|{{public}</li></ul>",
        )],
    );
    // If nothing tells them apart, they are shown in the order they are written.
    check_notes(
        "<ref>{{book|title=Foxes}} {{which|date=May 2026}} {{where|date=May 2026}}</ref>",
        &[("1", "{<i>Foxes</i>|{{book} {<sup>[which?]</sup>|{{which}{<sup>[page needed]</sup>|{{where}")],
    );
}

#[test]
fn footnotes_with_names() {
    // A template has made the first and the third one, and "b" is shown nowhere.
    check_notes(
        "{{note|name=a|Foxes eat.}}<ref name=b>Foxes sleep.</ref>\
         <ref>Doe (2008), p. 5</ref>{{short|Roe|2009|p=5}}<ref name=\"R&amp;D 1\">Foxes</ref>",
        &[
            ("a-1", "Foxes eat."),
            ("2", "{Doe|doe}{ (|(}{2008|2008}{)|)}{,|,}{ p|p}{.|.}{ 5|5}"),
            ("FOOTNOTERoe20095-3", "Roe 2009, p. 5."),
            ("R&amp;D_1-4", "{Foxes|foxes}"),
        ],
    );
    // After a list the numbers go on, and the same name can mean something else.
    check_notes(
        "<ref name=a>{{book|title=Foxes}}</ref>{{reflist}}<ref name=a>{{news|title=Foxes}}</ref>{{reflist}}",
        &[("a-1", "{<i>Foxes</i>|{{book}"), ("a-2", "{<i>Foxes</i>|{{news}")],
    );
}

#[test]
fn captions_in_a_gallery_are_not_mistaken_for_file_names() {
    let text = "<gallery>\nFile:Red fox.jpg|Red fox\nDatei:Fox 2.png\n</gallery>";
    let tokens = tokens(text);
    let tokens: Vec<&str> = tokens.iter().map(String::as_str).collect();
    let html = highlight("<ul class=\"gallery\"><li>Red fox</li><li></li></ul>", &tokens, |_| "7");
    let second = tokens.iter().rposition(|&token| token == "red").unwrap();
    assert!(html.contains(&format!("id=\"token-{second}\">Red<")), "{html}");
    // Names do not need a prefix, and there can be other files.
    let link = |text| format!("<a class=\"external text\" href=\"https://a.org/b.pdf\">{text}</a>");
    assert_eq!(
        marked(
            "<gallery>\nA.jpg|One ([https://a.org/b.pdf two])\nB.jpg|Three ([https://a.org/b.pdf four])\n</gallery>",
            &format!("<li>One ({})</li><li>Three ({})</li>", link("two"), link("four")),
        ),
        format!(
            "<li>{{One|one}}{{ (|(}}{{{}|[}}{{)|)}}</li><li>{{Three|three}}{{ (|(}}{{{}|[}}{{)|)}}</li>",
            link("two"),
            link("four")
        ),
    );
}

#[test]
fn other_scripts() {
    assert_eq!(
        marked("狐は[[動物]]である。", "<p>狐は<a href=\"/wiki/%E5%8B%95%E7%89%A9\">動物</a>である。</p>"),
        "<p>{狐|狐}{は|は}{<a href=\"/wiki/%E5%8B%95%E7%89%A9\">動物</a>|[[}{で|で}{あ|あ}{る|る}{。|。}</p>",
    );
    assert_eq!(
        marked("İstanbul'da ΟΔΟΣ 5&nbsp;km", "<p>İstanbul'da ΟΔΟΣ 5&#160;km</p>"),
        "<p>{İstanbul|i̇stanbul}{'|'}{da|da}{ ΟΔΟΣ|οδος}{ 5|5}{&#160;km|km}</p>",
    );
    assert_eq!(marked("ثعلب '''أحمر'''", "<p>ثعلب <b>أحمر</b></p>"), "<p>{ثعلب|ثعلب} <b>{أحمر|أحمر}</b></p>",);
}

#[test]
fn strange_html_is_left_alone() {
    for html in [
        "",
        "<",
        "a < b",
        "<b>a",
        "a</b>",
        "<b><i>a</b></i> a",
        "<a href=\"a",
        "<!-- a",
        "<style>a</style",
        "&",
        "&;&#;&#x;&#xffffffff;&#0;a",
        "<li id=\"cite_note-a-1\">a",
        "<span class=\"reference-text\">a</span>",
        "\u{a0}a\u{a0}\u{feff}é\u{301}",
    ] {
        for text in [
            "",
            "a",
            "<ref name=a>a</ref> [[a]] {{a}}",
            "a a a",
            "<ref",
            "[[",
            "}}",
            "&#;",
            "<ref>[[</ref>]]",
        ] {
            let tokens = tokens(text);
            let tokens: Vec<&str> = tokens.iter().map(String::as_str).collect();
            let marked = highlight(html, &tokens, |_| "7");
            let mut plain = marked.replace("</span>", "");
            while let Some(at) = plain.find("<span class=\"editor-token") {
                let end = at + plain[at..].find('>').unwrap();
                plain.replace_range(at..=end, "");
            }
            assert_eq!(plain, html.replace("</span>", ""), "{text}");
        }
    }
}
