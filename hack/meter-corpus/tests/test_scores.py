#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The corpus's scores over made-up rows:

    python3 hack/meter-corpus/tests/test_scores.py
"""

import math
import sys
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import scores  # noqa: E402

# The nodes' clocks read this at their t_ms 0.
T0 = 7_000_000_000


def reference(ticks, facts=(1, 1, 0), main=(), uplink="null"):
    """A reference's lines: a tick at each of `ticks` (ms), and main's
    answers (ms, value)."""
    lines = [(t, 1, f"T {T0 + int(t * 1e6)} {facts[0]} {facts[1]} {facts[2]} {uplink} 0") for t in ticks]
    lines += [(t, 0, f"I {T0 + int(t * 1e6)} {v}") for t, v in main]
    return scores.Reference("\n".join(x for _, _, x in sorted(lines)))


def node(rows, first=0.0, competing=()):
    """A truth's node: rows of (t, avail, rate)."""
    return {"host": 0, "t0_ns": T0, "first_ms": first, "last_ms": None, "competing": [list(c) for c in competing],
            "rows": [[t, avail, 1, None, rate, 1] for t, avail, rate in rows]}


class Rows(unittest.TestCase):
    ticks = range(0, 61_000, 100)

    def times(self, n, ref=None, steps=()):
        return [r["t"] for r in scores.node_rows(n, ref or reference(self.ticks), None, steps)]

    def test_the_warm_up_is_the_nodes_own_and_the_end_the_streams(self):
        rows = [(t, 100.0, 90) for t in (9000, 10_000, 14_000, 15_000, 60_000, 61_000)]
        self.assertEqual(self.times(node(rows)), [10_000, 14_000, 15_000, 60_000])
        self.assertEqual(self.times(node(rows, first=5000.0)), [15_000, 60_000])
        # A node there before the first swarm warms up from that.
        self.assertEqual(self.times(node(rows, first=-8000.0))[0], 10_000)
        self.assertEqual(self.times(node(rows, first=None)), [])

    def test_rows_without_a_truth_or_after_a_step_are_left_out(self):
        rows = [(20_000, None, 1), (21_000, 0, 1), (22_000, 5.0, None), (29_999, 5.0, 1), (30_000, 5.0, 1),
                (32_999, 5.0, 1), (33_000, 5.0, 1)]
        self.assertEqual(self.times(node(rows), steps=[30_000]), [29_999, 33_000])

    def test_fill_and_competing(self):
        n = node([(20_000, 100.0, 70), (21_000, 100.0, 69), (22_000, 100.0, 70), (23_000, 100.0, 70),
                  (24_000, 100.0, 70)], competing=[(22_000, 23_000)])
        rows = scores.node_rows(n, reference(self.ticks), None, ())
        self.assertEqual([r["filled"] for r in rows], ["filled", "unfilled", "filled", "filled", "filled"])
        self.assertEqual([r["competing"] for r in rows], [False, False, True, True, False])

    def test_the_role_is_the_last_seconds(self):
        self.assertEqual(scores.role_of(0, False, False), None)
        for facts, role in (((1, True, False), "seed"), ((2, True, False), "multi-swarm-seed"),
                            ((2, True, True), "seed-and-relay"), ((1, False, True), "relay"),
                            ((2, False, True), "multi-swarm-relay"), ((1, False, False), "leaf"),
                            ((2, False, False), "multi-swarm-leaf")):
            self.assertEqual(scores.role_of(*facts), role)
        lines = [f"T {T0 + t * 1_000_000} 1 0 {int(t <= 20_000)} null 0" for t in range(19_000, 23_000, 100)]
        ref = scores.Reference("\n".join(lines))
        n = node([(20_500, 5.0, 5), (21_000, 5.0, 5), (25_000, 5.0, 5)])
        self.assertEqual([(r["t"], r["role"]) for r in scores.node_rows(n, ref, None, ())],
                         [(20_500, "relay"), (21_000, "leaf")])

    def test_a_row_takes_the_last_reading_at_or_before_it(self):
        ref = reference([19_900, 20_000.5, 20_099.5, 20_100], main=[(19_000, 11), (20_050, 22)], uplink="3")
        candidate = [1.0, 2.0, 4.0, 8.0]
        n = node([(20_000, 5.0, 5), (20_099, 5.0, 5)])
        rows = scores.node_rows(n, ref, candidate, ())
        # A time within the truth's millisecond is the row's, the next not.
        self.assertEqual([r["candidate"] for r in rows], [2.0, 4.0])
        self.assertEqual([r["main"] for r in rows], [11.0, 22.0])
        self.assertEqual([r["uplink"] for r in rows], [3.0, 3.0])
        self.assertEqual(ref.main_at_tick, [11.0, 11.0, 22.0, 22.0])
        early = scores.node_rows(node([(15_000, 5.0, 5)]), reference([14_900, 19_000]), [None, 5.0], ())
        self.assertEqual(early[0]["candidate"], None)

    def test_no_reading_scores_as_one_byte_a_second(self):
        self.assertEqual(scores.error(None, 1024.0), -10)
        self.assertEqual(scores.error(0.0, 1024.0), -10)
        self.assertEqual(scores.error(-5.0, 1024.0), -10)
        self.assertEqual(scores.error(2048.0, 1024.0), 1)

    def test_a_replays_lines_are_strict(self):
        self.assertEqual(scores.readings("1\nnull\n2.5e3\n", 3), [1.0, None, 2500.0])
        for text, n in (("1\n", 2), ("1\n2\n", 1), ("inf\n", 1), ("NaN\n", 1), ("1e999\n", 1), (" 1\n", 1),
                        ("1_0\n", 1), ("\n", 1), ("1\n\n", 1)):
            with self.assertRaises(scores.Bad, msg=repr(text)):
                scores.readings(text, n)
        for text in ("X 1 2", "I 1", "T 1 1 1 0", "I a 1"):
            with self.assertRaises(scores.Bad):
                scores.Reference(text)

    def test_the_steps_of_a_runs_uplinks(self):
        nodes = {"a": {"host": 0, "role": "seed"}, "b": {"host": 1, "role": "relay"}}
        self.assertEqual(scores.up_steps({}, nodes), {})
        self.assertEqual(scores.up_steps({"UP_SCALE": "seed@20:0.5 40:1;hosts:1,3@30:0"}, nodes),
                         {0: [20_000, 40_000], 1: [30_000], 3: [30_000]})
        self.assertEqual(scores.up_steps({"UP_SCALE": "all@1:2"}, nodes), {0: [1000], 1: [1000]})
        for bad in ("viewers@1:2", "seed", "hosts:x@1:2", "seed@x:1"):
            with self.assertRaises(scores.Bad):
                scores.up_steps({"UP_SCALE": bad}, nodes)


