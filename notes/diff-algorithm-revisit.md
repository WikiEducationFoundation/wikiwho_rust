# Diff algorithm: Differ vs Myers — revisit later?

> **Obsolete since 2026-12-24.** The reference itself replaced Differ in June 2026, and we follow
> it (ALGORITHM.md §1). Neither Differ nor Myers is in the code any more. Kept for the record.

**Status:** non-blocking. The current cascade uses the Differ port
(`differ.rs`) — Ratcliff/Obershelp pattern matching, byte-for-byte
faithful to Python's `difflib.Differ().compare(text_prev, text_curr)`.
The Myers implementation in `diff.rs` is kept compiled (no longer
called from the cascade) so the comparison is cheap to re-enable.

This note exists because the *parity-with-Python* decision and the
*best-for-the-user* decision are not necessarily the same answer, and
we don't yet have the data to evaluate the second.

---

## Why we chose Differ

The initial goal of the rewrite is parity with the Python reference
implementation. Three of four downstream consumers (Wiki Education
Dashboard's ArticleViewer, XTools Authorship/Blame, WhoWroteThat
gadget) render attribution **per token** — they color tokens by editor
or show "this word added in rev X" UI. At ~86% per-token `o_rev_id`
parity (Myers vs the production cache), ~14% of words would appear
under the wrong author. After switching to Differ we hit 100%
all-fields on every captured-history fixture (en/24544 Photosynthesis,
en/79023819 Israel-Hamas war, simple/27263 Wikipedia, zh/1686258 中国).

Trip-wire: the parity ratchet currently bakes Python-Differ output as
ground truth (`scripts/python_replay.py`). Any regression below 100%
on captured fixtures is a bug in our port, not an algorithmic gap.

## What's NOT settled

The unanswered question is whether Ratcliff/Obershelp produces
attribution that a human reviewer would judge as **more correct** than
Myers (true LCS), or vice versa.

Both algorithms have plausible arguments:

- **Myers (LCS-optimal):** maximizes the number of preserved tokens
  across a revision. If a token didn't change, attribute it to whoever
  introduced it. More tokens get historical-attribution lineage; fewer
  get "fresh allocation" against the editing revision.
- **Differ (Ratcliff/Obershelp greedy contiguous):** matches how
  humans edit — they replace whole phrases, they don't scatter tokens
  across unrelated contexts. LCS-optimal can produce spurious
  per-token matches across totally different sentences (e.g.,
  matching "the" or "a" between paragraphs that have no semantic
  relationship). Contiguous matching is more conservative: if the
  token isn't appearing in the same neighborhood, treat it as a
  fresh addition.

The numbers we have so far:

- Structural state (paragraphs_ht, sentences_ht, spam_ids) matches
  byte-for-byte between Rust-Myers and Python-Differ. So the question
  is purely about token-level matching.
- Myers allocates ~3-4% fewer tokens than Differ across long histories
  (simple/27263 and en/24544). Concretely: Myers identifies more
  matching tokens, producing fewer "fresh adds."
- The token-level divergence concentrates on **vandalism-and-revert
  pairs** — adversarial revisions with no clean structure for either
  algorithm to anchor on. Outside vandalism the two algorithms agree
  on most positions.

That last point is interesting because the per-fixture all-fields
parity score under Myers (~80% on Photosynthesis, ~53% on
simple/27263) was driven heavily by simple Wikipedia's vandalism rate
— a *high*-vandalism wiki. Less-adversarial article histories likely
have a much smaller gap between the two algorithms.

## How to actually evaluate "which is better"

The honest answer to "which produces better attribution" requires
human-in-the-loop judgment on specific divergences. Methodology
sketch:

1. Run both algorithms on an article history (the parity binary
   already has both code paths reachable).
2. Diff the resulting per-token attribution streams. For each token
   where the two disagree, output:
   - The token value and its position.
   - The Myers-assigned `o_rev_id` / editor + the surrounding
     sentence context in that revision.
   - The Differ-assigned `o_rev_id` / editor + the surrounding
     sentence context in that revision.
3. Sample N divergent tokens. For each, a human (Sage or a domain
   expert) judges which attribution "feels right" given the editing
   intent visible in the diffs.

Cost: dozens of judgment calls per article × multiple articles ×
multiple editors of varying styles. Probably a couple of days of
focused work for a strong signal.

