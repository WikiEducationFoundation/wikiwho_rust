# Wire format — what the consumers expect

This document specifies the HTTP API of the server (`crates/wikiwho-server`). It serves
the endpoints that are called by the four production consumers (Dashboard, Impact
Visualizer, WhoWroteThat, XTools). Everything else is out of scope (see PLAN.md §2).

For articles, the answers are the same as those of the original service, which was
checked with the original's own code: see [the end](#validation) of this document. What
is new is that pages in **all namespaces** can be asked for (§9).

## Versioning

The original has versioned URL paths: `v1.0.0-beta` and `v1.0.0`. Both work, and there
is no difference between them.

## Languages

The `{lang}` URL segment is a wiki code (`en`, `de`, `fr`, `simple`, `zh`, `sh`, `als`,
etc.). Any code will do for which there is a `{lang}.wikipedia.org`. There is no list
of languages. In particular, this includes those that the original does not have.

## Authentication

None. Everything is public and read-only.

## CORS

Allow all origins on GET requests (`CORS_ORIGIN_ALLOW_ALL = True` in
the current settings). The data is public; the consumers run on
arbitrary domains (Dashboard at dashboard.wikiedu.org and Programs &
Events Dashboard, Impact Visualizer at impact.wikiedu.org, WhoWroteThat
inline on every Wikipedia page).

## Rate limiting

nginx allows 100 requests per second for each client address, with bursts of up to
200 (`deployment/nginx-site.conf`). After that, it answers with status 429. The
original has the same limit, and exceptions for XTools and WhoWroteThat, which never
worked for XTools because they depend on a login.

More important is how much we ask of Wikipedia. The server does not analyse more than
32 pages at a time, and fetches 3 blocks of texts at a time from each wiki. If Wikipedia
says that it should wait (`Retry-After`), it sends no other request to that wiki before the
time is over, and then goes on. The client only notices that this takes longer.

---

## Endpoints

### 1. `GET /{lang}/api/v1.0.0-beta/rev_content/rev_id/{rev_id}/`

The endpoint Impact Visualizer uses.

**Path parameters:**
- `lang` — wiki code
- `rev_id` — revision id (integer)

**Query parameters (all opt-in booleans, `=true` to include):**
- `o_rev_id` — include `o_rev_id` field on each token
- `editor` — include `editor` field on each token
- `token_id` — include `token_id` field
- `in` — include `in` (inbound) field
- `out` — include `out` (outbound) field

The parameters `window=` (§9) and `since=` (§10) limit how much of the history is analysed.
They are new.

Reference implementation: `WikiwhoApiView.get_rev_content_by_rev_id`
(`api/views.py:313`), parameter parsing in
`WikiwhoApiView.get_parameters` (`api/views.py:188`), response builder
`Wikiwho.get_revision_content` (`wikiwho/wikiwho_simple.py:23`).

**Response (200):**

```json
{
  "article_title": "Barack_Obama",
  "page_id": 534366,
  "success": true,
  "message": null,
  "revisions": [
    {
      "1212345678": {
        "editor": "12345",
        "time": "2024-03-14T15:09:26Z",
        "tokens": [
          {
            "str": "barack",
            "o_rev_id": 9876,
            "editor": "999",
            "token_id": 0,
            "in": [],
            "out": []
          },
          {
            "str": "obama",
            "o_rev_id": 9876,
            "editor": "999",
            "token_id": 1,
            "in": [],
            "out": []
          }
        ]
      }
    }
  ]
}
```

Notes:
- The `revisions` array contains exactly one entry; the entry is an
  object with a single key — the rev id as a *string* — whose value is
  `{editor, time, tokens}`. This odd shape is preserved for backward
  compatibility.
- `editor` at the revision level is the string id of whoever made the
  revision; `editor` on each token is the editor of the token's
  *origin* revision. They are NOT the same thing.
- `time` is the timestamp of the revision; format matches what the MW
  API returns (`YYYY-MM-DDTHH:MM:SSZ`).
- Tokens are in **document order** (the order they appear in the
  revision).
- Token `str` values are **lowercased**. This is a deliberate algorithm
  property, not a bug. Consumers must not rely on case.
