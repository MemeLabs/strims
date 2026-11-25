# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""model.py against strims-looped's runner: the runner's own fixtures
(crates/strims-looped/examples/fixture.rs, written by cargo when the tests
start) run one sequence at a time and padded together into one batch, and
every output must be within 1e-12 of the runner's, relatively, and every
final hidden state within 1e-12 of its largest entry; the worst of each is
printed. model.flops counts each run's FLOPs as the runner did. The weights
file reads back as written.

  uv run --project hack/looped-meter/train --locked python -m unittest discover -s hack/looped-meter/train/tests
"""

import json
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
TRAIN = HERE.parent
REPO = TRAIN.parent.parent.parent
sys.path.insert(0, str(TRAIN))

import torch  # noqa: E402

import model  # noqa: E402

TOLERANCE = 1e-12
# Pad tokens past every sequence's last.
PAD = 3


def f64(h):
    return struct.unpack("<d", int(h, 16).to_bytes(8, "little"))[0]


def floats(hexes):
    return torch.tensor([f64(h) for h in hexes], dtype=torch.float64)


def write_fixtures(out):
    """The runner's fixtures, by its example, into `out`."""
    subprocess.run(
        ["cargo", "run", "--quiet", "-p", "strims-looped", "--example", "fixture", "--", str(out)],
        cwd=REPO,
        check=True,
        timeout=600,
    )
    return json.loads(Path(out).read_text())


def inputs(net, runs, t):
    """The runs' tokens padded to t: numeric, categorical, lengths."""
    a = net.arch
    nf, nc = a.numeric, len(a.categorical)
    num = torch.zeros(len(runs), t, nf, dtype=torch.float64)
    cat = torch.zeros(len(runs), t, nc, dtype=torch.long)
    for i, r in enumerate(runs):
        n = r["n"]
        if nf:
            num[i, :n] = floats(r["numeric"]).reshape(n, nf)
        if nc:
            cat[i, :n] = torch.tensor(r["categorical"], dtype=torch.long).reshape(n, nc)
    return num, cat, torch.tensor([r["n"] for r in runs], dtype=torch.long)


def differences(out, hidden, run, d):
    """(out's largest relative difference, hidden's largest difference over
    its largest entry) from the runner's."""
    ro = floats(run["out"])
    rh = floats(run["hidden"]).reshape(run["n"], d)
    do = ((out - ro).abs() / ro.abs().clamp_min(torch.finfo(torch.float64).tiny)).max().item()
    scale = rh.abs().max().item()
    dh = (hidden - rh).abs().max().item() / scale if scale else (hidden - rh).abs().max().item()
    return do, dh


