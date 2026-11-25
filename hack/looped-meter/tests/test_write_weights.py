# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""write_weights.py: it reproduces the committed weights byte for byte, its
fields are the tokenizer's, the net keeps the meter's limits, and a plain
forward pass of the runner's model over readings built here gives the
reading the algorithm in its docstring gives: fixed readings at the
algorithm's edges, the ones crates/strims-ppspp/tests/looped_weights.rs
runs through the Rust runner (whose reference readings this checks), and
random ones, which print how many took each branch and must take every
one. Over each, SETTLE passes give the reading and a pass past LOOPS moves
no channel on any token.

  python3 hack/looped-meter/tests/test_write_weights.py
"""

import ast
import collections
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

import write_weights as W  # noqa: E402

COMMITTED = REPO / "crates" / "strims-ppspp" / "meter" / "looped.json"
TOKENIZER = REPO / "crates" / "strims-ppspp" / "src" / "looped_meter.rs"
RUST_TEST = REPO / "crates" / "strims-ppspp" / "tests" / "looped_weights.rs"
EXP_FLOPS = 37
# The net's chords of log2 put a reading within this of the algorithm's.
TOLERANCE = 0.1
# A random reading this close (octaves) to a bound where the reading jumps
# is drawn again: the chords and ramps may put the net on either side.
MARGIN = 0.15
# The passes that settle the reading.
SETTLE = 6

# The extremes a neighbour's report gives the tokenizer: a unit's bytes (a
# u32) and a span (i64 microseconds), either way.
U32_MAX = 2.0**32 - 1
SPAN_MAX = (2.0**63 - 1) / 1e6


def span_us(us):
    """A read span as the tokenizer gives it: i64 microseconds over 1e6."""
    return float(us) / 1e6


# Huge read spans a liar may report: about 9.9e11, 1.2e12 and 9e12 s, and
# the i64 extremes.
HUGE_SPANS = tuple(span_us(us) for us in (989016108321111109, 1226726605746716825, 9000000000000000000, 2**63 - 1, -(2**63)))

# A whole unit: 8 chunks with their frames and the signature.
UNIT = 33824


def mat(t):
    r, c = t["shape"]
    d = t["data"]
    return [d[i * c : (i + 1) * c] for i in range(r)]


def forward(net, numeric, categorical, passes):
    """The runner's model (strims-looped's crate docs) in plain floats: the
    readout after each pass, and every token's residual after the last two."""
    d = net["d"]
    e = net["embedding"]
    E, T = mat(e["numeric"]), [mat(t) for t in e["tables"]]
    h = []
    for nums, cats in zip(numeric, categorical):
        x = list(e["bias"]["data"])
        for f, v in enumerate(nums):
            if v:
                x = [a + v * b for a, b in zip(x, E[f])]
        for c, v in enumerate(cats):
            x = [a + b for a, b in zip(x, T[c][v])]
        h.append(x)
    n = len(h)
    layers = [
        dict(
            dk=l["d_k"],
            heads=[(mat(hd["q"]), mat(hd["k"]), mat(hd["v"]), hd.get("scale", 1 / math.sqrt(l["d_k"]))) for hd in l["heads"]],
            o=mat(l["o"]),
            w1=mat(l["w1"]),
            b1=l["b1"]["data"],
            w2=mat(l["w2"]),
            b2=l["b2"]["data"],
        )
        for l in net["layers"]
    ]

    def proj(W_):
        return [[sum(row[c] * W_[c][j] for c in range(d)) for j in range(len(W_[0]))] for row in h]

    wr, br = net["readout"]["w"]["data"], net["readout"]["b"]["data"][0]
    outs, states = [], []
    for _ in range(passes):
        for L in layers:
            dk = L["dk"]
            cat = [[0.0] * (dk * len(L["heads"])) for _ in range(n)]
            for hi, (Wq, Wk, Wv, scale) in enumerate(L["heads"]):
                Q, K, V = proj(Wq), proj(Wk), proj(Wv)
                for i in range(n):
                    s = [sum(a * b for a, b in zip(Q[i], K[j])) * scale for j in range(n)]
                    m = max(s)
                    w = [math.exp(x - m) if x - m > -745 else 0.0 for x in s]
                    tot = sum(w)
                    for a in range(dk):
                        cat[i][hi * dk + a] = sum(w[j] * V[j][a] for j in range(n)) / tot
            for t in range(n):
                h[t] = [h[t][c] + sum(cat[t][a] * L["o"][a][c] for a in range(len(cat[t]))) for c in range(d)]
            for t in range(n):
                u = [max(0.0, sum(L["w1"][i][c] * h[t][c] for c in range(d)) + L["b1"][i]) for i in range(len(L["w1"]))]
                h[t] = [h[t][c] + sum(L["w2"][c][i] * u[i] for i in range(len(u))) + L["b2"][c] for c in range(d)]
        outs.append(sum(a * b for a, b in zip(wr, h[0])) + br)
        states = (states + [[list(x) for x in h]])[-2:]
    return outs, states


