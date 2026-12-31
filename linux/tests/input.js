// Loaded only in the temporary copy of the extension in the headless test.
import Clutter from 'gi://Clutter';
import Shell from 'gi://Shell';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

export function inputTest(glide) {
    if (GLib.getenv('GLIDE_TEST') !== 'headless' || !global.backend.is_headless())
        throw new Error('The input test requires a private headless compositor');
    const seat = global.stage.context.get_backend().get_default_seat();
    const mouse = seat.create_virtual_device(Clutter.InputDeviceType.POINTER_DEVICE);
    const tracker = global.backend.get_cursor_tracker();
    let overlaps = 0;
    const visibility = tracker.connect('visibility-changed', () => {
        if (tracker.get_pointer_visible() && glide._actor.visible)
            overlaps++;
    });
    Main.overview.hide();
    const home = GLib.get_home_dir();
    let step = 0;
    let shakeStep = 0;
    let normal = 0;
    let enlarged = 0;
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
        if (!GLib.file_test(home + '/ready', GLib.FileTest.EXISTS))
            return GLib.SOURCE_CONTINUE;
        const cycle = Math.floor(step / 23);
        const part = step % 23;
        const time = GLib.get_monotonic_time();
        // Shake over a real Wayland window with the menu switch off and on.
        if (step === 45 && shakeStep < 40) {
            if (shakeStep === 0)
                glide._shake.setToggleState(false);
            if (shakeStep === 15)
                glide._shake.setToggleState(true);
            const i = shakeStep % 15;
            if (shakeStep < 30 && i < 8) {
                mouse.notify_absolute_motion(time, 330, 345);
                if (i < 7) {
                    GLib.timeout_add(GLib.PRIORITY_DEFAULT, 46, () => {
                        mouse.notify_absolute_motion(GLib.get_monotonic_time(), 560, 345);
                        return GLib.SOURCE_REMOVE;
                    });
                }
            }
            if (shakeStep === 11)
                normal = glide._actor.height;
            if (shakeStep === 26) {
                enlarged = glide._actor.height;
                glide._shake.setToggleState(false);
            }
            if (shakeStep === 39) {
                const passed = normal > 0 && enlarged > normal * 1.6 && glide._actor.height < normal * 1.2 &&
                    !glide._settings.get_boolean('shake');
                console.log('GLIDE shake', passed, normal, enlarged, glide._actor.height);
                glide._settings.set_boolean('shake', true);
            }
            shakeStep++;
            return GLib.SOURCE_CONTINUE;
        }
        if (part === 0) {
            if (cycle === 0) glide._settings.set_boolean('active', false);
            if (cycle === 1) glide._settings.set_boolean('active', true);
            if (cycle === 2) glide._worker.force_exit();
        }
        if (part >= 2 && part <= 9)
            mouse.notify_absolute_motion(time, 300 + 25 * part, 345);
        if (part === 7 || part === 12) {
            const shot = new Shell.Screenshot();
            const file = Gio.File.new_for_path(home + '/probe-' + cycle + '-' + part + '.png');
            const out = file.create(Gio.FileCreateFlags.NONE, null);
            shot.screenshot(true, out, (obj, res) => {
                obj.screenshot_finish(res);
                out.close(null);
            });
        }
        if (part === 12) {
            console.log('GLIDE probe', cycle, 'native', tracker.get_pointer_visible(), 'overlay', glide._actor.visible,
                'keep-focus', seat.is_unfocus_inhibited(), 'sprite', tracker.get_sprite()?.get_width(), 'overlap', overlaps);
        }
        if ([14, 15, 16, 17].includes(part))
            mouse.notify_button(time, part < 16 ? 1 : 3, part % 2 === 0 ? Clutter.ButtonState.PRESSED : Clutter.ButtonState.RELEASED);
        if (part === 18)
            mouse.notify_discrete_scroll(time, Clutter.ScrollDirection.DOWN, Clutter.ScrollSource.WHEEL);
        if (++step === 69) {
            tracker.disconnect(visibility);
            GLib.file_set_contents(home + '/done', 'done');
            return GLib.SOURCE_REMOVE;
        }
        return GLib.SOURCE_CONTINUE;
    });
}
