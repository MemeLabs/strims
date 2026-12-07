#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The controller bench: its spec (SPEC_SHA, splits, seeds), the cells'
margins on hand-built cells, the frozen
objective's statistics and gate over made-up data, the ledger's freezing,
budgets, charges and lock, what a VALIDATION view may tell, and the
runner's pieces that run nothing (its plan, files, costs, a held use's
sources and matrices). No sim runs, and no catalog: a use's scoring is
stood in for, and the objective's query reads a DuckDB file of made-up
runs (tests/test_runner.py runs sims).

    python3 hack/controller-bench/tests/test_bench.py
"""

import contextlib
import fcntl
import functools
import importlib.metadata
import io
import json
import math
import os
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import spec  # noqa: E402  (first: it puts hack/ and hack/meter-corpus on the path)
import bench  # noqa: E402
import corpus_spec  # noqa: E402
import feasibility  # noqa: E402
import ledger  # noqa: E402
import objective  # noqa: E402
import rebaseline_side  # noqa: E402
import runner  # noqa: E402
import view  # noqa: E402
from simlab import scoring  # noqa: E402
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
        # Every cell runs the mix but scale's own settings and the corpus's
        # chains, which run honest as the corpus ran them.
        own = {c["name"]: c["env"]["STRIMS_SIM_HOSTILE"] for c in lab.TIERS["scale"]
               if c["env"]["STRIMS_SIM_HOSTILE"] != "mix"}
        chains = {c["name"] for c in spec.VALIDATION + spec.TEST if "-chain-" in c["name"]}
        self.assertEqual(len(chains), 6)
        for c in spec.VALIDATION + spec.TEST:
            self.assertEqual("STRIMS_SIM_CAL_TOPOLOGY" in c["env"], c["name"] in chains, c["name"])
        for c in spec.DEV + spec.VALIDATION + spec.TEST:
            want = "off" if c["name"] in chains else own.get(c["name"], "mix")
            self.assertEqual(c["env"].get("STRIMS_SIM_HOSTILE"), want, c["name"])
            self.assertIsNone(c["seeds"])

    def test_splits_held_out(self):
        # DEV is disjoint from VALIDATION and TEST by (shape, parameters):
        # a held cell of a DEV shape holds out a parameter of every DEV
        # cell of its shape, and no DEV cell carries a held-out rate.
        held_ups = set(corpus_spec.VAL_UPS + corpus_spec.TEST_UPS)
        for d in spec.DEV:
            p = spec.params(d)
            self.assertFalse(p["ups"] & held_ups or p["kbit"] & set(corpus_spec.TEST_KBIT), d["name"])
        dev = {}
        for d in spec.DEV:
            dev.setdefault(spec.shape(d), []).append(spec.params(d))
        for split in ("validation", "test"):
            for c in spec.SPLITS[split]:
                mine, theirs = spec.params(c), dev.get(spec.shape(c), [])
                self.assertEqual(c["tag"], "shared" if theirs else "novel", c["name"])
                if not theirs:
                    # A novel cell holds every parameter out, its shape none of DEV's.
                    self.assertEqual(spec.held_out(c, split, spec.DEV), list(spec.PARAMS), c["name"])
                self.assertTrue(spec.held_out(c, split, spec.DEV), c["name"])
                for p in theirs:
                    self.assertTrue(any(mine[k] != p[k] for k in spec.PARAMS), c["name"])
        # Shapes the corpus shares with DEV: the corpus's stars run
        # calibration_star, its seeds that relay too the screen's scenario.
        by = spec.by_name(spec.DEV + spec.VALIDATION + spec.TEST)
        for held, dev_cell in (("val-compete-tcp", "mesh6-15-5-relays-up"), ("val-thin-relays-tcp", "thin-15-10"),
                               ("val-depart-tcp", "mesh6-31-10"), ("val-seed-few-tcp", "star-3-10"),
                               ("val-sar-low-tcp", "seed-and-relay"), ("val-wan-crowd-tcp", "wan-residential-seed"),
                               ("test-wan-mobile-variant-mixed", "wan-mobile-viewers"),
                               ("test-seed-and-relay-variant-tcp", "seed-and-relay-viewers-up"),
                               ("test-two-streams-tcp", "wan-residential-two-streams")):
            self.assertEqual(spec.shape(by[held]), spec.shape(by[dev_cell]), held)
            self.assertEqual(by[held]["tag"], "shared", held)
        for novel in ("val-chain-tcp", "val-renditions-mixed", "val-wan-cable-tcp", "cable-200-4", "test-chain-tcp",
                      "test-chain-variant-tcp", "test-renditions-variant-mixed", "test-wan-cable-mixed"):
            self.assertEqual(by[novel]["tag"], "novel", novel)
        self.assertFalse(any("tag" in c for c in spec.DEV))
        # A held cell at a DEV cell's parameters holds out nothing; each
        # parameter moved holds it out, a rate only where its split holds
        # that rate out.
        relays = by["mesh6-15-5-relays-up"]
        self.assertEqual(spec.held_out(relays, "validation", spec.DEV), [])

        def moved(**env):
            return {**relays, "env": {**relays["env"], **spec.knobs(env)}}
        self.assertEqual(spec.held_out(moved(CAL_VIEWERS="9"), "test", spec.DEV), ["viewers"])
        self.assertEqual(spec.held_out(moved(CAL_SEED_UP_MBIT="33"), "validation", spec.DEV), ["ups"])
        self.assertEqual(spec.held_out(moved(CAL_SEED_UP_MBIT="33"), "test", spec.DEV), [])
        self.assertEqual(spec.held_out(moved(COMPETE="hosts:1,2@25:20"), "test", spec.DEV), ["compete"])
        corpus = {**relays, "test": spec.CORPUS_TEST, "env": {**relays["env"], "STRIMS_SIM_CORPUS": "star",
                                                               "STRIMS_SIM_CORPUS_KBIT": "750c"}}
        self.assertEqual(spec.held_out(corpus, "test", spec.DEV), ["kbit"])
        self.assertEqual(spec.held_out(corpus, "validation", spec.DEV), [])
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

    def test_no_cell_names_a_swarm_controller(self):
        # The controller is an arm's to set: a use's collapse rule is read
        # from its arms' settings alone (ledger.collapse_rule), and
        # check_arms refuses an arm over a setting a cell sets.
        for split, cells in spec.SPLITS.items():
            self.assertEqual([c["name"] for c in cells if "STRIMS_SIM_CONTROLLER" in c["env"]], [], split)
        self.assertNotIn("STRIMS_SIM_CONTROLLER", ledger.cell_settings())

    def test_unread_settings_hold_out_nothing(self):
        # A setting the cell's test doesn't read changes nothing of its run,
        # so it holds out no parameter: a copy of a DEV cell with one runs
        # exactly that cell.
        dev = spec.by_name(spec.DEV)

        def copy(name, **env):
            return {**dev[name], "env": {**dev[name]["env"], **spec.knobs(env)}}
        for name, env in (("wan-residential-seed", {"CORPUS_SEED_UP_MBIT": "16"}),
                          ("wan-residential-seed", {"CORPUS_SECOND_UP_MBIT": "33"}),
                          ("wan-residential-seed", {"VIEWERS": "24"}),
                          ("wan-residential-seed", {"CORPUS_VARY": "1"}),
                          ("wan-residential-seed", {"CORPUS_KBIT": "750c"}),
                          ("wan-mobile-viewers", {"CORPUS_ACCESS": "lte:9"}),
                          ("star-15-10", {"CORPUS_SEED_UP_MBIT": "16"}),
                          ("star-15-10", {"MBIT": "8"})):
            c = copy(name, **env)
            self.assertEqual(spec.params(c), spec.params(dev[name]), (name, env))
            for split in ("validation", "test"):
                self.assertEqual(spec.held_out(c, split, spec.DEV), [], (name, env, split))
        # Where the test reads it, it counts: a seed that relays too takes a
        # viewer count, the corpus's residential family its seed's uplink,
        # but its star family takes calibration_star's.
        self.assertEqual(spec.params(copy("seed-and-relay", VIEWERS="24"))["viewers"], 24)
        corpus = {**dev["wan-residential-seed"], "test": spec.CORPUS_TEST,
                  "env": {"STRIMS_SIM_CORPUS": "residential", "STRIMS_SIM_CORPUS_SEED_UP_MBIT": "16"}}
        self.assertIn(16.0, spec.params(corpus)["ups"])
        corpus["env"]["STRIMS_SIM_CORPUS"] = "star"
        self.assertNotIn(16.0, spec.params(corpus)["ups"])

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

    def test_plan(self):
        # Every kind runs every cell at every seed; DEV-core alone may
        # declare a subset, which the ledger records.
        for kind in spec.KINDS:
            cells, seeds = spec.plan(kind)
            self.assertEqual((cells, seeds), (spec.cells_of(kind), spec.seeds_of(kind)))
            self.assertIsNone(spec.subset(kind, cells, seeds))
        cells, seeds = spec.plan("dev-core", ["star-3-10", "halve-7-20"], [7002, 7001])
        self.assertEqual(([c["name"] for c in cells], seeds), (["halve-7-20", "star-3-10"], [7001, 7002]))
        self.assertEqual(spec.subset("dev-core", cells, seeds),
                         {"cells": ["halve-7-20", "star-3-10"], "seeds": [7001, 7002]})
        self.assertEqual(spec.subset("dev-core", *spec.plan("dev-core", None, [7003])),
                         {"cells": list(spec.DEV_CORE), "seeds": [7003]})
        for kind, only, seeds, why in (("dev-core", ["star-3-5"], None, "aren't dev-core's"),
                                       ("dev-core", [], None, "no cell"),
                                       ("dev-core", None, [7017], "aren't dev-core's"),
                                       ("dev-full", ["star-3-5"], None, "takes no subset"),
                                       ("validation", ["val-chain-tcp"], None, "takes no subset"),
                                       ("test", None, [7201], "takes no subset"),
                                       ("ceiling", None, [7301], "takes no subset"),
                                       ("nonesuch", None, None, "a kind is one of")):
            with self.assertRaisesRegex(Refused, why, msg=(kind, only, seeds)):
                spec.plan(kind, only, seeds)


def star(**env):
    """A hand-built calibration_star cell, honest, its settings `env` over
    a full mesh of 3 viewers at 20 Mbit/s and a 10 Mbit/s seed for 60 s."""
    return {"name": "hand-built", "test": "calibration_star",
            "env": spec.knobs({"CAL_MESH": "full", "CAL_SECS": "60", "CAL_SEED_UP_MBIT": "10", "CAL_VIEWERS": "3",
                               "HOSTILE": "off", **env})}


# A WAN_RATE stream's demand on the wire over TCP, Mbit/s.
WIRE = feasibility.WAN_RATE * feasibility.WIRE_PER_USEFUL["tcp"]


class FeasibilityTest(unittest.TestCase):
    def assertMargin(self, cell, value, binding, span=None):
        m = feasibility.margin(cell)
        self.assertAlmostEqual(m.value, value, places=9)
        self.assertEqual(m.binding, binding)
        if span is not None:
            self.assertEqual(m.span, span)
        self.assertEqual(m.infeasible, value < 1)

    def test_seed_copy(self):
        # A full mesh's seed sends one copy: its uplink over the stream on
        # the wire, under 1 infeasible.
        self.assertMargin(star(), 10 / WIRE, "seed copy", (0.0, math.inf))
        self.assertMargin(star(CAL_SEED_UP_MBIT="2"), 2 / WIRE, "seed copy")
        # A browser's stream takes WebRTC's wire.
        self.assertMargin(star(RTC="chromium"), 10 / (feasibility.WAN_RATE * feasibility.WIRE_PER_USEFUL["webrtc"]),
                          "seed copy")
        # A star's seed sends each viewer its copy.
        star3 = star()
        del star3["env"]["STRIMS_SIM_CAL_MESH"]
        self.assertMargin(star3, 10 / (3 * WIRE), "seed copy")

    def test_swarm(self):
        # Thin viewers: the seed and every viewer's uplink over every
        # viewer's stream.
        self.assertMargin(star(CAL_VIEWERS="15", CAL_VIEWER_UP_MBIT="1"), (10 + 15) / (15 * WIRE), "swarm")
        self.assertMargin(star(CAL_VIEWERS="15", CAL_VIEWER_UP_MBIT="3"), (10 + 45) / (15 * WIRE), "swarm")

    def test_mix_owes_hostile_viewers_nothing(self):
        # The mix's free riders and liars serve nothing and are owed
        # nothing: each viewer counts at the draw's honest share, here
        # 1 - E[round(15 U[0.1, 0.2])] / 15 = 1 - 7 / 45.
        honest = 1 - (2 * 1 + 3 * 0.5) / 1.5 / 15
        self.assertMargin(star(CAL_VIEWERS="15", CAL_VIEWER_UP_MBIT="3", HOSTILE="mix"),
                          (10 + 45 * honest) / (15 * honest * WIRE), "swarm")
        # A grabber serves; it is owed nothing.
        self.assertMargin(star(CAL_VIEWERS="10", CAL_VIEWER_UP_MBIT="1", HOSTILE="grabber:0.2"),
                          (10 + 10) / (8 * WIRE), "swarm")

    def test_halving_within_and_beyond_the_buffer(self):
        # A halving the buffer absorbs leaves the steady margin; one it
        # can't counts over its span: k (its stream less the buffer's)
        # within its supply.
        self.assertMargin(star(CAL_SEED_UP_MBIT="4", CAL_SEED_UP_SCALE="20:0.5 23:1"), 4 / WIRE, "seed copy",
                          (23.0, math.inf))
        self.assertMargin(star(CAL_SEED_UP_MBIT="4", CAL_SEED_UP_SCALE="20:0.5 80:1", CAL_SECS="120"),
                          2 * 60 / (WIRE * (60 - feasibility.BUFFER_S)), "seed copy", (20.0, 80.0))
        # From then on: the stream's end state is sustained.
        self.assertMargin(star(CAL_SEED_UP_MBIT="4", CAL_SEED_UP_SCALE="20:0.5"), 2 / WIRE, "seed copy",
                          (20.0, math.inf))
        # An outage the buffer absorbs passes, a longer one doesn't.
        self.assertMargin(star(UP_SCALE="seed@20:0 24:1"), 10 / WIRE, "seed copy")
        self.assertMargin(star(UP_SCALE="seed@20:0 26:1"), 0.0, "seed copy", (20.0, 26.0))
        # A viewer whose uplink is out receives nothing.
        self.assertMargin(star(UP_SCALE="hosts:2@20:0 26:1"), 0.0, "uplink of host 2", (20.0, 26.0))
        self.assertMargin(star(UP_SCALE="hosts:2@20:0 24:1"), 10 / WIRE, "seed copy")

    def test_competing_upload(self):
        # A competing upload takes an even share of its host's uplink while
        # it runs: here half the seed's for 30 s.
        self.assertMargin(star(CAL_SEED_UP_MBIT="6", COMPETE="seed@20:30"),
                          3 * 30 / (WIRE * (30 - feasibility.BUFFER_S)), "seed copy", (20.0, 50.0))
        # With two at once the node keeps a third; one the buffer's span
        # outlasts takes nothing.
        self.assertMargin(star(CAL_SEED_UP_MBIT="6", COMPETE="seed@20:30 30:10"),
                          (3 * 20 + 2 * 10) / (WIRE * (30 - feasibility.BUFFER_S)), "seed copy", (20.0, 50.0))
        self.assertMargin(star(CAL_SEED_UP_MBIT="6", COMPETE="seed@20:2"), 6 / WIRE, "seed copy")

    def test_rates_of(self):
        # Each chunk counts the run's stream bytes per chunk, over the
        # stream's seconds: those to the last with a chunk, here 4 s sending
        # 120 kbit/s in 60 chunks.
        rates = feasibility.rates_of([10, 30, None, 20, 0, 0], 120)
        self.assertEqual(len(rates), 4)
        for got, want in zip(rates, (0.08, 0.24, 0.0, 0.16)):
            self.assertAlmostEqual(got, want, places=12)
        self.assertEqual(feasibility.rates_of([0, 0], 100), [])
        self.assertEqual(feasibility.rates_of([5, 5], None), [])

    def test_vbr_pairs(self):
        # A pair's margin takes its run's stream each second: a scene well
        # above the mean for longer than the buffer can sink a cell whose
        # margin at the nominal rate is 1.4; a short one the buffer absorbs.
        # The seed's copy binds (a full mesh's viewers at 20 Mbit/s).
        cell = star(CAL_SEED_UP_MBIT=repr(1.4 * WIRE))
        self.assertMargin(cell, 1.4, "seed copy")
        kbit = feasibility.WAN_RATE * 1000
        # 40 s at 10 chunks a second, then 20 s at 30: the mean is the
        # nominal rate, the scene 1.8 times it to the stream's end, the
        # nominal after.
        long = feasibility.margin(cell, feasibility.rates_of([10] * 40 + [30] * 20 + [0] * 10, kbit))
        self.assertEqual(long.binding, "seed copy")
        self.assertEqual(long.span, (40.0, 60.0 + feasibility.BUFFER_S))
        self.assertAlmostEqual(long.value, 1.4 * (20 + feasibility.BUFFER_S) / (1.8 * 20), places=9)
        self.assertTrue(long.infeasible)
        # 2 s at 30 between 10s: under the buffer's span, it passes.
        short = feasibility.margin(cell, feasibility.rates_of([10] * 29 + [30] * 2 + [10] * 29, kbit))
        self.assertFalse(short.infeasible)
        self.assertGreater(short.value, 1.0)
        # A steady stream at the nominal rate gives the cell's margin.
        steady = feasibility.margin(cell, feasibility.rates_of([25] * 60, kbit))
        self.assertAlmostEqual(steady.value, 1.4, places=9)
        # One that sends 1.05 times its media (its records and chunk
        # headers) counts so, through its end and after it.
        sent = feasibility.margin(cell, feasibility.rates_of([25] * 60, 1.05 * kbit), 1.05)
        self.assertAlmostEqual(sent.value, 1.4 / 1.05, places=9)
        self.assertEqual(sent.span[1], math.inf)
        # A scripted cell stays scripted at any seed.
        dev = spec.by_name(spec.DEV)
        self.assertTrue(feasibility.margin(dev["seed-restart"], [1.0] * 60).scripted)

    def test_fixed_topology(self):
        # Chains: the seed sends each its copy, each link the next one.
        chains = "link 0 1\nlink 1 2\nlink 2 3\nlink 0 4\nlink 4 5\nlink 5 6\nlink 0 7\n"
        cell = star(CAL_VIEWERS="7", CAL_SEED_UP_MBIT="16", CAL_VIEWER_UP_MBIT="2", CAL_TOPOLOGY=chains)
        del cell["env"]["STRIMS_SIM_CAL_MESH"]
        self.assertMargin(cell, 2 / WIRE, "relay copy of host 1")
        cell["env"]["STRIMS_SIM_CAL_VIEWER_UP_MBIT"] = "16"
        self.assertMargin(cell, 16 / (3 * WIRE), "seed copy")
        # A host that serves nothing cuts the chain behind it off: a fixed
        # setting's free rider at host 4 in every run, margin 0.
        cell["env"]["STRIMS_SIM_HOSTILE"] = "free-rider:0.15"
        self.assertMargin(cell, 0.0, "hosts that serve nothing cut honest viewers off")
        # The mix's one hostile viewer of 7 does it in 4 of 7 draws: which
        # seeds is each seed's draw, which the bound can't tell, so it
        # refuses the cell.
        cell["env"]["STRIMS_SIM_HOSTILE"] = "mix"
        with self.assertRaisesRegex(ValueError, "in 57% of them"):
            feasibility.margin(cell)
        # A full mesh leaves no viewer behind another.
        self.assertMargin(star(CAL_VIEWERS="7", HOSTILE="mix"), 10 / WIRE, "seed copy")

    def test_cut_in_every_draw(self):
        # The seed reaches n viewers through one, the only one the mix can
        # draw (the others kept honest), and from 5 viewers on every draw
        # takes it: margin 0 at every such n (33 among them), though the
        # draws' chances can sum a last bit short of 1 (at 13 viewers, say).
        self.assertLess(feasibility.mix_counts(13, 1)[1], 1.0)
        for n in range(5, 41):
            hosts = [feasibility.Host(10.0)] + [feasibility.Host(20.0, keep_honest=v > 1) for v in range(1, n + 1)]
            links = {0: [1], 1: [0, *range(2, n + 1)], **{v: [1] for v in range(2, n + 1)}}
            m = feasibility.Model(hosts, [feasibility.Swarm(0, list(range(1, n + 1)), feasibility.WAN_RATE)], "tcp",
                                  "mix", links=links)
            with mock.patch.object(feasibility, "model", return_value=m):
                got = feasibility.margin(star(CAL_VIEWERS=str(n)))
            self.assertEqual((got.value, got.binding), (0.0, "hosts that serve nothing cut honest viewers off"), n)

    def test_chains_honest(self):
        # The corpus's chains run honest: their margins are their uplinks'.
        for c in spec.VALIDATION + spec.TEST:
            if "STRIMS_SIM_CAL_TOPOLOGY" in c["env"]:
                m = feasibility.margin(c)
                self.assertEqual(m.binding, "seed copy", c["name"])
                self.assertFalse(m.infeasible, c["name"])

    def test_scenarios(self):
        # The seed starved at half the stream for 80 s.
        dev = spec.by_name(spec.DEV)
        m = feasibility.margin(dev["seed-starved"])
        self.assertAlmostEqual(m.value, 0.5 * 80 / ((80 - feasibility.BUFFER_S) * feasibility.WIRE_PER_USEFUL["tcp"]))
        # A viewer that can't keep up and a seed's crash are scripted: out
        # for their reasons, with no margin.
        for name, reason in (("wan-slow-viewer", "a viewer built not to keep up"),
                             ("wan-slow-viewer-browsers", "a viewer built not to keep up"),
                             ("seed-restart", "the seed crashes")):
            m = feasibility.margin(dev[name])
            self.assertEqual((m.value, m.span, m.scripted, m.infeasible), (None, None, True, True), name)
            self.assertIn(reason, m.binding)
        # INFEASIBLE is every split's cells under the threshold, and the
        # scripted ones.
        cells = spec.DEV + spec.VALIDATION + spec.TEST
        self.assertEqual(spec.INFEASIBLE, tuple(c["name"] for c in cells if c["test"] in feasibility.SCRIPTED
                                                or feasibility.margin(c).value < 1))
        self.assertLessEqual({"wan-slow-viewer", "seed-starved", "seed-restart", "val-outage-seed-tcp",
                              "test-outage-viewers-tcp"}, set(spec.INFEASIBLE))

    def test_overhead_least(self):
        # A lower bound: the least wire per stream byte of the base rows,
        # under their median (1.15625 tcp, 1.3203125 WebRTC).
        self.assertLess(feasibility.WIRE_PER_USEFUL["tcp"], 1.15625)
        self.assertLess(feasibility.WIRE_PER_USEFUL["webrtc"], 1.3203125)
        self.assertGreater(min(feasibility.WIRE_PER_USEFUL.values()), 1.0)

    def test_report(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            bench.main(["margins"])
        text = out.getvalue()
        lines = text.splitlines()
        # DEV's cells each with its margin or its scripted reason.
        for c in spec.DEV:
            line = next(x for x in lines if x.split()[:1] == [c["name"]])
            self.assertEqual(line.endswith("infeasible"), c["name"] in spec.INFEASIBLE, line)
            self.assertEqual("scripted: " in line, c["test"] in feasibility.SCRIPTED, line)
        # VALIDATION's and TEST's by count: no name, span or constraint.
        for name, cells in (("VALIDATION", spec.VALIDATION), ("TEST", spec.TEST)):
            out = sum(1 for c in cells if c["name"] in spec.INFEASIBLE)
            self.assertIn(f"{name}: {len(cells)} cells, {out} infeasible", lines)
            for c in cells:
                self.assertNotIn(c["name"], text)
        self.assertEqual(len([x for x in lines if x.startswith("  ")]), len(spec.DEV))


def base_ms(seed):
    """A base's lag p99 at `seed`, ms: it varies by seed, so only pairing
    each seed's arm with its base gives the arm's ratio."""
    return 1000.0 * 2 ** (seed % 5)


# The tables objective.gather reads of a DuckDB file (scoring.SCORE_DB),
# arm_score's among them: a test fills some, the others stay empty.
SCORE_TABLES = """
CREATE SCHEMA raw;
CREATE TABLE raw.runs (k VARCHAR, src VARCHAR, cell VARCHAR, arm VARCHAR, seed BIGINT, trace VARCHAR, wall_s DOUBLE,
    rss_mb DOUBLE, "at" VARCHAR);
