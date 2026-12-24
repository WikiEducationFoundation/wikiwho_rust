//! Splitting wikitext into paragraphs, sentences and tokens.
//!
//! The reference (`WikiWho/utils.py`) does this with chains of whole-text
//! `str.replace` and `re.sub` calls that insert `\n\n`, `@@@@` and `||` markers
//! and then split on them. The functions here produce the same pieces in one
//! pass over the bytes, by working out where each marker would have landed.
//! Every rule below names the replacement it stands for. The rare input that
//! already contains a marker character is handled by [`literal_sentences`], a
//! literal transcription which also serves as the test oracle.

use crate::chars::{is_space, strip};
use crate::vocab::{self, StrId, Vocab};

/// Half-open byte range.
pub type Span = (usize, usize);

/// Split `text[from..to]` into stripped, non-empty paragraphs.
///
/// `text` must not contain `\r` (see [`normalize_newlines`]). Tag names are
/// matched without regard to ASCII case because the reference lowercases the
/// text first; working on the original spelling keeps the spans valid for it.
pub fn paragraphs(text: &str, from: usize, to: usize, out: &mut Vec<Span>) {
    let b = &text.as_bytes()[..to];
    let tag = |i: usize, t: &[u8]| b.len() - i >= t.len() && b[i..i + t.len()].eq_ignore_ascii_case(t);
    let mut start = from;
    let mut cut = |end: usize, next: usize| {
        if end > start {
            push_stripped(text, start, end, out);
        }
        start = start.max(next);
    };
    let mut i = from;
    while i < b.len() {
        match b[i] {
            b'\n' if b.get(i + 1) == Some(&b'\n') => cut(i, i + 2),
            b'<' => {
                // '<table>' -> '\n\n<table>', '<tr>' -> '\n\n<tr>'
                if tag(i, b"<table>") || tag(i, b"<tr>") {
                    cut(i, i);
                // '</table>' -> '</table>\n\n', '</tr>' -> '</tr>\n\n'
                } else if tag(i, b"</table>") {
                    cut(i + 8, i + 8);
                } else if tag(i, b"</tr>") {
                    cut(i + 5, i + 5);
                }
            }
            // '{|' -> '\n\n{|'
            b'{' if b.get(i + 1) == Some(&b'|') => cut(i, i),
            b'|' => match b.get(i + 1) {
                // '|-\n' -> '\n\n|-\n'. The newline may be one that an earlier
                // replacement inserted in front of a tag or a table.
                Some(b'-')
                    if b.get(i + 2) == Some(&b'\n')
                        || tag(i + 2, b"<table>")
                        || tag(i + 2, b"<tr>")
                        || tag(i + 2, b"{|") =>
                {
                    cut(i, i);
                }
                // re.sub(r'(?m)^([ \t]*\|\})(?!\})', r'\1\n\n')
                Some(b'}') if b.get(i + 2) != Some(&b'}') => {
                    let mut line = i;
                    while line > from && matches!(b[line - 1], b' ' | b'\t') {
                        line -= 1;
                    }
                    let ends_with =
                        |t: &[u8]| line >= from + t.len() && b[line - t.len()..line].eq_ignore_ascii_case(t);
                    if line == from || b[line - 1] == b'\n' || ends_with(b"</table>") || ends_with(b"</tr>") {
                        cut(i + 2, i + 2);
                    }
                }
                _ => {}
            },
            _ => {}
        }
        i += 1;
    }
    cut(b.len(), b.len());
}

fn push_stripped(text: &str, start: usize, end: usize, out: &mut Vec<Span>) {
    let piece = &text[start..end];
    let left = piece.trim_start_matches(is_space);
    let start = end - left.len();
    let end = start + left.trim_end_matches(is_space).len();
    if end > start {
        out.push((start, end));
    }
}