def lg(v):
    return -math.log2(1 - v) if v < 0 else math.log2(1 + v)


def token(raw, kind, role=0, cut=0):
    nums = []
    for f in W.FIELDS:
        v = float(raw.get(f, 0.0))
        nums += [v, lg(v)]
    return nums, [kind, role, cut]


def tokens(q, links, bins, cut):
    toks = [token(q, 0, 0, int(cut))] + [token(l, 1) for l in links] + [token(b, 2) for b in bins]
    return [t[0] for t in toks], [t[1] for t in toks]


def field(t, name):
    return float(t.get(name, 0.0))


def clamp(x, lo, hi):
    return min(max(x, lo), hi)


def algorithm(q, links, bins, cut):
    """The docstring's algorithm in exact arithmetic: the reading, the
    branches it took, and its least distance (octaves) from a bound where
    the reading jumps."""
    margins = [math.inf]
    b0, b19 = bins[0], bins[19]
    t19 = sum(field(b19, f) for f in ("b_taken_push", "b_taken_answer", "b_taken_control"))
    dl = (field(q, "q_taken_2s") - t19 - field(b0, "b_unsent_sum") + field(b19, "b_unsent_sum")) / W.DL_SPAN
    ldl = math.log2(clamp(dl, 2**10, 2**25))
    busy = all(field(b, "b_unsent_links") >= 1 for b in bins[:10])

    based = [l for l in links if field(l, "l_base") > 0]
    quiet = [l for l in based if field(l, "l_taken_push_1s") == 0 and field(l, "l_echo_age") <= W.QUIET_AGE]
    sensors = quiet or [l for l in based if field(l, "l_echo_age") <= W.FRESH_AGE]
    low = any(field(l, "l_rtt") - field(l, "l_base") < W.THETA for l in sensors)

    copy = lg(field(q, "q_copy_rate"))
    rates = []
    unit_branches = set()
    for l in links:
        if field(l, "l_taken_push_1s") == 0:
            continue
        units = []
        for u in (0, 1):
            b, s = field(l, f"l_unit{u}_bytes"), field(l, f"l_unit{u}_read_span")
            if b >= W.FIRST + W.UNIT_MIN and s >= W.SPAN_MIN:
                units.append(math.log2(clamp(b - W.FIRST, 2**9, 2**16)) - math.log2(clamp(s, 2**-14, 2.0)))
                unit_branches.add("unit: valid")
                if s > 2.0:
                    unit_branches.add("unit: span held to 2 s")
                if units[-1] < copy:
                    unit_branches.add("unit: slower than a copy")
        if units:
            margins.append(abs(max(units) - copy))
            if max(units) >= copy:
                rates.append(max(units))
    u = None
    if rates:
        gm = sum(rates) / len(rates)
        ws = [2 ** (-W.WEIGHT * abs(x - gm)) for x in rates]
        u = sum(w * x for w, x in zip(ws, rates)) / sum(ws)

    if busy and not low and u is not None:
        margins.append(abs(u - ldl - math.log2(W.SATURATED)))
    drained = u is None or u <= ldl + math.log2(W.SATURATED)
    cong = busy and not low and drained

    ceff = min(field(q, "q_copies"), field(q, "q_links"), W.HOLD_KNOTS[-1])
    hold = math.log2(ceff + 0.5) + copy - math.log2(W.UTIL)
    carried = max(lg(field(q, "q_taken_2s")) - 1, lg(field(q, "q_taken_10s")) - math.log2(10))
    if cut:
        if u is not None:
            margins.append(abs(u - hold - math.log2(W.PLAUSIBLE)))
        if u is not None and u <= hold + math.log2(W.PLAUSIBLE):
            e, estimate = u, "cut: U"
        else:
            e = max(hold, carried + math.log2(W.GROWTH))
            estimate = "cut: no U" if u is None else "cut: implausible U"
    else:
        cap = carried + math.log2(W.EXPLORE)
        if u is None:
            e, estimate = cap, "explore: no U"
        else:
            e, estimate = min(u, cap), "explore: U" if u <= cap else "explore: capped U"
    reading = ldl if cong else max(ldl, e)
    branches = (
        "sensors: " + ("quiet" if quiet else "fresh" if sensors else "none"),
        "queue: " + ("yes" if cong else "not busy" if not busy else "a low sensor" if low else "fast units"),
        estimate,
        "reading: " + ("dl" if reading == ldl else "E"),
    ) + tuple(sorted(unit_branches))
    return reading, branches, min(margins)