CREATE TABLE jobs (k VARCHAR, src VARCHAR, sim VARCHAR, trace VARCHAR, reads_hash VARCHAR);
CREATE TABLE rows (k VARCHAR, src VARCHAR, lag_p99_ms DOUBLE, sent_kbit DOUBLE, stream_per_media DOUBLE);
CREATE TABLE verdicts (k VARCHAR, src VARCHAR, collapsed BOOLEAN);
CREATE TABLE seconds (k VARCHAR, src VARCHAR, sec BIGINT, written BIGINT);
CREATE TABLE viewer_seconds (k VARCHAR, src VARCHAR, viewer BIGINT, sec BIGINT, lag_ms DOUBLE, frames BIGINT);
CREATE TABLE episodes (k VARCHAR, src VARCHAR, kind VARCHAR, len BIGINT);
CREATE TABLE experiment_jobs (exp_id VARCHAR, cell VARCHAR, arm_label VARCHAR, seed BIGINT, k VARCHAR, src VARCHAR,
    flush VARCHAR, matrix VARCHAR);
CREATE TABLE experiment_cells (exp_id VARCHAR, cell VARCHAR, why VARCHAR, matrix VARCHAR);
"""


def data(cells, ratios, collapses=None, breaks=(), effects=None, wire=1.0, seeds=None):
    """Made-up Data: cell i's pairs at `seeds` (1.. by default) of base
    base_ms(seed) and arm base_ms(seed) * ratios[i][j] at its j-th seed."""
    seeds = seeds or range(1, max(map(len, ratios)) + 1)
    lag = {c: [(s, base_ms(s), base_ms(s) * r) for s, r in zip(seeds, rs)] for c, rs in zip(cells, ratios)}
    collapses = collapses or {c: (0, 0, len(rs), 1.0) for c, rs in zip(cells, ratios)}
    return objective.Data(list(cells), lag, collapses, list(breaks), effects or {}, wire, None, list(seeds))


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

    def test_bootstrap_percentiles(self):
        # One cell of ln ratios 0, 0 and ln 2: a resampling's mean is k ln 2 / 3
        # for k ~ Binomial(3, 1/3), whose CDF is 0.296, 0.741, 0.963, 1. The
        # 2.5 % percentile is k = 0, the 97.5 % one k = 3 (the 95 % one
        # would be k = 2).
        point, lo, hi = objective.bootstrap([[0.0, 0.0, math.log(2)]])
        self.assertAlmostEqual(point, 2 ** (1 / 3), places=12)
        self.assertAlmostEqual(lo, 1.0, places=12)
        self.assertAlmostEqual(hi, 2.0, places=12)

    def test_paired(self):
        # The base's lag varies by seed and the arm's is 0.9 of it at each
        # seed: paired, every ratio is 0.9 and so is the interval.
        d = data(["a", "b"], [[0.9] * 10] * 2)
        self.assertNotEqual(len({a for _, a, _ in d.lag["a"]}), 1)
        j = objective.judge(d, "dev", guardrails={})
        for k in ("ratio", "lo", "hi"):
            self.assertAlmostEqual(j.primary[k], 0.9, places=12)
        self.assertTrue(j.primary["passed"])

    def test_bounds(self):
        # An upper bound at PRIMARY_BOUND fails the primary: it must be under.
        j = objective.judge(data(["a", "b"], [[1.0] * 8] * 2), "dev", guardrails={})
        self.assertEqual(j.primary["hi"], objective.PRIMARY_BOUND)
        self.assertFalse(j.primary["passed"])
        # A wire ratio at WIRE_BOUND passes, past it or unknown fails.
        for wire, ok in ((objective.WIRE_BOUND, True), (objective.WIRE_BOUND + 1e-9, False), (None, False)):
            j = objective.judge(data(["a"], [[0.9] * 8], wire=wire), "dev", guardrails={})
            self.assertEqual(dict(j.items)["wire/useful"], ok, wire)

    def test_infeasible_keeps_guards(self):
        # An infeasible cell leaves the primary, never the guards.
        brk = [{"cell": "c", "kind": "worse", "metric": "delivery", "x": -0.02},
               {"cell": "c", "kind": "collapsed", "metric": "collapsed", "x": 0.001}]
        effects = {("c", "delivery"): {"kind": "diff", "n": 8, "effect": -0.02, "lo": -0.03, "hi": -0.01}}
        collapses = {"a": (0, 0, 8, 1.0), "c": (0, 8, 8, 0.001)}
        j = objective.judge(data(["a", "c"], [[0.9] * 8, [3.0] * 8], collapses, brk, effects), "dev",
                            infeasible=["c"], guardrails=lab.GUARDRAILS)
        self.assertTrue(j.primary["passed"])
        self.assertEqual(j.primary["cells"], 1)
        self.assertEqual([b["counted"] for b in j.breaks], [True, True])
        self.assertEqual([n for n, ok in j.items if not ok], ["collapsed", "delivery"])

    def test_infeasible_pairs_leave_the_primary(self):
        # Cell c's seeds 3 and 4 hold a scene its uplinks can't carry: the
        # arm's lag there is 3 times the base's and it collapses where the
        # base doesn't. Kept, they fail the primary; dropped, in both arms,
        # the primary pairs each other seed's arm with its base.
        d = data(["a", "c"], [[0.9] * 8, [0.9, 0.9, 3.0, 3.0, 0.9, 0.9, 0.9, 0.9]],
                 {"a": (0, 0, 8, 1.0), "c": (0, 2, 8, 0.47)})
        d.fell = {"a": {s: (False, False) for s in range(1, 9)},
                  "c": {s: (False, s in (3, 4)) for s in range(1, 9)}}
        kept = objective.judge(d, "dev", guardrails={})
        self.assertFalse(kept.primary["passed"])
        self.assertEqual((kept.primary["dropped"], kept.primary["collapsed"]), (0, 2))
        # Seed 9's pair, which the use didn't run, drops nothing.
        d.margins = {"c": {3: 0.7, 4: 0.99, 5: 1.0, 6: 2.5, 9: 0.5}}
        j = objective.judge(d, "dev", guardrails={})
        for k in ("ratio", "lo", "hi"):
            self.assertAlmostEqual(j.primary[k], 0.9, places=12)
        self.assertEqual((j.primary["dropped"], j.primary["missing"], j.primary["cells"]), (2, 0, 2))
        self.assertEqual((j.primary["collapsed"], j.primary["base_collapsed"], j.primary["collapse_p"]), (0, 0, 1.0))
        self.assertTrue(j.primary["passed"])
        self.assertIn("2 pairs out", view.full("arm", "base", j))
        # A dropped pair owes nothing: its lag missing isn't a pair missing.
        d.lag["c"] = [p for p in d.lag["c"] if p[0] != 3]
        self.assertEqual(objective.judge(d, "dev", guardrails={}).primary["missing"], 0)
        # The guards still count the pairs.
        brk = [{"cell": "c", "kind": "collapsed", "metric": "collapsed", "x": 0.47}]
        d.breaks = brk
        self.assertEqual([b["counted"] for b in objective.judge(d, "dev", guardrails={}).breaks], [True])

    def test_pair_margins(self):
        # Each pair of a cell's base runs by its own stream, the cells
        # infeasible whole left out; a run that wrote nothing (its
        # stream_per_media 0) at the nominal rate.
        cell = {**star(CAL_SEED_UP_MBIT=repr(1.4 * WIRE)), "name": "v"}
        kbit = feasibility.WAN_RATE * 1000
        output = {"v": {7: ([10] * 40 + [30] * 20, kbit, 1.0), 8: ([25] * 60, kbit, 1.0),
                        9: ([25] * 60, 1.05 * kbit, 1.05), 10: ([0] * 60, 0.0, 0.0)},
                  "gone": {7: ([1], kbit, 1.0)}}
        got = objective.pair_margins([cell, {**cell, "name": "gone"}], output, infeasible=["gone"])
        self.assertEqual(set(got), {"v"})
        self.assertLess(got["v"][7], 1)
        for s, want in ((8, 1.4), (9, 1.4 / 1.05), (10, 1.4)):
            self.assertAlmostEqual(got["v"][s], want, places=9, msg=s)
        d = data(["v"], [[0.9] * 2], seeds=[7, 8])
        d.fell, d.margins = {"v": {7: (False, False), 8: (False, False)}}, got
        self.assertEqual(objective.judge(d, "dev", guardrails={}).primary["dropped"], 1)

    def test_gather_reads_the_base(self):
        # The margins are the base's runs', whatever the arm's sent: over a
        # DuckDB file of made-up runs, the base's steady stream at seed 7 and
        # the arm's long high scene there (arm_score's tables, empty but
        # for these runs' rows, verdicts and seconds).
        cell = {**star(CAL_SEED_UP_MBIT=repr(1.4 * WIRE), CORPUS="star",
                       CORPUS_KBIT=f"{feasibility.WAN_RATE * 1000!r}c"),
                "name": "v", "why": "", "test": feasibility.CORPUS_TEST}
        self.assertAlmostEqual(feasibility.margin(cell).value, 1.4, places=9)
        kbit = feasibility.WAN_RATE * 1000
        runs = {"a7": ([25] * 60, kbit, 1.0), "b7": ([10] * 40 + [30] * 20, 1.05 * kbit, 1.05)}
        sql = [SCORE_TABLES]
        for k, (written, sent, per) in runs.items():
            seconds = ", ".join(f"('{k}', 'src', {i}, {w})" for i, w in enumerate(written))
            sql.append(f"INSERT INTO raw.runs (k, src, cell, seed) VALUES ('{k}', 'src', 'v', 7);\n"
                       f"INSERT INTO jobs (k, src, sim) VALUES ('{k}', 'src', 'strims-sim');\n"
                       f"INSERT INTO rows VALUES ('{k}', 'src', 1000, {sent!r}, {per!r});\n"
                       f"INSERT INTO verdicts VALUES ('{k}', 'src', false);\n"
                       f"INSERT INTO seconds VALUES {seconds};\n")
        from simlab import scoring, store_host
        real, asked = scoring.query, []

        def query(sql, *args, **kw):
            asked.append(sql)
            return real(sql, *args, **kw)
        with tempfile.TemporaryDirectory() as tmp:
            db = Path(tmp) / "score.duckdb"
            store_host.duck("".join(sql), db=db, out=None)
            with mock.patch.object(scoring, "SCORE_DB", db), mock.patch.object(scoring, "query", query):
                sides = ({("v", 7): ("a7", "src")}, {("v", 7): ("b7", "src")})
                j, d = objective.score([cell], *sides, "dev")
                objective.gather([cell], *sides, collapse_rule=scoring.OUTCOME)
        self.assertEqual(d.output, {"v": {7: runs["a7"]}})
        self.assertAlmostEqual(d.margins["v"][7], 1.4, places=9)
        self.assertEqual((j.primary["dropped"], j.primary["missing"], j.primary["cells"]), (0, 0, 1))
        # Its statement sets the rule arm_score counted by (the verdict's
        # of these jobs, or the one its caller names), and each of its
        # calls that reads a rule takes that one.
        gathered = [s for s in asked if "pairs_of(" in s and "effects_of(" in s]
        self.assertEqual([[r for r in (scoring.VERDICT, scoring.OUTCOME) if scoring.rule_sql(r) in s]
                          for s in gathered], [[scoring.VERDICT], [scoring.OUTCOME]])
        for s in gathered:
            calls = re.findall(r"\b(collapsed_of|pairs_of|effects_of)\((.*)", s)
            self.assertEqual([name for name, _ in calls], ["collapsed_of", "pairs_of", "effects_of"])
            for name, rest in calls:
                self.assertIn(f", {scoring.RULE})", rest, name)

    def test_missing_pairs_fail(self):
        # A seed of the use without a pair, or a cell without its
        # collapses, fails the primary: nothing leaves it unseen.
        d = data(["a", "b"], [[0.9] * 8] * 2)
        self.assertEqual(objective.judge(d, "dev", guardrails={}).primary["missing"], 0)
        d.lag["b"] = d.lag["b"][:-1]
        j = objective.judge(d, "dev", guardrails={})
        self.assertEqual((j.primary["missing"], j.primary["passed"]), (1, False))
        d = data(["a", "b"], [[0.9] * 8] * 2)
        d.lag["b"][3] = (4, None, 900.0)
        self.assertEqual(objective.judge(d, "dev", guardrails={}).primary["missing"], 1)
        d = data(["a", "b"], [[0.9] * 8] * 2)
        del d.collapses["b"]
        self.assertEqual(objective.judge(d, "dev", guardrails={}).primary["missing"], 8)
        # The use's seeds rule: a cell that ran none of them owes them all.
        d = data(["a", "b"], [[0.9] * 8] * 2, seeds=range(1, 9))
        d.seeds = list(range(1, 11))
        j = objective.judge(d, "dev", guardrails={})
        self.assertEqual((j.primary["missing"], j.primary["passed"]), (4, False))
        self.assertIn("4 pairs missing", view.primary_line(j.primary))

    def test_a_pair_without_a_verdict_is_missing(self):
        # A run the index judged nothing of (Data.fell's None) is a pair
        # missing, never a run that didn't collapse: it fails the primary
        # and leaves the collapses' strata, counted once with its lag.
        d = data(["a", "b"], [[0.9] * 8] * 2)
        d.fell = {c: {s: (False, False) for s in range(1, 9)} for c in ("a", "b")}
        self.assertEqual(objective.judge(d, "dev", guardrails={}).primary["missing"], 0)
        d.fell["b"][3] = (False, None)
        j = objective.judge(d, "dev", guardrails={})
        self.assertEqual((j.primary["missing"], j.primary["passed"]), (1, False))
        d.lag["b"][2] = (3, None, 900.0)
        self.assertEqual(objective.judge(d, "dev", guardrails={}).primary["missing"], 1)
        d.fell["b"][4] = (None, True)
        d.margins = {"b": {5: 0.5}}
        self.assertEqual(objective.strata(d, "b", {5}), (0, 0, 5))
        self.assertEqual(objective.judge(d, "dev", guardrails={}).primary["missing"], 2)
        # Their unjudged break (arm_cells_of's) fails the collapsed item as
        # a collapsed break does, counted in every split whatever its test,
        # and a held view counts it among the kinds.
        d.breaks = [{"cell": "b", "kind": "unjudged", "metric": "collapsed", "x": 2.0}]
        for split in ("dev", "validation", "test"):
            with self.subTest(split=split):
                j = objective.judge(d, split, guardrails={})
                self.assertEqual([b["counted"] for b in j.breaks], [True])
                self.assertEqual([n for n, ok in j.items if not ok], ["primary", "collapsed"])
        self.assertIn("breaks by kind (surviving Holm, of those found): collapsed 0 (0), worse 0 (0), guard 0 (0), "
                      "below_one 0 (0), unjudged 1 (1), wire/useful 0", view.held("arm", "base", j))
        d.breaks = []
        self.assertNotIn("unjudged", view.held("arm", "base", objective.judge(d, "test", guardrails={})))

    def test_gather_reads_a_missing_verdict(self):
        # Over a DuckDB file of made-up runs, the arm's run at seed 2 has no
        # verdict: the collapse test counts the seed that has both, and the
        # pair is missing from the primary.
        cell = {"name": "v", "why": ""}
        sql = [SCORE_TABLES]
        for k in ("a1", "a2", "b1", "b2"):
            sql.append(f"INSERT INTO raw.runs (k, src, cell, seed) VALUES ('{k}', 'src', 'v', {k[1]});\n"
                       f"INSERT INTO jobs (k, src, sim) VALUES ('{k}', 'src', 'strims-sim');\n"
                       f"INSERT INTO rows VALUES ('{k}', 'src', {1000 if k[0] == 'a' else 900}, NULL, NULL);\n"
                       + (f"INSERT INTO verdicts VALUES ('{k}', 'src', false);\n" if k != "b2" else ""))
        from simlab import scoring, store_host
        with tempfile.TemporaryDirectory() as tmp:
            db = Path(tmp) / "score.duckdb"
            store_host.duck("".join(sql), db=db, out=None)
            with mock.patch.object(scoring, "SCORE_DB", db):
                side = lambda arm: {("v", s): (f"{arm}{s}", "src") for s in (1, 2)}
                j, d = objective.score([cell], side("a"), side("b"), "dev")
        self.assertEqual(d.fell, {"v": {1: (False, False), 2: (False, None)}})
        self.assertEqual(d.collapses["v"][:3], (0, 0, 1))
        self.assertEqual(len(d.lag["v"]), 2)
        self.assertEqual((j.primary["missing"], j.primary["passed"]), (1, False))
        # The arm score breaks the arm for it, and the collapsed item fails.
        self.assertEqual([(b["kind"], b["x"], b["n"], b["counted"]) for b in j.breaks], [("unjudged", 1.0, 1, True)])
        self.assertFalse(dict(j.items)["collapsed"])

    def test_novel_primary(self):
        d = data(["a", "b", "c"], [[0.8] * 8, [1.2] * 8, [0.9] * 8])
        j = objective.judge(d, "validation", guardrails={}, novel=["a", "c"])
        self.assertAlmostEqual(j.novel["ratio"], math.sqrt(0.8 * 0.9), places=12)
        self.assertEqual(j.novel["cells"], 2)
        self.assertTrue(j.novel["passed"])
        self.assertAlmostEqual(j.primary["ratio"], (0.8 * 1.2 * 0.9) ** (1 / 3), places=12)
        # It gates nothing, and an infeasible novel cell leaves it too.
        j = objective.judge(d, "validation", guardrails={}, novel=["b"])
        self.assertFalse(j.novel["passed"])
        self.assertTrue(j.passed)
        j = objective.judge(d, "validation", ["a"], guardrails={}, novel=["a", "b"])
        self.assertAlmostEqual(j.novel["ratio"], 1.2, places=12)
        self.assertEqual(j.novel["cells"], 1)
        self.assertIsNone(objective.judge(d, "dev", guardrails={}).novel)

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
            j = objective.judge(d, split, novel=[PLANTED[0], PLANTED[2]])
            text = view.render(kind, "base", [("cand", j, None, None)], scoring.VERDICT)
            for name in PLANTED + ["zqx", "planted"]:
                self.assertNotIn(name, text)
            for number in self.numbers():
                self.assertNotIn(number, text, number)
            self.assertIn("primary", text)
            self.assertIn("FAIL", text)
            self.assertIn(f"{j.primary['ratio']:.3f}", text)
            self.assertIn(f"primary over the novel cells alone (gates nothing): lag p99 x{j.novel['ratio']:.3f}", text)
        # The DEV view tells them all: the planting shows.
        text = view.render("dev-core", "base", [("cand", objective.judge(d, "dev"), None, None)], scoring.VERDICT)
        for name in PLANTED:
            self.assertIn(name, text)
        self.assertIn("0.0123", text)
        self.assertNotIn("novel", text)

    def test_says_the_collapse_rule(self):
        # A view's first line says the rule the use's collapses were
        # counted by, a held view's too: its caller's, render names none.
        for kind, split in (("dev-core", "dev"), ("validation", "validation")):
            j = objective.judge(planted(), split)
            for rule, words in ((scoring.VERDICT, "collapses by the verdict"),
                                (scoring.OUTCOME, "collapses by delivery and lag alone, the arms running different "
                                                  "swarm controllers")):
                text = view.render(kind, "base", [("cand", j, None, None)], rule)
                self.assertEqual(text.splitlines()[:2], [f"{kind} use, {split} split; {words}", ""])
            with self.assertRaises(TypeError):
                view.render(kind, "base", [("cand", j, None, None)])


class ArmTest(unittest.TestCase):
    """bench.py's --arm NAME=REF[:KEY=VALUE,...]: a value keeps its commas
    (STRIMS_SIM_EXP is itself a comma list), a KEY is an upper-case
    identifier before `=`."""

    def test_value_keeps_its_commas(self):
        self.assertEqual(bench.parse_arm("probe=86d73db68:STRIMS_SIM_EXP=carried-meter,relay-probe"),
                         ("probe", "86d73db68", {"STRIMS_SIM_EXP": "carried-meter,relay-probe"}))

    def test_two_keys(self):
        want = {"STRIMS_SIM_EXP": "carried-meter,relay-probe", "STRIMS_SIM_STREAMS": "2"}
        for text in ("cand=main:STRIMS_SIM_EXP=carried-meter,relay-probe,STRIMS_SIM_STREAMS=2",
                     "cand=main:STRIMS_SIM_STREAMS=2,STRIMS_SIM_EXP=carried-meter,relay-probe"):
            self.assertEqual(bench.parse_arm(text), ("cand", "main", want), text)
        # A piece that isn't an upper-case KEY= continues the value, `=` or not.
        self.assertEqual(bench.parse_arm("cand=main:STRIMS_SIM_X=a=1,b=2,STRIMS_SIM_Y=3"),
                         ("cand", "main", {"STRIMS_SIM_X": "a=1,b=2", "STRIMS_SIM_Y": "3"}))

    def test_bare(self):
        for text in ("base=main", "base=main:"):
            self.assertEqual(bench.parse_arm(text), ("base", "main", {}), text)
        self.assertEqual(bench.parse_arm("cand=main:STRIMS_SIM_EXP="), ("cand", "main", {"STRIMS_SIM_EXP": ""}))

    def test_refused(self):
        for text, why in (("=main", "an arm is NAME=REF"), ("cand=", "an arm is NAME=REF"),
                          ("cand=main:carried-meter", "KEY=VALUE"), ("cand=main:lower=x", "KEY=VALUE"),
                          ("cand=main:,STRIMS_SIM_EXP=x", "KEY=VALUE"),
                          ("cand=main:STRIMS_SIM_EXP=a,STRIMS_SIM_EXP=b", "STRIMS_SIM_EXP twice")):
            with self.assertRaisesRegex(Refused, why, msg=text):
                bench.parse_arm(text)


class ExpTest(unittest.TestCase):
    """An arm's STRIMS_SIM_EXP, checked before anything is charged against
    what strims-sim at the arm's commit takes, read from its source there:
    spec.rs's EXP_FLAGS, and the flags sweep.rs's exp_knob refuses
    together."""

    def setUp(self):
        self.head = lab.git("rev-parse", "HEAD")
        self.base = {"name": "base", "ref": "HEAD", "sha": self.head, "env": {}}

    def arm(self, value, sha=None):
        return {"name": "cand", "ref": "HEAD", "sha": sha or self.head, "env": {"STRIMS_SIM_EXP": value}}

    def test_rules_read_at_the_commit(self):
        flags, together = ledger.exp_rules(self.head)
        spec_rs = (objective.ROOT / "crates" / "strims-sim" / "src" / "spec.rs").read_text()
        listed = spec_rs[spec_rs.index("pub const EXP_FLAGS"):]
        listed = listed[:listed.index("];")]
        self.assertEqual(set(flags), set(re.findall(r'"([^"]+)"', listed)))
        self.assertIn("carried-meter", flags)
        self.assertIn(("uplink-meter", "carried-meter"), together)
        # Each commit's own: a repo whose sim knows other flags at another
        # commit.
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            src = repo / "crates" / "strims-sim" / "src"
            src.mkdir(parents=True)
            shas = []
            for names in (["a-flag"], ["a-flag", "relay-probe"]):
                (src / "spec.rs").write_text("pub const EXP_FLAGS: &[&str] = &[\n"
                                             + "".join(f'    "{n}",\n' for n in names) + "];\n")
                (src / "sweep.rs").write_text('fn exp_knob() -> Vec<&\'static str> {\n'
                                              '    if flags.contains(&"a-flag") && flags.contains(&"relay-probe") {\n'
                                              '        panic!("no");\n    }\n    flags\n}\n')
                git(repo, "init", "-q")
                git(repo, "add", "-A")
                git(repo, "commit", "-q", "-m", "flags")
                shas.append(git(repo, "rev-parse", "HEAD"))
            self.assertEqual(ledger.exp_rules(shas[0], repo), (("a-flag",), (("a-flag", "relay-probe"),)))
            self.assertEqual(ledger.exp_rules(shas[1], repo)[0], ("a-flag", "relay-probe"))
            # A commit whose sim names no EXP_FLAGS, or none at all.
            (src / "spec.rs").write_text("// none\n")
            git(repo, "commit", "-q", "-am", "none")
            self.assertIsNone(ledger.exp_rules(git(repo, "rev-parse", "HEAD"), repo))
            self.assertIsNone(ledger.exp_rules("0" * 40, repo))

    def test_checked_before_charging(self):
        for value in ("carried-meter", "off", " carried-meter , push-read ", "", "carried-meter,"):
            ledger.check_arms("dev-core", [self.base, self.arm(value)])
        for value, why in (("carried-meter,relay-prob", "cand sets STRIMS_SIM_EXP relay-prob, which strims-sim at "
                                                        f"{self.head[:12]} doesn't know"),
                           ("carried-meter,lower=x", "lower=x, which"),
                           ("uplink-meter,carried-meter", "uplink-meter and carried-meter together, which strims-sim"
                                                          " at")):
            with self.assertRaisesRegex(Refused, why):
                ledger.check_arms("dev-core", [self.base, self.arm(value)])
        # parse_arm folds a piece with no KEY= into STRIMS_SIM_EXP's value:
        # each is checked as a flag.
        for text, bad in (("cand=HEAD:STRIMS_SIM_EXP=carried-meter,typo", "typo"),
                          ("cand=HEAD:STRIMS_SIM_EXP=carried-meter,lower=x,STRIMS_SIM_STREAMS=2", "lower=x")):
            name, ref, env = bench.parse_arm(text)
            with self.assertRaisesRegex(Refused, f"STRIMS_SIM_EXP {bad}, which"):
                ledger.check_arms("dev-core", [self.base, {"name": name, "ref": ref, "sha": self.head, "env": env}])
        # A commit whose flags can't be read is refused for an arm setting
        # it, and nothing else.
        with self.assertRaisesRegex(Refused, "strims-sim at 000000000000 names no EXP_FLAGS"):
            ledger.check_arms("dev-core", [self.base, self.arm("carried-meter", "0" * 40)])
        ledger.check_arms("dev-core", [self.base, {**self.base, "name": "other", "sha": "0" * 40}])


class ControllerTest(unittest.TestCase):
    """A use whose arms run different swarm controllers counts every
    arm's collapses by outcome alone: the verdict's trees trigger reads
    the legacy controller's push hits, which another's runs don't have.
    Unset, blank, off and legacy are the legacy one, as strims-sim reads
    STRIMS_SIM_CONTROLLER.
    Each arm's controller is checked before anything is charged against
    what strims-sim at its commit takes, read from its source there
    (controller_rules: ppspp's registry, and sweep.rs's knob and
    controller_takes): the made-up arms' commits a sim whose registry
    holds `pull` too (RULES), and HEAD's flags."""

    RULES = {"names": ("legacy", "pull"), "legacy": "legacy", "off": True, "loops": True, "prefixes": ("pool-",),
             "unread": ()}

    def setUp(self):
        self.base = {"name": "base", "ref": "HEAD", "sha": "a" * 40, "env": {}}
        # Two commits of other builds: no arm is refused as the other's rows.
        for p in (mock.patch.object(ledger, "build_key", side_effect=lambda sha: sha),
                  mock.patch.object(ledger, "controller_rules", side_effect=lambda *_: self.RULES)):
            p.start()
            self.addCleanup(p.stop)
        flags_at_head(self)

    def arm(self, value, name="cand", **env):
        return {"name": name, "ref": "HEAD", "sha": "b" * 40, "env": {"STRIMS_SIM_CONTROLLER": value, **env}}

    def test_rules_read_at_the_commit(self):
        # HEAD's: its registry's names, legacy and pull first, each quoted
        # there, and nothing unread.
        head = lab.git("rev-parse", "HEAD")
        registry = git(objective.ROOT, "show", f"{head}:{ledger.CONTROLLER_REGISTRY}")
        got = real_controller_rules(head)
        self.assertEqual(got["names"][:2], ("legacy", "pull"))
        self.assertTrue(all(f'"{n}"' in registry for n in got["names"]), got)
        self.assertEqual({k: v for k, v in got.items() if k != "names"},
                         {"legacy": "legacy", "off": True, "loops": True, "prefixes": ("pool-",), "unread": ()})
        # Each commit's own: a repo whose sim reads no knob; one that takes
        # no `off` and has no controller_takes (as e5032e88a's); one whose
        # registry names two more, by a const and by a string past a
        # comment, and whose controller_takes refuses the loops and two
        # prefixes; then, beside that controller_takes, what the bench
        # can't read: a const of another module, a path to one, a static
        # array, and controller_takes renamed.
        registry_rs = ('pub(crate) const LEGACY: &str = "legacy";\nconst PULL: &str = "pull";\n'
                       "const CONTROLLERS: &[(&str, Make)] = &[\n    (LEGACY, || Control::Legacy(Box::default())),\n"
                       "{}];\n")
        takes = ("fn controller_takes(kind: K, exp: &[&str], loops: bool) {\n    if loops {\n        return Err(x);\n"
                 '    }\n    if let Some(f) = exp.iter().find(|f| f.starts_with("pool-") || f.starts_with("seed-")) {\n'
                 "    }\n}\n")
        knob = 'fn controller_knob() {\n    let v = env("STRIMS_SIM_CONTROLLER")?;\n}\n'
        off = 'fn parse_controller(v: &str) {\n    match v.trim() {\n        "off" | "" => Ok(None),\n    }\n}\n'
        pull = "    (pull::NAME, || x()),\n"
        two = ("    (PULL, || Control::Other(Box::new(Pull::new(1, 2)))),\n"
               '    // the probe (a test\'s, "for now")\n    ("probe", || x()),\n')
        commits = [
            ("fn exp_knob() {}\n", registry_rs.format("")),
            ("fn parse_controller(v: &str) -> Result<SwarmControllerKind, String> {\n    v.trim().parse()\n}\n" + knob,
             registry_rs.format("")),
            (off + takes + knob, registry_rs.format(two)),
            (off + takes + knob, "use super::pull::NAME as PROBE;\n" + registry_rs.format("    (PROBE, || x()),\n")),
            (off + takes + knob, registry_rs.format(pull)),
            (off + takes + knob, registry_rs.replace("const CONTROLLERS", "static CONTROLLERS").format(pull)),
            (off + takes.replace("controller_takes", "controller_allows") + knob, registry_rs.format("")),
        ]
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            src, reg = repo / "crates" / "strims-sim" / "src", repo / Path(ledger.CONTROLLER_REGISTRY).parent
            src.mkdir(parents=True)
            reg.mkdir(parents=True)
            git(repo, "init", "-q")
            shas = []
            for sweep, registry in commits:
                (src / "sweep.rs").write_text(sweep)
                (repo / ledger.CONTROLLER_REGISTRY).write_text(registry)
                git(repo, "add", "-A")
                git(repo, "commit", "-q", "-m", "knob")
                shas.append(git(repo, "rev-parse", "HEAD"))
            rules = [real_controller_rules(sha, repo) for sha in shas]
            self.assertIsNone(real_controller_rules("0" * 40, repo))
        self.assertIsNone(rules[0])
        read = {"legacy": "legacy", "off": True, "loops": True, "prefixes": ("pool-", "seed-")}
        entry = "its registry's CONTROLLERS entry {} is no string or const of the registry"
        self.assertEqual(rules[1:], [
            {"names": ("legacy",), "legacy": "legacy", "off": False, "loops": False, "prefixes": (),
             "unread": ("its sweep.rs has no controller_takes",)},
            {"names": ("legacy", "pull", "probe"), **read, "unread": ()},
            {"names": ("legacy",), **read, "unread": (entry.format("PROBE"),)},
            {"names": ("legacy",), **read, "unread": (entry.format("pull::NAME"),)},
            {"names": (), **read, "unread": ("its registry has no const CONTROLLERS array",)},
            {"names": ("legacy",), "legacy": "legacy", "off": True, "loops": False, "prefixes": (),
             "unread": ("its sweep.rs has no controller_takes",)},
        ])
        # Whatever is unread, an unset, blank or legacy arm passes (`off`
        # too where parse_controller takes it), and any other is refused,
        # naming it, even one the registry's names hold.
        at = "strims-sim at bbbbbbbbbbbb"
        for r in rules[1:]:
            if not r["unread"]:
                continue
            with self.subTest(unread=r["unread"]), mock.patch.object(self, "RULES", r):
                for arm in ({**self.base, "sha": "b" * 40}, self.arm(" "), self.arm("legacy"), self.arm(" legacy "),
                            *([self.arm("off")] if r["off"] else [])):
                    ledger.check_controller(arm)
                for value in ("pull", "probe", "Legacy", *([] if r["off"] else ["off"])):
                    why = (rf"^cand sets STRIMS_SIM_CONTROLLER {value}, but the bench can't read what {at} takes "
                           rf"\({re.escape('; '.join(r['unread']))}\), so it takes the legacy controller alone there; "
                           "nothing is spent$")
                    with self.assertRaisesRegex(Refused, why):
                        ledger.check_arms("dev-core", [self.base, self.arm(value)])

    def test_checked_before_charging(self):
        # Taken: a name the registry has, `off` and blank; the legacy one
        # with the loops and the pool's flags.
        for arm in (self.arm("pull"), self.arm(" pull ", STRIMS_SIM_LOOPS="0"),
                    self.arm("pull", STRIMS_SIM_EXP="carried-meter,push-read"), self.arm("off"), self.arm(" "),
                    self.arm("legacy", STRIMS_SIM_LOOPS="1", STRIMS_SIM_EXP="pool-busy")):
            ledger.check_controller(arm)
        at = "strims-sim at bbbbbbbbbbbb"
        for arm, why in ((self.arm("bogus"), f"^cand sets STRIMS_SIM_CONTROLLER bogus, which names no swarm controller "
                                             rf"of {at} \(its registry's: legacy, pull\); nothing is spent$"),
                         (self.arm("Legacy"), "STRIMS_SIM_CONTROLLER Legacy, which names no swarm controller"),
                         (self.arm("pull", STRIMS_SIM_LOOPS=" 1 "),
                          f"^cand sets STRIMS_SIM_LOOPS=1 with STRIMS_SIM_CONTROLLER pull, which {at} refuses "
                          r"\(its controller_takes: .*\); nothing is spent$"),
                         (self.arm("pull", STRIMS_SIM_LOOPS="+1"), "STRIMS_SIM_LOOPS=1 with"),
                         (self.arm("pull", STRIMS_SIM_EXP="push-read, pool-busy,pool-shed"),
                          f"^cand sets STRIMS_SIM_EXP pool-busy, pool-shed with STRIMS_SIM_CONTROLLER pull, which "
                          rf"{at} refuses \(its controller_takes: .*\); nothing is spent$")):
            with self.subTest(env=arm["env"]):
                for check in (ledger.check_controller, lambda a: ledger.check_arms("dev-core", [self.base, a])):
                    with self.assertRaisesRegex(Refused, why):
                        check(arm)
        # A sim that takes no `off` (e5032e88a's) refuses it; one that
        # reads no STRIMS_SIM_CONTROLLER runs the legacy controller, which
        # an arm naming another would not get.
        with mock.patch.object(self, "RULES", {**self.RULES, "off": False}):
            with self.assertRaisesRegex(Refused, "STRIMS_SIM_CONTROLLER off, which names no swarm controller"):
                ledger.check_controller(self.arm("off"))
        with mock.patch.object(ledger, "controller_rules", return_value=None):
            for value in ("legacy", "off", " "):
                ledger.check_controller(self.arm(value))
            with self.assertRaisesRegex(Refused, f"^cand sets STRIMS_SIM_CONTROLLER pull, but {at} reads no "
                                                 r"STRIMS_SIM_CONTROLLER \(crates/strims-sim/src/sweep.rs\): it would "
                                                 "run the legacy controller; nothing is spent$"):
                ledger.check_arms("dev-core", [self.base, self.arm("pull")])

    def test_one_build_compares_the_controller_as_it_runs(self):
        # Unset, blank, off and legacy are one setting: two arms of one
        # build so are refused as the same rows; so are two spellings of
        # another controller.
        with mock.patch.object(ledger, "build_key", return_value="k1"):
            for value in ("", " ", "off", "legacy", " legacy "):
                with self.assertRaisesRegex(Refused, r"^base and cand are one build of strims-sim .* with the same "
                                                     "settings: .*; nothing is spent$"):
                    ledger.check_arms("dev-core", [self.base, self.arm(value)])
            with self.assertRaisesRegex(Refused, "base and cand are one build"):
                ledger.check_arms("dev-core", [self.arm("pull", "base"), self.arm(" pull ")])
            ledger.check_arms("dev-core", [self.arm("pull", "base"), self.arm("pull", STRIMS_SIM_LOOPS="0")])
        self.assertEqual(ledger.settings_of(self.arm(" off ", STRIMS_SIM_EXP="push-read")),
                         {"STRIMS_SIM_EXP": "push-read"})
        self.assertEqual(ledger.settings_of(self.arm(" pull ")), {"STRIMS_SIM_CONTROLLER": "pull"})

    def test_one_controller(self):
        self.assertEqual(ledger.controller_of(self.base), "legacy")
        for value in ("", " ", "off", " off ", "legacy", " legacy "):
            self.assertEqual(ledger.controller_of(self.arm(value)), "legacy", repr(value))
            for kind in spec.KINDS:
                ledger.check_arms(kind, [self.base, self.arm(value)])
        self.assertEqual(ledger.controller_of(self.arm(" pull ")), "pull")
        for kind in spec.KINDS:
            ledger.check_arms(kind, [{**self.arm("pull", "base"), "sha": "c" * 40}, self.arm(" pull ")])

    def test_different_controllers_judged_by_outcome(self):
        # Arms of different controllers make a use of any kind, its
        # collapses counted by outcome alone; arms of one, by the verdict.
        for base_value in (None, "", "off", "legacy"):
            base = self.base if base_value is None else self.arm(base_value, "base")
            for kind in spec.KINDS:
                ledger.check_arms(kind, [base, self.arm("pull")])
            self.assertEqual(ledger.collapse_rule([base, self.arm("pull")]), scoring.OUTCOME)
            self.assertEqual(ledger.collapse_rule([base, self.arm(" legacy ")]), scoring.VERDICT)
        # The base's own, against a legacy arm; and of a diagnostic use's
        # arms, any: every arm of the use is judged by the one rule.
        self.assertEqual(ledger.collapse_rule([self.arm("pull", "base"), self.arm("legacy")]), scoring.OUTCOME)
        self.assertEqual(ledger.collapse_rule([self.arm("pull", "base"), self.arm(" pull ")]), scoring.VERDICT)
        diag = [self.base, self.arm("off"), {**self.arm("pull", "diag"), "sha": "c" * 40}]
        ledger.check_arms("dev-core", diag)
        self.assertEqual(ledger.collapse_rule(diag), scoring.OUTCOME)
        self.assertEqual(ledger.collapse_rule(diag[:2]), scoring.VERDICT)