- Fields not requested via query parameters are omitted from token
  objects. `str` is always present (it's the default).
- The `o_rev_id` of a token's first revision is the same as the
  enclosing revision id.

**Response (400, error):**

```json
{"Error": "Revision ID (1234567) does not exist or is spam or deleted!"}
```

Used when the revision doesn't exist, when it was hidden or deleted, or when it was
rejected as vandalism by the algorithm.

**Response (408, not yet processed):**

```json
{"Info": "Process took more than 240 seconds. Requested data will be available soon (Max 300 seconds). Please try again later."}
```

The analysis goes on while nobody waits, so it is worth asking again. The Impact
Visualizer client treats this as "skip this article" (its `get_revision_tokens` returns
nil on 408).

This is rare. When a page is asked for the first time, the client waits until its
history has been fetched and analysed, which takes about two seconds for a thousand
revisions. In 240 seconds that is possible for almost all pages.

### 2. `GET /{lang}/api/v1.0.0-beta/rev_content/{title}/`

Latest revision, by article title.

Used by XTools' Authorship + Blame tools (`AuthorshipRepository::getData()` in the
`wikimedia/xtools` repo) with
`?o_rev_id={true|false}&editor=true&token_id=false&out=false&in=false`. The Dashboard
used it, too, until it began to take the tokens from (7).

**Path parameters:**
- `lang` — wiki code
- `title` — URL-encoded article title (note: titles can contain `/`;
  see the workaround in (8) below)

Same query parameters and response shape as (1). The answer is always about the latest
revision. (The original can be some minutes behind.) `article_title` is the title as
Wikipedia writes it, and redirects are followed.

Reference: `WikiwhoApiView.get_rev_content_by_title` (`api/views.py:335`).

### 3. `GET /{lang}/api/v1.0.0-beta/rev_content/{title}/{rev_id}/`

A specific revision of a specifically-titled article. Used by XTools'
Blame tool (same `AuthorshipRepository::getData()` code path as (2),
with a non-null `rev_id`).

Reference: `WikiwhoApiView.get_article_rev_content` (`api/views.py:330`).

Same shape as (1).

### 4. `GET /{lang}/api/v1.0.0-beta/rev_content/page_id/{page_id}/`

Latest revision, by page id. Useful when title resolution is awkward.

Reference: `WikiwhoApiView.get_rev_content_by_page_id` (`api/views.py:339`).

Same shape as (1).

### 5. `GET /{lang}/api/v1.0.0-beta/latest_rev_content/{title}/`
### 6. `GET /{lang}/api/v1.0.0-beta/latest_rev_content/page_id/{page_id}/`

Aliases for (2) and (4). Same behavior. Keep them for backward compat.

### 7. `GET /{lang}/whocolor/v1.0.0-beta/{title}/{rev_id}/`
### 8. `GET /{lang}/whocolor/v1.0.0-beta/{title}/`

The endpoint Dashboard's `wikiwhoColorURL()` (`AuthorshipURLBuilder.js`) and
WhoWroteThat both use.

(8) is the latest-revision shortcut. Reference: `whocolor/views.py:60`
and `whocolor/urls.py`.

