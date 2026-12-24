# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Autonomy posture (read this first)

**Claude is the primary developer of this project. Sage steers; Sage does not write Rust.** That changes how the development loop works compared to Sage's other repos:

- **The parity corpus is the human-equivalent code review.** Sage cannot read every diff and judge whether the algorithm is right. The parity corpus can. Build it before writing algorithm code, run it after every algorithm change, and treat "parity number went down" as a regression equivalent to a failing test.
- **Iterate autonomously between stop points.** Don't ask permission for routine development moves. Do narrate one sentence on what you're about to do before each substantive step (per the project-wide narration norm), and end each session with a one-line parity-status + next-step summary.
- **The metric is `(passing_tokens / total_tokens, passing_revisions / total_revisions, ms_per_revision_obama)`.** Each session's notes entry records these before → after.

### What does NOT require permission

These are pre-approved via `.claude/settings.json`; just do them:

- `cargo build / test / check / clippy / fmt / bench / doc` and `cargo run --bin <anything in this workspace>`
- Edits anywhere under `wikiwho_rust/` (this repo) including creating crates, modules, fixtures, scripts, notes
- Reading anywhere under `../wikiwho_api/` (the reference implementation — read-only, never edit)
- Reading anywhere under `../WikiEduDashboardTwo/` and `../impact-visualizer/` (consumer code, also read-only)
- `python3` / `pip install --user` for capture / analysis scripts kept under `scripts/`
- WebFetch / curl to `wikiwho-api.wmcloud.org`, `*.wikipedia.org`, `*.wikimedia.org`, `dumps.wikimedia.org`
- `git add / commit` (commits accumulate locally; pushing is a separate gate)
- `git status / diff / log / branch / checkout / merge` within this repo

### What DOES require permission (always stop and ask)

- **Scope changes.** Adding endpoints not in API.md, changing the wire format, adding a new consumer, dropping a load-bearing constraint, choosing a different storage format. The plan documents the agreed scope; widening it is Sage's call.
- **Forks the plan didn't anticipate.** The "Resolved" stamps in PLAN.md / ALGORITHM.md / STORAGE.md close out the documented either/ors. Anything new — a third diff algorithm option, a different on-disk magic-number scheme, a new vandalism heuristic — gets queued in `notes/decisions-needed.md` and surfaced at the next interaction.
- **Anything destructive or externally visible.** `git push`, `cargo publish`, `cargo install` of system tools, deploying to Wikimedia Cloud, hitting the *production* wikiwho-api beyond read-only captures, modifying anything under `../wikiwho_api/` or other sibling repos, force-pushes, rewriting history.
- **Anything that would write to production Wikipedia.** This project only *reads* Wikipedia data. If you ever find yourself reaching for an authenticated MW write endpoint, you've gone wrong — stop.

### Resolved decisions (don't revisit without surfacing first)

The plan documents several option-without-pick situations. These are now closed; the rationale and bail-out conditions live at the linked locations:

| Decision | Pick | Where it's stamped |
|---|---|---|
| Implementation language | Rust (Go as bail-out, never Python) | PLAN.md §3 |
| Which algorithm | Exactly what the reference does at commit `9f640ce` (September 2026). Changed 2026-12-24: it was a port of Python's `difflib.Differ`, which the reference itself gave up in June 2026. One exception, by Sage's decision: in pages that are not articles, mass deletions are not vandalism | ALGORITHM.md §1 and §2 + notes/decisions-needed.md (2026-12-24) |
| WhoColor HTML source | MW Action API `action=parse&oldid={rev_id}&prop=text` (Option A revised 2026-05-24). Original Parsoid choice walked back after the first WMCloud deploy surfaced a 97% span-coverage gap. Changed 2026-12-24: the tokens are found in this HTML, instead of having MediaWiki render wikitext with spans, which took 11 to 12 seconds for long articles. | PLAN.md §4.6 + notes/decisions-needed.md (2026-05-24 and 2026-12-24 entries) |
| Hash-table persistence | The lists of all paragraphs and sentences are stored, and the tables are made from them. Changed 2026-12-24: it was "Strategy B", tables on disk | STORAGE.md §3 |

If a parity failure or perf wall makes one of these no longer the right pick, add an entry to `notes/decisions-needed.md` and stop. Don't silently switch.

