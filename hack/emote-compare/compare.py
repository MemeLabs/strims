#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Compares strims-emote's pictures of modified emotes with Chromium's.

    python3 hack/emote-compare/compare.py --port 8190 [--build] [--only NAME ...]
    python3 hack/emote-compare/compare.py --port 8190 --styled [--build]
    python3 hack/emote-compare/compare.py --cases

Shoots the storybook's "Native reference" story (src/devtools/stories/
components/Chat/Emote.stories.tsx) at each of --times and --scales, then has
the crate's `compare` example draw the same cells from the same asset bundle
and write target/emote-compare/index.html: each cell's web picture, native
picture and difference. `--only` keeps the cells whose modifiers are all
named. `--styled` takes the "Styled emotes" story instead: emotes with CSS of
their own, some beside each other. `--still` has the browser ask for less motion,
and compares every cell's still.

With `--cases`, Chromium draws the pairs of style sheets in the crate's
tests/data/same.json instead, on a page without the storybook. The report,
target/emote-compare/cases.html, says how far apart Chromium's two pictures of
each pair are, and how far the native ones are from them.
"""

import argparse
import base64
import json
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "hack" / "storybook"))
import check  # noqa: E402

OUT = ROOT / "target" / "emote-compare"
STORY = "/devtools.html#/storybook-frame/components/Chat/Emote/"
# Tall enough for every cell.
HEIGHT = 2000
PROTOTYPED = ["wide", "spin", "gold", "love", "angel"]

READY = """(() => {
  const bundle = document.getElementById("asset-bundle")?.dataset.base64;
  const count = [...document.querySelectorAll("[data-emote]")]
    .reduce((n, { dataset }) => n + dataset.emote.split(" ").filter((e) => e[0] !== "@").length, 0);
  return Boolean(bundle) && document.querySelectorAll("[data-emote] .chat__emote").length === count &&
    document.fonts.status === "loaded";
})()"""

# Each cell's emotes' boxes as laid out, with nothing moving them, in the page.
CELLS = """(() => {
  const still = document.createElement("style");
  still.textContent = "[data-emote] * { transform: none !important }";
  document.head.append(still);
  for (const a of document.getAnimations()) a.cancel();
  const cells = [...document.querySelectorAll("[data-emote]")].map((cell) => {
    const roots = [...cell.children].filter((e) => !e.matches(".chat__message__author"));
    const parts = roots.map((root) => {
      const picture = root.querySelector(".chat__emote_container--meme") ?? root.querySelector(".chat__emote") ?? root;
      const { x, y, width, height } = picture.getBoundingClientRect();
      const { marginLeft, marginRight } = getComputedStyle(root);
      const advance = root.getBoundingClientRect().width + parseFloat(marginLeft) + parseFloat(marginRight);
      return { x, y, width, height, advance };
    });
    return { emote: cell.dataset.emote, parts };
  });
  still.remove();
  return JSON.stringify(cells);
})()"""

SEEK = """(async () => {
  for (const a of document.getAnimations()) { a.pause(); a.currentTime = %d; }
  const frame = () => new Promise((r) => requestAnimationFrame(r));
  await frame();
  await frame();
})()"""


# Each SVG asset as a PNG as large as its view box, which is the size its bundle
# gives. Apps decode them their own way.
SVGS = """(async () => {
  const out = {};
  for (const [name, svg] of Object.entries(%s)) {
    const img = new Image();
    img.src = "data:image/svg+xml;base64," + svg;
    await img.decode();
    const canvas = document.createElement("canvas");
    const box = new DOMParser().parseFromString(atob(svg), "image/svg+xml").documentElement.viewBox.baseVal;
    [canvas.width, canvas.height] = [box.width, box.height];
    canvas.getContext("2d").drawImage(img, 0, 0, box.width, box.height);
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


CASES = ROOT / "crates" / "strims-emote" / "tests" / "data"
# Each picture's side and the emote's place in it, in CSS px.
CASE_SIDE, CASE_ROOM = 180, 60


def cases_page():
    """Every case's two sheets on an emote each, in a grid of eight."""
    def data(name):
        png = (CASES / "same" / name).read_bytes()
        return f"data:image/png;base64,{base64.b64encode(png).decode()}"

    css = [(ROOT / "crates" / "strims-emote" / "src" / "base.css").read_text(), f"""
      body {{ margin: 0; background: #2b3440 }}
      .chat__emote, .chat__emote_container {{ display: inline-block; position: relative }}
      .cell {{ position: absolute; width: {CASE_SIDE}px; height: {CASE_SIDE}px; overflow: hidden; line-height: 0 }}
      .cell > div {{ position: absolute; left: {CASE_ROOM}px; top: {CASE_ROOM}px }}
      .chat__emote {{ --width: 40px; --height: 40px; background-image: url({data("emote.png")}) }}
      .chat__emote_container {{ --width: 40px; --height: 40px }}"""]
    cells = []
    cases = json.loads((CASES / "same.json").read_text())
    for i, sheet in enumerate(s for c in cases for s in (c["a"], c["b"])):
        # Each has keyframes of its own.
        names = set(re.findall(r"@keyframes (\w+)", sheet))
        for name in names:
            sheet = re.sub(rf"(@keyframes |animation(?:-name)?: |, ){name}\b", rf"\g<1>{name}{i}", sheet)
        sheet = re.sub(r"\.this\b", f".cell .case{i}", sheet).replace(f".cell .case{i}.cell ", f".cell .case{i}")
        css.append(re.sub(r"""(['"]?)a\.png\1""", f'"{data("a.png")}"', sheet))
        x, y = i % 8 * CASE_SIDE, i // 8 * CASE_SIDE
        cells.append(f'<div class="cell" style="left:{x}px;top:{y}px"><div><span class="chat__emote_container '
                     f'chat__emote_container--root case{i}"><span class="chat__emote"></span></span></div></div>')
    return f"<!doctype html><meta charset=utf8><style>{chr(10).join(css)}</style>{''.join(cells)}", len(cells)


def shoot_cases():
    web = OUT / "web-cases"
    web.mkdir(parents=True, exist_ok=True)
    html, count = cases_page()
    (web / "index.html").write_text(html)
    with tempfile.TemporaryDirectory(dir=OUT) as work:
        browser = check.Browser(check.find_chromium(None), work, 0, (1440, 1000), check.COMPARE_FLAGS)
        try:
            page = browser.page
            page.navigate((web / "index.html").as_uri())
            page.pump(1)
            for scale in (1, 3):
                page.call("Emulation.setDeviceMetricsOverride", {
                    "width": 8 * CASE_SIDE, "height": (count + 7) // 8 * CASE_SIDE,
                    "deviceScaleFactor": scale, "mobile": False})
                page.pump(0.5)
                shot = page.call("Page.captureScreenshot", {"format": "png"}, 60)
                (web / f"{scale}x.png").write_bytes(base64.b64decode(shot["data"]))
        finally:
            browser.close()


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--cases", action="store_true", help="compare the crate's reference cases instead")
    p.add_argument("--port", type=int, help="start hack/console/server.py on this port")
    p.add_argument("--build", action="store_true", help="pnpm run console:build first")
    p.add_argument("--only", nargs="*", metavar="NAME",
                   help=f"modifiers to compare (default {' '.join(PROTOTYPED)})")
    p.add_argument("--times", nargs="*", type=int, default=[0, 200, 500, 1000, 1700], metavar="MS")
    p.add_argument("--scales", nargs="*", type=int, default=[1, 3])
    p.add_argument("--styled", action="store_true", help="compare the emotes with CSS of their own")
    p.add_argument("--still", action="store_true", help="compare emotes that don't move")
    p.add_argument("--web-only", action="store_true", help="shoot the web's pictures, draw nothing")
    args = p.parse_args()

    if args.cases:
        shoot_cases()
        return subprocess.run(["cargo", "run", "--release", "-q", "-p", "strims-emote-stage", "--example", "compare",
                               "--", "--cases", str(OUT)], cwd=ROOT).returncode
    if args.port is None:
        p.error("--port is needed")
    if args.styled and args.only is not None:
        p.error("--styled takes every cell")
    only = ([] if args.still else PROTOTYPED) if args.only is None else args.only
    if args.still:
        # The second would show any that moves.
        args.times = [0, 1700]
    if args.build:
        check.build()
    out = OUT / "styled" if args.styled else OUT
    if args.still:
        out = out / "still"
    web = out / "web"
    web.mkdir(parents=True, exist_ok=True)
    for old in web.glob("*x-*ms.png"):
        old.unlink()
    with tempfile.TemporaryDirectory(dir=OUT) as work:
        server, log, base = check.start_server(args.port, Path(work))
        try:
            browser = check.Browser(check.find_chromium(None), work, 0, (1200, 1000), check.COMPARE_FLAGS)
            try:
                story = "Styled%20emotes" if args.styled else "Native%20reference"
                if args.still:
                    browser.page.call("Emulation.setEmulatedMedia", {
                        "features": [{"name": "prefers-reduced-motion", "value": "reduce"}]})
                shoot(browser.page, base + STORY + story, args.times, args.scales, web)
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
        ["cargo", "run", "--release", "-q", "-p", "strims-emote-stage", "--example", "compare", "--", str(out),
         *(["--still"] if args.still else []), *([] if args.styled else only)], cwd=ROOT).returncode


if __name__ == "__main__":
    sys.exit(main())
