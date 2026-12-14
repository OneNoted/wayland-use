"""Two small Wayland apps for the disposable duet demo. No Wayland Use imports."""
import json
import math
import os
import sys
import time

import cairo
import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GLib, Gtk

if os.environ.get("XDG_RUNTIME_DIR") != "/run/sandbox":
    sys.exit("Run the duet in tests/desktop/isolated")

kind, name = sys.argv[1:3]
log = open(f"/tmp/{name}.jsonl", "w", buffering=1)
WIDTH, HEIGHT = 1200, 660
tau = math.tau
ink = 0x182942
mint = 0x9FEFD7
cream = 0xFAF8EF
violet = 0x665DE5
coral = 0xFF704A
peach = 0xFFBE83
palette = [0xFFA478, 0xFF876E, 0xF779A3, 0xCD9DFA, 0x94AAFF, 0x60D6D6]
settings = [0.23, 0.62, 0.38]
active = 0
selected = set()
playing = 0
slider = None


def color(c, code, alpha=1):
    c.set_source_rgba((code >> 16) / 255, ((code >> 8) & 255) / 255, (code & 255) / 255, alpha)


def box(c, x, y, w, h, r, code, alpha=1):
    c.new_path()
    r = min(w / 2, h / 2, r)
    for i, (cx, cy) in enumerate([(x+w-r, y+r), (x+w-r, y+h-r), (x+r, y+h-r), (x+r, y+r)]):
        c.arc(cx, cy, r, (i-1)*tau/4, i*tau/4)
    c.close_path()
    color(c, code, alpha)
    c.fill()


def dot(c, x, y, r, code, alpha=1):
    c.new_path()
    c.arc(x, y, r, 0, tau)
    color(c, code, alpha)
    c.fill()


