#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The controller bench: its spec (SPEC_SHA, splits, seeds), the frozen
objective's statistics and gate over made-up data, the ledger's freezing,
budgets, charges and lock, what a VALIDATION view may tell, and the
runner's pieces that run nothing (its plan, files, costs, a held use's
sources and matrices). No sim runs, and no catalog: a use's scoring is
stood in for (tests/test_runner.py runs sims).

    python3 hack/controller-bench/tests/test_bench.py
"""

import json
import math
import os
import shutil
import stat
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import spec  # noqa: E402  (first: it puts hack/ and hack/meter-corpus on the path)
import corpus_spec  # noqa: E402
import ledger  # noqa: E402
import objective  # noqa: E402
import runner  # noqa: E402
import view  # noqa: E402
from simlab import suite as lab  # noqa: E402
from spec import Refused  # noqa: E402


def ups(env):
    """Every uplink rate a cell's settings name, Mbit/s."""
    return {float(x) for k, v in env.items() if k.endswith("_UP_MBIT") for x in v.split(",")}


def kbits(env):
    return {int(x.rstrip("cv")) for x in env.get("STRIMS_SIM_CORPUS_KBIT", "").split(",") if x}


class SpecTest(unittest.TestCase):
    def test_sha(self):
        self.assertEqual(spec.spec_sha(), spec.SPEC_SHA)

    def test_sha_moves_with_any_constant(self):
        for patch in (mock.patch.object(spec, "INFEASIBLE", ("star-15-10",)),
                      mock.patch.dict(spec.KINDS, {"test": {**spec.KINDS["test"], "budget": 2}}),
                      mock.patch.object(spec, "DEV_CORE", spec.DEV_CORE[:-1]),
                      mock.patch.dict(spec.VALIDATION[0]["env"], {"STRIMS_SIM_CAL_VIEWERS": "8"})):
            with patch:
                self.assertNotEqual(spec.spec_sha(), spec.SPEC_SHA)

    def test_dev_core(self):
        names = [c["name"] for c in spec.cells_of("dev-core")]
        self.assertEqual(len(names), 16)
        self.assertEqual(names, list(spec.DEV_CORE))
        self.assertLessEqual(set(names), {c["name"] for c in spec.DEV})

    def test_dev(self):
        names = {c["name"] for c in spec.DEV}
        self.assertLessEqual({c["name"] for c in lab.TIERS["robust"]}, names)
        self.assertLessEqual({f"{c['name']}-browsers" for c in lab.TIERS["browsers"]}, names)
        self.assertLessEqual({c["name"] for c in spec.screen_cells()}, names)
        self.assertEqual(len(names), len(spec.DEV))

    def test_hostile(self):
        own = {c["name"]: c["env"]["STRIMS_SIM_HOSTILE"] for c in lab.TIERS["scale"]
               if c["env"]["STRIMS_SIM_HOSTILE"] != "mix"}
        for c in spec.DEV + spec.VALIDATION + spec.TEST:
            self.assertEqual(c["env"].get("STRIMS_SIM_HOSTILE"), own.get(c["name"], "mix"), c["name"])
            self.assertIsNone(c["seeds"])

    def test_splits_apart(self):
        dev_tests = {c["test"] for c in spec.DEV}
        held_tests = {c["test"] for c in spec.VALIDATION + spec.TEST}
        self.assertEqual(held_tests, {spec.CORPUS_TEST, "wan_cable_seed"})
        self.assertFalse(dev_tests & held_tests)
        every = [c["name"] for s in spec.SPLITS.values() for c in s]
        self.assertEqual(len(every), len(set(every)))
        val, test = set(corpus_spec.VAL_UPS), set(corpus_spec.TEST_UPS)
        for c in spec.VALIDATION:
            if c["test"] == spec.CORPUS_TEST:
                self.assertTrue(ups(c["env"]) & val, c["name"])
                self.assertFalse(ups(c["env"]) & test or kbits(c["env"]) & set(corpus_spec.TEST_KBIT), c["name"])
        for c in spec.TEST:
            self.assertTrue(ups(c["env"]) & test or kbits(c["env"]) & set(corpus_spec.TEST_KBIT), c["name"])
            self.assertFalse(ups(c["env"]) & val, c["name"])
        stacks = {c["env"].get("STRIMS_SIM_RTC") for c in spec.VALIDATION + spec.TEST if c["test"] == spec.CORPUS_TEST}
        self.assertEqual(stacks, {None, corpus_spec.STACK_ENV["mixed"]["RTC"]})
        variants = {c["name"] for c in spec.TEST if "-variant-" in c["name"]}
        self.assertEqual(len(variants), 2 * len(corpus_spec.VARIANTS))

    def test_seed_ranges(self):
        ranges = [tuple(k["seeds"]) for k in spec.KINDS.values()] + [spec.TESTBED_SEEDS]
        self.assertEqual(ranges, [(7001, 7016), (7017, 7048), (7101, 7132), (7201, 7264), (7301, 7332),
                                  (7401, 7499)])
        flat = sorted(s for lo, hi in ranges for s in range(lo, hi + 1))
        self.assertEqual(len(flat), len(set(flat)))
        self.assertEqual({k: v["budget"] for k, v in spec.KINDS.items()},
                         {"dev-core": 40, "dev-full": 6, "validation": 3, "test": 1, "ceiling": 2})

    def test_seed_refusal(self):
        spec.check_seeds("dev-core", [7001, 7016])
        spec.check_seeds("test", range(7201, 7265))
        for kind, seeds in (("dev-core", [7001, 7017]), ("dev-full", [7016]), ("validation", [7133]),
                            ("test", [7101]), ("ceiling", [7401]), ("dev-core", [1, 2]), ("dev-core", [])):
            with self.assertRaises(Refused, msg=(kind, seeds)):
                spec.check_seeds(kind, seeds)
        with self.assertRaises(Refused):
            spec.check_seeds("nonesuch", [7001])
        spec.check_use("dev-core", ["star-3-10"], [7001])
        with self.assertRaises(Refused):
            spec.check_use("dev-core", ["star-3-5"], [7001])
        with self.assertRaises(Refused):
            spec.check_use("validation", ["star-3-10"], [7101])


