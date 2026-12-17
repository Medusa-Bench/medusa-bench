# Offline asset build (run by hand; nothing at build time). Needs Pillow.
#   python assets/make_assets.py
# Reads logo-trinacria-v1.jpg, writes:
#   logo-sidebar.bgr  256x256 raw 24-bit BGR, top-down (include_bytes in ui.rs)
#   app-icon.ico      PNG-compressed icon, 16/24/32/48/64/128/256
import os, struct, io
from PIL import Image
d = os.path.dirname(os.path.abspath(__file__))
im = Image.open(os.path.join(d, "logo-trinacria-v1.jpg")).convert("RGB")
# The art has wide near-black margins: crop to the artwork, keep it square.
c = (150, 150, 1898, 1898)
im = im.crop(c)
s = im.resize((256, 256), Image.LANCZOS)
r, g, b = s.split()
with open(os.path.join(d, "logo-sidebar.bgr"), "wb") as f:
    f.write(Image.merge("RGB", (b, g, r)).tobytes())
sizes = [16, 24, 32, 48, 64, 128, 256]
pngs = []
for n in sizes:
    buf = io.BytesIO()
    im.resize((n, n), Image.LANCZOS).save(buf, "PNG")
    pngs.append(buf.getvalue())
out = bytearray(struct.pack("<HHH", 0, 1, len(sizes)))
off = 6 + 16 * len(sizes)
for n, p in zip(sizes, pngs):
    out += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(p), off)
    off += len(p)
for p in pngs:
    out += p
with open(os.path.join(d, "app-icon.ico"), "wb") as f:
    f.write(out)
