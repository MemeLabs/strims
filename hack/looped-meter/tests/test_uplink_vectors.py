# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""crates/strims-ppspp/tests/uplink_vectors.json, the readings the uplink
meter's program (crates/strims-ppspp/src/uplink_meter/program.rs) must give
of a link's two latest units, as the reference reads (UnitRule::Latest):
test_write_weights2.py's fixed readings (its pins among them), RANDOM of its
random ones and those at the edges that they leave, each with the reading its
algorithm() gives, to 9 places. The tests check that the file is
the one written here and that its readings take every branch.

  python3 hack/looped-meter/tests/test_uplink_vectors.py          # the tests
  python3 hack/looped-meter/tests/test_uplink_vectors.py --write  # the file
"""

import collections
import json
import random
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import test_write_weights2 as T  # noqa: E402
import write_weights2 as W  # noqa: E402
from test_write_weights import SPAN_MAX, U32_MAX, UNIT, field, make_bins  # noqa: E402

OUT = HERE.parent.parent.parent / "crates" / "strims-ppspp" / "tests" / "uplink_vectors.json"
RANDOM = 2000
SEED = 1

# The fields algorithm() reads, by token kind: the query's, a link's, the
# bins' (bins 0-9's links with unsent bytes, bins 0's and 19's unsent bytes,
# bin 19's taken ones).
QUERY = "q_copies q_copy_rate q_links q_taken_push_1s q_taken_2s q_taken_10s".split()
LINK = (
    "l_taken_push_1s l_rtt l_base l_echo_age l_unit0_bytes l_unit0_read_span l_unit1_bytes l_unit1_read_span"
).split()
QUEUE_BINS = 10
TAKEN = "b_taken_push b_taken_answer b_taken_control".split()


def rounded(reading):
    """A random reading in the units a node's fields come in: whole bytes,
    times to the µs, a copy's rate to the thousandth of a B/s."""
    q, links, bins, cut = reading
    q = dict(q, q_copy_rate=round(q["q_copy_rate"], 3), q_taken_10s=round(q["q_taken_10s"]))
    links = [{k: v if k.endswith("bytes") or k.startswith("l_taken") else round(v, 6) for k, v in l.items()} for l in links]
    return q, links, bins, cut


