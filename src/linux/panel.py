"""GTK settings for the adjacent Glide binary. Only the panel needs PyGObject."""

import subprocess
import sys
from pathlib import Path

try:
    import gi
    gi.require_version("Gtk", "3.0")
    gi.require_version("Gdk", "3.0")
    from gi.repository import Gdk, GLib, Gtk
except (ImportError, ValueError):
    sys.exit("GlidePanel needs PyGObject and GTK 3 (python3-gi and gir1.2-gtk-3.0 on Mint).")

executable, installed = map(Path, sys.argv[1:3])
glide = executable.with_name("Glide")
Gdk.set_program_class("GlidePanel")
GLib.set_prgname("GlidePanel")
GLib.set_application_name("Glide")


def command(*args):
    result = subprocess.run([glide, *args], text=True, capture_output=True)
    if result.returncode:
        raise RuntimeError(result.stderr.strip())
    return result.stdout.strip()


class Panel(Gtk.Window):
    def __init__(self):
        super().__init__(title="Glide")
        self.set_default_size(400, -1)
        self.set_resizable(False)
        self.connect("destroy", Gtk.main_quit)
        self.values = {}
        for line in command("--settings").splitlines():
            key, value, low, high = line.split()
            self.values[key] = (int(value), int(low), int(high))
        self.state = command("--status")
        self.child = None
        self.automatic = command("--auto-render")
        self.full_effects = []

        header = Gtk.HeaderBar(title="Glide", show_close_button=True)
        self.start = Gtk.Button()
        self.start.connect("clicked", self.toggle)
        header.pack_start(self.start)
        icon = installed.with_name("icon.png")
        if executable == installed and icon.is_file():
            self.set_icon_from_file(str(icon))
        if executable != installed:
            label = "Update" if installed.is_file() else "Install"
            install = Gtk.Button(label=label, tooltip_text="Install Glide in your applications menu")
            install.connect("clicked", self.install)
            header.pack_end(install)
        self.set_titlebar(header)

        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=18, margin=18)
        self.add(box)
        stack = Gtk.Stack(transition_type=Gtk.StackTransitionType.CROSSFADE)
        box.add(Gtk.StackSwitcher(stack=stack, halign=Gtk.Align.CENTER))
        box.add(stack)
        cursor = self.page(stack, "Cursor")
        self.choice(cursor, "render", "Rendering", [f"Auto ({self.automatic})", "Full", "Lightweight"])
        self.choice(cursor, "material", "Material", ["Glass", "Metal", "Ink", "Clay"])
        self.choice(cursor, "feel", "Motion", ["Crisp", "Smooth", "Liquid"])
        self.number(cursor, "size", "Size (%)")
        self.number(cursor, "strength", "Glide strength (%)")
        self.check(cursor, "instant", "Follow the pointer without delay")
        self.check(cursor, "contrast", "High contrast")
        self.check(cursor, "dot", "Show the exact pointer position")
        effects = self.page(stack, "Effects")
        for key, label in [
            ("bend", "Refract the window behind glass"),
            ("stretch", "Stretch with motion"),
            ("clicks", "Click ripples"),
            ("tail", "Trail while dragging"),
            ("scroll", "Scroll bead"),
            ("shake", "Shake to find"),
            ("breathe", "Breathe at rest"),
        ]:
            self.check(effects, key, label)
        self.light_note = Gtk.Label(label="Lightweight mode uses the system pointer during drags.",
                                    wrap=True, max_width_chars=40, xalign=0, no_show_all=True)
        effects.add(self.light_note)
        self.render_mode(self.values["render"][0])
        timer = self.page(stack, "Focus")
        self.number(timer, "focus", "Duration (minutes)")
        self.focus = Gtk.Button(label="Start / stop focus timer")
        self.focus.connect("clicked", lambda _: self.run("--focus"))
        timer.add(self.focus)
        self.status = Gtk.Label(xalign=0, wrap=True, max_width_chars=42)
        box.add(Gtk.Separator())
        box.add(self.status)
        self.refresh()
        self.connect("focus-in-event", lambda *_: self.refresh())

    def install(self, button):
        try:
            result = subprocess.run([executable, "--install"], text=True, capture_output=True)
            if result.returncode:
                raise RuntimeError(result.stderr.strip())
        except (OSError, RuntimeError) as error:
            self.status.set_text(str(error))
            return
        button.set_label("Installed")
        button.set_sensitive(False)
        self.status.set_text("Glide is now in your applications menu.")

    def page(self, stack, title):
        page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        stack.add_titled(page, title, title)
        return page

    def row(self, page, label, control):
        row = Gtk.Box(spacing=24)
        row.pack_start(Gtk.Label(label=label, xalign=0), True, True, 0)
        row.add(control)
        page.add(row)

    def number(self, page, key, label):
        value, low, high = self.values[key]
        spin = Gtk.SpinButton.new_with_range(low, high, 1)
        spin.set_value(value)
        spin.connect("value-changed", lambda w: self.save(key, w.get_value_as_int()))
        self.row(page, label, spin)

    def check(self, page, key, label):
        check = Gtk.CheckButton(label=label, active=bool(self.values[key][0]))
        check.connect("toggled", lambda w: self.save(key, int(w.get_active())))
        page.add(check)
        if key in ("stretch", "tail", "bend", "breathe"):
            self.full_effects.append(check)
        if key == "contrast":
            self.contrast = check

    def choice(self, page, key, label, items):
        combo = Gtk.ComboBoxText()
        for item in items:
            combo.append_text(item)
        combo.set_active(self.values[key][0])
        combo.connect("changed", lambda w: self.save(key, w.get_active()))
        self.row(page, label, combo)

    def render_mode(self, value):
        light = value == 2 or (value == 0 and self.automatic == "Lightweight")
        self.light_note.set_visible(light)
        for check in self.full_effects:
            check.set_sensitive(not light)

    def save(self, key, value):
        if not self.run("--set", key, str(value)):
            return
        if key == "render":
            self.render_mode(value)
        if key == "material":
            self.contrast.set_active(False)

    def run(self, *args):
        try:
            command(*args)
            return True
        except RuntimeError as error:
            self.status.set_text(str(error))
            return False

    def toggle(self, _button):
        if self.state == "running":
            self.run("--quit")
        elif self.state == "paused":
            self.run("--set", "on", "1")
        else:
            if not self.run("--set", "on", "1"):
                return
            self.child = subprocess.Popen([glide], start_new_session=True,
                                          stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
        self.start.set_sensitive(False)
        GLib.timeout_add(250, self.refresh)

    def refresh(self):
        if self.child is not None:
            self.child.poll()
        try:
            self.state = command("--status")
        except (RuntimeError, OSError) as error:
            self.status.set_text(str(error))
            return False
        self.start.set_label({"running": "Stop", "stopped": "Start", "paused": "Resume"}[self.state])
        self.start.set_sensitive(True)
        self.focus.set_sensitive(self.state == "running")
        self.status.set_text({
            "running": "Running on X11. Closing settings keeps Glide running.",
            "stopped": "Stopped. Press Start to use Glide.",
            "paused": "Paused. Press Resume to use Glide.",
        }[self.state])
        return False


try:
    panel = Panel()
except (OSError, RuntimeError) as error:
    dialog = Gtk.MessageDialog(message_type=Gtk.MessageType.ERROR, buttons=Gtk.ButtonsType.CLOSE,
                               text="Could not open Glide")
    dialog.format_secondary_text(str(error))
    dialog.run()
    dialog.destroy()
    sys.exit(1)
panel.show_all()
Gtk.main()
