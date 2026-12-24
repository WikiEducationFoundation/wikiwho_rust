//! Footnotes: written in the middle of the text, but shown in a list.

use std::collections::HashMap;

use crate::html::{self, Html};
use crate::words::is_word;
use crate::{Span, matches, source};

/// Words in more notes than this do not tell which one is meant,
const FREQUENT: usize = 12;
/// and neither do those in several ones, unless together they have this score.
const CERTAIN: f32 = 0.5;
/// Scores that differ by less than this are the same.
const SLIGHT: f32 = 1e-3;
/// Do not look further than this for something that is missing.
const NEAR: usize = 1000;

/// Which of the shown notes is which of the written ones?
pub fn pairs<'a>(
    shown: &'a [html::Note],
    written: &'a [source::Note],
) -> Vec<(&'a html::Note, &'a source::Note)> {
    let mut order: Vec<&html::Note> = shown.iter().collect();
    order.sort_by_key(|note| note.number);
    let mut free = vec![true; written.len()];
    let mut found: Vec<Option<usize>> = vec![None; order.len()];

    // Only names are certain.
    let mut names: HashMap<&str, usize> = HashMap::new();
    for (i, note) in written.iter().enumerate().rev().filter(|(_, note)| !note.name.is_empty()) {
        names.insert(&note.name, i);
    }
    for (note, found) in order.iter().zip(&mut found) {
        if let Some(&i) = names.get(note.name.as_str()).filter(|&&i| free[i]) {
            (*found, free[i]) = (Some(i), false);
        }
    }

    // Then come those that have most in common, the rare words counting most.
    // Templates add the same words to many notes, like "from the original".
    let mut places: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, note) in written.iter().enumerate().filter(|&(i, _)| free[i]) {
        for word in note.words.iter().filter(|word| is_word(word.hash)) {
            let places = places.entry(word.hash).or_default();
            if places.last() != Some(&i) {
                places.push(i);
            }
        }
    }
    let mut left: Vec<(usize, Vec<u64>)> = Vec::new();
    let mut frequency: HashMap<u64, usize> = HashMap::new();
    for (at, note) in order.iter().enumerate().filter(|&(at, _)| found[at].is_none()) {
        let mut words: Vec<u64> =
            note.words.iter().map(|word| word.hash).filter(|&word| is_word(word)).collect();
        words.sort_unstable();
        words.dedup();
        for &word in &words {
            *frequency.entry(word).or_default() += 1;
        }
        left.push((at, words));
    }
    let mut candidates: Vec<(f32, usize, usize)> = Vec::new();
    let mut scores: HashMap<usize, f32> = HashMap::new();
    for (at, words) in left {
        for word in words {
            let Some(places) = places.get(&word) else { continue };
            let count = places.len().max(frequency[&word]);
            if count <= FREQUENT {
                for &i in places {
                    *scores.entry(i).or_default() += 1.0 / count as f32;
                }
            }
        }
        candidates.extend(scores.drain().filter(|c| c.1 >= CERTAIN).map(|(i, score)| (score, at, i)));
    }
    candidates.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let mut shown_as: Vec<Option<usize>> = vec![None; written.len()];
    for &(_, at, i) in &candidates {
        if found[at].is_none() && free[i] {
            (found[at], shown_as[i], free[i]) = (Some(i), Some(at), false);
        }
    }
    // Would it be better the other way round? If several notes are the same, the
    // order decides.
    let scores: HashMap<(usize, usize), f32> =
        candidates.iter().map(|&(score, at, i)| ((at, i), score)).collect();
    let score = |at, i| scores.get(&(at, i)).copied().unwrap_or(f32::NEG_INFINITY);
    for _ in 0..4 {
        let mut is_changed = false;
        for &(there, at, j) in &candidates {
            let (Some(i), Some(other)) = (found[at], shown_as[j]) else { continue };
            let gain = there + score(other, i) - score(at, i) - score(other, j);
            let is_crossed = (at < other) != (i < j);
            if i != j && (gain > SLIGHT || is_crossed && gain > -SLIGHT) {
                (found[at], found[other]) = (Some(j), Some(i));
                (shown_as[i], shown_as[j]) = (Some(other), Some(at));
                is_changed = true;
            }
        }
        if !is_changed {
            break;
        }
    }

    // What is left between two known ones must be the same.
    let mut before = (0, 0);
    for at in 0..=order.len() {
        let next = match found.get(at) {
            Some(None) => continue,
            Some(&Some(i)) => (at, i),
            None => (at, written.len()),
        };
        let (left, others) = (before.0..next.0, before.1..next.1.max(before.1));
        if !left.is_empty() && others.len() <= left.len() + NEAR {
            let others: Vec<usize> = others.filter(|&i| free[i] && !written[i].words.is_empty()).collect();
            if left.len() == others.len() {
                for (at, i) in left.zip(others) {
                    (found[at], free[i]) = (Some(i), false);
                }
            }
        }
        before = (next.0 + 1, next.1 + 1);
    }
    order.into_iter().zip(found).filter_map(|(note, i)| Some((note, &written[i?]))).collect()
}