def data(cells, ratios, collapses=None, breaks=(), effects=None, wire=1.0):
    """Made-up Data: cell i's pairs at seeds 1.. of base 1000 ms and arm
    1000 * ratios[i][seed] ms."""
    lag = {c: [(s + 1, 1000.0, 1000.0 * r) for s, r in enumerate(rs)] for c, rs in zip(cells, ratios)}
    collapses = collapses or {c: (0, 0, len(rs), 1.0) for c, rs in zip(cells, ratios)}
    return objective.Data(list(cells), lag, collapses, list(breaks), effects or {}, wire)


class ObjectiveTest(unittest.TestCase):
    def test_bootstrap_known_ratios(self):
        # Every seed's ratio is its cell's: the interval is the point.
        point, lo, hi = objective.bootstrap([[math.log(0.81)] * 16, [math.log(1.0)] * 16])
        for x in (point, lo, hi):
            self.assertAlmostEqual(x, 0.9, places=12)

    def test_bootstrap_interval(self):
        cells = [[math.log(0.9 * f) for f in (0.8, 1.25)] * 8, [math.log(0.9 * f) for f in (0.9, 1 / 0.9)] * 8]
        point, lo, hi = objective.bootstrap(cells)
        self.assertAlmostEqual(point, 0.9, places=12)
        self.assertLess(lo, point)
        self.assertLess(point, hi)
        self.assertLess(hi, 1.0)
        self.assertEqual(objective.bootstrap(cells), (point, lo, hi))
        # A wider spread widens it.
        wide = [[math.log(0.9 * f) for f in (0.5, 2.0)] * 8, cells[1]]
        _, wlo, whi = objective.bootstrap(wide)
        self.assertLess(wlo, lo)
        self.assertGreater(whi, hi)
        self.assertEqual(objective.bootstrap([]), (None, None, None))

    def test_primary(self):
        j = objective.judge(data(["a", "b", "c"], [[0.9] * 8, [0.9] * 8, [0.9] * 8]), "dev", guardrails={})
        self.assertAlmostEqual(j.primary["ratio"], 0.9, places=12)
        self.assertTrue(j.primary["passed"])
        self.assertTrue(j.passed)
        # An infeasible cell leaves the primary.
        d = data(["a", "b", "c"], [[0.9] * 8, [0.9] * 8, [2.0] * 8])
        self.assertFalse(objective.judge(d, "dev", guardrails={}).primary["passed"])
        j = objective.judge(d, "dev", infeasible=["c"], guardrails={})
        self.assertAlmostEqual(j.primary["ratio"], 0.9, places=12)
        self.assertEqual(j.primary["cells"], 2)
        self.assertTrue(j.primary["passed"])
        # Pooled collapses that rise fail it, whatever the lag.
        d = data(["a", "b"], [[0.9] * 16] * 2, {"a": (0, 8, 16, 0.002), "b": (0, 6, 16, 0.02)})
        j = objective.judge(d, "dev", guardrails={})
        self.assertLess(j.primary["collapse_p"], objective.ALPHA)
        self.assertFalse(j.primary["passed"])
        # A wire ratio past its bound fails its item.
        j = objective.judge(data(["a"], [[0.9] * 8], wire=1.03), "dev", guardrails={})
        self.assertEqual(dict(j.items)["wire/useful"], False)
        self.assertTrue(j.primary["passed"])

    def test_rise_p(self):
        self.assertEqual(objective.rise_p([(0, 0, 16)]), 1.0)
        # One stratum: the hypergeometric upper tail, C(4,2) C(4,0) / C(8,2).
        self.assertAlmostEqual(objective.rise_p([(0, 2, 4)]), 6 / 28, places=15)
        # Two strata: the convolution's tail. Each is X ~ H(n=2, K=1): 1/2.
        self.assertAlmostEqual(objective.rise_p([(0, 1, 2), (0, 1, 2)]), 0.25, places=15)
        self.assertAlmostEqual(objective.rise_p([(1, 0, 2), (0, 1, 2)]), 0.75, places=15)
        self.assertGreater(objective.rise_p([(5, 1, 16)]), 0.9)

    def test_holm(self):
        self.assertEqual(objective.holm([0.001, 0.01, 0.03, 0.04], 4), [True, True, False, False])
        self.assertEqual(objective.holm([0.04, 0.001, 0.01], 3), [True, True, True])
        self.assertEqual(objective.holm([0.06, 0.001, 0.01], 3), [False, True, True])
        self.assertEqual(objective.holm([0.01, 0.0124], 4), [True, True])
        # The cells without a break stand in the family.
        self.assertEqual(objective.holm([0.001, 0.01], 10), [True, False])
        self.assertEqual(objective.holm([0.02], 1), [True])
        self.assertEqual(objective.holm([], 5), [])
        with self.assertRaises(ValueError):
            objective.holm([0.01, 0.02], 1)

    def test_held_breaks_survive_holm(self):
        cells = [f"c{i}" for i in range(10)]
        collapses = {c: (0, 0, 16, 1.0) for c in cells}
        collapses["c1"], collapses["c2"] = (0, 9, 16, 0.001), (1, 7, 16, 0.04)
        brk = [{"cell": c, "kind": "collapsed", "metric": "collapsed", "x": collapses[c][3]} for c in ("c1", "c2")]
        d = data(cells, [[0.9] * 16] * 10, collapses, brk)
        dev = objective.judge(d, "dev", guardrails={})
        self.assertEqual([b["counted"] for b in dev.breaks], [True, True])
        held = objective.judge(d, "validation", guardrails={})
        self.assertEqual([b["counted"] for b in held.breaks], [True, False])
        self.assertEqual(dict(held.items)["collapsed"], False)
        d.breaks = brk[1:]
        held = objective.judge(d, "test", guardrails={})
        self.assertEqual(dict(held.items)["collapsed"], True)
        self.assertEqual(dict(objective.judge(d, "dev", guardrails={}).items)["collapsed"], False)

    def test_break_p(self):
        n, t = 16, objective.t975_at(15)
        g = lab.GUARD_RATIO

        def effect(lo_ln, hi_ln):
            return {"kind": "ratio", "n": n, "effect": math.exp((lo_ln + hi_ln) / 2), "lo": math.exp(lo_ln),
                    "hi": math.exp(hi_ln)}
        # An interval whose low end sits on the guard ratio breaks at p 0.05.
        d = data(["a"], [[1.0] * n], effects={("a", "lag_p99_ms"): effect(math.log(g), math.log(g) + 0.2)})
        b = {"cell": "a", "kind": "guard", "metric": "lag_p99_ms"}
        self.assertAlmostEqual(objective.break_p(b, d, g), 0.05, places=9)
        d.effects[("a", "lag_p99_ms")] = effect(math.log(g) + 0.1, math.log(g) + 0.3)
        self.assertLess(objective.break_p(b, d, g), 0.05)
        # The interval's half width over t975 is the standard error.
        e = effect(0.1, 0.3)
        self.assertAlmostEqual(objective.effect_t(e), 0.2 / (0.1 / t), places=9)
        d.effects[("a", "defector_gain")] = effect(-0.3, -0.1)
        self.assertLess(objective.break_p({"cell": "a", "kind": "below_one", "metric": "defector_gain"}, d, g), 0.05)
        d.effects[("a", "delivery")] = {"kind": "diff", "n": n, "effect": -0.02, "lo": -0.03, "hi": -0.01}
        p = objective.break_p({"cell": "a", "kind": "worse", "metric": "delivery"}, d, g)
        self.assertAlmostEqual(p, 2 * objective.upper_t(2 * t, 15), places=12)
        self.assertEqual(objective.break_p({"cell": "b", "kind": "worse", "metric": "delivery"}, d, g), 0.0)

    def test_gate_items(self):
        brk = [{"cell": "a", "kind": "worse", "metric": "delivery", "x": -0.02}]
        d = data(["a"], [[0.9] * 8], breaks=brk,
                 effects={("a", "delivery"): {"kind": "diff", "n": 8, "effect": -0.02, "lo": -0.03, "hi": -0.01}})
        j = objective.judge(d, "dev", guardrails=lab.GUARDRAILS)
        self.assertEqual([n for n, _ in j.items], ["primary", "collapsed", *lab.GUARDRAILS, "wire/useful"])
        self.assertEqual([n for n, ok in j.items if not ok], ["delivery"])
        self.assertFalse(j.passed)


