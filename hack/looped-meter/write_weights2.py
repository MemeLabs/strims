#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Writes the second looped upload meter's weights (crates/strims-ppspp/
meter/looped2.json): a strims-looped/1 net over the strims-looped-meter/2
tokens whose every tensor is set here by formula. Nothing is trained or
fitted. It reads the uplink where several links receive units at once, by
bounds on it from each link and a search for the level they agree on.

    hack/looped-meter/write_weights2.py [out.json]

writes to the given path, or to crates/strims-ppspp/meter/looped2.json. As a
library, net() returns the weights as a dict, FIELDS the schema's raw fields.

# The algorithm

The reading is log2 of the uplink in the runner's bytes per second (out[0];
the meter reads 2^out[0]).

1. **Each link bounds the uplink from below and above** (`lo`, `hi`), from
   its two latest reported units. A unit's rate is its bytes past its first
   frame over the neighbour's span from its first read to its last (one
   clock, so its offset cancels). The uplink is at least the faster unit's
   rate, `lo`: a stall, a window or other links' frames between the unit's
   own only lengthen a span. And it is at most `E`, the rate over both units
   (their bytes past their first frames over their summed spans) divided by
   the link's share of the bytes pushed in the last second: while the link's
   units drained, the uplink drained them and, where the node's writes
   interleave, the other links' of the same bursts, so the whole node's bytes
   took at most that long. hi is the larger of lo and E. A link alone has the
   share 1 and reads lo; the link whose burst is last out reads E at the
   uplink; a link that shares nothing with the others (a transport that
   sends each link's burst whole) has lo at the uplink and E above it.
   A unit counts for lo once UNIT_MIN bytes follow its first frame and it
   was read at RATE_MAX or slower. A link drops out that took no push in the
   last second or has no unit that counts, whose hi is under a copy's rate
   (its downlink holds it) or UNDER times under `dl`, what the node delivered
   (the uplink carried more than the link says it could), or that has a
   released unit, one read RELEASE s sooner than RATE_MAX allows: its frames
   waited at the neighbour for a lost one, whose stall is on the link's
   spans.
2. **The level** is the top of where those bounds agree. At a level m the
   balance is the share of the bytes (what each link took in the last
   second, the node's own count) on links whose lo is over m, less the share
   on links whose hi is under m, each counted in full a RAMP past its bound;
   it falls as m rises. The level is where it comes to -YIELD: links that
   bound it to one side move it and the others don't, so it is a
   byte-weighted median of all the bounds, taken at its upper end. It is
   found by halving: from the middle of a range that ends FOOT octaves under
   the cap (3.) and TOP over it, one step a pass, STEPS in turn, up where the
   balance is over -YIELD and down where it is under (by GAIN times the
   difference where that is less than the step), which ends within 0.04
   octaves of it. The burst rate `U` is the level less RAMP·YIELD, by which a
   lone link's level stands over its bound.
3. **What U is believed up to, and down to.** Up to a cap (`cap`): before the
   budget's first cut (Ctx::cut false) EXPLORE times what the node carried
   (`carried`, the larger of its last 2 s's and 10 s's bytes taken per
   second), so the budget grows until the units or a queue stop it; after it
   PLAUSIBLE times the hold. **The hold** is the budget's memory: the copies
   the policy keeps (Ctx::copies, at most the links present) are what the
   readings paid for, and (copies + 1/2)·copy rate/UTIL reads back as exactly
   those copies; past 64 copies the hold stays at 64's. Past the cap, or
   after the cut with links of AGREE of the bytes or fewer having their hi
   within it (`near`), or where no link counts, the reading is the cap before
   the cut and the hold after it. Whichever it is, the hold is its floor,
   before the cut and after it, but for 4.'s queue and for a U within the cap
   with links of over AGREE of the bytes under the hold (`fell`). So past the
   cap before the cut the reading is the larger of 4 times carried and the
   hold, the hold even where U is under it, and within the cap the larger of
   U and the hold but for fell's. (The first net floors the reading past the
   cap after the cut alone, at the larger of the hold and 1.5 times carried.)

   Of U past the cap the units say only that a burst drained that fast: one
   that fit a shaper's bucket, or links whose bursts left whole one after
   the other (below). A bucket of β·C bytes on an uplink of rate C passes a
   burst of B bytes in B/C - β, so it bounds C from below too, 1/C at most
   1/U + β/B. But B is what the copies held carry: a budget on that bound
   drops copies, its bursts shrink, and it reads fewer again, down to one. So
   nothing is read under the hold there. Over it the bound has nothing to
   add: U is read up to TOP over the cap, 3.3 times the hold, where the bound
   is at most 1/(0.30/hold + β/B), past the hold only where B/β is past 1.43
   times it, and copies whose bursts are 2β apart (a cable modem's 125 ms, a
   burst every 250 ms) carry a B/β of 1.4 times the hold less a copy's rate.
   The reading past the cap is so the hold itself. A budget cut to a copy or
   two over an uplink more than PLAUSIBLE times as fast as its hold stays
   there: nothing it reads tells a bucket's bursts from that uplink's. Bursts
   that fit the bucket are read within the cap, as the uplink's: a cable's of
   125 ms takes a budget's copies to 1.15, 1.22 and 1.10 times what an uplink
   of 40, 45 and 50 Mbit/s carries.
4. **A standing queue on the uplink** (`cong`) reads `dl`. Three tests, all
   needed: the transports had unsent bytes at the end of each of the last
   ten 100 ms bins (the node's writes were backlogged for the whole second);
   every sensor's latest round trip stood at least THETA above its base; and
   the units drained at the rate the uplink delivers. That is U at most
   SATURATED times dl, or no link counting, or links of 1 - AGREE of the bytes
   with their lo within SATURATED of dl either way (`band`): U comes from the
   links' E, which bursts that leave whole one after the other leave at k
   times the uplink (below) where their lo's are at it, and which interleaved
   bursts leave at it where a lo is a k-th of it. Units read faster than
   that, and units that drain at under half of dl with U over it (held by
   their own losses or windows), say the uplink had room. Without a quiet
   link, units that drain between half and twice dl under a U over it are
   read as a queue's and may be a loss-limited transport's: its probes wait
   behind its own backlog, which are the same tokens.
   A sensor is a link with a base (a link has none before its first echo)
   and a fresh echo: the quiet links (no push taken in the last second) whose
   echo's age and base are at most QUIET_AGE together, whose probes ride
   behind no burst of their own, so their excess is the shared access
   queue's; without a quiet one, the links at most FRESH_AGE. Without a
   sensor the other two tests decide. A link probes only when its owners
   wrote data since its last probe, about every 200 ms where it carries data
   and every second where it carries little, so the echo of one that writes
   nothing grows too old to count and the link leaves the sensors. dl is the
   bytes the links took over bins 0-18 (1.9 s) less the rise of the
   transports' unsent bytes over them; a queue that stands longer than a
   bucket's burst drains at the sustained rate.

Otherwise the reading is the larger of dl and what 3. reads.

What it assumes: the node's bursts go to its links at once and their frames
interleave (or leave at the uplink's rate one link after another, some link's
last unit behind another's burst, where E still reads it), so the links'
shares of a second's bytes are their shares of a burst's; the uplink is busy
from a burst's first frame to its last; and a unit's first read is a whole
frame (a byte stream's is a segment, so a whole unit's rate reads 0.14
octaves low: 28771 of the 31635 bytes its span covers).

k links' equal bursts that leave whole one after the other, no unit of any
held up, leave every lo at the uplink C and every hi at k·C, as an uplink of
k·C leaves the same bursts interleaved. The tokens do tell them apart, by the
probes: a probe goes ahead of its link's frames, so where the bursts leave in
turn a later link's waits for the bursts before it (half of its own two
units' spans at the least, a whole burst's where that is a unit; the first
link's waits for none), where interleaved links wait for a frame of each. The
net doesn't read it, for what it would cost and what it would mistake:
- a mark a link takes a channel (643 weights), and the limits leave 473;
- an excess of over 3/8 of a link's own two units' spans is seen in 16 to 37
  % of the links' readings where writes interleave (the study's tcp, chromium
  and firefox runs, bucket off), for a queue or a loss of the link's own, and
  to read such a link by its lo lowers the level of 8 to 36 % of readings by
  over 0.32 octaves; at 3/4 of the spans, of 1 to 16 %;
- the mark is of the links after the first, and misses 7 to 30 % of the
  bench's steady serial readings at 3/8 of the spans (15 to 47 % at 3/4), and
  a budget rises at once, on any reading it misses.
What can't be told apart is then a later link whose probe waited for the
links before it from one whose own backlog or loss it waited for. The level
there is k·C: 2·C is read for two links with the hold at C, for three and
more the hold (k·C is past the cap), and with a hold over C any k·C that is
within PLAUSIBLE of it; before the cut the lesser of k·C and the cap. The
first net reads C there. A budget that doubles on it overloads the uplink,
whose queue stands and reads dl (4.).

Rates are read within the ranges the net's logs cover: dl within 2^10 to
2^25 B/s, a unit's bytes past its first frame within 2^10 to 2^16 and its
span within 2^-12 to 2 s.

# The constants

Set by the wire and the policy: FIRST, UTIL, LINK_TOKENS, THETA, QUIET_AGE,
FRESH_AGE, SATURATED, EXPLORE and PLAUSIBLE (the first net's), HOLD_KNOTS.

Derived:
- YIELD = 1/25: the level is the tightest upper bound of a link with over
  YIELD of the bytes, which a link whose burst is last out sets alone. Of as
  many links as a reading carries that took equal parts one holds
  1/LINK_TOKENS of the bytes, so 1/25 lets one of them set the level. A
  stalled or lying link of over 4 % of the bytes whose hi is under the others'
  lo's sets it, then, and a smaller yield would let fewer bytes do so.
- AGREE = 1/3: one link of three that took equal parts holds a third, so
  that one that lies or stalls isn't enough to move the reading off the
  hold, or to make or break a queue's band (4.: the other two thirds). A half
  would leave out the one link of two whose burst is last out where bursts
  leave one after the other, then the only bound at the uplink. It was 1/2
  until a synthetic reading of those two links failed the test at a half;
  this derivation came after.
- UNDER = 1.25, 0.32 octaves: what E may read under the uplink by its own
  error is 0.28, the chords' 0.15 (the bytes' and spans' logs ±0.043 each,
  the two log2(1 + 2^x) ±0.03) and a byte stream's 0.14. It is E's own error
  where the units drained at the uplink's rate, not dl's (1.9 s of bytes less
  the rise of what the transports hold, which a bucket's burst and a late
  sample move), nor a stalled unit's; a link further under dl than that isn't
  reading the uplink that dl is.
- RATE_MAX = 2^24 B/s (134 Mbit/s): the next power of two over the fastest
  an access shaper in the sims lets bytes through, a cable bucket's 100
  Mbit/s (strims-wan's CABLE_PEAK, 2^23.6 B/s). A unit released by in-order
  delivery is read far past it. So a lone link's uplink past 134 Mbit/s has
  no unit that counts, and past 189 units taken for released ones: the
  reading is the cap before the cut, and after it the hold or dl. k links
  whose bursts interleave read to k times as high, dl to 268 Mbit/s.
  replay_dev's DEV cells end at 30 Mbit/s, under all of it.
- GAIN: a balance 1.25/GAIN off -YIELD takes the first step whole, so a flat
  balance is followed to its end. FAIL and VALID: a unit a hundredth short in
  its tests is 10 octaves out of E's sums and 5 out of lo.
- STEPS end at 0.039, under CHORD's 0.043.

Conventions: UNIT_MIN and UNIT_RAMP, RATE_RAMP, RELEASE (half a millisecond
under the time RATE_MAX takes, a few times the 0.1 ms a browser's clock
rounds by) and RELEASE_RAMP, RAMP, STEPS' first, TOP, and the other ramps.

An earlier YIELD (0.1) and a bucket test the net doesn't have (its octaves
and share of the bytes) came from grids printed over the study inputs,
against a median of the bounds, the first net's readings and the runs' bucket
label. The hold alone past the cap after the cut, not the larger of it and
1.5 times carried as in the first net, was chosen by the closed-loop bench's
lag (seeds 401-416), the lower in nine of its ten cells. The band's lower
edge (4.) was dl over UNDER until a bench trace (seed 412) whose queue's
links drained at 0.6 of dl; it is dl over SATURATED.

# A neighbour that lies

What a neighbour reports reaches the net only as its own link token's two
latest units: their bytes (a u32) and read spans (i64 microseconds over
1e6, so under 2^44 s either way); the net reads no other reported field.
Layer 1 holds each read span to [SPAN_LO, SPAN_HI] = [-1, 4] s in place, in
the first pass, before any test or chord reads it (those are layer 2's), and
exactly: the runner sums a unit's pre-activation from 0 in channel order,
where the gate's terms cancel to 0 first, and adds the bias last, so
ReLU(span - 4) and ReLU(-1 - span) are span - 4 and -1 - span exactly (for
|span| < 2^53, 1 and 4 are multiples of span's ulp and each difference is
within a factor two of span or exact by Sterbenz's lemma); at most one is
non-zero, no other unit writes the channel, and span - (span - 4) = 4 and
span + (-1 - span) = -1 exactly, while a span within [-1, 4] is left as it
is. The bytes' pre-activations are exact up to 2^32. So whatever a neighbour
reports, its link's unit tests v0 and v1 lie in [0, 2], its units' logs in
[10, 16.1] octaves of bytes and [-12, 1.1] of seconds, its tier at most 7,
and a unit of more bytes than RATE_MAX reads in its span doesn't count. It
reaches other tokens only through the balance and band heads, as its psi,
under, within and band, held to [0, 2] and [0, 1], weighted by the bytes the
node took for it. Its echo timing reaches only its own link's path tests
(rank and low, in [0, 40] and [0, 1] over a Duration's range).

A link's share w is of the bytes of the links that count, a larger share of
them than of all the pushes where others have no unit that counts or a
released one: in a reading of six equal links, four of whose units a loss
released, a liar of a sixth of the bytes is half of the two that count, and
brought the reading 1.5 octaves under the hold. So one lying link of a share
w of the counted links' bytes moves the level only as far as the others'
balance passes w: up to a RAMP over where the
others' upper bounds of w + YIELD of the bytes are under it (for w under (1 -
YIELD)/2), down to where their lower bounds of w - YIELD of the bytes are over
it, but no further than dl over UNDER, where its hi drops it. The budget sees
less of it. With w at most AGREE, a third of the bytes,
- it can't bring the reading under the hold where the others' hi aren't,
  since it takes links of over a third of the bytes, and it can't keep it
  from falling where the others' hi are: they outweigh a third unless w is
  two thirds or more;
- after the cut it can't raise the reading where the others' hi are past the
  cap: it alone doesn't make a third, and the reading is the hold or dl;
- it can't raise it past the cap, PLAUSIBLE times the hold (before the cut
  EXPLORE times carried), nor past the level above, unless the hold or dl is
  higher; and
- it can't stop or make a queue's band: the others' two thirds are in it or
  not. But with the transports backlogged for the second and every sensor
  high, a link of over YIELD of the bytes that claims a low rate drags U
  under SATURATED times dl, and the queue it reads is dl.
With w past AGREE, a third to a half of the bytes (a claim past the cap is
not believed at any w):
- it can raise the reading to the cap, at most PLAUSIBLE times the hold,
  where the others' are past the cap;
- it can bring the reading under the hold, down to what it says, dl at the
  least (with two links one of them may hold half of the bytes).

# The net

d = 30 channels, 4 layers, the block looped LOOPS times. Each pass
evaluates every assignment from the channels it reads, so a pass that finds
its inputs as the last one left them changes nothing. The search is the
loop's own state: `ran` counts the passes up to STEPS' end, `step` is the
pass's step and `rise` the level's octaves over the range's foot, which
moves by at most `step` a pass and no more once that is 0. By passes: 1
holds the spans (layer 1), reads the units' logs (2), the bounds' parts (3)
and hi (4); 2 ranks the links, tests their band (2), and 2-7 take the six
steps (3 fetches the level to the links, which compare it, and 4 moves it by
their balance); 8 tests U against the cap (1), reads the queue with the band
as the links left it (2) and e and r (2, 3, 4), after which a pass moves no
channel.

Each MLP-assigned channel is written as its new value less its old one (its
reset, one ReLU: every such value but e's is at least 0), gated to the token
kind it belongs to, so a channel holds one quantity per kind. A head writes
its channel at every token, and the MLP that reads it last clears it, so a
channel carries several heads' outputs in turn. Units alike in input are one
unit. log2 of a raw value is the chord through log2 at the powers of two,
raised by CHORD (within ±0.043 octaves); log2(1 + 2^x) the chord through it
at SOFT_KNOTS, from 0 (within 0.03, and E is the difference of two);
log2(copies + 1/2) the chord through it at HOLD_KNOTS copies, exact there,
within 0.03 octaves between, and constant past the last. A test against a
bound is a ramp beside it as wide as its code says: 0 on one side, 1 on the
other, linear across. A head ranks tokens by key, its tiers TIER apart in
score, so a token a ramp leaves between tiers weighs e^(-TIER·gap) against
the tokens above it: it counts in full where nothing is above it, and under
e^-10 where anything is a hundredth or more above. The balance and band
heads' key also holds a link's bytes' lg times OCTAVE, so a link of the top
tier weighs its bytes. A selection gates by BIG times an indicator, so it
takes one side except within a band BIG times narrower than the indicator's
ramp.

A unit gated to a token kind adds GATE·(its kind's indicator − 1) to its
pre-activation: −GATE·one + GATE·isq on the query, −GATE·one + GATE·isl on
a link, −GATE·(isq + isl) on a bin. The runner sums a unit's inputs in
channel order and these are channels 0-2, so on its own kind the gate's
terms cancel exactly before any other term is added, and on another kind
they hold the unit off whatever the token's fields hold. A head's key puts
tokens of other kinds SEP below its tiers.

Channels (kind: Q query, L link, B bin, * every token; "in" is the
embedding's, "attn" a head's, "mlp" an MLP assignment's; "+x" marks a value
kept x higher):

    ch  L / B / Q            by               meaning (L | B | Q)
     0  one                  in               1
     1  isq                  in               1 on the query
     2  isl                  in               1 on a link
     3  in0                  in               l_rtt - l_base | b_start | q_copies
     4  in1                  in / mlp L1      l_unit1_read_span, held to [-1, 4] | b_unsent_links | q_links
     5  in2                  in               l_echo_age + l_base | b_unsent_sum | q_copy_rate_lg
     6  in3                  in               l_unit0_bytes | b_taken (all classes) | q_taken_2s_lg
     7  in4                  in               l_taken_push_1s_lg | - | q_taken_10s_lg
     8  in5                  in / mlp L1      l_unit0_read_span, held to [-1, 4] | - | q_taken_2s
     9  in6                  in               l_unit1_bytes | - | Ctx::cut
    10  dlt                  attn L1          bin 19's unsent less bin 0's, less bin 19's taken
        floorl               attn L2          the query's floor, at every token
        pushl                attn L3          the query's push1s, at every token
        bal                  attn L4          the top tier's mean psi, by bytes
    11  idlet                attn L1          share of bins 0-9 that ended without unsent bytes
        levell               attn L3          the query's cap + rise, at every token
        tiert                attn L4          the top tier (vs): 7 where a link counts
    12  lowt                 attn L1          share of the sensors whose excess is under THETA
        holdl                attn L3          the query's hold1, at every token
        undert               attn L4          the top tier's mean under, by bytes
    13  bandt                attn L2          the top tier's mean band, by bytes
        withint              attn L4          the top tier's mean within, by bytes
    14  rank / - / ldl       mlp L1           quiet (20) or pushed (10) with a fresh echo, a base (20) | log2 dl
    15  low / - / cong       mlp L1 / L2      excess under THETA | standing queue (1 a test that says so, 0-2)
    16  v0 / in1s / ceff     mlp L2 / L1 / L1 unit0's tests passed (0-2) | bin in the last 1 s | min(copies, links)
    17  v1 / idle / nv       mlp L2 / L1 / L4 unit1's tests passed | bin end without unsent | no link counts
    18  lb0 / - / hold1      mlp L2           log2 unit0's bytes past its first frame | log2 hold, +1
    19  lb1 / - / cap        mlp L2 / L3      log2 unit1's bytes past its first frame | log2 the cap
    20  ls0 / - / fell       mlp L2 / L4      log2 unit0's span, +SPAN_UP | links of AGREE of the bytes are under the hold
    21  ls1 / - / p          mlp L2 / L1      log2 unit1's span, +SPAN_UP | U' at most the cap
    22  lo / - / floor       mlp L3 / L1      log2 lo, +VALID | the larger of a copy's rate and dl over UNDER
    23  le / - / e           mlp L3 / L2, L3  log2 E | what 3. reads, at least the hold
    24  hi / - / r           mlp L4           log2 hi | the reading (read out)
    25  psi / - / push1s     mlp L3 / in      m under lo, less m over hi, +1 | q_taken_push_1s_lg
    26  vs / - / rise        mlp L2 / L4      the link's tier: 7 where it counts | the level's octaves over the foot of its range
    27  under / - / step     mlp L3 / L4      hi is under the hold | the pass's step
    28  within / - / ran     mlp L3 / L4      hi is at most PLAUSIBLE times the hold | passes run, up to STEPS' end
    29  band / - / near      mlp L2 / L4      lo is within SATURATED of dl | no cut, or links of AGREE of the bytes are within

m = cap + rise - FOOT is the level the links compare; U' = cap + rise -
UFOOT + NOVALID·nv is U (UFOOT = FOOT + RAMP·YIELD), or past every bound
when no link counts: cap and rise are at least 0, so U' ≥ NOVALID - UFOOT
there, and the bounds it meets stay under 72 octaves for a copy rate and
byte counts under 2^64.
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
# A unit counts once this many bytes follow its first frame (a ramp of
# UNIT_RAMP bytes below).
UNIT_MIN = 1024.0
UNIT_RAMP = 512.0
# A unit read faster than this many B/s past its first frame was not timed by
# the uplink: its frames waited for an earlier one (in-order delivery), or
# its span is under the read clock's resolution (a ramp of RATE_RAMP s of
# span below it).
RATE_MAX = 2.0**24
RATE_RAMP = 5e-5
# One read RELEASE s sooner than that (a ramp of RELEASE_RAMP) was released by
# the end of a stall: the link drops out.
RELEASE = 5e-4
RELEASE_RAMP = 1e-4
# A link's upper bound this many times under what the node delivered is a
# stall's or a lie: the uplink carried more. 0.32 octaves, what E may read
# under the uplink by its own error.
UNDER = 1.25
# Layer 1 holds a link's read spans to [SPAN_LO, SPAN_HI] s in place before
# any test or chord reads them, exactly (see the docstring).
SPAN_LO = -1.0
SPAN_HI = 4.0
# The octaves a unit's bytes past its first frame and its span are read in.
BYTES_LG = (10, 16)
SPAN_LG = (-12, 1)
# A span's log2 is kept this much higher, so it is positive.
SPAN_UP = 16.0
# A unit is this many octaves smaller in E's sums for each test it failed.
FAIL = 1000.0
# A link's lower bound is kept this much higher where a unit counts, and half
# as much where it passed one test of the two.
VALID = 1000.0
# The knots of log2(1 + 2^x): 0 at the first, slope 1 past the last.
SOFT_KNOTS = (-6.0, -3.0, -1.5, -0.5, 0.5, 1.5, 3.0, 6.0)
# The search's steps, octaves. Its range's top is TOP over the cap and its
# foot FOOT under it, twice the steps' sum below the top.
STEPS = (1.25, 0.625, 0.3125, 0.15625, 0.078125, 0.0390625)
START = sum(STEPS)
TOP = 0.4
FOOT = 2.0 * START - TOP
# A bound's octaves past the level over which it comes to count in full ...
RAMP = 0.25
# ... the share of the bytes whose upper bounds the level stands past: less
# than one link's of as many as a reading carries (looped_meter.rs's
# LINK_TOKENS) that took equal parts ...
LINK_TOKENS = 24
YIELD = 1.0 / (LINK_TOKENS + 1)
# ... and the octaves an unbalanced share of 1 asks for (held to the step).
GAIN = 1000.0
# The share of the bytes over which links move the reading off the hold (a
# ramp of AGREE_RAMP above it).
AGREE = 1.0 / 3.0
AGREE_RAMP = 0.01
# A standing queue: every sensor's latest round trip this far above its base.
THETA = 0.010
# A sensor's echo is at most this old (its age and the link's base round trip
# together) on a quiet link ...
QUIET_AGE = 1.5
# ... and on any link, when no quiet link has one.
FRESH_AGE = 1.0
AGE_RAMP = 0.05
# An echo's age and base together under this are no echo's; no path's round
# trip is this short.
BASE_MIN = 1e-5
# A standing queue drains every unit at what the uplink delivers: a level past
# this many times dl says the uplink had room, and links that drain within
# it of dl either way say that they did.
SATURATED = 2.0
# Before the first cut, U is believed up to this many times what the node
# carried ...
EXPLORE = 4.0
# ... and after it up to this many times the hold: twice for a step of the
# uplink up to twice its rate, and a quarter more for the hold's rounding
# down to whole copies.
PLAUSIBLE = 2.5
# U' past every bound: no link counts (see the docstring).
NOVALID = 200.0
# dl's window: bins 0-18, and the octaves it is read in.
DL_SPAN = 1.9
DL_LG = (10, 25)
# The copies log2(copies + 1/2) is exact at.
HOLD_KNOTS = (0, 1, 2, 3, 4, 5, 6, 8, 10, 12, 16, 24, 32, 48, 64)

LOOPS = 8
# Attention scores: q = TIER at every token, so keys 1 apart (a head's
# tiers) are TIER apart in score and 0.1 apart (the bins' starts) a tenth
# of that, far past where e^-x matters ...
TIER = 1000.0
# ... and a key puts tokens of another kind this far below its tiers: a
# key's other terms on any token stay under 1e10 (l_rtt - l_base is a
# Duration's seconds, under 9.3e9).
SEP = 1e15
# A key this much higher weighs a token twice.
OCTAVE = math.log(2) / TIER
# A gated unit's own coefficients are at most MAX_COEF; on another kind its
# other terms sum to at most 32·MAX_COEF·2^64 (a field is at most a u64
# count; spans and times are smaller), under 6e25, which GATE holds off.
MAX_COEF = 1e5
GATE = 1e30
# A selection gate in the combination (log2 values stay within ±300).
BIG = 1e4
# A 0.01-octave ramp's slope.
STEEP = 100.0

CH = {}


def chan(*names):
    for n in names:
        CH[n] = len(CH)


chan("one", "isq", "isl", "in0", "in1", "in2", "in3", "in4", "in5", "in6")
# The heads' channels: the quantities layers 1 to 4's heads write to each,
# each cleared before the next is written.
PORTS = [
    ("dlt", "floorl", "pushl", "bal"),
    ("idlet", None, "levell", "tiert"),
    ("lowt", None, "holdl", "undert"),
    (None, "bandt", None, "withint"),
]
# Kind-packed channels: (link, bin, query) quantities sharing one.
PACKED = [
    ("rank", None, "ldl"),
    ("low", None, "cong"),
    ("v0", "in1s", "ceff"),
    ("v1", "idle", "nv"),
    ("lb0", None, "hold1"),
    ("lb1", None, "cap"),
    ("ls0", None, "fell"),
    ("ls1", None, "p"),
    ("lo", None, "floor"),
    ("le", None, "e"),
    ("hi", None, "r"),
    ("psi", None, "push1s"),
    ("vs", None, "rise"),
    ("under", None, "step"),
    ("within", None, "ran"),
    ("band", None, "near"),
]
for names in PORTS + PACKED:
    i = len(set(CH.values()))
    for name in names:
        if name:
            CH[name] = i
D = len(set(CH.values()))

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
    ("l_base", "in2", 1.0),
    ("b_unsent_sum", "in2", 1.0),
    ("q_taken_2s_lg", "in3", 1.0),
    ("l_unit0_bytes", "in3", 1.0),
    ("b_taken_push", "in3", 1.0),
    ("b_taken_answer", "in3", 1.0),
    ("b_taken_control", "in3", 1.0),
    ("q_taken_10s_lg", "in4", 1.0),
    ("l_taken_push_1s_lg", "in4", 1.0),
    ("q_taken_2s", "in5", 1.0),
    ("l_unit0_read_span", "in5", 1.0),
    ("l_unit1_bytes", "in6", 1.0),
    ("q_taken_push_1s_lg", "push1s", 1.0),
]
# What the query's token starts with besides its fields.
QUERY_START = {"isq": 1.0, "rise": START}

# The channels a kind gate's terms sit in, which a gated unit doesn't read.
GATE_CHANNELS = ("one", "isq", "isl")


def kind_gate(kind):
    """The gate's weights for a unit of token kind Q (query), L (link), B
    (bin) or * (every token): see the docstring."""
    if kind == "Q":
        return {"one": -GATE, "isq": GATE}
    if kind == "L":
        return {"one": -GATE, "isl": GATE}
    if kind == "B":
        return {"isq": -GATE, "isl": -GATE}
    if kind == "*":
        return {}
    raise ValueError(kind)


def add(a, b, k=1.0):
    out = dict(a)
    for c, v in b.items():
        out[c] = out.get(c, 0.0) + k * v
    return out


def scaled(a, k):
    return {c: k * v for c, v in a.items()}


class Head:
    def __init__(self, name, key, values):
        # Every token's query is TIER. key: {channel: coefficient}; values:
        # [({channel: coefficient}, out channel), ...], one per d_k dimension,
        # the first beside the key.
        self.name, self.key, self.values = name, key, values


class Layer:
    def __init__(self):
        self.heads = []
        # {(w, b): {out channel: coefficient}}: units alike are one unit.
        self.units = {}
        self.consts = {}

    def unit(self, kind, w, b, ch, k):
        """Adds k·ReLU(w·h + b) to channel ch on tokens of kind."""
        if kind != "*":
            assert not set(w) & set(GATE_CHANNELS), w
            assert all(abs(v) <= MAX_COEF for v in w.values()), w
        w = add({CH[c]: v for c, v in w.items()}, {CH[c]: v for c, v in kind_gate(kind).items()})
        out = self.units.setdefault((tuple(sorted(w.items())), b), {})
        out[CH[ch]] = out.get(CH[ch], 0.0) + k

    def reset(self, kind, ch, signed=False):
        """Subtracts ch's old value on tokens of kind (an assignment's
        reset); one that is never negative, unless signed."""
        self.unit(kind, {ch: 1.0}, 0.0, ch, -1.0)
        if signed:
            self.unit(kind, {ch: -1.0}, 0.0, ch, 1.0)

    def clear(self, ch, signed=False):
        """Clears a head's channel on every token."""
        self.reset("*", ch, signed)

    def clamp01(self, kind, w, b, ch, k=1.0):
        """Adds k·clamp(w·h + b, 0, 1) to ch on tokens of kind."""
        self.unit(kind, w, b, ch, k)
        self.unit(kind, w, b - 1.0, ch, -k)

    def const(self, kind, v, ch):
        """Adds v to ch on tokens of kind Q or L."""
        c = self.consts.setdefault(kind, {})
        c[CH[ch]] = c.get(CH[ch], 0.0) + v

    def chord(self, kind, w, b, knots, values, ch, k=1.0, past=0.0):
        """Adds k·g(w·h + b) to ch on tokens of kind, g the chords through the
        values at the knots, constant before the first and of slope `past`
        past the last."""
        if values[0]:
            self.const(kind, k * values[0], ch)
        slopes = [(v1 - v0) / (x1 - x0) for x0, x1, v0, v1 in zip(knots, knots[1:], values, values[1:])]
        for x, before, after in zip(knots, [0.0] + slopes, slopes + [past]):
            self.unit(kind, w, b - x, ch, k * (after - before))

    def log2(self, kind, w, b, octaves, ch, up=0.0):
        """Adds log2(w·h + b) + up, within the octaves, by the chord through
        log2 at their powers of two raised by CHORD."""
        octaves = range(octaves[0], octaves[1] + 1)
        self.chord(kind, w, b, [2.0**i for i in octaves], [i + CHORD + up for i in octaves], ch)

    def soft(self, kind, w, b, ch, k):
        """Adds k·log2(1 + 2^(w·h + b)) by its chord at SOFT_KNOTS."""
        values = [0.0] + [math.log2(1.0 + 2.0**x) for x in SOFT_KNOTS[1:-1]] + [SOFT_KNOTS[-1]]
        self.chord(kind, w, b, SOFT_KNOTS, values, ch, k, past=1.0)

    def rows(self):
        out = [(dict(w), b, o) for (w, b), o in self.units.items()]
        for kind, o in self.consts.items():
            out.append(({CH["isq" if kind == "Q" else "isl"]: 1.0}, 0.0, o))
        return out


# The chord of log2 between two powers of two lies up to 0.0861 octaves
# below it; raised by half that, its error is within ±0.043.
CHORD = 0.5 * (math.log2(1 / math.log(2)) - (1 / math.log(2) - 1))

# U' = cap + rise - UFOOT + NOVALID·nv.
U = {"cap": 1.0, "rise": 1.0, "nv": NOVALID}
UFOOT = FOOT + RAMP * YIELD
# A link's units' channels: bytes, span, tests, log2 bytes, log2 span.
UNITS = (("in3", "in5", "v0", "lb0", "ls0"), ("in6", "in1", "v1", "lb1", "ls1"))


# The key of the heads that pool the links of the top tier, by the bytes each
# took (the query and the bins SEP and 4 below; without links, the bins').
POOL = {"vs": 1.0, "isq": -SEP, "isl": 6.0, "one": -10.0, "in4": OCTAVE}


def layer1(L):
    # ---- Heads ----
    bins = {"isq": -SEP, "isl": -SEP}
    L.heads += [
        # Bin 0's unsent bytes, subtracted ...
        Head("bin0", add({"in0": 1.0}, bins), [({"in2": -1.0}, "dlt")]),
        # ... and bin 19's unsent bytes less its taken.
        Head("bin19", add({"in0": -1.0}, bins), [({"in2": 1.0, "in3": -1.0}, "dlt")]),
        # The share of the last second's bins that ended without unsent bytes.
        Head("idle", add({"in1s": 1.0}, bins), [({"idle": 1.0}, "idlet")]),
        # The share of the sensors with a low excess: a quiet link's rank is
        # 40, a pushed one's 30, and one without a base or a fresh echo 20 or
        # less; the bins (low 0) are at 25, the query SEP below.
        Head("sensor", {"rank": 1.0, "isl": -25.0, "isq": -SEP}, [({"low": 1.0}, "lowt")]),
    ]
    # ---- MLP ----
    L.clear("dlt", signed=True)
    # The read spans, held to [SPAN_LO, SPAN_HI] in place: span +=
    # ReLU(SPAN_LO - span) - ReLU(span - SPAN_HI).
    for _, span, *_ in UNITS:
        L.unit("L", {span: -1.0}, SPAN_LO, span, 1.0)
        L.unit("L", {span: 1.0}, -SPAN_HI, span, -1.0)
    # rank: a quiet link's echo at most QUIET_AGE old (20) and a pushed one's
    # at most FRESH_AGE (10), and a base (20). in4, a push's bytes' lg, is 0
    # on a quiet link and at least 1 on a pushed one, and an age's ramp is at
    # most 31 (ages are at least 0), so -32·in4 holds a pushed link's at 0.
    age = {"in2": -1.0 / AGE_RAMP}
    quiet = add(age, {"in4": -32.0})
    fresh = (FRESH_AGE + AGE_RAMP) / AGE_RAMP
    L.clamp01("L", quiet, (QUIET_AGE + AGE_RAMP) / AGE_RAMP, "rank", 20.0)
    L.clamp01("L", age, fresh, "rank", 10.0)
    L.clamp01("L", quiet, fresh, "rank", -10.0)
    L.clamp01("L", {"in2": 1.0 / BASE_MIN}, 0.0, "rank", 20.0)
    L.reset("L", "rank")
    # low: an excess under THETA (a 1 ms ramp below it).
    L.clamp01("L", {"in0": -1000.0}, 1000.0 * THETA, "low")
    L.reset("L", "low")
    # A bin in the last second (its start on the 10 ms grid), and its end
    # without unsent bytes.
    L.clamp01("B", {"in0": 100.0}, 105.0, "in1s")
    L.reset("B", "in1s")
    L.unit("B", {"in1": -1.0}, 1.0, "idle", 1.0)
    L.reset("B", "idle")
    # log2 dl, dl = (q_taken_2s + dlt)/DL_SPAN.
    L.log2("Q", {"in5": 1.0 / DL_SPAN, "dlt": 1.0 / DL_SPAN}, 0.0, DL_LG, "ldl")
    L.reset("Q", "ldl")
    # ceff = copies - ReLU(copies - links).
    L.unit("Q", {"in0": 1.0}, 0.0, "ceff", 1.0)
    L.unit("Q", {"in0": 1.0, "in1": -1.0}, 0.0, "ceff", -1.0)
    L.reset("Q", "ceff")
    # floor = max(a copy's rate, ldl - log2 UNDER).
    L.unit("Q", {"in2": 1.0}, 0.0, "floor", 1.0)
    L.unit("Q", {"ldl": 1.0, "in2": -1.0}, -math.log2(UNDER), "floor", 1.0)
    L.reset("Q", "floor")
    # p = U' at most the cap.
    L.clamp01("Q", {"rise": -STEEP, "nv": -STEEP * NOVALID}, STEEP * UFOOT + 1.0, "p")
    L.reset("Q", "p")


def layer2(L):
    # ---- Heads ----
    L.heads += [
        # Every token fetches the least a link's upper bound counts at.
        Head("floor", {"isq": 1.0}, [({"floor": 1.0}, "floorl")]),
        # The byte share of links in band (layer 4's pool).
        Head("band", POOL, [({"band": 1.0}, "bandt")]),
    ]
    # ---- MLP ----
    for port in ("floorl", "idlet", "lowt", "bandt"):
        L.clear(port)
    L.const("L", 4.0, "vs")
    r, k = 1.0 / RATE_RAMP, 1.0 / RELEASE_RAMP
    for bytes_, span, v, lb, ls in UNITS:
        # A unit's tests: bytes past the first frame, and a span of those
        # bytes over RATE_MAX or more.
        L.clamp01("L", {bytes_: 1.0 / UNIT_RAMP}, -(FIRST + UNIT_MIN - UNIT_RAMP) / UNIT_RAMP, v)
        L.clamp01("L", {span: r, bytes_: -r / RATE_MAX}, r * FIRST / RATE_MAX + 1.0, v)
        L.reset("L", v)
        # Its logs.
        L.log2("L", {bytes_: 1.0}, -FIRST, BYTES_LG, lb)
        L.reset("L", lb)
        L.log2("L", {span: 1.0}, 0.0, SPAN_LG, ls, up=SPAN_UP)
        L.reset("L", ls)
        # vs: 2 less where it was released.
        L.clamp01("L", {bytes_: k / RATE_MAX, span: -k}, -k * (FIRST / RATE_MAX + RELEASE), "vs", -2.0)
    # vs: 4, and 1 each where pushed, where a unit counts (lo is VALID and 9
    # octaves or more) and where hi is floorl or more.
    L.clamp01("L", {"in4": 1.0}, 0.0, "vs")
    L.clamp01("L", {"lo": 1.0}, -VALID - 8.0, "vs")
    L.clamp01("L", {"hi": STEEP, "floorl": -STEEP}, 1.0, "vs")
    L.reset("L", "vs")
    # hold1 = 1 + log2(ceff + 1/2) + copy_rate_lg - log2 UTIL.
    knots = [float(c) for c in HOLD_KNOTS]
    L.chord("Q", {"ceff": 1.0}, 0.0, knots, [1.0 + math.log2((c + 0.5) / UTIL) for c in knots], "hold1")
    L.unit("Q", {"in2": 1.0}, 0.0, "hold1", 1.0)
    L.reset("Q", "hold1")
    # cong: no bin in the last second ended without unsent bytes (idlet,
    # tenths), no sensor's excess was under THETA (lowt, at least 1/24 when
    # any), and either U was within SATURATED of dl (a 0.1-octave ramp) or no
    # link counts, or links of 1 - AGREE of the bytes were in band. Both give
    # 1 each.
    idle = {"idlet": -MAX_COEF, "lowt": -MAX_COEF}
    w = {"ldl": 10.0, "cap": -10.0, "rise": -10.0, "nv": 1e3}
    L.clamp01("Q", add(w, idle), 10.0 * (math.log2(SATURATED) + UFOOT) + 1.0, "cong")
    k = 1.0 / AGREE_RAMP
    L.clamp01("Q", add({"bandt": k}, idle), 1.0 - k * (1.0 - AGREE), "cong")
    L.reset("Q", "cong")
    # band: lo within SATURATED of dl either way, dl being UNDER times the
    # floor (or a copy's rate, where that is higher; 0.01-octave ramps).
    w = {"lo": STEEP, "floorl": -STEEP}
    L.clamp01("L", w, -STEEP * (VALID + math.log2(UNDER / SATURATED)) + 1.0, "band")
    L.clamp01("L", w, -STEEP * (VALID + math.log2(UNDER * SATURATED)), "band", -1.0)
    L.reset("L", "band")
    # e = p and near ? U' : the cap before the cut and the hold after it.
    held = -math.log2(PLAUSIBLE)
    w = {"rise": 1.0, "nv": NOVALID, "in6": -held}
    gate = {"p": BIG, "near": BIG}
    L.unit("Q", {"cap": 1.0, "in6": held}, 0.0, "e", 1.0)
    L.unit("Q", add(w, gate), -UFOOT - 2.0 * BIG, "e", 1.0)
    L.unit("Q", add(scaled(w, -1.0), gate), UFOOT - 2.0 * BIG, "e", -1.0)
    L.reset("Q", "e", signed=True)


def layer3(L):
    # ---- Heads ----
    # Every token fetches what the node's links took, the level and the hold.
    fetched = [({"push1s": 1.0}, "pushl"), ({"cap": 1.0, "rise": 1.0}, "levell"), ({"hold1": 1.0}, "holdl")]
    L.heads.append(Head("fetch", {"isq": 1.0}, fetched))
    # ---- MLP ----
    for port in ("pushl", "levell", "holdl"):
        L.clear(port)
    # lo = VALID + the link's faster valid unit.
    a, b = ({lb: 1.0, ls: -1.0, v: VALID / 2} for _, _, v, lb, ls in UNITS)
    L.unit("L", a, SPAN_UP, "lo", 1.0)
    L.unit("L", add(b, a, -1.0), 0.0, "lo", 1.0)
    L.reset("L", "lo")
    # le = E: the units' summed bytes over their summed spans, each sum
    # log2(2^x0 + 2^x1) = x0 + log2(1 + 2^(x1 - x0)), a unit whose tests
    # failed out of both, over the link's share of what the links took.
    L.unit("L", {"lb0": 1.0, "ls0": -1.0, "pushl": 1.0, "in4": -1.0}, SPAN_UP, "le", 1.0)
    failed = {"v1": FAIL, "v0": -FAIL}
    L.soft("L", add({"lb1": 1.0, "lb0": -1.0}, failed), 0.0, "le", 1.0)
    L.soft("L", add({"ls1": 1.0, "ls0": -1.0}, failed), 0.0, "le", -1.0)
    L.reset("L", "le")
    # psi = 1 + how far the level is under lo less how far it is over hi, each
    # held to 0-1 of a RAMP.
    k = 1.0 / RAMP
    L.const("L", 1.0, "psi")
    L.clamp01("L", {"lo": k, "levell": -k}, k * (FOOT - VALID), "psi")
    L.clamp01("L", {"levell": k, "hi": -k}, -k * FOOT, "psi", -1.0)
    L.reset("L", "psi")
    # under: hi is under the hold, and within: at most PLAUSIBLE times it (a
    # 0.01-octave ramp).
    over = {"holdl": STEEP, "hi": -STEEP}
    L.clamp01("L", over, -STEEP, "under")
    L.reset("L", "under")
    L.clamp01("L", over, STEEP * (math.log2(PLAUSIBLE) - 1.0) + 1.0, "within")
    L.reset("L", "within")
    # cap: EXPLORE times carried before the cut, PLAUSIBLE times the hold
    # after it.
    # carried = max(q_taken_2s_lg - 1, q_taken_10s_lg - log2 10), and
    # EXPLORE is at least 2, so the first unit is positive.
    L.unit("Q", {"in3": 1.0, "in6": -BIG}, math.log2(EXPLORE) - 1.0, "cap", 1.0)
    L.unit("Q", {"in4": 1.0, "in3": -1.0, "in6": -BIG}, 1.0 - math.log2(10.0), "cap", 1.0)
    L.unit("Q", {"hold1": 1.0, "in6": BIG}, math.log2(PLAUSIBLE) - 1.0 - BIG, "cap", 1.0)
    L.reset("Q", "cap")
    # e, the hold where higher, unless the units fell under it and U' is at
    # most the cap (the last unit takes off what both of the others add).
    floor = {"hold1": 1.0, "e": -1.0}
    L.unit("Q", add(floor, {"fell": -BIG}), -1.0, "e", 1.0)
    L.unit("Q", add(floor, {"p": -BIG}), -1.0, "e", 1.0)
    L.unit("Q", add(floor, {"fell": -BIG, "p": -BIG}), -1.0, "e", -1.0)


def layer4(L):
    # ---- Heads ----
    # The links' mean psi, under and within over the top tier, weighted by the
    # bytes each took, and that tier; without links, the bins' (0s).
    pooled = [({"psi": 1.0}, "bal"), ({"vs": 1.0}, "tiert"), ({"under": 1.0}, "undert"), ({"within": 1.0}, "withint")]
    L.heads.append(Head("balance", POOL, pooled))
    # ---- MLP ----
    for port in ("bal", "tiert", "undert", "withint"):
        L.clear(port)
    # hi = max(le, lo - VALID).
    L.unit("L", {"le": 1.0}, 0.0, "hi", 1.0)
    L.unit("L", {"lo": 1.0, "le": -1.0}, -VALID, "hi", 1.0)
    L.reset("L", "hi")
    # nv = clamp(14 - 2·tier, 0, 1): 1 at a top tier of 6.5 or less, 0 at 7.
    L.clamp01("Q", {"tiert": -2.0}, 14.0, "nv")
    L.reset("Q", "nv")
    # fell: links of over AGREE of the bytes are under the hold, and near: at
    # most PLAUSIBLE times it, or no cut.
    L.clamp01("Q", {"undert": 1.0 / AGREE_RAMP}, -AGREE / AGREE_RAMP, "fell")
    L.reset("Q", "fell")
    k = 1.0 / AGREE_RAMP
    L.clamp01("Q", {"withint": k, "in6": -k}, k * (1.0 - AGREE), "near")
    L.reset("Q", "near")
    # rise += GAIN·(balance + YIELD) held to ±step, bal being 1 + the balance.
    b = GAIN * (YIELD - 1.0)
    L.unit("Q", {"step": 1.0}, 0.0, "rise", -1.0)
    L.unit("Q", {"bal": GAIN, "step": 1.0}, b, "rise", 1.0)
    L.unit("Q", {"bal": GAIN, "step": -1.0}, b, "rise", -1.0)
    # ran = min(ran + 1, n), and the next pass's step: STEPS[ran], then 0.
    n = len(STEPS)
    L.const("Q", 1.0, "ran")
    L.unit("Q", {"ran": 1.0}, 1.0 - n, "ran", -1.0)
    L.chord("Q", {"ran": 1.0}, 0.0, [float(i) for i in range(n + 1)], STEPS + (0.0,), "step")
    L.reset("Q", "step")
    # r = cong ? ldl : max(ldl, e) = ldl + ReLU(e - ldl - BIG·cong).
    L.unit("Q", {"ldl": 1.0}, 0.0, "r", 1.0)
    L.unit("Q", {"e": 1.0, "ldl": -1.0, "cong": -BIG}, 0.0, "r", 1.0)
    L.reset("Q", "r")


def build():
    layers = [Layer() for _ in range(4)]
    for write, layer in zip((layer1, layer2, layer3, layer4), layers):
        write(layer)
    return layers


def tensor(shape, data):
    return {"shape": list(shape), "data": [float(x) for x in data]}


def dense(rows, cols, cells):
    """A rows × cols tensor of {(r, c): v}."""
    data = [0.0] * (rows * cols)
    for (r, c), v in cells.items():
        data[r * cols + c] += v
    return tensor((rows, cols), data)


def embedding():
    num = {}
    for name, ch, k in INPUTS:
        raw = name[:-3] if name.endswith("_lg") else name
        i = 2 * FIELDS.index(raw) + (1 if name.endswith("_lg") else 0)
        num[(i, CH[ch])] = k
    bias = [0.0] * D
    bias[CH["one"]] = 1.0
    kind = {(0, CH[ch]): v for ch, v in QUERY_START.items()}
    kind[(1, CH["isl"])] = 1.0
    cut = {(1, CH["in6"]): 1.0}
    return {
        "bias": tensor((D,), bias),
        "numeric": dense(2 * len(FIELDS), D, num),
        "tables": [dense(TABLES[0], D, kind), dense(TABLES[1], D, {}), dense(TABLES[2], D, cut)],
    }


def layer_json(layer):
    nh = len(layer.heads)
    dk = max(len(h.values) for h in layer.heads)
    heads = []
    o = {}
    for hi, h in enumerate(layer.heads):
        q = {(CH["one"], 0): TIER}
        k = {(CH[c], 0): v for c, v in h.key.items()}
        v = {}
        for j, (row, out) in enumerate(h.values):
            for c, x in row.items():
                v[(CH[c], j)] = x
            o[(hi * dk + j, CH[out])] = 1.0
        heads.append({"q": dense(D, dk, q), "k": dense(D, dk, k), "v": dense(D, dk, v), "scale": 1.0})
    rows = layer.rows()
    dh = len(rows)
    w1, b1, w2 = {}, [0.0] * dh, {}
    for i, (w, b, out) in enumerate(rows):
        for c, x in w.items():
            w1[(i, c)] = x
        b1[i] = b
        for c, x in out.items():
            w2[(c, i)] = x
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
        "layers": [layer_json(layer) for layer in build()],
        "readout": {"w": tensor((1, D), readout), "b": tensor((1,), [0.0])},
        "meta": {"schema": SCHEMA, "net": "looped upload meter 2 (hack/looped-meter/write_weights2.py)"},
    }


def dumps(n):
    return json.dumps(n, allow_nan=False, separators=(",", ":")) + "\n"


def main():
    args = sys.argv[1:]
    if len(args) > 1 or args[:1] in (["-h"], ["--help"]):
        print(__doc__)
        sys.exit(2)
    here = os.path.dirname(os.path.abspath(__file__))
    out = args[0] if args else os.path.join(here, "..", "..", "crates", "strims-ppspp", "meter", "looped2.json")
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    with open(out, "w") as f:
        f.write(dumps(net()))


if __name__ == "__main__":
    main()
