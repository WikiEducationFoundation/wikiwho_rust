//! What does the HTML of a wiki page show, and where?

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use wikiwho_attribute::tokenize;

use crate::words::{Target, entity, hash};

/// A word in the text. Positions are those in the HTML.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Word {
    pub hash: u64,
    pub start: u32,
    /// Equal to the start if this is not a word, but the target of a link.
    pub end: u32,
    /// Start of the white space before the word, but on the same line.
    pub lead: u32,
    /// Index into [`Html::links`].
    pub link: Option<u32>,
}

/// An `<a>` element that is not inside of another link, or an image including
/// its caption.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    pub end: u32,
    pub lead: u32,
}

/// An entry of a list of references.
#[derive(Debug, Clone, Default)]
pub struct Note {
    /// Without spaces and punctuation.
    pub name: String,
    pub number: u32,
    /// Everything but the links back to the text,
    pub body: Range<usize>,
    /// which consists of these elements and pieces of text (instead of a list,
    /// there is what its items consist of),
    pub nodes: Vec<Range<usize>>,
    /// and these words.
    pub words: Vec<Word>,
}

#[derive(Debug, Default)]
pub struct Html {
    /// Text outside of references.
    pub main: Vec<Word>,
    pub notes: Vec<Note>,
    pub links: Vec<Link>,
    /// Hashes of the external ones.
    pub urls: HashSet<u64>,
}

/// Elements that contain no others, only things that look like them.
const RAW: [&str; 4] = ["script", "style", "textarea", "title"];
const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track",
    "wbr",
];
/// Elements that have no text, or where a `<span>` would do harm.
const SKIPPED: [&str; 12] = [
    "audio", "button", "iframe", "math", "object", "script", "select", "style", "svg", "textarea", "title",
    "video",
];
/// Elements that can contain several things in a note.
const LISTS: [&str; 7] = ["dd", "dl", "dt", "li", "ol", "p", "ul"];
/// Classes of elements that do not come from the wikitext around them.
const SKIPPED_CLASSES: [&str; 5] = ["mw-cite-backlink", "mw-editsection", "navbox", "reference", "toc"];

struct Open<'a> {
    name: &'a str,
    start: usize,
    /// Is the text of no interest?
    skip: bool,
    link: Option<u32>,
    note: Option<usize>,
    /// Is this the body of the note?
    is_body: bool,
    /// Are the elements in here nodes of the note?
    has_nodes: bool,
}

struct Reader<'a> {
    html: &'a str,
    page: Html,
    open: Vec<Open<'a>>,
    /// How many of them have each name?
    names: HashMap<&'a str, usize>,
    /// End of the last piece of text, and start of the white space there.
    last_text: (usize, usize),
    /// Lowercase text and the positions in both it and the HTML from where on
    /// they correspond again.
    text: String,
    marks: Vec<(usize, usize)>,
}

pub fn read(html: &str) -> Html {
    let mut reader = Reader {
        html,
        page: Html::default(),
        open: Vec::new(),
        names: HashMap::new(),
        last_text: (0, 0),
        text: String::new(),
        marks: Vec::new(),
    };
    let mut at = 0;
    while at < html.len() {
        let rest = &html[at..];
        at = if let Some(comment) = rest.strip_prefix("<!--") {
            comment.find("-->").map_or(html.len(), |n| at + 4 + n + 3)
        } else if let Some(closing) = rest.strip_prefix("</") {
            let length = closing.find('>').unwrap_or(closing.len());
            let end = html.len().min(at + 2 + length + 1);
            reader.close(closing[..length].trim_end(), at, end);
            end
        } else if rest.starts_with('<') && rest[1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            let end = at + length_of_tag(rest);
            reader.open(at, end)
        } else {
            let first = usize::from(rest.starts_with('<'));
            let end = rest[first..].find('<').map_or(html.len(), |n| at + first + n);
            reader.text(at, end);
            end
        };
    }
    while let Some(open) = reader.open.pop() {
        reader.closed(open, html.len(), html.len());
    }
    reader.page
}

/// Including the angle brackets. There may be more of them in the attributes.
fn length_of_tag(html: &str) -> usize {
    let mut quote = None;
    for (i, b) in html.bytes().enumerate() {
        match (b, quote) {
            (b'>', None) => return i + 1,
            (b'"' | b'\'', None) => quote = Some(b),
            (_, Some(q)) if q == b => quote = None,
            _ => {}
        }
    }
    html.len()
}

