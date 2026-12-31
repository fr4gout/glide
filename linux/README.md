# Glide on Linux

Glide draws an animated pointer. Clicks stay at the real pointer location.
Use **Shake to enlarge** to briefly grow the cursor by moving the mouse rapidly
back and forth, horizontally or vertically. Switching it off clears the gesture.

## Install or update

Run `uname -m` to choose the matching archive. Extract it into its own folder
and run the following from a terminal in that folder.

```sh
sh install.sh
```

The installer uses `unzip` and installs for the current user. No root access
is required. Updates preserve settings. The portable archives contain a static
Rust renderer, so a prebuilt release does not require Rust or a specific glibc.

| Session | How to start | Coverage |
| --- | --- | --- |
| GNOME Wayland 50 | Mouse icon in the top bar | Tested on GNOME Shell 50.1 |
| GNOME Wayland 46–49 | Same extension, with compatibility paths | Experimental, check on your version |
| Native X11 | Launch Glide or use the command below | Tested with Xvfb, both with and without xcompmgr |
| Other Wayland desktops | No system-wide integration yet | XWayland alone cannot replace the compositor's pointer |

### GNOME Wayland

After an upgrade, log out and back in to load the updated extension. For a
new install, if the icon is missing after login, run

```sh
gnome-extensions enable glide@glide.local
```

Use the top bar to pause Glide, toggle **Shake to enlarge**, choose a material
or motion style, start a focus timer or open Settings. The same switch lives
under **Settings → Effects**. Optional GNOME shortcuts are off by default.
Enable **Settings → Desktop → Enable Glide keyboard shortcuts** to use
Ctrl+Alt+G (toggle Glide), Ctrl+Alt+= or Ctrl+Alt+- (change size by 25%),
and Ctrl+Alt+F (start/stop focus). Existing desktop shortcut bindings are
not modified; availability depends on conflicts. To open settings, disable or
uninstall, respectively

```sh
gnome-extensions prefs glide@glide.local
gnome-extensions disable glide@glide.local
gnome-extensions uninstall glide@glide.local
```

Glide keeps Wayland pointer focus while hiding the native cursor. The overlay
is non-interactive. If visibility or focus cannot be maintained, Glide pauses.
A stopped renderer, a 350 ms timeout or disabling the extension also restores
the pointer. The extension uses a private pair of pipes with at most one
outstanding frame. Glide remains active in the GNOME overview, while the lock screen and
fullscreen apps use their own cursor by default.

### Native X11

The optional settings window needs Python 3, PyGObject and GTK 3. Launch
**Glide** from the application menu. Minimize to keep running and close to stop.
The X11 panel includes size, strength, material, motion, stretch, trail,
click ripples, vertical scroll bead, shake, dot and breathing. The standalone command works without
Python. Press Ctrl+C to stop. Add `--no-shake` to disable enlargement.

```sh
"${XDG_DATA_HOME:-$HOME/.local/share}/glide/Glide" --x11
```

The backend needs Shape 1.1, XFixes 4 and a TrueColor display with 32 bits
per pixel. It checks that the overlay's input region is empty before hiding
the cursor. X11 restores the native cursor on disconnect. A compositor
provides translucency. Without one, Glide uses a shaped silhouette and Metal
in place of Glass. A fullscreen window advertised by the window manager
pauses the overlay. Restart Glide if the compositor changes.
XInput 2 raw pointer events detect short clicks and vertical scrolling without
grabbing input or observing keyboard events. XInput 2.1 adds smooth relative
scroll axes; older servers fall back to pointer polling if raw events are
unavailable. Horizontal scrolling is passed through but does not animate the
vertical scroll bead. Real touchpad hardware still needs coverage.

To uninstall, close Glide and remove the installer-created `glide` folder
and `applications/glide-x11.desktop` under `$XDG_DATA_HOME` (normally
`~/.local/share`).

## Build

Install current stable Rust with Cargo, a C toolchain, GLib tools
(`glib-compile-schemas`), zip and tar. From the repository root

```sh
sh linux/build.sh
sh release/install.sh
```

To produce portable Intel/AMD and ARM64 archives in `release/` using rustup

```sh
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
sh linux/build.sh --portable
```

On a glibc development host, `cargo run --release -- --preview` opens a
windowed demo with X11 or XWayland. Keys 1–5 change material, Space cycles
shapes, S toggles shake and Escape quits. If XOpenIM fails, prefix this
command with `XMODIFIERS=@im=none`.

## Verification

- `cargo test --locked` exercises the shared Rust renderer and gestures.
- `bash linux/tests/input.sh` uses a private bus, headless GNOME Shell 50,
  a virtual pointer and a GTK 4 test window. It checks click and scroll delivery
  before activation, during Glide and after a simulated renderer failure,
  tests the shake switch and checks virtual screenshots for a duplicate pointer.
  The pixel comparison assumes a dark native cursor on a light background.
- `bash linux/tests/x11.sh` tests an isolated install on Xvfb. It needs
  XTest, xwininfo and xvfb-run. Include xcompmgr on PATH to test compositing.
- `bash linux/tests/shortcuts.sh` checks GNOME shortcut key dispatch, size limits,
  focus toggle and that disabling them releases the bindings.
- `bash linux/tests/cursors.sh` checks native Wayland app cursor matching, unknown
  cursor fallback, middle and double clicks, held dragging and GTK drag-and-drop.
- `bash linux/tests/mouse_qa_x11.sh` checks middle, right and double clicks,
  held dragging, vertical wheel events and GTK drag-and-drop before, during
  and after Glide. It uses the native build in `target/release/Glide`.
- Both desktop tests use dbus-run-session and Python 3 with PyGObject and GTK 4.
  Logs and virtual screenshots stay under `target/`.

## Limits

GNOME matches the actual cursor sprite and hotspot against installed cursor
theme images, using Shell hints where available. Unmatched visible cursors
use the Glide arrow by default; turn on **Keep unsupported native cursor
shapes** to retain their native appearance. Hidden/transparent cursors remain
hidden. Only cursor pixels are read, never desktop pixels. X11
uses named cursors and falls back to the arrow for unknown names. Test
fractional scaling, different themes and multiple monitors on your hardware. Multiple independent X screens are unsupported. The portable
ARM64 build is cross-compiled and needs native desktop testing.

Glass uses a transparent fallback. Desktop pixels are not sampled by Glide.
True refraction is only available over the preview's generated background.
High contrast uses solid black and white outlines on Linux, without automatic
background-dependent inversion; this avoids desktop pixel capture and keeps
the cursor visible against both light and dark surfaces.
GNOME's optional badges use Caps Lock state, layout abbreviation, recent key
event timing, clipboard owner changes and system microphone mute status.
No key values, clipboard data or microphone audio are read. App-specific
mute, browser-specific detection, click sounds, video detection, the Windows
updater, and the microphone shortcut are not implemented; global shortcuts
are available only on GNOME.