# Distinctive names and per-cell numbers, none of which a held view may tell.
PLANTED = ["zqx-planted-alpha", "zqx-planted-beta", "zqx-planted-gamma"]


def planted():
    ratios = [[0.7317] * 8, [1.2793] * 8, [0.8641] * 8]
    collapses = {PLANTED[0]: (2, 9, 8, 0.0123), PLANTED[1]: (0, 0, 8, 1.0), PLANTED[2]: (3, 4, 8, 0.8765)}
    breaks = [{"cell": PLANTED[0], "kind": "collapsed", "metric": "collapsed", "x": 0.0123},
              {"cell": PLANTED[1], "kind": "guard", "metric": "lag_p99_ms", "x": 1.2793},
              {"cell": PLANTED[2], "kind": "worse", "metric": "delivery", "x": -0.0371}]
    effects = {(PLANTED[1], "lag_p99_ms"): {"kind": "ratio", "n": 8, "effect": 1.2793, "lo": 1.1923, "hi": 1.3727},
               (PLANTED[2], "delivery"): {"kind": "diff", "n": 8, "effect": -0.0371, "lo": -0.0583, "hi": -0.0159}}
    return data(PLANTED, ratios, collapses, breaks, effects, wire=1.0417)


class ViewTest(unittest.TestCase):
    def numbers(self):
        out = set()
        for x in (0.7317, 1.2793, 0.8641, 0.0123, 0.8765, 1.1923, 1.3727, -0.0371, -0.0583, -0.0159, 1.0417):
            for f in ("{:.2f}", "{:.3f}", "{:.4f}", "{:.3g}", "x{:.2f}", "x{:.3f}"):
                out.add(f.format(x))
        return out - {"1.00", "0.01", "-0.04", "-0.02", "0.88", "1.19"}

    def test_held_view_tells_no_cell(self):
        d = planted()
        for split, kind in (("validation", "validation"), ("test", "test")):
            j = objective.judge(d, split)
            text = view.render(kind, "base", [("cand", j, None, None)])
            for name in PLANTED + ["zqx", "planted"]:
                self.assertNotIn(name, text)
            for number in self.numbers():
                self.assertNotIn(number, text, number)
            self.assertIn("primary", text)
            self.assertIn("FAIL", text)
            self.assertIn(f"{j.primary['ratio']:.3f}", text)
        # The DEV view tells them all: the planting shows.
        text = view.render("dev-core", "base", [("cand", objective.judge(d, "dev"), None, None)])
        for name in PLANTED:
            self.assertIn(name, text)
        self.assertIn("0.0123", text)


