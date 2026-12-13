#!/bin/sh
# Builds the portable Linux version: one executable, dist/herbs-terminal-<version>-linux-<arch>, that runs from
# anywhere without installing. It needs only what every desktop Linux has (glibc, and Wayland or X11 with
# OpenGL or Vulkan drivers); shells, ssh and sudo are the system's own, as in the Flatpak.
# Usage: linux/scripts/portable.sh
set -eu

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
[ "$(uname -s)" = Linux ] || { echo "Build the Linux version on a Linux machine." >&2; exit 1; }
VERSION="$(sh "$ROOT/scripts/version.sh")"
# What About shows (app/build.rs).
export HT_VERSION="$VERSION"
ARCH="$(uname -m)"
OUT="$ROOT/dist/herbs-terminal-$VERSION-linux-$ARCH"
(cd "$ROOT" && cargo build --release --locked -p herbs-terminal)
mkdir -p "$ROOT/dist"
install -m755 "$ROOT/target/release/herbs-terminal" "$OUT"
strip "$OUT" 2>/dev/null || true
printf 'Built dist/%s\n' "$(basename "$OUT")"