real_exp_rules = ledger.exp_rules
real_controller_rules = ledger.controller_rules


@functools.cache
def head_rules():
    return real_exp_rules(lab.git("rev-parse", "HEAD"))


def flags_at_head(test):
    """exp_rules stood in for `test`'s made-up arms, whose shas name no
    commit: HEAD's sim's, whatever the sha."""
    p = mock.patch.object(ledger, "exp_rules", side_effect=lambda *_: head_rules())
    p.start()
    test.addCleanup(p.stop)


# Made-up judgements by split and cells, made once.
JUDGED = {}
# The commit of the ledger's latest header: it predates rebaseline_side.py,
# tree and library pins, and all but the reference fixture's first five
# judgements.
LEGACY = "ae73fd6bbd09007a88111ce00f9e96c31755f302"
# Each constant the verdict reads, by its pin's name: where it is, and
# another value. defector_gain's waiver (scoring.sql's
# defector_saturated) reads SATURATED_WINDOWS; the gate's items are
# GUARDRAILS'.
CONSTANTS = {
    "alpha": (objective, "ALPHA", 0.2), "primary_bound": (objective, "PRIMARY_BOUND", 1.5),
    "wire_bound": (objective, "WIRE_BOUND", 1.5), "bootstrap": (objective, "BOOTSTRAP", 1000),
    "bootstrap_seed": (objective, "BOOTSTRAP_SEED", 1), "held": (objective, "HELD", ("validation",)),
    "threshold": (feasibility, "THRESHOLD", 0.9), "guard_ratio": (lab, "GUARD_RATIO", 1.2),
    "saturated_windows": (lab, "SATURATED_WINDOWS", 2.0),
    "guardrails": (lab, "GUARDRAILS", {k: v for k, v in lab.GUARDRAILS.items() if k != "defector_gain"}),
}
# The reference fixture's judgements under this code, by the fixture's
# sha256: objective.reference's, each judged once.
REFERENCE = {}
real_constants = objective.constants
_reference, real_score = objective.reference, objective.score


def real_reference(path=objective.REFERENCE):
    """objective.reference, its scoring objective.score's own (LedgerTest
    stands in for a use's)."""
    with mock.patch.object(objective, "score", real_score):
        return _reference(path)


def cached_reference(path=objective.REFERENCE):
    key = objective.file_sha(path)
    if key not in REFERENCE:
        REFERENCE[key] = real_reference(path)
    return json.loads(json.dumps(REFERENCE[key]))


# Whether each of the reference fixture's series shapes collapsed, as each
# shape's why says.
REFERENCE_VERDICTS = {
    "healthy": False, "collapsed": True, "streak-8-at-startup": True, "streak-8-before-startup": False,
    "streak-7": False, "lag-over-high": True, "lag-under-high": False, "share-under": True, "share-at": False,
    "delivery-under": True, "delivery-over": False, "delivery-late": True, "delivery-window": True,
    "p90-one-of-ten": False, "p90-two-of-nineteen": True, "slope-over": True, "slope-under": False,
    "slope-at": False, "floor-over": True, "floor-under": False, "slope-window-short": False,
    "slope-window-long": True, "hits-zero": True, "hits-unknown": False, "hits-absent": False,
    "absent-collapsed": True, "absent-delivery-under": True, "absent-lag-over-high": True, "absent-floor-over": True,
    "absent-streak-8-at-startup": True, "absent-streak-8-before-startup": False, "absent-streak-7": False,
}


def git(repo, *args):
    """git in `repo`, its output; a test's own identity, nothing signed."""
    return subprocess.run(["git", "-C", str(repo), "-c", "user.name=bench", "-c", "user.email=bench@example.invalid",
                           "-c", "commit.gpgsign=false", *args], check=True, capture_output=True,
                          text=True).stdout.strip()


def pin_place(key):
    """A pin's path from the checkout's root: a `git:` tree's or file's after
    its prefix, a file's its name."""
    return key[len("git:"):] if key.startswith("git:") else key


TEMPLATES = {}


def committed(root, paths):
    """`paths` ({pin name: file, or a `git:` tree}) copied into a new git
    repo at `root`, each at its place (a tree's files that git tracks here,
    with a .gitignore of __pycache__/), and committed: {pin name: its
    copy}. Made once per `paths` and copied after."""
    key = tuple(sorted((k, str(p)) for k, p in paths.items()))
    if key not in TEMPLATES:
        tmp = Path(tempfile.mkdtemp(prefix="controller-bench-pinned-"))
        TEMPLATES[key] = tmp / "repo"
        made = TEMPLATES[key]
        for name, path in paths.items():
            path = Path(path)
            files = ([Path(f) for f in subprocess.run(["git", "-C", str(path), "ls-files"], check=True,
                                                     capture_output=True, text=True).stdout.splitlines()]
                     if path.is_dir() else [Path()])
            for f in files:
                to = made / pin_place(name) / f if f.parts else made / pin_place(name)
                to.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(path / f if f.parts else path, to)
        (made / ".gitignore").write_text("__pycache__/\n")
        git(made, "init", "-q")
        git(made, "add", "-A")
        git(made, "commit", "-q", "-m", "pinned")
    shutil.copytree(TEMPLATES[key], root, symlinks=True)
    return {name: root / pin_place(name) for name in paths}


def tearDownModule():
    for made in TEMPLATES.values():
        shutil.rmtree(made.parent, ignore_errors=True)


class LedgerTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="controller-bench-"))
        self.addCleanup(shutil.rmtree, self.tmp)
        self.ledger = ledger.Ledger(self.tmp / "controller-bench")
        # The pinned files' copies, committed in a checkout of their own.
        self.repo = self.tmp / "repo"
        self.paths = committed(self.repo, objective.PINNED)
        # The reference judged once per fixture: a test that changes the
        # code it judges with calls real_reference.
        self.reference = mock.patch.object(objective, "reference", side_effect=cached_reference)
        self.reference.start()
        self.addCleanup(self.reference.stop)
        flags_at_head(self)
        self.said = []
        self.judged = []
        # The collapse rule each scoring was given.
        self.rules = []
        # The cache root each scoring read (SIM_DB_ROOT, None for the shared one's).
        self.roots = []
        # The made-up judgement's ratio: under 1 passes, over fails; and
        # its wire/useful, which fails over objective.WIRE_BOUND.
        self.ratio = 0.9
        self.wire = 1.0
        self.score = mock.patch.object(objective, "score", side_effect=self.fake_score)
        self.score.start()
        self.addCleanup(self.score.stop)
        self.card = mock.patch.object(ledger, "scorecard", return_value=None)
        self.card.start()
        self.addCleanup(self.card.stop)
        # The header's commit's side run here (HeaderCommitTest runs it at
        # the commit): its code judging as the header and each use recorded.
        self.at_commit = mock.patch.object(ledger, "at_commit", side_effect=self.recorded_side)
        self.at_commit.start()
        self.addCleanup(self.at_commit.stop)

    @contextlib.contextmanager
    def recorded_side(self, repo, commit, say=print):
        """at_commit's stand-in: the header's commit's code giving the
        header's reference judgements and each done use's kept results
        (its environment as it was), decide run here, under this test's
        mocks."""
        self.assertEqual(commit, self.ledger.header()["commit"])
        tmp = Path(tempfile.mkdtemp(dir=self.tmp))

        def run(mode, *args, held=False):
            if mode == "before":
                L = ledger.Ledger(args[0])
                got = {"reference": L.header().get("reference"),
                       "uses": {e["id"]: (L.kept(e) or {}).get("results") for e in L.entries()
                                if e.get("status") == "done"}}
            else:
                got = rebaseline_side.side(ledger, objective, mode, [str(a) for a in args])
            (tmp / f"{mode}.json").write_text(json.dumps(got))
            return json.loads((tmp / f"{mode}.json").read_text())
        yield run, tmp

    def fake_score(self, cells, base, arm, split, infeasible, title=None, seeds=None, novel=None,
                   collapse_rule=None):
        names = [c["name"] for c in cells]
        self.judged.append((split, names, seeds, novel))
        self.rules.append(collapse_rule)
        self.roots.append(os.environ.get("SIM_DB_ROOT"))
        key = (split, tuple(names), tuple(seeds), self.ratio, self.wire)
        if key not in JUDGED:
            d = data(names, [[self.ratio] * len(seeds)] * len(names), seeds=seeds, wire=self.wire)
            JUDGED[key] = objective.judge(d, split, novel=novel), d
        return JUDGED[key]

    def pins(self):
        return objective.pins(spec.SPEC_SHA, self.paths)

    def arms(self, env=None, base_sha="a" * 40):
        return [{"name": "base", "ref": "main", "sha": base_sha, "env": {}},
                {"name": "cand", "ref": "lane", "sha": "b" * 40, "env": env or {"STRIMS_SIM_EXP": "carried-meter"}}]

    def sides(self, cells, seeds, charged):
        # A use is charged before its arms run.
        self.assertEqual(self.ledger.entries()[-1]["status"], "started")
        self.assertEqual(self.ledger.entries()[-1]["id"], charged.id)
        side = {(c["name"], s): (f"{c['name']}:{s}", "src") for c in cells for s in seeds}
        return {"base": side, "cand": dict(side)}

    def use(self, kind="dev-core", sides_of=None, arms=None, pins=None, **kw):
        return ledger.use(self.ledger, kind, "lane-a", arms or self.arms(), sides_of or self.sides, "a change", 0.12,
                          tokens=1234, pins=pins or self.pins(), say=self.said.append, **kw)

    def freeze(self):
        fields = ledger.header_of(self.pins(), self.paths, say=self.said.append)
        with self.ledger.lock():
            self.ledger.freeze(**fields)

    def test_unfrozen_refuses(self):
        with self.assertRaisesRegex(Refused, "isn't frozen"):
            self.use()
        self.assertEqual(self.ledger.entries(), [])

    def test_files_written_whole(self):
        # A kept file (a use's tables, sides, failure) is written as the
        # ledger's lines are: a temp file beside it, synced, renamed over
        # it, its directory synced; 0600.
        calls = []
        fsync, replace = os.fsync, os.replace

        def synced(fd):
            calls.append("sync dir" if stat.S_ISDIR(os.fstat(fd).st_mode) else "sync file")
            fsync(fd)

        def replaced(src, dst):
            calls.append(("replace", Path(dst).name))
            replace(src, dst)
        path = self.tmp / "kept.json"
        with mock.patch.object(ledger.os, "fsync", side_effect=synced), \
                mock.patch.object(ledger.os, "replace", side_effect=replaced):
            ledger.keep_json(path, {"a": 1})
            self.assertEqual(calls, ["sync file", ("replace", "kept.json"), "sync dir"])
            calls.clear()
            self.ledger.root.mkdir()
            self.ledger.write([b'{"a": 1}'])
            self.assertEqual(calls, ["sync file", ("replace", "ledger.jsonl"), "sync dir"])
        self.assertEqual(json.loads(path.read_text()), {"a": 1})
        for p in (path, self.ledger.path):
            self.assertEqual(stat.S_IMODE(p.stat().st_mode), 0o600)
        self.assertEqual(sorted(x.name for x in self.tmp.iterdir() if x.name.endswith(".tmp")), [])

    def test_freeze_once(self):
        self.freeze()
        self.assertEqual(stat.S_IMODE(os.stat(self.ledger.root).st_mode), 0o700)
        head = self.ledger.header()
        # Its pins, the objective's names, HEAD's commit and the reference
        # fixture's judgements.
        self.assertEqual((head["pins"], head["objective"], head["commit"], head["reference"]),
                         (self.pins(), list(ledger.OBJECTIVE), git(self.repo, "rev-parse", "HEAD"),
                          cached_reference(self.paths[objective.REFERENCE_PIN])))
        with self.assertRaisesRegex(Refused, "frozen already"), self.ledger.lock():
            self.ledger.freeze(self.pins())
        # Not while a pinned file differs from HEAD.
        led = ledger.Ledger(self.tmp / "other")
        self.touch(commit=False)
        with self.assertRaisesRegex(Refused, "hack/simlab/catalog.py differ from HEAD"):
            ledger.header_of(self.pins(), self.paths)
        self.assertEqual(led.lines(), [])

    def test_pins(self):
        # The bench's code and its reference fixture, and what the lab
        # scores and judges with. The collapse verdict reads vocab.toml (its
        # start anchor's horizon is verdict.STARTUP_SECS) through simlab's
        # vocab, and takes its quantiles with simlab's sketch.
        self.assertEqual(set(objective.PINNED), {
            *(f"hack/controller-bench/{n}" for n in ("objective.py", "spec.py", "feasibility.py", "ledger.py",
                                                    "view.py", "runner.py", "bench.py",
                                                    "tests/testdata/reference.json")),
            *(f"hack/simlab/{n}" for n in ("scoring.py", "catalog.py", "semantic.py", "verdict.py", "vocab.py",
                                          "sketch.py", "sql/scoring.sql")),
            "crates/strims-wan/metrics.toml", "crates/strims-wan/vocab.toml",
            # The judgement path's trees and files (JudgementPathTest).
            *(f"git:{p}" for p in ("hack/controller-bench", "hack/simlab", "hack/sim-db", "hack/meter-corpus",
                                   "crates/strims-wan/fields.toml", "crates/strims-wan/metrics.toml",
                                   "crates/strims-wan/vocab.toml"))})
        for key, path in objective.PINNED.items():
            self.assertEqual(path, objective.ROOT / pin_place(key))
        # A tree's or file's pin is git's id of it at HEAD, where it is HEAD's.
        pins = self.pins()
        for key in objective.TREES:
            self.assertEqual(pins[f"git:{key}"], git(self.repo, "rev-parse", f"HEAD:{key}"))
        self.assertEqual(pins["lib:duckdb"], importlib.metadata.version("duckdb"))
        # Every constant the verdict reads, by its value: the objective
        # itself, with the spec's.
        want = {"guard_ratio": lab.GUARD_RATIO, "saturated_windows": lab.SATURATED_WINDOWS,
                "guardrails": [list(g) for g in lab.GUARDRAILS.items()], "alpha": objective.ALPHA,
                "primary_bound": objective.PRIMARY_BOUND, "wire_bound": objective.WIRE_BOUND,
                "bootstrap": objective.BOOTSTRAP, "bootstrap_seed": objective.BOOTSTRAP_SEED,
                "held": list(objective.HELD), "threshold": feasibility.THRESHOLD}
        self.assertEqual(objective.constants(), want)
        self.assertEqual({k: v for k, v in self.pins().items() if k in want}, want)
        self.assertEqual(set(self.pins()), {"spec_sha", *want, *objective.PINNED, "lib:duckdb"})
        self.assertEqual(set(ledger.OBJECTIVE), {"spec_sha", *want})
        # As JSON keeps them: a header's read back is equal.
        self.assertEqual(json.loads(json.dumps(self.pins())), self.pins())

    def test_refuses_after_a_change(self):
        self.freeze()
        entry = self.use()
        self.assertEqual((entry["status"], entry["id"], entry["passed"]), ("done", "dev-core-01", True))
        for key in self.paths:
            if self.paths[key].is_dir():
                # A file git doesn't ignore, new to a tree.
                extra = self.paths[key] / "new.py"
                extra.write_text("# new\n")
                with self.assertRaisesRegex(Refused, f"{key}.* changed since"):
                    self.use()
                extra.unlink()
                continue
            saved = self.paths[key].read_bytes()
            self.paths[key].write_bytes(saved + b"\n")
            with self.assertRaisesRegex(Refused, "changed since"):
                self.use()
            self.paths[key].write_bytes(saved)
        for name, (owner, attr, value) in CONSTANTS.items():
            with mock.patch.object(owner, attr, value), self.assertRaisesRegex(Refused, f"^{name} changed since"):
                self.use()
        with self.assertRaisesRegex(Refused, "spec_sha changed"):
            self.use(pins={**self.pins(), "spec_sha": "0" * 64})
        with mock.patch.object(spec, "INFEASIBLE", ("star-3-10",)), self.assertRaisesRegex(Refused, "SPEC_SHA"):
            self.use()
        self.assertEqual(len(self.ledger.entries()), 1)
        self.assertEqual(self.use()["id"], "dev-core-02")

    def test_a_use_says_its_collapse_rule(self):
        # A use's collapses are counted by one rule, which each arm's
        # judgement and scorecard are given: the verdict's where its arms
        # run one swarm controller, outcome alone where they run different
        # ones. Its line and its view say which, a held use's too.
        self.freeze()
        pull = {"STRIMS_SIM_CONTROLLER": "pull"}
        diag = [*self.arms(), {"name": "diag", "ref": "lane", "sha": "c" * 40, "env": pull}]
        with mock.patch.object(ledger, "controller_rules", return_value=ControllerTest.RULES), \
                mock.patch.object(ledger, "build_key", side_effect=lambda sha: sha):
            for kind, arms, rule, words in (
                    ("dev-core", self.arms(), scoring.VERDICT, "collapses by the verdict"),
                    ("dev-core", self.arms(pull), scoring.OUTCOME, "collapses by delivery and lag alone"),
                    ("dev-core", diag, scoring.OUTCOME, "collapses by delivery and lag alone"),
                    ("validation", self.arms(pull), scoring.OUTCOME, "collapses by delivery and lag alone")):
                self.rules.clear()
                ledger.scorecard.reset_mock()
                entry = self.use(kind, arms=arms, sides_of=lambda cells, seeds, charged, arms=arms: {
                    a["name"]: {(c["name"], s): (f"{c['name']}:{s}", "src") for c in cells for s in seeds}
                    for a in arms})
                self.assertEqual((entry["status"], entry["collapse_rule"]), ("done", rule), kind)
                self.assertTrue(entry["view"].startswith(f"{kind} use, {spec.KINDS[kind]['split']} split; {words}"),
                                entry["view"].splitlines()[0])
                self.assertEqual(self.rules, [rule] * (len(arms) - 1))
                self.assertEqual([c.args[-1] for c in ledger.scorecard.call_args_list], [rule] * (len(arms) - 1))
                self.assertEqual(self.ledger.entries()[-1]["collapse_rule"], rule)

    def test_a_use_is_scored_by_its_lines_rule(self):
        # A use's line holds its rule from its charge, and its run, its
        # view and every re-score take that one (use_rule): a resume or a
        # rebaseline's re-score under a code that gives its arms another
        # is refused, naming both, a held use's too, with nothing scored.
        self.freeze()
        pull = {"STRIMS_SIM_CONTROLLER": "pull"}

        def charged_with(cells, seeds, charged):
            self.assertEqual(self.ledger.entry(charged.id)["collapse_rule"], scoring.OUTCOME)
            return self.sides(cells, seeds, charged)

        def stopped(cells, seeds, charged):
            raise KeyboardInterrupt
        with mock.patch.object(ledger, "controller_rules", return_value=ControllerTest.RULES), \
                mock.patch.object(ledger, "build_key", side_effect=lambda sha: sha):
            self.use(arms=self.arms(pull), sides_of=charged_with)
            with self.assertRaises(KeyboardInterrupt):
                self.use("validation", arms=self.arms(pull), sides_of=stopped)
        self.assertEqual([ledger.rule_told(e) for e in self.ledger.entries()], [scoring.OUTCOME] * 2)
        differs = ("{} counts its collapses by the rule its line records, `outcome`, and this code gives its arms "
                   "`verdict`")
        n = len(self.judged)
        with mock.patch.object(scoring, "rule_of", return_value=scoring.VERDICT):
            with self.assertRaisesRegex(Refused, differs.format("validation-01")):
                ledger.resume(self.ledger, "validation-01", self.sides, pins=self.pins())
        self.assertEqual((self.ledger.entry("validation-01")["status"], len(self.judged)), ("interrupted", n))
        entry = ledger.resume(self.ledger, "validation-01", self.sides, pins=self.pins(), say=self.said.append)
        self.assertEqual((entry["status"], entry["collapse_rule"], self.rules[n:]), ("done", scoring.OUTCOME,
                                                                                     [scoring.OUTCOME]))
        self.touch()
        n, before = len(self.judged), self.ledger.path.read_bytes()
        with mock.patch.object(scoring, "rule_of", return_value=scoring.VERDICT), \
                self.assertRaises(Refused) as got:
            self.rebaseline()
        for uid in ("dev-core-01", "validation-01"):
            self.assertIn(differs.format(uid), str(got.exception))
        self.assertEqual((len(self.judged), self.ledger.path.read_bytes()), (n, before))
        self.assertEqual(self.rebaseline()["rescored"], ["dev-core-01", "validation-01"])
        self.assertEqual(self.rules[n:], [scoring.OUTCOME] * 2)
        # A done line that records no rule was counted by the verdict:
        # re-scored so where its arms run one controller, refused where
        # they run different ones.
        line = self.ledger.entry("dev-core-01")
        self.assertEqual(ledger.use_rule({**line, "collapse_rule": None, "arms": self.arms()}), scoring.VERDICT)
        self.assertEqual(ledger.rule_told({**line, "collapse_rule": None}), scoring.VERDICT)
        with self.assertRaisesRegex(Refused, "`verdict`, and this code gives its arms `outcome`"):
            ledger.use_rule({**line, "collapse_rule": None})
        # A line charged without one that isn't done has counted nothing.
        started = {**line, "collapse_rule": None, "status": "started"}
        self.assertEqual((ledger.use_rule(started), ledger.rule_told(started)), (scoring.OUTCOME, "-"))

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
            sides = self.sides(cells, seeds, charged)
            sides["cand"][(cells[0]["name"], 7000)] = ("k", "src")
            return sides
        with self.assertRaisesRegex(Refused, "cand ran 256 of the use's 256 runs, 1 not the use's"):
            self.use(sides_of=early)
        self.assertEqual(self.ledger.left("dev-core"), 39)

    def test_every_run_or_spent(self):
        # Every kind's use runs every cell at every seed under every arm: a
        # job missing (crashed, failed) fails the use, charged already.
        self.freeze()

        def short(cells, seeds, charged):
            sides = self.sides(cells, seeds, charged)
            del sides["cand"][(cells[-1]["name"], seeds[-1])]
            return sides
        for kind in spec.KINDS:
            if kind == "test":
                continue
            n = len(spec.cells_of(kind)) * len(spec.seeds_of(kind))
            with self.assertRaisesRegex(Refused, f"{kind}-01 is spent") as got:
                self.use(kind, sides_of=short)
            line = self.ledger.of(kind)[-1]
            self.assertEqual(line["status"], "failed")
            if kind in ("validation", "test"):
                self.assertEqual(line["reason"], ledger.HELD_FAILURE)
                failure = json.loads((self.ledger.private / line["id"] / "failure.json").read_text())
                self.assertIn(f"cand ran {n - 1} of the use's {n} runs, 1 missing", failure["failure"])
            else:
                self.assertIn(f"cand ran {n - 1} of the use's {n} runs, 1 missing", str(got.exception))
                self.assertEqual(line["reason"], f"cand ran {n - 1} of the use's {n} runs, 1 missing")
            # Every one run: done, at every cell and seed.
            entry = self.use(kind)
            self.assertEqual((entry["status"], entry["cells"], entry["runs"], entry["subset"]),
                             ("done", len(spec.cells_of(kind)), 2 * n, None))
            self.assertEqual(self.judged[-1][1:3], ([c["name"] for c in spec.cells_of(kind)], spec.seeds_of(kind)))
        # An arm without a side at all fails it too.
        with self.assertRaisesRegex(Refused, "cand ran 0 of the use's"):
            self.use(sides_of=lambda cells, seeds, charged: {"base": self.sides(cells, seeds, charged)["base"]})

    def test_dev_core_subset(self):
        # DEV-core alone may declare a subset, recorded in its line; the
        # others refuse one before anything is charged.
        self.freeze()
        entry = self.use(only=["star-3-10", "halve-7-20"], seeds=[7001, 7002])
        self.assertEqual((entry["status"], entry["cells"], entry["runs"]), ("done", 2, 8))
        # A DEV use's tables are its view's: nothing is kept privately.
        self.assertNotIn("private", entry)
        self.assertFalse((self.ledger.private / entry["id"]).exists())
        self.assertEqual(self.ledger.of("dev-core")[0]["subset"],
                         {"cells": ["halve-7-20", "star-3-10"], "seeds": [7001, 7002]})
        self.assertEqual(self.judged[-1][1:3], (["halve-7-20", "star-3-10"], [7001, 7002]))
        for kind in ("dev-full", "validation", "ceiling"):
            with self.assertRaisesRegex(Refused, "takes no subset"):
                self.use(kind, only=[spec.cells_of(kind)[0]["name"]])
            self.assertEqual(self.ledger.of(kind), [])

    def test_held_failure_private(self):
        # A held use's failure could name a cell or a seed: the ledger and
        # the console are told only that it failed, its text kept privately.
        self.freeze()
        for i, error in enumerate((RuntimeError("val-chain-tcp died at seed 7123"),
                                   Refused("val-chain-tcp, seed 7123: its farm line is another run's"),
                                   KeyError("val-chain-tcp"))):
            def fail(cells, seeds, charged, error=error):
                raise error
            with self.assertRaises(Refused) as got:
                self.use("validation", sides_of=fail)
            uid = f"validation-{i + 1:02d}"
            self.assertEqual(str(got.exception), f"{ledger.HELD_FAILURE}; {uid} is spent, marked failed in the ledger")
            # The ledger's text without its digests (its header's pins,
            # its commits): hex, which may hold a seed's digits.
            lines = re.sub(r"[0-9a-f]{40,}", "", self.ledger.path.read_text())
            for text in (str(got.exception), lines, "\n".join(self.said)):
                self.assertNotIn("val-chain-tcp", text)
                self.assertNotIn("7123", text)
            self.assertEqual(self.ledger.of("validation")[-1]["reason"], ledger.HELD_FAILURE)
            failure = (self.ledger.private / uid / "failure.json")
            self.assertIn("val-chain-tcp", failure.read_text())
            self.assertEqual(stat.S_IMODE(failure.stat().st_mode), 0o600)
        # A DEV use's failure is told as it is.
        def died(cells, seeds, charged):
            raise RuntimeError("star-3-10 died")
        with self.assertRaisesRegex(Refused, r"RuntimeError: star-3-10 died; dev-core-01 is spent"):
            self.use(sides_of=died)
        self.assertEqual(self.ledger.of("dev-core")[0]["reason"], "RuntimeError: star-3-10 died")

    def test_interrupted_held_use_resumes(self):
        # A held use interrupted is marked so, charged once, and resumes
        # under its id with its charge: no new line, no budget spent, its
        # tables its id's. Any other use interrupted fails.
        self.freeze()
        calls = []

        def stopped(cells, seeds, charged):
            calls.append((charged.id, charged.time))
            if charged.id.startswith("validation-"):
                # Its runner holds its run lock while it runs.
                self.assertIsNone(self.ledger.hold(charged.id))
            raise KeyboardInterrupt
        with self.assertRaises(KeyboardInterrupt):
            self.use("validation", sides_of=stopped)
        line = self.ledger.entry("validation-01")
        self.assertEqual((line["status"], line["reason"]), ("interrupted", ledger.HELD_INTERRUPTED))
        self.assertFalse((self.ledger.private / "validation-01" / "failure.json").exists())
        self.assertEqual(self.ledger.left("validation"), 2)
        self.assertTrue(any("bench.py resume validation-01" in s for s in self.said))
        # Not while another call runs it, nor once a pin changed.
        hold = self.ledger.hold("validation-01")
        with self.assertRaisesRegex(Refused, "another call runs validation-01"):
            ledger.resume(self.ledger, "validation-01", self.sides, pins=self.pins())
        os.close(hold)
        with self.assertRaisesRegex(Refused, "changed since"):
            ledger.resume(self.ledger, "validation-01", self.sides, pins={**self.pins(), "spec_sha": "0" * 64})

        def again(cells, seeds, charged):
            calls.append((charged.id, charged.time))
            self.assertEqual(self.ledger.entry(charged.id)["status"], "started")
            return self.sides(cells, seeds, charged)
        entry = ledger.resume(self.ledger, "validation-01", again, pins=self.pins(), say=self.said.append)
        self.assertEqual((entry["id"], entry["status"], entry["passed"]), ("validation-01", "done", True))
        self.assertEqual(calls[0], calls[1])
        self.assertEqual(len(self.ledger.of("validation")), 1)
        self.assertEqual(self.ledger.left("validation"), 2)
        line = self.ledger.entry("validation-01")
        self.assertEqual((line["status"], line["reason"], len(line["resumed"])), ("done", None, 1))
        self.assertEqual(Path(entry["private"]), self.ledger.private / "validation-01" / "tables.json")
        for uid, why in (("validation-01", "is done"), ("validation-09", "no such use")):
            with self.assertRaisesRegex(Refused, why):
                ledger.resume(self.ledger, uid, self.sides, pins=self.pins())
        # A DEV use interrupted fails, spent, and doesn't resume.
        with self.assertRaises(KeyboardInterrupt):
            self.use(sides_of=stopped)
        self.assertEqual(self.ledger.entry("dev-core-01")["status"], "failed")
        with self.assertRaisesRegex(Refused, "only a VALIDATION or TEST use resumes"):
            ledger.resume(self.ledger, "dev-core-01", self.sides, pins=self.pins())

    def test_exp_refused_before_charge(self):
        # A STRIMS_SIM_EXP flag the arm's sim doesn't know, which would
        # panic every run once charged, is refused with nothing spent, as
        # are two it refuses together.
        self.freeze()
        for value in ("carried-meter,relay-prob", "uplink-meter,carried-meter"):
            with self.assertRaisesRegex(Refused, "nothing is spent"):
                self.use(arms=self.arms({"STRIMS_SIM_EXP": value}))
            with self.assertRaisesRegex(Refused, "nothing is spent"):
                self.use("validation", arms=self.arms({"STRIMS_SIM_EXP": value}))
        self.assertEqual(self.ledger.entries(), [])
        self.assertEqual(self.judged, [])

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
            side = {(c["name"], s): (f"{c['name']}:{s}", "src") for c in cells for s in seeds}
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
        # A VALIDATION use that fails, or that crashes, validates nothing.
        self.ratio = 1.1
        entry = self.use("validation")
        self.assertEqual((entry["status"], entry["passed"]), ("done", False))

        def crash(cells, seeds, charged):
            raise RuntimeError("the runner died")
        self.ratio = 0.9
        with self.assertRaisesRegex(Refused, "validation-02 is spent"):
            self.use("validation", sides_of=crash)
        with self.assertRaisesRegex(Refused, "no VALIDATION use passed"):
            self.use("test")
        entry = self.use("validation")
        self.assertEqual((entry["id"], entry["passed"]), ("validation-03", True))
        novel = [c["name"] for c in spec.VALIDATION if c["tag"] == "novel"]
        self.assertEqual(self.judged[-1],
                         ("validation", [c["name"] for c in spec.VALIDATION], spec.seeds_of("validation"), novel))
        self.assertIn("primary over the novel cells alone", entry["view"])
        private = Path(entry["private"])
        self.assertEqual(stat.S_IMODE(private.stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(private.parent.stat().st_mode), 0o700)
        self.assertTrue(private.is_relative_to(self.ledger.root))
        tables = json.loads(private.read_text())
        self.assertIn("val-chain-tcp", json.dumps(tables))
        for c in spec.VALIDATION:
            self.assertNotIn(c["name"], entry["view"])
            self.assertNotIn(c["name"], self.ledger.path.read_text())
        # TEST is charged for the base and the arm VALIDATION passed, each
        # with its settings.
        for arms in (self.arms({"STRIMS_SIM_EXP": "push-read"}), self.arms(base_sha="c" * 40),
                     [{**self.arms()[0], "env": {"STRIMS_SIM_EXP": "push-read"}}, self.arms()[1]],
                     self.arms()[::-1]):
            with self.assertRaisesRegex(Refused, "no VALIDATION use passed"):
                self.use("test", arms=arms)
        self.assertEqual(self.use("test")["id"], "test-01")
        with self.assertRaisesRegex(Refused, "budget is spent"):
            self.use("test")

    # --- rebaseline ---------------------------------------------------------------

    def touch(self, key="hack/simlab/catalog.py", commit=True):
        """A change to pinned file `key`'s copy, committed unless not
        `commit`."""
        self.paths[key].write_bytes(self.paths[key].read_bytes() + b"\n# a change\n")
        if commit:
            git(self.repo, "commit", "-q", "-am", f"{key} changed")

    def rebaseline(self, reason="a fix to a pinned file", gone=0, pins=None, **kw):
        """ledger.rebaseline over this test's copies, its catalog stood in
        for: no index, and `gone` of each use's runs' rows missing."""
        with mock.patch.object(ledger, "index") as index, \
                mock.patch.object(ledger, "rows_gone", return_value=gone, **kw):
            head = ledger.rebaseline(self.ledger, reason, pins=pins or self.pins(), paths=self.paths,
                                     say=self.said.append)
        self.indexed = [c.args for c in index.call_args_list]
        return head

    def test_rebaseline_without_uses(self):
        # A pinned file's change refuses every use until a rebaseline, which
        # with no use to re-score is accepted at once.
        self.freeze()
        first = self.ledger.path.read_bytes()
        self.touch()
        with self.assertRaisesRegex(Refused, "hack/simlab/catalog.py changed since"):
            self.use()
        head = self.rebaseline()
        self.assertEqual((head["kind"], head["pins"], head["reason"], head["changed"], head["rescored"]),
                         ("header", self.pins(), "a fix to a pinned file", ["git:hack/simlab", "hack/simlab/catalog.py"],
                          []))
        self.assertEqual((head["added"], head["reference_added"]), ([], []))
        self.assertIn(f"the reference judged as recorded ({len(head['reference'])} judgements)", self.said)
        self.assertIn("time", head)
        # Its commit, HEAD's, and the reference as the frozen header has it.
        self.assertEqual((head["commit"], head["objective"], head["reference"]),
                         (git(self.repo, "rev-parse", "HEAD"), list(ledger.OBJECTIVE),
                          self.ledger.headers()[0]["reference"]))
        self.assertNotEqual(head["commit"], self.ledger.headers()[0]["commit"])
        self.assertEqual(self.indexed, [])
        # A new line: the frozen header's stays as it was.
        self.assertTrue(self.ledger.path.read_bytes().startswith(first))
        self.assertEqual([h["pins"] for h in self.ledger.headers()],
                         [json.loads(first)["pins"], self.pins()])
        self.assertEqual(self.ledger.header(), head)
        # Uses check against the latest header: its pins pass, the frozen ones don't.
        self.assertEqual(self.use()["id"], "dev-core-01")
        with self.assertRaisesRegex(Refused, "hack/simlab/catalog.py changed since"):
            self.use(pins=self.ledger.headers()[0]["pins"])
        # Nothing changed since: nothing to rebaseline.
        with self.assertRaisesRegex(Refused, "nothing to rebaseline"):
            self.rebaseline()
        # Another change takes another rebaseline, which re-scores the use.
        self.touch("hack/simlab/verdict.py")
        with self.assertRaisesRegex(Refused, "hack/simlab/verdict.py changed since"):
            self.use()
        head = self.rebaseline("verdict.py's fix")
        self.assertEqual((head["changed"], head["rescored"]),
                         (["git:hack/simlab", "hack/simlab/verdict.py"], ["dev-core-01"]))
        self.assertEqual(len(self.ledger.headers()), 3)
        self.assertEqual(self.use()["id"], "dev-core-02")

    def test_rebaseline_rescores(self):
        # Every finished use is re-scored from its kept sides, at its cells
        # and seeds, a held one in the ledger's private store; matching,
        # the rebaseline is accepted.
        self.freeze()
        self.use(only=["star-3-10", "halve-7-20"], seeds=[7001, 7002])
        val = self.use("validation")

        def crash(cells, seeds, charged):
            raise RuntimeError("the runner died")
        with self.assertRaises(Refused):
            self.use(sides_of=crash)
        # A DEV use's sides and judgements are kept beside the ledger, a
        # held use's in its private dir alone.
        kept = json.loads((self.ledger.root / "scored" / "dev-core-01.json").read_text())
        self.assertEqual(kept["sides"]["cand"],
                         [[c, s, f"{c}:{s}", "src"] for c in ("halve-7-20", "star-3-10") for s in (7001, 7002)])
        self.assertEqual([r["arm"] for r in kept["results"]], ["cand"])
        self.assertFalse((self.ledger.private / "dev-core-01").exists())
        tables = json.loads(Path(val["private"]).read_text())
        self.assertEqual(len(tables["sides"]["base"]), len(spec.VALIDATION) * len(spec.seeds_of("validation")))
        self.assertFalse((self.ledger.root / "scored" / "validation-01.json").exists())
        self.touch()
        n = len(self.judged)
        self.roots.clear()
        head = self.rebaseline()
        self.assertEqual(head["rescored"], ["dev-core-01", "validation-01"])
        novel = [c["name"] for c in spec.VALIDATION if c["tag"] == "novel"]
        self.assertEqual(self.judged[n:], [
            ("dev", ["halve-7-20", "star-3-10"], [7001, 7002], None),
            ("validation", [c["name"] for c in spec.VALIDATION], spec.seeds_of("validation"), novel)])
        self.assertEqual(self.roots, [None, str(self.ledger.sim_db)])
        # Each catalog is indexed first, so its verdicts are this code's.
        self.assertEqual(self.indexed, [(None,), (self.ledger.sim_db,)])
        self.assertNotIn("SIM_DB_ROOT", os.environ)
        self.assertEqual(self.use()["id"], "dev-core-03")

    def test_rebaseline_differs_refused(self):
        # A re-score whose verdict, primary point or interval differs
        # refuses the rebaseline, naming the use; a held use's without its
        # numbers or cells.
        self.freeze()
        self.use()
        self.use("validation")
        self.touch()
        before = self.ledger.path.read_bytes()
        self.ratio = 0.95
        with self.assertRaises(Refused) as got:
            self.rebaseline()
        text = str(got.exception)
        self.assertIn("dev-core-01 cand: primary point x0.900 -> x0.950, primary interval", text)
        self.assertIn("validation-01 cand: primary point, primary interval", text)
        self.assertNotIn("verdict", text)
        for c in spec.VALIDATION:
            self.assertNotIn(c["name"], text)
        self.ratio = 1.1
        with self.assertRaisesRegex(Refused, "dev-core-01 cand: verdict PASS -> FAIL, primary point") as got:
            self.rebaseline()
        self.assertIn("validation-01 cand: verdict PASS -> FAIL, primary point, primary interval, "
                      "primary pass -> FAIL", str(got.exception))
        self.assertEqual(self.ledger.path.read_bytes(), before)
        with self.assertRaisesRegex(Refused, "changed since"):
            self.use()

    def test_rebaseline_guard_differs_refused(self):
        # A guard's result moving alone refuses it too: the verdict (FAIL)
        # and the primary as they were.
        self.freeze()
        self.ratio = 1.1
        self.assertFalse(self.use()["passed"])
        self.touch()
        self.wire = 1.05
        with self.assertRaises(Refused) as got:
            self.rebaseline()
        self.assertIn("dev-core-01 cand: guard wire/useful pass -> FAIL", str(got.exception))
        self.assertNotIn("verdict", str(got.exception))
        self.assertNotIn("primary", str(got.exception))
        self.assertEqual(len(self.ledger.headers()), 1)

    def test_rebaseline_objective_refused(self):
        # The objective's own constants move with no rebaseline, whatever
        # else changed: with no use, and over a done DEV and VALIDATION use
        # whose verdicts the change leaves as they were.
        self.freeze()
        catalog = self.paths["hack/simlab/catalog.py"]
        saved = catalog.read_bytes()
        for uses in ((), ("dev-core", "validation")):
            if catalog.read_bytes() != saved:
                catalog.write_bytes(saved)
                git(self.repo, "commit", "-q", "-am", "as it was")
            for kind in uses:
                self.use(kind)
            n = len(self.judged)
            self.touch()
            with self.assertRaisesRegex(Refused, "spec_sha changed: the objective itself"):
                self.rebaseline(pins={**self.pins(), "spec_sha": "0" * 64})
            for name, (owner, attr, value) in CONSTANTS.items():
                with mock.patch.object(owner, attr, value), \
                        self.assertRaisesRegex(Refused, f"^{name} changed: the objective itself"):
                    self.rebaseline()
            # The finding's: bounds of 1.5 and ALPHA 0.2 at once.
            with mock.patch.object(objective, "PRIMARY_BOUND", 1.5), mock.patch.object(objective, "WIRE_BOUND", 1.5), \
                    mock.patch.object(objective, "ALPHA", 0.2), \
                    self.assertRaisesRegex(Refused, "^alpha, primary_bound, wire_bound changed: the objective itself"):
                self.rebaseline()
            with mock.patch.object(spec, "INFEASIBLE", ("star-3-10",)), self.assertRaisesRegex(Refused, "SPEC_SHA"):
                self.rebaseline()
            self.assertEqual(len(self.ledger.headers()), 1)
            self.assertEqual(self.judged[n:], [])

    def test_rebaseline_holds_the_code_to_the_header(self):
        # The pins and the objective's names are the latest header's: a
        # pin dropped, or OBJECTIVE shrunk or emptied by the code it runs,
        # is refused.
        self.freeze()
        self.touch()
        for gone in ("alpha", "hack/simlab/verdict.py"):
            pins = {k: v for k, v in self.pins().items() if k != gone}
            with self.assertRaisesRegex(Refused, f"^{gone} pinned by the latest header, not now: no rebaseline drops"):
                self.rebaseline(pins=pins)
        for objective_ in (tuple(k for k in ledger.OBJECTIVE if k != "alpha"), ()):
            with mock.patch.object(ledger, "OBJECTIVE", objective_), \
                    self.assertRaisesRegex(Refused, "OBJECTIVE leaves out .*alpha.*: no rebaseline shrinks it"):
                self.rebaseline()
        # A header from before headers kept the list holds every pin not a
        # file's: its constants as they were then.
        self.assertEqual(ledger.objective_of({"pins": {"spec_sha": "s", "guard_ratio": 1.1, "a/b.py": "x"}}),
                         ["guard_ratio", "spec_sha"])
        self.assertEqual(ledger.objective_of(self.ledger.header()), list(ledger.OBJECTIVE))
        self.assertEqual(len(self.ledger.headers()), 1)
        # A pin added is taken, recorded as added, compared with nothing;
        # and a pin added alone takes a rebaseline.
        with mock.patch.object(objective, "constants", lambda: {**real_constants(), "new_bound": 2.0}):
            pins = self.pins()
        head = self.rebaseline(pins=pins)
        self.assertEqual((head["changed"], head["added"]), (["git:hack/simlab", "hack/simlab/catalog.py"], ["new_bound"]))
        self.assertIn("git:hack/simlab, hack/simlab/catalog.py changed, new_bound added: re-scoring 0 done uses under "
                      "the code as it is", self.said)
        head = self.rebaseline(pins={**pins, "lib:new": "1.0"})
        self.assertEqual((head["changed"], head["added"]), ([], ["lib:new"]))
        self.assertIn("no pin changed, lib:new added: re-scoring 0 done uses under the code as it is", self.said)
        self.assertIn("added lib:new", bench.rebaselined(head))

    def test_rebaseline_committed(self):
        # The pinned files must be HEAD's, whose commit the header records:
        # a change not committed, staged or not, or a pinned file git
        # doesn't track, is refused.
        self.freeze()
        self.assertEqual(self.ledger.header()["commit"], git(self.repo, "rev-parse", "HEAD"))
        self.touch(commit=False)
        with self.assertRaisesRegex(Refused, "^git:hack/simlab, hack/simlab/catalog.py differ from HEAD: commit the "
                                             "pinned files"):
            self.rebaseline()
        git(self.repo, "add", "-A")
        with self.assertRaisesRegex(Refused, "hack/simlab/catalog.py differ from HEAD"):
            self.rebaseline()
        git(self.repo, "rm", "-q", "--cached", "hack/simlab/catalog.py")
        git(self.repo, "commit", "-q", "-m", "untracked")
        with self.assertRaisesRegex(Refused, "hack/simlab/catalog.py differ from HEAD"):
            self.rebaseline()
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "tracked")
        head = self.rebaseline()
        self.assertEqual(head["commit"], git(self.repo, "rev-parse", "HEAD"))
        self.assertEqual(len(self.ledger.headers()), 2)

    def test_reference(self):
        # The reference fixture exercises every gate item, passing and
        # failing, every break kind an unranked arm_score gives, and every
        # waiver: the infeasible cell and pairs, defector_saturated, a base
        # that collapsed, a break Holm leaves uncounted; a pair missing, a
        # run without a verdict, the novel primary. Its judgements are the
        # same every time.
        got = cached_reference()
        self.assertEqual(got, real_reference())
        first = ["dev-good", "dev-bad", "dev-slow", "validation-bad", "test-good"]
        self.assertEqual(list(got), first + ["dev-verdicts", "dev-breaks", "dev-tie", "dev-near", "dev-alpha",
                                             "dev-alpha-tie", "dev-margins", "validation-holm", "dev-unjudged",
                                             "dev-hits-absent", "validation-unjudged", "dev-controllers",
                                             "dev-controllers-swapped", "dev-controller-names",
                                             "dev-controllers-media", "dev-media-trees", "dev-controllers-lacking"])
        items = ["primary", "collapsed", *lab.GUARDRAILS, "wire/useful"]
        judged = {n: g["judgement"] for n, g in got.items()}
        for n in ("dev-good", "test-good"):
            self.assertEqual(judged[n]["items"], [[i, True] for i in items], n)
            self.assertTrue(judged[n]["passed"])
        for n in ("dev-bad", "validation-bad"):
            self.assertEqual(judged[n]["items"], [[i, False] for i in items], n)
        # The bound alone fails the slow arm's primary.
        slow = judged["dev-slow"]
        self.assertEqual([i for i, ok in slow["items"] if not ok], ["primary"])
        self.assertGreaterEqual(slow["primary"]["hi"], objective.PRIMARY_BOUND)
        self.assertEqual((slow["primary"]["missing"], slow["primary"]["collapse_p"] >= objective.ALPHA), (0, True))
        self.assertEqual({b["kind"] for b in judged["dev-bad"]["breaks"]}, {"collapsed", "worse", "guard", "below_one"})
        self.assertEqual({(b["cell"], b["counted"]) for b in judged["validation-bad"]["breaks"]
                          if b["kind"] == "collapsed"}, {("collapse-strong", True), ("collapse-weak", False)})
        self.assertTrue(all(b["counted"] for b in judged["dev-bad"]["breaks"]))
        for n in first:
            g = got[n]
            self.assertEqual([(w["cell"], w["kind"]) for w in g["waivers"]], [("saturated", "defector_saturated")], n)
            p = g["judgement"]["primary"]
            # The infeasible cell out, the media cell's two pairs under the
            # threshold dropped.
            self.assertEqual((p["cells"], p["dropped"]), (6, 2), n)
        self.assertEqual(judged["dev-bad"]["primary"]["missing"], 1)
        self.assertGreater(judged["dev-good"]["primary"]["base_collapsed"], 0)
        self.assertNotIn("join_p90_ms", {b["metric"] for b in judged["dev-good"]["breaks"]})
        self.assertEqual((judged["test-good"]["novel"]["cells"], judged["dev-good"]["novel"]), (2, None))
        # The threshold cases sit where their cells say: a collapse break
        # in each verdict cell whose probe collapsed, and none in the others.
        collapsed = {n for n, c in REFERENCE_VERDICTS.items()
                     if c and n not in ("healthy", "collapsed") and not n.startswith(("hits-", "absent-"))}
        self.assertEqual({b["cell"] for b in judged["dev-verdicts"]["breaks"]}, {f"verdict-{n}" for n in collapsed})
        self.assertTrue(all(b["kind"] == "collapsed" for b in judged["dev-verdicts"]["breaks"]))
        self.assertEqual([(b["cell"], b["kind"], b["metric"]) for b in judged["dev-breaks"]["breaks"]],
                         [("guard-ties", "guard", "caught_up_p90_ms"), ("guard-ties", "guard", "rejoin_first_p90_ms"),
                          ("guard-near", "worse", "delivery"), ("guard-near", "below_one", "defector_gain"),
                          ("noisy", "collapsed", "collapsed")])
        self.assertEqual([(w["cell"], w["kind"]) for w in got["dev-breaks"]["waivers"]],
                         [("sat-tie", "defector_saturated")])
        tie, near = judged["dev-tie"], judged["dev-near"]
        self.assertEqual((tie["primary"]["hi"], tie["primary"]["passed"], tie["wire"], tie["items"][-1]),
                         (1.0, False, 1.02, ["wire/useful", True]))
        self.assertTrue(near["primary"]["passed"])
        self.assertTrue(0.99 <= near["primary"]["hi"] < 1 and 0.05 <= near["primary"]["collapse_p"] < 0.06)
        self.assertEqual((near["wire"], near["items"][-1]), (1.025, ["wire/useful", False]))
        alpha = judged["dev-alpha"]["primary"]
        self.assertTrue(0.04 <= alpha["collapse_p"] < 0.05 and alpha["hi"] < 1 and not alpha["passed"])
        alpha = judged["dev-alpha-tie"]["primary"]
        self.assertEqual((alpha["collapse_p"], alpha["passed"]), (0.05, True))
        self.assertEqual(judged["dev-margins"]["primary"]["dropped"], 1)
        self.assertEqual([(b["cell"], b["metric"], b["p"], b["counted"]) for b in judged["validation-holm"]["breaks"]],
                         [("holm-tie", "delivery", 0.01, True)])
        # Runs without a verdict: an unjudged break in each cell holding
        # one, the collapsed item failing on them and their pairs missing
        # from the primary; hits 0 over a span collapses the arm's run,
        # hits -1 (another controller's) doesn't.
        unjudged = judged["dev-unjudged"]
        self.assertEqual([(b["cell"], b["kind"], b["x"], b["counted"]) for b in unjudged["breaks"]],
                         [("unjudged", "unjudged", 2.0, True), ("media-unjudged", "unjudged", 1.0, True)])
        self.assertEqual([i for i, ok in unjudged["items"] if not ok], ["primary", "collapsed"])
        self.assertEqual((unjudged["primary"]["missing"], unjudged["primary"]["collapsed"]), (3, 4))
        # A series without hits is read as none in every second: the arm's
        # run of one doesn't collapse.
        self.assertEqual((judged["dev-hits-absent"]["breaks"], judged["dev-hits-absent"]["passed"]), ([], True))
        # Holm's families are a break rule and metric each: the unjudged
        # break (p 0) counts, and the collapsed break beside it is tested
        # in its own family at alpha / 2, which it misses.
        held = judged["validation-unjudged"]
        self.assertEqual([(b["cell"], b["kind"], b["counted"]) for b in held["breaks"]],
                         [("unjudged", "unjudged", True), ("verdict-streak-8-at-startup", "collapsed", False)])
        streak = held["breaks"][1]["p"]
        self.assertTrue(objective.ALPHA / 2 < streak <= objective.ALPHA, streak)
        self.assertEqual([i for i, ok in held["items"] if not ok], ["primary", "collapsed"])
        # Arms of different swarm controllers, their collapses counted by
        # outcome alone: the legacy base's runs collapsed on their trees
        # alone count for nothing (the arm's 5 of 8 against none break in
        # outcome-trees, and the base that never collapsed leaves the
        # arm's join guard standing in outcome-guard), both sides' on
        # delivery count (5 of each, no break), an arm's series without
        # hits collapse on each of the outcome's readings and at its
        # bounds, and a run without a verdict is unjudged.
        ctl = judged["dev-controllers"]
        self.assertEqual([(b["cell"], b["kind"], b["metric"]) for b in ctl["breaks"]],
                         [("outcome-trees", "collapsed", "collapsed"), ("outcome-guard", "guard", "join_p90_ms"),
                          ("outcome-lag-over-high", "collapsed", "collapsed"),
                          ("outcome-floor-over", "collapsed", "collapsed"),
                          ("outcome-streak-8-at-startup", "collapsed", "collapsed"),
                          ("outcome-unjudged", "unjudged", "collapsed")])
        self.assertEqual((ctl["primary"]["collapsed"], ctl["primary"]["base_collapsed"], ctl["primary"]["missing"]),
                         (33, 5, 1))
        self.assertEqual(got["dev-controllers"]["waivers"], [])
        # The legacy arm against a base of another controller: its run
        # collapsed on its trees alone isn't counted (4 of 8, no break);
        # the same runs as one controller's, named unset, off and legacy,
        # are judged by the verdict (5 of 8, a break).
        swapped, names = judged["dev-controllers-swapped"], judged["dev-controller-names"]
        self.assertEqual((swapped["primary"]["collapsed"], swapped["breaks"]), (4, []))
        self.assertEqual((names["primary"]["collapsed"], [(b["cell"], b["kind"]) for b in names["breaks"]]),
                         (5, [("verdict-share-under", "collapsed")]))
        # A media cell's collapses over its kept pairs (two dropped) are
        # counted from the pairs, by the judgement's rule as arm_score's
        # are: the base's two runs collapsed on their trees alone count by
        # the verdict, and not by outcome.
        by_outcome, by_verdict = judged["dev-controllers-media"]["primary"], judged["dev-media-trees"]["primary"]
        self.assertEqual([(p["dropped"], p["missing"], p["collapsed"], p["base_collapsed"])
                          for p in (by_outcome, by_verdict)], [(2, 0, 0, 0), (2, 0, 0, 2)])
        # Runs whose verdict's seconds or startup the catalog lacks: by
        # outcome the two the verdict collapsed are unjudged, their pairs
        # missing from the primary, and the one it didn't collapse is a
        # run that didn't (the collapse test's 6 seeds).
        lacking = judged["dev-controllers-lacking"]
        self.assertEqual([(b["cell"], b["kind"], b["x"], b["n"]) for b in lacking["breaks"]],
                         [("outcome-lacking", "unjudged", 2.0, 6)])
        self.assertEqual((lacking["primary"]["missing"], lacking["primary"]["collapsed"]), (2, 0))
        fx = json.loads(objective.REFERENCE.read_text())
        self.assertEqual({j["name"]: sorted(j.get("settings", {})) for j in fx["judgements"] if "settings" in j},
                         {"dev-controllers": ["arm"], "dev-controllers-swapped": ["base"],
                          "dev-controller-names": ["arm", "base"], "dev-controllers-media": ["arm"],
                          "dev-controllers-lacking": ["arm"]})
        self.assertEqual(fx["lacks"], {"pull": {"outcome-lacking": {"1": "seconds", "2": "seconds", "3": "startup"}}})

    def test_reference_outcome(self):
        # The fixture's catalog holds each run's verdict as an index writes
        # it, and outcome_collapsed_of reads every series shape as
        # verdict.collapsed reads its verdict with no second's trees; a
        # run whose seconds or startup the catalog lacks (the fixture's
        # `lacks`) has no row where its verdict collapsed, and one that
        # says it didn't collapse where its verdict didn't.
        fx = json.loads(objective.REFERENCE.read_text())
        made = objective.reference_judged(fx)
        want = {}
        for name, v in made.items():
            healthy = [not (d or h or r) for d, h, r in zip(v["deliv_bad"], v["lag_high"], v["lag_rise"])]
            want[name] = objective.verdict.collapsed({**v, "healthy": healthy})
        self.assertEqual({n for n in want if want[n] != REFERENCE_VERDICTS[n]}, {"share-under", "hits-zero"})
        shape = {f"{arm}/{cell}/{seed}": run[0] for arm, cells in fx["runs"].items() for cell, runs in cells.items()
                 for seed, run in runs.items()}
        with tempfile.TemporaryDirectory() as tmp:
            db = Path(tmp) / "reference.duckdb"
            objective.store_host.duck(objective.reference_sql(fx, made), db=db, out=None)
            with mock.patch.object(scoring, "SCORE_DB", db):
                got = scoring.query("SELECT o.k, o.collapsed AS outcome, v.collapsed AS verdict, v.startup_s FROM "
                                    "outcome_collapsed_of((SELECT list({'k': k}) FROM jobs)) o JOIN verdicts v USING (k);")
        lacks = {f"{arm}/{cell}/{seed}": what for arm, cells in fx["lacks"].items() for cell, runs in cells.items()
                 for seed, what in runs.items()}
        self.assertEqual({(what, REFERENCE_VERDICTS[shape[k]]) for k, what in lacks.items()},
                         {("seconds", True), ("seconds", False), ("startup", True)})
        self.assertEqual({r["k"] for r in got}, {k for k, s in shape.items() if s is not None
                                                 and not (k in lacks and REFERENCE_VERDICTS[s])})
        for r in got:
            startup = None if lacks.get(r["k"]) == "startup" else objective.verdict.run_startup(made[shape[r["k"]]])
            self.assertEqual((r["outcome"], r["verdict"], r["startup_s"]),
                             (False if r["k"] in lacks else want[shape[r["k"]]], REFERENCE_VERDICTS[shape[r["k"]]],
                              startup), r["k"])
        with self.assertRaisesRegex(ValueError, "pull/outcome-lacking/1 lacks 'hits': seconds or startup"):
            objective.reference_sql({**fx, "lacks": {"pull": {"outcome-lacking": {"1": "hits"}}}}, made)

    def test_reference_verdicts(self):
        # Each run's verdict is computed: verdict.py judges its series
        # shape, and a change to the verdict's thresholds moves them.
        fx = json.loads(objective.REFERENCE.read_text())
        self.assertEqual(objective.reference_verdicts(fx), REFERENCE_VERDICTS)
        with mock.patch.object(objective.verdict, "COLLAPSED_SECS", 7):
            self.assertTrue(objective.reference_verdicts(fx)["streak-7"])
        with mock.patch.object(objective.verdict, "LAG_SLOPE", 49):
            self.assertTrue(objective.reference_verdicts(fx)["slope-under"])
        s = objective.series_of({"viewers": 2, "set": [["lag", 1, 3, [7, 8]], ["hits", 0, 1, 5]],
                                 "ramp": [["frames", 2, 4, 10, 3]], "secs": 5})
        self.assertEqual((s["lag"], s["hits"], s["frames"][1]),
                         ([[100, 7, 7, 100, 100], [100, 8, 8, 100, 100]], [5, 200, 200, 200, 200],
                          [100, 100, 10, 13, 100]))
        self.assertNotIn("hits", objective.series_of({"hits": False, "secs": 5}))

    def test_mutants_apply(self):
        # Every mutant of the mutation check names text its file holds
        # once, in a tree the check copies; every mutant listed equivalent
        # is one.
        sys.path.insert(0, str(HERE))
        try:
            import mutate_reference
        finally:
            sys.path.remove(str(HERE))
        labels = set()
        for label, path, old, new in mutate_reference.mutants():
            self.assertNotIn(label, labels)
            labels.add(label)
            self.assertEqual((objective.ROOT / path).read_text().count(old), 1, label)
            self.assertNotEqual(old, new, label)
            self.assertTrue(any(path == t or path.startswith(t + "/") for t in objective.TREES), label)
        self.assertLessEqual(set(mutate_reference.EQUIVALENT), labels)

    def test_rebaseline_reference_differs(self):
        # A change that moves the reference's judgements is refused, with
        # no use to re-score: the fixture's data, the pair margins'
        # model, the collapse test.
        self.freeze()
        self.reference.stop()
        self.score.stop()
        key = objective.REFERENCE_PIN
        saved = self.paths[key].read_text()
        fx = json.loads(saved)
        fx["runs"]["slow"]["even"]["1"][1] *= 3
        self.paths[key].write_text(json.dumps(fx))
        git(self.repo, "commit", "-q", "-am", "the fixture changed")
        with self.assertRaisesRegex(Refused, r"reference fixture isn't judged as the latest header recorded.*"
                                             r"dev-slow: [^;]*judgement\.primary\.ratio"):
            self.rebaseline()
        self.paths[key].write_text(saved)
        git(self.repo, "commit", "-q", "-am", "the fixture as it was")
        self.touch()
        with mock.patch.dict(feasibility.WIRE_PER_USEFUL, {"tcp": 1.5}), \
                self.assertRaisesRegex(Refused, r"dev-good: [^;]*judgement\.primary\.ratio"):
            self.rebaseline()
        with mock.patch.object(objective, "rise_p", return_value=1.0), \
                self.assertRaisesRegex(Refused, r"dev-bad: [^;]*judgement\.primary\.collapse_p"):
            self.rebaseline()
        self.assertEqual(len(self.ledger.headers()), 1)
        # As it was: taken.
        self.assertEqual(self.rebaseline()["reference"], self.ledger.headers()[0]["reference"])

    def test_rebaseline_legacy_header(self):
        # A header from before headers recorded the reference: the next
        # rebaseline records the first, comparing none, and never says it
        # judged as recorded; the pins it lacks are added, not changed.
        legacy = {k: v for k, v in self.pins().items()
                  if k not in objective.constants() or k in ("guard_ratio", "saturated_windows")}
        with self.ledger.lock():
            self.ledger.freeze(legacy, commit=git(self.repo, "rev-parse", "HEAD"))
        self.touch()
        head = self.rebaseline()
        self.assertEqual(head["reference"], cached_reference(self.paths[objective.REFERENCE_PIN]))
        self.assertEqual(head["added"], sorted(set(self.pins()) - set(legacy)))
        self.assertIn("alpha", head["added"])
        self.assertEqual(head["changed"], ["git:hack/simlab", "hack/simlab/catalog.py"])
        self.assertEqual(head["reference_added"], [])
        self.assertTrue(any("records no reference judgements" in s for s in self.said))
        self.assertFalse(any("judged as recorded" in s for s in self.said))
        # A header that records no commit has no code to judge the change.
        with self.ledger.lock():
            self.ledger.append({**self.ledger.header(), "commit": None})
        self.touch("hack/simlab/verdict.py")
        with self.assertRaisesRegex(Refused, "records no commit"):
            self.rebaseline()

    def lenient(self):
        """The code as it is's rules made to take any change: a change to
        ledger.py that lets the objective move."""
        return mock.patch.object(ledger, "rebaselinable", side_effect=lambda L, pins: (
            L.header(), ledger.pins_changed(L.header()["pins"], pins), []))

    def test_rebaseline_at_the_header_commit(self):
        # The header's commit's code decides, in a detached worktree of it,
        # removed after: the code as it is letting the objective move, or
        # hiding a reference judgement that moved, is refused there.
        self.at_commit.stop()
        self.freeze()
        commit = self.ledger.header()["commit"]
        self.touch()
        with self.lenient(), mock.patch.object(objective, "WIRE_BOUND", 1.5), \
                self.assertRaisesRegex(Refused, "^wire_bound changed: the objective itself"):
            self.rebaseline()
        moved = json.loads(json.dumps(self.ledger.header()["reference"]))
        moved["dev-slow"]["judgement"]["primary"]["ratio"] += 0.01
        with mock.patch.object(ledger, "reference_differences", return_value=[]), \
                mock.patch.object(objective, "reference", return_value=moved), \
                self.assertRaisesRegex(Refused, r"reference fixture isn't judged as the latest header recorded.*"
                                                r"dev-slow: judgement\.primary\.ratio"):
            self.rebaseline()
        self.assertEqual(len(self.ledger.headers()), 1)
        head = self.rebaseline()
        self.assertEqual((head["changed"], head["added"], head["reference_added"]),
                         (["git:hack/simlab", "hack/simlab/catalog.py"], [], []))
        self.assertIn(f"judging the reference fixture and re-scoring 0 done uses at the header's commit {commit[:12]}",
                      self.said)
        self.assertFalse(any("predates" in s for s in self.said))
        self.assertEqual(git(self.repo, "worktree", "list", "--porcelain").count("worktree "), 1)

    def bench_at(self, commit=None):
        """This test's checkout's bench made `commit`'s (git archive), or
        this checkout's tracked files' (None), and committed."""
        to = self.repo / "hack" / "controller-bench"
        shutil.rmtree(to)
        if commit:
            tar = subprocess.run(["git", "-C", str(objective.ROOT), "archive", commit, "hack/controller-bench"],
                                 check=True, capture_output=True).stdout
            subprocess.run(["tar", "-x", "-C", str(self.repo)], input=tar, check=True)
        else:
            for f in git(HERE.parent, "ls-files").splitlines():
                (to / f).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(HERE.parent / f, to / f)
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", f"the bench at {commit or 'this checkout'}")

    def test_rebaseline_legacy_commit(self):
        # A header whose commit predates rebaseline_side.py (the ledger's
        # latest, rebaselined at LEGACY, with the fixture's first five
        # judgements and no tree or library pin): its modules decide under
        # this checkout's rebaseline_side.py. They hold the change to its
        # rules, and record the pins and judgements added since as added,
        # compared with nothing.
        self.at_commit.stop()
        self.bench_at(LEGACY)
        pins, commit = self.pins(), git(self.repo, "rev-parse", "HEAD")
        first = dict(list(cached_reference().items())[:5])
        with self.ledger.lock():
            self.ledger.freeze({k: v for k, v in pins.items() if not k.startswith(("git:", "lib:"))},
                               objective=list(ledger.OBJECTIVE), commit=commit, reference=first)
        self.bench_at()
        with self.lenient(), mock.patch.object(objective, "WIRE_BOUND", 1.5), \
                self.assertRaisesRegex(Refused, "^wire_bound changed: the objective itself"):
            self.rebaseline()
        self.assertIn(f"{commit[:12]} predates rebaseline_side.py: its modules run under this checkout's", self.said)
        head = self.rebaseline()
        now, added = self.pins(), sorted(list(cached_reference())[5:])
        self.assertEqual(head["added"], sorted(k for k in now if k.startswith(("git:", "lib:"))))
        self.assertIn("git:hack/controller-bench", head["added"])
        self.assertEqual(head["changed"], sorted(k for k, v in pins.items()
                                                 if not k.startswith(("git:", "lib:")) and now[k] != v))
        self.assertIn("hack/controller-bench/tests/testdata/reference.json", head["changed"])
        self.assertEqual((head["reference"], head["reference_added"]), (cached_reference(), added))
        self.assertIn(f"the reference judged as recorded (5 judgements); {', '.join(added)} added, compared with "
                      "nothing", self.said)
        self.assertEqual(self.ledger.header(), head)
        self.assertEqual(git(self.repo, "worktree", "list", "--porcelain").count("worktree "), 1)

    def test_rebaseline_reference_added(self):
        # Judgements the latest header lacks are recorded as added,
        # compared with nothing; those it has are compared.
        self.freeze()
        head = self.ledger.header()
        some = dict(list(head["reference"].items())[:5])
        with self.ledger.lock():
            self.ledger.append({**head, "reference": some})
        self.touch()
        got = self.rebaseline()
        self.assertEqual(got["reference_added"], list(head["reference"])[5:])
        self.assertEqual(got["reference"], head["reference"])
        self.assertIn("the reference judged as recorded (5 judgements); " + ", ".join(list(head["reference"])[5:])
                      + " added, compared with nothing", self.said)
        self.assertIn("; reference judgements added " + ", ".join(list(head["reference"])[5:]) + "; re-scored none",
                      bench.rebaselined(got))

    def test_rebaseline_refusals(self):
        with self.assertRaisesRegex(Refused, "isn't frozen"):
            self.rebaseline()
        self.freeze()
        self.use()
        self.touch()
        with self.assertRaisesRegex(Refused, "--reason"):
            self.rebaseline(" ")
        # A use running (its line started) holds it off: its score would be
        # the code's before.
        with self.ledger.lock():
            started = self.ledger.charge("dev-core", {"lane": "lane-b", "arms": self.arms(), "pins": self.pins()})
        with self.assertRaisesRegex(Refused, "dev-core-02 started"):
            self.rebaseline()
        with self.ledger.lock():
            self.ledger.update(started["n"], {"status": "failed", "reason": "killed"})
        # A finished use whose sides weren't kept can't be re-scored: named,
        # nothing written.
        kept = self.ledger.root / "scored" / "dev-core-01.json"
        saved = kept.read_bytes()
        kept.unlink()
        with self.assertRaisesRegex(Refused, "dev-core-01 kept no sides"):
            self.rebaseline()
        kept.write_bytes(saved)
        self.assertEqual(len(self.ledger.headers()), 1)

    def test_rebaseline_rows_gone(self):
        # A use whose rows left the shared lake (pruned) is unverified: its
        # recorded verdict stands and it blocks nothing, the reference
        # showing the scoring unchanged. Every use whose rows remain must
        # still re-score as it recorded.
        self.freeze()
        self.use()
        self.use("validation")
        self.use(only=["star-3-10"], seeds=[7001])
        self.touch()

        def gone(sides):
            # dev-core-01's rows, by its kept sides: 3 of its jobs gone.
            return 3 if json.dumps(ledger.sides_json(sides)) == json.dumps(self.kept("dev-core-01")) else 0
        head = self.rebaseline(side_effect=gone)
        self.assertEqual((head["rescored"], head["unverified"]), (["validation-01", "dev-core-02"], ["dev-core-01"]))
        self.assertTrue(any("dev-core-01" in s and "unverified" in s for s in self.said))
        self.assertEqual(self.ledger.entry("dev-core-01")["passed"], True)
        # One whose rows remain and re-scores otherwise still refuses it.
        self.touch("hack/simlab/verdict.py")
        self.ratio = 0.95
        with self.assertRaises(Refused) as got:
            self.rebaseline(side_effect=gone)
        self.assertIn("validation-01 cand: primary point", str(got.exception))
        self.assertIn("dev-core-02 cand: primary point", str(got.exception))
        self.assertNotIn("dev-core-01", str(got.exception))
        self.assertEqual(len(self.ledger.headers()), 2)

    def test_rebaseline_held_errors_private(self):
        # A held use's re-score that fails, however it fails, is told by its
        # id and the error's kind alone, never a cell or a number, and with
        # no traceback; a DEV use's is told whole.
        self.freeze()
        self.use()
        self.use("validation")
        self.touch()
        secrets = ("val-chain-tcp", "7123", "37%")
        for error in (ValueError("val-chain-tcp: its hostile draws cut an honest viewer off in 37% of them"),
                      Refused("val-chain-tcp, seed 7123: its rows are another run's"), KeyError("val-chain-tcp"),
                      SystemExit("no rows of val-chain-tcp at 7123")):
            def score(cells, base, arm, split, *args, error=error, **kw):
                if split == "validation":
                    raise error
                return self.fake_score(cells, base, arm, split, *args, **kw)
            with mock.patch.object(objective, "score", side_effect=score), self.assertRaises(Refused) as got:
                self.rebaseline()
            text = str(got.exception) + "\n".join(self.said)
            self.assertIn(f"validation-01: its re-score failed ({type(error).__name__})", text)
            for secret in secrets:
                self.assertNotIn(secret, text, error)
            self.assertTrue(got.exception.__context__ is None or got.exception.__suppress_context__)
        def died(cells, base, arm, split, *args, **kw):
            if split == "dev":
                raise RuntimeError("star-3-10 died at 7001")
            return self.fake_score(cells, base, arm, split, *args, **kw)
        with mock.patch.object(objective, "score", side_effect=died), \
                self.assertRaisesRegex(Refused, r"dev-core-01: its re-score failed "
                                                r"\(RuntimeError: star-3-10 died at 7001\)"):
            self.rebaseline()
        # The private catalog's index failing: its kind alone.
        from simlab import suite as lab_suite

        def catalog():
            if os.environ.get("SIM_DB_ROOT") == str(self.ledger.sim_db):
                raise SystemExit("val-chain-tcp at 7123: no such flush")
            return mock.Mock(**{"unjudged_lines.return_value": []})
        with mock.patch.object(lab_suite, "catalog", side_effect=catalog), \
                mock.patch.object(ledger, "rows_gone", return_value=0), self.assertRaises(Refused) as got:
            ledger.rebaseline(self.ledger, "a fix", pins=self.pins(), paths=self.paths, say=self.said.append)
        self.assertIn("the ledger's private catalog's index failed (SystemExit)", str(got.exception))
        for secret in secrets:
            self.assertNotIn(secret, str(got.exception))
        self.assertEqual(len(self.ledger.headers()), 1)

    def kept(self, uid):
        """Use `uid`'s kept sides, as JSON keeps them."""
        e = self.ledger.entry(uid)
        return self.ledger.kept(e)["sides"]

    def test_rebaseline_ledger_moved(self):
        # A use that ends while the rebaseline re-scores (uses refuse
        # meanwhile, but a resumed one, say) leaves nothing written.
        self.freeze()
        self.use()
        self.touch()

        def moved(sides):
            with self.ledger.lock():
                e = self.ledger.charge("dev-core", {"lane": "lane-b", "arms": self.arms(), "pins": self.pins()})
                self.ledger.update(e["n"], {"status": "done", "passed": True})
            return 0
        with self.assertRaisesRegex(Refused, "changed while"):
            self.rebaseline(side_effect=moved)
        self.assertEqual(len(self.ledger.headers()), 1)

    def test_status_and_command(self):
        # `bench.py rebaseline --reason` writes the header, and `status`
        # shows every one, and every use with its collapse rule.
        self.freeze()
        with mock.patch.object(ledger, "controller_rules", return_value=ControllerTest.RULES), \
                mock.patch.object(ledger, "build_key", side_effect=lambda sha: sha):
            self.use()
            self.use(arms=self.arms({"STRIMS_SIM_CONTROLLER": "pull"}))
        self.touch()
        out = io.StringIO()
        with mock.patch.object(objective, "PINNED", self.paths), \
                mock.patch.object(ledger, "Ledger", return_value=self.ledger), \
                mock.patch.object(ledger, "index"), mock.patch.object(ledger, "rows_gone", return_value=0), \
                contextlib.redirect_stdout(out):
            bench.main(["status"])
            self.assertIn("CHANGED since: git:hack/simlab, hack/simlab/catalog.py", out.getvalue())
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                bench.main(["rebaseline"])
            bench.main(["rebaseline", "--reason", "catalog.py's fix"])
            out.seek(0)
            out.truncate()
            bench.main(["status"])
        text = out.getvalue()
        first, head = self.ledger.headers()
        self.assertIn(f"frozen {first['time']} at {first['commit'][:12]}", text)
        self.assertIn(f"rebaselined {head['time']} at {head['commit'][:12]}: catalog.py's fix; changed "
                      "git:hack/simlab, hack/simlab/catalog.py; re-scored dev-core-01, dev-core-02", text)
        self.assertIn("every pin as the latest header has it", text)
        for uid, rule in (("dev-core-01", "verdict"), ("dev-core-02", "outcome")):
            self.assertRegex(text, rf"(?m)^{uid} .* done +lane-a +PASS +{rule} +base@")