### Session log and decision queue

Every working session writes a short note to `notes/YYYY-MM-DD-<topic>.md`:

- One-sentence framing of what was attempted
- Parity numbers before → after (or "N/A: no algorithm changes")
- New crates / files created
- Anything queued to `notes/decisions-needed.md`
- One sentence on the next session's likely starting point

`notes/decisions-needed.md` is an append-only queue of forks that need Sage's call. Each entry: brief context, the candidate options, the recommendation, and a "blocking" / "non-blocking" tag. Sage's next interaction starts by reading this file.

### Quality bar

- **Algorithm code: parity-or-die.** A change that lowers the parity number is a regression. If a refactor is correct but Myers tie-breaking shifts one fixture by a single token, that's worth investigating — don't accept regressions for cleanliness.
- **Non-algorithm code: clippy clean, tests pass, no `unwrap()` in non-test code without a comment justifying it.** Standard Rust hygiene.
- **No premature abstraction.** PLAN.md proposes a 6-crate workspace; create each crate when there's enough code to justify it, not before. The algorithm crate goes first and may live alone for weeks.
- **Don't write new `.md` docs unless they're load-bearing for future sessions.** Notes go in `notes/`. Updates to the existing five docs (`PLAN.md`, `ALGORITHM.md`, `API.md`, `STORAGE.md`, this file) are fine when warranted.

### Commits and PRs

- Commit liberally as work progresses. Use conventional-commit-ish subjects under 70 chars. Body explains *why* when the diff doesn't.
- **Never push without being asked.** Local commits are fine; remote isn't.
- Don't open PRs unless asked. There may not even be a remote configured at first.
- Include `Co-Authored-By: Claude Opus 4.7 (1M context) <noreply@anthropic.com>` in commit message bodies.

## Repository status

Active implementation. **Always read the newest file under `notes/` before starting work** — it captures parity numbers, work in flight, queued decisions, and the next session's recommended starting point. Each session ends with a fresh `notes/YYYY-MM-DD-<topic>.md` entry; the chain plus `git log` is the project's running narrative.

`git log --oneline | head` gives the high-level trajectory at a glance.

### Parallel workstreams

