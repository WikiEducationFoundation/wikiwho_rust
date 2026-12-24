//! A page as bytes.
//!
//! The file starts with `MAGIC`, followed by a zstd frame with a checksum. In it
//! is a list of columns, each preceded by its length. Numbers are written seven
//! bits at a time, least significant first, with the high bit set on all bytes
//! but the last.

use wikiwho_attribute::{Change, Editor, Page, ParagraphId, Revision, Strings};

use crate::lists::{ListReader, Writer};

/// The last byte is the version of the format.
const MAGIC: [u8; 4] = *b"WWP\x01";

/// Compressing harder than this takes longer than is worth it.
const LEVEL: i32 = 19;
/// Big pages take a second at that level and get a cheaper one.
const BIG: usize = 2 << 20;
const BIG_LEVEL: i32 = 12;

/// The bytes are not a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a stored page, or damaged ({0})")]
pub struct Corrupt(pub &'static str);

pub fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Write a number that may be negative.
pub fn write_zigzag(out: &mut Vec<u8>, value: i64) {
    write_varint(out, ((value << 1) ^ (value >> 63)) as u64);
}

/// Reads a column.
#[derive(Debug, Clone, Copy)]
pub struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    pub fn varint(&mut self) -> Result<u64, Corrupt> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.bytes.split_first().ok_or(Corrupt("truncated"))?;
            self.bytes = rest;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(value);
            }
        }
        Err(Corrupt("number"))
    }

    pub fn zigzag(&mut self) -> Result<i64, Corrupt> {
        let value = self.varint()?;
        Ok((value >> 1) as i64 ^ -((value & 1) as i64))
    }

    fn id(&mut self) -> Result<u32, Corrupt> {
        u32::try_from(self.varint()?).map_err(|_| Corrupt("number"))
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], Corrupt> {
        let (taken, rest) = self.bytes.split_at_checked(count).ok_or(Corrupt("truncated"))?;
        self.bytes = rest;
        Ok(taken)
    }

    /// The next column.
    fn column(&mut self) -> Result<Self, Corrupt> {
        let length = usize::try_from(self.varint()?).map_err(|_| Corrupt("length"))?;
        Ok(Self::new(self.take(length)?))
    }

    /// All strings of a column.
    fn strings(self) -> Result<Strings, Corrupt> {
        let text = std::str::from_utf8(self.bytes).map_err(|_| Corrupt("text"))?;
        let count = self.bytes.iter().filter(|&&b| b == b'\n').count();
        let mut strings = Strings::with_capacity(count, text.len() - count);
        for s in text.split_terminator('\n') {
            strings.push(s);
        }
        if strings.len() != count { Err(Corrupt("text")) } else { Ok(strings) }
    }
}

/// Strings are terminated with a newline, which cannot be part of a token.
fn write_string(out: &mut Vec<u8>, s: &str) {
    out.extend(s.bytes().map(|b| if b == b'\n' { b' ' } else { b }));
    out.push(b'\n');
}

pub fn encode(page: &Page) -> Vec<u8> {
    let mut columns: [Vec<u8>; 15] = Default::default();
    let [
        counts,
        tokens,
        names,
        user_ids,
        revision_ops,
        paragraph_bases,
        paragraph_ops,
        sentence_bases,
        sentence_ops,
        editors,
        new_tokens,
        rejected,
        rev_ids,
        timestamps,
        hashes,
    ] = &mut columns;

    write_varint(counts, page.revisions.len() as u64);
    write_varint(counts, page.paragraphs.len() as u64);
    write_varint(counts, page.sentences.len() as u64);
    write_varint(counts, u64::from(page.length));
    let mut last = 0;
    for &s in &page.restored {
        write_varint(counts, u64::from(s - last));
        last = s;
    }
    for s in page.tokens.iter() {
        write_string(tokens, s);
    }
    for editor in &page.editors {
        write_string(names, &editor.name);
        write_varint(user_ids, editor.user_id.map_or(0, |id| id + 1));
    }
    for hash in &page.paragraph_hashes {
        hashes.extend(hash.to_le_bytes());
    }

    let mut writer = Writer::new(page.paragraphs.len());
    let mut paragraphs: Vec<ParagraphId> = Vec::new();
    let mut replaced = Vec::new();
    // Editors, latest first.
    let mut recent: Vec<u32> = Vec::new();
    let (mut rev_id, mut timestamp, mut token) = (0, 0, 0);
    let mut hashes_of_rejected = page.rejected.iter();
    let mut last_rejected = 0;
    for (index, revision) in page.revisions.iter().enumerate() {
        write_zigzag(rev_ids, revision.rev_id as i64 - rev_id);
        write_zigzag(timestamps, revision.timestamp - timestamp);
        write_varint(new_tokens, u64::from(revision.tokens_end - token));
        (rev_id, timestamp, token) = (revision.rev_id as i64, revision.timestamp, revision.tokens_end);
        match recent.iter().position(|&e| e == revision.editor) {
            Some(rank) => {
                write_varint(editors, rank as u64 + 1);
                recent[..=rank].rotate_right(1);
            }
            None => {
                // Editors are numbered in this order.
                editors.push(0);
                recent.insert(0, revision.editor);
            }
        }
        if let Some(change) = &revision.change {
            let region = change.region(paragraphs.len());
            write_varint(revision_ops, u64::from(change.head));
            writer.write(&paragraphs[region.clone()], &change.middle, revision_ops, &mut replaced);
            paragraphs.splice(region, change.middle.iter().copied());
        } else {
            write_varint(rejected, (index - last_rejected) as u64);
            last_rejected = index;
            rejected.extend(hashes_of_rejected.next().copied().unwrap_or_default().to_le_bytes());
        }
    }
    let replaced = Writer::new(page.sentences.len()).write_all(
        &page.paragraphs,
        &replaced,
        true,
        paragraph_bases,
        paragraph_ops,
    );
    Writer::new(page.tokens.len()).write_all(&page.sentences, &replaced, false, sentence_bases, sentence_ops);

    let size = columns.iter().map(|c| c.len() + 10).sum();
    let mut plain = Vec::with_capacity(size);
    for column in &columns {
        write_varint(&mut plain, column.len() as u64);
        plain.extend(column);
    }
    compress(&plain)
}