Outcome possibilities:
- **Myers wins clearly →** port consumers to expect Myers output and
  ship that. The 100%-parity-with-Python target becomes obsolete.
- **Differ wins clearly →** the current state is right; remove Myers
  from `diff.rs` for clarity.
- **It's a wash / case-by-case →** the parity-with-Python tiebreaker
  was the right call. Keep Myers as a debugging tool.

## What to keep operational for the revisit

- `crates/wikiwho-attribute/src/diff.rs` — Myers diff. Compiled, not
  called.
- `crates/wikiwho-attribute/src/differ.rs` — Differ port. The active
  matcher.
- The parity infrastructure (`scripts/python_replay.py` +
  `--python-replay` flag) — currently uses Differ as ground truth.
  Could be extended with a "Myers as alternate ground truth" mode if
  the revisit happens.
- `notes/2026-05-23-python-replay.md` — captures the structural
  evidence (spam_ids byte-identical, ht sizes within 0.3%, token
  allocations differ by 3-4%) that scoped this gap.

## 2026-06-05 evidence: Differ mis-credits reformatting edits

While reviewing **PR #2 on wikimedia/WikiWho** (QZGao, branch
`optimization`) — which replaces `difflib.Differ` with bare
`SequenceMatcher.get_opcodes()` plus moved-run / wikitext-aware
heuristics — we got the first real data on the "is Differ even the
right matcher?" question above. Method: replay full histories through
base (Differ) vs PR lib copies using `scripts/python_replay.py` and
diff the per-token `o_rev_id`. (Same harness this note's parity work
uses; PR head files fetched from the fork.)

Findings on Photosynthesis (en/24544), simple/27263 Wikipedia, and
Jesse Owens (en/46827):

- Structural state (spam_ids, paragraphs_ht, sentences_ht) is
  byte-for-byte identical base-vs-PR. Divergence is **purely
  per-token attribution** — 5–19% of `o_rev_id`s change (14.5% of
  prose tokens on Photosynthesis).
- 90–98% of that divergence is on **duplicated tokens, markup
  delimiters, and template/citation internals** — the ambiguous cases
  where Ratcliff/Obershelp's tie-break was never well-defined anyway.
- On the genuine-prose slice, an **introduced-vs-inherited** test (is
  the credited rev's text present but its *parent's* not?) decides
  ~20–30% of prose divergences. Of those decisive cases the PR credits
  the true author **~94–100%** (49/50, 4/4, 48/51); **Differ is the one
  inheriting** — i.e. Differ systematically blames *maintenance edits*
  (whitespace fixes, Reflinks reference-filling, "tweaks") that
  reshaped text without authoring it. Verified by hand on "Charles
  Riley" (origin 2002, Differ blamed a 2005 "tweaks" edit), "Adi
  Dassler" (origin 2008, Differ blamed a 2013 Reflinks edit), and
  simplewiki "growing" (origin 2015, Differ blamed a 2022 whitespace
  fix).

**Implication for this note's open question:** on moved/reformatted
text, Differ is *not* the most faithful matcher — it loses authorship
to the reformatter. Our `differ.rs` port is byte-faithful to Differ,
so **the Rust port inherits this bug**. This is the kind of "the
Python reference is also wrong" signal the trigger list below
anticipated. The PR's `SequenceMatcher` + moved-run-recovery approach
is a candidate third matcher worth studying if/when we revisit — though
it isn't flawless (it can over-reach to too-early revs via duplicate
matching, losing a few decisive cases per article). Not actioned yet:
parity-with-Python is still the current target, and changing the
matcher would break the 100%-vs-Python ratchet. Logged here as
evidence, not a decision. Full write-up + reproduction steps in the
`wikiwho_api` project memory (`differ-reformatting-attribution-bug`,
`parity-experiment-harness`).

## Trigger for a revisit

- Some consumer (Dashboard, XTools, etc.) reports that attributions
  are "wrong" in a way that the Python reference is also wrong about.
  That would be evidence that humans don't actually prefer the
  Ratcliff/Obershelp matching either.
- A research project explicitly cares about which algorithm is more
  faithful to actual editor intent (e.g., a study of student
  contributions to Wikipedia).
- Performance: if Differ ends up materially slower than Myers on
  Obama-class articles during the storage-and-server work, we have a
  forcing function to look at how often Myers would be "close enough"
  and switch on the fast path.

Until then, parity-with-Python wins — this note is the marker that
the question isn't fully closed.
