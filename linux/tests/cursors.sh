#!/bin/bash
# Run the shape and mouse fixture on a private GNOME 50 headless compositor.
set -eu
cd "$(dirname "$0")/../.."
mkdir -p target
HOME=$(mktemp -d "$PWD/target/cursors.XXXXXX")
export HOME XDG_DATA_HOME="$HOME/data" XDG_CONFIG_HOME="$HOME/config" XDG_CACHE_HOME="$HOME/cache" XDG_RUNTIME_DIR="$HOME/run" XDG_STATE_HOME="$HOME/state"
export GSETTINGS_BACKEND=keyfile GNOME_SHELL_SESSION_MODE=user GLIDE_TEST=headless GLIDE_QA_CUSTOM_CURSOR=1
unset DISPLAY WAYLAND_DISPLAY SESSION_MANAGER DBUS_SESSION_BUS_ADDRESS
ext="$XDG_DATA_HOME/gnome-shell/extensions/glide@glide.local"
mkdir -p "$XDG_RUNTIME_DIR" "$ext"
chmod 700 "$XDG_RUNTIME_DIR"
unzip -q release/glide@glide.local.shell-extension.zip -d "$ext"
chmod +x "$ext/Glide"
# Optional JS-only development test; default verifies the packaged extension.
if [[ ${TEST_GNOME_SOURCE:-0} == 1 ]]; then
    cp linux/gnome/*.js "$ext/"
    cp linux/gnome/schemas/*.xml "$ext/schemas/"
    glib-compile-schemas --strict "$ext/schemas"
fi
cp linux/tests/cursors.js "$ext/"
sed -i "1i import {cursorTest} from './cursors.js';" "$ext/extension.js"
sed -i '/this._changed = this._settings.connect/a\        cursorTest(this);' "$ext/extension.js"
echo "Cursor test logs in $HOME"
dbus-run-session -- bash -eu <<'SHELL'
gsettings set org.gnome.shell enabled-extensions "['glide@glide.local']"
if [[ -n ${TEST_CURSOR_THEME:-} ]]; then gsettings set org.gnome.desktop.interface cursor-theme "$TEST_CURSOR_THEME"; fi
export LIBGL_ALWAYS_SOFTWARE=1
gnome-shell --headless --wayland --wayland-display glide-cursor-qa --no-x11 --virtual-monitor 1024x768 >"$HOME/shell.log" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT
for i in {1..100}; do test ! -S "$XDG_RUNTIME_DIR/glide-cursor-qa" || break; sleep .1; done
GTK_THEME=Adwaita:light WAYLAND_DISPLAY=glide-cursor-qa GDK_BACKEND=wayland /usr/bin/python3 linux/tests/mouse_qa.py >"$HOME/client.log" 2>&1 &
client=$!
trap 'kill "$client" "$pid" 2>/dev/null || true' EXIT
for i in {1..400}; do test ! -e "$HOME/done" || break; sleep .1; done
grep -E 'GLIDE_CURSOR_QA|JS ERROR|meta_wayland_pointer_set_focus|Glide:' "$HOME/shell.log" | tail -30 || true
cat "$HOME/client.log"
test "$(cat "$HOME/done")" = pass
if grep -Eq 'meta_wayland_pointer_set_focus|JS ERROR' "$HOME/shell.log"; then exit 1; fi
grep -q '^press 2 1$' "$HOME/client.log"
grep -q '^release 2 1$' "$HOME/client.log"
grep -q '^press 1 2$' "$HOME/client.log"
awk '$1=="drag-end" && ($2>30 || $3>30) {found=1} END {exit !found}' "$HOME/client.log"
awk '$1=="scroll" {if ($3==1) discrete=1; if ($3>0 && $3<1) smooth=1} END {exit !(discrete && smooth)}' "$HOME/client.log"
grep -q '^dnd-begin$' "$HOME/client.log"
grep -q '^drop$' "$HOME/client.log"
SHELL
