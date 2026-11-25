# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""test_run.py over a fake bench and a fake clock: TEST's conditions and
nothing else, a TEST in calls that each stop inside their limit and resume
where the last stopped (a cell cut short or left half-written runs again,
from nothing, and a check a killed start left is removed), the drivers'
order kept across calls, the run-once refusal, for a DIR and for the
repository (the record in its shared git directory: no start again once
scored, a torn or invalid line stopping every call), a resume refused
other weights, another binary or another DIR, a copy neither run nor
scored, the scoring record written before any score, a call failed by a
binary rebuilt under it, the weights check that starts nothing, a restart
on a rebuilt bench (the whole TEST run again from nothing, its record and
the cells it discarded, a lost test.json taking the restart's binary, a
symlinked runs/ set aside as a link, a restart killed after its record
refused by every resume and finished by a restart, one killed before it
leaving the TEST on its binary) and its refusals (once anything is scored,
in DIR or by the record, once every cell is in, other weights or the same
bytes at another path, other snapshots, another DIR or none started, a
binary the records hold, no reason, weights the new bench refuses, runs/
or staging/ that can't be set aside), each changing nothing, and the
summary of score.py's output (testdata/score-test-*.txt, captured from a
sweep of steady, byzantine and byzclean over tcp and cable at the sample
seed, driven by main and two sanity-weight files, hand and trained), each
score.py call over its scope's cells (the fake answers with the captured
rows of those cells alone, their n telling the transports apart, and the
byzantine sensitivity only beside byzclean); and the real Bench's score.py
calls side by side, cut at their deadline.

  python3 hack/looped-meter/tests/test_test_run.py
"""

import contextlib
import fcntl
import io
import json
import math
import os
import shutil
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
TOOLS = HERE.parent
sys.path.insert(0, str(TOOLS))
sys.path.insert(0, str(HERE))

import dev_run  # noqa: E402
import test_run  # noqa: E402
from test_dev_run import flags, seeds  # noqa: E402

TEXTS = {dv: (HERE / "testdata" / f"score-test-{dv.replace(':', '_')}.txt").read_text() for dv in ("main", "looped:hand", "looped:trained")}
DEV_SEEDS = set(range(1, 9))


def conditions(args):
    """(class, transport, bucket, seed) for every run of a bench call."""
    f = flags(args)
    return [
        (c, t, b, s)
        for c in f["--classes"].split(",")
        for t in f["--transports"].split(",")
        for b in f["--buckets"].split(",")
        for s in seeds(f["--seeds"])
    ]


def logged(driver):
    return "looped:" + Path(driver[7:]).stem if driver.startswith("looped:") else driver


def pooled_n(transports):
    """The n the fake score.py gives a row pooling `transports`' cells:
    10**i for each, i its index in TEST's transports (tcp 1, chromium 10,
    firefox 100, str0m 1000)."""
    return sum(10 ** test_run.TRANSPORTS.index(t) for t in set(transports))


def fake_score(text, cells):
    """score.py's output over `cells` as the fake gives it: the captured
    `text`'s rows of the cells' class-buckets alone, each row's n
    pooled_n of its cells' transports, and the byzantine sensitivity (its
    n the byzantine cells') only where byzantine and byzclean are both
    among the cells, as score.py pairs them."""
    parsed = [c.split("-") for c in cells]
    rows = {}
    for c, t, _, b in parsed:
        rows.setdefault(f"{c}-{b}", []).append(t)
    classes = {c for c, *_ in parsed}
    paired = {"byzantine", "byzclean"} <= classes
    out, table, n_end = [], None, None
    for line in text.splitlines():
        if line.startswith(("tracking against", "closed loop")):
            table, n_end = "rows", None
        elif line.startswith("byzantine sensitivity"):
            table = "sensitivity" if paired else "dropped"
        elif table == "rows" and line.strip():
            h = dev_run.HEADER.match(line)
            if h:
                n_end = h.end()
            else:
                name, row = line[: n_end - 4].split()
                if row not in rows:
                    continue
                line = f"{line[: n_end - 4]}{pooled_n(rows[row]):>4}{line[n_end:]}"
        elif table == "sensitivity" and line.strip():
            m = dev_run.SENS.match(line)
            line = f"{m.group(1):<16}{pooled_n(t for c, t, _, _ in parsed if c == 'byzantine'):>4}{line[m.end(2):]}"
        if table == "dropped":
            continue
        out.append(line)
    return "\n".join(out) + "\n"


class Clock:
    def __init__(self):
        self.t = 1000.0

    def __call__(self):
        return self.t


class FakeBench:
    """meter_bench and score.py on a fake clock: a cell's call takes
    `slow.get(cell, 10)` seconds, and past its limit stops at the limit
    with its first seed's runs half written; the check fails with
    fail="check"; swap=(k, sha) rebuilds the binary as `sha` during the
    k-th cell's call. Scoring takes a second a call and answers with
    fake_score of its driver's captured output over its --cells; with
    noscore, it finishes none."""

    def __init__(self, clock, slow=None, fail=None, sha="b" * 64, swap=None, noscore=False):
        self.clock = clock
        self.noscore = noscore
        self.slow = slow or {}
        self.fail = fail
        self.sha = sha
        self.swap = swap
        self.builds, self.calls, self.scored = [], [], []
        self.cells = {}

    def build(self, limit):
        self.builds.append(limit)
        return "meter_bench"

    def sha256(self):
        return self.sha

    def call(self, args, limit):
        self.calls.append(list(args))
        f = flags(args)
        out = Path(f["--out"])
        if f["--threads"] == "1":
            if self.fail == "check":
                weights = f["--meters"].split(",")[0].removeprefix("looped:")
                return 1, f"failed {out}/steady-tcp-state-cable/s1001/main: {weights}: the net's meta.schema is missing\n"
            return 0, "1 runs on 1 threads\n"
        conds = conditions(args)
        names = {dev_run.cell(c, t, b) for c, t, b, _ in conds}
        took = max(self.slow.get(n, 10.0) for n in names)
        drivers = [logged(d) for d in f["--drivers"].split(",")]
        if took > limit:
            self.clock.t += limit
            c, t, b, s = conds[0]
            run = out / dev_run.cell(c, t, b) / f"s{s}" / drivers[0]
            run.mkdir(parents=True, exist_ok=True)
            (run / "condition.json").write_text("{}")
            (run / "node-0.jsonl").write_text('{"ev":"m","t":0}\n')
            return None, ""
        self.clock.t += took
        if self.swap and len(self.bench_calls()) == self.swap[0]:
            self.sha = self.swap[1]
        for c, t, b, s in conds:
            for dv in drivers:
                run = out / dev_run.cell(c, t, b) / f"s{s}" / dv
                run.mkdir(parents=True, exist_ok=True)
                (run / "condition.json").write_text("{}")
                (run / "node-0.jsonl").write_text('{"ev":"m","t":0}\n{"ev":"truth","t":1,"cap":1}\n')
        return 0, f"{len(conds) * len(drivers)} runs on 14 threads\n"

    def score_many(self, jobs, deadline, threads):
        done = {}
        for key, argv in [] if self.noscore else jobs:
            if self.clock.t >= deadline:
                break
            self.clock.t += 1.0
            self.scored.append(key)
            cells = argv[argv.index("--cells") + 1].split(",")
            self.cells[key] = cells
            done[key] = fake_score(TEXTS[argv[argv.index("--drivers") + 1]], cells)
        return done

    def score_one(self, argv, limit):
        self.scored.append(argv)
        return 0, ""

    def bench_calls(self):
        """The cells' calls, not the check's."""
        return [a for a in self.calls if flags(a)["--threads"] != "1"]


class Case(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.tmp = Path(d.name)
        self.clock = Clock()
        self.out = self.tmp / "test"
        self.state = self.tmp / "git" / "looped-meter"
        self.files = {}
        for name in ("hand", "trained"):
            p = self.tmp / "src" / f"{name}-weights.json"
            p.parent.mkdir(exist_ok=True)
            p.write_text(json.dumps({"format": "strims-looped/1", "name": name}))
            self.files[name] = p

    def cli(self, argv, bench=None, limit=test_run.CALL_LIMIT):
        bench = bench or FakeBench(self.clock)
        out, err = io.StringIO(), io.StringIO()
        t = test_run.Test(bench=bench, out=out, repo=self.tmp, clock=self.clock, limit=limit, threads=14, state=self.state)
        with contextlib.redirect_stderr(err):
            code = test_run.main(argv, test=t)
        return code, out.getvalue(), err.getvalue(), bench

    def looped(self, *names):
        args = []
        for n in names or ("hand",):
            args += ["--looped", f"{n}={self.files[n]}"]
        return args

    def run_cli(self, *names, bench=None, limit=test_run.CALL_LIMIT, out=None):
        return self.cli(["run", *self.looped(*names), "--out", str(out or self.out)], bench, limit)

    def records(self):
        p = self.state / "test.jsonl"
        return [json.loads(line) for line in p.read_text().splitlines()] if p.exists() else []

    def read_test(self):
        return json.loads((self.out / "test.json").read_text())

    def complete(self, *names, bench=None):
        """Calls `run` until it finishes: the calls' exit codes."""
        codes = []
        for _ in range(10):
            code, _, err, _ = self.run_cli(*names, bench=bench)
            codes.append(code)
            if code != test_run.UNFINISHED:
                self.assertEqual(code, 0, err)
                return codes
        self.fail(f"no end after {codes}")


