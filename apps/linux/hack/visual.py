#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The Linux app's visual regression check: shoots strims-storybook's stories
in REF's build and this checkout's, in hack/dev.sh's container, and reports
the pictures that differ.

    python3 apps/linux/hack/visual.py --compare main

Exits 0 whatever changed unless --fail-on-diff or --fail-on-error says
otherwise, and 2 when it couldn't compare.
"""
import argparse
import concurrent.futures
import fcntl
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.parse
from pathlib import Path

APP = Path(__file__).resolve().parents[1]
ROOT = APP.parents[1]
sys.path.insert(0, str(ROOT / "hack" / "storybook"))
import check  # noqa: E402

WORK = ROOT / "target" / "storybook" / "linux"
THEMES = ("dark", "light")
SHARDS = 3
JOBS = max(2, min(12, (os.cpu_count() or 4) * 3 // 4))
SHOOT_TIMEOUT_S = 300


class Failed(Exception):
    """The check itself failed."""


def contained(*cmd, **kw):
    """Runs a command in the app's container."""
    return subprocess.run([str(APP / "hack" / "dev.sh"), *map(str, cmd)], stdin=subprocess.DEVNULL,
                          text=True, **kw)


def build(src, target):
    """The storybook of the checkout at `src`, built in `target`."""
    env = os.environ | {"NETWORK": os.environ.get("NETWORK", "bridge")}
    res = contained("env", "CARGO_PROFILE_DEV_DEBUG=0", "sh", "-c", 'cd "$0" && exec cargo "$@"', src / "apps" / "linux",
                    "build", "--locked", "--bin", "strims-storybook", "--target-dir", target,
                    env=env, stdout=sys.stderr)
    if res.returncode:
        raise Failed(f"{src} didn't build")
    return target / "debug" / "strims-storybook"


def build_base(sha):
    """The storybook of commit `sha`, or None if it has none to compare. Its
    checkout stays, one for whichever commit was last the base: stories read
    fixtures from it, and the next one builds from what it left."""
    has = subprocess.run(["git", "cat-file", "-e", f"{sha}:apps/linux/hack/visual.py"], cwd=ROOT,
                         stderr=subprocess.DEVNULL)
    if has.returncode:
        return None
    src, target, record = WORK / "base" / "src", WORK / "base" / "target", WORK / "base" / "built"
    binary = target / "debug" / "strims-storybook"
    if (src / ".git").exists() and binary.exists() and record.exists() and record.read_text() == sha:
        return binary
    record.unlink(missing_ok=True)
    try:
        if (src / ".git").exists():
            check.git("checkout", "--force", "--detach", sha, cwd=src)
        else:
            check.git("worktree", "add", "--force", "--detach", str(src), sha)
    except RuntimeError as e:
        raise Failed(f"the base's checkout: {e}") from e
    # Pnpm would take it for a package of this checkout's.
    (src / "package.json").unlink(missing_ok=True)
    binary = build(src, target)
    record.write_text(sha)
    return binary


def names(binary, only):
    res = contained(binary, "--names", only, stdout=subprocess.PIPE)
    if res.returncode:
        raise Failed(f"{binary} didn't list its stories")
    return res.stdout.splitlines()


def picture(name):
    """The file --shoot saves a story in."""
    return name.replace("/", "__").replace(" ", "_") + ".png"


def shoot(binary, stories, theme, shard, only, out):
    """Shoots a shard of `stories`: {name: its shot, as check.py's report has it}."""
    start = time.monotonic()
    light = ["--light"] if theme == "light" else []
    try:
        res = contained("timeout", SHOOT_TIMEOUT_S, binary, "--shoot", out, *light,
                        "--shard", f"{shard}/{SHARDS}", only, capture_output=True)
    except OSError as e:
        raise Failed(f"the container: {e}") from e
    said = {}
    for line in res.stdout.splitlines():
        status, _, rest = line.partition(" ")
        name, _, why = rest.partition(": ")
        said[name] = (status, why)
    mine = stories[shard::SHARDS]
    took = (time.monotonic() - start) / max(1, len(mine))
    shots = {}
    for name in mine:
        status, why = said.get(name, ("FAILED", None))
        if why is None:
            last = (res.stderr.strip().splitlines() or [""])[-1]
            why = f"the storybook exited {res.returncode} before its picture: {last}"
        ok = status in ("ok", "unstable")
        shots[name] = {"status": "ok" if ok else "FAIL", "error": None if ok else why, "errors": [] if ok else [why],
                       "png": (out / picture(name)).read_bytes() if ok else None, "time": took,
                       "unstable": status == "unstable"}
    return shots


def diffs(binary, base, head, out):
    """{file: --diff's line} of the pictures in both directories."""
    if not (base.is_dir() and head.is_dir()):
        return {}
    res = contained(binary, "--diff", base, head, out, capture_output=True)
    if res.returncode:
        raise Failed(f"--diff: {res.stderr.strip()}")
    return {d["file"]: d for d in map(json.loads, res.stdout.splitlines())}


