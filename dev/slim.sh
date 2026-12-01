#!/bin/sh
# Shrinks `target` without losing the next build's head start (ADR-0079).
#
# Deletes what grows without bound and is cheap to recreate:
#   - incremental caches of our crates (each edit leaves another session behind);
#   - release builds and installers (`pnpm installers` rebuilds them);
# Keeps: dependencies (libwebrtc download and its bindings take the longest to rebuild) and
# `target/camp-data` — the dev server's data.
#
# `sh dev/slim.sh`        — the above
# `sh dev/slim.sh --all`  — also drop dependencies (next build is a cold one), still keep camp-data
set -eu
cd "$(dirname "$0")/.."

size() { du -sh target 2>/dev/null | cut -f1 || echo 0; }
[ -d target ] || { echo "no target, nothing to do"; exit 0; }
before=$(size)

for dir in target/*/incremental target/*/*/incremental; do
    [ -d "$dir" ] && rm -rf "$dir"
done
rm -rf target/release target/pack target/x86_64-unknown-linux-musl

if [ "${1:-}" = "--all" ]; then
    for dir in target/*; do
        [ "$dir" = target/camp-data ] && continue
        rm -rf "$dir"
    done
fi

echo "target: $before -> $(size)"
