#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""simlab.decisions over a fixture catalog of its own: golden_cli's job
dirs of cell star-5 (the seed host 0, viewers on hosts 1-5, host 4's
uplink too thin to carry a subscriber of one stream of 8, host 5
dishonest), arm a at seeds 1 and 2, arm b at the same seeds with one
more false decline and two admissions, and arm bare's run without
decisions, each with the truth tables the judges read (meter_samples,
node_bins, parents, arrivals, peer_samples, hosts) and the decisions of
RUN in two swarms, folded and exported by simdb.py into one local suite
invocation's source and indexed by the catalog. Every judge has a right
and a wrong decision in RUN, worked by hand in its comment.

  Truth      the meter samples' truth, the full link's under contention
             scaled by the uplink's rate steps; the uplinks' busy share
  Judges     each judge's rows: wrong, how, and its costs
  Findings   a case each of what the judges set apart or charge once:
             overload, waits (censored ones too), a shed's closed
             children, a missed push's one owner, a missed shed's net
             cost, a prune of a delivering parent, roles, dishonest
             parents, unmeasured rows, availability by the answers before
             a check, the seed's copies, a ms's rows read by n
  Sections   the judged, compare and shortfall sections' numbers, the
             warnings, the refusals
  Compare    compare() over synthetic rows: pairs, the bootstrap's
             interval within cells, the ranking by cost with one wrong
             decision's added to each side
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
# The stream's rate over its 8 streams: a subscriber of one stream costs C
# at PUSH_OVERHEAD, a full copy 800 kB/s.
STREAMS = 8
RATE_BPS = 640_000
# Each host's uplink: 0.7 of hosts 1-3's 1 MB/s pays for 7 subscribers of
# one stream, not a full copy; host 4's 150 kB/s link carries 135 kB/s of
# channel bytes (its truth), whose 0.7 pays for none, though 0.7 of its
# link's would.
UP = {0: 8_000_000, 1: 1_000_000, 2: 1_000_000, 3: 1_000_000, 4: 150_000, 5: 1_000_000}
# Each host's truth (avail_bps) and what it wrote (rate_bps): hosts 0 and 1
# fill their links, the others don't.
TRUTH = {0: 8_000_000, 1: 1_000_000, 2: 1_000_000, 3: 1_000_000, 4: 135_000, 5: 1_000_000}
RATE = {0: 6_000_000, 1: 800_000, 2: 100_000, 3: 100_000, 4: 50_000, 5: 100_000}
# Host 2's 8 children at C commit 800 kB/s, past 0.7 of its truth.
CHILDREN = {0: 2, 1: 2, 2: 8}
# Host 2's uplink: 2 Mbps from the start, a competing upload from 26.5 s
# to 29.5 s, the rate stepping to 1 Mbps at 27.5 s; its samples in the
# contended seconds read 400 kbps, the first after 900 kbps.
CONTENDED = {27_000: 400_000, 28_000: 400_000, 29_000: 400_000, 30_000: 400_000, 31_000: 900_000}
# The chunks: the seed publishes chunk i at 250 i ms (stream i % 8, so
# stream 0's every 2 s); each viewer holds it some ms after, pushed by a
# parent or answered (`held`).
CHUNKS = 160


def held(node, pub):
    """Host `node`'s hold of the chunk published at `pub` ms: its lag, how
    it came, and from whom."""
    if node == 1:
        # Pushed by the seed 40 ms after; from 29 s answered by it at 600
        # ms (it had stopped pushing before host 1 pruned it).
        return (40, "push", 0) if pub < 29_000 else (600, "answer", 0)
    if node == 2:
        # Pushed by host 1, by the seed from 4 s (before host 2 pruned host
        # 1 at 5 s), and from 31 s answered by the seed at 230 ms (after
        # host 2 pruned it at 30.5 s).
        if pub < 31_000:
            return (200, "push", 1 if pub < 4_000 else 0)
        return (230, "answer", 0)
    if node == 3:
        # Pushed by host 1; the chunk of 6 s, which its dishonest parent
        # didn't push, answered by the seed at 250 ms.
        return (250, "answer", 0) if pub == 6_000 else (300, "push", 1)
    if node == 4:
        # Pushed by host 3, then answered while it waits for a parent after
        # host 3's shed at 15 s, pushed by host 1 from 17 s, answered after
        # it pruned host 1 at 25 s.
        if pub < 15_000:
            return (400, "push", 3)
        if pub < 17_000 or pub >= 25_000:
            return (900, "answer", 0)
        return (400, "push", 1)
    return (10, "push", 0)


DECISION_COLS = [("t_ms", "BIGINT"), ("node", "BIGINT"), ("n", "BIGINT"), ("swarm", "BIGINT"), ("peer", "BIGINT"),
                 ("stream", "BIGINT"), ("kind", "VARCHAR"), ("why", "VARCHAR"), ("extra", "BOOLEAN"),
                 ("upload_bps", "BIGINT"), ("committed_bps", "BIGINT"), ("others_bps", "BIGINT"),
                 ("stream_bps", "BIGINT"), ("capacity_bps", "BIGINT"), ("target_permille", "BIGINT"),
                 ("copies", "BIGINT"), ("closed", "BIGINT"), ("action", "VARCHAR"), ("runner_up_peer", "BIGINT"),
                 ("parent", "BIGINT"), ("neighbours", "BIGINT"), ("holders", "BIGINT"), ("satellite", "BOOLEAN"),
                 ("votes", "BIGINT"), ("counted", "BOOLEAN"), ("seq", "BIGINT")]
METER_COLS = [("t_ms", "BIGINT"), ("node", "BIGINT"), ("role", "VARCHAR"), ("capacity_bps", "BIGINT"),
              ("avail_bps", "BIGINT"), ("rate_bps", "BIGINT"), ("children", "BIGINT")]
BIN_COLS = [("bin", "BIGINT"), ("t_ms", "BIGINT"), ("node", "BIGINT"), ("viewer", "BIGINT"), ("up_queue_ms", "BIGINT"),
            ("push_waits", "BIGINT"), ("push_wait_p50_ms", "BIGINT"), ("up_bytes", "BIGINT"),
            ("up_ack_bytes", "BIGINT"), ("up_sack_bytes", "BIGINT")]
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
        cost=C, swarm=0, others=None):
    return d(t, node, kind, peer, stream, why, swarm=swarm, extra=extra, upload_bps=committed,
             committed_bps=committed, others_bps=others, stream_bps=cost, capacity_bps=capacity,
             target_permille=500 if extra and target == 700 else target)


def shed(t, node, peer, committed, closed, stream=0):
    return d(t, node, "shed", peer, stream, "saturated", committed_bps=committed, others_bps=0, closed=closed)


