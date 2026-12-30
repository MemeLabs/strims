#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""visual.py's verdicts over a fake storybook's pictures."""
import argparse
import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import visual

# Each build's stories: a picture's (width, height, content), or how
# the storybook fails at it.
FAILS, ENDS = "fails", "ends"


def fake(builds):
    """Stands in for `contained`: the storybook "binaries" name `builds`."""

    def run(*cmd, **_):
        cmd = [str(c) for c in cmd]
        if cmd[0] == "timeout":
            cmd = cmd[2:]
        stories = builds.get(cmd[0], {})
        done = lambda code, out, err="": subprocess.CompletedProcess(cmd, code, "".join(f"{x}\n" for x in out), err)  # noqa: E731
        if cmd[1] == "--names":
            return done(0, [n for n in stories if cmd[2] in n])
        if cmd[1] == "--diff":
            return done(0, diff(*map(Path, cmd[2:5])))
        out, light = Path(cmd[2]), "--light" in cmd
        out.mkdir(parents=True, exist_ok=True)
        i, n = map(int, cmd[cmd.index("--shard") + 1].split("/"))
        lines, code = [], 0
        for name in [s for s in stories if cmd[-1] in s][i::n]:
            shot = stories[name]
            if shot == ENDS:
                return done(139, lines, "GLib-CRITICAL\nSegmentation fault")
            if shot == FAILS:
                lines, code = [*lines, f"FAILED {name}: no picture"], 1
                continue
            (out / visual.picture(name)).write_text(json.dumps([*shot, light]))
            lines.append(f"ok {name}")
        return done(code, lines)

    return run


def diff(base, head, out):
    out.mkdir(parents=True, exist_ok=True)
    for f in sorted(head.iterdir()):
        if (base / f.name).exists():
            a, b = (json.loads((d / f.name).read_text()) for d in (base, head))
            changed = 0 if a == b else 50
            if changed:
                (out / f.name).write_text("marked")
            yield json.dumps({"file": f.name, "sizes": [a[:2], b[:2]], "changed": changed, "box": [0, 0, 5, 10],
                              "delta": 9})


class Compare(unittest.TestCase):
    def results(self, base, head, themes=("dark",), only=""):
        builds = {"head": head} | ({} if base is None else {"base": base})
        with tempfile.TemporaryDirectory() as work, mock.patch.object(visual, "contained", fake(builds)):
            return visual.compare({side: side for side in builds}, list(themes), only, Path(work))

    def kinds(self, *args, **kw):
        return {(r["mode"], r["route"].removeprefix("/storybook/")): r["kind"] for r in self.results(*args, **kw)}

    def test_each_kind(self):
        same = (10, 10, "a")
        base = {"A/Same": same, "A/New Look": same, "A/Gone": same, "A/Broke": same, "A/Mended": FAILS}
        head = {"A/Same": same, "A/New Look": (10, 10, "b"), "A/New": same, "A/Broke": FAILS, "A/Mended": same}
        self.assertEqual(self.kinds(base, head), {
            ("dark", "A/Same"): "unchanged", ("dark", "A/New%20Look"): "changed", ("dark", "A/New"): "added",
            ("dark", "A/Gone"): "removed", ("dark", "A/Broke"): "failing", ("dark", "A/Mended"): "failing"})

    def test_a_resized_story_changes_by_its_share_of_both(self):
        [r] = self.results({"A": (10, 10, "a")}, {"A": (5, 20, "a")})
        self.assertEqual((r["kind"], r["sizes"], r["ratio"]), ("changed", [[10, 10], [5, 20]], 0.25))
        self.assertEqual(r["diff"], b"marked")

    def test_themes_and_shards_cover_every_story(self):
        stories = {f"A/{i}": (1, 1, i) for i in range(8)}
        kinds = self.kinds(stories, stories, themes=visual.THEMES)
        self.assertEqual(len(kinds), 16)
        self.assertEqual(set(kinds.values()), {"unchanged"})

    def test_stories_after_a_crash_fail_with_what_it_said(self):
        same = (1, 1, "a")
        head = {"A": same, "B": same, "C": same, "D": ENDS, "E": same, "F": same, "G": same}
        failing = {r["route"][-1]: r["shots"]["head"]["error"] for r in self.results(None, head)
                   if r["kind"] == "failing"}
        self.assertEqual(sorted(failing), ["D", "G"])
        self.assertIn("exited 139", failing["D"])
        self.assertIn("Segmentation fault", failing["D"])

    def test_no_base_adds_every_story(self):
        self.assertEqual(self.kinds(None, {"A": (1, 1, "a")}), {("dark", "A"): "added"})

    def test_a_filter_that_holds_no_story_fails(self):
        with self.assertRaises(visual.Failed):
            self.results({}, {"A": (1, 1, "a")}, only="Z")

    def test_exit_codes(self):
        same = (1, 1, "a")
        cases = {"same": ({"A": same}, {"A": same}), "changed": ({"A": same}, {"A": (1, 1, "b")}),
                 "head fails": ({"A": same}, {"A": FAILS}), "base fails": ({"A": FAILS}, {"A": same})}
        codes = {}
        for name, (base, head) in cases.items():
            rs = self.results(base, head)
            codes[name] = [visual.verdict(rs, argparse.Namespace(fail_on_diff=d, fail_on_error=e))
                           for d, e in ((False, False), (True, False), (False, True))]
        self.assertEqual(codes, {"same": [0, 0, 0], "changed": [0, 1, 0], "head fails": [0, 1, 1],
                                 "base fails": [0, 1, 0]})


if __name__ == "__main__":
    unittest.main()