# The judgement path run under an audit hook, in a process of its own: the
# bench's modules imported, the reference fixture judged, the catalog's
# loaders (hack/sim-db) loaded, as a rebaseline's re-score indexes; it
# prints every file opened or imported once the hook is set, and the
# modules loaded before it.
TRACE = r'''
import json, os, sys
from pathlib import Path

before = set(sys.modules)
seen = set()


def hook(event, args):
    if event == "open" and isinstance(args[0], (str, bytes, os.PathLike)):
        seen.add(os.path.realpath(os.fsdecode(args[0])))


sys.addaudithook(hook)
sys.path.insert(0, sys.argv[1])
import bench, ledger, objective, runner, view  # noqa: E401
from simlab import suite as lab

objective.reference()
lab.catalog()
files = {os.path.realpath(m.__file__) for n, m in list(sys.modules.items())
         if n not in before and getattr(m, "__file__", None)}
print(json.dumps(sorted(seen | files)))
'''


@functools.cache
def judgement_path():
    """(the checkout's files the judgement path reads or imports, by their
    path from its root; the distributions it imports from site-packages)."""
    with tempfile.TemporaryDirectory(prefix="controller-bench-trace-") as tmp:
        script = Path(tmp) / "trace.py"
        script.write_text(TRACE)
        got = subprocess.run([sys.executable, str(script), str(HERE.parent)], cwd=tmp, check=True,
                             capture_output=True, text=True)
    root = objective.ROOT.resolve()
    files, dists = set(), set()
    for p in map(Path, json.loads(got.stdout.splitlines()[-1])):
        if p.parent.name == "__pycache__":
            # A module loaded from its bytecode: its source's.
            p = p.parent.parent / (p.name.split(".")[0] + ".py")
        # A library's file first: hack/.venv, its site-packages among it,
        # may be the checkout's own.
        if "site-packages" in p.parts:
            top = p.parts[p.parts.index("site-packages") + 1]
            dists.add(re.split(r"[.-]", top.lstrip("_"))[0])
        elif p.is_relative_to(root):
            files.add(str(p.relative_to(root)))
    return files, dists