/// The value of an attribute, provided that it is written the usual way.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    loop {
        rest = &rest[rest.find(name)?..];
        let before = tag.as_bytes()[tag.len() - rest.len() - 1];
        rest = &rest[name.len()..];
        if let Some(value) = rest.strip_prefix("=\"")
            && before.is_ascii_whitespace()
        {
            return Some(&value[..value.find('"')?]);
        }
    }
}

fn has_class(tag: &str, classes: &[&str]) -> bool {
    attribute(tag, "class")
        .is_some_and(|all| all.split_ascii_whitespace().any(|class| classes.contains(&class)))
}

/// `cite_note-Smith_2010-12` becomes `smith2010` and 12.
fn name_of_note(id: &str) -> Option<(String, u32)> {
    let id = decode(id);
    let id = id.strip_prefix("cite_note-")?;
    let (name, number) = id.rsplit_once('-').unwrap_or(("", id));
    let name = name.chars().flat_map(char::to_lowercase).filter(|c| c.is_alphanumeric()).collect();
    Some((name, number.parse().ok()?))
}

/// Resolve entities.
pub fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let (c, length) = leading_entity(rest).unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[length..];
    }
    out + rest
}

/// Resolve `%C3%A9`.
fn decode_percent(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        let hex = |b: Option<&u8>| char::from(*b?).to_digit(16);
        if let (b'%', Some(high), Some(low)) = (first, hex(after.first()), hex(after.get(1))) {
            bytes.push((high * 16 + low) as u8);
            rest = &after[2..];
        } else {
            bytes.push(*first);
            rest = after;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn leading_entity(text: &str) -> Option<(char, usize)> {
    let end = text.bytes().take(12).position(|b| b == b';')?;
    Some((entity(&text[1..end])?, end + 1))
}

impl<'a> Reader<'a> {
    /// Returns where to go on.
    fn open(&mut self, start: usize, end: usize) -> usize {
        let tag = &self.html[start..end];
        let length =
            tag[1..].bytes().take_while(|&b| !b.is_ascii_whitespace() && b != b'>' && b != b'/').count();
        let name = &tag[1..1 + length];
        let parent = self.open.last();
        let (mut skip, mut link, mut note) =
            parent.map_or((false, None, None), |parent| (parent.skip, parent.link, parent.note));
        let list = parent.filter(|parent| parent.has_nodes).and_then(|parent| parent.note);
        let mut is_body = false;
        let is_image = || attribute(tag, "typeof").is_some_and(|kind| kind.contains("mw:File"));
        if !skip && link.is_none() && (name == "a" || is_image()) {
            let lead = if self.last_text.0 == start { self.last_text.1 } else { start };
            link = Some(self.page.links.len() as u32);
            self.page.links.push(Link { end: end as u32, lead: lead as u32 });
        }
        match name {
            "a" if !skip => {
                if let Some(hash) = self.target(tag) {
                    let (start, end, lead) = (end as u32, end as u32, end as u32);
                    self.words(note).push(Word { hash, start, end, lead, link });
                }
            }
            "li" => {
                if let Some((name, number)) = attribute(tag, "id").and_then(name_of_note) {
                    note = Some(self.page.notes.len());
                    self.page.notes.push(Note { name, number, ..Note::default() });
                    skip = true;
                }
            }
            "span" if skip && has_class(tag, &["reference-text"]) => {
                // Only the first one is the body.
                let new = note.map(|note| &mut self.page.notes[note].body).filter(|body| body.start == 0);
                if let Some(body) = new {
                    *body = end..end;
                    (skip, is_body) = (false, true);
                }
            }
            _ if SKIPPED.contains(&name) => skip = true,
            _ => skip |= has_class(tag, &SKIPPED_CLASSES),
        }
        let has_nodes = is_body || list.is_some() && list == note && !skip && LISTS.contains(&name);
        let open = Open { name, start, skip, link, note, is_body, has_nodes };
        if VOID.contains(&name) || tag.ends_with("/>") {
            self.closed(open, end, end);
            return end;
        }
        self.open.push(open);
        *self.names.entry(name).or_default() += 1;
        if RAW.contains(&name) {
            return self.html[end..].find("</").map_or(self.html.len(), |n| end + n);
        }
        end
    }

    fn words(&mut self, note: Option<usize>) -> &mut Vec<Word> {
        match note {
            Some(note) => &mut self.page.notes[note].words,
            None => &mut self.page.main,
        }
    }

    /// Where does a link lead to?
    fn target(&mut self, tag: &str) -> Option<u64> {
        let class = attribute(tag, "class").unwrap_or_default();
        if class.contains("extiw") {
            return Some(Target::of(&decode(attribute(tag, "title")?)));
        }
        let href = decode(attribute(tag, "href")?);
        if class.contains("external") {
            let hash = Target::of(&href);
            self.page.urls.insert(hash);
            return Some(hash);
        }
        // `/wiki/X`, `./X?action=edit` or `/w/index.php?title=X&action=edit`
        let title = match href.split_once("title=").or_else(|| href.split_once("/wiki/")) {
            Some((_, title)) => title,
            None => href.strip_prefix("./")?,
        };
        Some(Target::of(&decode_percent(title.split(['&', '?']).next()?)))
    }

    /// The closing tag is between `start` and `end`.
    fn close(&mut self, name: &str, start: usize, end: usize) {
        if self.names.get(name).is_none_or(|&count| count == 0) {
            return;
        }
        while let Some(open) = self.open.pop() {
            *self.names.entry(open.name).or_default() -= 1;
            let is_last = open.name == name;
            self.closed(open, start, if is_last { end } else { start });
            if is_last {
                break;
            }
        }
    }

    /// An element is complete. The closing tag is between `start` and `end`.
    fn closed(&mut self, element: Open, start: usize, end: usize) {
        let parent = self.open.last();
        if let Some(link) = element.link.filter(|_| parent.is_none_or(|parent| parent.link != element.link)) {
            self.page.links[link as usize].end = end as u32;
        }
        if let Some(note) = element.note {
            let note = &mut self.page.notes[note];
            if element.is_body {
                note.body.end = start;
            } else if !element.has_nodes
                && parent.is_some_and(|parent| parent.has_nodes && parent.note == element.note)
            {
                note.nodes.push(element.start..end);
            }
        }
    }

    fn text(&mut self, start: usize, end: usize) {
        let html = &self.html[start..end];
        let parent = self.open.last();
        let (skip, link, note) = parent.map_or((false, None, None), |open| (open.skip, open.link, open.note));
        if skip {
            return;
        }
        if let (Some(note), true) = (note, parent.is_some_and(|parent| parent.has_nodes)) {
            self.page.notes[note].nodes.push(start..end);
        }
        self.lowercase(html, start);
        let words = match note {
            Some(note) => &mut self.page.notes[note].words,
            None => &mut self.page.main,
        };
        let marks = &self.marks;
        let mut mark = 0;
        let mut position = |at: usize| {
            while marks.get(mark + 1).is_some_and(|&(text, _)| text <= at) {
                mark += 1;
            }
            let (text, html) = marks[mark];
            html + (at - text)
        };
        let mut last = start;
        let line = |from: usize, to: usize| match self.html[from..to].rfind('\n') {
            Some(at) => from + at + 1,
            None => from,
        };
        tokenize(&self.text, |range| {
            let (start, end) = (position(range.start), position(range.end));
            let lead = line(last, start);
            last = end;
            words.push(Word {
                hash: hash(&self.text[range]),
                start: start as u32,
                end: end as u32,
                lead: lead as u32,
                link,
            });
        });
        self.last_text = (end, line(last, end));
    }

    fn lowercase(&mut self, html: &str, start: usize) {
        self.text.clear();
        self.marks.clear();
        self.marks.push((0, start));
        let mut at = 0;
        while let Some(first) = html[at..].chars().next() {
            let run = html[at..].bytes().take_while(|&b| b.is_ascii() && b != b'&' && b != b'\t').count();
            if run > 0 {
                let from = self.text.len();
                self.text.push_str(&html[at..at + run]);
                self.text[from..].make_ascii_lowercase();
                at += run;
                continue;
            }
            let (c, length) = match first {
                '&' => leading_entity(&html[at..]).unwrap_or(('&', 1)),
                c => (c, c.len_utf8()),
            };
            let from = self.text.len();
            if c.is_whitespace() {
                self.text.push(' ');
            } else {
                self.text.extend(c.to_lowercase());
            }
            at += length;
            if self.text.len() - from != length {
                self.marks.push((self.text.len(), start + at));
            }
        }
    }
}
