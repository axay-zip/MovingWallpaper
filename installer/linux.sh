#!/bin/bash
# Builds the .deb package and the .tar.gz archive. Run on Debian or Ubuntu, from
# any folder:
#
#   installer/linux.sh
#   installer/linux.sh --page-built   uses the page already in settings-ui/dist
#
# Needs Rust, Node, build-essential, dpkg-dev, libwebkit2gtk-4.1-dev, libegl-dev,
# libgles-dev, libpango1.0-dev, libdbus-1-dev, libgstreamer1.0-dev and
# libgstreamer-plugins-base1.0-dev.
# The packages work on systems at least as new as the one they are built on.
#
# The default wallpapers are not in the repository, and the tool that makes
# them runs on Windows: put them in target/release/defaults first.
set -euo pipefail
cd "$(dirname "$0")/.."

value() { sed -n "s/^$1 = \"\([^\"]*\)\".*/\1/p" "$2" | head -n 1; }
NAME=$(value name branding.toml)
ID=$(value identifier branding.toml)
VERSION=$(value version Cargo.toml)
: "${NAME:?}" "${ID:?}" "${VERSION:?}"
# What starts it in a terminal; the app's folders have this name too.
COMMAND=$(tr 'A-Z ' 'a-z-' <<<"$NAME")
ARCH=$(dpkg --print-architecture)
BUILD=${CARGO_TARGET_DIR:-target}/release
OUT=target/installer

if [[ "${1:-}" != "--page-built" ]]; then
  (cd settings-ui && npm ci && npm run build)
fi
# As `tauri build` does it: with this feature the page is part of the program.
cargo build --locked --release -p core-app -p settings-window \
  --features tauri/custom-protocol

# Rights and owners would be lost on a Windows disk.
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
umask 022

# Everything both have in common.
APP=$WORK/app
install -Dm755 -t "$APP" "$BUILD/core-app" "$BUILD/settings-window"
install -Dm644 assets/logo/logo.svg "$APP/icon.svg"
install -Dm644 -t "$APP" LICENSE THIRD-PARTY-NOTICES.md
install -Dm644 -t "$APP/licenses" licenses/*
if ! install -Dm644 -t "$APP/defaults" target/release/defaults/default-*-{dawn,dusk}.mp4; then
  echo "WARNING: without the default wallpapers this is only a test build" >&2
fi
cat >"$APP/$ID.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=$NAME
Comment=Videos, GIFs and live scenes as your wallpaper
Exec=$COMMAND
Icon=$ID
Categories=Settings;DesktopSettings;
Keywords=background;video;live;
EOF

mkdir -p "$OUT"

# The archive: unpack it and run install.sh, without administrator rights.
TAR=$COMMAND-$VERSION-$ARCH
cp -r "$APP" "$WORK/$TAR"
sed -e "s|@NAME@|$NAME|g; s|@ID@|$ID|g; s|@COMMAND@|$COMMAND|g" \
  installer/linux/install.sh >"$WORK/$TAR/install.sh"
chmod 755 "$WORK/$TAR/install.sh"
tar -C "$WORK" --owner=0 --group=0 --sort=name -czf "$OUT/$TAR.tar.gz" "$TAR"

# The package.
DEB=$WORK/deb
LIB=$DEB/usr/lib/$COMMAND
DOC=$DEB/usr/share/doc/$COMMAND
mkdir -p "$DEB/DEBIAN" "$DEB/usr/bin" "$DEB/usr/lib" "$DOC"
cp -r "$APP" "$LIB"
ln -s "../lib/$COMMAND/core-app" "$DEB/usr/bin/$COMMAND"
install -Dm644 "$LIB/$ID.desktop" "$DEB/usr/share/applications/$ID.desktop"
install -Dm644 "$LIB/icon.svg" "$DEB/usr/share/icons/hicolor/scalable/apps/$ID.svg"
mv "$LIB/LICENSE" "$DOC/copyright"
mv "$LIB/THIRD-PARTY-NOTICES.md" "$LIB/licenses" "$DOC/"
rm "$LIB/$ID.desktop" "$LIB/icon.svg"

# Which packages have the libraries the programs were linked with.
mkdir -p "$WORK/shlibs/debian"
printf 'Source: %s\n\nPackage: %s\nArchitecture: any\n' "$COMMAND" "$COMMAND" \
  >"$WORK/shlibs/debian/control"
NEEDS=$(cd "$WORK/shlibs" && dpkg-shlibdeps -O "$LIB/core-app" "$LIB/settings-window" |
  sed -n 's/^shlibs:Depends=//p')
: "${NEEDS:?}"

cat >"$DEB/DEBIAN/control" <<EOF
Package: $COMMAND
Version: $VERSION
Architecture: $ARCH
Maintainer: axay-zip <364823173+axay-zip@users.noreply.github.com>
Installed-Size: $(du -sk "$DEB/usr" | cut -f1)
Depends: $NEEDS, libgles2, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad
Recommends: gstreamer1.0-libav, gstreamer1.0-pipewire | gstreamer1.0-pulseaudio, xdg-desktop-portal
Section: graphics
Priority: optional
Homepage: https://github.com/axay-zip/MovingWallpaper
Description: Videos, GIFs and live scenes as your wallpaper
 A light program that plays a moving wallpaper behind your windows and pauses
 when it is covered. For Wayland desktops with layer-shell, such as Sway and
 Hyprland.
EOF
(cd "$DEB" && find usr -type f -print0 | sort -z | xargs -0 md5sum >DEBIAN/md5sums)
dpkg-deb --root-owner-group -Zxz --build "$DEB" "$OUT/${COMMAND}_${VERSION}_$ARCH.deb" >/dev/null

echo "Made: $OUT/$TAR.tar.gz"
echo "Made: $OUT/${COMMAND}_${VERSION}_$ARCH.deb"
