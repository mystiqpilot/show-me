#!/usr/bin/env python3
"""Pointer input through KWin's fake-input protocol, for the e2e session.

X11 test input (xdrive.py) reaches only Xwayland: KWin never sees the button
held, so a window move or resize that the app hands to KWin ends at once.
Input sent here goes through KWin itself, as a real mouse would.

    wldrive.py drag X Y DX DY     press at X, Y (screen pixels), move by DX, DY, let go
    wldrive.py click X Y | rclick X Y | dclick X Y
    wldrive.py key CODE           a key by its evdev code (B 48, R 19, Esc 1)

Needs pywayland (the e2e tools venv) and KWIN_WAYLAND_NO_PERMISSION_CHECKS=1.
"""
import os, subprocess, sys, time

PROTOCOL = "/usr/share/plasma-wayland-protocols/fake-input.xml"
WAYLAND = "/usr/share/wayland/wayland.xml"
BTN_LEFT, BTN_RIGHT = 0x110, 0x111

# The protocol's Python module, generated once next to the e2e results.
gen = os.path.join(os.environ.get("SHOWME_E2E_OUT", "."), "wlproto")
if not os.path.isdir(os.path.join(gen, "fake_input")):
    subprocess.run([sys.executable, "-m", "pywayland.scanner", "-i", WAYLAND, PROTOCOL, "-o", gen], check=True)
sys.path.insert(0, gen)

from pywayland.client import Display  # noqa: E402
from fake_input import OrgKdeKwinFakeInput  # noqa: E402

display = Display()
display.connect()
found = {}
registry = display.get_registry()
registry.dispatcher["global"] = lambda reg, name, iface, version: found.setdefault(iface, (name, version))
display.roundtrip()
if "org_kde_kwin_fake_input" not in found:
    sys.exit("KWin offers no fake input")
name, version = found["org_kde_kwin_fake_input"]
fake = registry.bind(name, OrgKdeKwinFakeInput, min(version, 4))
fake.authenticate("show-me e2e", "drives the app in a test session")

def flush(pause=0.0):
    display.roundtrip()
    if pause:
        time.sleep(pause)

def to(x, y, pause=0.02):
    fake.pointer_motion_absolute(float(x), float(y))
    flush(pause)

def button(code, down, pause=0.05):
    fake.button(code, 1 if down else 0)
    flush(pause)

cmd, args = sys.argv[1], [int(float(a)) for a in sys.argv[2:]]
if cmd == "key":
    fake.keyboard_key(args[0], 1)
    flush(0.05)
    fake.keyboard_key(args[0], 0)
    flush()
    display.disconnect()
    sys.exit(0)
x, y = args[0], args[1]
to(x, y, 0.15)
if cmd == "drag":
    dx, dy = args[2], args[3]
    button(BTN_LEFT, True, 0.1)
    for i in range(1, 21):
        to(x + dx * i / 20, y + dy * i / 20)
    flush(0.1)
    button(BTN_LEFT, False)
elif cmd in ("click", "rclick", "dclick"):
    code = BTN_RIGHT if cmd == "rclick" else BTN_LEFT
    for _ in range(2 if cmd == "dclick" else 1):
        button(code, True)
        button(code, False, 0.08)
display.disconnect()
