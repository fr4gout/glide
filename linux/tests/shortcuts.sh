#!/bin/bash
# Actual shortcut dispatch in a private GNOME headless compositor, never the live desktop.
set -eu
cd "$(dirname "$0")/../.."
mkdir -p target
HOME=$(mktemp -d "$PWD/target/shortcuts.XXXXXX")
export HOME XDG_DATA_HOME="$HOME/data" XDG_CONFIG_HOME="$HOME/config" XDG_CACHE_HOME="$HOME/cache" XDG_RUNTIME_DIR="$HOME/run" XDG_STATE_HOME="$HOME/state"
export GSETTINGS_BACKEND=keyfile GNOME_SHELL_SESSION_MODE=user GLIDE_TEST=headless
unset DISPLAY WAYLAND_DISPLAY SESSION_MANAGER DBUS_SESSION_BUS_ADDRESS
ext="$XDG_DATA_HOME/gnome-shell/extensions/glide@glide.local"
mkdir -p "$XDG_RUNTIME_DIR" "$ext"; chmod 700 "$XDG_RUNTIME_DIR"
unzip -q release/glide@glide.local.shell-extension.zip -d "$ext"; chmod +x "$ext/Glide"
if [[ ${TEST_GNOME_SOURCE:-0} == 1 ]]; then
    cp linux/gnome/*.js "$ext/"
    cp linux/gnome/schemas/*.xml "$ext/schemas/"
    glib-compile-schemas --strict "$ext/schemas"
fi
cp linux/tests/shortcuts.js "$ext/"
sed -i "1i import {shortcutTest} from './shortcuts.js';" "$ext/extension.js"
sed -i '/this._changed = this._settings.connect/a\        shortcutTest(this);' "$ext/extension.js"
echo "Shortcut test logs in $HOME"
dbus-run-session -- bash -eu <<'SHELL'
gsettings set org.gnome.shell enabled-extensions "['glide@glide.local']"
export LIBGL_ALWAYS_SOFTWARE=1
gnome-shell --headless --wayland --wayland-display glide-shortcuts-qa --no-x11 --virtual-monitor 1024x768 >"$HOME/shell.log" 2>&1 &
pid=$!; trap 'kill "$pid" 2>/dev/null || true' EXIT
for i in {1..100}; do test ! -S "$XDG_RUNTIME_DIR/glide-shortcuts-qa" || break; sleep .1; done
GTK_THEME=Adwaita:light WAYLAND_DISPLAY=glide-shortcuts-qa GDK_BACKEND=wayland /usr/bin/python3 linux/tests/window.py >"$HOME/client.log" 2>&1 &
client=$!; trap 'kill "$client" "$pid" 2>/dev/null || true' EXIT
for i in {1..350}; do test ! -e "$HOME/done" || break; sleep .1; done
grep -E 'GLIDE_SHORTCUT_QA|JS ERROR|Glide:' "$HOME/shell.log" | tail -30 || true
test "$(cat "$HOME/done")" = pass
if grep -Eq 'JS ERROR|meta_wayland_pointer_set_focus' "$HOME/shell.log"; then exit 1; fi
SHELL
