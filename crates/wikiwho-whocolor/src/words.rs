//! Words, reduced to numbers that are equal if the words are.

use xxhash_rust::xxh3::xxh3_64;

/// The lowest bit tells words from punctuation.
pub fn hash(word: &str) -> u64 {
    let hash = if word.is_ascii() || !word.contains(is_ignored) && !word.contains('ς') {
        xxh3_64(word.as_bytes())
    } else {
        // Which form of sigma a word ends with depends on what follows.
        xxh3_64(word.replace(is_ignored, "").replace('ς', "σ").as_bytes())
    };
    hash & !1 | u64::from(word.starts_with(char::is_alphanumeric))
}

pub fn is_word(hash: u64) -> bool {
    hash & 1 == 1
}

/// Invisible characters that influence hyphenation and the direction of text.
fn is_ignored(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}' | '\u{feff}')
}

/// Hash of a link target, piece by piece. Only looks at letters and digits,
/// because there are many ways to write the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target(u64);

impl Target {
    pub fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    pub fn add(&mut self, text: &str) {
        for c in text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase) {
            self.0 = (self.0 ^ u64::from(u32::from(c))).wrapping_mul(0x100_0000_01b3);
        }
    }

    pub fn hash(self) -> u64 {
        (self.0 ^ self.0 >> 32).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1
    }

    pub fn of(text: &str) -> u64 {
        let mut target = Self::new();
        target.add(text);
        target.hash()
    }
}

/// The character with a name like `ndash` or `#8211`.
pub fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
        };
        return char::from_u32(code.ok()?);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "ndash" => '–',
        "mdash" => '—',
        "minus" => '−',
        "hellip" => '…',
        "middot" => '·',
        "bull" => '•',
        "times" => '×',
        "deg" => '°',
        "prime" => '′',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        "larr" => '←',
        "rarr" => '→',
        "harr" => '↔',
        "euro" => '€',
        "pound" => '£',
        "sect" => '§',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "dagger" => '†',
        "ddagger" => '‡',
        "lbrace" => '{',
        "rbrace" => '}',
        "lbrack" => '[',
        "rbrack" => ']',
        "vert" => '|',
        _ => return None,
    })
}
