#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Compares strims-emote's pictures of modified emotes with Chromium's.

    python3 hack/emote-compare/compare.py --port 8190 [--build] [--only NAME ...]

Shoots the storybook's "Native reference" story (src/devtools/stories/
components/Chat/Emote.stories.tsx) at each of --times and --scales, then has
the crate's `compare` example draw the same cells from the same asset bundle
and write target/emote-compare/index.html: each cell's web picture, native
picture and difference. `--only` keeps the cells whose modifiers are all
named.
"""

import argparse
import base64
import json
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "hack" / "storybook"))
import check  # noqa: E402

OUT = ROOT / "target" / "emote-compare"
STORY = "/devtools.html#/storybook-frame/components/Chat/Emote/Native%20reference"
# Tall enough for every cell.
HEIGHT = 2000
PROTOTYPED = ["wide", "spin", "gold", "love", "angel"]

READY = """(() => {
  const bundle = document.getElementById("asset-bundle")?.dataset.base64;
  return Boolean(bundle) && document.querySelectorAll("[data-emote] .chat__emote").length ===
    document.querySelectorAll("[data-emote]").length && document.fonts.status === "loaded";
})()"""

# Each cell's emote box as laid out, before any transform, in the page.
CELLS = """JSON.stringify([...document.querySelectorAll("[data-emote]")].map((cell) => {
  const { x, y } = cell.getBoundingClientRect();
  const at = { emote: cell.dataset.emote, x, y };
  const emote = cell.querySelector(".chat__emote_container--meme") ?? cell.querySelector(".chat__emote");
  at.width = emote.offsetWidth;
  at.height = emote.offsetHeight;
  for (let e = emote; e && e !== cell && cell.contains(e); e = e.offsetParent) {
    at.x += e.offsetLeft;
    at.y += e.offsetTop;
    if (!cell.contains(e.offsetParent)) {
      const parent = e.offsetParent.getBoundingClientRect();
      at.x += parent.x - x;
      at.y += parent.y - y;
    }
  }
  const root = cell.firstElementChild;
  at.advance = root.offsetWidth + parseFloat(getComputedStyle(root).marginLeft) +
    parseFloat(getComputedStyle(root).marginRight);
  return at;
}))"""

SEEK = """(async () => {
  for (const a of document.getAnimations()) { a.pause(); a.currentTime = %d; }
  const frame = () => new Promise((r) => requestAnimationFrame(r));
  await frame();
  await frame();
})()"""


# Each SVG asset as a PNG of its natural size, which apps decode their own way.
SVGS = """(async () => {
  const out = {};
  for (const [name, svg] of Object.entries(%s)) {
    const img = new Image();
    img.src = "data:image/svg+xml;base64," + svg;
    await img.decode();
    const canvas = document.createElement("canvas");
    [canvas.width, canvas.height] = [img.naturalWidth, img.naturalHeight];
    canvas.getContext("2d").drawImage(img, 0, 0);
    out[name] = canvas.toDataURL("image/png").split(",")[1];
  }
  return JSON.stringify(out);
})()"""


def shoot(page, url, times, scales, out, ready=READY, cells=CELLS):
    """`url`'s page at each time and scale, as out/<scale>x-<time>ms.png, and
    out/cells.json."""
    out.mkdir(parents=True, exist_ok=True)
    for scale in scales:
        # Set before the page loads, which picks its image-sets' images.
        page.call("Emulation.setDeviceMetricsOverride",
                  {"width": 1200, "height": HEIGHT, "deviceScaleFactor": scale, "mobile": False})
        page.navigate("about:blank")
        page.navigate(url)
        deadline = time.monotonic() + 30
        while not page.try_eval(ready):
            if time.monotonic() > deadline:
                sys.exit(f"compare: {url} isn't ready after 30 s: {page.exceptions[:3]}")
            page.pump(0.1)
        page.pump(0.3)
        for t in times:
            check.evaluate(page, SEEK % t)
            shot = page.call("Page.captureScreenshot", {"format": "png"}, 60)
            (out / f"{scale}x-{t}ms.png").write_bytes(base64.b64decode(shot["data"]))
    found = json.loads(page.eval(cells))
    (out / "cells.json").write_text(json.dumps(found, indent=1))
    return found


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--port", type=int, required=True, help="start hack/console/server.py on this port")
    p.add_argument("--build", action="store_true", help="pnpm run console:build first")
    p.add_argument("--only", nargs="*", default=PROTOTYPED, metavar="NAME",
                   help=f"modifiers to compare (default {' '.join(PROTOTYPED)})")
    p.add_argument("--times", nargs="*", type=int, default=[0, 200, 500, 1000, 1700], metavar="MS")
    p.add_argument("--scales", nargs="*", type=int, default=[1, 3])
    p.add_argument("--web-only", action="store_true", help="shoot the web's pictures, draw nothing")
    args = p.parse_args()

    if args.build:
        check.build()
    web = OUT / "web"
    web.mkdir(parents=True, exist_ok=True)
    for old in web.glob("*x-*ms.png"):
        old.unlink()
    with tempfile.TemporaryDirectory(dir=OUT) as work:
        server, log, base = check.start_server(args.port, Path(work))
        try:
            browser = check.Browser(check.find_chromium(None), work, 0, (1200, 1000), check.COMPARE_FLAGS)
            try:
                shoot(browser.page, base + STORY, args.times, args.scales, web)
                bundle = browser.page.eval("document.getElementById('asset-bundle').dataset.base64")
                (web / "bundle.binpb").write_bytes(base64.b64decode(bundle))
                svgs = {f.name: base64.b64encode(f.read_bytes()).decode()
                        for f in (ROOT / "assets" / "chat" / "modifiers").glob("*.svg")}
                for name, png in json.loads(check.evaluate(browser.page, SVGS % json.dumps(svgs))).items():
                    (web / f"{name}.png").write_bytes(base64.b64decode(png))
            finally:
                browser.close()
        finally:
            server.terminate()
            server.wait(10)
            log.close()
    if args.web_only:
        return 0
    return subprocess.run(
        ["cargo", "run", "--release", "-q", "-p", "strims-emote", "--example", "compare", "--", str(OUT),
         *args.only], cwd=ROOT).returncode


if __name__ == "__main__":
    sys.exit(main())