# The decisions of arm a's runs, each judge's right and wrong cases:
RUN = [
    # admit (host 1's truth 1 Mbps, u0 0.7: room 700k - committed, c 100k)
    adm(5000, 1, "admitted", 2, committed=300_000, capacity=1_000_000),   # room 400k: right
    adm(6000, 1, "admitted", 3, committed=650_000, capacity=1_000_000),   # room 50k: wrong
    # its child's missed pushes in its horizon (6 s, 16 s] of chunks host 1
    # held in time (it holds a chunk 40 ms after its publication, 200 ms
    # from host 3 one way), the one at 7 s pushed late after (a push_late
    # follows its chunk's push_miss): the one at 16 s in, the one at 17 s
    # past it, the one at 9 s not counted against the parent. Not host 1's:
    # the one at 12 s, of a chunk it held 40 ms after it; the one at 10.9 s,
    # of a chunk it held 110 ms before, too late for its push to reach host
    # 3. Its child's on-time pushes from it until a declined child's next
    # parent at the latest (ALT_WAIT_MS, 7.5 s), what declining it would
    # have lost: the one at 6.5 s, not the one at 7.6 s
    d(7000, 3, "push_miss", 1, seq=24), d(7300, 3, "push_late", 1, seq=24), d(8000, 3, "push_miss", 1, seq=30),
    d(9000, 3, "push_miss", 1, seq=36, counted=False), d(16000, 3, "push_miss", 1, seq=60),
    d(17000, 3, "push_miss", 1, seq=64), d(12000, 3, "push_miss", 1, seq=48), d(10900, 3, "push_miss", 1, seq=43),
    d(6500, 3, "push_hit", 1, seq=20), d(7600, 3, "push_hit", 1, seq=28),
    # another child's (host 2's), and its child's in the second swarm: not its
    d(8050, 2, "push_miss", 1, seq=30), d(9000, 2, "push_late", 1, seq=30), d(9500, 3, "push_miss", 1, swarm=1, seq=34),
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
    # room 50k: right; host 1's other swarms push 600k from here, the
    # later of two rows of the ms (by n) giving them
    adm(10000, 1, "rejected", 4, why="unmeasured", committed=650_000, others=0),
    adm(10000, 1, "rejected", 4, committed=650_000, capacity=1_000_000, others=600_000),
    # host 3's stream 1, which host 2 admits at 11 s: room 300k, wrong, S 80k the meter's; host 3 waits
    # again from 13.5 s (room 300k, rule unmeasured) to the seed's admission at 15.5 s
    adm(9500, 1, "rejected", 3, committed=400_000, capacity=600_000, stream=1),
    adm(13500, 1, "rejected", 3, why="unmeasured", committed=400_000, stream=1),
    d(15500, 0, "admitted", 3, stream=1, why="seed_holder"),
    # the second swarm's: host 4 isn't admitted to this one's by the run's
    # end (40 s), only to the first's at 24 s: its wait is censored. Host
    # 2's truth over (20 s, 30 s] is 850k: room 195k, wrong
    adm(20000, 2, "rejected", 4, why="unmeasured", committed=400_000, swarm=1),
    d(24000, 0, "admitted", 4, why="seed_holder"),
    # silent_decline
    d(12000, 1, "rejected", DISHONEST, why="silent"),                     # dishonest: right
    # honest, room 400k: wrong; host 3 its parent
    d(13000, 1, "rejected", 2, why="silent", committed_bps=300_000, stream_bps=C),
    # honest, room 50k: right
    d(13200, 1, "rejected", 4, why="silent", committed_bps=650_000, stream_bps=C),
    # shed: 750k committed, 50k past 0.7 of the truth, its children's share all of it: the rule closes
    # one, host 2 (right), not two (host 3, wrong). Host 3 gets host 1 again at 23 s, and its missed
    # push from host 1 at 21 s is the shed's; host 2's (the right shed's) and host 4's at 22.5 s (a
    # kept child's) aren't
    shed(20000, 1, 2, 750_000, 2), shed(20000, 1, 3, 750_000, 2), d(21000, 2, "push_miss", 1, seq=80),
    d(21100, 2, "push_late", 1, seq=80), d(21000, 3, "push_miss", 1, seq=80), d(22500, 4, "push_miss", 1, seq=88),
    # host 3's: 700k committed, none past 0.7 of its truth: both wrong. Host 4 gets host 1 at 17 s, its
    # missed push from host 3 (pushed late) its own, but not its miss of host 3's stream 1; host 2 gets
    # host 1 at 16 s
    shed(15000, 3, 4, 700_000, 2), shed(15000, 3, 2, 700_000, 2),
    d(16000, 4, "push_miss", 3, seq=60), d(16300, 4, "push_late", 3, seq=60),
    d(18000, 4, "push_miss", 3, stream=1, seq=65),
    # host 3's of host 2's stream 1, 800k committed, 100k past 0.7 of its truth: the rule closes one, but
    # its uplink was busy half its window (its bin at 26 s): wrong. Host 2 gets no parent of it by the
    # run's end (40 s): censored
    shed(26000, 3, 2, 800_000, 1, stream=1),
    # host 3's of host 4's stream 2 at 33 s, as much past its truth, its uplink busy 0.95 of its window
    # though its queue is short: the rule closes one, right
    shed(33000, 3, 4, 800_000, 1, stream=2),
    # 600k committed, none past 0.7 of its truth: wrong, though its queue stands at 35 s, after it; it
    # covers that bin's no_shed
    shed(34500, 1, 3, 600_000, 1),
    # host 2's with no subscriber's cost (committed 0, its others'): unmeasured
    shed(25000, 2, 3, 0, 1),
    # host 2's of the dishonest host: apart
    shed(12000, 2, DISHONEST, 800_000, 1),
    # no_shed: host 3's miss of host 2's push at 19.95 s, host 2 committing 800k of 1 Mbps, its uplink
    # busy: the miss is host 2's wrong admit's
    d(19950, 3, "push_miss", 2, stream=1, seq=78),
    # host 2's uplink busy at 38 s, 800k committed of 1 Mbps: the rule closes one of its 8 children,
    # of those it has (hosts 3 and 4, stream 2) the newest, host 4. Host 3's 2 misses in the next bin
    # are what it would have saved, host 4's push then what it would have lost
    d(38050, 3, "push_miss", 2, stream=2, seq=150), d(38080, 3, "push_miss", 2, stream=2, seq=151),
    d(38020, 4, "push_hit", 2, stream=2, seq=154),
    # seed_copies (the seed's 8 MB/s pays floor(0.7 * 8M / (100k * 8 streams)) = 7, of 10 neighbours)
    d(1000, 0, "seed_first_wave", stream=None, copies=7, neighbours=10, stream_bps=C),  # even: right
    # its SeedNoCopy declines, one in its ms before it at the cost before the budget's
    adm(15000, 0, "rejected", 4, why="seed_no_copy", cost=2 * C),
    d(15000, 0, "seed_budget", stream=None, why="check", copies=5, stream_bps=C),       # below: wrong
    adm(16000, 0, "rejected", 3, why="seed_no_copy"),
    adm(17000, 0, "rejected", 4, why="seed_no_copy"),
    d(22000, 0, "seed_window", stream=None, copies=7, stream_bps=C),      # even: right
    d(30000, 0, "seed_budget", stream=None, why="check", copies=10, stream_bps=C),  # above: wrong
    adm(31000, 0, "rejected", 3, why="seed_no_copy"),                     # while above: not its cost
    # the second swarm's, of 1 stream: 56 paid for, capped by its first wave's 3 neighbours
    d(2000, 0, "seed_first_wave", stream=None, swarm=1, copies=3, neighbours=3, stream_bps=C),  # even: right
    # parent_choice and refused_graft, stream 0 (its chunks published every 2 s). Hold lags: the seed 0, host 1
    # 40 ms (600 from 29 s), host 2 200 ms (230 from 31 s), host 3 300 ms (250 at 6 s, pulled), host 4 400 ms
    # (900 from 15 to 17 s and from 25 s), the dishonest host 5 10 ms. A parent's lag is its child's own hold lag of its pushes:
    # host 3's of host 1's 300 ms, host 4's of host 3's (before 15 s) and host 1's (17 to 25 s) 400 ms.
    # Host 2 takes host 3's switch at 2 s: its 200 ms (no pushes to host 3: its hold lag) beats the parent
    # host 1's 300 ms: right, where host 1's own 40 ms made it wrong
    d(2000, 3, "parent_choice", 2, action="switch", runner_up_peer=1, parent=1),
    adm(2100, 2, "admitted", 3, committed=100_000, capacity=1_000_000),
    # Host 1 doesn't answer host 3's graft; host 2, which admitted host 3 at 2.1 s, would have: host 3 waits
    # without a parent to its next graft and its parent at 4.5 s, 2 s, the chooser's
    d(2500, 3, "parent_choice", 1, action="graft", runner_up_peer=2),
    # Host 1 takes host 4's graft at 3 s; host 2 doesn't count, its answer nearest (another child's, at 3 s)
    # a refusal: right
    d(3000, 4, "parent_choice", 1, action="graft", runner_up_peer=2), adm(3100, 1, "admitted", 4, committed=200_000,
                                                                          capacity=1_000_000),
    d(3500, 4, "parent_choice", None, action="none"),                     # no choice: not judged
    # Host 1 takes host 4's graft at 4 s: its 40 ms, 60 in its push queue, 5 in its uplink's and 600 / 2 (the
    # round trip) against host 3's 400 (unasked, with room): within the margin, right
    d(4000, 4, "parent_choice", 1, action="graft", runner_up_peer=3),
    adm(4100, 1, "admitted", 4, committed=200_000, capacity=1_000_000),
    # dishonest, host 1 there (it admitted host 3 at 6 s): wrong
    d(4500, 3, "parent_choice", DISHONEST, action="graft", runner_up_peer=1), adm(4600, DISHONEST, "admitted", 3),
    d(6500, 4, "parent_choice", DISHONEST, action="graft"),               # dishonest, none honest there: right
    adm(6600, DISHONEST, "admitted", 4),
    # A vote of host 3 kept host 2, which counts as its parent though it has no room: its 200 + 5 (its uplink's
    # queue at 10 s) against host 1's 300, which admitted host 3 at 6 s: right
    d(8000, 3, "parent_choice", 1, action="vote", parent=2),
    # Host 1's refusals of host 4's grafts: at 7 s a wrong decline, the decliner's wait; at 10 s a right one,
    # inside that wait (7 to 11.5 s)
    d(6950, 4, "parent_choice", 1, action="graft", runner_up_peer=3),
    d(9950, 4, "parent_choice", 1, action="graft", runner_up_peer=3),
    # Host 3 refuses host 2 (it had no room) at 18.5 s: its answer nearest host 4's vote at 21 s, so it doesn't
    # count, and host 4's parent host 1 (400 ms) is the best: right. At 22.5 s the refusal is 4 s back:
    # host 3 counts by the truth's room, its 300 ms against host 1's 400: wrong
    adm(18500, 3, "rejected", 2, committed=650_000, capacity=1_000_000),
    d(21000, 4, "parent_choice", 3, action="vote", parent=1),
    d(22500, 4, "parent_choice", 3, action="vote", parent=1),
    # Nothing answers host 4's graft at 24.5 s, host 3 there with room: no graft or parent after it, the
    # horizon's 10 s, the chooser's
    d(24500, 4, "parent_choice", 0, action="graft", runner_up_peer=3),
    # The seed refuses host 3's graft (shed at 20 s); host 1 has room for it: host 3 waits to its parent at
    # 23 s, 1 s, the chooser's
    d(22000, 3, "parent_choice", 0, action="graft", runner_up_peer=1),
    adm(22050, 0, "rejected", 3, why="seed_no_copy"),
    # Host 3's votes, its parent host 1's 300 ms the best: host 2 (8 children) has no room; the seed answered
    # no one but by its holders' rule; it refused host 3 at 31 s
    d(26000, 3, "parent_choice", 2, action="vote", parent=1),
    d(27000, 3, "parent_choice", 0, action="vote", parent=1),
    d(32000, 3, "parent_choice", 0, action="vote", parent=1),
    # host 2 doesn't answer: the switch keeps host 1, the seed's refusal at 31 s 3 s back
    d(34000, 3, "parent_choice", 2, action="switch", runner_up_peer=0, parent=1),
    # The seed's answers: at 26.5 s its last copy taken, at 28 s a copy free (a barred node refused).
    # Host 3's resets at 28.5 s and 30 s, 5.5 s and more into host 1's tenure, a third check: the seed's
    # 0 ms beats host 1's 300 by its quarter: wrong, each to the next. Its vote at 27 s: never wrong
    d(26500, 0, "admitted", 2, why="seed_holder", holders=6, copies=7),
    d(26500, 0, "holder_joined", 2, stream=None, satellite=False),
    d(28000, 0, "rejected", 4, why="seed_barred", holders=4, copies=7),
    # and its refusal of host 3's stream 1 at 28.2 s, its copies full: an answer to the node itself
    d(28200, 0, "rejected", 3, stream=1, why="seed_no_copy", holders=7, copies=7),
    d(28500, 3, "parent_choice", 0, action="reset", votes=2, parent=1),
    d(30000, 3, "parent_choice", 0, action="reset", votes=2, parent=1),
    d(30800, 2, "parent_choice", 3, action="graft", runner_up_peer=4),    # 300 vs 900: right
    adm(30900, 3, "admitted", 2, committed=100_000, capacity=1_000_000),
    # The seed refuses host 2's graft, host 1 would have taken it (it does at 33.6 s): 0.5 s to the next graft
    d(33000, 2, "parent_choice", 0, action="graft", runner_up_peer=1),
    d(33100, 0, "rejected", 2, why="seed_no_copy", holders=7, copies=7),
    d(33500, 2, "parent_choice", 1, action="graft", runner_up_peer=4),
    adm(33600, 1, "admitted", 2, committed=200_000, capacity=1_000_000),
    # Nothing answers host 4's graft at 34.6 s. Host 1 has no room by the truth (its other swarms' 600k), but
    # its rule admitted another child, host 2, at 33.6 s: it would have taken host 4. 5.4 s to the run's end,
    # the chooser's
    d(34600, 4, "parent_choice", 0, action="graft", runner_up_peer=1),
    # Host 3 answers 1.5 s late, past OPEN_TIMEOUT; host 4 has no room: right
    d(36000, 2, "parent_choice", 3, action="graft", runner_up_peer=4),
    adm(37500, 3, "admitted", 2, committed=100_000, capacity=1_000_000),
    # Host 3 refuses host 4's graft at 36.5 s; the seed answered no one in the 3 s before: it doesn't
    # count, though it admits host 4 at its next graft, at 37 s
    d(36500, 4, "parent_choice", 3, action="graft", runner_up_peer=0),
    adm(36550, 3, "rejected", 4, committed=650_000, capacity=1_000_000),
    d(37000, 4, "parent_choice", 0, action="graft"),
    d(37100, 0, "admitted", 4, why="seed_holder", holders=5, copies=7),
    # Host 3's admission of host 2 in the second swarm, its other swarms' push 900k there: the first
    # swarm's rows give its others
    adm(18500, 3, "admitted", 2, swarm=1, committed=100_000, others=900_000),
    # prune
    d(5000, 2, "pruned", 1, why="lossy"),       # the seed, not host 1, pushed host 2's chunk before: right
    d(25000, 4, "pruned", 1, why="silent"),     # host 1 delivering, host 4's lag 400 since 17 s, then 900: wrong
    d(30000, 1, "pruned", 0, why="silent"),     # the seed's last push 2 s before: right, though host 1's lag rose
    d(31000, 1, "pruned", 0, stream=1, why="silent"),  # the seed only answered since 29 s: right
    d(30500, 2, "pruned", 0, why="lossy"),      # the seed delivering, host 2's lag 200, then 230: right
    d(4400, 3, "pruned", 1, why="silent"),      # host 1 delivering, host 3's wrong graft at 4.5 s: apart
    # host 1 delivering, host 4's lag 400 since 17 s and at 24 s, before its refused graft at 24.5 s: right
    d(23000, 4, "pruned", 1, why="silent"),
    # the dishonest host's own: never judged
    adm(5500, DISHONEST, "admitted", 4, committed=650_000, capacity=1_000_000),
]
# Arm b's: RUN, one more false decline (of host 2's stream 1, which host 3
# admits 2 s later) and an admission by host 4 without room.
MORE = [adm(14000, 1, "rejected", 2, committed=400_000, capacity=600_000, stream=1),
        adm(16000, 3, "admitted", 2, committed=100_000, capacity=1_000_000, stream=1),
        adm(14500, 4, "admitted", 1, committed=0, capacity=150_000, stream=1)]
