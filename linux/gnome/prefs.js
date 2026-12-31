import Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import Gtk from 'gi://Gtk';
import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
import {materials, feels} from './options.js';

export default class GlidePreferences extends ExtensionPreferences {
    fillPreferencesWindow(window) {
        const settings = this.getSettings();
        window._settings = settings;
        const page = new Adw.PreferencesPage({title: 'Glide', icon_name: 'input-mouse-symbolic'});
        window.add(page);
        function group(title) {
            const section = new Adw.PreferencesGroup({title});
            page.add(section);
            return section;
        }
        function bind(section, key, row, property = 'active') {
            settings.bind(key, row, property, Gio.SettingsBindFlags.DEFAULT);
            section.add(row);
        }
        const look = group('Cursor');
        bind(look, 'active', new Adw.SwitchRow({title: 'Use Glide'}));
        for (const [key, title, items] of [['material', 'Material', materials], ['feel', 'Motion', feels]]) {
            const row = new Adw.ComboRow({title, model: Gtk.StringList.new(items)});
            bind(look, key, row, 'selected');
        }
        for (const [key, title, lower, upper] of [['size', 'Size (%)', 50, 300], ['strength', 'Glide strength (%)', 0, 200]]) {
            const adjustment = new Gtk.Adjustment({lower, upper, step_increment: 5, page_increment: 25});
            bind(look, key, new Adw.SpinRow({title, adjustment}), 'value');
        }
        const minutes = new Gtk.Adjustment({lower: 1, upper: 180, step_increment: 1, page_increment: 5});
        bind(look, 'focus', new Adw.SpinRow({title: 'Focus time (minutes)', adjustment: minutes}), 'value');
        const motion = group('Effects');
        bind(motion, 'shake', new Adw.SwitchRow({
            title: 'Shake to enlarge',
            subtitle: 'Quickly shake the mouse to make the pointer bigger for a moment.',
        }));
        for (const [key, title] of [
            ['stretch', 'Stretch with movement'], ['trail', 'Trail while dragging'],
            ['ripples', 'Click ripples'], ['scroll', 'Scroll bead (GNOME Shell only)'],
            ['dot', 'Dot at the real pointer'], ['breathe', 'Breathe at rest'],
        ])
            bind(motion, key, new Adw.SwitchRow({title}));
        const desktop = group('Desktop');
        bind(desktop, 'shortcuts', new Adw.SwitchRow({
            title: 'Enable Glide keyboard shortcuts',
            subtitle: 'Ctrl+Alt+G: toggle; Ctrl+Alt+Plus/Minus: size; Ctrl+Alt+F: focus. Off by default.',
        }));
        bind(desktop, 'native-unsupported', new Adw.SwitchRow({
            title: 'Keep unsupported native cursor shapes',
            subtitle: 'Off: use the Glide arrow for visible cursors whose shape cannot be identified.',
        }));
        for (const [key, title] of [
            ['shapes', 'Match common cursor shapes'], ['caps', 'Caps Lock badge'],
            ['copied', 'Show when the clipboard changes'], ['typing', 'Typing badge'],
            ['language', 'Keyboard layout badge'], ['mic', 'Show when the default microphone is muted'], ['fullscreen', 'Use Glide in fullscreen apps'],
        ])
            bind(desktop, key, new Adw.SwitchRow({title}));
    }
}
