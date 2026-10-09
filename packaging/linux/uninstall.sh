#!/bin/sh
data="${XDG_DATA_HOME:-$HOME/.local/share}"
rm -f "$HOME/.local/bin/retrora" "$data/applications/retrora.desktop" "$data/icons/hicolor/512x512/apps/retrora.png"
echo "Retrora is removed. Your settings and downloaded builds are left in place."
