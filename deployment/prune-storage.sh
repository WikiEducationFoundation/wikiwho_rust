#!/usr/bin/env bash
# prune-storage.sh — keep the analysed pages from filling the disk.
#
# Every page can be analysed again when somebody asks for it, so any file may
# go at any time, even while the server is running (STORAGE.md §1). This
# deletes, in this order:
#   1. what a crash left behind while a page was being written,
#   2. pages that have had no new revisions for MAX_DAYS,
#   3. those without new revisions for the longest time, until the rest needs
#      no more than MAX_MB on disk.
#
# wikiwho-rs-prune.timer runs it every hour. By hand, with other limits:
#   sudo runuser -u wikiwho -- env MAX_MB=5000 wikiwho-prune

set -euo pipefail

STORAGE_DIR="${STORAGE_DIR:-/var/lib/wikiwho-rs/storage}"
MAX_DAYS="${MAX_DAYS:-180}"
MAX_MB="${MAX_MB:-10000}"

for limit in "${MAX_DAYS}" "${MAX_MB}"; do
    if ! [[ "${limit}" =~ ^[1-9][0-9]*$ ]]; then
        echo "MAX_DAYS and MAX_MB must be positive whole numbers, not '${limit}'" >&2
        exit 2
    fi
done
if [[ ! -d "${STORAGE_DIR}" ]]; then
    echo "there is no directory ${STORAGE_DIR}" >&2
    exit 1
fi

# Only <wiki>/<number>/<page id>.wwp, so never the places in the streams of events.
# The server may remove files while we look.
pages() {
    find "${STORAGE_DIR}" -ignore_readdir_race -mindepth 3 -maxdepth 3 -type f -name '*.wwp' "$@"
}

find "${STORAGE_DIR}" -ignore_readdir_race -mindepth 3 -maxdepth 3 -type f -name '.tmp*' -mmin +1440 -delete
old=$(pages -mmin "+$((MAX_DAYS * 1440))" -print -delete | wc -l)

# %b is what a file needs on disk, in blocks of 512 bytes. Newest first.
excess=$(pages -printf '%T@ %b %p\n' | sort -rn |
    awk -v max="$((MAX_MB * 2048))" '{ used += $2; if (used > max) { sub(/^[^ ]+ [^ ]+ /, ""); print } }' |
    xargs -r -d '\n' rm -fv -- | wc -l)

read -r count blocks < <(pages -printf '%b\n' | awk '{ blocks += $1 } END { print NR, blocks + 0 }')
echo "deleted ${old} old pages and ${excess} to make room, kept ${count} with $((blocks / 2048)) MB"
