#!/bin/sh
# Builds Herb's Terminal as a Flatpak bundle on Linux, for this machine's architecture:
# dist/Herbs-Terminal-<version>-linux-<arch>.flatpak. With --install it also installs the bundle for this user,
# unless a copy of the Flatpak is running.
#
# Needs flatpak with the Flathub remote; the first run installs flatpak-builder (org.flatpak.Builder), the GNOME 49
# SDK and its Rust extension for this user. The crates are vendored into linux/vendor first (cargo vendor, with the
# network), so flatpak-builder's own build runs offline.
# Usage: linux/scripts/flatpak.sh [--install]
set -eu

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
install=false
for arg in "$@"; do
    case "$arg" in
        --install) install=true ;;
        *) echo "usage: linux/scripts/flatpak.sh [--install]" >&2; exit 2 ;;
    esac
done
[ "$(uname -s)" = Linux ] || { echo "Build the Linux version on a Linux machine." >&2; exit 1; }
command -v flatpak >/dev/null || { echo "flatpak not found; install it with your package manager" >&2; exit 1; }

APP=org.herbsterminal.app
VERSION="$(sh "$ROOT/scripts/version.sh")"
ARCH="$(flatpak --default-arch)"
STATE="$ROOT/linux/.flatpak-builder"
BUNDLE="$ROOT/dist/Herbs-Terminal-$VERSION-linux-$ARCH.flatpak"

flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak info org.flatpak.Builder >/dev/null 2>&1 || flatpak install --user -y --noninteractive flathub org.flatpak.Builder

# What About shows: the Flatpak is built without git's history, so it's told.
printf '%s\n' "$VERSION" > "$ROOT/linux/build-version"
printf 'Vendoring the crates\n'
(cd "$ROOT" && cargo vendor --locked --quiet linux/vendor >/dev/null)
mkdir -p "$ROOT/dist"
printf 'Building Herb'\''s Terminal %s for %s\n' "$VERSION" "$ARCH"
# Without rofiles-fuse: FUSE isn't always usable (a session without a desktop, a container), and the build only
# loses a little speed.
flatpak run org.flatpak.Builder --user --install-deps-from=flathub --state-dir="$STATE" --repo="$STATE/repo" \
    --disable-rofiles-fuse --force-clean "$ROOT/linux/build/app" "$ROOT/linux/$APP.yml"
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo "$STATE/repo" "$BUNDLE" "$APP"
printf 'Built dist/%s\n' "$(basename "$BUNDLE")"

if $install; then
    # Never replace the app under a running copy.
    if pgrep -f "[b]wrap.*$APP" >/dev/null; then
        echo "Herb's Terminal is running; quit it, then: flatpak install --user --reinstall -y --bundle $BUNDLE" >&2
        exit 1
    fi
    flatpak install --user --reinstall -y --noninteractive --bundle "$BUNDLE"
    printf 'Installed %s %s for this user\n' "$APP" "$VERSION"
fi
