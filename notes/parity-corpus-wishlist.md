# Parity corpus wishlist

Real pages whose complete histories are worth comparing with the reference. They
complement the random histories and the 19 articles of the reference's own tests
(ALGORITHM.md §9), because real people do things that nobody thinks of.

This file is the work queue for a **parallel agent** running on its own, independent of
the main development thread.

> **Changed on 2026-12-24.** The scripts, the format of the captured histories and the
> algorithm are different from those of May. So everything below, including what is
> marked as `validated`, was checked with **another version** and is waiting to be done
> again.

## How to claim and process an item

1. Pick the topmost row that nobody has claimed. The list is in rough order of priority.
2. Change its `status` to `claimed-<short-agent-tag>` and commit that.
3. Capture, analyse, compare (see below).
4. Change the `status` to `validated 9f640ce`, with the commit of the reference that was
   used, or to `divergence`, and commit.

If there is a difference, **do not** mark the entry as validated. Add an entry to
`notes/decisions-needed.md` with the page, the version of the reference, and what
`wikiwho-parity real` says. The main thread will pick that up.

## Playbook

Once, get the reference and build the server's tools:

```bash
git clone https://github.com/wikimedia/WikiWho ../WikiWho
(cd ../WikiWho && git checkout 9f640ce && pip install setuptools && python3 setup.py build_ext --inplace)
cargo build --release
```

Then for each page, here fr/Paris:

```bash
mkdir -p parity-fixtures/fr
# The history as MediaWiki returns it. Say who you are.
scripts/capture_history.py --api https://fr.wikipedia.org/w/api.php --user-agent "NAME (CONTACT)" \
    Paris parity-fixtures/fr/Paris.jsonl
# What Python makes of it. Takes some milliseconds per revision.
python3 scripts/reference_dump.py --wikiwho ../WikiWho parity-fixtures/fr/expected parity-fixtures/fr/Paris.jsonl
# Is it the same?
target/release/wikiwho-parity real parity-fixtures/fr/expected parity-fixtures/fr/Paris.jsonl
```

To compare with production, use `scripts/compare_servers.py`. Differences are to be
expected there, because production keeps what older versions of the algorithm found.

### Captures from May

If there are still files `parity-fixtures/<lang>/<page_id>/<rev_id>/history.jsonl` from the
spike, there is no need to fetch those histories again. This makes them readable:

```bash
python3 - parity-fixtures/en/2731583/1354738283/history.jsonl parity-fixtures/en/Adolf_Hitler.jsonl <<'END'
import json, sys
with open(sys.argv[1], encoding='utf-8') as old, open(sys.argv[2], 'w', encoding='utf-8') as new:
    for line in old:
        r = json.loads(line)
        out = {'revid': r['rev_id'], 'timestamp': r['timestamp'], 'minor': r['minor']}
        out['slots'] = {'main': {'texthidden': True} if r['text_hidden'] else {'content': r['text']}}
        out |= {'commenthidden': True} if r['comment'] is None else {'comment': r['comment']}
        out |= {'userhidden': True} if r['user_name'] is None else {'user': r['user_name'], 'userid': r['user_id']}
        new.write(json.dumps(out, ensure_ascii=False) + '\n')
END
```

## Coordination notes

- `parity-fixtures/` is gitignored. Only this file gets committed.
- The parallel agent should avoid touching any code under `crates/`. The legitimate edits
  are: this file, `notes/decisions-needed.md`, and (rarely) `scripts/*.py`.
- Be polite: only **one capture for each `{lang}.wikipedia.org`** at a time. Different
  languages can be captured at the same time.
- In May, a page with 20,000 revisions took about 10 minutes, and one with 60,000 took 15
  to 30.

## Queue

Status values: `pending`, `claimed-<tag>`, `validated`, `divergence`,
`failed-<reason>`. The `blocked-on-<thing>` status means "don't pick
this row up until the named blocker clears."

