"""Compare the actual desktop pixels. Mutter can report hidden but still paint a pointer."""
from pathlib import Path
import sys

import gi
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import GdkPixbuf

root = Path(sys.argv[1])
# The GTK test window is light, the native hand has a black core, and Glide
# uses transparent glass. Check the blank area over the button above its label.
def dark_pixels(cycle, step):
    image = GdkPixbuf.Pixbuf.new_from_file(str(root / f"probe-{cycle}-{step}.png"))
    pixels = image.get_pixels()
    stride = image.get_rowstride()
    channels = image.get_n_channels()
    return {(x, y) for y in range(305, 390) for x in range(360, 610)
            if pixels[y * stride + x * channels] < 65}

for step in [7, 12]:
    native = dark_pixels(0, step)
    active = dark_pixels(1, step)
    recovered = dark_pixels(2, step)
    print(f"Native pointer pixels at step {step}: {len(native)} before, {len(active)} active, {len(recovered)} recovered")
    if min(len(native), len(recovered)) < 10:
        sys.exit("Missing native pointer in the control or recovery screenshot")
    if len(active) >= 10:
        sys.exit("Native pointer still visible over Glide")
