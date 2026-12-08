#!/usr/bin/env python3
"""Prints the box (x0 y0 x1 y1, inclusive) of what is not black in a screenshot:
in the e2e session the desktop is black, so this is where the picture is."""
import sys
from PIL import Image

img = Image.open(sys.argv[1]).convert("L").point(lambda v: 255 if v > 40 else 0)
box = img.getbbox()
if not box:
    sys.exit("nothing on screen")
print(box[0], box[1], box[2] - 1, box[3] - 1)
