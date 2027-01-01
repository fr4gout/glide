#!/bin/sh
# Exercise only a private, disposable display. Never move the desktop pointer.
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --bins
export GLIDE="${CARGO_TARGET_DIR:-target}/debug/Glide"
export XDG_SESSION_TYPE=x11
unset WAYLAND_DISPLAY
timeout 30 xvfb-run -a sh -eu <<'TEST'
export XDG_CONFIG_HOME="$(mktemp -d)"
trap 'rm -rf "$XDG_CONFIG_HOME"' EXIT
if "$GLIDE" --check 2>"$XDG_CONFIG_HOME/error"; then exit 1; fi
grep -q 'no X11 compositor' "$XDG_CONFIG_HOME/error"
xcompmgr -n >"$XDG_CONFIG_HOME/compositor.log" 2>&1 &
compositor=$!
sleep 0.3
"$GLIDE" --check
if XDG_SESSION_TYPE=wayland "$GLIDE" --check 2>"$XDG_CONFIG_HOME/error"; then exit 1; fi
grep -q 'Wayland' "$XDG_CONFIG_HOME/error"
if "$GLIDE" --set size 301 2>/dev/null; then exit 1; fi
"$GLIDE" --set size 150
"$GLIDE" --settings | grep -q '^size 150 '
"$GLIDE" &
pid=$!
sleep 0.4
test "$("$GLIDE" --status)" = running
if timeout 2 "$GLIDE" 2>"$XDG_CONFIG_HOME/error"; then exit 1; fi
grep -q 'already running' "$XDG_CONFIG_HOME/error"

# Cursor notifications must keep working even if the cursor owner exits.
xsetroot -cursor_name left_ptr
sleep 0.4
width() {
    xdotool search --onlyvisible --name '^Glide$' getwindowgeometry --shell | sed -n 's/^WIDTH=//p'
}
arrow=$(width)
xsetroot -cursor_name xterm
sleep 0.5
test "$(width)" -lt "$arrow"

# A real X client below all the layers must still receive pointer input.
xev -geometry 250x250+30+30 -event mouse >"$XDG_CONFIG_HOME/events" &
client=$!
sleep 0.2
xdotool mousemove 100 100
sleep 0.5
"$GLIDE" --set render 2
sleep 0.35
xdotool mousedown 1
sleep 0.15
xdotool mousemove 175 125
sleep 0.2
if xdotool search --onlyvisible --name '^Glide$'; then exit 1; fi
xdotool mouseup 1
sleep 0.2
xdotool search --onlyvisible --name '^Glide$' >/dev/null
"$GLIDE" --set render 1
xdotool mousemove 100 100
sleep 0.35
xdotool click 1 click 4
grep -q 'root:(100,100)' "$XDG_CONFIG_HOME/events"
grep -q 'button 1,' "$XDG_CONFIG_HOME/events"
grep -q 'button 4,' "$XDG_CONFIG_HOME/events"
"$GLIDE" --focus
sleep 1
test "$(xdotool search --onlyvisible --name '^Glide$' | wc -l)" -ge 2
"$GLIDE" --toggle
sleep 0.4
test "$("$GLIDE" --status)" = paused
if xdotool search --onlyvisible --name '^Glide$'; then exit 1; fi
"$GLIDE" --toggle
sleep 0.4
"$GLIDE" --quit
wait "$pid"
test "$("$GLIDE" --status)" = stopped
"$GLIDE" &
pid=$!
sleep 0.3
kill -KILL "$pid"
wait "$pid" 2>/dev/null || true
test "$("$GLIDE" --status)" = stopped
if xdotool search --name '^Glide$'; then exit 1; fi
"$GLIDE" 2>"$XDG_CONFIG_HOME/error" &
pid=$!
sleep 0.3
kill "$compositor"
if wait "$pid"; then exit 1; fi
grep -q 'compositor changed' "$XDG_CONFIG_HOME/error"
kill "$client"
echo 'X11 smoke test passed'
TEST
