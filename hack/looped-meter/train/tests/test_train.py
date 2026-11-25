# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""train.py over a tiny dump written here: two steps from random weights
(one batch an epoch, two epochs) export a file of the template's
architecture (its masks, every head at the default scale) with its meta,
which reads back as the trained net over every R, and which the meter
loads: meter_bench loads it in dev_run.py's check condition (steady, seed 1,
tcp, no bucket; one run, its output deleted unread), through LoopedMeter's
validation. The init is seeded and takes no stored weight from the
template, scales included; the step budget stops training, the same seed
trains the same net, and the wall, counted from the command's start, cuts
it short and says so; standardisation folds into the embedding exactly
enough, and a field without spread keeps a zero row; the data's digest
reads the tokens and the bench that made them; a template whose fields,
schema or cost the meter would refuse is refused before the dumps are
read, and so is a budget of nothing.

  uv run --project hack/looped-meter/train --locked python -m unittest discover -s hack/looped-meter/train/tests
"""

import json
import math
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
TRAIN = HERE.parent
TOOLS = TRAIN.parent
REPO = TOOLS.parent.parent
sys.path.insert(0, str(TRAIN))
sys.path.insert(0, str(TOOLS))
sys.path.insert(0, str(HERE))

import numpy as np  # noqa: E402
import torch  # noqa: E402

import data  # noqa: E402
import dev_run  # noqa: E402
import model  # noqa: E402
import synthetic  # noqa: E402
import train  # noqa: E402


def stored(w):
    """Every f64 a weights file stores, as strims-looped counts them
    (Net::weight_count: every tensor's values and each head's scale), with
    its path."""
    out = []

    def tensor(path, t):
        out.extend((f"{path}[{i}]", float(x)) for i, x in enumerate(t["data"]))

    e = w["embedding"]
    tensor("embedding.bias", e["bias"])
    tensor("embedding.numeric", e["numeric"])
    for c, t in enumerate(e["tables"]):
        tensor(f"embedding.tables[{c}]", t)
    for i, layer in enumerate(w["layers"]):
        for h, head in enumerate(layer["heads"]):
            for name in ("q", "k", "v"):
                tensor(f"layers[{i}].heads[{h}].{name}", head[name])
            out.append((f"layers[{i}].heads[{h}].scale", float(head["scale"])))
        for name in ("o", "w1", "b1", "w2", "b2"):
            tensor(f"layers[{i}].{name}", layer[name])
    tensor("readout.w", w["readout"]["w"])
    tensor("readout.b", w["readout"]["b"])
    return out


def marked(t, value):
    """The template `t` with every stored value, scales too, `value`."""
    t = json.loads(json.dumps(t))

    def fill(x):
        x["data"] = [value] * len(x["data"])

    e = t["embedding"]
    fill(e["bias"])
    fill(e["numeric"])
    for x in e["tables"]:
        fill(x)
    for layer in t["layers"]:
        for head in layer["heads"]:
            for name in ("q", "k", "v"):
                fill(head[name])
            head["scale"] = value
        for name in ("o", "w1", "b1", "w2", "b2"):
            fill(layer[name])
    fill(t["readout"]["w"])
    fill(t["readout"]["b"])
    return t


class Clock:
    """A clock that moves only when told."""

    def __init__(self):
        self.t = 0.0

    def __call__(self):
        return self.t


class Train(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.tmp = Path(d.name)
        self.root = self.tmp / "dumps"
        # Up to 8 tokens: one R (the template's 1 + ceil(n/8)), one batch.
        synthetic.dumps(self.root, seeds=(1, 2, 7), count=5, n_max=8)
        self.template = self.tmp / "template.json"
        self.template.write_text(json.dumps(synthetic.template()))
        self.out = self.tmp / "trained.json"

    def cli(self, *extra, root=None, clock=None):
        lines = []
        kw = {"clock": clock} if clock else {}
        code = train.main(
            [
                "--arch",
                str(self.template),
                "--out",
                str(self.out),
                "--data",
                str(root or self.root),
                "--epochs",
                "2",
                "--patience",
                "5",
                "--batch",
                "64",
                "--threads",
                "2",
                *extra,
            ],
            log=lines.append,
            **kw,
        )
        return code, lines

    def test_two_steps_export_the_templates_architecture(self):
        code, lines = self.cli()
        self.assertEqual(code, 0)
        w = json.loads(self.out.read_text())
        a, t = model.arch_of(w), model.arch_of(json.loads(self.template.read_text()))
        # The template's shapes, masks and loop rule; every head at
        # 1/sqrt(d_k), the template's causal head's 0.4 among them.
        self.assertEqual(a, train.architecture(t))
        self.assertEqual([la.masks for la in a.layers], [la.masks for la in t.layers])
        self.assertEqual(t.layers[0].scales, (0.5, 0.4))
        self.assertEqual(a.layers[0].scales, (0.5, 0.5))
        m = w["meta"]
        self.assertEqual(m["schema"], "strims-looped-meter/2")
        self.assertEqual((m["train_seed"], m["train_epochs"], m["train_steps"]), ("1", "2", "2"))
        self.assertEqual((m["train_stopped"], m["train_cut_short"]), ("epochs", "no"))
        self.assertEqual(m["train_budget"], "steps 1800 epochs 2 patience 5")
        self.assertEqual((m["train_threads"], m["train_torch"]), ("2", torch.__version__))
        self.assertEqual(m["train_init"], train.INIT)
        self.assertIn("every head's scale 1/sqrt(d_k), fixed", m["train_init"])
        self.assertEqual(m["train_flat_fields"], "")
        self.assertEqual(m["train_val_seeds"], "7,8")
        self.assertEqual(m["train_data"], str(self.root.resolve()))
        self.assertEqual((m["train_data_runs"], m["train_data_readings"]), ("3", "15"))
        self.assertEqual(m["train_data_sha256"], train.data_digest(data.find_runs([self.root]), [self.root]))
        self.assertTrue(all(isinstance(v, str) for v in m.values()))
        self.assertTrue(math.isfinite(float(m["train_val_loss"])))
        self.assertIn("read back over R 2, out[0] within", lines[-1])
        # The fold's rounding alone between the file and the trained net.
        self.assertLess(float(lines[-1].rsplit("within ", 1)[1]), 1e-9)

    def test_the_same_seed_trains_the_same_net(self):
        def net():
            w = json.loads(self.out.read_text())
            w["meta"] = {k: v for k, v in w.pop("meta").items() if k != "train_wall"}
            return w

        self.cli("--batch", "4")
        a = net()
        self.cli("--batch", "4")
        self.assertEqual(net(), a)
        self.cli("--batch", "4", "--seed", "2")
        self.assertNotEqual(net()["embedding"], a["embedding"])

    def test_no_weight_comes_from_the_template(self):
        self.cli("--epochs", "1")
        plain = json.loads(self.out.read_text())
        self.template.write_text(json.dumps(marked(synthetic.template(), 1e3)))
        self.cli("--epochs", "1")
        w = json.loads(self.out.read_text())
        values = stored(w)
        net = model.LoopedNet.from_weights(w)
        heads = sum(la.heads for la in net.arch.layers)
        self.assertEqual(len(values), sum(p.numel() for p in net.parameters()) + heads)
        # A template of other weights, every one of them, trains the same net.
        self.assertEqual(values, stored(plain))
        for path, x in values:
            if path == "readout.b[0]":
                # The documented init: the training targets' mean.
                self.assertAlmostEqual(x, float(np.log2([1e5 * (1 + i % 7) for i in range(5)]).mean()), delta=0.5)
                continue
            self.assertLess(abs(x), 100, path)
            if path.endswith(".scale"):
                self.assertEqual(x, 1 / math.sqrt(4), path)

    def test_the_init_is_standard(self):
        arch = model.arch_of(synthetic.template(d=64))
        net = model.LoopedNet(arch)
        flat = torch.zeros(arch.numeric, dtype=torch.bool)
        flat[[3, 7]] = True
        train.init(net, torch.Generator().manual_seed(3), 20.0, 4, flat)
        net.requires_grad_(False)
        m = net.layers[0]
        self.assertAlmostEqual(float(m.q.std()), 1 / 8, delta=0.01)
        self.assertAlmostEqual(float(m.w1.std()), 1 / 8, delta=0.01)
        # o and w2 scaled by 1/sqrt(2 * layers * R) = 1/sqrt(8).
        self.assertAlmostEqual(float(m.o.std()), 1 / math.sqrt(8) / math.sqrt(8), delta=0.02)
        self.assertAlmostEqual(float(m.w2.std()), 1 / 4 / math.sqrt(8), delta=0.02)
        self.assertAlmostEqual(float(net.emb_numeric[~flat].std()), 1 / math.sqrt(125), delta=0.005)
        self.assertTrue((net.emb_numeric[flat] == 0).all())
        self.assertEqual(float(net.readout_b[0]), 20.0)
        self.assertEqual(float(net.readout_b[1]), 0.0)
        self.assertTrue((m.b1 == 0).all() and (m.b2 == 0).all() and (net.emb_bias == 0).all())

    def test_the_fold_reads_raw_fields_as_the_net_reads_standardised_ones(self):
        d = data.load([self.root])
        shift, inv = train.standardisation(d)
        arch = model.arch_of(synthetic.template())
        net = model.LoopedNet(arch)
        train.init(net, torch.Generator().manual_seed(1), 17.0, 2)
        folded = train.fold(net, shift, inv)
        idx = list(range(len(d)))
        with torch.no_grad():
            a, _ = train.predict(net, shift, inv, d, idx)
            num, cat, lengths, _ = d.batch(idx)
            b, _ = folded(num, cat, lengths)
        self.assertLess(float((a - b[:, 0]).abs().max()), 1e-9)

    def test_a_field_without_spread_keeps_a_zero_row(self):
        root = self.tmp / "flat"
        # Raw field 0 and its lg are 5 and lg 5 in every token.
        synthetic.dumps(root, seeds=(1, 2, 7), count=5, n_max=8, flat=(0,))
        d = data.load([root])
        shift, inv = train.standardisation(d.split((7, 8))[0])
        self.assertEqual(inv[:2].tolist(), [0.0, 0.0])
        self.assertTrue((inv[2:] > 0).all())
        opts = train.Options(epochs=3, batch=4, threads=2)
        result = train.train(model.arch_of(synthetic.template()), d, opts, log=lambda *_: None)
        self.assertEqual(result.flat, ["f0", "f0_lg"])
        self.assertTrue((result.trained.emb_numeric[:2] == 0).all())
        self.assertTrue((result.trained.emb_numeric[2:] != 0).all())
        self.cli(root=root)
        w = json.loads(self.out.read_text())
        rows = torch.tensor(w["embedding"]["numeric"]["data"]).reshape(w["embedding"]["numeric"]["shape"])
        self.assertTrue((rows[:2] == 0).all())
        self.assertEqual(w["meta"]["train_flat_fields"], "f0,f0_lg")
        # The export ignores the field: another value of it reads the same.
        net = model.LoopedNet.from_weights(w)
        num, cat, lengths, _ = d.batch(list(range(len(d))))
        other = num.clone()
        other[..., :2] = 1e6
        with torch.no_grad():
            self.assertTrue(torch.equal(net(num, cat, lengths)[0], net(other, cat, lengths)[0]))

    def test_the_step_budget_stops_training(self):
        # 10 training readings in batches of 4: 3 steps an epoch.
        self.cli("--steps", "4", "--epochs", "10", "--batch", "4")
        m = json.loads(self.out.read_text())["meta"]
        self.assertEqual((m["train_steps"], m["train_epochs"], m["train_stopped"]), ("4", "2", "steps"))
        self.assertEqual(m["train_cut_short"], "no")

    def ticking(self, clock, seconds):
        """train.predict, each call `seconds` on `clock`."""
        real = train.predict

        def predict(*args):
            clock.t += seconds
            return real(*args)

        return mock.patch.object(train, "predict", predict)

    def test_the_wall_cuts_training_short_and_says_so(self):
        clock = Clock()
        # Each step and evaluation batch 10 s: 3 steps an epoch fit a 100 s
        # wall less 30 s for the export, but not 3 epochs of them.
        with self.ticking(clock, 10.0):
            code, lines = self.cli("--wall", "100", "--epochs", "3", "--batch", "4", clock=clock)
        self.assertEqual(code, 0)
        m = json.loads(self.out.read_text())["meta"]
        self.assertEqual((m["train_stopped"], m["train_cut_short"]), ("wall", "yes"))
        self.assertEqual(m["train_wall_limit"], "100.0")
        self.assertLess(int(m["train_steps"]), 9)
        self.assertGreaterEqual(int(m["train_steps"]), 1)
        # The whole command, export and read-back included, inside the wall.
        self.assertLessEqual(clock.t, 100)
        self.assertTrue(any("cut training short" in line for line in lines))

    def test_the_wall_counts_from_the_commands_start(self):
        clock = Clock()
        real = data.load

        def slow(*args, **kw):
            clock.t += 90
            return real(*args, **kw)

        with mock.patch.object(train.data_mod, "load", slow):
            with self.assertRaisesRegex(ValueError, "left no time for a step"):
                self.cli("--wall", "100", clock=clock)
        self.assertFalse(self.out.exists())

    def test_a_budget_of_nothing_is_refused(self):
        for flag in ("--epochs", "--steps", "--patience", "--batch", "--threads", "--stride"):
            with self.assertRaisesRegex(ValueError, f"{flag} 0: at least 1"):
                self.cli(flag, "0")
        with self.assertRaisesRegex(ValueError, "--wall"):
            self.cli("--wall", "0")
        self.assertFalse(self.out.exists())

    def test_the_export_is_checked_over_every_r(self):
        root = self.tmp / "long"
        # Up to 16 tokens: R 2 (n <= 8) and 3.
        synthetic.dumps(root, seeds=(1, 2, 7, 8), count=12, n_max=16)
        code, lines = self.cli(root=root)
        self.assertEqual(code, 0)
        d = data.load([root])
        _, va = d.split((7, 8))
        rs = sorted(set(train.passes_of(model.arch_of(synthetic.template()).loops, va.n).tolist()))
        self.assertEqual(rs, [2, 3])
        self.assertIn("read back over R 2,3, out[0] within", lines[-1])
        result = train.train(model.arch_of(synthetic.template()), d, train.Options(epochs=1, threads=2), log=lambda *_: None)
        train.export(result, {"schema": d.schema["id"]}, self.out)
        diff, covered = train.check_export(self.out, result, d, train.Options())
        self.assertEqual(covered, rs)
        self.assertLess(diff, 1e-9)

    def test_the_data_digest_reads_the_tokens_and_the_bench(self):
        runs = data.find_runs([self.root])
        digest = train.data_digest(runs, [self.root])
        # The same dumps elsewhere: the same digest.
        copy = self.tmp / "copy"
        shutil.copytree(self.root, copy)
        self.assertEqual(train.data_digest(data.find_runs([copy]), [copy]), digest)
        # A token's byte, the size unchanged.
        p = runs[0] / "tokens.bin"
        raw = bytearray(p.read_bytes())
        raw[20] ^= 1
        p.write_bytes(bytes(raw))
        changed = train.data_digest(runs, [self.root])
        self.assertNotEqual(changed, digest)
        # The bench that made them, where data.json names it.
        (self.root / "data.json").write_text(json.dumps({"bench_sha256": "a" * 64}))
        a = train.data_digest(runs, [self.root])
        (self.root / "data.json").write_text(json.dumps({"bench_sha256": "b" * 64}))
        b = train.data_digest(runs, [self.root])
        self.assertEqual(len({changed, a, b}), 3)
        self.assertEqual(train.bench_shas([self.root, copy]), ["b" * 64, ""])
        self.cli()
        self.assertEqual(json.loads(self.out.read_text())["meta"]["train_data_bench_sha256"], "b" * 64)

    def test_a_batch_shares_its_readings_r(self):
        r = [2, 3, 2, 2, 5, 3, 2]
        got = train.batches(r, 2, np.random.default_rng(1))
        self.assertEqual(sorted(i for b in got for i in b), list(range(7)))
        for b in got:
            self.assertEqual(len({r[i] for i in b}), 1)
            self.assertLessEqual(len(b), 2)
        self.assertEqual([list(b) for b in train.batches(r, 3)], [[0, 2, 3], [6], [1, 5], [4]])

    def unread(self):
        """data.load, failing the test if anything calls it."""
        return mock.patch.object(train.data_mod, "load", side_effect=AssertionError("the dumps were read"))

    def test_a_template_of_other_fields_is_refused(self):
        self.template.write_text(json.dumps(synthetic.template(schema_=synthetic.schema(raw=4))))
        with self.unread(), self.assertRaisesRegex(ValueError, "numeric fields"):
            self.cli()

    def test_a_template_past_the_flop_cap_is_refused_before_the_dumps_are_read(self):
        t = synthetic.template(d_hidden=4096)
        self.assertGreater(model.flops(model.arch_of(t), 45), 20_000_000)
        self.template.write_text(json.dumps(t))
        with self.unread(), self.assertRaisesRegex(ValueError, r"FLOPs over 45 tokens, past the meter's cap of 20000000"):
            self.cli()
        # Just under the cap trains.
        t = synthetic.template(d_hidden=1024)
        self.assertLessEqual(model.flops(model.arch_of(t), 45), 20_000_000)
        self.template.write_text(json.dumps(t))
        self.assertEqual(self.cli("--epochs", "1")[0], 0)

    def test_a_template_of_another_schema_is_refused(self):
        t = synthetic.template()
        t["meta"]["schema"] = "strims-looped-meter/1"
        self.template.write_text(json.dumps(t))
        with self.unread(), self.assertRaisesRegex(ValueError, "written for schema 'strims-looped-meter/1'"):
            self.cli()

    def test_the_meter_loads_the_export(self):
        self.cli()
        bench = dev_run.Bench(REPO)
        bench.build(dev_run.BUILD_LIMIT)
        check = REPO / "target" / "looped-meter" / "train-check"
        shutil.rmtree(check, ignore_errors=True)
        check.mkdir(parents=True)
        self.addCleanup(shutil.rmtree, check, True)
        weights = check / "trained.json"
        shutil.copy(self.out, weights)
        ok, err = bench.sim(dev_run.check_args(check / "out", weights), dev_run.CHECK_LIMIT)
        self.assertTrue(ok, err)
        # A file the meter refuses fails the same check.
        bad = json.loads(self.out.read_text())
        bad["meta"]["schema"] = "strims-looped-meter/1"
        weights.write_text(json.dumps(bad))
        shutil.rmtree(check / "out")
        ok, err = bench.sim(dev_run.check_args(check / "out", weights), dev_run.CHECK_LIMIT)
        self.assertFalse(ok)
        self.assertIn("strims-looped-meter/1", err)


if __name__ == "__main__":
    unittest.main()