**Special case for titles containing `/`:** see [below](#url-routing-quirks). Clients
send `0` as the rev_id if they want the latest revision:
`/{lang}/whocolor/v1.0.0-beta/Post-9%2F11/0/?origin=*`.

**Query parameters:**
- `origin=*` — historically a CORS workaround. The consumers send it, but it has no
  effect.
- `window=` — see §9.
- `since=` — see §10. This one is for the Dashboard.

**Response (200, success):**

```json
{
  "extended_html": "<div class=\"mw-parser-output\"><p><span class=\"editor-token token-editor-999\" id=\"token-0\">Barack</span> ...",
  "present_editors": [["OriginalEditor", "999", 61.5], ["2001:db8::1", "abc123def...", 38.5]],
  "tokens": [
    [3, "barack", 9876, [], [], "999", 12345678.5]
  ],
  "revisions": {
    "9876": ["2004-03-19T15:00:00Z", 0, "999", "OriginalEditor"],
    "1234": ["2004-04-01T10:00:00Z", 9876, "abc123def...", "0|2001:db8::1"]
  },
  "biggest_conflict_score": 17,
  "success": true,
  "rev_id": 1212345678,
  "page_title": "Barack_Obama"
}
```

Reference: `whocolor/handler.py:50` and
`wikiwho/wikiwho_simple.py:get_whocolor_data` (lines 362–414).

**Field by field:**

- `extended_html` — the HTML of the revision, as Wikipedia shows it, with a `<span>`
  around everything that comes from a token. `id="token-N"` says from which one (the
  index in `tokens`), and `class="editor-token token-editor-C"` who added it. The class
  names matter for the Dashboard and WWT UIs. *C* is
  - the user id, for registered users
  - `md5("0|<name>")` in lowercase hex digits, for all others

  Not every token can be seen, and what comes out of templates often has no span. This
  is the part that we do differently from the original; see PLAN.md §4.6.
- `present_editors` — for each editor whose tokens are still present in this revision,
  `[name, class_name, percentage of all tokens]`, beginning with the largest. Used for
  Dashboard's editor sidebar.
- `tokens` — array-of-arrays in a fixed order:
  `[conflict_score, str, o_rev_id, in, out, class_name, age_seconds]`.
  - `conflict_score` — integer count of editor-vs-editor conflicts on
    this token; algorithm at `wikiwho_simple.py:373–389`
  - `str` — token value (lowercased)
  - `o_rev_id` — origin revision id
  - `in` — list of rev ids where token was reintroduced
  - `out` — list of rev ids where token was deleted
  - `class_name` — same as the editor class derived above
  - `age_seconds` — `(now - origin_revision_timestamp).total_seconds()`
    as a float.
  - Tokens are in document order. The Dashboard uses them to find out whether the
    editors it is looking for have contributed anything.
- `revisions` — dict keyed by rev_id (as string), value is a 4-tuple
  `[timestamp, parent_rev_id, class_name, editor_name]`.
  - `parent_rev_id` is the *previously-processed* revision id (so
    spam-skipped revisions don't appear in the chain).
  - For editors without an account, `editor_name` is `0|<name>`, like in the original.
- `biggest_conflict_score` — max `conflict_score` seen.

**Response (200, in progress):**

```json
{
  "info": "Requested data is not currently available in WikiWho database. It will be available soon.",
  "success": false,
  "rev_id": 1212345678,
  "page_title": "Barack_Obama"
}
```

The original always answers this when it does not have a page or a revision yet. We let
the client wait, for up to 25 seconds, which is enough for all but the longest
histories. So this is rare, and an answer that takes some time is normal.

The Dashboard retries up to 5 times with exponential backoff (`AuthorshipAPI.js`); a
5-minute client-side cooldown is applied after exhaustion.

**Response (200, vandalism):**

```json
{
  "info": "Requested revision (1212345678) is detected as vandalism by WikiWho.",
  "success": false,
  "rev_id": 1212345678,
  "page_title": "Barack_Obama"
}
```

For errors, see [below](#error-codes).

### 9. Pages that are not articles

The original only answers for articles (namespace 0). We answer for pages in all
namespaces: sandboxes and drafts of students (`User:`, `Draft:`), talk pages, project
pages and so on. They are analysed when somebody asks for them, and kept in memory for
a while. Nothing is stored on disk.

#### Endpoint URLs

The same as for articles, with the full title:

- `GET /{lang}/api/v1.0.0-beta/rev_content/Talk:Photosynthesis/`
- `GET /{lang}/api/v1.0.0-beta/rev_content/User:Foo/Sandbox/`
- `GET /{lang}/whocolor/v1.0.0-beta/User:Foo%2FSandbox/0/`

Asking by revision or page id works as well. MediaWiki finds out what a title means, so
all names of namespaces work (`de:Diskussion:Photosynthese`, `ja:トーク:光合成`). We
never look at them ourselves.

#### Window of analysis

By default, only the **500** latest revisions are analysed. Most sandboxes and drafts
have fewer. Then the result is complete. If there are more, we do not know who wrote what
was there at the beginning. Such tokens seem to come from the first revision of the
window, but have an empty editor:

```json
{"str": "photosynthesis", "o_rev_id": 123456000, "editor": ""}
```

In the same way, their class in WhoColor is empty (`token-editor-`), and so is the name.
Clients that look for certain editors, like the Dashboard, do not have to know about
this: those tokens belong to nobody.

If an older revision is asked for, the window ends there.

The parameter `window` changes the size. It works for all endpoints, and for articles,
too:

- `window=N` — analyse the last *N* revisions, up to 2000
- `window=full` — analyse the entire history. Not possible for pages with more than
  10,000 revisions, unless they are articles and `window` is left out

#### Emptied pages

Somebody who deletes most of an article is taken for a vandal, and the revision is
ignored (ALGORITHM.md §2). For all other pages we do not do that, because it usually means
that something new begins there. So `tokens` can be empty. A sentence that is restored
later as it was keeps its author.

#### Additional fields

If a page is not an article, or if there is a `window` or `since`, the answer has four more
fields. Otherwise it has exactly those of the original.

```json
{
  "article_title": "Talk:Photosynthesis",
  "page_id": 1234567,
  "namespace": 1,
  "ephemeral": true,
  "window_start_rev_id": 123456000,
  "window_revisions": 500,
  "success": true,
  "message": null,
  "revisions": [...]
}
```

- `namespace` — the number of the namespace (0 = article, 1 = Talk, 2 = User, …)
- `ephemeral` — always `true`
- `window_start_rev_id` — the first revision that was analysed, or `null` if there are
  no earlier ones. So if this is `null`, all origins are known. Otherwise, a token with
  this `o_rev_id` was there at the start of the window, and its origin is unknown.
- `window_revisions` — how many revisions were analysed. This can be more than *N*,
  because when a page is asked for again, its new revisions are added to those that we
  have.

WhoColor answers have the same fields, after `biggest_conflict_score`.

#### Why these pages are not stored

Production needs 7 TB for articles alone (STORAGE.md §2), and there are far more talk
and user pages than articles. This is less of an argument now, because the files are 9
times smaller and only made when somebody asks. But it is also quick to analyse such
pages again, and the drafts of users do not have to be kept anywhere for longer than
necessary. To store them, change `App::scope` in `crates/wikiwho-server/src/app.rs`. The
format does not depend on the namespace.

### 10. Only what was written since a certain time

To show who wrote what during a course, the Dashboard does not need to know anything older.
So it can add the start of the course to a URL, for articles and all other pages:

`GET /en/whocolor/v1.0.0-beta/Climate%20change/0/?origin=*&since=2026-08-20T00:00:00.000Z`

`since` is a time like this one, with or without fractions of a second, or just a day
(`2026-08-20`), in UTC. A time can also have an offset (`2026-08-20T11:30:00+02:00`, with
`%2B` for `+`). The other endpoints have `since`, too. It cannot be combined with `window`.

- **Whatever is older belongs to nobody.** It has an empty editor, like text from before a
  window (§9), and so do the older revisions themselves.
- **Only the revisions since then are analysed, and the 20 before.** These are there to
  recognize old text that somebody had deleted shortly before, and that comes back later.
  If it was deleted even earlier, whoever restores it is taken for its author.
- **It has no effect if there are more than 2000 revisions since then.** The answer is the
  same as without it, and takes as long.
- If a `rev_id` is given, later revisions do not matter. If it is older than `since`,
  everything belongs to nobody.
- There are the same additional fields as in §9, and the result is not stored on disk.

## How long it takes

There is nothing to be prepared for a wiki or a page. The first request for a page makes
the server fetch the history from Wikipedia, and analyse it. How long that takes depends
almost entirely on Wikipedia. Later requests only need the new revisions, and the HTML.

These times are from a test in which every request to the wiki took 100 ms. They are for
WhoColor, in milliseconds; "again" is the same request once more within some seconds:

| Page | Revisions | First | Later | Again |
|---|---:|---:|---:|---:|
| Yoshiminosato Station | 32 | 224 | 110 | 5 |
| Adam Himebauch | 145 | 268 | 123 | 10 |
| 2026 Canvas security incident | 381 | 562 | 137 | 20 |
| Splatoon 3 | 1,073 | 2,041 | 264 | 57 |

Answers are kept in memory: for 10 minutes if a `rev_id` was given, and for 10 seconds
otherwise, because there could be a new revision.

## URL routing quirks

The current URL patterns have several gotchas; mirror them:

1. **Slashes in titles** are legal (`Post-9/11`, `User:Foo/sandbox`), whether they are
   encoded or not. A number at the end of the path is a revision id only if it has at
   least 5 digits, like in the original (`api/urls.py:25`), or if it is `0`, which stands
   for the latest revision. So `rev_content/Foo/1234/` is about a page named `Foo/1234`.
   If a title ends in such a number (`User:Foo/20240501`), add `/0`.
2. **Colons in titles** are legal both inside mainspace (e.g.
   `Mission:_Impossible`, `Pride_and_Prejudice:_The_Wild_and_Wanton_Edition`,
   `Star_Trek:_The_Next_Generation`) and as namespace prefixes
   (`Talk:Photosynthesis`, `User:Foo`). MediaWiki interprets the prefix
   before the first `:` as a namespace **only if it matches a known
   namespace name on that wiki** — otherwise the whole thing stays in
   mainspace. We do not try to parse this, but pass the
   URL-decoded title straight to the MW Action API (`titles=` param)
   and use the canonical namespace + page_id it returns. The same is
   true for non-Latin-script wikis where namespace names are translated
   (e.g. `de:Diskussion:`, `ja:トーク:`).
3. **Trailing slash matters.** All URLs end with `/`. Requests without it are answered
   with a 301 to the URL with one.
4. **The `{version}` segment** can be `v1.0.0-beta` or `v1.0.0`.

## Error codes

| Status | Meaning |
|--------|---------|
| 200 | Success. For WhoColor also "still processing" and "vandalism", with `success: false` in the body |
| 301 | The slash at the end is missing |
| 400 | There is no such page or revision, or there is too much of it: more than 10,000 revisions for `window=full`, or more than 30 million tokens in the whole history |
| 404 | The path, `window` or `since` makes no sense: `{"Error": "Not found."}` |
| 408 | `rev_content` took more than 240 seconds. The work goes on |
| 429 | Too many requests (from nginx) |
| 500 | A bug: "Something went wrong on our side." There is more in the log |
| 503 | Wikipedia returned an error; or it told us to wait, and that would take more than 5 minutes; or more than 1000 pages are waiting: "There is too much to do. Please try again later." WhoColor says "still processing" in the last two cases |

The `success` boolean in the body is the *real* success indicator; status codes are
sometimes 200 even when `success: false`. Don't change this — the consumers depend on
it. In particular, the Dashboard asks again after a 200, but gives up after anything
else.

Errors look like this for `rev_content`,

```json
{"Error": "<message>"}
```

and like this for WhoColor:

```json
{"error": "<message>", "success": false, "rev_id": null, "page_title": "Barack_Obama"}
```

There is one more URL, `/healthz`, for checking whether the server runs:
`{"status": "ok", "version": "…", "storage_root": "…"}`.

## What is not served

(For PLAN.md §2 reasons. These endpoints exist in the original, but no consumer calls
them. Here, they return 404.)

- `/api/.../all_content/...`
- `/api/.../range_rev_content/...`
- `/api/.../rev_content/{title}/{start}/{end}/` (range form)
- `/api/.../rev_ids/...`
- `/edit_persistence/...`, `/api_editor/...`
- `/account/...`, `/admin/...`, `/contact/...`, `/download/...`
- `/sitemap.xml`, `/robots.txt`
- Browsable HTML for any endpoint — JSON only.

## Validation

- `scripts/reference_answers.py` compares the answers of a running server with what the
  original's own Python code would send. It was run with 2,852 requests for the 19 articles
  of the reference's tests, and for the same pages in the User namespace: rev_content with
  and without all properties, and WhoColor, for the latest and for older revisions,
  including rejected ones, with the whole history and with three different times in
  `since`. **There was no difference**, except for the HTML, which has its own checks
  (PLAN.md §4.6). For the User pages, the original was told to accept mass deletions as well
  (§9). For `since`, it was given the same part of the history as our server uses (§10).
- How much does it matter that `since` leaves out the earlier history? In 266 simulated
  courses in these articles, 99.84 % of 1,379,168 tokens had the same author as with the
  whole history, or nobody if they were older than the course. Two thirds of the rest is old
  text that somebody restored during the course.
- `scripts/compare_servers.py` asks two servers for the same pages, and compares the
  answers and the time they take. This is for production and this server, before and
  during the migration. They will not agree completely: production has analysed most
  pages with older versions of the algorithm (ALGORITHM.md §1).
