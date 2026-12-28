//! Lists of ids, written as edits of similar earlier lists.
//!
//! An edited sentence is mostly tokens of the sentence it replaces, an edited
//! paragraph mostly sentences of the old one, and a revision mostly paragraphs of
//! the previous one. All three are described by the same few operations, which
//! walk along the old list, the *base*:
//!
//! | operation          | meaning                                                |
//! |--------------------|--------------------------------------------------------|
//! | `COPY n`           | take the next `n` items of the base                    |
//! | `COPY 0`           | take the rest of the base, and stop                    |
//! | `SKIP n`           | pass over the next `n` items of the base               |
//! | `NEW n`            | `n` items not seen before, which are numbered in order |
//! | `OLD n` *distance* | `n` consecutive ids, counted from the end of the last  |

use wikiwho_attribute::Lists;

use crate::codec::{Corrupt, Reader, write_varint, write_zigzag};

/// No base, or no item.
pub const NONE: u32 = u32::MAX;

const COPY: u64 = 0;
const SKIP: u64 = 1;
const NEW: u64 = 2;
const OLD: u64 = 3;

fn write_op(out: &mut Vec<u8>, op: u64, count: usize) {
    write_varint(out, (count as u64) << 2 | op);
}

/// Numbering of the items, continued from list to list.
#[derive(Debug, Default)]
struct Ids {
    /// The next id not seen before.
    next: u32,
    /// Where the last run of `OLD` ids ended.
    old: u32,
}

/// Writes lists of items.
pub struct Writer {
    ids: Ids,
    /// Position of each item in the base, valid if stamped with the current round.
    positions: Vec<(u32, u32)>,
    round: u32,
}

impl Writer {
    pub fn new(items: usize) -> Self {
        Self { ids: Ids::default(), positions: vec![(0, 0); items], round: 0 }
    }

    /// Write `list` as an edit of `base`. For each item not seen before, the
    /// item it seems to replace is added to `replaced`, or else [`NONE`].
    ///
    /// Items occur at most once in a list. There may be more in the base than
    /// what is given here: they count as copied.
    pub fn write(&mut self, base: &[u32], list: &[u32], out: &mut Vec<u8>, replaced: &mut Vec<u32>) {
        self.look_at(base);
        let kept = longest_increasing(
            list.iter().enumerate().filter_map(|(i, &item)| Some((i, self.position(item)?))).collect(),
        );
        let end = (list.len(), base.len());
        let (mut i, mut at, mut copied) = (0, 0, 0);
        for (next_i, next_at) in kept.into_iter().chain([end]) {
            if next_i > i || next_at > at {
                if copied > 0 {
                    write_op(out, COPY, copied);
                    copied = 0;
                }
                if next_at > at {
                    write_op(out, SKIP, next_at - at);
                }
                self.insert(&list[i..next_i], &base[at..next_at], out, replaced);
            }
            copied += 1;
            (i, at) = (next_i + 1, next_at + 1);
        }
        write_op(out, COPY, 0);
    }

    fn look_at(&mut self, base: &[u32]) {
        self.round += 1;
        for (i, &item) in base.iter().enumerate() {
            self.positions[item as usize] = (self.round, i as u32);
        }
    }

    fn position(&self, item: u32) -> Option<usize> {
        let (round, position) = self.positions[item as usize];
        (round == self.round).then_some(position as usize)
    }

    fn insert(&mut self, items: &[u32], skipped: &[u32], out: &mut Vec<u8>, replaced: &mut Vec<u32>) {
        let mut skipped = skipped.iter().copied();
        let mut i = 0;
        while i < items.len() {
            let start = i;
            let is_new = items[i] == self.ids.next;
            i += 1;
            while i < items.len() && items[i] == items[i - 1] + 1 && (is_new || items[i] != self.ids.next) {
                i += 1;
            }
            let end = items[i - 1] + 1;
            if is_new {
                write_op(out, NEW, i - start);
                replaced.extend((start..i).map(|_| skipped.next().unwrap_or(NONE)));
            } else {
                write_op(out, OLD, i - start);
                write_zigzag(out, i64::from(items[start]) - i64::from(self.ids.old));
                self.ids.old = end;
            }
            self.ids.next = self.ids.next.max(end);
        }
    }

