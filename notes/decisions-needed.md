# Decisions needed

Append-only queue of forks Sage should weigh in on. Newest at the top. Entries are removed only when superseded; resolved ones get a `> **Resolved YYYY-MM-DD:** …` line appended in place and stay in the file as a history.

Format:

```markdown
## YYYY-MM-DD — <short headline> [blocking | non-blocking]

**Context:** one or two sentences.

**Options:**
- **A.** description; pros; cons
- **B.** description; pros; cons

**Recommendation:** A, because …

> **Resolved YYYY-MM-DD:** chose A. <rationale>
```

---

## 2026-12-28 — Which consumers use the new server, and how much it keeps [resolved]

**Context:** the server was deployed as a test, and pages were kept forever. Anybody can ask it for
any page, so the disk of 20 GB could fill up.

> **Resolved 2026-12-28** (Sage): the Dashboard is going to use `wikiwho-rs.wmcloud.org`, while Who
> Wrote That and other tools stay with the original service. Pages without new revisions for 180 days
> are deleted every hour, and so are the oldest ones if all need more than 10 GB. The server may use
> 6 GB of memory. The limits are in `deployment/`.

---

## 2026-12-24 — Only the revisions since a course began [non-blocking]

**Context:** Sage's idea: the Dashboard only needs the revisions since the first one of a course, so a
request could say where to begin. Now the first request for an article reads its whole history, 50
revisions at a time, and that takes minutes for the longest ones. Since 20 August 2026, "Climate
change" had 41 of its 27,400 revisions, "Schizophrenia" 26 of 10,219, and "Photosynthesis" 8 of 5,520.

`window=N` does the same if one knows the number, so it can be measured. With 100 ms for each request
to Wikipedia, "Splatoon 3" takes 0.4 s instead of 1.6 s. In the 19 real histories of the reference's
tests, I let courses begin at 266 different revisions. For 128 of them, a part of the history could be
left out. There, 99.8 % of 1,005,024 tokens have the same author as with the whole history, or nobody
if they are older than the course. Most of the others are old text that somebody restored during the
course, and who did that is taken for its author. This is with whole blocks of 50 revisions, which
also contain a few from before the course and cost nothing extra. With only one from before, there
are 2.5 times as many old tokens with a wrong author.

**Options:**
- **A.** `since=2026-08-20`, the day when the course began. The Dashboard knows it already.
- **B.** `since=1234567`, the first revision of the course. The Dashboard has to ask Wikipedia for it
  first, with a request for each participant.
- **C.** Leave it. The largest articles have to be asked for once before a course looks at them.

**Recommendation:** **A**. The server lists the revisions back to that day, and reads their texts in
whole blocks. Like other windows, the result only stays in memory, so the Dashboard would need no
disk. What participants wrote before the course would not be highlighted any more. Other consumers
still need the whole history.

> **Resolved 2026-12-24:** chose **A** (Sage: "yes please"). See API.md §10. Instead of whole blocks, the
> server reads exactly 20 revisions from before that time, so that the answer does not depend on how many
> there are after it. "Cost nothing extra" was wrong for articles of more than 80 KB, because a block has
> at most 4 MB of text. In the same 266 courses, 99.84 % of 1,379,168 tokens have the same author as with
> the whole history, or nobody. With whole blocks it was 99.85 %. If there are more than 2000 revisions
> since then, the whole history is read, and kept on disk, as without `since`.

---

## 2026-12-24 — Which version of WikiWho to match [non-blocking]

**Context:** CLAUDE.md and ALGORITHM.md said "port of Python's `difflib.Differ`", because that is
what the reference did in May. On 2026-06-28 the reference replaced it with another way to match
words, and changed that twice more (ALGORITHM.md §1). Parity with the reference and keeping
Differ were no longer possible together. The spike's port finds another origin than the current
reference for 11 % of the tokens.

