# 2026-12-28 — The pull request for the new implementation

**Goal:** Sage asked for a pull request with a decent description. It is
[#2](https://github.com/WikiEducationFoundation/wikiwho_rust/pull/2).

**Parity:** no algorithm changes. Measured again on this branch: 4,189 / 4,189 revisions and
160,554 / 160,554 tokens of the 19 real articles, and 78,582 / 78,582 revisions of 3,140 new random
pages (`scripts/reference_fuzz.py --seed 20261228`).

**Issue #1** (a `Preview warning` in "Icaro") cannot happen any more, because we only ask Wikipedia for
the HTML of a revision, and never send wikitext. With this article's HTML from production, without its
colors, all 738 words that production marks are marked in the same way here. The real page could not be
tried: Wikipedia told the server to wait 26 times in five minutes, and it gave up, as it should.

**New decisions queued:** none.

**Next session likely starts with:** trying it on Wikimedia Cloud (DEPLOY.md), and comparing a few
hundred pages with production from there (`scripts/compare_servers.py`).
