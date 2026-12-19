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
# With slot.py, the Linux check runs on whichever of linux (the Linux worker) and linux-vm (the Mac's arm64 Linux VM)
# is free first; a set HT_LINUX_HOST pins it to that one machine.
# One line per machine; logs go to .build/check/<machine>.log. Exits non-zero if any failed.
set -u
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT" || exit 2
[ -f scripts/hosts.env ] && . scripts/hosts.env
LINUX="${HT_LINUX_HOST:-linux}" WINDOWS="${HT_WINDOWS_HOST:-windows}"
PINNED="${HT_LINUX_HOST:+yes}"
LOGS="$ROOT/.build/check"
mkdir -p "$LOGS"
rm -f "$LOGS"/*.status "$LOGS"/*.log
MACHINES="${*:-mac linux windows}"
# A machine marked down (`slot.py down`, from the agent queue's crew-slots.json: when a machine stops
# answering, reroute and don't hold work for it) isn't run: its line reads "<machine>: skipped (down), owed", and
# `slot.py owe` adds this commit to the queue's owed-checks.md, to run once it answers. Without slot.py all run.
SLOT="$HOME/.agents/library/owner-preferences/scripts/slot.py"
# The Linux check holds a Linux slot: linux|linux-vm, the first free (slot.py names it in {lane}, also its Master
# Control name), as the linux slot waited 3,508 min in a day while linux-vm ran nothing (2026-12-19). Its steps need no
# desktop (GitHub's headless Ubuntu runs the same). A pinned host holds its own lane's slot (linux for any other name).
LINUX_SLOT="linux|linux-vm" LINUX_HOST="{lane}"
if [ -n "$PINNED" ]; then
    LINUX_HOST="$LINUX"
    case "$LINUX" in linux-vm) LINUX_SLOT=linux-vm ;; *) LINUX_SLOT=linux ;; esac
fi
DOWN=""
if [ -f "$SLOT" ]; then
    up=""
    for m in $MACHINES; do
        # Linux is down only when every lane it may take is.
        down=""
        if [ "$m" != mac ]; then
            down=yes lanes="$m"
            [ "$m" = linux ] && lanes="$(printf '%s' "$LINUX_SLOT" | tr '|' ' ')"
            for lane in $lanes; do python3 "$SLOT" down "$lane" || down=""; done
        fi
        if [ -n "$down" ]; then DOWN="$DOWN $m"; else up="$up $m"; fi
    done
    MACHINES="${up# }"
else
    LINUX_HOST="$LINUX"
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
        REMOTE=". \$HOME/.cargo/env 2>/dev/null; D=\$HOME/.cache/$DIR; mkdir -p \$D && cd \$D && find . -mindepth 1 -maxdepth 1 ! -name target -exec rm -rf {} + && tar -xf /tmp/$DIR.tar && rm -f /tmp/$DIR.tar && $STEPS"
        # On linux-vm the tests run one at a time: there several window tests at once crashed a test binary (SIGSEGV,
        # Mesa's software Vulkan on arm64) in 4 of 8 runs of tests/macros.rs, one at a time in none (2026-12-19).
        # shellcheck disable=SC2016 # expanded by the inner sh
        set -- sh -c 'echo "check.sh: Linux check on $1"; R="$4"; [ "$1" = linux-vm ] && R="export RUST_TEST_THREADS=1; $R"
            mc-exec "$1" --put "$2" "/tmp/$3.tar" && mc-exec "$1" --timeout 3500 "$R"' \
            sh "$LINUX_HOST" "$TAR" "$DIR" "$REMOTE"
        (if [ -f "$SLOT" ]; then python3 "$SLOT" run "$LINUX_SLOT" --who "check.sh $COMMIT" -- "$@"; else "$@"; fi
         echo $? >"$LOGS/linux.status") >"$LOGS/linux.log" 2>&1 &
        ;;
    windows)
        # One build folder, kept between checks like Linux's, so the run holds the windows slot: two checks at once
        # (two worktrees) replaced each other's sources mid-build and raced on one target folder (2026-12-19). It is in
        # %USERPROFILE%\.cache, which Defender excludes: in %LOCALAPPDATA% a link with no other run beside it failed
        # on a fresh test .exe (LNK1104, can't open the file), most likely Defender scanning it.
        REMOTE="(if not exist %USERPROFILE%\\.cache\\$DIR mkdir %USERPROFILE%\\.cache\\$DIR) & cd /d %USERPROFILE%\\.cache\\$DIR && (for %d in (app core parity) do @if exist %d rmdir /s /q %d) & tar -xf ..\\$DIR.tar && del ..\\$DIR.tar && $STEPS"
        # shellcheck disable=SC2016 # expanded by the inner sh
        set -- sh -c 'W="$(mc-exec "$1" "echo %USERPROFILE%\\.cache" | tr -d "\r\n")" && [ -n "$W" ] \
            && mc-exec "$1" --put "$2" "$W\\$3.tar" && mc-exec "$1" --timeout 3500 "$4"' \
            sh "$WINDOWS" "$TAR" "$DIR" "$REMOTE"
        (if [ -f "$SLOT" ]; then python3 "$SLOT" run windows --who "check.sh $COMMIT" -- "$@"; else "$@"; fi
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
