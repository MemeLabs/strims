# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""replay_test.py over a fake replay binary, a fake sim binary and
test_replay_dev.py's fabricated lake: TEST's spec (the reserved cells,
unseen rates and new seeds, none of them DEV's, and DEV's corpus refusing
them), the sims (the control against DEV's runs, their environment, what
they leave, resuming, a failing sim, a run left out), and the one use: the
charge, the weights' rules, the programs (their benches, sandbox, canary and
record), what a crash, a resume and a restart may do, the tables (stack and
bucket together, the group), that nothing is printed on a failure, and that
another TEST's records and list are its own.

  python3 hack/looped-meter/tests/test_replay_test.py
"""

import contextlib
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
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE.parent.parent))
sys.path.insert(0, str(HERE))

import replay_dev as rd  # noqa: E402
import replay_test as rt  # noqa: E402
import sim_obs  # noqa: E402
import test_replay_dev as td  # noqa: E402
from dev_run import Failed  # noqa: E402

REAL_CELLS = rt.CELLS
# The TEST of the tests: one reserved cell, one unseen rate, one new seed of
# a DEV cell, all at one seed.
SMALL = {
    "star-3-5": ("reserved", "star", ((0, "5"),), (9,)),
    "star-7-13": ("new-rate", "star", ((0, "13"),), (9,)),
    "star-7-10": ("new-seed", "star", ((0, "10"),), (9,)),
}
SMALL_CELLS = {
    cell: {"group": g, "family": f, "rates": r, "seeds": s, "test": "calibration_star", "env": {"STRIMS_SIM_CAL_VIEWERS": "3", **rd.CORPUS_ENV}}
    for cell, (g, f, r, s) in SMALL.items()
}

# The sim binary: logs its arguments and its STRIMS_ variables, then a row.
# It fails where a fail file is beside it.
FAKE_SIM = '''#!/usr/bin/env python3
import json, os, sys
with open(__file__ + ".log", "a") as f:
    f.write(json.dumps({"args": sys.argv[1:], "strims": {k: v for k, v in os.environ.items() if k.startswith("STRIMS_")}}) + "\\n")
if os.path.exists(__file__ + ".fail"):
    print("a panic")
    sys.exit(101)
print("starting")
print('ROW {"series": null, "cell": "x"}')
'''


class FakeSims(rt.Sims):
    """The fake sim binary, a fold that keeps the jobs, and the names of the
    runs the lake is asked for."""

    def __init__(self, path, label=None, provenance=None):
        super().__init__()
        self.path = path
        self.label = label or rt.SIM_LABEL
        self.provenance = provenance or {"commit": rt.CORPUS_COMMIT, "dirty": False, "binary_sha256": "s" * 64}
        self.folds = []
        self.names = {}
        self.after = []

    def binary(self, limit):
        return self.path, self.label, self.provenance

    def fold(self, jobs, staging, limit):
        self.folds.append(jobs)
        for j in jobs:
            rtc = j["env"]["STRIMS_SIM_RTC"]
            stack = "tcp" if rtc == "off" else rtc
            self.names[j["k"]] = f"{j['cell']}-{stack}-{j['env']['STRIMS_SIM_UPLINK_BURST']}-s{j['seed']}"
        for f in self.after:
            f(jobs)


class Clock:
    def __init__(self, at=0.0):
        self.t = at

    def __call__(self):
        return self.t


class Case(td.Case):
    """A DEV corpus, and a TEST harness over it."""

    def setUp(self):
        super().setUp()
        self.corpus()
        for k, v in {"CELLS": SMALL_CELLS, "RESERVED_SEEDS": (9,), "NEW_SEEDS": (9,)}.items():
            p = mock.patch.object(rt, k, v)
            p.start()
            self.addCleanup(p.stop)
        p = mock.patch.object(rt, "SPEC_SHA", rt.spec_sha())
        p.start()
        self.addCleanup(p.stop)
        self.sim = self.tmp / "strims-sim"
        self.sim.write_text(FAKE_SIM)
        self.sim.chmod(0o755)
        self.sims_helper = FakeSims(str(self.sim))

        def lake(sql, **params):
            if "list_contains" not in sql:
                raise AssertionError("the lake is asked for runs alone")
            return [dict(td.run_rows(self.sims_helper.names[k]), k=k) for k in params["ks"]]

        p = mock.patch.object(sim_obs, "lake", lake)
        p.start()
        self.addCleanup(p.stop)
        self.work = self.tmp / "work"
        self.twork = self.tmp / "test-work"
        self.truth = self.state / "replay-test-truth"
        self.hand = self.tmp / "looped.json"
        self.cand = self.tmp / "cand.json"
        self.cand.write_text('{"cap": 800000}\n')

    def make_harness(self, out=None, clock=None, limit=rt.CALL_LIMIT, workers=0):
        bench = rd.dev_run.Bench(rd.REPO)
        bench.path = str(self.fake)
        bench.build = lambda limit: bench.path
        return rt.Test(
            state=self.state, work=self.twork, bench=bench, out=out or io.StringIO(), workers=workers, sims=self.sims_helper,
            clock=clock or Clock(1000.0).__call__, limit=limit, candidates=self.candidates,
        )

    def tcli(self, *argv, harness=None, out=None):
        out, err = out or io.StringIO(), io.StringIO()
        with contextlib.redirect_stderr(err):
            code = rt.main(list(argv), test=harness or self.make_harness(out))
        return code, out.getvalue(), err.getvalue()

    def sims(self):
        code, out, err = self.tcli("sims")
        self.assertEqual((code, err), (0, ""))
        return out

    def run_test(self, *more, note="looped2"):
        return self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"cand={self.cand}", "--note", note, *more)

    def records(self):
        return rt.Ledger(self.state / "replay-test.jsonl").records()

    def infos(self):
        return rt.everything(rt.load_salt(self.truth))


class Spec(unittest.TestCase):
    def test_the_spec_is_640_runs_in_three_groups(self):
        every = rt.everything(b"s")
        self.assertEqual(len(every), 640)
        by = {}
        for i in every.values():
            by[i.group] = by.get(i.group, 0) + 1
        self.assertEqual(by, {"reserved": 256, "new-rate": 256, "new-seed": 128})
        self.assertEqual({i.cell for i in every.values() if i.group == "reserved"}, set(rd.RESERVED_CELLS))
        self.assertEqual({i.cell for i in every.values() if i.group == "new-seed"}, set(rt.NEW_SEED_CELLS))
        self.assertEqual({i.cell for i in every.values() if i.group == "new-rate"}, {f"star-{v}-{r}" for v in (7, 15) for r in (11, 13, 16, 22)})
        for i in every.values():
            self.assertIn(i.seed, range(9, 17) if i.group == "reserved" else range(9, 13))
        self.assertEqual({i.stack for i in every.values()}, set(rd.STACKS))
        self.assertEqual({i.bucket for i in every.values()}, set(rd.BUCKETS))

    def test_no_run_is_devs_and_devs_corpus_refuses_tests(self):
        every = rt.everything(b"s")
        dev = {i.name for i in rd.everything(b"s").values()}
        self.assertFalse({i.name for i in every.values()} & dev)
        # The nominal rates of every cell of DEV's (stars, steps, the QoS limit, WANs), which the unseen ones aren't.
        dev_rates = {r for _, rates in rd.CELLS.values() for _, r in rates}
        self.assertEqual(dev_rates, {"3", "4", "5", "6", "7", "8", "9", "10", "12", "14", "17", "20", "25", "30", "varying"})
        self.assertEqual({str(r) for r in rt.NEW_RATES}, {"11", "13", "16", "22"})
        self.assertFalse(dev_rates & {str(r) for r in rt.NEW_RATES})
        new = [i for i in every.values() if i.group == "new-rate"]
        self.assertEqual({i.rates for i in new}, {((0, str(r)),) for r in rt.NEW_RATES})
        self.assertEqual({rt.CELLS[i.cell]["env"]["STRIMS_SIM_CAL_SEED_UP_MBIT"] for i in new}, {str(r) for r in rt.NEW_RATES})
        for cell in rd.RESERVED_CELLS:
            with mock.patch.object(rd, "CELLS", {cell: ("star", ((0, "5"),))}), self.assertRaises(Failed):
                rd.runs("dev", b"s")
        for seed in (9, 12, 16):
            with mock.patch.object(rd, "SPLITS", {"dev": (seed,)}), self.assertRaises(Failed):
                rd.runs("dev", b"s")

    def test_a_list_that_isnt_tests_is_refused(self):
        good = REAL_CELLS
        bad = {
            "a reserved cell at DEV's seeds": {"star-3-5": {**good["star-3-5"], "seeds": (1, 2)}},
            "a reserved cell at too few seeds": {"star-3-5": {**good["star-3-5"], "seeds": (9,)}},
            "a DEV cell at DEV's seeds": {"star-7-10": {**good["star-7-10"], "seeds": (1, 2, 3, 4)}},
            "a DEV cell that isn't listed": {"star-3-10": {**good["star-7-10"]}},
            "a DEV rate as a new rate": {"star-7-9": {**good["star-7-13"], "rates": ((0, "9"),)}},
            "a new rate that isn't listed": {"star-7-19": {**good["star-7-13"], "rates": ((0, "19"),)}},
            "a new rate that isn't its cell's": {"star-7-13": {**good["star-7-13"], "rates": ((0, "16"),)}},
            "viewers that aren't listed": {"star-31-13": good["star-7-13"]},
            "a new rate at other seeds past DEV's": {"star-7-13": {**good["star-7-13"], "seeds": (9, 10)}},
            "a DEV cell at other seeds past DEV's": {"star-7-10": {**good["star-7-10"], "seeds": (13, 14, 15, 16)}},
            "a reserved cell as a new seed": {"halve-7-20": {**good["halve-7-20"], "group": "new-seed"}},
            "an unreserved cell as a reserved one": {"star-7-13": {**good["star-7-13"], "group": "reserved", "seeds": rt.RESERVED_SEEDS}},
            "DEV's own cell as a reserved one": {"star-7-10": {**good["star-7-10"], "group": "reserved", "seeds": rt.RESERVED_SEEDS}},
        }
        for what, cells in bad.items():
            with mock.patch.object(rt, "CELLS", cells), mock.patch.object(rt, "SPEC_SHA", None) as _:
                # The rules of the groups alone, the list's sha256 its own.
                with mock.patch.object(rt, "SPEC_SHA", rt.spec_sha()), self.assertRaises(Failed, msg=what) as got:
                    rt.everything(b"s")
            # A refusal names no cell.
            self.assertNotRegex(str(got.exception), td.NAMED)
        # A rate of DEV's, the QoS limit's 8 and a WAN step's 10 among them, isn't new where the list says it is.
        for r in (8, 10, 12):
            cells = {f"star-15-{r}": {**good["star-15-13"], "rates": ((0, str(r)),)}}
            with mock.patch.multiple(rt, CELLS=cells, NEW_RATES=(r,)), mock.patch.object(
                    rd, "CELLS", {c: v for c, v in rd.CELLS.items() if c != f"star-15-{r}"}):
                with mock.patch.object(rt, "SPEC_SHA", rt.spec_sha()), self.assertRaises(Failed):
                    rt.spec_check()
        # The groups' own rules are the list's: a reserved cell with no group, say.
        with mock.patch.object(rt, "CELLS", {"star-3-5": {**good["star-3-5"], "group": "new-rate"}}):
            with mock.patch.object(rt, "SPEC_SHA", rt.spec_sha()), self.assertRaises(Failed):
                rt.spec_check()
        rt.spec_check()

    def test_the_list_is_pinned_whole(self):
        """Lists whose every cell follows its group's rules and that aren't TEST's."""
        good = REAL_CELLS
        self.assertEqual(rt.spec_sha(), rt.SPEC_SHA)

        def env(cell, **more):
            return {**good, cell: {**good[cell], "env": {**good[cell]["env"], **more}}}

        bad = {
            "no cells": {},
            "480 runs": {c: v for c, v in good.items() if c not in ("thin-15-10", "mesh6-15-5", "star-15-22")},
            "another uplink than the rate's": env("star-7-11", STRIMS_SIM_CAL_SEED_UP_MBIT="10"),
            "hostile viewers": env("star-7-11", STRIMS_SIM_HOSTILE="mix"),
            "both": env("star-7-11", STRIMS_SIM_CAL_SEED_UP_MBIT="10", STRIMS_SIM_HOSTILE="mix"),
            "no step": {**good, "halve-7-20": {**good["halve-7-20"], "rates": ((0, "20"),)}},
            "another step": {**good, "halve-7-20": {**good["halve-7-20"], "rates": ((0, "20"), (20, "10"))}},
            "another family": {**good, "thin-15-10": {**good["thin-15-10"], "family": "star"}},
            "another test": {**good, "star-7-10": {**good["star-7-10"], "test": "other"}},
        }
        for what, cells in bad.items():
            with mock.patch.object(rt, "CELLS", cells), self.assertRaisesRegex(Failed, "the runs aren't TEST's", msg=what):
                rt.spec_check()
        for rt_or_rd, name, value in ((rd, "STACKS", ("tcp", "chromium")), (rd, "BUCKETS", ("off",)), (rt, "CORPUS_COMMIT", "0" * 40),
                                      (rt, "SIM_LABEL", "other")):
            with mock.patch.object(rt_or_rd, name, value), self.assertRaisesRegex(Failed, "the runs aren't TEST's", msg=name):
                rt.spec_check()

    def test_every_command_checks_the_list_first(self):
        with mock.patch.object(rt, "CELLS", {}):
            for argv in (["build"], ["plan"], ["sims"], ["run", "--weights", "a=b", "--weights", "c=d", "--note", "n"], ["score", "x"]):
                err = io.StringIO()
                with contextlib.redirect_stderr(err), tempfile.TemporaryDirectory() as d:
                    test = rt.Test(state=Path(d) / "s", work=Path(d) / "w", out=io.StringIO(), bench=mock.Mock(), sims=mock.Mock())
                    self.assertEqual(rt.main(argv, test=test), 1, argv)
                self.assertIn("the runs aren't TEST's", err.getvalue(), argv)

    def test_a_run_dev_has_is_refused(self):
        real = rd.runs
        for cell, split in (("star-7-10", "dev"), ("halve-7-20", "validation")):
            run = rt.Run(cell, "tcp", "off", 9)
            with mock.patch.object(rd, "runs", lambda s, salt: {**real(s, salt), **({run.id: run} if s == split else {})}):
                for call in (rt.spec_check, lambda: rt.everything(b"s")):
                    with self.assertRaisesRegex(Failed, f"^a run of replay-test's is one of {split}'s$"):
                        call()

    def test_a_run_another_test_has_is_refused(self):
        self.assertEqual(rt.names(rt.CELLS), {i.name for i in rt.everything(b"s").values()})

        def another(**cells):
            return mock.patch.dict(rt.TESTS, {"replay-test-2": rt.Spec(("new-seed",), cells, lambda *a: True, "x")})

        # One run of the first's: one cell, one of its seeds.
        for seeds in ((16, 17), (16,)):
            with another(**{"thin-15-10": {**REAL_CELLS["thin-15-10"], "seeds": seeds}}), self.assertRaisesRegex(
                    Failed, "^a run of replay-test's is one of replay-test-2's$"):
                rt.spec_check()
        # None of them, and the other's own list.
        mine = {"thin-15-10": {**REAL_CELLS["thin-15-10"], "seeds": (17, 18)}}
        with another(**mine):
            rt.spec_check()
            before = {k: getattr(rt, k) for k in ("TEST", "GROUPS", "CELLS", "RULE", "SPEC_SHA")}
            self.addCleanup(lambda: [setattr(rt, k, v) for k, v in before.items()])
            rt.choose("replay-test-2")
            with mock.patch.object(rt, "SPEC_SHA", rt.spec_sha()):
                rt.spec_check()
            with mock.patch.object(rt, "CELLS", REAL_CELLS), mock.patch.object(rt, "SPEC_SHA", "x"):
                with mock.patch.object(rt, "SPEC_SHA", rt.spec_sha()), self.assertRaisesRegex(Failed, "^a run of replay-test-2's is one of replay-test's$"):
                    rt.spec_check()
            rt.choose("replay-test")

    def test_no_seed_is_before_the_reserved_ones(self):
        # A list whose seeds and the constants agree, all of them DEV's: the rule on the seeds.
        with mock.patch.multiple(rt, NEW_SEEDS=(8, 9, 10, 11), CELLS={"star-7-10": {**REAL_CELLS["star-7-10"], "seeds": (8, 9, 10, 11)}}), \
                mock.patch.object(rt, "spec_sha", lambda: rt.SPEC_SHA), self.assertRaisesRegex(Failed, "isn't TEST's"):
            rt.spec_check()

    def test_the_environment_is_the_dev_corpus_with_the_suites_cells(self):
        from simlab import suite

        robust = {c["name"]: c for c in suite.TIERS["robust"]}
        for cell, c in rt.CELLS.items():
            base = robust.get(cell)
            if cell.startswith("star-") and c["group"] == "new-rate":
                v, r = cell.split("-")[1:]
                base = robust[f"star-{v}-10"]
                base = {**base, "env": {**base["env"], "STRIMS_SIM_CAL_SEED_UP_MBIT": r}}
            self.assertIsNotNone(base, cell)
            self.assertEqual(c["test"], base["test"], cell)
            self.assertEqual(c["env"], {**base["env"], **rd.CORPUS_ENV}, cell)
        self.assertEqual(rt.CELLS["thin-15-10"]["env"]["STRIMS_SIM_CAL_VIEWER_UP_MBIT"], "3")
        for cell, (family, rates) in rd.CELLS.items():
            if cell in rt.NEW_SEED_CELLS:
                self.assertEqual((rt.CELLS[cell]["family"], rt.CELLS[cell]["rates"]), (family, rates))

    def test_a_runs_settings_are_its_cells_and_its_stack_and_bucket(self):
        run = rt.Run("star-7-11", "chromium", "profiles", 9)
        env = rt.sim_env(run)
        self.assertEqual((env["STRIMS_SIM_RTC"], env["STRIMS_SIM_UPLINK_BURST"], env["STRIMS_SIM_HOSTILE"]), ("chromium", "profiles", "off"))
        self.assertEqual(rt.sim_env(rt.Run("star-7-11", "tcp", "off", 9))["STRIMS_SIM_RTC"], "off")
        self.assertEqual(env["STRIMS_SIM_CAL_SEED_UP_MBIT"], "11")
        cmd = rt.sim_command("/bin/sim", "calibration_star", env, 9, "/out")
        self.assertEqual(cmd[0], "/usr/bin/env")
        self.assertIn("STRIMS_SIM_SEED=9", cmd)
        self.assertIn("STRIMS_SIM_OUT=/out", cmd)
        self.assertNotIn("STRIMS_SIM_SEED=10", cmd)

    def test_the_tool_is_every_file_it_scores_with(self):
        self.assertEqual([f.name for f in rt.TOOL_FILES], ["replay_test.py", "replay_dev.py", "sim_obs.py", "dev_run.py", "score.py"])
        self.assertEqual(rt.EXTRACTOR, Path(sim_obs.__file__).resolve())
        with tempfile.TemporaryDirectory() as d:
            files = [Path(d) / f.name for f in rt.TOOL_FILES]
            for f, real in zip(files, rt.TOOL_FILES):
                f.write_bytes(real.read_bytes())
            with mock.patch.object(rt, "TOOL_FILES", files):
                seen = {rt.tool_sha()}
                for f in files:
                    f.write_bytes(f.read_bytes() + b"#")
                    seen.add(rt.tool_sha())
        self.assertEqual(len(seen), 6)

    def test_the_ids_are_a_salts(self):
        a, b = rt.everything(b"one"), rt.everything(b"two")
        self.assertFalse(set(a) & set(b))
        self.assertEqual(list(a), sorted(a))
        for run, i in a.items():
            self.assertRegex(run, r"^r[0-9a-f]{16}$")
            self.assertEqual(i.id, run)
        self.assertEqual(rt.Run("star-7-11", "tcp", "off", 9, b"x").id, rt.Run("star-7-11", "tcp", "off", 9, b"x").id)
        self.assertNotIn("star", "".join(a))

    def test_a_run_has_its_group_and_rates(self):
        self.assertEqual(rt.Run("halve-7-20", "tcp", "off", 9).group, "reserved")
        self.assertEqual(rt.Run("halve-7-20", "tcp", "off", 9).rates, ((0, "20"), (30, "10")))
        self.assertEqual(rt.Run("star-15-22", "tcp", "off", 9).group, "new-rate")
        self.assertEqual(rt.Run("star-15-10", "tcp", "off", 9).group, "new-seed")
        self.assertEqual(rt.Run("halve-7-20", "tcp", "off", 9).rate_at(45), "10")


