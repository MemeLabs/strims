#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""simlab.decisions over a fixture catalog of its own: golden_cli's job
dirs of cell star-5 (the seed host 0, viewers on hosts 1-5, host 5
dishonest), arm a at seeds 1 and 2, arm b at the same seeds with one more
false decline, and arm bare's run without decisions, each with the
truth tables the judges read (meter_samples, node_bins, parents,
arrivals, peer_samples) and the decisions of RUN, folded and exported by
simdb.py into one local suite invocation's source and indexed by the
catalog. Every judge has a right and a wrong decision in RUN, worked by
hand in its comment.

  Truth      the meter samples' truth, the full link's under contention
             scaled by the uplink's rate steps
  Judges     each judge's rows: wrong, how, and its costs
  Sections   the judged, compare and shortfall sections' numbers, the
             warnings, the refusals
  Compare    compare() over synthetic rows: pairs, the bootstrap's
             interval, the order
  Cli        simdb.py decisions-report's tables and JSON

  python3 hack/simlab/tests/test_decisions.py
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
HACK = HERE.parents[1]
sys.path.insert(0, str(HACK))
sys.path.insert(0, str(HERE))

from simlab import bootstrap  # noqa: E402

if __name__ == "__main__":
    bootstrap.engine(__file__)

import golden_cli  # noqa: E402
import simlab  # noqa: E402
from simlab import catalog, decisions, forecast, query, store_host  # noqa: E402

SRC = "suite/wt/dj"
NAMES = {"strims-sim-a": "a", "strims-sim-b": "b", "strims-sim-bare": "bare"}
SEL = forecast.Selection(exp=[SRC], names=NAMES, phases="all")
DISHONEST = 5
SAMPLE_MS = 1000
END_MS = golden_cli.SECS * 1000
C = 100_000
# Each host's truth (avail_bps) and what it wrote (rate_bps): host 1 fills
# its link, the others don't; the seed's link is twice a viewer's.
TRUTH = {0: 2_000_000, 1: 1_000_000, 2: 1_000_000, 3: 1_000_000, 4: 1_000_000, 5: 1_000_000}
RATE = {0: 1_500_000, 1: 800_000, 2: 100_000, 3: 100_000, 4: 100_000, 5: 100_000}
CHILDREN = {0: 2, 1: 2, 2: 1}
# Host 2's uplink: 2 Mbps from the start, a competing upload from 26.5 s
# to 29.5 s, the rate stepping to 1 Mbps at 27.5 s; its samples in the
# contended seconds read 400 kbps, the first after 900 kbps.
CONTENDED = {27_000: 400_000, 28_000: 400_000, 29_000: 400_000, 30_000: 400_000, 31_000: 900_000}
# The chunks: the seed publishes chunk i at 250 i ms (stream i % 2); each
# viewer holds it LAG[host] ms after.
CHUNKS = 160
LAG = {1: 40, 2: 200, 3: 300, 4: 400}

DECISION_COLS = [("t_ms", "BIGINT"), ("node", "BIGINT"), ("n", "BIGINT"), ("swarm", "BIGINT"), ("peer", "BIGINT"),
                 ("stream", "BIGINT"), ("kind", "VARCHAR"), ("why", "VARCHAR"), ("extra", "BOOLEAN"),
                 ("upload_bps", "BIGINT"), ("committed_bps", "BIGINT"), ("stream_bps", "BIGINT"),
                 ("capacity_bps", "BIGINT"), ("target_permille", "BIGINT"), ("copies", "BIGINT"), ("closed", "BIGINT"),
                 ("action", "VARCHAR"), ("runner_up_peer", "BIGINT"), ("parent", "BIGINT"), ("neighbours", "BIGINT")]
METER_COLS = [("t_ms", "BIGINT"), ("node", "BIGINT"), ("role", "VARCHAR"), ("capacity_bps", "BIGINT"),
              ("avail_bps", "BIGINT"), ("rate_bps", "BIGINT"), ("children", "BIGINT")]
