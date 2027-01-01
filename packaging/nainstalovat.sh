#!/bin/sh
# Nainstaluje isds-schranka do ~/.local/bin a přidá ho do nabídky aplikací (jen pro aktuálního uživatele).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
name=$(basename "$(ls "$here"/*.desktop | head -1)" .desktop)
bin="$HOME/.local/bin"
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
mkdir -p "$bin" "$apps"
install -m 755 "$here/$name" "$bin/$name"
sed "s|@BIN@|$bin/$name|" "$here/$name.desktop" > "$apps/$name.desktop"
chmod 644 "$apps/$name.desktop"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" >/dev/null 2>&1 || true
echo "Hotovo. Program najdete v nabídce aplikací ($(sed -n 's/^Name=//p' "$here/$name.desktop"))."