/// `text.replace('\r\n', '\n').replace('\r', '\n')`; `None` when there is
/// nothing to do, which is practically always.
pub fn normalize_newlines(text: &str) -> Option<String> {
    text.contains('\r').then(|| text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Reusable buffers for [`sentences`].
#[derive(Debug, Default)]
pub struct SentenceScratch {
    cuts: Vec<(u32, u32)>,
}

/// Call `f` with each stripped, non-empty sentence of a lowercase paragraph.
pub fn sentences(p: &str, scratch: &mut SentenceScratch, mut f: impl FnMut(&str)) {
    let b = p.as_bytes();
    if b.contains(&b'@') {
        for s in literal_sentences(p) {
            let s = strip(&s);
            if !s.is_empty() {
                f(s);
            }
        }
        return;
    }
    let cuts = &mut scratch.cuts;
    cuts.clear();
    for i in 0..b.len() {
        match b[i] {
            // '\n' -> '\n@@@@', '\t' -> '\t@@@@'
            b'\n' | b'\t' => cuts.push((i as u32 + 1, i as u32 + 1)),
            b' ' if space_ends_sentence(p, i) => cuts.push((i as u32, i as u32 + 1)),
            // '<!--' -> '@@@@<!--', '<ref' -> '@@@@<ref'
            b'<' if b[i..].starts_with(b"<!--") || b[i..].starts_with(b"<ref") => {
                cuts.push((i as u32, i as u32));
            }
            // '-->' -> '-->@@@@'
            b'-' if b[i..].starts_with(b"-->") => cuts.push((i as u32 + 3, i as u32 + 3)),
            // '/ref>' -> '/ref>@@@@'
            b'/' if b[i..].starts_with(b"/ref>") => cuts.push((i as u32 + 5, i as u32 + 5)),
            _ => {}
        }
    }
    url_cuts(p, cuts);
    cuts.sort_unstable();
    let mut start = 0usize;
    for &(end, next) in cuts.iter() {
        if end as usize > start {
            let s = strip(&p[start..end as usize]);
            if !s.is_empty() {
                f(s);
            }
        }
        start = start.max(next as usize);
    }
    if start < p.len() {
        let s = strip(&p[start..]);
        if !s.is_empty() {
            f(s);
        }
    }
}

/// Whether the space at `i` is replaced by a sentence break: after `;`, `?`,
/// `!` and `:`, and after a dot that satisfies
/// `([^\s\.=][^\s\.=][^\s\.=]\.) `.
fn space_ends_sentence(p: &str, i: usize) -> bool {
    let b = p.as_bytes();
    match i.checked_sub(1).map(|j| b[j]) {
        Some(b';' | b'?' | b'!' | b':') => true,
        Some(b'.') => {
            let mut before = p[..i - 1].chars().rev();
            for _ in 0..3 {
                match before.next() {
                    // The marker inserted after a newline supplies the
                    // remaining characters.
                    Some('\n') => return true,
                    Some(c) if c != '.' && c != '=' && !is_space(c) => {}
                    _ => return false,
                }
            }
            true
        }
        _ => false,
    }
}

/// `(http.*?://.*?[ \|<>\n\r])` -> `@@@@\1@@@@`. A space that was already
/// replaced by a sentence break no longer ends a URL.
fn url_cuts(p: &str, cuts: &mut Vec<(u32, u32)>) {
    let b = p.as_bytes();
    let mut from = 0;
    while let Some(h) = p[from..].find("http").map(|i| from + i) {
        let line_end = p[h..].find('\n').map_or(b.len(), |i| h + i);
        let Some(scheme) = p[h + 4..line_end.max(h + 4)].find("://").map(|i| h + 4 + i) else {
            from = line_end;
            continue;
        };
        let delimiter = (scheme + 3..b.len()).find(|&j| match b[j] {
            b'|' | b'<' | b'>' | b'\n' => true,
            b' ' => !space_ends_sentence(p, j),
            _ => false,
        });
        let Some(d) = delimiter else { return };
        cuts.push((h as u32, h as u32));
        cuts.push((d as u32 + 1, d as u32 + 1));
        from = d + 1;
    }
}

/// `split_into_sentences`, transcribed literally.
pub fn literal_sentences(text: &str) -> Vec<String> {
    let mut t = text.replace('\n', "\n@@@@");
    // regex_dot.sub(r'\1@@@@', text)
    {
        let chars: Vec<char> = t.chars().collect();
        let word = |c: char| c != '.' && c != '=' && !is_space(c);
        let mut out = String::with_capacity(t.len() + 64);
        let mut i = 0;
        while i < chars.len() {
            if i + 4 < chars.len()
                && word(chars[i])
                && word(chars[i + 1])
                && word(chars[i + 2])
                && chars[i + 3] == '.'
                && chars[i + 4] == ' '
            {
                out.extend(&chars[i..i + 4]);
                out.push_str("@@@@");
                i += 5;
            } else {
                out.push(chars[i]);
                i += 1;
            }
        }
        t = out;
    }
    t = t.replace("; ", ";@@@@").replace("? ", "?@@@@").replace("! ", "!@@@@").replace(": ", ":@@@@");
    t = t.replace('\t', "\t@@@@");
    t = t.replace("<!--", "@@@@<!--").replace("-->", "-->@@@@");
    t = t.replace("<ref", "@@@@<ref").replace("/ref>", "/ref>@@@@");
    // regex_url.sub(r'@@@@\1@@@@', text)
    {
        let mut out = String::with_capacity(t.len() + 64);
        let mut from = 0;
        while let Some(h) = t[from..].find("http").map(|i| from + i) {
            let line_end = t[h..].find('\n').map_or(t.len(), |i| h + i);
            let Some(scheme) = t[h + 4..line_end.max(h + 4)].find("://").map(|i| h + 4 + i) else {
                // Nor can a URL start in the rest of this line.
                out.push_str(&t[from..line_end]);
                from = line_end;
                continue;
            };
            let Some(end) =
                t[scheme + 3..].find([' ', '|', '<', '>', '\n', '\r']).map(|i| scheme + 3 + i + 1)
            else {
                break;
            };
            out.push_str(&t[from..h]);
            out.push_str("@@@@");
            out.push_str(&t[h..end]);
            out.push_str("@@@@");
            from = end;
        }
        out.push_str(&t[from..]);
        t = out;
    }
    while t.contains("@@@@@@@@") {
        t = t.replace("@@@@@@@@", "@@@@");
    }
    t.split("@@@@").map(str::to_owned).collect()
}

const WORD: u8 = 0;
const SEPARATOR: u8 = 1;
const SYMBOL: u8 = 2;
/// Lead byte of a character that may be a symbol or an ideograph.
const CHECK: u8 = 3;

static CLASS: [u8; 256] = {
    let mut t = [WORD; 256];
    let mut i = 0;
    while i < 128 {
        if (i as u8).is_ascii_punctuation() {
            t[i] = SYMBOL;
        }
        i += 1;
    }
    t[b' ' as usize] = SEPARATOR;
    t[b'\n' as usize] = SEPARATOR;
    // Lead bytes of the non-ASCII characters recognised by `lone_token`.
    // Everything else (Greek, Cyrillic, Hebrew, Arabic, Hangul syllables, ...)
    // is skipped as word bytes without decoding.
    let lead = [
        0xc2, 0xc3, 0xc6, 0xcb, 0xd6, 0xe0, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xef, 0xf0,
        0xf3,
    ];
    let mut i = 0;
    while i < lead.len() {
        t[lead[i]] = CHECK;
        i += 1;
    }
    t
};

static PUNCTUATION: [StrId; 128] = {
    let mut t = [0; 128];
    let mut i = 0;
    while i < 128 {
        if (i as u8).is_ascii_punctuation() {
            t[i] = vocab::punctuation_id(i as u8);
        }
        i += 1;
    }
    t
};

/// A non-ASCII character that is always a token of its own: the remaining
/// `TOKEN_SYMBOLS` and everything matched by `regex_cjk`.
fn lone_token(c: char) -> bool {
    matches!(c,
        '´' | '¸' | '˛' | '’' | '¤' | '₳' | '฿' | '₵' | '¢' | '₡' | '₢' | '₫' | '₯' | '֏' | '₠'
        | '€' | 'ƒ' | '₣' | '₲' | '₴' | '₭' | '₺' | '₾' | 'ℳ' | '₥' | '₦' | '₧' | '₱' | '₰' | '£'
        | '៛' | '₽' | '₹' | '₨' | '₪' | '৳' | '₸' | '₮' | '₩' | '¥' | '§' | '‖' | '¦' | '⟨' | '⟩'
        | '–' | '—' | '¯' | '»' | '«' | '”' | '÷' | '×' | '′' | '″' | '‴' | '¡' | '¿' | '©' | '℗'
        | '®' | '℠' | '™'
        | '\u{2E80}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{FE00}'..='\u{FE1F}'
        | '\u{FE30}'..='\u{FE6F}' | '\u{FF00}'..='\u{FFEF}' | '\u{16FE0}'..='\u{1B2FF}'
        | '\u{1F000}'..='\u{1F2FF}' | '\u{20000}'..='\u{3347F}' | '\u{E0100}'..='\u{E01EF}')
}

/// `split_into_tokens`: append the interned tokens of lowercase `text`.
pub fn tokens(text: &str, vocab: &mut Vocab, out: &mut Vec<StrId>) {
    scan(text, |from, to, known| {
        out.push(match known {
            Some(id) => id,
            // The reference spells a literal pipe 'ææææ' while splitting.
            None if &text[from..to] == "ææææ" => vocab::PIPE,
            None => vocab.intern(&text[from..to]),
        });
    });
}

/// Find the tokens of any lowercase text.
pub fn tokenize(text: &str, mut f: impl FnMut(std::ops::Range<usize>)) {
    scan(text, |from, to, _| f(from..to));
}

/// Call `f` with the range of each token, and its id if that is fixed.
#[inline]
fn scan(text: &str, mut f: impl FnMut(usize, usize, Option<StrId>)) {
    let b = text.as_bytes();
    let mut i = 0;
    let mut word = 0; // start of the current run of word bytes
    loop {
        while i < b.len() && CLASS[b[i] as usize] == WORD {
            i += 1;
        }
        let mut wide = None;
        if i < b.len() && CLASS[b[i] as usize] == CHECK {
            // Decoding is cheap and always possible: `i` is a char boundary,
            // because word bytes are skipped whole characters at a time.
            if let Some(c) = text[i..].chars().next() {
                if !lone_token(c) {
                    i += c.len_utf8();
                    continue;
                }
                wide = Some(c.len_utf8());
            }
        }
        if i > word {
            f(word, i, None);
        }
        if i >= b.len() {
            return;
        }
        if let Some(len) = wide {
            f(i, i + len, None);
            i += len;
        } else if CLASS[b[i] as usize] == SYMBOL {
            let next = |k: usize| b.get(i + k).copied();
            let (id, len) = match b[i] {
                b'[' if next(1) == Some(b'[') => (vocab::OPEN_LINK, 2),
                b']' if next(1) == Some(b']') => (vocab::CLOSE_LINK, 2),
                b'{' if next(1) == Some(b'{') => (vocab::OPEN_TEMPLATE, 2),
                b'}' if next(1) == Some(b'}') => (vocab::CLOSE_TEMPLATE, 2),
                b'<' if b[i..].starts_with(b"<!--") => (vocab::OPEN_COMMENT, 4),
                b'-' if b[i..].starts_with(b"-->") => (vocab::CLOSE_COMMENT, 3),
                c => (PUNCTUATION[c as usize], 1),
            };
            f(i, i + len, Some(id));
            i += len;
        } else {
            i += 1;
        }
        word = i;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paras(t: &str) -> Vec<&str> {
        let mut out = vec![];
        paragraphs(t, 0, t.len(), &mut out);
        out.into_iter().map(|(a, b)| &t[a..b]).collect()
    }

    fn sents(t: &str) -> Vec<String> {
        let mut out = vec![];
        sentences(t, &mut SentenceScratch::default(), |s| out.push(s.to_owned()));
        out
    }

    fn toks(t: &str) -> Vec<String> {
        let mut v = Vocab::default();
        let mut ids = vec![];
        tokens(t, &mut v, &mut ids);
        ids.iter().map(|&i| v.get(i).to_owned()).collect()
    }

    #[test]
    fn paragraph_rules() {
        assert_eq!(paras("a\n\nb\nc\n\n\n\n d "), ["a", "b\nc", "d"]);
        assert_eq!(
            paras("x<TABLE><tr><td>1</td></tr></table>y"),
            ["x", "<TABLE>", "<tr><td>1</td></tr>", "</table>", "y"]
        );
        assert_eq!(paras("a {| b\n|-\n| c\n|}\nd"), ["a", "{| b", "|-\n| c\n|}", "d"]);
        assert_eq!(paras("{{x\n|}}\ny"), ["{{x\n|}}\ny"], "a line-start |}} ends a template");
        assert_eq!(paras("{{x|}}y"), ["{{x|}}y"]);
        assert_eq!(paras("a |}b"), ["a |}b"], "only at the start of a line");
        assert_eq!(paras("a</tr> \t|}b"), ["a</tr>", "|}", "b"]);
        assert_eq!(paras("q |-<tr>z"), ["q", "|-", "<tr>z"]);
        assert_eq!(paras("{|-\nz"), ["{", "|-\nz"]);
    }

    #[test]
    fn sentence_rules() {
        assert_eq!(sents("one two. three; four"), ["one two.", "three;", "four"]);
        assert_eq!(sents("e.g. this mr. x"), ["e.g. this mr. x"]);
        assert_eq!(sents("x\na. b"), ["x", "a.", "b"], "the newline marker counts as text");
        assert_eq!(sents("a<!-- c -->b<ref>r</ref>d"), ["a", "<!-- c -->", "b", "<ref>r</ref>", "d"]);
        assert_eq!(sents("see http://a.b/c?d: e f"), ["see", "http://a.b/c?d:", "e", "f"]);
        assert_eq!(sents("http://a.b<ref>x"), ["http://a.b", "<", "ref>x"]);
        assert_eq!(sents("http://a.b"), ["http://a.b"]);
        assert_eq!(sents("mail a@@@@@<ref>x"), ["mail a", "@<ref>x"]);
    }

    #[test]
    fn token_rules() {
        assert_eq!(toks("[[[a|b]]]"), ["[[", "[", "a", "|", "b", "]]", "]"]);
        assert_eq!(toks("{{{x}}} {|"), ["{{", "{", "x", "}}", "}", "{", "|"]);
        assert_eq!(toks("<!---->--->"), ["<!--", "-->", "-", "-->"]);
        assert_eq!(toks("<!--->"), ["<!--", "-", ">"]);
        assert_eq!(toks("it’s “ok” 東京 x"), ["it", "’", "s", "“ok", "”", "東", "京", "x"]);
        assert_eq!(toks("ææææ æææææ"), ["|", "æææææ"]);
        assert_eq!(toks("привет, мир हिन्दी ৳5"), ["привет", ",", "мир", "हिन्दी", "৳", "5"]);
        assert_eq!(toks("a\u{a0}b\tc"), ["a\u{a0}b\tc"]);
    }
}
