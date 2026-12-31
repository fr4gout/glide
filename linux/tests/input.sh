#!/bin/bash
# A private bus, home, runtime directory and headless display keep this test off the user's desktop.
set -eu
cd "$(dirname "$0")/../.."
mkdir -p target
HOME=$(mktemp -d "$PWD/target/input.XXXXXX")
export HOME
export XDG_DATA_HOME="$HOME/data" XDG_CONFIG_HOME="$HOME/config" XDG_CACHE_HOME="$HOME/cache" XDG_RUNTIME_DIR="$HOME/run" XDG_STATE_HOME="$HOME/state"
export GSETTINGS_BACKEND=keyfile GNOME_SHELL_SESSION_MODE=user GLIDE_TEST=headless
unset DISPLAY WAYLAND_DISPLAY SESSION_MANAGER DBUS_SESSION_BUS_ADDRESS
ext="$XDG_DATA_HOME/gnome-shell/extensions/glide@glide.local"
mkdir -p "$XDG_RUNTIME_DIR" "$ext"
chmod 700 "$XDG_RUNTIME_DIR"
unzip -q release/glide@glide.local.shell-extension.zip -d "$ext"
chmod +x "$ext/Glide"
cp linux/tests/input.js "$ext/"
sed -i "1i import {inputTest} from './input.js';" "$ext/extension.js"
sed -i '/this._changed = this._settings.connect/a\        inputTest(this);' "$ext/extension.js"
echo "Test logs in $HOME"
dbus-run-session -- bash -eu <<'SHELL'
gsettings set org.gnome.shell enabled-extensions "['glide@glide.local']"
if [[ -n ${TEST_CURSOR_THEME:-} ]]; then
    gsettings set org.gnome.desktop.interface cursor-theme "$TEST_CURSOR_THEME"
fi
export LIBGL_ALWAYS_SOFTWARE=1
gnome-shell --headless --wayland --wayland-display glide-test --no-x11 --virtual-monitor 1024x768 >"$HOME/shell.log" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT
for i in {1..100}; do
    if test -S "$XDG_RUNTIME_DIR/glide-test"; then break; fi
    sleep 0.1
done
GTK_THEME=Adwaita:light WAYLAND_DISPLAY=glide-test GDK_BACKEND=wayland /usr/bin/python3 linux/tests/window.py >"$HOME/client.log" 2>&1 &
client=$!
trap 'kill "$client" "$pid" 2>/dev/null || true' EXIT
for i in {1..300}; do
    if test -e "$HOME/done"; then break; fi
    sleep 0.1
done
grep -E 'GLIDE shake|GLIDE probe|JS ERROR|CRITICAL|meta_wayland_pointer_set_focus|Glide:' "$HOME/shell.log" | head -24
cat "$HOME/client.log"
test -e "$HOME/done"
/usr/bin/python3 linux/tests/check.py "$HOME"
grep -q 'GLIDE shake true' "$HOME/shell.log"
grep -q 'GLIDE probe 0 native true overlay false' "$HOME/shell.log"
grep -q 'GLIDE probe 1 native false overlay true keep-focus true' "$HOME/shell.log"
grep -q 'GLIDE probe 2 native true overlay false .*overlap 0' "$HOME/shell.log"
if grep -Eq 'meta_wayland_pointer_set_focus|JS ERROR' "$HOME/shell.log"; then exit 1; fi
diff -u <(printf 'click\nright\nscroll\n%.0s' {1..3}) <(grep -Ex 'click|right|scroll' "$HOME/client.log")
SHELL
