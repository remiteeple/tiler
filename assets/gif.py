"""Puts the frames the media tests drew (src/render/media.rs) together as a GIF that loops; given a
folder, makes each picture a PNG in it (the settings window's, from media_settings).

    uv run --with pillow assets/gif.py target/media/tiling assets/tiling.gif
    uv run --with pillow assets/gif.py target/media/settings assets

Each frame is NNNNN-MS.bmp: its place, and how long it shows in milliseconds.
"""
import sys
from pathlib import Path

from PIL import Image

frames, out = sorted(Path(sys.argv[1]).glob("*.bmp")), Path(sys.argv[2])
if out.is_dir():
    # A picture that stands still has a palette of its own: a fraction of the size, and as sharp.
    for frame in frames:
        png = out / f"{frame.stem}.png"
        Image.open(frame).convert("RGB").quantize(256, method=Image.Quantize.MEDIANCUT).save(png, optimize=True)
        print(f"{png}: {png.stat().st_size / 1e3:.0f} kB")
    sys.exit()
durations = [int(frame.stem.split("-")[1]) for frame in frames]
# One palette for all of them, from a spread of frames, so that no colour shifts from one to the next.
spread = [Image.open(frame).convert("RGB") for frame in frames[:: max(1, len(frames) // 24)]]
sheet = Image.new("RGB", (spread[0].width, spread[0].height * len(spread)))
for i, picture in enumerate(spread):
    sheet.paste(picture, (0, i * picture.height))
palette = sheet.quantize(256, method=Image.Quantize.MEDIANCUT)
pictures = [Image.open(frame).convert("RGB").quantize(palette=palette, dither=Image.Dither.NONE) for frame in frames]
pictures[0].save(out, save_all=True, append_images=pictures[1:], duration=durations, loop=0)
print(f"{out}: {len(frames)} frames, {sum(durations) / 1000:.1f} s, {out.stat().st_size / 1e6:.2f} MB")