**Options:**
- **A.** Match the current reference (`9f640ce`, September 2026).
- **B.** Match the version that production's code uses, which is the one of June (`38f4117`, see
  `requirements.txt` in its [repository](https://gitlab.wikimedia.org/repos/modtools/wikiwho_api/)).
- **C.** Keep Differ. Same results as in May, but different from everything that is developed now.

**What to expect:** Production adds new revisions to what it has, so most of its pages are still
largely the work of older versions. I compared its answers for 19 articles (98,428 tokens) with all
three versions:

| Production's answers and | Same origin | Same editor |
|---|---:|---:|
| the version of May | 98.7 % | 99.3 % |
| the version of June | 89.7 % | 91.6 % |
| the version of September, which is ours | 89.7 % | 91.7 % |

So after the switch, users will see another author for about 8 % of the tokens. That is what they
would see, too, if production analysed its pages again. June and September have the same origin for
99 % of the tokens, so between A and B there is not much of a difference.

**Recommendation:** **A**, and this is what is implemented.

> **Resolved 2026-12-28:** chose **A** (Sage), knowing that about 8 % of the words get another
> editor than production shows.

---

## 2026-12-24 — A new file format [non-blocking, done]

**Context:** The goal was to take much less space. The spike's seven files per page were about as
large as production's pickles (708 against 551 bytes per revision).

**Options:**
- **A.** One file per page that contains only what changed from revision to revision (81 bytes per
  revision). Everything else is computed when the page is loaded.
- **B.** Improve the format of STORAGE.md as it was: prepared token histories, tables, a log for new
  revisions. Faster to read in theory, but the largest page we have loads in 54 ms with A.

**Recommendation:** **A**, implemented. It also replaces "Strategy B" for `paragraphs_ht` and
`sentences_ht`: they are complete after a restart, but made from the lists. Files of the spike are
not read any more, so the test server's storage has to be deleted once.

> **Resolved 2026-12-28:** chose **A** (Sage). The test server's old storage is wiped with the first deployment.

---

## 2026-12-24 — No dumps, no ingest daemon [non-blocking, done]

**Context:** PLAN.md wanted to import dumps and to follow all edits. Now a page with 1,000 revisions
is ready in about two seconds when somebody asks for it for the first time, and the new revisions of
a known page take no noticeable time.

**Options:**
- **A.** Do everything on request. One program, storage only for pages that are used, no work for
  edits that nobody looks at, all languages from the start. Drawback: the first request for a very
  large page takes minutes, and we depend on Wikipedia's API at that moment.
- **B.** Follow all edits as planned.
- **C.** A, and follow the edits of pages that we have. Saves a part of a second for each request.

**Recommendation:** **A**, implemented. Large pages can be asked for beforehand (DEPLOY.md). The
crate `wikiwho-ingest` and its service were removed; they are in the history of this repository.
Wikimedia now limits the number of requests, but "for now" not those from Wikimedia Cloud (DEPLOY.md).
If that changes, this has to be thought over again.

> **Resolved 2026-12-28:** chose **A** (Sage).

---

## 2026-12-24 — How to color a page [non-blocking]

**Context:** To have MediaWiki render wikitext with spans is slow (11 to 12 seconds for
Photosynthesis, every time) and can break templates. The alternative is to find the tokens in the
HTML that MediaWiki has anyway. The first attempt at this, in May, marked only 16 of 587 tokens in
Delon Hampton, but it used a very simple method.

**What is implemented:** both sides are aligned as a whole, and links, footnotes, images and
templates are treated according to what they look like. This was compared with what production sends,
and with the original's marks, rendered by Wikimedia Commons:

| | Marked in the same way | Missing | Wrong | Marked in addition |
|---|---:|---:|---:|---:|
| 32 real articles, by production | 398,645 (99.97 %) | 58 | 65 | 50,682 |
| 19 real articles of the reference's tests, by Commons | 41,871 (99.98 %) | 6 | 4 | 2,592 |
| 31 pages of Commons, many with complicated markup | 113,932 (99.45 %) | 97 | 531 | 60,690 |

Of the 123 words that differ from production, 94 are in two articles where it has a problem: its spans
break a gallery in "Impressionism", so that readers see file names instead of pictures, and the words
of "Tajiri, Osaka" are still split by an old version. What we mark in addition is mostly in footnotes
(34 %), in the text (31 %: formulas, foreign words and measurements that come from templates, and
colons and semicolons, which the original leaves out) and in tables (21 %). It makes no difference
whether MediaWiki uses its old parser or the new one (Parsoid).

**Options:**
- **A.** Accept that the marks are not exactly the same as the original's.
- **B.** Go back to the original's way, with the same result and the same waiting time.

**Recommendation:** **A**. The Dashboard only needs spans with the right classes, and it gets more of
them. `tokens`, `present_editors` and all other fields are identical in any case.

> **Resolved 2026-12-28:** chose **A** (Sage).

---

## 2026-12-24 — Pages that are not articles [non-blocking]

API.md §9 already said how this should work. Where it left something open, I chose:

- **Text from before the window has no editor.** If a page has more than 500 revisions, we do not
  know who wrote what was there at the start. API.md suggested to give it the first revision of the
  window as its origin. That is still so, but the editor is now empty. Otherwise the Dashboard would
  color all of the old text as written by whoever happened to make that revision.
- **`window_start_rev_id` is `null` if nothing is missing,** not only with `window=full`. So clients
  can tell whether all origins are known.
- **WhoColor has the additional fields, too.**
- **Nothing is written to disk,** as API.md said. Would you rather keep sandboxes and drafts on disk?
  It would save about half a second for each page that was not asked for recently. The files are small,
  but they would contain the drafts of users until somebody deletes them. I would leave it.

> **Resolved 2026-12-28:** as implemented (Sage): text from before the window has no editor, and nothing
> is written to disk.

---

## 2026-12-24 — Sandboxes that were emptied [non-blocking]

**Context:** WikiWho ignores a revision as vandalism if it leaves fewer than 1,000 characters of a
page that had more, and at least 40 % are gone. In a sandbox, this is often what its owner wants: the
draft has moved to an article, and the next one begins. Until that one has 1,000 characters, we say
"detected as vandalism", like for articles, and the Dashboard shows the page without colors. It
happened with the first two sandboxes that I tried, `Wikipedia:Sandbox` and `Draft:Sandbox`.

**Options:**
- **A.** Leave it. The same rules for all pages, and there is not much text to color anyway.
- **B.** Do not look for mass deletions in pages that are not articles. Text that somebody deletes and
  somebody else restores keeps its authors in any case. The original does not have these pages, so
  there is nothing to agree with.

**Recommendation:** **B**. It is a small change, but the rules for vandalism are your decision, so
**A** is what is there now.

> **Resolved 2026-12-24:** chose **B** ("sure change that rule"). Articles keep the rule. One thing
> above was not exact: a sentence that is restored as it was keeps its author, but one that is changed
> while it is restored is new. In the 19 real histories of the reference's tests, treated as if they
> were sandboxes, that makes a difference for 25 of 98,512 tokens, and all of them keep their editor.

---

## 2026-12-24 — Redirects [non-blocking]

**Context:** If a title is a redirect, the original answers for the redirect itself, which is a page
with one line of text. We answer for the page that it leads to, and say so in `article_title` and
`page_id`.

**Recommendation:** keep it. It helps with drafts that were moved to become articles: the old title
still works. If somebody needs the original's behavior, remove `redirects` in `look_up` and `render`
(`crates/wikiwho-mwclient/src/lib.rs`).

> **Resolved 2026-12-28:** keep following them (Sage).

---

## 2026-12-24 — Rate limit without exceptions [non-blocking]

**Context:** PLAN.md wanted exceptions for XTools and WhoWroteThat. nginx now allows 100 requests per
second for each client address, for everybody.

**Recommendation:** keep it simple until somebody complains. XTools' exception never worked in the
original. For WhoWroteThat, the requests come from its users' browsers, so each has an address of
their own.

> **Resolved 2026-12-28:** no exceptions (Sage).

---

## 2026-05-24 — WhoColor wikitext-injection: Icaro `{{multiple issues}}` template bleed [non-blocking]

**Context:** After landing wikitext-level span injection and the
cursor-relative `special_elem_end` fix (commit `ee221b9`), running
parity-suite against the first 20 articles of the Wiki Experts 2025
Dashboard course gave 20/20 span-count parity, but 1 article
(**en/Icaro**) still produces a `Preview warning: Page using
Template:Multiple_issues with unknown parameter "<templatestyles>
...<table class=\"box-More_ci..."`. Our wikitext-injection parser
emits a `<span class="editor-token ...">}}</span>` around the
**outer** `}}` of `{{multiple issues|...}}` (token-31 in the
captured token list), placing span markup inside what MW thinks
is the template's parameter list.

**Investigation so far:**

- Synthetic test case
  `whocolor_wikitext::icaro_regression::multiple_issues_with_
  newline_nested_templates` PASSES — the bug doesn't reproduce
  with hand-written tokens for an analogous structure.
- `tests/icaro_repro.rs` (marked `#[ignore]`) with the real Icaro
  wikitext + the actual algorithm token list reproduces the bug.
- Tracing shows the multiple-issues recursion enters at cursor=54
  with `special_elem_end = (111, 113)` (the inner
  `{{more citations needed}}`'s `}}`), but then **never recurses
  into `{{more citations needed}}`**. The next ENTER in the trace
  is for a `=` heading recursion at cursor=100, inside the inner
  template. Multiple-issues exits at cursor=113 (the inner `}}`)
  thinking that was its own end, and the OUTER frame
  (add_spans=true) then processes the outer `}}` (token-31) as a
  normal token, wrapping it in a span.
- Open question: why does `find_next_special_markup` (or the
  `nse.start < token_end` check) fail to trigger recursion into
  `{{more citations needed}}` at cursor=72? My armchair trace says
  it should — `{{` at 72, token-12's end at 74, see.start=111, so
  the recurse-into-nested-markup branch should fire. But the
  trace shows we never enter that recursion. Probably an
  interaction with the General-HTML-Tag regex (which matches
  `<b`, `<i`, `<p`, etc. — could it match somewhere unexpected
  in the wikitext before position 72?) or with token-12's actual
  byte position being different from what I assumed.

**Options:**
- **A. Continue the trace investigation.** Next session: enable
  the trace I left disabled, dump every iteration's
  `(token_index, cursor, token_end, next_special, special_elem_end)`
  between cursor=54 and cursor=113. The trace will pinpoint why
  the recursion check fails.
- **B. Port the Python WikiMarkupParser more literally.** Our
  current port is a rewrite based on understanding; maybe a more
  mechanical translation surfaces a behavior difference.
- **C. Accept and document.** 1/20 articles flagged in initial
  parity-suite; the consumers (Dashboard ArticleViewer) get a
  rendered article that has a benign preview warning at the top
  but otherwise correct highlighting. Document and move on.

**Recommendation:** **A** in the next dedicated session (the trace
work is small once the investigation is fresh). C in the
meantime: the bug is bounded (only fires on specific
nested-template-with-newline patterns), and consumers see
correct highlighting even when the warning appears.

> **Resolved 2026-05-24 (later that day):** **C** — accept and
> document, shelve, **not a Rust port bug**. Compared our deployment
> to production for en/Icaro: HTML bytes 68,790 vs 68,790; the 194
> differing bytes are all in the trailing MW parser-cache footer
> (server hostname, timestamps, Lua/CPU timings, Render ID). The
> `<span ...>}}</span>` template-bleed appears identically in both,
> and a synthetic minimal repro confirmed the upstream Python
> `WhoColor.parser.WikiMarkupParser` exhibits the same behavior.
>
> **Root cause** (traced via `scripts/icaro_trace_python.py`): in
> `__get_next_special_element`, when a regex's first match from
> `_wiki_text_pos` is in `_jumped_elems`, the entire markup type is
> silently skipped rather than re-searching for a later match. After
> descending into `{{multiple issues` at pos=54, the parser's `{{`
> regex matches at pos=54 itself (in jumped_elems), so templates are
> dropped; the next candidate is `=` at pos=100 (inside the inner
> template's `|date=April 2016`). The cursor advances past the inner
> `{{` at pos=72 without descending into it, then the outer frame
> exits prematurely at the inner `}}`, leaving the outer `}}` for
> top-level processing where it gets a span.
>
> The no-newline (Curzon) variant happens to work because after the
> mis-chosen `=` recursion exits, the cursor is still before the
> inner `{{` — so the re-derived `find_next_special_markup` catches
> it on the second try. The newline variant fails because the
> cursor has moved past the inner `{{` before re-derivation.
>
> Filed [issue #1](https://github.com/WikiEducationFoundation/wikiwho_rust/issues/1)
> documenting the symptom, parity-match evidence, and the upstream
> fix. Per parity-or-die, we won't diverge unilaterally; right
> escalation is upstream contribution to
> [wikimedia/WhoColor](https://github.com/wikimedia/WhoColor).

> **Obsolete 2026-12-28:** nothing is added to the wikitext any more, see "2026-12-24 — How to color a
> page". So no template can break because of us, and issue #1 is closed by the pull request with the new
> implementation.

---

## 2026-05-24 — WhoColor HTML source: Parsoid vs MW Action API parse [resolved-with-followup]

**Context:** PLAN.md §4.6 resolved on MW REST `/page/html` (Parsoid)
as the HTML substrate that `whocolor_html::inject_spans` walks.
The first WMCloud deploy ran the Wiki Education Dashboard's
ArticleViewer against our endpoint and surfaced a load-bearing
mismatch with production's wire format:

- **Production** fetches the wikitext for the target rev_id, then
  asks the MW Action API to render it via `action=parse&prop=text`.
  The output is a content-only `<div class="mw-content-ltr
  mw-parser-output">` tree — no DOCTYPE, no head, no RDF, no
  Parsoid section wrappers. Critically, production *injects spans
  into the wikitext* before calling action=parse, so spans survive
  the wikitext→HTML transformation by construction.
- **Ours** fetched Parsoid HTML and ran `inject_spans` over the
  rendered output, matching tokens against the visible text.
  Parsoid emits a full document with structural wrappers and
  expands templates differently; our text walk found only 16 of
  ~587 expected token spans on en/Delon_Hampton (Dashboard testing
  surfaced "only one word highlighted per user" because
  ArticleViewer regex-matches `<span class="editor-token
  token-editor-{userid}">` and most of a user's tokens never got
  spans at all).

**Options:**
- **A. Switch the HTML source to MW Action API `action=parse&
  oldid={rev_id}&prop=text&formatversion=2`.** Content-only HTML
  closer in text content to wikitext. Our HTML-level `inject_spans`
  should match a much higher fraction of tokens. Cheapest change;
  doesn't get us to byte-for-byte parity vs production because
  we still do HTML-level matching, not wikitext-level injection.
- **B. Adopt production's wikitext-level injection pipeline.**
  Fetch wikitext, walk it in tokenizer order, wrap each token in
  `<span class="editor-token token-editor-{class}" id="token-{n}">…
  </span>` markup at wikitext-byte positions, then send to
  `action=parse`. Byte-for-byte parity attainable. Bigger build —
  need a wikitext-position-aware tokenizer that emits the same
  sequence as the algorithm crate's tokenizer, plus the
  "special-element" exclusion logic that skips template / ref /
  infobox tokens (cf. `WhoColor/parser.py::__parse_wiki_text`).
- **C. Keep Parsoid, write a Parsoid-aware content extractor.**
  Walk the Parsoid DOM, strip head/meta/section/figure atoms, get
  closer to action=parse's text content. Easy to start, hard to
  finish — Parsoid's structure evolves, and we'd carry an extra
  data-mw-aware traversal for the rest of the project's life.

**Recommendation:** **A** as the immediate fix (this session), with
**B** filed as the next-iteration target for byte-for-byte parity
once the action=parse coverage is measured. **C** as a fallback if
WMF deprecates action=parse for new-style apps (no signal that
they will).

> **Resolved 2026-05-24:** chose **A** as the immediate switch.
> `crates/wikiwho-mwclient` gained `fetch_rendered_html(rev_id)`
> backed by `action=parse&oldid={}&prop=text&formatversion=2`,
> with `MwError::Api` translated to `PageMissing` for
> `nosuchrevid`/`missingtitle`/`invalidpageid`/`nosuchpageid`
> codes. The whocolor handler now calls `fetch_rendered_html`
> instead of `fetch_parsoid_html` (the latter kept around for
> the future smart-extractor path). PLAN.md §4.6 and the
> resolved-decisions table in CLAUDE.md updated. Tests updated:
> the whocolor integration mock now serves `action=parse`
> responses in the existing axum action_handler.
>
> **Followup queued (non-blocking):** option B (wikitext-level
> injection) for full byte-for-byte parity with production. Worth
> doing once we have measurements showing how much A leaves on the
> table — see `notes/cutover/02-<date>-coverage.md` for the
> next-session diagnostic.

> **Superseded 2026-12-24:** the spike did B after all, and it made each answer for
> Photosynthesis take 11 to 12 seconds. Now the tokens are found in MediaWiki's own HTML, see
> "2026-12-24 — How to color a page".

---

## 2026-05-23 — windowed revision fetch for ingest apply loop [non-blocking]

**Context:** `wikiwho-ingest::apply::fetch_window` currently uses the
existing `MwClient::fetch_revisions(page_id, end_rev_id)` and discards
revs whose rev_id is `<= start_exclusive` client-side. That paginator
starts at the page's *first* revision when no `rvcontinue` is given —
so for an Obama-class article (30k+ revs) where we just missed one
edit, we read the whole history just to drop all but the trailing
revision. Correct, but wasteful.

**Options:**
- **A. Add `MwClient::fetch_revisions_window(page_id, start_exclusive,
  end_inclusive)` that sets MW's `rvstartid` param.** With
  `rvdir=newer&rvstartid=last_good+1&rvendid=event_rev`, MW returns
  exactly the window we want; the apply loop's client-side filter
  becomes a no-op. Pros: linear in window size; one new method on the
  client. Cons: minor — `rvstartid` is inclusive and we want
  exclusive, so callers compute `start + 1`.
- **B. Leave it.** For the typical "1-2 revs missed" case it's a
  single MW round-trip regardless; only catastrophic gaps (an ingest
  outage of hours) cause real waste. We could just monitor the
  per-event apply latency and add this if hot articles start dragging
  the cycle time.

**Recommendation:** **A**, but as a non-blocking follow-up. The cleanest
moment to land it is when we instrument ingest latency and see real
numbers; until then the current code is correct and a one-batch
overhead on hot articles is bounded (MW caps `rvlimit=max` at 500/page
per request, so even Obama is ~60 batches per apply, ~1-2 minutes
worst case). Surface when ingest latency dashboards exist.

> **Obsolete 2026-12-24:** there is no ingest any more. When somebody asks for a page, only the
> revisions that are missing are listed and fetched.

---

## 2026-05-23 — revision-visibility-change SSE listener [non-blocking]

**Context:** The legacy service has two parallel SSE listeners:
`recentchange` (for edits/new pages) and `mediawiki.revision-
visibility-change` (for revdel / suppress). The rewrite has only the
first. When an editor visibility-changes a revision, the legacy
service flips its `text_hidden`/`user_hidden`/`comment_hidden` flags
to match the new MW state; the rewrite's stored articles remain at the
pre-revdel state until the article gets another edit (whereupon
`fetch_window` would see the suppressed slot and emit the modern
hidden flags).

**Options:**
- **A. Add a second SSE listener for `revision-visibility-change`** in
  `wikiwho-ingest` that triggers a "refetch + re-analyse from
  affected rev" path. Pros: real-time visibility compliance. Cons:
  re-analysing from an old rev means tearing down and rebuilding part
  of the cascade — more code than the current apply loop.
- **B. Don't add it; rely on re-bootstrap.** When a fixture or
  language is re-bootstrapped (e.g. nightly), the new state is
  picked up. In the interim, stored articles reflect the rev's MW
  state at the moment of last edit. This is what XTools / Dashboard
  / IV do today against the legacy service anyway, since the legacy
  flag update is per-article-celery-task and lags real edits.
- **C. Defer until a downstream consumer complains.** None of the
  four consumers we're cutting over has flagged this as a blocker.

**Recommendation:** **C** for now, **A** if/when a downstream consumer
or compliance audit asks for tighter revdel propagation. Worth
documenting so we don't forget it exists.

> **Resolved 2026-12-24:** a simple form of **A**. The server listens to
> `mediawiki.revision-visibility-change` and `mediawiki.page-delete`, and forgets the page. The
> next request analyses what is left. This is what the original does as well (it deletes the
> pickle, since May 2023), and now that an analysis takes so little time, there is no need for
> anything more clever. See STORAGE.md §6. **Not tried with the real streams yet.**

---

## 2026-05-23 — rev_id → page_id index for endpoint 1 [non-blocking]

**Context:** The `wikiwho-server` scaffold lands endpoints 2-6 (title /
page_id paths) end-to-end with byte-identical JSON round-trip against
the storage layer. **Endpoint 1** (`/{lang}/api/v1.0.0-beta/rev_content/
rev_id/{rev_id}/`) — used by Impact Visualizer — needs a `rev_id →
page_id` index that the current storage format does not provide. The
handler currently responds with the API.md §1 "still processing" (408)
envelope so consumer retry behavior fires, but that's a placeholder, not
a fix.

Three places we could put the index:

**Options:**
- **A. Per-language `rev_id_index.bin` sidecar built by the writer.**
  Every `write_article` updates a language-wide file mapping
  `rev_id → page_id` (could be a sorted u64 pair file with binary
  search). Pros: O(log N) lookup, cheap to update incrementally with the
  append-log when we land Strategy B writes. Cons: another file in the
  storage layout; concurrent writers need locking.
- **B. Brute-force scan on first cold lookup, cached in-memory.**
  On the first request for a rev_id we don't know, walk every article
  in the language directory and read each `revisions.bin`'s rev-id
  index table. Cache the resulting map. Pros: zero new on-disk format.
  Cons: first-request latency proportional to corpus size — fine for
  scaffolding (5-10 fixtures) but terrible at en-scale (8M articles).
- **C. Embed the index in `meta.json`** as a `(first_rev_id,
  last_rev_id)` range. Useful for "could this article contain this
  rev_id?" prefilter but not a hash-map replacement. Could combine
  with B as a cheap rejection filter.

**Recommendation:** **A**, paired with a one-time `rebuild-rev-index`
admin command that scans the storage tree and produces the index file
for existing data. The format is tiny — `u64 rev_id, u64 page_id`
pairs sorted by rev_id, ~16 bytes per revision. For en's ~700M
revisions that's ~11 GB on disk; very tractable. For per-language
writes this also gives us a single place to detect duplicate rev_ids
(spam re-applying across articles) cheaply.

Worth surfacing now because Impact Visualizer's main code path hits
endpoint 1. Until this lands, IV testing against the rewrite will hit
the 408 placeholder. Non-blocking because Dashboard / XTools / WWT
all use endpoint 2 (title-based), which works.

> **Resolved 2026-05-23 (part 8):** chose **A**.
> `crates/wikiwho-storage/src/rev_id_index.rs` implements the sidecar
> as a 24-byte header + sorted `(u64 rev_id, u64 page_id)` body + 8-byte
> CRC trailer, written atomically via tmp-file + rename. `write_article`
> updates it on every per-article write (the in-writer
> cross-page-collision check surfaces sharing bugs early). The admin
> command lives at `crates/wikiwho-storage/src/bin/rebuild_rev_index.rs`
> and reuses `RevisionsIndex::rev_ids_sorted` to extract rev_ids
> cheaply from each article's `revisions.bin` without decoding token
> bodies. Server-side: `AppState::resolve_rev_id` lazy-loads the index
> per language (mirrors the title-index pattern); endpoint 1 now hits
> the index and delegates to the same code path as endpoints 4/6,
> falling back to the 408 envelope only when the rev_id is unknown.
> End-to-end byte-identical JSON for a known rev_id is covered by a
> new integration test.

> **Superseded 2026-12-24:** no index is needed. MediaWiki tells which page a revision belongs
> to, in the same request that we need anyway to see whether it is still public.

---

## 2026-05-23 — how to persist paragraph + sentence arenas for resume-from-disk [non-blocking]

**Context:** This session landed `wikiwho-storage`'s read-side (strings,
tokens, revisions, hashtables, meta) and verified byte-identical
round-trip of the wire-format response on 5 captured fixtures including
en/Photosynthesis (5495 revs). The **write-side for live updates is
incomplete**: after a fresh ingest, applying a new revision needs the
algorithm to resume from disk with full state, but our `revisions.bin`
does NOT persist paragraph or sentence arenas (we store the resolved
token sequence per revision instead — cheaper for the read path).
STORAGE.md §4 contemplated hashtables.bin pointing into revisions.bin
via `(rev_id, position)` tuples, which presumes paragraphs/sentences
*are* in revisions.bin. They aren't.

So we need to decide *where* and *how* to persist the paragraph /
sentence state needed for `Article.paragraphs_ht`, `Article.sentences_ht`,
the per-revision `revision.paragraphs` + `revision.ordered_paragraphs`,
and the `Article.paragraphs` + `Article.sentences` arenas. Without
this, "Strategy B wholesale rewrite" can't actually rewrite — the
algorithm's working state isn't fully serialized.

**Options:**

- **A. Inline into revisions.bin.** Per revision, store
  `paragraphs[]` where each paragraph is `(hash, [sentence-of-(hash,
  [token_id, ...])])`. Token-sequence-per-revision derivable by
  concat-walking. `hashtables.bin` then points into revisions.bin
  by `(rev_id, paragraph_index)`. Pros: one file per article for
  per-rev state; spec aligns with STORAGE.md §4's original framing.
  Cons: revisions.bin grows ~3-5× (every paragraph hash gets stored
  per rev that contains it, not deduplicated); the read path slows
  because to get a token sequence you now walk paragraphs anyway.
- **B. Separate `paragraphs.bin` + `sentences.bin` arena files,
  mirroring `tokens.bin`.** Each paragraph stored once by arena id
  with `(hash, [sentence_arena_id, ...])`. Each revision references
  paragraph arena ids in document order. `hashtables.bin` maps
  `hash → [paragraph_arena_id]`. Pros: maximum dedup — a paragraph
  introduced once and unchanged across 1000 revs is stored once;
  the read path keeps the cheap "stored token sequence per rev"
  shortcut already implemented. Cons: 5 binary files per article,
  a bit more bookkeeping; the writer's first pass has to learn the
  full arena layout before writing.
- **C. Skip persistence of paragraph/sentence state entirely. Only
  support cold rebuild from the full revision history.** When a new
  revision arrives, read history.jsonl (or fetch all revisions
  again), replay everything from scratch, re-stitch state in memory,
  then rewrite all files. Pros: storage layer stays simple; only 4
  files. Cons: catastrophic on update latency for Obama-class
  articles — 50k revs × 5.5 ms = 275 s per single-rev update. Plus
  it requires storing or re-fetching the full revision text history
  somewhere, which isn't part of the current storage format either.

**Recommendation:** **B.** Mirrors the existing token arena pattern;
storage-side complexity is bounded; lets the read path stay cheap.
The on-disk numbers calibrate cleanly against the STORAGE.md §5
budget (paragraphs and sentences are mostly hash + list-of-ids;
should be ~5-10 % of per-article bytes on top of tokens).

Worth surfacing now because it sets the shape of the next storage
crate session — it determines whether the writer learns to emit
`paragraphs.bin` / `sentences.bin` (B), embed everything in
revisions.bin (A), or punt entirely (C).

> **Resolved 2026-05-23 (part 14):** chose **B**.
> `crates/wikiwho-storage/src/paragraphs.rs` and
> `crates/wikiwho-storage/src/sentences.rs` are the new arena files
> (`WWPG`/`GPWW` and `WWSN`/`NSWW` magics, varint+CRC like the rest).
> `hashtables.bin` grows from `(hash, count)` to `(hash, Vec<arena_id>)`
> buckets; `revisions.bin` gains per-rev `ordered_paragraphs` (hash +
> arena-id pairs in document order) alongside the existing
> `token_sequence`; `meta.json` gains `spam_revisions` + `spam_hashes`.
> `SCHEMA_VERSION` bumps to 2 (no production data at v1 to preserve).
> Reader now hydrates the full `Article` including paragraph/sentence
> arenas, full hashtables, per-revision `paragraphs` +
> `ordered_paragraphs`, `length`, `original_adds`, `spam_ids`,
> `spam_hashes`. New integration test `resume_from_disk_*` proves the
> end-to-end story: load a snapshot, apply more revisions, get
> byte-identical wire format and identical structural state to a
> single end-to-end replay. Validated on zh/1686258 (7 revs), simple/
> 27263 (3.8k revs, high-vandalism), and en/24544 Photosynthesis
> (5.5k revs).

> **Superseded 2026-12-24:** one file per page, see STORAGE.md. It contains the lists of all
> paragraphs and sentences, from which the tables are made in milliseconds. So the constraint
> behind this still holds: the state survives restarts and is complete.

---

## 2026-05-23 — parity-corpus: large prod-cache divergence on en/COVID-19 and ja/日本 (python ground truth at 100 %) [non-blocking]

**Context:** Captured two new full-history fixtures, ran them through
`parity-check --full-history --python-replay` and `parity-check
--full-history` (vs prod-cache). Results:

| Fixture | revs | vs python_replay | vs prod-cache |
|---|---|---|---|
| en/62750956 COVID-19_pandemic @ 1355596341 | 26 921 | **100.00 %** (102 897 tokens) | 5.50 % str / 4.16 % all-fields (Δ length = +43) |
| ja/4821051 日本 @ 109654789 | 801 | **100.00 %** (76 761 tokens) | 6.94 % str / 0.57 % all-fields (Δ length = +33 823; prod-cache only has 42 938 tokens) |

Both match a fresh Python replay byte-for-byte, so this is **not** a
port bug. Both diverge wildly from prod-cache. The playbook in
`notes/parity-corpus-wishlist.md` explicitly calls out this case
("divergence here is NOT a port bug, just a reference-source
disagreement") — these are the first concrete instances we've recorded.

The ja case is especially striking: prod-cache has only 42 938 tokens
vs our fresh-replay 76 761, suggesting the wikiwho-api prod cache for
日本 was last written when the article was ~55 % its current size and
the rev_id=109654789 lookup is returning that older state. Possible
explanations:

- prod is serving a cached older snapshot keyed by something other than
  the queried rev_id;
- the wikiwho-api Python in production drifted from the Python in
  `../wikiwho_api/lib/WikiWho/WikiWho/wikiwho.py` that
  `scripts/python_replay.py` invokes;
- there's a token-stripping or hide-revision policy in prod that the
  replay doesn't reproduce.

For COVID-19 the lengths agree to within 43 tokens but the structure is
shifted — feels like an off-by-one along the rev cascade, not a
fundamentally different article state.

**Options:**
- **A. Accept and document.** Treat prod-cache as advisory; the
  Python replay is the load-bearing ground truth for parity. Mark
  these fixtures as `divergence — python 100%, prod-cache
  historical-drift` in the wishlist; do not block the corpus on them.
- **B. Investigate ja in depth.** Pull the prod-cache token list and
  diff against `python_replay.json` to identify which rev's editor
  set / token set is preserved in prod-cache. If it correlates with a
  specific rev_id, that points at a stale-cache bug we should report
  to wikiwho-api upstream.
- **C. Just mark both as `divergence` and move on.** Don't even file
  an upstream issue — the rewrite cares about python parity, not
  prod-cache parity.

**Recommendation:** A. The playbook already says prod-cache disagreement
is expected; with two new concrete cases we have enough evidence that
prod-cache shouldn't be a corpus gate. Investigating (B) is interesting
for the report-to-upstream side conversation but isn't blocking the
rewrite. Recommend codifying A by updating the wishlist playbook to
distinguish "validated (both 100 %)" from "validated-vs-python
(prod-cache drift)" as a valid terminal state.

> **Resolved 2026-12-24:** **A**. What we compare with is the Python code, see "2026-12-24 —
> Which version of WikiWho to match".

---

## 2026-05-23 — operational: re-compress legacy raw `.p` files in /pickles/en in place [non-blocking]

**Context:** Production calibration (STORAGE.md §5) showed en's
`/pickles/en/*.p` files include a mix of gzipped (most) and raw (some).
The raw ones predate the `gzip-6` write path at
`api/utils_pickles.py:103`. Magic-byte sampling of the captured fixtures
suggested *most* of en is already gzipped, but we did not run the
broader per-language sampling script that would actually count it.

If the raw fraction is non-trivial — say 10 % or more of en's 8.2 M
articles — a one-shot read-and-re-write sweep through the compressed
path would shrink en's footprint with no rewrite work. Even a 5 %
shrinkage on 1.88 TB is ~95 GB recovered.

This is **operational maintenance**, not part of the algorithm rewrite.
It can be done independently and in parallel.

**Options:**
- **A. Sample first, then decide.** Run the magic-byte counting script
  (per-language sampling, 200 random files each) to size the actual win
  before scheduling. ~5 min of read I/O per language.
- **B. Just do it.** Walk `/pickles/en` and for any file whose first 2
  bytes aren't `\x1f\x8b`, read+re-write it through `pickle_dump`. Idempotent
  (touches gzipped files harmlessly, no-ops would be detected by the
  first 2 bytes). ~hours to weeks depending on I/O throttling.
- **C. Defer.** We have 2× headroom (7 TB used / 14.7 TB allocated).
  No urgency until the rewrite cutover starts consuming the headroom
  for parallel-format data.

**Recommendation:** **A.** Five minutes of sampling tells us whether B
is worth doing at all.

> **Resolved 2026-12-28:** **C**, deferred (Sage). It only concerns the present production server.

---

## 2026-05-23 — quantify per-pickle-attribute byte breakdown [non-blocking]

**Context:** STORAGE.md §5.5 assumes hash tables are 20-40 % of an
article's compressed bytes, but we don't actually know — pickle wraps
the whole `Wikiwho` object opaquely. The right way to settle this is to
load a sample big article and call `pympler.asizeof` (or
`len(pickle.dumps(attr))` if pympler isn't installed) on each top-level
attribute: `tokens`, `sentences`, `paragraphs`, `revisions`,
`paragraphs_ht`, `sentences_ht`, `spam_ids`, `ordered_revisions`.

The answer informs two specific design choices in STORAGE.md:

1. Whether `hashtables.bin` deserves the per-article fourth file at all
   (if hash tables are 50 % of the bytes, it's a major slice; if 5 %,
   they could be inlined).
2. Whether `revisions.bin` deserves the most optimization attention
   (revisions list dominating vs token arena dominating).

**Options:**
- **A. Run the breakdown script on production now** — needs production
  access (Sage has it) and the wikiwho venv. ~2 min per sample article.
- **B. Defer until we're actually writing the storage crate** and use
  the breakdown to make specific format choices. The 20-40 % estimate
  in STORAGE.md §5.5 is conservative enough to start design without.

**Recommendation:** **B.** Storage implementation starts with the
framework (file headers, varint encoding, mmap reader) regardless of
byte-distribution details; the breakdown matters when we tune compressor
choice or decide whether to inline small `hashtables.bin` into another
file. Surface again when we hit that fork.

> **Obsolete 2026-12-24:** the format does not store the tables at all.

---

## 2026-05-22 — inbound/outbound list inflation on multi-rev replay [non-blocking]

**Context:** First full-history parity run lands. Israel-Hamas war (2 revs) and 中国 (7 revs) replay cleanly — 41/41 token strings match, 39/41 all-fields (the 2 misses are Myers vs Differ on duplicate `{{` tokens, exactly the documented divergence in `ALGORITHM.md §6`). But simple Wikipedia (3755 processed revs, 28 hidden, 90 spam) shows a much worse pattern: token strings 100% (4495/4495), o_rev_id 91.58%, but inbound/outbound only 1.94%. Spot-checking shows our `inbound` and `outbound` lists are roughly **twice as long** as Python's — we record drop/re-add events Python doesn't. Example: token `"{{"` (id 0) has our `inbound.len=100` vs Python's `49`. Affected revs include known vandalism-and-revert pairs (e.g. rev 6330300 "Replaced content with F U C K", reverted at 6330301), and our code processes both while Python's expected output doesn't record them.

This isn't a Myers-vs-Differ issue — Myers vs Differ would also disturb `o_rev_id`, but `o_rev_id` is mostly right. It's specifically about which rev_ids get recorded into `inbound`/`outbound`. Candidate causes:

1. **Algorithm version drift in the cached fixture.** The captured `rev_content.json` was produced by a production wikiwho-api that processed the article incrementally over years. If the spam-detection heuristics evolved during that window, the cached output reflects the mix.
2. **A spam-detection rule we haven't ported.** The Python length-shrink heuristic skips checks when `comment AND minor` is true (the good-faith-move escape hatch). That's intentional for both. But maybe production has an additional check we missed.
3. **A subtle inbound/outbound double-count we still have.** The dedup fix this session closed one path (paragraphs_ht-matched paragraph words + tail-loop sentence overlap) but there may be others.

**Options:**
- **A. Investigate.** Pick one of the affected revs (e.g. the 6330300 vandalism pair) and trace the cascade + recorder step by step in both Python and Rust to identify the exact divergence. Then decide if it's a bug or a historical-state effect.
- **B. Bigger sample first.** Capture multi-rev history for one larger fixture (say 5000-rev cap on Albert_Einstein or Photosynthesis) and see if the divergence pattern is consistent or article-specific. If it's article-specific to simple Wikipedia, lower the priority; if it's systematic, escalate.
- **C. Defer until consumers actually break.** The downstream consumers (`../WikiEduDashboardTwo/`, etc.) mostly care about `o_rev_id` and `editor` (which is derived from `o_rev_id`). Inbound/outbound history is exposed through WhoColor but probably less critical. Document the divergence, ship at 91% o_rev_id, revisit if a consumer complains.

**Recommendation:** **B then A.** Run on one more fixture to characterize the divergence shape before spending hours on a Python-vs-Rust trace.

> **Resolved 2026-05-23:** Root cause was a **bug in `scripts/capture_history.py`**, not in the algorithm. The script used `"minor" in rev` to test for the minor-edit flag — correct for formatversion=1, where MW omits the key when not minor, but wrong for formatversion=2 (which we use) where `minor` is always present as a bool. Every captured revision was wrongly tagged `minor=true`, which trips the `comment AND minor` good-faith-move escape hatch in the length-shrink check (`wikiwho.py:161`). The escape hatch was hiding most blanking vandalism from our cascade. Fix: `"minor": bool(rev.get("minor", False))`. After re-capture, simple Wikipedia jumped from 90 → 230 spam catches and inbound/outbound parity from 1.94% → 53.70%. The remaining 47% looks like a mix of Myers-vs-Differ artifacts and (smaller) algorithm divergences worth a follow-up trace — see new entry below.

---

## 2026-05-23 — residual inbound/outbound divergence on simple Wikipedia (~47%) [non-blocking]

**Context:** After fixing the capture-script formatversion=2 bug (see prior entry), simple Wikipedia full-history parity reaches `inbound 53.70% / outbound 53.64% / all-fields 53.37%` (was 1.94%). The remaining gap is no longer a 2× inflation — it's a scattered per-token divergence. `--show-field-mismatches 6` on simple/27263 shows:

```
token #0 "{{"   : rust=48 expected=49  expected-only=[6710716] / [6710715]
token #1 "about": rust=50 expected=47  rust-only=[6536549, 7882429, 7882438] / [6536548, 7882426, 7882436]
token #2 "|"    : rust=43 expected=46  expected-only=[7864020, 10612098, 10612125] / ...
```

All the rust-only and expected-only rev_ids are **vandalism-and-revert pairs**. Production records the events on SOME tokens but not others (e.g. token "{{" records 6710715/6710716, but token "about" doesn't); we do the opposite. So this is no longer a missed-spam-detection issue — it's a cascade-ordering / matching difference between Python's Differ and our Myers (or one of the matching sub-cases) that causes a token to be matched-vs-allocated-fresh differently for vandalism-burst revisions. This is the documented Myers-vs-Differ class of issue from `ALGORITHM.md §6`, just larger than expected.

**Options:**
- **A. Get more data first.** The current sample size is N=1 article (simple Wikipedia). 中国 + Israel-Hamas war replay at ~100% all-fields. Capture one more mid-size en fixture (Photosynthesis and Jesse_Owens both >5K — need `--max-revs 10000` or a smaller article like Gaza_war / a newer biographical) to see if 53% is the new floor or simple Wikipedia is uniquely bad.
- **B. Trace a single mismatching rev pair.** Pick e.g. rev 6710715 / 6710716 on "{{" — run both Python (in a small standalone harness) and our cascade with verbose logging and see exactly where the token-id assignment diverges.
- **C. Accept the floor and ship.** WhoColor consumers visualize inbound/outbound history; consumers care most about `o_rev_id` + `editor`. Document the divergence shape (Myers-vs-Differ cascading through vandalism revs), ship at 91% o_rev_id, revisit if a consumer complains.

**Recommendation:** **A then B.** Bigger sample first; the 53% number is one fixture's signal.

> **Resolved 2026-05-23:** All three sub-questions answered.
>
> **A.** Photosynthesis (5495 revs) lands at **80.28% all-fields** vs prod-cache *and* **80.28% vs fresh Python** (identical). Simple Wikipedia is the outlier — high-vandalism wiki with structural restructuring. The 80% number is the more representative floor.
>
> **(Bonus — per Sage's redirect:)** The historical-evolution concern in the original framing turned out to be a non-issue for these fixtures. New `--python-replay` mode runs `scripts/python_replay.py` against the same `history.jsonl` and uses that as ground truth instead of the captured `rev_content.json`. Result: Photosynthesis went from 80.28% (vs prod-cache) to 80.28% (vs Python) — *identical*; simple Wikipedia 52.99% → 53.41% — tiny bump. So the production caches for these specific fixtures match what fresh Python would produce; the residual gap is not a historical-cache artifact.
>
> **B + structural finding.** A direct structural comparison (`scripts/python_replay.py` + new `--show-spam-ids` arena/ht counters in `parity-check`) shows:
> - `spam_ids` count and contents: **PERFECT** match (230 = 230 on simple, both lists byte-identical).
> - `paragraphs_ht` hashes & totals: PERFECT (2888 hashes, 2915 total on simple) or essentially-perfect (+3 on Photosynthesis).
> - `sentences_ht` hashes: PERFECT; totals +16 on simple, +31 on Photosynthesis (0.2-0.3%).
> - **Token allocations: -3.3% on simple (100,363 vs 103,742), -4.4% on Photosynthesis (114,223 vs 119,470).**
>
> The structural state (which paragraphs and sentences ever appeared) agrees byte-for-byte; the divergence is concentrated in **token-level matching**. We allocate *fewer* tokens than Python, meaning our Myers diff finds longer Keep sequences than Python's Differ (which uses Ratcliff/Obershelp pattern matching, not true LCS). The few-percent token-id divergence cascades into ~20-50% inbound/outbound divergence on the final-rev token stream.
>
> **C resolution.** The 80% floor is now the documented intrinsic Myers-vs-Differ divergence per `ALGORITHM.md §6`. The path to 100% is to port Differ exactly. That's a follow-up decision — not blocking ship. Filing a new entry below.

---

## 2026-05-23 — close Myers-vs-Differ gap by porting Differ? [non-blocking]

**Context:** With Python ground truth via `--python-replay`, the remaining all-fields divergence is now characterized as **token-level Myers-vs-Differ**. Structural state (paragraphs_ht, sentences_ht, spam_ids) matches Python byte-for-byte. Token allocations diverge by 3-4% (we allocate fewer, because Myers finds longer LCS than Python's `difflib.Differ` which uses Ratcliff/Obershelp pattern matching — *not* true LCS). The few-percent token-count delta cascades into 20-50% per-token inbound/outbound divergence on the final-rev wire format.

`ALGORITHM.md §6` documented the bail-out condition ">0.1% token divergence OR any divergence on known-hard articles." We're at 3-4%, well above 0.1%. The decision to ship Myers was made before we had Python-replay data to measure against; now that we do, we have a choice.

**Options:**
- **A. Port Differ.** Write a Rust implementation of Python's `difflib.SequenceMatcher.get_opcodes()` (the Ratcliff/Obershelp matcher) and use it inside the cascade. Expected outcome: ~100% all-fields parity. Cost: a non-trivial diff algorithm port (Ratcliff/Obershelp is ~150 lines of Python; not optimal LCS, has its own quirks). Maintenance cost: now we own a Python-stdlib re-implementation forever.
- **B. Accept the gap and ship.** Document the divergence shape. Downstream consumers (`../WikiEduDashboardTwo/`, `../impact-visualizer/`, XTools, WhoWroteThat) mostly care about `o_rev_id` + `editor`. The Photosynthesis test shows o_rev_id at **86.19%** (vs Python). That's the metric the consumers will feel. Decide whether 86% is shippable.
- **C. Add an alternate diff path.** Keep Myers as the default; add a `--differ` flag (or similar) that switches to a Differ port for parity-critical paths. Only worth it if option A's correctness payoff is high enough but the runtime cost matters.

**Recommendation:** Investigate **how much o_rev_id parity downstream consumers actually need before deciding** — Sage's three consumer projects are the ground truth here. If Dashboard's ArticleViewer can tolerate 14% of tokens having a wrong attribution-revision, ship with Myers. If not, port Differ.

> **Resolved 2026-05-23 (part 4):** chose **A — port Differ**. Investigation of consumer usage showed three of four downstream projects (Dashboard ArticleViewer, XTools Authorship/Blame, WhoWroteThat gadget) render attribution per-token — coloring individual tokens by editor — so the 14% per-token `o_rev_id` divergence under Myers would be visibly wrong. Only Impact Visualizer aggregates over revision ranges (drift, not visible). The Differ port (`crates/wikiwho-attribute/src/differ.rs`) is a faithful port of `difflib.SequenceMatcher` + `difflib.Differ.compare`, validated against Python subprocess output on 22 curated cases including autojunk, `_fancy_replace`, and vandalism patterns. After threading it into the cascade, all four captured-history fixtures (en/24544 Photosynthesis, en/79023819 Israel-Hamas war, simple/27263 Wikipedia, zh/1686258 中国) hit **100.00%** on every field (str / o_rev_id / inbound / outbound / all-fields). Myers is kept compiled in `diff.rs` for a possible later revisit — see `notes/diff-algorithm-revisit.md` for the rationale and methodology.

---

## 2026-05-22 — handling historical-tokenization divergence [non-blocking]

**Context:** First parity ratchet (tokenizer level) hit 90.02% — 15 of 16 fixtures at 100%, with COVID-19_pandemic at 5.50%. The COVID failure is a historical-state effect: the article has two multi-CJK-char tokens (`黄冈送别山东援鄂医疗队`, `黄梅戏大剧院`) introduced in 2022 *before* wikiwho's CJK-splitter logic existed. The current code (and our port) splits CJK chars individually; the sentence has been stable since, so production has been hash-matching at sentence level and preserving the pre-split tokens. Single-rev parity *cannot* reproduce this without replaying the article's full history. See `notes/2026-05-22-first-parity-ratchet.md` for the full analysis.

This will compound when we add the real algorithm: ANY article with old non-ASCII content + a stable sentence around it is exposed to the same effect.

**Options:**
- **A. Accept and quarantine.** Add a `--known-divergences` config (or inline annotations on fixtures) marking fixture+token-position combinations where the algorithm's *current* output is correct but production has accumulated a different value. Report them separately in the ratchet output: "100% modulo N known historical-state divergences." Keeps the ratchet honest; explicit about what we can't fix without full history.
- **B. Re-run full history per fixture.** Fetch every revision of each article up to the target rev_id, run our algorithm through all of them, then compare. Expensive (Obama = 57K revs = hours per parity run) but reproduces production state exactly. The plan calls this Level B parity (ALGORITHM.md §10).
- **C. Hybrid: A for now, B later.** Ship A for the current ratchet so algorithm work isn't held up; add B as an optional `--full-history` mode once the algorithm is correct enough that it's worth the cost.

**Recommendation:** **C.** Sage doesn't need to weigh in for the next sessions — the algorithm work proceeds either way. When the algorithm is ~90%+ on single-rev parity, revisit and decide whether B is worth building.

> **Resolved 2026-12-28:** closed (Sage). We compare with the Python code on whole histories, not with
> what production accumulated, see "2026-12-24 — Which version of WikiWho to match".