class Order(unittest.TestCase):
    def test_the_stacks_and_buckets_are_in_their_order(self):
        keys = [rt.sort_key("stack,bucket", x) for x in ("tcp,off", "tcp,profiles", "chromium,off", "firefox,profiles", "str0m,off")]
        self.assertEqual(keys, sorted(keys))
        self.assertEqual([rt.sort_key("stack", x) for x in rd.STACKS], [0, 1, 2, 3])


class Seconds(unittest.TestCase):
    def test_each_cell_has_one(self):
        for cell in rt.CELLS:
            self.assertGreater(rt.seconds(cell), 0)
        self.assertEqual(rt.seconds("star-15-13"), 20)
        self.assertEqual(rt.seconds("star-7-13"), 7)


class Sims(Case):
    def test_the_corpus_is_made(self):
        out = self.sims()
        infos = self.infos()
        self.assertEqual(len(infos), 6)
        self.assertEqual({p.name for p in (self.twork / "obs" / "test").glob("*.jsonl")}, {f"{n}.jsonl" for n in infos})
        for n, i in infos.items():
            facts = json.loads((self.twork / f"obs/test/{n}.json").read_text())
            self.assertEqual(set(facts), {"split", "stack", "bucket", "links", "units", "secs"})
            self.assertEqual(facts["split"], "test")
            truth = json.loads((self.truth / f"test/{n}.json").read_text())
            self.assertEqual({r[5] for r in truth["rows"]}, {None})
            self.assertTrue(truth["rows"])
        self.assertEqual({p.stat().st_mtime for p in (self.twork / "obs" / "test").iterdir()}, {0.0})
        named = json.loads((self.truth / "map.json").read_text())
        self.assertEqual(named, {n: {"name": i.name, "group": i.group, "uplink": [list(r) for r in i.rates]} for n, i in infos.items()})
        self.assertEqual({tuple(map(tuple, m["uplink"])) for m in named.values() if m["group"] == "new-rate"}, {((0, "13"),)})
        manifest = rt.Truth(self.truth).manifest
        self.assertEqual((len(manifest["runs"]), manifest["refused"]), (6, {}))
        self.assertEqual(manifest["commit"], rt.CORPUS_COMMIT)
        self.assertIn("control runs' lines are DEV's", out)
        self.assertIn("TEST's corpus: 6 runs of 6", out)
        self.assertFalse(list(self.truth.glob(".*")))
        self.assertFalse((self.twork / "study").exists())
        self.assertEqual(list(self.truth.glob(".sims-*")), [])
        # The sims' own tables hold the truth, and none is left.
        self.assertEqual(sorted(p.name for p in self.twork.iterdir()), ["obs"])

    def test_the_whole_corpus_is_made_once(self):
        self.sims()
        calls = len((self.tmp / "strims-sim.log").read_text().splitlines())
        out = self.sims()
        self.assertIn("is whole: 6 runs, 0 left out", out)
        self.assertEqual(len((self.tmp / "strims-sim.log").read_text().splitlines()), calls)

    def test_nothing_under_the_checkout_names_a_run_or_tells_its_truth(self):
        self.sims()
        for path in self.twork.rglob("*"):
            name = str(path.relative_to(self.twork))
            self.assertIsNone(td.NAMED.search(name), name)
            if path.is_file():
                text = path.read_text(errors="replace")
                self.assertNotIn(str(td.TRUTH), text)
                self.assertNotIn("avail", text)
                for cell in [*SMALL_CELLS, *rd.RESERVED_CELLS]:
                    self.assertNotIn(cell, text, path)
                self.assertIsNone(td.KEYS.search(text), path)

    def test_the_truths_directory_is_its_owners(self):
        self.sims()
        self.assertEqual(self.truth.stat().st_mode & 0o777, 0o700)

    def test_the_environment_of_a_sim_is_the_specs_alone(self):
        os.environ["STRIMS_SIM_TICK_US"] = "5"
        os.environ["STRIMS_SIM_HOSTILE"] = "mix"
        os.environ["OTHER"] = "kept"
        self.sims()
        calls = [json.loads(x) for x in (self.tmp / "strims-sim.log").read_text().splitlines()]
        self.assertEqual(len(calls), 7)  # 1 control, 6 TEST
        infos = {i.id: i for i in self.infos().values()}
        for c in calls:
            env = c["strims"]
            self.assertNotIn("STRIMS_SIM_TICK_US", env)
            self.assertEqual(env["STRIMS_SIM_CHUNK"] if "STRIMS_SIM_CHUNK" in env else "4096", "4096")
            self.assertEqual(c["args"][:2], ["--exact", "calibration_star"])
            self.assertIn("STRIMS_SIM_OUT", env)
            self.assertIn("STRIMS_SIM_SEED", env)
            self.assertEqual(env["STRIMS_SIM_HOSTILE"], "off")
        want = {}
        for i in infos.values():
            want[i.id] = {**rt.sim_env(i), "STRIMS_SIM_SEED": str(i.seed)}
        got = {}
        for c in calls[1:]:
            env = dict(c["strims"])
            out = Path(env.pop("STRIMS_SIM_OUT"))
            got[out.name] = env
        self.assertEqual(got, want)

    def test_a_sim_binary_that_isnt_the_corpus_is_refused(self):
        bad = [
            (dict(commit="0" * 40, dirty=False, binary_sha256="x"), None),
            (dict(commit=rt.CORPUS_COMMIT, dirty=True, binary_sha256="x"), None),
            (dict(commit=rt.CORPUS_COMMIT, dirty=None, binary_sha256="x"), None),
            (dict(commit=rt.CORPUS_COMMIT, dirty=False, binary_sha256=None), None),
            (dict(commit=rt.CORPUS_COMMIT, dirty=False, binary_sha256="x"), "strims-sim-other"),
        ]
        for provenance, label in bad:
            self.sims_helper = FakeSims(str(self.sim), label, provenance)
            code, _, err = self.tcli("sims")
            self.assertEqual(code, 1)
            self.assertIn("TEST's is", err)
            self.assertFalse(self.truth.exists())

    def test_the_control_refuses_other_lines(self):
        real = td.run_rows

        def other(name):
            run = real(name)
            run["windows"] = [[*w[:4], 0, w[5]] for w in run["windows"]] if name.endswith("-s1") else run["windows"]
            run["meter"] = run["meter"]
            run["sends"] = run["sends"][:-1] if name.endswith("-s1") else run["sends"]
            return run

        with mock.patch.object(td, "run_rows", other):
            code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("aren't the DEV corpus's", err)
        self.assertFalse((self.truth / "manifest.json").exists())
        # Nothing of TEST's was made.
        self.assertFalse((self.twork / "obs").exists())

    def test_the_control_is_devs_runs_once_a_binary(self):
        self.sims()
        folds = self.sims_helper.folds
        self.assertEqual([len(f) for f in folds[:1]], [1])
        (job,) = folds[0]
        self.assertEqual((job["cell"], job["seed"], job["arm"]), ("star-7-10", 1, rt.SIM_LABEL))
        self.assertEqual((job["commit"], job["dirty"]), (rt.CORPUS_COMMIT, False))
        dev = json.loads((self.state / "replay-truth/manifest.json").read_text())["runs"]
        self.assertIn(job["k"], dev)
        # Nothing of it is kept.
        self.assertFalse((self.twork / "obs" / "dev").exists())

    def test_no_dev_corpus_no_sims(self):
        shutil.rmtree(self.state / "replay-truth")
        code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("no DEV corpus", err)

    def test_a_stopped_call_goes_on(self):
        clock = Clock(0.0)
        self.sims_helper.after.append(lambda jobs: setattr(clock, "t", clock.t + 100))
        h = self.make_harness(clock=clock, limit=350)
        with mock.patch.object(rt, "BATCH", 2):
            code, out, err = self.tcli("sims", harness=h, out=h.out)
        self.assertEqual((code, err), (rt.UNFINISHED, ""))
        self.assertIn("call again", out)
        self.assertFalse((self.truth / "manifest.json").exists())
        made = len(list((self.truth / "test").glob("*.json")))
        self.assertIn(made, (2, 4))
        with mock.patch.object(rt, "BATCH", 2):
            self.sims()
        self.assertEqual(len(list((self.truth / "test").glob("*.json"))), 6)
        # A whole run isn't made again.
        self.assertEqual(sum(len(f) for f in self.sims_helper.folds), 1 + 6)

    def test_a_batch_that_cant_fit_a_call_is_refused(self):
        real, calls = rd.run_all, []

        def past_the_control(*a, **k):
            calls.append(1)
            if len(calls) > 1:
                raise rd.Overran("past")
            return real(*a, **k)

        with mock.patch.object(rt.rd, "run_all", past_the_control):
            code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("it must fit one", err)
        # The control's own limit.
        shutil.rmtree(self.truth)
        with mock.patch.object(rt.rd, "run_all", side_effect=rd.Overran("past")):
            code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("past: nearly a whole call", err)

    def test_a_failing_sim_fails_the_call_and_keeps_its_log_alone(self):
        Path(str(self.sim) + ".fail").write_text("")
        code, out, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("a sim failed", err)
        self.assertFalse(list(self.truth.glob(".sims-*")))
        kept = list((self.truth / "failed").iterdir())
        self.assertTrue(kept)
        self.assertIn("a panic", kept[0].read_text())
        self.assertFalse((self.twork / "obs").exists())

    def test_a_run_sim_obs_refuses_is_left_out_and_counted(self):
        real = td.run_rows

        def relinked(name):
            run = real(name)
            return {**run, "relinked": 3} if name == "star-3-5-tcp-off-s9" else run

        with mock.patch.object(td, "run_rows", relinked):
            out = self.sims()
        manifest = rt.Truth(self.truth).manifest
        (gone,) = manifest["refused"]
        self.assertIn("past its first", manifest["refused"][gone])
        self.assertEqual(json.loads((self.truth / "refused.json").read_text()), manifest["refused"])
        self.assertEqual(len(manifest["runs"]), 5)
        self.assertNotIn(gone, manifest["runs"])
        self.assertIn("reserved: 1 of 2 runs left out (a viewer's link past its first)", out)
        self.assertNotRegex(out, td.NAMED)
        # And it is made nothing of when the corpus is whole.
        self.assertIn("is whole: 5 runs, 1 left out", self.sims())
        self.assertFalse((self.twork / f"obs/test/{gone}.jsonl").exists())

    def test_a_run_the_lake_lacks_fails_the_call_and_isnt_left_out(self):
        real = sim_obs.lake
        with mock.patch.object(sim_obs, "lake", lambda sql, **p: [r for r in real(sql, **p)][1:]):
            code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("lacks 1 of its", err)
        self.assertFalse((self.truth / "refused.json").exists())

    def test_what_a_killed_call_left_is_removed(self):
        self.sims()
        for d in (".sims-x", ".control-x", ".remade-x"):
            (self.truth / d).mkdir()
            (self.truth / d / "link_writes.csv").write_text("x")
        self.sims()
        self.assertEqual(list(self.truth.glob(".*")), [])

    def test_the_spec_mustnt_change_under_a_corpus(self):
        with mock.patch.object(rt, "BATCH", 1), mock.patch.object(rt.Test, "close", side_effect=KeyboardInterrupt):
            self.tcli("sims")
        with mock.patch.multiple(rt, spec_sha=lambda: "other", SPEC_SHA="other"):
            code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("another spec", err)

    def test_one_call_at_a_time(self):
        with self.make_harness().lock():
            code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("another replay_test.py call holds", err)

    def test_plan_changes_nothing(self):
        before = {p for p in self.tmp.rglob("*")}
        code, out, err = self.tcli("plan")
        self.assertEqual((code, err), (0, ""))
        self.assertIn("TEST: 6 runs", out)
        self.assertIn("new-rate: 2 runs, 1 cells of 2 runs, seeds 9-9", out)
        self.assertNotRegex(out, td.NAMED)
        self.assertIn("TEST hasn't been started", out)
        self.assertEqual({p for p in self.tmp.rglob("*")}, before)

    def test_a_charged_test_without_its_corpus_makes_no_more(self):
        self.state.mkdir(exist_ok=True)
        (self.state / "replay-test.jsonl").write_text(json.dumps(START) + "\n")
        code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("was charged", err)

    def test_build_builds_the_bench(self):
        code, out, err = self.tcli("build")
        self.assertEqual((code, err), (0, ""))
        self.assertIn("record: TEST hasn't been started", out)
        self.assertIn(f"meter_bench: {self.fake}", out)
        (self.state / "replay-test.jsonl").write_text(json.dumps(START) + "\n")
        self.assertIn("started t, not scored", self.tcli("build")[1])

    def test_the_sims_need_room(self):
        with mock.patch.object(rd, "FREE_GB", 10**9):
            code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("GB free", err)
        self.assertEqual(self.sims_helper.folds, [])

    def test_a_second_binary_is_checked_too(self):
        clock = Clock(0.0)
        self.sims_helper.after.append(lambda jobs: setattr(clock, "t", clock.t + 100))
        h = self.make_harness(clock=clock, limit=350)
        with mock.patch.object(rt, "BATCH", 2):
            self.assertEqual(self.tcli("sims", harness=h, out=h.out)[0], rt.UNFINISHED)
        first = [[j["seed"] for j in jobs] for jobs in self.sims_helper.folds]
        self.sims_helper.provenance = {**self.sims_helper.provenance, "binary_sha256": "t" * 64}
        self.sims()
        second = [[j["seed"] for j in jobs] for jobs in self.sims_helper.folds[len(first):]]
        # DEV's seed is 1, TEST's are 9.
        self.assertEqual((first[0], second[0]), ([1], [1]))
        self.assertEqual({s for jobs in second[1:] for s in jobs}, {9})
        made = rt.file_sha(rt.EXTRACTOR)
        self.assertEqual(json.loads((self.truth / "meta.json").read_text())["control"], [["s" * 64, made], ["t" * 64, made]])

    def rewrite(self, name, o):
        """Writes one of the truth's JSON files, which are read-only."""
        path = self.truth / name
        path.unlink()
        path.write_text(json.dumps(o, sort_keys=True) + "\n")

    def another_sim_obs(self):
        """Another sim_obs.py than the one a corpus was made by."""
        path = self.tmp / "sim_obs.py"
        path.write_bytes(rt.EXTRACTOR.read_bytes() + b"#")
        return mock.patch.object(rt, "EXTRACTOR", path)

    def test_a_corpus_under_way_is_one_sim_obss(self):
        self.half()
        n = len(self.sims_helper.folds)
        meta = json.loads((self.truth / "meta.json").read_text())
        self.assertEqual(meta["sim_obs_sha256"], rt.file_sha(rt.EXTRACTOR))
        with self.another_sim_obs():
            code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("another spec, binary or sim_obs.py", err)
        # As is one that names none.
        self.rewrite("meta.json", {k: v for k, v in meta.items() if k != "sim_obs_sha256"})
        code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("another spec, binary or sim_obs.py", err)
        self.assertEqual(len(self.sims_helper.folds), n)
        self.assertFalse((self.truth / "manifest.json").exists())
        self.rewrite("meta.json", meta)
        self.sims()
        self.assertEqual(rt.Truth(self.truth).manifest["sim_obs_sha256"], meta["sim_obs_sha256"])

    def test_a_second_sim_obs_is_checked_too(self):
        self.sims()
        mine = rt.file_sha(rt.EXTRACTOR)
        for control in ([["s" * 64, mine]], ["s" * 64]):
            # A whole corpus's meta, and one of before the sim_obs.py was in it.
            meta = json.loads((self.truth / "meta.json").read_text())
            self.rewrite("meta.json", {**meta, "control": control})
            shutil.rmtree(self.twork)
            n = len(self.sims_helper.folds)
            with self.another_sim_obs():
                theirs = rt.file_sha(rt.EXTRACTOR)
                self.sims()
                self.assertEqual([[j["seed"] for j in jobs] for jobs in self.sims_helper.folds[n:]], [[1], [9] * 6])
                # Once.
                shutil.rmtree(self.twork)
                self.sims()
                self.assertEqual(len(self.sims_helper.folds), n + 3)
            self.assertEqual(json.loads((self.truth / "meta.json").read_text())["control"], [*control, ["s" * 64, theirs]])

    def test_another_sim_obss_lines_are_neither_devs_nor_the_corpuss(self):
        self.sims()
        observations = rd.observations
        mark = lambda run: (observations(run)[0] + ["{}"], *observations(run)[1:])  # noqa: E731
        # Those of every run: the control stops it, though the binary's passed.
        shutil.rmtree(self.twork)
        n = len(self.sims_helper.folds)
        with self.another_sim_obs(), mock.patch.object(rt.rd, "observations", mark):
            code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("aren't the DEV corpus's: the sims, the binary or sim_obs.py isn't DEV's", err)
        self.assertEqual([len(f) for f in self.sims_helper.folds[n:]], [1])
        # Those of TEST's alone: they aren't the manifest's, which names its own.
        mine = rt.file_sha(rt.EXTRACTOR)[:12]
        manifest = json.loads((self.truth / "manifest.json").read_text())
        for made, said in ((True, f"of sim_obs.py {mine}, not of this one"), (False, "a sim_obs.py it has no sha256 of")):
            if not made:
                del manifest["sim_obs_sha256"]
                self.rewrite("manifest.json", manifest)
            calls = []

            def tests(run):
                calls.append(1)
                return mark(run) if len(calls) > 1 else observations(run)

            meta = json.loads((self.truth / "meta.json").read_text())
            self.rewrite("meta.json", {**meta, "control": []})
            with self.another_sim_obs(), mock.patch.object(rt.rd, "observations", tests):
                code, _, err = self.tcli("sims")
            self.assertEqual(code, 1)
            self.assertIn("a run made again isn't the manifest's: the corpus's lines are", err)
            self.assertIn(said, err)
            self.assertFalse((self.twork / "obs").exists())

    def test_a_run_whose_frames_are_out_of_place_fails_the_call(self):
        real = td.run_rows

        def out_of_place(name):
            run = real(name)
            return {**run, "env": {**run["env"], "STRIMS_SIM_RTC": "off"}} if name == "star-3-5-tcp-off-s9" else run

        with mock.patch.object(td, "run_rows", out_of_place):
            code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertRegex(err, r"r[0-9a-f]{16}: its frames aren't where its lines put them \(3 stretches with over 256 bytes of no frame")
        self.assertNotRegex(err, td.NAMED)
        # It isn't left out.
        self.assertFalse((self.truth / "refused.json").exists())
        self.assertFalse((self.truth / "manifest.json").exists())
        (bad,) = [n for n, i in self.infos().items() if i.name == "star-3-5-tcp-off-s9"]
        self.assertFalse(list(self.twork.rglob(f"{bad}*")) + list(self.truth.rglob(f"{bad}*")))
        self.sims()

    def test_a_streams_probe_without_its_bytes_written_fails_the_call(self):
        real = td.run_rows

        def null(name):
            run = real(name)
            return {**run, "env": {**run["env"], "STRIMS_SIM_RTC": "off"}, "probes": [[*q[:3], None] for q in run["probes"]]}

        with mock.patch.object(td, "run_rows", null):
            code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("path_probes.written is NULL", err)

    def test_the_control_checks_the_lines_and_the_facts(self):
        observations, facts_of = rd.observations, rd.facts_of

        def lines(run):
            got, wrote, checks = observations(run)
            return got + ['{"ev":"o"}'], wrote, checks

        for name, other in (("observations", lines), ("facts_of", lambda run, info: {**facts_of(run, info), "secs": 59})):
            with mock.patch.object(rt.rd, name, other):
                code, _, err = self.tcli("sims")
            self.assertEqual(code, 1, name)
            self.assertIn("aren't the DEV corpus's", err, name)
            self.assertFalse((self.twork / "obs").exists(), name)

    def test_meta_is_one_binarys_inputs(self):
        self.sims()
        with self.assertRaisesRegex(Failed, "another spec, binary or sim_obs.py"):
            self.make_harness().meta("strims-sim-other", self.sims_helper.provenance)

    def test_only_a_second_link_leaves_a_run_out(self):
        real = td.run_rows

        def other_stream(name):
            run = real(name)
            return {**run, "env": {**run["env"], "STRIMS_SIM_CHUNK": "1"}} if name == "star-3-5-tcp-off-s9" else run

        def both(name):
            run = other_stream(name)
            return {**run, "relinked": 3} if name == "star-3-5-tcp-off-s9" else run

        for rows in (other_stream, both):
            with mock.patch.object(td, "run_rows", rows):
                code, _, err = self.tcli("sims")
            self.assertEqual(code, 1)
            self.assertIn("STRIMS_SIM_CHUNK is 1", err)
            self.assertFalse((self.truth / "refused.json").exists())
            self.assertFalse((self.truth / "manifest.json").exists())

    def test_a_run_without_a_sample_to_score_is_left_out_before_any_charge(self):
        real = td.run_rows
        for what, change in (("no budget", lambda m: [*m[:3], None, *m[4:]]), ("no capacity", lambda m: [m[0], None, *m[2:]]),
                             ("no truth", lambda m: [*m[:2], None, *m[3:]])):
            shutil.rmtree(self.truth, ignore_errors=True)
            shutil.rmtree(self.twork, ignore_errors=True)

            def blind(name):
                run = real(name)
                return {**run, "meter": [change(m) for m in run["meter"]]} if name == "star-3-5-tcp-off-s9" else run

            with mock.patch.object(td, "run_rows", blind):
                out = self.sims()
            self.assertIn("reserved: 1 of 2 runs left out (no sample to score)", out, what)
            self.assertEqual(set(rt.Truth(self.truth).manifest["refused"].values()), {rt.UNSCORABLE})
            self.assertEqual(len(rt.Truth(self.truth).runs), 5)

    def test_a_fold_past_the_calls_limit_is_the_next_calls(self):
        calls = []

        def past(jobs):
            calls.append(1)
            if len(calls) == 3:
                raise rd.Overran("_fold ran past 5 s")

        self.sims_helper.after.append(past)
        with mock.patch.object(rt, "BATCH", 2):
            code, out, err = self.tcli("sims")
        self.assertEqual((code, err), (rt.UNFINISHED, ""))
        self.assertIn("call again", out)
        self.assertEqual(len(list((self.truth / "test").glob("*.json"))), 2)
        self.sims()

    def test_a_child_past_its_limit_overran(self):
        real = rt.spawn
        with mock.patch.object(rt, "spawn", lambda cmd, cwd, **kw: real([sys.executable, "-c", "import time;time.sleep(60)"], cwd, **kw)):
            t = time.monotonic()
            with self.assertRaises(rd.Overran):
                rt.Sims().child(["_fold"], 0.3)
        self.assertLess(time.monotonic() - t, 20)

    def test_a_signal_is_not_a_failed_sim(self):
        with mock.patch.object(rt.rd, "run_all", side_effect=rd.Stopped("stopped by SIGTERM")):
            code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("stopped by SIGTERM", err)
        self.assertNotIn("a sim failed", err)
        self.assertFalse((self.truth / "failed").exists())

    def half(self):
        """A corpus under way, its runs made and not closed."""
        with mock.patch.object(rt.Test, "close", side_effect=Failed("stopped")):
            self.assertEqual(self.tcli("sims")[0], 1)
        return next(iter(self.infos()))

    def broken(self, n):
        """Ways a run's files aren't whole: [(file, its bytes after), ...]."""
        obs, facts, truth = self.twork / f"obs/test/{n}.jsonl", self.twork / f"obs/test/{n}.json", self.truth / f"test/{n}.json"
        lines = obs.read_bytes()
        out = [(obs, b""), (obs, lines[:-1]), (obs, lines[: len(lines) // 2]), (obs, b"\n".join(lines.split(b"\n")[:-2]) + b"\n"),
               (obs, b"\0" * len(lines)), (obs, lines[:-1] + b"x"),
               (obs, b"\n".join(lines.split(b"\n")[:-2]) + b'\n{"ev":"o","t":60000000,"o":"taken"}\n')]
        for q in (facts, truth):
            whole = q.read_bytes()
            out += [(q, b""), (q, whole[:-3]), (q, b"{}\n"), (q, b"[]\n")]
        return out

    def test_a_file_that_isnt_whole_isnt_made(self):
        n = self.half()
        for q, raw in self.broken(n):
            whole = q.read_bytes()
            self.assertTrue(self.make_harness().made(n, self.infos()[n]))
            q.chmod(0o644)
            q.write_bytes(raw)
            self.assertFalse(self.make_harness().made(n, self.infos()[n]), (q, len(raw)))
            q.write_bytes(whole)
        # It is made again by the next call, alone.
        folds = len(self.sims_helper.folds)
        obs = self.twork / f"obs/test/{n}.jsonl"
        obs.write_bytes(whole := obs.read_bytes()[:-10])
        self.sims()
        self.assertEqual([[j["k"] for j in f] for f in self.sims_helper.folds[folds:]], [[n]])
        self.assertGreater(obs.stat().st_size, len(whole))

    def test_a_corpus_isnt_closed_over_a_file_that_isnt_whole(self):
        n = self.half()
        for q, raw in self.broken(n):
            whole = q.read_bytes()
            real = rt.Test.settle

            def settle(this, infos):
                real(this, infos)
                q.chmod(0o644)
                q.write_bytes(raw)

            # The file breaks after its run was seen made.
            with mock.patch.object(rt.Test, "settle", settle):
                code, _, err = self.tcli("sims")
            self.assertEqual(code, 1, q)
            self.assertIn("files aren't whole", err)
            self.assertFalse((self.truth / "manifest.json").exists())
            q.chmod(0o644)
            q.write_bytes(whole)
        self.sims()

    def test_the_corpus_is_on_disk_before_its_manifest(self):
        events, sync, real = [], os.sync, rt.durably
        with mock.patch.object(rt.os, "sync", lambda: (events.append("sync"), sync())), \
                mock.patch.object(rt, "durably", lambda q, data: (events.append(q.name), real(q, data))):
            self.sims()
        self.assertEqual(events, ["salt", "meta.json", "meta.json", "map.json", "sync", "manifest.json"])

    def test_a_batch_has_the_calls_time_left(self):
        clock, limits, seen = Clock(0.0), [], []
        real = rd.run_all

        def run_all(tasks, limit, cwd, done=None, slots=None):
            seen.append((limit, slots))
            clock.t += 50
            return real(tasks, 30, cwd, done, slots)

        fold = self.sims_helper.fold
        self.sims_helper.fold = lambda jobs, staging, limit: (limits.append(limit), fold(jobs, staging, limit))
        h = self.make_harness(clock=clock, limit=700)
        with mock.patch.object(rt.rd, "run_all", run_all), mock.patch.object(rt, "BATCH", 3):
            self.assertEqual(self.tcli("sims", harness=h, out=h.out)[0], 0)
        self.assertEqual(seen, [(700, rt.SLOTS), (650, rt.SLOTS), (600, rt.SLOTS)])
        self.assertEqual(limits, [650, 600, 550])

    def test_the_corpus_needs_no_checkout(self):
        self.sims()
        before = {q.relative_to(self.twork): q.read_bytes() for q in self.twork.rglob("*") if q.is_file()}
        truth = {q: q.read_bytes() for q in self.truth.rglob("*") if q.is_file()}
        inodes = {q: q.stat().st_ino for q in truth}
        shutil.rmtree(self.twork)
        out = self.sims()
        self.assertIn("making 6 of 6 runs' lines and facts again", out)
        self.assertEqual({q.relative_to(self.twork): q.read_bytes() for q in self.twork.rglob("*") if q.is_file()}, before)
        self.assertEqual({q: q.read_bytes() for q in self.truth.rglob("*") if q.is_file()}, truth)
        self.assertEqual({q: q.stat().st_ino for q in truth}, inodes)
        self.assertEqual({q.stat().st_mtime for q in (self.twork / "obs" / "test").iterdir()}, {0.0})
        # One damaged file is one run's sims, and another checkout's lines are linked.
        n = len(self.sims_helper.folds)
        q = next((self.twork / "obs/test").glob("*.jsonl"))
        q.chmod(0o644)
        q.write_text("x")
        self.sims()
        self.assertEqual([len(f) for f in self.sims_helper.folds[n:]], [1])
        self.assertEqual({q.relative_to(self.twork): q.read_bytes() for q in self.twork.rglob("*") if q.is_file()}, before)

    def test_lines_made_again_must_be_the_manifests(self):
        self.sims()
        shutil.rmtree(self.twork)
        observations = rd.observations
        with mock.patch.object(rt.rd, "observations", lambda run: (observations(run)[0] + ["{}"], *observations(run)[1:])):
            code, _, err = self.tcli("sims")
        self.assertEqual(code, 1)
        self.assertIn("a run made again isn't the manifest's\n", err)
        self.assertFalse((self.twork / "obs").exists())
        self.assertFalse(list(self.truth.glob(".remade-*")))


@td.needs_sandbox
class Programs(Case):
    """TEST of a hand net and a program, `uplink` at a commit."""

    def setUp(self):
        super().setUp()
        self.sims()

    def run_test(self, *more, meter=f"uplink@{td.COMMIT[:9]}", note="uplink"):
        return self.tcli("run", "--weights", f"hand={self.hand}", "--meters", meter, "--note", note, *more)

    def score(self):
        return self.tcli("score", str(self.twork / "run"))

    def crash(self, effect=Failed("a defect")):
        """A start whose passes of replays raise `effect`."""
        real = rd.run_all

        def run_all(tasks, *a):
            tasks = list(tasks)
            if isinstance(tasks[0][0], tuple):
                raise effect
            return real(tasks, *a)

        with mock.patch.object(rt.rd, "run_all", run_all):
            return self.run_test()

    def per_run(self):
        return json.loads((self.truth / "per-run.json").read_text())

    def refused(self, code, err, why):
        self.assertEqual(code, 1)
        self.assertIn(why, err)
        self.assertEqual(self.records(), [])
        self.assertFalse((self.twork / "run").exists())

    def test_a_program_is_scored_beside_the_weights(self):
        code, out, err = self.run_test()
        self.assertEqual((code, err), (0, ""))
        records = self.records()
        self.assertEqual([r["kind"] for r in records], ["start", "replayed", "scored"])
        sha = rt.file_sha(self.program)
        want = {"uplink": {"meter": "uplink", "commit": td.COMMIT, "bench_sha256": sha}}
        self.assertEqual((records[0]["meters"], records[0]["weights"]), (want, {"hand": rt.sha256(self.hand.read_bytes())}))
        self.assertEqual(records[0]["bench_sha256"], rt.sha256(td.FAKE.encode()))
        own = self.twork / "run/benches/uplink"
        self.assertEqual((own.read_bytes(), own.stat().st_mode & 0o777), (self.program.read_bytes(), 0o555))
        self.assertEqual((self.twork / "run/meter_bench").read_bytes(), self.fake.read_bytes())
        # Its readings are its own, the hand net's and main's as ever.
        for stats in self.per_run().values():
            for meter, reads in (("uplink", 800_000), ("hand", 600_000), ("main_capacity", 500_000)):
                self.assertAlmostEqual(stats[meter]["e50"], math.log2(reads / td.TRUTH), places=9, msg=meter)
        summary = json.loads((self.twork / "run/summary.json").read_text())
        self.assertEqual((summary["meters"], summary["headline"]["uplink"]["runs"]), (want, 6))
        self.assertEqual([r["meters"] for r in records], [want] * 3)
        self.assertEqual((self.candidates.remade, self.candidates.asked), ([(td.COMMIT, sha)], [(td.COMMIT[:9], rt.FRESH_LIMIT)]))
        self.assertIn(f"program uplink: uplink at {td.COMMIT[:12]}, meter_bench {sha[:12]}", out)
        self.assertIn("its one use, 6 runs, hand, uplink", out)
        self.assertIn("canary: looped2.json reads as by the frozen bench on 2 runs, 0 of them", out)
        # The tables again, by the record alone.
        self.assertEqual(self.score()[0], 0)
        self.assertEqual(self.candidates.asked, [(td.COMMIT[:9], rt.FRESH_LIMIT)])

    def test_weights_alone_are_recorded_as_ever(self):
        self.run_test()
        first = self.records()[0]
        shutil.rmtree(self.twork / "run")
        shutil.rmtree(self.state / "replay-test")
        for q in (self.state / "replay-test.jsonl", self.truth / "started.json", self.truth / "per-run.json"):
            q.unlink()
        self.assertEqual(self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"cand={self.cand}", "--note", "n")[0], 0)
        start = self.records()[0]
        self.assertEqual(set(start), {"kind", "time", "dir", "weights", "note", "hand", "quiet", "spec_sha256", "corpus_sha256", "dev_bench_sha256",
                                      "bench_sha256", "tool_sha256", "commit", "dirty"})
        self.assertEqual(set(first) - set(start), {"meters"})
        replayed, scored = self.records()[1:]
        self.assertEqual(set(replayed), {"kind", "time", "dir", "bench_sha256", "readings_sha256", "missing"})
        self.assertEqual(set(scored), {"kind", "time", "dir", "weights", "bench_sha256", "tool_sha256", "readings_sha256", "by", "per_run_sha256",
                                       "tables_sha256", "summary_sha256"})
        self.assertNotIn("meters", json.loads((self.twork / "run/summary.json").read_text()))
        self.assertFalse((self.twork / "run/benches").exists())

    def test_a_program_is_named_by_its_meter_or_another_name(self):
        code, out, err = self.run_test("--meters", f"base=main@{td.COMMIT}")
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(list(self.records()[0]["meters"]), ["uplink", "base"])
        self.assertEqual({round(x["base"]["e50"], 9) for x in self.per_run().values()}, {round(math.log2(1 / td.TRUTH), 9)})

    def test_what_names_no_program_spends_nothing(self):
        for meter, why in (("uplink", "[NAME=]METER@SHA"), ("uplink@", "[NAME=]METER@SHA"), ("@x", "1-14 letters"), ("hand=uplink@x", "named twice"),
                           ("main_budget=main@x", "1-14 letters"), (f"a=looped:w@{td.COMMIT}", "named by one of the bench's meters"),
                           ("uplink@beef", "beef names no commit here; nothing is spent (`replay_test.py build --commit beef`"),
                           (f"gcc@{td.COMMIT}", "the bench refused gcc (nothing is spent)")):
            code, _, err = self.run_test(meter=meter)
            self.refused(code, err, why)
        code, _, err = self.tcli("run", "--weights", f"hand={self.hand}", "--note", "n")
        self.refused(code, err, "two meters or more")

    def test_a_bench_that_reads_the_canary_otherwise_spends_nothing(self):
        self.change(self.program, td.FAKE.replace("cap + net", "cap * (1 + (weights != meter)) + net"))
        code, _, err = self.run_test()
        self.refused(code, err, "doesn't read looped2.json as the frozen one")
        self.assertIn("nothing is spent", err)
        # Nor, once charged, is anything called unspent.
        self.change(self.program, td.FAKE + "# a candidate\n")
        self.crash()
        rd.CANARY.write_text('{"cap": 1}\n')
        with mock.patch.object(rt, "tool_sha", lambda: "another"):
            code, _, err = self.run_test("--restart", "fixed")
        self.assertEqual((code, len(self.records())), (1, 3))
        self.assertIn("isn't the canary's weights", err)
        self.assertIn("TEST is charged already", err)
        self.assertNotIn("nothing is spent", err)

    def test_a_meter_that_reads_what_comes_later_spends_nothing(self):
        start = "for line in open(obs) if obs else sys.stdin:"
        self.change(self.program, td.FAKE.replace(start, f"given = list(open(obs) if obs else sys.stdin)\ncap += len(given) * (meter == 'uplink')\nfor line in given:"))
        code, _, err = self.run_test()
        self.refused(code, err, "the canary: uplink: its readings to 26 s aren't those of the lines to 26 s alone")
        self.assertIn("nothing is spent", err)

    def test_a_kept_bench_its_commit_doesnt_make_again_spends_nothing(self):
        self.candidates.rebuilt = "e" * 64
        code, _, err = self.run_test()
        self.refused(code, err, f"{td.COMMIT[:12]} built from nothing is eeeeeeeeeeee; nothing is spent")
        # A commit is built again once, whatever of it is a program.
        self.candidates.rebuilt, self.candidates.remade = None, []
        self.crash()
        self.assertEqual(len(self.candidates.remade), 1)
        self.assertEqual(self.run_test()[0], 0)
        self.assertEqual(len(self.candidates.remade), 1)

    def test_one_commits_programs_are_built_again_once(self):
        self.assertEqual(self.run_test("--meters", f"base=main@{td.COMMIT}")[0], 0)
        self.assertEqual(len(self.candidates.remade), 1)

    def test_every_replay_of_a_program_is_whole_before_the_charge(self):
        # A pass over every run but for whose last replay all is well.
        real, ran = rd.run_all, []

        def run_all(tasks, *a):
            tasks = list(tasks)
            ran.append([t[0] for t in tasks])
            got = real(tasks, *a)
            if isinstance(tasks[0][0], str) and tasks[0][0].startswith("uplink's") and len(tasks) == len(self.infos()):
                spoil(tasks[-1])
            return got

        def short(task):
            to = Path(task[2])
            to.write_text("".join(to.read_text().splitlines(keepends=True)[:-1]))

        def crash(task):
            raise Failed(f"{task[0]}: \x1b")

        for spoil, why in ((short, "uplink's replay of r[0-9a-f]{16} isn't whole; nothing is spent"), (crash, "uplink's r[0-9a-f]{16}: \x1b; nothing is spent")):
            with mock.patch.object(rt.rd, "run_all", run_all):
                code, _, err = self.run_test()
            self.assertRegex(err, why)
            self.refused(code, err, "")
            self.assertEqual(list(self.twork.glob("check-*")), [])
            self.assertEqual(set(ran[-1]), {f"uplink's {n}" for n in self.infos()})
        with mock.patch.object(rt.rd, "run_all", side_effect=rd.Overran("past")):
            self.refused(*self.run_test()[::2], "the canary: past; nothing is spent")

        def overran(task):
            raise rd.Overran("past")

        spoil = overran
        with mock.patch.object(rt.rd, "run_all", run_all):
            code, out, err = self.run_test()
        self.assertEqual((code, err, self.records()), (rt.UNFINISHED, "", []))
        # Nothing of it stays, and the start's own pass is another.
        spoil = lambda task: self.assertEqual(self.records(), [])
        ran.clear()
        with mock.patch.object(rt.rd, "run_all", run_all):
            self.assertEqual(self.run_test()[0], 0)
        self.assertEqual([len(x) for x in ran if isinstance(x[0], str) and x[0].startswith("uplink's")], [6])
        self.assertEqual([len(x) for x in ran if isinstance(x[0], tuple)], [12])

    def test_a_program_that_crashes_on_a_run_spends_nothing(self):
        infos = self.infos()
        (n, *_) = [n for n in infos if n not in rd.one_each(infos)]
        real = rt.rd.Program.replay
        for text, why in (("no line", f"uplink's {n}: json.decoder.JSONDecodeError"), ("", f"uplink's replay of {n} isn't whole")):
            lines = self.tmp / "lines"
            lines.write_text(text)

            def replay(this, run, path, out):
                task = real(this, run, path, out)
                return (*task[:3], lines) if run == n else task

            with mock.patch.object(rt.rd.Program, "replay", replay):
                code, _, err = self.run_test()
            self.refused(code, err, why)
            self.assertTrue(err.endswith("; nothing is spent\n"))

    def test_no_sandbox_spends_nothing(self):
        with mock.patch.object(rd, "BWRAP", "/no/bwrap"):
            code, _, err = self.run_test()
        self.refused(code, err, "the sandbox of a candidate's replays isn't one")

    def test_a_program_reads_no_truth(self):
        paths = [str(x) for x in (self.truth, self.truth / "salt", self.state, self.twork, rd.REPO / ".git", Path.home())]
        self.assertTrue(all(map(os.path.exists, paths)))
        self.change(self.program, td.FAKE.replace("out = []", f"if meter == 'uplink' and any(map(os.path.exists, {paths!r})):\n    cap = 1.0\nout = []"))
        self.assertEqual(self.run_test()[0], 0)
        self.assertEqual({round(x["uplink"]["e50"], 9) for x in self.per_run().values()}, {round(math.log2(800_000 / td.TRUTH), 9)})

    def test_a_crash_goes_on_with_the_same_programs_alone(self):
        self.assertEqual(self.crash()[0], 1)
        for meter, why in ((f"other=uplink@{td.COMMIT}", "with those programs"), (f"uplink=main@{td.COMMIT}", "with those programs")):
            code, _, err = self.run_test(meter=meter)
            self.assertEqual(code, 1)
            self.assertIn(why, err)
        code, _, err = self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"c={self.tmp / 'cand.json'}", "--note", "n")
        self.assertEqual(code, 1)
        # Another commit of the program, or another bench of the commit.
        self.candidates.commit = "d" * 40
        code, _, err = self.run_test(meter="uplink@dd")
        self.assertIn(f"with those programs, of those commits and benches", err)
        self.assertIn(f"on uplink (uplink@{td.COMMIT[:12]}, meter_bench {rt.file_sha(self.program)[:12]}), and these are uplink (uplink@dddddddddddd", err)
        self.candidates.commit = td.COMMIT
        self.change(self.program, td.FAKE + "# rebuilt\n")
        self.assertIn("with those programs, of those commits and benches", self.run_test()[2])
        self.change(self.program, td.FAKE + "# a candidate\n")
        self.assertEqual(self.run_test()[0], 0)
        self.assertEqual([r["kind"] for r in self.records()], ["start", "replayed", "failed", "replayed", "scored"])

    def test_a_failed_calls_reason_is_a_bounded_line_of_the_record(self):
        for effect, why in ((Failed("a\x1b\nb" + "c" * 1000), "a??bccc"), (ValueError("\u202e" * 1000), "ValueError: ??")):
            with contextlib.suppress(ValueError):
                self.crash(effect)
            reason = self.records()[-1]["reason"]
            self.assertEqual((reason[: len(why)], len(reason), reason.isprintable()), (why, rd.REASON, True))

    def test_a_restart_is_of_the_same_programs(self):
        self.crash()
        before = self.records()
        self.assertIn("holds this bench and this tool already", self.run_test("--restart", "broken")[2])
        # Neither another commit's bench, nor another commit of one bench, nor another bench of one commit, nor another meter, nor one more.
        another = mock.patch.object(rt, "tool_sha", lambda: "another")
        text = self.program.read_text()
        for commit, bench, meter, more in (("d" * 40, text.replace("800000.0", "850000.0"), "uplink@dd", ()), ("d" * 40, text, "uplink@dd", ()),
                                           (td.COMMIT, text.replace("800000.0", "850000.0"), f"uplink@{td.COMMIT}", ()),
                                           (td.COMMIT, text, f"uplink=main@{td.COMMIT}", ()), (td.COMMIT, text, f"other=uplink@{td.COMMIT}", ()),
                                           (td.COMMIT, text, f"uplink@{td.COMMIT}", ("--meters", f"base=main@{td.COMMIT}"))):
            self.candidates.commit = commit
            self.change(self.program, bench)
            for tool in (contextlib.nullcontext(), another):
                with tool:
                    code, _, err = self.run_test("--restart", "fixed", *more, meter=meter)
                self.assertEqual(code, 1)
                self.assertIn("TEST runs once, and with those programs, of those commits and benches", err)
        self.assertEqual(self.records(), before)
        self.candidates.commit = td.COMMIT
        self.change(self.program, text)
        # And no program is dropped.
        with another:
            code, _, err = self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"cand={self.cand}", "--note", "n", "--restart", "fixed")
        self.assertIn("with those weights", err)
        # The tool's defect is mended, and the same programs go on.
        with another:
            code, out, err = self.run_test("--restart", "fixed")
        self.assertEqual((code, err), (0, ""))
        (restart,) = [r for r in self.records() if r["kind"] == "restart"]
        self.assertEqual((restart["meters"], restart["tool_sha256"]), (before[0]["meters"], "another"))
        self.assertNotIn("old_meters", restart)
        self.assertEqual({round(x["uplink"]["e50"], 9) for x in self.per_run().values()}, {round(math.log2(800_000 / td.TRUTH), 9)})
        # A bench is built again for a start alone.
        self.assertEqual(len(self.candidates.remade), 1)

    def test_a_programs_bench_changed_under_its_replays_is_discarded_with_them(self):
        real, own = rd.run_all, self.twork / "run/benches/uplink"

        def swapped(tasks, limit, cwd, done=None):
            tasks = list(tasks)
            if not isinstance(tasks[0][0], tuple):
                return real(tasks, limit, cwd, done)
            real(tasks[:3], limit, cwd, done)
            self.change(own, td.FAKE + "# another\n")

        with mock.patch.object(rt.rd, "run_all", swapped):
            code, out, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("benches/uplink changed under its replays: the 3 of this call are discarded", err)
        self.assertNotIn("main_capacity", out)
        self.assertEqual(self.run_test()[0], 0)
        # And once scored it must still be it.
        self.change(own, td.FAKE + "# another\n")
        self.assertIn("isn't the bench TEST's replays are recorded with", self.score()[2])


