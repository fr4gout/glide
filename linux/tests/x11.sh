#!/bin/bash
# All pointer actions are scoped to a fresh Xvfb server.
set -eu
cd "$(dirname "$0")/../.."
HOME=$(mktemp -d "$PWD/target/x11.XXXXXX")
export HOME XDG_CONFIG_HOME="$HOME/config" XDG_DATA_HOME="$HOME/data" XDG_CACHE_HOME="$HOME/cache" XDG_RUNTIME_DIR="$HOME/run"
mkdir -m700 "$XDG_RUNTIME_DIR"
unset WAYLAND_DISPLAY DISPLAY DBUS_SESSION_BUS_ADDRESS
export XDG_SESSION_TYPE=x11 GDK_BACKEND=x11 GSETTINGS_BACKEND=keyfile
echo "Test logs in $HOME"
sh release/install.sh
test -x "$XDG_DATA_HOME/glide/Glide"
# A developer can test a freshly built renderer without replacing release archives.
if test -n "${GLIDE_TEST_BINARY:-}"; then
    install -m755 "$GLIDE_TEST_BINARY" "$XDG_DATA_HOME/glide/Glide"
    cp linux/x11-panel.py "$XDG_DATA_HOME/glide/"
fi
if command -v desktop-file-validate >/dev/null && test -f "$XDG_DATA_HOME/applications/glide-x11.desktop"; then
    desktop-file-validate "$XDG_DATA_HOME/applications/glide-x11.desktop"
fi
dbus-run-session -- xvfb-run -a -s '-screen 0 800x600x24' bash -eu <<'TEST'
if command -v xcompmgr >/dev/null; then
    xcompmgr -a >"$HOME/compositor.log" 2>&1 &
    sleep .4
    kill -0 "$!"
fi
/usr/bin/python3 linux/tests/window.py >"$HOME/events" 2>"$HOME/gtk.log" &
app=$!
trap 'kill "$app" 2>/dev/null || true' EXIT
for i in {1..80}; do
    if test -e "$HOME/ready"; then break; fi
    sleep 0.1
done
test -e "$HOME/ready"
/usr/bin/python3 - <<'PY'
import ctypes as c
import subprocess as sp
import time
from pathlib import Path

lib = c.CDLL("libX11.so.6")
test = c.CDLL("libXtst.so.6")
lib.XOpenDisplay.restype = c.c_void_p
d = c.c_void_p(lib.XOpenDisplay(None))
assert d.value

def move(x):
    test.XTestFakeMotionEvent(d, 0, x, 255, 0)
    lib.XSync(d, 0)
    time.sleep(.04)

def clicks():
    for b in [1, 3, 4]:
        for state in [1, 0]:
            test.XTestFakeButtonEvent(d, b, state, 0)
            lib.XSync(d, 0)
            time.sleep(.06)

def info():
    return sp.check_output(['xwininfo', '-name', 'Glide cursor'], text=True, timeout=2)

def height():
    return int(info().split('Height: ')[1].splitlines()[0])

def width():
    return int(info().split('Width: ')[1].splitlines()[0])

def pulse(button):
    # Queue a press and release together: polling a button mask alone cannot
    # observe this short click/wheel pulse reliably.
    for state in [1, 0]:
        test.XTestFakeButtonEvent(d, button, state, 0)
    lib.XSync(d, 0)

