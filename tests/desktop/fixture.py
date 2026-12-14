"""A real form plus an event log the driver cannot fake by counting submissions."""
import json
import os
import sys
import time

assert os.environ["XDG_RUNTIME_DIR"] == "/run/sandbox"
assert os.environ["WAYLAND_DISPLAY"] == "wayland-1"
toolkit, name = sys.argv[1:3]
log = open(f"/tmp/{name}.jsonl", "w", buffering=1)
count = 0


def record(event, *args):
    print(json.dumps([event, *args, time.monotonic_ns()]), file=log)


def store(*_):
    global count
    count += 1
    text = entry.get_text() if toolkit == "gtk" else entry.text()
    record("store", count, text)
    if toolkit == "gtk":
        status.set_text(f"Stored {count}")
    else:
        status.setText(f"Stored {count}")


if toolkit == "gtk":
    import gi
    gi.require_version("Gtk", "3.0")
    gi.require_version("Gdk", "3.0")
    from gi.repository import Gdk, GLib, Gtk
    GLib.set_prgname("fixture-" + name)
    window = Gtk.Window(title=name)
    window.set_decorated(False)
    window.set_default_size(710, 440)
    layout = Gtk.Fixed()
    window.add(layout)
    entry = Gtk.Entry()
    entry.get_accessible().set_name("Message")
    entry.set_size_request(310, 42)
    layout.put(entry, 75, 65)
    button = Gtk.Button(label="Store")
    button.set_size_request(105, 40)
    layout.put(button, 75, 150)
    status = Gtk.Label(label="Ready")
    status.get_accessible().set_name("Status")
    layout.put(status, 75, 215)
    if name == "Vault":
        protected = Gtk.Entry()
        protected.set_visibility(False)
        protected.get_accessible().set_name("Private")
        protected.connect("changed", lambda e: record("sealed", e.get_text() == "test-only-🐢"))
        layout.put(protected, 440, 65)
    canvas = Gtk.DrawingArea()
    canvas.set_size_request(330, 120)
    canvas.add_events(Gdk.EventMask.BUTTON_PRESS_MASK | Gdk.EventMask.BUTTON_RELEASE_MASK
                      | Gdk.EventMask.SCROLL_MASK | Gdk.EventMask.POINTER_MOTION_MASK)
    for signal in ("button-press-event", "button-release-event", "scroll-event", "motion-notify-event"):
        canvas.connect(signal, lambda w, e, s=signal: record(s, int(e.x), int(e.y)), signal)
    layout.put(canvas, 75, 265)
    entry.connect("changed", lambda e: record("text", e.get_text()))
    button.connect("clicked", store)
    window.connect("destroy", Gtk.main_quit)
    (entry if name == "person" else button).grab_focus()
    window.show_all()
    if name == "Hints":
        tip = Gtk.Window(type=Gtk.WindowType.POPUP, title="Details")
        tip.set_transient_for(window)
        tip.add(Gtk.Button(label="Decoy"))
        tip.show_all()

        def rename(field):
            title = field.get_text()
            if title:
                window.get_accessible().set_name(title)
                GLib.timeout_add(75, window.set_title, title)

        entry.connect("changed", rename)
    Gtk.main()
else:
    from PyQt6.QtCore import Qt
    from PyQt6.QtWidgets import QApplication, QLabel, QLineEdit, QPushButton, QWidget

    app = QApplication(["fixture-" + name, "-platform", "wayland"])
    app.setDesktopFileName("fixture-" + name)
    window = QWidget(flags=Qt.WindowType.FramelessWindowHint)
    window.resize(710, 440)
    window.setWindowTitle(name)
    entry = QLineEdit(window)
    entry.setAccessibleName("Message")
    entry.setGeometry(75, 65, 310, 42)
    entry.textChanged.connect(lambda text: record("text", text))
    button = QPushButton("Store", window)
    button.setGeometry(75, 150, 105, 40)
    button.clicked.connect(store)
    status = QLabel("Ready", window)
    status.setGeometry(75, 215, 180, 34)
    button.setFocus()
    window.show()
    app.exec()