The main development thread (this `CLAUDE.md`'s posture) drives algorithm / storage / server work. A second workstream — **growing the parity corpus** — is parallelizable and runs from a different work queue:

- **Queue file:** `notes/parity-corpus-wishlist.md` with rough-priority-ordered article entries and a playbook for capture → reference_dump → validate → commit.
- **Scope:** the corpus agent should touch only the wishlist file, `notes/decisions-needed.md`, captured fixtures (gitignored), and rarely `scripts/*.py`. It must **not** touch crates under `crates/` — if a fixture exposes a port bug or design fork, the corpus agent files an entry in `notes/decisions-needed.md` for the main thread to pick up.
- **Coordination:** the wishlist's `claimed-<tag>` status entries are how multiple corpus agents avoid double-processing. The main thread can ignore the wishlist's churn entirely.

## What this project is

A from-scratch rewrite of [WikiWho](https://wikiwho-api.wmcloud.org/) — a per-token authorship attribution service for Wikipedia articles — that backs four production consumers: the Wiki Education Dashboard's ArticleViewer, the Impact Visualizer, the WhoWroteThat gadget (Wikimedia), and XTools' Authorship + Blame tools (Wikimedia). The current production implementation lives at `../wikiwho_api` (Django 1.11 / Python 2-3 hybrid / Celery / RabbitMQ / Memcached / Postgres / ~7 TB of gzipped pickles across three Cinder volumes on Wikimedia Cloud). The rewrite is a single Rust program that analyses pages when somebody asks for them, in all namespaces, and keeps one small file per article.

## Reading order for the strategy docs

The four design docs cross-reference each other heavily; reading any one in isolation leaves load-bearing context missing.

1. **README.md** — what it is, how to run it, how fast and how small it is, what was checked and what was not
2. **PLAN.md** — scope, architecture, migration, risks, *resolved* language + HTML-source decisions
3. **ALGORITHM.md** — which version of the reference counts, what it does, how we compute the same thing, and how to compare. Parity with the reference is *the* load-bearing constraint.
4. **API.md** — wire format the rewrite must serve identically
5. **STORAGE.md** — the format of the files

DEPLOY.md is for running it on Wikimedia Cloud.

## Source-of-truth pointers (outside this directory)

"The reference" in the docs means the Python code at <https://github.com/wikimedia/WikiWho>, in the version given in ALGORITHM.md §1. The service around it was at <https://github.com/wikimedia/wikiwho_api>, which contains the algorithm as a submodule in `lib/WikiWho`, and has moved to <https://gitlab.wikimedia.org/repos/modtools/wikiwho_api/>. The hot files:

- `../wikiwho_api/lib/WikiWho/WikiWho/wikiwho.py` — the core algorithm
- `../wikiwho_api/lib/WikiWho/WikiWho/utils.py` — tokenizer (regex-based)
- `../wikiwho_api/wikiwho/wikiwho_simple.py` — response builders that shape the wire format
- `../wikiwho_api/api/handler.py` — MW Action API client, paging, 429/Retry-After handling
- `../wikiwho_api/whocolor/handler.py` — has MediaWiki render the wikitext with the spans of <https://github.com/wikimedia/WhoColor>

Downstream consumers (read-only — these are who must keep working byte-for-byte after cutover):

- `../WikiEduDashboardTwo/app/assets/javascripts/components/common/ArticleViewer/` (the domain of the service is in `authorship/AuthorshipURLBuilder.js`)
- `../impact-visualizer/lib/wiki_who_api.rb` + `app/services/{article_token_service,timepoint_service}.rb`
- WhoWroteThat lives at gerrit.wikimedia.org/r/wikipedia/gadgets/WhoWroteThat (not checked out locally)
- XTools lives at github.com/wikimedia/xtools; the only call site is `src/Repository/AuthorshipRepository.php::getData()`. Calls endpoint (2) or (3) from API.md with `?o_rev_id={true|false}&editor=true&token_id=false&out=false&in=false` (a strict subset of Dashboard's params).

## Load-bearing constraints (do not let these drift)

These are decisions only discoverable by reading hundreds of pages of docs and Python; the bug class is silent downstream breakage, not loud test failures.

- **Token-for-token algorithmic parity** with the Python reference, validated with `wikiwho-parity` on real and random histories (ALGORITHM.md §9). Without parity, Impact Visualizer word counts and Dashboard token coloring silently produce wrong output.
- **Tokenization exactly as by the regexes** in `WikiWho/utils.py` (written by hand for speed, in `split.rs`). Any tokenizer drift shifts every downstream `token_id`.
- **Text is lowercased before tokenization**, as Python does it. All token strings in output JSON are lowercase, even proper nouns. Deliberate.
- **Identical wire format** on the endpoints in API.md §1–8, including curiosities like `revisions` being a list-of-single-key-objects in `rev_content` responses, and the `success` boolean in the body being the real success indicator while HTTP status is often 200 even on `success: false`.
- **Hash table state (`paragraphs_ht` / `sentences_ht`) must persist across updates** (STORAGE.md §3: they are made from the lists of all paragraphs and sentences that ever existed). Rebuilding on demand from only the previous revision is wrong.
- **`{lang}` is a wiki code, not an i18n setting.** Drop Django's `i18n_patterns` machinery; just put it in the path.

## Crates

- `wikiwho-attribute` — the algorithm (no HTTP, no storage; testable in isolation)
- `wikiwho-storage` — the format of the files
- `wikiwho-mwclient` — MW Action API client, and an imitation of the API for tests
- `wikiwho-whocolor` — finds the tokens in the HTML of a page
- `wikiwho-server` — axum HTTP service, and the listener for hidden and deleted revisions
- `wikiwho-parity` — comparison with the reference

There is no ingest of dumps or edits (notes/decisions-needed.md, 2026-12-24).

## Operational context

The current production service runs on a 24-core / 122 GB / 5 TB Wikimedia Cloud VPS (`../wikiwho_api/WIKIMEDIA_VPS_SETUP.md`). The rewrite will deploy to Wikimedia Cloud (DEPLOY.md). Replica DB access is available there, but not used (PLAN.md §4.5). The replicas do NOT expose revision text; the Action API is the only content source.

Cutover can go consumer by consumer, because nothing has to be imported (PLAN.md §6). The current service stays up until the last one has moved.
