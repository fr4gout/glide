// Actual compositor key dispatch in a private GNOME 50 headless session.
import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
const sleep = ms => new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => { resolve(); return GLib.SOURCE_REMOVE; }));
const now = () => GLib.get_monotonic_time();
async function until(test, label, ms = 3000) {
    const end = now() + ms * 1000;
    while (now() < end) { if (test()) return; await sleep(30); }
    throw new Error(label);
}
export function shortcutTest(glide) {
    if (GLib.getenv('GLIDE_TEST') !== 'headless' || !global.backend.is_headless()) throw new Error('Private compositor required');
    const home = GLib.get_home_dir();
    const keyboard = global.stage.context.get_backend().get_default_seat().create_virtual_device(Clutter.InputDeviceType.KEYBOARD_DEVICE);
    // VirtualInputDevice uses Linux evdev hardware codes; actual Mutter global
    // shortcuts are dispatched on keycodes, not injected text keyvals.
    const code = new Map([[Clutter.KEY_Control_L, 29], [Clutter.KEY_Alt_L, 56], [Clutter.KEY_g, 34],
        [Clutter.KEY_f, 33], [Clutter.KEY_equal, 13], [Clutter.KEY_minus, 12]]);
    const press = key => keyboard.notify_key(now(), code.get(key), Clutter.KeyState.PRESSED);
    const release = key => keyboard.notify_key(now(), code.get(key), Clutter.KeyState.RELEASED);
    const chord = async key => {
        press(Clutter.KEY_Control_L); await sleep(40); press(Clutter.KEY_Alt_L); await sleep(40); press(key);
        await sleep(70);
        release(key); await sleep(30); release(Clutter.KEY_Alt_L); await sleep(30); release(Clutter.KEY_Control_L); await sleep(100);
    };
    async function run() {
        Main.overview.hide();
        await until(() => GLib.file_test(home + '/ready', GLib.FileTest.EXISTS), 'Missing GTK test window', 8000);
        const s = glide._settings;
        const initial = s.get_boolean('active'), initialSize = s.get_int('size');
        if (s.get_boolean('shortcuts') || glide._registeredShortcuts.length) throw new Error('Shortcuts not opt-in');
        await chord(Clutter.KEY_g);
        if (s.get_boolean('active') !== initial) throw new Error('Disabled shortcuts consumed key');
        console.log('GLIDE_SHORTCUT_QA PASS default off');
        s.set_boolean('shortcuts', true);
        await until(() => glide._registeredShortcuts.length === 4, `Could not register all bindings: ${glide._registeredShortcuts}`);
        console.log('GLIDE_SHORTCUT_QA registered', glide._registeredShortcuts, 'action mode', Main.actionMode);
        await chord(Clutter.KEY_g);
        await until(() => s.get_boolean('active') !== initial, 'Ctrl+Alt+G failed');
        await chord(Clutter.KEY_g);
        await until(() => s.get_boolean('active') === initial, 'Ctrl+Alt+G re-enable failed');
        console.log('GLIDE_SHORTCUT_QA PASS toggle both ways');
        await chord(Clutter.KEY_equal);
        await until(() => s.get_int('size') === Math.min(initialSize + 25, 300), 'Ctrl+Alt+Plus/Equal failed');
        await chord(Clutter.KEY_minus);
        await until(() => s.get_int('size') === initialSize, 'Ctrl+Alt+Minus failed');
        s.set_int('size', 300); await chord(Clutter.KEY_equal);
        if (s.get_int('size') !== 300) throw new Error('Size upper bound failed');
        s.set_int('size', 50); await chord(Clutter.KEY_minus);
        if (s.get_int('size') !== 50) throw new Error('Size lower bound failed');
        s.set_int('size', initialSize);
        console.log('GLIDE_SHORTCUT_QA PASS size and bounds');
        await chord(Clutter.KEY_f);
        await until(() => glide._end > 0, 'Ctrl+Alt+F focus start failed');
        await chord(Clutter.KEY_f);
        await until(() => glide._end === 0, 'Ctrl+Alt+F focus stop failed');
        console.log('GLIDE_SHORTCUT_QA PASS focus start/stop');
        s.set_boolean('shortcuts', false);
        await until(() => glide._registeredShortcuts.length === 0, 'Bindings remained registered');
        await chord(Clutter.KEY_g); await chord(Clutter.KEY_f);
        if (s.get_boolean('active') !== initial || glide._end !== 0) throw new Error('Disabled bindings still dispatched');
        console.log('GLIDE_SHORTCUT_QA PASS unregister');
        GLib.file_set_contents(home + '/done', 'pass');
    }
    run().catch(e => {console.warn('GLIDE_SHORTCUT_QA FAIL', e.message); GLib.file_set_contents(home + '/done', 'fail');});
}
