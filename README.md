# wikiwho_rust

Who wrote which word of a Wikipedia page? This server answers that. It is a replacement
for the [WikiWho API](https://wikiwho-api.wmcloud.org/), with the same URLs and the same
answers, but

- **fast:** It analyses 19 real articles 25 times faster than the original, and an
  artificial page as large as Barack Obama 66 times faster. So it can do that while
  somebody waits, and nothing has to be prepared.
- **small:** It is a single program, and needs 81 bytes on disk per revision instead of
  708. Only pages that somebody asks for take any space.
- **for all pages:** It works for sandboxes, drafts and talk pages as well as articles.

It is made for the Authorship Highlighting of the
[Wiki Education Dashboard](https://github.com/WikiEducationFoundation/WikiEduDashboard),
and serves the other users of the API, too: the
[Impact Visualizer](https://github.com/WikiEducationFoundation/impact-visualizer),
[Who Wrote That](https://www.mediawiki.org/wiki/Who_Wrote_That%3F) and
[XTools](https://xtools.wmcloud.org/).

## Try it

```sh
export WIKIWHO_USER_AGENT="my-test (https://example.org/how-to-reach-me)"
cargo run --release --bin wikiwho-server
```

Without a way to reach you, Wikipedia allows only 10 requests per minute.

Then, in another terminal:

```sh
curl 'http://127.0.0.1:8088/en/api/v1.0.0-beta/rev_content/Adam_Himebauch/?o_rev_id=true&editor=true'
curl 'http://127.0.0.1:8088/en/whocolor/v1.0.0-beta/User:Example/0/'
```

[API.md](API.md) has all the details, and [DEPLOY.md](DEPLOY.md) says how to run it on
Wikimedia Cloud.

## Use it in the Dashboard

There is one line to change, in
`app/assets/javascripts/components/common/ArticleViewer/authorship/AuthorshipURLBuilder.js`:

```js
const WIKIWHO_DOMAIN = 'https://wikiwho-api.wmcloud.org';   // before
const WIKIWHO_DOMAIN = 'https://wikiwho-rs.wmcloud.org';    // after, or wherever it runs
```

That is enough for pages in other namespaces as well: the Articles tab shows the viewer
for all pages that a course tracks, and asks for them by their full title. This was
tried with the Dashboard's real ArticleViewer in a browser.

The list of languages in `wikiwhoLanguages.js` can be extended if you like. The server
does not need to be told about new ones.

**The start of the course** makes a big difference for articles with a long history. If the
Dashboard sends it, the server only has to look at what was written since then
([API.md](API.md) §10). The viewer has the course at hand, and just needs to pass it on. In
`app/assets/javascripts/components/common/ArticleViewer/`:

```diff
 // hooks/useAuthorshipHighlighting.js
-  article, users, assignedUsers, showArticleFinder,
+  article, course, users, assignedUsers, showArticleFinder,
-    api.fetchWhocolorHtml(revisionId)
+    api.fetchWhocolorHtml(revisionId, course?.start)

 // authorship/AuthorshipAPI.js
-  __wikiwhoColorURLTimedRequestPromise(timeout, lastRevisionId) {
+  __wikiwhoColorURLTimedRequestPromise(timeout, lastRevisionId, since) {
+    const sinceParam = since ? `&since=${encodeURIComponent(since)}` : '';
-        fetch(`${url}?origin=*`, { headers })
+        fetch(`${url}?origin=*${sinceParam}`, { headers })
-  fetchWhocolorHtml(lastRevisionId) {
+  fetchWhocolorHtml(lastRevisionId, since) {
-      return this.__wikiwhoColorURLTimedRequestPromise(delaySeconds, lastRevisionId)
+      return this.__wikiwhoColorURLTimedRequestPromise(delaySeconds, lastRevisionId, since)
```

Then text that participants wrote before the course is not highlighted any more. The present
service ignores what it does not know, so this can also be changed before the domain.

## How fast and how small

The original (at the version in [ALGORITHM.md](ALGORITHM.md) §1, with its C helper, on
Python 3.13), the spike that was here before, and this version, on the same machine:

| | Original | Spike | Now |
|---|---:|---:|---:|
| 19 articles, 4,189 revisions: time per revision | 2.54 ms | 1.63 ms | **0.10 ms** |
| … bytes per revision | 708 | 551 | **81** |
| Artificial page of 145 KB, 1,000 revisions: time per revision | 10.7 ms | | **0.16 ms** |
| Artificial page of 147 KB, 3,000 revisions: time per revision | | 8.0 ms | **0.11 ms** |
| … bytes in total | | 1,331 KB | **113 KB** |
| … time to read it from disk | | 1,236 ms | **4 ms** |

And these are complete answers for the Dashboard, in milliseconds, with a local
imitation of Wikipedia that took 100 ms for each request:

| Page | Revisions | Spike, first time | Now, first time | Spike, later | Now, later |
|---|---:|---:|---:|---:|---:|
| Yoshiminosato Station | 32 | 666 | **224** | 230 | **110** |
| Adam Himebauch | 145 | 1,847 | **268** | 606 | **123** |
| 2026 Canvas security incident | 381 | 4,668 | **562** | 857 | **137** |
| Splatoon 3 | 1,073 | 18,985 | **2,041** | 4,836 | **264** |

The first time, the client had to ask the spike again and again until the page was
ready, up to 65 times. Now there is always one request. Later, nearly all of the time is
spent waiting for Wikipedia. Our own part is 20 ms for the largest of these pages.

**With the start of the course,** the length of the history does not matter any more. In
another run of this test, with courses that began 120 days before the last revision, the
first request for Splatoon 3 took 0.3 s instead of 1.5 s, and those for 18 other articles
between 0.2 and 0.5 s. On 24 December 2026, Climate change had 27,400 revisions. For a course
that began on 20 August, the server needs the last 61.

**Pages with very long histories** are still slow the first time if all of it is needed,
because all of their texts have to be fetched from Wikipedia. In May 2026, that took about
10 minutes for articles with 20,000 revisions, and 15 to 30 for Barack Obama. It should be
faster now that we fetch three blocks of texts at once, but it still takes minutes. Our own
part is only 4 seconds, for an artificial page with 30,000 revisions of 147 KB. So without
the start of a course, it makes sense to ask for such pages once before anybody else does
([DEPLOY.md](DEPLOY.md)).

## Is it correct?

- **Attribution:** no difference to the original in 23,675 random page histories with
  592,286 revisions, nor in the 4,189 revisions of 19 real articles, nor in five pages
  that the server fetched from the real Wikipedia, a user page and a talk page among them.
- **Answers:** no difference to what the original's own code sends, in 2,852 requests for
  the 19 articles and for the same pages as sandboxes.
- **The start of a course:** For 266 simulated courses in the 19 articles, 99.84 % of the
  words have the same author as with the whole history, or nobody if they are older than the
  course. Most of the rest is old text that somebody restored during the course.
- **Colors:** This part works differently (see below). In 32 articles, production marked
  398,768 words. We mark 99.97 % of them in the same way, and another 50,682, mostly in
  footnotes, tables and what templates show. In 31 pages of Wikimedia Commons, many of
  them with complicated markup, it is 99.45 %.
- **Hidden revisions** (see below): Of 50 pages, the server forgot exactly the 48 whose
  revisions had really been hidden, or that had been deleted, in the hours before.

**The present service gives other answers for about one word in ten.** Its algorithm was
changed in 2026, but it keeps what it had computed before that. In 19 articles, 90 % of the
words have the same origin as in ours, and 92 % the same editor. `scripts/compare_servers.py`
compares other pages. See [ALGORITHM.md](ALGORITHM.md) §1.

Not tried yet:

- **Wikimedia Cloud.** The server never ran there.
- **Many real users.** With the imitation of Wikipedia, 200 simulated ones opened 600 pages
  at once, nearly 40 different ones that the server did not know yet. Half of the pages were
  colored within 1.1 s, all of them within 8.5 s, and the server used up to 276 MB of memory.
- **Very long histories from the real Wikipedia.** There were only artificial ones, because
  Wikipedia allowed no more than 10 requests per minute here.

## What is different from the original

- Pages are analysed when somebody asks for them. There is no preparation for a wiki, no
  database and no queue, and no program that follows all edits.
- To color a page, the original adds markup to the wikitext and lets MediaWiki render
  that, which took more than 10 seconds for Photosynthesis. We take the HTML that
  MediaWiki has at hand anyway, and look for the words of the wikitext in there. This
  takes milliseconds, and never breaks the page. See [PLAN.md](PLAN.md) §4.6.
- Pages in all namespaces work. Of those that are not articles, the 500 latest revisions
  are analysed, unless the client wants more. They are not stored on disk, and whoever
  empties one of them is not taken for a vandal ([API.md](API.md) §9).
- Clients do not have to ask for the whole history: they can choose a time, or a number of
  revisions ([API.md](API.md) §9 and §10).
- Like the original, we forget a page when it is deleted or when one of its revisions is
  hidden. Unlike the original, we also learn about what happened while the server was
  off.

## Documents

| File | |
|------|---------|
| [API.md](API.md) | URLs and answers |
| [ALGORITHM.md](ALGORITHM.md) | How WikiWho finds out who wrote what, and how we compute the same thing faster |
| [STORAGE.md](STORAGE.md) | What is on disk |
| [DEPLOY.md](DEPLOY.md) | How to run it on Wikimedia Cloud |
| [PLAN.md](PLAN.md) | Goals, architecture, migration, risks |
| [notes/](notes/) | What was done when and why, and decisions that are needed |

## Code

| Crate | |
|------|---------|
| `wikiwho-attribute` | The algorithm. No files, no network |
| `wikiwho-storage` | The file format |
| `wikiwho-mwclient` | What we ask MediaWiki |
| `wikiwho-whocolor` | Finds the words of the wikitext in the HTML |
| `wikiwho-server` | The server |
| `wikiwho-parity` | Compares all of this with the original |

`cargo test --workspace` needs no network and takes less than a minute. The scripts for
comparing with the original are described in [ALGORITHM.md](ALGORITHM.md) §9.

The original consists of [WikiWho](https://github.com/wikimedia/WikiWho), the algorithm;
[WhoColor](https://github.com/wikimedia/WhoColor), which adds the colors; and the service,
which was at [wikiwho_api](https://github.com/wikimedia/wikiwho_api) and has moved to
Wikimedia's GitLab.