    /// Write all of `lists`. The base of each is usually the one in `expected`,
    /// or else explicitly given in `bases`.
    ///
    /// `deep` says that items replacing each other are worth pointing out even if
    /// the lists have nothing else in common, because the items are lists, too.
    pub fn write_all(
        mut self,
        lists: &Lists,
        expected: &[u32],
        deep: bool,
        bases: &mut Vec<u8>,
        out: &mut Vec<u8>,
    ) -> Vec<u32> {
        // The latest list each item is part of.
        let mut home = vec![NONE; self.positions.len()];
        let mut counts: Vec<(u32, usize)> = Vec::new();
        let mut replaced = Vec::new();
        for (id, list) in lists.iter().enumerate() {
            counts.clear();
            for &item in list {
                let home = std::mem::replace(&mut home[item as usize], id as u32);
                if home == NONE {
                    continue;
                }
                match counts.iter_mut().find(|c| c.0 == home) {
                    Some(c) => c.1 += 1,
                    None => counts.push((home, 1)),
                }
            }
            // The first of the lists with most items in common.
            let (best, common) = counts.iter().rev().max_by_key(|c| c.1).copied().unwrap_or((NONE, 0));
            let expected = expected[id];
            let mut base = best;
            if expected != NONE {
                self.look_at(lists.get(expected));
                let in_expected = list.iter().filter(|&&item| self.position(item).is_some()).count();
                if common <= in_expected + in_expected / 2 && (deep || in_expected > 0) {
                    base = expected;
                }
            }
            let code = match base {
                _ if base == expected => 0,
                NONE => 1,
                _ => id as u64 - u64::from(base) + 1,
            };
            write_varint(bases, code);
            let base = if base == NONE { &[] } else { lists.get(base) };
            self.write(base, list, out, &mut replaced);
        }
        replaced
    }
}

/// The longest sequence of pairs that increase in both parts, given pairs that
/// increase in the first.
fn longest_increasing(pairs: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    if pairs.is_sorted_by_key(|p| p.1) {
        return pairs;
    }
    // For each length, the pair ending the sequence of that length with the
    // smallest second part; and for each pair the one before it.
    let mut ends: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = Vec::with_capacity(pairs.len());
    for (k, pair) in pairs.iter().enumerate() {
        let len = ends.partition_point(|&e| pairs[e].1 < pair.1);
        before.push(len.checked_sub(1).map(|l| ends[l]));
        if len == ends.len() {
            ends.push(k);
        } else {
            ends[len] = k;
        }
    }
    let mut sequence: Vec<_> =
        std::iter::successors(ends.last().copied(), |&k| before[k]).map(|k| pairs[k]).collect();
    sequence.reverse();
    sequence
}

/// Reads what [`Writer`] has written.
pub struct ListReader {
    ids: Ids,
    /// Number of distinct items.
    items: u32,
}

impl ListReader {
    pub fn new(items: u32) -> Self {
        Self { ids: Ids::default(), items }
    }