def edges():
    """(name, query, links, bins, cut): a lone link's units, or a third's of
    three, at what a unit is counted, timed and read in, with the hold at
    half of what the units read; links of exactly AGREE of the bytes, or of
    the rest; and a span and a dl past what they are held to."""
    allows = (UNIT - W.FIRST) / W.RATE_MAX
    units = {
        "1020 B past the first frame": (W.FIRST + 1020, 0.01),
        "1500 B past the first frame": (W.FIRST + 1500, 0.01),
        "50000 B past the first frame": (W.FIRST + 50_000, 0.2),
        "100000 B past the first frame": (W.FIRST + 100_000, 0.4),
        "2000 B past the first frame in 130 us": (W.FIRST + 2000, 1.3e-4),
        "read 0.52 ms sooner than RATE_MAX allows": (UNIT, allows - 5.2e-4),
        "read 0.57 ms sooner than RATE_MAX allows": (UNIT, allows - 5.7e-4),
        "read in 2.5 s": (UNIT, 2.5),
        "55 MB past the first frame in 10 s": (W.FIRST + 55e6, 10.0),
    }
    out = []
    bins = make_bins(taken=10)
    for name, unit in units.items():
        for others in ([], [T.link(), T.link()]):
            # A released unit's link has another that counts.
            second = (UNIT, 0.07) if "sooner" in name else unit
            links = [*others, T.link(units=(unit, second))]
            q = T.make_query(bins, links, present=24, copies=1)
            b, s = min(second[0] - W.FIRST, 2**16), min(second[1], 2.0)
            q["q_copy_rate"] = b / s / 2 * W.UTIL / 1.5
            for cut in (False, True):
                out.append((f"{len(links)} links, a unit {name}, cut {cut}", q, links, bins, cut))

    # Of three links that took equal bytes one holds AGREE of them, which
    # isn't over it: under the hold, and within the cap.
    C = 2.0**20
    for rates, name in (((C / 2, C * 2, C * 2), "under the hold"), ((C * 2, C * 4, C * 4), "within the cap")):
        out.append((f"three equal links, one of them {name}", *T.shared(rates, [1.0] * 3, held=C, push=3 * 2**19)))
    # And two of them 1 - AGREE, which makes a queue's band, 2/3 in floats
    # being the less: they drain at dl and the third at 2.5 times it, with U
    # at 3 times it.
    busy = make_bins(busy=True, taken=2**17, unsent=20000)
    dl = 10.0 * 2**17
    links = [T.link(push=2**19, units=T.rate_units(dl * times), excess=0.04) for times in (1, 1, 2.5)]
    q = T.make_query(busy, links, present=24, copies=16)
    q["q_copy_rate"] = 1.5 * dl * W.UTIL / 16.5
    out.append(("three equal links, two of them in a queue's band", q, links, busy, True))
    # A lone link's lone unit whose bytes take 256 s at RATE_MAX, under the
    # span reported but over what that is held to, so it is released. One that
    # counted would read the units' ranges' ends, within the cap.
    q, links, bins, cut = T.shared([2.0**15], [1.0], held=2.0**14)
    links[0].update(l_unit0_bytes=U32_MAX, l_unit0_read_span=SPAN_MAX, l_unit1_bytes=0, l_unit1_read_span=0.0)
    out.append(("a lone link's unit of 2^32 - 1 B in the longest span", q, links, bins, cut))
    # A dl of 1.25 times the most it is read as.
    fast = make_bins(taken=2**22)
    out.append(("no links, 2^25 * 1.25 B/s delivered", T.make_query(fast, [], present=24, copies=1), [], fast, True))
    return out


def number(x):
    return int(x) if float(x).is_integer() and abs(x) < 2**53 else float(x)


def vector(name, q, links, bins, cut):
    """A reading's row and the branches it takes."""
    want, branches = T.algorithm(q, links, bins, cut)
    row = [
        name,
        cut,
        [number(field(q, f)) for f in QUERY],
        [[number(field(l, f)) for f in LINK] for l in links],
        [number(field(b, "b_unsent_links")) for b in bins[:QUEUE_BINS]],
        [number(field(bins[0], "b_unsent_sum")), number(field(bins[19], "b_unsent_sum"))],
        [number(field(bins[19], f)) for f in TAKEN],
        round(want, 9),
    ]
    return row, branches


def vectors():
    """The file's text and how many readings took each branch."""
    rng = random.Random(SEED)
    readings = T.fixed() + edges() + [(f"random {i}", *rounded(T.random_reading(rng))) for i in range(RANDOM)]
    rows, seen = [], collections.Counter()
    for reading in readings:
        row, branches = vector(*reading)
        rows.append(json.dumps(row, separators=(",", ":")))
        seen.update(branches)
    fields = json.dumps({"query": QUERY, "link": LINK, "taken": TAKEN}, separators=(",", ":"))
    return '{"fields":' + fields + ',"readings":[\n' + ",\n".join(rows) + "\n]}\n", seen


class UplinkVectors(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.text, cls.seen = vectors()

    def test_reproduces_the_committed_file(self):
        self.assertEqual(OUT.read_text(), self.text)

    def test_the_readings_take_every_branch(self):
        for b in T.BRANCHES:
            print(f"\n    {b}: {self.seen[b]}", end="")
        self.assertEqual(set(self.seen), set(T.BRANCHES))


if __name__ == "__main__":
    if sys.argv[1:] == ["--write"]:
        OUT.write_text(vectors()[0])
    else:
        unittest.main()