BRANCHES = (
    "sensors: quiet",
    "sensors: fresh",
    "sensors: none",
    "queue: yes",
    "queue: not busy",
    "queue: a low sensor",
    "queue: fast units",
    "explore: U",
    "explore: capped U",
    "explore: no U",
    "cut: U",
    "cut: implausible U",
    "cut: no U",
    "reading: dl",
    "reading: E",
    "unit: valid",
    "unit: span held to 2 s",
    "unit: slower than a copy",
)


# ---- Fixed readings ----

HONEST = ((UNIT, 0.06), (UNIT, 0.07))
NO_UNITS = ((0, 0.0), (0, 0.0))


def link(push=100000, units=HONEST, age=0.2, base=0.03, excess=0.0):
    """A link's raw fields; base None for a link that never echoed (no path
    reading: its round trip, base and echo age 0)."""
    l = {"l_taken_push_1s": push}
    if base is not None:
        l.update(l_base=base, l_rtt=base + excess, l_echo_age=age)
    for i, (b, s) in enumerate(units):
        l[f"l_unit{i}_bytes"] = b
        l[f"l_unit{i}_read_span"] = s
    return l


def bin_fields(k, shared, phase=0.003):
    return dict(shared, b_start=-(k + 1) * 0.1 - phase)


def make_bins(busy=False, taken=50000, unsent=0):
    shared = {"b_unsent_links": 1 if busy else 0, "b_unsent_sum": unsent, "b_taken_push": taken}
    return [bin_fields(k, shared) for k in range(20)]


def make_query(bins, links, copies=2, rate=125000.0):
    t = sum(field(b, "b_taken_push") + field(b, "b_taken_answer") + field(b, "b_taken_control") for b in bins)
    return {"q_copies": copies, "q_copy_rate": rate, "q_links": links, "q_taken_2s": t, "q_taken_10s": 5 * t}