fn compress(plain: &[u8]) -> Vec<u8> {
    let level = if plain.len() < BIG { LEVEL } else { BIG_LEVEL };
    let mut out = MAGIC.to_vec();
    let mut compress = || -> std::io::Result<()> {
        let mut encoder = zstd::Encoder::new(&mut out, level)?;
        encoder.include_checksum(true)?;
        encoder.set_pledged_src_size(Some(plain.len() as u64))?;
        std::io::Write::write_all(&mut encoder, plain)?;
        encoder.finish()?;
        Ok(())
    };
    // Can only fail for want of memory or because of invalid parameters.
    compress().expect("compressing into memory");
    out
}

pub fn decode(bytes: &[u8]) -> Result<Page, Corrupt> {
    let frame = bytes.strip_prefix(&MAGIC).ok_or(Corrupt("other format"))?;
    let plain = zstd::decode_all(frame).map_err(|_| Corrupt("compression"))?;
    let mut input = Reader::new(&plain);
    let mut counts = input.column()?;
    let tokens = input.column()?.strings()?;
    let names = input.column()?.strings()?;
    let mut user_ids = input.column()?;
    let mut revision_ops = input.column()?;
    let mut paragraph_bases = input.column()?;
    let mut paragraph_ops = input.column()?;
    let mut sentence_bases = input.column()?;
    let mut sentence_ops = input.column()?;
    let mut editors = input.column()?;
    let mut new_tokens = input.column()?;
    let mut rejected = input.column()?;
    let mut rev_ids = input.column()?;
    let mut timestamps = input.column()?;
    let hashes = input.column()?;

    // Each item takes at least a byte, which keeps nonsense in check.
    let mut count = |column: &Reader| {
        let count = counts.varint()?;
        if count > column.bytes.len() as u64 { Err(Corrupt("count")) } else { Ok(count as u32) }
    };
    let revision_count = count(&rev_ids)?;
    let paragraph_count = count(&paragraph_ops)?;
    let sentence_count = count(&sentence_ops)?;
    let length = counts.id()?;
    let mut restored = Vec::new();
    while !counts.bytes.is_empty() {
        let next = counts.id()?.checked_add(restored.last().copied().unwrap_or(0));
        restored.push(next.filter(|&s| s < sentence_count).ok_or(Corrupt("restored sentence"))?);
    }

    let mut next_rejected = |last: usize| -> Result<Option<(usize, u64)>, Corrupt> {
        if rejected.bytes.is_empty() {
            return Ok(None);
        }
        let index = last.saturating_add(rejected.id()? as usize);
        let hash = rejected.take(8)?.try_into().map_err(|_| Corrupt("truncated"))?;
        Ok(Some((index, u64::from_le_bytes(hash))))
    };
    let mut hashes_of_rejected = Vec::new();
    let mut pending = next_rejected(0)?;

    let mut reader = ListReader::new(paragraph_count);
    let mut paragraphs: Vec<ParagraphId> = Vec::new();
    let mut replaced = Vec::new();
    let mut revisions = Vec::with_capacity(revision_count as usize);
    let mut recent: Vec<u32> = Vec::new();
    let (mut rev_id, mut timestamp, mut tokens_end) = (0i64, 0i64, 0u32);
    for index in 0..revision_count as usize {
        rev_id = rev_id.wrapping_add(rev_ids.zigzag()?);
        timestamp = timestamp.wrapping_add(timestamps.zigzag()?);
        tokens_end = tokens_end
            .checked_add(new_tokens.id()?)
            .filter(|&end| end as usize <= tokens.len())
            .ok_or(Corrupt("token count"))?;
        match editors.id()? as usize {
            0 => recent.insert(0, recent.len() as u32),
            rank if rank <= recent.len() => recent[..rank].rotate_right(1),
            _ => return Err(Corrupt("editor")),
        }
        let mut change = None;
        if let Some((_, hash)) = pending.filter(|p| p.0 == index) {
            hashes_of_rejected.push(hash);
            pending = next_rejected(index)?;
        } else {
            let head = revision_ops.id()?;
            let base = paragraphs.get(head as usize..).ok_or(Corrupt("paragraph"))?;
            let mut middle = Vec::new();
            let tail = reader.read(base, &mut revision_ops, &mut middle, &mut replaced)?;
            let new = Change { head, tail: tail as u32, middle };
            paragraphs.splice(new.region(paragraphs.len()), new.middle.iter().copied());
            change = Some(new);
        }
        revisions.push(Revision { rev_id: rev_id as u64, timestamp, editor: recent[0], change, tokens_end });
    }

    let check = |found: usize, count: u32| {
        if found == count as usize { Ok(()) } else { Err(Corrupt("count")) }
    };
    check(replaced.len(), paragraph_count)?;
    let (paragraphs, replaced) =
        ListReader::new(sentence_count).read_all(&replaced, &mut paragraph_bases, &mut paragraph_ops)?;
    check(replaced.len(), sentence_count)?;
    let (sentences, _) =
        ListReader::new(tokens.len() as u32).read_all(&replaced, &mut sentence_bases, &mut sentence_ops)?;
    check(names.len(), recent.len() as u32)?;
    let editors = names
        .iter()
        .map(|name| Ok(Editor { user_id: user_ids.varint()?.checked_sub(1), name: name.to_owned() }))
        .collect::<Result<_, _>>()?;
    let paragraph_hashes: Vec<u16> =
        hashes.bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    check(paragraph_hashes.len(), paragraph_count)?;

    Ok(Page {
        tokens,
        sentences,
        restored,
        paragraphs,
        paragraph_hashes,
        revisions,
        editors,
        rejected: hashes_of_rejected,
        length,
    })
}

