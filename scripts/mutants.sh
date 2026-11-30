#!/bin/sh
# Changes the core's code in small ways and checks that a unit test notices each one (cargo-mutants). Slow; run it on
# the files a change touched:  scripts/mutants.sh core/src/macros.rs …   (no argument: the whole core)
set -eu
cd "$(dirname "$0")/.."
command -v cargo-mutants >/dev/null || { echo "cargo install --locked cargo-mutants" >&2; exit 1; }
set -- ${@+"$@"}
files=""
for f in "$@"; do files="$files --file $f"; done
# shellcheck disable=SC2086
exec cargo mutants -p ht-core -o .build/mutants $files