class JudgementPathTest(unittest.TestCase):
    """objective.TREES and LIBS, against the judgement path run under an
    audit hook (TRACE): every file of the checkout it reads or imports is
    under a pinned tree or is a pinned file, every pinned one is read, every
    library it imports beyond Python's own is pinned; and a change to any
    file it reads moves that tree's pin, and head_commit refuses it."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="controller-bench-path-"))
        self.addCleanup(shutil.rmtree, self.tmp)
        self.repo = self.tmp / "repo"
        self.paths = committed(self.repo, objective.PINNED)

    def covering(self, rel):
        return [t for t in objective.TREES if rel == t or rel.startswith(t + "/")]

    def test_derived(self):
        files, dists = judgement_path()
        self.assertTrue({"hack/simlab/sql/scoring.sql", "hack/sim-db/catalog.py", "crates/strims-wan/fields.toml",
                         "hack/meter-corpus/corpus_spec.py", "hack/controller-bench/tests/testdata/reference.json"}
                        <= files)
        self.assertEqual(sorted(f for f in files if not self.covering(f)), [])
        self.assertEqual(sorted(t for t in objective.TREES if not any(self.covering(f) == [t] for f in files)), [])
        self.assertEqual(sorted(dists), sorted(objective.LIBS))

    def test_a_change_to_any_file_moves_its_pin(self):
        files, _ = judgement_path()
        was = objective.pins(spec.SPEC_SHA, self.paths)
        self.assertEqual(ledger.head_commit(self.paths), git(self.repo, "rev-parse", "HEAD"))
        for rel in sorted(files):
            path = self.repo / rel
            saved = path.read_bytes()
            path.write_bytes(saved + b"\n")
            try:
                got = objective.pins(spec.SPEC_SHA, self.paths)
                moved = {k for k in got if got[k] != was[k]}
                self.assertLessEqual({f"git:{t}" for t in self.covering(rel)}, moved, rel)
                self.assertTrue(moved, rel)
                with self.assertRaisesRegex(Refused, "differ from HEAD"):
                    ledger.head_commit(self.paths)
            finally:
                path.write_bytes(saved)
        # A file git ignores moves nothing; its executable bit does.
        cache = self.repo / "hack" / "simlab" / "__pycache__"
        cache.mkdir(exist_ok=True)
        (cache / "x.pyc").write_bytes(b"\0")
        self.assertEqual(objective.pins(spec.SPEC_SHA, self.paths), was)
        script = self.repo / "hack" / "simlab" / "scoring.py"
        script.chmod(script.stat().st_mode | stat.S_IXUSR)
        self.assertNotEqual(objective.pins(spec.SPEC_SHA, self.paths)["git:hack/simlab"], was["git:hack/simlab"])


class RowsTest(unittest.TestCase):
    """rows_sides over a stand-in catalog: an experiment's arms, its jobs,
    local runs' by default (their labels tagged with their arm's settings),
    or a farm run's (`farm`)."""

    def setUp(self):
        from simlab import scoring

        flags_at_head(self)
        self.cell = spec.by_name(spec.DEV)["star-3-10"]
        self.arms = [{"name": "base", "ref": "main", "sha": "a" * 40, "env": {}},
                     {"name": "cand", "ref": "lane", "sha": "b" * 40, "env": {"STRIMS_SIM_EXP": "carried-meter"}}]
        self.seeds = [7001, 7002]
        self.local()
        for p in (mock.patch.object(scoring, "sides", side_effect=lambda exp, labels: self.side),
                  mock.patch.object(scoring, "query", side_effect=lambda sql: list(self.jobs.values()))):
            p.start()
            self.addCleanup(p.stop)

    def made(self, labels, origin):
        self.labels, self.jobs, self.side = labels, {}, {}
        for a in self.arms:
            label = labels[a["name"]]
            self.side[label] = {("star-3-10", s): (f"{label}:{s}", "src") for s in self.seeds}
            self.side[label][("halve-99-99", 7001)] = (f"{label}:other", "src")
            for s in self.seeds:
                env = (dict(self.cell["env"]) if origin == "suite" else
                       {**self.cell["env"], **a["env"], "STRIMS_SIM_SEED": str(s)})
                self.jobs[f"{label}:{s}"] = {"k": f"{label}:{s}", "test": self.cell["test"], "seed": s,
                                             "commit": a["sha"], "dirty": False, "env": env, "origin": origin,
                                             "stored_arm": label}

    def local(self):
        self.made({"base": "strims-sim-x", "cand": "strims-sim-x~" + ledger.env_tag(self.arms[1]["env"])}, "suite")

    def farm(self):
        self.made({"base": "base", "cand": "cand"}, "farm")

    def job(self, arm, seed):
        return self.jobs[f"{self.labels[arm]}:{seed}"]

    def sides(self, only=("star-3-10",), seeds=(7001, 7002)):
        return ledger.rows_sides("exp", self.labels, "dev-core", self.arms, None if only is None else list(only),
                                 None if seeds is None else list(seeds))

    def refused(self, why, **kw):
        with self.assertRaisesRegex(Refused, why):
            self.sides(**kw)

    def test_rows(self):
        for made in (self.local, self.farm):
            made()
            got = self.sides()
            self.assertEqual(sorted(got["cand"]), [("star-3-10", s) for s in self.seeds])
            self.assertEqual(sorted(got["base"]), [("star-3-10", s) for s in self.seeds])

    def test_refusals(self):
        job = self.job("cand", 7001)
        cell = self.cell["env"]
        without = {k: v for k, v in cell.items() if k != "STRIMS_SIM_HOSTILE"}
        for key, value, why in (("commit", "c" * 40, "ran cccc"), ("dirty", True, "dirty"),
                                ("test", "calibration_other", "isn't the cell's run"),
                                ("env", {**cell, "STRIMS_SIM_HOSTILE": "off"}, "STRIMS_SIM_HOSTILE"),
                                # A setting no arm declares, or one missing, is a job of another cell.
                                ("env", {**cell, "STRIMS_SIM_KNOWN_UPLINK": "full"}, "STRIMS_SIM_KNOWN_UPLINK"),
                                ("env", without, "STRIMS_SIM_HOSTILE"),
                                # A local job records its cell's settings alone.
                                ("env", {**cell, "STRIMS_SIM_EXP": "carried-meter"}, "STRIMS_SIM_EXP"),
                                # Its label's tag is its arm's settings.
                                ("stored_arm", "strims-sim-x", "its label's settings tag"),
                                ("stored_arm", "strims-sim-x~00000000", "its label's settings tag"),
                                ("origin", "testbed", "neither a local run's nor a farm run's")):
            saved = job[key]
            job[key] = value
            self.refused(why)
            job[key] = saved
        self.sides()
        base = self.job("base", 7002)
        base["stored_arm"] = "strims-sim-x~" + ledger.env_tag(self.arms[1]["env"])
        self.refused("its label's settings tag")
        base["stored_arm"] = self.labels["base"]
        self.labels["cand"] = "strims-sim-x~00000000"
        self.refused("tagged for other settings")
        self.local()
        self.side[self.labels["cand"]][("star-3-10", 7100)] = ("late", "src")
        self.refused("aren't dev-core's.*nothing is spent")
        # Every run of the plan, or nothing is charged: a crashed job's
        # missing row, or a plan the rows don't cover.
        self.local()
        del self.side[self.labels["cand"]][("star-3-10", 7002)]
        self.refused("cand ran 1 of the use's 2 runs, 1 missing; nothing is spent")
        self.local()
        self.refused("base ran 2 of the use's 3 runs, 1 missing", seeds=(7001, 7002, 7003))
        self.refused("base ran 2 of the use's 256 runs, 254 missing", only=None, seeds=None)
        with self.assertRaisesRegex(Refused, "takes no subset"):
            ledger.rows_sides("exp", self.labels, "dev-full", self.arms, ["star-3-10"], None)

    def test_farm_refusals(self):
        # A farm job records its cell's settings, its arm's over them and its
        # seed: exactly those.
        self.farm()
        job = self.job("cand", 7001)
        for change, why in ((lambda e: e.update(STRIMS_SIM_KNOWN_UPLINK="full"), "STRIMS_SIM_KNOWN_UPLINK"),
                            (lambda e: e.pop("STRIMS_SIM_EXP"), "STRIMS_SIM_EXP"),
                            (lambda e: e.update(STRIMS_SIM_EXP="other"), "STRIMS_SIM_EXP"),
                            (lambda e: e.update(STRIMS_SIM_SEED="7002"), "STRIMS_SIM_SEED"),
                            (lambda e: e.pop("STRIMS_SIM_SEED"), "STRIMS_SIM_SEED"),
                            (lambda e: e.pop("STRIMS_SIM_HOSTILE"), "STRIMS_SIM_HOSTILE")):
            saved = dict(job["env"])
            change(job["env"])
            self.refused(why)
            job["env"] = saved
        self.sides()
        # The base's can't hold the arm's knob.
        self.job("base", 7002)["env"]["STRIMS_SIM_EXP"] = "carried-meter"
        self.refused(r"base's job at star-3-10, seed 7002 isn't the cell's run \(STRIMS_SIM_EXP\)")

    def test_farm_reused_rows(self):
        # The farm took the job's row from an earlier run at another commit
        # of the same key (a binary of the same bytes): the catalog records
        # that run's commit, and the farm's index a line of the key at the
        # arm's (the line the farm copied for it). Its arm's, as the farm
        # takes it; without that line, or dirty, or a local job, it isn't.
        self.farm()
        job = self.job("base", 7001)
        job["commit"] = "c" * 40
        job["farm_commits"] = ["c" * 40, "a" * 40]
        self.sides()
        for key, value in (("farm_commits", ["c" * 40]), ("farm_commits", None), ("farm_commits", ["b" * 40]),
                           ("dirty", True), ("origin", "suite")):
            saved = job[key]
            job[key] = value
            self.refused(r"base's job at star-3-10, seed 7001 ran cccccccccccc.*not aaaaaaaaaaaa")
            job[key] = saved
        self.sides()
        self.assertTrue(ledger.arms_job({"dirty": False, "commit": "a" * 40, "origin": "suite"}, "a" * 40))

    def test_several_experiments(self):
        # Runs written an arm each are an experiment an arm: each label is
        # taken from the one that holds it, never from two.
        from simlab import scoring

        self.farm()
        whole = dict(self.side)
        held = {"e1": {"base": whole["base"]}, "e2": {"cand": whole["cand"]}}
        with mock.patch.object(scoring, "sides",
                               side_effect=lambda exp, labels: {k: v for k, v in held[exp].items() if k in labels}):
            got = ledger.rows_sides(["e1", "e2"], self.labels, "dev-core", self.arms, ["star-3-10"], [7001, 7002])
            self.assertEqual({n: sorted(s) for n, s in got.items()},
                             {"base": [("star-3-10", 7001), ("star-3-10", 7002)],
                              "cand": [("star-3-10", 7001), ("star-3-10", 7002)]})
            held["e2"]["base"] = whole["base"]
            with self.assertRaisesRegex(Refused, "e1 and e2 both hold arm base"):
                ledger.rows_sides(["e1", "e2"], self.labels, "dev-core", self.arms, ["star-3-10"], [7001, 7002])
            del held["e2"]["base"]
            with self.assertRaisesRegex(Refused, "cand ran 0 of the use's 2 runs"):
                ledger.rows_sides(["e1"], self.labels, "dev-core", self.arms, ["star-3-10"], [7001, 7002])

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

    def test_same_rows_refused(self):
        # Two arms of the same settings whose commits are one build run the
        # same binary alike, their rows the same rows: refused before
        # anything is charged, both named, in every kind. The same commit
        # with other settings, or the same settings at another build, are
        # two arms.
        head = lab.git("rev-parse", "HEAD")
        base = {"name": "base", "ref": "HEAD", "sha": head, "env": {}}
        why = rf"^base and cand are one build of strims-sim \({head[:12]}, {head[:12]}\) with the same settings: .*" \
              r"; nothing is spent$"
        for env in ({}, {"STRIMS_SIM_EXP": "carried-meter"}):
            for kind in spec.KINDS:
                with self.assertRaisesRegex(Refused, why):
                    ledger.check_arms(kind, [{**base, "env": env}, {**base, "name": "cand", "env": dict(env)}])
        for kind in spec.KINDS:
            ledger.check_arms(kind, [base, {**base, "name": "cand", "env": {"STRIMS_SIM_EXP": "carried-meter"}}])
        with mock.patch.object(ledger, "build_key", side_effect=lambda sha: {"a" * 40: "k1", "c" * 40: "k1"}.get(sha)):
            same = {**self.arms[0], "name": "cand", "sha": "c" * 40}
            with self.assertRaisesRegex(Refused, "base and cand are one build"):
                ledger.check_arms("dev-core", [self.arms[0], same])
            ledger.check_arms("dev-core", [self.arms[0], {**same, "sha": "b" * 40}])
            # Of a diagnostic use's arms, any two.
            with self.assertRaisesRegex(Refused, "base and diag are one build"):
                ledger.check_arms("dev-core", [self.arms[0], self.arms[1], {**same, "name": "diag"}])
        # bench.py's `use --exp` (rows_sides) refuses them as preflight does.
        with self.assertRaisesRegex(Refused, "one build.*nothing is spent"):
            ledger.rows_sides("exp", self.labels, "dev-core", [base, {**base, "name": "cand"}], ["star-3-10"],
                              [7001, 7002])

    def test_arm_over_a_cell_setting_refused(self):
        # No arm sets what a cell of any split sets: an honest arm would run
        # VALIDATION and TEST without the mix, another uplink their cells
        # on DEV's. DEV sets COMPETE alone of these, the corpus's cells
        # CORPUS_SEED_UP_MBIT.
        for key, value in (("STRIMS_SIM_HOSTILE", "off"), ("STRIMS_SIM_COMPETE", "seed@1:2"),
                           ("STRIMS_SIM_CORPUS_SEED_UP_MBIT", "16"), ("STRIMS_SIM_VIEWER_UP_MBIT", "4")):
            for i in (0, 1):
                arms = [dict(a, env={**a["env"]}) for a in self.arms]
                arms[i]["env"][key] = value
                for kind in spec.KINDS:
                    with self.assertRaisesRegex(Refused, f"{arms[i]['name']} sets {key}, which cells set"):
                        ledger.check_arms(kind, arms)
                for made in (self.local, self.farm):
                    made()
                    with self.assertRaisesRegex(Refused, f"sets {key}.*nothing is spent"):
                        ledger.rows_sides("exp", self.labels, "dev-core", arms, ["star-3-10"], [7001, 7002])
        ledger.check_arms("validation", self.arms)

    def test_env_wrong(self):
        self.assertEqual(ledger.env_wrong({"A": "1"}, {"A": "1"}, {"C": "x"}, "suite", 1), [])
        self.assertEqual(ledger.env_wrong({"A": "1", "B": "2"}, {"A": "1"}, {}, "suite", 1), ["B"])
        self.assertEqual(ledger.env_wrong({}, {"A": "1"}, {}, "suite", 1), ["A"])
        self.assertEqual(ledger.env_wrong({"A": "2"}, {"A": "1"}, {}, "suite", 1), ["A"])
        self.assertEqual(ledger.env_wrong({"A": "1", "C": "x", "STRIMS_SIM_SEED": "5"}, {"A": "1"}, {"C": "x"}, "farm",
                                          5), [])
        self.assertEqual(ledger.env_wrong({"A": "1", "C": "x"}, {"A": "1"}, {"C": "x"}, "farm", 5),
                         ["STRIMS_SIM_SEED"])
        self.assertEqual(ledger.env_wrong({"A": "1", "STRIMS_SIM_SEED": "5"}, {"A": "1"}, {"C": "x"}, "farm", 5),
                         ["C"])
        # A local job's topology is the path of the file named for its text.
        key, text = spec.FILE_KNOBS[0], "link 0 1\n"
        cell = {key: text}
        self.assertEqual(ledger.env_wrong({key: f"/x/files/{ledger.file_name(key, text)}"}, cell, {}, "suite", 1), [])
        self.assertEqual(ledger.env_wrong({key: f"/x/files/{ledger.file_name(key, 'link 0 2')}"}, cell, {}, "suite",
                                          1), [key])
        self.assertEqual(ledger.env_wrong({key: text}, cell, {}, "suite", 1), [key])
        self.assertFalse(ledger.label_wrong("strims-sim-x", {"env": {}}))
        self.assertTrue(ledger.label_wrong("strims-sim-x~" + ledger.env_tag({"A": "1"}), {"env": {}}))
        self.assertFalse(ledger.label_wrong("strims-sim-x~" + ledger.env_tag({"A": "1"}), {"env": {"A": "1"}}))
        self.assertTrue(ledger.label_wrong("strims-sim-x", {"env": {"A": "1"}}))


