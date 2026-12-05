#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""simlab.decisions over a fixture catalog of its own: golden_cli's job
dirs of cell star-5 (the seed host 0, viewers on hosts 1-5, host 4's
uplink too thin to carry the stream, host 5 dishonest), arm a at seeds 1
and 2, arm b at the same seeds with one more false decline and two
admissions, and arm bare's run without decisions, each with the truth
tables the judges read (meter_samples, node_bins, parents, arrivals,
peer_samples, hosts) and the decisions of RUN in two swarms, folded and
exported by simdb.py into one local suite invocation's source and
indexed by the catalog. Every judge has a right and a wrong decision in
RUN, worked by hand in its comment.

  Truth      the meter samples' truth, the full link's under contention
             scaled by the uplink's rate steps
  Judges     each judge's rows: wrong, how, and its costs
  Findings   a case each of what the judges set apart or charge once:
             overload, waits, a shed's cost, roles, dishonest parents,
             unmeasured rows
  Sections   the judged, compare and shortfall sections' numbers, the
             warnings, the refusals
  Compare    compare() over synthetic rows: pairs, the bootstrap's
             interval within cells, the ranking by cost
  Cli        simdb.py decisions-report's tables and JSON

  python3 hack/simlab/tests/test_decisions.py
"""

import json
import math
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
# The stream's rate: a subscriber of one of its 2 streams costs C at
# PUSH_OVERHEAD, a copy 200 kB/s, which 0.7 of an uplink of 285.7 kB/s
# or more pays for.
RATE_BPS = 160_000
# Each host's uplink: host 4's can't carry the stream.
UP = {0: 2_000_000, 1: 1_000_000, 2: 1_000_000, 3: 1_000_000, 4: 250_000, 5: 1_000_000}
# Each host's truth (avail_bps) and what it wrote (rate_bps): hosts 0 and 1
# fill their links, the others don't.
TRUTH = {0: 2_000_000, 1: 1_000_000, 2: 1_000_000, 3: 1_000_000, 4: 250_000, 5: 1_000_000}
RATE = {0: 1_500_000, 1: 800_000, 2: 100_000, 3: 100_000, 4: 100_000, 5: 100_000}
# Host 2's 8 children at C commit 800 kB/s, past 0.7 of its truth.
CHILDREN = {0: 2, 1: 2, 2: 8}
# Host 2's uplink: 2 Mbps from the start, a competing upload from 26.5 s
# to 29.5 s, the rate stepping to 1 Mbps at 27.5 s; its samples in the
# contended seconds read 400 kbps, the first after 900 kbps.
CONTENDED = {27_000: 400_000, 28_000: 400_000, 29_000: 400_000, 30_000: 400_000, 31_000: 900_000}
# The chunks: the seed publishes chunk i at 250 i ms (stream i % 2); each
# viewer holds it LAG[host] ms after, the dishonest one soonest.
CHUNKS = 160
LAG = {1: 40, 2: 200, 3: 300, 4: 400, 5: 10}

DECISION_COLS = [("t_ms", "BIGINT"), ("node", "BIGINT"), ("n", "BIGINT"), ("swarm", "BIGINT"), ("peer", "BIGINT"),
                 ("stream", "BIGINT"), ("kind", "VARCHAR"), ("why", "VARCHAR"), ("extra", "BOOLEAN"),
                 ("upload_bps", "BIGINT"), ("committed_bps", "BIGINT"), ("others_bps", "BIGINT"),
                 ("stream_bps", "BIGINT"), ("capacity_bps", "BIGINT"), ("target_permille", "BIGINT"),
                 ("copies", "BIGINT"), ("closed", "BIGINT"), ("action", "VARCHAR"), ("runner_up_peer", "BIGINT"),
                 ("parent", "BIGINT"), ("neighbours", "BIGINT")]
METER_COLS = [("t_ms", "BIGINT"), ("node", "BIGINT"), ("role", "VARCHAR"), ("capacity_bps", "BIGINT"),
              ("avail_bps", "BIGINT"), ("rate_bps", "BIGINT"), ("children", "BIGINT")]
BIN_COLS = [("bin", "BIGINT"), ("t_ms", "BIGINT"), ("node", "BIGINT"), ("viewer", "BIGINT"), ("up_queue_ms", "BIGINT"),
            ("push_wait_p50_ms", "BIGINT")]
PARENT_COLS = [("t_ms", "BIGINT"), ("node", "BIGINT"), ("n", "BIGINT"), ("stream", "BIGINT"), ("parent", "BIGINT"),
               ("reason", "VARCHAR")]
ARRIVAL_COLS = [("t_ms", "BIGINT"), ("node", "BIGINT"), ("viewer", "BIGINT"), ("seq", "BIGINT"), ("how", "VARCHAR"),
                ("peer", "BIGINT"), ("parent", "BIGINT"), ("released_ms", "BIGINT"), ("incarnation", "BIGINT")]
PEER_COLS = [("t_ms", "BIGINT"), ("node", "BIGINT"), ("peer", "BIGINT"), ("rtt_ms", "BIGINT")]
HOST_COLS = [("node", "BIGINT"), ("name", "VARCHAR"), ("role", "VARCHAR"), ("up_bps", "BIGINT")]


def d(t, node, kind, peer=None, stream=0, why=None, **kw):
    """A decision row's columns by name (n numbered later), in the first
    swarm unless `kw` names another."""
    return {"t_ms": t, "node": node, "swarm": 0, "peer": peer, "stream": stream, "kind": kind, "why": why, **kw}


def adm(t, node, kind, peer, why="measured", committed=None, capacity=None, target=700, extra=False, stream=0,
        cost=C, swarm=0):
    return d(t, node, kind, peer, stream, why, swarm=swarm, extra=extra, upload_bps=committed,
             committed_bps=committed, stream_bps=cost, capacity_bps=capacity,
             target_permille=500 if extra and target == 700 else target)


def shed(t, node, peer, committed, closed, stream=0):
    return d(t, node, "shed", peer, stream, "saturated", committed_bps=committed, others_bps=0, closed=closed)


# The decisions of arm a's runs, each judge's right and wrong cases:
RUN = [
    # admit (host 1's truth 1 Mbps, u0 0.7: room 700k - committed, c 100k)
    adm(5000, 1, "admitted", 2, committed=300_000, capacity=1_000_000),   # room 400k: right
    adm(6000, 1, "admitted", 3, committed=650_000, capacity=1_000_000),   # room 50k: wrong
    # its child's late and missed pushes in its horizon (6 s, 16 s]: the
    # one at 16 s in, the one at 17 s past it
    d(7000, 3, "push_late", 1), d(8000, 3, "push_miss", 1), d(16000, 3, "push_miss", 1), d(17000, 3, "push_miss", 1),
    # another child's (host 2's), and its child's in the second swarm: not its
    d(8050, 2, "push_miss", 1), d(9000, 2, "push_late", 1), d(9500, 3, "push_miss", 1, swarm=1),
    # host 3, room exactly c (700k - 600k): right
    adm(11500, 3, "admitted", 4, committed=600_000, capacity=1_000_000),
    # an extra stream's, u0 0.5 (host 2, 1 Mbps): room 50k, wrong; at 0.7 it would be right
    adm(11000, 2, "admitted", 3, committed=450_000, capacity=1_000_000, extra=True, stream=1),
    # host 2 with no subscriber's cost yet: its committed push is its other swarms' alone, unmeasured
    adm(3000, 2, "rejected", 3, why="unmeasured", committed=0, cost=0),
    # decline (host 4 is admitted by host 3 at 11.5 s, its parents row at 12 s)
    adm(4000, 1, "rejected", DISHONEST, why="unmeasured", committed=200_000),  # a dishonest child: apart
    adm(7000, 1, "rejected", 4, committed=400_000, capacity=600_000),     # S 80k, all the meter's
    adm(8000, 1, "rejected", 4, committed=400_000, capacity=1_000_000, target=420),  # S 80k, the margin's
    adm(9000, 1, "rejected", 4, committed=400_000, capacity=800_000, target=500),    # S 100k, both
    adm(10000, 1, "rejected", 4, committed=650_000, capacity=1_000_000),  # room 50k: right
    # the second swarm's: host 4 had the first swarm's stream 0 then, and
    # isn't admitted to this one's by the run's end (40 s): its wait is
    # censored. Host 2's truth over (20 s, 30 s] is 850k: room 195k, wrong
    adm(20000, 2, "rejected", 4, why="unmeasured", committed=400_000, swarm=1),
    # silent_decline
    d(12000, 1, "rejected", DISHONEST, why="silent"),                     # dishonest: right
    d(13000, 1, "rejected", 3, why="silent"),                             # honest: wrong
    # shed: 750k committed, 2 closed, so 550k kept: room 150k keeps one (wrong), not two (right);
    # its children's late push at 21 s charged once
    shed(20000, 1, 2, 750_000, 2), shed(20000, 1, 3, 750_000, 2), d(21000, 2, "push_late", 1),
    # host 3's: 500k kept, room 200k keeps both (both wrong); its children's
    # late and missed pushes charged once
    shed(15000, 3, 4, 700_000, 2), shed(15000, 3, 2, 700_000, 2),
    d(16000, 4, "push_miss", 3), d(17000, 4, "push_late", 3),
    # 500k kept, room 200k, but its queue stands at 35 s: right; it also covers that bin's no_shed
    shed(34500, 1, 3, 600_000, 1),
    # host 2's with no subscriber's cost (committed 0, its others'): unmeasured
    shed(25000, 2, 3, 0, 1),
    # no_shed: host 3's miss of host 2's push at 19.95 s, host 2 committing 800k of 1 Mbps
    d(19950, 3, "push_miss", 2, stream=1),
    # seed_copies (the seed's 2 Mbps pays floor(0.7 * 2M / (100k * 2 streams)) = 7, of 10 neighbours)
    d(1000, 0, "seed_first_wave", stream=None, copies=7, neighbours=10, stream_bps=C),  # even: right
    d(15000, 0, "seed_budget", stream=None, why="check", copies=5, stream_bps=C),       # below: wrong
    adm(16000, 0, "rejected", 3, why="seed_no_copy"),                     # its SeedNoCopy declines
    adm(17000, 0, "rejected", 4, why="seed_no_copy"),
    d(22000, 0, "seed_window", stream=None, copies=7, stream_bps=C),      # even: right
    d(30000, 0, "seed_budget", stream=None, why="check", copies=10, stream_bps=C),  # above: wrong
    adm(31000, 0, "rejected", 3, why="seed_no_copy"),                     # while above: not its cost
    # the second swarm's, of 1 stream: 14 paid for, capped by its first wave's 3 neighbours
    d(2000, 0, "seed_first_wave", stream=None, swarm=1, copies=3, neighbours=3, stream_bps=C),  # even: right
    # parent_choice (hold lags: host 1 40 ms, host 2 200 ms, host 3 300 ms, the dishonest host 5 10 ms)
    d(2000, 3, "parent_choice", 2, action="switch", runner_up_peer=1, parent=1),  # 200 vs 40: wrong
    d(2500, 3, "parent_choice", 1, action="graft", runner_up_peer=2),     # 40 vs 200: right
    d(3000, 4, "parent_choice", 1, action="graft", runner_up_peer=2),     # 40 + 600 / 2 vs 200: wrong
    d(3500, 4, "parent_choice", None, action="none"),                     # no choice: not judged
    d(4000, 4, "parent_choice", 1, action="graft", runner_up_peer=3),     # 340 vs 300, within the margin: right
    d(4500, 3, "parent_choice", DISHONEST, action="graft", runner_up_peer=1),  # dishonest, host 1 there: wrong
    # prune
    d(5000, 2, "pruned", 1, why="lossy"),                                 # 40 vs the seed's 0: right
    d(25000, 4, "pruned", 3, why="lossy"),                                # 300 vs pull's 1000: wrong
    # the dishonest host's own: never judged
    adm(5500, DISHONEST, "admitted", 4, committed=650_000, capacity=1_000_000),
]
# Arm b's: RUN, one more false decline (of host 2's stream 1, which host 3
# admits 2 s later) and an admission by host 4.
MORE = [adm(14000, 1, "rejected", 2, committed=400_000, capacity=600_000, stream=1),
        adm(16000, 3, "admitted", 2, committed=100_000, capacity=1_000_000, stream=1),
        adm(14500, 4, "admitted", 3, committed=0, capacity=250_000, stream=1)]
PARENTS = [(0, 1, 0, 0, "open"), (0, 1, 1, 0, "open"), (0, 2, 0, 1, "open"), (5100, 2, 0, 0, "switch"),
           (6000, 3, 0, 1, "open"), (12000, 4, 0, 3, "open"), (25000, 4, 0, -1, "prune")]
# node_bins (bin start, host, uplink queue ms): host 1's at 8 s and 10 s
# short, at 34.9 s standing; host 2's at 19.9 s short, at 29.9 s standing.
BINS = [(8000, 1, 5), (10000, 1, 5), (34900, 1, 60), (19900, 2, 5), (29900, 2, 60)]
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
        golden_cli.write_table(jd, "hosts", HOST_COLS, [(h, "seed" if h == 0 else f"v{h - 1}",
                                                         "seed" if h == 0 else "viewer", up) for h, up in UP.items()])
        head, *lines = (jd / "viewers.csv").read_text().splitlines()
        cols = head.split(",")
        viewers = [line.split(",") for line in lines]
        for v in viewers:
            v[cols.index("up")] = str(UP[int(v[cols.index("host")])])
            if v[cols.index("host")] == str(DISHONEST):
                v[cols.index("hostile")] = "true"
        (jd / "viewers.csv").write_text("\n".join([head, *(",".join(v) for v in viewers)]) + "\n")
        head, *lines = (jd / "events.csv").read_text().splitlines()
        lines += ["0,uplink_rate,2,-1,2000000,", "26500000,competing_start,2,-1,0,",
                  "27500000,uplink_rate,2,-1,1000000,", "29500000,competing_stop,2,-1,0,"]
        lines.sort(key=lambda line: int(line.split(",")[0]))
        (jd / "events.csv").write_text("\n".join([head, *lines]) + "\n")
        meta = json.loads((jd / "series_meta.json").read_text())
        (jd / "series_meta.json").write_text(json.dumps(meta | {"seed": 0, "streams": 2, "rate": RATE_BPS,
                                                                "hostile": [DISHONEST - 1]}))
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
                    cls.roles = c.execute("SELECT s.arm, s.seed, r.node, r.role FROM dj_role r "
                                          "JOIN dj_sel s USING (k, src)").fetchall()
                    cls.minutes = c.execute("SELECT s.arm, s.seed, m.role, sum(m.node_ms) FROM dj_minutes m "
                                            "JOIN dj_sel s USING (k, src) GROUP BY ALL").fetchall()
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
        got = sorted((r for r in self.judged if (r["kind"], r["t_ms"], r["node"], r["arm"], r["seed"]) == key),
                     key=lambda r: r["n"])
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
        # Its child's late and missed pushes in the horizon, its end's
        # included: not another child's, nor its child's in another swarm;
        # the node's mean queue then.
        self.assertEqual((wrong["late"], wrong["missed"], wrong["queue_ms"]), (1, 2, 5))
        # Room exactly a subscriber's cost: room enough.
        exact = self.row("admit", 11500, 3)
        self.assertEqual((exact["wrong"], exact["room_bps"]), (False, C))
        # An extra stream's target is 0.5: 50k of room.
        extra = self.row("admit", 11000, 2)
        self.assertEqual((extra["wrong"], extra["room_bps"]), (True, 50_000))

    def test_decline(self):
        right = self.row("decline", 10000, 1)
        self.assertEqual((right["wrong"], right["room_bps"]), (False, 50_000))
        for t in (7000, 8000, 9000):
            r = self.row("decline", t, 1)
            # Host 4's next parent is host 3 (2 hops from the seed); host 1
            # is 1 hop.
            self.assertEqual((r["wrong"], r["depth"], r["rule"]), (True, 1, "measured"))
        # A rule that read no capacity is judged by the truth all the same.
        r = self.row("decline", 20000, 2)
        self.assertEqual((r["wrong"], r["rule"], r["shortfall_bps"]), (True, "unmeasured", None))
        self.assertAlmostEqual(r["room_bps"], 0.7 * 850_000 - 400_000)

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
        # Host 3 had a parent: it wasn't waiting.
        self.assertEqual((wrong["wrong"], wrong["how"], wrong["wait_s"]), (True, "honest", 0))

    def test_shed(self):
        first, second = (self.row("shed", 20000, 1, n=i) for i in (0, 1))
        self.assertEqual([(first["wrong"], first["room_bps"]), (second["wrong"], second["room_bps"])],
                         [(True, 150_000), (False, 150_000)])
        # The closed children had other parents: no wait.
        self.assertEqual((first["wait_s"], first["censored_s"]), (0, None))

    def test_no_shed(self):
        got = {(r["node"], r["t_ms"]): (r["wrong"], r["how"], r["missed"]) for r in self.judged
               if r["kind"] == "no_shed" and (r["arm"], r["seed"]) == ("a", 1)}
        # Bins end at their start + 100 ms. Host 1's at 8.1 s: a child
        # missed its push, but it committed 200k of 1 Mbps. Its standing
        # bin follows a shed.
        self.assertEqual(got, {(1, 8100): (False, None, 1), (1, 10100): (False, None, 0),
                               (1, 35000): (False, "queue", 0), (2, 20000): (True, "missed", 1),
                               (2, 30000): (True, "queue", 0)})

    def test_seed_copies(self):
        got = {(r["sw"], r["t_ms"]): r for r in self.judged
               if r["kind"] == "seed_copies" and (r["arm"], r["seed"]) == ("a", 1)}
        self.assertEqual({t: (r["wrong"], r["how"]) for t, r in got.items()},
                         {(0, 1000): (False, "even"), (0, 15000): (True, "below"), (0, 22000): (False, "even"),
                          (0, 30000): (True, "above"), (1, 2000): (False, "even")})
        # Below: 2 copies short for 7 s, the truth's reached at 22 s, two
        # SeedNoCopy declines meanwhile.
        below = got[(0, 15000)]
        self.assertEqual((below["copy_s"], below["reach_s"], below["no_copy"]), (14, 7, 2))
        # Above: 3 over until the run's end, never back; its SeedNoCopy
        # decline isn't its cost.
        above = got[(0, 30000)]
        self.assertEqual((above["copy_s"], above["reach_s"], above["no_copy"]), (30, 10, 0))

    def test_parent_choice(self):
        self.assertEqual((self.row("parent_choice", 2000, 3)["wrong"], self.row("parent_choice", 2000, 3)["lag_ms"]),
                         (True, 160))
        self.assertEqual(self.row("parent_choice", 2500, 3)["wrong"], False)
        # Host 1's lag 40 ms plus half the round trip to it (600 ms).
        r = self.row("parent_choice", 3000, 4)
        self.assertEqual((r["wrong"], r["lag_ms"]), (True, 140))
        # 340 against 300: within the switch margin.
        r = self.row("parent_choice", 4000, 4)
        self.assertEqual((r["wrong"], r["how"], r["lag_ms"]), (False, "best", 40))
        self.assertFalse([r for r in self.judged if r["kind"] == "parent_choice" and r["t_ms"] == 3500])

    def test_prune(self):
        right, wrong = self.row("prune", 5000, 2), self.row("prune", 25000, 4)
        self.assertEqual((right["wrong"], right["how"], right["lag_ms"]), (False, "replaced", -40))
        self.assertEqual((wrong["wrong"], wrong["how"], wrong["lag_ms"]), (True, "pruned_sooner", 700))

    def test_fill_and_the_dishonest(self):
        self.assertEqual({r["fill"] for r in self.judged if r["node"] == 1}, {"filled"})
        self.assertEqual({r["fill"] for r in self.judged if r["node"] == 2}, {"unfilled"})
        # The dishonest host's rows aren't judged; the run without
        # decisions has none.
        self.assertFalse([r for r in self.judged if r["node"] == DISHONEST or r["arm"] == "bare"])


class Findings(Fixture):
    """What the judges read as overload, set apart, or charge once."""

    def test_overload_is_a_standing_queue_or_missed_pushes_while_overcommitted(self):
        # Host 2's queue stood at 30 s (60 ms, past STANDING_QUEUE), and its
        # child missed a push at 19.95 s while it committed 800k of 1 Mbps:
        # missed sheds both.
        self.assertEqual(self.row("no_shed", 30000, 2)["wrong"], True)
        self.assertEqual(self.row("no_shed", 20000, 2)["wrong"], True)
        # Room to keep its child, but host 1's queue stood in the horizon:
        # the shed was right.
        stood = self.row("shed", 34500, 1)
        self.assertEqual((stood["wrong"], stood["room_bps"], stood["how"]), (False, 200_000, "no_room"))

    def test_a_wait_is_charged_once(self):
        # Host 4, declined at 7, 8 and 9 s, waited from 7 s to its admission
        # by host 3 at 11.5 s (before its parents row at 12 s): once.
        self.assertEqual([self.row("decline", t, 1)["wait_s"] for t in (7000, 8000, 9000)], [4.5, 0, 0])
        # Cut off at the run's end: censored, apart.
        r = self.row("decline", 20000, 2)
        self.assertEqual((r["wait_s"], r["censored_s"]), (None, 20))
        r = self.one("judged", arm="a", kind="decline", role="carrier", fill="unfilled")
        self.assertEqual((r["censored"], r["wait_s"]), (2, None))
        # A dishonest child's decline is apart: unjudged, no regret.
        r = self.row("decline", 4000, 1)
        self.assertEqual((r["wrong"], r["how"]), (None, "dishonest_child"))
        self.assertEqual(self.one("judged", arm="a", kind="decline", role="carrier", fill="filled")["dishonest"], 2)

    def test_a_shed_actions_cost_is_charged_once(self):
        # Host 3 closed two children it had room for: its children's late
        # and missed pushes after count once.
        first, second = (self.row("shed", 15000, 3, n=i) for i in (0, 1))
        self.assertEqual((first["wrong"], second["wrong"]), (True, True))
        self.assertEqual((first["late"] + second["late"], first["missed"] + second["missed"]), (1, 1))
        r = self.one("judged", arm="a", kind="shed", role="carrier", fill="unfilled")
        self.assertAlmostEqual(r["regret"], 2 * 2 / (160 / 60))

    def test_roles_are_the_scenarios(self):
        roles = {}
        for arm, seed, node, role in self.roles:
            roles.setdefault(node, set()).add(role)
        # The same in every arm, though host 4 admitted a child in arm b
        # alone; the dishonest host has none.
        self.assertEqual(roles, {0: {"seed"}, 1: {"carrier"}, 2: {"carrier"}, 3: {"carrier"}, 4: {"thin"}})
        self.assertEqual({(r["node"], r["role"]) for r in self.judged},
                         {(0, "seed"), (1, "carrier"), (2, "carrier"), (3, "carrier"), (4, "thin")})
        by = {}
        for arm, seed, role, ms in self.minutes:
            by.setdefault((seed, role), set()).add(ms)
        self.assertTrue(all(len(v) == 1 for v in by.values()), by)

    def test_a_dishonest_parent_is_wrong_beside_an_honest_one(self):
        # Host 5 holds chunks 10 ms after publication, but pushes nothing a
        # child can use: its lag reads DEADLINE_MAX, 960 ms over host 1's.
        r = self.row("parent_choice", 4500, 3)
        self.assertEqual((r["wrong"], r["how"], r["lag_ms"]), (True, "dishonest_parent", 960))

    def test_unmeasured_rows_are_apart(self):
        r = self.row("decline", 3000, 2)
        self.assertEqual((r["wrong"], r["how"]), (None, "unmeasured"))
        r = self.row("shed", 25000, 2)
        self.assertEqual((r["wrong"], r["how"]), (None, "unmeasured"))
        r = self.one("judged", arm="a", kind="decline", role="carrier", fill="unfilled")
        self.assertEqual((r["decisions"], r["judged"], r["unmeasured"]), (4, 2, 2))
        r = self.one("judged", arm="a", kind="shed", role="carrier", fill="unfilled")
        self.assertEqual((r["decisions"], r["judged"], r["unmeasured"]), (6, 4, 2))


class Sections(Fixture):
    def test_judged(self):
        # Two runs of a: host 1's 40 s each, the carriers' filled minutes.
        mins = 80 / 60
        r = self.one("judged", arm="a", kind="decline", role="carrier", fill="filled")
        self.assertEqual((r["runs"], r["decisions"], r["judged"], r["wrong"]), (2, 10, 8, 6))
        self.assertAlmostEqual(r["error_rate"], 0.75)
        self.assertAlmostEqual(r["node_min"], mins)
        self.assertEqual(r["unit"], "wait-s")
        self.assertAlmostEqual(r["regret"], 2 * 4.5 / mins)
        self.assertAlmostEqual(r["wrong_rate"], 6 / mins)
        self.assertAlmostEqual(r["wait_s"], 2 * 4.5 / mins)
        self.assertAlmostEqual(r["depth"], 1)
        r = self.one("judged", arm="a", kind="seed_copies", role="seed", fill="filled")
        self.assertEqual((r["decisions"], r["wrong"], r["unit"]), (10, 4, "copy-s"))
        self.assertAlmostEqual(r["copy_s"], 2 * (14 + 30) / mins)
        self.assertAlmostEqual(r["regret"], r["copy_s"])
        self.assertAlmostEqual(r["reach_s"], 8.5)
        self.assertAlmostEqual(r["no_copy"], 4 / mins)
        # Hosts 2 and 3, 160 s over the two runs.
        r = self.one("judged", arm="a", kind="parent_choice", role="carrier", fill="unfilled")
        self.assertEqual((r["decisions"], r["wrong"], r["unit"]), (6, 4, "lag-s"))
        self.assertAlmostEqual(r["lag_s"], 2 * (0.16 + 0.96) / (160 / 60))
        r = self.one("judged", arm="a", kind="parent_choice", role="thin", fill="unfilled")
        self.assertEqual((r["decisions"], r["wrong"]), (4, 2))
        self.assertAlmostEqual(r["regret"], 2 * 0.14 / mins)
        self.assertFalse(self.rows("judged", arm="bare"))

    def test_compare(self):
        rows = self.rows("compare", arm="b", base="a")
        top = rows[0]
        self.assertEqual((top["kind"], top["role"], top["unit"], top["pairs"], top["cells"], top["seeds"]),
                         ("decline", "carrier", "wait-s", 2, 1, 2))
        # The carriers' node-minutes: hosts 1 to 3, 120 s a run; host 2's
        # 2 s wait for its stream 1 more a run.
        mins = 2.0
        self.assertAlmostEqual(top["base_regret"], 4.5 / mins)
        self.assertAlmostEqual(top["regret"], 6.5 / mins)
        self.assertAlmostEqual(top["change"], 2 / mins)
        self.assertAlmostEqual(top["ratio"], 6.5 / 4.5)
        # Every resample the same: the interval is the ratio, read through
        # the sketch (at most 1/129 under).
        for x in (top["ratio_lo"], top["ratio_hi"]):
            self.assertAlmostEqual(x, 6.5 / 4.5, delta=6.5 / 4.5 / 129)
        self.assertAlmostEqual(top["wrong_change"], 1 / mins)
        every = self.one("compare", arm="b", kind="decline", role="all")
        self.assertAlmostEqual(every["ratio"], 6.5 / 4.5)
        self.assertEqual(rows[1], every)
        for r in rows[2:]:
            self.assertAlmostEqual(r["ratio"], 1)

    def test_shortfall(self):
        r = self.one("shortfall", arm="a", role="carrier")
        self.assertEqual((r["runs"], r["declines"], r["rule_unmeasured"]), (2, 6, 2))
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


def synthetic(costs, cells=(("x", (1, 2, 3)),), node_min=2.0):
    """compare()'s rows: `costs` {(arm, kind): f(cell, seed) -> (wrong,
    cost)} over each cell's seeds, role relay."""
    return [{"arm": arm, "cell": cell, "seed": seed, "kind": kind, "role": "relay", "node_min": node_min,
             "wrong": f(cell, seed)[0], "judged": 10, "cost": f(cell, seed)[1]}
            for (arm, kind), f in costs.items() for cell, seeds in cells for seed in seeds]


