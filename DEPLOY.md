# Running it on Wikimedia Cloud

There is one program, `wikiwho-server`, behind nginx. It needs no database, and nothing
has to be prepared for a wiki or a page.

A small machine is enough. The program uses about 50 MB of memory at first. Its caches can
grow to 512 MB, and pages that are being analysed come on top of that. On disk, a million
revisions take about 80 MB.

## A new machine

You need access to the project `globaleducation` in
[Horizon](https://horizon.wikimedia.org/), with an SSH key.

1. **Launch the machine.** Horizon → Compute → Instances → Launch Instance:

   | Field | Value |
   |---|---|
   | Instance Name | e.g. `wikiwho-rs-1` |
   | Source | The latest Debian |
   | Flavor | `g3.cores4.ram8.disk20` |
   | Networks | The project's default |
   | Security Groups | `default`, `web` |
   | Key Pair | Your key |

   Paste [`deployment/wmcloud_setup.sh`](deployment/wmcloud_setup.sh) into Configuration →
   Customization Script. It runs when the machine starts for the first time, builds the
   server from the branch `main`, and starts it. To build another branch, write
   `export REPO_REF=some-branch` in the script's second line.

2. **Watch it.** This takes 5 to 10 minutes. You can log in once Puppet has run, which can
   take half an hour. Until then, you get `Permission denied (publickey)`.

   ```sh
   ssh -J <wikitech-username>@bastion.wmcloud.org debian@wikiwho-rs-1.globaleducation.eqiad1.wikimedia.cloud
   sudo tail -f /var/log/wikiwho-rs-setup.log
   ```

3. **Make it public.** Horizon → Network → Web Proxies → Add Web Proxy, with a hostname
   (e.g. `wikiwho-rs`, which becomes `wikiwho-rs.wmcloud.org`), the machine, `http` and
   port `80`.

4. **Try it.**

   ```sh
   curl https://wikiwho-rs.wmcloud.org/healthz
   curl 'https://wikiwho-rs.wmcloud.org/simple/api/v1.0.0-beta/rev_content/Photosynthesis/?o_rev_id=true'
   curl 'https://wikiwho-rs.wmcloud.org/en/whocolor/v1.0.0-beta/User:Example/0/'
   ```

   The first one shows whether the server runs, the others whether it can reach
   Wikipedia. Then compare it with production:

   ```sh
   scripts/compare_servers.py https://wikiwho-rs.wmcloud.org https://wikiwho-api.wmcloud.org \
       en 'Jesse Owens' Photosynthesis 'Splatoon 3'
   ```

5. **See whether it hears about hidden revisions:**

   ```sh
   sudo journalctl -u wikiwho-rs-server | grep mediawiki
   ls -l /var/lib/wikiwho-rs/storage/*.json
   ```

   There should be two files, `mediawiki.page-delete.json` and
   `mediawiki.revision-visibility-change.json`, that change every minute or so, and no
   warnings that repeat.

## A new version

From your own computer:

```sh
scripts/remote-deploy.sh                 # the latest version of main
scripts/remote-deploy.sh --ref some-sha  # any other
```

This logs in to the machine (`VPS_HOST`, by default
`wikiwho-rust.globaleducation.eqiad1.wikimedia.cloud`) as `WIKITECH_USER` (by default your
local user name) and runs `sudo wikiwho-redeploy` there, which pulls, builds, installs,
restarts and checks `/healthz`.

For about ten seconds, there is no answer (502), because the server completes what it has
begun before it stops. The Dashboard then shows articles without colors.

If `redeploy.sh` itself has changed, run it twice: the first time, it is still the old one.

**From the version of May 2026:** add `--wipe-storage` the first time, to get rid of the
old files. Nobody reads them any more. The ingest daemon is removed automatically. On that
machine, `wikiwho-redeploy` still is the old script when you run it for the first time,
and the clone has nothing but `main`. So log in, and get and run the new script instead:

```sh
ref=main  # or another branch
sudo runuser -u wikiwho -- git -C /home/wikiwho/wikiwho_rust fetch origin $ref
sudo runuser -u wikiwho -- git -C /home/wikiwho/wikiwho_rust checkout --detach FETCH_HEAD
sudo bash /home/wikiwho/wikiwho_rust/deployment/redeploy.sh --ref $ref --wipe-storage
```

## Before the Dashboard uses it

Two small changes in the Dashboard are described in [README.md](README.md): the domain, and
the start of the course. With both of them, there is nothing to prepare, except for articles
with more than 2000 revisions since then.

Without the start of the course, the whole history of a page is needed. Pages with a few
thousand revisions are ready within seconds when somebody asks for them for the first time.
The largest ones take minutes, and the Dashboard gives up after about three. So ask for the
pages that matter beforehand, one at a time, with one title per line in `titles.txt`:

```sh
while read -r title; do
    encoded=$(python3 -c 'import sys, urllib.parse as u; print(u.quote(sys.argv[1], ""))' "$title")
    curl -s -o /dev/null -w "%{http_code} %{time_total} $title\n" \
        "http://127.0.0.1:8088/en/api/v1.0.0-beta/rev_content/$encoded/0/"
done < titles.txt
```

A line that begins with 408 means that the page needs more than four minutes. The work goes
on, so just run it again later. The result stays on disk, and after that only new revisions
are fetched.

## Settings

They are in `/etc/systemd/system/wikiwho-rs-server.service`, which comes from
[`deployment/wikiwho-rs-server.service`](deployment/wikiwho-rs-server.service). Each new
version replaces that file. What you add with `sudo systemctl edit wikiwho-rs-server` is
kept.

| Variable | Default | |
|---|---|---|
| `WIKIWHO_USER_AGENT` | `wikiwho-rs/0.0.0` | Must say how to reach you, [according to Wikimedia](https://foundation.wikimedia.org/wiki/Policy:Wikimedia_Foundation_User-Agent_Policy), or there are only 10 requests per minute (see below). The service file has the address of this repository there |
| `WIKIWHO_STORAGE` | `./var/storage` | Directory for analysed articles |
| `WIKIWHO_BIND` | `127.0.0.1:8088` | Address to listen on |
| `WIKIWHO_MEMORY_MB` | 256 | For analysed pages, and the same again for answers |
| `WIKIWHO_TEXT_REQUESTS` | 3 | Blocks of texts to fetch at the same time from each wiki. Wikimedia recommends at most 3 |
| `WIKIWHO_COLOR_PATIENCE` | 25 | Seconds before a request for colors is told to try again. The Dashboard does that by itself |
| `WIKIWHO_DATA_PATIENCE` | 240 | The same for `rev_content`. If you change it, look at `proxy_read_timeout` in nginx, too |
| `WIKIWHO_API_URL` | `https://{lang}.wikipedia.org/w/api.php` | |
| `WIKIWHO_EVENTS_URL` | `https://stream.wikimedia.org/v2/stream/` | Where Wikimedia announces what was hidden. Empty: do not listen |
| `RUST_LOG` | `info` | `warn` if one line per request is too much |

How much room the pages may take, 10 GB, and how long they stay without new revisions, 180
days, is in [`deployment/wikiwho-rs-prune.service`](deployment/wikiwho-rs-prune.service)
(`MAX_MB`, `MAX_DAYS`). On a larger disk, use `sudo systemctl edit wikiwho-rs-prune`.

## How much Wikipedia allows

In 2026, Wikimedia introduced
[limits](https://www.mediawiki.org/wiki/Wikimedia_APIs/Rate_limits) for its APIs. In
December, they were:

| Who asks | Requests per minute |
|---|---|
| Nobody knows, because the user agent does not say how to reach them | 10 |
| Somebody who says that | 200 |
| The same, from Wikimedia Cloud | no limit, "for now" |

To show a page with colors takes two requests. The first time, there is another one for
every 50 revisions, and a few more. So the server works well on Wikimedia Cloud. Anywhere
else, it is good for trying things, and for a few people. When the limit is reached,
everybody has to wait for up to a minute, which the log shows as "too many requests".

## What can go wrong

| Symptom | What to do |
|---|---|
| nginx answers 502 | The server does not run: `sudo journalctl -u wikiwho-rs-server -n 50` |
| "too many requests, have to wait" in the log | See [above](#how-much-wikipedia-allows). Check that `WIKIWHO_USER_AGENT` says how to reach you |
| The disk is full | The pages should never need more than 10 GB. See whether `systemctl list-timers wikiwho-rs-prune.timer` and `sudo journalctl -u wikiwho-rs-prune` look right, or whether something else is large. Any or all pages can be deleted, they are only there to save time |
| The server was restarted because of its memory | `sudo journalctl -u wikiwho-rs-server \| grep -i oom`. It may use 6 GB (`MemoryMax` in the service file). The lines before that tell which pages were asked for |
| A page looks wrong | Delete its file, `<storage>/<wiki>/<page id / 1000>/<page id>.wwp`, and restart the server. If it still looks wrong, it is a bug: capture its history and compare with the original ([ALGORITHM.md](ALGORITHM.md) §9) |
| Warnings about a stream of events | We do not hear about hidden revisions. The server tries again by itself. If that takes longer than six days, it will analyse all pages again as they are asked for |
