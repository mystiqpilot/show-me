#!/bin/bash
# Makes the icon files the builds use from the one drawing, assets/icon/show-me.svg:
#
#   assets/icon/show-me-256.png   window icon (X11, Windows) and the Linux desktop entry
#   assets/icon/show-me.ico       icon of the Windows program file
#
# Needs Inkscape and Python with Pillow. The results are committed, so a
# normal build needs neither. The Android icon is a vector drawing of its own
# (android/app/src/main/res/drawable/ic_launcher_*.xml): keep it in step by hand.
root="$(cd "$(dirname "$0")/.." && pwd)"
icon="$root/assets/icon"
work="$(mktemp -d)" || exit 1
for size in 16 24 32 48 64 128 256; do
  inkscape "$icon/show-me.svg" --export-type=png --export-filename="$work/$size.png" -w "$size" >/dev/null 2>&1 \
    || { echo "inkscape failed" >&2; exit 1; }
done
python3 - "$work" "$icon" <<'PY' || exit 1
import sys
from PIL import Image
work, icon = sys.argv[1], sys.argv[2]
sizes = [16, 24, 32, 48, 64, 128, 256]
images = [Image.open(f"{work}/{s}.png").convert("RGBA") for s in sizes]
# Plain pixels only: no text chunks with the tool's name or the time.
clean = Image.frombytes("RGBA", images[-1].size, images[-1].tobytes())
clean.save(f"{icon}/show-me-256.png", optimize=True)
images[-1].save(f"{icon}/show-me.ico", format="ICO", sizes=[(s, s) for s in sizes], append_images=images[:-1])
PY
rm -rf "${work:?}"
ls -l "$icon"