def fixed():
    """(name, query, links, bins, cut) at the algorithm's edges."""
    out = []

    def case(name, links, bins, cut, copies=2, rate=125000.0, present=None, taken_10s=None):
        q = make_query(bins, len(links) if present is None else present, copies, rate)
        if taken_10s is not None:
            q["q_taken_10s"] = taken_10s
        out.append((name, q, links, bins, cut))

    quiet_bins = make_bins(taken=1000)
    busy = make_bins(busy=True, taken=30000, unsent=20000)
    for cut in (False, True):
        case(f"no links, cut {cut}", [], quiet_bins, cut, copies=1)
    case("no links, busy", [], busy, True, copies=0)
    unreported = [link(units=NO_UNITS) for _ in range(20)]
    case("20 links unreported after a cut, 20 copies at 1 MB/s", unreported, quiet_bins, True, copies=20, rate=1e6)
    case("3 links unreported after a cut, 8 copies at 1 MB/s", unreported[:3], quiet_bins, True, copies=8, rate=1e6)
    case("3 links unreported before the cut", unreported[:3], quiet_bins, False, copies=8, rate=1e6)
    queue = [link(excess=0.04), link(excess=0.04), link(push=0, excess=0.04), link(push=0, excess=0.04)]
    case("a standing queue", queue, busy, True)
    case("a standing queue beside a quiet link that never echoed", queue + [link(push=0, units=NO_UNITS, base=None)], busy, True)
    case("a standing queue beside a pushed link that never echoed", queue + [link(base=None)], busy, True)
    case(
        "a standing queue, a quiet sensor's echo 1.3 s old with a low excess",
        queue + [link(push=0, age=1.3, excess=0.002)],
        busy,
        True,
    )
    case("a standing queue, a quiet link's stale echo with a low excess", queue + [link(push=0, age=1.7, excess=0.002)], busy, True)
    stale = [link(age=5.0, excess=0.002), link(age=5.0, excess=0.002)]
    case("busy, every echo stale (no sensor)", stale, busy, True)
    case("busy, every link never echoed (no sensor)", [link(base=None), link(base=None)], busy, True)
    fresh = [link(excess=0.04), link(excess=0.04)]
    case("busy, pushed sensors only, one low", fresh + [link(excess=0.002)], busy, True)
    case("busy, pushed sensors only, all high", fresh + [link(excess=0.05)], busy, True)
    carried = make_bins()
    for cut in (False, True):
        for bytes_ in (U32_MAX, 2e6):
            case(
                f"a liar's unit1 bytes {bytes_:.0f}, cut {cut}",
                [link(), link(), link(units=((UNIT, 0.06), (bytes_, 0.07)))],
                carried,
                cut,
            )
        case(f"a liar's unit0 bytes {U32_MAX:.0f}, cut {cut}", [link(), link(), link(units=((U32_MAX, 0.06), (UNIT, 0.07)))], carried, cut)
    low_quiet = [link(), link(), link(push=0, excess=0.001), link(push=0, excess=0.001)]
    for span in (SPAN_MAX, -SPAN_MAX, 1e11):
        case(
            f"a liar's unit0 read span {span:.3g} s beside quiet low sensors, busy",
            low_quiet + [link(excess=0.05, units=((UNIT, span), (UNIT, 0.07)))],
            busy,
            True,
        )
        case(
            f"a liar's unit1 read span {span:.3g} s beside quiet low sensors, busy",
            low_quiet + [link(excess=0.05, units=((UNIT, 0.06), (UNIT, span)))],
            busy,
            True,
        )
    case(
        "a link that rejoined (report cleared, path kept) as a low sensor",
        fresh + [link(units=NO_UNITS, excess=0.002)],
        busy,
        True,
    )
    case(
        "a quiet link that rejoined (report cleared, path kept), its echo high",
        queue + [link(push=0, units=NO_UNITS, excess=0.05)],
        busy,
        True,
    )
    case("first reading: no copies, no copy rate, nothing taken", [link(push=0, units=NO_UNITS, base=None)], make_bins(taken=0), False, copies=0, rate=0.0)
    case("80 copies on 200 links present after a cut, no units (the hold past 64 copies)", unreported[:3], quiet_bins, True, copies=80, rate=20000.0, present=200)
    # A liar's lone unit with a huge read span, its rate at the span held to
    # 2 s (13.85 octaves) above the copy rate (11.97), on a pushed link and
    # a quiet one, beside a standing queue and on its own.
    for span in HUGE_SPANS:
        for push in (100000, 0):
            liar = link(push=push, excess=0.04, units=((UNIT, span), (0, 0.0)))
            kind = "pushed" if push else "quiet"
            for cut in (False, True):
                case(f"a standing queue beside a {kind} liar's lone unit, read span {span:.6g} s, cut {cut}", queue + [liar], busy, cut, rate=4000.0)
                case(f"a {kind} liar's lone unit alone, read span {span:.6g} s, cut {cut}", [liar], quiet_bins, cut, rate=4000.0, taken_10s=2.0**24)
    return out