move(350)
clicks()
cmd = [str(Path.home() / 'data/glide/Glide'), '--x11']
p = sp.Popen(cmd + ['--panel'], stdin=sp.PIPE, text=True)
try:
    for shake in [0, 32]:
        print('1 1 100 100', shake, file=p.stdin, flush=True)
        time.sleep(.55)
        assert p.poll() is None
        assert 'IsViewable' in info()
        clicks()
        for n in range(10):
            move(290 if n % 2 else 430)
        time.sleep(.19)
        h = height()
        print('Shake', bool(shake), 'height', h)
        assert (h > 60) == bool(shake)
    # A passive XI2 observer must preserve the client's delivery and show the
    # actual scroll/ripple visuals even for a pulse shorter than a polling loop.
    print('1 1 100 100', 0, file=p.stdin, flush=True)
    move(350)
    time.sleep(1.2)
    normal = width()
    pulse(5)
    time.sleep(.18)
    assert abs(width() - normal) <= 2, ('scroll effect disabled', normal, width())
    print('1 1 100 100', 1 << 13, file=p.stdin, flush=True)
    time.sleep(.15)
    pulse(5)
    time.sleep(.22)
    scrolled = width()
    print('Scroll bead geometry:', normal, '->', scrolled)
    assert scrolled > normal + 8, ('scroll effect missing', normal, scrolled)
    time.sleep(1.3)
    print('1 1 100 100', 16, file=p.stdin, flush=True)
    time.sleep(.15)
    normal = width()
    pulse(1)
    time.sleep(.14)
    rippled = width()
    print('Rapid click ripple geometry:', normal, '->', rippled)
    assert rippled > normal + 10, ('rapid click ripple missing', normal, rippled)
    # Emulate the two standard window manager properties on the isolated server.
    lib.XDefaultRootWindow.restype = c.c_ulong
    lib.XInternAtom.restype = c.c_ulong
    root = c.c_ulong(lib.XDefaultRootWindow(d))
    # A client can hide its pointer with an unnamed, fully transparent cursor.
    window = lib.XCreateSimpleWindow(d, root, 0, 0, 800, 600, 0, 0, 0)
    blank = lib.XCreateBitmapFromData(d, root, b'\0', 1, 1)
    color = (c.c_ulong * 4)()
    hidden = lib.XCreatePixmapCursor(d, blank, blank, color, color, 0, 0)
    lib.XDefineCursor(d, window, hidden)
    lib.XMapRaised(d, window)
    lib.XSync(d, 0)
    def wait_state(state):
        for _ in range(60):
            if state in info():
                return
            time.sleep(.05)
        raise AssertionError(state)
    wait_state('IsUnMapped')
    lib.XDestroyWindow(d, window)
    lib.XSync(d, 0)
    wait_state('IsViewable')
    print('Transparent cursor and recovery passed')

    def prop(key, kind, value):
        atom = c.c_ulong(lib.XInternAtom(d, key, 0))
        data = c.c_ulong(value)
        lib.XChangeProperty(d, root, atom, c.c_ulong(kind), 32, 0, c.byref(data), 1)
        lib.XSync(d, 0)
    prop(b'_NET_ACTIVE_WINDOW', 33, root.value)
    prop(b'_NET_WM_STATE', 4, lib.XInternAtom(d, b'_NET_WM_STATE_FULLSCREEN', 0))
    time.sleep(.35)
    assert 'IsUnMapped' in info()
    prop(b'_NET_WM_STATE', 4, 0)
    time.sleep(.35)
    assert 'IsViewable' in info()
    second = sp.run(cmd, capture_output=True, text=True, timeout=2)
    assert second.returncode and 'already running' in second.stderr
finally:
    p.stdin.close()
    assert p.wait(timeout=3) == 0
clicks()
assert Path.home().joinpath('events').read_text().splitlines() == ['click', 'right', 'scroll'] * 3 + ['scroll', 'scroll', 'click'] + ['click', 'right', 'scroll']
print('X11 overlay, both shake settings, single instance, input and cleanup passed')
PY
kill "$app"
if test -e "$XDG_DATA_HOME/applications/glide-x11.desktop"; then
    /usr/bin/python3 "$XDG_DATA_HOME/glide/x11-panel.py" >"$HOME/panel.log" 2>&1 &
    panel=$!
    wait_overlay() {
        for i in {1..60}; do
            if [[ $1 == present ]] && ! kill -0 "$panel" 2>/dev/null; then break; fi
            tree=$(xwininfo -root -tree) || return 1
            if [[ $tree == *"Glide cursor"* ]]; then
                if [[ $1 == present ]]; then return 0; fi
            elif [[ $1 == absent ]]; then
                return 0
            fi
            sleep .1
        done
        echo "Expected Glide cursor to be $1" >&2
        cat "$HOME/panel.log" >&2
        return 1
    }
    wait_overlay present
    kill "$panel"
    wait_overlay absent
fi
TEST