def row(truth=100.0, candidate=100.0, main=50.0, uplink=None, role="relay", filled="filled", competing=False):
    return {"t": 0, "avail": truth, "rate": truth, "role": role, "filled": filled, "competing": competing,
            "candidate": candidate, "main": main, "uplink": uplink}


def run(k):
    return {"stack": "tcp", "bucket": "off", "family": "f", "i": k, "seed": 1}


def tally(runs, make):
    t = scores.Tally()
    for k in range(runs):
        t.add(f"r{k:03d}", run(k), make(k))
    return t


class Aggregation(unittest.TestCase):
    def test_a_nodes_scores(self):
        s = scores.stats([row(candidate=c) for c in (50.0, 80.0, 100.0, 120.0, 200.0)], "candidate")
        self.assertEqual(s["abs_e50"], 0)
        self.assertAlmostEqual(s["abs_err"], math.log2(1.25))
        self.assertEqual((s["e10"], s["e90"]), (-1, 1))
        self.assertEqual((s["in25"], s["low"], s["high"]), (0.6, 0.2, 0.2))
        self.assertAlmostEqual(scores.stats([row(candidate=50.0)], "candidate")["abs_e50"], 1)

    def test_medians_over_nodes_then_runs_and_the_paired_difference(self):
        # Three nodes a run: |err| 0, 1 and 2; main's 1.
        made = tally(40, lambda k: [[row(candidate=100.0 / 2 ** j)] * 12 for j in range(3)])
        s = scores.summarize(made)
        group = s["role"]["relay filled"]
        self.assertEqual((group["runs"], group["rows"]), (40, 40 * 36))
        self.assertEqual(group["meters"]["candidate"]["abs_err"], 1)
        self.assertEqual(group["meters"]["candidate"]["abs_e50"], 1)
        self.assertEqual(group["meters"]["candidate"]["e50"], -1)
        self.assertEqual(group["meters"]["main"]["abs_e50"], 1)
        self.assertEqual(group["meters"]["uplink"]["abs_e50"], round(math.log2(100), 3))
        self.assertEqual(group["paired"], {"abs_err": 0, "lo": 0, "hi": 0, "clusters": 40})
        self.assertFalse(group["passes"])
        self.assertEqual(s["stack"]["tcp"]["runs"], 40)
        self.assertNotIn("paired", s["stack"]["tcp"])

    def test_a_node_of_few_rows_and_a_group_of_few_runs_arent_told(self):
        made = tally(31, lambda k: [[row()] * 12, [row(role="seed")] * 9])
        s = scores.summarize(made)
        self.assertEqual(s["role"], {"relay filled": {"few": True}})
        self.assertEqual(s["pooled"], {"all": {"few": True}})
        self.assertNotIn("relay filled", scores.table(s))
        self.assertIn("groups of fewer than 32 runs, left out: ", scores.table(s))

    def test_competing_rows_count_everywhere_and_are_told_apart_too(self):
        made = tally(32, lambda k: [[row()] * 12 + [row(candidate=25.0, competing=True)] * 24])
        s = scores.summarize(made)
        self.assertEqual(s["role"]["relay filled"]["meters"]["candidate"]["abs_err"], 2)
        self.assertEqual((s["pooled"]["all"]["rows"], s["role"]["relay filled"]["rows"]), (32 * 36, 32 * 36))
        self.assertEqual(s["competing"]["relay filled"]["rows"], 32 * 24)
        self.assertEqual(s["competing"]["relay filled"]["paired"]["abs_err"], 1)
        self.assertEqual(scores.verdict(s, {"gated": [["relay", "filled"]]}), [("relay filled", "fail")])

    def test_blind_rows_are_apart_and_paired(self):
        t = scores.Tally()
        for k in range(32):
            t.add(f"r{k:03d}", run(k), [[row()] * 12],
                  [[row(candidate=25.0)] * 12 + [row(competing=True)] * 12])
        s = scores.summarize(t)
        self.assertEqual(s["role"]["relay filled"]["meters"]["candidate"]["abs_err"], 0)
        self.assertEqual((s["pooled"]["all"]["rows"], s["blind"]["relay filled"]["rows"]), (32 * 12, 32 * 24))
        self.assertEqual(s["blind"]["relay filled"]["paired"]["abs_err"], 1)
        # A blind competing row is a blind one, and no `competing` reading.
        self.assertNotIn("competing", s)
        self.assertIn("blind=relay filled", scores.table(s))
        self.assertEqual(scores.verdict(s, {"gated": [["relay", "filled"]]}), [("relay filled", "pass")])

    def test_errors_either_way_dont_cancel_in_the_gate(self):
        # 4x and 0.25x truth in turn, every row 4x off, against a steady 1.5x;
        # and with a third of the rows right, so that the median signed error
        # is none.
        for turn in ((400.0, 25.0), (400.0, 25.0, 100.0)):
            made = tally(32, lambda k: [[row(candidate=c, main=150.0) for c in turn * 6]])
            g = scores.summarize(made)["role"]["relay filled"]
            self.assertEqual(g["meters"]["candidate"]["abs_err"], 2)
            self.assertEqual(g["paired"]["abs_err"], round(2 - math.log2(1.5), 3))
            self.assertFalse(g["passes"])
            self.assertEqual(len(scores.worst(made)), 10)
        self.assertEqual(g["meters"]["candidate"]["abs_e50"], 0)
        self.assertGreater(g["meters"]["main"]["abs_e50"], 0.5)

    def test_the_interval_takes_whole_clusters_the_same_each_time(self):
        clusters = {("f", k, 1): [k % 3 - 1.0] * 2 for k in range(30)}
        self.assertEqual(scores.interval(clusters, "x"), scores.interval(clusters, "x"))
        lo, hi = scores.interval({"a": [-2.0] * 40, "b": [1.0]}, "x")
        # Drawn by row, the one 1 would never be the median.
        self.assertEqual((lo, hi), (-2, 1))

    def test_the_gate(self):
        better = tally(32, lambda k: [[row()] * 12])
        s = scores.summarize(better)
        self.assertTrue(s["role"]["relay filled"]["passes"])
        gate = {"gated": [["relay", "filled"], ["seed", "filled"]]}
        self.assertEqual(scores.verdict(s, gate), [("relay filled", "pass"), ("seed filled", "fail: too few runs")])
        # Better in the median, and the interval over 0: no pass.
        mixed = tally(33, lambda k: [[row(candidate=100.0 if k < 17 else 25.0)] * 12])
        g = scores.summarize(mixed)["role"]["relay filled"]
        self.assertEqual(g["paired"]["abs_err"], -1)
        self.assertEqual(g["paired"]["hi"], 1)
        self.assertFalse(g["passes"])
        for bad in ({}, {"gated": []}, {"gated": [["multi-swarm-leaf", "unfilled"]]},
                    {"gated": [["relay", "filled"], ["relay", "filled"]]}, {"gated": [["relay"]]}):
            with self.assertRaises(scores.Bad, msg=str(bad)):
                scores.gate_groups(bad)

    def test_the_worst_runs_are_those_worse_than_main(self):
        made = tally(15, lambda k: [[row(candidate=100.0 / (1 + k), main=50.0)] * 12])
        self.assertEqual(scores.worst(made), [f"r{k:03d}" for k in range(14, 4, -1)])
        self.assertEqual(scores.worst(tally(3, lambda k: [[row()] * 12])), [])