def rust_fixed():
    """looped_weights.rs's FIXED readings, as (name, query, links, bins, cut,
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


# ---- Random readings ----


def away(rng, draw, *bands):
    """draw() again while it lands inside one of the (lo, hi) bands."""
    while True:
        x = draw()
        if not any(lo <= x <= hi for lo, hi in bands):
            return x


def random_unit(rng):
    kind = rng.choices(["honest", "none", "short", "unmeasured", "liar"], [6, 2, 1, 1, 1])[0]
    bytes_band = (W.FIRST + W.UNIT_MIN - 520, W.FIRST + W.UNIT_MIN + 8)
    span_band = (4.5e-5, 1.05e-4)
    if kind == "none":
        return 0, 0.0
    if kind == "short":
        return rng.randint(1, int(bytes_band[0])), 10 ** rng.uniform(-3.5, 0)
    if kind == "unmeasured":
        return rng.randint(int(bytes_band[1]), UNIT), rng.uniform(0, span_band[0])
    honest = (rng.randint(int(bytes_band[1]), UNIT), away(rng, lambda: 10 ** rng.uniform(-3.95, 0.25), span_band))
    if kind == "honest":
        return honest
    return rng.choice([(U32_MAX, honest[1]), (honest[0], SPAN_MAX), (honest[0], -SPAN_MAX), (U32_MAX, -SPAN_MAX), (honest[0], 1e-9)])


def random_link(rng):
    l = {"l_taken_push_1s": rng.choice([0, 0, rng.randint(1, 400000)])}
    path = rng.choices(["fresh", "never", "stale"], [6, 1, 1])[0]
    if path != "never":
        base = rng.uniform(0.005, 0.2)
        if path == "fresh":
            age = away(
                rng,
                lambda: rng.uniform(0, 1.6),
                (W.FRESH_AGE - 0.005, W.FRESH_AGE + 0.06),
                (W.QUIET_AGE - 0.005, W.QUIET_AGE + 0.06),
            )
        else:
            age = rng.uniform(1.6, 30)
        excess = away(rng, lambda: rng.choice([rng.uniform(0, 0.012), rng.uniform(0, 0.3)]), (W.THETA - 0.0015, W.THETA + 0.0005))
        l.update(l_base=base, l_rtt=base + excess, l_echo_age=age)
    for u in (0, 1):
        b, s = random_unit(rng)
        l[f"l_unit{u}_bytes"] = b
        l[f"l_unit{u}_read_span"] = s
    return l


def random_reading(rng):
    """A reading's raw fields: (query, links, bins, cut)."""
    n = rng.choice([0, 1, 2, 3, 4, rng.randint(1, 24), rng.randint(1, 24), 24])
    present = n if n < 24 else rng.randint(24, 40)
    busy = rng.random() < 0.6
    phase = rng.uniform(0, 0.0099)
    bins = []
    for k in range(20):
        shared = {
            "b_unsent_links": rng.choice([1, 3]) if busy else rng.choice([0, 1, 3]),
            "b_unsent_sum": rng.choice([0, rng.randint(1, 2000000)]),
            "b_taken_push": rng.randint(0, 200000),
            "b_taken_answer": rng.randint(0, 20000),
            "b_taken_control": rng.randint(0, 2000),
        }
        bins.append(bin_fields(k, shared, phase))
    taken = sum(field(b, "b_taken_push") + field(b, "b_taken_answer") + field(b, "b_taken_control") for b in bins)
    q = {
        "q_copies": rng.randint(0, 12),
        "q_copy_rate": rng.choice([0.0, 10 ** rng.uniform(4, 6)]),
        "q_links": present,
        "q_taken_2s": taken,
        "q_taken_10s": taken * rng.uniform(2, 8),
    }
    return q, [random_link(rng) for _ in range(n)], bins, rng.random() < 0.5