class RunnerTest(unittest.TestCase):
    """runner.py's pieces that run no sim (tests/test_runner.py runs sims)."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="controller-bench-"))
        self.addCleanup(shutil.rmtree, self.tmp)
        flags_at_head(self)

    def test_seeds_and_where(self):
        self.assertEqual(runner.parse_seeds("7001-7003,7010"), [7001, 7002, 7003, 7010])
        with self.assertRaises(Refused):
            runner.parse_seeds("a-b")
        self.assertEqual((runner.default_where("dev-core"), runner.default_where("validation")), ("local", "farm"))
        # A subset of a kind that takes none is refused before anything is
        # built or charged.
        led = ledger.Ledger(self.tmp / "controller-bench")
        with led.lock():
            led.freeze(objective.pins(spec.SPEC_SHA))
        arms = [{"name": "base", "ref": "main", "sha": "a" * 40, "env": {}},
                {"name": "cand", "ref": "main", "sha": "a" * 40, "env": {"STRIMS_SIM_EXP": "carried-meter"}}]
        with mock.patch.object(runner, "Local", side_effect=AssertionError("built")):
            with self.assertRaisesRegex(Refused, "takes no subset"):
                runner.use(led, "dev-full", "lane", arms, "note", only=["star-3-10"])
        self.assertEqual(led.entries(), [])

    def test_held_index_stays_private(self):
        # A held use's index is of the ledger's sim-db/, a lake other than
        # the main checkout's: its verdicts are that lake's own, so no index
        # makes a checkout's private copy (catalog.made_private) of them.
        from simlab import catalog

        with runner.cache_root(self.tmp / "controller-bench" / "sim-db"):
            self.assertEqual(catalog.store_host.cache_root(), self.tmp / "controller-bench" / "sim-db")
            self.assertIsNone(catalog.main_key()[0])
            self.assertEqual(catalog.owns({"verdict_version": "other", "scoring_version": "other"}),
                             {"verdicts": True, "scoring": True})

    def test_index_says_the_runs_without_a_verdict_held_by_count(self):
        # The runs the verdict failed on, which no later index names: the
        # shared catalog's index (ledger.index, a re-score's; the runner's
        # through simlab.suite's index_catalog) says each source's with
        # their keys and errors, a held use's private catalog their count
        # alone, its index held too (its warnings' counts alone). The
        # runner hands its use's split to both of its indexes.
        from simlab import catalog

        runs = {"held-cell/7001": "ValueError: no such second", "held-cell/7002": "ValueError: no such second"}
        got = catalog.Indexed(unjudged={"suite/wt/inv": runs})
        for held, want in ((False, [catalog.verdict.unjudged_text("suite/wt/inv", runs)]),
                           (True, ["verdicts: 2 runs in 1 sources have no verdict, the verdict failing on them: no "
                                   "collapse count holds them, and a scorecard or arm score of them says so"])):
            err, asked = io.StringIO(), []
            with mock.patch.object(lab.catalog(), "index", lambda quiet, held_use: asked.append(held_use) or got), \
                    contextlib.redirect_stderr(err):
                ledger.index(self.tmp / "sim-db" if held else None, held=held)
            self.assertEqual((err.getvalue(), asked), ("".join(f"{x}\n" for x in want), [held]))
            if held:
                self.assertFalse(re.search("held-cell|7001|ValueError|suite/wt", err.getvalue()))
        for held in (False, True):
            with mock.patch.object(lab, "run_cells", return_value=({}, [])) as run_cells:
                local = runner.Local.__new__(runner.Local)
                local.cells, local.arms, local.slots, local.mem_gib, local.held = [], [], 1, 1, held
                local.labels, local.runs = {}, {}
                local.run(self.tmp)
            self.assertEqual(run_cells.call_args.kwargs["held_use"], held)
        for held in (False, True):
            with mock.patch.object(runner, "Local") as local, \
                    mock.patch.object(runner.spec, "subset", return_value={}), \
                    mock.patch.object(runner.ledger_lib, "use", return_value="used"):
                self.assertEqual(runner.run_use(None, "validation", "lane", [], "note", "local", [{"name": "c"}], [1],
                                                held, None, 1, 1, (), True, print), "used")
            self.assertEqual(local.call_args.args[-1], held)

    def test_file_cells(self):
        chain = spec.by_name(spec.VALIDATION)["val-chain-tcp"]
        text = chain["env"]["STRIMS_SIM_CAL_TOPOLOGY"]
        (got,) = runner.file_cells([chain], self.tmp)
        path = Path(got["env"]["STRIMS_SIM_CAL_TOPOLOGY"])
        self.assertEqual(path.read_text(), text)
        self.assertTrue(path.is_relative_to(self.tmp))
        self.assertEqual(path.name, ledger.file_name("STRIMS_SIM_CAL_TOPOLOGY", text))
        self.assertEqual(ledger.env_wrong(got["env"], chain["env"], {}, "suite", 7101), [])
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
        # A held farm run's matrices: one run, a matrix a cell in the private
        # work dir, every arm in each (the base first), an arm with settings
        # a table of its commit and settings, the cell's [env] its own; and
        # no index in the shared farm-runs/.
        cells = [spec.by_name(spec.VALIDATION)[n] for n in ("val-churn-tcp", "val-depart-tcp")]
        sha = lab.git("rev-parse", "HEAD")
        arms = [{"name": "base", "ref": "HEAD", "sha": sha, "env": {}},
                {"name": "cand", "ref": "HEAD", "sha": sha, "env": {"STRIMS_SIM_EXP": "carried-meter"}},
                {"name": "diag", "ref": "HEAD", "sha": sha,
                 "env": {"STRIMS_SIM_EXP": "carried-meter,relay-probe", "STRIMS_SIM_TICK_US": "500"}}]
        farm = runner.Farm(cells, [7101, 7102], arms, True, self.tmp, ["--local"], lambda *_: None)
        name = farm.suite_name
        self.assertEqual(farm.matrices, [str(self.tmp / "farm" / f"{name}-{i:02d}.toml") for i in range(2)])
        for c, path in zip(cells, map(Path, farm.matrices)):
            text = path.read_text()
            self.assertIn(f'[arms]\nbase = "{sha}"\n'
                          f'cand = {{ ref = "{sha}", env = {{ STRIMS_SIM_EXP = "carried-meter" }} }}\n'
                          f'diag = {{ ref = "{sha}", env = {{ STRIMS_SIM_EXP = "carried-meter,relay-probe", '
                          f'STRIMS_SIM_TICK_US = "500" }} }}\n[env]\n', text)
            self.assertEqual(tomllib.loads(text)["env"], c["env"])
            self.assertIn('STRIMS_SIM_SEED = ["7101", "7102"]', text)
        self.assertEqual([c["name"] for c in farm.index["cells"]], [c["name"] for c in cells])
        self.assertEqual(farm.index["arms"], {a["name"]: sha for a in arms})
        self.assertEqual(farm.index["arm_env"], {a["name"]: a["env"] for a in arms if a["env"]})
        self.assertEqual(farm.index["base"], "base")
        for pending in (False, True):
            self.assertFalse(lab.farm_index(name, pending).exists())


    def test_environment(self):
        # A STRIMS_SIM_* variable of the runner's own environment, which a
        # local job would inherit, is named and refused before anything.
        led = ledger.Ledger(self.tmp / "controller-bench")
        with led.lock():
            led.freeze(objective.pins(spec.SPEC_SHA))
        sha = lab.git("rev-parse", "HEAD")
        arms = [{"name": "base", "ref": "HEAD", "sha": sha, "env": {}},
                {"name": "cand", "ref": "HEAD", "sha": sha, "env": {"STRIMS_SIM_EXP": "carried-meter"}}]
        with (mock.patch.dict(os.environ, {"STRIMS_SIM_TCP": "1", "STRIMS_SIM_HOSTILE": "off"}),
              mock.patch.object(runner, "Local", side_effect=AssertionError("built")),
              mock.patch.object(runner, "Farm", side_effect=AssertionError("built"))):
            for call in (lambda: runner.use(led, "dev-core", "lane", arms, "note", where="local"),
                         lambda: runner.resume(led, "validation-01")):
                with self.assertRaisesRegex(Refused, "environment sets STRIMS_SIM_HOSTILE, STRIMS_SIM_TCP, which a "
                                                     "local job would inherit"):
                    call()
        self.assertEqual(led.entries(), [])
        runner.check_environment({"PATH": "/bin", "SIM_DB_ROOT": "/x"})

    def test_own_names(self):
        # A held use's matrices are named for it: by their inputs, then its
        # id and a digest of the ledger, the id and the charge, so that a
        # resumed use's are its first run's and no other use's, of this
        # ledger or another, are.
        cells = [spec.by_name(spec.VALIDATION)["val-churn-tcp"]]
        sha = lab.git("rev-parse", "HEAD")
        arms = [{"name": "base", "ref": "HEAD", "sha": sha, "env": {}},
                {"name": "cand", "ref": "HEAD", "sha": sha, "env": {"STRIMS_SIM_EXP": "carried-meter"}}]
        farm = runner.Farm(cells, [7101], arms, True, self.tmp, ["--local"], lambda *_: None)
        by_inputs = farm.names()

        def named(root, uid, time):
            farm.own_names(mock.Mock(ledger=ledger.Ledger(root), id=uid, time=time))
            return farm.names()
        use = (self.tmp / "a", "validation-01", "2026-12-04T10:00:00+00:00")
        first = named(*use)
        self.assertEqual(len(first), 1)
        for name, base in zip(first, by_inputs):
            self.assertRegex(name, rf"^{base[:-3]}-validation-01-[0-9a-f]{{6}}-00$")
            path = self.tmp / "farm" / f"{name}.toml"
            self.assertIn(str(path), farm.matrices)
            self.assertTrue(path.read_text().startswith(f"# sim-suite farm {name[:-3]}: val-churn-tcp"))
        self.assertEqual(farm.suite_name, first[0][:-3])
        self.assertEqual(named(*use), first)
        for other in ((self.tmp / "b", use[1], use[2]), (use[0], "validation-02", use[2]),
                      (use[0], use[1], "2026-12-04T10:00:01+00:00")):
            self.assertFalse(set(named(*other)) & set(first), other)


# A stand-in for the main checkout's farm.py: `build` passes, `estimate`
# quotes, and `run` takes its run's lock and makes its state as farm.py
# does, then (FAKE_FARM_MODE=done) writes a line for each job of every
# matrix that has none, its flush its run's, or (wait) writes the first
# job's line and flush, waits for a signal (FAKE_FARM_WAIT s at most) and
# cleans up. A matrix's arm is a ref or a table {ref, env},
# and a job's settings are [env], its arm's over them and its seed, as
# farm.py's. It records what it saw in FAKE_FARM_OUT/run-<pid>.json: its
# session, the signals it took, whether it finished its cleanup. With
# FAKE_FARM_TAKE, and without --fresh, each matrix's first seed's jobs have
# an earlier run's line of their key, which `estimate` names (its `taken`)
# and `run` takes, as farm.py's reuse does: its line that run's flush.
FAKE_FARM = r'''
import datetime, fcntl, json, os, signal, sys, time, tomllib
from pathlib import Path

out = Path(os.environ["FAKE_FARM_OUT"])
state = Path(__file__).resolve().parents[2] / "target" / "sim-farm"
cmd, toml = sys.argv[1], [a for a in sys.argv[2:] if a.endswith(".toml")]
take = os.environ.get("FAKE_FARM_TAKE") and "--fresh" not in sys.argv
EARLIER = {"src": "farm/earlier/local/0", "at": "2026-12-01T00:00:00+00:00", "from": "earlier-00"}


def arm_env(m):
    """Each arm of matrix `m` and its settings: a ref's none, a table's its env."""
    return {n: {} if isinstance(a, str) else a.get("env") or {} for n, a in m["arms"].items()}


def taken(a):
    m = tomllib.loads(Path(a).read_text())
    s = m["axes"]["STRIMS_SIM_SEED"][0]
    jids = [f"{Path(a).stem}:{arm}:{s}" for arm in arm_env(m)]
    return [{"matrix": Path(a).stem, "id": jid, "key": jid, "line": {"id": "earlier:1", "key": jid, **EARLIER,
                                                                      "matrix": "earlier-00"}} for jid in jids]


with open(out / "calls.jsonl", "a") as f:
    f.write(json.dumps(sys.argv[1:]) + "\n")
if cmd == "build":
    sys.exit(0)
if cmd == "estimate":
    got = [t for a in toml for t in taken(a)] if take else []
    print(json.dumps({"jobs": 2, "have_rows": len(got), "wall_s": 60, "cost": 0.0, "s3_cost": 0.0, "taken": got}))
    sys.exit(0)
names = sorted(Path(a).stem for a in toml)
run = "+".join(names)
signals = []
signal.signal(signal.SIGINT, lambda *_: signals.append("INT"))
signal.signal(signal.SIGTERM, lambda *_: signals.append("TERM"))
(state / "live").mkdir(parents=True, exist_ok=True)
fd = os.open(state / "live" / f"{run}.pid", os.O_RDWR | os.O_CREAT, 0o644)
fcntl.flock(fd, fcntl.LOCK_EX)
os.ftruncate(fd, 0)
os.pwrite(fd, json.dumps({"run": run, "matrices": names, "pid": os.getpid()}).encode(), 0)
(state / run).mkdir(parents=True, exist_ok=True)
(state / run / "matrices").write_text("\n".join(names) + "\n")
for n in names:
    (state / n).mkdir(exist_ok=True)
rec = {"pid": os.getpid(), "sid": os.getsid(0), "names": names, "run": run, "argv": sys.argv[1:]}


def log(text):
    with open(state / names[0] / "farm.log", "a") as f:
        f.write(text + "\n")


def done(code):
    rec["signals"] = signals
    (out / f"run-{os.getpid()}.json").write_text(json.dumps(rec))
    sys.exit(code)


def lines(a, first=False):
    """A line of each job of matrix `a` (its first alone, `first`) that has none."""
    now = datetime.datetime.now(datetime.UTC).isoformat(timespec="seconds")
    m = tomllib.loads(Path(a).read_text())
    index = state / Path(a).stem / "index.jsonl"
    have = {json.loads(x)["id"] for x in index.read_text().splitlines()} if index.exists() else set()
    reused = {t["id"] for t in taken(a)} if take else set()
    jobs = [(arm, env, s) for arm, env in arm_env(m).items() for s in m["axes"]["STRIMS_SIM_SEED"]]
    with open(index, "a") as f:
        for arm, env, s in jobs[:1] if first else jobs:
            jid = f"{Path(a).stem}:{arm}:{s}"
            if jid not in have:
                f.write(json.dumps({"id": jid, "key": jid, "test": m["test"], "arm": arm,
                                    "env": {**m["env"], **env, "STRIMS_SIM_SEED": s},
                                    "src": f"farm/{run}/local/0", "at": now,
                                    **(EARLIER if jid in reused else {})}) + "\n")
    flush = Path(os.environ["SIM_DB_ROOT"]) / "cache" / "farm" / run / "local" / "0"
    flush.mkdir(parents=True, exist_ok=True)
    (flush / "runs.parquet").touch()


if os.environ.get("FAKE_FARM_MODE") == "done":
    for a in toml:
        lines(a)
    log("done")
    done(0)
lines(sorted(toml)[0], first=True)
(out / "ready").write_text(str(os.getpid()))
deadline = time.time() + float(os.environ.get("FAKE_FARM_WAIT", "30"))
while not signals and time.time() < deadline:
    time.sleep(0.05)
if not signals:
    done(1)
log("interrupted")
time.sleep(0.5)
log("cleaned up")
rec["cleaned"] = True
done(130)
'''


class FakeFarmTest(unittest.TestCase):
    """A held farm use through the runner and a stand-in farm.py
    (FAKE_FARM) in a temporary farm: no sim, no catalog (a use's scoring
    is stood in for). VALIDATION's split is narrowed to CELLS, its seeds to
    SEEDS (first, last)."""

    CELLS = ("val-churn-tcp",)
    SEEDS = (7101, 7101)

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="controller-bench-"))
        self.addCleanup(shutil.rmtree, self.tmp)
        self.state = self.tmp / "target" / "sim-farm"
        self.state.mkdir(parents=True)
        (self.tmp / "hack" / "sim-farm").mkdir(parents=True)
        (self.tmp / "hack" / "sim-farm" / "farm.py").write_text(FAKE_FARM)
        self.out = self.tmp / "out"
        self.out.mkdir()
        cells = [spec.by_name(spec.VALIDATION)[n] for n in self.CELLS]
        for p in (mock.patch.dict(spec.SPLITS, {"validation": cells}),
                  mock.patch.dict(spec.KINDS, {"validation": {**spec.KINDS["validation"], "seeds": self.SEEDS}}),
                  mock.patch.dict(os.environ, {"FAKE_FARM_OUT": str(self.out), "FAKE_FARM_MODE": "wait"}),
                  mock.patch.object(lab, "farm_root", return_value=self.tmp),
                  mock.patch.object(runner.store, "farm_state", return_value=self.state),
                  mock.patch.object(lab, "simdb", return_value=mock.Mock(
                      pull_sources=lambda srcs: [], arm_label=lambda knob, sim, arm, env: arm)),
                  mock.patch.object(lab, "index_catalog"),
                  mock.patch.object(ledger, "check_jobs"),
                  mock.patch.object(ledger, "scorecard", return_value=None),
                  mock.patch.object(objective, "score", side_effect=self.score)):
            p.start()
            self.addCleanup(p.stop)
        p = mock.patch.object(spec, "SPEC_SHA", spec.spec_sha())
        p.start()
        self.addCleanup(p.stop)
        self.ledger = ledger.Ledger(self.tmp / "controller-bench")
        with self.ledger.lock():
            self.ledger.freeze(objective.pins(spec.spec_sha()))
        sha = lab.git("rev-parse", "HEAD")
        self.arms = [{"name": "base", "ref": "HEAD", "sha": sha, "env": {}},
                     {"name": "cand", "ref": "HEAD", "sha": sha, "env": {"STRIMS_SIM_EXP": "carried-meter"}}]
        self.said = []

    def score(self, cells, base, arm, split, infeasible, title=None, seeds=None, novel=None, collapse_rule=None):
        names = [c["name"] for c in cells]
        d = data(names, [[0.9] * len(seeds)] * len(names), seeds=seeds)
        return objective.judge(d, split, novel=novel), d

    def use(self):
        return runner.use(self.ledger, "validation", "lane", self.arms, "a change", where="farm",
                          farm_args=["--local"], yes=True, say=self.said.append)

    def runs(self):
        return [json.loads(p.read_text()) for p in sorted(self.out.glob("run-*.json"), key=lambda p: p.stat().st_mtime)]

    def shared_state(self):
        return sorted(p.name for p in self.state.iterdir() if p.name != "live")

    def calls(self, cmd):
        return [c for c in map(json.loads, (self.out / "calls.jsonl").read_text().splitlines()) if c[0] == cmd]


class FarmInterruptTest(FakeFarmTest):
    """A held farm use interrupted, recovered and resumed (FakeFarmTest)."""

    def signal_when_ready(self, signum):
        """Sends this process `signum` once the stand-in's run waits."""
        def send():
            for _ in range(600):
                if (self.out / "ready").exists():
                    os.kill(os.getpid(), signum)
                    return
                time.sleep(0.05)
        t = threading.Thread(target=send, daemon=True)
        t.start()
        return t

    def stopped_as_farm_stop_does(self, run):
        # One SIGINT, to the stand-in itself in a session of its own, and
        # its cleanup waited for: never killed.
        self.assertEqual(run["signals"], ["INT"])
        self.assertTrue(run.get("cleaned"))
        self.assertNotEqual(run["sid"], os.getsid(0))
        with self.assertRaises(ProcessLookupError):
            os.kill(run["pid"], 0)

    def test_interrupt_recover_resume(self):
        # ^C: farm.py is stopped as `farm.py stop` does, the run's state
        # moves privately, the use is marked interrupted, charged once.
        self.signal_when_ready(signal.SIGINT)
        with self.assertRaises(KeyboardInterrupt):
            self.use()
        (first,) = self.runs()
        self.stopped_as_farm_stop_does(first)
        self.assertTrue(any("one SIGINT, as `farm.py stop` does" in s for s in self.said))
        line = self.ledger.entry("validation-01")
        self.assertEqual((line["status"], line["reason"], line["farm_run"]),
                         ("interrupted", ledger.HELD_INTERRUPTED, first["run"]))
        self.assertEqual(self.ledger.left("validation"), 2)
        private = self.ledger.private / "validation-01"
        self.assertEqual(self.shared_state(), [])
        # One cell: the run's one matrix, every arm's, the run named for it
        # (its own dir the matrix's).
        self.assertEqual(first["names"], [first["run"]])
        self.assertEqual(sorted(p.name for p in (private / "farm").iterdir()), first["names"])
        self.assertEqual(sorted(json.loads((private / "farm.json").read_text())["matrices"]), first["names"])
        self.assertIn("cleaned up", (private / "farm" / first["names"][0] / "farm.log").read_text())
        for name in first["names"]:
            self.assertRegex(name, r"^s[0-9a-f]{5}-validation-01-[0-9a-f]{6}-00$")

        # A runner killed outright leaves its run's state in the farm's and
        # its line started: recovery leaves both while a farm.py runs the
        # run, or a runner runs the use, and then takes them.
        for p in (private / "farm").iterdir():
            shutil.move(str(p), str(self.state / p.name))
        with self.ledger.lock():
            self.ledger.update(line["n"], {"status": "started"})
        fd = os.open(self.state / "live" / f"{first['run']}.pid", os.O_RDWR)
        fcntl.flock(fd, fcntl.LOCK_EX)
        runner.recover(self.ledger, self.said.append)
        self.assertIn("validation-01: a farm.py runs its farm run still", self.said[-1])
        os.close(fd)
        hold = self.ledger.hold("validation-01")
        runner.recover(self.ledger, self.said.append)
        os.close(hold)
        self.assertEqual(self.shared_state(), first["names"])
        self.assertEqual(self.ledger.entry("validation-01")["status"], "started")
        with self.assertRaisesRegex(Refused, "validation-01 is started"):
            ledger.resumable(self.ledger, "validation-01")
        runner.recover(self.ledger, self.said.append)
        self.assertEqual(self.shared_state(), [])
        self.assertEqual(self.ledger.entry("validation-01")["status"], "interrupted")

        # Resumed: its matrices under their names, its state back in the
        # farm's for farm.py, its lines its own run's, the one written
        # before the interrupt too, and its rows' sources new since the
        # charge, the interrupted run's too: charged once.
        self.assertEqual(json.loads((private / "before.json").read_text())["sources"], [])
        time.sleep(1)
        os.environ["FAKE_FARM_MODE"] = "done"
        entry = runner.resume(self.ledger, "validation-01", farm_args=["--local"], yes=True, say=self.said.append)
        self.assertEqual((entry["id"], entry["status"], entry["passed"], entry["runs"]),
                         ("validation-01", "done", True, 2))
        second = self.runs()[-1]
        self.assertEqual((second["names"], second["run"]), (first["names"], first["run"]))
        self.assertEqual(len(self.ledger.of("validation")), 1)
        self.assertEqual(self.ledger.left("validation"), 2)
        line = self.ledger.entry("validation-01")
        self.assertEqual((line["status"], line["farm_run"], len(line["resumed"])), ("done", first["run"], 1))
        srcs = json.loads((private / "sources.json").read_text())["sources"]
        self.assertEqual(srcs, [f"farm/{first['run']}/local/0"])
        self.assertEqual(self.shared_state(), [])
        log = (private / "farm" / first["names"][0] / "farm.log").read_text()
        self.assertEqual(log.splitlines()[-3:], ["interrupted", "cleaned up", "done"])

    def test_resumed_under_other_names(self):
        # write_matrices' name key changes between the interrupt and the
        # resume (hack/simlab isn't pinned): the resumed run's matrices are
        # named otherwise than its first's. The first run's state stays in
        # private/<id>/farm/, none of it back in the farm's, and the resumed
        # run takes none of its lines: it runs every job again, charged once.
        self.signal_when_ready(signal.SIGINT)
        with self.assertRaises(KeyboardInterrupt):
            self.use()
        (first,) = self.runs()
        private = self.ledger.private / "validation-01"
        self.assertEqual(sorted(p.name for p in (private / "farm").iterdir()), first["names"])
        real = lab.write_matrices

        def renamed(*args, **kwargs):
            m = real(*args, **kwargs)
            m.name = f"s{int(m.name[1:], 16) ^ 1:05x}"
            return m
        time.sleep(1)
        os.environ["FAKE_FARM_MODE"] = "done"
        with mock.patch.object(lab, "write_matrices", renamed):
            entry = runner.resume(self.ledger, "validation-01", farm_args=["--local"], yes=True,
                                  say=self.said.append)
        second = self.runs()[-1]
        self.assertFalse(set(second["names"]) & set(first["names"]))
        self.assertEqual(self.shared_state(), [])
        self.assertEqual(sorted(p.name for p in (private / "farm").iterdir()),
                         sorted(first["names"] + second["names"]))
        self.assertEqual(json.loads((private / "farm.json").read_text())["matrices"], second["names"])
        log = (private / "farm" / first["names"][0] / "farm.log").read_text()
        self.assertEqual(log.splitlines()[-2:], ["interrupted", "cleaned up"])
        self.assertEqual((entry["id"], entry["status"], entry["passed"], entry["runs"]),
                         ("validation-01", "done", True, 2))
        self.assertEqual((len(self.ledger.of("validation")), self.ledger.left("validation")), (1, 2))
        self.assertEqual(self.ledger.entry("validation-01")["farm_run"], second["run"])
        srcs = json.loads((private / "sources.json").read_text())["sources"]
        self.assertEqual(srcs, [f"farm/{second['run']}/local/0"])

    def test_held_use_runs_fresh(self):
        # Another run's line of a job's key is in the farm: a held use's run
        # takes none (--fresh), quoted so, and is done; it never fails once
        # charged for a row it couldn't count.
        os.environ["FAKE_FARM_MODE"] = "done"
        os.environ["FAKE_FARM_TAKE"] = "1"
        self.addCleanup(os.environ.pop, "FAKE_FARM_TAKE", None)
        entry = self.use()
        self.assertEqual((entry["status"], entry["passed"]), ("done", True))
        for cmd in ("estimate", "run"):
            self.assertTrue(self.calls(cmd))
            self.assertTrue(all("--fresh" in c for c in self.calls(cmd)), cmd)
        self.assertTrue(any("0 with rows, none of another run" in s for s in self.said))

    def test_sigterm(self):
        # A SIGTERM to the runner (a `timeout`'s) takes the same path as ^C.
        os.environ["FAKE_FARM_WAIT"] = "10"
        taken = []

        def handler(*_):
            taken.append("TERM")
        was = signal.signal(signal.SIGTERM, handler)
        self.addCleanup(signal.signal, signal.SIGTERM, was)
        self.signal_when_ready(signal.SIGTERM)
        with self.assertRaises(KeyboardInterrupt) as got:
            self.use()
        self.assertEqual((type(got.exception), got.exception.signum), (runner.Interrupted, signal.SIGTERM))
        self.assertEqual(taken, [])
        (run,) = self.runs()
        self.stopped_as_farm_stop_does(run)
        self.assertEqual(self.ledger.entry("validation-01")["status"], "interrupted")
        self.assertEqual(self.shared_state(), [])
        self.assertIs(signal.getsignal(signal.SIGTERM), handler)


