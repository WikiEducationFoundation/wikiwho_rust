# The WikiWho algorithm

Given the revisions of a wiki page, WikiWho finds out for every word of every
revision which revision introduced it, and when it was removed and brought back.
This document describes what the algorithm does, in which version, how
`crates/wikiwho-attribute` computes the same thing much faster, and how that is
checked.

## 1. The reference

The Python code at <https://github.com/wikimedia/WikiWho> defines what is correct.
There are other versions of it around, so the version matters:

| Merged | Commit | What it does |
|---|---|---|
| 2026-06-08 | `c3fa64d` | The original for the last time: words are matched with `difflib.Differ` |
| 2026-06-28 | `38f4117` | Another way to match words, which pays attention to markup and moved passages. Production's code used this one in December 2026 |
| 2026-08-18 | `1d1d99c` | Improvements to it |
| 2026-09-11 | `9f640ce` | More of them, the largest one being the attention to structure (§5). **This is what we implement** |

(`959af48`, the head when this was written, only changes a link in the README.)

The first Rust version, the spike of May 2026, implemented the original. In the
latest revisions of 19 articles, it finds another origin than the current reference
for 11 % of the tokens. So the two cannot be mixed: whatever was analysed with one
version has to be analysed again with the other.

**Production does not do that.** It adds new revisions to what older versions have
computed, so its answers can differ from ours, and from those of any single version. In
December 2026, we compared its answers for the 19 articles (98,428 tokens) with all of
them. For 98.7 % of the tokens it named the same origin as the version of May, for 89.7 %
the same as the one of June or as ours. The version of June and ours have the same origin
for 99 %.

When the reference changes again:

1. Make new dumps and random histories with it (§9) and see what differs.
2. Change `wikiwho-attribute` until nothing does.
3. Raise the version in `MAGIC` (`wikiwho-storage/src/codec.rs`), so that stored
   pages are analysed again when somebody asks for them.

Function names in this document are those of the reference, `WikiWho/wikiwho.py`
and `WikiWho/utils.py`.

## 2. Revisions

Revisions are analysed one after the other, oldest first (`analyse_article`).

1. A revision whose text is hidden or missing is **skipped**, as if it did not
   exist.
2. It is **rejected as vandalism** in three cases. A rejected revision leaves no
   trace: the next one is compared with the last accepted one.
   - Its exact text was rejected before.
   - It is a mass deletion: the previous accepted revision had more than 1000
     characters, this one has fewer than 1000, and at least 40 % are gone. Minor
     edits that have a summary are exempt. **We do this only for articles.** Who
     empties a sandbox or a draft usually wants to write something else there, and
     the original does not have such pages.
   - It is a copy-and-paste orgy: the tokens that are left for word matching (§5)
     repeat more than 20 times on average. The tokens
     `< > tr td [ ] " * { } | -` do not count.
3. Otherwise its text is converted to lower case, split (§6), and matched with what
   is known: first whole paragraphs, then the sentences of the remaining
   paragraphs, then the words of the remaining sentences.

Lengths are in code points. Tokens are therefore always **lower case**, in all
answers.

## 3. Paragraphs

(`analyse_paragraphs_in_revision`) Each paragraph takes the first free one with
exactly the same text (after `strip()`), looking

1. among the paragraphs of the previous revision, then
2. among all paragraphs the page ever had, in the order in which they were created.

A paragraph is *free* if none of its tokens is in use yet in this revision. Whoever
takes a paragraph takes all of its tokens. That is how a passage keeps its authors
when it is moved, or removed and restored years later.

This is why **the tables of all paragraphs and sentences have to survive for as
long as the page**. Building them from the previous revision only gives wrong
results.

## 4. Sentences

(`analyse_sentences_in_paragraphs`) The remaining paragraphs are split into
sentences. Two sentences are the same if their tokens are, whatever the white space
between them. Each takes the first free one, looking

