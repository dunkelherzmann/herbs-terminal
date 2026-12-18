#!/bin/sh
# Makes a release's files, each on its own system and all from one commit, into dist/release-<version>/ with their
# checksums, and tags that commit here. Nothing leaves this computer unless it's asked to publish.
#
#   scripts/release.sh                     build every file and tag v<version> locally
#   scripts/release.sh --publish NOTES.md  put the files already built on GitHub as a full release marked Latest
#
# The commit is main's, pushed and clean. Linux and Windows build it in their own clones, reached through Master
# Control (mc-exec) by the names linux and windows, or HT_LINUX_HOST and HT_WINDOWS_HOST.
set -eu
cd "$(dirname "$0")/.."
[ -f scripts/hosts.env ] && . scripts/hosts.env
LINUX="${HT_LINUX_HOST:-linux}" WINDOWS="${HT_WINDOWS_HOST:-windows}"
CLONE="${HT_CLONE:-Projects/herbs-terminal-rust}"
VERSION="$(sh scripts/version.sh)"
OUT="dist/release-$VERSION"
if [ "${1:-}" = "--publish" ]; then
    notes="${2:?the release notes file}"
    (cd "$OUT" && shasum -a 256 -c SHA256SUMS.txt)
    # GitHub takes no git push from here (origin is the local trunk); the release makes the tag on GitHub, at the
    # commit built, which github-push.py has to have put on GitHub's main first.
    commit="$(git rev-list -n 1 "v$VERSION")"
    gh release create "v$VERSION" --target "$commit" --latest --title "Herb's Terminal $VERSION" --notes-file "$notes" "$OUT"/*
    exit
fi
[ -z "$(git status --porcelain)" ] || { echo "there are uncommitted changes" >&2; exit 1; }
git fetch -q origin main
COMMIT="$(git rev-parse HEAD)"
[ "$COMMIT" = "$(git rev-parse origin/main)" ] || { echo "HEAD isn't origin/main" >&2; exit 1; }
rm -rf "$OUT"
mkdir -p "$OUT" .build
macos/scripts/build.sh
ditto -c -k --keepParent "dist/Herb's Terminal.app" "$OUT/Herbs-Terminal-$VERSION-macOS.zip"
checkout="git fetch -q origin main && git switch -q --detach $COMMIT && git status --porcelain --untracked-files=no"
mc-exec "$LINUX" --timeout 3500 "export PATH=\$HOME/.cargo/bin:\$PATH; cd ~/$CLONE && $checkout && sh linux/scripts/flatpak.sh && sh linux/scripts/portable.sh && git switch -q -C main $COMMIT" >.build/release-linux.log 2>&1
WCLONE="%USERPROFILE%\\$(printf %s "$CLONE" | tr / '\\')"
mc-exec "$WINDOWS" --timeout 3500 "cd /d $WCLONE && $checkout && powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $WCLONE\\windows\\scripts\\build.ps1 < nul && git switch -q -C main $COMMIT" >.build/release-windows.log 2>&1
LHOME="$(mc-exec "$LINUX" 'echo $HOME')" WHOME="$(mc-exec "$WINDOWS" 'echo %USERPROFILE%' | tr -d '\r\n')"
for file in "Herbs-Terminal-$VERSION-linux-x86_64.flatpak" "herbs-terminal-$VERSION-linux-x86_64"; do
    mc-exec "$LINUX" --get "$LHOME/$CLONE/dist/$file" "$OUT/$file"
done
for file in "Herbs-Terminal-$VERSION-Windows-Setup.exe" "Herbs-Terminal-$VERSION-Windows.zip"; do
    mc-exec "$WINDOWS" --get "$WHOME/$CLONE/dist/$file" "$OUT/$file"
done
mc-exec "$WINDOWS" --get "$WHOME/$CLONE/dist/HerbsTerminal.exe" "$OUT/Herbs-Terminal-$VERSION-Windows-portable.exe"
# version-check: each built program has to say this version, as its About does (app/src/version.rs).
says() { grep -a -q -F "app-version:$VERSION;" "$1" || { echo "$1 doesn't say it's $VERSION" >&2; exit 1; }; }
says "dist/Herb's Terminal.app/Contents/MacOS/herbs-terminal"
says "$OUT/herbs-terminal-$VERSION-linux-x86_64"
says "$OUT/Herbs-Terminal-$VERSION-Windows-portable.exe"
mc-exec "$LINUX" "grep -a -q -F 'app-version:$VERSION;' ~/$CLONE/linux/build/app/files/bin/herbs-terminal" || { echo "the Flatpak's program doesn't say it's $VERSION" >&2; exit 1; }
cp macos/install-macos.sh linux/install-linux.sh windows/install-windows.ps1 "$OUT/"
(cd "$OUT" && shasum -a 256 * >SHA256SUMS.txt)
git tag -f -a "v$VERSION" -m "Herb's Terminal $VERSION" "$COMMIT"
ls -l "$OUT"
echo "Built $OUT from $COMMIT and tagged v$VERSION here. Publish: scripts/release.sh --publish NOTES.md"
