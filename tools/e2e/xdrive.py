#!/usr/bin/env python3
"""Drives the app's X11 window in a test session: keys, clicks, drags, close.

The window is the one whose title names Show Me (the title also carries the
version and what records or streams). `title` prints that title, `geom` the
window's place and size."""
import sys, time
from Xlib import X, XK, display, protocol
from Xlib.ext import xtest

d = display.Display()
root = d.screen().root

NET_WM_NAME = d.intern_atom("_NET_WM_NAME")

def title_of(win):
    prop = win.get_full_property(NET_WM_NAME, 0)
    if prop and prop.value:
        value = prop.value
        return value.decode("utf-8", "replace") if isinstance(value, bytes) else str(value)
    name = win.get_wm_name()
    return name.decode("latin-1") if isinstance(name, bytes) else (name or "")

def find(win, title):
    try:
        if title in title_of(win) and win.get_attributes().map_state == X.IsViewable:
            return win
        for child in win.query_tree().children:
            found = find(child, title)
            if found:
                return found
    except Exception:
        pass
    return None

def window(wait=20.0):
    end = time.time() + wait
    while time.time() < end:
        w = find(root, "Show Me")
        if w:
            return w
        time.sleep(0.2)
    sys.exit("window not found")

def origin(w):
    g = w.get_geometry()
    t = w.translate_coords(root, 0, 0)
    return -t.x, -t.y, g.width, g.height

cmd, args = sys.argv[1], sys.argv[2:]
w = window()
if cmd == "wait":
    print(origin(w))
elif cmd == "key":
    code = d.keysym_to_keycode(XK.string_to_keysym(args[0]))
    xtest.fake_input(d, X.KeyPress, code); d.sync(); time.sleep(0.05)
    xtest.fake_input(d, X.KeyRelease, code); d.sync()
elif cmd == "title":
    print(title_of(w))
elif cmd == "geom":
    print("%d %d %d %d" % origin(w))
elif cmd in ("click", "rclick", "move", "dclick"):
    x, y, ww, hh = origin(w)
    px, py = int(x + float(args[0]) * ww), int(y + float(args[1]) * hh)
    xtest.fake_input(d, X.MotionNotify, x=px, y=py); d.sync(); time.sleep(0.15)
    if cmd != "move":
        button = 3 if cmd == "rclick" else 1
        for _ in range(2 if cmd == "dclick" else 1):
            xtest.fake_input(d, X.ButtonPress, button); d.sync(); time.sleep(0.05)
            xtest.fake_input(d, X.ButtonRelease, button); d.sync(); time.sleep(0.08)
elif cmd == "drag":
    # From a point of the window by dx, dy pixels, in small steps as a hand would.
    x, y, ww, hh = origin(w)
    px, py = int(x + float(args[0]) * ww), int(y + float(args[1]) * hh)
    dx, dy = int(args[2]), int(args[3])
    xtest.fake_input(d, X.MotionNotify, x=px, y=py); d.sync(); time.sleep(0.15)
    xtest.fake_input(d, X.ButtonPress, 1); d.sync(); time.sleep(0.1)
    for i in range(1, 21):
        xtest.fake_input(d, X.MotionNotify, x=px + dx * i // 20, y=py + dy * i // 20); d.sync(); time.sleep(0.02)
    time.sleep(0.1)
    xtest.fake_input(d, X.ButtonRelease, 1); d.sync()
elif cmd == "wheel":
    # At a point of the window, N notches: positive turns it up (button 4).
    x, y, ww, hh = origin(w)
    px, py = int(x + float(args[0]) * ww), int(y + float(args[1]) * hh)
    xtest.fake_input(d, X.MotionNotify, x=px, y=py); d.sync(); time.sleep(0.15)
    notches = int(args[2])
    button = 4 if notches > 0 else 5
    for _ in range(abs(notches)):
        xtest.fake_input(d, X.ButtonPress, button); d.sync(); time.sleep(0.03)
        xtest.fake_input(d, X.ButtonRelease, button); d.sync(); time.sleep(0.05)
elif cmd == "grab":
    # The window's own pixels through X, for sessions where the compositor
    # cannot take screenshots (KWin 6.8.4's virtual backend crashes on it).
    from PIL import Image
    g = w.get_geometry()
    raw = w.get_image(0, 0, g.width, g.height, X.ZPixmap, 0xFFFFFFFF)
    Image.frombytes("RGB", (g.width, g.height), raw.data, "raw", "BGRX").save(args[0])
elif cmd == "close":
    wm_protocols = d.intern_atom("WM_PROTOCOLS")
    wm_delete = d.intern_atom("WM_DELETE_WINDOW")
    ev = protocol.event.ClientMessage(window=w, client_type=wm_protocols,
                                      data=(32, [wm_delete, X.CurrentTime, 0, 0, 0]))
    w.send_event(ev); d.sync()
d.close()