BIN_COLS = [("bin", "BIGINT"), ("t_ms", "BIGINT"), ("node", "BIGINT"), ("viewer", "BIGINT"), ("up_queue_ms", "BIGINT"),
            ("push_wait_p50_ms", "BIGINT")]
PARENT_COLS = [("t_ms", "BIGINT"), ("node", "BIGINT"), ("n", "BIGINT"), ("stream", "BIGINT"), ("parent", "BIGINT"),
               ("reason", "VARCHAR")]
ARRIVAL_COLS = [("t_ms", "BIGINT"), ("node", "BIGINT"), ("viewer", "BIGINT"), ("seq", "BIGINT"), ("how", "VARCHAR"),
                ("peer", "BIGINT"), ("parent", "BIGINT"), ("released_ms", "BIGINT"), ("incarnation", "BIGINT")]
PEER_COLS = [("t_ms", "BIGINT"), ("node", "BIGINT"), ("peer", "BIGINT"), ("rtt_ms", "BIGINT")]


def d(t, node, kind, peer=None, stream=0, why=None, **kw):
    """A decision row's columns by name (n numbered later)."""
    return {"t_ms": t, "node": node, "swarm": 0, "peer": peer, "stream": stream, "kind": kind, "why": why, **kw}


def adm(t, node, kind, peer, why="measured", committed=None, capacity=None, target=700, extra=False, stream=0):
    return d(t, node, kind, peer, stream, why, extra=extra, upload_bps=committed, committed_bps=committed,
             stream_bps=C, capacity_bps=capacity, target_permille=500 if extra and target == 700 else target)


# The decisions of arm a's runs, each judge's right and wrong cases:
RUN = [
    # admit (host 1's truth 1 Mbps, u0 0.7: room 700k - committed, c 100k)
    adm(5000, 1, "admitted", 2, committed=300_000, capacity=1_000_000),   # room 400k: right
    adm(6000, 1, "admitted", 3, committed=650_000, capacity=1_000_000),   # room 50k: wrong
    d(7000, 3, "push_late", 1), d(8000, 3, "push_miss", 1),               # its child's late and missed pushes
    d(17000, 3, "push_miss", 1),                                          # past the horizon
    # an extra stream's, u0 0.5 (host 2, 1 Mbps): room 50k, wrong; at 0.7 it would be right
    adm(11000, 2, "admitted", 3, committed=450_000, capacity=1_000_000, extra=True, stream=1),
    # decline (host 4 gets a parent at 12 s: its time to one 12 s - t)
    adm(4000, 1, "rejected", 5, why="unmeasured", committed=200_000),     # no capacity read: wrong, apart
    adm(7000, 1, "rejected", 4, committed=400_000, capacity=600_000),     # S 80k, all the meter's
    adm(8000, 1, "rejected", 4, committed=400_000, capacity=1_000_000, target=420),  # S 80k, the margin's
    adm(9000, 1, "rejected", 4, committed=400_000, capacity=800_000, target=500),    # S 100k, both
    adm(10000, 1, "rejected", 4, committed=650_000, capacity=1_000_000),  # room 50k: right
    # silent_decline
    d(12000, 1, "rejected", DISHONEST, why="silent"),                     # dishonest: right
    d(13000, 1, "rejected", 3, why="silent"),                             # honest: wrong
    # shed: 750k committed, 2 closed, so 550k kept: room 150k keeps one (wrong), not two (right)
    d(20000, 1, "shed", 2, why="saturated", committed_bps=750_000, closed=2),
    d(20000, 1, "shed", 3, why="saturated", committed_bps=750_000, closed=2),
    # 500k kept, room 200k, but the queue stands at 35 s: right; it also covers that bin's no_shed
    d(34500, 1, "shed", 3, why="saturated", committed_bps=600_000, closed=1),
    # seed_copies (the seed's 2 Mbps pays floor(0.7 * 2M / (100k * 2 streams)) = 7, capped by 5 neighbours)
    d(1000, 0, "seed_first_wave", copies=5, neighbours=5, stream_bps=C),  # even: right
    d(15000, 0, "seed_budget", why="check", copies=3, stream_bps=C),      # below: wrong
    adm(16000, 0, "rejected", 3, why="seed_no_copy"),                     # its SeedNoCopy declines
    adm(17000, 0, "rejected", 4, why="seed_no_copy"),
    d(22000, 0, "seed_window", copies=5, stream_bps=C),                   # even: right
    d(30000, 0, "seed_budget", why="check", copies=8, stream_bps=C),      # above: wrong
    # parent_choice (hold lags: host 1 40 ms, host 2 200 ms)
    d(2000, 3, "parent_choice", 2, action="switch", runner_up_peer=1, parent=1),  # 200 vs 40: wrong
    d(2500, 3, "parent_choice", 1, action="graft", runner_up_peer=2),     # 40 vs 200: right
    d(3000, 4, "parent_choice", 1, action="graft", runner_up_peer=2),     # 40 + 600 / 2 vs 200: wrong
    d(3500, 4, "parent_choice", None, action="none"),                     # no choice: not judged
    # prune
    d(5000, 2, "pruned", 1, why="lossy"),                                 # 40 vs the seed's 0: right
    d(25000, 4, "pruned", 3, why="lossy"),                                # 300 vs pull's 1000: wrong
]
# Arm b's: RUN and one more false decline (host 4 had a parent then).
MORE = [adm(14000, 1, "rejected", 4, committed=400_000, capacity=600_000)]
PARENTS = [(0, 1, 0, 0, "open"), (0, 1, 1, 0, "open"), (0, 2, 0, 1, "open"), (5100, 2, 0, 0, "switch"),
           (6000, 3, 0, 1, "open"), (12000, 4, 0, 3, "open"), (25000, 4, 0, -1, "prune")]
