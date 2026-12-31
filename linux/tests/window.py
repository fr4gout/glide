"""A real Wayland surface for the isolated GNOME input test."""
import gi
gi.require_version("Gtk", "4.0")
from gi.repository import GLib, Gtk

def record(_widget, event):
    print(event, flush=True)

def activate(app):
    window = Gtk.ApplicationWindow(application=app, title="Glide input test")
    button = Gtk.Button(label="Glide input test")
    button.connect("clicked", record, "click")
    button.set_cursor_from_name("pointer")
    click = Gtk.GestureClick.new()
    click.set_button(3)
    click.connect("pressed", lambda *_: record(None, "right"))
    button.add_controller(click)
    scroll = Gtk.EventControllerScroll.new(Gtk.EventControllerScrollFlags.VERTICAL)
    scroll.connect("scroll", lambda *_: record(None, "scroll"))
    button.add_controller(scroll)
    window.set_child(button)
    window.set_default_size(780, 580)
    window.maximize()
    window.present()
    def ready():
        GLib.file_set_contents(GLib.get_home_dir() + "/ready", b"ready")
        return False
    GLib.timeout_add(500, ready)

app = Gtk.Application(application_id="local.glide.InputTest")
app.connect("activate", activate)
app.run(None)
