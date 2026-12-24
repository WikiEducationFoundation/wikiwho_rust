//! Python `str` predicates, reproduced exactly.
//!
//! The reference implementation decides how to split and match text with
//! `str.isalnum()`, `str.isalpha()`, `str.isdigit()` and `str.isspace()`.
//! Rust's `char` methods are close but not equal (for example they count
//! Indic vowel signs as alphabetic), so the non-ASCII answers come from tables
//! generated out of Python itself (`scripts/generate_char_tables.py`).

use crate::chars_tables::{ALNUM, ALNUM_NOT_ALPHA, DIGIT};

fn in_ranges(c: char, ranges: &[(u32, u32)]) -> bool {
    let c = c as u32;
    let i = ranges.partition_point(|&(_, end)| end < c);
    i < ranges.len() && ranges[i].0 <= c
}

/// `c.isalnum()`
pub fn is_alnum(c: char) -> bool {
    if c.is_ascii() { c.is_ascii_alphanumeric() } else { in_ranges(c, ALNUM) }
}

/// `c.isalpha()`
pub fn is_alpha(c: char) -> bool {
    if c.is_ascii() { c.is_ascii_alphabetic() } else { in_ranges(c, ALNUM) && !in_ranges(c, ALNUM_NOT_ALPHA) }
}

/// `c.isdigit()`
pub fn is_digit(c: char) -> bool {
    if c.is_ascii() { c.is_ascii_digit() } else { in_ranges(c, DIGIT) }
}

/// `c.isspace()`, which is also what `\s` means in a Python `str` regex.
pub fn is_space(c: char) -> bool {
    matches!(c,
        '\u{09}'..='\u{0d}' | '\u{1c}'..='\u{20}' | '\u{85}' | '\u{a0}' | '\u{1680}'
        | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}'
        | '\u{3000}')
}

/// `s.strip()`
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// Append `s.lower()` to `out`.
pub fn push_lower(s: &str, out: &mut String) {
    // A capital sigma lowercases differently at the end of a word, and only the
    // whole-string routine knows about context.
    if s.contains('Σ') {
        out.push_str(&s.to_lowercase());
        return;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let run = bytes[i..].iter().take_while(|b| b.is_ascii()).count();
        if run > 0 {
            let start = out.len();
            out.push_str(&s[i..i + run]);
            out[start..].make_ascii_lowercase();
            i += run;
        }
        for c in s[i..].chars() {
            if c.is_ascii() {
                break;
            }
            out.extend(c.to_lowercase());
            i += c.len_utf8();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predicates_follow_python_not_rust() {
        // Devanagari vowel sign I: alphabetic for Rust, not for Python.
        assert!('\u{93f}'.is_alphanumeric());
        assert!(!is_alnum('\u{93f}'));
        assert!(is_alpha('ß') && is_alnum('ß'));
        assert!(is_alpha('一'), "CJK numerals are letters that also have a value");
        assert!(is_alnum('½') && !is_alpha('½') && !is_digit('½'));
        assert!(is_digit('²') && is_alnum('²') && !is_alpha('²'));
        assert!(is_space('\u{1c}') && is_space('\u{a0}') && !is_space('\u{200b}'));
    }

    #[test]
    fn lower_matches_python() {
        let low = |s: &str| {
            let mut out = String::from(">");
            push_lower(s, &mut out);
            out
        };
        assert_eq!(low("Hello WORLD"), ">hello world");
        assert_eq!(low("ÉCOLE Straße"), ">école straße");
        assert_eq!(low("İstanbul"), ">i\u{307}stanbul");
        assert_eq!(low("ΟΔΟΣ ΟΣΟ Σ"), ">οδος οσο σ");
        assert_eq!(low("aÉbĆc"), ">aébćc");
    }
}