1. in the paragraphs of the previous revision that nobody took, in order, then
2. among all sentences the page ever had.

There is one exception, a sentence that is **restored in part**. One or two tokens of
an old sentence can be in use elsewhere, if at least 24 are free. The free ones must
all have been removed by the same revision, but not by the previous one. Then the
sentence is put together again from its free tokens, and only the others are new.
From then on, the result comes first in the table for sentences like this.

## 5. Words

(`analyse_words_in_sentences`, `_match_word_sequences`) Now there are *residual*
tokens on both sides: those of the sentences that nobody took in the previous
revision, and those of the sentences that did not find an old one in this revision.
If only one side has any, they were all removed, or are all new.

Otherwise several passes propose matches between them. Ordinary tokens match if they
are equal. Markup matches **by context** (`_word_match_keys`): the pipe of a link
never matches the pipe of an infobox, and the braces of `{{cite web}}` never match
those of `{{for-multi}}`.

| Confidence | Pass |
|---:|---|
| 100 | The common start and end of both sides. If this cuts a template, link or comment in two, it ends before that |
| 95–99 | Moved passages: runs of 10, 8, 6, 4 or 3 tokens that occur only once in both revisions, extended as far as possible. The further, the more certain. Also numbers in template fields with a unique name, and what is in templates whose name was only respaced |
| 94 | Structure: paragraphs that correspond beyond doubt, because they share long passages found nowhere else, are aligned on their own. This corrects matches of phrases that occur many times on a page |
| 92 | The brackets of a link whose target was extended |
| 90 | `difflib.SequenceMatcher(autojunk=False)` between the common start and end, unless there would be more than 200,000 pairs of equal tokens |
| 20 | In what the previous pass did not match, up to 10,000 pairs at a time, or in everything if it did not run: the nearest equal token, if it is at most 50 tokens away, or 10 % of the longer side if that is more |

A ledger (`_MatchCandidateLedger`) settles who gets what: higher confidence wins,
then whoever came first. A structural match is accepted as a whole or not at all,
and all of them together only if they lead to at least three more matches, or to
just as many.

There is one correction: after a pure deletion of at least 24 tokens, words of one
or two letters among the next 64 do not count as unchanged
(`_demote_stale_suffix_edge_matches`).

Tokens of the previous revision without a match were removed. Those of the new
revision without one are new, and get the next token ids.

## 6. Splitting

(`utils.py`) Any difference here shifts all ids after it, so this has to be exact.

- **Paragraphs** end at an empty line. `<table>`, `<tr>`, `{|` and `|-` begin a new
  one, `</table>`, `</tr>` and a `|}` at the start of a line end one, except for
  `|}}`, which is the end of a template.
- **Sentences** end after `; `, `? `, `! `, `: `, a tab, a line break, and after a dot
  and a space, if there are three characters before the dot which are not spaces,
  dots or `=`. Comments, `<ref`…`/ref>` and URLs are separated from what is before
  and after them.
- **Tokens** are separated by spaces and line breaks. Each of 94 symbols is a token
  of its own, but `[[`, `]]`, `{{`, `}}`, `<!--` and `-->` stay together. Each
  Chinese or Japanese character is a token of its own, too.

The reference does this with a chain of replacements over the whole text, which has
some odd consequences. For example, `@@@@` separates sentences, and `ææææ` turns into
a pipe. They are all reproduced, see `split.rs`. "Space", "letter" and "digit" mean
what they mean to Python; the tables in `chars_tables.rs` come from Python itself.

## 7. What is known about a token

- `token_id`: its number, in order of creation, beginning with 0.
- `o_rev_id`: the revision that created it.
- `out`: the revisions that removed it.
- `in`: the revisions that brought it back.

`out` and `in` contain everything that happened to the token up to the latest
revision that was analysed, even if the answer is about an older one. The original
does this as well.