def label(c, x, y, value, size, code, mono=False):
    c.select_font_face("Adwaita Mono" if mono else "Adwaita Sans", cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
    c.set_font_size(size)
    color(c, code)
    c.move_to(x, y)
    c.show_text(value)


def waves(c):
    color(c, 0xF0F6F1)
    c.paint()
    for i, h in enumerate([8, 20, 32, 24, 12]):
        box(c, 55 + i * 10, 64 - h, 7, h * 2, 4, ink)
    label(c, 126, 84, "Tide", 56, ink)
    label(c, 860, 75, "Waveform", 29, ink)
    for i, hue in enumerate((0x128872, violet, coral)):
        if i == active:
            dot(c, 1040 + i * 46, 65, 21, ink)
            dot(c, 1040 + i * 46, 65, 18, cream)
        dot(c, 1040 + i * 46, 65, 14, hue)

    box(c, 48, 122, 1104, 346, 26, 0x122F42)
    for x in range(84, 1140, 36):
        for y in range(151, 465, 36):
            dot(c, x, y, 1.5, 0x76A1AB, .42)
    c.save()
    c.rectangle(65, 132, 1070, 326)
    c.clip()
    a, b, d = settings
    tones = [(0x73F4C8, 0x169BCE), (0xE2B9FF, 0x8272FC), (0xFFD485, 0xFF585C)][active]
    for j in range(24):
        t = j / 23
        gradient = cairo.LinearGradient(70, 0, 1130, 0)
        for loc, hue in [(0, tones[1]), (.42 + t * .16, tones[0]), (1, tones[1])]:
            gradient.add_color_stop_rgba(loc, (hue >> 16)/255, ((hue >> 8) & 255)/255,
                                         (hue & 255)/255, .4 + .6*t)
        c.set_source(gradient)
        for index in range(222):
            u = index / 221
            envelope = math.sin(u * math.pi) ** .68
            v = u * (1.7 + 4*a) * tau + t * 5*d
            y = (88*math.sin(v) + 35*math.cos(1.6*v + t*8*b) + 19*math.sin(v*3 + b*7))
            y = 295 + envelope * ((.7 + .44*b)*y + (t-.5)*53)
            c.line_to(70 + 1060*u, y)
        c.set_line_width(1.5 + 1.6*t)
        c.stroke()
    c.restore()
    for i, (title, val) in enumerate(zip(("Pitch", "Blend", "Phase"), settings)):
        x = 56 + 374*i
        label(c, x, 545, title, 34, ink)
        label(c, x + 224, 545, f"{val*100:3.0f}%", 30, ink, True)
        box(c, x, 586, 312, 14, 7, 0xCCD8D6)
        box(c, x, 586, max(1, 312*val), 14, 7, ink)
        dot(c, x + 312*val, 593, 20, ink)
        dot(c, x + 312*val, 593, 13, cream)


def pads(c):
    color(c, 0x2A203B)
    c.paint()
    for i, (x, y) in enumerate(((54, 42), (79, 42), (54, 67), (79, 67))):
        box(c, x, y, 21, 21, 5, palette[i])
    label(c, 124, 84, "Pulse", 56, cream)
    label(c, 856, 73, "112 bpm", 31, 0xE2D9EC, True)
    box(c, 1040, 30, 106, 68, 34, peach)
    if playing:
        for i in range(2):
            box(c, 1078 + i*19, 51, 10, 26, 2, 0x2A203B)
    else:
        c.move_to(1084, 48)
        c.line_to(1109, 64)
        c.line_to(1084, 80)
        c.close_path()
        color(c, 0x2A203B)
        c.fill()
    step = int((time.monotonic() - playing) * 112 / 30) % 12 if playing else -1
    for i in range(12):
        x = 134 + i*85
        box(c, x, 130, 73, 6, 3, peach if step == i else 0x554966)
        if step == i:
            box(c, x - 5, 148, 83, 437, 13, peach, .14)
    for j, note in enumerate(["E5", "C5", "A4", "G4", "E4", "C4"]):
        y = 150 + 73*j
        label(c, 55, y + 42, note, 29, palette[j], True)
        for i in range(12):
            x = 134 + i*85
            on = (i, j) in selected
            hue = palette[j] if on else 0x483A5B if i % 4 == 0 else 0x3E324F
            box(c, x, y, 73, 61, 13, hue)
            if on:
                box(c, x + 7, y + 6, 59, 3, 1.5, cream, .4)
                if i == step:
                    box(c, x - 3, y - 3, 79, 67, 16, cream, .5)
                    dot(c, x + 36, y + 30, 8, 0x322943)
    for i in range(12):
        x = 134 + i*85
        if not i % 4:
            label(c, x + 23, 625, str(i // 4 + 1), 26, cream, True)
        else:
            dot(c, x + 36, 615, 3.4, 0xA194AF)


def draw(widget, c):
    c.scale(widget.get_allocated_width() / WIDTH, widget.get_allocated_height() / HEIGHT)
    (waves if kind == "wave" else pads)(c)
    return True


def log_event(*values):
    print(json.dumps([time.monotonic(), *values]), file=log)


def interact(widget, event):
    global active, slider, playing
    x = event.x * WIDTH / widget.get_allocated_width()
    y = event.y * HEIGHT / widget.get_allocated_height()
    if event.type == Gdk.EventType.BUTTON_PRESS:
        if kind == "wave":
            if 40 <= y <= 96 and 1020 <= x <= 1155:
                active = round((x-1040)/46)
                log_event("color", active)
            if 540 <= y <= 638:
                slider = min(2, max(0, int((x-20)//374)))
        elif 1040 <= x <= 1146 and 30 <= y <= 98:
            playing = 0 if playing else time.monotonic()
            log_event("transport", bool(playing))
        elif 134 <= x < 1154 and 150 <= y < 588:
            cell = (int((x - 134)//85), int((y-150)//73))
            selected.symmetric_difference_update([cell])
            log_event("note", *cell)
    if slider is not None:
        settings[slider] = max(.01, min(1., (x - 56 - 374*slider)/312))
        if event.type == Gdk.EventType.BUTTON_RELEASE:
            log_event("slider", slider, *settings)
            slider = None
    widget.queue_draw()
    return True


GLib.set_prgname("instrument-" + name)
window = Gtk.Window(title=name)
window.set_decorated(False)
window.set_default_size(WIDTH, HEIGHT)
area = Gtk.DrawingArea()
area.add_events(Gdk.EventMask.BUTTON_PRESS_MASK | Gdk.EventMask.BUTTON_RELEASE_MASK | Gdk.EventMask.BUTTON_MOTION_MASK)
area.connect("draw", draw)
for signal in ("button-press-event", "motion-notify-event", "button-release-event"):
    area.connect(signal, interact)
window.add(area)
window.show_all()
if kind != "wave":
    GLib.timeout_add(45, lambda: area.queue_draw() or True)
Gtk.main()