class Compare(unittest.TestCase):
    def test_the_interval_draws_each_cells_seeds(self):
        # Cell y's cost triples in the arm, cell x's doesn't. Each resample
        # holds each cell's seeds in their numbers, so every one reads the
        # same ratio, (3 * 2 + 2 * 6) / (5 * 2).
        cells = (("x", (1, 2, 3)), ("y", (4, 5)))
        rows = synthetic({("base", "admit"): lambda c, s: (1, 2),
                          ("new", "admit"): lambda c, s: (1, 6 if c == "y" else 2)}, cells)
        rows.append({"arm": "new", "cell": "z", "seed": 1, "kind": "admit", "role": "relay", "node_min": 1.0,
                     "wrong": 50, "judged": 50, "cost": 50})
        (r,) = decisions.compare(rows, "base").records()
        # A pair the base lacks is left out; the fewest seeds of a cell, 2,
        # back the interval.
        self.assertEqual((r["pairs"], r["cells"], r["seeds"]), (5, 2, 2))
        self.assertAlmostEqual(r["ratio"], 1.8)
        for x in (r["ratio_lo"], r["ratio_hi"]):
            self.assertAlmostEqual(x, 1.8, delta=1.8 / 129)
        self.assertAlmostEqual(r["change"], 0.8)
        self.assertEqual(decisions.compare(rows, "base").records(), [r])

    def test_ranked_by_the_rise_in_cost(self):
        rows = synthetic({
            # Ten times the wrong admits at the same cost.
            ("base", "admit"): lambda c, s: (2, 10), ("new", "admit"): lambda c, s: (20, 10),
            # As many wrong declines, at half again their cost.
            ("base", "decline"): lambda c, s: (2, 10), ("new", "decline"): lambda c, s: (2, 15),
            # A cost the base never had.
            ("base", "shed"): lambda c, s: (0, 0), ("new", "shed"): lambda c, s: (1, 1),
            # None either side.
            ("base", "no_shed"): lambda c, s: (0, 0), ("new", "no_shed"): lambda c, s: (0, 0)})
        got = decisions.compare(rows, "base").records()
        self.assertEqual([r["kind"] for r in got], ["shed", "decline", "admit", "no_shed"])
        self.assertEqual([r["ratio"] for r in got], [math.inf, 1.5, 1.0, 1.0])
        self.assertEqual([r["unit"] for r in got], ["pushes", "wait-s", "pushes", "pushes"])
        self.assertAlmostEqual(got[2]["wrong_change"], 9)

    def test_the_base(self):
        rows = synthetic({("base", "admit"): lambda c, s: (1, 2), ("new", "admit"): lambda c, s: (1, 2)})
        self.assertEqual(decisions.compare(rows).records()[0]["base"], "base")
        with self.assertRaisesRegex(ValueError, "no arm 'other'"):
            decisions.compare(rows, "other")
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
