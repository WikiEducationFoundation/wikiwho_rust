# 2026-12-24 — A new implementation, faster and smaller, for all namespaces

**Goal:** Sage asked for "a much faster and more space[-efficient] implementation" that the
Dashboard could use for Authorship Highlighting, "and enable for non-mainspace pages",
because the spike was not much faster than the original.

**Parity** with the reference as it is today (`9f640ce`):

| | Spike | Now |
|---|---:|---:|
| Revisions of the 19 real articles | not measured | 4,189 / 4,189 |
| All tokens they ever had | not measured | 160,554 / 160,554 |
| Tokens of their latest revisions | 87.9 % of 98,512 | 100 % |
| Random histories | not measured | 592,286 / 592,286 revisions |
| ms per revision, page like Obama, single-core | 8.0 | 0.11 |

The spike agreed with the reference of May 2026. The reference got a new algorithm in June,
so this is not the spike's fault. The figures for "Obama" are from an artificial page of 147
KB, because Wikipedia was not reachable from this session.

**Why the spike was slow, and what is different now**

| The spike | Now |
|---|---|
| Went through the whole text of each revision | Only through the paragraphs that changed |
| Stored in/out lists and tables for each token, in seven files for a page | Stores what was changed, in one file. The rest is computed when it is read |
| Fetched the texts one block after the other, and answered "come back later" | Fetches four blocks at once, analyses while the next ones are on their way, and lets the client wait |
| Had MediaWiki render the page once more for the colors, which took more than 10 s for long articles | Finds the tokens in the HTML that MediaWiki has anyway |
| Imported dumps and followed all edits | Nothing of this is necessary any more |

**Done:**

- All crates are new. `wikiwho-ingest` is gone, and `wikiwho-whocolor` was added. There are
  13,600 lines of Rust, tests and tables included, instead of 21,800.
- The server learns of revisions that are hidden and pages that are deleted (`watch.rs`),
  and forgets those pages. The spike did not do that.
- All documents describe what is there now. What Sage had resolved is still in PLAN.md.
- New: `scripts/reference_{dump,fuzz,shrink,highlight,answers}.py` compare with the original's
  code, `scripts/compare_servers.py` compares two servers, `scripts/capture_history.py` is
  much shorter.
- Removed, because what they were for is gone: `bench_articleviewer.py`,
  `cache_wikitext.py`, `capture_fixtures.py`, `icaro_*.py`, `inspect_*.py`,
  `python_replay.py`, `verify_differ.py`, `verify_tokenizer.py`. They are still in git (900aee4).

**How it was measured**

All on the same machine with 4 cores, best of three runs, one core each.

- *Original:* `scripts/reference_dump.py` with the reference and its C helper, on Python 3.13.
  This is only the analysis, not the service around it. Its size on disk is that of a gzipped
  pickle, which is what production writes.
- *Spike:* built from 900aee4 in release mode. A small program called its analysis and its
  storage for the same histories.
- *Now:* `wikiwho-parity real`.
- *Articles:* the 19 real histories in `tests/fixtures` of the reference.
- *Page like Obama:* paragraphs of these articles, put together until there were 147 KB. Then
  random edits, moves, vandalism and reverts.
- *Answers:* `wikiwho-parity wiki` stood in for Wikipedia, with a delay of 100 ms. The client
  asked until it had an answer, waiting 100 ms in between.

| Page | Revisions | Original, ms | Spike, ms | Now, ms | Original, bytes | Spike, bytes | Now, bytes |
|---|---:|---:|---:|---:|---:|---:|---:|
| Through the Looking-Glass | 1,303 | 2,832 | 1,710 | 86 | 622,526 | 530,643 | 75,803 |
| Splatoon 3 | 1,077 | 4,484 | 2,947 | 156 | 739,785 | 544,838 | 76,527 |
| 2026 Canvas security incident | 381 | 536 | 361 | 20 | 181,951 | 139,683 | 21,089 |
| Yeah Yeah Yeahs (EP) | 359 | 1,062 | 582 | 64 | 279,827 | 212,138 | 28,807 |
| Japan Cup | 201 | 413 | 248 | 15 | 172,138 | 151,417 | 18,672 |
| Adam Himebauch | 146 | 208 | 129 | 13 | 126,894 | 91,701 | 16,164 |
| 13 smaller ones | 722 | 1,101 | 867 | 65 | 844,309 | 638,489 | 103,893 |
| **All 19** | **4,189** | **10,636** | **6,844** | **418** | **2,967,430** | **2,308,909** | **340,955** |

**Checked besides parity**

- 368 answers over HTTP against the original's own Python code: no difference
  (`scripts/reference_answers.py`).
- The Dashboard's real ArticleViewer (WikiEduDashboard `f097cd2`) in Chromium, with nothing
  changed but the domain: a sandbox with 381 revisions that nobody had asked for before was
  colored 0.9 s after opening it.
- The colors against those of the original's own code, rendered by Wikimedia Commons with its old
  and its new parser (`scripts/reference_highlight.py`, `wikiwho-parity markup`): 99.98 % the same in
  the 19 articles, 99.4 % in 31 pages of Commons.
- Two live pages of Commons through our server: `Commons talk:Licensing` (497 revisions, 0.95 s) and
  `Help talk:SVG`. For most others Commons said "too many requests" (429) until the script ran out
  of time. The address of this environment is shared with others.

**Not checked:** the real Wikipedia, production, and the real stream of events. None of them
could be reached.

**Found in the Dashboard:** `useAuthorshipHighlighting.js` looks for
`token-editor-${user.userid}` without the quote after it. So for a student with the id 123, the
text of the user 1230 is colored, too.

**New decisions queued:** seven, all non-blocking, see `decisions-needed.md` (2026-12-24). The
most important one is which version of WikiWho we should agree with.

**Next session likely starts with:** trying it on Wikimedia Cloud (DEPLOY.md), and comparing with
production (`scripts/compare_servers.py`).
