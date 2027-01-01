#!/bin/sh
# Exercise the same installer as the GTK button without touching the real menu.
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --bins
bin=${CARGO_TARGET_DIR:-target}/debug
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
export HOME="$stage/Home 100% Тест" XDG_DATA_HOME="$stage/Custom data" XDG_CONFIG_HOME="$stage/config"
app="$HOME/.local/lib/glide-cursor"
entry="$XDG_DATA_HOME/applications/io.github.fr4gout.Glide.desktop"
mkdir -p "$stage/download" "$XDG_CONFIG_HOME/glide"
echo 'size 125' >"$XDG_CONFIG_HOME/glide/settings.txt"
cp "$bin/Glide" "$bin/GlidePanel" "$stage/download/"
"$stage/download/GlidePanel" --install
"$stage/download/GlidePanel" --install
mv "$stage/download" "$stage/moved"
cmp "$app/Glide" "$bin/Glide"
cmp "$app/GlidePanel" "$bin/GlidePanel"
cmp "$app/icon.png" ui/icon.png
desktop-file-validate "$entry"
python3 -I - <<'PY'
from gi.repository import Gio
from pathlib import Path
app = Gio.DesktopAppInfo.new("io.github.fr4gout.Glide.desktop")
assert app.should_show() and app.get_name() == "Glide"
assert app.get_startup_wm_class() == "GlidePanel"
assert Path(app.get_icon().get_file().get_path()).is_file()
PY
touch "$app/keep"
"$app/GlidePanel" --uninstall
test ! -e "$entry" && test ! -e "$app/Glide" && test ! -e "$app/GlidePanel" && test ! -e "$app/icon.png" || exit 1
test -f "$app/keep"
grep -qx 'size 125' "$XDG_CONFIG_HOME/glide/settings.txt"
unset XDG_DATA_HOME
"$stage/moved/GlidePanel" --install
test -f "$HOME/.local/share/applications/io.github.fr4gout.Glide.desktop"
"$app/GlidePanel" --uninstall
echo 'Menu test passed'