# node_bins (bin start, host, uplink queue ms): host 1's at 10 s short, at
# 34.9 s standing; host 2's at 29.9 s standing, no shed by it.
BINS = [(10000, 1, 5), (34900, 1, 1500), (29900, 2, 1200)]
RTT = [(0, 4, 1, 600)]


def decision_rows(rows):
    made = {}
    out = []
    for r in sorted(rows, key=lambda r: (r["t_ms"], r["node"])):
        n = made.get(r["node"], 0)
        made[r["node"]] = n + 1
        out.append(tuple({**r, "n": n}.get(c) for c, _ in DECISION_COLS))
    return out


def meter_rows():
    out = []
    for node in TRUTH:
        role = "seed" if node == 0 else "hostile" if node == DISHONEST else "honest"
        for t in range(SAMPLE_MS, END_MS + 1, SAMPLE_MS):
            avail = CONTENDED.get(t, TRUTH[node]) if node == 2 else TRUTH[node]
            out.append((t, node, role, avail, avail, RATE[node], CHILDREN.get(node, 0)))
    return out


def arrival_rows():
    out = []
    for seq in range(CHUNKS):
        pub = 250 * seq
        out.append((pub, 0, -1, seq, "own", -1, -1, -1, 0))
        for node, lag in LAG.items():
            out.append((pub + lag, node, node - 1, seq, "push", -1, -1, -1, 0))
    return out


def numbered(rows):
    made = {}
    out = []
    for t, node, st, parent, reason in sorted(rows):
        out.append((t, node, made.get(node, 0), st, parent, reason))
        made[node] = made.get(node, 0) + 1
    return out


