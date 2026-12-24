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
KB. Wikipedia could be reached at the end of the session, but only with 10 requests per minute.

**Why the spike was slow, and what is different now**

| The spike | Now |
|---|---|
| Went through the whole text of each revision | Only through the paragraphs that changed |
| Stored in/out lists and tables for each token, in seven files for a page | Stores what was changed, in one file. The rest is computed when it is read |
| Fetched the texts one block after the other, and answered "come back later" | Fetches three blocks at once, analyses while the next ones are on their way, and lets the client wait |
| Had MediaWiki render the page once more for the colors, which took more than 10 s for long articles | Finds the tokens in the HTML that MediaWiki has anyway |
| Imported dumps and followed all edits | Nothing of this is necessary any more |

**Done:**

- All crates are new. `wikiwho-ingest` is gone, and `wikiwho-whocolor` was added. There are
  14,000 lines of Rust, tests and tables included, instead of 21,800.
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

- 720 answers over HTTP against the original's own Python code: no difference
  (`scripts/reference_answers.py`). 368 are about articles, the others about the same pages in the
  User namespace.
- The Dashboard's real ArticleViewer (WikiEduDashboard `f097cd2`) in Chromium, with nothing
  changed but the domain, and with the imitation of Wikipedia: a sandbox with 381 revisions that
  nobody had asked for before was colored 0.9 s after opening it, an article with 1,077 after 2.0 s.
- **The real Wikipedia:** five pages that our server had fetched from there, against the reference on
  the same histories, captured separately: 1,468 revisions, 21,902 tokens, no difference in origin,
  editor, in and out. Among them were `User:Example` and `Talk:Photosynthesis`.
- **Production's authors:** see ALGORITHM.md §1. It mostly agrees with the version of May.
- **Production's colors** in 32 articles: 398,645 of 398,768 marked words are the same (99.97 %). This
  found real errors in footnotes that no other test had shown, so more of this would be worthwhile.
- The colors against those of the original's own code, rendered by Wikimedia Commons with its old
  and its new parser (`scripts/reference_highlight.py`, `wikiwho-parity markup`): 99.98 % the same in
  the 19 articles, 99.45 % in 31 pages of Commons.
- **Real events:** of 50 pages, a server that began one to two hours back in the two streams forgot
  exactly the 48 that had been deleted, or had got hidden revisions. For all 5,393 events of eight
  hours, `watch.rs` agreed with an independent count about which pages to forget.
- **Production's speed,** for comparison: 13 articles took between 0.5 and 23.5 s, the median was 10.8 s.
  For 19 others it had no answer at first.
- Two live pages of Commons through our server: `Commons talk:Licensing` (497 revisions, 0.95 s) and
  `Help talk:SVG`. For most others Commons said "too many requests" (429) until the script ran out
  of time. The address of this environment is shared with others.

- **Many users:** 200 simulated people opened three pages each, one after the other, and asked again
  like the Dashboard does. The store was empty, and there were 38 different pages (the 19 articles, and
  the same as sandboxes), with the imitation of Wikipedia. No errors, nobody had to ask again, median
  1.1 s, 95 % within 6.2 s, longest 8.5 s, 276 MB of memory. With 50 people: 0.6, 4.7 and 6.5 s, 123 MB.

**Not checked:** running on Wikimedia Cloud, real users, and pages with thousands of revisions from the
real Wikipedia. Requests without contact details are limited to 10 per minute (DEPLOY.md), so these
would have taken hours from here.

**Found in the Dashboard:** `useAuthorshipHighlighting.js` looks for
`token-editor-${user.userid}` without the quote after it. So for a student with the id 123, the
text of the user 1230 is shown as theirs, too, in a wrong color or in none. This is
[WikiEduDashboard#7408](https://github.com/WikiEducationFoundation/WikiEduDashboard/issues/7408).

**New decisions queued:** eight, all non-blocking, see `decisions-needed.md` (2026-12-24). The
most important one that is still open is which version of WikiWho we should agree with.

**Decided by Sage on the same day:** whoever empties a page that is not an article is not taken for a
vandal any more. The server sets `NewRevision::may_delete` for all revisions of such pages, which the
algorithm already had for minor edits with a summary. Nothing changes for articles: 4,189 / 4,189
revisions and 160,554 / 160,554 tokens, before and after. The real `Wikipedia:Sandbox`, which was
"detected as vandalism" before, is answered now, and in the Dashboard's viewer a new draft of two
sentences in an emptied sandbox has colors. An extreme sandbox, 300 KB that were deleted and restored
250 times, takes 3 s and 1 GB of memory, because each token then has 500 entries in `in` and `out`.

**The old server is still up:** <https://wikiwho-rs.wmcloud.org> runs the version of May. That one
loads the whole history of a page into memory, however long it is, so do not ask it for pages like
`Wikipedia:Sandbox`. A test request on this day did that. The job ends when the service is restarted.
The server's clone of this repository has only `main`, so `--ref` with a branch failed there.
`redeploy.sh` now gets the rest, and the steps in DEPLOY.md were tried on an imitation of the server.

**Also decided by Sage on that day:** the Dashboard can ask for what was written since a course began
(`since`, API.md §10). The algorithm is the same, it just starts later.

- Against the original's own code, which was only given this part of each history: 2,132 more answers
  for 19 articles and the same pages as sandboxes, with three times in `since`, no difference
  (`scripts/reference_answers.py`, 2,852 in all).
- Compared with the whole history, for 266 simulated courses in the 19 articles: of 1,379,168 tokens,
  1,436 old ones are credited to whoever restored them, and 705 new ones to somebody else. With only
  one older revision instead of 20, it is 3,422 and 843, with 50 it is 1,017 and 647.
- First request, with 100 ms for each one to Wikipedia: Splatoon 3 0.32 s instead of 1.47 s, Through
  the Looking-Glass 0.26 s instead of 1.35 s (120 days, 22 and 13 revisions). An artificial article
  with 27,400 revisions of 14 KB: 0.9 s and 11 MB of memory for a course that began two weeks before,
  with 62 revisions, and 83 s if all of them are needed. The imitation of Wikipedia is slow with that.
- The Dashboard needs [WikiEduDashboard#7410](https://github.com/WikiEducationFoundation/WikiEduDashboard/pull/7410)
  for this, which is open as a draft. It was tried in the real app, with production (0 pixels differ) and
  with this server: "The Tell-Tale Brain" in a course from December 2011 has 347 highlighted tokens
  instead of 426, and a long quote from October is not highlighted any more. Wikipedia's answers were
  stubbed, because it said "too many requests" (429) to this environment.
  If somebody only wrote something before the course, the legend says that no text is attributed to them.
- `since` takes times with an offset (`2026-08-20T11:30:00+02:00`), too. The Dashboard has the start like
  that while somebody changes it in the date field, and got a 404 for it.
- Production ignores the parameter: one article, the same answer with and without it.

**Next session likely starts with:** trying it on Wikimedia Cloud (DEPLOY.md), and comparing a few
hundred pages with production from there (`scripts/compare_servers.py`).