class FarmArmsTest(FakeFarmTest):
    """A held farm use of two cells at two seeds (FakeFarmTest): one farm
    run of every arm."""

    CELLS = ("val-churn-tcp", "val-depart-tcp")
    SEEDS = (7101, 7102)

    def test_one_run_of_every_arm(self):
        # The arms, one with settings, are one farm run: a matrix a cell,
        # every arm in each (one with settings a table of its commit and
        # settings, the cell's [env] its own), and each arm's side its jobs
        # at every cell and seed.
        os.environ["FAKE_FARM_MODE"] = "done"
        entry = self.use()
        self.assertEqual((entry["status"], entry["passed"], entry["runs"]), ("done", True, 8))
        (run,) = self.runs()
        private = self.ledger.private / "validation-01"
        names = json.loads((private / "farm.json").read_text())["matrices"]
        self.assertEqual((len(names), run["names"], run["run"]), (2, sorted(names), "+".join(sorted(names))))
        self.assertEqual(self.ledger.entry("validation-01")["farm_run"], run["run"])
        sha = self.arms[0]["sha"]
        for c, name in zip(self.CELLS, names):
            m = tomllib.loads((self.ledger.root / "sim-suite" / "farm" / f"{name}.toml").read_text())
            self.assertEqual(m["arms"], {"base": sha, "cand": {"ref": sha, "env": {"STRIMS_SIM_EXP": "carried-meter"}}})
            self.assertEqual(m["env"], spec.by_name(spec.VALIDATION)[c]["env"])
        kind, arms, sides = ledger.check_jobs.call_args.args
        self.assertEqual((kind, arms, sorted(sides)), ("validation", self.arms, ["base", "cand"]))
        for a in self.arms:
            self.assertEqual(sides[a["name"]], {(c, s): (f"{name}:{a['name']}:{s}", f"farm/{run['run']}/local/0")
                                                for c, name in zip(self.CELLS, names) for s in (7101, 7102)})
        self.assertEqual(self.shared_state(), [])
        # Its index is the private catalog's: it says only how many runs
        # the verdict failed on (simlab.suite's index_catalog).
        self.assertEqual([c.args for c in lab.index_catalog.call_args_list], [(True,)])

    def test_arm_the_matrices_cant_take_refused(self):
        # An arm write_matrices can't write (a setting's value not a string,
        # or the seed's knob set) is refused by name before anything is
        # built or charged.
        for env, why in (({"STRIMS_SIM_EXP": "carried-meter", "STRIMS_SIM_TICK_US": 500}, "of strings"),
                         ({"STRIMS_SIM_EXP": "carried-meter", "STRIMS_SIM_SEED": "7"}, "sets STRIMS_SIM_SEED")):
            self.arms[1]["env"] = env
            with self.assertRaisesRegex(Refused, rf"^the farm's matrices can't take arm cand: .*{why}.*; nothing is "
                                                 "spent$"):
                self.use()
            self.assertEqual((self.ledger.left("validation"), list(self.ledger.of("validation"))),
                             (spec.KINDS["validation"]["budget"], []))
            self.assertFalse((self.out / "calls.jsonl").exists())


class QuoteTest(unittest.TestCase):
    """Farm.quote's decision, before the charge, on the rows farm.py would
    take (its estimate's `taken`), over a stand-in estimate."""

    def quote(self, kind, taken):
        calls, said = [], []

        def farm(*args, capture=False):
            calls.append(list(args))
            got = [] if "--fresh" in args else taken
            return SimpleNamespace(returncode=0, stderr="", stdout=json.dumps(
                {"jobs": 4, "have_rows": len(got), "wall_s": 60, "cost": 0.0, "s3_cost": 0.0, "taken": got}))

        with (mock.patch.object(runner.Farm, "write", lambda f: setattr(f, "matrices", ["m-00.toml"])),
              mock.patch.object(runner, "farm", side_effect=farm)):
            f = runner.Farm([], [], [], runner.is_held(kind), None, ["--local"], said.append)
            est = f.quote(kind)
        return f, est, calls, said

    def test_dev_counts_the_keys_rows(self):
        # A DEV use counts a row farm.py takes by the job's key (the line it
        # copies under the arm's commit, which check_jobs takes): not fresh.
        taken = [{"matrix": "m-00", "id": "j1", "key": "k1", "line": {"key": "k1", "commit": "c" * 40}}]
        f, est, calls, said = self.quote("dev-core", taken)
        self.assertFalse(f.fresh)
        self.assertEqual([c[:2] for c in calls], [["estimate", "--json"]])
        self.assertNotIn("--fresh", calls[0])
        self.assertEqual(est["have_rows"], 1)
        self.assertIn("quote: 4 jobs (1 with rows)", said[-1])

    def test_a_row_that_wouldnt_count_runs_fresh(self):
        # A line not of the job's key, and any held use's: fresh, quoted
        # again before anything is charged.
        for kind, line in (("dev-core", {"key": "other"}), ("dev-full", {}), ("ceiling", {"key": None})):
            taken = [{"matrix": "m-00", "id": "j1", "key": "k1", "line": line}]
            f, est, calls, said = self.quote(kind, taken)
            self.assertTrue(f.fresh, kind)
            self.assertEqual(["--fresh" in c for c in calls], [False, True], kind)
            self.assertEqual(est["have_rows"], 0)
            self.assertIn("1 of the jobs with rows take a line", said[1])
            self.assertIn("0 with rows, none of another run", said[-1])
        for kind in ("validation", "test"):
            f, est, calls, said = self.quote(kind, [{"matrix": "m-00", "id": "j1", "key": "k1", "line": {"key": "k1"}}])
            self.assertTrue(f.fresh, kind)
            self.assertEqual(["--fresh" in c for c in calls], [True], kind)
            self.assertFalse(ledger.reused_counts(kind, {"key": "k1"}, {"key": "k1"}))
        self.assertTrue(ledger.reused_counts("dev-core", {"key": "k1"}, {"key": "k1"}))


if __name__ == "__main__":
    unittest.main()
