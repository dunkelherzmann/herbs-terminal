#!/usr/bin/env bash
# Builds the app in release mode and wraps it in a signed macOS bundle in dist/.
#
#   macos/scripts/build.sh              build dist/<name>.app
#   macos/scripts/build.sh --install    then copy it to /Applications (refuses while that copy is running)
#
# APP_DISPLAY_NAME and BUNDLE_ID pick the bundle's name and identifier; SIGN_IDENTITY a Developer ID
# certificate (ad hoc otherwise, which runs on this Mac only).
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DEFAULT_NAME="Herb's Terminal"
DISPLAY_NAME="${APP_DISPLAY_NAME:-$DEFAULT_NAME}"
BUNDLE_ID="${BUNDLE_ID:-org.herbsterminal.app}"
EXECUTABLE="herbs-terminal"
MIN_SYSTEM_VERSION="15.0"
VERSION="$(sh "$ROOT_DIR/scripts/version.sh")"
# What About shows (app/build.rs).
export HT_VERSION="$VERSION"

APP_BUNDLE="$ROOT_DIR/dist/$DISPLAY_NAME.app"
CONTENTS="$APP_BUNDLE/Contents"

cd "$ROOT_DIR"
# Panic messages keep the source paths: name the toolchain and this checkout without the home folder.
RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME/.cargo=/cargo --remap-path-prefix=$HOME/.rustup=/rustup --remap-path-prefix=$ROOT_DIR=/build" \
  cargo build --release --locked -p herbs-terminal

rm -rf "$APP_BUNDLE"
mkdir -p "$CONTENTS/MacOS" "$CONTENTS/Resources"
cp "target/release/$EXECUTABLE" "$CONTENTS/MacOS/$EXECUTABLE"
cp macos/Assets/HerbsTerminal.icns "$CONTENTS/Resources/HerbsTerminal.icns"
cp LICENSE NOTICES "$CONTENTS/Resources/"
# A public build must not carry this Mac's home folder, which holds my first name (panic messages keep source paths).
if grep -q -a -F "$HOME/" "$CONTENTS/MacOS/$EXECUTABLE"; then
  echo "build.sh: $EXECUTABLE still names $HOME; the paths are not remapped" >&2
  exit 1
fi

cat >"$CONTENTS/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIconFile</key>
  <string>HerbsTerminal.icns</string>
  <key>CFBundleExecutable</key>
  <string>$EXECUTABLE</string>
  <key>CFBundleIdentifier</key>
  <string>$BUNDLE_ID</string>
  <key>CFBundleName</key>
  <string>$DISPLAY_NAME</string>
  <key>CFBundleDisplayName</key>
  <string>$DISPLAY_NAME</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>$VERSION</string>
  <key>CFBundleVersion</key>
  <string>$VERSION</string>
  <key>LSMinimumSystemVersion</key>
  <string>$MIN_SYSTEM_VERSION</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSPrincipalClass</key>
  <string>NSApplication</string>
  <key>NSLocalNetworkUsageDescription</key>
  <string>Herb's Terminal connects to SSH and SFTP servers on computers in your local network.</string>
</dict>
</plist>
PLIST

# Signed under the bundle identifier, so macOS Local Network privacy can match the binary to the bundle (an
# unmatched one gets "No route to host" for ssh to LAN addresses).
SIGN_IDENTITY="${SIGN_IDENTITY:--}"
SIGN_OPTIONS=(--force --sign "$SIGN_IDENTITY" --identifier "$BUNDLE_ID")
if [[ "$SIGN_IDENTITY" != "-" ]]; then
  SIGN_OPTIONS+=(--options runtime --timestamp)
fi
codesign "${SIGN_OPTIONS[@]}" "$APP_BUNDLE"
echo "Built $APP_BUNDLE ($VERSION)"

if [[ "${1:-}" == "--install" ]]; then
  TARGET="/Applications/$DISPLAY_NAME.app"
  # Never replace a copy that's running, whatever its program is called.
  if pgrep -f "^$TARGET/Contents/MacOS/" >/dev/null 2>&1; then
    echo "$TARGET is running; quit it first." >&2
    exit 1
  fi
  # The copy it replaces goes to the Trash, so it can be put back.
  if [[ -e "$TARGET" ]]; then
    mv "$TARGET" "$HOME/.Trash/$DISPLAY_NAME $(date +%Y-%m-%d-%H%M%S).app"
  fi
  ditto "$APP_BUNDLE" "$TARGET"
  echo "Installed $TARGET ($VERSION)"
fi