class DesignerView(unittest.TestCase):
    def summary(self):
        """Every group of every kind, with a sentinel wherever the designer is
        told nothing."""
        def group(runs=40, rows=900):
            own = dict.fromkeys(scores.COLS, 0.25)
            return {"runs": runs, "rows": rows,
                    "meters": {"candidate": own, "main": dict.fromkeys(scores.COLS, 71.71),
                               "uplink": dict.fromkeys(scores.COLS, 83.83), "secret-meter": own},
                    "paired": {"abs_err": -0.5, "lo": -0.75, "hi": -0.125, "clusters": 6543},
                    "passes": "secret-passes", "secret-key": 91.91}

        few = {"few": True, "secret-few": 92.92}
        return {
            "pooled": {"all": group()},
            "role": {"seed filled": group(41, 901), "relay filled": few},
            "blind": {"seed filled": group(42, 902), "relay unfilled": few},
            "competing": {"seed filled": group(43, 903), "leaf filled": few},
            "stack": {"secret-stack": group(5151, 6161)},
            "bucket": {"secret-bucket": group(5252, 6262)},
            "family": {"secret-family": group(5353, 6363), "secret-few-family": few},
            "secret-kind": {"secret-label": group()},
        }

    def test_it_holds_the_candidates_figures_and_nothing_else(self):
        judged = [("seed filled", "pass"), ("relay filled", "fail: too few runs")]
        text = scores.designer(self.summary(), judged, 12, 3456, ["r0123456789abcdef"])
        for said in ("pooled", "seed filled", "blind=seed filled", "competing=seed filled", "901", "902", "903",
                     "0.25", "-0.500", "-0.750", "-0.125", "read nothing at 12 of 3456 ticks",
                     "fail: too few runs", "FAIL", "r0123456789abcdef"):
            self.assertIn(said, text)
        for kept in ("secret", "71.71", "83.83", "91.91", "92.92", "uplink", "6543", "5151", "5252", "5353", "6161",
                     "stack", "bucket", "family", "relay unfilled", "leaf filled", "left out"):
            self.assertNotIn(kept, text)
        # A group too few to be told is named by the verdict alone.
        self.assertEqual(text.count("relay filled"), 1)
        # `main` is named of the paired difference and the worst runs alone.
        self.assertEqual([x for x in text.splitlines() if x.split()[:1] == ["main"]], [])

    def test_only_given_runs_are_named(self):
        judged = [("seed filled", "pass")]
        text = scores.designer(self.summary(), judged, 0, 1)
        self.assertNotIn("worst", text)
        self.assertIn("\nPASS\n", text)
        self.assertIn("none is worse", scores.designer(self.summary(), judged, 0, 1, []))


if __name__ == "__main__":
    unittest.main()
