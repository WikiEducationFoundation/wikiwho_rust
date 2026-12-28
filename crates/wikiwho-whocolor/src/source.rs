//! Which tokens of the wikitext will readers see, and where?
//!
//! The answer does not have to be perfect, because it is then compared with
//! what MediaWiki really shows. But the fewer pieces of markup are mistaken for
//! text, the better the comparison works.

use std::collections::HashSet;

use crate::html::decode;
use crate::words::{Target, entity, hash};

/// A token that is probably visible, or the target of a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Word {
    pub hash: u64,
    pub token: u32,
    /// First token of the outermost link or image that the word belongs to.
    pub link: Option<u32>,
    /// First token of the template that the word belongs to, no matter what else
    /// is in there.
    pub template: Option<u32>,
}

/// The contents of a `<ref>`.
#[derive(Debug, Default)]
pub struct Note {
    /// Without spaces and punctuation.
    pub name: String,
    pub words: Vec<Word>,
    /// First token of the only template or link, if there is nothing else.
    pub single: Option<u32>,
}

#[derive(Debug, Default)]
pub struct Source {
    pub main: Vec<Word>,
    pub notes: Vec<Note>,
}

/// Tags that MediaWiki knows. Everything else in angle brackets is text.
const TAGS: [&str; 84] = [
    "abbr",
    "b",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "br",
    "caption",
    "categorytree",
    "ce",
    "center",
    "charinsert",
    "chem",
    "cite",
    "code",
    "data",
    "dd",
    "del",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "font",
    "gallery",
    "graph",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hiero",
    "hr",
    "i",
    "imagemap",
    "includeonly",
    "indicator",
    "inputbox",
    "ins",
    "kbd",
    "languages",
    "li",
    "mapframe",
    "maplink",
    "mark",
    "math",
    "noinclude",
    "nowiki",
    "ol",
    "onlyinclude",
    "p",
    "poem",
    "pre",
    "q",
    "ref",
    "references",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "score",
    "section",
    "small",
    "source",
    "span",
    "strike",
    "strong",
    "sub",
    "sup",
    "syntaxhighlight",
    "table",
    "tabber",
    "td",
    "templatedata",
    "templatestyles",
    "th",
    "timeline",
    "tr",
    "translate",
    "tt",
    "u",
    "ul",
];
/// Tags whose contents are shown without looking for markup.
const LITERAL: [&str; 4] = ["nowiki", "pre", "source", "syntaxhighlight"];
/// Tags whose contents are not text.
const HIDDEN: [&str; 14] = [
    "categorytree",
    "ce",
    "charinsert",
    "chem",
    "graph",
    "hiero",
    "imagemap",
    "includeonly",
    "inputbox",
    "mapframe",
    "maplink",
    "math",
    "templatedata",
    "timeline",
];
/// What names of files end with.
const EXTENSIONS: [&str; 18] = [
    "djvu", "flac", "gif", "jpeg", "jpg", "mid", "mp3", "oga", "ogg", "ogv", "opus", "pdf", "png", "svg",
    "tif", "tiff", "webm", "webp",
];
/// No tag has more tokens than this,
const LONGEST_TAG: usize = 200;
/// and no URL.
const LONGEST_URL: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Text or markup, depending on what is around it.
    Plain,
    /// Certainly text.
    Literal,
    /// Certainly not.
    Hidden,
    /// Start of a link or template that has an end,
    Open,
    /// and that end.
    Close,
    /// The first token of a `<ref>` with contents,
    Note,
    /// and of the closing tag.
    NoteEnd,
}

struct Tag<'a> {
    name: &'a str,
    /// Position after the tag.
    end: usize,
    closing: bool,
    /// `<br />`
    empty: bool,
}

fn tag<'a>(tokens: &[&'a str], at: usize) -> Option<Tag<'a>> {
    let closing = tokens.get(at + 1) == Some(&"/");
    let name = tokens.get(at + 1 + usize::from(closing))?;
    TAGS.binary_search(name).ok()?;
    let rest = &tokens[at..tokens.len().min(at + LONGEST_TAG)];
    let length = rest.iter().position(|&token| token == ">")?;
    Some(Tag { name, end: at + length + 1, closing, empty: !closing && rest[length - 1] == "/" })
}

