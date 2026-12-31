// Used only by cursors.sh in its private headless compositor. Assert client
// cursor changes, visibility/focus invariants and renderer input parameters.
import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const sleep = ms => new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
    resolve(); return GLib.SOURCE_REMOVE;
}));
const now = () => GLib.get_monotonic_time();
async function until(test, what, timeout = 5000) {
    const end = now() + timeout * 1000;
    while (now() < end) {
        if (test()) return;
        await sleep(30);
    }
    throw new Error(what);
}

export function cursorTest(glide) {
    if (GLib.getenv('GLIDE_TEST') !== 'headless' || !global.backend.is_headless())
        throw new Error('Cursor test requires an isolated headless compositor');
    const seat = global.stage.context.get_backend().get_default_seat();
    const mouse = seat.create_virtual_device(Clutter.InputDeviceType.POINTER_DEVICE);
    const tracker = global.backend.get_cursor_tracker();
    const home = GLib.get_home_dir();
    const move = (x, y) => mouse.notify_absolute_motion(now(), x, y);
    const button = (b, pressed) => mouse.notify_button(now(), b, pressed ? Clutter.ButtonState.PRESSED : Clutter.ButtonState.RELEASED);
    const counters = {click: 0, held: 0, scroll: 0};
    const original = glide._frame;
    glide._frame = function(line, ...args) {
        const frame = line.trim().split(' ').map(Number);
        if (frame[10] & 2) counters.click++;
        if (frame[10] & 1) counters.held++;
        if (frame[11] !== 0) counters.scroll++;
        return original.call(this, line, ...args);
    };
    const custom = GLib.getenv('GLIDE_QA_CUSTOM_CURSOR') === '1';
    const [pointerX, textX, resizeX, noneX, customX, transparentX] = custom ? [85, 256, 426, 597, 768, 939] : [128, 384, 640, 896, 0, 0];
    let overlap = 0;
    const visibility = tracker.connect('visibility-changed', () => {
        if (tracker.get_pointer_visible() && glide._actor.visible) overlap++;
    });
    const animated = async (label, x, y, shape) => {
        move(x, y);
        await until(() => glide._currentShape() === shape && glide._actor.visible &&
            !tracker.get_pointer_visible() && seat.is_unfocus_inhibited(),
        `Did not animate ${label}; shape=${glide._currentShape()}, overlay=${glide._actor.visible}`);
        console.log('GLIDE_CURSOR_QA PASS', label, shape);
    };
    const native = async (label, x, y, visible) => {
        move(x, y);
        await until(() => glide._currentShape() === null && !glide._actor.visible && !glide._hidden,
            `Did not restore native cursor for ${label}`);
        if (visible) await until(() => tracker.get_pointer_visible(), `${label} cursor not visible`);
        console.log('GLIDE_CURSOR_QA PASS', label);
    };
    async function run() {
        Main.overview.hide();
        await until(() => GLib.file_test(home + '/ready', GLib.FileTest.EXISTS), 'GTK fixture never started');
        glide._settings.set_boolean('active', true);
        await animated('pointer', pointerX, 250, 1);
        await animated('text', textX, 250, 2);
        await animated('resize', resizeX, 250, 5);
        await native('none', noneX, 250, false);
        if (custom) {
            if (glide._settings.get_boolean('native-unsupported')) throw new Error('Native fallback must be opt-in');
            await animated('custom-arrow-fallback', customX, 250, 0);
            glide._settings.set_boolean('native-unsupported', true);
            await native('custom-opt-in-native', customX, 250, true);
            glide._settings.set_boolean('native-unsupported', false);
            await animated('custom-arrow-again', customX, 250, 0);
            await native('transparent', transparentX, 250, false);
            glide._settings.set_boolean('shapes', false);
            await native('transparent-fixed-arrow', transparentX, 250, false);
            glide._settings.set_boolean('shapes', true);
        }
        await animated('pointer-again', pointerX, 250, 1);
        await animated('default', 220, 700, 0);
        await animated('pointer-input', pointerX, 250, 1);
        // Middle and double click; drag; discrete and smooth scroll all on a
        // client surface while Glide (not the native cursor) is visible.
        const click = async b => { button(b, true); await sleep(60); button(b, false); await sleep(80); };
        await click(2);
        await sleep(450);
        await click(1); await click(1);
        await sleep(450);
        button(1, true); await sleep(50);
        for (let i = 1; i <= 8; i++) { move(pointerX + i * 8, 250 + i * 8); await sleep(30); }
        button(1, false); await sleep(200);
        const beforeWheel = counters.scroll;
        mouse.notify_discrete_scroll(now(), Clutter.ScrollDirection.DOWN, Clutter.ScrollSource.WHEEL); await sleep(120);
        mouse.notify_scroll_continuous(now(), 0, 0.7, Clutter.ScrollSource.FINGER, Clutter.ScrollFinishFlags.NONE); await sleep(100);
        mouse.notify_scroll_continuous(now(), 0, 0, Clutter.ScrollSource.FINGER, Clutter.ScrollFinishFlags.VERTICAL); await sleep(150);
        if (counters.click < 4 || counters.held === 0)
            throw new Error(`Missing renderer click/drag events: ${JSON.stringify(counters)}`);
        console.log('GLIDE_CURSOR_QA PASS visual click/drag', JSON.stringify(counters));
        // Client scroll delivery is asserted in the GTK log. Mutter can route
        // client scroll before Shell events; the visual effect is only available
        // when Shell sees the scroll, not guaranteed over Wayland client surfaces.
        if (counters.scroll === beforeWheel)
            console.log('GLIDE_CURSOR_QA LIMIT client scroll visual effect not observed');
        else
            console.log('GLIDE_CURSOR_QA observed visual scroll', counters.scroll - beforeWheel);
        await animated('default-drag', 220, 700, 0);
        button(1, true); await sleep(100);
        for (let x = 260; x <= 820; x += 40) { move(x, 700); await sleep(60); }
        button(1, false); await sleep(300);
        const window = global.get_window_actors().map(a => a.meta_window).find(w => w.get_title() === 'Glide mouse QA');
        if (!window) throw new Error('Missing private GTK test window');
        window.make_fullscreen();
        await until(() => global.display.get_monitor_in_fullscreen(global.display.get_current_monitor()) && !glide._actor.visible && !glide._hidden,
            'Glide did not restore the native cursor for fullscreen');
        console.log('GLIDE_CURSOR_QA PASS fullscreen native');
        window.unmake_fullscreen();
        await animated('post-fullscreen', pointerX, 250, 1);
        Main.overview.show();
        await sleep(700);
        move(512, 350);
        await until(() => Main.overview.visible && glide._actor.visible && !tracker.get_pointer_visible() && seat.is_unfocus_inhibited(),
            'Glide unavailable in GNOME overview');
        console.log('GLIDE_CURSOR_QA PASS overview animated');
        // Clicking the only window preview should exit the overview, verifying
        // the overlay does not intercept Shell clicks or block overview focus.
        await click(1);
        await until(() => !Main.overview.visible, 'Overview preview click did not reach Shell');
        console.log('GLIDE_CURSOR_QA PASS overview click');
        await animated('after-overview', pointerX, 250, 1);
        tracker.disconnect(visibility);
        if (overlap) throw new Error(`Native and Glide overlapped ${overlap} times`);
        console.log('GLIDE_CURSOR_QA PASS no double cursor');
        console.log('GLIDE_CURSOR_QA COMPLETE');
        GLib.file_set_contents(home + '/done', 'pass');
    }
    run().catch(e => {
        console.warn('GLIDE_CURSOR_QA FAIL', e.message);
        GLib.file_set_contents(home + '/done', 'fail');
    });
}
