#!/bin/sh
# Per-user install or upgrade. Leave existing preferences and other extensions alone.
set -eu
cd "$(dirname "$0")"
id=glide@glide.local
zip="$id.shell-extension.zip"
if [ ! -f "$zip" ]; then
    if [ ! -f "../release/$zip" ]; then
        sh build.sh
    fi
    cd ../release
fi
data=${XDG_DATA_HOME:-$HOME/.local/share}
case "${XDG_SESSION_TYPE:-}" in
    x11) mode=x11 ;;
    wayland) mode=gnome ;;
    *) if [ -n "${WAYLAND_DISPLAY:-}" ]; then mode=gnome
       elif [ -n "${DISPLAY:-}" ]; then mode=x11
       else echo 'Run the installer from your desktop session.' >&2; exit 1; fi ;;
esac
if [ "$mode" = gnome ]; then
    case "${XDG_CURRENT_DESKTOP:-}" in
        *GNOME*|*gnome*|'') ;;
        *) echo "This Wayland desktop needs its own integration. Use GNOME 46–50 or a native X11 session." >&2; exit 1 ;;
    esac
    if ! gnome-shell --version | grep -Eq ' (4[6-9]|50)([.]|$)'; then
        echo 'This Wayland build supports GNOME Shell 46–50.' >&2
        exit 1
    fi
    dest="$data/gnome-shell/extensions/$id"
else
    dest="$data/glide"
fi
command -v unzip >/dev/null || { echo 'Please install unzip.' >&2; exit 1; }
if [ -e "$dest" ] && ! grep -Fq "\"$id\"" "$dest/metadata.json"; then
    echo "Unexpected existing folder: $dest" >&2; exit 1
fi
mkdir -p "$(dirname "$dest")"
stage=$(mktemp -d "$(dirname "$dest")/.glide-install.XXXXXX")
unzip -q "$zip" -d "$stage"
chmod u+x "$stage/Glide"
if ! "$stage/Glide" --version; then
    echo "Cannot execute this build on $(uname -m). Check architecture or build from source." >&2; exit 1
fi
if [ "$mode" = x11 ]; then
    cp x11-panel.py "$stage/"
fi
upgrade=no
if [ -d "$dest" ]; then
    upgrade=yes
    mkdir -p "$dest/schemas"
    mv -f "$stage"/schemas/* "$dest/schemas/"
    rmdir "$stage/schemas"
    mv -f "$stage"/* "$dest/"
    rmdir "$stage"
else
    mv "$stage" "$dest"
fi
if [ "$mode" = gnome ]; then
    if [ "$upgrade" = yes ]; then
        echo 'Updated Glide. Log out and back in to load the new Shell code. Your settings are preserved.'
    elif gnome-extensions info "$id" >/dev/null 2>&1 && gnome-extensions enable "$id"; then
        echo 'Open the mouse icon in the top bar.'
    else
        echo "Installed. Log out and back in, then run: gnome-extensions enable $id"
    fi
else
    echo "Standalone command: \"$dest/Glide\" --x11"
    if /usr/bin/python3 -c 'import gi; gi.require_version("Gtk", "3.0"); from gi.repository import Gtk' 2>/dev/null; then
        mkdir -p "$data/applications"
        /usr/bin/python3 - "$dest" "$data/applications/glide-x11.desktop" <<'PY'
from pathlib import Path
from sys import argv
from gi.repository import GLib
key = GLib.KeyFile()
for field, value in [('Type', 'Application'), ('Name', 'Glide'), ('Icon', 'input-mouse'),
                     ('Categories', 'Utility;Accessibility;')]:
    key.set_string('Desktop Entry', field, value)
path = argv[1] + '/x11-panel.py'
for ch in ['\\', '"', '$', '`']:
    path = path.replace(ch, '\\' + ch)
key.set_string('Desktop Entry', 'Exec', '/usr/bin/python3 "' + path.replace('%', '%%') + '"')
key.save_to_file(argv[2])
PY
        echo 'Launch Glide from your applications menu. Close the settings window to stop.'
    else
        echo 'For the optional X11 settings panel, install Python 3, PyGObject and GTK 3, then rerun this installer.'
    fi
fi