/// Tell apart what does not depend on the kinds of links and templates.
fn roles(tokens: &[&str]) -> Vec<Role> {
    let mut roles = vec![Role::Plain; tokens.len()];
    // Links, templates and notes that have begun, as positions.
    let mut open: Vec<usize> = Vec::new();
    // Tags known to have no end anywhere.
    let mut endless: Vec<&str> = Vec::new();
    let mut end_of_gallery = 0;
    let mut at = 0;
    while at < tokens.len() {
        if roles[at] == Role::Hidden {
            at += 1;
            continue;
        }
        let next = |n: usize| tokens.get(at + n).copied().unwrap_or_default();
        match tokens[at] {
            "<!--" => {
                let end = tokens[at..].iter().position(|&token| token == "-->");
                let end = end.map_or(tokens.len(), |n| at + n + 1);
                roles[at..end].fill(Role::Hidden);
                at = end;
                continue;
            }
            "<" => {
                let Some(tag) = tag(tokens, at) else {
                    at += 1;
                    continue;
                };
                roles[at..tag.end].fill(Role::Hidden);
                let begin = at;
                at = tag.end;
                if tag.empty {
                    continue;
                }
                if tag.name == "ref" {
                    if !tag.closing {
                        roles[begin] = Role::Note;
                        open.push(begin);
                    } else if let Some(note) = open.iter().rposition(|&i| roles[i] == Role::Note) {
                        roles[begin] = Role::NoteEnd;
                        open.truncate(note);
                    }
                } else if tag.name == "gallery" && !tag.closing && at >= end_of_gallery {
                    let end = tokens[at..].windows(3).position(|w| w == ["<", "/", "gallery"]);
                    end_of_gallery = end.map_or(tokens.len(), |n| at + n);
                    names_of_files(&tokens[at..end_of_gallery], &mut roles[at..end_of_gallery]);
                } else if !tag.closing
                    && (LITERAL.contains(&tag.name) || HIDDEN.contains(&tag.name))
                    && !endless.contains(&tag.name)
                {
                    let closing = ["<", "/", tag.name];
                    let Some(length) = tokens[at..].windows(3).position(|w| w == closing) else {
                        endless.push(tag.name);
                        continue;
                    };
                    let role = if LITERAL.contains(&tag.name) { Role::Literal } else { Role::Hidden };
                    roles[at..at + length].fill(role);
                    at += length;
                }
                continue;
            }
            "[[" | "{{" => open.push(at),
            "[" if next(2) == ":" || (next(1) == "/" && next(2) == "/") => open.push(at),
            close @ ("]]" | "}}" | "]") => {
                let opening = match close {
                    "]]" => "[[",
                    "}}" => "{{",
                    _ => "[",
                };
                // Not beyond the start of the note, and not too far.
                let inside = open.iter().rev().take(100).take_while(|&&i| roles[i] != Role::Note);
                if let Some(depth) = inside.clone().position(|&i| tokens[i] == opening) {
                    let start = open.len() - 1 - depth;
                    roles[open[start]] = Role::Open;
                    roles[at] = Role::Close;
                    open.truncate(start);
                }
            }
            _ => {}
        }
        at += 1;
    }
    // Notes without an end.
    for i in open {
        if roles[i] == Role::Note {
            roles[i] = Role::Hidden;
        }
    }
    roles
}

