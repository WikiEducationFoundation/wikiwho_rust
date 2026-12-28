# 2026-12-28 — On Wikimedia Cloud, and ready to run on its own

**Goal:** settle the open decisions, merge and deploy the new implementation, and make sure that
the server can run for a long time without anybody looking after it.

**Parity:** no algorithm changes. Measured again here before merging: 4,189 / 4,189 revisions and
160,554 / 160,554 tokens of the 19 real articles, and 89,926 / 89,926 revisions of 3,560 new random
pages (`scripts/reference_fuzz.py --seed 20261228`, 40 s).

**Done:**

- Sage agreed to all open decisions (`decisions-needed.md`). PR #2 is merged.
- `wikiwho-rs.wmcloud.org` runs the new version. What was there before (program, settings, storage)
  is in `/var/backups/wikiwho-rs-may2026` on that machine.
- **Fixed: all pages were forgotten once a minute.** Wikimedia's proxy ends connections after 60 s
  without an event, and `mediawiki.revision-visibility-change` had only two in half an hour. So there
  never was an event id to go on from, and each connection counted as the first one. Now the time
  when we began to listen is kept, and `?since=` asks for the rest. That has to be an ISO date:
  the streams accept milliseconds, too, but then begin a week or two ago.
- **For running unattended:** `wikiwho-rs-prune.timer` makes room every hour (180 days, 10 GB), and
  the server is restarted if it needs more than 6 GB of memory. Tried with made-up files, and with a
  small service on that machine that used too much memory.

**Compared with production,** 178 random articles of en, es, de, fr and simple, colors, in seconds:

| | New | Production |
|---|---:|---:|
| First request, median / 95 % | 1.33 / 4.95 | 6.08 / 27.36 |
| Again, median / 95 % | 0.47 / 0.73 | 5.54 / 18.77 |

90.9 % of 870,522 tokens have the same origin. 98.9 % of the 215,079 words that production colors are
colored in the same way. In the five pages with low numbers that I looked into, nearly all of the
rest is markup that production's spans have broken, so that `|` or `</center>` show up as text.

First requests for whole histories, in seconds: Photosynthesis (5,522 revisions) 16 to 86, Jesse Owens
(6,512) 54 to 90, Schizophrenia (10,220) 59 to 178. With `since=2026-08-20`, Climate change took 3 to 4.

**The plan (Sage):** the Dashboard is going to use this server. Who Wrote That and other tools stay
with the original one. So this is not a test server any more, and each deployment is one for users.

**Still open:**

- Nobody is told if the server is down. Something outside should ask for `/healthz`.
- WikiEduDashboard#7410 (`since`) is a draft, and the domain in the Dashboard has to be changed.
- Many real users at once, and more than a day of running.

**Next session likely starts with:** looking at `journalctl -u wikiwho-rs-server` and
`-u wikiwho-rs-prune` after some days, and the change in the Dashboard.
