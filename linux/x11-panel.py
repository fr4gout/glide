#!/usr/bin/env python3
"""Small X11 control panel. The Rust backend stops on EOF if this panel goes away."""
from pathlib import Path
import subprocess
import sys

import gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gio, GLib, Gtk

ROOT = Path(__file__).resolve().parent
EFFECTS = [('stretch', 'Stretch'), ('trail', 'Drag trail'), ('ripples', 'Click ripples'),
           ('shake', 'Shake to enlarge'), ('dot', 'Actual pointer dot'), ('breathe', 'Breathe at rest')]
SCROLL_EFFECT = 1 << 13


class Panel(Gtk.ApplicationWindow):
    def __init__(self, app):
        super().__init__(application=app, title='Glide', resizable=False)
        schema = Gio.SettingsSchemaSource.new_from_directory(str(ROOT / 'schemas'), None, False)
        self.settings = Gio.Settings.new_full(schema.lookup('org.gnome.shell.extensions.glide', False), None, None)
        self.worker = None
        self.closed = False
        grid = Gtk.Grid(column_spacing=28, row_spacing=12, margin=20)
        self.add(grid)

        def row(text, control):
            i = len(grid.get_children()) // 2
            grid.attach(Gtk.Label(label=text, xalign=0), 0, i, 1, 1)
            grid.attach(control, 1, i, 1, 1)
            return control

        def switch(label):
            return row(label, Gtk.Switch(halign=Gtk.Align.END))

        self.enabled = switch('Use Glide')
        for key, label, options in [('material', 'Material', ['Glass', 'Metal', 'Ink', 'Clay', 'High contrast']),
                                    ('feel', 'Motion', ['Crisp', 'Smooth', 'Liquid'])]:
            combo = row(label, Gtk.ComboBoxText())
            for name in options:
                combo.append_text(name)
            self.settings.bind(key, combo, 'active', Gio.SettingsBindFlags.DEFAULT)
        for key, label, minimum, maximum in [('size', 'Size (%)', 50, 300), ('strength', 'Glide strength (%)', 0, 200)]:
            control = row(label, Gtk.SpinButton.new_with_range(minimum, maximum, 5))
            self.settings.bind(key, control, 'value', Gio.SettingsBindFlags.DEFAULT)
        for key, label in EFFECTS:
            self.settings.bind(key, switch(label), 'active', Gio.SettingsBindFlags.DEFAULT)
        self.settings.bind('scroll', switch('Scroll bead'), 'active', Gio.SettingsBindFlags.DEFAULT)
        self.status = Gtk.Label(label='Minimize to keep Glide running. Close to stop.', wrap=True, max_width_chars=42)
        grid.attach(self.status, 0, len(grid.get_children()) // 2, 2, 1)
        self.settings.connect('changed', self.sync)
        self.enabled.connect('notify::active', self.sync)
        self.connect('destroy', self.stop)
        self.show_all()
        self.enabled.set_active(True)

    def stop(self, window=None):
        if window is self:
            self.closed = True
        if self.worker and not self.worker.stdin.closed:
            try:
                self.worker.stdin.close()
            except BrokenPipeError:
                pass

    def check(self, worker):
        if worker.poll() is None:
            return True
        if worker is self.worker:
            self.worker = None
            if self.closed:
                return False
            if worker.stdin.closed and self.enabled.get_active():
                self.sync()
                return False
            self.enabled.set_active(False)
            self.status.set_text(worker.stderr.read().strip() or 'Glide stopped.')
        return False

    def sync(self, *_):
        if self.closed:
            return
        if not self.enabled.get_active():
            self.stop()
            return
        # EOF requests shutdown. Only check() can confirm selection release.
        if self.worker and self.worker.stdin.closed:
            self.status.set_text('Restarting Glide…')
            return
        if not self.worker:
            self.worker = subprocess.Popen([str(ROOT / 'Glide'), '--x11', '--panel'],
                                           stdin=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            GLib.timeout_add(300, self.check, self.worker)
            self.status.set_text('Minimize to keep Glide running. Close to stop.')
        flags = sum(4 << i for i, (key, _) in enumerate(EFFECTS) if self.settings.get_boolean(key))
        if self.settings.get_boolean('scroll'):
            flags |= SCROLL_EFFECT
        values = [self.settings.get_int(k) for k in ['material', 'feel', 'size', 'strength']]
        try:
            print(*values, flags, file=self.worker.stdin, flush=True)
        except BrokenPipeError:
            self.check(self.worker)


def activate(app):
    window = app.get_active_window() or Panel(app)
    window.present()


app = Gtk.Application(application_id='local.glide.X11')
app.connect('activate', activate)
sys.exit(app.run(None))