class WriteWeights(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.net = W.net()

    def test_reproduces_the_committed_weights(self):
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "looped.json")
            subprocess.run([sys.executable, str(TOOLS / "write_weights.py"), out], check=True)
            self.assertEqual(Path(out).read_bytes(), COMMITTED.read_bytes())

    def test_fields_are_the_tokenizers(self):
        src = TOKENIZER.read_text()
        block = src[src.index("fields! {") : src.index("}", src.index("fields! {"))]
        names = re.findall(r':\s*"([a-z0-9_]+)"\s*"', block)
        self.assertEqual(tuple(names), tuple(W.FIELDS))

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
            block += nh * (n * 6 * d * dk + n * n * (4 * dk + 4 + EXP_FLOPS) + n * dk)
            if nh:
                block += n * (2 * nh * dk * d + d)
            block += n * (dh * (2 * d + 2) + d * (2 * dh + 2))
        flops += net["loops"]["c"] * block + 2 * d + 1
        print(f"\nweights {weights}, flops at {n} tokens {flops}")
        self.assertLessEqual(flops, 20_000_000)

    def check(self, name, q, links, bins, cut, want):
        """The net's reading of a reading against `want`, settled in SETTLE
        passes, and a fixed point past LOOPS."""
        loops = self.net["loops"]["c"]
        self.assertLess(SETTLE, loops)
        nums, cats = tokens(q, links, bins, cut)
        outs, (last, past) = forward(self.net, nums, cats, loops + 1)
        got = outs[loops - 1]
        self.assertLess(abs(got - want), TOLERANCE, f"{name}: {got} against {want}")
        self.assertLess(abs(outs[SETTLE - 1] - got), 1e-9, f"{name}: {SETTLE} passes read {outs[SETTLE - 1]}, {loops} {got}")
        for t, (a, b) in enumerate(zip(last, past)):
            for c, (x, y) in enumerate(zip(a, b)):
                self.assertLessEqual(abs(x - y), 1e-9 * (1 + abs(x)), f"{name}: token {t} channel {c} moved {x} -> {y}")
        return got

    def test_fixed_readings(self):
        for name, q, links, bins, cut in fixed():
            want, branches, _ = algorithm(q, links, bins, cut)
            got = self.check(name, q, links, bins, cut, want)
            print(f"\n  {name}: net {got:.3f}, algorithm {want:.3f} ({'; '.join(branches)})", end="")

    def test_rust_readings_are_the_algorithms(self):
        rs = rust_fixed()
        self.assertTrue(rs)
        for name, q, links, bins, cut, want in rs:
            alg, _, _ = algorithm(q, links, bins, cut)
            self.assertLess(abs(alg - want), 1e-6, f"looped_weights.rs {name}: want {want}, the algorithm {alg:.9f}")
            self.check(name, q, links, bins, cut, want)

    def test_random_readings_take_every_branch(self):
        rng = random.Random(1)
        seen = collections.Counter()
        redrawn = 0
        for i in range(120):
            while True:
                q, links, bins, cut = random_reading(rng)
                want, branches, margin = algorithm(q, links, bins, cut)
                if margin >= MARGIN:
                    break
                redrawn += 1
            seen.update(branches)
            self.check(f"random reading {i}", q, links, bins, cut, want)
        print(f"\n  120 random readings ({redrawn} redrawn near a bound):")
        for b in BRANCHES:
            print(f"    {b}: {seen[b]}")
        self.assertEqual(set(seen) - set(BRANCHES), set())
        for b in BRANCHES:
            self.assertGreater(seen[b], 0, b)


if __name__ == "__main__":
    unittest.main()
