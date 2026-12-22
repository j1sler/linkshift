# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow>=11", "numpy>=2", "scipy>=1.14"]
# ///
"""Encode frames from record.cjs as a looping GIF.

One shared palette plus position-based dithering: pixels that do not change
between frames keep the same colour index, so nothing shimmers and the file
stays small.
"""
import json
import sys
from pathlib import Path

import numpy as np
from PIL import Image
from scipy.spatial import cKDTree

src, dst = Path(sys.argv[1]), Path(sys.argv[2])
frames = json.loads((src / "frames.json").read_text())
rgb = lambda f: np.asarray(Image.open(src / f["file"]).convert("RGB"))

# Shared palette from evenly spaced frames; one index is left transparent. The
# window is mostly dark, so vivid pixels (buttons, progress bar, chart lines)
# get their own share of colours or their gradients would band.
VIVID = 80


def reduce(pixels, count):
    side = int(len(pixels) ** 0.5)
    sheet = Image.fromarray(pixels[: side * side].reshape(side, side, 3))
    quant = sheet.quantize(count, method=Image.Quantize.MEDIANCUT, kmeans=3)
    return np.array(quant.getpalette()[: count * 3], np.uint8).reshape(-1, 3)


picks = [rgb(frames[i]) for i in np.linspace(0, len(frames) - 1, 6).astype(int)]
pixels = np.concatenate([p[::2, ::2].reshape(-1, 3) for p in picks])
high, low = pixels.max(axis=1).astype(int), pixels.min(axis=1).astype(int)
vivid = (high > 150) & (high - low > 70)
palette = np.concatenate(
    [reduce(pixels[~vivid], 255 - VIVID), reduce(pixels[vivid], VIVID)]
)
tree = cKDTree(palette.astype(np.float32))
CLEAR = 255  # never produced by the palette lookup

bayer = np.array([[0]])
for _ in range(3):
    bayer = np.block([[4 * bayer, 4 * bayer + 2], [4 * bayer + 3, 4 * bayer + 1]])
h, w, _ = picks[0].shape
STRENGTH = 5.0
noise = np.tile((bayer + 0.5) / 64 - 0.5, (h // 8 + 1, w // 8 + 1))[:h, :w] * STRENGTH

images, durations = [], []
prev = index = None
for f in frames:
    now = rgb(f)
    changed = np.ones((h, w), bool) if prev is None else (now != prev).any(axis=2)
    if not changed.any():
        durations[-1] += f["ms"]
        continue
    colours = now[changed].astype(np.float32) + noise[changed][:, None]
    fresh = tree.query(colours, workers=-1)[1].astype(np.uint8)
    if index is None:
        index = fresh.reshape(h, w)
        frame = index
    else:
        frame = np.full((h, w), CLEAR, np.uint8)
        frame[changed] = np.where(fresh == index[changed], CLEAR, fresh)
        index = index.copy()
        index[changed] = fresh
    im = Image.fromarray(frame, "P")
    im.putpalette(palette.tobytes() + b"\0\0\0")
    images.append(im)
    durations.append(f["ms"])
    prev = now

# GIF delays are whole hundredths of a second; carry the rounding error along.
delays, clock, shown = [], 0.0, 0
for ms in durations:
    clock += ms
    delays.append(max(20, round((clock - shown) / 10) * 10))
    shown += delays[-1]
images[0].save(
    dst, save_all=True, append_images=images[1:], duration=delays, loop=0,
    transparency=CLEAR, disposal=1, optimize=False,
)
print(f"{dst}: {w}x{h}, {len(images)} frames, {shown / 1000:.1f} s, "
      f"{dst.stat().st_size / 1e6:.2f} MB")