# Each host's push parents of stream 0 (and host 1's of stream 1): the
# closed children of each measured shed were the shedder's.
PARENTS = [(0, 1, 0, 0, "open"), (0, 1, 1, 0, "open"), (30000, 1, 0, -1, "prune"), (31000, 1, 1, -1, "prune"),
           (0, 2, 0, 1, "open"), (5000, 2, 0, -1, "prune"), (5100, 2, 0, 0, "switch"), (12500, 2, 0, 3, "switch"),
           (15050, 2, 0, -1, "shed"), (16000, 2, 0, 1, "open"), (20050, 2, 0, -1, "shed"), (21500, 2, 0, 0, "open"),
           (30500, 2, 0, -1, "prune"),
           (0, 3, 0, 1, "open"), (4400, 3, 0, -1, "prune"), (4500, 3, 0, DISHONEST, "open"), (6000, 3, 0, 1, "switch"),
           (20050, 3, 0, -1, "shed"), (23000, 3, 0, 1, "open"),
           (12000, 4, 0, 3, "open"), (15050, 4, 0, -1, "shed"), (17000, 4, 0, 1, "open"), (25000, 4, 0, -1, "prune"),
           (36000, 3, 2, 2, "open"), (37000, 4, 2, 2, "open")]
# node_bins (bin start, host, uplink queue ms, pushes written, their p50
# wait, the bytes its uplink carried for it: data, and pure
# acknowledgements and SACKs where given). A bin of 100 ms of host 1's 1
# MB/s link carries 100 kB, of host 2's 200 kB (2 MB/s) to 27.5 s and 100 kB
# after. Host 1's busy share of the window to each: 0.95 at 8.1 s; 0.85 at
# 10.1 s, and with the bin to 10.6 s, 0.925 at 10.6 s; exactly
# SHED_UTILIZATION at 17.1 s, acknowledgements and SACKs among its bytes;
# 1 at 28 s and 35 s. Its pushes at 8 s and 10 s wait 60 ms. Host 2's: 0.1
# at 10 s; 0.15 at 15 s, though its queue stands; 0.95 at 20 s; 0.95 at
# 30 s, 0.75 its own and 0.2 the competing upload's (its truth sample at
# 30 s: 400k of the full link's 500k); 1 at 38 s. Host 3's 0.5 at 26 s
# and 0.95 at 33 s; the seed's queue stands at 6 s.
BINS = [(8000, 1, 5, 4, 60, 95_000), (10000, 1, 5, 4, 60, 85_000), (10500, 1, 5, 0, None, 100_000),
        (17000, 1, 50, 0, None, 80_000, 6_000, 4_000), (27900, 1, 70, 0, None, 100_000),
        (34900, 1, 60, 0, None, 100_000), (9900, 2, 5, 0, None, 20_000), (14900, 2, 80, 0, None, 30_000),
        (19900, 2, 5, 0, None, 190_000), (29900, 2, 5, 0, None, 75_000), (37900, 2, 60, 0, None, 100_000),
        (25900, 3, 5, 0, None, 50_000), (32900, 3, 5, 0, None, 95_000), (5900, 0, 80, 0, None, 800_000)]
