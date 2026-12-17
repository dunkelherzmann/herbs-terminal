#!/bin/sh
# Run with sh, optionally passing --version 1.1.71. Read the whole script before installing.
{
set -eu
fail() { echo "$*" >&2; exit 1; }

releases=https://github.com/dunkelherzmann/herbs-terminal/releases
base=$releases/latest/download
version=
if [ "$#" -gt 0 ]; then
    [ "$#" = 2 ] && [ "$1" = --version ] || fail "Usage: sh install-linux.sh [--version NUMBER]"
    version=${2#v}
    case "$version" in ''|*[!0-9.]*|.*|*.|*..*) fail "Invalid version: $2" ;; esac
    base=$releases/download/v$version
fi
command -v flatpak >/dev/null || fail "Install Flatpak first"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

# The manifest names the package, even when latest moves during the download.
curl -fsSL --connect-timeout 15 --speed-limit 1 --speed-time 15 --max-time 1800 "$base/SHA256SUMS.txt" -o "$work/sums"
package=$(awk '$2 ~ /^Herbs-Terminal-[0-9]+(\.[0-9]+)+-linux-x86_64\.flatpak$/ {print $2}' "$work/sums")
[ -n "$package" ] || fail "No Linux Flatpak in SHA256SUMS.txt"
case "$package" in *[[:space:]]*) fail "Ambiguous package list" ;; esac
found=${package#Herbs-Terminal-}
found=${found%-linux-x86_64.flatpak}
[ -z "$version" ] || [ "$version" = "$found" ] || fail "Expected $version, found $found"
echo "Downloading $package"
curl -fsSL --connect-timeout 15 --speed-limit 1 --speed-time 15 --max-time 1800 "$releases/download/v$found/$package" -o "$work/$package"
expected=$(awk -v file="$package" '$2 == file {print $1}' "$work/sums")
actual=$(sha256sum "$work/$package")
[ "${actual%% *}" = "$expected" ] || fail "Checksum mismatch for $package"
echo "Verified $package against SHA256SUMS.txt"

id=org.herbsterminal.app
instances() {
    list=$(flatpak ps --columns=application,child-pid)
    # Flatpak's child PID is normally bubblewrap, also used by helper commands.
    printf '%s\n' "$list" | while read -r name sandbox; do
        [ "$name" = "$id" ] || continue
        case "$sandbox" in ''|*[!0-9]*|0|1) exit 1 ;; esac
        for child in "$sandbox" $(ps --ppid "$sandbox" -o pid=); do
            case $(readlink "/proc/$child/exe") in
                */herbs-terminal) echo "$child" ;;
            esac
        done
    done
}
running=$(instances)
if [ -n "$running" ]; then
    # A window close lets the editor offer to save. A signal bypasses that prompt.
    # Wayland and some sandboxes hide the window or its host PID.
    if command -v wmctrl >/dev/null; then
        windows=$(wmctrl -lp 2>/dev/null || :)
        for pid in $running; do
            printf '%s\n' "$windows" | while read -r window _ owner _; do
                [ "$owner" = "$pid" ] || continue
                wmctrl -ic "$window" || :
            done
        done
    fi
    echo "Save any changes and quit Herb's Terminal if still open. Waiting up to 30 seconds..."
    tries=30
    remaining=$(instances)
    while [ -n "$remaining" ]; do
        [ "$tries" -gt 0 ] || fail "Quit $id and try again"
        sleep 1
        remaining=$(instances)
        tries=$((tries - 1))
    done
fi
flatpak install --user --noninteractive --bundle --reinstall "$work/$package"
echo "Installed $id $found for this account"
if [ -n "$running" ]; then
    echo "Reopening $id"
    flatpak run --user "$id" </dev/null >/dev/null 2>&1 &
fi
}