An editor is the user id as text, or `0|` and the name for those who are not logged
in, or empty if the name is hidden.

## 8. How we compute it

The reference looks at the whole page for every revision, and keeps a Python object
for every token, with two lists of revisions. `wikiwho-attribute` gives the same
result as follows:

- **Only the edited part of the text is looked at.** Everything up to the last empty
  line before the first changed character, and after the first one behind the last
  changed character, keeps its paragraphs. Two comparisons of bytes find out where
  that is. In rare cases an edit has an influence on paragraphs that did not change
  (because it uses a copy that was there before, for example). This is noticed, and
  then the rest is looked at after all (`Analyzer::match_paragraphs`).
- **Everything has a number**: strings, tokens, sentences, paragraphs. Comparing them
  is comparing integers.
- **Nothing is computed that follows from something else.** A page is a list of
  paragraphs for each revision, stored as a change to the previous one, a list of
  sentences for each paragraph and a list of tokens for each sentence. The revision
  that created a token follows from its number. `in` and `out` are found by going
  through the changes once, when somebody asks ([`history.rs`](crates/wikiwho-attribute/src/history.rs)).
- The matcher does the same as the reference's, but finds the longest common blocks,
  the nearest neighbours and the unique passages without comparing everything with
  everything. Text that was made to be slow is not: 2 MB of it take less than a
  second per revision in the worst cases that we tried (`tests/hostile.rs`).

So a revision costs about as much as the size of the edit, plus the time to compare
the two texts: 0.1 ms on average, no matter whether it is the first or the 30,000th.

`Page` holds the result, and is what gets stored ([STORAGE.md](STORAGE.md)). The
`Analyzer` adds the tables that are needed to append revisions. It can be made from
a `Page` at any time, within milliseconds, and gives the same results as if it had
never been away.

## 9. Checking

`wikiwho-parity` compares everything there is to compare: which revisions are
rejected, the ids of all tokens of every revision, and origin, `in`, `out` and text
of every token that ever existed. To make sure that stored pages can be continued,
it does so once more while writing the page and reading it back every few revisions.

```sh
# The reference, with its C helper, in a place of its own
git clone https://github.com/wikimedia/WikiWho ../wikiwho
(cd ../wikiwho && git checkout 9f640ce && pip install setuptools && python3 setup.py build_ext --inplace)

# Real pages: histories as MediaWiki returns them, see scripts/capture_history.py
scripts/reference_dump.py --wikiwho ../wikiwho parity/ histories/*.jsonl
cargo run --release -p wikiwho-parity -- real parity/ histories/*.jsonl

# Random pages, with moves, copies, reverts, vandalism and broken markup
scripts/reference_fuzz.py --wikiwho ../wikiwho --seconds 60 random.jsonl
cargo run --release -p wikiwho-parity -- random random.jsonl
```

If a random page differs, `scripts/reference_shrink.py` reduces it to its essence. A
few hundred random pages are part of the tests (`crates/wikiwho-parity/tests`), so
`cargo test` notices changes without needing the reference.

| | Pages | Revisions | Differences |
|---|---:|---:|---:|
| Real articles of the reference's own tests | 19 | 4,189 | 0 |
| Random histories | 23,675 | 592,286 | 0 |
| A page of 145 KB, made of real text and random edits | 1 | 1,000 | 0 |

Comparing with **production's answers** is something else, because they depend on the
version that analysed the page, on revisions that were hidden in the meantime, and
on when that happened. Use `scripts/compare_servers.py` for that, and do not expect
everything to be equal.

## 10. What it does not do

- It works with words, not with characters: who corrects a typo is the author of the
  word.
- White space and upper case are not attributed to anybody.
- It does not understand markup. The words of a template are attributed to whoever
  wrote them on the page, but what the template adds to the rendered page is not in
  the text at all.
- Whoever reverts an edit does not become the author of anything, but whoever copies
  a passage within a page is the author of the copy.
