#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Copy the web platform tests' interpolation tables for strims-emote's tests.

    python3 hack/emote-compare/wpt.py [--rev REV]

Writes crates/strims-emote/tests/data/wpt: each `test_interpolation` of FILES
as {file, property, from, to, at: [[t, expected], ...]}, and WPT's licence.
The tests' scripts run in Node without access to files, the network or
other programs.
"""

import argparse
import concurrent.futures
import json
import re
import subprocess
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "strims-emote" / "tests" / "data" / "wpt"
REV = "70b4854e7f37705a169be05bd59b816d4fc5aeaa"
RAW = "https://raw.githubusercontent.com/web-platform-tests/wpt"
FILES = [
    *(f"css/css-transforms/animation/transform-interpolation-00{i}.html" for i in range(1, 7)),
    "css/css-transforms/animation/list-interpolation.html",
    "css/css-transforms/animation/transform-origin-interpolation.html",
    *(f"css/filter-effects/animation/filter-interpolation-00{i}.html" for i in range(1, 5)),
    "css/css-color/animation/opacity-interpolation.html",
    *(f"css/css-backgrounds/animations/background-{n}-interpolation.html"
      for n in ("color", "position", "position-x", "position-y", "size")),
    "css/css-backgrounds/animations/box-shadow-interpolation.html",
    "css/css-borders/animations/border-radius-interpolation.html",
    *(f"css/css-masking/animations/{n}.html"
      for n in ("clip-path-interpolation-001", "clip-path-interpolation-002", "mask-position-interpolation")),
]

# Reads [{file, scripts}], writes the tables. `neutral` stands for the
# keyframe that names no value.
RUN = r"""
const vm = require("node:vm");
const files = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
const out = [], failed = [];
for (const { file, scripts } of files) {
  const add = ({ property, from, to }, at) => out.push({
    file, property, from, to, at: at.map(({ at, expect }) => [at, expect]),
  });
  const nothing = () => {};
  const context = vm.createContext({
    test_interpolation: add, test_no_interpolation: nothing, test_composition: nothing,
    test_not_animatable: nothing, neutralKeyframe: "neutral", test: nothing, setup: nothing,
    assert_equals: nothing, console: { log: nothing },
  });
  try {
    for (const s of scripts) vm.runInContext(s, context, { timeout: 2000 });
  } catch (e) { failed.push(`${file}: ${e?.stack}`); }
}
process.stdout.write(JSON.stringify({ out, failed }));
"""


def fetch(rev, path):
    with urllib.request.urlopen(f"{RAW}/{rev}/{path}", timeout=30) as r:
        return r.read().decode()


def scripts(rev, path):
    """The page's own scripts, without the harness it loads."""
    found = re.findall(r"<script>(.*?)</script>", fetch(rev, path), re.S)
    return {"file": path.removeprefix("css/"), "scripts": found}


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--rev", default=REV, help="the web platform tests' commit")
    rev = p.parse_args().rev
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        pages = list(pool.map(lambda f: scripts(rev, f), FILES))
        licence = fetch(rev, "LICENSE.md")
    run = subprocess.run(["node", "--permission", "-e", RUN], input=json.dumps(pages),
                         capture_output=True, text=True, timeout=60)
    if run.returncode:
        sys.exit(run.stderr)
    found = json.loads(run.stdout)
    if found["failed"]:
        sys.exit("\n".join(found["failed"]))
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / "LICENSE.md").write_text(licence)
    lines = ",\n".join("  " + json.dumps(t, ensure_ascii=False) for t in found["out"])
    (OUT / "interpolation.json").write_text(f'{{"revision": "{rev}", "tests": [\n{lines}\n]}}\n')
    for page in pages:
        print(sum(t["file"] == page["file"] for t in found["out"]), page["file"])


if __name__ == "__main__":
    sys.exit(main())
