#!/usr/bin/env python3
"""Drives the app's X11 window in a test session: keys, clicks, close."""
import sys, time
from Xlib import X, XK, display, protocol
from Xlib.ext import xtest

d = display.Display()
root = d.screen().root

def find(win, title):
    try:
        name = win.get_wm_name()
        if name == title and win.get_attributes().map_state == X.IsViewable:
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
        w = find(root, "FPV Recorder")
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
elif cmd in ("click", "rclick", "move"):
    x, y, ww, hh = origin(w)
    px, py = int(x + float(args[0]) * ww), int(y + float(args[1]) * hh)
    xtest.fake_input(d, X.MotionNotify, x=px, y=py); d.sync(); time.sleep(0.15)
    if cmd != "move":
        button = 3 if cmd == "rclick" else 1
        xtest.fake_input(d, X.ButtonPress, button); d.sync(); time.sleep(0.05)
        xtest.fake_input(d, X.ButtonRelease, button); d.sync()
elif cmd == "close":
    wm_protocols = d.intern_atom("WM_PROTOCOLS")
    wm_delete = d.intern_atom("WM_DELETE_WINDOW")
    ev = protocol.event.ClientMessage(window=w, client_type=wm_protocols,
                                      data=(32, [wm_delete, X.CurrentTime, 0, 0, 0]))
    w.send_event(ev); d.sync()
d.close()