#[cfg(test)]
mod tests {
    use wikiwho_attribute::{Analyzer, NewRevision};

    use super::*;

    fn page(texts: &[&str]) -> Page {
        let mut analyzer = Analyzer::new();
        for (i, text) in texts.iter().enumerate() {
            analyzer.push(NewRevision {
                rev_id: 1000 + 7 * i as u64,
                timestamp: 1_700_000_000 + 60 * i as i64,
                editor: Editor { user_id: Some(i as u64 % 3), name: format!("User {}", i % 3) },
                minor_with_comment: false,
                text: (*text).to_owned(),
            });
        }
        analyzer.into_page()
    }

    fn example() -> Page {
        let long = "Some words in a sentence. ".repeat(60);
        page(&[
            "",
            &long,
            "One. Two. Three.\n\nFour",
            &format!("{long}\n\nMore, and [[more|even more]]."),
            "vandalism",
            &format!("{long}\n\nMore, but [[more|even more]].\n\nThe end – “fin” 東京"),
            &format!("The end – “fin” 東京\n\n{long}"),
        ])
    }

    #[test]
    fn round_trip() {
        let page = example();
        assert!(!page.rejected.is_empty());
        assert_eq!(decode(&encode(&page)).unwrap(), page);
        let empty = Page::default();
        assert_eq!(decode(&encode(&empty)).unwrap(), empty);
    }

    #[test]
    fn numbers() {
        let mut out = Vec::new();
        for v in [0, 1, 127, 128, u64::from(u32::MAX), u64::MAX] {
            write_varint(&mut out, v);
        }
        for v in [0, -1, 1, i64::MIN, i64::MAX] {
            write_zigzag(&mut out, v);
        }
        let mut input = Reader::new(&out);
        for v in [0, 1, 127, 128, u64::from(u32::MAX), u64::MAX] {
            assert_eq!(input.varint(), Ok(v));
        }
        for v in [0, -1, 1, i64::MIN, i64::MAX] {
            assert_eq!(input.zigzag(), Ok(v));
        }
        assert!(input.varint().is_err());
    }

    #[test]
    fn damage_is_noticed() {
        let page = example();
        let bytes = encode(&page);
        for i in 0..bytes.len() {
            let mut damaged = bytes.clone();
            damaged[i] ^= 0x10;
            // There is one bit that does not mean anything.
            assert!(decode(&damaged).map_or(true, |p| p == page), "byte {i}");
            assert!(decode(&bytes[..i]).is_err(), "cut at {i}");
        }
    }

    /// Damage that the checksum does not catch must not crash the reader, either.
    #[test]
    fn nonsense_is_survived() {
        let bytes = encode(&example());
        let plain = zstd::decode_all(&bytes[MAGIC.len()..]).unwrap();
        for i in 0..plain.len() {
            for flip in [0x01, 0x04, 0x80, 0xff] {
                let mut damaged = plain.clone();
                damaged[i] ^= flip;
                let mut file = MAGIC.to_vec();
                file.extend(zstd::encode_all(&damaged[..], 1).unwrap());
                if let Ok(page) = decode(&file) {
                    // Whatever it is now, it can be read.
                    if let Some(latest) = page.latest() {
                        page.histories(&page.revision_tokens(latest));
                    }
                }
            }
        }
    }
}