/// A piece of a note, where it is and where it comes from.
#[derive(Debug, Clone, Copy)]
struct Piece {
    start: usize,
    end: usize,
    origin: Origin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// Something in the template that begins with this token.
    Template(u32),
    /// The text around templates.
    Text,
    Unknown,
}

/// Find out what in a note comes from where. A template gets a single span, no
/// matter what it makes of its parameters.
pub fn mark(html: &str, page: &Html, shown: &html::Note, written: &source::Note, spans: &mut Vec<Span>) {
    if let Some(token) = written.single {
        let body = &html[shown.body.clone()];
        let start = shown.body.start + body.len() - body.trim_start().len();
        let end = shown.body.start + body.trim_end().len();
        if start < end {
            spans.push((start as u32, end as u32, token));
        }
        return;
    }
    let found = matches(&shown.words, &written.words);
    if written.words.iter().all(|word| word.template.is_none()) {
        return crate::mark(page, &shown.words, &written.words, &found, spans);
    }
    let origin = |index: Option<u32>| match index.map(|i| written.words[i as usize].template) {
        Some(Some(token)) => Origin::Template(token),
        Some(None) => Origin::Text,
        None => Origin::Unknown,
    };
    // Split the note into elements and words of text. After each piece, how many
    // of the written words have we seen?
    let mut pieces: Vec<Piece> = Vec::new();
    let mut seen: Vec<usize> = Vec::new();
    let mut at = 0;
    for node in &shown.nodes {
        let count = shown.words[at..].iter().take_while(|word| (word.start as usize) < node.end).count();
        let range = at..at + count;
        at += count;
        let mut add = |start: usize, end: usize, found: &[Option<u32>]| {
            let origins = found.iter().map(|&index| origin(index));
            let known = origins.clone().find(|origin| matches!(origin, Origin::Template(_)));
            let known = known.or_else(|| origins.clone().find(|&origin| origin == Origin::Text));
            let here = known.unwrap_or(Origin::Unknown);
            let mut same = found.iter().rev().flatten().filter(|&&index| origin(Some(index)) == here);
            let last = same.next().map(|&i| i as usize + 1);
            pieces.push(Piece { start, end, origin: here });
            seen.push(last.or(seen.last().copied()).unwrap_or(0));
        };
        if html[node.clone()].starts_with('<') {
            add(node.start, node.end, &found[range]);
        } else {
            for i in range {
                let word = &shown.words[i];
                add(word.lead as usize, word.end as usize, &found[i..=i]);
            }
        }
    }
    // Something unknown was probably made by a template, most likely by one that
    // was written there and has not shown up, or else by the one next to it.
    let mut at = 0;
    while at < pieces.len() {
        if at > 0 && pieces[at].origin == Origin::Unknown && pieces[at].start == pieces[at - 1].end {
            // Punctuation at the end of what a template made.
            let first = html[pieces[at].start..].chars().next();
            if let (Origin::Template(_), Some('.' | ',' | ';' | ')')) = (pieces[at - 1].origin, first) {
                pieces[at].origin = pieces[at - 1].origin;
            }
        }
        let length = pieces[at..].iter().take_while(|piece| piece.origin == Origin::Unknown).count();
        if length == 0 {
            at += 1;
            continue;
        }
        let before = at.checked_sub(1).map(|i| pieces[i].origin);
        let after = pieces.get(at + length).map(|piece| piece.origin);
        let from = at.checked_sub(1).map_or(0, |i| seen[i]);
        let next = &written.words[from..written.words.len().min(from + NEAR)];
        let to = next.iter().position(|word| Some(origin_of(word)) == after);
        let between = &next[..to.unwrap_or(next.len())];
        let hidden = between.iter().map(origin_of).find(|&o| o != Origin::Text && Some(o) != before);
        let neighbour = [before, after].into_iter().flatten().find(|o| matches!(o, Origin::Template(_)));
        if let Some(origin) = hidden.or(neighbour) {
            pieces[at..at + length].iter_mut().for_each(|piece| piece.origin = origin);
        }
        at += length;
    }
    for run in pieces.chunk_by(|a, b| a.origin == b.origin) {
        let (start, end) = (run[0].start, run[run.len() - 1].end);
        match run[0].origin {
            Origin::Template(token) => spans.push((start as u32, end as u32, token)),
            Origin::Text => {
                let from = shown.words.partition_point(|word| (word.lead as usize) < start);
                let to = shown.words.partition_point(|word| (word.start as usize) < end);
                crate::mark(page, &shown.words[from..to], &written.words, &found[from..to], spans);
            }
            Origin::Unknown => {}
        }
    }
}

fn origin_of(word: &source::Word) -> Origin {
    word.template.map_or(Origin::Text, Origin::Template)
}
