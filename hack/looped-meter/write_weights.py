#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Writes the looped upload meter's weights (crates/strims-ppspp/meter/
looped.json): a strims-looped/1 net over the strims-looped-meter/2 tokens
whose every tensor is set here by formula. Nothing is trained or fitted.

    hack/looped-meter/write_weights.py [out.json]

writes to the given path, or to crates/strims-ppspp/meter/looped.json. As a
library, net() returns the weights as a dict, FIELDS the schema's raw fields.

# The algorithm

The reading is log2 of the uplink in the runner's bytes per second (out[0];
the meter reads 2^out[0]). Three sources of evidence:

1. **A standing queue on the uplink** (`cong`). Three tests, all needed:
   the transports had unsent bytes at the end of each of the last ten
   100 ms bins (the node's writes were backlogged for the whole second);
   every sensor's latest round trip stood at least THETA above its base;
   and the burst rate (2.) was at most SATURATED times `dl`, or no link had
   a unit to measure. A sensor is a link with a base (a link has none
   before its first echo) and a fresh echo. The sensors are the quiet links
   (no push taken in the last second) with an echo at most QUIET_AGE old:
   their probes ride behind no burst of their own, so their excess is the
   shared access queue's. Without a quiet one, the sensors are the links
   with an echo at most FRESH_AGE old. Without a sensor the other two tests
   decide. A link probes only when its owners wrote data since its last
   probe (strims-base's path, strims-vnic's host): every 200 ms
   (PROBE_INTERVAL) once they wrote BUSY_BYTES since, else at their first
   frame a second (QUIET_PROBE_INTERVAL) or more after it; a link that
   writes nothing is probed only as its keepalive, every
   DEFAULT_KEEPALIVE_INTERVAL (10 s). So a link that writes BUSY_BYTES of
   answers each 200 ms counts as quiet and is probed every 200 ms behind
   its answers, one that writes less about once a second, and one that
   writes nothing holds an echo too old to count. The rule fails safe: a
   link whose echo is stale leaves the sensors rather than vote with an old
   round trip, and answers ahead of a probe only add to its round trip, so
   they lean a sensor toward a queue, which reads `dl`, what the uplink
   delivered, and only where the busy and drain tests agree. A link whose
   first echo came through a standing queue has that queued round trip as
   its base, so it reads as a low sensor while the queue stands. A
   standing queue drains every unit at the rate the uplink delivers, so
   units read much faster than that say the uplink had room (a latency step
   or a loss-limited transport, not a queue). Under a standing queue the
   uplink is what it delivered: `dl`, the bytes the links took over bins
   0-18 (1.9 s) less the rise of the transports' unsent bytes over them. A
   queue that stands longer than a bucket's burst drains at the sustained
   rate, which is the truth's definition.
2. **The burst rate** (`U`). A reported unit's rate is its bytes after its
   first frame over the neighbour's span from its first read to its last
   (one clock, so its offset cancels); a unit counts once UNIT_MIN bytes
   follow its first frame and its span is SPAN_MIN or more. A unit pushed
   into an idle uplink drains at the uplink's rate, or at a shaper bucket's
   peak when the burst fits the bucket. Each pushed link gives the faster
   of its two latest units (a stall, such as a loss's recovery, only
   lengthens a span); a link whose rate is under the stream's own copy
   rate was held past the uplink (a narrow downlink) and drops out. The
   links are pooled by a reweighted geometric mean: the plain mean of their
   log rates, then a mean weighted 2^(-WEIGHT·octaves) from it, so one
   liar or one slow neighbour weighs little.
3. **The budget's memory** (`hold`). The copies the policy keeps
   (Ctx::copies, at most the links present) are what the readings paid
   for; (copies + 1/2)·copy rate/UTIL reads back as exactly those copies,
   and past 64 copies the hold stays at 64's. The budget rises at once and
   falls only on a cut, so the hold is the highest reading since the last
   cut, as the budget kept it.

Rates are read within the ranges the net's logs cover: dl within 2^10 to
2^25 B/s, a unit's bytes past its first frame within 2^9 to 2^16 (an
honest unit's fall inside) and its span within 2^-14 to 2 s.

What a neighbour reports reaches the net only as its own link token's two
latest units: their bytes (a u32) and read spans (i64 microseconds over
1e6, so under 2^44 s either way); the net reads no other reported field.
Layer 1 holds each read span to [SPAN_LO, SPAN_HI] = [-1, 4] s in place
before any test or chord reads it, and exactly: the runner sums a unit's
pre-activation from 0 in channel order, where the gate's terms cancel to 0
first, and adds the bias last, so ReLU(span - 4) and ReLU(-1 - span) are
span - 4 and -1 - span exactly (for |span| < 2^53, 1 and 4 are multiples
of span's ulp and each difference is within a factor two of span or exact
by Sterbenz's lemma); at most one is non-zero, no other unit writes the
channel, and span - (span - 4) = 4 and span + (-1 - span) = -1 exactly,
while a span within [-1, 4] is left as it is. The tests and chords read
the same on the held span as on the raw one, and the bytes' pre-
activations are exact up to 2^32. So whatever a neighbour reports, its
link's unit tests v0 and v1 lie in [0, 2] and its unit rates lu0 and lu1
in [8, 30] octaves (log2 of 2^9-2^16 bytes over 2^-14-2 s; CHORD cancels
at both ends), its link's rate lu in [-92, 30] and its tier (push + vmax)
at most 3. It reaches other tokens only through the pooling heads, where
U is a weighted mean of the top tier's rates, so within [8, 30] octaves,
and a link d octaves from their plain mean weighs 2^(-WEIGHT·d). Its echo
timing reaches only its own link's path tests (qs, ps, based and low, in
[0, 1] over a Duration's range).

Under a standing queue the reading is `dl`. Otherwise it is the larger of
`dl` and an estimate E. Before the budget's first cut (Ctx::cut false) no
queue has been read, and E is the burst rate within EXPLORE times what the
node carried (`carried`: the larger of its last 2 s's and 10 s's bytes taken
per second), so the budget grows until the burst rate or a queue stops it.
After a cut, E is the burst rate where it is within PLAUSIBLE times the hold
(a rise of the uplink), and otherwise taken for a shaper's peak: E is then
the larger of the hold and GROWTH times what the node carried, a slow probe
past the hold. Without a link that has a unit to measure, E is EXPLORE
times what the node carried before the first cut, and the larger of the hold
and GROWTH times it after.

# The net

d = 32 channels, 4 layers, the block looped LOOPS times. Each pass
evaluates every assignment from the channels it reads, so a pass that finds
its inputs as the last one left them changes nothing. The loop evaluates a
dependency graph deeper than the block: from the first pass whose layer 1
reads the units right, the reading settles in five passes (the fifth pass's
z, e and r read what the fourth left in y, q, x1 and p). Layer 1 holds the
read spans in place, so a span outside [SPAN_LO, SPAN_HI] is read held from
the second pass on (the first pass's tests and chords read it raw), and the
reading settles in six passes; LOOPS = 7 is a pass of margin (the tests
check that six passes give the reading and that a pass past LOOPS moves no
channel on any token). Each MLP-assigned channel is written as its new
value less its old one (its reset), gated to the token kind it belongs to,
so a channel holds one quantity per kind (a held span's, clamp(span) -
span, is ReLU(SPAN_LO - span) - ReLU(span - SPAN_HI)). A head writes its
channel at every token, and the MLP of the layer before it clears that
channel (r's reset clears the copy rate the fetch head leaves on the
query). log2 of a raw value is the chord through log2 at the powers of
two, raised by CHORD (within ±0.043 octaves); log2(copies + 1/2) is the
chord through it at HOLD_KNOTS copies, exact there, within 0.03 octaves
between, and constant past the last. A test against a bound is a ramp
beside it as wide as its code says: 0 on one side, 1 on the other, linear
across. A head ranks tokens by key, its tiers TIER apart in score, so a
token a ramp leaves between tiers (the sensor head's qs, ps and based)
weighs e^(-TIER·gap) against the tokens above it: it counts in full where
nothing is above it, and under e^-10 where anything is a hundredth or more
above. The sensors' low and lowt lower cong linearly. A selection gates by
BIG times an indicator, so it takes one side except within a band BIG times
narrower than the indicator's ramp: r reads dl once cong passes
(e - ldl)/BIG, and e reads z until q comes within |U' - z|/BIG of 1.

A unit gated to a token kind adds GATE·(its kind's indicator − 1) to its
pre-activation: −GATE·one + GATE·isq on the query, −GATE·one + GATE·isl on
a link, −GATE·(isq + isl) on a bin, −GATE·isq on a link or a bin. The
runner sums a unit's inputs in channel order and these are channels 0-2,
so on its own kind the gate's terms cancel exactly before any other term
is added, and on another kind they hold the unit off whatever the token's
fields hold. A head's key puts tokens of other kinds SEP below its tiers.

Channels (kind: Q query, L link, B bin, * every token; "in" is the
embedding's, "attn" a head's, "mlp" an MLP assignment's):

    ch  L / B / Q          by                meaning (L | B | Q)
     0  one                in                1
     1  isq                in                1 on the query
     2  isl                in                1 on a link
     3  in0                in                l_rtt - l_base | b_start | q_copies
     4  in1                in / mlp L1       l_unit1_read_span, held to [-1, 4] | b_unsent_links | q_links
     5  in2                in                l_echo_age | b_unsent_sum | q_copy_rate_lg
     6  in3                in                l_taken_push_1s_lg | b_taken (all classes) | q_taken_2s_lg
     7  in4                in                l_unit0_bytes | - | q_taken_10s_lg
     8  in5                in / mlp L1       l_unit0_read_span, held to [-1, 4] | - | q_taken_2s
     9  in6                in                l_unit1_bytes | - | Ctx::cut
    10  dlt                attn L1           bin 19's unsent less bin 0's, less bin 19's taken
    11  idlet              attn L1           share of bins 0-9 that ended without unsent bytes
    12  lowt               attn L1           share of the sensors whose excess is under THETA
    13  gmt                attn L2           mean link rate over the top validity tier
    14  tiert              attn L2           that tier (push + vmax): 3 where a link is valid
    15  gml                attn L3           the query's gm at every token
    16  uraw               attn L4           U, the reweighted mean link rate
    17  ps / - / ldl       mlp L1            pushed, an echo at most 1 s old | log2 dl
    18  qs / - / cong      mlp L1            quiet, an echo at most 1.5 s old | standing queue
    19  based / - / ceff   mlp L1            a base | min(copies, links)
    20  low / - / lc       mlp L1            excess under THETA | log2 carried
    21  push / - / z       mlp L1            a push taken in 1 s | the cut's choice of y or x1
    22  v0 / - / hold      mlp L1 / L2       unit0's tests passed (bytes, span: 0-2) | log2 hold
    23  lbase / - / gm     in / mlp L2       l_base | gmt, kept
    24  lu / - / nv        mlp L2            the link's rate, its faster valid unit | no valid link
    25  dev / - / x1       mlp L3            |lu - gml| | min(U', lc + log2 EXPLORE)
    26  v1 / in1s / ok     mlp L1 / L1 / L4  unit1's tests passed | bin in the last 1 s | U' within SATURATED of dl
    27  - / idle / p       mlp L1 / L3       - | bin end without unsent | U' within PLAUSIBLE of hold
    28  lu0 / - / y        mlp L1 / L4       log2 unit0 rate | max(hold, lc + log2 GROWTH)
    29  lu1 / - / q        mlp L1 / L4       log2 unit1 rate | cut and p
    30  vmax / - / e       mlp L2            best unit validity, less 2 if slower than a copy | E
    31  ratel / ratel / r  attn L3 / mlp L3  the copy rate's log2, fetched (L2 clears it) | the reading (read out)

U' = uraw + NOVALID·nv: the burst rate, or past every bound when no link
has a valid unit. Every link reads lu = max(lu0 + 50·v0, lu1 + 50·v1) - 100
≥ min(lu0, lu1) - 100 ≥ 8 - 100 = -92, and uraw is a weighted mean of the
links' lu (the bins' 0 without links), so where nv is 1, U' ≥ -92 + NOVALID
= 108; the bounds it meets (the hold, lc + log2 EXPLORE, ldl) stay under 72
for a copy rate and byte counts under 2^64.
"""

import json
import math
import os
import sys

FORMAT = "strims-looped/1"
SCHEMA = "strims-looped-meter/2"

# The schema's raw numeric fields in order (looped_meter.rs's `fields!`);
# each is followed by its lg, so raw field i is numeric 2i and its lg 2i+1.
FIELDS = (
    "q_copies q_copy_rate q_elapsed q_links q_taken_push_200ms q_taken_answer_200ms "
    "q_taken_control_200ms q_taken_200ms q_taken_push_1s q_taken_answer_1s "
    "q_taken_control_1s q_taken_1s q_taken_push_2s q_taken_answer_2s q_taken_control_2s "
    "q_taken_2s q_taken_push_10s q_taken_answer_10s q_taken_control_10s q_taken_10s "
    "q_wrote_200ms q_wrote_1s q_wrote_2s q_wrote_10s q_unsent l_rtt l_base l_recent_min "
    "l_rate l_queued l_echo_age l_unsent l_unsent_max_1s l_taken_push_200ms "
    "l_taken_answer_200ms l_taken_control_200ms l_taken_push_1s l_taken_answer_1s "
    "l_taken_control_1s l_report_bytes l_report_span l_unit0_frames l_unit0_bytes "
    "l_unit0_read_span l_unit0_taken_span l_unit1_frames l_unit1_bytes l_unit1_read_span "
    "l_unit1_taken_span b_start b_queued b_taken_push b_taken_answer b_taken_control "
    "b_wrote b_dropped b_probes b_echoes b_unsent_sum b_unsent_max b_unsent_links"
).split()
# The categorical fields' sizes: kind (query, link, bin), role, cut.
TABLES = (3, 2, 2)

# The budget's utilisation (meters::Budget's ALLOC_UTILIZATION): a reading
# R pays for floor(UTIL·R / copy rate) copies.
UTIL = 0.7
# A unit's first frame, which the neighbour has read by its first read: a
# chunk (4096) with its frame overhead (120) and the unit's signature (96).
FIRST = 4312.0
# A unit counts once this many bytes follow its first frame.
UNIT_MIN = 1024.0
# A span shorter than this is under the read clock's resolution.
SPAN_MIN = 1e-4
# Layer 1 holds a link's read spans to [SPAN_LO, SPAN_HI] s in place before
# any test or chord reads them: the tests and chords give the same there
# as on the raw span, and the clamp is exact (see the docstring).
SPAN_LO = -1.0
SPAN_HI = 4.0
# A standing queue: every sensor's latest round trip this far above its base.
THETA = 0.010
# A sensor's echo is at most this old on a quiet link (one that writes is
# probed every 0.2 s or about every 1 s, one that writes nothing every 10 s) ...
QUIET_AGE = 1.5
# ... and on any link, when no quiet link has one.
FRESH_AGE = 1.0
# A base under this is none (0 before a link's first echo); no path's round
# trip is this short.
BASE_MIN = 1e-5
# Before the first cut, the burst rate is read within this many times what
# the node carried ...
EXPLORE = 4.0
# ... after it, within this many times the hold: twice for a step of the
# uplink up to twice its rate, and a quarter more for the hold's rounding
# down to whole copies ...
PLAUSIBLE = 2.5
# ... and past the hold by at most this many times what the node carried.
GROWTH = 1.5
# The reweighting of the unit rates: weight 2^(-WEIGHT·octaves from the mean).
WEIGHT = 2.0
# A standing queue drains every unit at what the uplink delivers: a unit
# rate past this many times dl says the uplink had room.
SATURATED = 2.0
# U' past every bound: no link has a valid unit (see the docstring).
NOVALID = 200.0
# dl's window: bins 0-18.
DL_SPAN = 1.9
# The copies log2(copies + 1/2) is exact at.
HOLD_KNOTS = (0, 1, 2, 3, 4, 5, 6, 8, 10, 12, 16, 20, 24, 32, 48, 64)

D = 32
LOOPS = 7
# Attention scores: q = TIER at every token, so keys 1 apart (a head's
# tiers) are TIER apart in score and 0.1 apart (the bins' starts) a tenth
# of that, far past where e^-x matters ...
TIER = 1000.0
# ... and a key puts tokens of another kind this far below its tiers: a
# key's other terms on any token stay under 1e10 (l_rtt - l_base is a
# Duration's seconds, under 9.3e9).
SEP = 1e15
# A gated unit's own coefficients are at most MAX_COEF; on another kind its
# other terms sum to at most 32·MAX_COEF·2^64 (a field is at most a u64
# count; spans and times are smaller), under 6e25, which GATE holds off.
MAX_COEF = 1e5
GATE = 1e30
# A selection gate in the combination (log2 values stay within ±300).
BIG = 1e4

CH = {}


def chan(*names):
    for n in names:
        CH[n] = len(CH)


chan("one", "isq", "isl", "in0", "in1", "in2", "in3", "in4", "in5", "in6")
chan("dlt", "idlet", "lowt", "gmt", "tiert", "gml", "uraw")
# Kind-packed channels: (link, bin, query) quantities sharing one.
PACKED = [
    ("ps", None, "ldl"),
    ("qs", None, "cong"),
    ("based", None, "ceff"),
    ("low", None, "lc"),
    ("push", None, "z"),
    ("v0", None, "hold"),
    ("lbase", None, "gm"),
    ("lu", None, "nv"),
    ("dev", None, "x1"),
    ("v1", "in1s", "ok"),
    (None, "idle", "p"),
    ("lu0", None, "y"),
    ("lu1", None, "q"),
    ("vmax", None, "e"),
    ("ratel", None, "r"),
]
for names in PACKED:
    i = len(set(CH.values()))
    for name in names:
        if name:
            CH[name] = i
assert max(CH.values()) == D - 1, max(CH.values())

# Each kind's packed input channel per field: (field, channel, coefficient).
INPUTS = [
    ("q_copies", "in0", 1.0),
    ("l_rtt", "in0", 1.0),
    ("l_base", "in0", -1.0),
    ("b_start", "in0", 1.0),
    ("q_links", "in1", 1.0),
    ("l_unit1_read_span", "in1", 1.0),
    ("b_unsent_links", "in1", 1.0),
    ("q_copy_rate_lg", "in2", 1.0),
    ("l_echo_age", "in2", 1.0),
    ("b_unsent_sum", "in2", 1.0),
    ("q_taken_2s_lg", "in3", 1.0),
    ("l_taken_push_1s_lg", "in3", 1.0),
    ("b_taken_push", "in3", 1.0),
    ("b_taken_answer", "in3", 1.0),
    ("b_taken_control", "in3", 1.0),
    ("q_taken_10s_lg", "in4", 1.0),
    ("l_unit0_bytes", "in4", 1.0),
    ("q_taken_2s", "in5", 1.0),
    ("l_unit0_read_span", "in5", 1.0),
    ("l_unit1_bytes", "in6", 1.0),
    ("l_base", "lbase", 1.0),
]

# The channels a kind gate's terms sit in, which a gated unit doesn't read.
GATE_CHANNELS = ("one", "isq", "isl")


def kind_gate(kind):
    """The gate's weights for a unit of token kind Q (query), L (link), B
    (bin), LB (link or bin) or * (every token): see the docstring."""
    if kind == "Q":
        return {"one": -GATE, "isq": GATE}
    if kind == "L":
        return {"one": -GATE, "isl": GATE}
    if kind == "B":
        return {"isq": -GATE, "isl": -GATE}
    if kind == "LB":
        return {"isq": -GATE}
    if kind == "*":
        return {}
    raise ValueError(kind)


def add(a, b, k=1.0):
    out = dict(a)
    for c, v in b.items():
        out[c] = out.get(c, 0.0) + k * v
    return out


class Unit:
    def __init__(self, w, b, out):
        self.w, self.b, self.out = w, b, out


class Head:
    def __init__(self, q, k, v, o, name):
        # q, k, v: lists (one per d_k dimension) of {channel: coefficient};
        # o: list (one per dimension) of {channel: coefficient}.
        self.q, self.k, self.v, self.o, self.name = q, k, v, o, name


class Layer:
    def __init__(self):
        self.heads = []
        self.units = []

    def unit(self, kind, w, b, out):
        if kind != "*":
            assert not set(w) & set(GATE_CHANNELS), w
            assert all(abs(v) <= MAX_COEF for v in w.values()), w
        self.units.append(Unit(add(w, kind_gate(kind)), b, out))

    def relu_of(self, kind, w, b, ch, k):
        """Adds k·ReLU(w·h + b) to channel ch, gated to kind."""
        self.unit(kind, w, b, {ch: k})

    def reset(self, kind, ch, signed=True):
        """Subtracts ch's old value on tokens of kind (an assignment's reset)."""
        self.unit(kind, {ch: 1.0}, 0.0, {ch: -1.0})
        if signed:
            self.unit(kind, {ch: -1.0}, 0.0, {ch: 1.0})

    def clear(self, ch, signed=True):
        """Clears an attention channel on every token."""
        self.reset("*", ch, signed)

    def linear(self, kind, w, b, ch, k=1.0):
        """Adds k·(w·h + b) to ch on tokens of kind, as ReLU(x) - ReLU(-x)."""
        self.unit(kind, w, b, {ch: k})
        self.unit(kind, {c: -v for c, v in w.items()}, -b, {ch: -k})

    def clamp01(self, kind, w, b, ch, k=1.0):
        """Adds k·clamp(w·h + b, 0, 1) to ch on tokens of kind."""
        self.unit(kind, w, b, {ch: k})
        self.unit(kind, w, b - 1.0, {ch: -k})

    def const(self, kind, v, ch):
        """Adds v to ch on tokens of kind."""
        if kind == "Q":
            self.unit("*", {"isq": 1.0}, 0.0, {ch: v})
        elif kind == "L":
            self.unit("*", {"isl": 1.0}, 0.0, {ch: v})
        else:
            raise ValueError(kind)

    def pl_log2(self, kind, x, scale, lo, hi, ch, offset=0.0, sign=1.0):
        """Adds sign·log2(scale·x + offset) to ch on tokens of kind, as the
        chord through log2 at the powers of two 2^lo .. 2^hi raised by
        CHORD; constant below 2^lo and above 2^hi. x is {channel: coefficient}."""
        self.const(kind, sign * (lo + CHORD), ch)
        for k in range(lo, hi + 1):
            slope = 2.0 ** -k if k == lo else -(2.0 ** -k)
            if k == hi:
                slope -= 2.0 ** -k
            self.unit(kind, {c: v * scale for c, v in x.items()}, offset - 2.0 ** k, {ch: sign * slope})


# The chord of log2 between two powers of two lies up to 0.0861 octaves
# below it; raised by half that, its error is within ±0.043.
CHORD = 0.5 * (math.log2(1 / math.log(2)) - (1 / math.log(2) - 1))


def head_select_bin(newest):
    """The key of a head that reads one bin: the newest (bin 0, the highest
    b_start) or the oldest (bin 19), every other token SEP below."""
    sign = 1.0 if newest else -1.0
    return {"in0": sign, "isq": -SEP, "isl": -SEP}


def build():
    L = [Layer() for _ in range(4)]
    L1, L2, L3, L4 = L

    # ---- Layer 1 heads ----
    # Bin 0's unsent bytes (subtracted) and bin 19's unsent less its taken.
    L1.heads.append(Head(
        q=[{"one": TIER}],
        k=[head_select_bin(True)],
        v=[{"in2": 1.0}],
        o=[{"dlt": -1.0}],
        name="bin0",
    ))
    L1.heads.append(Head(
        q=[{"one": TIER}, {}],
        k=[head_select_bin(False), {}],
        v=[{"in2": 1.0}, {"in3": 1.0}],
        o=[{"dlt": 1.0}, {"dlt": -1.0}],
        name="bin19",
    ))
    # The share of bins in the last second whose links had no unsent bytes:
    # bins in it TIER above the rest, other tokens SEP below.
    L1.heads.append(Head(
        q=[{"one": TIER}],
        k=[{"in1s": 1.0, "isq": -SEP, "isl": -SEP}],
        v=[{"idle": 1.0}],
        o=[{"idlet": 1.0}],
        name="idle",
    ))
    # The share of the sensors with a low excess. Keys: a quiet link with an
    # echo at most QUIET_AGE old and a base 5, a pushed link with one at
    # most FRESH_AGE old and a base -5, the bins -10 (without a sensor the
    # head reads their low, 0), every other link -15 or below, the query
    # SEP below.
    L1.heads.append(Head(
        q=[{"one": TIER}],
        k=[{"qs": 20.0, "ps": 10.0, "based": 20.0, "isq": -SEP, "isl": -25.0, "one": -10.0}],
        v=[{"low": 1.0}],
        o=[{"lowt": 1.0}],
        name="sensor",
    ))

    # ---- Layer 1 MLP ----
    # Clear layer 2's head channels.
    L1.clear("gmt")
    L1.clear("tiert")
    # Link features. in3, a push's bytes' lg, is 0 on a quiet link and at
    # least 1 on a pushed one, and an echo's age ramp is at most 31 (ages
    # are at least 0), so -32·in3 holds a pushed link's ramp at 0.
    # qs: quiet with an echo at most QUIET_AGE old.
    L1.clamp01("L", {"in2": -1.0 / 0.05, "in3": -32.0}, (QUIET_AGE + 0.05) / 0.05, "qs")
    L1.reset("L", "qs", signed=False)
    # ps: an echo at most FRESH_AGE old, less the same on a quiet link.
    L1.clamp01("L", {"in2": -1.0 / 0.05}, (FRESH_AGE + 0.05) / 0.05, "ps")
    L1.clamp01("L", {"in2": -1.0 / 0.05, "in3": -32.0}, (FRESH_AGE + 0.05) / 0.05, "ps", k=-1.0)
    L1.reset("L", "ps", signed=False)
    L1.clamp01("L", {"lbase": 1.0 / BASE_MIN}, 0.0, "based")
    L1.reset("L", "based", signed=False)
    L1.clamp01("L", {"in0": -1.0 / 0.001}, (THETA - 0.001) / 0.001 + 1.0, "low")
    L1.reset("L", "low", signed=False)
    L1.clamp01("L", {"in3": 1.0}, 0.0, "push")
    L1.reset("L", "push", signed=False)
    # The read spans, held to [SPAN_LO, SPAN_HI] in place: span +=
    # ReLU(SPAN_LO - span) - ReLU(span - SPAN_HI).
    for span in ("in5", "in1"):
        L1.relu_of("L", {span: -1.0}, SPAN_LO, span, 1.0)
        L1.relu_of("L", {span: 1.0}, -SPAN_HI, span, -1.0)
    # The two latest units: their tests (bytes past the first frame, a span
    # of SPAN_MIN or more) summed, and their rates from bytes past the first
    # frame from 2^9 to 2^16 and spans from 2^-14 (61 us) to 2^1 s.
    for bytes_, span, v, lu in (("in4", "in5", "v0", "lu0"), ("in6", "in1", "v1", "lu1")):
        L1.clamp01("L", {bytes_: 1.0 / 512.0}, -(FIRST + UNIT_MIN - 512.0) / 512.0, v)
        L1.clamp01("L", {span: 1.0 / (SPAN_MIN / 2)}, -1.0, v)
        L1.reset("L", v, signed=False)
        L1.pl_log2("L", {bytes_: 1.0}, 1.0, 9, 16, lu, offset=-FIRST)
        L1.pl_log2("L", {span: 1.0}, 1.0, -14, 1, lu, sign=-1.0)
        L1.reset("L", lu, signed=True)
    # Bin features.
    L1.clamp01("B", {"in0": 1.0 / 0.01}, 1.05 / 0.01, "in1s")
    L1.reset("B", "in1s", signed=False)
    L1.relu_of("B", {"in1": -1.0}, 1.0, "idle", 1.0)
    L1.reset("B", "idle", signed=False)
    # Query: log2 dl, dl = (q_taken_2s + dlt)/DL_SPAN, for 2^10 .. 2^25 B/s.
    L1.pl_log2("Q", {"in5": 1.0, "dlt": 1.0}, 1.0 / DL_SPAN, 10, 25, "ldl")
    L1.reset("Q", "ldl", signed=True)
    # cong: no bin in the last second ended without unsent bytes (idlet,
    # tenths), no sensor's excess was under THETA (lowt, at least 1/24 when
    # any), and the units drained no faster than a standing queue (ok).
    L1.relu_of("Q", {"ok": 1.0, "idlet": -10.0, "lowt": -24.0}, 0.0, "cong", 1.0)
    L1.reset("Q", "cong", signed=False)
    # ceff = copies - ReLU(copies - links).
    L1.relu_of("Q", {"in0": 1.0}, 0.0, "ceff", 1.0)
    L1.relu_of("Q", {"in0": 1.0, "in1": -1.0}, 0.0, "ceff", -1.0)
    L1.reset("Q", "ceff", signed=False)
    # lc = max(q_taken_2s_lg - 1, q_taken_10s_lg - log2 10).
    L1.relu_of("Q", {"in3": 1.0}, 0.0, "lc", 1.0)
    L1.const("Q", -1.0, "lc")
    L1.relu_of("Q", {"in4": 1.0, "in3": -1.0}, 1.0 - math.log2(10.0), "lc", 1.0)
    L1.reset("Q", "lc", signed=True)
    # z = cut ? y : x1.
    L1.relu_of("Q", {"x1": 1.0}, 0.0, "z", 1.0)
    L1.relu_of("Q", {"y": 1.0, "x1": -1.0, "in6": BIG}, -BIG, "z", 1.0)
    L1.relu_of("Q", {"x1": 1.0, "y": -1.0, "in6": BIG}, -BIG, "z", -1.0)
    L1.reset("Q", "z", signed=True)

    # ---- Layer 2 heads ----
    # The mean log2 unit rate over the links of the top validity tier
    # (push + vmax; 3 is valid), and that tier; without links, the bins'
    # (0 and 0).
    L2.heads.append(Head(
        q=[{"one": TIER}, {}],
        k=[{"push": 1.0, "vmax": 1.0, "isq": -SEP, "isl": 10.0, "one": -10.0}, {}],
        v=[{"lu": 1.0}, {"push": 1.0, "vmax": 1.0}],
        o=[{"gmt": 1.0}, {"tiert": 1.0}],
        name="gm",
    ))

    # ---- Layer 2 MLP ----
    L2.clear("gml")
    # A link's faster unit of its two latest valid ones (a stall only
    # lengthens a unit's span), and its best validity.
    a = {"lu0": 1.0, "v0": 50.0}
    b = {"lu1": 1.0, "v1": 50.0}
    L2.linear("L", a, -100.0, "lu")
    L2.relu_of("L", add(b, a, -1.0), 0.0, "lu", 1.0)
    L2.reset("L", "lu", signed=True)
    L2.relu_of("L", {"v0": 1.0}, 0.0, "vmax", 1.0)
    L2.relu_of("L", {"v1": 1.0, "v0": -1.0}, 0.0, "vmax", 1.0)
    # A unit read slower than the stream's own rate was held past the
    # uplink (the neighbour's downlink): the link drops out of the valid
    # tier (a 0.01-octave ramp).
    L2.clamp01("L", {"ratel": 1.0 / 0.01, "lu": -1.0 / 0.01}, 0.0, "vmax", k=-2.0)
    L2.reset("L", "vmax", signed=True)
    L2.reset("LB", "ratel", signed=False)
    # hold = log2(ceff + 1/2) + copy_rate_lg - log2 UTIL; log2(c + 1/2) as
    # the chord through it at HOLD_KNOTS, exact there.
    L2.const("Q", math.log2(HOLD_KNOTS[0] + 0.5) - math.log2(UTIL), "hold")
    prev = 0.0
    for i, c in enumerate(HOLD_KNOTS):
        if i + 1 < len(HOLD_KNOTS):
            n = HOLD_KNOTS[i + 1]
            slope = (math.log2(n + 0.5) - math.log2(c + 0.5)) / (n - c)
        else:
            slope = 0.0
        L2.relu_of("Q", {"ceff": 1.0}, -float(c), "hold", slope - prev)
        prev = slope
    L2.relu_of("Q", {"in2": 1.0}, 0.0, "hold", 1.0)
    L2.reset("Q", "hold", signed=True)
    # gm, kept for the fetch.
    L2.linear("Q", {"gmt": 1.0}, 0.0, "gm")
    L2.reset("Q", "gm", signed=True)
    # nv = clamp(6 - 2·tier, 0, 1): 1 at a top tier of 2.5 or less, 0 at 3.
    L2.clamp01("Q", {"tiert": -2.0}, 6.0, "nv")
    L2.reset("Q", "nv", signed=False)
    # e = q ? U' : z.
    up = {"uraw": 1.0, "nv": NOVALID}
    L2.linear("Q", {"z": 1.0}, 0.0, "e")
    L2.relu_of("Q", add(add(up, {"z": -1.0}), {"q": BIG}), -BIG, "e", 1.0)
    L2.relu_of("Q", add(add({c: -v for c, v in up.items()}, {"z": 1.0}), {"q": BIG}), -BIG, "e", -1.0)
    L2.reset("Q", "e", signed=True)

    # ---- Layer 3 heads ----
    # Every token fetches the query's gm and copy rate.
    L3.heads.append(Head(
        q=[{"one": TIER}, {}],
        k=[{"isq": 1.0}, {}],
        v=[{"gm": 1.0}, {"in2": 1.0}],
        o=[{"gml": 1.0}, {"ratel": 1.0}],
        name="fetch",
    ))

    # ---- Layer 3 MLP ----
    L3.clear("uraw")
    # dev = |lu - gml|.
    L3.relu_of("L", {"lu": 1.0, "gml": -1.0}, 0.0, "dev", 1.0)
    L3.relu_of("L", {"lu": -1.0, "gml": 1.0}, 0.0, "dev", 1.0)
    L3.reset("L", "dev", signed=False)
    # x1 = min(U', lc + EXPLORE) (in octaves).
    L3.linear("Q", up, 0.0, "x1")
    L3.relu_of("Q", add(up, {"lc": -1.0}), -math.log2(EXPLORE), "x1", -1.0)
    L3.reset("Q", "x1", signed=True)
    # p = U' within PLAUSIBLE of the hold (a 0.01-octave ramp).
    L3.clamp01("Q", add({c: -v / 0.01 for c, v in up.items()}, {"hold": 1.0 / 0.01}), math.log2(PLAUSIBLE) / 0.01, "p")
    L3.reset("Q", "p", signed=False)
    # r = cong ? ldl : max(ldl, e) = ldl + ReLU(e - ldl - BIG·cong).
    L3.linear("Q", {"ldl": 1.0}, 0.0, "r")
    L3.relu_of("Q", {"e": 1.0, "ldl": -1.0, "cong": -BIG}, 0.0, "r", 1.0)
    L3.reset("Q", "r", signed=True)

    # ---- Layer 4 heads ----
    # The reweighted mean: the valid tier, each link's weight
    # 2^(-WEIGHT·dev).
    L4.heads.append(Head(
        q=[{"one": TIER}],
        k=[{"push": 1.0, "vmax": 1.0, "dev": -WEIGHT * math.log(2) / TIER, "isq": -SEP, "isl": 10.0, "one": -10.0}],
        v=[{"lu": 1.0}],
        o=[{"uraw": 1.0}],
        name="reweigh",
    ))

    # ---- Layer 4 MLP ----
    L4.clear("dlt")
    L4.clear("idlet", signed=False)
    L4.clear("lowt", signed=False)
    # y = max(hold, lc + GROWTH).
    L4.linear("Q", {"hold": 1.0}, 0.0, "y")
    L4.relu_of("Q", {"lc": 1.0, "hold": -1.0}, math.log2(GROWTH), "y", 1.0)
    L4.reset("Q", "y", signed=True)
    # q = cut and p.
    L4.relu_of("Q", {"in6": 1.0, "p": 1.0}, -1.0, "q", 1.0)
    L4.reset("Q", "q", signed=False)
    # ok = U' within SATURATED of dl, or no valid unit (a 0.01-octave ramp).
    L4.clamp01("Q", {"ldl": 1.0 / 0.01, "uraw": -1.0 / 0.01, "nv": 1e4}, math.log2(SATURATED) / 0.01, "ok")
    L4.reset("Q", "ok", signed=False)
    return L


def tensor(shape, data):
    return {"shape": list(shape), "data": [float(x) for x in data]}


def dense(rows, cols, cells):
    """A rows × cols tensor of {(r, c): v}."""
    data = [0.0] * (rows * cols)
    for (r, c), v in cells.items():
        data[r * cols + c] += v
    return tensor((rows, cols), data)


def embedding():
    f = len(FIELDS)
    num = {}
    for name, ch, k in INPUTS:
        raw = name[:-3] if name.endswith("_lg") else name
        i = 2 * FIELDS.index(raw) + (1 if name.endswith("_lg") else 0)
        num[(i, CH[ch])] = num.get((i, CH[ch]), 0.0) + k
    bias = [0.0] * D
    bias[CH["one"]] = 1.0
    kind = {(0, CH["isq"]): 1.0, (1, CH["isl"]): 1.0}
    role = {}
    cut = {(1, CH["in6"]): 1.0}
    return {
        "bias": tensor((D,), bias),
        "numeric": dense(2 * f, D, num),
        "tables": [dense(TABLES[0], D, kind), dense(TABLES[1], D, role), dense(TABLES[2], D, cut)],
    }


def layer_json(layer):
    nh = len(layer.heads)
    dk = max((len(h.q) for h in layer.heads), default=1)
    heads = []
    o = {}
    for hi, h in enumerate(layer.heads):
        mats = {}
        for name in ("q", "k", "v"):
            cells = {}
            for j, col in enumerate(getattr(h, name)):
                for c, v in col.items():
                    cells[(CH[c], j)] = cells.get((CH[c], j), 0.0) + v
            mats[name] = dense(D, dk, cells)
        mats["scale"] = 1.0
        heads.append(mats)
        for j, col in enumerate(h.o):
            for c, v in col.items():
                o[(hi * dk + j, CH[c])] = o.get((hi * dk + j, CH[c]), 0.0) + v
    dh = len(layer.units)
    w1, b1, w2 = {}, [0.0] * dh, {}
    for i, u in enumerate(layer.units):
        for c, v in u.w.items():
            w1[(i, CH[c])] = w1.get((i, CH[c]), 0.0) + v
        b1[i] = u.b
        for c, v in u.out.items():
            w2[(CH[c], i)] = w2.get((CH[c], i), 0.0) + v
    return {
        "d_k": dk,
        "d_hidden": dh,
        "heads": heads,
        "o": dense(nh * dk, D, o),
        "w1": dense(dh, D, w1),
        "b1": tensor((dh,), b1),
        "w2": dense(D, dh, w2),
        "b2": tensor((D,), [0.0] * D),
    }


def net():
    layers = build()
    readout = [0.0] * D
    readout[CH["r"]] = 1.0
    return {
        "format": FORMAT,
        "d": D,
        "numeric": 2 * len(FIELDS),
        "categorical": list(TABLES),
        "out": 1,
        "loops": {"c": LOOPS, "lin": 0, "div": 1, "log2": 0},
        "embedding": embedding(),
        "layers": [layer_json(l) for l in layers],
        "readout": {"w": tensor((1, D), readout), "b": tensor((1,), [0.0])},
        "meta": {"schema": SCHEMA, "net": "looped upload meter (hack/looped-meter/write_weights.py)"},
    }


def dumps(n):
    return json.dumps(n, allow_nan=False, separators=(",", ":")) + "\n"


def main():
    args = sys.argv[1:]
    if len(args) > 1 or args[:1] in (["-h"], ["--help"]):
        print(__doc__)
        sys.exit(2)
    here = os.path.dirname(os.path.abspath(__file__))
    out = args[0] if args else os.path.join(here, "..", "..", "crates", "strims-ppspp", "meter", "looped.json")
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    with open(out, "w") as f:
        f.write(dumps(net()))


if __name__ == "__main__":
    main()
