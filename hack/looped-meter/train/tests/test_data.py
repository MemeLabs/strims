# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""data.py over dumps written here in the bench's format: the readings it
keeps are tokens.py's (the format's reference reader) with a positive
truth, their target log2 of it, a batch's pads are zeros past each
reading's length, the split is by run seed, and a TEST condition (test_run.py's
own), another schema or offsets that don't tile tokens.bin are refused.

  uv run --project hack/looped-meter/train --locked python -m unittest discover -s hack/looped-meter/train/tests
"""

import json
import math
import random
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
TRAIN = HERE.parent
sys.path.insert(0, str(TRAIN))
sys.path.insert(0, str(TRAIN.parent))
sys.path.insert(0, str(HERE))

import numpy as np  # noqa: E402

import data  # noqa: E402
import dev_run  # noqa: E402
import synthetic  # noqa: E402
import test_run  # noqa: E402
import tokens  # noqa: E402


class Data(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.root = Path(d.name)
        self.schema = synthetic.schema(raw=3)
        rng = random.Random(4)
        truths = [None, 0, 125_000, 250_000.0, 1_000_000, 2, None, 7_500_000]
        self.runs = []
        for seed in (1, 2, 7):
            rs = synthetic.readings(rng, self.schema, len(truths), n_max=9, truth=lambda i: truths[i])
            run = self.root / "steady-chromium-state-cable" / f"s{seed}" / "main"
            synthetic.write_dump(run, self.schema, rs, synthetic.cond(seed, "chromium", "cable"))
            self.runs.append(run)

    def load(self, **kw):
        return data.load([self.root], schema_id=synthetic.SCHEMA_ID, **kw)

    def test_the_readings_are_tokens_pys_with_a_positive_truth(self):
        d = self.load()
        self.assertEqual(d.runs, [str(r.resolve()) for r in self.runs])
        at = 0
        for ri, run in enumerate(self.runs):
            ref = [r for r in tokens.read(str(run)).readings if r.truth]
            mine = np.flatnonzero(d.run == ri)
            self.assertEqual(len(mine), len(ref))
            self.assertEqual(len(ref), 5)
            for i, r in zip(mine, ref):
                self.assertEqual(d.start[i], at)
                self.assertEqual((d.n[i], d.t[i]), (r.n, r.t))
                self.assertEqual(d.target[i], math.log2(r.truth))
                self.assertEqual(d.numeric[at : at + r.n].tolist(), r.numeric)
                self.assertEqual(d.categorical[at : at + r.n].tolist(), r.categorical)
                at += r.n
        self.assertEqual(at, len(d.numeric))
        self.assertEqual(sorted(set(d.seed.tolist())), [1, 2, 7])

    def test_a_batch_pads_with_zeros_past_each_length(self):
        d = self.load()
        idx = [0, 3, 7]
        num, cat, lengths, y = d.batch(idx, pad=12)
        self.assertEqual(tuple(num.shape), (3, 12, 6))
        self.assertEqual(tuple(cat.shape), (3, 12, 3))
        for b, i in enumerate(idx):
            n = int(d.n[i])
            self.assertEqual(int(lengths[b]), n)
            self.assertEqual(num[b, :n].tolist(), d.numeric[d.start[i] : d.start[i] + n].tolist())
            self.assertEqual(cat[b, :n].tolist(), d.categorical[d.start[i] : d.start[i] + n].tolist())
            self.assertTrue((num[b, n:] == 0).all() and (cat[b, n:] == 0).all())
            self.assertEqual(float(y[b]), d.target[i])
        num, _, _, _ = d.batch(idx)
        self.assertEqual(num.shape[1], int(d.n[idx].max()))
        with self.assertRaises(ValueError):
            d.batch(idx, pad=1)

    def test_the_split_is_by_run_seed(self):
        tr, va = self.load().split({7})
        self.assertEqual(set(tr.seed.tolist()), {1, 2})
        self.assertEqual(set(va.seed.tolist()), {7})
        self.assertEqual(len(tr) + len(va), 15)
        self.assertEqual(set(va.run.tolist()), {2})

    def test_a_stride_keeps_every_kth_reading_of_a_run(self):
        d = self.load(stride=2)
        self.assertEqual(len(d), 3 * 3)
        full = self.load()
        self.assertEqual(d.t[:3].tolist(), full.t[:5:2].tolist())

    def test_a_test_condition_is_refused(self):
        for cond in (synthetic.cond(101), synthetic.cond(3, "firefox"), synthetic.cond(3, "str0m"), synthetic.cond(3, bucket="dsl"), synthetic.cond(3, bucket="powerboost")):
            (self.runs[0] / "condition.json").write_text(json.dumps(cond))
            with self.assertRaisesRegex(ValueError, "TEST"):
                self.load()

    def test_tests_conditions_are_test_runs(self):
        self.assertIs(data.HELD_SEEDS, test_run.SEEDS)
        self.assertEqual((data.HELD_TRANSPORTS, data.HELD_BUCKETS), (("firefox", "str0m"), ("dsl", "powerboost")))
        # Every TEST condition is refused, every DEV one read.
        for s in test_run.SEEDS:
            self.assertIsNotNone(data.held_out(synthetic.cond(s, "tcp", "cable")))
        for t in test_run.TRANSPORTS:
            for b in test_run.BUCKETS:
                held = t not in dev_run.TRANSPORTS or b not in dev_run.BUCKETS
                self.assertEqual(data.held_out(synthetic.cond(3, t, b)) is not None, held, (t, b))
        for s in dev_run.SEEDS:
            for t in dev_run.TRANSPORTS:
                for b in dev_run.BUCKETS:
                    self.assertIsNone(data.held_out(synthetic.cond(s, t, b)))

    def test_another_schema_is_refused(self):
        with self.assertRaisesRegex(ValueError, "schema"):
            data.load([self.root], schema_id="strims-looped-meter/1")
        other = dict(self.schema, numeric=self.schema["numeric"][::-1])
        (self.runs[1] / "schema.json").write_text(json.dumps(other))
        with self.assertRaisesRegex(ValueError, "differs"):
            self.load()

    def test_offsets_that_dont_tile_the_tokens_are_refused(self):
        p = self.runs[0] / "tokens.bin"
        p.write_bytes(p.read_bytes() + b"\0")
        with self.assertRaisesRegex(ValueError, "past its last reading"):
            self.load()
        p.write_bytes(p.read_bytes()[:-9])
        with self.assertRaisesRegex(ValueError, "offsets"):
            self.load()


if __name__ == "__main__":
    unittest.main()
