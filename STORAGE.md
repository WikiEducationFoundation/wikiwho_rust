# Storage

What the server keeps on disk, and why it is so little. The code is in
`crates/wikiwho-storage`.

## 1. What is stored

```
<root>/
  en/
    46/
      46827.wwp                              the article with page id 46827
  mediawiki.page-delete.json                 where we are in a stream of events
  mediawiki.revision-visibility-change.json
```

There is **one file for each article that somebody asked for**. It holds everything
there is to know about its history, for all revisions: who wrote each word, and when
it was removed and brought back. Its name is made of the wiki, the page id divided
by 1000, and the page id.

**All of this can be computed again.** Any file may be deleted at any time, even
while the server is running, and so may the whole directory. The next request
fetches the page again. So there is no need for backups or migrations.

**Room is made automatically.** Every hour, `wikiwho-rs-prune.timer` runs
[`deployment/prune-storage.sh`](deployment/prune-storage.sh). It deletes pages that have
had no new revisions for 180 days, and if the others need more than 10 GB, those without
new revisions for the longest time. This goes by when a file was last written, because
nobody writes down when it was last read.

These things are not on disk:

- **Wikitext.** It is only needed to analyse a revision for the first time.
- **Pages that are not articles**, such as sandboxes, drafts and talk pages. Their
  analyses are kept in memory only, and go away when that is full ([API.md](API.md)
  §9).
- **Rendered HTML and answers.** An answer is kept in memory, and used again for ten
  minutes at most.

## 2. Size

The 19 articles of the reference's own tests, which have 4,189 revisions:

| | Bytes | Per revision |
|---|---:|---:|
| Like production: the reference's Python objects, pickled and gzipped | 2,967,430 | 708 |
| The spike of May 2026: seven files per page, zstd | 2,308,909 | 551 |
| **Now: one file per page** | **340,955** | **81** |

So this takes 8.7 times less than the format of production, and 6.8 times less than
the spike. File systems hand out blocks of 4 KB, so for tiny pages the difference is
smaller, but it is one file instead of seven.

The longer the history, the less there is per revision, because what counts is how
much of the text changed. A synthetic page with 30,000 revisions of 147 KB each (a
stand-in for Barack Obama) takes 644 KB, or 22 bytes per revision. Production has
20.6 MB for the 28,417 revisions of Adolf Hitler (see below). Those texts are real
and change in other ways, so this only shows the order of magnitude.

What production needs was measured on one of its three volumes in May 2026:

| | Articles | Bytes | Per article |
|---|---:|---:|---:|
| en | 8,178,631 | 1.88 TB | 224 KB |
| cy | 287,917 | 17.8 GB | 60 KB |
| he | 416,104 | 17.5 GB | 41 KB |
| bg | 314,555 | 8.2 GB | 25 KB |
| da | 323,975 | 6.8 GB | 20 KB |
| ku | 94,086 | 0.84 GB | 8.8 KB |
| ur | 1,291,110 | 6.6 GB | 5.0 KB |

All languages together take about 7 TB, with 0.4 to 0.7 KB per revision for large
articles: 2.7 MB for Photosynthesis (5,495 revisions), 2.3 MB for Jesse Owens
(6,461), 13.4 MB for Paris (20,453), 20.6 MB for Adolf Hitler (28,417).

If the ratio of 8.7 is true for all of them, the same articles would take less than 1
TB. **But we do not store all of them.** Production has to, because it cannot analyse
a page while somebody waits. We can, so only the articles that somebody asks for take
any space.

## 3. The idea

A revision differs from the previous one in a few places. The page, as the analyzer
leaves it (`Page` in `wikiwho-attribute`), is made accordingly:

- Each **revision** is a list of paragraphs. We store what changed compared with the
  previous revision: how many paragraphs at the start and the end are the same, and
  which ones are in between.
- Each **paragraph** is a list of sentences. When somebody edits a paragraph, the new
  one is stored as an edit of the old one.
- Each **sentence** is a list of tokens, and is stored in the same way.
- Each **token** is a string.

All of them are numbered in order of creation and never change. Everything else
follows from that:

- The *origin* of a token follows from its number, because we know how many tokens
  there were after each revision.
- When it was *removed and brought back* is found out by going through the changes
  once. That takes 2 ms for a page with 1,000 revisions of 145 KB, and 30 ms for one
  with 30,000.
- What the reference calls `paragraphs_ht` and `sentences_ht`, the tables of all
  paragraphs and sentences that ever existed, which are needed to analyse the next
  revision, are made from the lists when needed. This takes milliseconds, too.

Production stores the results instead: for each token, the lists of revisions that
removed it and brought it back, and all tables. The spike did the same, in a better
format.

## 4. The format

