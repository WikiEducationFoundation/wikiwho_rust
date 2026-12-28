# WikiWho rewrite — plan

This is the strategy: what we want, how it is built, how to get it into use, and what
could go wrong. It was written in May 2026 before there was any code, and brought up to
date in December 2026, when there was. For the details see [ALGORITHM.md](ALGORITHM.md),
[API.md](API.md) and [STORAGE.md](STORAGE.md).

## 1. Why rewrite

The original service is a Django application with Celery, RabbitMQ, Memcached and Postgres.
It works, but it is expensive in every dimension:

- **CPU.** It analyses each revision in Python. Until June 2026 it compared texts with
  `difflib.Differ`, which was the bottleneck. The new version is better, but still takes
  milliseconds per revision.
- **RAM.** Each token is a Python object with lists of its own. The production server has
  122 GB, partly because of this.
- **Disk.** 7 TB on three volumes, for 224 KB per article on average (en).
- **Latency.** To answer anything about an article, all of it has to be loaded. If it is
  not there yet, the client is told to come back later. To color it, MediaWiki has to
  render it from scratch.
- **Preparation.** Every edit on Wikipedia is followed and analysed, whether anybody will
  ever look at the article or not. Adding a language means processing dumps for days.
- **Articles only.** There is no authorship information for sandboxes, drafts and talk
  pages, although this is where students do much of their work.

## 2. Scope

### Endpoints to keep (with identical URL paths and JSON shapes)

- `GET /{lang}/api/v1.0.0-beta/rev_content/{title}/` — latest revision
- `GET /{lang}/api/v1.0.0-beta/rev_content/{title}/{rev_id}/` — specific revision
- `GET /{lang}/api/v1.0.0-beta/rev_content/rev_id/{rev_id}/` — by rev id alone
- `GET /{lang}/api/v1.0.0-beta/rev_content/page_id/{page_id}/` — by page id
- `GET /{lang}/api/v1.0.0-beta/latest_rev_content/{title}/` — alias for latest
- `GET /{lang}/api/v1.0.0-beta/latest_rev_content/page_id/{page_id}/` — alias
- `GET /{lang}/whocolor/v1.0.0-beta/{title}/` — whocolor latest
- `GET /{lang}/whocolor/v1.0.0-beta/{title}/{rev_id}/` — whocolor specific

The exact JSON wire format is specified in [API.md](API.md). Consumers must
not have to change anything.

### Endpoints that are gone

These exist in the original, but none of the four consumers calls them. They return 404:

- `all_content/*`, `range_rev_content/*`, `rev_ids/*`
- `edit_persistence/*`, `api_editor/*`
- `account/*`, `admin/*`, `download/*`, `contact/*`, swagger UI, sitemap

### Pages

Those in all namespaces, not only articles. See [API.md](API.md) §9.

### Languages

Every language that has a Wikipedia. The server does not need to know them in advance.

### Algorithm parity

The rewrite must produce token-for-token identical output to the
reference implementation on every revision of every article.
This is the **single most load-bearing constraint** — downstream Impact
Visualizer word counts and Dashboard token coloring will silently break
otherwise.

## 3. Language choice

Recommendation: **Rust**.

### Why Rust for this workload specifically

- The inner loop is integer-keyed hash-table churn plus token-array diff.
  Both are workloads Rust handles 30–100× faster than CPython without
  resorting to FFI tricks.
- The data structures (per-token records with two variable-length lists
  of revision ids) want compact, allocation-aware representations to fit
  Obama-class articles in <100 MB working memory. Rust's `Vec<u32>`
  +  small-vec optimizations buy this directly; Go's GC and CPython's
  per-object header overhead do not.
- Deployment is a single statically linked binary — drastically simpler
  than the current pip-installed Django world.
- The HTTP layer (axum or actix-web) is well-trodden and fast enough that
  the algorithm is the bottleneck, not the framework.

### Why not the alternatives

