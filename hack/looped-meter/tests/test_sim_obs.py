# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""sim_obs.py over a synthetic seed's rows: a frame's place in a data
channel's messages and across a TCP stream's writes, among its probes and
echoes and with the control it carries (and, of a link's first second in a
sim, testdata/sim_obs/stream.json, where its reader's decoder had it), what
the tally counts of frames out of place, the classes of what a write held, a
unit's read span, the lines' order (a frame queued before it is taken, a probe
beside its own bytes, a reading that takes nothing of its instant), a link's
queued bytes against those taken and dropped, a report's units, bytes and span
at a viewer's STATE, the unsent levels, the copy rate and both cuts, the runs
refused, and the rows RUN reads (over a lake of a few rows). The lines write()
makes of fixture() are testdata/sim_obs's obs.jsonl and truth.jsonl, which
bench::meter::record's tests replay; STRIMS_GOLDEN=update rewrites them.
stream.json is no file it writes: a capture of the link to viewer 5 in
strims-sim's star-7-20 at seed 5002 over TCP (bucket off, no hostile viewers),
run at 22d828bf3 with a patch that logged the viewers' vnic frames.

  python3 hack/looped-meter/tests/test_sim_obs.py
"""

import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import sim_obs as so  # noqa: E402

MS = 1000
GOLDEN = HERE / "testdata" / "sim_obs"
ENV = {"STRIMS_SIM_CHUNK": "4096", "STRIMS_SIM_MUNRO": "32768"}


def send(n, seq, t_ms, size=100, how=0, peer=1, queued=None, written=1):
    return [peer, n, t_ms, t_ms if queued is None else queued, seq, size if written else None, how, written]


def write(off, size, queued, began=None, done=None, unsent=0, peer=1):
    began = queued if began is None else began
    return [peer, off, size, queued, began, began if done is None else done, unsent]


def run(writes, sends, reads=(), probes=(), samples=(), rtc="off",
        meter=((1000, None, 1_000_000, None, None, 1, 0, 0),), windows=(), met=(), relinked=0):
    return {"env": {"STRIMS_SIM_RTC": rtc, **ENV}, "writes": list(writes), "sends": list(sends), "reads": list(reads),
            "probes": list(probes), "samples": list(samples), "met": list(met), "windows": list(windows),
            "meter": [list(m) for m in meter], "relinked": relinked}


def messages(*sizes, t=0, gap=1000, peer=1):
    """Writes of `sizes`, one after another, handed over `gap` µs apart."""
    out, off = [], 0
    for i, n in enumerate(sizes):
        out.append(write(off, n, t + i * gap, peer=peer))
        off += n
    return out


def fixture():
    """A seed's 1 s with two viewers over Chromium's data channels. Viewer 1:
    the handshake, a record, unit 2's push frames, the first with a probe in
    its message and the second with a record, the fourth handed over 0.1 ms
    before its send's ms; an announcement a frame could be taken to be in; an
    answer.
    Viewer 2, met before it was written to: the handshake, an exchange, a
    push of unit 4 written and one dropped, and a write still with the
    transport."""
    def frame(size):
        return size + so.FRAME

    writes, off = [], 0
    for size, queued, began, done in (
            (311, 10_000, 10_000, 10_020), (30, 12_000, 12_000, 12_000),
            (frame(4285) + 9, 250_300, 250_300, 250_310), (frame(4106) + 15, 250_300, 250_312, 250_330),
            (frame(4141), 250_300, 250_331, 250_360), (frame(4106), 251_900, 251_900, 251_910),
            (4700, 252_000, 252_005, 252_030), (frame(4285), 400_200, 400_200, 400_220)):
        writes.append(write(off, size, queued, began, done))
        off += size
    off = 0
    for size, queued, began, done in (
            (311, 60_000, 60_000, 60_010), (295, 70_000, 70_000, 70_010), (frame(4285), 500_400, 500_410, 500_440),
            (20, 990_000, 990_000, None)):
        writes.append([2, off, size, queued, began, done, 7])
        off += size
    # Unit 2's chunks 16 to 18 and 19, its 20 as an answer, unit 4's chunk 32
    # to viewer 2 and its 33, which is dropped.
    sends = [send(0, 16, 250, 4285), send(1, 17, 250, 4106), send(2, 18, 250, 4141), send(3, 19, 252, 4106, queued=251),
             send(4, 20, 400, 4285, how=1, queued=390), send(5, 32, 500, 4285, peer=2),
             send(6, 33, 640, peer=2, queued=501, written=0)]
    ends = [w[1] + w[2] for w in writes if w[0] == 1]
    reads = [[1, 0, ends[1], 45_000, 45_100]]
    reads += [[1, a, z - a, 300_000 + 5_000 * i, 300_100 + 5_000 * i]
              for i, (a, z) in enumerate(zip(ends[1:], ends[2:]))]
    reads += [[2, 0, 606, 100_000, 100_100], [2, 606, 3000, 560_000, 560_100], [2, 3606, 1292, 565_000, None]]
    probes = [[1, 250_000, 291_000, 39], [1, 400_000, None, ends[6] - 311], [2, 500_000, 531_000, 295],
              [2, 505_000, 999_000, 4596]]
    samples = [[1, 100_000, 0, 0, None, 0], [2, 100_000, 0, 0, None, 0], [1, 250_400, None, None, 900, 1],
               [1, 300_000, 4000, 8000, None, 0], [2, 600_000, 1200, 0, None, 0], [1, 640_000, None, None, 300, 2]]
    windows = [[210, 2, 0, None, 0, 0], [600, 3, 8, 1_500_000, 0, 1], [800, 2, 5, 900_000, 1, 1]]
    meter = [[400, None, 1_250_000, None, None, 1, 0, 0], [1000, 900_000, 1_000_000, 800_000, 5, 2, 1, 9]]
    return run(writes, sends, reads, probes, samples, "chromium", meter, windows, met=[[1, 45_000], [2, 55_000]])


class Placing(unittest.TestCase):
    def of(self, writes, sends, st="chromium"):
        placed, left = so.place(writes, sends, st)
        return [(a, z, s[1]) for a, z, s in placed], [s[1] for s in left]

    def test_a_data_channels_message_holds_its_frame_at_its_end(self):
        writes = [write(0, 107, 5000), write(107, 30, 6000), write(137, 116, 7000)]
        placed, left = so.place(writes, [send(0, 0, 5), send(1, 1, 7)], "str0m")
        self.assertEqual([(a, z) for a, z, _ in placed], [(0, 107), (146, 253)])
        self.assertEqual([[n for n, _ in p] for p in so.pieces(writes, placed)], [[107], [], [107]])
        self.assertEqual(left, [])

    def test_a_longer_message_before_a_frames_own_holds_none(self):
        # 993 bytes longer than the frame (an announcement's, its frame's
        # own message after it): within SPARE, the frame's own is nearer.
        writes = messages(1100, 107, 107)
        self.assertEqual(self.of(writes, [send(0, 0, 0), send(1, 1, 0)]), ([(1100, 1207, 0), (1207, 1314, 1)], []))

    def test_frames_of_one_size_each_keep_to_their_own_message(self):
        # A message a frame would fit in, ahead of a run of frames: none of
        # the run moves up into it.
        writes = messages(4400, 4292, 4113, 4148, 4113)
        sends = [send(i, i, 0, n) for i, n in enumerate((4285, 4106, 4141, 4106))]
        self.assertEqual([p[:2] for p in self.of(writes, sends)[0]],
                         [(4400, 8692), (8692, 12805), (12805, 16953), (16953, 21066)])

    def test_a_message_spare_bytes_over_its_frame_holds_none(self):
        for over, held in ((999, 1), (1000, 0)):
            placed, left = self.of(messages(107 + over), [send(0, 0, 0)])
            self.assertEqual((len(placed), len(left)), (held, 1 - held))
            # Beside a longer frame, whose messages may be as long.
            placed, left = self.of(messages(107 + over, 4292), [send(0, 0, 0), send(1, 1, 0, 4285)])
            self.assertEqual((len(placed), len(left)), (1 + held, 1 - held))

    def test_a_send_whose_message_is_missing_is_left_out(self):
        writes = messages(107, 207)
        sends = [send(0, 0, 0), send(1, 1, 0, 150), send(2, 2, 0, 200)]
        self.assertEqual(self.of(writes, sends), ([(0, 107, 0), (107, 314, 2)], [1]))
        self.assertEqual(self.of([], sends), ([], [0, 1, 2]))
        self.assertEqual(self.of(writes, []), ([], []))

    def test_of_two_messages_as_good_the_earlier_is_taken(self):
        self.assertEqual(self.of(messages(107, 107, 107), [send(0, 0, 0)]), ([(0, 107, 0)], []))
        self.assertEqual(self.of(messages(107, 107, 107), [send(0, 0, 0), send(1, 1, 0)]),
                         ([(0, 107, 0), (107, 214, 1)], []))

    def test_a_message_longer_than_vnics_holds_none(self):
        frame = 4285 + so.FRAME
        for size, held in ((4608, 1), (4609, 0)):
            placed, left = self.of(messages(size), [send(0, 0, 0, frame - so.FRAME)])
            self.assertEqual((len(placed), len(left)), (held, 1 - held), size)

    def test_many_sends_left_out_are_all_found(self):
        sends = [send(i, i, 0, 100 if i % 2 else 300) for i in range(60)]
        placed, left = self.of(messages(*[107] * 30), sends)
        self.assertEqual([n for _, _, n in placed], list(range(1, 60, 2)))
        self.assertEqual(left, list(range(0, 60, 2)))

    def test_a_message_handed_over_before_a_sends_ms_holds_it_only_by_chromiums_stamps(self):
        for st, early, held in (("chromium", 250, 1), ("chromium", 251, 0), ("str0m", 1, 0), ("firefox", 0, 1)):
            placed, _ = self.of([write(0, 107, 5000 - early)], [send(0, 0, 5)], st)
            self.assertEqual(len(placed), held, (st, early))

    def test_a_message_holds_one_frame(self):
        placed, left = self.of(messages(214), [send(0, 0, 0), send(1, 1, 0)])
        self.assertEqual((len(placed), len(left)), (1, 1))

    def test_a_streams_frames_run_on_and_cut_at_its_writes(self):
        writes = [write(0, so.WRITE, 5000), write(so.WRITE, 4151, 5000)]
        sends = [send(i, i, 5, 4100) for i in range(5)]
        placed, left = so.place(writes, sends, "tcp")
        self.assertEqual([(a, z) for a, z, _ in placed], [(4107 * i, 4107 * (i + 1)) for i in range(5)])
        self.assertEqual([[(n, x[1]) for n, x in p] for p in so.pieces(writes, placed)],
                         [[(4107, 0), (4107, 1), (4107, 2), (4063, 3)], [(44, 3), (4107, 4)]])
        self.assertEqual(left, [])

    def test_an_idle_streams_frame_starts_at_the_write_handed_over_with_it(self):
        writes = [write(0, 107, 5000), write(107, 40, 6000), write(147, 107, 9000)]
        placed, _ = so.place(writes, [send(0, 0, 5), send(1, 1, 9)], "tcp")
        self.assertEqual([(a, z) for a, z, _ in placed], [(0, 107), (147, 254)])


def stream(*batches):
    """A stream's writes: the handshake's, then each batch (its bytes, handed
    over at once) cut into writes as vnic's are."""
    out, off, t = [write(0, 367, 1000)], 367, 5000
    for size in batches:
        while size:
            n = min(size, so.WRITE)
            out.append(write(off, n, t))
            off, size = off + n, size - n
        t += 1000
    return out


def probe(written, sent=5000, acked=None):
    return [1, sent, acked, written]


class Streams(unittest.TestCase):
    """The frames of a stream whose handshake is 367 bytes, its sends'
    frames of 107 but where they are said to be longer."""

    def of(self, writes, sends, probes=()):
        placed, left = so.place(writes, sends, "tcp", probes)
        self.assertEqual(left, [])
        return [(a - 367, z - 367) for a, z, _ in placed]

    def rest(self, writes, sends, probes=()):
        placed, _ = so.place(writes, sends, "tcp", probes)
        return [([n for n, _ in hs], [c for _, c in counted], rest)
                for hs, counted, rest, _ in so.held(writes, placed, probes, "tcp")][1:]

    def test_a_probe_ahead_of_a_batch_is_ahead_of_its_frames(self):
        writes, sends = stream(9 + 214), [send(0, 0, 5), send(1, 8, 5)]
        self.assertEqual(self.of(writes, sends, [probe(9)]), [(9, 116), (116, 223)])
        self.assertEqual(self.rest(writes, sends, [probe(9)]), [([107, 107], [True], 0)])

    def test_a_probe_with_an_echo_is_ahead_too(self):
        self.assertEqual(self.of(stream(14 + 107), [send(0, 0, 5)], [probe(14)]), [(14, 121)])

    def test_a_probe_behind_a_frame_or_between_two_is_there(self):
        sends = [send(0, 0, 5), send(1, 1, 5)]
        self.assertEqual(self.of(stream(223), sends, [probe(223)]), [(0, 107), (107, 214)])
        self.assertEqual(self.of(stream(223), sends, [probe(116)]), [(0, 107), (116, 223)])

    def test_the_control_ahead_of_a_frames_data_is_in_the_frame(self):
        # A HAVE's payload of 6 bytes, between the first frame's header and
        # its data: the frame is 6 longer and those after it 6 later.
        writes, sends = stream(6 + 214), [send(0, 0, 5), send(1, 8, 5)]
        self.assertEqual(self.of(writes, sends), [(0, 113), (113, 220)])
        self.assertEqual(self.rest(writes, sends), [([107, 107], [], 6)])
        placed, _ = so.place(writes, sends, "tcp")
        self.assertEqual(so.link_units(placed), {0: [(367, 480, 107)], 1: [(480, 587, 107)]})

    def test_a_probe_and_then_control_are_each_where_they_are(self):
        writes, sends = stream(9 + 6 + 214), [send(0, 0, 5), send(1, 1, 5)]
        self.assertEqual(self.of(writes, sends, [probe(9)]), [(9, 122), (122, 229)])
        self.assertEqual(self.rest(writes, sends, [probe(9)]), [([107, 107], [True], 6)])

    def test_an_echos_frame_is_ahead_of_the_first(self):
        self.assertEqual(self.of(stream(9 + 107), [send(0, 0, 5)]), [(9, 116)])

    def test_the_control_of_a_batch_moves_none_of_the_next_stretchs_frames(self):
        # Two groups of four frames handed over at once, the first with a
        # probe and a HAVE: the second begins past the first's short write.
        sends = [send(i, i, 5, 4105) for i in range(8)]
        frames = 4 * 4112
        writes = [write(0, 367, 1000), write(367, so.WRITE, 5000), write(367 + so.WRITE, 15 + frames - so.WRITE, 5000)]
        off = 367 + 15 + frames
        writes += [write(off, so.WRITE, 5000), write(off + so.WRITE, frames - so.WRITE, 5000)]
        want = [(9, 4127)] + [(15 + 4112 * i, 15 + 4112 * (i + 1)) for i in range(1, 8)]
        self.assertEqual(self.of(writes, sends, [probe(9)]), want)

    def test_control_cut_by_a_write_is_in_neither_piece(self):
        # The second frame's header and 2 bytes of its control end a write.
        long = so.WRITE - 15
        writes, sends = stream(so.WRITE + 107), [send(0, 0, 5, long - so.FRAME), send(1, 8, 5)]
        probes = [probe(so.WRITE - 6)]
        self.assertEqual(self.of(writes, sends, probes), [(0, long), (so.WRITE - 6, so.WRITE + 107)])
        self.assertEqual(self.rest(writes, sends, probes), [([long, 4], [True], 2), ([103], [], 4)])

    def test_a_probe_rides_in_the_write_that_holds_its_frames_end(self):
        # A stretch's last bytes, in the write behind a full one.
        size = so.WRITE + 100
        writes, probes = stream(size), [probe(size)]
        self.assertEqual(so.stream_rides(writes, probes), {2: probes})
        sends = [send(0, 0, 5, size - so.PROBE - so.FRAME)]
        self.assertEqual(self.rest(writes, sends, probes), [([so.WRITE], [], 0), ([91], [True], 0)])
        # One whose bytes the link never took rides in none.
        self.assertEqual(so.stream_rides(writes, [probe(size + 1)]), {})

    def test_the_stretches_end_where_frames_are_known_to_meet(self):
        writes = [write(0, 367, 1000), write(367, so.WRITE, 5000), write(367 + so.WRITE, 50, 6000),
                  write(417 + so.WRITE, so.WRITE, 7000)]
        self.assertEqual(so.stretches(writes, [probe(9), probe(so.WRITE + 50), probe(3 * so.WRITE)]),
                         [(0, 367, False, 1000), (367, 376, True, 5000), (376, 417 + so.WRITE, True, 6000)])
        self.assertEqual(so.stretches([], []), [])

    def test_a_frame_written_after_a_stretchs_hand_over_is_not_in_it(self):
        # It would fit in the control written before it.
        self.assertEqual(self.of(stream(150, 107), [send(0, 0, 6)]), [(150, 257)])

    def test_the_frames_past_the_last_stretch_run_on(self):
        # The log ends in a full write, which cuts the fourth frame; the
        # link took none of the fifth's bytes.
        writes = stream(so.WRITE)
        sends = [send(i, i, 5, 4100 + 100 * (i == 3)) for i in range(4)] + [send(4, 4, 9)]
        self.assertEqual(self.of(writes, sends),
                         [(0, 4107), (4107, 8214), (8214, 12321), (12321, 16528), (16528, 16635)])
        self.assertEqual(so.place([], sends[:1], "tcp"), ([(0, 4107, sends[0])], []))

    def test_a_frame_past_the_last_stretch_starts_at_its_write_or_behind_the_one_before(self):
        # Two full writes end the log, the second handed over with the second
        # send. Control the first frame carries may leave the first write's
        # last bytes over, or cut into the second.
        writes = [write(0, 367, 1000), write(367, so.WRITE, 5000), write(367 + so.WRITE, so.WRITE, 6000)]
        for first, second in ((so.WRITE - 6, so.WRITE), (so.WRITE, so.WRITE), (so.WRITE + 50, so.WRITE + 50)):
            sends = [send(0, 0, 5, first - so.FRAME), send(1, 8, 6)]
            self.assertEqual(self.of(writes, sends), [(0, first), (second, second + 107)])

    def test_a_send_a_stretch_has_no_room_for_is_left_out(self):
        # More than control is over, and the send's frame doesn't fit in it:
        # the log isn't of vnic's frames.
        writes, sends = stream(300, 107), [send(0, 0, 5, 400), send(1, 1, 6)]
        placed, left = so.place(writes, sends, "tcp")
        self.assertEqual(([(a, z, s[1]) for a, z, s in placed], left), ([(667, 774, 1)], sends[:1]))
        self.assertEqual(so.tally(run(writes, sends))["unplaced"], 1)

    def test_a_units_span_starts_where_its_first_frame_does(self):
        # A frame of unit 0 with control, then unit 1's in a write of its own
        # handed over with it: the reads meet where the writes do, so a byte
        # early would be the read before.
        writes = [write(0, 367, 1000), write(367, 113, 5000), write(480, 214, 5000)]
        sends = [send(0, 0, 5), send(1, 8, 5), send(2, 9, 5)]
        reads = [[1, 0, 367, 8000, 8000], [1, 367, 113, 20_000, 20_000], [1, 480, 107, 30_000, 30_000],
                 [1, 587, 107, 31_000, 31_000]]
        r = run(writes, sends, reads)
        (rep,) = [o for o in so.lines(r, end_us=300_000) if o["o"] == "report" and o["units"]]
        self.assertEqual([u[:4] for u in rep["units"]], [[0, 20_000, 20_000, 107], [1, 30_000, 31_000, 214]])
        taken = [(o["class"], o["bytes"]) for o in so.lines(r, end_us=300_000) if o["o"] == "taken"]
        self.assertEqual(taken, [("pad", 367), ("control", 6), ("push", 107), ("push", 107), ("push", 107)])

    def test_the_lines_and_the_tally_place_the_frames_among_the_probes(self):
        # A probe between the two frames, not an echo ahead of them.
        sends = [send(0, 0, 5), send(1, 8, 5)]
        reads = [[1, 0, 367, 8000, 8000], [1, 367, 107, 20_000, 20_000], [1, 474, 9, 25_000, 25_000],
                 [1, 483, 107, 30_000, 30_000]]
        r = run(stream(223), sends, reads, [probe(116)])
        (rep,) = [o for o in so.lines(r, end_us=300_000) if o["o"] == "report" and o["units"]]
        self.assertEqual([u[:3] for u in rep["units"]], [[0, 20_000, 20_000], [1, 30_000, 30_000]])
        # One behind a frame that a full write cuts: its bytes are the second
        # write's, and none is control.
        size = so.WRITE + 20
        sends = [send(0, 0, 5, size - so.FRAME), send(1, 8, 5)]
        got = so.tally(run(stream(size + 9 + 107), sends, probes=[probe(size + 9)]))
        self.assertEqual((got["control_bytes"], got["runner_bytes"]), (0, size + 107))

    def test_the_frames_of_a_sims_link_are_where_its_readers_decoder_had_them(self):
        # testdata/sim_obs/stream.json: the first second or so of the link, its
        # rows as RUN has them, and the places of the data's frames in the
        # viewer's vnic decoder (at, bytes).
        cap = json.loads((GOLDEN / "stream.json").read_text())
        placed, left = so.place(cap["writes"], cap["sends"], "tcp", cap["probes"])
        self.assertEqual(left, [])
        self.assertEqual([[a, z - a] for a, z, _ in placed], cap["frames"])
        self.assertIn(6, {n - so.frame(s) for s, (_, n) in zip(cap["sends"], cap["frames"])})
        units = {}
        for s, (at, n) in zip(cap["sends"], cap["frames"]):
            if s[6] == 0:
                units.setdefault(s[4] // so.CHUNKS, []).append((at, at + n, so.frame(s)))
        self.assertEqual(so.link_units(placed), units)
        self.assertEqual(len(so.read_times(cap["reads"], units)), 8)
        # Every byte but the frames' own, the handshake and the probes is
        # control, and each probe's frame is in the write it ends in.
        rows = so.held(cap["writes"], placed, cap["probes"], "tcp")
        self.assertEqual([c for _, counted, _, _ in rows for _, c in counted], [True] * len(cap["probes"]))
        control = sum(rest for _, _, rest, _ in rows[1:])
        self.assertEqual(control, sum(w[2] for w in cap["writes"][1:]) - so.PROBE * len(cap["probes"])
                         - sum(so.frame(s) for s in cap["sends"]))
        self.assertEqual(so.misplaced(cap["writes"], placed, cap["probes"], "tcp"),
                         {"past_end": 0, "over": 0, "misfit": 0, "most_over": 160})


def swap(xs, i, x):
    return [*xs[:i], x, *xs[i + 1:]]


class Misplaced(unittest.TestCase):
    """What a link's writes say against its frames' places."""

    def of(self, writes, sends, probes=(), st="tcp"):
        placed, _ = so.place(writes, sends, st, probes)
        got = so.misplaced(writes, placed, probes, st)
        return [got[k] for k in so.WRONG]

    def test_the_counts_are_0_where_the_places_hold(self):
        sends = [send(0, 0, 5), send(1, 8, 5)]
        for writes, probes in ((stream(214), ()), (stream(6 + 214), ()), (stream(9 + 6 + 214), [probe(9)]),
                               (stream(107, 107), ()), (stream(40, 214, 30), ()), (stream(9, 214), [probe(9)])):
            self.assertEqual(self.of(writes, sends, probes), [0, 0, 0])
        self.assertEqual(self.of(messages(311, 107 + so.CONTROL + 1, 107), sends, st="str0m"), [0, 0, 0])
        self.assertEqual(self.of([], []), [0, 0, 0])
        self.assertEqual(self.of(stream(), []), [0, 0, 0])

    def test_a_frame_past_the_last_write_is_past_the_end(self):
        sends = [send(0, 0, 5), send(1, 8, 5)]
        self.assertEqual(self.of(stream(107), sends), [1, 0, 0])
        self.assertEqual(self.of([], sends), [2, 0, 0])
        self.assertEqual(self.of(stream(107), [send(i, i, 5) for i in range(6)]), [5, 0, 0])
        # One the last write cuts is, at any of its bytes; what it has of it is its frame's.
        for size, n in ((so.WRITE - 107, 0), (so.WRITE - 106, 1), (so.WRITE - 1, 1), (so.WRITE, 1)):
            self.assertEqual(self.of(stream(so.WRITE), [send(0, 0, 5, size - so.FRAME), send(1, 8, 5)]), [n, 0, 0], size)

    def test_a_stretch_with_more_than_control_over_counts_whether_or_not_a_send_is_due(self):
        for n in (so.CONTROL, so.CONTROL + 1):
            over = int(n > so.CONTROL)
            self.assertEqual(self.of(stream(n), []), [0, over, 0])
            self.assertEqual(self.of(stream(107 + n), [send(0, 0, 5)]), [0, over, 0])
            self.assertEqual(self.of(stream(107 + n + 9), [send(0, 0, 5)], [probe(107 + n + 9)]), [0, over, 0])
            # The next send's due, which is left out, or comes later.
            for ms in (5, 6):
                self.assertEqual(self.of(stream(107 + n, 407), [send(0, 0, 5), send(1, 8, ms, 400)]), [0, over, 0])
        # The handshake is none's, and the bytes past the last stretch are a stretch's.
        self.assertEqual(self.of([write(0, so.CONTROL + 1, 1000)], []), [0, 0, 0])
        self.assertEqual(self.of(stream(so.WRITE), [send(0, 0, 5)]), [0, 1, 0])
        self.assertEqual(self.of(stream(so.WRITE), []), [0, 1, 0])
        self.assertEqual(self.of(stream(so.WRITE), [send(0, 0, 5, so.WRITE - so.FRAME - 6)]), [0, 0, 0])

    def test_frames_that_arent_of_the_writes_lengths_are_misfits(self):
        # Of one to three frames a byte longer than their sends say.
        for n, misfit in ((1, 1), (2, 1), (3, 1), (4, 0)):
            self.assertEqual(self.of(stream(107 + n), [send(0, 0, 5)]), [0, 0, misfit])
            self.assertEqual(self.of(stream(n), []), [0, 0, misfit])
        # A write that is missing in a frame, or is there twice.
        sends = [send(0, 0, 5, 300 - so.FRAME)]
        whole = [write(0, 367, 1000), write(367, so.WRITE, 5000), write(367 + so.WRITE, 100, 5000)]
        long = [send(0, 0, 5, so.WRITE + 100 - so.FRAME)]
        self.assertEqual(self.of(whole, long), [0, 0, 0])
        self.assertEqual(self.of([whole[0], whole[2]], long)[2], 1)
        self.assertEqual(self.of([*whole, whole[2]], long)[2], 1)
        # A probe's frame a stretch is too short for.
        self.assertEqual(self.of(stream(300, 100), sends, [probe(305)])[2], 1)
        self.assertEqual(self.of(stream(300, 100), sends, [probe(309)])[2], 0)

    def test_frames_over_one_another_or_a_stretchs_end_are_misfits(self):
        writes, a, b = stream(214, 107), send(0, 0, 5), send(1, 8, 5)
        for places, misfit in (([(367, 474, a), (474, 581, b)], 0), ([(367, 474, a), (473, 580, b)], 1),
                               ([(367, 474, a), (480, 587, b)], 1)):
            self.assertEqual(so.misplaced(writes, places, [], "tcp")["misfit"], misfit, places)
        # A probe's end is one too, and a data channel has none.
        self.assertEqual(so.misplaced(stream(321), [(367, 474, a), (474, 581, b)], [probe(150)], "tcp")["misfit"], 1)
        self.assertEqual(so.misplaced(writes, [(367, 474, a), (480, 587, b)], [], "str0m")["misfit"], 0)

    def test_a_fault_of_a_sims_rows_is_counted_wherever_it_lies(self):
        # In stream.json's rows a send's ms one later than its frame's hand-over
        # (76 of the 80 frames out of place at the worst), and a send too few or
        # too many: each is counted, and an earlier ms moves nothing.
        cap = json.loads((GOLDEN / "stream.json").read_text())
        true = {s[1]: (at, at + n) for s, (at, n) in zip(cap["sends"], cap["frames"])}

        def of(sends):
            placed, left = so.place(cap["writes"], sends, "tcp", cap["probes"])
            got = so.misplaced(cap["writes"], placed, cap["probes"], "tcp")
            return sum(true.get(s[1]) != (a, z) for a, z, s in placed), len(left) + sum(got[k] for k in so.WRONG)

        sends, worst = cap["sends"], 0
        for i, s in enumerate(sends):
            out, counted = of(swap(sends, i, [*s[:2], s[2] + 1, *s[3:]]))
            worst = max(worst, out)
            self.assertTrue(out and counted, (i, out, counted))
            self.assertEqual(of(swap(sends, i, [*s[:2], s[2] - 1, *s[3:]])), (0, 0), i)
            self.assertTrue(of(sends[:i] + sends[i + 1:])[1], i)
            self.assertTrue(of([*sends[:i], [s[0], 10_000, *s[2:]], *sends[i:]])[1], i)
        self.assertEqual(worst, 76)

    def test_the_tally_sums_the_links_and_has_the_most_over(self):
        two = [[2, *w[1:]] for w in stream(150, 300)]
        sends = [send(0, 0, 5), send(1, 8, 5), send(2, 8, 5, peer=2)]
        got = so.tally(run(stream(107, 30) + two, sends))
        # Viewer 1's second send is past its 30 bytes of control; of viewer
        # 2's 300 no frame's are.
        self.assertEqual([got[k] for k in (*so.WRONG, "most_over", "unplaced")], [1, 1, 0, 300, 0])
        self.assertEqual(so.wrong(got), ["1 sends past their link's last write", "1 stretches with over 256 bytes of no frame"])
        self.assertEqual(so.wrong({"past_end": 0, "over": 0, "misfit": 2}), ["2 frames or stretches that aren't of the writes' lengths"])
        self.assertEqual(so.wrong(so.tally(fixture())), [])
        # Its data channels' links have no stretch.
        self.assertEqual(so.tally(fixture())["most_over"], 0)
        # The most of any link, the probes' bytes not over.
        two = [[2, *w[1:]] for w in stream(30)]
        self.assertEqual(so.tally(run(stream(40) + two, []))["most_over"], 40)
        self.assertEqual(so.tally(run(stream(9 + 107), [send(0, 0, 5)], probes=[probe(9)]))["most_over"], 0)

    def test_a_send_to_a_viewer_nothing_was_written_to_is_unplaced(self):
        got = so.tally(run(stream(107), [send(0, 0, 5), send(1, 8, 5, peer=2), send(2, 8, 5, peer=2, written=0)]))
        self.assertEqual((got["sends"], got["unplaced"], so.wrong(got)), (2, 1, []))

    def test_a_streams_probe_without_its_bytes_written_is_refused(self):
        writes, sends, q = stream(116), [send(0, 0, 5)], probe(None, sent=4000)
        why = r"^path_probes.written is NULL for the probe to 1 at 4000 µs"
        for how in (lambda: so.place(writes, sends, "tcp", [q]), lambda: so.tally(run(writes, sends, probes=[q])),
                    lambda: so.check(run(writes, sends, probes=[probe(9), q]))):
            with self.assertRaisesRegex(ValueError, why):
                how()
        # A data channel's lines read none.
        so.check(run(messages(116), sends, probes=[q], rtc="str0m"))
        so.tally(run(messages(116), sends, probes=[q], rtc="str0m"))
        so.check({**run(writes, sends), "probes": None})


class Classes(unittest.TestCase):
    def rest(self, writes, sends=(), probes=(), st="chromium"):
        placed, _ = so.place(writes, list(sends), st)
        return [(rest, runner) for _, _, rest, runner in so.held(writes, placed, list(probes), st)]

    def test_a_data_channels_rest_past_the_runners_is_not_its_own(self):
        n = so.CONTROL
        self.assertEqual(self.rest(messages(n, n + 1, 8352)), [(n, True), (n + 1, False), (8352, False)])

    def test_a_rest_beside_a_frame_is_classed_as_one_alone(self):
        writes = messages(107 + 15, 107 + 295)
        self.assertEqual(self.rest(writes, [send(0, 0, 0), send(1, 1, 0)]), [(15, True), (295, False)])

    def test_a_streams_first_write_alone_is_the_handshake(self):
        writes = messages(367, 367, 12_000)
        self.assertEqual(self.rest(writes, st="tcp"), [(367, False), (367, True), (12_000, True)])
        self.assertEqual(self.rest(messages(87), st="tcp"), [(87, True)])

    def test_the_probes_are_not_the_rest(self):
        self.assertEqual(self.rest(messages(so.CONTROL + 9), probes=[[1, 0, None]]), [(so.CONTROL, True)])

    def test_a_message_too_short_for_a_probe_keeps_its_bytes(self):
        ((_, riding, rest, _),) = so.held(messages(8), [], [[1, 0, None]], "chromium")
        self.assertEqual((riding, rest), ([([1, 0, None], False)], 8))

    def test_a_probe_rides_in_the_first_write_handed_over_at_or_after_it(self):
        writes = messages(20, 20, 20)
        got = so.probe_rides(writes, [[1, 0, 1], [1, 1000, 2], [1, 1001, 3], [1, 2001, 4]])
        self.assertEqual({j: [q[2] for q in qs] for j, qs in got.items()}, {0: [1], 1: [2], 2: [3]})

    def test_the_tally_counts_sends_and_what_the_writes_held(self):
        self.assertEqual(so.tally(fixture()),
                         {"sends": 6, "unplaced": 0, "past_end": 0, "over": 0, "misfit": 0, "most_over": 0,
                          "control_writes": 3, "control_bytes": 30 + 15 + 11,
                          "other_writes": 4, "other_bytes": 311 + 4700 + 311 + 295,
                          "runner_bytes": 30 + 15 + 11 + 3 * 4292 + 2 * 4113 + 4148, "channel_bytes": 9})
        r = run(messages(107), [send(0, 0, 0), send(1, 1, 0), send(2, 2, 0, written=0)], rtc="str0m")
        self.assertEqual((so.tally(r)["sends"], so.tally(r)["unplaced"]), (2, 1))
        # The latest of the node's counters, what isn't the runner's beside them.
        r = run(messages(8352, 107), [send(0, 0, 0)], rtc="str0m",
                meter=((1000, None, None, None, None, 1, 0, 60), (2000, None, None, None, None, 1, 0, 95)))
        self.assertEqual({k: so.tally(r)[k] for k in ("runner_bytes", "channel_bytes", "other_bytes")},
                         {"runner_bytes": 107, "channel_bytes": 95, "other_bytes": 8352})
        r["meter"] = []
        self.assertEqual(so.tally(r)["channel_bytes"], 0)


class Reading(unittest.TestCase):
    def test_a_units_span_is_its_first_frames_read_to_its_last_frames(self):
        units = {3: [(0, 107, 107), (107, 214, 107)]}
        reads = [[1, 0, 60, 10_000, 10_000], [1, 60, 60, 11_000, 11_000], [1, 120, 200, 14_000, 14_500]]
        first, last, size, fr = so.read_times(reads, units)[3]
        self.assertEqual((first, last, size), (10_000, 14_000, 214))
        self.assertEqual(fr, [(11_000, 107), (14_000, 107)])
        self.assertEqual(so.read_times(reads, units, taken=True)[3][1], 14_500)

    def test_a_unit_with_a_frame_unread_is_left_out(self):
        self.assertEqual(so.read_times([[1, 0, 60, 10, 10]], {0: [(0, 107, 107)]}), {})

    def test_a_unit_cut_off_is_left_out_whatever_of_it_was_read(self):
        # Its first frame was read and its second cut by the last read's end;
        # the unit before it was read whole.
        reads = [[1, 0, 107, 10, 11], [1, 107, 107, 20, 21], [1, 214, 100, 30, 31]]
        units = {0: [(0, 107, 107)], 1: [(107, 214, 107), (214, 321, 107)]}
        self.assertEqual(list(so.read_times(reads, units)), [0])
        # Read whole, but a take of one read never came: not by the takes.
        reads[2] = [1, 214, 107, 30, None]
        self.assertEqual(so.read_times(reads, units)[1], (20, 30, 214, [(20, 107), (30, 107)]))
        self.assertEqual(list(so.read_times(reads, units, taken=True)), [0])

    def test_only_pushes_are_units(self):
        placed = [(0, 10, send(0, 0, 0)), (10, 20, send(1, 8, 0, how=1)), (20, 30, send(2, 7, 0)),
                  (30, 40, send(3, 8, 0))]
        self.assertEqual(so.link_units(placed), {0: [(0, 10, 107), (20, 30, 107)], 1: [(30, 40, 107)]})


class Lines(unittest.TestCase):
    def setUp(self):
        # Two frames of unit 0 to one viewer in a message each, a probe
        # ahead of the first, its echo a round trip of 30 ms later.
        self.run = run(
            writes=[write(0, 116, 20_000, done=20_050, peer=1), write(116, 107, 20_100, peer=1)],
            sends=[send(0, 0, 20), send(1, 1, 20)],
            reads=[[1, 0, 116, 35_000, 35_000], [1, 116, 107, 50_000, 50_000]],
            probes=[[1, 20_000, 50_000]],
            samples=[[1, 100_000, 5, 0, None, 0], [1, 120_000, None, None, 40, 1]],
            rtc="chromium")

    def of(self, **how):
        return list(so.lines(self.run, end_us=400_000, **how))

    def test_a_push_is_queued_before_it_is_taken_and_its_probe_rides_ahead(self):
        got = [(o["o"], o.get("class"), o["bytes"]) for o in self.of() if o["o"] in ("queued", "taken") and o["t"] <= 20_100]
        self.assertEqual(got[0], ("queued", "push", 107))
        self.assertEqual([g for g in got if g[0] == "taken"],
                         [("taken", "probe", 9), ("taken", "push", 107), ("taken", "push", 107)])
        kinds = [o["o"] for o in self.of() if o["t"] in (20_000, 20_050)]
        self.assertLess(kinds.index("probe"), kinds.index("wrote"))

    def test_the_readings_take_nothing_of_their_own_instant(self):
        ctx = {o["t"]: i for i, o in enumerate(self.of()) if o["o"] == "ctx"}
        at = {o["t"]: i for i, o in enumerate(self.of()) if o["o"] == "unsent"}
        self.assertLess(ctx[100_000], at[100_000])
        self.assertLess(at[100_000], ctx[200_000])

    def test_a_viewers_report_carries_its_units_read_span(self):
        (r,) = [o for o in self.of() if o["o"] == "report" and o["units"]]
        unit, first, last, size, frames = r["units"][0]
        self.assertEqual((unit, first, last, size), (0, 35_000, 50_000, 214))
        self.assertEqual(r["t"], 261_000 + 15_000)
        self.assertEqual(frames, [[35_000, 107], [50_000, 107]])

    def test_a_span_floors_and_replaces(self):
        r = [o for o in self.of(floor_us=MS * 10) if o["o"] == "report" and o["units"]][0]
        self.assertEqual(r["units"][0][1:3], [30_000, 50_000])
        r = [o for o in self.of(read_span=lambda u, l, a, z, n, f: (a, a + 1)) if o["o"] == "report" and o["units"]][0]
        self.assertEqual(r["units"][0][1:3], [35_000, 35_001])

    def test_the_probe_is_at_its_own_time_and_the_echo_at_its(self):
        o = {x["o"]: x for x in self.of() if x["o"] in ("probe", "echo")}
        self.assertEqual((o["probe"]["t"], o["echo"]["t"]), (20_000, 50_000))
        self.assertEqual(o["probe"]["nonce"], o["echo"]["nonce"])

    def test_a_filter_takes_only_what_it_keeps(self):
        got = self.of(keep=lambda o: o.get("class") != "push")
        self.assertFalse([o for o in got if o.get("class") == "push"])
        self.assertTrue([o for o in got if o["o"] == "ctx"])

    def test_the_unsent_levels(self):
        got = [(o["t"], o["bytes"]) for o in self.of() if o["o"] == "unsent"]
        self.assertEqual(got, [(100_000, 5)])
        # dense: the writes' levels (100 bytes unsent after each), then the
        # sampled readings' 5, then the 40 of a check
        dense = {o["t"]: o["bytes"] for o in self.of(unsent="dense") if o["o"] == "unsent"}
        self.assertEqual(dense[100_000], 5)
        self.assertEqual(dense[110_000], 5)
        self.assertEqual(max(dense), 120_000)
        self.assertGreater(dense[30_000], dense[60_000])


    def test_the_times_and_bytes_of_what_is_written(self):
        got = [o for o in self.of() if o["o"] == "wrote"]
        self.assertEqual([(o["t"], o["bytes"], o["began"]) for o in got],
                         [(20_050, 116, 20_000), (20_100, 107, 20_100)])
        self.assertEqual(next(self.of().__iter__())["present"], [False])
        self.assertEqual([(o["t"], o["present"]) for o in self.of() if o["o"] == "present"], [(20_000, True)])


class Seed(unittest.TestCase):
    """The lines of fixture()."""

    def setUp(self):
        self.run = fixture()

    def of(self, o, link, **how):
        return [x for x in so.lines(self.run, **how) if x["o"] == o and x.get("link") == link]

    def test_the_frames_are_taken_in_their_own_messages(self):
        got = [(o["t"], o["bytes"], o["class"], o["unit"]) for o in self.of("taken", 0)]
        self.assertEqual(got, [(10_000, 311, "pad", -1), (12_000, 30, "control", -1),
                               (250_300, 9, "probe", -1), (250_300, 4292, "push", 2), (250_312, 15, "control", -1),
                               (250_312, 4113, "push", 2), (250_331, 4148, "push", 2), (251_900, 4113, "push", 2),
                               (252_005, 4700, "pad", -1), (400_200, 4292, "answer", 2)])

    def test_an_answer_is_queued_and_taken_as_one_and_in_no_units_report(self):
        (q,) = [o for o in self.of("queued", 0) if o["class"] == "answer"]
        self.assertEqual((q["t"], q["bytes"], q["unit"]), (390_000, 4292, 2))
        units = [u for o in self.of("report", 0) for u in o["units"]]
        self.assertEqual([(u[0], u[3]) for u in units], [(2, 4292 + 4113 + 4148 + 4113)])

    def test_only_the_runners_bytes_are_queued(self):
        got = [(o["t"], o["bytes"], o["class"]) for o in self.of("queued", 0)]
        self.assertEqual(got, [(12_000, 30, "control"), (250_000, 4292, "push"), (250_000, 4113, "push"),
                               (250_000, 4148, "push"), (250_300, 15, "control"), (251_000, 4113, "push"),
                               (390_000, 4292, "answer")])
        self.assertEqual({o["class"] for o in self.of("queued", 1)}, {"push", "control"})

    def test_a_push_never_written_is_queued_at_a_nominal_frame_and_dropped_at_its_end(self):
        (d,) = self.of("dropped", 1)
        self.assertEqual((d["t"], d["bytes"]), (640_000, so.NOMINAL))
        (q,) = [o for o in self.of("queued", 1) if o["bytes"] == so.NOMINAL]
        self.assertEqual((q["t"], q["class"], q["unit"]), (501_000, "push", 4))
        self.assertEqual([o["bytes"] for o in self.of("taken", 1)], [311, 295, 4292, 9, 11])

    def test_a_frame_taken_before_its_sends_ms_is_queued_as_it_is_taken(self):
        # Its queued_ms is a ms after its message's start (a page's stamps).
        self.run["sends"][3][3] = 252
        (q,) = [o for o in self.of("queued", 0) if o["t"] > 251_000 and o["class"] == "push"]
        self.assertEqual((q["t"], q["bytes"]), (251_900, 4113))

    def test_a_send_without_a_message_is_not_queued(self):
        self.run["sends"].append(send(7, 34, 900, 2000, peer=2))
        self.assertEqual(so.tally(self.run)["unplaced"], 1)
        self.assertEqual([o["bytes"] for o in self.of("queued", 1)], [4292, so.NOMINAL, 11])

    def test_queued_bytes_cover_the_taken_and_dropped_at_every_line(self):
        early = fixture()
        for s in early["sends"]:
            s[3] += 1
        stream = run([write(0, 300, 5000), write(300, 1000, 7000), write(1300, 121, 9000)],
                     [send(i, i, 5 + i, 400, queued=6 + i) for i in range(3)], rtc="off")
        # A control write a page's stamps begin before its hand-over.
        stamped = run([write(0, 311, 2000), write(311, 30, 5000, began=4900)], [], rtc="firefox")
        for r in (self.run, early, stream, stamped):
            for how in ({}, {"unsent": "dense"}, {"phase_us": 50_000}):
                left, dropped = Counter(), Counter()
                for o in so.lines(r, **how):
                    if o["o"] == "queued":
                        left[o["link"]] += o["bytes"]
                    elif o["o"] == "dropped" or o["o"] == "taken" and o["class"] in ("push", "answer", "control"):
                        left[o["link"]] -= o["bytes"]
                        dropped[o["link"]] += o["o"] == "dropped"
                    self.assertGreaterEqual(left[o.get("link")], 0, o)
                if r in (self.run, early):
                    self.assertEqual((dict(left - Counter()), dict(dropped - Counter())), ({}, {1: 1}))

    def test_a_write_stamped_as_ending_before_its_start_ends_at_it(self):
        self.run["writes"][1][5] = 11_900
        (w,) = [o for o in self.of("wrote", 0) if o["bytes"] == 30]
        self.assertEqual((w["t"], w["began"]), (12_000, 12_000))
        self.run["writes"][1][5] = 12_100
        (w,) = [o for o in self.of("wrote", 0) if o["bytes"] == 30]
        self.assertEqual((w["t"], w["began"]), (12_100, 12_000))

    def test_the_lines_are_in_order(self):
        at = [o["t"] for o in so.lines(self.run) if o["o"] not in ("links", "probe")]
        self.assertEqual(at, sorted(at))

    def test_a_reports_bytes_and_span_are_those_since_the_viewers_last(self):
        # Viewer 1's STATEs are at 11 ms and every 250 ms on, viewer 2's 53 ms
        # later; each goes out a one-way trip (20.5 ms, 15.5 ms) after.
        ends = [w[1] + w[2] for w in self.run["writes"] if w[0] == 1]
        got = [(o["t"], o["from"], o["to"], o["bytes"], [u[0] for u in o["units"]]) for o in self.of("report", 0)]
        self.assertEqual(got, [(261_000 + 20_500, 45_000, 261_000, 0, []),
                               (511_000 + 20_500, 261_000, 511_000, ends[-1] - ends[1], [2]),
                               (761_000 + 20_500, 511_000, 761_000, 0, [])])
        got = [(o["t"], o["from"], o["to"], o["bytes"], [u[0] for u in o["units"]]) for o in self.of("report", 1)]
        self.assertEqual(got, [(314_000 + 15_500, 100_000, 314_000, 0, []),
                               (564_000 + 15_500, 314_000, 564_000, 3000, []),
                               (814_000 + 15_500, 564_000, 814_000, 1292, [4])])

    def test_a_unit_is_in_the_report_after_the_last_of_its_frames_is_read(self):
        ((unit, first, last, size, frames),) = [u for o in self.of("report", 0) for u in o["units"]]
        self.assertEqual((unit, first, last, size), (2, 300_000, 315_000, 16_666))
        self.assertEqual(frames, [[300_000, 4292], [305_000, 4113], [310_000, 4148], [315_000, 4113]])
        # One frame read later than the viewer's STATE: the bytes that came
        # before it are in the report before the unit's.
        for r in self.run["reads"]:
            if r[0] == 1 and r[3] >= 310_000:
                r[3] += 210_000
        got = [(o["to"], o["bytes"] > 0, [u[:3] for u in o["units"]]) for o in self.of("report", 0)]
        self.assertEqual(got, [(261_000, False, []), (511_000, True, []), (761_000, True, [[2, 300_000, 525_000]])])

    def test_a_unit_never_read_whole_is_in_no_report(self):
        self.run["reads"] = [r for r in self.run["reads"] if r[0] == 2 or r[3] < 310_000]
        self.assertEqual([o["units"] for o in self.of("report", 0)], [[], [], []])

    def test_the_takes_stamp_the_reads_and_a_span_floors(self):
        ((_, first, last, _, frames),) = [u for o in self.of("report", 0, taken=True) for u in o["units"]]
        self.assertEqual((first, last, frames[0][0]), (300_100, 315_100, 300_100))
        ((_, first, last, _, frames),) = [u for o in self.of("report", 0, floor_us=7_000) for u in o["units"]]
        self.assertEqual((first, last, frames[0][0]), (294_000, 315_000, 294_000))
        self.assertEqual(self.of("report", 0, reports="none"), [])

    def test_the_unanswered_probe_has_no_echo(self):
        self.assertEqual([o["t"] for o in self.of("probe", 0)], [250_000, 400_000])
        self.assertEqual([o["t"] for o in self.of("echo", 0)], [291_000])
        self.assertEqual([o["t"] for o in self.of("echo", 1)], [531_000, 999_000])
        nonces = [o["nonce"] for o in so.lines(self.run) if o["o"] == "probe"]
        self.assertEqual((len(nonces), len(set(nonces))), (4, 4))

    def test_a_viewer_is_present_from_its_first_write_or_read(self):
        self.assertEqual([(o["t"], o["present"]) for o in self.of("present", 0) + self.of("present", 1)],
                         [(10_000, True), (55_000, True)])

    def test_the_readings_contexts(self):
        ctx = [o for o in so.lines(self.run) if o["o"] == "ctx"]
        self.assertEqual([o["t"] for o in ctx], [100_000 * i for i in range(11)])
        self.assertEqual([o["elapsed"] for o in ctx], [o["t"] for o in ctx])
        self.assertEqual([o["copies"] for o in ctx], [1, 1, 1, 2, 2, 2, 3, 3, 2, 2, 2])
        self.assertEqual([o["cut"] for o in ctx], [False] * 8 + [True] * 3)
        self.assertEqual({o["role"] for o in ctx}, {"seed"})
        self.assertEqual([o["cut"] for o in so.lines(self.run, ctx=lambda t: (t > 0, 4, 1.0)) if o["o"] == "ctx"],
                         [False] + [True] * 10)
        phased = [o["t"] for o in so.lines(self.run, phase_us=30_000) if o["o"] == "ctx"]
        self.assertEqual(phased, [30_000 + 100_000 * i for i in range(10)])
        phased = [o["elapsed"] for o in so.lines(self.run, phase_us=30_000) if o["o"] == "ctx"]
        self.assertEqual(phased[0], 30_000)

    def test_a_filter_leaves_every_reading(self):
        got = Counter(o["o"] for o in so.lines(self.run, keep=lambda o: False))
        self.assertEqual(got, {"links": 1, "ctx": 11})

    def test_a_read_at_a_states_instant_is_in_it(self):
        last = self.run["reads"][-1]
        last[3] = 564_000
        got = [(o["to"], o["bytes"], [u[0] for u in o["units"]]) for o in self.of("report", 1)]
        self.assertEqual(got, [(314_000, 0, []), (564_000, 4292, [4]), (814_000, 0, [])])

    def test_str0ms_unsent_bytes_count_its_flight(self):
        self.assertEqual([o["bytes"] for o in self.of("unsent", 0)], [0, 4000])
        self.run["env"]["STRIMS_SIM_RTC"] = "str0m"
        self.assertEqual([o["bytes"] for o in self.of("unsent", 0)], [0, 12_000])

    def test_write_makes_the_golden_lines(self):
        # bench::meter::record replays these files.
        with tempfile.TemporaryDirectory() as d:
            so.write(self.run, d)
            got = {n: (Path(d) / n).read_text() for n in ("obs.jsonl", "truth.jsonl")}
        for name, text in got.items():
            if os.environ.get("STRIMS_GOLDEN") == "update":
                GOLDEN.mkdir(parents=True, exist_ok=True)
                (GOLDEN / name).write_text(text)
            self.assertEqual(text.splitlines(), (GOLDEN / name).read_text().splitlines(), name)
        truth = [json.loads(line) for line in got["truth.jsonl"].splitlines()]
        self.assertEqual([x["cap"] for x in truth], [1_250_000] * 8 + [1_000_000] * 3)


class Context(unittest.TestCase):
    def test_the_seeds_copies_and_cut_come_from_its_checks(self):
        r = run([write(0, 107, 0)], [send(0, 0, 0)], windows=[[1000, 2, 30, 1, 0, 1], [2000, 1, 20, 1, 1, 1]])
        at = so.ctx_of(r)
        self.assertEqual(at(500_000)[:2], (False, 1))
        self.assertEqual(at(1_500_000)[:2], (False, 2))
        self.assertEqual(at(2_000_000)[:2], (True, 1))

    def test_every_window_rows_copies_count_and_a_ramps_cut_does(self):
        r = run([write(0, 107, 0)], [send(0, 0, 0)], windows=[[300, 2, 0, None, 0, 0], [500, 3, 0, None, 1, 0]])
        at = so.ctx_of(r)
        self.assertEqual([at(t)[:2] for t in (299_999, 300_000, 499_999, 500_000)],
                         [(False, 1), (False, 2), (False, 2), (True, 3)])

    def test_the_copies_a_measured_budget_paid_for(self):
        # Whatever the window lets the neighbours take, rounded down, one at
        # least; before it is measured those in effect.
        r = run([write(0, 107, 0)], [send(0, 0, 0)],
                windows=[[100, 3, 0, None, 0, 0, None], [200, 2, 30, 1, 0, 1, 4], [300, 5, 7, 1, 0, 1, 4],
                         [400, 2, 3, 1, 0, 1, 4]])
        for copies, want in (("in effect", [1, 3, 2, 5, 2]), ("paid", [1, 3, 7, 1, 1])):
            at = so.ctx_of(r, copies=copies)
            self.assertEqual([at(t * 1000)[1] for t in (99, 100, 200, 300, 400)], want)
            got = [o["copies"] for o in so.lines(r, copies=copies, end_us=400_000) if o["o"] == "ctx"]
            self.assertEqual(got, want)
        self.assertEqual([o["copies"] for o in so.lines(r, end_us=400_000) if o["o"] == "ctx"], [1, 3, 2, 5, 2])
        with self.assertRaises(ValueError):
            so.ctx_of(r, copies="taken")

    def test_the_budgets_cut_is_its_first_lowering(self):
        r = run([write(0, 107, 0)], [send(0, 0, 0)],
                windows=[[100, 1, 9, None, 1, 0], [200, 1, 7, 1, 0, 1], [300, 1, 7, 1, 0, 1], [400, 1, 9, 1, 0, 1],
                         [500, 1, 8, 1, 0, 1], [600, 1, 4, 1, 0, 1]])
        self.assertEqual((so.cut_of(r), so.cut_of(r, "lowered")), (100_000, 500_000))
        at = so.ctx_of(r, "lowered")
        self.assertEqual([at(t)[0] for t in (499_999, 500_000)], [False, True])
        got = {o["t"]: o["cut"] for o in so.lines(r, cut="lowered") if o["o"] == "ctx"}
        self.assertEqual((got[400_000], got[500_000]), (False, True))
        r["windows"] = r["windows"][:4]
        self.assertIsNone(so.cut_of(r, "lowered"))
        r["windows"] = None
        self.assertEqual((so.cut_of(r), so.cut_of(r, "lowered"), so.ctx_of(r)(0)[:2]), (None, None, (False, 1)))
        with self.assertRaises(ValueError):
            so.cut_of(r, "budget")

    def test_the_window_cut_of_a_seed_of_equal_shares_is_refused(self):
        # Its window tracks the budget, whatever its checks found.
        r = run([write(0, 107, 0)], [send(0, 0, 0)], windows=[[300, 2, 9, 1, 1, 1], [500, 2, 7, 1, 1, 1]])
        for pin, refused in (("adaptive", True), (" adaptive ", True), ("adaptive-qos", False), ("off", False),
                             ("", False)):
            r["env"]["STRIMS_SIM_SEED_PIN"] = pin
            self.assertEqual(so.cut_of(r, "lowered"), 500_000)
            if refused:
                for how in (lambda: so.cut_of(r), lambda: so.ctx_of(r), lambda: list(so.lines(r))):
                    with self.assertRaises(ValueError, msg=pin):
                        how()
                self.assertTrue(list(so.lines(r, cut="lowered")))
                self.assertTrue(list(so.lines(r, ctx=lambda t: (False, 1, 1.0))))
            else:
                self.assertEqual(so.cut_of(r), 300_000)

    def test_the_copy_rates_window_is_the_last_ten_intervals(self):
        # A unit at each of 0, 250, 500, ... ms: at 1999 ms the window is
        # from 0 ms, at 2000 ms from 200 ms, at 2200 ms from 400 ms.
        sends = [send(i, 8 * i, t_ms=250 * i) for i in range(12)]
        rate, times = so.copy_rate_of(run([], sends))
        unit = 8 * 4096 * 1.25 / 2
        self.assertEqual(times, [250_000 * i for i in range(12)])
        for t, n in ((0, 1), (249_999, 1), (250_000, 2), (1_999_999, 8), (2_000_000, 8), (2_199_999, 8),
                     (2_200_000, 7), (2_250_000, 8), (2_750_000, 8), (9_000_000, 0)):
            self.assertEqual(rate(t), n * unit, t)

    def test_a_unit_is_stored_at_its_first_queueing_or_without_one_at_the_cadence(self):
        sends = [send(0, 0, 900, queued=40), send(1, 1, 900, queued=30), send(2, 8 * 5, 900, queued=510)]
        self.assertEqual(so.copy_rate_of(run([], sends))[1], [0, 30_000, 250_000, 250_000, 500_000, 510_000])
        self.assertEqual(so.copy_rate_of(run([], []))[1], [])

    def test_the_copy_rate_is_the_chunks_stored_over_the_window_with_its_overhead(self):
        sends = [send(i, 8 * i, t_ms=250 * (i // 2)) for i in range(16)]
        rate, times = so.copy_rate_of(run([write(0, 1, 0)], sends))
        self.assertEqual(len(times), 16)
        # at 1.9 s the units stored at 0 ... 1.75 s are in the window, 16
        self.assertAlmostEqual(rate(1_900_000), 16 * 8 * 4096 * 1.25 / 2)

    def test_the_truth_is_the_nearest_samples(self):
        r = run([], [], meter=((1000, None, 10, None, None, 1, 0, 0), (2000, None, 20, None, None, 1, 0, 0),
                               (3000, None, None, None, None, 1, 0, 0)))
        at = so.truth_of(r)
        self.assertEqual((at(0), at(1_100_000), at(1_900_000), at(9_000_000)), (10, 10, 20, 20))
        got = list(so.truth_lines(r, 250_000))
        self.assertEqual(got, [{"ev": "truth", "t": t, "cap": 10} for t in (0, 100_000, 200_000)])
        r["meter"] = r["meter"][2:]
        self.assertEqual([o["cap"] for o in so.truth_lines(r, 0)], [None])


def job(**over):
    return {"cell": "star-7", "arm": "main", "commit": "abfb18ec81b2", "seed": 3, "rtc": "str0m", "burst": "profiles",
            "k": "k", "src": "s", **over}


class Jobs(unittest.TestCase):
    def test_a_run_of_another_stream_or_relinked_is_refused(self):
        so.check(run([], [send(0, 8 * 4, 510)]))
        for over in ({"STRIMS_SIM_MUNRO": "16384"}, {"STRIMS_SIM_CHUNK": "1024"}, {"STRIMS_SIM_CHUNK": None},
                     {"STRIMS_SIM_MEDIA": "1500v"}, {"STRIMS_SIM_SIGN": "u8"}, {"STRIMS_SIM_MBIT": "6"}):
            r = run([], [])
            r["env"].update(over)
            if None in over.values():
                r["env"] = {k: v for k, v in r["env"].items() if v}
            with self.assertRaises(ValueError, msg=over):
                so.check(r)
        with self.assertRaises(ValueError):
            so.check(run([], [], relinked=1))

    def test_a_stream_at_another_rate_is_refused(self):
        # Two units every 250 ms; twice the rate runs ahead of it, half the
        # rate behind.
        for each, ok in ((2, True), (4, False), (1, False)):
            r = run([], [send(i, 8 * i, 250 * (i // each)) for i in range(40)])
            if ok:
                so.check(r)
                continue
            with self.assertRaises(ValueError):
                so.check(r)

    def test_runs_of_two_arms_or_commits_have_two_names(self):
        self.assertEqual(so.name_of(job()), "star-7-str0m-profiles-s3-main-abfb18ec8")
        names = {so.name_of(job(**over)) for over in
                 ({}, {"arm": "x"}, {"commit": "0" * 40}, {"seed": 4}, {"cell": "c"}, {"rtc": "off"}, {"burst": "off"})}
        self.assertEqual(len(names), 7)
        self.assertEqual(so.name_of(job(rtc=None, burst=None, arm="a/b", commit=None)),
                         "star-7-tcp-off-s3-a_b-nocommit")

    def lake(self, rows):
        saved = so.lake
        self.addCleanup(setattr, so, "lake", saved)
        so.lake = lambda sql, **params: rows

    def test_load_checks_the_run(self):
        run = dict(fixture(), k="k")
        self.lake([run])
        self.assertEqual(so.load("k", "s"), run)
        self.lake([dict(run, relinked=2)])
        with self.assertRaisesRegex(ValueError, "^k: 2 rows of a peer's link"):
            so.load("k", "s")

    def test_load_runs_gives_each_run_asked_for_or_refuses(self):
        asked = []
        one, two = dict(fixture(), k="k"), dict(fixture(), k="l", cell="other")
        saved = so.lake
        self.addCleanup(setattr, so, "lake", saved)

        def lake(sql, **params):
            asked.append((sql, params))
            return [two, one]

        so.lake = lake
        self.assertEqual(so.load_runs("s", ("k", "l")), {"k": one, "l": two})
        self.assertEqual(asked, [(so.RUN, {"src": "s", "ks": ["k", "l"]})])
        with self.assertRaisesRegex(ValueError, r"s has no runs \['m'\]"):
            so.load_runs("s", ("k", "l", "m"))

    def test_jobs_names_each(self):
        self.lake([job(), job(k="k2", arm="x")])
        self.assertEqual(so.jobs("true"), [("k", "s", "star-7-str0m-profiles-s3-main-abfb18ec8"),
                                           ("k2", "s", "star-7-str0m-profiles-s3-x-abfb18ec8")])

    def test_main_writes_each_run_and_refuses_two_of_a_name(self):
        saved = so.jobs, so.load, sys.argv
        self.addCleanup(lambda: (setattr(so, "jobs", saved[0]), setattr(so, "load", saved[1]),
                                 setattr(sys, "argv", saved[2])))
        so.load = lambda k, src: fixture()
        so.jobs = lambda where: [("a", "s", "n"), ("b", "s", "n")]
        with tempfile.TemporaryDirectory() as d:
            sys.argv = ["sim_obs.py", "--where", "true", "--out", d]
            with self.assertRaises(SystemExit):
                so.main()
            self.assertEqual(os.listdir(d), [])
            so.jobs = lambda where: [("a", "s", "n"), ("b", "s", "m")]
            with contextlib.redirect_stdout(io.StringIO()) as printed:
                so.main()
            (path, _, tally), _ = [line.partition(" ") for line in printed.getvalue().splitlines()]
            self.assertEqual((path, json.loads(tally)), (os.path.join(d, "n"), so.tally(fixture())))
            self.assertEqual(sorted(os.listdir(d)), ["m", "n"])
            self.assertEqual((Path(d) / "m" / "obs.jsonl").read_text(), (GOLDEN / "obs.jsonl").read_text())

    def test_main_fails_with_the_frames_out_of_place_once_all_is_written(self):
        saved = so.jobs, so.load, sys.argv
        self.addCleanup(lambda: (setattr(so, "jobs", saved[0]), setattr(so, "load", saved[1]),
                                 setattr(sys, "argv", saved[2])))
        lost = fixture()
        lost["sends"].append(send(7, 34, 900, 2000, peer=2))
        # The first's send due after its hand-over, and the last past the end.
        late = run(stream(4112, 4112), [send(0, 0, 6, 4105), send(1, 8, 6, 4105)])
        short = run(stream(4112 + 107), [send(0, 0, 5, 4105), send(1, 8, 5, 110)])
        so.load = lambda k, src: {"a": fixture, "b": lambda: lost, "c": lambda: late, "d": lambda: short}[k]()
        so.jobs = lambda where: [("b", "s", "lost"), ("a", "s", "whole"), ("c", "s", "late"), ("d", "s", "short")]
        with tempfile.TemporaryDirectory() as d:
            sys.argv = ["sim_obs.py", "--where", "true", "--out", d]
            with contextlib.redirect_stdout(io.StringIO()) as printed, self.assertRaises(SystemExit) as e:
                so.main()
            self.assertEqual(e.exception.code, "frames that aren't where they were placed: lost: 1 of 7 sends without a message;"
                             " late: 1 sends past their link's last write, 1 stretches with over 256 bytes of no frame;"
                             " short: 1 sends past their link's last write")
            got = [json.loads(line.partition(" ")[2]) for line in printed.getvalue().splitlines()]
            self.assertEqual([[t[k] for k in ("unplaced", *so.WRONG, "most_over")] for t in got],
                             [[1, 0, 0, 0, 0], [0, 0, 0, 0, 0], [0, 1, 1, 0, 4112], [0, 1, 0, 0, 107]])
            self.assertEqual(sorted(os.listdir(d)), ["late", "lost", "short", "whole"])


try:
    import duckdb
except ImportError:
    duckdb = None

TABLES = """
CREATE TABLE jobs (k VARCHAR, src VARCHAR, stored_cell VARCHAR, seed BIGINT, env MAP(VARCHAR, VARCHAR));
CREATE TABLE link_writes (k VARCHAR, src VARCHAR, t_us BIGINT, node BIGINT, peer BIGINT, link BIGINT, off BIGINT,
  bytes BIGINT, queued_us BIGINT, done_us BIGINT, unsent_before BIGINT);
CREATE TABLE link_reads (k VARCHAR, src VARCHAR, t_us BIGINT, node BIGINT, peer BIGINT, link BIGINT, off BIGINT,
  bytes BIGINT, taken_us BIGINT);
CREATE TABLE link_samples (k VARCHAR, src VARCHAR, t_us BIGINT, node BIGINT, peer BIGINT, link BIGINT,
  source VARCHAR, cause VARCHAR, unsent_bytes BIGINT, unacked_bytes BIGINT, buffered_bytes BIGINT);
CREATE TABLE seed_sends (k VARCHAR, src VARCHAR, t_ms BIGINT, node BIGINT, n BIGINT, peer BIGINT, how VARCHAR,
  seq BIGINT, queued_ms BIGINT, fate VARCHAR, bytes BIGINT);
CREATE TABLE path_probes (k VARCHAR, src VARCHAR, sent_us BIGINT, node BIGINT, peer BIGINT, written BIGINT,
  acked_us BIGINT);
CREATE TABLE seed_decisions (k VARCHAR, src VARCHAR, t_ms BIGINT, node BIGINT, n BIGINT, kind VARCHAR, why VARCHAR,
  copies BIGINT, budget BIGINT, capacity_bps BIGINT, measured BOOLEAN, pushed BIGINT, overloaded BIGINT,
  saturated BOOLEAN, streams BIGINT);
CREATE TABLE meter_samples (k VARCHAR, src VARCHAR, t_ms BIGINT, node BIGINT, capacity_bps BIGINT, avail_bps BIGINT,
  budget_capacity_bps BIGINT, rate_bps BIGINT, copies BIGINT, children BIGINT, channel_bytes BIGINT);
INSERT INTO jobs VALUES ('k', 's', 'cell', 7, MAP {'STRIMS_SIM_RTC': 'str0m'}), ('k', 't', 'other', 8, MAP {}),
  ('l', 's', 'other', 9, MAP {});
"""

# Each table's rows of the run, then rows of other runs, nodes, links and
# kinds, which are not the run's.
ROWS = {
    "link_writes": (["'k','s',30,0,2,0,5,20,10,40,3", "'k','s',31,0,1,0,9,21,11,NULL,NULL",
                     "'k','s',32,0,1,0,0,9,12,42,4"],
                    ["'k','s',33,1,0,0,0,9,12,42,4", "'k','t',34,0,1,0,0,9,12,42,4", "'l','s',35,0,1,0,0,9,12,42,4"]),
    "link_reads": (["'k','s',50,2,0,0,0,20,55", "'k','s',51,1,0,0,7,21,NULL", "'k','s',52,1,0,0,0,7,56",
                    "'k','s',60,0,2,0,0,5,61", "'k','s',59,0,2,0,5,5,61"],
                   ["'k','s',53,1,2,0,0,7,56", "'k','t',54,1,0,0,0,7,56", "'k','s',40,2,1,0,0,7,56"]),
    "link_samples": (["'k','s',70,0,2,0,'model','sample',1,2,3", "'k','s',70,0,1,0,'model','write',NULL,NULL,4",
                      "'k','s',69,0,1,0,'model','low',NULL,NULL,5"],
                     ["'k','s',70,0,1,0,'queues','sample',9,9,9", "'k','s',70,1,0,0,'model','sample',9,9,9"]),
    "seed_sends": (["'k','s',5,0,1,2,'answer',9,4,'written',100", "'k','s',4,0,0,1,'push',8,3,'stale',NULL"],
                   ["'k','s',5,1,2,0,'push',9,4,'written',100"]),
    "path_probes": (["'k','s',80,0,2,14,NULL", "'k','s',81,0,1,900,91", "'k','s',79,0,1,9,90"],
                    ["'k','s',82,1,0,9,92"]),
    "seed_decisions": (["'k','s',3,0,5,'window','ramp_end',4,0,NULL,false,NULL,NULL,NULL,NULL",
                        "'k','s',2,0,4,'window','ramp',2,0,NULL,false,NULL,NULL,NULL,NULL",
                        "'k','s',4,0,6,'window','check',3,9,80,true,4,3,true,4",
                        "'k','s',5,0,7,'window','check',3,9,81,true,4,2,true,4",
                        "'k','s',6,0,8,'window','check',3,9,82,true,4,4,false,4"],
                       ["'k','s',1,0,3,'request','seed_holder',9,9,9,true,9,9,true,4",
                        "'k','s',1,1,3,'window','check',9,9,9,true,9,9,true,4"]),
    "meter_samples": (["'k','s',20,0,1,2,3,4,5,6,7", "'k','s',10,0,NULL,8,NULL,9,1,0,0"],
                      ["'k','s',15,1,9,9,9,9,9,9,9"]),
}


@unittest.skipUnless(duckdb, "no duckdb module")
class Rows(unittest.TestCase):
    """RUN over a lake of a few rows."""

    def setUp(self):
        self.db = duckdb.connect()
        self.db.execute(TABLES)
        for table, (mine, others) in ROWS.items():
            for row in mine + others:
                self.db.execute(f"INSERT INTO {table} VALUES ({row})")

    def runs(self, src, ks):
        cur = self.db.execute(so.RUN, {"src": src, "ks": ks})
        names = [d[0] for d in cur.description]
        return {r["k"]: r for r in (dict(zip(names, row)) for row in cur.fetchall())}

    def rows(self):
        ((k, run),) = self.runs("s", ["k"]).items()
        self.assertEqual(run.pop("k"), k)
        return run

    def test_the_runs_rows(self):
        got = self.rows()
        self.assertEqual(got.pop("env"), {"STRIMS_SIM_RTC": "str0m"})
        self.assertEqual(got, {
            "cell": "cell", "seed": 7, "relinked": 0,
            "writes": [[1, 0, 9, 12, 32, 42, 4], [1, 9, 21, 11, 31, None, None], [2, 5, 20, 10, 30, 40, 3]],
            "reads": [[1, 0, 7, 52, 56], [1, 7, 21, 51, None], [2, 0, 20, 50, 55]],
            "met": [[2, 59]],
            "samples": [[1, 69, None, None, 5, 2], [1, 70, None, None, 4, 1], [2, 70, 1, 2, 3, 0]],
            "sends": [[1, 0, 4, 3, 8, None, 0, 0], [2, 1, 5, 4, 9, 100, 1, 1]],
            "probes": [[1, 79, 90, 9], [1, 81, 91, 900], [2, 80, None, 14]],
            "windows": [[2, 2, 0, None, 0, 0, None], [3, 4, 0, None, 1, 0, None], [4, 3, 9, 80, 1, 1, 4],
                        [5, 3, 9, 81, 0, 1, 4], [6, 3, 9, 82, 0, 1, 4]],
            "meter": [[10, None, 8, None, 9, 1, 0, 0], [20, 1, 2, 3, 4, 5, 6, 7]],
        })

    def test_several_runs_each_with_its_own_rows(self):
        got = self.runs("s", ["l", "k"])
        self.assertEqual(sorted(got), ["k", "l"])
        self.assertEqual({**got["k"], "k": None}, {**self.runs("s", ["k"])["k"], "k": None})
        self.assertEqual(got["l"], {
            "k": "l", "cell": "other", "seed": 9, "env": {}, "writes": [[1, 0, 9, 12, 35, 42, 4]], "reads": None,
            "met": None, "samples": None, "sends": None, "probes": None, "windows": None, "meter": None, "relinked": 0,
        })
        self.assertEqual(self.runs("s", ["none"]), {})
        self.assertEqual([r["cell"] for r in self.runs("t", ["k", "l"]).values()], ["other"])

    def test_rows_of_a_later_link_are_counted_and_left_out(self):
        before = self.rows()
        for n, sql in enumerate(("link_writes VALUES ('k','s',30,0,2,1,5,20,10,40,3)",
                                 "link_reads VALUES ('k','s',50,2,0,1,0,20,55)",
                                 "link_reads VALUES ('k','s',50,0,2,1,0,20,55)",
                                 "link_samples VALUES ('k','s',70,0,2,1,'model','sample',1,2,3)"), 1):
            self.db.execute("INSERT INTO " + sql)
            self.assertEqual(self.rows(), {**before, "relinked": n})
        for sql in ("link_writes VALUES ('k','s',30,1,0,1,5,20,10,40,3)",
                    "link_reads VALUES ('k','s',50,2,1,1,0,20,55)"):
            self.db.execute("INSERT INTO " + sql)
        self.assertEqual(self.rows()["relinked"], 4)
        self.assertEqual(self.runs("s", ["l"])["l"]["relinked"], 0)


if __name__ == "__main__":
    sys.path.insert(0, str(so.ROOT / "hack"))
    from simlab import bootstrap
    bootstrap.engine(__file__)
    unittest.main()
