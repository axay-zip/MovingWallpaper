#!/bin/bash
# Builds the app bundle and its disk image. Run on a Mac, from any folder:
#
#   installer/macos.sh            both kinds of processor
#   installer/macos.sh --native   only this Mac's, which is quicker
#
# Needs Xcode's command line tools, Rust and Node. The default wallpapers are
# not in the repository: put them in target/release/defaults first
# (`cargo run --release -p make-defaults` makes them).
#
# The app is signed "ad hoc", without a developer's name, so macOS warns the
# first time it is opened from another computer.
set -euo pipefail
cd "$(dirname "$0")/.."

value() { sed -n "s/^$1 = \"\(.*\)\"$/\1/p" "$2" | head -n 1; }
NAME=$(value name branding.toml)
ID=$(value identifier branding.toml)
VERSION=$(value version Cargo.toml)
: "${NAME:?}" "${ID:?}" "${VERSION:?}"
export MACOSX_DEPLOYMENT_TARGET=13.0

if [[ "${1:-}" == "--native" ]]; then
  TARGETS=("$(rustc -vV | sed -n 's/^host: //p')")
else
  TARGETS=(aarch64-apple-darwin x86_64-apple-darwin)
  rustup target add "${TARGETS[@]}"
fi

(cd settings-ui && npm ci && npm run build)
CORE=() WINDOW=()
for target in "${TARGETS[@]}"; do
  cargo build --locked --release --target "$target" -p core-app
  (cd settings-ui && npx tauri build --no-bundle --target "$target")
  CORE+=("target/$target/release/core-app")
  WINDOW+=("target/$target/release/settings-window")
done

OUT=target/installer
APP="$OUT/macos/$NAME.app"
INNER="$APP/Contents/Helpers/Settings.app"
rm -rf "$OUT/macos"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/defaults" \
  "$INNER/Contents/MacOS" "$INNER/Contents/Resources"
lipo -create "${CORE[@]}" -output "$APP/Contents/MacOS/core-app"
lipo -create "${WINDOW[@]}" -output "$INNER/Contents/MacOS/settings-window"

ICONS="$OUT/macos/icon.iconset"
mkdir -p "$ICONS"
for side in 16 32 128 256; do
  sips -z $side $side assets/logo/logo-512.png --out "$ICONS/icon_${side}x$side.png" >/dev/null
  double=$((side * 2))
  sips -z $double $double assets/logo/logo-512.png \
    --out "$ICONS/icon_${side}x$side@2x.png" >/dev/null
done
cp assets/logo/logo-512.png "$ICONS/icon_512x512.png"
iconutil -c icns "$ICONS" -o "$APP/Contents/Resources/icon.icns"
rm -r "$ICONS"
cp "$APP/Contents/Resources/icon.icns" "$INNER/Contents/Resources/icon.icns"

cp -R LICENSE THIRD-PARTY-NOTICES.md licenses "$APP/Contents/Resources/"
if ! cp target/release/defaults/default-*-{dawn,dusk}.mp4 "$APP/Contents/Resources/defaults/"; then
  echo "WARNING: without the default wallpapers this is only a test build" >&2
fi

# Folder, program, identifier, and whether it stays out of the Dock.
describe() {
  local list="$1/Contents/Info.plist"
  plutil -create xml1 "$list"
  plutil -insert CFBundleExecutable -string "$2" "$list"
  plutil -insert CFBundleIdentifier -string "$3" "$list"
  plutil -insert CFBundleName -string "$NAME" "$list"
  plutil -insert CFBundleDisplayName -string "$NAME" "$list"
  plutil -insert CFBundleIconFile -string icon "$list"
  plutil -insert CFBundlePackageType -string APPL "$list"
  plutil -insert CFBundleShortVersionString -string "$VERSION" "$list"
  plutil -insert CFBundleVersion -string "$VERSION" "$list"
  plutil -insert LSMinimumSystemVersion -string "$MACOSX_DEPLOYMENT_TARGET" "$list"
  plutil -insert LSUIElement -bool "$4" "$list"
  plutil -insert NSHighResolutionCapable -bool true "$list"
}
describe "$INNER" settings-window "$ID.settings" false
describe "$APP" core-app "$ID" true

# From the inside out: the outer signature covers the inner one.
codesign --force --sign - "$INNER"
codesign --force --sign - "$APP"
codesign --verify --deep --strict "$APP"

ln -s /Applications "$OUT/macos/Applications"
hdiutil create -volname "$NAME" -srcfolder "$OUT/macos" -format UDZO -ov \
  "$OUT/$NAME $VERSION.dmg"
echo "Made: $OUT/$NAME $VERSION.dmg"
