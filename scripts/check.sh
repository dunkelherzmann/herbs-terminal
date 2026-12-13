#!/bin/sh
# Builds, lints and unit-tests the current commit on the Mac, Linux and Windows machines before it's merged, and scans
# for leaked secrets and known vulnerabilities. GitHub Actions does the same on its own runners; the feature tests
# (parity/tests/run.py) drive real windows and are run on their own.
#
#   scripts/check.sh            every machine
#   scripts/check.sh mac linux  only those
#
# Linux and Windows are reached through Master Control (mc-exec), by the names linux and windows, or HT_LINUX_HOST and
# HT_WINDOWS_HOST (from the environment or an untracked scripts/hosts.env). They test the last commit, sent as files.
# One line per machine; logs go to .build/check/<machine>.log. Exits non-zero if any failed.
set -u
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT" || exit 2
[ -f scripts/hosts.env ] && . scripts/hosts.env
LINUX="${HT_LINUX_HOST:-linux}" WINDOWS="${HT_WINDOWS_HOST:-windows}"
LOGS="$ROOT/.build/check"
mkdir -p "$LOGS"
rm -f "$LOGS"/*.status "$LOGS"/*.log
MACHINES="${*:-mac linux windows}"
# A machine marked down (`slot.py down`, from the agent queue's crew-slots.json: dunkelherzmann's rule, when a machine stops
# answering, reroute and don't hold work for it) isn't run: its line reads "<machine>: skipped (down), owed", and
# `slot.py owe` adds this commit to the queue's owed-checks.md, to run once it answers. Without slot.py all run.
SLOT="$HOME/.agents/library/owner-preferences/scripts/slot.py"
DOWN=""
if [ -f "$SLOT" ]; then
    up=""
    for m in $MACHINES; do
        if [ "$m" != mac ] && python3 "$SLOT" down "$m"; then DOWN="$DOWN $m"; else up="$up $m"; fi
    done
    MACHINES="${up# }"
fi
[ -z "$(git status --porcelain)" ] || echo "check.sh: there are uncommitted changes; Linux and Windows test the last commit" >&2
COMMIT="$(git rev-parse --short HEAD)"
DIR="herbs-terminal-check"
TAR="$LOGS/$DIR.tar"
git archive -o "$TAR" HEAD || exit 2
STEPS="cargo build --locked -p herbs-terminal && cargo clippy --locked --workspace --all-targets && cargo test --locked --workspace --no-fail-fast"
for machine in $MACHINES; do
    case "$machine" in
    mac)
        (PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"
         gitleaks git . --no-banner --no-color --redact 2>&1 && cargo audit 2>&1 && node --test scripts/mutants-test.mjs scripts/check-down-test.mjs 2>&1 && sh -c "$STEPS" 2>&1
         echo $? >"$LOGS/mac.status") >"$LOGS/mac.log" 2>&1 &
        ;;
    linux)
        # The build folder stays between checks, so only what changed is built again.
        (mc-exec "$LINUX" --put "$TAR" "/tmp/$DIR.tar" \
         && mc-exec "$LINUX" --timeout 3500 ". \$HOME/.cargo/env 2>/dev/null; D=\$HOME/.cache/$DIR; mkdir -p \$D && cd \$D && find . -mindepth 1 -maxdepth 1 ! -name target -exec rm -rf {} + && tar -xf /tmp/$DIR.tar && rm -f /tmp/$DIR.tar && $STEPS"
         echo $? >"$LOGS/linux.status") >"$LOGS/linux.log" 2>&1 &
        ;;
    windows)
        (W="$(mc-exec "$WINDOWS" "echo %LOCALAPPDATA%" | tr -d '\r\n')" && [ -n "$W" ] \
         && mc-exec "$WINDOWS" --put "$TAR" "$W\\$DIR.tar" \
         && mc-exec "$WINDOWS" --timeout 3500 "(if not exist %LOCALAPPDATA%\\$DIR mkdir %LOCALAPPDATA%\\$DIR) & cd /d %LOCALAPPDATA%\\$DIR && (for %d in (app core parity) do @if exist %d rmdir /s /q %d) & tar -xf ..\\$DIR.tar && del ..\\$DIR.tar && $STEPS"
         echo $? >"$LOGS/windows.status") >"$LOGS/windows.log" 2>&1 &
        ;;
    *)
        echo "check.sh: unknown machine $machine (mac, linux, windows)" >&2
        exit 2
        ;;
    esac
done
wait
rm -f "$TAR"
failed=0
for machine in $MACHINES; do
    code="$(cat "$LOGS/$machine.status" 2>/dev/null || echo none)"
    if [ "$code" = 0 ]; then
        echo "$machine: passed at $COMMIT ($(grep -c '\.\.\. ok' "$LOGS/$machine.log") tests)"
    else
        failed=1
        echo "$machine: FAILED (exit $code) at $COMMIT; see .build/check/$machine.log"
        grep -E '^error|panicked at|FAILED|leaks found|vulnerabilit' "$LOGS/$machine.log" | head -8 | sed 's/^/    /'
    fi
done
# A run where every machine asked for is down says so, as its exit status alone would read as a pass.
for m in $DOWN; do python3 "$SLOT" owe "$m" "$ROOT" || failed=1; done
[ -n "$MACHINES" ] || echo "check.sh: every machine asked for is down: nothing ran"
exit $failed