class Conditions(Case):
    def test_the_grid_is_tests_and_fixed(self):
        cs = test_run.cells()
        self.assertEqual(len(cs), 15 * 4 * 3)
        self.assertEqual(len({c[3] for c in cs}), 180)
        self.assertEqual(list(test_run.SEEDS), list(range(101, 133)))
        self.assertEqual(set(test_run.CLASSES), set(dev_run.PHASES["hostile"]))
        self.assertEqual(test_run.TRANSPORTS, ("tcp", "chromium", "firefox", "str0m"))
        self.assertEqual(test_run.BUCKETS, ("cable", "dsl", "powerboost"))
        self.assertNotIn(test_run.SAMPLE_SEED, set(test_run.SEEDS) | DEV_SEEDS)
        self.assertEqual(len(test_run.rows()), 45)

    def test_a_whole_test_runs_tests_conditions_alone(self):
        bench = FakeBench(self.clock)
        self.complete("hand", "trained", bench=bench)
        runs = set()
        for args in bench.bench_calls():
            f = flags(args)
            self.assertEqual(f["--have"], "off")
            self.assertEqual(f["--drivers"].split(",")[0], "main")
            self.assertEqual([logged(d) for d in f["--drivers"].split(",")], ["main", "looped:hand", "looped:trained"])
            self.assertEqual(
                [logged(m) for m in f["--meters"].split(",")],
                ["main", "main-known", "oracle", "gcc", "train-pool", "looped:hand", "looped:trained"],
            )
            runs.update(conditions(args))
        grid = {(c, t, b, s) for c, t, b, _ in test_run.cells() for s in test_run.SEEDS}
        self.assertEqual(runs, grid)
        self.assertEqual(self.read_test()["runs"], 180 * 32 * 3)
        # The check alone reads another seed, and nothing reads DEV's.
        (check,) = [a for a in bench.calls if flags(a)["--threads"] == "1"]
        self.assertEqual({s for *_, s in conditions(check)}, {test_run.SAMPLE_SEED})

    def test_each_score_call_reads_its_scopes_cells(self):
        keys = test_run.score_keys(["hand"])
        self.assertEqual(len(keys), len(test_run.SCOPES) * len(test_run.GROUPS) * 2)
        groups = {frozenset(g) for g in test_run.GROUPS}
        for key, scope, cs, dv in keys:
            self.assertTrue(key.startswith(f"{scope}/"), key)
            ts = test_run.TRANSPORTS if scope == "all" else (scope,)
            classes = {c.split("-")[0] for c in cs}
            self.assertIn(frozenset(classes), groups, key)
            self.assertEqual(sorted(cs), sorted(dev_run.cell(c, t, b) for c in classes for t in ts for b in test_run.BUCKETS), key)
            # byzantine is scored beside byzclean, in one call, or not at all.
            self.assertEqual("byzantine" in classes, "byzclean" in classes, key)
        paired = [k for k, _, cs, _ in keys if {c.split("-")[0] for c in cs} == {"byzantine", "byzclean"}]
        self.assertEqual(len(paired), len(test_run.SCOPES) * 2)

    def test_the_sample_reads_the_sample_seed_alone(self):
        bench = FakeBench(self.clock)
        code, out, err, _ = self.cli(["plan", *self.looped("hand", "trained")], bench)
        self.assertEqual(code, 0, err)
        (args,) = bench.calls
        conds = conditions(args)
        self.assertEqual({s for *_, s in conds}, {test_run.SAMPLE_SEED})
        self.assertEqual({(c, t, b) for c, t, b, _ in conds}, {c[:3] for c in test_run.cells()})
        self.assertIn("180 cells (class × transport × bucket, have off) × 32 seeds (101-132) × 3 drivers = 17280 runs", out)
        self.assertIn("540 of 540 runs", out)
        self.assertIn("estimate:", out)
        self.assertEqual(len(bench.scored), 1)
        # The sample is gone.
        self.assertEqual(list((self.tmp / "target" / "looped-meter").glob("test-sample-*")), [])