class Another(Case):
    """A second TEST, of a name and a list of its own."""

    def setUp(self):
        super().setUp()
        before = {k: getattr(rt, k) for k in ("TEST", "GROUPS", "CELLS", "RULE", "SPEC_SHA")}
        self.addCleanup(lambda: [setattr(rt, k, v) for k, v in before.items()])
        cells = {"star-7-19": {**SMALL_CELLS["star-7-13"], "rates": ((0, "19"),)}}
        with mock.patch.object(rt, "CELLS", cells):
            spec = rt.Spec(groups=("new-rate",), cells=cells, rule=lambda cell, c: cell in cells, sha=rt.spec_sha())
        p = mock.patch.dict(rt.TESTS, {"replay-test-2": spec})
        p.start()
        self.addCleanup(p.stop)

    def files(self, *names):
        return {p: p.read_bytes() for n in names for p in [self.state / n, *(self.state / n).rglob("*")] if p.is_file()}

    def test_it_has_records_files_and_a_list_of_its_own(self):
        self.sims()
        first = self.twork
        self.assertEqual(self.run_test()[0], 0)
        held = self.files("replay-test", "replay-test.jsonl", "replay-test-truth")
        self.assertTrue(held)
        rt.choose("replay-test-2")
        self.twork, self.truth = self.tmp / "second", self.state / "replay-test-2-truth"
        h = self.make_harness()
        self.assertEqual((h.LOCK, h.WORK, h.small.name, h.ledger.path.name), (".replay-test-2-lock", "replay-test-2", "replay-test-2", "replay-test-2.jsonl"))
        self.assertIn("TEST hasn't been started", self.tcli("plan")[1])
        self.assertIn("TEST's corpus: 2 runs of 2", self.sims())
        code, out, err = self.run_test()
        self.assertEqual((code, err), (0, ""))
        self.assertIn("TEST: 2 runs of 2", out)
        self.assertEqual([r["spec_sha256"] for r in rt.Ledger(self.state / "replay-test-2.jsonl").records() if r["kind"] == "start"],
                         [rt.TESTS["replay-test-2"].sha])
        self.assertTrue((self.state / "replay-test-2/tables.txt").exists())
        # The first's are untouched, and its own.
        self.assertEqual(self.files("replay-test", "replay-test.jsonl", "replay-test-truth"), held)
        self.assertTrue((first / "run/tables.txt").exists())
        for trace in (self.state / "replay-test", self.state / "replay-test.jsonl"):
            self.assertTrue(trace.exists())

    def run_test(self):
        return self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"cand={self.cand}", "--note", "n")

    def test_the_command_line_names_it_and_a_list_that_isnt_its_is_refused(self):
        self.assertEqual(rt.TEST, "replay-test")
        code, out, _ = self.tcli("--test", "replay-test-2", "plan")
        self.assertEqual((code, rt.TEST), (0, "replay-test-2"))
        self.assertIn("TEST: 2 runs", out)
        with mock.patch.object(rt, "CELLS", SMALL_CELLS):
            self.assertIn("a rate or a seed that isn't TEST's", self.tcli("plan")[2])
            with mock.patch.object(rt, "RULE", rt.cell_rule):
                self.assertIn("the runs aren't TEST's", self.tcli("plan")[2])
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            rt.main(["--test", "replay-test-3", "plan"], test=self.make_harness())

    def test_the_first_is_the_default(self):
        self.assertEqual(list(rt.TESTS)[0], "replay-test")
        self.assertEqual(rt.TESTS["replay-test"].sha, "75969e2a4adb3377d56030adacdf5964db1d84b701cfc6a17c4a85bac919e164")
        self.assertEqual((rt.Test(state=self.state, out=io.StringIO()).LOCK, rt.Test(state=self.state).truth_root.name), (".replay-test-lock", "replay-test-truth"))

    def test_the_weights_bench_is_the_frozen_one(self):
        h = rt.Test(state=self.state, work=self.twork, out=io.StringIO(), workers=0, sims=self.sims_helper)
        self.assertIs(h.bench, h.frozen)
        self.assertEqual(h.fresh()["bench_sha256"], rt.sha256(td.FAKE.encode()))
        self.change(self.frozen, td.FAKE + "# another\n")
        with self.assertRaisesRegex(Failed, "the frozen bench the manifest names is .*; nothing is spent"):
            h.fresh()


