#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Write strims-emote's test APNGs, and how Chromium decodes them.

    python3 hack/emote-compare/apng.py

Makes crates/strims-emote/tests/data/apng/*.png a chunk at a time, one for
each thing the format can do, then decodes each with Chromium's ImageDecoder
into expected.json: every frame's milliseconds and RGBA, and how often it
repeats. rain.png and snow.png, from assets/chat/modifiers, are recorded by
the means of their frames' quarters.
"""

import base64
import json
import struct
import sys
import tempfile
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "hack" / "storybook"))
import check  # noqa: E402

OUT = ROOT / "crates" / "strims-emote" / "tests" / "data" / "apng"
SIDE = 8
NONE, BACKGROUND, PREVIOUS = 0, 1, 2
SOURCE, OVER = 0, 1
RED, GREEN, BLUE = (230, 20, 10, 255), (0, 200, 40, 128), (20, 60, 250, 60)
ADAM7 = [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]

DECODE = """(async () => {
  const out = {};
  for (const [name, data] of Object.entries(%s)) {
    const bytes = Uint8Array.from(atob(data), (c) => c.charCodeAt(0));
    const decoder = new ImageDecoder({ data: bytes, type: "image/png", premultiplyAlpha: "none",
      colorSpaceConversion: "none" });
    await decoder.tracks.ready;
    await decoder.completed;
    const track = decoder.tracks.selectedTrack;
    const frames = [];
    for (let i = 0; i < track.frameCount; i++) {
      const { image } = await decoder.decode({ frameIndex: i });
      const rgba = new Uint8Array(image.allocationSize({ format: "RGBA" }));
      await image.copyTo(rgba, { format: "RGBA" });
      let binary = "";
      for (const v of rgba) binary += String.fromCharCode(v);
      frames.push({ ms: (image.duration ?? 0) / 1000, rgba: btoa(binary) });
      image.close();
    }
    out[name] = { repeats: Number.isFinite(track.repetitionCount) ? track.repetitionCount : null, frames };
  }
  return JSON.stringify(out);
})()"""


def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


def rows(pixels, w, h, pack, interlaced):
    """Filtered and compressed; `pixels` maps x, y to what `pack` packs."""
    passes = ADAM7 if interlaced else [(0, 0, 1, 1)]
    out = b""
    for x0, y0, dx, dy in passes:
        for y in range(y0, h, dy):
            row = b"".join(pack(pixels(x, y)) for x in range(x0, w, dx))
            out += b"\0" + row if row else b""
    return zlib.compress(out)


def rgba(p):
    return bytes(p)


def apng(frames, plays=0, kind=6, depth=8, pack=rgba, interlaced=False, extra=b"", still=None, split=False):
    """`frames` are (x, y, w, h, delay, dispose, blend, pixels)."""
    out = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", SIDE, SIDE, depth, kind, 0, 0, interlaced))
    out += extra + chunk(b"acTL", struct.pack(">II", len(frames), plays))
    if still:
        out += chunk(b"IDAT", rows(still, SIDE, SIDE, pack, interlaced))
    n = 0
    for i, (x, y, w, h, (num, den), dispose, blend, pixels) in enumerate(frames):
        out += chunk(b"fcTL", struct.pack(">IIIIIHHBB", n, w, h, x, y, num, den, dispose, blend))
        n += 1
        data = rows(pixels, w, h, pack, interlaced)
        if i == 0 and not still:
            out += chunk(b"IDAT", data)
            continue
        for part in ([data[:9], data[9:]] if split else [data]):
            out += chunk(b"fdAT", struct.pack(">I", n) + part)
            n += 1
    return out + chunk(b"IEND", b"")


def solid(color):
    return lambda x, y: color


def ramp(x, y):
    return (x * 30, y * 30, 200 - x * 20, 255 - (x + y) * 12)


def files():
    tenth = (100, 1000)
    whole = (0, 0, SIDE, SIDE, tenth)
    yield "whole", apng([(*whole, NONE, SOURCE, solid(c)) for c in (RED, GREEN, BLUE)])
    yield "over", apng([(*whole, NONE, SOURCE, ramp), (2, 1, 4, 5, tenth, NONE, OVER, solid(GREEN)),
                        (0, 0, 5, 3, tenth, NONE, OVER, solid(BLUE))])
    yield "source", apng([(*whole, NONE, SOURCE, solid(RED)), (2, 1, 4, 5, tenth, NONE, SOURCE, solid(GREEN)),
                          (0, 0, 5, 3, tenth, NONE, SOURCE, solid((0, 0, 0, 0)))])
    yield "background", apng([(*whole, NONE, SOURCE, solid(RED)), (2, 1, 4, 5, tenth, BACKGROUND, OVER, solid(GREEN)),
                              (7, 7, 1, 1, tenth, NONE, OVER, solid(BLUE))])
    yield "previous", apng([(*whole, NONE, SOURCE, solid(RED)), (2, 1, 4, 5, tenth, PREVIOUS, SOURCE, solid(GREEN)),
                            (7, 7, 1, 1, tenth, PREVIOUS, OVER, solid(BLUE)),
                            (0, 0, 2, 2, tenth, NONE, OVER, solid(GREEN))])
    yield "previous-first", apng([(*whole, PREVIOUS, SOURCE, solid(RED)), (1, 1, 2, 2, tenth, NONE, OVER, solid(GREEN))])
    yield "apart", apng([(*whole, NONE, SOURCE, solid(RED)), (3, 3, 2, 2, tenth, NONE, OVER, solid(BLUE))],
                        still=solid(GREEN))
    yield "split", apng([(*whole, NONE, SOURCE, ramp), (*whole, NONE, SOURCE, solid(RED)),
                         (1, 2, 6, 5, tenth, NONE, OVER, ramp)], split=True)
    yield "interlaced", apng([(*whole, NONE, SOURCE, ramp), (1, 2, 5, 6, tenth, NONE, SOURCE, ramp)], interlaced=True)
    palette = chunk(b"PLTE", bytes([250, 0, 0, 0, 250, 0, 0, 0, 250])) + chunk(b"tRNS", bytes([255, 90, 0]))
    yield "palette", apng([(*whole, NONE, SOURCE, lambda x, y: (x + y) % 3), (2, 2, 4, 4, tenth, NONE, OVER, solid(1))],
                          kind=3, pack=lambda i: bytes([i]), extra=palette)
    yield "grey", apng([(*whole, NONE, SOURCE, lambda x, y: x * 36), (2, 2, 3, 4, tenth, NONE, OVER, solid(9))],
                       kind=0, pack=lambda v: bytes([v]))
    yield "deep", apng([(*whole, NONE, SOURCE, ramp), (2, 2, 3, 4, tenth, NONE, OVER, solid(GREEN))],
                       depth=16, pack=lambda p: b"".join(bytes([v, v]) for v in p))
    yield "times", apng([(0, 0, SIDE, SIDE, d, NONE, SOURCE, solid((i * 50, 0, 0, 255)))
                         for i, d in enumerate([(0, 0), (1, 100), (11, 1000), (3, 0), (1, 30)])], plays=2)


def means(data, side):
    """Of each quarter's red, green, blue and alpha, multiplied by alpha."""
    sums = [0.0] * 16
    for i in range(0, len(data), 4):
        x, y = i // 4 % side, i // 4 // side
        at = (y * 2 // side * 2 + x * 2 // side) * 4
        alpha = data[i + 3]
        for c in range(3):
            sums[at + c] += data[i + c] * alpha / 255
        sums[at + 3] += alpha
    return [round(v / (side * side / 4), 2) for v in sums]


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    made = dict(files())
    for name, data in made.items():
        (OUT / f"{name}.png").write_bytes(data)
    assets = {n: (ROOT / "assets" / "chat" / "modifiers" / f"{n}.png").read_bytes() for n in ("rain", "snow")}
    encoded = {n: base64.b64encode(d).decode() for n, d in (made | assets).items()}
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as work:
        (Path(work) / "index.html").write_text("<!doctype html>")
        browser = check.Browser(check.find_chromium(None), work, 0, (400, 300), check.COMPARE_FLAGS)
        try:
            browser.page.navigate((Path(work) / "index.html").as_uri())
            browser.page.pump(0.5)
            found = json.loads(check.evaluate(browser.page, DECODE % json.dumps(encoded)))
        finally:
            browser.close()
    for name in assets:
        for frame in found[name]["frames"]:
            frame["means"] = means(base64.b64decode(frame.pop("rgba")), 64)
    (OUT / "expected.json").write_text(
        "{\n" + ",\n".join(f'  "{n}": {json.dumps(f)}' for n, f in sorted(found.items())) + "\n}\n")
    for name, f in sorted(found.items()):
        print(name, "repeats", f["repeats"], "ms", sorted({x["ms"] for x in f["frames"]}), "frames", len(f["frames"]))


if __name__ == "__main__":
    sys.exit(main())