| lang | page_id | rev_id | title | est. revs | rationale | max_revs hint | status |
|---|---|---|---|---|---|---|---|
| en | 62750956 | 1355596341 | COVID-19_pandemic | 26 921 | tests CJK-tokenizer historical-state — vs python 100% (closes the documented divergence from `notes/2026-05-22-first-parity-ratchet.md`); vs prod-cache diverges (5.50% str, Δ+43 length — historical-state drift, see notes/decisions-needed.md 2026-05-23) | (already captured) | divergence — python 100%, prod-cache historical-drift |
| en | 736 | 1355112534 | Albert_Einstein | ~13 k | biography; well-known size class | 30000 | blocked-on-running-en-capture (main thread is capturing this now; check `pgrep` before claiming, validate via steps 2-3 once file exists) |
| en | 74998519 | 1355554720 | Gaza_war | unknown | current-event article, heavy vandalism + revert pairs | 30000 | blocked-on-running-en-capture |
| fr | 681159 | 236388385 | Paris | unknown | fr.wikipedia anchor, non-English mainstream | 30000 | blocked-on-running-en-capture (the running capture process picks this up next; once it's done OR you confirm via pgrep that no fr capture is active, this is safe) |
| ja | 4821051 | 109654789 | 日本 | 801 | Japanese-script anchor (page_id corrected from 71 via title lookup); vs python 100%, vs prod-cache diverges heavily (76761 vs 42938 tokens — prod cache appears to be from a much older state of the article) | 100000 | divergence — python 100%, prod-cache historical-drift |
| ru | 71 | 152499807 | Москва | 7508 | Russian/Cyrillic anchor; vs python 100%; vs prod-cache not run this session | 100000 | claimed-parity-bot — python 100%, prod-cache pending |
| es | 972 | 173589609 | España | 10438 | Spanish anchor (page_id corrected from 6347 via title lookup); python_replay running but parity-check not yet executed this session | 100000 | claimed-parity-bot — replay generated, parity pending |
| pt | 404 | 72290662 | Brasil | 10414 | Portuguese anchor (page_id corrected from 1631 via title lookup) | 100000 | validated |
| he | 325 | 43259166 | ירושלים | 7183 | Hebrew/RTL script (page_id corrected from 2 via title lookup); vs python 100%; vs prod-cache not run this session | 100000 | claimed-parity-bot — python 100%, prod-cache pending |
| hi | 59 | 6550353 | भारत | 1928 | Hindi/Devanagari script (page_id corrected from 7 — that ID was missing on hi.wp) | 100000 | validated |
| en | 534366 | 1354984261 | Barack_Obama | ~60 k | biggest mainstream biography; the canonical "Obama-class" baseline; tests >30 k cap | 100000 | claimed-parity-bot |
| en | 1095706 | 1354664189 | Jesus | ~50 k | contentious religious topic, heavy vandalism + revert pairs | 100000 | blocked-on-running-en-capture |
| en | 5043734 | 1355374251 | Wikipedia (the article) | ~40 k | meta-article; self-referential edit patterns | 100000 | blocked-on-running-en-capture |
| en | 6097297 | (latest) | List_of_legendary_creatures_(M) | unknown (huge?) | list-page style; large lifetime-token count | 100000 | blocked-on-running-en-capture |
| en | 5042916 | (latest) | Climate_change | unknown | high-traffic, heavily-edited, contentious science topic | 100000 | blocked-on-running-en-capture |
| en | 19283 | (latest) | Microsoft | unknown | corporate/biography crossover, many editors | 30000 | blocked-on-running-en-capture |

The numbers in the column `rev_id` are the revisions that were compared in May. To get the
history up to there, use `--until REV_ID`.

## Compared in May

These had no differences to the Python code of that time.

| lang | page_id | rev_id | title | revs | status |
|---|---|---|---|---|---|
| en | 24544 | 1354638187 | Photosynthesis | 5495 | validated |
| en | 22989 | 1354657462 | Paris | 20453 | validated |
| en | 2731583 | 1354738283 | Adolf_Hitler | 28417 | validated |
| en | 46827 | 1355508503 | Jesse_Owens | 6461 | validated |
| en | 79023819 | 1277418181 | Israel–Hamas war | 2 | validated |
| de | 2552494 | 267155005 | Berlin | 10 000 (cap-hit but reached target) | validated |
| ar | 4287 | 74668889 | القاهرة | 2987 | validated |
| simple | 27263 | 10855732 | Wikipedia | 3783 | validated |
| zh | 1686258 | 64806634 | 中国 | 7 | validated |