class Calls(Case):
    def test_a_test_runs_in_calls_each_inside_its_limit(self):
        bench = FakeBench(self.clock)
        starts = []
        codes = []
        for _ in range(5):
            starts.append(self.clock.t)
            code, out, err, _ = self.run_cli(bench=bench)
            codes.append(code)
            self.assertLessEqual(self.clock.t - starts[-1], test_run.CALL_LIMIT, out)
            if code == 0:
                break
            self.assertEqual(code, test_run.UNFINISHED, err)
            self.assertIn("call `run` again with the same arguments", out)
        # 83 cells of 10 s fit a call of 840 s (each started with 12.5 s
        # left), so three calls, the last scoring.
        self.assertEqual(codes, [3, 3, 0])
        calls = self.read_test()["calls"]
        self.assertEqual([(c["cells_before"], c["cells_after"]) for c in calls], [(0, 83), (83, 166), (166, 180)])
        # No cell ran twice.
        cells = [dev_run.cell(*conditions(a)[0][:3]) for a in bench.bench_calls()]
        self.assertEqual(sorted(cells), sorted(c[3] for c in test_run.cells()))
        lines = (self.out / "cells.jsonl").read_text().splitlines()
        self.assertEqual(len(lines), 180)
        self.assertTrue((self.out / "summary.json").exists())
        self.assertFalse((self.out / "staging").exists())
        self.assertEqual(bench.builds, [test_run.FRESH_LIMIT] * 3)

    def test_the_drivers_keep_the_order_first_given(self):
        bench = FakeBench(self.clock)
        code, _, err, _ = self.run_cli("trained", "hand", bench=bench, limit=300)
        self.assertEqual(code, 3, err)
        # Resumed with the files given the other way round: the first order.
        self.complete("hand", "trained", bench=bench)
        order = ["main", "looped:trained", "looped:hand"]
        self.assertGreater(len(bench.bench_calls()), 1)
        for args in bench.bench_calls():
            f = flags(args)
            self.assertEqual([logged(d) for d in f["--drivers"].split(",")], order)
            self.assertEqual([logged(m) for m in f["--meters"].split(",")][-2:], order[1:])
        t = self.read_test()
        self.assertEqual(t["drivers"], order)
        self.assertEqual(t["meters"][-2:], order[1:])
        self.assertEqual(list(t["looped"]), ["trained", "hand"])
        s = json.loads((self.out / "summary.json").read_text())
        self.assertEqual(list(s["headline"])[-2:], order[1:])
        self.assertEqual(list(s["rows"][0]["loop"]), order)
        self.assertEqual(list(s["rows"][0]["tracking"]["main"])[-2:], order[1:])

    def test_a_binary_rebuilt_under_a_call_fails_it(self):
        bench = FakeBench(self.clock, swap=(3, "c" * 64))
        code, _, err, _ = self.run_cli(bench=bench)
        self.assertEqual(code, 1)
        self.assertIn(f"{test_run.cells()[2][3]}: meter_bench changed during the call (cccccccccccc, the TEST's is bbbbbbbbbbbb)", err)
        self.assertEqual(sorted(p.name for p in (self.out / "runs").iterdir()), sorted(c[3] for c in test_run.cells()[:2]))
        self.assertFalse((self.out / "staging").exists())
        self.assertEqual(self.read_test()["calls"][-1]["cells_after"], 2)
        # The next call refuses the new binary outright.
        code, _, err, bench = self.run_cli(bench=FakeBench(self.clock, sha="c" * 64))
        self.assertEqual(code, 1)
        self.assertIn("a TEST is one binary", err)
        self.assertEqual(bench.calls, [])

    def test_a_check_a_killed_start_left_is_removed(self):
        # What a call killed during its start's check leaves: a check-*/
        # and no test.json.
        left = self.out / "check-x1y2" / "runs" / "steady-tcp-state-cable"
        left.mkdir(parents=True)
        (left / "node-0.jsonl").write_text("{")
        code, _, err, _ = self.run_cli()
        self.assertEqual(code, 3, err)
        self.assertEqual(list(self.out.glob("check-*")), [])
        self.assertTrue((self.out / "test.json").exists())

    def test_a_cell_cut_short_runs_again_from_nothing(self):
        slow = test_run.cells()[50][3]
        bench = FakeBench(self.clock, slow={slow: 600.0})
        code, out, _, _ = self.run_cli(bench=bench)
        self.assertEqual(code, 3)
        self.assertIn(f"{slow}: ran past the call's", out)
        self.assertFalse((self.out / "runs" / slow).exists())
        self.assertFalse((self.out / "staging").exists())
        self.assertEqual(len(list((self.out / "runs").iterdir())), 50)
        self.complete(bench=bench)
        cells = [dev_run.cell(*conditions(a)[0][:3]) for a in bench.bench_calls()]
        self.assertEqual(cells.count(slow), 2)
        self.assertEqual(len(cells), 181)
        for s in test_run.SEEDS:
            for dv in ("main", "looped:hand"):
                self.assertTrue(test_run.closed(self.out / "runs" / slow / f"s{s}" / dv))

    def test_a_call_killed_outright_leaves_nothing_half_written(self):
        # What a call killed by SIGKILL leaves: a half-written cell in staging.
        code, _, _, bench = self.run_cli(bench=FakeBench(self.clock, slow={test_run.cells()[2][3]: 600.0}))
        self.assertEqual(code, 3)
        half = self.out / "staging" / "x-tcp-state-cable" / "s101" / "main"
        half.mkdir(parents=True)
        (half / "node-0.jsonl").write_text("{")
        self.complete(bench=bench)
        self.assertFalse((self.out / "staging").exists())
        self.assertFalse((self.out / "runs" / "x-tcp-state-cable").exists())

    def test_a_cell_longer_than_a_call_is_refused(self):
        bench = FakeBench(self.clock, slow={test_run.cells()[0][3]: 2000.0})
        code, _, err, _ = self.run_cli(bench=bench)
        self.assertEqual(code, 1)
        self.assertIn("a cell must fit one call of `run`", err)

    def test_a_cell_starts_only_where_the_median_fits(self):
        bench = FakeBench(self.clock, slow={c[3]: 100.0 for c in test_run.cells()})
        code, out, _, _ = self.run_cli(bench=bench, limit=500)
        # 100 s cells, 125 s with the margin: four fit 500 s (the fifth
        # would start with 100 s left).
        self.assertEqual(code, 3)
        self.assertEqual(len(bench.bench_calls()), 4)
        self.assertIn("the next (~100 s) doesn't fit the 100 s left", out)

    def test_scoring_cut_short_goes_on_next_call(self):
        bench = FakeBench(self.clock, slow={c[3]: 4.0 for c in test_run.cells()})
        # 180 cells of 4 s leave 120 s of an 840 s call: 120 of the 140
        # score.py calls.
        code, out, _, _ = self.run_cli(bench=bench)
        self.assertEqual(code, 3)
        self.assertIn("scoring to finish", out)
        self.assertEqual(len(list((self.out / "scores").rglob("*.txt"))), 120)
        self.assertFalse((self.out / "summary.json").exists())
        code, _, _, _ = self.run_cli(bench=bench)
        self.assertEqual(code, 0)
        self.assertEqual(len(bench.scored), 140)
        self.assertEqual(len(set(bench.scored)), 140)