def build(root):
    """The fixture's cache under `root` (target/sim-db), and an empty git
    repository (its main checkout)."""
    sm = golden_cli.simdb_test().simdb
    os.environ["SIM_DB_ROOT"] = str(root / "target" / "sim-db")
    jobs = []
    for arm, seed in [("a", 1), ("a", 2), ("b", 1), ("b", 2), ("bare", 1)]:
        label = f"strims-sim-{arm}"
        jd = root / "jobs" / f"{arm}-{seed}"
        rec = golden_cli.job_dir(jd, (SRC, f"{label}:star-5:{seed}", "strims-sim", "calibration_star", "star-5", label,
                                      seed, golden_cli.SS_ENV, golden_cli.T0, None))
        if arm != "bare":
            golden_cli.write_table(jd, "decisions", DECISION_COLS, decision_rows(RUN + (MORE if arm == "b" else [])))
        golden_cli.write_table(jd, "meter_samples", METER_COLS, meter_rows())
        golden_cli.write_table(jd, "node_bins", BIN_COLS, [(t // golden_cli.BIN_MS, t, node, node - 1, q, 0)
                                                            for t, node, q in BINS])
        golden_cli.write_table(jd, "parents", PARENT_COLS, numbered(PARENTS))
        golden_cli.write_table(jd, "arrivals", ARRIVAL_COLS, arrival_rows())
        golden_cli.write_table(jd, "peer_samples", PEER_COLS, RTT)
        head, *lines = (jd / "viewers.csv").read_text().splitlines()
        cols = head.split(",")
        viewers = [line.split(",") for line in lines]
        for v in viewers:
            if v[cols.index("host")] == str(DISHONEST):
                v[cols.index("hostile")] = "true"
        (jd / "viewers.csv").write_text("\n".join([head, *(",".join(v) for v in viewers)]) + "\n")
        head, *lines = (jd / "events.csv").read_text().splitlines()
        lines += ["0,uplink_rate,2,-1,2000000,", "26500000,competing_start,2,-1,0,",
                  "27500000,uplink_rate,2,-1,1000000,", "29500000,competing_stop,2,-1,0,"]
        lines.sort(key=lambda line: int(line.split(",")[0]))
        (jd / "events.csv").write_text("\n".join([head, *lines]) + "\n")
        meta = json.loads((jd / "series_meta.json").read_text())
        (jd / "series_meta.json").write_text(json.dumps(meta | {"seed": 0, "streams": 2, "hostile": [DISHONEST - 1]}))
        jobs.append(rec)
    db = root / "store.duckdb"
    sm.fold(db, jobs, SRC)
    sm.export(db, root / "target" / "sim-db" / "cache" / SRC)
    db.unlink()
    subprocess.run(["git", "init", "-q", str(root)], check=True)


class Fixture(unittest.TestCase):
    """The fixture under a scratch root, indexed once, with its judged
    decisions and the report's sections."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory(prefix="simlab-decisions-")
        cls.root = Path(cls.tmp.name)
        saved = os.environ.get("SIM_DB_ROOT")
        try:
            build(cls.root)
            with cls.patched(cls):
                catalog.index(2, lambda e: None)
                with forecast.connected() as c:
                    cls.warned = decisions.prepare(c, SEL)
                    r = c.execute("SELECT j.*, s.arm, s.seed FROM dj_judged j JOIN dj_sel s USING (k, src)")
                    names = [x[0] for x in r.description]
                    cls.judged = [dict(zip(names, row)) for row in r.fetchall()]
                    r = c.execute("SELECT * FROM dj_truth WHERE node = 2 ORDER BY t_ms")
                    names = [x[0] for x in r.description]
                    cls.truth = [dict(zip(names, row)) for row in r.fetchall()]
                cls.results = {s: r.records() for s, r in decisions.report(SEL, base="a", warn=[].append).items()}
        finally:
            os.environ.pop("SIM_DB_ROOT", None)
            if saved is not None:
                os.environ["SIM_DB_ROOT"] = saved

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def patched(self):
        stack = mock.patch.multiple(store_host, main_checkout=lambda: self.root)
        env = mock.patch.dict(os.environ, {"SIM_DB_ROOT": str(self.root / "target" / "sim-db"), "TZ": "UTC"})
        sm = mock.patch.object(simlab.simdb(), "main_checkout", lambda: self.root)

        class Both:
            def __enter__(s):
                for p in (stack, env, sm):
                    p.start()

            def __exit__(s, *exc):
                for p in (sm, env, stack):
                    p.stop()

        return Both()

    def setUp(self):
        p = self.patched()
        p.__enter__()
        self.addCleanup(p.__exit__, None, None, None)

    def row(self, kind, t_ms, node, arm="a", seed=1, n=None):
        key = (kind, t_ms, node, arm, seed)
        got = [r for r in self.judged if (r["kind"], r["t_ms"], r["node"], r["arm"], r["seed"]) == key]
        if n is not None:
            got = got[n:n + 1]
        self.assertEqual(len(got), 1, f"{kind} {t_ms} {node}: {got}")
        return got[0]

    def rows(self, section, **want):
        return [r for r in self.results[section] if all(r.get(k) == v for k, v in want.items())]

    def one(self, section, **want):
        got = self.rows(section, **want)
        self.assertEqual(len(got), 1, f"{section} {want}: {got}")
        return got[0]

    def close(self, got, want):
        """`got`, a list of numbers, is `want` to rounding."""
        self.assertEqual(len(got), len(want), got)
        for g, w in zip(got, want):
            self.assertAlmostEqual(g, w, places=3)


class Truth(Fixture):
    def test_the_full_link_under_contention(self):
        by = {r["t_ms"]: r for r in self.truth}
        # Uncontended: avail_bps.
        self.assertEqual((by[26_000]["truth_bps"], by[26_000]["contended"]), (1_000_000, False))
        # Its window overlaps the competing upload: the last uncontended
        # truth (1 Mbps at 2 Mbps), scaled by the rate's step to 1 Mbps.
        self.assertEqual((by[27_000]["truth_bps"], by[27_000]["contended"]), (1_000_000, True))
        self.assertEqual(by[28_000]["truth_bps"], 500_000)
        self.assertEqual(by[30_000]["truth_bps"], 500_000)
        # Past the upload's end: avail_bps again.
        self.assertEqual((by[31_000]["truth_bps"], by[31_000]["contended"]), (900_000, False))
        self.assertEqual({r["dt_ms"] for r in self.truth}, {SAMPLE_MS})


class Judges(Fixture):
    def test_admit(self):
        right, wrong = self.row("admit", 5000, 1), self.row("admit", 6000, 1)
        self.assertEqual((right["wrong"], right["how"], right["room_bps"]), (False, "room", 400_000))
        self.assertEqual((wrong["wrong"], wrong["how"], wrong["room_bps"]), (True, "no_room", 50_000))
        # Its child's late and missed pushes in the horizon; the node's
        # mean queue then.
        self.assertEqual((wrong["late"], wrong["missed"], wrong["queue_ms"]), (1, 1, 5))
        # An extra stream's target is 0.5: 50k of room.
        extra = self.row("admit", 11000, 2)
        self.assertEqual((extra["wrong"], extra["room_bps"]), (True, 50_000))

    def test_decline(self):
        right = self.row("decline", 10000, 1)
        self.assertEqual((right["wrong"], right["room_bps"]), (False, 50_000))
        for t, parent_s in ((7000, 5), (8000, 4), (9000, 3)):
            r = self.row("decline", t, 1)
            # Host 4's next parent is host 3 (2 hops from the seed) at 12
            # s; host 1 is 1 hop.
            self.assertEqual((r["wrong"], r["parent_s"], r["depth"], r["rule"]), (True, parent_s, 1, "measured"))
        # Unmeasured: judged by the truth all the same; host 5 never gets
        # a parent: censored at the run's end.
        r = self.row("decline", 4000, 1)
        self.assertEqual((r["wrong"], r["parent_s"], r["shortfall_bps"]), (True, 36, None))

    def test_the_shortfall(self):
        r = self.row("decline", 7000, 1)
        self.close([r["shortfall_bps"], r["meter_bps"], r["margin_bps"]], [80_000, 80_000, 0])
        r = self.row("decline", 8000, 1)
        self.close([r["shortfall_bps"], r["meter_bps"], r["margin_bps"]], [80_000, 0, 80_000])
        # S 100k; m = 0.7 (1M - 800k) = 140k, g = (0.7 - 0.5) 800k = 160k.
        r = self.row("decline", 9000, 1)
        self.assertAlmostEqual(r["shortfall_bps"], 100_000)
        self.assertAlmostEqual(r["meter_bps"], 100_000 * 140 / 300)
        self.assertAlmostEqual(r["margin_bps"], 100_000 * 160 / 300)

    def test_silent_decline(self):
        right, wrong = self.row("silent_decline", 12000, 1), self.row("silent_decline", 13000, 1)
        self.assertEqual((right["wrong"], right["how"]), (False, "dishonest"))
        self.assertEqual((wrong["wrong"], wrong["how"], wrong["parent_s"]), (True, "honest", 0))

    def test_shed(self):
        first, second = (self.row("shed", 20000, 1, n=i) for i in (0, 1))
        self.assertEqual({(first["wrong"], first["room_bps"]), (second["wrong"], second["room_bps"])},
                         {(True, 150_000), (False, 150_000)})
        # Room for it, but its queue stood in the horizon.
        stood = self.row("shed", 34500, 1)
        self.assertEqual((stood["wrong"], stood["room_bps"], stood["how"]), (False, 200_000, "no_room"))

    def test_no_shed(self):
        got = {(r["node"], r["t_ms"]): (r["wrong"], r["how"]) for r in self.judged
               if r["kind"] == "no_shed" and (r["arm"], r["seed"]) == ("a", 1)}
        # Bins end at their start + 100 ms; host 1's standing bin follows a
        # shed.
        self.assertEqual(got, {(1, 10100): (False, None), (1, 35000): (False, "stood"), (2, 30000): (True, "stood")})

    def test_seed_copies(self):
        got = {r["t_ms"]: r for r in self.judged if r["kind"] == "seed_copies" and (r["arm"], r["seed"]) == ("a", 1)}
        self.assertEqual({t: (r["wrong"], r["how"]) for t, r in got.items()},
                         {1000: (False, "even"), 15000: (True, "below"), 22000: (False, "even"),
                          30000: (True, "above")})
        # Below: 2 copies short for 7 s, the truth's reached at 22 s, two
        # SeedNoCopy declines meanwhile.
        self.assertEqual((got[15000]["copy_s"], got[15000]["reach_s"], got[15000]["no_copy"]), (14, 7, 2))
        # Above: 3 over until the run's end, never back.
        self.assertEqual((got[30000]["copy_s"], got[30000]["reach_s"], got[30000]["no_copy"]), (30, 10, 0))

    def test_parent_choice(self):
        self.assertEqual((self.row("parent_choice", 2000, 3)["wrong"], self.row("parent_choice", 2000, 3)["lag_ms"]),
                         (True, 160))
        self.assertEqual(self.row("parent_choice", 2500, 3)["wrong"], False)
        # Host 1's lag 40 ms plus half the round trip to it (600 ms).
        r = self.row("parent_choice", 3000, 4)
        self.assertEqual((r["wrong"], r["lag_ms"]), (True, 140))
        self.assertFalse([r for r in self.judged if r["kind"] == "parent_choice" and r["t_ms"] == 3500])

    def test_prune(self):
        right, wrong = self.row("prune", 5000, 2), self.row("prune", 25000, 4)
        self.assertEqual((right["wrong"], right["how"], right["lag_ms"]), (False, "replaced", -40))
        self.assertEqual((wrong["wrong"], wrong["how"], wrong["lag_ms"]), (True, "pruned_sooner", 700))

    def test_roles_and_fill(self):
        self.assertEqual({(r["node"], r["role"]) for r in self.judged},
                         {(0, "seed"), (1, "relay"), (2, "relay"), (3, "leaf"), (4, "leaf")})
        self.assertEqual({r["fill"] for r in self.judged if r["node"] == 1}, {"filled"})
        self.assertEqual({r["fill"] for r in self.judged if r["node"] == 2}, {"unfilled"})
        # The dishonest host's rows aren't judged; the run without
        # decisions has none.
        self.assertFalse([r for r in self.judged if r["node"] == DISHONEST or r["arm"] == "bare"])


class Sections(Fixture):
    def test_judged(self):
        # Two runs of a: host 1's 40 s each, the relays' filled minutes.
        mins = 80 / 60
        r = self.one("judged", arm="a", kind="decline", role="relay", fill="filled")
        self.assertEqual((r["runs"], r["decisions"], r["judged"], r["wrong"]), (2, 10, 10, 8))
        self.assertAlmostEqual(r["error_rate"], 0.8)
        self.assertAlmostEqual(r["node_min"], mins)
        self.assertAlmostEqual(r["regret"], 8 / mins)
        self.assertAlmostEqual(r["parent_s"], 2 * (36 + 5 + 4 + 3) / mins)
        self.assertAlmostEqual(r["depth"], 1)
        r = self.one("judged", arm="a", kind="seed_copies", role="seed", fill="filled")
        self.assertEqual((r["decisions"], r["wrong"]), (8, 4))
        self.assertAlmostEqual(r["copy_s"], 2 * (14 + 30) / mins)
        self.assertAlmostEqual(r["reach_s"], 8.5)
        self.assertAlmostEqual(r["no_copy"], 4 / mins)
        r = self.one("judged", arm="a", kind="parent_choice", role="leaf", fill="unfilled")
        self.assertEqual((r["decisions"], r["wrong"]), (6, 4))
        self.assertAlmostEqual(r["lag_s"], 2 * 0.3 / (2 * mins))
        self.assertFalse(self.rows("judged", arm="bare"))

    def test_compare(self):
        rows = self.rows("compare", arm="b", base="a")
        top = rows[0]
        self.assertEqual((top["kind"], top["role"], top["pairs"], top["seeds"]), ("decline", "relay", 2, 2))
        # The relays' node-minutes: hosts 1 and 2, 80 s a run; one more
        # false decline a run.
        mins = 80 / 60
        self.assertAlmostEqual(top["base_regret"], 4 / mins)
        self.assertAlmostEqual(top["regret_change"], 1 / mins)
        # Every resample the same: the interval is the change, read
        # through the sketch (at most 1/129 under).
        for x in (top["regret_lo"], top["regret_hi"]):
            self.assertAlmostEqual(x, 1 / mins, delta=1 / mins / 129)
        # Host 4 had a parent at 14 s: no cost added.
        self.assertEqual((top["cost_unit"], top["cost_change"]), ("s", 0))
        every = self.one("compare", arm="b", kind="decline", role="all")
        self.assertAlmostEqual(every["regret_change"], 1 / (200 / 60))
        for r in rows[2:]:
            self.assertAlmostEqual(r["regret_change"], 0)

    def test_shortfall(self):
        r = self.one("shortfall", arm="a", role="relay")
        self.assertEqual((r["runs"], r["declines"], r["unmeasured"]), (2, 6, 2))
        self.assertAlmostEqual(r["shortfall_bps"], 260_000 / 3)
        self.assertAlmostEqual(r["meter_share"], (80 + 100 * 140 / 300) / 260)
        self.assertAlmostEqual(r["margin_share"], (80 + 100 * 160 / 300) / 260)

    def test_warnings_and_refusals(self):
        self.assertEqual(self.warned, [f"decisions: 1 runs wrote no decisions ({query.knobs_text('decisions')} "
                                       "writes them): left out of every section"])
        with self.assertRaisesRegex(ValueError, "no section 'x'"):
            decisions.report(SEL, ["x"])
        with self.assertRaisesRegex(ValueError, "no dim 'seed'"):
            decisions.report(SEL, by=("seed",))
        with self.assertRaises(query.Refused):
            decisions.report(forecast.Selection(exp=[SRC], arm=["strims-sim-bare"], phases="all"),
                             warn=[].append)

    def test_by_cell_and_phase(self):
        got = decisions.report(SEL, ["judged", "shortfall"], by=("cell", "phase"), warn=[].append)
        judged = got["judged"].records()
        self.assertEqual({r["cell"] for r in judged}, {"star-5"})
        self.assertEqual(sum(r["wrong"] for r in judged if (r["arm"], r["kind"]) == ("a", "decline")), 8)
        self.assertEqual(sum(r["declines"] for r in got["shortfall"].records() if r["arm"] == "a"), 6)


class Compare(unittest.TestCase):
    def rows(self):
        out = []
        for arm, extra in (("base", 0), ("new", 1)):
            for seed in (1, 2, 3):
                for cell in ("x", "y"):
                    wrong = 2 + (extra * seed if cell == "x" else 0)
                    out.append({"arm": arm, "cell": cell, "seed": seed, "kind": "admit", "role": "relay",
                                "node_min": 2.0, "wrong": wrong, "judged": 10, "cost": 3 * wrong})
        # A pair the base lacks: left out.
        out.append({"arm": "new", "cell": "z", "seed": 1, "kind": "admit", "role": "relay", "node_min": 1.0,
                    "wrong": 50, "judged": 50, "cost": 0})
        return out

    def test_pairs_and_the_interval(self):
        (r,) = decisions.compare(self.rows(), "base").records()
        self.assertEqual((r["pairs"], r["seeds"]), (6, 3))
        self.assertAlmostEqual(r["base_regret"], 1.0)
        # Seeds' extra 1 + 2 + 3 over 12 node-minutes.
        self.assertAlmostEqual(r["regret_change"], 0.5)
        self.assertLessEqual(r["regret_lo"], r["regret_change"])
        self.assertGreaterEqual(r["regret_hi"], r["regret_change"])
        self.assertGreaterEqual(r["regret_lo"], 0.25)
        self.assertLessEqual(r["regret_hi"], 0.75)
        self.assertAlmostEqual(r["cost_change"], 1.5)
        self.assertEqual(decisions.compare(self.rows(), "base").records(), [r])

    def test_the_base(self):
        self.assertEqual(decisions.compare(self.rows()).records()[0]["base"], "base")
        with self.assertRaisesRegex(ValueError, "no arm 'other'"):
            decisions.compare(self.rows(), "other")
        self.assertEqual(decisions.compare([]).records(), [])


class Cli(Fixture):
    def same(self, got, want):
        """`got` is `want`, its numbers to rounding: a float sum's last
        digit depends on the order DuckDB's threads add it in."""
        if isinstance(want, dict):
            self.assertEqual(sorted(got), sorted(want))
            for k in want:
                self.same(got[k], want[k])
        elif isinstance(want, list):
            self.assertEqual(len(got), len(want))
            for g, w in zip(got, want):
                self.same(g, w)
        elif isinstance(want, float):
            self.assertAlmostEqual(got, want)
        else:
            self.assertEqual(got, want)

    def cli(self, *args):
        env = golden_cli.environment(self.root)
        p = subprocess.run([sys.executable, str(golden_cli.SIMDB), "decisions-report", *args], env=env,
                           capture_output=True, text=True)
        self.assertEqual(p.returncode, 0, p.stderr)
        return p.stdout

    def test_its_tables_and_json(self):
        names = [f"--name={arm}={label}" for label, arm in NAMES.items()]
        text = self.cli("--exp", SRC, *names, "--base", "a")
        self.assertTrue(text.startswith("## judged\n"))
        self.assertIn("## compare\n", text)
        self.assertIn("## shortfall\n", text)
        got = json.loads(self.cli("--exp", SRC, *names, "--base", "a", "--json"))
        self.assertEqual(sorted(got), ["compare", "judged", "shortfall", "warnings"])
        self.same({s: got[s] for s in decisions.SECTIONS}, self.results)
        self.assertEqual(got["warnings"], self.warned)


if __name__ == "__main__":
    unittest.main()