# Host 4's round trip to host 1, 600 ms; host 3's, 400 ms.
RTT = [(0, 4, 1, 600), (0, 3, 1, 400)]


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
        for node in (1, 2, 3, 4, 5):
            lag, how, peer = held(node, pub)
            out.append((pub + lag, node, node - 1, seq, how, peer, -1, -1, 0))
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
        golden_cli.write_table(jd, "node_bins", BIN_COLS, [(t // golden_cli.BIN_MS, t, node, node - 1, q, w, p50,
                                                             *(*sent, 0, 0)[:3])
                                                            for t, node, q, w, p50, *sent in BINS])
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
        (jd / "series_meta.json").write_text(json.dumps(meta | {"seed": 0, "streams": STREAMS, "rate": RATE_BPS,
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
                    r = c.execute("SELECT l.* FROM dj_load l JOIN dj_sel s USING (k, src) "
                                  "WHERE s.arm = 'a' AND s.seed = 1")
                    names = [x[0] for x in r.description]
                    cls.load = {(x["node"], x["t_ms"]): x for x in (dict(zip(names, row)) for row in r.fetchall())}
                    r = c.execute("SELECT c.t_ms, x.node, x.x, x.basis, x.available, l.lag_ms FROM dj_cand x "
                                  "JOIN dj_check c USING (k, src, node, n) JOIN dj_sel s USING (k, src) "
                                  "LEFT JOIN dj_lag l USING (k, src, node, n, x) WHERE s.arm = 'a' AND s.seed = 1")
                    cls.cand = {(t, node, x): tuple(rest) for t, node, x, *rest in r.fetchall()}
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

    def test_the_uplinks_busy_share(self):
        # Each bin's end's busy share of the shed rule's window, in
        # thousandths: the mean over its bins of what the uplink carried for
        # the node (its acknowledgements and SACKs in) over what its link's
        # rate carries in a bin, with the competing upload's share of the
        # full link (host 2 at 30 s: its truth sample's 1 - 400k / 500k).
        got = {key: r["busy_permille"] for key, r in self.load.items()}
        self.assertEqual(got, {(1, 8100): 950, (1, 10100): 850, (1, 10600): 925, (1, 17100): 900, (1, 28000): 1000,
                               (1, 35000): 1000, (2, 10000): 100, (2, 15000): 150, (2, 20000): 950, (2, 30000): 950,
                               (2, 38000): 1000, (3, 26000): 500, (3, 33000): 950, (0, 6000): 1000})


class Judges(Fixture):
    def test_admit(self):
        right, wrong = self.row("admit", 5000, 1), self.row("admit", 6000, 1)
        self.assertEqual((right["wrong"], right["how"], right["room_bps"]), (False, "room", 400_000))
        self.assertEqual((wrong["wrong"], wrong["how"], wrong["room_bps"]), (True, "no_room", 50_000))
        # Its child's counted missed pushes in the horizon, its end's
        # included, one of them pushed late: not another child's, nor its
        # child's in another swarm; its child's on-time pushes until a
        # declined child's next parent; the node's mean queue then.
        self.assertEqual((wrong["late"], wrong["missed"], wrong["lost"], wrong["queue_ms"]), (1, 3, 1, 5))
        # Room exactly a subscriber's cost: room enough.
        exact = self.row("admit", 11500, 3)
        self.assertEqual((exact["wrong"], exact["room_bps"]), (False, C))
        # An extra stream's target is 0.5: 50k of room.
        extra = self.row("admit", 11000, 2)
        self.assertEqual((extra["wrong"], extra["room_bps"]), (True, 50_000))

    def test_decline(self):
        # The later of the ms's two (by n), rule measured.
        right = self.row("decline", 10000, 1, n=1)
        self.assertEqual((right["wrong"], right["room_bps"], right["rule"]), (False, 50_000, "measured"))
        for t in (7000, 8000, 9000):
            r = self.row("decline", t, 1)
            # Host 4's next parent is host 3 (2 hops from the seed); host 1
            # is 1 hop.
            self.assertEqual((r["wrong"], r["depth"], r["rule"]), (True, 1, "measured"))
        # Host 3's next parent of stream 1 is the seed: 1 hop less.
        self.assertEqual(self.row("decline", 13500, 1)["depth"], -1)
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
        # Host 2 honest, and host 1 had room for it; it had host 3 as its
        # parent: it wasn't waiting.
        self.assertEqual((wrong["wrong"], wrong["how"], wrong["room_bps"], wrong["wait_s"]),
                         (True, "honest", 400_000, 0))
        # Host 4 honest, but host 1 had no room for it.
        r = self.row("silent_decline", 13200, 1)
        self.assertEqual((r["wrong"], r["how"], r["room_bps"]), (False, "no_room", 50_000))

    def test_shed(self):
        # 50k past 0.7 of the truth: the rule closes one subscriber, its
        # first victim; the second it closed is wrong.
        first, second = (self.row("shed", 20000, 1, n=i) for i in (0, 1))
        self.assertEqual([(r["wrong"], r["how"], r["room_bps"]) for r in (first, second)],
                         [(False, "excess", -50_000), (True, "room", -50_000)])
        # Host 3 got host 1 back at 23 s; its missed push from host 1 at 21
        # s, not host 2's (the right shed's) nor the kept host 4's.
        self.assertEqual((second["wait_s"], second["censored_s"], second["late"], second["missed"]), (3, None, 0, 1))
        self.assertEqual((first["wait_s"], first["late"], first["missed"]), (0, None, None))
        # Past 0.7 of the truth, but its uplink busy half the window before.
        r = self.row("shed", 26000, 3)
        self.assertEqual((r["wrong"], r["how"]), (True, "not_saturated"))
        # As far past it, its uplink busy 0.95 of the window, its queue
        # short: the rule closes one.
        r = self.row("shed", 33000, 3)
        self.assertEqual((r["wrong"], r["how"]), (False, "excess"))

    def test_no_shed(self):
        got = {(r["node"], r["t_ms"]): (r["wrong"], r["how"], r["missed"], r["lost"]) for r in self.judged
               if r["kind"] == "no_shed" and (r["arm"], r["seed"]) == ("a", 1)}
        # Bins end at their start + 100 ms. Host 1's at 8.1 s: busy, but it
        # committed 200k of 1 Mbps; at 10.6 s and 17.1 s, busy with its
        # other swarms' 600k on top; at 10.1 s, not busy. Its busy bin at 35
        # s follows a shed. Host 2's at 20 s: its child's miss is its wrong
        # admit's, so a shed would have saved none; at 10 s and 15 s not
        # busy. The seed's bins aren't judged: an adaptive seed runs no shed.
        self.assertEqual(got, {(1, 8100): (False, "no_excess", None, None), (1, 10100): (False, None, None, None),
                               (1, 10600): (True, "excess", 0, 0), (1, 17100): (True, "excess", 0, 0),
                               (1, 28000): (False, "no_excess", None, None), (1, 35000): (False, "shed", None, None),
                               (2, 10000): (False, None, None, None), (2, 15000): (False, None, None, None),
                               (2, 20000): (True, "excess", 0, 0), (2, 30000): (True, "excess", 0, 0),
                               (2, 38000): (True, "excess", 2, 1)})

    def test_seed_copies(self):
        got = {(r["sw"], r["t_ms"]): r for r in self.judged
               if r["kind"] == "seed_copies" and (r["arm"], r["seed"]) == ("a", 1)}
        self.assertEqual({t: (r["wrong"], r["how"]) for t, r in got.items()},
                         {(0, 1000): (False, "even"), (0, 15000): (True, "below"), (0, 22000): (False, "even"),
                          (0, 30000): (True, "above"), (1, 2000): (False, "even")})
        # Below: 2 copies short for 7 s, the truth's reached at 22 s, two
        # SeedNoCopy declines meanwhile.
        below = got[(0, 15000)]
        self.assertEqual((below["copy_s"], below["reach_s"], below["no_copy"]), (14, 7, 3))
        # Above: 3 over until the run's end, never back; its SeedNoCopy
        # decline isn't its cost.
        above = got[(0, 30000)]
        self.assertEqual((above["copy_s"], above["reach_s"], above["no_copy"]), (30, 10, 0))

    def test_parent_choice(self):
        # Host 3's switch to host 2, which took it: host 2's 200 ms against
        # host 1's 300.
        r = self.row("parent_choice", 2000, 3)
        self.assertEqual((r["wrong"], r["how"], r["rule"], r["lag_ms"]), (False, "best", "switch", 0))
        # Host 1's 40 + 60 + 5 + 600 / 2 against host 3's 400.
        r = self.row("parent_choice", 4000, 4)
        self.assertEqual((r["wrong"], r["how"], r["lag_ms"]), (False, "best", 5))
        # A reset at a third check, past SWITCH_HOLD: the rule reading the
        # truth switches to the seed, whose 0 ms beat host 1's 300 by more
        # than a quarter of it. Its cost, host 3's own lag (300 ms) over
        # the seed's, runs to the next wrong choice, at 30 s: the chunk of
        # 30 s; that one's to the horizon, 4 chunks.
        r = self.row("parent_choice", 28500, 3)
        self.assertEqual((r["wrong"], r["how"], r["rule"], r["lag_ms"], r["chunks"]), (True, "later", "reset", 300, 1))
        self.assertEqual(self.row("parent_choice", 30000, 3)["chunks"], 4)
        # A vote keeps the parent, as the rule reading the truth would.
        r = self.row("parent_choice", 22500, 4)
        self.assertEqual((r["wrong"], r["how"], r["lag_ms"]), (False, "vote", 0))
        self.assertFalse([r for r in self.judged if r["kind"] == "parent_choice" and r["t_ms"] == 3500])

    def test_refused_graft(self):
        # Host 3 waits from its graft at 2.5 s to its parent at 4.5 s, host 2
        # there to take it.
        r = self.row("refused_graft", 2500, 3)
        self.assertEqual((r["wrong"], r["how"], r["rule"], r["wait_s"], r["censored_s"]),
                         (True, "available", "graft", 2, None))
        # Inside the wait host 1's wrong shed at 20 s charges: its parent at
        # 23 s ends it.
        r = self.row("refused_graft", 22000, 3)
        self.assertEqual((r["wrong"], r["how"], r["wait_s"]), (False, "waiting", 1))
        # Host 1 had room for host 2, but the seed it asked was the better
        # parent. Its next graft, at 33.5 s, ends it.
        r = self.row("refused_graft", 33000, 2)
        self.assertEqual((r["wrong"], r["how"], r["wait_s"]), (False, "not_better", 0.5))
        # Neither a graft nor a parent after it: the horizon's 10 s.
        r = self.row("refused_graft", 24500, 4)
        self.assertEqual((r["wrong"], r["how"], r["wait_s"]), (False, "not_better", 10))
        # No one else would have taken host 2.
        r = self.row("refused_graft", 36000, 2)
        self.assertEqual((r["wrong"], r["how"]), (False, "unavailable"))
        # A graft taken isn't refused.
        self.assertFalse([r for r in self.judged if r["kind"] == "refused_graft" and r["t_ms"] in (3000, 33500)])

    def test_prune(self):
        # The seed pushed host 2 a chunk at 30.2 s, and host 2's lag of
        # stream 0's chunks since the seed opened (at 22 to 28 s: 200 ms)
        # rose to 230 ms after (32 to 38 s), within the switch margin:
        # right. Its right graft at 30.8 s cuts nothing.
        r = self.row("prune", 30500, 2)
        self.assertEqual((r["wrong"], r["how"], r["lag_ms"]), (False, "no_worse", 30))
        # Host 1 pushed host 4 a chunk at 24.4 s; host 4's lag of stream 0's
        # chunks since host 1 opened (at 18 to 24 s: 400 ms) rose to 900 ms
        # after (26 to 34 s), not counting its 900 ms at 16 s, before.
        r = self.row("prune", 25000, 4)
        self.assertEqual((r["wrong"], r["how"], r["lag_ms"]), (True, "worse", 500))
        # Host 4's prune of host 1 at 23 s: its 400 ms after, to its wrong
        # refused graft at 24.5 s, whose wait refused_graft charges.
        r = self.row("prune", 23000, 4)
        self.assertEqual((r["wrong"], r["how"], r["lag_ms"]), (False, "no_worse", 0))


class Findings(Fixture):
    """What the judges read as overload, set apart, or charge once."""

    def test_overload_is_a_busy_uplink_while_overcommitted(self):
        # Host 2's uplink busy 0.95 of the window to 20 s and to 30 s (0.2
        # of the latter the competing upload's, the full link the truth),
        # its queue short, while it committed 800k of 1 Mbps: missed sheds
        # both.
        self.assertEqual(self.row("no_shed", 20000, 2)["wrong"], True)
        r = self.row("no_shed", 30000, 2)
        self.assertEqual((r["wrong"], r["queue_ms"]), (True, 5))
        # At 10 s and 15 s it committed as much, its uplink busy 0.1 and
        # 0.15 of the window, though its queue stood at 15 s: no overload.
        self.assertEqual(self.row("no_shed", 10000, 2)["wrong"], False)
        r = self.row("no_shed", 15000, 2)
        self.assertEqual((r["wrong"], r["queue_ms"]), (False, 80))
        # Host 1's 2 children (200k) and its other swarms' push (600k)
        # committed past 0.7 of 1 Mbps, its uplink busy 0.85 of the window
        # to 10.1 s and 0.925 of that to 10.6 s, over its two bins.
        self.assertEqual(self.row("no_shed", 10100, 1)["wrong"], False)
        self.assertEqual(self.row("no_shed", 10600, 1)["wrong"], True)
        # Busy exactly SHED_UTILIZATION of it: the rule sheds.
        self.assertEqual(self.row("no_shed", 17100, 1)["wrong"], True)
        # Room to keep its child: wrong, though host 1's uplink was busy after it.
        stood = self.row("shed", 34500, 1)
        self.assertEqual((stood["wrong"], stood["room_bps"], stood["how"]), (True, 100_000, "room"))

    def test_a_wait_is_charged_once(self):
        # Host 4, declined at 7, 8 and 9 s, waited from 7 s to its admission
        # by host 3 at 11.5 s (before its parents row at 12 s): once.
        self.assertEqual([self.row("decline", t, 1)["wait_s"] for t in (7000, 8000, 9000)], [4.5, 0, 0])
        # Host 3, declined stream 1 at 9.5 s and admitted at 11 s, waited
        # again from 13.5 s to 15.5 s: two waits.
        self.assertEqual([self.row("decline", t, 1)["wait_s"] for t in (9500, 13500)], [1.5, 2])
        # Cut off at the run's end: censored, apart, though host 4 got a
        # parent in the first swarm at 24 s.
        r = self.row("decline", 20000, 2)
        self.assertEqual((r["wait_s"], r["censored_s"]), (None, 20))
        # A dishonest child's decline is apart: unjudged, no regret.
        r = self.row("decline", 4000, 1)
        self.assertEqual((r["wrong"], r["how"]), (None, "dishonest_child"))
        self.assertEqual(self.one("judged", arm="a", kind="decline", role="carrier", fill="filled")["dishonest"], 2)

    def test_a_censored_wait_is_regret(self):
        # Host 2's censored 20 s, twice, over hosts 2 and 3's 160 s, shown
        # apart and counted.
        r = self.one("judged", arm="a", kind="decline", role="carrier", fill="unfilled")
        self.assertEqual((r["censored"], r["wait_s"]), (2, None))
        self.assertAlmostEqual(r["censored_s"], 40 / (160 / 60))
        self.assertAlmostEqual(r["regret"], 40 / (160 / 60))

    def test_a_shed_is_charged_to_the_children_it_closed(self):
        # Host 3 closed two children it had room for, its children then:
        # each one's wait for a new parent and its own late and missed
        # pushes from host 3.
        first, second = (self.row("shed", 15000, 3, n=i) for i in (0, 1))
        self.assertEqual([(r["wrong"], r["wait_s"], r["late"], r["missed"]) for r in (first, second)],
                         [(True, 2, 1, 1), (True, 1, 0, 0)])
        # Host 2, closed from host 3's stream 1 at 26 s, gets no parent of it
        # by the run's end: its 14 s to the end, censored, are regret too.
        r = self.row("shed", 26000, 3)
        self.assertEqual((r["wrong"], r["wait_s"], r["censored_s"], r["missed"]), (True, None, 14, 0))
        r = self.one("judged", arm="a", kind="shed", role="carrier", fill="unfilled")
        self.assertEqual((r["unit"], r["decisions"], r["judged"], r["wrong"], r["unmeasured"], r["dishonest"],
                          r["censored"]), ("wait-s", 12, 8, 6, 2, 2, 2))
        self.assertAlmostEqual(r["regret"], 2 * (3 + 14) / (160 / 60))
        self.assertAlmostEqual(r["late"], 2 / (160 / 60))
        self.assertAlmostEqual(r["missed"], 2 / (160 / 60))
        # The dishonest child's shed is apart.
        self.assertEqual(self.row("shed", 12000, 2)["how"], "dishonest_child")

    def test_a_prune_is_wrong_only_of_a_delivering_parent(self):
        # The seed last pushed host 1 a chunk of stream 0 at 28.04 s, before
        # the PRUNE_SILENCE the prune at 30 s read: right, though host 1's
        # lag rose from 40 to 600 ms.
        r = self.row("prune", 30000, 1)
        self.assertEqual((r["wrong"], r["how"], r["lag_ms"]), (False, "idle", 560))
        # Of stream 1, in the second before, the seed answered host 1's
        # request (at 30.85 s) but pushed nothing: right.
        r = self.row("prune", 31000, 1)
        self.assertEqual((r["wrong"], r["how"]), (False, "idle"))
        # The seed, not host 1, pushed host 2 its chunk at 4.2 s: right.
        r = self.row("prune", 5000, 2)
        self.assertEqual((r["wrong"], r["how"]), (False, "idle"))
        # Host 1 pushed host 3 a chunk at 4.3 s, but host 3's graft of the
        # dishonest host at 4.5 s, which parent_choice charges, leaves the
        # prune no second after: apart.
        r = self.row("prune", 4400, 3)
        self.assertEqual((r["wrong"], r["how"], r["lag_ms"]), (None, "cut", None))
        r = self.one("judged", arm="a", kind="prune", role="carrier", fill="unfilled")
        self.assertEqual((r["decisions"], r["judged"], r["wrong"]), (6, 4, 0))

    def test_roles_are_the_scenarios(self):
        roles = {}
        for arm, seed, node, role in self.roles:
            roles.setdefault(node, set()).add(role)
        # The same in every arm; hosts 1-3 carry a subscriber of one stream,
        # not a full copy, and host 4's link carries too little of its
        # charge in channel bytes; the dishonest host has none.
        self.assertEqual(roles, {0: {"seed"}, 1: {"carrier"}, 2: {"carrier"}, 3: {"carrier"}, 4: {"thin"}})
        self.assertEqual({(r["node"], r["role"]) for r in self.judged},
                         {(0, "seed"), (1, "carrier"), (2, "carrier"), (3, "carrier"), (4, "thin")})
        by = {}
        for arm, seed, role, ms in self.minutes:
            by.setdefault((seed, role), set()).add(ms)
        self.assertTrue(all(len(v) == 1 for v in by.values()), by)

    def test_a_dishonest_parent_is_wrong_beside_an_honest_one(self):
        # Host 5 holds chunks 10 ms after publication, but pushes nothing a
        # child can use: its lag reads DEADLINE_MAX, 700 ms over host 1's
        # 300 ms to host 3, wrong. Host 3's own lag of the chunk of its
        # span, pulled from the seed, was 250 ms: under host 1's, no cost.
        r = self.row("parent_choice", 4500, 3)
        self.assertEqual((r["wrong"], r["how"], r["lag_ms"], r["chunks"]), (True, "dishonest_parent", 0, 1))
        # With no honest candidate, it was the only choice.
        r = self.row("parent_choice", 6500, 4)
        self.assertEqual((r["wrong"], r["how"]), (False, "no_honest"))

    def test_a_candidate_counts_where_it_would_have_taken_the_node(self):
        def cand(t, node, x):
            return self.cand[(t, node, x)][:2]

        # The seed refused host 3 at 31 s (its own answer, 1 s back); and at
        # 34 s, 3 s back, as the switch's runner-up.
        self.assertEqual(cand(32000, 3, 0), ("own", False))
        self.assertEqual(cand(34000, 3, 0), ("own", False))
        # Host 2's answer at host 4's graft at 3 s, to host 3, refused.
        self.assertEqual(cand(3000, 4, 2), ("stream", False))
        # Host 3's refusal of host 2 at 18.5 s, 2.5 s before host 4's vote;
        # 4 s before the next, host 3 counts by its room.
        self.assertEqual(cand(21000, 4, 3), ("stream", False))
        self.assertEqual(cand(22500, 4, 3), ("room", True))
        # Host 2's 8 children leave it no room.
        self.assertEqual(cand(26000, 3, 2), ("room", False))
        # As host 3's parent, it counts all the same.
        self.assertEqual(cand(8000, 3, 2), ("parent", True))
        # Host 1 admitted host 4 at 4.1 s: it counts beside the dishonest
        # choice of host 3's graft at 4.5 s.
        self.assertEqual(cand(4500, 3, 1), ("stream", True))
        self.assertEqual(self.row("parent_choice", 4500, 3)["how"], "dishonest_parent")
        # Host 1, without room by the truth, admitted another child 1 s
        # before host 4's refused graft: it counts, by that answer, but the
        # seed it asked was the better parent.
        self.assertEqual(cand(34600, 4, 1), ("stream", True))
        r = self.row("refused_graft", 34600, 4)
        self.assertEqual((r["wrong"], r["how"]), (False, "not_better"))
        self.assertAlmostEqual(r["wait_s"], 1.9)

    def test_availability_reads_no_answer_after_the_check(self):
        # Host 1 admits host 2 at its next graft, 0.6 s after the seed's
        # refusal: that answer the refusal caused doesn't count; host 1
        # counts by its room.
        self.assertEqual(self.cand[(33000, 2, 1)][:2], ("room", True))
        # The seed admits host 4 at its next graft, 0.6 s after host 3's
        # refusal; it answered no one in the 3 s before: it doesn't count.
        self.assertEqual(self.cand[(36500, 4, 0)][:2], ("seed", False))
        r = self.row("refused_graft", 36500, 4)
        self.assertEqual((r["wrong"], r["how"], r["wait_s"]), (False, "unavailable", 0.5))
        # Host 1's admission of host 3 at 6 s, after host 3's graft of the
        # dishonest host at 4.5 s, isn't its basis.
        self.assertNotEqual(self.cand[(4500, 3, 1)][0], "own")

    def test_the_seed_counts_where_its_last_answer_left_a_copy(self):
        # Its answer at 26.5 s took its last copy (a holder joined at it):
        # at host 3's vote at 27 s it doesn't count.
        self.assertEqual(self.cand[(27000, 3, 0)][:2], ("seed_copy", False))
        # Its refusal of a barred node at 28 s left a copy free: at host 3's
        # reset at 28.5 s it counts, and beats the parent. Its later answer
        # to host 3 itself, of another stream, is no other child's.
        self.assertEqual(self.cand[(28500, 3, 0)], ("seed_copy", True, 0))
        self.assertEqual(self.row("parent_choice", 28500, 3)["wrong"], True)

    def test_a_relays_others_are_its_first_swarms(self):
        # Host 3's admission in the second swarm at 18.5 s reads 900k of
        # other swarms' push, its first swarm's push among them; its first
        # swarm's rows read none: room for host 4 at 22.5 s.
        self.assertEqual(self.cand[(22500, 4, 3)][:2], ("room", True))

    def test_a_refused_switch_keeps_the_parent(self):
        # Host 2 never answered host 3's switch: its choice is host 1, kept.
        r = self.row("parent_choice", 34000, 3)
        self.assertEqual((r["rule"], r["wrong"], r["lag_ms"]), ("switch", False, 0))

    def test_a_refused_grafts_wait_is_charged_once(self):
        # Host 1's wrong decline of host 4 at 7 s answered its graft at 6.95
        # s: its wait (to host 3's admission at 11.5 s) is the decliner's.
        r = self.row("refused_graft", 6950, 4)
        self.assertEqual((r["wrong"], r["how"]), (False, "decliner"))
        self.assertEqual(self.row("decline", 7000, 1)["wait_s"], 4.5)
        # Host 1's right decline at 10 s answered the graft at 9.95 s, inside
        # that wait: its time is charged there.
        r = self.row("refused_graft", 9950, 4)
        self.assertEqual((r["wrong"], r["how"]), (False, "waiting"))

    def test_a_parents_lag_is_its_childs_own(self):
        # Host 1 holds chunks 40 ms after publication, but host 3 holds those
        # it pushes 300 ms after: host 2's 200 ms is the better parent.
        self.assertEqual(self.row("parent_choice", 2000, 3)["wrong"], False)
        # Host 3's 305 ms is host 3's own hold lag and its uplink's queue (5
        # ms at 26 s), no push queue and no round trip known; host 1's 400
        # is host 4's of its pushes.
        self.assertEqual((self.cand[(22500, 4, 3)][2], self.cand[(22500, 4, 1)][2]), (305, 400))
        # Host 1, no pushes to host 4 from 4 s: its 40 ms, its pushes' 60 ms
        # wait in its push queue (its bins at 8 and 10 s), its uplink's 5 ms
        # queue (at 8, 10 and 10.5 s) and half the 600 ms round trip, against
        # host 3's pushes' 400.
        r = self.row("parent_choice", 4000, 4)
        self.assertEqual((r["wrong"], r["lag_ms"]), (False, 5))

    def test_unmeasured_rows_are_apart(self):
        r = self.row("decline", 3000, 2)
        self.assertEqual((r["wrong"], r["how"]), (None, "unmeasured"))
        r = self.row("shed", 25000, 2)
        self.assertEqual((r["wrong"], r["how"]), (None, "unmeasured"))
        r = self.one("judged", arm="a", kind="decline", role="carrier", fill="unfilled")
        self.assertEqual((r["decisions"], r["judged"], r["unmeasured"]), (8, 6, 2))

    def test_a_miss_is_counted_once(self):
        # Host 3's miss of host 1's push at 7 s, pushed late after: one
        # missed push, late among them; its miss at 9 s, not counted
        # against the parent, isn't one, nor are those at 10.9 s and 12 s,
        # of chunks host 1 got too late to push in time: not its drops.
        r = self.row("admit", 6000, 1)
        self.assertEqual((r["missed"], r["late"]), (3, 1))
        rows = self.rows("judged", arm="a", kind="admit", role="carrier", fill="filled")
        self.assertEqual(len(rows), 1)
        # Its 3 missed pushes less the 1 declining it would have lost, a run.
        self.assertAlmostEqual(rows[0]["regret"], 2 * 2 / (80 / 60))

    def test_a_miss_is_charged_to_one_decision(self):
        # Host 3's miss of host 2's stream 1 at 19.95 s is host 2's wrong
        # admit's at 11 s: host 2's uplink was busy in its bin at 20 s too,
        # but the missed shed isn't charged it.
        self.assertEqual(self.row("admit", 11000, 2)["missed"], 1)
        r = self.row("no_shed", 20000, 2)
        self.assertEqual((r["wrong"], r["missed"]), (True, 0))
        # Host 3's miss of host 1's push at 21 s is the shed's that closed
        # it, not host 1's wrong admit's of 6 s, past its horizon.
        self.assertEqual(self.row("shed", 20000, 1, n=1)["missed"], 1)

    def test_a_missed_shed_needs_the_rules_excess(self):
        # Host 1's uplink busy (to 8.1 s and 28 s) while it committed 200k
        # of 1 Mbps: the rule reading the truth closes no one.
        for t in (8100, 28000):
            r = self.row("no_shed", t, 1)
            self.assertEqual((r["wrong"], r["how"], r["room_bps"]), (False, "no_excess", 500_000))
        # The adaptive seed's busy uplink at 6 s: it runs no shed.
        self.assertFalse([r for r in self.judged if r["kind"] == "no_shed" and r["node"] == 0])

    def test_a_missed_shed_is_net_of_what_it_closes(self):
        # Host 2's standing queue at 38 s: the rule closes host 4, its
        # newest child; host 3's 2 misses in the next bin are what that
        # saves, host 4's push then what it loses.
        r = self.row("no_shed", 38000, 2)
        self.assertEqual((r["wrong"], r["missed"], r["lost"]), (True, 2, 1))
        rows = self.rows("judged", arm="a", kind="no_shed", role="carrier", fill="unfilled")
        self.assertAlmostEqual(sum(x["regret"] or 0 for x in rows), 2 * 1 / (160 / 60))

    def test_a_tied_ms_reads_its_last_row(self):
        # Host 1's two rows at 10 s give its others 0, then 600k: the last
        # (by n) stands, so its bin at 10.6 s was overcommitted.
        self.assertEqual(self.row("no_shed", 10600, 1)["wrong"], True)
        # The seed's budget at 15 s reads its own cost, not its SeedNoCopy
        # decline's of the same ms: 7 copies paid for, 5 kept.
        r = self.row("seed_copies", 15000, 0)
        self.assertEqual((r["wrong"], r["how"], r["cost_bps"]), (True, "below", C))


class Sections(Fixture):
    def test_judged(self):
        # Two runs of a: host 1's 40 s each, the carriers' filled minutes.
        mins = 80 / 60
        r = self.one("judged", arm="a", kind="decline", role="carrier", fill="filled")
        self.assertEqual((r["runs"], r["decisions"], r["judged"], r["wrong"]), (2, 16, 14, 10))
        self.assertAlmostEqual(r["error_rate"], 10 / 14)
        self.assertAlmostEqual(r["node_min"], mins)
        self.assertEqual(r["unit"], "wait-s")
        # Host 4's 4.5 s, host 3's 1.5 s and 2 s, a run.
        self.assertAlmostEqual(r["regret"], 2 * 8 / mins)
        self.assertAlmostEqual(r["wrong_rate"], 10 / mins)
        self.assertAlmostEqual(r["wait_s"], 2 * 8 / mins)
        self.assertAlmostEqual(r["depth"], 0.5)
        r = self.one("judged", arm="a", kind="seed_copies", role="seed", fill="filled")
        self.assertEqual((r["decisions"], r["wrong"], r["unit"]), (10, 4, "copy-s"))
        self.assertAlmostEqual(r["copy_s"], 2 * (14 + 30) / mins)
        self.assertAlmostEqual(r["regret"], r["copy_s"])
        self.assertAlmostEqual(r["reach_s"], 8.5)
        self.assertAlmostEqual(r["no_copy"], 6 / mins)
        # Hosts 2 and 3, 160 s over the two runs: host 3's dishonest choice
        # at 4.5 s, its own lag under the truth's choice's, and its resets
        # at 28.5 s and 30 s, 300 ms over 1 and 4.
        r = self.one("judged", arm="a", kind="parent_choice", role="carrier", fill="unfilled")
        self.assertEqual((r["decisions"], r["wrong"], r["unit"]), (22, 6, "lag-s"))
        self.assertAlmostEqual(r["lag_s"], 2 * 1.5 / (160 / 60))
        self.assertAlmostEqual(r["regret"], r["lag_s"])
        r = self.one("judged", arm="a", kind="parent_choice", role="thin", fill="unfilled")
        self.assertEqual((r["decisions"], r["wrong"]), (12, 0))
        # Host 3's 2 s without a parent, a run.
        r = self.one("judged", arm="a", kind="refused_graft", role="carrier", fill="unfilled")
        self.assertEqual((r["decisions"], r["judged"], r["wrong"], r["unit"]), (8, 8, 2, "wait-s"))
        self.assertAlmostEqual(r["regret"], 2 * 2 / (160 / 60))
        self.assertAlmostEqual(r["wait_s"], r["regret"])
        r = self.one("judged", arm="a", kind="refused_graft", role="thin", fill="unfilled")
        self.assertEqual((r["decisions"], r["wrong"]), (10, 0))
        # Host 4's prune at 25 s: 500 ms over 5 chunks, a run.
        r = self.one("judged", arm="a", kind="prune", role="thin", fill="unfilled")
        self.assertEqual((r["decisions"], r["wrong"], r["unit"]), (4, 2, "lag-s"))
        self.assertAlmostEqual(r["regret"], 2 * 2.5 / mins)
        self.assertFalse(self.rows("judged", arm="bare"))

    def test_compare(self):
        rows = self.rows("compare", arm="b", base="a")
        top = rows[0]
        self.assertEqual((top["kind"], top["role"], top["unit"], top["pairs"], top["cells"], top["seeds"]),
                         ("decline", "carrier", "wait-s", 2, 1, 2))
        # The carriers' node-minutes: hosts 1 to 3, 120 s a run; host 2's
        # 2 s wait for its stream 1 more a run, beside a's 8 s and the
        # censored 20 s.
        mins = 2.0
        self.assertAlmostEqual(top["base_regret"], 28 / mins)
        self.assertAlmostEqual(top["regret"], 30 / mins)
        self.assertAlmostEqual(top["change"], 2 / mins)
        # One wrong decline's mean cost, 116 s over 26, added to each side.
        one = 116 / 26
        self.assertAlmostEqual(top["one_cost"], one)
        self.assertAlmostEqual(top["ratio"], (60 + one) / (56 + one))
        # Every resample the same: the interval is the ratio, read through
        # the sketch (at most 1/129 under).
        for x in (top["ratio_lo"], top["ratio_hi"]):
            self.assertAlmostEqual(x, top["ratio"], delta=top["ratio"] / 129)
        self.assertAlmostEqual(top["wrong_change"], 1 / mins)
        every = self.one("compare", arm="b", kind="decline", role="all")
        self.assertAlmostEqual(every["ratio"], top["ratio"])
        self.assertEqual(rows[1], every)
        for r in rows[2:]:
            self.assertAlmostEqual(r["ratio"], 1)
        # Host 4's wrong admission in b cost nothing: no cost either side.
        r = self.one("compare", arm="b", kind="admit", role="thin")
        self.assertEqual((r["base_wrong"], r["one_cost"], r["ratio"]), (0, 0, 1))

    def test_shortfall(self):
        r = self.one("shortfall", arm="a", role="carrier")
        self.assertEqual((r["runs"], r["declines"], r["rule_unmeasured"]), (2, 8, 4))
        self.assertAlmostEqual(r["shortfall_bps"], 340_000 / 4)
        self.assertAlmostEqual(r["meter_share"], (160 + 100 * 140 / 300) / 340)
        self.assertAlmostEqual(r["margin_share"], (80 + 100 * 160 / 300) / 340)

    def test_the_report_is_the_same_twice(self):
        # Two sessions over the same catalog, each with its threads: the
        # same judged rows and the same sections.
        def judged():
            with forecast.connected() as c:
                decisions.prepare(c, SEL)
                return c.execute(f"SELECT {', '.join(decisions.JUDGED_COLS)} FROM dj_judged "
                                 "ORDER BY k, src, kind, node, n").fetchall()

        self.assertEqual(judged(), judged())
        once, twice = (json.dumps({k: v.records() for k, v in decisions.report(SEL, base="a", warn=[].append).items()},
                                  default=str) for _ in range(2))
        self.assertEqual(once, twice)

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
        self.assertEqual(sum(r["wrong"] for r in judged if (r["arm"], r["kind"]) == ("a", "decline")), 12)
        self.assertEqual(sum(r["declines"] for r in got["shortfall"].records() if r["arm"] == "a"), 8)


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
        # same ratio, (3 * 2 + 2 * 6 + 2.8) / (5 * 2 + 2.8), one wrong
        # decision's mean cost (28 / 10) added to each side.
        cells = (("x", (1, 2, 3)), ("y", (4, 5)))
        rows = synthetic({("base", "admit"): lambda c, s: (1, 2),
                          ("new", "admit"): lambda c, s: (1, 6 if c == "y" else 2)}, cells)
        rows.append({"arm": "new", "cell": "z", "seed": 1, "kind": "admit", "role": "relay", "node_min": 1.0,
                     "wrong": 50, "judged": 50, "cost": 50})
        (r,) = decisions.compare(rows, "base").records()
        # A pair the base lacks is left out; the fewest seeds of a cell, 2,
        # back the interval.
        self.assertEqual((r["pairs"], r["cells"], r["seeds"]), (5, 2, 2))
        self.assertAlmostEqual(r["one_cost"], 2.8)
        self.assertAlmostEqual(r["ratio"], 20.8 / 12.8)
        for x in (r["ratio_lo"], r["ratio_hi"]):
            self.assertAlmostEqual(x, 20.8 / 12.8, delta=20.8 / 12.8 / 129)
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
        # The shed's 3 wrong decisions of cost 1 read 4 to 1 with one more
        # each side; the declines' mean cost is 75 / 12.
        self.close([r["ratio"] for r in got], [4, (45 + 6.25) / (30 + 6.25), 1, 1])
        self.assertEqual([r["unit"] for r in got], ["wait-s", "wait-s", "pushes", "pushes"])
        self.assertAlmostEqual(got[2]["wrong_change"], 9)

    def test_a_rise_few_wrong_decisions_back_ranks_below_a_broad_one(self):
        cells = (("x", (1, 2, 3, 4, 5)), ("y", (1, 2, 3, 4, 5)))
        rows = synthetic({
            # Thirty times the wrong admits' cost, in every seed.
            ("base", "admit"): lambda c, s: (5, 10), ("new", "admit"): lambda c, s: (150, 300),
            # One wrong prune in one run of the arm, the base none.
            ("base", "prune"): lambda c, s: (0, 0), ("new", "prune"): lambda c, s: (int((c, s) == ("x", 1)),
                                                                                    0.06 * ((c, s) == ("x", 1))),
            # The base's one wrong decline, in one seed.
            ("base", "decline"): lambda c, s: (int((c, s) == ("y", 1)), 0.1 * ((c, s) == ("y", 1))),
            ("new", "decline"): lambda c, s: (3, 0.3)}, cells, node_min=10.0)
        got = {r["kind"]: r for r in decisions.compare(rows, "base").records()}
        self.assertEqual(list(got), ["admit", "decline", "prune"])
        self.assertAlmostEqual(got["admit"]["ratio"], 3002 / 102)
        self.assertAlmostEqual(got["prune"]["ratio"], 2)
        self.assertAlmostEqual(got["decline"]["ratio"], 3.1 / 0.2)
        # A resample without the base's decline reads the arm's cost against
        # one wrong decision's, 3.1 / 0.1, not against none.
        self.assertTrue(all(math.isfinite(got[k][x]) for k in got for x in ("ratio_lo", "ratio_hi")))
        self.assertAlmostEqual(got["decline"]["ratio_hi"], 3.1 / 0.1, delta=3.1 / 0.1 / 129)

    def close(self, got, want):
        self.assertEqual(len(got), len(want), got)
        for g, w in zip(got, want):
            self.assertAlmostEqual(g, w)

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
        # Each judge's standing on the three tests heads the text.
        self.assertTrue(text.startswith("## standing\n"))
        self.assertLess(text.index("seed_copies"), text.index("## judged\n"))
        self.assertIn("## compare\n", text)
        self.assertIn("## shortfall\n", text)
        got = json.loads(self.cli("--exp", SRC, *names, "--base", "a", "--json"))
        self.assertEqual(sorted(got), ["compare", "judged", "shortfall", "warnings"])
        self.same({s: got[s] for s in decisions.SECTIONS}, self.results)
        self.assertEqual(got["warnings"], self.warned)

    def test_each_judges_standing_is_shown(self):
        # Every judge's standing on (a), (b) and (c), where it leaves one
        # out among them, in the report's text and in simdb.py's help.
        self.assertEqual(tuple(decisions.STANDING), decisions.KINDS)
        for kind, text in decisions.STANDING.items():
            self.assertTrue(all(t in text for t in ("(a)", "(b)", "(c)")), kind)
        self.assertIn("not net", decisions.STANDING["seed_copies"])
        self.assertIn("partly net", decisions.STANDING["no_shed"])
        head = decisions.report_text({}).split("\n\n")[0]
        p = subprocess.run([sys.executable, str(golden_cli.SIMDB), "--help"], env=golden_cli.environment(self.root),
                           capture_output=True, text=True)
        self.assertEqual(p.returncode, 0, p.stderr)
        for got in (head, p.stdout):
            words = " ".join(got.split())
            for kind, text in decisions.STANDING.items():
                self.assertIn(f"{kind} {text}", words)


if __name__ == "__main__":
    unittest.main()
