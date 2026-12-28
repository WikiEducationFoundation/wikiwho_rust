#!/usr/bin/env bash
# redeploy.sh — single-command redeploy of the latest code on a
# wikiwho-rust VPS. Run on the VPS as root (sudo).
#
# Pulls main (or a named ref), rebuilds the release binary, swaps it
# into /usr/local/bin, restarts the systemd unit, and verifies that
# /healthz responds. Idempotent.
#
# Usage:
#   sudo wikiwho-redeploy                 # pull main, rebuild, restart
#   sudo wikiwho-redeploy --ref some-sha  # check out a specific commit
#   sudo wikiwho-redeploy --wipe-storage  # also rm -rf the storage tree
#                                         # (articles are analysed again
#                                         # when somebody asks for them)
#
# The script self-installs a symlink at /usr/local/bin/wikiwho-redeploy
# on first run, so future invocations need only `sudo wikiwho-redeploy`.

set -euo pipefail

REPO_DIR="${REPO_DIR:-/home/wikiwho/wikiwho_rust}"
WIKIWHO_USER="${WIKIWHO_USER:-wikiwho}"
WIKIWHO_HOME="${WIKIWHO_HOME:-/home/${WIKIWHO_USER}}"
CARGO="${WIKIWHO_HOME}/.cargo/bin/cargo"
STORAGE_DIR="${STORAGE_DIR:-/var/lib/wikiwho-rs/storage}"

WIPE_STORAGE=0
REF=""

usage() {
    cat <<EOF
Usage: sudo wikiwho-redeploy [--wipe-storage] [--ref <branch-or-sha>]

Options:
  --wipe-storage     Stop the service, remove everything under
                     ${STORAGE_DIR}, then start it again. Needed
                     once to get rid of the files of the version with
                     an ingest daemon, which nobody reads any more.
  --ref <ref>        Check out a specific git ref before building
                     (default: hard reset to origin/main).
  -h, --help         Show this help.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --wipe-storage) WIPE_STORAGE=1; shift ;;
        --ref) REF="${2:?--ref needs a value}"; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown argument: $1" >&2; usage; exit 2 ;;
    esac
done

if [[ "${EUID}" -ne 0 ]]; then
    echo "must be run as root (use sudo)" >&2
    exit 1
fi

echo "=== wikiwho-redeploy @ $(date -u +%FT%TZ) ==="
echo "REPO_DIR=${REPO_DIR}"
[[ -n "${REF}" ]] && echo "REF=${REF}"
[[ "${WIPE_STORAGE}" = "1" ]] && echo "WIPE_STORAGE=1"

# --- Self-install symlink so future runs are `sudo wikiwho-redeploy` ---
TARGET_LINK=/usr/local/bin/wikiwho-redeploy
DESIRED_TARGET="${REPO_DIR}/deployment/redeploy.sh"
if [[ "$(readlink -f "${TARGET_LINK}" 2>/dev/null || true)" != "${DESIRED_TARGET}" ]]; then
    ln -sf "${DESIRED_TARGET}" "${TARGET_LINK}"
    echo "installed symlink: ${TARGET_LINK} -> ${DESIRED_TARGET}"
fi

# --- Pull ---
echo "--- pulling latest code ---"
# Until December 2026 the setup cloned only the last commit of main. Get the rest,
# so that --ref can be any branch or commit.
runuser -u "${WIKIWHO_USER}" -- git -C "${REPO_DIR}" remote set-branches origin '*'
if [[ -f "${REPO_DIR}/.git/shallow" ]]; then
    runuser -u "${WIKIWHO_USER}" -- git -C "${REPO_DIR}" fetch --unshallow origin
fi
runuser -u "${WIKIWHO_USER}" -- git -C "${REPO_DIR}" fetch --tags origin
if [[ -n "${REF}" ]]; then
    runuser -u "${WIKIWHO_USER}" -- git -C "${REPO_DIR}" checkout "${REF}"
    # Fast-forward if REF is a branch; harmless on a detached HEAD ref.
    runuser -u "${WIKIWHO_USER}" -- git -C "${REPO_DIR}" pull --ff-only || true
else
    runuser -u "${WIKIWHO_USER}" -- git -C "${REPO_DIR}" checkout main
    runuser -u "${WIKIWHO_USER}" -- git -C "${REPO_DIR}" reset --hard origin/main
fi
HEAD_SHA=$(runuser -u "${WIKIWHO_USER}" -- git -C "${REPO_DIR}" rev-parse --short HEAD)
HEAD_SUBJECT=$(runuser -u "${WIKIWHO_USER}" -- git -C "${REPO_DIR}" log -1 --format='%s')
echo "HEAD now at ${HEAD_SHA}: ${HEAD_SUBJECT}"

# --- Build ---
echo "--- building the release binary (may take a few minutes) ---"
runuser -u "${WIKIWHO_USER}" -- "${CARGO}" build --release \
    --manifest-path "${REPO_DIR}/Cargo.toml" \
    --bin wikiwho-server

# --- Install (overwrites running-process executable; safe on Linux) ---
echo "--- installing the binary ---"
install -m 0755 "${REPO_DIR}/target/release/wikiwho-server" /usr/local/bin/wikiwho-server

# Until December 2026 there was also an ingest daemon.
if [[ -e /etc/systemd/system/wikiwho-rs-ingest.service ]]; then
    systemctl disable --now wikiwho-rs-ingest || true
    rm -f /etc/systemd/system/wikiwho-rs-ingest.service /usr/local/bin/ingest
    echo "removed the ingest daemon"
fi

# Pick up any changes to the systemd unit or nginx that shipped in the new code.
install -m 0644 "${REPO_DIR}/deployment/wikiwho-rs-server.service" /etc/systemd/system/wikiwho-rs-server.service
install -m 0644 "${REPO_DIR}/deployment/wikiwho-rs-prune.service" /etc/systemd/system/wikiwho-rs-prune.service
install -m 0644 "${REPO_DIR}/deployment/wikiwho-rs-prune.timer" /etc/systemd/system/wikiwho-rs-prune.timer
install -m 0755 "${REPO_DIR}/deployment/prune-storage.sh" /usr/local/bin/wikiwho-prune
install -b -m 0644 "${REPO_DIR}/deployment/nginx-site.conf" /etc/nginx/sites-available/wikiwho-rs
systemctl daemon-reload
systemctl enable --now wikiwho-rs-prune.timer
nginx -t && systemctl reload nginx

# --- Restart (optionally wipe storage first) ---
if [[ "${WIPE_STORAGE}" = "1" ]]; then
    echo "--- wiping storage at ${STORAGE_DIR} ---"
    systemctl stop wikiwho-rs-server
    rm -rf "${STORAGE_DIR:?}"/*
    systemctl start wikiwho-rs-server
else
    echo "--- restarting the service ---"
    systemctl restart wikiwho-rs-server
fi

# --- Verify ---
sleep 1
echo "--- healthz ---"
if ! curl -fsS --max-time 5 http://127.0.0.1/healthz; then
    echo
    echo "healthz failed; check 'sudo journalctl -u wikiwho-rs-server -n 50'" >&2
    exit 3
fi
echo

echo "--- service status ---"
systemctl --no-pager --lines=0 status wikiwho-rs-server || true

echo
echo "=== redeploy complete @ $(date -u +%FT%TZ) — running ${HEAD_SHA} ==="