START = {
    "kind": "start",
    "time": "t",
    "dir": "/x",
    "weights": {"hand": "a"},
    "note": "n",
    "hand": "hand",
    "quiet": [],
    "spec_sha256": "s",
    "corpus_sha256": "d",
    "dev_bench_sha256": "e",
    "bench_sha256": "b",
    "tool_sha256": "c",
}


class Use(Case):
    def setUp(self):
        super().setUp()
        self.sims()
        self.assertEqual(rt.sha256(self.hand.read_bytes()), json.loads((self.state / "replay-truth/manifest.json").read_text())["hand_sha256"])

    def passing(self, effect):
        """The replays' passes with `effect` in place of their children: raised,
        or called as run_all is. The hand net's replay before the charge is
        its own."""
        real = rd.run_all

        def run_all(tasks, limit, cwd, done=None, slots=None):
            tasks = list(tasks)
            if not isinstance(tasks[0][0], tuple):
                return real(tasks, limit, cwd, done, slots)
            if isinstance(effect, BaseException) or isinstance(effect, type) and issubclass(effect, BaseException):
                raise effect
            return effect(tasks, limit, cwd, done)

        return mock.patch.object(rt.rd, "run_all", run_all)

    def test_a_run_charges_then_scores(self):
        code, out, err = self.run_test()
        self.assertEqual((code, err), (0, ""))
        records = self.records()
        self.assertEqual([r["kind"] for r in records], ["start", "replayed", "scored"])
        start = records[0]
        self.assertEqual(start["note"], "looped2")
        self.assertEqual(start["weights"], {"hand": rt.sha256(self.hand.read_bytes()), "cand": rt.sha256(self.cand.read_bytes())})
        self.assertEqual(start["hand"], "hand")
        self.assertEqual(start["dir"], str(self.twork / "run"))
        self.assertEqual((records[1]["missing"], records[2]["by"]), (0, "run"))
        self.assertEqual(records[2]["readings_sha256"], records[1]["readings_sha256"])
        self.assertEqual(records[2]["per_run_sha256"], rt.file_sha(self.truth / "per-run.json"))
        self.assertIn("TEST: 6 runs of 6 (0 left out)", out)
        for d in (self.twork / "run", self.state / "replay-test"):
            self.assertTrue((d / "tables.txt").exists())
            self.assertEqual(json.loads((d / "summary.json").read_text())["weights"], start["weights"])
        self.assertIn("meter_bench", out)
        self.assertIn("the DEV corpus's", out)
        self.assertIn("stack,bucket", out)
        self.assertEqual(len(list((self.twork / "run/readings/cand").glob("*.jsonl"))), 6)

    def test_the_tables_have_every_group_for_each_weights_file_beside_main(self):
        _, out, _ = self.run_test()
        summary = json.loads((self.twork / "run/summary.json").read_text())
        self.assertEqual(set(summary["groups"]), {"pooled", "bucket", "stack", "stack,bucket", "links", "group", "rate", "family"})
        for kind, labels in summary["groups"].items():
            for label, meters in labels.items():
                self.assertEqual(set(meters), {"hand", "cand", "main_capacity", "main_budget"}, (kind, label))
                for d in meters.values():
                    self.assertEqual(set(d) >= {"runs", "rows", "abs_e50", "in25", "low", "high", "over", "under"}, True)
        self.assertEqual(set(summary["groups"]["stack,bucket"]), {"tcp,off", "tcp,profiles"})
        self.assertEqual(set(summary["groups"]["group"]), {"reserved", "new-rate", "new-seed"})
        self.assertEqual(set(summary["groups"]["rate"]), {"5", "13", "10"})
        self.assertEqual(summary["groups"]["group"]["reserved"]["cand"]["runs"], 2)
        self.assertEqual(summary["groups"]["pooled"]["all"]["cand"]["runs"], 6)
        for name in ("hand", "cand"):
            self.assertIn(name, out)

    def test_the_groups_of_a_run(self):
        info = rt.Run("star-7-13", "tcp", "profiles", 9)
        self.assertEqual(
            rt.groups_of(info, "all"),
            [("pooled", "all"), ("bucket", "profiles"), ("stack", "tcp"), ("stack,bucket", "tcp,profiles"), ("family", "star"), ("group", "new-rate")],
        )
        self.assertEqual(rt.groups_of(info, ("post-step", "fall")), [("post-step", "fall")])
        self.assertEqual(rt.groups_of(info, ("rate", "13")), [("rate", "13")])
        self.assertEqual(rt.groups_of(info, ("links", "2")), [("links", "2")])
        # A key DEV's tables have and TEST's don't.
        self.assertEqual(rt.groups_of(info, ("bucket,links", "off 2")), [])
        self.assertEqual([rt.sort_key("group", x) for x in rt.GROUPS], [0, 1, 2])

    def test_the_hand_nets_reading_is_the_last_at_or_before_the_sample(self):
        truth = {"rows": [[10_100, 1, 2, 3, 1, None], [10_200, 1, 2, 3, 1, None]]}
        hand = [(9_000_000, 5.0), (10_200_000, None)]
        got = rt.with_hand(truth, hand)["rows"]
        self.assertEqual([r[5] for r in got], [5.0, None])
        self.assertEqual(truth["rows"][0][5], None)

    def test_the_numbers_of_the_hand_are_the_given_nets(self):
        self.run_test()
        summary = json.loads((self.twork / "run/summary.json").read_text())
        per_run = json.loads((self.truth / "per-run.json").read_text())
        self.assertEqual(len(per_run), 6)
        self.assertEqual(set(next(iter(per_run.values()))), {"hand", "cand", "main_capacity", "main_budget"})
        # The hand net's cap of 600000 reads every sample, so is its own.
        for stats in per_run.values():
            self.assertEqual(stats["hand"]["n"] > 0, True)
        self.assertNotEqual(summary["headline"]["hand"], summary["headline"]["cand"])

    def test_nothing_is_printed_of_the_truth_or_of_one_run(self):
        _, printed, _ = self.run_test()
        self.assertIn("main_capacity", printed)
        tables = (self.twork / "run/tables.txt").read_text()
        for text in (printed, self.score()[1], tables, self.run_test()[2], (self.state / "replay-test/summary.json").read_text()):
            self.assertNotIn(str(td.TRUTH), text)
            for i in self.infos().values():
                self.assertNotIn(i.name, text)
                self.assertNotIn(i.id, text)
                self.assertNotIn(i.cell, text)
        per_run = json.loads((self.truth / "per-run.json").read_text())
        self.assertEqual(self.truth.stat().st_mode & 0o777, 0o700)
        self.assertTrue(set(per_run) == set(self.infos()))
        for path in self.twork.rglob("*"):
            if path.is_file() and "readings" not in path.parts and "obs" not in path.parts:
                text = path.read_text(errors="replace")
                for i in self.infos().values():
                    self.assertNotIn(i.name, text)

    def test_the_second_run_is_refused(self):
        self.assertEqual(self.run_test()[0], 0)
        n = len(self.calls())
        records = self.records()
        for cand in (self.cand, self.other_weights()):
            code, _, err = self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"cand={cand}", "--note", "again")
            self.assertEqual(code, 1)
            self.assertIn("TEST runs once", err)
        self.assertEqual((self.records(), len(self.calls())), (records, n))

    def other_weights(self):
        p = self.tmp / "other.json"
        p.write_text('{"cap": 1}\n')
        return p

    def test_the_weights_rules_spend_nothing(self):
        def refused(*argv, what):
            code, _, err = self.tcli("run", *argv, "--note", "x")
            self.assertEqual(code, 1, what)
            self.assertEqual(self.records(), [], what)
            return err

        self.assertIn("two meters or more", refused("--weights", f"hand={self.hand}", what="one"))
        self.assertIn("NAME=PATH", refused("--weights", f"hand={self.hand}", "--weights", "cand", what="no path"))
        self.assertIn("no file", refused("--weights", f"hand={self.hand}", "--weights", "cand=/no/such", what="no file"))
        self.assertIn("1-14 letters", refused("--weights", f"hand={self.hand}", "--weights", f"a b={self.cand}", what="name"))
        self.assertIn("1-14 letters", refused("--weights", f"main_capacity={self.hand}", "--weights", f"c={self.cand}", what="reserved name"))
        self.assertIn("named twice", refused("--weights", f"c={self.hand}", "--weights", f"c={self.cand}", what="twice"))
        self.assertIn("looped.json", refused("--weights", f"a={self.cand}", "--weights", f"b={self.other_weights()}", what="no hand"))
        self.assertIn("looped.json", refused("--weights", f"a={self.hand}", "--weights", f"b={self.hand}", what="two hands"))
        code, _, err = self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"cand={self.cand}", "--note", " ")
        self.assertIn("--note", err)
        self.assertEqual(self.records(), [])

    def test_refused_weights_spend_nothing(self):
        self.cand.write_text('{"bad": "the net costs 9 FLOPs, past the cap of 8"}')
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("past the cap of 8", err)
        self.assertEqual(self.records(), [])
        self.assertFalse((self.twork / "run").exists())

    def test_a_changed_corpus_spends_nothing(self):
        run = next(iter(self.infos()))
        p = self.twork / f"obs/test/{run}.jsonl"
        p.chmod(0o644)
        p.write_text(p.read_text() + "\n")
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("missing or changed here", err)
        self.assertEqual(self.records(), [])

    def test_a_changed_truth_spends_nothing(self):
        run = next(iter(self.infos()))
        p = self.truth / f"test/{run}.json"
        p.chmod(0o644)
        p.write_text(p.read_text() + "\n")
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("isn't the manifest's", err)
        self.assertEqual(self.records(), [])

    def test_no_corpus_no_run(self):
        shutil.rmtree(self.truth)
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("no TEST corpus", err)

    def test_another_spec_no_run(self):
        with mock.patch.object(rt, "CELLS", {"star-7-13": SMALL_CELLS["star-7-13"]}):
            code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("the runs aren't TEST's", err)
        self.assertEqual(self.records(), [])

    def test_a_crash_is_the_test_and_the_same_call_goes_on(self):
        real = rd.run_all
        calls = []

        def crash_second(tasks, limit, cwd, done=None, slots=None):
            calls.append(len(tasks))
            if len(calls) == 1:
                some = list(tasks)[:4]
                real(some, limit, cwd, done)
                # One more was under way.
                name, run = list(tasks)[4][0]
                (self.twork / "run/readings" / name / f"{run}.jsonl.part").write_text("{")
                raise Failed("it broke")
            return real(tasks, limit, cwd, done)

        with self.passing(crash_second):
            code, out, err = self.run_test()
        whole = {q: q.stat().st_mtime_ns for q in (self.twork / "run/readings").rglob("*.jsonl")}
        self.assertEqual((calls, len(whole)), ([12], 4))
        self.assertEqual(code, 1)
        self.assertIn("it broke; TEST is spent", err)
        self.assertNotIn("bucket=", out)
        self.assertEqual([r["kind"] for r in self.records()], ["start", "replayed", "failed"])
        self.assertEqual((self.records()[1]["missing"], self.records()[2]["reason"]), (8, "it broke"))
        # Other weights, no.
        code, _, err = self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"cand={self.other_weights()}", "--note", "n")
        self.assertIn("TEST runs once", err)
        # The same goes on from the replays that were whole.
        code, _, err = self.run_test()
        self.assertEqual((code, err), (0, ""))
        self.assertEqual({q: q.stat().st_mtime_ns for q in whole}, whole)
        self.assertEqual([r["kind"] for r in self.records()], ["start", "replayed", "failed", "replayed", "scored"])

    def test_a_signal_marks_the_failure(self):
        with self.passing(KeyboardInterrupt):
            code, _, _ = self.run_test()
        self.assertEqual(code, 130)
        self.assertEqual([r["kind"] for r in self.records()], ["start", "replayed", "failed"])
        self.assertEqual(self.records()[2]["reason"], "interrupted")

    def test_a_call_out_of_time_exits_unfinished_and_goes_on(self):
        with self.passing(rd.Overran("past")):
            code, out, _ = self.run_test()
        self.assertEqual(code, rt.UNFINISHED)
        self.assertEqual([r["kind"] for r in self.records()], ["start", "replayed"])
        self.assertNotIn("bucket=", out)
        self.assertEqual(self.run_test()[0], 0)

    def test_a_half_replayed_file_is_redone(self):
        # A replay whose stdout was cut short has no whole file.
        run = next(iter(self.infos()))
        with self.passing(rd.Overran("past")):
            self.run_test()
        part = self.twork / "run/readings/cand" / f"{run}.jsonl.part"
        part.write_text("{")
        self.assertEqual(self.run_test()[0], 0)
        self.assertFalse(part.exists())

    def test_nothing_is_printed_where_scoring_fails(self):
        with mock.patch.object(rt, "summarize", side_effect=Failed("it can't be scored")):
            code, out, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertNotIn("group", out.lower())
        self.assertNotIn("main_capacity", out)
        self.assertEqual([r["kind"] for r in self.records()], ["start", "replayed", "failed"])
        self.assertFalse((self.twork / "run/tables.txt").exists())
        # `score` goes on with it, its replays being whole.
        self.assertEqual(self.tcli("score", str(self.twork / "run"))[0], 0)

    def test_score_is_the_recorded_directorys(self):
        code, _, err = self.tcli("score", str(self.twork / "run"))
        self.assertEqual(code, 1)
        self.assertIn("no TEST has started", err)
        self.assertEqual(self.run_test()[0], 0)
        first = (self.twork / "run/tables.txt").read_text()
        records = self.records()
        (self.twork / "run/tables.txt").chmod(0o644)
        code, out, err = self.tcli("score", str(self.twork / "run"))
        self.assertEqual((code, err), (0, ""))
        self.assertIn("main_capacity", out)
        self.assertEqual((self.twork / "run/tables.txt").read_text(), first)
        self.assertEqual(self.records(), records)
        code, _, err = self.tcli("score", str(self.tmp / "elsewhere"))
        self.assertEqual(code, 1)
        self.assertIn("only that directory is scored", err)

    def test_score_refuses_replays_that_arent_whole(self):
        with self.passing(rd.Overran("past")):
            self.run_test()
        code, _, err = self.tcli("score", str(self.twork / "run"))
        self.assertEqual(code, 1)
        self.assertIn("aren't whole", err)
        self.assertEqual([r["kind"] for r in self.records()], ["start", "replayed"])

    def test_a_restart_is_for_a_changed_bench_or_tool(self):
        with self.passing(Failed("a defect")):
            self.run_test()
        n = len(self.records())
        # Without a change: refused; another bench without --restart: refused.
        code, _, err = self.run_test("--restart", "the bench is broken")
        self.assertEqual(code, 1)
        self.assertIn("holds this bench and this tool already", err)
        self.fake.write_text(td.FAKE + "# fixed\n")
        self.fake.chmod(0o755)
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("changed since TEST's latest start", err)
        # With other weights: refused.
        code, _, err = self.tcli("run", "--restart", "x", "--weights", f"hand={self.hand}", "--weights", f"cand={self.other_weights()}", "--note", "n")
        self.assertEqual(code, 1)
        self.assertIn("TEST runs once", err)
        self.assertEqual(len(self.records()), n)
        code, out, err = self.run_test("--restart", "the bench is fixed")
        self.assertEqual((code, err), (0, ""))
        self.assertIn("TEST restarted (the bench is fixed)", out)
        kinds = [r["kind"] for r in self.records()]
        self.assertEqual(kinds, ["start", "replayed", "failed", "restart", "replayed", "scored"])
        self.assertNotEqual(self.records()[3]["bench_sha256"], self.records()[3]["old_bench_sha256"])
        # The tables are the restarted bench's.
        new = self.records()[3]["bench_sha256"]
        self.assertEqual(json.loads((self.twork / "run/summary.json").read_text())["reference"]["bench_sha256"], new)
        self.assertIn(new[:12], out)
        self.assertEqual((self.records()[4]["bench_sha256"], self.records()[5]["bench_sha256"]), (new, new))
        self.assertEqual(rt.file_sha(self.twork / "run/meter_bench"), new)

    def test_a_restart_discards_the_replays(self):
        real = rd.run_all

        def some(tasks, limit, cwd, done=None, slots=None):
            real(list(tasks)[:5], limit, cwd, done)
            raise Failed("a defect")

        with self.passing(some):
            self.run_test()
        self.fake.write_text(td.FAKE + "# fixed\n")
        self.fake.chmod(0o755)
        with self.passing(rd.Overran("past")):
            code, out, err = self.run_test("--restart", "fixed")
        self.assertEqual(code, rt.UNFINISHED)
        self.assertEqual([r["discarded"] for r in self.records() if r["kind"] == "restart"], [5])
        self.assertEqual(list((self.twork / "run/readings").rglob("*.jsonl")), [])

    def test_a_restart_is_refused_once_scored(self):
        self.assertEqual(self.run_test()[0], 0)
        self.fake.write_text(td.FAKE + "# fixed\n")
        self.fake.chmod(0o755)
        code, _, err = self.run_test("--restart", "fixed")
        self.assertEqual(code, 1)
        self.assertIn("was scored", err)

    def test_a_restart_needs_a_reason_and_a_start(self):
        code, _, err = self.run_test("--restart", " ")
        self.assertEqual(code, 1)
        self.assertIn("--restart REASON", err)
        code, _, err = self.run_test("--restart", "x")
        self.assertEqual(code, 1)
        self.assertIn("hasn't started", err)

    def test_the_tool_is_part_of_the_record(self):
        with self.passing(Failed("a defect")):
            self.run_test()
        with mock.patch.object(rt, "tool_sha", return_value="9" * 64):
            code, _, err = self.run_test()
            self.assertEqual(code, 1)
            self.assertIn("changed since TEST's latest start", err)
            code, _, err = self.run_test("--restart", "the scorer raised")
            self.assertEqual((code, err), (0, ""))
            self.assertEqual(self.records()[-1]["tool_sha256"], "9" * 64)

    def test_a_started_directory_without_a_record_is_refused(self):
        (self.twork / "run").mkdir(parents=True)
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("a TEST the record doesn't hold", err)

    def test_another_checkout_goes_on_with_nothing(self):
        with self.passing(Failed("a defect")):
            self.run_test()
        other = rt.Test(state=self.state, work=self.tmp / "elsewhere", bench=self.make_harness().bench, out=io.StringIO(), workers=0, sims=self.sims_helper)
        code, _, err = self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"cand={self.cand}", "--note", "n", harness=other)
        self.assertEqual(code, 1)
        self.assertIn("only that directory goes on", err)

    def test_a_line_before_the_start_stops_every_call(self):
        failed = {"kind": "failed", "time": "t", "dir": "/x", "reason": "r"}
        (self.state / "replay-test.jsonl").write_text(json.dumps(failed) + "\n")
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("the first record isn't a start", err)

    def test_a_corpus_that_changed_under_a_started_test_stops_it(self):
        with self.passing(Failed("a defect")):
            self.run_test()
        path = self.truth / "manifest.json"
        path.chmod(0o644)
        path.write_text(path.read_text() + "\n")
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("TEST's corpus changed since it started", err)
        self.assertEqual([r["kind"] for r in self.records()], ["start", "replayed", "failed"])

    def test_score_refuses_a_changed_tool(self):
        with mock.patch.object(rt, "summarize", side_effect=Failed("no")):
            self.run_test()
        with mock.patch.object(rt, "tool_sha", return_value="9" * 64):
            code, _, err = self.tcli("score", str(self.twork / "run"))
        self.assertEqual(code, 1)
        self.assertIn("this tool changed", err)
        self.assertEqual([r["kind"] for r in self.records()], ["start", "replayed", "failed"])
        self.assertEqual(self.tcli("score", str(self.twork / "run"))[0], 0)

    def test_a_torn_or_odd_line_stops_every_call(self):
        path = self.state / "replay-test.jsonl"
        good = json.dumps(START) + "\n"
        for bad in ("torn", '{"kind": "dev"}', "[]", json.dumps({**START, "kind": "start", "weights": []}), good + json.dumps(START), '{"kind": "scored"}'):
            path.write_text(bad if bad.endswith("\n") or not bad.startswith("{\"kind\": \"start\"") else bad)
            for argv in (("run", "--weights", f"hand={self.hand}", "--weights", f"cand={self.cand}", "--note", "n"), ("sims",), ("score", "x")):
                code, _, err = self.tcli(*argv)
                self.assertEqual(code, 1, bad)
                self.assertIn("replay-test.jsonl", err, bad)
        # A record whose file ends without a newline is whole.
        path.write_text(json.dumps(START))
        self.assertEqual(len(self.records()), 1)

    def test_a_replay_child_runs_without_strims_variables(self):
        os.environ["STRIMS_SIM_TICK_US"] = "5"
        self.run_test()
        self.assertTrue(self.calls())
        ran = [json.loads(x) for x in (self.twork / "run/meter_bench.log").read_text().splitlines()]
        self.assertEqual(len(ran), 12)
        self.assertEqual({k for c in [*self.calls(), *ran] for k in c["strims"]}, set())

    def test_the_hand_net_is_devs(self):
        # Another looped.json on disk is not the net DEV's corpus was made with.
        (self.hand).write_text('{"cap": 1}\n')
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("looped.json", err)
        self.assertEqual(self.records(), [])

    def test_no_dev_manifest_no_hand_net(self):
        (self.state / "replay-truth/manifest.json").unlink()
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("no DEV corpus", err)
        self.assertEqual(self.records(), [])

    def test_the_hand_net_is_its_bytes_not_its_place(self):
        argv = ("run", "--weights", f"a={self.cand}", "--weights", f"b={self.hand}", "--note", "n")
        self.assertEqual(self.tcli(*argv)[0], 0)
        start = self.records()[0]
        self.assertEqual((start["hand"], list(start["weights"])), ("b", ["a", "b"]))
        self.assertEqual(json.loads((self.twork / "run/summary.json").read_text())["hand"], "b")
        self.assertIn("hand net: b", (self.twork / "run/tables.txt").read_text())

    def test_a_resume_is_of_the_starts_hand_net_and_order(self):
        self.crash()
        # The DEV manifest isn't asked again, nor the order of this call's arguments.
        (self.state / "replay-truth/manifest.json").unlink()
        code, out, err = self.tcli("run", "--weights", f"cand={self.cand}", "--weights", f"hand={self.hand}", "--note", "n")
        self.assertEqual((code, err), (0, ""))
        self.assertIn("hand net: hand", out)
        self.assertLess(out.index("hand "), out.index("cand "))

    def test_mains_readings_are_under_their_own_names(self):
        self.run_test()
        per_run = json.loads((self.truth / "per-run.json").read_text())
        for n, i in self.infos().items():
            for meter, reads in (("main_capacity", 500_000), ("main_budget", 700_000), ("hand", 600_000), ("cand", 800_000)):
                self.assertAlmostEqual(per_run[n][meter]["e50"], math.log2(reads / td.TRUTH), places=9, msg=meter)
        row = next(x for x in (self.twork / "run/tables.txt").read_text().splitlines() if "main_capacity" in x)
        self.assertIn(f"{abs(math.log2(500_000 / td.TRUTH)):.2f}", row)

    # --- what DIR holds, against the record ---

    def crash(self, what="a defect"):
        """A start whose replays didn't begin."""
        with self.passing(Failed(what)):
            self.assertEqual(self.run_test()[0], 1)

    def unscored(self):
        """A start whose replays are whole and whose scoring failed."""
        with mock.patch.object(rt, "summarize", side_effect=Failed("no")):
            self.assertEqual(self.run_test()[0], 1)

    def score(self, harness=None):
        return self.tcli("score", str(self.twork / "run"), harness=harness)

    def one(self, name="cand"):
        q = min((self.twork / "run/readings" / name).glob("*.jsonl"))
        q.chmod(0o644)
        return q

    def test_the_replays_are_the_copys(self):
        n = len(self.calls())
        self.run_test()
        # The bench built is asked whether it loads the two files, and for the hand net's readings before the charge.
        self.assertEqual(len(self.calls()) - n, 2 + 6)
        own = self.twork / "run/meter_bench"
        self.assertEqual(own.read_bytes(), self.fake.read_bytes())
        self.assertEqual(own.stat().st_mode & 0o777, 0o555)
        self.assertEqual(len((self.twork / "run/meter_bench.log").read_text().splitlines()), 12)

    def test_a_bench_changed_under_its_replays_is_discarded_with_them(self):
        real = rd.run_all
        self.crash()
        with self.passing(lambda tasks, *a, **k: (real(list(tasks)[:5], *a, **k), (_ for _ in ()).throw(Failed("x")))):
            self.run_test()
        first = {q: q.read_bytes() for q in (self.twork / "run/readings").rglob("*.jsonl")}
        self.assertEqual(len(first), 5)
        own = self.twork / "run/meter_bench"
        for then in (None, Failed("a defect"), rd.Overran("past"), KeyboardInterrupt()):

            def swapped(tasks, *a, **k):
                real(list(tasks)[:3], *a, **k)
                own.chmod(0o755)
                own.write_text(td.FAKE + "# another\n")
                if then is not None:
                    raise then

            with self.passing(swapped):
                code, out, err = self.run_test()
            self.assertEqual(code, 1, then)
            self.assertIn("changed under its replays: the 3 of this call are discarded", err)
            self.assertNotIn("main_capacity", out)
            # Those of the calls before it stay until a call finds the bench is another's.
            self.assertEqual({q: q.read_bytes() for q in (self.twork / "run/readings").rglob("*.jsonl")}, first if then is None else {})
            self.assertFalse(list((self.twork / "run/readings").rglob("*.part")))
        self.assertEqual(self.run_test()[0], 0)
        self.assertEqual(rt.file_sha(own), self.records()[0]["bench_sha256"])
        self.assertEqual(self.records()[-1]["kind"], "scored")

    def test_a_lost_directory_is_replayed_again(self):
        self.unscored()
        shutil.rmtree(self.twork / "run")
        code, out, err = self.run_test()
        self.assertEqual((code, err), (0, ""))
        self.assertIn("replaying 12 of 12 runs", out)

    def test_a_bench_changed_between_calls_discards_every_reading(self):
        self.unscored()
        own = self.twork / "run/meter_bench"
        own.chmod(0o755)
        own.write_text(td.FAKE + "# another\n")
        code, _, err = self.score()
        self.assertEqual(code, 1)
        self.assertIn("isn't the bench TEST's replays are recorded with", err)
        code, out, _ = self.run_test()
        self.assertEqual(code, 0)
        self.assertIn("was changed: 12 replays discarded", out)
        self.assertEqual(own.read_bytes(), self.fake.read_bytes())

    def test_a_bench_replaced_before_its_copy_is_refused(self):
        h = self.make_harness()
        h.bench.sha256 = lambda: "0" * 64
        out = io.StringIO()
        h.out = out
        code, _, err = self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"cand={self.cand}", "--note", "n", harness=h)
        self.assertEqual(code, 1)
        self.assertIn("isn't the one TEST was charged with; TEST is spent", err)
        self.assertFalse((self.twork / "run/readings").exists())

    def test_score_checks_the_bench_once_scored_too(self):
        self.run_test()
        (self.twork / "run/meter_bench").unlink()
        code, out, err = self.score()
        self.assertEqual(code, 1)
        self.assertIn("isn't the bench", err)
        self.assertNotIn("main_capacity", out)

    def test_the_weights_replayed_are_the_starts(self):
        real = rd.run_all

        def some(tasks, limit, cwd, done=None):
            real([t for t in tasks if t[0][0] == "cand"][:3], limit, cwd, done)
            raise Failed("a defect")

        with self.passing(some):
            self.run_test()
        snap = self.twork / "run/weights/cand.json"
        snap.chmod(0o644)
        snap.write_text('{"cap": 1}\n')
        # A changed one is written again, what it may have made discarded.
        code, out, err = self.run_test()
        self.assertEqual((code, err), (0, ""))
        self.assertIn("was changed: 3 replays discarded", out)
        self.assertEqual(snap.read_bytes(), self.cand.read_bytes())
        per_run = json.loads((self.truth / "per-run.json").read_text())
        self.assertEqual({round(x["cand"]["e50"], 9) for x in per_run.values()}, {round(math.log2(800_000 / td.TRUTH), 9)})

    def test_the_weights_are_read_once(self):
        whole, real = self.cand.read_bytes(), rt.Test.check
        seen = []

        def check(this, raw):
            seen.append(raw)
            real(this, raw)
            self.cand.write_text('{"cap": 1}\n')

        with mock.patch.object(rt.Test, "check", check):
            code, _, err = self.run_test()
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(seen, [self.hand.read_bytes(), whole])
        self.assertEqual((self.twork / "run/weights/cand.json").read_bytes(), whole)
        self.assertEqual(self.records()[0]["weights"]["cand"], rt.sha256(whole))

    def test_a_snapshot_that_cant_be_the_starts_is_refused(self):
        self.crash()
        (self.twork / "run/weights/cand.json").unlink()
        with mock.patch.object(rt.rd, "put", lambda path, data: Path(path).write_bytes(b"x")):
            code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("isn't the weights TEST started with", err)

    def changes(self):
        """Ways readings change: [(what, the change), ...]."""
        def edit(q):
            q.write_text(q.read_text().replace("800000", "987654321"))

        def rename(q):
            q.rename(q.with_name("r" + "0" * 16 + ".jsonl"))

        def swap(q):
            other = max(q.parent.glob("*.jsonl"))
            other.chmod(0o644)
            a, b = q.read_bytes(), other.read_bytes()
            q.write_bytes(b + b"\n")
            other.write_bytes(a)

        return [
            ("another cap", edit),
            ("another name", rename),
            ("two swapped", swap),
            ("one more", lambda q: q.with_name("x.jsonl").write_text("")),
            ("one gone", lambda q: q.unlink()),
            ("truncated", lambda q: q.write_text(q.read_text()[:-20])),
        ]

    def test_readings_changed_before_the_scoring_are_not_scored(self):
        for what, change in self.changes():
            self.fresh_start()
            self.unscored()
            change(self.one())
            code, out, err = self.score()
            self.assertEqual(code, 1, what)
            self.assertIn("aren't those the record holds", err, what)
            self.assertNotIn("main_capacity", out, what)
            self.assertFalse((self.truth / "per-run.json").exists(), what)
            # `run` replays them all again.
            code, out, err = self.run_test()
            self.assertEqual((code, err), (0, ""), what)
            self.assertIn("discarded", out, what)
            per_run = json.loads((self.truth / "per-run.json").read_text())
            self.assertEqual({round(x["cand"]["e50"], 9) for x in per_run.values()}, {round(math.log2(800_000 / td.TRUTH), 9)}, what)

    def test_readings_changed_after_the_scoring_are_refused(self):
        for what, change in self.changes():
            self.fresh_start()
            self.run_test()
            held = {q: q.read_bytes() for q in (*self.truth.glob("*.json"), *(self.state / "replay-test").iterdir())}
            records = self.records()
            change(self.one())
            code, out, err = self.score()
            self.assertEqual(code, 1, what)
            self.assertIn("aren't those the record holds", err, what)
            self.assertNotIn("main_capacity", out, what)
            self.assertEqual({q: q.read_bytes() for q in held}, held, what)
            self.assertEqual(self.records(), records, what)

    def fresh_start(self):
        """A repository whose TEST hasn't started."""
        for q in (self.state / "replay-test.jsonl", self.truth / "started.json", self.truth / "per-run.json"):
            q.unlink(missing_ok=True)
        for d in (self.twork / "run", self.state / "replay-test"):
            shutil.rmtree(d, ignore_errors=True)

    def test_the_scores_files_are_never_written_over(self):
        self.run_test()
        files = [self.truth / "per-run.json", *(d / n for d in (self.twork / "run", self.state / "replay-test") for n in ("tables.txt", "summary.json"))]
        whole = {q: q.read_bytes() for q in files}
        inodes = {q: q.stat().st_ino for q in files}
        self.assertEqual(self.score()[0], 0)
        self.assertEqual({q: q.stat().st_ino for q in files}, inodes)
        for q in files:
            q.chmod(0o644)
            q.write_text("edited")
            code, out, err = self.score()
            self.assertEqual(code, 1, q)
            self.assertIn("is never overwritten", err)
            self.assertNotIn("main_capacity", out)
            self.assertEqual(q.read_text(), "edited")
            # One that is gone is written again, as it was.
            q.unlink()
            self.assertEqual(self.score()[0], 0)
            self.assertEqual({p: p.read_bytes() for p in files}, whole)
        self.assertEqual([r["kind"] for r in self.records()], ["start", "replayed", "scored"])

    def test_scores_that_arent_the_records_are_refused(self):
        self.run_test()
        real = rt.summarize

        def other(*a):
            summary, per_run = real(*a)
            return {**summary, "rows": 1}, per_run

        with mock.patch.object(rt, "summarize", other):
            code, out, err = self.score()
        self.assertEqual(code, 1)
        self.assertIn("the scores aren't the record's", err)
        self.assertNotIn("main_capacity", out)

    def test_a_failure_past_the_scoring_is_told_as_one(self):
        real = rt.durably

        def full(path, data):
            if Path(path).name == "summary.json":
                raise Failed("no space")
            real(path, data)

        with mock.patch.object(rt, "durably", full):
            code, out, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("no space; TEST is scored: `score ", err)
        self.assertNotIn("`run` with the same arguments", err)
        self.assertNotIn("main_capacity", out)
        self.assertEqual([r["kind"] for r in self.records()], ["start", "replayed", "scored", "failed"])
        self.assertEqual(self.score()[0], 0)
        self.assertTrue((self.state / "replay-test/summary.json").exists())

    def test_score_is_of_its_own_checkout(self):
        self.run_test()
        other = rt.Test(state=self.state, work=self.tmp / "elsewhere", bench=self.make_harness().bench, out=io.StringIO(), workers=0,
                        sims=self.sims_helper)
        # Readings of the same names, another net's, in the other checkout.
        shutil.copytree(self.twork, self.tmp / "elsewhere")
        for d in (self.twork / "run", self.tmp / "elsewhere/run"):
            code, out, err = self.tcli("score", str(d), harness=other)
            self.assertEqual(code, 1)
            self.assertIn("from its own checkout", err)
            self.assertNotIn("main_capacity", out)

    def test_a_directory_is_itself_by_any_path(self):
        self.unscored()
        link = self.tmp / "linked"
        link.symlink_to(self.twork)
        # DIR by a link, from a checkout reached by one.
        h = rt.Test(state=self.state, work=link, bench=self.make_harness().bench, out=io.StringIO(), workers=0, sims=self.sims_helper)
        code, out, err = self.tcli("score", str(link / "run"), harness=h, out=h.out)
        self.assertEqual((code, err), (0, ""))
        self.assertIn("main_capacity", out)
        # And where the recorded path has become one.
        moved = self.tmp / "moved"
        self.twork.rename(moved)
        self.twork.symlink_to(moved)
        h = rt.Test(state=self.state, work=moved, bench=self.make_harness().bench, out=io.StringIO(), workers=0, sims=self.sims_helper)
        self.assertEqual(self.tcli("score", str(moved / "run"), harness=h)[0], 0)
        code, _, err = self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"cand={self.cand}", "--note", "n", harness=h)
        self.assertIn("was scored", err)

    def test_score_takes_the_lock_and_the_corpus(self):
        self.unscored()
        with self.make_harness().lock():
            code, _, err = self.score()
        self.assertEqual(code, 1)
        self.assertIn("another replay_test.py call holds", err)
        path = self.truth / "manifest.json"
        path.chmod(0o644)
        path.write_text(path.read_text() + "\n")
        code, _, err = self.score()
        self.assertEqual(code, 1)
        self.assertIn("TEST's corpus changed since it started", err)

    def test_the_rates_and_families_of_a_whole_corpus_are_its_own(self):
        cells = {**SMALL_CELLS, "star-7-10": {**SMALL_CELLS["star-7-10"], "family": "halve"}}
        with mock.patch.object(rt, "CELLS", cells), mock.patch.object(rt, "SPEC_SHA", None):
            with mock.patch.object(rt, "SPEC_SHA", rt.spec_sha()):
                code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("isn't this spec's", err)
        self.assertEqual(self.records(), [])

    def test_a_manifest_that_lacks_a_run_is_refused(self):
        path = self.truth / "manifest.json"
        manifest = json.loads(path.read_text())
        manifest["runs"].popitem()
        path.chmod(0o644)
        path.write_text(json.dumps(manifest))
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("isn't this spec's", err)
        self.assertEqual(self.records(), [])

    # --- the runs the hand net reads nothing in ---

    def quieted(self, ids, until=10**9, since=0):
        """The fake bench, the hand net's readings null in the runs `ids` from
        `since` to `until` µs."""
        null = 'if o["t"] < net.get("null_before", 0):'
        self.assertIn(null, td.FAKE)
        names = [f"{n}.jsonl" for n in ids]
        self.fake.write_text(td.FAKE.replace(
            null, f'if net.get("cap") == 600000 and os.path.basename(obs) in {names!r} and {since} <= o["t"] < {until}:'))

    def test_a_run_the_hand_net_reads_nothing_in_is_left_out_before_the_charge(self):
        (gone,) = [n for n, i in self.infos().items() if i.name == "star-3-5-tcp-off-s9"]
        self.quieted([gone])
        seen = []
        real = rt.Test.quiet

        def quiet(this, *a):
            got = real(this, *a)
            seen.append((got, self.records()))
            return got

        with mock.patch.object(rt.Test, "quiet", quiet):
            code, out, err = self.run_test()
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(seen, [([gone], [])])
        self.assertEqual(self.records()[0]["quiet"], [gone])
        self.assertEqual(out.count("reserved: 1 of 2 runs left out (no sample the hand net reads)"), 2)
        self.assertIn("its one use, 5 runs", out)
        self.assertIn("TEST: 5 runs of 6 (1 left out)", out)
        self.assertNotIn(gone, out)
        self.assertEqual(set(json.loads((self.truth / "per-run.json").read_text())), set(self.infos()) - {gone})
        self.assertFalse(list((self.twork / "run/readings").rglob(f"{gone}*")))
        self.assertEqual(json.loads((self.twork / "run/summary.json").read_text())["reference"]["left_out"],
                         ["reserved: 1 of 2 runs left out (no sample the hand net reads)"])
        self.assertEqual(self.score()[0], 0)
        self.assertEqual(list(self.twork.glob("check-*")), [])

    def test_a_run_the_hand_net_reads_late_is_scored(self):
        ids = list(self.infos())
        # Null to the last second, or but for the samples past 10 s (it reads before them alone).
        self.quieted(ids[:1], until=59_500_000)
        self.assertEqual(self.run_test()[0], 0)
        self.assertEqual(self.records()[0]["quiet"], [])

    def test_a_run_the_hand_net_reads_before_its_samples_alone_is_left_out(self):
        gone = next(iter(self.infos()))
        self.quieted([gone], since=9_900_000)
        # Whatever the weights' order, it is the hand net's readings that say.
        code, _, err = self.tcli("run", "--weights", f"cand={self.cand}", "--weights", f"hand={self.hand}", "--note", "n")
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(self.records()[0]["quiet"], [gone])

    def test_readings_before_every_sample_are_none_of_them(self):
        info, n = next(iter(self.infos().values())), next(iter(self.infos()))
        truth = json.loads((self.truth / f"test/{n}.json").read_text())
        self.assertTrue(rt.scorable(info, truth))
        self.assertTrue(rt.scorable(info, truth, [(0, 5.0)]))
        self.assertFalse(rt.scorable(info, truth, [(0, 5.0), (9_900_000, None)]))
        self.assertFalse(rt.scorable(info, truth, [(60_500_000, 5.0)]))

    def test_no_run_to_score_charges_nothing(self):
        self.quieted(self.infos())
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("reads nothing to score in any run; nothing is spent", err)
        self.assertEqual(self.records(), [])

    def test_the_hand_nets_replay_past_the_limit_is_the_next_calls(self):
        with mock.patch.object(rt.rd, "run_all", side_effect=rd.Overran("past")):
            code, out, err = self.run_test()
        self.assertEqual((code, err, self.records()), (rt.UNFINISHED, "", []))
        self.assertFalse((self.twork / "run").exists())

    def test_a_restart_reads_the_hand_net_again(self):
        gone = next(iter(self.infos()))
        self.quieted([gone])
        self.crash()
        self.assertEqual(self.records()[0]["quiet"], [gone])
        self.fake.write_text(td.FAKE + "# fixed\n")
        self.assertEqual(self.run_test("--restart", "it read null")[0], 0)
        self.assertEqual([r["quiet"] for r in self.records() if r["kind"] == "restart"], [[]])
        self.assertEqual(len(json.loads((self.truth / "per-run.json").read_text())), 6)

    # --- the record ---

    def test_the_run_takes_the_lock(self):
        with self.make_harness().lock():
            code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("another replay_test.py call holds", err)
        self.assertEqual(self.records(), [])

    def test_a_restart_is_on_no_bench_and_tool_of_any_record(self):
        self.crash()
        self.fake.write_text(td.FAKE + "# B\n")
        with self.passing(Failed("a defect")):
            self.assertEqual(self.run_test("--restart", "B")[0], 1)
        kinds = [r["kind"] for r in self.records()]
        n = len(self.calls())
        # Back on the first: neither the latest's bench nor one of its own.
        self.fake.write_text(td.FAKE)
        code, _, err = self.run_test("--restart", "A again")
        self.assertEqual(code, 1)
        self.assertIn("holds this bench and this tool already", err)
        self.assertEqual([r["kind"] for r in self.records()], kinds)
        # Refused before the hand net is replayed.
        self.assertEqual(len(self.calls()), n + 2)

    def test_a_pass_has_the_calls_time_left_and_no_more(self):
        clock, limits = Clock(1000.0), []
        self.crash()

        def take(tasks, limit, cwd, done=None):
            limits.append(limit)
            raise rd.Overran("past")

        real = rt.Test.own_bench
        for spent, want in ((0, 600), (200, 520), (700, None), (689.5, 30.5), (690.5, None)):
            def own(this, sha):
                clock.t += spent
                return real(this, sha)

            limits.clear()
            h = self.make_harness(clock=clock, limit=720)
            with self.passing(take), mock.patch.object(rt.Test, "own_bench", own):
                code, out, _ = self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"cand={self.cand}", "--note", "n", harness=h, out=h.out)
            self.assertEqual((code, limits), (rt.UNFINISHED, [] if want is None else [want]), spent)
            self.assertIn("call again", out)

    def test_plan_and_build_say_a_record_is_lost(self):
        self.run_test()
        path = self.state / "replay-test.jsonl"
        raw = path.read_bytes()
        path.unlink()
        before = {q: q.stat().st_mtime_ns for q in self.tmp.rglob("*")}
        for argv in (("plan",), ("build",)):
            code, out, err = self.tcli(*argv)
            self.assertEqual((code, err), (0, ""), argv)
            self.assertIn("is lost, and TEST runs once", out, argv)
            self.assertNotIn("hasn't been started", out)
        self.assertEqual({q: q.stat().st_mtime_ns for q in self.tmp.rglob("*") if q.name != ".replay-test-lock"},
                         {q: t for q, t in before.items() if q.name != ".replay-test-lock"})
        path.write_bytes(b"\n".join(raw.splitlines()[:-1]) + b"\n")
        self.assertIn("was cut short", self.tcli("plan")[1])
        path.write_bytes(raw)
        self.assertIn("scored", self.tcli("plan")[1])

    def synced(self):
        """A spy of what reaches the disk, in order: [(what, path), ...]."""
        events = []
        fsync, sync, replace = os.fsync, os.sync, os.replace

        def on_fsync(fd):
            events.append(("fsync", Path(os.readlink(f"/proc/self/fd/{fd}"))))
            fsync(fd)

        def on_replace(a, b):
            replace(a, b)
            events.append(("replace", Path(b)))

        def on_sync():
            events.append(("sync", None))
            sync()

        patch = mock.patch.multiple(rt.os, fsync=on_fsync, sync=on_sync, replace=on_replace)
        return events, patch

    def test_what_a_record_stands_for_is_on_disk_before_it(self):
        self.unscored()
        events, patch = self.synced()
        ledger = self.state / "replay-test.jsonl"
        with patch:
            self.assertEqual(self.score()[0], 0)
        at = events.index(("fsync", ledger))
        before, after = events[:at], events[at:]
        self.assertEqual(before[-1], ("sync", None))
        readings = [q for q in (self.twork / "run/readings").rglob("*")] + [self.twork / "run/readings"]
        self.assertEqual({q for k, q in before if k == "fsync"} & set(readings), set(readings))
        # The ledger and its directory, then each output: its bytes, its name.
        self.assertEqual(after[1], ("fsync", self.state))
        outputs = [self.truth / "per-run.json", *(d / n for d in (self.twork / "run", self.state / "replay-test") for n in ("tables.txt", "summary.json"))]
        for q in outputs:
            at = after.index(("replace", q))
            self.assertEqual(after[at - 1][0], "fsync")
            self.assertEqual((after[at - 1][1].parent, after[at + 1]), (q.parent, ("fsync", q.parent)))
        # A power loss right after the record: no output, and `score` writes them all.
        whole = {q: q.read_bytes() for q in outputs}
        for q in outputs:
            q.unlink()
        self.assertEqual(self.score()[0], 0)
        self.assertEqual({q: q.read_bytes() for q in outputs}, whole)

    def test_durably_is_on_disk_when_it_returns(self):
        events, patch = self.synced()
        path = self.tmp / "d" / "f"
        path.parent.mkdir()
        with patch:
            rt.durably(path, b"x")
        self.assertEqual([k for k, _ in events], ["fsync", "replace", "fsync"])
        self.assertEqual((events[0][1].parent, events[1][1], events[2][1]), (path.parent, path, path.parent))
        self.assertEqual((path.read_bytes(), path.stat().st_mode & 0o777), (b"x", 0o444))

    def test_a_lost_record_is_never_begun_again(self):
        self.run_test()
        (self.state / "replay-test.jsonl").unlink()
        for argv in (("run", "--weights", f"hand={self.hand}", "--weights", f"cand={self.cand}", "--note", "n"), ("sims",),
                     ("score", str(self.twork / "run"))):
            code, out, err = self.tcli(*argv)
            self.assertEqual(code, 1, argv)
            self.assertIn("is lost, and TEST runs once", err, argv)
            self.assertNotIn("main_capacity", out)
        self.assertFalse((self.state / "replay-test.jsonl").exists())

    def test_each_trace_of_a_lost_record_refuses_a_start(self):
        for trace in (self.truth / "started.json", self.truth / "per-run.json", self.state / "replay-test/tables.txt", self.twork / "run/x"):
            self.fresh_start()
            trace.parent.mkdir(parents=True, exist_ok=True)
            trace.write_text("{}")
            code, _, err = self.run_test()
            self.assertEqual(code, 1, trace)
            self.assertIn("a TEST the record doesn't hold", err, trace)
            self.assertEqual(self.records(), [], trace)
            trace.unlink()
        self.fresh_start()
        self.assertEqual(self.run_test()[0], 0)

    def test_the_start_is_marked_before_any_replay(self):
        seen = []

        def peek(*a, **k):
            seen.append((json.loads((self.truth / "started.json").read_text()), self.records()))
            raise Failed("x")

        with self.passing(peek):
            self.run_test()
        ((marker, records),) = seen
        self.assertEqual([marker], records)
        # One killed between the record and its mark is marked by the next call.
        (self.truth / "started.json").unlink()
        self.run_test()
        self.assertEqual(json.loads((self.truth / "started.json").read_text()), self.records()[0])

    def test_a_lost_record_is_found_after_a_start_alone(self):
        self.crash()
        (self.state / "replay-test.jsonl").unlink()
        shutil.rmtree(self.twork / "run")
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("is lost, and TEST runs once", err)

    def test_another_record_than_the_marked_ones_is_refused(self):
        self.crash()
        path = self.state / "replay-test.jsonl"
        lines = path.read_text().splitlines()
        path.write_text("\n".join([json.dumps({**json.loads(lines[0]), "note": "another"}), *lines[1:]]) + "\n")
        for argv in (("sims",), ("score", str(self.twork / "run"))):
            code, _, err = self.tcli(*argv)
            self.assertEqual(code, 1)
            self.assertIn("isn't the record of the TEST", err)
        self.assertIn("isn't the record of the TEST", self.run_test()[2])

    def test_a_record_cut_short_of_its_scoring_is_refused(self):
        self.run_test()
        path = self.state / "replay-test.jsonl"
        path.write_text("".join(x + "\n" for x in path.read_text().splitlines()[:-1]))
        for code, out, err in (self.run_test(), self.score()):
            self.assertEqual(code, 1)
            self.assertIn("was cut short", err)
            self.assertNotIn("main_capacity", out)

    def test_an_append_is_on_disk_and_on_a_line_of_its_own(self):
        ledger = rt.Ledger(self.tmp / "l.jsonl")
        ledger.path.write_text(json.dumps(START))
        synced = []
        with mock.patch.object(rt, "sync_dir", synced.append), mock.patch.object(rt.os, "fsync", lambda fd: synced.append("file")):
            ledger.append({"kind": "failed", "time": "t", "dir": "/x", "reason": "r"})
        self.assertEqual(synced, ["file", self.tmp])
        self.assertEqual([r["kind"] for r in ledger.records()], ["start", "failed"])
        ledger.append({"kind": "failed", "time": "t", "dir": "/x", "reason": "r"})
        self.assertEqual(len(ledger.path.read_text().splitlines()), 3)

    def test_a_second_scoring_stops_every_call(self):
        self.run_test()
        path = self.state / "replay-test.jsonl"
        path.write_text(path.read_text() + path.read_text().splitlines()[-1] + "\n")
        self.assertIn("a second scoring", self.score()[2])

    # --- the rest ---

    def test_truncated_replays_are_not_taken(self):
        cut = 'print("\\n".join(json.dumps(m) for m in (out[:100] if %s else out)))'
        whole = 'print("\\n".join(json.dumps(m) for m in out))'
        self.assertIn(whole, td.FAKE)
        # The hand net's own replay, before any charge.
        self.fake.write_text(td.FAKE.replace(whole, cut % '"check-" not in obs'))
        code, out, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("isn't whole; nothing is spent", err)
        self.assertEqual(self.records(), [])
        # The replays.
        self.fake.write_text(td.FAKE.replace(whole, cut % '"run/weights" in weights'))
        code, out, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("a replay's readings aren't whole", err)
        self.assertNotIn("main_capacity", out)
        self.assertEqual(list((self.twork / "run/readings").rglob("*.jsonl")), [])
        self.assertEqual(self.records()[1]["missing"], 12)

    def test_nothing_is_called_unspent_once_charged(self):
        self.crash()
        self.fake.write_text(td.FAKE.replace("a = sys.argv[1:]", 'sys.exit("Error: it loads none")'))
        code, _, err = self.run_test("--restart", "fixed")
        self.assertEqual(code, 1)
        self.assertIn("it loads none", err)
        self.assertIn("TEST is charged already", err)
        self.assertNotIn("nothing s", err)
        run = next(iter(self.infos()))
        (self.twork / f"obs/test/{run}.jsonl").unlink()
        code, _, err = self.run_test()
        self.assertEqual(code, 1)
        self.assertIn("TEST is charged already", err)
        self.assertNotIn("nothing is spent", err)
        self.sims()
        h = self.make_harness()
        h.bench.build = mock.Mock(side_effect=Failed("the build ran past 60 s"))
        code, _, err = self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"cand={self.cand}", "--note", "n", harness=h)
        self.assertIn("TEST is charged already", err)

    @unittest.skipIf(os.geteuid() == 0, "root removes what it may not write")
    def test_a_restart_that_cant_remove_the_replays_restarts_nothing(self):
        real = rd.run_all

        def some(tasks, limit, cwd, done=None, slots=None):
            real(list(tasks)[:2], limit, cwd, done)
            raise Failed("a defect")

        with self.passing(some):
            self.run_test()
        self.fake.write_text(td.FAKE + "# fixed\n")
        n = len(self.records())
        d = self.twork / "run/readings/hand"
        d.chmod(0o555)
        try:
            code, _, err = self.run_test("--restart", "fixed")
        finally:
            d.chmod(0o755)
        self.assertEqual(code, 1)
        self.assertIn("can't be removed", err)
        self.assertEqual(len(self.records()), n)

    def test_a_name_is_whole(self):
        code, _, err = self.tcli("run", "--weights", f"hand={self.hand}", "--weights", f"cand\n={self.cand}", "--note", "n")
        self.assertEqual(code, 1)
        self.assertIn("1-14 letters", err)


if __name__ == "__main__":
    unittest.main()