- **Go.** Reasonable second choice. Probably 3–5× slower than Rust on the
  inner diff loop (GC pauses on per-token allocations matter when an
  article has hundreds of thousands of lifetime tokens) but with a much
  gentler learning curve. If the team prefers Go, the rest of this plan
  ports directly. We'd want to be more careful about allocations in the
  hot path (`sync.Pool`, pre-allocated slices).
- **Python + Cython / PyO3.** Keeps the existing pain. Cython buys 5–20×
  on the inner loop but you still pay Python overhead at the boundaries,
  still need pickle/HDF5/parquet for storage, and onboarding is harder
  than it looks because the codebase is half-typed. Not recommended.
- **C++.** Faster than Rust at the limit, but the team-maintenance story
  is worse and the wire/storage codegen ecosystem is less ergonomic.
- **Java / JVM.** Throughput is fine, latency tails are not (GC pauses
  during attribution of large articles); deployment is heavier.

> **Resolved 2026-05-22:** Rust. Don't revisit unless the algorithm port
> hits a wall that's genuinely Rust-specific (lifetime puzzles in the
> attribution state, not "I had to look up syntax"). The bail-out is Go,
> never Python.

## 4. Architecture

```
   Dashboard, Impact Visualizer, Who Wrote That, XTools
                           │ HTTP, JSON
                           ▼
                    nginx (rate limit)
                           │
 ┌─────────────────────────┼─────────────────────────────────────────┐
 │ wikiwho-server          ▼                                         │
 │                 ┌───────────────┐    ┌─────────────────────────┐  │
 │                 │ answers       │───▶│ wikiwho-whocolor        │  │
 │                 │ (kept 10 min) │    │ finds tokens in HTML    │  │
 │                 └───────┬───────┘    └─────────────────────────┘  │
 │                         ▼                                         │
 │                 ┌───────────────┐    ┌─────────────────────────┐  │
 │                 │ pages         │───▶│ wikiwho-attribute       │  │
 │                 │ (in memory)   │    │ analyses new revisions  │  │
 │                 └───┬───────┬───┘    └─────────────────────────┘  │
 │                     ▼       ▼                                     │
 │     ┌─────────────────┐   ┌──────────────────┐   ┌─────────────┐  │
 │     │ wikiwho-storage │   │ wikiwho-mwclient │   │ watch       │  │
 │     └────────┬────────┘   └────────┬─────────┘   └──────▲──────┘  │
 └──────────────┼─────────────────────┼────────────────────┼─────────┘
                ▼                     ▼                    │
        one file per article   MediaWiki's API    events: hidden, deleted
```

**The main idea:** analysing a page has become so fast that it can be done while somebody
waits. This makes most of the machinery unnecessary that the original needs, and that was
planned here at first: importing dumps, following all edits, a queue of tasks, a log for
new revisions, and a database.

When somebody asks for a page, the server

1. asks MediaWiki what the page is, together with the ids of its latest revisions, and at
   the same time for its HTML if that is needed;
2. takes what it knows about the page from memory, or from disk;
3. fetches the revisions that are missing, if there are any: first the list, with their
   SHA-1 hashes, then the texts, several blocks at once. A text that is the same as one
   shortly before, as after a revert, is not fetched again;
4. analyses them as they arrive, sends the answer, and writes the page to disk.

If several people ask for the same page, this is done once. It goes on even if nobody
waits any longer.

### 4.1 Attribution engine (`wikiwho-attribute`)

`Analyzer::add` takes a revision, `Page` is the result. It does exactly what the reference
does, but looks only at the paragraphs that changed. See [ALGORITHM.md](ALGORITHM.md) §8.

### 4.2 Storage (`wikiwho-storage`)

One compressed file per article, from which all else can be derived. It is a cache: any
file can be deleted at any time. See [STORAGE.md](STORAGE.md).

### 4.3 HTTP layer (`wikiwho-server`)

axum. No authentication, all origins are allowed. nginx limits the number of requests for
each client. See [API.md](API.md).

The exceptions for XTools and WhoWroteThat were not taken over: XTools' limit of 10,000
per second never worked in the original, because it depends on a login
(`api/views.py:93-98`), and 100 per second for each address should be enough for both.

### 4.4 Ingestion

There is none. New revisions are fetched when somebody asks for the page.