# Made-up judgements by split and cells, made once.
JUDGED = {}


class LedgerTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="controller-bench-"))
        self.addCleanup(shutil.rmtree, self.tmp)
        self.ledger = ledger.Ledger(self.tmp / "controller-bench")
        self.paths = {}
        for key, path in objective.PINNED.items():
            self.paths[key] = self.tmp / path.name
            shutil.copyfile(path, self.paths[key])
        self.said = []
        self.judged = []
        self.score = mock.patch.object(objective, "score", side_effect=self.fake_score)
        self.score.start()
        self.addCleanup(self.score.stop)
        self.card = mock.patch.object(ledger, "scorecard", return_value=None)
        self.card.start()
        self.addCleanup(self.card.stop)

    def fake_score(self, cells, base, arm, split, infeasible, title=None):
        names = [c["name"] for c in cells]
        self.judged.append((split, names))
        if (split, tuple(names)) not in JUDGED:
            d = data(names, [[0.9] * 4] * len(names))
            JUDGED[split, tuple(names)] = objective.judge(d, split), d
        return JUDGED[split, tuple(names)]

    def pins(self):
        return objective.pins(spec.SPEC_SHA, self.paths)

    def arms(self, env=None):
        return [{"name": "base", "ref": "main", "sha": "a" * 40, "env": {}},
                {"name": "cand", "ref": "lane", "sha": "b" * 40, "env": env or {"STRIMS_SIM_EXP": "carried-meter"}}]

    def sides(self, cells, seeds, charged):
        # A use is charged before its arms run.
        self.assertEqual(self.ledger.entries()[-1]["status"], "started")
        self.assertEqual(self.ledger.entries()[-1]["id"], charged.id)
        side = {(c["name"], s): (f"{c['name']}:{s}", "src") for c in cells for s in seeds[:4]}
        return {"base": side, "cand": side}

    def use(self, kind="dev-core", sides_of=None, arms=None, pins=None):
        return ledger.use(self.ledger, kind, "lane-a", arms or self.arms(), sides_of or self.sides, "a change", 0.12,
                          tokens=1234, pins=pins or self.pins(), say=self.said.append)

    def freeze(self):
        with self.ledger.lock():
            self.ledger.freeze(self.pins())

    def test_unfrozen_refuses(self):
        with self.assertRaisesRegex(Refused, "isn't frozen"):
            self.use()
        self.assertEqual(self.ledger.entries(), [])

    def test_freeze_once(self):
        self.freeze()
        self.assertEqual(stat.S_IMODE(os.stat(self.ledger.root).st_mode), 0o700)
        self.assertEqual(self.ledger.header()["pins"], self.pins())
        with self.assertRaisesRegex(Refused, "frozen already"), self.ledger.lock():
            self.ledger.freeze(self.pins())

    def test_refuses_after_a_change(self):
        self.freeze()
        entry = self.use()
        self.assertEqual((entry["status"], entry["id"], entry["passed"]), ("done", "dev-core-01", True))
        for key in self.paths:
            saved = self.paths[key].read_bytes()
            self.paths[key].write_bytes(saved + b"\n")
            with self.assertRaisesRegex(Refused, "changed since"):
                self.use()
            self.paths[key].write_bytes(saved)
        with mock.patch.object(lab, "GUARD_RATIO", 1.2), self.assertRaisesRegex(Refused, "guard_ratio changed"):
            self.use()
        with self.assertRaisesRegex(Refused, "spec_sha changed"):
            self.use(pins={**self.pins(), "spec_sha": "0" * 64})
        with mock.patch.object(spec, "INFEASIBLE", ("star-3-10",)), self.assertRaisesRegex(Refused, "SPEC_SHA"):
            self.use()
        self.assertEqual(len(self.ledger.entries()), 1)
        self.assertEqual(self.use()["id"], "dev-core-02")

    def test_budget(self):
        self.freeze()
        for i in range(39):
            self.use()

        def crash(cells, seeds, charged):
            raise RuntimeError("the runner died")
        with self.assertRaisesRegex(Refused, "dev-core-40 is spent"):
            self.use(sides_of=crash)
        self.assertEqual(self.ledger.entries()[-1]["status"], "failed")
        self.assertEqual(self.ledger.left("dev-core"), 0)
        with self.assertRaisesRegex(Refused, "budget is spent"):
            self.use()
        self.assertEqual(len(self.ledger.of("dev-core")), 40)
        self.assertEqual(self.ledger.left("dev-full"), 6)
        line = self.ledger.of("dev-core")[0]
        for key in ("lane", "arms", "commits", "spec_sha", "wall", "farm_usd", "tokens", "note", "view"):
            self.assertIn(key, line)
        self.assertEqual(line["commits"], ["a" * 40, "b" * 40])

    def test_seeds_outside_the_range_spend(self):
        self.freeze()

        def early(cells, seeds, charged):
            side = {(cells[0]["name"], 7000): ("k", "src")}
            return {"base": side, "cand": side}
        with self.assertRaisesRegex(Refused, "aren't dev-core's"):
            self.use(sides_of=early)
        self.assertEqual(self.ledger.left("dev-core"), 39)

    def test_unreadable_line_stops_charges(self):
        self.freeze()
        with open(self.ledger.path, "ab") as f:
            f.write(b'{"kind": "dev-core", "torn\n')
        with self.assertRaisesRegex(Refused, "isn't a use"):
            self.use()

    def test_lock_only_around_lines(self):
        self.freeze()
        inner = []

        def sides(cells, seeds, charged):
            # Another lane charges while this use runs, and a record lands at once.
            inner.append(self.use(sides_of=self.sides)["id"])
            charged.record(farm_usd=1.5, farm_run="s00000-00")
            line = next(e for e in self.ledger.entries() if e["id"] == charged.id)
            self.assertEqual((line["status"], line["farm_usd"], line["farm_run"]), ("started", 1.5, "s00000-00"))
            side = {(c["name"], s): (f"{c['name']}:{s}", "src") for c in cells for s in seeds[:4]}
            return {"base": side, "cand": side}
        entry = self.use(sides_of=sides)
        self.assertEqual((entry["id"], inner), ("dev-core-01", ["dev-core-02"]))
        self.assertEqual((entry["farm_usd"], self.ledger.of("dev-core")[0]["farm_usd"]), (1.5, 1.5))
        self.assertEqual([e["status"] for e in self.ledger.entries()], ["done", "done"])

    def test_lock_waits(self):
        import threading

        self.freeze()
        held, release = threading.Event(), threading.Event()

        def hold():
            with self.ledger.lock():
                held.set()
                release.wait(5)
        t = threading.Thread(target=hold)
        t.start()
        held.wait(5)
        threading.Timer(0.3, release.set).start()
        self.assertEqual(self.use()["status"], "done")
        t.join()
        held.clear()
        release.clear()
        t = threading.Thread(target=hold)
        t.start()
        held.wait(5)
        with self.assertRaisesRegex(Refused, "held the ledger's lock"), self.ledger.lock(wait=0.2):
            pass
        release.set()
        t.join()

    def test_held_use(self):
        self.freeze()
        with self.assertRaisesRegex(Refused, "no VALIDATION use passed"):
            self.use("test")
        with self.assertRaisesRegex(Refused, "one arm alone"):
            self.use("validation", arms=self.arms() + [{**self.arms()[1], "name": "told"}])
        entry = self.use("validation")
        self.assertEqual(self.judged[-1], ("validation", [c["name"] for c in spec.VALIDATION]))
        private = Path(entry["private"])
        self.assertEqual(stat.S_IMODE(private.stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(private.parent.stat().st_mode), 0o700)
        self.assertTrue(private.is_relative_to(self.ledger.root))
        tables = json.loads(private.read_text())
        self.assertIn("val-chain-tcp", json.dumps(tables))
        for c in spec.VALIDATION:
            self.assertNotIn(c["name"], entry["view"])
            self.assertNotIn(c["name"], self.ledger.path.read_text())
        # TEST is charged for the arm VALIDATION passed, with its settings.
        with self.assertRaisesRegex(Refused, "no VALIDATION use passed"):
            self.use("test", arms=self.arms({"STRIMS_SIM_EXP": "other"}))
        self.assertEqual(self.use("test")["id"], "test-01")
        with self.assertRaisesRegex(Refused, "budget is spent"):
            self.use("test")


class RowsTest(unittest.TestCase):
    """rows_sides over a stand-in catalog: an experiment's arms, its jobs."""

    def setUp(self):
        from simlab import scoring

        self.cell = spec.by_name(spec.DEV)["star-3-10"]
        self.arms = [{"name": "base", "ref": "main", "sha": "a" * 40, "env": {}},
                     {"name": "cand", "ref": "lane", "sha": "b" * 40, "env": {"STRIMS_SIM_EXP": "carried-meter"}}]
        self.labels = {"base": "strims-sim-x", "cand": "strims-sim-x~" + ledger.env_tag(self.arms[1]["env"])}
        self.seeds = [7001, 7002]
        self.jobs = {}
        self.side = {}
        for label, a in zip(self.labels.values(), self.arms):
            self.side[label] = {("star-3-10", s): (f"{label}:{s}", "src") for s in self.seeds}
            self.side[label][("halve-99-99", 7001)] = (f"{label}:other", "src")
            for s in self.seeds:
                self.jobs[f"{label}:{s}"] = {"k": f"{label}:{s}", "test": self.cell["test"], "seed": s,
                                             "commit": a["sha"], "dirty": False, "env": dict(self.cell["env"])}
        for p in (mock.patch.object(scoring, "sides", side_effect=lambda exp, labels: self.side),
                  mock.patch.object(scoring, "query", side_effect=lambda sql: list(self.jobs.values()))):
            p.start()
            self.addCleanup(p.stop)

    def sides(self):
        return ledger.rows_sides("exp", self.labels, "dev-core", self.arms)

    def refused(self, why):
        with self.assertRaisesRegex(Refused, why):
            self.sides()

    def test_rows(self):
        got = self.sides()
        self.assertEqual(sorted(got["cand"]), [("star-3-10", s) for s in self.seeds])

    def test_refusals(self):
        job = self.jobs[f"{self.labels['cand']}:7001"]
        for key, value, why in (("commit", "c" * 40, "ran cccc"), ("dirty", True, "dirty"),
                                ("test", "calibration_other", "isn't the cell's run"),
                                ("env", {**self.cell["env"], "STRIMS_SIM_HOSTILE": "off"}, "STRIMS_SIM_HOSTILE"),
                                ("env", {**self.cell["env"], "STRIMS_SIM_EXP": "other"}, "STRIMS_SIM_EXP")):
            saved = job[key]
            job[key] = value
            self.refused(why)
            job[key] = saved
        self.sides()
        # A farm job records its arm's settings: the base's can't hold the arm's knob.
        self.jobs[f"{self.labels['base']}:7002"]["env"]["STRIMS_SIM_EXP"] = "carried-meter"
        self.refused("STRIMS_SIM_EXP")
        del self.jobs[f"{self.labels['base']}:7002"]["env"]["STRIMS_SIM_EXP"]
        self.labels["cand"] = "strims-sim-x~00000000"
        self.refused("tagged for other settings")
        self.labels["cand"] = "strims-sim-x~" + ledger.env_tag(self.arms[1]["env"])
        self.side[self.labels["cand"]][("star-3-10", 7100)] = ("late", "src")
        self.refused("aren't dev-core's.*nothing is spent")

    def test_held_kinds_refused(self):
        for kind in ("validation", "test"):
            with self.assertRaisesRegex(Refused, "runs its own jobs once it is charged"):
                ledger.rows_sides("exp", self.labels, kind, self.arms)

    def test_same_build(self):
        # A local binary is recorded as built from the first commit of its
        # inputs: a commit of the same build inputs is its arm's.
        with mock.patch.object(ledger, "build_key", side_effect=lambda sha: {"a" * 40: "k1", "c" * 40: "k1"}.get(sha)):
            self.assertTrue(ledger.same_build("c" * 40, "a" * 40))
            self.assertFalse(ledger.same_build("c" * 40, "b" * 40))
            self.assertFalse(ledger.same_build("d" * 40, "e" * 40))
        self.assertTrue(ledger.same_build("d" * 40, "d" * 40))

    def test_arm_over_a_cell_setting(self):
        # An honest arm: a local job records its cell's mix, a farm job the arm's off.
        self.arms[1]["env"] = {"STRIMS_SIM_HOSTILE": "off"}
        self.labels["cand"] = "strims-sim-x~" + ledger.env_tag(self.arms[1]["env"])
        self.side[self.labels["cand"]] = self.side.pop("strims-sim-x~" + ledger.env_tag(
            {"STRIMS_SIM_EXP": "carried-meter"}))
        self.sides()
        self.jobs[f"{self.labels['cand']}:7001"] = self.jobs.pop(
            "strims-sim-x~" + ledger.env_tag({"STRIMS_SIM_EXP": "carried-meter"}) + ":7001")
        self.jobs[f"{self.labels['cand']}:7001"]["env"]["STRIMS_SIM_HOSTILE"] = "off"
        self.sides()
        self.assertEqual(ledger.env_wrong({"A": "1", "B": "2"}, {"A": "1", "B": "3"}, {}, set()), ["B"])
        self.assertEqual(ledger.env_wrong({"A": "1"}, {"A": "1"}, {"C": "x"}, {"C"}), [])
        self.assertEqual(ledger.env_wrong({"A": "1", "C": "y"}, {"A": "1"}, {"C": "x"}, {"C"}), ["C"])
        self.assertEqual(ledger.env_wrong({"A": "1", "C": "x"}, {"A": "1"}, {}, {"C"}), ["C"])


class RunnerTest(unittest.TestCase):
    """runner.py's pieces that run no sim (tests/test_runner.py runs sims)."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="controller-bench-"))
        self.addCleanup(shutil.rmtree, self.tmp)

    def test_seeds_and_cells(self):
        self.assertEqual(runner.parse_seeds("7001-7003,7010"), [7001, 7002, 7003, 7010])
        with self.assertRaises(Refused):
            runner.parse_seeds("a-b")
        cells, seeds = runner.plan("dev-core", ["star-3-10", "halve-7-20"], [7002, 7001])
        self.assertEqual(([c["name"] for c in cells], seeds), (["halve-7-20", "star-3-10"], [7001, 7002]))
        self.assertEqual(len(runner.plan("dev-core")[0]), 16)
        for kind, only, seeds in (("dev-core", ["star-3-5"], None), ("dev-core", None, [7017]),
                                  ("validation", ["star-3-10"], None), ("validation", None, [7001])):
            with self.assertRaises(Refused, msg=(kind, only, seeds)):
                runner.plan(kind, only, seeds)
        self.assertEqual((runner.default_where("dev-core"), runner.default_where("validation")), ("local", "farm"))

    def test_file_cells(self):
        chain = spec.by_name(spec.VALIDATION)["val-chain-tcp"]
        text = chain["env"]["STRIMS_SIM_CAL_TOPOLOGY"]
        (got,) = runner.file_cells([chain], self.tmp)
        path = Path(got["env"]["STRIMS_SIM_CAL_TOPOLOGY"])
        self.assertEqual(path.read_text(), text)
        self.assertTrue(path.is_relative_to(self.tmp))
        self.assertEqual({k: v for k, v in got["env"].items() if k not in spec.FILE_KNOBS},
                         {k: v for k, v in chain["env"].items() if k not in spec.FILE_KNOBS})
        # Named for its text: the same path again, so a resumed run's job is the same job.
        self.assertEqual(runner.file_cells([chain], self.tmp)[0]["env"], got["env"])
        self.assertTrue(runner.has_file_knob(chain))
        self.assertFalse(runner.has_file_knob(spec.by_name(spec.VALIDATION)["val-churn-tcp"]))

    def test_costs(self):
        lines = [{"run": "s1-00", "began": "2026-12-04T10:00:00+00:00", "cost": 0.5, "s3": {"cost": 0.02}},
                 {"run": "s1-00", "began": "2026-12-04T08:00:00+00:00", "cost": 9.0},
                 {"run": "s2-00", "began": "2026-12-04T10:00:00+00:00", "cost": 7.0},
                 {"run": "s1-00", "began": "2026-12-04T10:30:00+00:00", "cost": 0.25}]
        (self.tmp / "costs.jsonl").write_text("".join(json.dumps(r) + "\n" for r in lines) + "torn")
        with mock.patch.object(runner.store, "farm_state", return_value=self.tmp):
            began = runner.at("2026-12-04T09:00:00+00:00")
            self.assertAlmostEqual(runner.cost_since("s1-00", began), 0.77)
            self.assertEqual(runner.cost_since(None, began), 0.0)
            self.assertEqual(runner.cost_since("s3-00", began), 0.0)

    def test_held_sources(self):
        sides = {"base": {("c", 1): ("k1", "suite/w/new1")}, "cand": {("c", 1): ("k2", "farm/s1-00/i-1/0")}}
        self.assertEqual(runner.own_sources(sides, {"suite/w/old"}), ["farm/s1-00/i-1/0", "suite/w/new1"])
        with self.assertRaisesRegex(Refused, "before the use was charged"):
            runner.own_sources(sides, {"suite/w/new1"})
        farm = runner.Farm.__new__(runner.Farm)
        farm.run_name = "s1-00"
        began = runner.at("2026-12-04T10:00:00+00:00")
        cell = {"name": "c"}
        ok = {"src": "farm/s1-00/i-1/0", "at": "2026-12-04T10:05:00+00:00"}
        farm.own([(cell, 1, ok)], began)
        for rec in ({**ok, "src": "farm/s9-00/i-1/0"}, {**ok, "at": "2026-12-04T09:59:59+00:00"}, {"src": ok["src"]}):
            with self.assertRaisesRegex(Refused, "another run's"):
                farm.own([(cell, 1, rec)], began)

    def test_held_matrices(self):
        # A held farm run's matrices: in the private work dir, each arm's
        # settings in its cells' [env], and no index in the shared farm-runs/.
        cells = [spec.by_name(spec.VALIDATION)["val-churn-tcp"]]
        arms = [{"name": "base", "ref": "HEAD", "sha": lab.git("rev-parse", "HEAD"), "env": {}},
                {"name": "cand", "ref": "HEAD", "sha": lab.git("rev-parse", "HEAD"),
                 "env": {"STRIMS_SIM_EXP": "carried-meter"}}]
        farm = runner.Farm(cells, [7101, 7102], arms, True, self.tmp, ["--local"], lambda *_: None)
        self.assertEqual(len(farm.matrices), 2)
        for a in arms:
            name, arm_cells, index = farm.of[a["name"]]
            path = self.tmp / "farm" / f"{name}-00.toml"
            self.assertIn(str(path), farm.matrices)
            text = path.read_text()
            self.assertIn(f'[arms]\n{a["name"]} = "{a["sha"]}"\n[env]\n', text)
            self.assertIn('STRIMS_SIM_SEED = ["7101", "7102"]', text)
            for k, v in {**cells[0]["env"], **a["env"]}.items():
                self.assertIn(f"{k} = {json.dumps(v)}\n", text)
            self.assertEqual(("STRIMS_SIM_EXP" in text), bool(a["env"]))
            self.assertEqual(index["arms"], {a["name"]: a["sha"]})
            for pending in (False, True):
                self.assertFalse(lab.farm_index(name, pending).exists())


if __name__ == "__main__":
    unittest.main()