/// Hide `File:X.jpg|` in a gallery. The first word depends on the language.
fn names_of_files(tokens: &[&str], roles: &mut [Role]) {
    let mut colon = None;
    for (i, &token) in tokens.iter().enumerate() {
        let next = |n: usize| tokens.get(i + n).copied().unwrap_or_default();
        match token {
            // Not possible in a name.
            "[" | "]" | "[[" | "]]" | "{" | "}" | "{{" | "}}" | "<" | ">" | "|" | "#" | "-->" => colon = None,
            ":" => colon = (i > 0 && next(1) != "/").then_some(i),
            "." if EXTENSIONS.contains(&next(1)) => {
                if let Some(colon) = colon.take() {
                    roles[colon - 1..i + 2 + usize::from(next(2) == "|")].fill(Role::Hidden);
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// The name of a template or the target of a link.
    Name,
    Value,
    /// The value of a parameter with a name.
    Named,
}

#[derive(Debug, Clone, Copy)]
struct Frame {
    start: u32,
    is_template: bool,
    /// Start of the outermost link or image that this is in, or is.
    link: Option<u32>,
    /// The part we are in, and the number of words before it.
    part: Part,
    from: usize,
}

/// A note that we are in.
#[derive(Debug, Clone, Copy)]
struct Inside {
    note: usize,
    /// Position of the first token.
    content: usize,
    /// Number of frames outside.
    frames: usize,
}

struct Reader<'a> {
    tokens: &'a [&'a str],
    /// Targets of the external links that there are.
    urls: &'a HashSet<u64>,
    source: Source,
    frames: Vec<Frame>,
    inside: Vec<Inside>,
    link: Option<u32>,
    template: Option<u32>,
}

/// `urls` are the hashes of all external links on the page.
pub fn read(tokens: &[&str], urls: &HashSet<u64>) -> Source {
    let roles = roles(tokens);
    let mut reader = Reader {
        tokens,
        urls,
        source: Source::default(),
        frames: Vec::new(),
        inside: Vec::new(),
        link: None,
        template: None,
    };
    let mut at = 0;
    while at < tokens.len() {
        at += match roles[at] {
            Role::Hidden => 1,
            Role::Literal => {
                reader.word(at, tokens[at]);
                1
            }
            Role::Plain => reader.plain(at),
            Role::Open => {
                reader.open(at);
                1
            }
            Role::Close => {
                let start = reader.close();
                if let Some(&Inside { note, content, .. }) = reader.inside.last()
                    && start == Some(content as u32)
                    && roles.get(at + 1) == Some(&Role::NoteEnd)
                {
                    reader.source.notes[note].single = start;
                }
                1
            }
            Role::Note => {
                let length = tokens[at..].iter().position(|&token| token == ">").unwrap_or(0) + 1;
                let name = name_of_note(&tokens[at..at + length]);
                let (note, frames) = (reader.source.notes.len(), reader.frames.len());
                reader.source.notes.push(Note { name, ..Note::default() });
                reader.inside.push(Inside { note, content: at + length, frames });
                reader.update();
                length
            }
            Role::NoteEnd => {
                if let Some(inside) = reader.inside.pop() {
                    reader.frames.truncate(inside.frames);
                }
                reader.update();
                1
            }
        };
    }
    reader.source
}

/// `name="Smith 2010"` becomes `smith2010`.
fn name_of_note(tag: &[&str]) -> String {
    let end = tag.iter().position(|&token| token == ">").unwrap_or(0);
    let Some(at) = tag[..end].windows(2).position(|w| w == ["name", "="]) else { return String::new() };
    let mut value = &tag[at + 2..end];
    if let [quote @ ("\"" | "'"), rest @ ..] = value {
        let length = rest.iter().position(|token| token == quote).unwrap_or(rest.len());
        value = &rest[..length];
    } else if let Some(length) = value.windows(2).position(|w| w[1] == "=") {
        value = &value[..length];
    }
    decode(&value.concat()).chars().filter(|c| c.is_alphanumeric()).collect()
}

impl Reader<'_> {
    fn words(&mut self) -> &mut Vec<Word> {
        match self.inside.last() {
            Some(inside) => &mut self.source.notes[inside.note].words,
            None => &mut self.source.main,
        }
    }

    /// Number of frames outside of the current note.
    fn outside(&self) -> usize {
        self.inside.last().map_or(0, |inside| inside.frames)
    }

    /// Something was opened or closed: which link and template are we in?
    fn update(&mut self) {
        let frames = &self.frames[self.outside()..];
        self.link = frames.last().and_then(|frame| frame.link);
        self.template = match frames.first() {
            Some(frame) if frame.is_template => Some(frame.start),
            _ => None,
        };
    }

    fn word(&mut self, at: usize, text: &str) {
        // There can be a non-breaking space inside of a token.
        for part in text.split(char::is_whitespace).filter(|part| !part.is_empty()) {
            self.push(at, hash(part));
        }
    }

    fn push(&mut self, at: usize, hash: u64) {
        let word = Word { hash, token: at as u32, link: self.link, template: self.template };
        self.words().push(word);
    }

    fn open(&mut self, at: usize) {
        let from = self.words().len();
        let is_template = self.tokens[at] == "{{";
        // An external link has no parts.
        let part = if self.tokens[at] == "[" { Part::Named } else { Part::Name };
        let link = self.link.or((!is_template).then_some(at as u32));
        self.frames.push(Frame { start: at as u32, is_template, link, part, from });
        self.update();
        if self.template == Some(at as u32) && !self.inside.is_empty() {
            // Remember where it was, even if none of its words show up.
            self.push(at, 0);
        }
        if self.tokens[at] == "[[" {
            let mut target = Target::new();
            let end = |token: &&&str| !matches!(**token, "|" | "]]" | "[[" | "{{");
            self.tokens[at + 1..].iter().take_while(end).for_each(|token| target.add(token));
            self.push(at, target.hash());
        }
    }

    /// If there is a link to the URL at this position, its target and length.
    fn url(&self, at: usize) -> Option<(u64, usize)> {
        let rest = &self.tokens[at..self.tokens.len().min(at + LONGEST_URL)];
        let ["http" | "https" | "ftp" | "ftps" | "mailto" | "/" | "irc" | "news", ":" | "/", ..] = rest
        else {
            return None;
        };
        let mut target = Target::new();
        let mut found = None;
        for (i, token) in rest.iter().enumerate() {
            if matches!(*token, "|" | "]" | "]]" | "[" | "}}" | "{{" | "<") {
                break;
            }
            target.add(token);
            if self.urls.contains(&target.hash()) {
                found = Some((target.hash(), i + 1));
            }
        }
        found
    }

    /// Returns the start of what was closed, if nothing else is open.
    fn close(&mut self) -> Option<u32> {
        let frame = self.frames.pop()?;
        let target = &self.tokens[frame.start as usize + 1..];
        // The name of a template is not visible, and neither are categories.
        // But a link shows its target if there is nothing else.
        if (frame.is_template && frame.part == Part::Name) || target.starts_with(&["category", ":"]) {
            let words = &mut self.words();
            let kept = words[frame.from..].iter().take_while(|word| word.token == frame.start).count();
            words.truncate(frame.from + if frame.is_template { kept } else { 0 });
        }
        self.update();
        (self.frames.len() == self.outside()).then_some(frame.start)
    }

    /// Returns the number of tokens that belong together.
    fn plain(&mut self, at: usize) -> usize {
        let text = self.tokens[at];
        if let Some((hash, length)) = self.url(at) {
            self.push(at, hash);
            // It is only shown if it has no brackets.
            let start = self.frames.last().map(|frame| frame.start as usize);
            if start.is_some_and(|start| self.tokens[start] == "[" && start + 1 == at) {
                return length;
            }
        }
        let next = |n: usize| self.tokens.get(at + n).copied().unwrap_or_default();
        let outside = self.outside();
        let count = self.words().len();
        let frame = if self.frames.len() > outside { self.frames.last_mut() } else { None };
        match text {
            "|" => {
                if let Some(frame) = frame {
                    let (part, from, start) = (frame.part, frame.from, frame.start);
                    (frame.part, frame.from) = (Part::Value, count);
                    if part == Part::Name {
                        // Except for what we added ourselves.
                        let kept =
                            from + self.words()[from..].iter().take_while(|w| w.token == start).count();
                        self.words().truncate(kept);
                        if let Some(frame) = self.frames.last_mut() {
                            frame.from = kept;
                        }
                    }
                }
                1
            }
            "=" => match frame {
                Some(frame) if frame.is_template && frame.part == Part::Value => {
                    frame.part = Part::Named;
                    let from = frame.from;
                    self.words().truncate(from);
                    1
                }
                _ => {
                    self.word(at, text);
                    1
                }
            },
            // Bold or italic.
            "'" if next(1) == "'" => self.tokens[at..].iter().take_while(|&&token| token == "'").count(),
            // `[[:Category:X]]`
            ":" if frame.as_ref().is_some_and(|f| !f.is_template && f.start as usize + 1 == at) => 1,
            "&" => {
                // `&ndash;` or `&#8211;`
                let (name, length) =
                    if next(1) == "#" { (format!("#{}", next(2)), 4) } else { (next(1).to_owned(), 3) };
                if next(length - 1) != ";" {
                    self.word(at, text);
                    return 1;
                }
                if let Some(c) = entity(&name).filter(|c| !c.is_whitespace()) {
                    self.word(at, c.encode_utf8(&mut [0; 4]));
                }
                length
            }
            _ => {
                self.word(at, text);
                1
            }
        }
    }
}