### 4.5 Wikimedia Cloud replica DB usage

Not used. Asking MediaWiki takes one request, 100 to 200 ms, which also tells whether there
are new revisions and whether the text is still public. The replicas could answer the same
in less than a millisecond, but they need credentials, can lag behind, and only exist on
Wikimedia Cloud. If this time ever matters, `App::find` is the place.

### 4.6 WhoColor (`wikiwho-whocolor`)

The answer contains the HTML of the page, with a `<span>` around each token that tells who
wrote it. The original adds the spans to the wikitext and has MediaWiki render the result.
Nobody else needs that, so it is not cached. For Photosynthesis, it took 11 to 12 seconds in
May 2026, every time. It can also break templates.

We take the HTML that MediaWiki has at hand, because readers look at it, and find out which
word in there comes from which token of the wikitext. Both are sequences of words that have
most of their elements in common, so this is similar to comparing two revisions. It takes a
few milliseconds. The difficult parts are words that are not visible (names of templates,
targets of links), those that appear elsewhere (footnotes), and those that nobody wrote
there (what templates add).

> **Resolved 2026-05-22:** Option A (MW REST `/page/html` + `html5ever`
> for span injection). Abstract the HTML source behind a trait from day
> one so swapping to Option B (Parsoid sidecar) is a fallback, not a
> rewrite. Cache by `(lang, rev_id)` aggressively — the input is
> immutable.
>
> **Revised 2026-05-24:** Option A's Parsoid HTML turned out
> structurally too different from production's MW Action API
> `action=parse` output. The first WMCloud deploy surfaced a 16/587
> span-coverage gap on en/Delon_Hampton because Parsoid emits a full
> document with section wrappers and `data-mw` atoms our text walk
> doesn't account for. Switched the HTML source to MW Action API
> `action=parse&oldid={rev_id}&prop=text` to match production's
> pipeline. HTML-level span injection is kept; full byte-for-byte
> parity (production's wikitext-level injection) is queued as a
> follow-up in `notes/decisions-needed.md`.
>
> **Revised 2026-12-24:** The source of the HTML stays the same (`action=parse`). The spike
> had switched to the original's way in the meantime (spans in the wikitext, rendered by
> MediaWiki). Now the spans are added to MediaWiki's HTML again, but with an alignment of
> the whole page instead of a simple search. They agree with those of production for 99.97 %
> of its spans, and there are more of them. See `notes/decisions-needed.md` (2026-12-24).

## 5. Performance

What we wanted in May, and what we have now. "Wikipedia" stands for one request to it,
usually 100 to 200 ms.

| Operation | Original (estimated) | Target | Now |
|-----------|---------|--------|-------|
| `rev_content`, known page | 150–400 ms, large ones 1.5–4 s | <20 ms, <100 ms | Wikipedia + a few ms, about 100 ms for the largest |
| WhoColor, known page | 0.8–2 s | 50–150 ms | Wikipedia + 10–20 ms |
| The same request again | | | 2–40 ms |
| A new page, 500 revisions | 15–60 s | 2–5 s | 0.6 s |
| A new page like Obama (57,000 revisions) | hours | 3–8 min | about 7 s (estimated: 30,000 took 3.6 s), plus fetching the texts, which takes minutes |
| One new revision | 0.3–2 s | <10 ms | 0.1 ms |
| Disk space per revision | 708 bytes | | 81 bytes |
| Disk space for all articles | 7 TB | 1–1.5 TB | below 1 TB (estimated), but we only store what is asked for |
| Memory | 122 GB | tens of MB | 50–600 MB |

How this was measured is in `notes/2026-12-24-one-shot-rewrite.md`.

## 6. Migration

Nothing has to be imported and the URLs are the same, so this can go quickly, one consumer
after the other. The original service stays up until the last one has moved.

**The plan since 2026-12-28:** the Dashboard uses `wikiwho-rs.wmcloud.org`. Who Wrote That,
XTools and others stay with the original service for now, so it is not going to be switched off.
That also makes it easy to go back, by changing the domain in the Dashboard again.

