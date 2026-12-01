# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""write_weights2.py: it reproduces the committed weights byte for byte, its
fields are the tokenizer's, the net keeps the meter's limits, and a plain
forward pass of the runner's model (checked against the first net's test's)
over readings built here gives the reading the algorithm in its docstring
gives: fixed readings at the algorithm's edges (no links, one link, liars,
released units, a bucket, either side of each bound), the ones
crates/strims-ppspp/tests/looped_weights2.rs runs through the Rust runner
(whose reference readings this checks), the first net's test's, and random
ones, which print how many took each branch and must take every one. Over
each, the last of LOOPS passes gives what a pass more does, and that pass
moves no channel on any token.

Bursts drained here through an uplink of a known rate, their links
interleaved by frame or by segment, read that rate with the budget's hold
at half of it and from 0.45 to 3 times it, and don't without the links' share
of the bytes, or with their units blank; sent whole in a standing queue they
read what the uplink delivers, whatever the probes waited; links held by
their own losses, with a quiet link's low round trip or far under dl, aren't
read as a queue. Nets with a constant changed miss the readings that pin it.
A budget that reads the net over bursts in a bucket, bursts sent whole, and
bursts beside a lying link keeps its copies, and one whose uplink fell
to half (interleaved or sent whole, through the uplink's queue) holds no
more than 1.25 times the copies the truth pays for for three checks.

  python3 hack/looped-meter/tests/test_write_weights2.py
"""

import ast
import collections
import itertools
import math
import os
import random
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
TOOLS = HERE.parent
REPO = TOOLS.parent.parent
sys.path.insert(0, str(TOOLS))
sys.path.insert(0, str(HERE))

import test_write_weights as first  # noqa: E402
import write_weights2 as W  # noqa: E402
from test_write_weights import HUGE_SPANS, SPAN_MAX, U32_MAX, UNIT, bin_fields, clamp, field, lg, tokens  # noqa: E402

COMMITTED = REPO / "crates" / "strims-ppspp" / "meter" / "looped2.json"
RUST_TEST = REPO / "crates" / "strims-ppspp" / "tests" / "looped_weights2.rs"
# The net's chords of log2 (a bound's rate is the difference of two, E's of
# four) and its search's last step put a reading within this of the
# algorithm's.
TOLERANCE = 0.15
# And within this of the uplink where bursts interleave, a byte stream's first
# read being a segment, which reads its units a sixth of an octave low.
SLACK = 0.25
# A reading further off than TOLERANCE must be the algorithm's with one or two
# of its bounds moved by this many octaves (dl by twice as many, the queue
# test's ramp being 0.1 wide, the yield by YIELD_NEAR of the bytes): the chords
# and ramps put the net on either side of a bound that near.
NEAR = 0.1
YIELD_NEAR = 0.002
# The random readings, before those drawn for a branch, and the most of them
# that may take a bound's other side. A path's times and a unit's bytes and
# span are drawn off the ramps of their own tests (first.random_reading's
# bands and random_unit's); no reading is drawn again for its bounds.
RANDOM = 160
MAX_NEAR = 0.1
# What a reading's bounds are moved by: the links' floor, the cap, the hold
# as the agreement tests read it, dl as the queue test reads it, the yield.
MOVES = ("floor", "cap", "hold", "dl", "yield")


def least(q, ldl):
    """The least a link's upper bound counts at."""
    return max(lg(field(q, "q_copy_rate")), ldl - math.log2(W.UNDER))


def bound_links(q, links, ldl, floor_move=0.0):
    """The links that count, [(lo, hi, bytes), ...], in exact arithmetic, and
    the branches they took."""
    counted, branches = [], set()
    floor = least(q, ldl) + floor_move
    push = field(q, "q_taken_push_1s")
    for l in links:
        took = field(l, "l_taken_push_1s")
        if not took:
            continue
        rates, sums, released = [], [], False
        for u in (0, 1):
            b = field(l, f"l_unit{u}_bytes") - W.FIRST
            s = clamp(field(l, f"l_unit{u}_read_span"), W.SPAN_LO, W.SPAN_HI)
            released = released or b / W.RATE_MAX - s >= W.RELEASE + W.RELEASE_RAMP / 2
            if b >= W.UNIT_MIN and s >= b / W.RATE_MAX:
                b, s = clamp(b, 2**10, 2**16), clamp(s, 2**-12, 2.0)
                rates.append(math.log2(b / s))
                sums.append((b, s))
        if released:
            branches.add("link: released")
            continue
        if not rates:
            branches.add("link: no unit")
            continue
        lo = max(rates)
        e = math.log2(sum(b for b, _ in sums) / sum(s for _, s in sums) * (1 + push) / (1 + took))
        hi = max(lo, e)
        if hi < floor:
            branches.add("link: under the floor")
            continue
        branches.add("link: lo" if hi == lo else "link: E")
        counted.append((lo, hi, took))
    return counted, branches


def level(counted, lowest, highest, yields=W.YIELD, total=None):
    """The m in [lowest, highest] at which the balance is -yields."""
    total = total or sum(w for _, _, w in counted)

    def balance(m):
        return sum(w * (clamp((lo - m) / W.RAMP, 0, 1) - clamp((m - hi) / W.RAMP, 0, 1)) for lo, hi, w in counted) / total

    a, b = lowest, highest
    for _ in range(60):
        m = (a + b) / 2
        a, b = (m, b) if balance(m) > -yields else (a, m)
    return (a + b) / 2


def in_band(counted, floor):
    """The share of the bytes on links whose lo is within SATURATED of dl."""
    low, high = floor + math.log2(W.UNDER / W.SATURATED), floor + math.log2(W.UNDER * W.SATURATED)
    return sum(w for lo, _, w in counted if low <= lo <= high) / sum(w for _, _, w in counted)


def share(counted, most):
    """The share of the bytes on links whose hi is under `most`."""
    return sum(w for _, hi, w in counted if hi < most) / sum(w for _, _, w in counted)


def algorithm(q, links, bins, cut, **moves):
    """The docstring's algorithm in exact arithmetic, its bounds moved by
    `moves` (MOVES): the reading and the branches it took."""
    move = lambda name: moves.get(name, 0.0)  # noqa: E731
    b0, b19 = bins[0], bins[19]
    t19 = sum(field(b19, f) for f in ("b_taken_push", "b_taken_answer", "b_taken_control"))
    dl = (field(q, "q_taken_2s") - t19 - field(b0, "b_unsent_sum") + field(b19, "b_unsent_sum")) / W.DL_SPAN
    ldl = math.log2(clamp(dl, 2**10, 2**25))
    busy = all(field(b, "b_unsent_links") >= 1 for b in bins[:10])

    based = [l for l in links if field(l, "l_base") > 0]
    age = lambda l: field(l, "l_echo_age") + field(l, "l_base")  # noqa: E731
    quiet = [l for l in based if field(l, "l_taken_push_1s") == 0 and age(l) <= W.QUIET_AGE]
    sensors = quiet or [l for l in based if age(l) <= W.FRESH_AGE]
    low = any(field(l, "l_rtt") - field(l, "l_base") < W.THETA for l in sensors)

    copy = lg(field(q, "q_copy_rate"))
    ceff = min(field(q, "q_copies"), field(q, "q_links"), W.HOLD_KNOTS[-1])
    hold = math.log2(ceff + 0.5) + copy - math.log2(W.UTIL)
    carried = max(lg(field(q, "q_taken_2s")) - 1, lg(field(q, "q_taken_10s")) - math.log2(10))
    cap = hold + math.log2(W.PLAUSIBLE) if cut else carried + math.log2(W.EXPLORE)

    counted, branches = bound_links(q, links, ldl, move("floor"))
    u, near, fell, banded = None, False, False, False
    if counted:
        lowest, highest = cap - W.FOOT, cap + W.TOP
        m = level(counted, lowest, highest, W.YIELD + move("yield"))
        u = m - W.RAMP * W.YIELD
        banded = in_band(counted, least(q, ldl) + move("floor")) >= 1 - W.AGREE - 1e-9
        near = not cut or share(counted, hold + math.log2(W.PLAUSIBLE) + move("hold")) > W.AGREE
        fell = share(counted, hold + move("hold")) > W.AGREE
        branches.add("U: the range's foot" if m < lowest + 0.05 else "U: its top" if m > highest - 0.05 else "U: between")
    saturated = u is None or u <= ldl + move("dl") + math.log2(W.SATURATED)
    cong = busy and not low and (saturated or banded)

    believed = u is not None and u <= cap + move("cap") and near
    e = u if believed else hold if cut else cap
    if u is None:
        estimate = "no link"
    elif believed:
        estimate = "U"
    else:
        estimate = "few links within the cap" if u <= cap + move("cap") else "past the cap"
    if not (believed and fell) and e < hold:
        e = hold
        branches.add("the hold's floor")
    elif believed and e < hold:
        branches.add("under the hold")
    reading = ldl if cong else max(ldl, e)
    branches |= {
        "sensors: " + ("quiet" if quiet else "fresh" if sensors else "none"),
        "queue: " + ("yes" if cong and saturated else "in band" if cong else "not busy" if not busy else "a low sensor" if low else "fast units"),
        ("cut: " if cut else "explore: ") + estimate,
        "reading: " + ("dl" if reading == ldl else "E"),
    }
    return reading, tuple(sorted(branches))


def either_side(reading, got):
    """Whether `got` is the algorithm's reading with a bound or two moved by
    NEAR (the yield by YIELD_NEAR)."""
    step = dict.fromkeys(MOVES, NEAR) | {"dl": 2 * NEAR, "yield": YIELD_NEAR}
    for a, b in itertools.combinations_with_replacement(MOVES, 2):
        for x, y in itertools.product((-1, 1), repeat=2):
            if abs(algorithm(*reading, **{a: x * step[a], b: y * step[b]})[0] - got) < TOLERANCE:
                return True
    return False


BRANCHES = (
    "sensors: quiet",
    "sensors: fresh",
    "sensors: none",
    "queue: yes",
    "queue: in band",
    "queue: not busy",
    "queue: a low sensor",
    "queue: fast units",
    "explore: U",
    "explore: past the cap",
    "explore: no link",
    "cut: U",
    "cut: past the cap",
    "cut: few links within the cap",
    "cut: no link",
    "the hold's floor",
    "under the hold",
    "reading: dl",
    "reading: E",
    "link: lo",
    "link: E",
    "link: no unit",
    "link: released",
    "link: under the floor",
    "U: between",
    "U: the range's foot",
    "U: its top",
)


# ---- The runner's model ----


class Forward:
    """first.forward over a net's non-zero weights, in their order."""

    def __init__(self, net):
        def rows(t):
            r, c = t["shape"]
            return [[(j, v) for j, v in enumerate(t["data"][i * c : (i + 1) * c]) if v] for i in range(r)]

        def columns(t):
            return [list(x) for x in zip(*first.mat(t))]

        e = net["embedding"]
        self.d, self.loops = net["d"], net["loops"]["c"]
        self.numeric, self.tables = rows(e["numeric"]), [rows(t) for t in e["tables"]]
        self.bias, self.readout = e["bias"]["data"], net["readout"]
        self.layers = []
        for l in net["layers"]:
            heads = []
            for h in l["heads"]:
                q, k, v = ([[(c, x) for c, x in enumerate(col) if x] for col in columns(h[m])] for m in "qkv")
                heads.append((q, k, v, h["scale"]))
            self.layers.append((l["d_k"], heads, rows(l["o"]), rows(l["w1"]), l["b1"]["data"], rows(l["w2"])))

    def embed(self, numeric, categorical):
        h = []
        for nums, cats in zip(numeric, categorical):
            x = list(self.bias)
            for f, v in enumerate(nums):
                if v:
                    for c, w in self.numeric[f]:
                        x[c] += v * w
            for c, v in enumerate(cats):
                for j, w in self.tables[c][v]:
                    x[j] += w
            h.append(x)
        return h

    def __call__(self, numeric, categorical, passes):
        h = self.embed(numeric, categorical)
        n = len(h)
        dot = lambda x, row: sum(x[c] * w for c, w in row)  # noqa: E731
        outs, states = [], []
        for _ in range(passes):
            for dk, heads, o, w1, b1, w2 in self.layers:
                cat = [[0.0] * (dk * len(heads)) for _ in range(n)]
                for hi, (qs, ks, vs, scale) in enumerate(heads):
                    keys = [[dot(x, r) for r in ks] for x in h]
                    values = [[dot(x, r) for r in vs] for x in h]
                    queries = [[dot(x, r) for r in qs] for x in h]
                    last = None
                    for i in range(n):
                        if queries[i] != last:
                            s = [sum(a * b for a, b in zip(queries[i], k)) * scale for k in keys]
                            m = max(s)
                            w = [math.exp(x - m) if x - m > -745 else 0.0 for x in s]
                            tot = sum(w)
                            got = [sum(w[j] * values[j][a] for j in range(n) if w[j]) / tot for a in range(dk)]
                            last = queries[i]
                        cat[i][hi * dk : hi * dk + dk] = got
                for t in range(n):
                    x = h[t]
                    for a, row in enumerate(o):
                        if cat[t][a]:
                            for c, w in row:
                                x[c] += cat[t][a] * w
                    u = [max(0.0, dot(x, row) + b) for row, b in zip(w1, b1)]
                    add = [sum(u[i] * w for i, w in row) for row in w2]
                    h[t] = [a + b for a, b in zip(x, add)]
            outs.append(sum(a * b for a, b in zip(self.readout["w"]["data"], h[0])) + self.readout["b"]["data"][0])
            states = (states + [[list(x) for x in h]])[-2:]
        return outs, states


# ---- Fixed readings ----

HONEST = ((UNIT, 0.06), (UNIT, 0.07))
NO_UNITS = ((0, 0.0), (0, 0.0))


def link(push=100000, units=HONEST, age=0.2, base=0.03, excess=0.0):
    return first.link(push, units, age, base, excess)


def make_query(bins, links, present=None, copies=2, rate=125000.0):
    """A query whose push bytes are its links' (100 ms bins are all pushes)."""
    q = first.make_query(bins, len(links) if present is None else present, copies, rate)
    q["q_taken_push_1s"] = sum(field(l, "l_taken_push_1s") for l in links)
    return q


def fixed():
    """(name, query, links, bins, cut) at the algorithm's edges."""
    out = []

    def case(name, links, bins, cut, copies=2, rate=125000.0, present=None, **fields):
        q = make_query(bins, links, present, copies, rate)
        q.update(fields)
        out.append((name, q, links, bins, cut))

    quiet_bins = first.make_bins(taken=1000)
    carried = first.make_bins()
    busy = first.make_bins(busy=True, taken=30000, unsent=20000)
    for cut in (False, True):
        case(f"no links, cut {cut}", [], quiet_bins, cut, copies=1)
        case(f"no links, busy, cut {cut}", [], busy, cut, copies=0)
        case(f"one link, cut {cut}", [link()], carried, cut)
        case(f"one link with one unit, cut {cut}", [link(units=((UNIT, 0.06), (0, 0.0)))], carried, cut)
        case(f"one link whose second unit stalled, cut {cut}", [link(units=((UNIT, 0.9), (UNIT, 0.07)))], carried, cut)
        case(f"three links alike, cut {cut}", [link() for _ in range(3)], carried, cut, copies=3)
        case(f"three links that took 100, 60 and 30 KB, cut {cut}", [link(push=p) for p in (100000, 60000, 30000)], carried, cut)
        case(f"24 links alike, cut {cut}", [link() for _ in range(24)], carried, cut, copies=8, present=40)
        case(f"every unit released, cut {cut}", [link(units=((UNIT, 2e-4), (UNIT, 0.07))) for _ in range(3)], carried, cut)
    unreported = [link(units=NO_UNITS) for _ in range(20)]
    case("20 links unreported after a cut, 20 copies at 1 MB/s", unreported, quiet_bins, True, copies=20, rate=1e6)
    case("3 links unreported after a cut, 8 copies at 1 MB/s", unreported[:3], quiet_bins, True, copies=8, rate=1e6)
    case("3 links unreported before the cut", unreported[:3], quiet_bins, False, copies=8, rate=1e6)
    case("80 copies on 200 links after a cut, no units (the hold past 64 copies)", unreported[:3], quiet_bins, True, 80, 20000.0, 200)
    case(
        "first reading: no copies, no copy rate, nothing taken",
        [link(push=0, units=NO_UNITS, base=None)],
        first.make_bins(taken=0),
        False,
        copies=0,
        rate=0.0,
    )
    queue = [link(excess=0.04), link(excess=0.04), link(push=0, excess=0.04), link(push=0, excess=0.04)]
    case("a standing queue", queue, busy, True)
    case("a standing queue beside a quiet link that never echoed", queue + [link(push=0, units=NO_UNITS, base=None)], busy, True)
    case("a standing queue beside a pushed link that never echoed", queue + [link(base=None)], busy, True)
    case("a standing queue, a quiet echo 1.3 s old with a low excess", queue + [link(push=0, age=1.3, excess=0.002)], busy, True)
    case("a standing queue, a quiet link's stale echo with a low excess", queue + [link(push=0, age=1.7, excess=0.002)], busy, True)
    stale = [link(age=5.0, excess=0.002), link(age=5.0, excess=0.002)]
    case("busy, every echo stale (no sensor)", stale, busy, True)
    fresh = [link(excess=0.04), link(excess=0.04)]
    case("busy, pushed sensors only, one low", fresh + [link(excess=0.002)], busy, True)
    case("busy, pushed sensors only, all high", fresh + [link(excess=0.05)], busy, True)
    case("a link released by a stall beside two steady ones", [link(), link(), link(units=((UNIT, 1e-4), (UNIT, 0.3)))], carried, True)
    case("a link far under the delivered rate beside two steady ones", [link(), link(), link(units=((UNIT, 1.5), (UNIT, 1.8)))], carried, True)
    peak = ((UNIT, 0.0025), (UNIT, 0.09))
    slow = [link(units=((UNIT, 0.1), (UNIT, 0.09))) for _ in range(3)]
    case("a bucket: a link's first unit at its peak, the others' slow", [link(units=peak)] + slow, carried, True, copies=8)
    case("a bucket that the bursts fit", [link(units=((UNIT, 0.0026), (UNIT, 0.0025))) for _ in range(3)], carried, True)
    # A liar's extremes: its bytes and its spans either way, beside two
    # honest links and beside none, pushed and quiet.
    for cut in (False, True):
        for units in (
            ((U32_MAX, 0.06), (UNIT, 0.07)),
            ((UNIT, 0.06), (U32_MAX, 0.07)),
            ((2e6, 0.06), (UNIT, 0.07)),
            ((UNIT, SPAN_MAX), (UNIT, 0.07)),
            ((UNIT, 0.06), (UNIT, -SPAN_MAX)),
            ((UNIT, -SPAN_MAX), (UNIT, -SPAN_MAX)),
            ((U32_MAX, SPAN_MAX), (U32_MAX, -SPAN_MAX)),
            ((UNIT, 1e11), (UNIT, 0.07)),
            ((UNIT, 1.9), (UNIT, 1.9)),
        ):
            name = " and ".join(f"{b:.4g} B in {s:.4g} s" for b, s in units)
            case(f"a liar's units {name} beside two links, cut {cut}", [link(), link(), link(units=units)], carried, cut)
        for span in HUGE_SPANS:
            for push in (100000, 0):
                liar = link(push=push, excess=0.04, units=((UNIT, span), (0, 0.0)))
                kind = "pushed" if push else "quiet"
                case(f"a standing queue beside a {kind} liar's lone unit, read span {span:.6g} s, cut {cut}", queue + [liar], busy, cut)
                case(f"a {kind} liar's lone unit alone, read span {span:.6g} s, cut {cut}", [liar], quiet_bins, cut, rate=4000.0)
    for readings in pins().values():
        out += readings
    return out


# A unit of 2^14 bytes past its first frame: at a power of two the chords of
# log2 are exact up to the same CHORD, so a rate of this over a power of two's
# span is exact.
POWER = 2.0**14


def rate_units(rate, share=1.0):
    """Two units alike whose E is `rate` (B/s) on a link of a share of the
    bytes, their spans exact wherever `rate·share` over POWER is a power of
    two."""
    return ((POWER + W.FIRST, POWER / (rate * share)),) * 2


def shared(rates, weights, held=2.0**6, dl=0.0, cut=True, push=2**21):
    """A reading of links whose E stand at `rates` (B/s) and whose shares of
    the pushed bytes are `weights`, with the hold at `held` B/s (16 copies')
    and the node delivering `dl` B/s."""
    total = sum(weights)
    links = [link(push=push * w / total, units=rate_units(r, w / total)) for r, w in zip(rates, weights)]
    bins = first.make_bins(taken=dl / 10)
    q = make_query(bins, links, present=24, copies=16)
    q["q_copy_rate"] = held * W.UTIL / 16.5 - 1
    return q, links, bins, cut


def pins():
    """{group: [(name, query, links, bins, cut), ...]}: readings a constant
    changed moves (see MUTANTS)."""
    out = collections.defaultdict(list)

    def pin(group, name, reading):
        out[group].append((f"{group}: {name}", *reading))

    C = 2.0**20
    # Links whose E are C but for one of 3 % of the bytes, stalled: the
    # balance stands 0.01 over -YIELD from its hi to C.
    low = shared([C] * 4 + [C / 8], [24.25] * 4 + [3.0], held=C / 2)
    pin("GAIN", "a link of 3 % of the bytes at an eighth of the others", low)
    pin("YIELD", "a link of 3 % of the bytes at an eighth of the others", low)
    # 24 links alike, the last of them out at C, the others' hi twice that.
    last = shared([C] + [C * 2] * 23, [1.0] * 24, held=C * 0.9)
    pin("YIELD", "24 links alike, one out last", last)
    # A unit whose bytes are 10 short of UNIT_MIN past its first frame, read in
    # 1 s beside a unit of the link's share of C, on a link of three.
    part = shared([C] * 3, [1.0] * 3, held=C / 2)
    part[1][0]["l_unit1_bytes"] = W.FIRST + W.UNIT_MIN - 10
    part[1][0]["l_unit1_read_span"] = 1.0
    pin("FAIL", "a link's second unit 10 bytes short, read in 1 s", part)
    for side in (-0.07, 0.07):
        name = f"{side:+} octaves of it"
        # A lone link's lo a little under and over the cap after the cut and
        # before it.
        pin("PLAUSIBLE", "a lone link " + name, shared([C], [1.0], held=C / W.PLAUSIBLE * 2**-side))
        pin("EXPLORE", "a lone link before the cut " + name, shared([C], [1.0], dl=C / W.EXPLORE * 2**-side, cut=False))
        # A low link's hi (exact) either side of dl over UNDER, or of a copy's
        # rate (the hold of one copy), where the others read C: it drops, or
        # draws the level under C to dl or the hold.
        dl = C / 2 * W.UNDER * 2**-side
        pin("UNDER", "a low link " + name, shared([C, C, C / 2], [1.5, 1.5, 1.0], held=C / 2, dl=dl))
        q, ls, bins, cut = shared([C, C, C / 4], [1.5, 1.5, 1.0])
        q.update(q_copy_rate=C / 4 * 2**-side - 1, q_copies=1)
        pin("copy rate", "a low link " + name, (q, ls, bins, cut))
    pin("EXPLORE", "a lone link before the cut at 4 times the cap", shared([C], [1.0], dl=C / 4 / W.EXPLORE, cut=False))
    for side in (-0.07, 0.17):
        pin("SATURATED", f"a lone link {side:+} octaves of it", saturated(C, side))
    # Links at half of the hold with 0.31 and 0.36 of the bytes, the others at
    # twice it: the hold, and under it; and links within the cap with as much,
    # the others far over it.
    for w in (0.31, 0.36):
        rest = [(1 - w) / 12] * 12
        under = [C / 2] + [C * 2] * 12
        pin("AGREE", f"{w} of the bytes under the hold", shared(under, [w] + rest, held=C))
        pin("AGREE", f"{w} of the bytes under the hold before the cut", shared(under, [w] + rest, held=C, dl=C / 4, cut=False))
        pin("AGREE", f"{w} of the bytes within the cap", shared([C * 2] + [C * 16] * 12, [w] + rest, held=C))
    # An uplink that fell: a third link's lie at twice the hold doesn't hold
    # the reading up.
    pin("AGREE", "a third of the bytes over a fallen uplink", shared([C / 2, C / 2, C * 2], [1.0] * 3, held=C))
    # Units at the edges of the release test: a third link of three whose
    # first unit came in 0.6 ms, 0.38 ms sooner than RATE_MAX allows, isn't
    # released, and its E is the others' half; one in 0.2 ms is, and drops.
    for span, name in ((6e-4, "0.38 ms sooner than RATE_MAX allows"), (2e-4, "0.78 ms sooner")):
        reading = shared([C, C * 2, C * 2], [1.0] * 3, held=C)
        reading[1][0].update(l_unit0_bytes=POWER + W.FIRST, l_unit0_read_span=span)
        pin("RELEASE", f"a third link's first unit read {name}", reading)
    # And of RATE_MAX's: a lone link's first unit read at 1.4 times it, which
    # doesn't count, and one read at 0.65 times it, which does.
    for times, held, name in ((1.4, C / 1.5, "over"), (0.65, 2.0**24 * 0.65 / 2, "under")):
        reading = shared([C], [1.0], held=held)
        reading[1][0].update(l_unit0_bytes=POWER + W.FIRST, l_unit0_read_span=POWER / (times * W.RATE_MAX))
        pin("RATE_MAX", f"a lone link's first unit read {name} RATE_MAX", reading)
    # A lone link's rate under the foot of the search's range: the range is
    # STEPS' sum twice under TOP over the cap.
    pin("TOP", "a lone link's rate under the range's foot", shared([C * 2.0**-3.7], [1.0], held=C))
    # Queues whose links drain at the uplink's rate, the last one at either
    # side of the band's ends.
    for k, ratio, name in ((4, 1.9, "inside the band's top"), (4, 2.15, "past it"), (4, 0.55, "inside its bottom"), (6, 0.45, "past it")):
        pin("SATURATED", f"{k} links draining at {ratio} times dl, {name}", lossy(k, ratio * C, C, 0.06, held=3 * C))
    return out


def saturated(C, side):
    """A lone link at C beside a standing queue, dl either side of where the
    queue test takes the link's units for fast ones."""
    dl = C / W.SATURATED * 2**-side
    bins = first.make_bins(busy=True, taken=dl / 10, unsent=20000)
    links = [link(push=2**21, units=rate_units(C), excess=0.04), link(push=0, excess=0.04)]
    q = make_query(bins, links, present=2, copies=1)
    q["q_copy_rate"] = C / 2 * W.UTIL / 1.5 - 1
    return q, links, bins, True


# The constants the pins pin, each changed to a value it must be told from.
MUTANTS = {
    "GAIN": [("GAIN", "10.0")],
    "FAIL": [("FAIL", "30.0")],
    "YIELD": [("YIELD", "0.1"), ("YIELD", "0.02")],
    "PLAUSIBLE": [("PLAUSIBLE", "2.75"), ("PLAUSIBLE", "2.5 / 1.1")],
    "EXPLORE": [("EXPLORE", "5.0"), ("EXPLORE", "4.0 / 1.25")],
    "SATURATED": [("SATURATED", "2.4"), ("SATURATED", "2.0 / 1.2")],
    "UNDER": [("UNDER", "1.375"), ("UNDER", "1.25 / 1.1")],
    "AGREE": [("AGREE", "0.5"), ("AGREE", "0.25")],
    "RELEASE": [("RELEASE", "2e-4"), ("RELEASE", "1e-3")],
    "RATE_MAX": [("RATE_MAX", "2.0**25"), ("RATE_MAX", "2.0**23")],
    "TOP": [("TOP", "0.2")],
}


def mutant(**constants):
    """write_weights2's net with constants changed, as its source says the
    rest of it follows."""
    src = Path(W.__file__).read_text()
    for name, value in constants.items():
        src, n = re.subn(rf"^{name} = .*$", f"{name} = {value}", src, flags=re.M)
        assert n == 1, name
    ns = {"__name__": "mutant", "__file__": W.__file__}
    exec(compile(src, W.__file__, "exec"), ns)
    return ns["net"]()


def rust_fixed():
    """looped_weights2.rs's FIXED readings, as (name, query, links, bins, cut,
    want)."""
    src = RUST_TEST.read_text()
    head = "const FIXED: &[Fixed] = "
    start = src.index(head) + len(head)
    block = src[start : src.index("\n];", start) + 2]
    text = re.sub(r"//[^\n]*", "", block).replace("Fixed {", "{").replace("&[", "[")
    text = re.sub(r"\b(name|cut|query|links|bins|want):", r'"\1":', text)
    text = re.sub(r"\btrue\b", "True", re.sub(r"\bfalse\b", "False", text))
    out = []
    for r in ast.literal_eval(text):
        bins = [bin_fields(k, dict(r["bins"])) for k in range(20)]
        out.append((r["name"], dict(r["query"]), [dict(l) for l in r["links"]], bins, r["cut"], r["want"]))
    return out


# ---- Bursts drained through a known uplink ----

# A frame's bytes after a unit's first, and the first's, which signs it.
FRAME, FIRST_FRAME = 4113, 4292
SEGMENT = 1448
# A copy's rate, and the bursts a second.
COPY, BURSTS = 327680.0, 4


def frames(unit):
    """A unit of so many frames' sizes."""
    return [FIRST_FRAME] + [FRAME] * (unit - 1)


def drain(bursts, uplink, runs=None, segment=None):
    """Each link's units' (bytes, read span), the latest first, when the
    links' bursts (each a list of units' frame counts) leave an uplink of a
    rate in B/s. In turns: a link's frame each, or with `segment` its next
    so many bytes, or the `runs`, [(link, frames), ...] in order. A unit's
    first read is its first frame's end, or its first segment's."""
    queues = []
    for units in bursts:
        pieces = []
        for u, n in enumerate(units):
            for i, size in enumerate(frames(n)):
                for at in range(0, size, segment or size):
                    pieces.append((u, i, min(segment or size, size - at), at))
        queues.append(collections.deque(pieces))
    if runs is None:
        order = []
        left = [len(q) for q in queues]
        while any(left):
            for k, n in enumerate(left):
                if n:
                    order.append(k)
                    left[k] -= 1
    else:
        order = [k for k, n in runs for _ in range(n)]
    reads = [[[] for _ in units] for units in bursts]
    t = 0.0
    for k in order:
        u, i, size, at = queues[k].popleft()
        t += size / uplink
        reads[k][u].append(t)
    assert not any(queues)
    out = []
    for units, rs in zip(bursts, reads):
        us = [(sum(frames(n)), r[-1] - r[0]) for n, r in zip(units, rs)]
        out.append(us[::-1] + [(0, 0.0)] * (2 - len(us)))
    return out


def burst_reading(bursts, uplink, held=0.5, cut=True, excess=None, **how):
    """A reading of a node whose links take these bursts twice a second, its
    budget holding `held` of the copies the uplink pays for (of a stream that
    16 copies of fill UTIL of it). `excess` gives each link's round trip past
    its base (0 by default): what its probe, ahead of its burst, waited for."""
    units = drain(bursts, uplink, **how)
    links = []
    for i, (b, us) in enumerate(zip(bursts, units)):
        took = 2 * sum(sum(frames(n)) for n in b)
        links.append(link(push=took, units=us, excess=excess[i] if excess else 0.0))
    second = sum(field(l, "l_taken_push_1s") for l in links)
    bins = first.make_bins(taken=second / 10)
    q = make_query(bins, links, present=64, copies=round(16 * held), rate=W.UTIL * uplink / 16)
    return q, links, bins, cut


def interleaved(held=0.5):
    """(name, uplink, reading) of bursts of two links or more whose frames
    interleave, whose uplink the net reads from the links' shares."""
    out = []
    for mbit, most in ((10, 3), (20, 6), (30, 11)):
        uplink = mbit * 125000.0
        for k in range(2, most + 1):
            out.append((f"{k} whole copies by frames, {mbit} Mbit/s", uplink, burst_reading([[8, 8]] * k, uplink, held)))
            out.append((f"{k} whole copies by segments, {mbit} Mbit/s", uplink, burst_reading([[8, 8]] * k, uplink, held, segment=SEGMENT)))
    uneven = [[8, 8], [5, 8], [3, 8], [2, 8], [7], [2, 2]]
    out.append(("six links of unequal parts by frames, 30 Mbit/s", 3.75e6, burst_reading(uneven, 3.75e6, held)))
    out.append(("six links of unequal parts by segments, 30 Mbit/s", 3.75e6, burst_reading(uneven, 3.75e6, held, segment=SEGMENT)))
    return out


def in_windows(held=0.5):
    """(name, uplink, reading) of bursts a transport sends a window at a time,
    a link's tail behind the next link's window (str0m's): the tail's E is at
    the uplink and some lo too."""
    two = [(0, 14), (1, 16), (0, 2)]
    four = [(0, 14), (1, 13), (2, 9), (3, 7), (0, 2)]
    uneven = [[8, 8], [5, 8], [1, 8], [7]]
    return [
        ("a window of 14 frames at once, 2 links, 10 Mbit/s", 1.25e6, burst_reading([[8, 8]] * 2, 1.25e6, held, runs=two)),
        ("windows at once, the first's tail last, 4 links, 30 Mbit/s", 3.75e6, burst_reading(uneven, 3.75e6, held, runs=four)),
    ]


def alone(held=0.5):
    """(name, uplink, reading) of a link's bursts alone."""
    out = []
    for mbit in (5, 10, 30):
        uplink = mbit * 125000.0
        out.append((f"1 whole copy by frames, {mbit} Mbit/s", uplink, burst_reading([[8, 8]], uplink, held)))
        out.append((f"1 whole copy by segments, {mbit} Mbit/s", uplink, burst_reading([[8, 8]], uplink, held, segment=SEGMENT)))
    return out


def waits(k, uplink):
    """How long each of k links' probes waits for the whole copies of the
    links before it, sent one after another."""
    burst = 2 * sum(frames(8))
    return [i * burst / uplink for i in range(k)]


def serial(k, uplink, held=1.0, cut=True, waited=False):
    """A reading of k links' whole copies sent one after another; `waited`,
    their probes queued behind the links before them, as they are."""
    excess = waits(k, uplink) if waited else None
    return burst_reading([[8, 8]] * k, uplink, held, cut=cut, excess=excess, runs=[(i, 16) for i in range(k)])


def queued(k, uplink, held, whole, standing=0.06, spread=0.0, quiet=0, cut=True):
    """A reading of k links' whole copies in a standing queue: every bin with
    unsent bytes, every round trip `standing` s past its base (and a later
    link's `spread` s more a place), the node delivering the uplink's rate."""
    runs = [(i, 16) for i in range(k)] if whole else None
    units = drain([[8, 8]] * k, uplink, runs=runs)
    links = [link(push=uplink / k, units=u, excess=standing + spread * i) for i, u in enumerate(units)]
    links += [link(push=0, excess=standing) for _ in range(quiet)]
    bins = first.make_bins(busy=True, taken=uplink / 10, unsent=30000)
    q = make_query(bins, links, present=64, copies=round(16 * held), rate=W.UTIL * uplink / 16)
    return q, links, bins, cut


def lossy(k, rate, dl, sensors, held=1.0, quiet_low=False):
    """A reading of k links (equal bytes) whose own losses hold each unit to
    `rate` (B/s) while the node delivers `dl`, the writes backlogged: the
    sensors' excess is `sensors` (the pushed ones'), and with `quiet_low` a
    link that took nothing reads no excess."""
    units = ((POWER + W.FIRST, POWER / rate),) * 2
    links = [link(push=dl / k, units=units, excess=sensors) for _ in range(k)]
    if quiet_low:
        links.append(link(push=0, excess=0.002))
    bins = first.make_bins(busy=True, taken=dl / 10, unsent=30000)
    q = make_query(bins, links, present=64, copies=round(16 * held))
    return q, links, bins, True


# ---- A budget in a loop ----

# A copy's rate, the cable bucket's depth (s of the uplink) and its peak.
LOOP_COPY = 286720.0
BUCKET, PEAK_RATE = 0.125, 12.5e6
# How long a standing queue keeps a probe, in a loop's.
STANDING = 0.08


def loop_reading(n, uplink, bucket=0.0, whole=False, liar=None):
    """A reading after a cut of a node that pushes n whole copies BURSTS
    times a second, interleaved by frames (or sent whole), through an uplink
    and its bucket; `liar` (fields) replaces the last link's report."""
    depth = bucket * uplink * PEAK_RATE / (PEAK_RATE - uplink)
    at = lambda x: x / PEAK_RATE if x <= depth else depth / PEAK_RATE + (x - depth) / uplink  # noqa: E731
    sizes = [f for _ in (0, 1) for f in frames(8)]
    order = [(i, j) for i in range(n) for j in range(16)] if whole else [(i, j) for j in range(16) for i in range(n)]
    reads, sent = [[None] * 16 for _ in range(n)], 0
    for i, j in order:
        sent += sizes[j]
        reads[i][j] = at(sent)
    took, unit = BURSTS * sum(sizes), sum(frames(8))
    links = [link(push=took, units=((unit, r[15] - r[8]), (unit, r[7] - r[0]))) for r in reads]
    if liar:
        links[-1].update(liar)
    bins = first.make_bins(taken=n * took / 10)
    return make_query(bins, links, present=24, copies=n, rate=LOOP_COPY), links, bins, True


def loop(read, n, uplink, checks=10, **how):
    """The copies a budget (meters::Budget's: up at once, down where a tenth
    under) holds from n on, over its checks of the readings."""
    out = [n]
    for _ in range(checks):
        pays = min(24, max(1, int(W.UTIL * 2 ** read(*loop_reading(n, uplink, **how)) / LOOP_COPY)))
        n = pays if pays > n or pays < 0.9 * n else n
        out.append(n)
    return out


def queue_reading(n, uplink, whole, cut, bucket=0.0, waited=True):
    """A reading of a node that pushes n whole copies BURSTS times a second,
    interleaved by frames or sent whole. Past what the uplink carries its
    queue stands: every bin ends with unsent bytes, a probe waits STANDING s
    for it, the links drain at the uplink, and (`waited`) a whole burst
    behind the links before it."""
    took = BURSTS * 2 * sum(frames(8))
    if not n * took > uplink and bucket:
        return loop_reading(n, uplink, bucket=bucket)
    over = n * took > uplink
    units = drain([[8, 8]] * n, uplink, runs=[(i, 16) for i in range(n)] if whole else None)
    behind = waits(n, uplink) if whole and waited else [0.0] * n
    stands = STANDING if over else 0.0
    links = [link(push=min(took, uplink / n), units=u, excess=stands + w) for u, w in zip(units, behind)]
    bins = first.make_bins(busy=over, taken=min(n * took, uplink) / 10, unsent=60000 if over else 0)
    return make_query(bins, links, present=24, copies=n, rate=LOOP_COPY), links, bins, cut


def queue_loop(read, n, uplink, whole, cut=True, checks=14, **how):
    """The copies a budget (meters::Budget's) holds over its checks, the
    uplink a queue stands in once they pass it."""
    out = [n]
    for _ in range(checks):
        q, links, bins, _ = queue_reading(n, uplink, whole, cut, **how)
        pays = min(24, max(1, int(W.UTIL * 2 ** read(q, links, bins, cut) / LOOP_COPY)))
        if pays > n:
            n = pays
        elif pays < 0.9 * n:
            n, cut = pays, True
        out.append(n)
    return out


def stays_above(copies, most):
    """The longest run of checks the copies stay over `most`."""
    run = longest = 0
    for n in copies:
        run = run + 1 if n > most else 0
        longest = max(longest, run)
    return longest


def lies():
    """What a lying link of the loop's whole units claims, by name: its latest
    read in a span, the other honest or as long."""
    whole = sum(frames(8))
    spans = {"1.9 ms": 0.0019, "5 ms": 0.005, "20 ms": 0.02, "0.3 s": 0.3, "0.5 s": 0.5, "3 s": 3.0}
    out = {n: {"l_unit0_bytes": whole, "l_unit0_read_span": s, "l_unit1_bytes": whole, "l_unit1_read_span": 0.06} for n, s in spans.items()}
    for n, s in spans.items():
        out["both " + n] = dict(out[n], l_unit1_read_span=s)
    return out


# ---- Random readings ----


def random_unit(rng, rate):
    """A unit's (bytes, read span), drained at about a rate in B/s."""
    kind = rng.choices(["honest", "none", "short", "released", "liar"], [16, 3, 1, 1, 1])[0]
    if kind == "none":
        return 0, 0.0
    if kind == "short":
        return rng.randint(1, int(W.FIRST + W.UNIT_MIN - W.UNIT_RAMP)), 10 ** rng.uniform(-3.5, 0)
    if kind == "released":
        return UNIT, rng.uniform(0, (UNIT - W.FIRST) / W.RATE_MAX - W.RELEASE - 2e-4)
    bytes_ = rng.choice([UNIT, UNIT, rng.randint(8405, UNIT)])
    least = (bytes_ - W.FIRST) / W.RATE_MAX + 1e-4
    honest = (bytes_, max(least, (bytes_ - W.FIRST) / rate * 2 ** rng.uniform(-0.6, 0.6)))
    if kind == "honest":
        return honest
    return rng.choice([(U32_MAX, honest[1]), (honest[0], SPAN_MAX), (honest[0], -SPAN_MAX), (U32_MAX, -SPAN_MAX)])


def random_reading(rng):
    """A reading's raw fields: (query, links, bins, cut)."""
    q, links, bins, cut = first.random_reading(rng)
    uplink = 2 ** rng.uniform(19.5, 23)
    pushed = [l for l in links if rng.random() < 0.7]
    peak = rng.choice(pushed) if len(pushed) > 2 and rng.random() < 0.5 else None
    for l in links:
        # The path's tests read the echo's age and base together.
        if "l_echo_age" in l:
            l["l_echo_age"] = max(0.0, l["l_echo_age"] - l["l_base"])
        l["l_taken_push_1s"] = rng.randint(40000, 400000) if any(l is x for x in pushed) else 0
    push = sum(l["l_taken_push_1s"] for l in links)
    for l in links:
        share = max(l["l_taken_push_1s"], 20000) / max(push, 20000)
        for u in (0, 1):
            l[f"l_unit{u}_bytes"], l[f"l_unit{u}_read_span"] = random_unit(rng, uplink * share)
        if l is peak:
            l["l_unit0_bytes"], l["l_unit0_read_span"] = UNIT, rng.uniform(0.0021, 0.003)
    q["q_taken_push_1s"] = push
    # A hold around the uplink, or far off it.
    q["q_copies"] = rng.randint(0, 20)
    hold = uplink * 2 ** rng.choice([rng.uniform(-1.2, 1.5), rng.uniform(-3, 6)])
    q["q_copy_rate"] = rng.choice([1, 1, 1, 0]) * hold * W.UTIL / (min(q["q_copies"], q["q_links"]) + 0.5)
    return q, links, bins, cut


class WriteWeights2(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.net = W.net()
        cls.forward = Forward(cls.net)
        cls.first_forward = Forward(first.W.net())

    def test_reproduces_the_committed_weights(self):
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "looped2.json")
            subprocess.run([sys.executable, str(TOOLS / "write_weights2.py"), out], check=True)
            self.assertEqual(Path(out).read_bytes(), COMMITTED.read_bytes())

    def test_fields_are_the_tokenizers(self):
        src = first.TOKENIZER.read_text()
        block = src[src.index("fields! {") : src.index("}", src.index("fields! {"))]
        names = re.findall(r':\s*"([a-z0-9_]+)"\s*"', block)
        self.assertEqual(tuple(names), tuple(W.FIELDS))

    def test_the_channel_table_is_the_channels(self):
        rows = re.findall(r"^    ([ \d]\d|  )  (.{20}) (in|attn|mlp)", W.__doc__, re.M)
        listed, ch = {}, None
        for number, names, _ in rows:
            ch = int(number) if number.strip() else ch
            for name in re.split(r" +/ +| +", names.strip()):
                if name != "-":
                    listed[name] = ch
        self.assertEqual(listed, W.CH)

    def test_keeps_the_meters_limits(self):
        net = self.net
        d, n = net["d"], 45
        self.assertEqual(net["meta"]["schema"], "strims-looped-meter/2")
        self.assertLessEqual(d, 64)
        self.assertLessEqual(len(net["layers"]), 4)
        weights = 0

        def count(x):
            nonlocal weights
            if isinstance(x, dict):
                if "shape" in x:
                    weights += len(x["data"])
                    return
                for v in x.values():
                    count(v)
            elif isinstance(x, list):
                for v in x:
                    count(v)

        count({k: v for k, v in net.items() if k in ("embedding", "layers", "readout")})
        weights += sum(len(l["heads"]) for l in net["layers"])
        self.assertLessEqual(weights, 20_000)
        flops = n * (2 * d * net["numeric"] + d * len(net["categorical"]))
        block = 0
        for l in net["layers"]:
            self.assertLessEqual(len(l["heads"]), 4)
            dk, dh, nh = l["d_k"], l["d_hidden"], len(l["heads"])
            block += nh * (n * 6 * d * dk + n * n * (4 * dk + 4 + first.EXP_FLOPS) + n * dk)
            if nh:
                block += n * (2 * nh * dk * d + d)
            block += n * (dh * (2 * d + 2) + d * (2 * dh + 2))
        flops += net["loops"]["c"] * block + 2 * d + 1
        print(f"\nweights {weights}, flops at {n} tokens {flops}")
        self.assertLessEqual(flops, 20_000_000)

    def read(self, q, links, bins, cut, forward=None):
        """The net's reading, a fixed point past LOOPS."""
        forward = forward or self.forward
        nums, cats = tokens(q, links, bins, cut)
        outs, (last, past) = forward(nums, cats, forward.loops + 1)
        for t, (a, b) in enumerate(zip(last, past)):
            for c, (x, y) in enumerate(zip(a, b)):
                self.assertLessEqual(abs(x - y), 1e-9 * (1 + abs(x)), f"token {t} channel {c} moved {x} -> {y}")
        return outs[forward.loops - 1]

    def check(self, name, q, links, bins, cut, want=None):
        """The net's reading of a reading, and whether it stood on the other
        side of a bound within NEAR of it."""
        with self.subTest(name):
            want = algorithm(q, links, bins, cut)[0] if want is None else want
            got = self.read(q, links, bins, cut)
            near = abs(got - want) >= TOLERANCE
            if near:
                self.assertTrue(either_side((q, links, bins, cut), got), f"{name}: {got} against {want}")
            return got, near
        return None, False

    def test_the_forward_pass_is_the_first_nets_tests(self):
        rng = random.Random(3)
        readings = [r for _, _, r in in_windows()] + [random_reading(rng) for _ in range(3)]
        for net, forward in ((self.net, self.forward), (first.W.net(), self.first_forward)):
            for reading in readings:
                nums, cats = tokens(*reading)
                want, (a, b) = first.forward(net, nums, cats, forward.loops + 1)
                got, (x, y) = forward(nums, cats, forward.loops + 1)
                self.assertEqual(got, want)
                self.assertEqual(list(itertools.chain(*x, *y)), list(itertools.chain(*a, *b)))

    def test_fixed_readings(self):
        near = []
        for name, q, links, bins, cut in fixed():
            want, branches = algorithm(q, links, bins, cut)
            got, side = self.check(name, q, links, bins, cut, want)
            near += [name] * side
            if got is not None:
                print(f"\n  {name}: net {got:.3f}, algorithm {want:.3f} ({'; '.join(branches)})", end="")
        self.assertEqual(near, [])

    def test_the_first_nets_readings(self):
        for name, q, links, bins, cut in first.fixed():
            q = dict(q, q_taken_push_1s=sum(field(l, "l_taken_push_1s") for l in links))
            links = [dict(l, l_echo_age=max(0.0, field(l, "l_echo_age") - field(l, "l_base"))) if "l_echo_age" in l else l for l in links]
            want, _ = algorithm(q, links, bins, cut)
            self.check("the first net's " + name, q, links, bins, cut, want)

    def test_rust_readings_are_the_algorithms(self):
        rs = rust_fixed()
        self.assertTrue(rs)
        for name, q, links, bins, cut, want in rs:
            alg, _ = algorithm(q, links, bins, cut)
            self.assertLess(abs(alg - want), 1e-6, f"looped_weights2.rs {name}: want {want}, the algorithm {alg:.9f}")
            _, near = self.check(name, q, links, bins, cut, want)
            self.assertFalse(near)

    def test_changed_constants_miss_the_readings_that_pin_them(self):
        groups = pins()
        self.assertEqual(set(groups) - {"copy rate"}, set(MUTANTS))
        for group, changes in MUTANTS.items():
            for name, value in changes:
                forward = Forward(mutant(**{name: value}))
                missed = 0
                for pin, *reading in groups[group]:
                    got = self.read(*reading, forward=forward)
                    missed += abs(got - algorithm(*reading)[0]) >= TOLERANCE
                print(f"\n  {name} = {value}: {missed} of {len(groups[group])} {group} readings missed", end="")
                self.assertGreater(missed, 0, f"{name} = {value}")

    def test_the_search_range(self):
        # The range ends 0.4 octaves over the cap and 4.52 under it (2.5 times
        # the hold, the hold 20), in figures no constant of the net moves.
        for name, *reading in pins()["TOP"]:
            got = self.read(*reading)
            self.assertLess(abs(got - 16.79), 0.05, name)

    def test_bursts_read_their_uplink(self):
        # At half of the uplink's hold, and from 0.45 to 3 times it.
        for held in (0.5, 0.45, 0.75, 1.0, 1.5, 2.0, 3.0):
            worst = 0.0
            for name, uplink, reading in interleaved(held) + in_windows(held) + alone(held):
                with self.subTest(name, held=held):
                    want, _ = algorithm(*reading)
                    got = self.read(*reading)
                    worst = max(worst, abs(got - math.log2(uplink)))
                    if held == 0.5:
                        print(f"\n  {name}: net {got:.3f}, algorithm {want:.3f}, uplink {math.log2(uplink):.3f}", end="")
                    self.assertLess(abs(got - want), TOLERANCE)
                    self.assertLess(abs(got - math.log2(uplink)), SLACK)
            print(f"\n  the hold at {held} of the uplink: the worst {worst:.2f} octaves off", end="")

    def test_without_the_units_every_burst_misses(self):
        for name, uplink, (q, links, bins, cut) in interleaved() + in_windows() + alone():
            blank = [{k: v for k, v in l.items() if "unit" not in k} for l in links]
            got = self.read(q, blank, bins, cut) - math.log2(uplink)
            self.assertGreater(abs(got), SLACK, name)

    def test_without_the_links_share_every_interleaved_burst_misses(self):
        layers = W.build()
        share = {W.CH["pushl"], W.CH["in4"]}
        units, cut_out = {}, 0
        for (w, b), o in layers[2].units.items():
            if share <= {c for c, _ in w}:
                w, cut_out = tuple((c, v) for c, v in w if c not in share), cut_out + 1
            units[(w, b)] = o
        self.assertEqual(cut_out, 1)
        layers[2].units = units
        forward = Forward(dict(self.net, layers=[W.layer_json(l) for l in layers]))
        missed = 0
        for name, uplink, reading in interleaved():
            got = self.read(*reading, forward=forward) - math.log2(uplink)
            self.assertGreater(abs(got), SLACK, f"without the share, {name}: {got:+.2f} octaves")
            missed += 1
        print(f"\n  without the share all {missed} readings of interleaved bursts miss", end="")

    def test_bursts_sent_whole(self):
        # k links' equal bursts one after the other leave what k times the
        # uplink, interleaved, leaves but for the probes, of which the net
        # reads none but a queue's: with the probes waiting behind the bursts
        # before them it reads the same, though the later links' wait was at
        # least their own units' spans and the first's none.
        for mbit in (10, 20, 30):
            C = mbit * 125000.0
            for k in (2, 3, 4, 6):
                for cut in (True, False):
                    reading = serial(k, C, cut=cut)
                    got, want = self.read(*reading), algorithm(*reading)[0]
                    one = self.read(*reading, forward=self.first_forward)
                    off, net1 = got - math.log2(C), one - math.log2(C)
                    waited = serial(k, C, cut=cut, waited=True)
                    behind = [field(l, "l_rtt") - field(l, "l_base") for l in waited[1]]
                    spans = [field(l, "l_unit0_read_span") + field(l, "l_unit1_read_span") for l in waited[1]]
                    self.assertLess(max(x / s for x, s in zip(behind[:1], spans[:1])), 0.05)
                    self.assertGreater(min(x / s for x, s in zip(behind[1:], spans[1:])), 0.95)
                    self.assertLess(abs(self.read(*waited) - got), 1e-9)
                    print(f"\n  {k} links' bursts whole, {mbit} Mbit/s, cut {cut}: net {off:+.2f} octaves, first net {net1:+.2f}", end="")
                    self.assertLess(abs(got - want), TOLERANCE)
                    if cut:
                        # k = 2 is within the cap, past 2 the hold (the uplink).
                        self.assertLess(abs(off - (1.0 if k == 2 else 0.0)), SLACK)
                        self.assertGreater(got, one - TOLERANCE)
                # With the hold at twice the uplink k·C is within the cap to
                # k = 5.
                got = self.read(*serial(k, C, held=2.0))
                self.assertLess(abs(got - math.log2(C) - math.log2(k if k < 6 else 2)), SLACK)

    def test_a_queue_of_bursts_sent_whole(self):
        # A standing queue's links' bursts leave the uplink one after the
        # other, or interleave: it reads what the uplink delivers whichever
        # they do, and whether the probes wait alike or behind one another.
        for k, hold, whole, spread, cut in itertools.product((1, 2, 3, 4, 6, 9), (0.75, 1.0, 1.4, 2.0, 2.4), (True, False), (0.0, 0.05), (True, False)):
            C = 1.25e6
            reading = queued(k, C, hold, whole, spread=spread, cut=cut)
            what = f"k {k}, hold {hold} of the uplink, {'whole' if whole else 'interleaved'}, probes {spread} s apart, cut {cut}"
            with self.subTest(what):
                want, branches = algorithm(*reading)
                got = self.read(*reading)
                self.assertLess(abs(got - want), TOLERANCE)
                self.assertLess(abs(got - math.log2(C)), SLACK, branches)
        # And beside quiet links whose probes wait for the queue, and one of
        # whose reads no excess.
        for quiet, low, queue in ((2, False, True), (2, True, False)):
            q, links, bins, cut = queued(4, 1.25e6, 2.0, True, quiet=quiet)
            if low:
                links[-1].update(l_rtt=field(links[-1], "l_base") + 0.002)
            got = self.read(q, links, bins, cut)
            self.assertEqual(abs(got - math.log2(1.25e6)) < SLACK, queue)

    def test_a_queues_share_of_the_bytes(self):
        # Eight equal links, so many of which drain at 0.9 of dl and the rest
        # at 0.35 (E 2.8 dl, far over SATURATED times dl): a queue from six of
        # them on (AGREE of the bytes is 2.67 links).
        C = 2.0**20
        for n in (3, 4, 5, 6, 7, 8):
            reading = lossy(8, 0.35 * C, C, 0.06, held=3 * C)
            for i in range(n):
                span = POWER / (0.9 * C)
                reading[1][i].update(l_unit0_read_span=span, l_unit1_read_span=span)
            want, branches = algorithm(*reading)
            got = self.read(*reading)
            self.assertLess(abs(got - want), TOLERANCE)
            self.assertEqual("queue: in band" in branches, n >= 6, (n, branches))
            self.assertEqual(abs(got - 20.0) < TOLERANCE, n >= 6, (n, got))
        # Of the bytes, not of the links: half of four links in band that have
        # 4/5 of them, and 3 of 4 that have a third (one fast).
        for weights, rates, queue in (((4, 4, 1, 1), (0.9, 0.9, 0.3, 0.3), True), ((1, 1, 1, 6), (0.9, 0.9, 0.9, 2.5), False)):
            links = []
            for w, rate in zip(weights, rates):
                unit = (POWER + W.FIRST, POWER / (rate * C))
                links.append(link(push=C * w / sum(weights), units=(unit, unit), excess=0.06))
            bins = first.make_bins(busy=True, taken=C / 10, unsent=30000)
            q = make_query(bins, links, present=64, copies=48)
            q["q_copy_rate"] = 3 * C * W.UTIL / 48.5
            want, branches = algorithm(q, links, bins, True)
            got = self.read(q, links, bins, True)
            self.assertLess(abs(got - want), TOLERANCE)
            self.assertEqual("queue: in band" in branches, queue, (weights, branches))
            self.assertEqual(abs(got - 20.0) < TOLERANCE, queue, (weights, got))

    def test_a_loss_limited_transport_is_not_a_queue(self):
        # Transports held by their own losses, each with a backlog of its own
        # (its probe behind it): with a quiet link that echoes at its base the
        # net doesn't read their rate as the uplink's, and without one it
        # doesn't where the links drain far under dl (their bursts
        # interleaved) and their E says the uplink had room.
        C = 2.0**20
        for k, ratio in ((4, 0.7), (6, 0.45), (8, 0.3), (12, 0.2), (24, 0.12)):
            for quiet in (True, False) if ratio < 0.5 else (True,):
                reading = lossy(k, ratio * C, C, 0.1, held=3 * C, quiet_low=quiet)
                want, branches = algorithm(*reading)
                got = self.read(*reading)
                what = f"{k} links draining at {ratio} of dl, {'a quiet link at its base' if quiet else 'no quiet link'}"
                with self.subTest(what):
                    self.assertLess(abs(got - want), TOLERANCE)
                    self.assertNotIn("reading: dl", branches)
                    self.assertGreater(got, 20.0 + 1)
        # Not told apart from a queue without a quiet link: links that drain
        # at between a half and twice dl, whose E says the uplink had room.
        reading = lossy(3, 0.8 * C, C, 0.1, held=3 * C)
        self.assertLess(abs(self.read(*reading) - 20.0), TOLERANCE)
        self.assertIn("queue: in band", algorithm(*reading)[1])

    def test_a_budget_in_a_loop(self):
        one = lambda *r: self.read(*r, forward=self.first_forward)  # noqa: E731
        for mbit, n in ((10, 3), (20, 6), (30, 9), (50, 15)):
            for bucket in (0.0, BUCKET):
                for whole in (False, True) if not bucket else (False,):
                    two = loop(self.read, n, mbit * 125000.0, bucket=bucket, whole=whole)
                    net1 = loop(one, n, mbit * 125000.0, bucket=bucket, whole=whole)
                    print(f"\n  {mbit} Mbit/s, {'a bucket of 125 ms' if bucket else 'sent whole' if whole else 'interleaved'}, from {n} copies: net {two}, first net {net1}", end="")
                    self.assertTrue(all(a >= b for a, b in zip(two, net1)), (two, net1))
                    # A budget's copies ask for no more than a quarter over
                    # the uplink.
                    self.assertLessEqual(max(two) * LOOP_COPY, 1.25 * mbit * 125000.0, two)
                    if bucket and mbit < 50:
                        # The copies' bursts are past the bucket at 50 Mbit/s,
                        # and read as an uplink of their peak (within the cap).
                        self.assertEqual(two, [n] * len(two))
                    if not bucket:
                        self.assertGreaterEqual(min(two), n - 1)

    def test_a_budget_in_a_queues_loop(self):
        # Bursts that interleave or leave whole on an uplink whose queue
        # stands once the copies pass it, from the copies a twice faster
        # uplink paid for, from the truth's and from one before a cut: within
        # three checks the copies are at most 1.25 times what the truth pays
        # for, and again after any check; net and the first net side by side.
        one = lambda *r: self.read(*r, forward=self.first_forward)  # noqa: E731
        for mbit, truth in ((10, 3), (20, 6), (30, 9), (50, 15)):
            uplink = mbit * 125000.0
            for whole in (True, False):
                for start, name, cut in ((min(24, 2 * truth), "twice it", True), (truth, "it", True), (1, "one", False)):
                    for waited in (True, False) if whole else (True,):
                        two = queue_loop(self.read, start, uplink, whole, cut, waited=waited)
                        net1 = queue_loop(one, start, uplink, whole, cut, waited=waited)
                        how = f"{mbit} Mbit/s, {'sent whole' if whole else 'interleaved'}{'' if waited else ' (probes alike)'}, from {start} copies ({name}, cut {cut})"
                        print(f"\n  {how}: net {two}, first net {net1}", end="")
                        self.assertLessEqual(stays_above(two[1:], 1.25 * truth), 3, how)
                        self.assertGreaterEqual(min(two[4:]), 1, how)
                        if start > 1:
                            self.assertLessEqual(max(two[4:]), 1.25 * truth, how)
                            self.assertGreaterEqual(min(two[4:]), truth / 2, how)
        # Through a cable bucket the bursts read as their peak's until the
        # queue stands.
        for mbit, truth in ((40, 12), (50, 15), (60, 18)):
            uplink = mbit * 125000.0
            two = queue_loop(self.read, min(24, truth), uplink, False, bucket=BUCKET)
            print(f"\n  {mbit} Mbit/s, a bucket of 125 ms with its queue, from {min(24, truth)} copies: net {two}", end="")
            # Up to 1.4 times the uplink's copies every other check at 40
            # Mbit/s, 1.1 of them at 50.
            self.assertLessEqual(stays_above(two[1:], 1.25 * uplink / LOOP_COPY), 1, two)

    def test_a_liar_of_more_than_a_third_raises_the_reading(self):
        # Others past the cap, a link of a third to a half of the bytes that
        # claims to be within it: the reading rises over the hold, at most
        # PLAUSIBLE times it (the docstring's bound), and with a third or less
        # it is the hold.
        C = 2.0**20
        hold, highest = 20.0, 20.0 + math.log2(W.PLAUSIBLE)
        raised = collections.Counter()
        for w in (0.05, 0.2, 0.3, 0.33, 0.35, 0.36, 0.4, 0.45, 0.5):
            for claim in (1.2, 1.5, 2.0, 2.4, 2.49, 3.0, 5.0, 8.0):
                for others in (2, 4):
                    rates = [8 * C] * others + [claim * C]
                    reading = shared(rates, [(1 - w) / others] * others + [w], held=C, dl=C / 4)
                    got = self.read(*reading)
                    what = (w, claim, others)
                    self.assertLessEqual(got, highest + TOLERANCE, what)
                    if w <= W.AGREE:
                        self.assertLess(got, hold + TOLERANCE, what)
                    if claim >= 3:
                        # A claim past the cap, whatever its share, is not
                        # believed.
                        self.assertLess(got, hold + TOLERANCE, what)
                    raised[w] += got > hold + 0.5
        self.assertEqual(sum(v for w, v in raised.items() if w <= W.AGREE), 0)
        self.assertGreater(sum(v for w, v in raised.items() if w > W.AGREE), 10)

    def test_a_lying_link_and_a_queue(self):
        # The links' bands are of two thirds of the bytes: with every sensor
        # high and the writes backlogged, a lying link of a third or less
        # neither makes a queue of loss-limited links (its claim in band) nor
        # stops one that drains in turn.
        for k, ratio in ((4, 0.8), (6, 0.45), (8, 0.3)):
            band = 0.5 <= ratio <= 2.0
            for w in (0.05, 0.1, 0.2, 0.3):
                for claim in (0.05, 0.4, 0.8, 1.5, 1.9, 3.0, 20.0):
                    q, links, bins, cut = lossy(k, ratio * 2.0**20, 2.0**20, 0.1, held=3 * 2.0**20)
                    liar = link(push=0, units=rate_units(1.0), excess=0.1)
                    others = sum(field(l, "l_taken_push_1s") for l in links)
                    liar["l_taken_push_1s"] = others * w / (1 - w)
                    span = POWER / (claim * 2.0**20)
                    liar.update({f"l_unit{u}_bytes": POWER + W.FIRST for u in (0, 1)} | {f"l_unit{u}_read_span": span for u in (0, 1)})
                    q["q_taken_push_1s"] = others / (1 - w)
                    got = self.read(q, links + [liar], bins, cut)
                    what = (k, ratio, w, claim)
                    self.assertGreaterEqual(got, 20.0 - TOLERANCE, what)
                    if band:
                        self.assertLess(got, 20.0 + TOLERANCE, what)

    def test_a_lying_link_keeps_the_budgets_copies(self):
        # An uplink that pays for half a copy more than the copies, which no
        # chord of log2 turns.
        for n in (3, 6, 9, 15):
            uplink = (n + 0.5) * LOOP_COPY / W.UTIL
            for how in (dict(), dict(whole=True)) + ((dict(bucket=BUCKET),) if n < 15 else ()):
                for name, lie in lies().items():
                    two = loop(self.read, n, uplink, checks=6, liar=lie, **how)
                    self.assertEqual(two, [n] * len(two), f"{n} copies, {how}, {name}")

    def test_a_lying_links_pull(self):
        # A lying link of at most AGREE of the bytes, beside honest ones whose
        # bounds it can't touch: the docstring's bounds on the reading after
        # the cut, over its claims.
        rng = random.Random(5)
        seen = collections.Counter()
        C = 2.0**20
        for _ in range(250):
            k = rng.choice([2, 3, 5, 8])
            rates = [C * 2 ** rng.uniform(-0.2, 0.2) for _ in range(k)]
            weights = [rng.uniform(0.5, 1.5) for _ in range(k)]
            w = rng.uniform(0.02, W.AGREE - 0.005)
            liar = w / (1 - w) * sum(weights)
            held = C * 2 ** rng.choice([rng.uniform(-2.3, -1.0), rng.uniform(-1.0, 1.5)])
            q, links, bins, cut = shared(rates + [C], weights + [liar], held=held, dl=C * rng.uniform(0.0, 0.6))
            claim = rng.choice(["honest", "fast", "slow", "bytes", "span"])
            if claim != "honest":
                span = {"fast": rng.uniform(0.0018, 0.05), "slow": 10 ** rng.uniform(-1, 0.5), "bytes": 0.05, "span": rng.choice([0.0, SPAN_MAX, -SPAN_MAX])}[claim]
                size = U32_MAX if claim == "bytes" else POWER + W.FIRST
                for u in (0, 1):
                    if rng.random() < 0.8:
                        links[-1][f"l_unit{u}_bytes"], links[-1][f"l_unit{u}_read_span"] = size, span
            got = self.read(q, links, bins, cut)
            # The others' bounds, lo a link's own unit's rate and hi its E.
            others = [(math.log2(POWER / field(l, "l_unit0_read_span")), math.log2(r), p) for l, r, p in zip(links, rates, weights)]
            total = sum(weights) + liar
            highest = level(others, 10.0, 26.0, W.YIELD + liar / total, total) - W.RAMP * W.YIELD
            hold, cap = math.log2(held), math.log2(held * W.PLAUSIBLE)
            taken = sum(field(b, "b_taken_push") for b in bins)
            dl = math.log2(max((taken - field(bins[19], "b_taken_push")) / W.DL_SPAN, 2**10))
            what = (claim, k, w, held / C)
            under = share(others, hold)
            # It can't bring the reading under the hold where the others don't,
            # nor keep it up where they fell ...
            self.assertGreaterEqual(got, max(dl, hold if under < 0.01 else -math.inf) - TOLERANCE, what)
            if under > 0.99:
                self.assertLessEqual(got, max(dl, highest) + TOLERANCE, what)
            # ... nor raise it where they are past the cap, nor past the cap or
            # the level of the others.
            if share(others, cap + NEAR) < 0.01:
                self.assertLessEqual(got, max(dl, hold) + TOLERANCE, what)
            self.assertLessEqual(got, max(dl, hold, min(highest, cap)) + TOLERANCE, what)
            seen[claim] += 1
            seen["others over the hold"] += under < 0.01
            seen["others under it"] += under > 0.99
            seen["others past the cap"] += share(others, cap + NEAR) < 0.01
        self.assertGreater(min(seen.values()), 10)
        # With two links the liar holds half: it brings the reading under the
        # hold, but not under dl.
        q, links, bins, cut = shared([C, C], [1.0, 1.0], held=C, dl=C / 4)
        links[1].update({"l_unit0_read_span": POWER / (C / 2.2 * 0.5), "l_unit1_read_span": POWER / (C / 2.2 * 0.5)})
        got = self.read(q, links, bins, cut)
        self.assertLess(got, math.log2(C) - 0.5)
        self.assertGreater(got, math.log2(C / 4) - TOLERANCE)
        print(f"\n  readings beside a lying link: {dict(seen)}", end="")

    def test_random_readings_take_every_branch(self):
        rng = random.Random(1)
        seen = collections.Counter()
        read = drawn = near = 0
        worst = 0.0
        # RANDOM readings, then those that take a branch none did.
        while read < RANDOM or set(BRANCHES) - set(seen):
            q, links, bins, cut = random_reading(rng)
            want, branches = algorithm(q, links, bins, cut)
            if read >= RANDOM and not set(branches) - set(seen):
                drawn += 1
                self.assertLess(drawn, 20_000, set(BRANCHES) - set(seen))
                continue
            read += 1
            seen.update(branches)
            got, side = self.check(f"random reading {read}", q, links, bins, cut, want)
            near += side
            worst = max(worst, abs(got - want)) if got is not None and not side else worst
        print(f"\n  {read} random readings ({drawn} more drawn for a branch), {near} on the other side of a bound, the rest {worst:.3f} octaves off at most:")
        for b in BRANCHES:
            print(f"    {b}: {seen[b]}")
        self.assertEqual(set(seen) - set(BRANCHES), set())
        self.assertLessEqual(near, MAX_NEAR * read)


if __name__ == "__main__":
    unittest.main()