class Once(Case):
    def test_a_completed_test_refuses_to_run_again(self):
        self.complete()
        summary = (self.out / "summary.json").read_bytes()
        bench = FakeBench(self.clock)
        code, _, err, _ = self.run_cli(bench=bench)
        self.assertEqual(code, 1)
        self.assertIn("holds a completed TEST (summary.json): TEST runs once", err)
        self.assertEqual((bench.builds, bench.calls, bench.scored), ([], [], []))
        self.assertEqual((self.out / "summary.json").read_bytes(), summary)
        # Other weights, too.
        code, _, err, _ = self.run_cli("trained", bench=bench)
        self.assertEqual(code, 1)
        self.assertIn("TEST runs once", err)

    def test_a_start_elsewhere_is_refused(self):
        code, _, _, _ = self.run_cli()
        self.assertEqual(code, 3)
        other = self.tmp / "other"
        for names in (("hand",), ("trained",)):
            code, _, err, bench = self.run_cli(*names, out=other)
            self.assertEqual(code, 1)
            self.assertIn(f"this repository's TEST started in {self.out.resolve()}", err)
            self.assertIn("TEST runs once, and only that DIR resumes", err)
            self.assertEqual((bench.builds, bench.calls), ([], []))
            self.assertFalse(other.exists())
        # The recorded DIR resumes; once it is complete, elsewhere is
        # still refused.
        self.complete()
        code, _, err, _ = self.run_cli(out=other)
        self.assertEqual(code, 1)
        self.assertIn("TEST runs once", err)
        self.assertEqual([test_run.kind(r) for r in self.records()], ["start", "scoring"])

    def test_the_start_is_recorded_for_the_repository(self):
        code, _, err, _ = self.run_cli("hand", "trained")
        self.assertEqual(code, 3, err)
        (start,) = self.records()
        self.assertEqual(start["dir"], str(self.out.resolve()))
        self.assertEqual(list(start["looped"].items()), [(n, test_run.sha256_file(self.files[n])) for n in ("hand", "trained")])
        self.assertEqual(start["bench_sha256"], "b" * 64)
        for k in ("time", "commit", "dirty"):
            self.assertIn(k, start)
        # By default the record is where dev_run.py's ledger is: the
        # repository's shared git directory.
        t = test_run.Test(bench=FakeBench(self.clock), repo=dev_run.REPO)
        self.assertEqual(t.state_dir(), dev_run.state_root(dev_run.REPO))

    def test_a_lost_test_json_restarts_the_recorded_test_alone(self):
        code, _, _, _ = self.run_cli()
        self.assertEqual(code, 3)
        (self.out / "test.json").unlink()
        code, _, err, bench = self.run_cli("hand", "trained")
        self.assertEqual(code, 1)
        self.assertIn("on other weights", err)
        self.assertEqual(bench.calls, [])
        code, _, err, bench = self.run_cli(bench=FakeBench(self.clock, sha="c" * 64))
        self.assertEqual(code, 1)
        self.assertIn("a TEST is one binary", err)
        self.assertEqual(bench.calls, [])
        # Its own files and binary start it again, a second start recorded.
        code, _, err, _ = self.run_cli()
        self.assertEqual(code, 3, err)
        self.assertEqual([s["dir"] for s in self.records()], [str(self.out.resolve())] * 2)

    def test_a_dir_deleted_once_scored_starts_nothing_again(self):
        bench = FakeBench(self.clock, slow={c[3]: 4.0 for c in test_run.cells()})
        code, out, _, _ = self.run_cli(bench=bench)
        self.assertEqual(code, 3)
        self.assertIn("scoring to finish", out)
        shutil.rmtree(self.out)
        for call, needle in (
            (self.run_cli, "and was scored at"),
            (lambda: self.cli(["run", "--restart", "x", *self.looped(), "--out", str(self.out)], FakeBench(self.clock, sha="c" * 64)), "holds no test.json"),
        ):
            code, _, err, b = call()
            self.assertEqual(code, 1, err)
            self.assertIn(needle, err)
            self.assertEqual((b.builds, b.calls), ([], []))
            self.assertFalse(self.out.exists())
        self.assertEqual([test_run.kind(r) for r in self.records()], ["start", "scoring"])

    def test_a_torn_record_stops_every_call_naming_its_line(self):
        code, _, _, _ = self.run_cli()
        self.assertEqual(code, 3)
        record = self.state / "test.jsonl"
        good = record.read_text()
        other = self.tmp / "other"
        calls = (
            self.run_cli,
            lambda: self.run_cli(out=other),
            lambda: self.cli(["run", "--restart", "x", *self.looped(), "--out", str(self.out)], FakeBench(self.clock, sha="c" * 64)),
            lambda: self.cli(["score", str(self.out)]),
        )
        for line, why in (
            ('{"time": "2026-11-25T00:00:00+00:00", "restart": "x", "dir"', "Expecting"),
            ('{"time": "2026-11-25T00:00:00+00:00", "restart": "x"}', "not a start, restart or scoring record"),
            ("[]", "not a start, restart or scoring record"),
        ):
            record.write_text(good + line)
            for call in calls:
                code, _, err, b = call()
                self.assertEqual(code, 1, err)
                self.assertIn(f"{record}:2: a torn or invalid line ({why}", err)
                self.assertEqual(b.calls, [])
            self.assertEqual(record.read_text(), good + line)
        record.write_text(good.replace('"dir"', '"scoring": "run", "dir"'))
        code, _, err, _ = self.run_cli()
        self.assertEqual(code, 1, err)
        self.assertIn(f"{record}:1: a torn or invalid line (the first record isn't a start)", err)

    def test_a_resume_refuses_other_weights(self):
        code, _, _, bench = self.run_cli()
        self.assertEqual(code, 3)
        self.files["hand"].write_text("{}")
        code, _, err, bench = self.run_cli()
        self.assertEqual(code, 1)
        self.assertIn("holds a TEST of other weights", err)
        self.assertEqual(bench.calls, [])
        code, _, err, _ = self.run_cli("hand", "trained")
        self.assertEqual(code, 1)
        self.assertIn("holds a TEST of other weights", err)

    def test_a_resume_refuses_another_binary(self):
        code, _, _, _ = self.run_cli()
        self.assertEqual(code, 3)
        bench = FakeBench(self.clock, sha="c" * 64)
        code, _, err, _ = self.run_cli(bench=bench)
        self.assertEqual(code, 1)
        self.assertIn("a TEST is one binary", err)
        self.assertEqual(bench.calls, [])

    def test_weights_the_bench_refuses_start_nothing(self):
        code, _, err, bench = self.run_cli(bench=FakeBench(self.clock, fail="check"))
        self.assertEqual(code, 1)
        self.assertIn("the bench refused the weights (nothing started)", err)
        self.assertIn("meta.schema is missing", err)
        self.assertFalse((self.out / "test.json").exists())
        self.assertFalse((self.out / "runs").exists())
        self.assertEqual(bench.bench_calls(), [])
        self.assertEqual(self.records(), [])
        self.assertEqual(list(self.out.glob("check-*")), [])
        code, _, err, _ = self.run_cli()
        self.assertEqual(code, 3)
        self.assertEqual(len(self.records()), 1)

    def test_the_snapshot_and_provenance_are_recorded(self):
        self.complete("hand", "trained")
        t = self.read_test()
        for n in ("hand", "trained"):
            self.assertEqual(t["looped"][n]["source"], str(self.files[n].resolve()))
            self.assertEqual(t["looped"][n]["sha256"], test_run.sha256_file(self.files[n]))
            self.assertEqual((self.out / "weights" / f"{n}.json").read_bytes(), self.files[n].read_bytes())
        self.assertEqual(t["bench_sha256"], "b" * 64)
        self.assertIn("commit", t)
        self.assertIn("dirty", t)
        self.assertTrue(all("commit" in c and "wall" in c for c in t["calls"]))

    def test_names_are_checked(self):
        hand = self.files["hand"]
        for bad in (f"={hand}", f"toolongname={hand}", f"ha d={hand}", f"a.b={hand}", "hand", "hand=", f"hand={hand}.missing"):
            code, _, err, bench = self.cli(["run", "--looped", bad, "--out", str(self.out)])
            self.assertEqual(code, 1, bad)
            self.assertEqual(bench.calls, [], bad)
        code, _, err, _ = self.cli(["run", *self.looped("hand", "hand"), "--out", str(self.out)])
        self.assertIn("named twice", err)
        self.assertFalse(self.out.exists())