1. **Deploy** ([DEPLOY.md](DEPLOY.md)), and check that it can reach Wikipedia and hears
   about hidden revisions.
2. **Compare** it with production for some hundred pages (`scripts/compare_servers.py`). About
   90 % of the origins should be the same, because production's data is older
   ([ALGORITHM.md](ALGORITHM.md) §1), but nearly 100 % of what is colored ("found"). Look into
   pages where that is not so.
3. **Dashboard:** let it send the start of the course, so that nobody has to wait for long
   histories ([README.md](README.md)). Production ignores that. Then change the domain, first
   on a development or staging server, and look at some articles, sandboxes and drafts.
4. **Impact Visualizer:** change the domain. Word counts may change where production's data
   is older.
5. **Who Wrote That and XTools** belong to Wikimedia. They can switch when they want to, or
   the old hostname can point to the new server.

## 7. Testing

- **Comparison with the reference**, on real and on random page histories
  (`wikiwho-parity`, `scripts/reference_*.py`). This replaces reading the code, and must be
  repeated after each change to the algorithm. See [ALGORITHM.md](ALGORITHM.md) §9.
- **`cargo test --workspace`** checks the parts, and the server together with an imitation
  of MediaWiki. Some small results of the reference are included, so an accidental change of
  the algorithm is noticed even without Python.
- **`wikiwho-parity wiki`** runs the same imitation as a program, with real histories, to try
  the server or the Dashboard by hand.
- **`scripts/compare_servers.py`** compares two running servers: authors, colors and speed.

## 8. Risks

### The reference changes
In 2026, the algorithm was changed several times, after years without changes. Production
follows: its code uses the version of June, though most of its data is older
([ALGORITHM.md](ALGORITHM.md) §1). If it uses a newer version than we do one day, results
will differ. **Mitigation:** the comparison tells within minutes whether and where.
`scripts/reference_shrink.py` reduces a difference to a few words. Until we follow, users
see slightly different attributions, not errors.

### Dependency on Wikipedia's API
The original has everything on its own disks, except for the HTML. We need the API for
every page that is asked for, and all the texts of its history the first time. Wikimedia has
introduced [limits](https://www.mediawiki.org/wiki/Wikimedia_APIs/Rate_limits) in 2026. They
do not apply to servers on Wikimedia Cloud "for now" ([DEPLOY.md](DEPLOY.md)).
**Mitigation:** run it there, say who we are (`WIKIWHO_USER_AGENT`), wait when told to, fetch
nothing twice. If that is not enough one day, the answer is to get an exception, or to import
dumps after all.

### Changes of Wikipedia's HTML
Coloring depends on what the HTML looks like, though not on much of it: it needs links,
footnotes and images to be recognizable. Wikipedia is moving to another parser (Parsoid),
whose HTML is a bit different. Commons rendered 13 pages with both of them, and it makes no
difference: 99.4 % of the original's spans are the same either way. **Mitigation:**
`scripts/reference_highlight.py` and `scripts/compare_servers.py` compare the result with the
original's.

### Very long histories
The first request for one of the largest pages takes minutes. **Mitigation:** the Dashboard
can say when a course began, and then only what was written since then is analysed
([API.md](API.md) §10). For everybody else, ask for such pages beforehand. The result is kept.

### Hidden revisions
If we miss that something was hidden, we may keep showing it. MediaWiki is asked for each
page anyway, and refuses to render a hidden revision. But the text can still be in the
tokens of other revisions, as in the original. **Mitigation:** we follow Wikimedia's events
and distrust old files if there was a gap ([STORAGE.md](STORAGE.md) §6).

### Lone-maintainer risk
The rewrite should not need a deep maintainer. **Mitigation:** it is a single program of about
14,000 lines, including tests and tables (the spike had 21,800), without other services.
What it does is written down here, and the comparison with the reference tells whether it
still does that.

## 9. What to do next

1. Deploy it, and go through the checks in [DEPLOY.md](DEPLOY.md). During development, it
   has been tried with the real Wikipedia and its events, but not on Wikimedia Cloud.
2. Compare it with production, see §6.
3. Move the Dashboard.
