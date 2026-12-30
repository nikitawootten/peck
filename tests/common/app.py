#!/usr/bin/env -S python3 -u

import json

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import Gtk

window = Gtk.Window(title="Peck test")
window.set_default_size(600, 600)
scroll = Gtk.ScrolledWindow()
window.add(scroll)
column = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
scroll.add(column)

for name in ("Apple", "Berry", "Cherry"):
    button = Gtk.Button(label=name)
    button.set_size_request(200, 100)
    button.connect("button-press-event", lambda b, e: print(b.get_label(), e.button))
    button.connect("enter-notify-event", lambda b, e: print("enter", b.get_label()))
    column.add(button)

column.set_size_request(-1, 3000)
adjustment = scroll.get_vadjustment()
adjustment.connect("value-changed", lambda adj: print("scrolled") if adj.get_value() > 0 else None)


def report_bounds(window, allocation):
    bounds = {"window_size": [allocation.width, allocation.height]}
    for button in column.get_children():
        x, y = button.translate_coordinates(window, 0, 0)
        rect = button.get_allocation()
        bounds[button.get_label()] = [x, y, rect.width, rect.height]
    print("bounds", json.dumps(bounds))


window.connect("size-allocate", report_bounds)
window.show_all()
Gtk.main()
