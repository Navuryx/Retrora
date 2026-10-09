#!/bin/sh
set -e
here="$(cd "$(dirname "$0")" && pwd)"
bin="$HOME/.local/bin"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
mkdir -p "$bin" "$data/applications" "$data/icons/hicolor/512x512/apps"
install -m 755 "$here/retrora" "$bin/retrora"
install -m 644 "$here/retrora.png" "$data/icons/hicolor/512x512/apps/retrora.png"
sed "s|^Exec=.*|Exec=\"$bin/retrora\"|" "$here/retrora.desktop" > "$data/applications/retrora.desktop"
chmod 644 "$data/applications/retrora.desktop"
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$data/applications" || true
fi
echo "Retrora is installed. Open it from your applications menu, or run $bin/retrora"
