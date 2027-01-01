# Glide on Linux (experimental)

Glide draws a spring-driven cursor over your desktop. Clicks still go to the application at the real pointer position. Enable **Show the exact pointer position** to see that spot while the cursor catches up.

## Desktop support

| Session | Status |
|:--|:--|
| Linux Mint 22.3, Cinnamon on X11 | Tested startup, cursor overlay and shutdown |
| Xvfb with xcompmgr | Tested pointer movement, cursor changes, click-through, focus timer, settings, GTK panel and cleanup |
| Xfce (Xfwm4 4.18) and MATE (Marco 1.26) on X11 | Tested the two window managers with their compositors under Xvfb. Clicks, scrolling, focus and shutdown passed. Full desktop sessions remain untested |
| KDE Plasma or GNOME on native X11 | Expected to work with compositing enabled, untested |
| Standalone X11 window managers | Untested. A compositor such as picom must be running |
| Wayland, including XWayland | Unsupported |
| X11 without a compositor | Unsupported |

Run `echo "$XDG_SESSION_TYPE"` to check your session. Glide needs a native X11 desktop with an ARGB32 visual, Render, Shape 1.1, XFixes 4 and XInput2. Run `./Glide --check` before starting. It leaves the pointer alone.

## Run

For the portable archive, extract it and open a terminal in the extracted folder. Keep both programs together. For a source checkout, build with a current stable Rust toolchain and enter the output directory first.

```sh
cargo build --release --locked --bins
cd target/release
```

Run `./GlidePanel` and press **Start**. Closing the settings window leaves Glide running. Reopen it and press **Stop** to quit. The optional GTK 3 panel uses Python 3 and PyGObject. On Mint, Debian or Ubuntu, install `python3-gi` and `gir1.2-gtk-3.0` if missing.

To run without GTK, start `./Glide` in a terminal. Stop with Ctrl+C or run `./Glide --quit` from a second terminal. No root access or changes to the installed cursor theme are needed. Glide does not add itself to startup.

## Controls

The panel offers Glass, Metal, Ink, Clay, high contrast, three motion presets, size, glide strength, no delay, stretching, click ripples, drag trails, the scroll bead, shake to find, breathing and the focus timer. Both programs use `$XDG_CONFIG_HOME/glide/settings.txt` (normally `~/.config/glide/settings.txt`). Changes apply while Glide is running.

| Command | Action |
|:--|:--|
| `./Glide --status` | Check whether Glide is running, paused or stopped |
| `./Glide --settings` | List supported names, current values, minima and maxima |
| `./Glide --set size 150` | Set the size to 150% (50–300) |
| `./Glide --set material 0` | Select Glass (0), Metal (1), Ink (2) or Clay (3) |
| `./Glide --set feel 2` | Select Crisp (0), Smooth (1) or Liquid (2) |
| `./Glide --set dot 1` | Mark the real pointer position |
| `./Glide --toggle` | Pause or resume. The setting persists across restarts |
| `./Glide --set focus 25` | Set the next timer to 25 minutes |
| `./Glide --focus` | Start or cancel the timer |
| `./Glide --quit` | Exit and restore the native cursor |

You can bind the commands to shortcuts in your desktop settings using the full path to the executable.

## Differences from Windows

- Cursor shapes depend on Xcursor names. Visible unnamed cursors fall back to an arrow. Unrecognised named cursors and transparent cursors detected from their images stay native. Glide pauses when the active window reports fullscreen through EWMH.
- For refraction and contrast, Glide samples a small area of the application window under the pointer. Glass stays clear when the pixels are unavailable, including over the root window. Translucent windows and window edges may look different. The overlay can appear in screenshots and recordings.
- The Linux backend reads pointer coordinates, mouse button events and cursor changes. It does not read keystrokes, access the clipboard or microphone, save screen pixels or contact a network service. There are no activity badges, click sounds, video detection, tray menu or automatic updates.
- The X server owns the cursor hide for the lifetime of Glide's connection. On exit or a crash it removes the overlays and releases the hide. If the compositor stops or restarts, start Glide again once compositing is available.

## Development

Run `cargo test --locked --all-targets`. For an isolated X11 smoke test, install `xvfb xauth xcompmgr xdotool x11-utils x11-xserver-utils` on Mint, then run `sh tests/x11.sh`. The test uses a private X display and a temporary configuration. Run `sh installer/package-linux.sh` for a local tarball in `release/`.
