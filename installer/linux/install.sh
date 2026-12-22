#!/bin/sh
# Installs @NAME@ for you only, without administrator rights:
#
#   ./install.sh            installs it, or replaces an older version
#   ./install.sh --remove   takes it off again; your settings stay
#
# It needs WebKitGTK 4.1 and GStreamer with its base, good and bad plugins
# from your system, and gst-libav for videos the graphics card cannot decode.
set -eu
cd "$(dirname "$0")"

data=${XDG_DATA_HOME:-$HOME/.local/share}
lib=$HOME/.local/lib/@COMMAND@
link=$HOME/.local/bin/@COMMAND@
entry=$data/applications/@ID@.desktop
icon=$data/icons/hicolor/scalable/apps/@ID@.svg

# A running copy would go on with the old files.
if [ -x "$lib/core-app" ]; then
  "$lib/core-app" --quit || true
fi

if [ "${1:-}" = "--remove" ]; then
  rm -rf "$lib"
  rm -f "$link" "$entry" "$icon" "${XDG_CONFIG_HOME:-$HOME/.config}/autostart/@ID@.desktop"
  echo "@NAME@ is removed. Your settings are kept."
  exit
fi

missing=$(ldd ./core-app ./settings-window | sed -n 's/^[[:space:]]*\(.*\) => not found.*/  \1/p' | sort -u)
if [ -n "$missing" ]; then
  printf 'These libraries are missing. Install them first:\n%s\n' "$missing" >&2
  exit 1
fi

rm -rf "$lib"
mkdir -p "$lib" "$(dirname "$link")" "$(dirname "$entry")" "$(dirname "$icon")"
cp -r core-app settings-window LICENSE THIRD-PARTY-NOTICES.md licenses "$lib/"
if [ -d defaults ]; then
  cp -r defaults "$lib/"
fi
ln -sf "$lib/core-app" "$link"
cp icon.svg "$icon"
# The whole path, as not every desktop looks in ~/.local/bin.
sed "s|^Exec=.*|Exec=\"$lib/core-app\"|" "@ID@.desktop" >"$entry"
echo "@NAME@ is installed. Start it from your menu or with: $link"
