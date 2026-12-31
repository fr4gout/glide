import Clutter from 'gi://Clutter';
import Meta from 'gi://Meta';
import Cogl from 'gi://Cogl';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';
import Shell from 'gi://Shell';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import {getInputSourceManager} from 'resource:///org/gnome/shell/ui/status/keyboard.js';
import {getMixerControl} from 'resource:///org/gnome/shell/ui/status/volume.js';
import {materials, feels} from './options.js';
import {CursorMatcher} from './cursorMatcher.js';

const tickMs = 10;
const monotonic = () => Math.floor(GLib.get_monotonic_time() / 1000);
const buttons = Clutter.ModifierType.BUTTON1_MASK | Clutter.ModifierType.BUTTON2_MASK | Clutter.ModifierType.BUTTON3_MASK;

// One outstanding request, with bounded asynchronous reads. Never wait for the worker
// on the compositor thread, even when the renderer dies halfway through a frame.
async function receive(stream, count, cancel) {
    while (stream.get_available() < count) {
        const n = await new Promise((resolve, reject) => {
            stream.fill_async(count - stream.get_available(), GLib.PRIORITY_DEFAULT, cancel, (s, result) => {
                try {
                    resolve(s.fill_finish(result));
                } catch (e) {
                    reject(e);
                }
            });
        });
        if (!n)
            throw new Error('Glide renderer closed its pipe');
    }
    return stream.read_bytes(count, cancel);
}

// Shell-owned actors may advertise their cursor type directly. Application
// surfaces inherit a cursor type even when the client supplied its own cursor;
// the matcher below reads the compositor's actual cursor sprite in that case.
const C = Clutter.CursorType ?? {};
const shapes = new Map(Object.entries({
    DEFAULT: 0, POINTER: 1, TEXT: 2, WAIT: 4, PROGRESS: 4,
    E_RESIZE: 5, W_RESIZE: 5, EW_RESIZE: 5, COL_RESIZE: 5,
    N_RESIZE: 6, S_RESIZE: 6, NS_RESIZE: 6, ROW_RESIZE: 6,
    NW_RESIZE: 7, SE_RESIZE: 7, NWSE_RESIZE: 7,
    NE_RESIZE: 8, SW_RESIZE: 8, NESW_RESIZE: 8,
    ZOOM_IN: 10, ZOOM_OUT: 11, MOVE: 12, ALL_SCROLL: 12, ALL_RESIZE: 12,
    NOT_ALLOWED: 13, NO_DROP: 13, CROSSHAIR: 14, HELP: 15,
    GRAB: 17, GRABBING: 18,
}).filter(([name]) => C[name] !== undefined).map(([name, shape]) => [C[name], shape]));

function shapeFor(actor) {
    for (let a = actor; a && a !== global.stage; a = a.get_parent()) {
        if (a instanceof Meta.WindowActor) return null;
        const type = a.get_cursor_type?.() ?? C.INHERIT;
        if (type !== C.INHERIT) return shapes.get(type) ?? null;
    }
    return null;
}

export default class GlideExtension extends Extension {
    enable() {
        this._settings = this.getSettings();
        this._tracker = global.backend?.get_cursor_tracker?.() ?? Meta.CursorTracker.get_for_display(global.display);
        const backend = global.stage.get_context?.()?.get_backend() ?? Clutter.get_default_backend();
        this._context = backend.get_cogl_context?.();
        this._seat = backend.get_default_seat();
        this._keepFocus = false;
        this._actor = new Clutter.Actor({reactive: false, visible: false});
        global.stage.add_child(this._actor);
        this._hidden = false;
        this._duration = 0;
        this._end = 0;
        this._shortcutsEnabled = false;
        this._registeredShortcuts = [];
        this._panel = new PanelMenu.Button(0, 'Glide');
        this._panel.add_child(new St.Icon({icon_name: 'input-mouse-symbolic', style_class: 'system-status-icon'}));
        Main.panel.addToStatusArea(this.uuid, this._panel);
        const menu = this._panel.menu;
        this._toggle = new PopupMenu.PopupSwitchMenuItem('Glide', this._settings.get_boolean('active'));
        this._toggle.connect('toggled', (_, active) => this._settings.set_boolean('active', active));
        menu.addMenuItem(this._toggle);
        this._shake = new PopupMenu.PopupSwitchMenuItem('Shake to enlarge', this._settings.get_boolean('shake'));
        this._shake.connect('toggled', (_, enabled) => this._settings.set_boolean('shake', enabled));
        menu.addMenuItem(this._shake);
        this._choices = [];
        for (const [key, names] of [['material', materials], ['feel', feels]]) {
            const sub = new PopupMenu.PopupSubMenuMenuItem('');
            menu.addMenuItem(sub);
            names.forEach((name, i) => sub.menu.addAction(name, () => this._settings.set_int(key, i)));
            this._choices.push({sub, key, names});
        }
        this._focus = menu.addAction('Start focus', () => this._toggleFocus());
        menu.addAction('Settings', () => this.openPreferences());
        this._changed = this._settings.connect('changed', () => this._configure());
        this._configure();
    }