class Parity(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        d = tempfile.TemporaryDirectory()
        cls.addClassCleanup(d.cleanup)
        cls.fixtures = write_fixtures(Path(d.name) / "fixtures.json")
        assert cls.fixtures["format"] == "strims-looped-fixture/1"

    def test_the_cases_cover_the_runners_shapes(self):
        archs = [model.arch_of(json.loads(c["weights"])) for c in self.fixtures["cases"]]
        masks = {m for a in archs for la in a.layers for m in la.masks}
        self.assertEqual(masks, {"none", "causal"})
        self.assertTrue(any(not a.layers for a in archs))
        self.assertTrue(any(la.heads == 0 for a in archs for la in a.layers))
        self.assertTrue(any(la.d_hidden == 0 for a in archs for la in a.layers))
        self.assertTrue(any(a.numeric == 122 and a.categorical == (3, 2, 2) for a in archs))
        self.assertTrue(any(r["loops"] == 0 for c in self.fixtures["cases"] for r in c["runs"]))

    def test_outputs_match_the_runner_alone_and_padded(self):
        worst = {"out": (0.0, ""), "hidden": (0.0, "")}
        for case in self.fixtures["cases"]:
            net = model.LoopedNet.from_weights(json.loads(case["weights"]))
            runs, d = case["runs"], net.arch.d
            for r in runs:
                self.assertEqual(net.arch.loops.count(r["n"]), r["loops"], (case["name"], r["n"]))
            # One at a time, unpadded; then every run in one batch, padded
            # past the longest, so each shorter one has pads to mask.
            num, cat, lengths = inputs(net, runs, max(r["n"] for r in runs) + PAD)
            with torch.no_grad():
                alone = [net(num[i : i + 1, : r["n"]], cat[i : i + 1, : r["n"]], lengths[i : i + 1]) for i, r in enumerate(runs)]
                out, hidden = net(num, cat, lengths)
            for i, r in enumerate(runs):
                for how, (o, h) in (("alone", (alone[i][0][0], alone[i][1][0])), ("padded", (out[i], hidden[i, : r["n"]]))):
                    do, dh = differences(o, h, r, d)
                    where = f"{case['name']} n={r['n']} {how}"
                    worst["out"] = max(worst["out"], (do, where))
                    worst["hidden"] = max(worst["hidden"], (dh, where))
                    self.assertLessEqual(do, TOLERANCE, where)
                    self.assertLessEqual(dh, TOLERANCE, where)
        print(
            f"\nparity: worst out {worst['out'][0]:.2e} relative ({worst['out'][1]}),"
            f" worst hidden {worst['hidden'][0]:.2e} of its largest entry ({worst['hidden'][1]})",
            file=sys.stderr,
        )

    def test_the_flop_count_is_the_runners(self):
        for case in self.fixtures["cases"]:
            arch = model.arch_of(json.loads(case["weights"]))
            for r in case["runs"]:
                self.assertEqual(model.flops(arch, r["n"]), r["flops"], (case["name"], r["n"]))

    def test_a_pad_changes_no_real_token(self):
        case = next(c for c in self.fixtures["cases"] if c["name"] == "meter-shaped")
        net = model.LoopedNet.from_weights(json.loads(case["weights"]))
        r = case["runs"][1]
        num, cat, lengths = inputs(net, [r], r["n"] + 20)
        # Pads of large values change nothing either: their scores are -inf.
        num[0, r["n"] :] = 1e6
        cat[0, r["n"] :, 0] = 2
        with torch.no_grad():
            a = net(num[:, : r["n"]], cat[:, : r["n"]], lengths)
            b = net(num, cat, lengths)
        torch.testing.assert_close(b[0], a[0], rtol=TOLERANCE, atol=0)
        torch.testing.assert_close(b[1][0, : r["n"]], a[1][0], rtol=TOLERANCE, atol=0)

    def test_the_weights_file_reads_back_as_written(self):
        for case in self.fixtures["cases"]:
            w = json.loads(case["weights"])
            net = model.LoopedNet.from_weights(w)
            again = json.loads(json.dumps(net.to_weights(w.get("meta")), allow_nan=False))
            back = model.LoopedNet.from_weights(again)
            for (name, a), (_, b) in zip(net.named_parameters(), back.named_parameters()):
                self.assertTrue(torch.equal(a, b), (case["name"], name))
            self.assertEqual(model.arch_of(again), net.arch)
            # Every value as the runner wrote it.
            self.assertEqual(again["embedding"], w["embedding"])
            self.assertEqual(again["readout"], w["readout"])
            for la, lb in zip(again["layers"], w["layers"]):
                self.assertEqual(la, lb)


class Weights(unittest.TestCase):
    def test_a_head_without_scale_or_mask_takes_the_defaults(self):
        w = {
            "format": "strims-looped/1",
            "d": 2,
            "numeric": 1,
            "categorical": [],
            "out": 1,
            "loops": {"c": 1, "lin": 0, "div": 1, "log2": 0},
            "embedding": {"bias": {"shape": [2], "data": [0, 0]}, "numeric": {"shape": [1, 2], "data": [1, 0]}, "tables": []},
            "layers": [
                {
                    "d_k": 4,
                    "d_hidden": 1,
                    "heads": [{"q": {"shape": [2, 4], "data": [0] * 8}, "k": {"shape": [2, 4], "data": [0] * 8}, "v": {"shape": [2, 4], "data": [0] * 8}}],
                    "o": {"shape": [4, 2], "data": [0] * 8},
                    "w1": {"shape": [1, 2], "data": [0, 0]},
                    "b1": {"shape": [1], "data": [0]},
                    "w2": {"shape": [2, 1], "data": [0, 0]},
                    "b2": {"shape": [2], "data": [0, 0]},
                }
            ],
            "readout": {"w": {"shape": [1, 2], "data": [1, 0]}, "b": {"shape": [1], "data": [0.5]}},
        }
        a = model.arch_of(w)
        self.assertEqual(a.layers[0].masks, ("none",))
        self.assertEqual(a.layers[0].scales, (0.5,))
        net = model.LoopedNet.from_weights(w)
        out, _ = net(torch.tensor([[[3.0]]], dtype=torch.float64), torch.zeros(1, 1, 0, dtype=torch.long), torch.tensor([1]))
        self.assertEqual(out.item(), 3.5)

    def test_a_wrong_shape_is_refused(self):
        w = json.loads(json.dumps(Weights.small()))
        w["readout"]["w"]["shape"] = [2, 2]
        with self.assertRaises(ValueError):
            model.LoopedNet.from_weights(w)

    @staticmethod
    def small():
        return {
            "format": "strims-looped/1",
            "d": 2,
            "numeric": 0,
            "categorical": [],
            "out": 1,
            "loops": {"c": 0, "lin": 0, "div": 1, "log2": 0},
            "embedding": {"bias": {"shape": [2], "data": [1, 2]}, "numeric": {"shape": [0, 2], "data": []}, "tables": []},
            "layers": [],
            "readout": {"w": {"shape": [1, 2], "data": [1, 1]}, "b": {"shape": [1], "data": [0]}},
        }


if __name__ == "__main__":
    unittest.main()