A file starts with the four bytes `WWP\x01`. The last one is the version. The rest is
one zstd frame, with a checksum. Numbers are written seven bits at a time, the least
significant ones first, with the high bit set in all bytes but the last (*varint*).
Where numbers can be negative, 0, -1, 1, -2… are written as 0, 1, 2, 3… (*zigzag*).

Inside of the frame there are 15 columns, each preceded by its length in bytes:

| # | Column | For each | Content |
|--:|---|---|---|
| 1 | counts | page | Number of revisions, paragraphs, sentences; length of the latest text in code points; then the numbers of the sentences that were restored in part ([ALGORITHM.md](ALGORITHM.md) §4), as differences |
| 2 | tokens | token | The string, followed by a line break |
| 3 | names | editor | The name, followed by a line break |
| 4 | user ids | editor | The user id plus one, or 0 if unknown |
| 5 | revision operations | accepted revision | Number of paragraphs that are the same at the start, then the rest as an edit of the previous revision's list (see below) |
| 6 | paragraph bases | paragraph | Which paragraph it is an edit of |
| 7 | paragraph operations | paragraph | The edit |
| 8 | sentence bases | sentence | Which sentence it is an edit of |
| 9 | sentence operations | sentence | The edit |
| 10 | editors | revision | 0 for a new editor, otherwise the place in the list of editors in order of their latest edits, beginning with 1 |
| 11 | new tokens | revision | How many tokens it created |
| 12 | rejected | rejected revision | Its distance from the last rejected one, or from the first revision, and 8 bytes: XXH3 of the text |
| 13 | revision ids | revision | Zigzag difference from the previous one |
| 14 | timestamps | revision | The same, in seconds |
| 15 | paragraph hashes | paragraph | 2 bytes of a hash of the exact text, which tells apart paragraphs that only differ in white space |

An **edit** walks along the old list, the *base*, with these operations. Each is a
varint with the kind in the lowest two bits and the number *n* in the others:

| Kind | | Meaning |
|--:|---|---|
| 0 | `COPY n` | Take the next *n* items of the base. With *n* = 0: take the rest, and stop |
| 1 | `SKIP n` | Pass over the next *n* items of the base |
| 2 | `NEW n` | *n* items that were never used before. They have the next numbers |
| 3 | `OLD n` | *n* items with consecutive numbers. A zigzag number follows: how far the first one is from the end of the last run of this kind |

If `NEW` follows `SKIP`, the new items probably replace the old ones, one by one. So
each is expected to be an edit of the item it replaces, and those that replace nothing
are expected to have no base. If that is true, the column of bases has a 0. Otherwise
it has a 1 if there is no base, or else one plus the distance to the base.

`codec.rs` and `lists.rs` are the complete specification. A reader for another
language would take about 200 lines.

## 5. Reading and writing

To answer a request, the whole file is read. For a page with 1,000 revisions of 145 KB
that takes 2 ms, and 54 ms for one with 30,000. Afterwards the page stays in memory
for a while.

When a page has new revisions, they are added to the page in memory, and the whole
file is written anew: first under another name, then renamed. So there is always a
complete file. Writing happens in the background, one file after the other, because
compressing takes longer than everything else (300 ms for the largest pages). Nobody
has to wait for it. When the server is told to stop, it finishes writing first.

We do not wait until the data has reached the disk. If the machine crashes, a file can
be damaged. The checksum tells, and the page is analysed again.

Only one server may use a directory at a time.

## 6. Hidden revisions

When administrators hide a revision, or delete a page, its content has to disappear
here as well. The server listens to two streams of events from Wikimedia, and deletes
the file of each page that is mentioned. The next request analyses the page again,
without the hidden revision. This is what the original does, too.

For each stream there is a small JSON file with the place where we are, so that nothing
is missed when the server is restarted. Until there is a first event, that is just the time
when we began to listen: Wikimedia ends connections after a minute of silence, and hidden
revisions are often rarer than that. Wikimedia keeps events for about a week. If the
server was off for longer (six days, to be on the safe side), it could have missed
something. Then it ignores all files that are older than the time from which on it has
heard everything, and pages are analysed again as they are asked for.

## 7. Changing the format

Raise the last byte of `MAGIC` in `codec.rs`. Files of any other version are ignored,
with a warning in the log, and replaced when somebody asks for the page. There is no
need to convert them. This is also the way to go when the algorithm changes.

## 8. What was here before

The previous version of this document described a directory for each page, with files
that were to be mapped into memory, a log for new revisions, and nightly compaction.
The spike implemented a part of that. What we have now is simpler, and
smaller by a factor of 6.8, for one reason: it is so fast to analyse and to load a
page that nothing needs to be prepared.

- *Mapping into memory* saves reading what is not needed. Files are now so small that
  this makes no difference.
- *A log* saves rewriting a large file for each edit. We do not follow every edit, only
  those of pages that somebody looks at, and the files are small.
- *Tables on disk* ("Strategy B") are not needed, because the lists contain them.
