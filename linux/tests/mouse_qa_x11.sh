#!/bin/bash
# Verify real application events before, during and after Glide on a private Xvfb.
# Usage: bash linux/tests/mouse_qa_x11.sh [path/to/Glide]
set -eu
cd "$(dirname "$0")/../.."
GLIDE_BIN=$(realpath "${1:-target/release/Glide}")
test -x "$GLIDE_BIN"
export GLIDE_BIN
HOME=$(mktemp -d "$PWD/target/mouse-qa.XXXXXX")
export HOME XDG_CONFIG_HOME="$HOME/config" XDG_DATA_HOME="$HOME/data" XDG_CACHE_HOME="$HOME/cache" XDG_RUNTIME_DIR="$HOME/run" XDG_STATE_HOME="$HOME/state"
mkdir -m700 "$XDG_RUNTIME_DIR"
unset DISPLAY WAYLAND_DISPLAY SESSION_MANAGER DBUS_SESSION_BUS_ADDRESS
export XDG_SESSION_TYPE=x11 GDK_BACKEND=x11 GSETTINGS_BACKEND=keyfile
printf 'Mouse QA logs in %s\n' "$HOME"
dbus-run-session -- xvfb-run -a -s '-screen 0 800x600x24' bash -eu <<'TEST'
if [[ ${MOUSE_QA_COMPOSITOR:-0} == 1 ]]; then
    xcompmgr -a >"$HOME/compositor.log" 2>&1 &
    sleep .4
    kill -0 "$!"
fi
/usr/bin/python3 linux/tests/mouse_qa.py >"$HOME/events" 2>"$HOME/gtk.log" &
app=$!
trap 'kill "$app" 2>/dev/null || true' EXIT
for i in {1..80}; do
    if test -e "$HOME/ready"; then break; fi
    sleep .1
done
test -e "$HOME/ready" || { cat "$HOME/gtk.log"; exit 1; }
/usr/bin/python3 - <<'PY'
import ctypes as c
import os
from pathlib import Path
import subprocess as sp
import time

lib = c.CDLL('libX11.so.6')
test = c.CDLL('libXtst.so.6')
lib.XOpenDisplay.restype = c.c_void_p
lib.XCloseDisplay.argtypes = [c.c_void_p]
d = c.c_void_p(lib.XOpenDisplay(None))
assert d.value
log = Path.home() / 'events'


def motion(x, y):
    test.XTestFakeMotionEvent(d, 0, x, y, 0)
    lib.XSync(d, 0)
    time.sleep(.08)


def button(b, state):
    test.XTestFakeButtonEvent(d, b, state, 0)
    lib.XSync(d, 0)
    time.sleep(.07)


def click(b):
    button(b, 1)
    button(b, 0)


def events():
    return log.read_text().splitlines()


def cycle(label):
    start = len(events())
    motion(300, 250)
    click(2)  # Middle.
    time.sleep(.5)
    click(3)  # Right.
    time.sleep(.5)
    click(1)
    click(1)  # Two presses must be delivered as a double-click.
    time.sleep(.5)
    button(1, 1)
    motion(350, 250)
    motion(420, 270)
    button(1, 0)
    click(4)  # Vertical up.
    click(5)  # Vertical down.
    # Actual GTK DnD: cross the lower panels with the primary button held.
    motion(200, 530)
    button(1, 1)
    for x in [260, 360, 500, 600]:
        motion(x, 530)
    button(1, 0)
    time.sleep(.7)
    result = events()[start:]
    # Exclude drag-begin/end on ordinary click gestures and assert the one
    # actual move-while-held separately. Preserve all click counts exactly.
    clicks = [line for line in result if line.startswith(('press ', 'release '))]
    expected_clicks = [f'{kind} {b} {n}' for b, n in [(2, 1), (3, 1), (1, 1), (1, 2), (1, 1)]
                       for kind in ['press', 'release']]
    assert clicks == expected_clicks, (label, clicks)
    held = [line for line in result if line.startswith('drag-end ') and line != 'drag-end 0.0 0.0']
    assert held == ['drag-end 120.0 20.0'], (label, held)
    wheel = [line for line in result if line.startswith('scroll ')]
    assert wheel == ['scroll 0.0 -1.0', 'scroll 0.0 1.0'], (label, wheel)
    dnd = [line for line in result if line in ['dnd-begin', 'drop']]
    assert dnd == ['dnd-begin', 'drop'], (label, dnd)
    print(label, 'middle/right/double click, held drag, scroll and GTK DnD passed')
    return clicks, held, wheel, dnd


def overlay_info():
    info = sp.run(['xwininfo', '-name', 'Glide cursor'], capture_output=True, text=True, timeout=2)
    return info.stdout if info.returncode == 0 else ''


p = None
try:
    baseline = cycle('Before Glide')
    p = sp.Popen([os.environ['GLIDE_BIN'], '--x11', '--panel'], stdin=sp.PIPE, text=True)
    print('1 1 100 100 28', file=p.stdin, flush=True)
    for _ in range(40):
        if 'IsViewable' in overlay_info():
            break
        assert p.poll() is None, f'Glide exited with {p.returncode}'
        time.sleep(.1)
    assert 'IsViewable' in overlay_info(), 'Glide overlay did not become visible'
    assert cycle('With Glide') == baseline
    assert p.poll() is None and 'IsViewable' in overlay_info(), 'Glide unexpectedly stopped during input'
    # Closing the panel's pipe is the graceful stop path used by the GUI.
    p.stdin.close()
    assert p.wait(timeout=3) == 0, 'Glide did not exit cleanly'
    assert overlay_info() == '', 'Glide left an overlay after exit'
    assert cycle('After Glide') == baseline
finally:
    if p is not None and p.poll() is None:
        p.kill()
        p.wait(timeout=3)
    lib.XCloseDisplay(d)
PY
TEST
