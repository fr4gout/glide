#!/usr/bin/env python3
"""GTK 4 input fixture for isolated Wayland/Xvfb mouse regression tests.

Only run this in a private compositor/X server. The upper area records the
application's actual input delivery, including double/middle click, motion
while held, and both discrete and smooth scroll. The two lower panels test
an actual GTK drag-and-drop transfer independently of a held-pointer drag.
No external clipboard contents or key values are accessed.
"""
from pathlib import Path
import os
import sys

import gi
gi.require_version('Gtk', '4.0')
gi.require_version('Gdk', '4.0')
from gi.repository import Gdk, GLib, GObject, Gtk

TOKEN = 'glide-mouse-qa'


def record(*parts):
    print(*parts, flush=True)


def activate(app):
    window = Gtk.ApplicationWindow(application=app, title='Glide mouse QA')
    root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
    window.set_child(root)

    surface = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, homogeneous=True,
                      vexpand=True, hexpand=True, focusable=True)
    root.append(surface)
    # Four equally sized hit regions exercise client-controlled cursor names.
    for name in ('pointer', 'text', 'ew-resize', 'none'):
        region = Gtk.DrawingArea(vexpand=True, hexpand=True)
        region.set_cursor_from_name(name)
        surface.append(region)
    if os.getenv('GLIDE_QA_CUSTOM_CURSOR') == '1':
        # A custom application cursor that deliberately has no Xcursor theme
        # equivalent. Test default Glide arrow fallback and optional native mode.
        width, height = 19, 23
        pixels = bytearray(width * height * 4)
        for y in range(height):
            for x in range(width):
                if abs(x - 9) + abs(y - 11) <= 8:
                    pos = (y * width + x) * 4
                    pixels[pos:pos + 4] = bytes((17, 203, 151, 255))
        texture = Gdk.MemoryTexture.new(width, height, Gdk.MemoryFormat.R8G8B8A8,
                                        GLib.Bytes.new(bytes(pixels)), width * 4)
        region = Gtk.DrawingArea(vexpand=True, hexpand=True)
        region.set_cursor(Gdk.Cursor.new_from_texture(texture, 4, 7, None))
        surface.append(region)
        # Non-null, fully transparent custom sprite: not merely cursor:none.
        texture = Gdk.MemoryTexture.new(width, height, Gdk.MemoryFormat.R8G8B8A8,
                                        GLib.Bytes.new(bytes(width * height * 4)), width * 4)
        region = Gtk.DrawingArea(vexpand=True, hexpand=True)
        region.set_cursor(Gdk.Cursor.new_from_texture(texture, 4, 7, None))
        surface.append(region)

    click = Gtk.GestureClick.new()
    click.set_button(0)  # All mouse buttons, not only primary.
    click.connect('pressed', lambda controller, n, *_:
                  record('press', controller.get_current_button(), n))
    click.connect('released', lambda controller, n, *_:
                  record('release', controller.get_current_button(), n))
    surface.add_controller(click)

    drag = Gtk.GestureDrag.new()
    drag.set_button(1)
    drag.connect('drag-begin', lambda *_: record('drag-begin'))
    drag.connect('drag-end', lambda _, dx, dy: record('drag-end', round(dx, 2), round(dy, 2)))
    surface.add_controller(drag)
    click.group(drag)

    # Deliberately omit DISCRETE to preserve smooth touchpad deltas.
    scroll = Gtk.EventControllerScroll.new(Gtk.EventControllerScrollFlags.BOTH_AXES)
    scroll.connect('scroll', lambda _, dx, dy: (record('scroll', round(dx, 4), round(dy, 4)), True)[1])
    surface.add_controller(scroll)

    dnd = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, homogeneous=True, vexpand=False)
    dnd.set_size_request(-1, 120)
    root.append(dnd)
    source = Gtk.Label(label='Drag from here', hexpand=True)
    target = Gtk.Label(label='Drop here', hexpand=True)
    dnd.append(source)
    dnd.append(target)

    drag_source = Gtk.DragSource.new()
    drag_source.set_actions(Gdk.DragAction.COPY)
    drag_source.connect('prepare', lambda *_: Gdk.ContentProvider.new_for_value(TOKEN))
    drag_source.connect('drag-begin', lambda *_: record('dnd-begin'))
    source.add_controller(drag_source)

    drop = Gtk.DropTarget.new(GObject.TYPE_STRING, Gdk.DragAction.COPY)

    def received(_target, value, *_coords):
        if value != TOKEN:
            return False
        record('drop')
        return True

    drop.connect('drop', received)
    target.add_controller(drop)

    window.set_default_size(780, 580)
    window.maximize()
    window.present()

    def ready():
        Path.home().joinpath('ready').write_text('ready')
        return GLib.SOURCE_REMOVE

    GLib.timeout_add(500, ready)


app = Gtk.Application(application_id='local.glide.MouseQA')
app.connect('activate', activate)
sys.exit(app.run(None))