class Restart(Case):
    REASON = "loss-str0m-state-cable hangs: a lost first chunk"

    def restart_cli(self, *names, bench=None, out=None, reason=REASON, limit=test_run.CALL_LIMIT):
        argv = ["run", "--restart", reason, *self.looped(*names), "--out", str(out or self.out)]
        return self.cli(argv, bench, limit)

    def tree(self):
        """Every file under DIR and the record: {path: bytes}."""
        files = {p: p.read_bytes() for p in self.out.rglob("*") if p.is_file()} if self.out.exists() else {}
        record = self.state / "test.jsonl"
        if record.exists():
            files[record] = record.read_bytes()
        return files

    def started(self, **kw):
        """A TEST under way on binary b…: some of its cells run."""
        code, _, err, _ = self.run_cli(limit=300, **kw)
        self.assertEqual(code, 3, err)
        self.assertGreater(len(list((self.out / "runs").iterdir())), 0)

    def refused(self, call, *needles):
        """`call` (returning cli's tuple) fails with each of `needles` in its
        error, and changes nothing in DIR or the record."""
        before = self.tree()
        code, _, err, bench = call()
        self.assertEqual(code, 1, err)
        for n in needles:
            self.assertIn(n, err)
        self.assertEqual(self.tree(), before)
        self.assertEqual(bench.bench_calls(), [])
        return bench

    def test_a_restart_reruns_the_whole_test_on_the_rebuilt_bench(self):
        self.started()
        discarded = len(list((self.out / "runs").iterdir()))
        (self.out / "staging" / "x-tcp-state-cable").mkdir(parents=True)
        bench = FakeBench(self.clock, sha="c" * 64)
        code, out, err, _ = self.restart_cli(bench=bench)
        self.assertEqual(code, 3, err)
        self.assertIn(f"TEST restarted in {self.out.resolve()} on meter_bench cccccccccccc (was bbbbbbbbbbbb)", out)
        # The new binary loaded the files first, then every cell ran from
        # the first, none kept from before.
        self.assertEqual(flags(bench.calls[0])["--threads"], "1")
        cells = [dev_run.cell(*conditions(a)[0][:3]) for a in bench.bench_calls()]
        self.assertEqual(cells, [c[3] for c in test_run.cells()[: len(cells)]])
        self.assertEqual(sorted(p.name for p in (self.out / "runs").iterdir()), sorted(cells))
        walls = [json.loads(line)["cell"] for line in (self.out / "cells.jsonl").read_text().splitlines()]
        self.assertEqual(walls, cells)
        self.assertFalse((self.out / "staging" / "x-tcp-state-cable").exists())
        t = self.read_test()
        self.assertEqual(t["bench_sha256"], "c" * 64)
        (r,) = t["restarts"]
        self.assertEqual((r["restart"], r["old_bench_sha256"], r["bench_sha256"]), (self.REASON, "b" * 64, "c" * 64))
        self.assertEqual(r["cells_discarded"], discarded)
        self.assertEqual(r, {k: self.records()[-1][k] for k in test_run.RESTART_FIELDS})
        self.assertEqual(list(self.out.glob("restart-*")), [])
        self.assertEqual(t["calls"][-1]["restart"], self.REASON)
        self.assertEqual(t["calls"][-1]["cells_before"], 0)
        # It goes on as a TEST of the new binary: the old one is refused.
        self.refused(self.run_cli, "a TEST is one binary")
        self.complete(bench=bench)
        cells = [dev_run.cell(*conditions(a)[0][:3]) for a in bench.bench_calls()]
        self.assertEqual(sorted(cells), sorted(c[3] for c in test_run.cells()))
        s = json.loads((self.out / "summary.json").read_text())
        self.assertEqual(s["bench_sha256"], "c" * 64)
        self.assertEqual(s["restarts"], t["restarts"])
        self.assertIn(
            f"\nrestart {r['time']}: meter_bench bbbbbbbbbbbb -> cccccccccccc, {r['cells_discarded']} cells discarded: {self.REASON}\n",
            (self.out / "tables.txt").read_text(),
        )

    def test_the_restart_is_recorded_for_the_repository(self):
        self.started()
        discarded = len(list((self.out / "runs").iterdir()))
        code, _, err, _ = self.restart_cli(bench=FakeBench(self.clock, sha="c" * 64), limit=300)
        self.assertEqual(code, 3, err)
        start, restart = self.records()
        self.assertNotIn("restart", start)
        self.assertEqual(restart["restart"], self.REASON)
        self.assertEqual(restart["cells_discarded"], discarded)
        self.assertEqual(restart["dir"], str(self.out.resolve()))
        self.assertEqual(restart["looped"], start["looped"])
        self.assertEqual((restart["old_bench_sha256"], restart["bench_sha256"]), ("b" * 64, "c" * 64))
        for k in ("time", "commit", "dirty"):
            self.assertIn(k, restart)
        # A start in the DIR whose test.json was lost takes the restart's
        # binary, not the start's.
        (self.out / "test.json").unlink()
        self.refused(self.run_cli, "with meter_bench cccccccccccc, not bbbbbbbbbbbb: a TEST is one binary")
        code, _, err, _ = self.run_cli(bench=FakeBench(self.clock, sha="c" * 64), limit=300)
        self.assertEqual(code, 3, err)
        # A second defect restarts it again, on a third binary.
        code, _, err, _ = self.restart_cli(bench=FakeBench(self.clock, sha="d" * 64), reason="another", limit=300)
        self.assertEqual(code, 3, err)
        self.assertEqual([s.get("restart") for s in self.records()], [None, self.REASON, None, "another"])
        self.assertEqual(self.records()[-1]["old_bench_sha256"], "c" * 64)
        # A binary the records hold, the start's or a restart's, is refused.
        for sha, was in (("b", "its start at"), ("c", "its restart at")):
            self.refused(lambda: self.restart_cli(bench=FakeBench(self.clock, sha=sha * 64)), f"meter_bench {sha * 12} is in the TEST's records ({was}")

    def test_a_restart_after_scoring_is_refused(self):
        bench = FakeBench(self.clock, slow={c[3]: 4.0 for c in test_run.cells()})
        code, out, _, _ = self.run_cli(bench=bench)
        self.assertEqual(code, 3)
        self.assertIn("scoring to finish", out)
        new = FakeBench(self.clock, sha="c" * 64)
        self.refused(lambda: self.restart_cli(bench=new), "holds TEST's scores", "before any of it is scored")
        self.assertEqual((new.builds, new.calls), ([], []))
        # A score.py output half written, or the tables alone, is scoring too.
        for p in sorted((self.out / "scores").rglob("*.txt")):
            p.unlink()
        (self.out / "scores" / "all" / "steady-main.txt.tmp").write_text("")
        self.refused(lambda: self.restart_cli(bench=new), "holds TEST's scores")
        for p in (self.out / "scores").rglob("*"):
            if p.is_file():
                p.unlink()
        (self.out / "tables.txt").write_text("")
        self.refused(lambda: self.restart_cli(bench=new), "tables.txt")
        (self.out / "tables.txt").unlink()
        # With nothing scored left in DIR, the record refuses it.
        shutil.rmtree(self.out / "scores")
        self.refused(lambda: self.restart_cli(bench=new), "and was scored at", "(by `run`): a TEST restarts only before any of it is scored")
        self.assertEqual((new.builds, new.calls), ([], []))
        self.complete(bench=bench)
        self.refused(lambda: self.restart_cli(bench=new), "TEST runs once")

    def test_a_restart_on_other_weights_is_refused(self):
        self.started()
        new = FakeBench(self.clock, sha="c" * 64)
        self.refused(lambda: self.restart_cli("hand", "trained", bench=new), "a restart reruns those files alone")
        self.refused(lambda: self.restart_cli("trained", bench=new), "a restart reruns those files alone")
        self.files["hand"].write_text("{}")
        self.refused(lambda: self.restart_cli(bench=new), "a restart reruns those files alone")
        self.assertEqual((new.builds, new.calls), ([], []))

    def test_a_restart_in_another_dir_is_refused(self):
        other = self.tmp / "other"
        # No TEST started: nothing to restart.
        self.refused(lambda: self.restart_cli(out=other), "nothing to restart")
        self.assertFalse(other.exists())
        self.started()
        new = FakeBench(self.clock, sha="c" * 64)
        self.refused(lambda: self.restart_cli(bench=new, out=other), f"started in {self.out.resolve()}", "only that DIR restarts")
        self.assertFalse(other.exists())
        # The recorded DIR without its test.json holds no TEST under way.
        (self.out / "test.json").unlink()
        self.refused(lambda: self.restart_cli(bench=new), "holds no test.json")
        self.assertEqual((new.builds, new.calls), ([], []))

    def test_a_restart_needs_a_rebuilt_bench_a_reason_and_its_weights_loaded(self):
        self.started()
        self.refused(lambda: self.restart_cli(), "meter_bench is the TEST's (bbbbbbbbbbbb)")
        self.refused(lambda: self.restart_cli(bench=FakeBench(self.clock, sha="c" * 64), reason=" "), "says why")
        bench = self.refused(lambda: self.restart_cli(bench=FakeBench(self.clock, sha="c" * 64, fail="check")), "the bench refused the weights (nothing restarted)")
        self.assertEqual(len(bench.calls), 1)
        self.assertEqual(list(self.out.glob("check-*")), [])

    def test_a_restart_on_the_same_bytes_at_another_path_is_refused(self):
        self.started()
        copy = self.tmp / "elsewhere" / self.files["hand"].name
        copy.parent.mkdir()
        copy.write_bytes(self.files["hand"].read_bytes())
        self.files["hand"] = copy
        new = FakeBench(self.clock, sha="c" * 64)
        self.refused(lambda: self.restart_cli(bench=new), "(test.json's sources): a restart reruns those files alone")
        self.assertEqual((new.builds, new.calls), ([], []))

    def test_a_restart_over_other_snapshots_is_refused(self):
        self.started()
        snap = self.out / "weights" / "hand.json"
        new = FakeBench(self.clock, sha="c" * 64)
        snap.write_text("{}")
        self.refused(lambda: self.restart_cli(bench=new), f"{snap} isn't the snapshot test.json records")
        snap.unlink()
        self.refused(lambda: self.restart_cli(bench=new), f"{snap} isn't the snapshot test.json records")
        self.assertEqual((new.builds, new.calls), ([], []))

    def test_a_restart_killed_after_its_record_is_finished_by_a_restart_alone(self):
        self.started()
        done = sorted(p.name for p in (self.out / "runs").iterdir())
        write_json = test_run.write_json

        def killed(path, obj):
            if Path(path).name == "test.json":
                raise KeyboardInterrupt
            write_json(path, obj)

        new = FakeBench(self.clock, sha="c" * 64)
        with mock.patch.object(test_run, "write_json", killed):
            code, _, err, _ = self.restart_cli(bench=new)
        self.assertEqual(code, 130, err)
        # The kill left the runs set aside, the restart recorded and
        # test.json on the old binary.
        (aside,) = self.out.glob("restart-*")
        self.assertEqual(sorted(p.name for p in (aside / "runs").iterdir()), done)
        self.assertTrue((aside / "cells.jsonl").exists())
        self.assertFalse((self.out / "runs").exists())
        self.assertEqual(self.read_test()["bench_sha256"], "b" * 64)
        start, restart = self.records()
        self.assertEqual((restart["bench_sha256"], restart["cells_discarded"]), ("c" * 64, len(done)))
        # Every resume refuses it, on either binary, changing nothing.
        for sha in ("b", "c"):
            self.refused(
                lambda: self.run_cli(bench=FakeBench(self.clock, sha=sha * 64)),
                "the restart to meter_bench cccccccccccc at",
                "was cut short",
                "`run --restart REASON` again, with meter_bench cccccccccccc, finishes it",
            )
        self.refused(lambda: self.cli(["score", str(self.out)]), "was cut short")
        # A restart to another binary is refused; on the recorded one it
        # finishes, recording nothing more, and the aside is deleted.
        self.refused(lambda: self.restart_cli(bench=FakeBench(self.clock, sha="d" * 64)), "finishes it, not with dddddddddddd")
        code, out, err, bench = self.restart_cli(bench=new, reason="again")
        self.assertEqual(code, 3, err)
        self.assertIn(f"on meter_bench cccccccccccc (was bbbbbbbbbbbb), finishing the restart recorded at {restart['time']}: {self.REASON}", out)
        self.assertEqual(list(self.out.glob("restart-*")), [])
        self.assertEqual(self.records(), [start, restart])
        t = self.read_test()
        self.assertEqual(t["bench_sha256"], "c" * 64)
        self.assertEqual(t["restarts"], [{k: restart[k] for k in test_run.RESTART_FIELDS}])
        cells = [dev_run.cell(*conditions(a)[0][:3]) for a in bench.bench_calls()]
        self.assertEqual(cells, [c[3] for c in test_run.cells()[: len(cells)]])

    def test_a_restart_killed_before_its_record_leaves_the_test_on_its_binary(self):
        self.started()
        record = test_run.Test.record

        def killed(self_, entry):
            if "restart" in entry:
                raise KeyboardInterrupt
            record(self_, entry)

        with mock.patch.object(test_run.Test, "record", killed):
            code, _, err, _ = self.restart_cli(bench=FakeBench(self.clock, sha="c" * 64))
        self.assertEqual(code, 130, err)
        (aside,) = self.out.glob("restart-*")
        self.assertEqual(len(self.records()), 1)
        # A resume on the TEST's binary deletes the runs set aside and runs
        # every cell again from the first.
        bench = FakeBench(self.clock)
        code, _, err, _ = self.run_cli(bench=bench, limit=300)
        self.assertEqual(code, 3, err)
        self.assertFalse(aside.exists())
        self.assertEqual(self.read_test()["calls"][-1]["cells_before"], 0)
        cells = [dev_run.cell(*conditions(a)[0][:3]) for a in bench.bench_calls()]
        self.assertEqual(cells, [c[3] for c in test_run.cells()[: len(cells)]])

    @unittest.skipIf(os.geteuid() == 0, "root moves a directory it can't write to")
    def test_runs_that_cant_be_set_aside_restart_nothing(self):
        self.started()
        (self.out / "staging" / "x-tcp-state-cable").mkdir(parents=True)
        new = FakeBench(self.clock, sha="c" * 64)
        # A directory without write permission can't move (its .. entry
        # can't change): runs/, the first, or staging/, after runs/ moved.
        for name in ("runs", "staging"):
            d = self.out / name
            d.chmod(0o555)
            self.addCleanup(d.chmod, 0o755)
            self.refused(lambda: self.restart_cli(bench=new), f"{d} can't be set aside (Permission denied): nothing restarted")
            d.chmod(0o755)
            self.assertTrue((self.out / "runs").is_dir())
            self.assertEqual(list(self.out.glob("restart-*")), [])
            self.assertEqual(self.read_test()["bench_sha256"], "b" * 64)
            self.assertEqual(len(self.records()), 1)
        code, _, err, _ = self.restart_cli(bench=new)
        self.assertEqual(code, 3, err)

    def test_a_symlinked_runs_is_set_aside_as_a_link(self):
        self.started()
        elsewhere = self.tmp / "elsewhere-runs"
        (self.out / "runs").rename(elsewhere)
        (self.out / "runs").symlink_to(elsewhere)
        kept = sorted(p.name for p in elsewhere.iterdir())
        bench = FakeBench(self.clock, sha="c" * 64)
        code, _, err, _ = self.restart_cli(bench=bench, limit=300)
        self.assertEqual(code, 3, err)
        self.assertFalse((self.out / "runs").is_symlink())
        self.assertEqual(self.records()[-1]["cells_discarded"], len(kept))
        cells = [dev_run.cell(*conditions(a)[0][:3]) for a in bench.bench_calls()]
        self.assertEqual(sorted(p.name for p in (self.out / "runs").iterdir()), sorted(cells))
        self.assertEqual(cells, [c[3] for c in test_run.cells()[: len(cells)]])
        # The link went with the aside; what it named is untouched.
        self.assertEqual(sorted(p.name for p in elsewhere.iterdir()), kept)

    def test_a_copy_is_neither_scored_nor_run_and_scoring_is_recorded_first(self):
        bench = FakeBench(self.clock, noscore=True)
        self.assertEqual([self.run_cli(bench=bench)[0] for _ in range(3)], [3, 3, 3])
        self.assertEqual(len(list((self.out / "runs").iterdir())), 180)
        self.assertEqual(len(self.records()), 1)
        # Every cell in, the TEST restarts no more.
        self.refused(lambda: self.restart_cli(bench=FakeBench(self.clock, sha="c" * 64)), "every cell of the TEST", "is in")
        copy = self.tmp / "copy"
        shutil.copytree(self.out, copy)
        for call, needle in (
            (lambda: self.cli(["score", str(copy)]), "TEST runs once, and only that DIR is scored"),
            (lambda: self.run_cli(out=copy), "TEST runs once, and only that DIR resumes"),
        ):
            code, _, err, b = call()
            self.assertEqual(code, 1, err)
            self.assertIn(f"this repository's TEST started in {self.out.resolve()}", err)
            self.assertIn(needle, err)
            self.assertEqual((b.calls, b.scored), ([], []))
        self.assertFalse((copy / "scores").exists())
        self.assertEqual(len(self.records()), 1)
        # Scoring the DIR records it before writing its first output: with
        # the record's lock held elsewhere, nothing is written.
        with open(self.state / "test.lock", "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
            code, _, err, _ = self.cli(["score", str(self.out)])
        self.assertEqual(code, 1)
        self.assertIn("test.lock", err)
        self.assertFalse((self.out / "scores").exists())
        code, _, err, _ = self.cli(["score", str(self.out)])
        self.assertEqual(code, 0, err)
        start, scoring = self.records()
        self.assertEqual(
            (scoring["scoring"], scoring["dir"], scoring["looped"], scoring["bench_sha256"]),
            ("score", str(self.out.resolve()), start["looped"], "b" * 64),
        )


class Summary(Case):
    def texts(self):
        """Each score.py call's output, the captured one of its driver."""
        names = ["hand", "trained"]
        return {key: TEXTS[dv] for key, _, _, dv in test_run.score_keys(names)}

    def test_the_summary_reads_the_captured_tables(self):
        names = ["hand", "trained"]
        s = test_run.summarize(self.texts(), names)
        self.assertEqual([r["row"] for r in s["rows"]], test_run.rows())
        rows = {r["row"]: r for r in s["rows"]}
        # main-driven: looped:hand  steady-cable  1  -1.66  -1.08  -0.02  0.25  0.64  0.00  -  -  0.00  0.12
        t = rows["steady-cable"]["tracking"]["main"]["looped:hand"]
        self.assertEqual((t["n"], t["e10"], t["e50"], t["e90"], t["in25"], t["low"], t["under"]), (1, -1.66, -1.08, -0.02, 0.25, 0.64, 0.12))
        # looped:trained-driven: main-known  byzantine-cable  ... 1.00
        self.assertEqual(rows["byzantine-cable"]["tracking"]["looped:trained"]["main-known"]["in25"], 1.0)
        # looped:trained  steady-cable  1  84  11989  0.287  1051  -  4.6  -  0.000
        loop = rows["steady-cable"]["loop"]["looped:trained"]
        self.assertEqual((loop["lag50"], loop["lag99"], loop["late"], loop["copies"]), (84.0, 11989.0, 0.287, 4.6))
        # main  steady-cable  1  55  2262 (main-driven)
        self.assertEqual(rows["steady-cable"]["loop"]["main"]["lag99"], 2262.0)
        self.assertEqual(rows["steady-cable"]["loop"]["looped:hand"]["lag99"], 36.0)
        # Rows the capture doesn't hold are empty.
        self.assertIsNone(rows["halve-dsl"]["tracking"]["main"]["main"])
        self.assertIsNone(rows["halve-dsl"]["loop"]["main"])
        # gcc  1  med 0.68  max 0.68 (main-driven); train-pool  1  med -  max - (looped:hand-driven)
        self.assertEqual(s["sensitivity"]["main"]["gcc"], {"n": 1, "med": 0.68, "max": 0.68})
        self.assertEqual(s["sensitivity"]["looped:hand"]["train-pool"], {"n": 1, "med": None, "max": None})
        self.assertEqual(set(s["transports"]), set(test_run.TRANSPORTS))
        self.assertEqual(s["transports"]["str0m"]["rows"], s["rows"])

    def test_the_headline_is_dev_runs_over_tests_rows(self):
        s = test_run.summarize(self.texts(), ["hand", "trained"])
        h = s["headline"]
        self.assertEqual(list(h), ["main", "main-known", "oracle", "gcc", "train-pool", "looped:hand", "looped:trained"])
        # Three rows of 45 have readings: |e50| of looped:hand, main-driven,
        # over byzantine-cable -0.14, byzclean-cable -0.08, steady-cable -1.08.
        hand = h["looped:hand"]
        self.assertEqual((hand["rows"], hand["e50_rows"], hand["in25_rows"]), (45, 3, 3))
        self.assertAlmostEqual(hand["e50"], 0.14)
        self.assertAlmostEqual(hand["in25"], 2 / 45)
        # lag99 over main's: 74/2569, 75/1861, 36/2262; their median 74/2569.
        self.assertEqual((hand["lag99_rows"], hand["lag99_failures"]), (3, 0))
        self.assertAlmostEqual(hand["lag99"], 74 / 2569)
        self.assertAlmostEqual(h["looped:trained"]["lag99"], 43304 / 2569)
        self.assertEqual(h["main"]["lag99"], 1.0)
        # A meter that drives nothing has no lag99.
        self.assertEqual((h["gcc"]["lag99"], h["gcc"]["lag99_rows"], h["gcc"]["lag99_failures"]), (None, None, None))
        self.assertAlmostEqual(h["gcc"]["e50"], 0.24)

    def test_a_complete_test_writes_its_summary_and_tables(self):
        self.complete("hand", "trained")
        s = json.loads((self.out / "summary.json").read_text())
        self.assertEqual(s["runs"], 17280)
        self.assertEqual(s["bench_sha256"], "b" * 64)
        self.assertEqual(s["restarts"], [])
        self.assertAlmostEqual(s["headline"]["looped:hand"]["e50"], 0.14)
        text = (self.out / "tables.txt").read_text()
        self.assertIn("headline, every transport", text)
        self.assertIn("\nrestarts: none\n", text)
        self.assertIn("headline, firefox", text)
        self.assertIn("lag99 by class-bucket, str0m (ms, each driving)", text)
        self.assertRegex(text, r"\nlooped:hand\s+0\.14\s+0\.04\s+0\.03\s+0  3 of 45 with readings, lag99 over 3\n")
        self.assertEqual(len(list((self.out / "scores").rglob("*.txt"))), 14 * 5 * 3)

    def test_each_scope_holds_its_own_cells_scores(self):
        bench = FakeBench(self.clock)
        self.complete("hand", bench=bench)
        self.assertEqual(set(bench.cells), {k for k, _, _, _ in test_run.score_keys(["hand"])})
        s = json.loads((self.out / "summary.json").read_text())

        def row(rows, name):
            return {r["row"]: r for r in rows}[name]

        every = pooled_n(test_run.TRANSPORTS)
        self.assertEqual(every, 1111)
        self.assertEqual(row(s["rows"], "steady-cable")["tracking"]["main"]["main"]["n"], every)
        self.assertEqual(row(s["rows"], "byzclean-cable")["loop"]["looped:hand"]["n"], every)
        self.assertEqual(s["sensitivity"]["main"]["gcc"]["n"], every)
        for i, t in enumerate(test_run.TRANSPORTS):
            scope = s["transports"][t]
            self.assertEqual(row(scope["rows"], "steady-cable")["tracking"]["main"]["main"]["n"], 10**i, t)
            self.assertEqual(row(scope["rows"], "byzantine-cable")["tracking"]["looped:hand"]["gcc"]["n"], 10**i, t)
            self.assertEqual(row(scope["rows"], "byzclean-cable")["loop"]["looped:hand"]["n"], 10**i, t)
            # The sensitivity comes from the byzantine+byzclean call alone.
            self.assertEqual(scope["sensitivity"]["looped:hand"]["oracle"]["n"], 10**i, t)
            self.assertIsNone(row(scope["rows"], "halve-cable")["tracking"]["main"]["main"], t)

    def test_score_rescores_whats_missing(self):
        self.complete()
        gone = sorted((self.out / "scores").rglob("*.txt"))[:3]
        for p in gone:
            p.unlink()
        (self.out / "summary.json").unlink()
        bench = FakeBench(self.clock)
        code, out, err, _ = self.cli(["score", str(self.out)], bench)
        self.assertEqual(code, 0, err)
        self.assertEqual(len(bench.scored), 3)
        self.assertTrue((self.out / "summary.json").exists())
        self.assertIn("TEST complete", out)

    def test_score_refuses_runs_not_complete(self):
        code, _, _, _ = self.run_cli()
        self.assertEqual(code, 3)
        code, _, err, bench = self.cli(["score", str(self.out)])
        self.assertEqual(code, 1)
        self.assertIn("97 of 180 cells to run", err)
        self.assertEqual(bench.scored, [])

    def test_the_estimate(self):
        # 540 sample runs of 4 s CPU each, 1 GB; score.py 0.1 s a run.
        e = test_run.estimate(17280, 540, 2160.0, 2**30, 180, 18.0, 14, 3)
        self.assertAlmostEqual(e["per_run"], 4.0)
        self.assertAlmostEqual(e["cell_wall"], 96 * 4 / 14 + 4)
        self.assertAlmostEqual(e["runs_wall"], 180 * (96 * 4 / 14 + 4))
        self.assertAlmostEqual(e["score_wall"], 2 * 17280 * 0.1 / 14)
        self.assertEqual(e["calls"], math.ceil((e["runs_wall"] + e["score_wall"]) / (840 - 60)))
        self.assertAlmostEqual(e["disk"], 32 * 2**30)


class Scoring(unittest.TestCase):
    """The real Bench's score.py calls, side by side."""

    def test_calls_run_side_by_side_and_stop_at_the_deadline(self):
        b = test_run.Bench()
        quick = [sys.executable, "-c", "import sys; print('out', sys.argv[1])"]
        jobs = [(f"k{i}", quick + [str(i)]) for i in range(5)] + [("slow", [sys.executable, "-c", "import time; time.sleep(60)"])]
        start = time.monotonic()
        done = b.score_many(jobs, time.monotonic() + 2.0, 3)
        self.assertLess(time.monotonic() - start, 10)
        self.assertEqual(done, {f"k{i}": f"out {i}\n" for i in range(5)})

    def test_a_failed_call_raises(self):
        b = test_run.Bench()
        jobs = [("bad", [sys.executable, "-c", "import sys; sys.exit('broken')"])]
        with self.assertRaisesRegex(dev_run.Failed, "score.py \\(bad\\): broken"):
            b.score_many(jobs, time.monotonic() + 10, 2)


if __name__ == "__main__":
    unittest.main()
