#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The seed's observations in a swarm sim's run, as the lines meter_bench
replay reads (strims-sim's bench::meter::record), from the sim lab's lake.

    hack/looped-meter/sim_obs.py --where SQL --out DIR

writes obs.jsonl and truth.jsonl into
DIR/<cell>-<stack>-<bucket>-s<seed>-<arm>-<commit> for each run of the jobs
the condition picks (over the lake's jobs, the lake SIM_DB_ROOT names), and
prints each directory with its tally, and fails (with the counts, once all
are written) if a run's sends were left without a message. The runs must log
the seed's and its viewers' links (STRIMS_SIM_LINK_LOG=all) and its
decisions (STRIMS_SIM_SPEC=1), and stream 32 KiB munros of 4 KiB chunks at
262144 B/s; a run of another stream, or with a second link to a peer, is
refused (check). As a library, jobs(where) are the runs, load(k, src) a
run's rows (load_runs(src, ks) several of a source's, a query for all),
lines(run, ...) its lines and tally(run) what its writes held.

# How the observations are made

Times are the stream's, µs from its start. Links are the viewers, in node
order; a reading (ctx) comes every 100 ms.

- taken, wrote: a link_writes row is a write, taken at its writer's start
  (t_us) and wrote at done_us. What it held, piece by piece, is:
  - frames: each written seed_sends row is a frame (bytes + FRAME, the
    link's framing), push or answer by its how, its unit the chunk's munro
    (seq / 8). A data channel's write is a message, vnic's whole_frames: the
    whole frames waiting in the link's buffer, in the order vnic wrote them,
    as many as fit in MESSAGE bytes, so one of the stream's frames at most
    (they are over MESSAGE / 2) and the small frames that went with it. Those
    queued behind the frame that fit follow it, and a probe that is due is
    written ahead of the frame it goes with. No table says where a message's
    rest lies (path_probes.written says where its probe is, which the lines
    don't read), so the lines give the frame the message's last bytes, all
    the rest ahead of it, the probe too. A write's bytes are taken at one
    time, so that order is read in two places: the bytes before a probe,
    which lack the frame's where the probe was behind it, put the delivery
    rate its echo gives off by up to a frame's bytes over its span; and a
    frame's last byte, whose read ends the frame's span, is up to its
    message's rest late.
    place_messages gives each send a message: of the assignments that keep
    both orders, with the message handed over (queued_us) at or after the
    send's ms (t_ms), at most MESSAGE bytes long and under SPARE bytes longer
    than the frame, the one that leaves the fewest sends without a message
    and then the fewest bytes over, the earliest of those. A Chromium page's
    stamps put a hand-over up to 0.2 ms before the ms of its send (EARLY),
    which the sizes of the frames around it settle. It takes it that each
    written send's frame reached the writer on a link that goes on writing
    (the log's written is the frame's hand-over to the link, which a link
    that closes while the frame waits loses): one that didn't would be given
    the message of a later frame of its size, and those after it the one
    after theirs, until a frame fits no message, which is left out
    (unplaced). A TCP stream's write is a piece of the stream, up to 16 KiB,
    which cuts frames: a frame begins at the write handed over at or after
    its send's ms, or past the frame before it (place_stream).
  - probes: PROBE bytes for each of the seed's probes the write holds. A
    probe rides in the first write handed over at or after its send.
  - the rest, control or pad. Control is the runner's control records, and
    the seed's echoes of the viewers' probes, which no table tells from
    them. Pad, the class the runner doesn't write and a link's measure
    counts as data, is the rest that isn't the runner's: a link's first
    write, vnic's handshake (311 B on a data channel, 367 B on TCP), and on
    a data channel a message's rest past CONTROL bytes. Data channels are
    made through a signalling network (TCP's links are dialled), and that
    rest is its frames by their sizes: peer exchanges (291 to 305 B, and
    104 B more for each hop they came) and link announcements (strims-vpn's
    announce, a second after a join and to every link at once: 150 B and
    3 + 32 B an id + 1 B a list, 312 B more where padded, 8.6 kB at most).
    Over TCP, which has no such network, a write without a frame past the
    handshake is 191 B at most, so CONTROL is over the longest of the
    runner's and under the network's shortest. The records of a link's
    set-up past the handshake (its first few writes, 191 B at most each) are
    counted as control.
- queued: a frame at its send's queued_ms or at its first write's start,
  whichever is first (its ms is as coarse as the log's), at its frame's
  bytes (NOMINAL for a push or answer never written, whose bytes the log
  leaves out, dropped at its end); control at its write's queued_us or
  start; pad and probes, which the runner doesn't queue, never. A written
  send left without a message (tally's unplaced) is no line: its bytes are
  the rest of the write that held it.
- unsent: the node's 100 ms readings (link_samples' cause sample): the
  bytes not yet sent, plus on a stack whose amount counts its flight (str0m)
  those unacknowledged. Those are the transport's own bytes: a Chromium
  page's bufferedAmount, which its page counts itself, is not in them.
  `unsent="dense"` takes every reading the log holds (the writer's checks
  and the low events too) and the level each write leaves, interpolated
  every 10 ms between them.
- probe, echo: a path_probes row's sent_us and acked_us, whole ms as the
  seed's clock read them; a probe answered by a later probe's echo has
  none.
- report: each viewer's STATE every 250 ms, phased by its link as the
  bench's neighbours' are, of the units whose last frame it has read by
  then (link_reads, the viewer's reader's returns, in the stream's time: a
  viewer's clock offset cancels in a span), its bytes and span those since
  its last, and a one-way trip later (half its link's least round trip).
  A unit on a link is the push frames of it the seed wrote there.
- present: a link from its first write or read on; a departure is no line.
- ctx: elapsed from the stream's start; copies the seed's latest window row
  (its allocation checks', its first wave's and its ramp's steps:
  seed_decisions' window rows of any why), one before the first; the copy's
  rate the seed's, the chunks stored over its window (2 s, on a 200 ms grid)
  times PUSH_OVERHEAD, a unit stored at its first send's queueing, one with
  none at the stream's 250 ms cadence; and cut. cut has two meanings, which
  cut_of gives:
  - window: the seed's copy window was cut (the node's ssthresh set, by a
    check that was saturated and found more than half of those it pushed to
    overloaded, or by a ramp's end). The node reads its own capacity under
    it (`seed_capacity(cut)`), as main's port reads the line's.
  - lowered: the seed's budget was lowered at least once (a measured window
    row's budget is below the last's). It is the rule of the bench's Budget
    (bench::meter::meters), which the looped net's docs define its input by
    (the budget's first cut) and which its logs hold, over the node's budget
    in stream slots, the bench's being in whole copies: their first cuts may
    come at different checks.
  A line has one cut for every meter: `cut="window"` (the default) or
  `cut="lowered"`.

The tables hold no bytes of the seed's echoes of the viewers' probes, no
class for a control record, no viewer's turns (its reads' takes are its
arrivals to the µs), no neighbour's departure, and no bytes of a push that
was not written.

The truth (truth.jsonl) is the sim's: meter_samples.avail_bps, every 100 ms
the sample nearest, null without one.
"""

import argparse
import bisect
import json
import os
import statistics
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SIMDB = ROOT / "hack" / "sim-db" / "simdb.py"

# A frame's bytes past the seed log's: the ppspp message's and the vnic
# frame's headers.
FRAME = 7
# A frame the seed log has no bytes of: a chunk with its integrity.
NOMINAL = 4096 + 10 + FRAME
# A probe's control frame, the probe alone.
PROBE = 9
# The most bytes of a data channel's message past its frame and probes that
# are the runner's control (see the docs above).
CONTROL = 256
# The most bytes of a data channel's message that holds a frame
# (strims-node-core's WebRtcConfig::max_message; a frame longer than it goes
# alone, and the stream's are shorter).
MESSAGE = 4608
# A message is fewer than this many bytes longer than the frame it holds: a
# link announcement's message may be, and place_messages takes a frame's own,
# which fewer bytes are over.
SPARE = 1000
# How long before its send's ms, µs, a message may be handed over by the
# stack's stamps.
EARLY = {"chromium": 250}
# What a send without a message weighs against a byte left over.
LOST = 1_000_000
CHUNKS = 8
CHUNK = 4096
# The stream's units a cadence interval, and the interval.
WRITE_UNITS = 2
CADENCE_US = 250_000
PUSH_OVERHEAD = 1.25
TICK_US = 100_000
STATE_US = 250_000
MS = 1000
# The stream the lines are made for: these settings, and none of those that
# make the stream another's.
STREAM = {"STRIMS_SIM_CHUNK": str(CHUNK), "STRIMS_SIM_MUNRO": str(CHUNK * CHUNKS)}
OTHER_STREAM = ("STRIMS_SIM_MEDIA", "STRIMS_SIM_SIGN", "STRIMS_SIM_MBIT")

# The rows of some of a source's runs ($ks), a row a run. Each table's source
# is bound too: the lake prunes by it.
RUN = """
WITH j AS (SELECT k, stored_cell AS cell, seed, env FROM jobs WHERE src = $src AND list_contains($ks, k)),
writes AS (SELECT k, list([peer, off, bytes, queued_us, t_us, done_us, unsent_before] ORDER BY peer, off) AS v
  FROM link_writes SEMI JOIN j USING (k) WHERE src = $src AND node = 0 AND link = 0 GROUP BY k),
reads AS (SELECT k, list([node, off, bytes, t_us, taken_us] ORDER BY node, off) AS v
  FROM link_reads SEMI JOIN j USING (k) WHERE src = $src AND peer = 0 AND link = 0 GROUP BY k),
met AS (SELECT k, list([peer, t_us] ORDER BY peer, t_us) AS v
  FROM (SELECT k, peer, min(t_us) AS t_us FROM link_reads SEMI JOIN j USING (k)
        WHERE src = $src AND node = 0 AND link = 0 GROUP BY k, peer) GROUP BY k),
samples AS (SELECT k, list([peer, t_us, unsent_bytes, unacked_bytes, buffered_bytes,
                CASE cause WHEN 'sample' THEN 0 WHEN 'write' THEN 1 ELSE 2 END]
               ORDER BY t_us, peer, cause, buffered_bytes) AS v
  FROM link_samples SEMI JOIN j USING (k) WHERE src = $src AND node = 0 AND source <> 'queues' AND link = 0 GROUP BY k),
sends AS (SELECT k, list([peer, n, t_ms, queued_ms, seq, bytes, CASE how WHEN 'push' THEN 0 ELSE 1 END,
                CASE fate WHEN 'written' THEN 1 ELSE 0 END] ORDER BY n) AS v
  FROM seed_sends SEMI JOIN j USING (k) WHERE src = $src AND node = 0 GROUP BY k),
probes AS (SELECT k, list([peer, sent_us, acked_us] ORDER BY peer, sent_us) AS v
  FROM path_probes SEMI JOIN j USING (k) WHERE src = $src AND node = 0 GROUP BY k),
windows AS (SELECT k, list([t_ms, copies, budget, capacity_bps,
                (why = 'ramp_end' OR why = 'check' AND saturated AND overloaded * 2 > pushed)::INT,
                measured::INT] ORDER BY n) AS v
  FROM seed_decisions SEMI JOIN j USING (k) WHERE src = $src AND node = 0 AND kind = 'window' GROUP BY k),
meter AS (SELECT k, list([t_ms, capacity_bps, avail_bps, budget_capacity_bps, rate_bps, copies, children, channel_bytes]
               ORDER BY t_ms) AS v
  FROM meter_samples SEMI JOIN j USING (k) WHERE src = $src AND node = 0 GROUP BY k),
relinked AS (SELECT k, count(*) AS n FROM (
    SELECT k FROM link_writes SEMI JOIN j USING (k) WHERE src = $src AND node = 0 AND link > 0
    UNION ALL SELECT k FROM link_reads SEMI JOIN j USING (k) WHERE src = $src AND 0 IN (node, peer) AND link > 0
    UNION ALL SELECT k FROM link_samples SEMI JOIN j USING (k) WHERE src = $src AND node = 0 AND link > 0) GROUP BY k)
SELECT k, cell, seed, env, writes.v AS writes, reads.v AS reads, met.v AS met, samples.v AS samples, sends.v AS sends,
  probes.v AS probes, windows.v AS windows, meter.v AS meter, coalesce(relinked.n, 0) AS relinked
FROM j LEFT JOIN writes USING (k) LEFT JOIN reads USING (k) LEFT JOIN met USING (k) LEFT JOIN samples USING (k)
  LEFT JOIN sends USING (k) LEFT JOIN probes USING (k) LEFT JOIN windows USING (k) LEFT JOIN meter USING (k)
  LEFT JOIN relinked USING (k)
"""


def lake(sql, **params):
    """The rows of the last statement of `sql`, through simdb.py lake."""
    args = [sys.executable, str(SIMDB), "lake", sql, "--json"]
    for k, v in params.items():
        args += ["--param", f"{k}={json.dumps(v)}"]
    got = subprocess.run(args, capture_output=True, text=True, check=False)
    if got.returncode:
        raise RuntimeError(got.stderr)
    return json.loads(got.stdout)


def jobs(where):
    """[(k, src, name)] of the jobs `where` picks."""
    rows = lake(f"SELECT k, src, stored_cell AS cell, stored_arm AS arm, commit, seed, env['STRIMS_SIM_RTC'] AS rtc,"
                f" env['STRIMS_SIM_UPLINK_BURST'] AS burst FROM jobs WHERE {where} ORDER BY ALL")
    return [(r["k"], r["src"], name_of(r)) for r in rows]


def name_of(job):
    """The directory of a job's lines (its cell, stack, bucket, seed, arm and
    commit)."""
    stack_ = "tcp" if job["rtc"] in (None, "off") else job["rtc"]
    name = (f"{job['cell']}-{stack_}-{job['burst'] or 'off'}-s{job['seed']}"
            f"-{job['arm'] or 'noarm'}-{(job['commit'] or 'nocommit')[:9]}")
    return name.replace("/", "_")


def load_runs(src, ks):
    """{k: rows} (RUN) of some of a source's runs, each checked."""
    runs = {r["k"]: r for r in lake(RUN, src=src, ks=list(ks))}
    if missing := set(ks) - set(runs):
        raise ValueError(f"{src} has no runs {sorted(missing)}")
    for k, run in runs.items():
        try:
            check(run)
        except ValueError as e:
            raise ValueError(f"{k}: {e}") from None
    return runs


def load(k, src):
    """A run's rows (RUN), checked."""
    return load_runs(src, [k])[k]


def check(run):
    """Refuses (ValueError) a run whose stream isn't the one the lines are
    made for, or with a peer's link past its first: its rows would be taken
    for the first's."""
    env = run["env"]
    for knob, want in STREAM.items():
        if env.get(knob) != want:
            raise ValueError(f"{knob} is {env.get(knob)}: the lines are made for {want}")
    for knob in OTHER_STREAM:
        if env.get(knob) not in (None, "", "off"):
            raise ValueError(f"{knob} is {env[knob]}: the lines are made for no such stream")
    if run["relinked"]:
        raise ValueError(f"{run['relinked']} rows of a peer's link past its first")
    late = statistics.median_low([t - cadence(u) for u, t in stored(run).items()] or [0])
    if not 0 <= late < CADENCE_US:
        raise ValueError(f"a unit's first send is {late} µs past the {WRITE_UNITS} units every {CADENCE_US} µs"
                         f" the lines are made for")


def peers(run):
    """The run's viewers in node order: a link's index is its place."""
    return sorted({w[0] for w in run["writes"]})


def per_peer(rows):
    out = {}
    for r in rows:
        out.setdefault(r[0], []).append(r)
    return out


def place(writes, sends, st):
    """The frames of one link's written sends (in n's order) by their bytes'
    places on the link, [(o0, o1, send), ...], and the sends left without a
    place; `writes` its writes by offset, `st` its stack."""
    if st == "tcp":
        return place_stream(writes, sends), []
    held = place_messages(writes, sends, EARLY.get(st, 0))
    has = {s[1] for _, s in held}
    return ([(w[1] + w[2] - s[5] - FRAME, w[1] + w[2], s) for w, s in held],
            [s for s in sends if s[1] not in has])


def place_messages(writes, sends, early=0):
    """[(write, send), ...], the data channel's message each send's frame is
    in: the assignment in both orders that leaves the fewest sends out, then
    the fewest bytes of the messages that hold one, then the earliest. A send
    may be in a message handed over within `early` µs before its ms."""
    if not sends:
        return []
    least = min(s[5] for s in sends) + FRAME
    most = max(s[5] for s in sends) + FRAME + SPARE
    fit = [w for w in writes if least <= w[2] < most and w[2] <= MESSAGE]
    # cost[i]: the least cost with the first i sends behind, over the
    # messages so far; i stays within `band` of their number.
    band = abs(len(fit) - len(sends)) + 8
    cost = {i: i * LOST for i in range(min(band, len(sends)) + 1)}
    steps = []
    for j, w in enumerate(fit, 1):
        at, step = {}, {}
        for i in range(max(0, j - band), min(len(sends), j + band) + 1):
            options = [(cost.get(i, float("inf")), "past")]
            if i:
                s = sends[i - 1]
                over = w[2] - s[5] - FRAME
                if 0 <= over < SPARE and s[2] * MS <= w[3] + early:
                    options.append((cost.get(i - 1, float("inf")) + over, "holds"))
                options.append((at.get(i - 1, float("inf")) + LOST, "out"))
            at[i], step[i] = min(options, key=lambda o: o[0])
        cost = at
        steps.append(step)
    out, i, j = [], len(sends), len(fit)
    while i and j:
        step = steps[j - 1][i]
        if step == "holds":
            out.append((fit[j - 1], sends[i - 1]))
        i -= step != "past"
        j -= step != "out"
    return out[::-1]


def place_stream(writes, sends):
    """The frames on a byte stream (TCP), whose writes cut them."""
    out = []
    queued = [w[3] for w in writes]
    end = writes[0][1] if writes else 0
    for s in sends:
        # The bytes handed over before the send's ms were committed before
        # it, so the frame begins at or past the first write handed over
        # at or after it; a busy link's frames are one after another.
        j = bisect.bisect_left(queued, s[2] * MS)
        if j < len(writes):
            end = max(end, writes[j][1])
        out.append((end, end + s[5] + FRAME, s))
        end += s[5] + FRAME
    return out


def pieces(writes, placed):
    """Each write's pieces of frames: [(bytes, send), ...] in order."""
    out = [[] for _ in writes]
    i = 0
    for j, w in enumerate(writes):
        lo, hi = w[1], w[1] + w[2]
        while i < len(placed) and placed[i][1] <= lo:
            i += 1
        k = i
        while k < len(placed) and placed[k][0] < hi:
            n = min(hi, placed[k][1]) - max(lo, placed[k][0])
            if n > 0:
                out[j].append((n, placed[k][2]))
            k += 1
    return out


def probe_rides(writes, probes):
    """The write each probe rides in: the first handed over at or after its
    send (None for none), as {write index: [probe, ...]}."""
    queued = [w[3] for w in writes]
    out = {}
    for p in probes:
        j = bisect.bisect_left(queued, p[1])
        if j < len(writes):
            out.setdefault(j, []).append(p)
    return out


def link_units(placed):
    """{unit: [(o0, o1), ...]} of a link's push frames (their places), in
    order."""
    out = {}
    for o0, o1, s in placed:
        if s[6] == 0:
            out.setdefault(s[4] // CHUNKS, []).append((o0, o1))
    return out


def read_times(reads, units, taken=False):
    """(first_us, last_us, bytes, [(t, bytes) of each frame]) of each unit a
    link's reads (rows by offset) brought whole, {unit: ...}: when the read
    that held the first frame's first byte returned, and those that held
    each frame's last. `taken` reads the node task's take of the read's
    last byte."""
    offs = [r[1] for r in reads]
    ends = [r[1] + r[2] for r in reads]
    t = 4 if taken else 3
    out = {}
    for u, x in units.items():
        fs = []
        for at, end in x:
            j = bisect.bisect_right(offs, at) - 1
            k = bisect.bisect_left(ends, end)
            if j < 0 or k >= len(reads) or reads[k][t] is None or reads[j][t] is None:
                break
            fs.append((reads[j][t], reads[k][t], end - at, at))
        else:
            first = min(f for f, _, _, _ in fs)
            out[u] = (first, max(l for _, l, _, _ in fs), sum(n for _, _, n, _ in fs),
                      sorted((l, n) for _, l, n, _ in fs))
    return out


def cadence(unit):
    """When the stream's source has a unit, µs."""
    return unit // WRITE_UNITS * CADENCE_US


def stored(run):
    """{unit: µs} when each unit with a send was first queued."""
    first = {}
    for s in run["sends"]:
        u = s[4] // CHUNKS
        first[u] = min(first.get(u, 1 << 60), s[3] * MS)
    return first


def copy_rate_of(run):
    """The seed's copy rate at a time in µs: chunks stored over the window
    (the 10 intervals of 200 ms ending with t's) per second times
    PUSH_OVERHEAD, a munro's CHUNKS at the first queueing of its sends; and
    when each unit was stored, in order."""
    first = stored(run)
    top = max(first, default=-1)
    times = sorted(first.get(u, cadence(u)) for u in range(top + 1))

    def rate(t):
        lo = (t // 200_000 - 9) * 200_000
        n = bisect.bisect_right(times, t) - bisect.bisect_left(times, lo)
        return n * CHUNKS * CHUNK * PUSH_OVERHEAD / 2.0

    return rate, times


def cut_of(run, cut="window"):
    """When the seed's cut came, µs (None for never): its copy window's
    (`window`) or its budget's first lowering (`lowered`)."""
    windows = run["windows"] or []
    if cut == "window":
        if run["env"].get("STRIMS_SIM_SEED_PIN", "").strip() == "adaptive":
            raise ValueError("STRIMS_SIM_SEED_PIN=adaptive gives equal shares, whose window tracks the budget:"
                             " no check cuts it (cut=\"lowered\" is the budget's)")
        return next((w[0] * MS for w in windows if w[4]), None)
    if cut != "lowered":
        raise ValueError(f"cut {cut}: window or lowered")
    last = None
    for w in windows:
        if not w[5]:
            continue
        if last is not None and w[2] < last:
            return w[0] * MS
        last = w[2]
    return None


def ctx_of(run, cut="window"):
    """The seed's Ctx at a time in µs: (cut, copies, rate)."""
    rate, _ = copy_rate_of(run)
    windows = run["windows"] or []
    ts = [w[0] * MS for w in windows]
    cut_at = cut_of(run, cut)

    def at(t):
        i = bisect.bisect_right(ts, t) - 1
        return cut_at is not None and t >= cut_at, windows[i][1] if i >= 0 else 1, rate(t)

    return at


def truth_of(run):
    """The sim's truth at a time in µs: the sample nearest, None without."""
    rows = [(r[0] * MS, r[2]) for r in run["meter"] if r[2] is not None]
    ts = [t for t, _ in rows]

    def at(t):
        i = bisect.bisect_left(ts, t)
        near = [k for k in (i - 1, i) if 0 <= k < len(ts)]
        return rows[min(near, key=lambda k: abs(ts[k] - t))][1] if near else None

    return at


def stack(run):
    """tcp, or a data channel's sender: chromium, firefox, str0m."""
    rtc = run["env"].get("STRIMS_SIM_RTC", "off")
    return "tcp" if rtc == "off" else rtc


def held(writes, placed, probes, st):
    """What each of a link's writes held: [(pieces of frames, probes and
    whether their bytes are in it, rest, whether the rest is the runner's),
    ...]."""
    rides = probe_rides(writes, probes)
    out = []
    for j, (w, hs) in enumerate(zip(writes, pieces(writes, placed))):
        rest = w[2] - sum(n for n, _ in hs)
        counted = []
        for q in rides.get(j, []):
            counted.append((q, rest >= PROBE))
            rest -= PROBE if rest >= PROBE else 0
        # A stream's write holds any number of control records; its link's
        # first is the handshake.
        out.append((hs, counted, rest, rest <= CONTROL or st == "tcp" and j > 0))
    return out


def tally(run):
    """What a run's writes held: its written sends and those left without a
    message (unplaced), its writes and bytes of control and of other traffic
    (pad), and the runner's bytes as classed (frames and control, with their
    headers) beside the channel payload bytes the node counted
    (meter_samples.channel_bytes), which they are over by the headers."""
    st = stack(run)
    out = dict.fromkeys(("sends", "unplaced", "control_writes", "control_bytes", "other_writes", "other_bytes",
                         "runner_bytes"), 0)
    writes, sends = per_peer(run["writes"]), per_peer(s for s in run["sends"] if s[7])
    probes = per_peer(run["probes"])
    for p, ws in writes.items():
        placed, left = place(ws, sends.get(p, []), st)
        out["sends"] += len(sends.get(p, []))
        out["unplaced"] += len(left)
        for hs, _, rest, runner in held(ws, placed, probes.get(p, []), st):
            kind = "control" if runner else "other"
            out[f"{kind}_writes"] += rest > 0
            out[f"{kind}_bytes"] += rest
            out["runner_bytes"] += sum(n for n, _ in hs) + (rest if runner else 0)
    out["channel_bytes"] = max((r[7] or 0 for r in run["meter"]), default=0)
    return out


def lines(run, *, unsent="sampled", reports="reads", ctx=None, cut="window", keep=lambda o: True, end_us=None,
          phase_us=0, read_span=None, taken=False, floor_us=0):
    """The run's observation lines (dicts, in order), from the first write
    to `end_us` (the last meter sample's time).

    unsent: sampled (the 100 ms readings), or dense (every reading, the
    levels between them interpolated, every 10 ms). reports: none, or
    reads. ctx: (cut, copies, rate) at a time in place of the seed's. cut:
    whose cut the seed's ctx gives (cut_of).
    keep(o): which lines of class-bearing events stay. read_span(unit,
    link, first, last, bytes) replaces a unit's read span. taken: reads
    stamped by the node task's take. floor_us: read stamps floored to
    it. phase_us: the readings' offset from the 100 ms grid.
    """
    ps = peers(run)
    ix = {p: i for i, p in enumerate(ps)}
    st = stack(run)
    if end_us is None:
        end_us = max(r[0] for r in run["meter"]) * MS
    writes, sends = per_peer(run["writes"]), per_peer(s for s in run["sends"] if s[7])
    probes, reads = per_peer(run["probes"]), per_peer(run["reads"])
    out, nonces = [], 0
    # Lines are sorted by (order, part): a part keeps a write's lines as
    # they come, and a probe beside its write's.
    parts = 0

    def put(order, o):
        nonlocal parts
        out.append((order, parts, o))
        parts += 1

    on_link = {p: place(writes[p], sends.get(p, []), st) for p in ps}
    in_write = {p: held(writes[p], on_link[p][0], probes.get(p, []), st) for p in ps}
    # When each send's first write began, and the sends left out.
    began = {s[1]: w[4] for p in ps for w, (hs, _, _, _) in reversed(list(zip(writes[p], in_write[p]))) for _, s in hs}
    left = {s[1] for p in ps for s in on_link[p][1]}
    # A frame queued in the ms its write began counts as queued first.
    for s in run["sends"]:
        if s[0] not in ix or s[1] in left:
            continue
        size = s[5] + FRAME if s[7] else NOMINAL
        t = min(s[3] * MS, began.get(s[1], s[3] * MS))
        put(t, {"o": "queued", "t": t, "link": ix[s[0]], "bytes": size,
                "class": ("push", "answer")[s[6]], "unit": s[4] // CHUNKS})
        if not s[7]:
            t = max(s[2], s[3]) * MS
            put(t, {"o": "dropped", "t": t, "link": ix[s[0]], "bytes": size})
    unit_reads, base = {}, {}
    for p in ps:
        link = ix[p]
        acks = [q for q in probes.get(p, []) if q[2] is not None]
        base[p] = min((q[2] - q[1] for q in acks), default=0)
        for w, (hs, riding, rest, runner) in zip(writes[p], in_write[p]):
            _, _, size, queued, start, done, _ = w
            took = []
            for q, bytes_too in riding:
                nonces += 1
                if bytes_too:
                    took.append({"o": "taken", "link": link, "bytes": PROBE, "class": "probe", "unit": -1})
                took.append({"o": "probe", "t": q[1], "link": link, "nonce": nonces})
                if q[2] is not None:
                    put(q[2], {"o": "echo", "t": q[2], "link": link, "nonce": nonces})
            if rest > 0:
                kind = "control" if runner else "pad"
                if runner:
                    t = min(queued, start)
                    put(t, {"o": "queued", "t": t, "link": link, "bytes": rest, "class": kind, "unit": -1})
                took.append({"o": "taken", "link": link, "bytes": rest, "class": kind, "unit": -1})
            for n, s in hs:
                took.append({"o": "taken", "link": link, "bytes": n,
                             "class": ("push", "answer")[s[6]], "unit": s[4] // CHUNKS})
            for o in took:
                put(start, {"t": start, **o})
            if done is not None:
                # A page's stamps may put its end before its start.
                t = max(done, start)
                put(t, {"o": "wrote", "t": t, "link": link, "bytes": size, "began": start})
        unit_reads[p] = read_times(reads.get(p, []), link_units(on_link[p][0]), taken)
    for p, t, n in unsent_levels(run, st, writes, ix, unsent):
        put(t, {"o": "unsent", "t": t, "link": ix[p], "bytes": n})
    met = dict(run["met"] or [])
    for p in ps:
        t = min([writes[p][0][3]] + ([met[p]] if p in met else []))
        put(t, {"o": "present", "t": t, "link": ix[p], "present": True})
    if reports != "none":
        for p in ps:
            for t, o in link_reports(run, p, ix[p], unit_reads[p], reads.get(p, []), base[p], end_us, read_span,
                                     floor_us):
                put(t, o)
    at = ctx or ctx_of(run, cut)
    for t in range(phase_us, end_us + 1, TICK_US):
        cut, copies, rate = at(t)
        # A reading at the instant of an observation takes none of it.
        put(t - 1, {"o": "ctx", "t": t, "role": "seed", "cut": cut, "copies": copies, "rate": rate, "elapsed": t})
    out.sort(key=lambda x: (x[0], x[1]))
    yield {"ev": "o", "t": 0, "o": "links", "present": [False] * len(ps)}
    for _, _, o in out:
        if o["o"] != "ctx" and not keep(o):
            continue
        yield {"ev": "o", **o}


def unsent_levels(run, st, writes, ix, how):
    """(peer, t, bytes) of the transport's unsent bytes."""
    flight = st == "str0m"
    samples = [r for r in run["samples"] or [] if r[0] in ix]
    if how == "sampled":
        for peer, t, unsent, unacked, _, cause in samples:
            if cause == 0:
                yield peer, t, unsent + (unacked or 0 if flight else 0)
        return
    # dense: every reading and each write's level before and after it, the
    # levels between interpolated, on a 10 ms grid.
    points = {p: [] for p in ix}
    for peer, t, unsent, unacked, buffered, cause in samples:
        level = buffered if cause else unsent + (unacked or 0 if flight else 0)
        if level is not None:
            points[peer].append((t, 1, level))
    for p, ws in writes.items():
        for w in ws:
            if w[5] is not None and w[6] is not None:
                points[p].append((w[5], 0, w[6]))
                points[p].append((w[5] + 1, 1, w[6] + w[2]))
    for p, xs in points.items():
        if not xs:
            continue
        xs.sort()
        j, t = 0, -(-xs[0][0] // 10_000) * 10_000
        while t <= xs[-1][0]:
            while j + 1 < len(xs) and xs[j + 1][0] <= t:
                j += 1
            a = xs[j]
            level = a[2]
            if j + 1 < len(xs):
                b = xs[j + 1]
                # The bytes a write adds come at once; between, they drain.
                if b[2] < a[2]:
                    level = a[2] + (b[2] - a[2]) * (t - a[0]) / (b[0] - a[0])
            yield p, t, int(level)
            t += 10_000


def link_reports(run, p, link, units, reads, base, end_us, read_span, floor_us):
    """(t, line) of each report of one viewer."""
    read_at = [(r[3], r[2]) for r in reads]
    read_ts = [t for t, _ in read_at]
    cum = [0]
    for _, n in read_at:
        cum.append(cum[-1] + n)
    by_last = sorted((v[1], u) for u, v in units.items())
    if not read_ts:
        return
    phase = (link * 53_000 + 11_000) % STATE_US
    last_report = read_ts[0]
    i, t = 0, phase
    while t <= end_us:
        if t >= read_ts[0]:
            done = []
            while i < len(by_last) and by_last[i][0] <= t:
                u = by_last[i][1]
                first, last, size, fr = units[u]
                if read_span is not None:
                    first, last = read_span(u, link, first, last, size, fr)
                if floor_us:
                    first, last = first // floor_us * floor_us, last // floor_us * floor_us
                    fr = [(a // floor_us * floor_us, n) for a, n in fr]
                done.append([u, first, last, size, [[a, n] for a, n in fr]])
                i += 1
            n = cum[bisect.bisect_right(read_ts, t)] - cum[bisect.bisect_right(read_ts, last_report)]
            yield t + base // 2, {"o": "report", "t": t + base // 2, "link": link, "bytes": n, "from": last_report,
                                  "to": t, "units": done}
            last_report = t
        t += STATE_US


def truth_lines(run, end_us):
    at = truth_of(run)
    for t in range(0, end_us + 1, TICK_US):
        yield {"ev": "truth", "t": t, "cap": at(t)}


def write(run, out, **how):
    """Writes a run's obs.jsonl and truth.jsonl in the directory `out`."""
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    end = how.get("end_us") or max(r[0] for r in run["meter"]) * MS
    with open(out / "obs.jsonl", "w") as f:
        for o in lines(run, **{**how, "end_us": end}):
            f.write(json.dumps(o, separators=(",", ":")) + "\n")
    with open(out / "truth.jsonl", "w") as f:
        for o in truth_lines(run, end):
            f.write(json.dumps(o, separators=(",", ":")) + "\n")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--where", required=True, help="a condition over the lake's jobs")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    picked = jobs(a.where)
    names = [name for _, _, name in picked]
    if len(set(names)) < len(names):
        sys.exit(f"jobs of one name: {sorted(n for n in set(names) if names.count(n) > 1)}")
    left = []
    for k, src, name in picked:
        run = load(k, src)
        write(run, os.path.join(a.out, name))
        counts = tally(run)
        print(os.path.join(a.out, name), json.dumps(counts), flush=True)
        if counts["unplaced"]:
            left.append(f"{name}: {counts['unplaced']} of {counts['sends']}")
    if left:
        sys.exit("sends without a message: " + "; ".join(left))


if __name__ == "__main__":
    main()