def classify(theme, base, head, found, marked):
    """check.py's results for a theme, from each build's shots, the diffs
    `found` between them and the directory `marked` that shows them."""
    results = []
    for name in [*head, *(n for n in base if n not in head)]:
        shots = {side: s[name] for side, s in (("base", base), ("head", head)) if name in s}
        r = {"mode": theme, "route": "/storybook/" + urllib.parse.quote(name), "shots": shots,
             "time": sum(s["time"] for s in shots.values())}
        d = found.get(picture(name))
        if any(s["status"] != "ok" for s in shots.values()):
            r["kind"] = "failing"
        elif len(shots) == 1:
            r["kind"] = "added" if "head" in shots else "removed"
        elif d is None:
            raise Failed(f"{name} ({theme}) wasn't compared")
        elif d["changed"]:
            w, h = (max(side) for side in zip(*d["sizes"], strict=True))
            r |= {"kind": "changed", "changed": d["changed"], "ratio": d["changed"] / (w * h), "sizes": d["sizes"],
                  "box": d["box"], "delta": d["delta"], "diff": (marked / picture(name)).read_bytes()}
        else:
            r["kind"] = "unchanged"
        results.append(r)
    return results


def compare(binaries, themes, only, work):
    """The results of every theme's stories in both builds; `binaries` lacks
    a base there is nothing to compare with."""
    stories = {side: names(binary, only) for side, binary in binaries.items()}
    if not stories["head"]:
        raise Failed(f"no story's name holds {only!r}")
    with concurrent.futures.ThreadPoolExecutor(JOBS) as pool:
        jobs = {(theme, side, i): pool.submit(shoot, binary, stories[side], theme, i, only, work / theme / side)
                for theme in themes for side, binary in binaries.items() for i in range(SHARDS)}
        shards = {k: job.result() for k, job in jobs.items()}
    results = []
    for theme in themes:
        base, head = ({n: s for i in range(SHARDS) for n, s in shards.get((theme, side, i), {}).items()}
                      for side in ("base", "head"))
        marked = work / theme / "diff"
        found = diffs(binaries["head"], work / theme / "base", work / theme / "head", marked)
        results += classify(theme, base, head, found, marked)
    return results


def verdict(results, args):
    if args.fail_on_error and check.head_failures(results):
        return 1
    return 1 if args.fail_on_diff and any(r["kind"] not in ("unchanged", "identical") for r in results) else 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--compare", metavar="REF", required=True, help="the commit whose build is the base")
    ap.add_argument("--only", metavar="TEXT", default="", help="the stories whose names hold TEXT")
    ap.add_argument("--theme", choices=THEMES, help="one theme (default both)")
    ap.add_argument("--report", metavar="DIR", help="the report's directory (default under target/storybook/linux/compare)")
    ap.add_argument("--summary", metavar="FILE", help="append the outcome to FILE in Markdown (a CI step summary)")
    ap.add_argument("--fail-on-diff", action="store_true", help="exit 1 when any story differs")
    ap.add_argument("--fail-on-error", action="store_true", help="exit 1 when a story fails in this checkout")
    args = ap.parse_args(argv)
    start = time.monotonic()
    themes = [args.theme] if args.theme else list(THEMES)
    sha, head = check.resolve(args.compare), check.git("rev-parse", "HEAD")
    WORK.joinpath("base").mkdir(parents=True, exist_ok=True)
    try:
        # Held to the end: another run would move the base's checkout.
        with open(WORK / "base" / "lock", "w") as lock, tempfile.TemporaryDirectory(dir=WORK, prefix="run-") as work:
            fcntl.flock(lock, fcntl.LOCK_EX)
            binaries = {"head": build(ROOT, APP / "target" / "visual")}
            base = build_base(sha)
            note = "each story shot until two pictures in a row match"
            if base:
                binaries["base"] = base
            else:
                note = f"{sha[:12]} has no native stories to compare with; " + note
                print(f"visual: {note}", file=sys.stderr)
            results = compare(binaries, themes, args.only, Path(work))
    except Failed as e:
        print(f"visual: {e}", file=sys.stderr)
        return 2
    elapsed = time.monotonic() - start
    # What check.py's report reads of its own options.
    shown = argparse.Namespace(compare=args.compare, note=note, tolerance=0, settle=700, leaks=False, navigate=False,
                               scope=None, no_scope=False, holes=[], missing=[])
    builds = (check.Build("head", "", head, "frames"), check.Build("base", "", sha, "frames"))
    out = Path(args.report) if args.report else WORK / "compare" / f"{sha[:12]}-{head[:12]}"
    report = check.write_report(out.resolve(), results, builds, themes, shown, elapsed)
    if args.summary:
        with open(args.summary, "a") as f:
            f.write(check.summary_markdown(results, builds, themes, report, elapsed, shown)
                    .replace("### Storybook:", "### Linux storybook:", 1))
    for r in results:
        if r["kind"] != "unchanged":
            why = f" {100 * r['ratio']:.2f}%" if r["kind"] == "changed" else ""
            why += "".join(f": {side}: {s['error']}" for side, s in r["shots"].items() if s["error"])
            print(f"{r['kind']:9} {r['mode']:5} {urllib.parse.unquote(r['route'].removeprefix('/storybook/'))}{why}")
        for side, s in r["shots"].items():
            if s["unstable"]:
                print(f"unstable  {r['mode']:5} {r['route'].removeprefix('/storybook/')} ({side})")
    counts = {k: sum(r["kind"] == k for r in results) for k in ("changed", "added", "removed", "failing", "unchanged")}
    print(", ".join(f"{v} {k}" for k, v in counts.items()) + f" in {elapsed:.0f} s: {report}")
    return verdict(results, args)


if __name__ == "__main__":
    sys.exit(main())