    _toggleFocus() {
        if (this._focusTimer) {
            this._cancelFocus();
        } else {
            this._duration = 60 * this._settings.get_int('focus');
            this._end = monotonic() + 1000 * this._duration;
            this._focusTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 1000 * this._duration, () => {
                this._focusTimer = this._end = 0;
                this._focusLabel();
                Main.notify('Glide', 'Focus complete');
                return GLib.SOURCE_REMOVE;
            });
        }
        this._focusLabel();
    }

    _cancelFocus() {
        if (this._focusTimer)
            GLib.Source.remove(this._focusTimer);
        this._focusTimer = this._end = 0;
    }

    _clearShortcuts() {
        for (const name of this._registeredShortcuts)
            Main.wm.removeKeybinding(name);
        this._registeredShortcuts = [];
        this._shortcutsEnabled = false;
    }

    _syncShortcuts() {
        const enabled = this._settings.get_boolean('shortcuts');
        if (enabled === this._shortcutsEnabled) return;
        if (!enabled) {
            this._clearShortcuts();
            return;
        }
        this._shortcutsEnabled = true;
        const size = delta => this._settings.set_int('size', Math.max(50, Math.min(300, this._settings.get_int('size') + delta)));
        const noRepeat = Meta.KeyBindingFlags.IGNORE_AUTOREPEAT ?? 0;
        const modes = Shell.ActionMode.NORMAL | Shell.ActionMode.OVERVIEW;
        const actions = [
            ['glide-toggle', noRepeat, () => this._settings.set_boolean('active', !this._settings.get_boolean('active'))],
            ['glide-grow', 0, () => size(25)],
            ['glide-shrink', 0, () => size(-25)],
            ['glide-focus', noRepeat, () => this._toggleFocus()],
        ];
        for (const [name, flags, action] of actions) {
            try {
                const result = Main.wm.addKeybinding(name, this._settings, flags, modes, () => {
                    if (this._settings?.get_boolean('shortcuts') && !Main.sessionMode.isLocked) action();
                });
                if (result !== Meta.KeyBindingAction.NONE)
                    this._registeredShortcuts.push(name);
                else
                    console.warn(`Glide: could not register shortcut ${name}`);
            } catch (e) {
                // Do not change other GNOME or user keybindings on conflicts.
                console.warn(`Glide: shortcut ${name} unavailable: ${e.message}`);
            }
        }
    }

    _focusLabel() {
        this._focus.label.text = this._end ? 'Stop focus' : 'Start focus · ' + this._settings.get_int('focus') + ' min';
    }

    _configure() {
        this._focusLabel();
        const s = this._settings;
        const active = s.get_boolean('active');
        this._syncShortcuts();
        this._toggle.setToggleState(active);
        this._shake.setToggleState(s.get_boolean('shake'));
        for (const {sub, key, names} of this._choices)
            sub.label.text = names[s.get_int(key)];
        const effects = ['stretch', 'trail', 'ripples', 'shake', 'dot', 'breathe'];
        this._flags = effects.reduce((v, key, i) => v | (s.get_boolean(key) ? 4 << i : 0), 0);
        this._look = ['material', 'feel', 'size', 'strength'].map(k => s.get_int(k));
        this._lastKey = null;
        if (this._worker) {
            if (!s.get_boolean('copied'))
                this._copied = 0;
            if (!s.get_boolean('typing'))
                this._typed = this._lastPress = 0;
        }
        if (!active)
            this._stop();
        else if (!this._worker)
            this._start();
    }

    _start() {
        try {
            this._worker = Gio.Subprocess.new([this.path + '/Glide', '--render'],
                Gio.SubprocessFlags.STDIN_PIPE | Gio.SubprocessFlags.STDOUT_PIPE);
            this._worker.wait_async(null, (worker, result) => {
                worker.wait_finish(result);
                if (worker === this._worker)
                    this._fail(new Error('Glide renderer exited'));
            });
            this._out = this._worker.get_stdin_pipe();
            this._in = Gio.BufferedInputStream.new_sized(this._worker.get_stdout_pipe(), 768 * 768 * 4);
            this._cancel = new Gio.Cancellable();
            this._startTime = monotonic();
            this._busy = false;
            this._clicked = false;
            this._wheel = 0;
            this._lastButtons = 0;
            this._cursorMatcher = new CursorMatcher();
            this._cursorChanged = this._tracker.connect('cursor-changed', () => {
                this._cursorMatcher?.invalidate();
            });
            const cursorPrefsChanged = () => {
                this._cursorMatcher?.destroy();
                this._cursorMatcher = new CursorMatcher();
            };
            try {
                this._cursorPrefs = this._tracker.connect('cursor-prefs-changed', cursorPrefsChanged);
            } catch (_) {
                // Older Mutter releases may not expose the preference signal.
                // Observe only the desktop cursor settings instead.
                try {
                    this._cursorSettings = new Gio.Settings({schema_id: 'org.gnome.desktop.interface'});
                    this._cursorThemeChanged = this._cursorSettings.connect('changed::cursor-theme', cursorPrefsChanged);
                    this._cursorSizeChanged = this._cursorSettings.connect('changed::cursor-size', cursorPrefsChanged);
                } catch (_) { /* Theme changes take effect after restarting Glide. */ }
            }
            this._typed = this._lastPress = this._copied = 0;
            // Badge signals only. No clipboard contents or key values are requested.
            this._selection = global.display.get_selection();
            this._owner = this._selection.connect('owner-changed', (_, type, owner) => {
                if (type === Meta.SelectionType.CLIPBOARD && owner && this._settings.get_boolean('copied'))
                    this._copied = monotonic() + 1500;
            });
            const observeEvent = event => {
                if (event.type() === Clutter.EventType.KEY_PRESS && this._settings.get_boolean('typing')) {
                    const at = monotonic();
                    if (at - this._lastPress < 420)
                        this._typed = at + 850;
                    this._lastPress = at;
                }
                if (event.type() === Clutter.EventType.BUTTON_PRESS && event.get_button() <= 3)
                    this._clicked = true;
                if (event.type() === Clutter.EventType.SCROLL && this._settings.get_boolean('scroll')) {
                    const direction = event.get_scroll_direction();
                    let wheel = 0;
                    if (direction === Clutter.ScrollDirection.SMOOTH) {
                        const [dx, dy] = event.get_scroll_delta();
                        wheel = -Math.sign(dy || dx) * 120;
                    } else if (direction === Clutter.ScrollDirection.UP || direction === Clutter.ScrollDirection.LEFT)
                        wheel = 120;
                    else if (direction === Clutter.ScrollDirection.DOWN || direction === Clutter.ScrollDirection.RIGHT)
                        wheel = -120;
                    // A smooth-scroll end event has zero delta and must not
                    // erase an already queued wheel effect.
                    if (wheel) this._wheel = wheel;
                }
                return Clutter.EVENT_PROPAGATE;
            };
            // Wayland client scroll events can be routed directly by Mutter,
            // before Shell's captured-event; do not grab input or inspect input
            // devices to obtain these. Native scrolling remains unaffected.
            this._event = global.stage.connect('captured-event', (_, event) => observeEvent(event));
            // The renderer may be idle. Hide the overlay immediately if the native
            // pointer becomes visible, even before the next frame is requested.
            this._visibility = this._tracker.connect('visibility-changed', () => {
                if (this._tracker.get_pointer_visible()) {
                    // On 46–48 Mutter may show the pointer again on motion.
                    if (this._hidden && !this._tracker.inhibit_cursor_visibility)
                        this._tracker.set_pointer_visible(false);
                    if (this._tracker.get_pointer_visible())
                        this._actor.hide();
                }
            });
            this._timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, tickMs, () => {
                try {
                    this._tick();
                } catch (e) {
                    this._fail(e);
                }
                return this._worker ? GLib.SOURCE_CONTINUE : GLib.SOURCE_REMOVE;
            });
        } catch (e) {
            this._fail(e);
        }
    }

    _showNative() {
        if (this._hidden) {
            this._hidden = false;
            if (this._tracker.uninhibit_cursor_visibility)
                this._tracker.uninhibit_cursor_visibility();
            else
                this._tracker.set_pointer_visible(true);
        }
        if (this._keepFocus) {
            this._seat.uninhibit_unfocus();
            this._keepFocus = false;
        }
    }

    _hideNative() {
        // Like GNOME's magnifier, acquire our own seat inhibitor first. Without
        // it Mutter drops wl_pointer focus when the system cursor disappears.
        if (!this._keepFocus) {
            this._seat.inhibit_unfocus();
            this._keepFocus = true;
        }
        if (!this._hidden) {
            if (this._tracker.inhibit_cursor_visibility)
                this._tracker.inhibit_cursor_visibility();
            else
                this._tracker.set_pointer_visible(false);
            this._hidden = true;
        }
        this._checkPointer();
    }

    _checkPointer() {
        if (this._hidden && (this._tracker.get_pointer_visible() || !this._seat.is_unfocus_inhibited()))
            throw new Error('Cannot hide the native pointer while keeping input focus');
    }

    _restore() {
        this._actor.hide();
        this._showNative();
        this._lastKey = null;
        this._clicked = false;
        this._wheel = 0;
    }

    _canDraw(monitor) {
        return monitor >= 0 && !Main.sessionMode.isLocked &&
            (Main.overview.visible || this._settings.get_boolean('fullscreen') || !global.display.get_monitor_in_fullscreen(monitor)) &&
            this._tracker.get_sprite() !== null && (this._hidden || this._tracker.get_pointer_visible());
    }

    _currentShape() {
        const sprite = this._tracker.get_sprite();
        if (!sprite) return null;
        // The sprite stays available while the visibility inhibitor is held.
        // Check its alpha even in fixed-arrow mode; a transparent client cursor
        // must not turn into a fake pointer merely because Glide is enabled.
        const cursor = this._cursorMatcher?.lookup(sprite, this._tracker.get_hot());
        if (cursor?.visible !== true) return null;
        if (!this._settings.get_boolean('shapes')) return 0;
        if (cursor.shape !== null) return cursor.shape;
        const [x, y] = global.get_pointer();
        const hint = shapeFor(global.stage.get_actor_at_pos(Clutter.PickMode.REACTIVE, x, y));
        // Most arbitrary app sprites lack an exact theme match (e.g. browser
        // scaling or custom cursor art). Preserve Glide's ordinary arrow
        // coverage unless the user explicitly prefers the native shape.
        if (hint !== null) return hint;
        return this._settings.get_boolean('native-unsupported') ? null : 0;
    }

    _tick() {
        const now = monotonic();
        this._checkPointer();
        if (this._busy) {
            // Count dispatched ticks only. Shell stalls also block async reads.
            this._responseWait += tickMs;
            if (this._responseWait > 350)
                throw new Error('Glide renderer stopped responding');
            return;
        }
        const [x, y, mods] = global.get_pointer();
        if (x !== this._x || y !== this._y) {
            this._lastMove = now;
            this._x = x;
            this._y = y;
        }
        const monitor = global.display.get_current_monitor();
        const s = this._settings;
        if (!this._canDraw(monitor)) {
            this._restore();
            return;
        }
        const shape = this._currentShape();
        if (shape === null) {
            this._restore();
            return;
        }
        const held = mods & buttons;
        const clicked = this._clicked || (held & ~this._lastButtons);
        this._lastButtons = held;
        let flags = this._flags | (held ? 1 : 0) | (clicked ? 2 : 0);
        if (s.get_boolean('caps') && (mods & Clutter.ModifierType.LOCK_MASK))
            flags |= 256;
        if (!this._actor.visible)
            flags |= 512;
        if (s.get_boolean('mic') && getMixerControl().get_default_source()?.is_muted)
            flags |= 1024;
        if (now < this._copied)
            flags |= 2048;
        if (now < this._typed)
            flags |= 4096;
        let language = 0;
        if (s.get_boolean('language')) {
            const name = getInputSourceManager().currentSource?.shortName ?? '';
            for (const [i, letter] of [...name.toUpperCase().replace(/[^A-Z]/g, '').slice(0, 4)].entries())
                language |= letter.charCodeAt(0) << (8 * i);
        }
        const seconds = Math.max(0, Math.ceil((this._end - now) / 1000));
        const rect = global.display.get_monitor_geometry(monitor);
        const key = [x, y, rect.x + rect.width, rect.y + rect.height, shape,
            ...this._look, flags, this._wheel, seconds, this._duration, language].join(' ');
        if (this._idle && key === this._lastKey && !clicked && !this._wheel &&
            (!(flags & 128) || now - this._lastMove > 62500 || now - this._sent < 80))
            return;
        this._lastKey = key;
        this._wheel = 0;
        this._clicked = false;
        this._busy = true;
        this._sent = now;
        this._responseWait = 0;
        this._frame((now - this._startTime) % 2000000000 + ' ' + key + '\n', this._cancel, shape);
    }

    async _frame(line, cancel, shape) {
        try {
            const input = this._in;
            const bytes = new TextEncoder().encode(line);
            await new Promise((resolve, reject) => {
                this._out.write_all_async(bytes, GLib.PRIORITY_DEFAULT, cancel, (stream, result) => {
                    try {
                        resolve(stream.write_all_finish(result));
                    } catch (e) {
                        reject(e);
                    }
                });
            });
            const header = await receive(input, 20, cancel);
            const data = new DataView(header.get_data().buffer);
            const [x, y, w, h, idle] = [0, 4, 8, 12, 16].map(i => data.getInt32(i, true));
            if (w < 1 || h < 1 || w > 768 || h > 768)
                throw new Error('Invalid cursor dimensions');
            const rgba = await receive(input, w * h * 4, cancel);
            if (cancel.is_cancelled())
                return;
            // Overview or fullscreen may have opened while Rust rendered this tile.
            if (!this._canDraw(global.display.get_current_monitor()) || this._currentShape() !== shape) {
                this._busy = false;
                this._restore();
                return;
            }
            const content = new St.ImageContent({preferredWidth: w, preferredHeight: h});
            const args = [rgba, Cogl.PixelFormat.RGBA_8888_PRE, w, h, w * 4];
            if (content.set_bytes.length === 6)
                args.unshift(this._context);
            content.set_bytes(...args);
            this._actor.set_content(content);
            this._actor.set_size(w, h);
            this._actor.set_position(x, y);
            this._hideNative();
            this._actor.show();
            this._idle = idle !== 0;
            this._busy = false;
        } catch (e) {
            if (!cancel.is_cancelled())
                this._fail(e);
        }
    }

    _fail(error) {
        this._stop();
        console.warn("Glide:", error.message);
        this._settings.set_boolean('active', false);
        Main.notify('Glide paused', 'The native cursor is back. Check the renderer and enable Glide again.');
    }

    _stop() {
        this._restore();
        if (this._timer)
            GLib.Source.remove(this._timer);
        if (this._event)
            global.stage.disconnect(this._event);
        if (this._owner)
            this._selection.disconnect(this._owner);
        if (this._visibility)
            this._tracker.disconnect(this._visibility);
        if (this._cursorChanged)
            this._tracker.disconnect(this._cursorChanged);
        if (this._cursorPrefs)
            this._tracker.disconnect(this._cursorPrefs);
        if (this._cursorThemeChanged)
            this._cursorSettings.disconnect(this._cursorThemeChanged);
        if (this._cursorSizeChanged)
            this._cursorSettings.disconnect(this._cursorSizeChanged);
        this._cursorThemeChanged = this._cursorSizeChanged = 0;
        this._cursorSettings = null;
        this._cursorMatcher?.destroy();
        this._cursorMatcher = null;
        this._visibility = this._cursorChanged = this._cursorPrefs = 0;
        this._selection = null;
        this._busy = false;
        this._timer = this._event = this._owner = 0;
        this._cancel?.cancel();
        this._worker?.force_exit();
        this._worker = this._cancel = this._in = this._out = null;
    }

    disable() {
        this._cancelFocus();
        this._settings.disconnect(this._changed);
        this._clearShortcuts();
        this._stop();
        this._actor.destroy();
        this._panel.destroy();
        this._actor = this._panel = this._settings = this._tracker = this._seat = this._context = null;
        this._focus = this._toggle = this._shake = this._choices = null;
    }
}