    /// Read one list, except for the rest of the base it may end with, whose
    /// length is returned.
    pub fn read(
        &mut self,
        base: &[u32],
        input: &mut Reader,
        list: &mut Vec<u32>,
        replaced: &mut Vec<u32>,
    ) -> Result<usize, Corrupt> {
        let mut at = 0;
        let mut skipped = [].iter();
        loop {
            let op = input.varint()?;
            let count = usize::try_from(op >> 2).map_err(|_| Corrupt("run length"))?;
            match op & 3 {
                COPY if count == 0 => return Ok(base.len() - at),
                COPY => {
                    list.extend(slice(base, at, count)?);
                    at += count;
                    skipped = [].iter();
                }
                SKIP => {
                    skipped = slice(base, at, count)?.iter();
                    at += count;
                }
                kind => {
                    let start = if kind == NEW {
                        self.ids.next
                    } else {
                        u32::try_from(i64::from(self.ids.old).saturating_add(input.zigzag()?))
                            .map_err(|_| Corrupt("id"))?
                    };
                    let end = u32::try_from(count)
                        .ok()
                        .and_then(|n| start.checked_add(n))
                        .filter(|&end| end <= self.items)
                        .ok_or(Corrupt("id"))?;
                    list.extend(start..end);
                    if kind == NEW {
                        replaced.extend((start..end).map(|_| skipped.next().copied().unwrap_or(NONE)));
                    } else {
                        self.ids.old = end;
                    }
                    self.ids.next = self.ids.next.max(end);
                }
            }
        }
    }

    /// Read what [`Writer::write_all`] has written.
    pub fn read_all(
        mut self,
        expected: &[u32],
        bases: &mut Reader,
        input: &mut Reader,
    ) -> Result<(Lists, Vec<u32>), Corrupt> {
        let mut lists = Lists::with_capacity(expected.len(), 4 * expected.len());
        let (mut list, mut replaced) = (Vec::new(), Vec::new());
        for (id, &expected) in expected.iter().enumerate() {
            let base = match bases.varint()? {
                0 => expected,
                1 => NONE,
                code => (id as u64).checked_sub(code - 1).map(|base| base as u32).ok_or(Corrupt("base"))?,
            };
            let base = match base {
                NONE => &[],
                _ if base as usize >= id => return Err(Corrupt("base")),
                _ => lists.get(base),
            };
            list.clear();
            let rest = self.read(base, input, &mut list, &mut replaced)?;
            list.extend(&base[base.len() - rest..]);
            lists.push(list.iter().copied());
        }
        Ok((lists, replaced))
    }
}

fn slice(base: &[u32], at: usize, count: usize) -> Result<&[u32], Corrupt> {
    at.checked_add(count).and_then(|end| base.get(at..end)).ok_or(Corrupt("beyond the base"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_increasing_sequence() {
        let find = |p: &[usize]| -> Vec<usize> {
            longest_increasing(p.iter().copied().enumerate().collect()).iter().map(|x| x.1).collect()
        };
        assert_eq!(find(&[]), []);
        assert_eq!(find(&[1, 2, 5]), [1, 2, 5]);
        assert_eq!(find(&[7, 0, 1, 9, 2, 3, 8]), [0, 1, 2, 3, 8]);
        assert_eq!(find(&[3, 2, 1]).len(), 1);
    }

    #[test]
    fn typical_edits_take_few_bytes() {
        let mut writer = Writer::new(200);
        let (mut out, mut replaced) = (Vec::new(), Vec::new());
        let first: Vec<u32> = (0..100).collect();
        writer.write(&[], &first, &mut out, &mut replaced);
        assert_eq!(replaced, [NONE; 100]);
        assert_eq!(out.len(), 3, "NEW 100, COPY 0");

        // One item replaced by two.
        let mut second = first.clone();
        second.splice(40..41, [100, 101]);
        (out, replaced) = (Vec::new(), Vec::new());
        writer.write(&first, &second, &mut out, &mut replaced);
        assert_eq!(replaced, [40, NONE]);
        assert_eq!(out.len(), 5, "COPY 40 takes two bytes, then SKIP 1, NEW 2, COPY 0");

        let mut reader = ListReader::new(200);
        reader.ids.next = 100;
        let (mut list, mut again) = (Vec::new(), Vec::new());
        let rest = reader.read(&first, &mut Reader::new(&out), &mut list, &mut again).unwrap();
        list.extend(&first[first.len() - rest..]);
        assert_eq!((list, again), (second, replaced));
    }
}
