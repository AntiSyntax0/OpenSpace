#!/usr/bin/env bash
# Run cargo while holding one of N global "slots" (default 2) so that parallel
# agents/terminals never run more than N cargo builds at once (OOM guard).
#
#   scripts/cargo-slot.sh build -p openspace-server
#
# Env: OPENSPACE_CARGO_SLOTS (default 2), CARGO_BUILD_JOBS (default 4).
set -u
SLOTS=${OPENSPACE_CARGO_SLOTS:-2}
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
LOCKDIR="$ROOT/.cargo-slots"
mkdir -p "$LOCKDIR"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
waited=0
while true; do
  for i in $(seq 1 "$SLOTS"); do
    exec 9>"$LOCKDIR/slot$i.lock"
    if flock -n 9; then
      [ "$waited" -eq 1 ] && echo "[cargo-slot] acquired slot $i" >&2
      cargo "$@"
      rc=$?
      flock -u 9
      exit $rc
    fi
    exec 9>&-
  done
  if [ "$waited" -eq 0 ]; then echo "[cargo-slot] all $SLOTS slots busy, waiting..." >&2; waited=1; fi
  sleep 3
done
