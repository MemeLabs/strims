# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The looped meter's token dumps (meter_bench sim --dump-tokens, the format
hack/looped-meter/tokens.py reads) as arrays for training, and padded
batches of them. tokens.py builds a list per token, too slow for DEV's
millions; this reads the same format into numpy, offsets checked as
tokens.py checks them (tests/test_data.py holds the two to the same
readings).

    data = load(["target/looped-meter/dev/data"])
    train, val = data.split(val_seeds={7, 8})
    numeric, categorical, lengths, target = train.batch(indices)

load() walks each root for run directories (those holding tokens.jsonl)
and keeps every reading whose truth is a positive number of bytes per
second: the rest have no log2 to learn. Its target is log2(truth). Every
run must follow one schema, strims-looped-meter/2 unless told another, and
a run whose condition.json is one of TEST's is refused: TEST is held out of
training. TEST's conditions are test_run.py's: its seeds (101-132), and the
transports and buckets it runs that DEV (dev_run.py) doesn't (firefox and
str0m, dsl and powerboost).

The tokens are kept as read, float64, every kept reading's in turn
(Data.numeric [tokens, F], Data.categorical [tokens, C]), and a reading
is its first token's index and its n. A batch pads its readings to its
longest (or to `pad`): pad tokens' fields are 0, and lengths say where
each reading ends, which model.LoopedNet masks.
"""

import json
import math
import os
import sys
from dataclasses import dataclass
from pathlib import Path

import numpy as np
import torch

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import dev_run  # noqa: E402
import test_run  # noqa: E402

SCHEMA_ID = "strims-looped-meter/2"
# TEST's conditions, which training never reads: its seeds, and what it runs
# beyond DEV.
HELD_SEEDS = test_run.SEEDS
HELD_TRANSPORTS = tuple(t for t in test_run.TRANSPORTS if t not in dev_run.TRANSPORTS)
HELD_BUCKETS = tuple(b for b in test_run.BUCKETS if b not in dev_run.BUCKETS)


def find_runs(roots):
    """Every run directory under `roots` (one holding tokens.jsonl), sorted."""
    out = set()
    for root in roots:
        root = Path(root)
        if not root.is_dir():
            raise ValueError(f"{root}: not a directory")
        for d, _, files in os.walk(root):
            if "tokens.jsonl" in files:
                out.add(Path(d).resolve())
    return sorted(out)


def condition(run):
    """The run's condition.json, or {} without one."""
    p = Path(run) / "condition.json"
    return json.loads(p.read_text()) if p.exists() else {}


def held_out(cond):
    """Why the condition is TEST's, or None."""
    if cond.get("seed") in HELD_SEEDS:
        return f"seed {cond['seed']}"
    if cond.get("transport") in HELD_TRANSPORTS:
        return f"transport {cond['transport']}"
    bucket = (cond.get("bucket") or {}).get("kind")
    if bucket in HELD_BUCKETS:
        return f"bucket {bucket}"
    return None


def index(run, nf, nc):
    """The run's readings as tokens.jsonl lists them, each checked against
    tokens.bin's size as tokens.read checks them: [(entry, numeric offset,
    categorical offset)]."""
    size = os.path.getsize(Path(run) / "tokens.bin")
    out, at = [], 0
    with open(Path(run) / "tokens.jsonl") as f:
        for i, line in enumerate(f):
            e = json.loads(line)
            n, a, b = e["n"], e["numeric"], e["categorical"]
            end = b + 4 * n * nc
            if n < 1 or a != at or b != a + 8 * n * nf or end > size:
                raise ValueError(f"{run}: reading {i}: offsets {a}, {b} for {n} tokens at byte {at} of {size}")
            out.append((e, a, b))
            at = end
    if at != size:
        raise ValueError(f"{run}: tokens.bin has {size - at} bytes past its last reading")
    return out


@dataclass
class Data:
    schema: dict
    runs: list
    numeric: np.ndarray  # [tokens, F] float64
    categorical: np.ndarray  # [tokens, C] int64
    start: np.ndarray  # [readings] a reading's first token
    n: np.ndarray  # [readings]
    target: np.ndarray  # [readings] log2(truth)
    seed: np.ndarray  # [readings] its run's seed
    run: np.ndarray  # [readings] its run, an index into runs
    t: np.ndarray  # [readings] its time, µs

    def __len__(self):
        return len(self.n)

    def subset(self, keep):
        """The readings `keep` selects (a mask or indices), sharing the
        tokens."""
        return Data(
            self.schema,
            self.runs,
            self.numeric,
            self.categorical,
            self.start[keep],
            self.n[keep],
            self.target[keep],
            self.seed[keep],
            self.run[keep],
            self.t[keep],
        )

    def split(self, val_seeds):
        """(train, val): the readings of runs whose seed isn't in
        `val_seeds`, and those whose is."""
        val = np.isin(self.seed, list(val_seeds))
        return self.subset(~val), self.subset(val)

    def batch(self, idx, pad=None):
        """Readings `idx` padded to `pad` tokens (their longest by default):
        numeric [B, T, F] float64, categorical [B, T, C] long, lengths [B]
        long and target [B] float64, as tensors."""
        idx = np.asarray(idx, dtype=np.int64)
        n = self.n[idx]
        t = int(n.max()) if pad is None else int(pad)
        if t < int(n.max()):
            raise ValueError(f"pad {t} is below a reading's {int(n.max())} tokens")
        pos = np.arange(t)[None, :]
        real = pos < n[:, None]
        tok = np.where(real, self.start[idx][:, None] + pos, 0)
        num = self.numeric[tok]
        num[~real] = 0.0
        cat = self.categorical[tok]
        cat[~real] = 0
        return (
            torch.from_numpy(num),
            torch.from_numpy(cat),
            torch.from_numpy(n.astype(np.int64)),
            torch.from_numpy(self.target[idx].astype(np.float64)),
        )


def load(roots, schema_id=SCHEMA_ID, stride=1):
    """The readings with a positive truth of every run under `roots`
    (every `stride`-th of them per run), as Data."""
    runs = find_runs(roots)
    if not runs:
        raise ValueError(f"no token dumps under {', '.join(map(str, roots))}")
    schema = None
    plan = []
    for run in runs:
        s = json.loads((run / "schema.json").read_text())
        if s.get("id") != schema_id:
            raise ValueError(f"{run}: schema {s.get('id')!r}, expected {schema_id!r}")
        if schema is None:
            schema = s
        elif s != schema:
            raise ValueError(f"{run}: its schema differs from {runs[0]}'s")
        cond = condition(run)
        why = held_out(cond)
        if why:
            raise ValueError(f"{run}: a TEST condition ({why}): TEST is held out of training")
        seed = cond.get("seed")
        if seed is None:
            raise ValueError(f"{run}: condition.json names no seed")
        nf, nc = len(schema["numeric"]), len(schema["categorical"])
        kept = [x for x in index(run, nf, nc) if x[0]["truth"] is not None and x[0]["truth"] > 0][::stride]
        plan.append((run, seed, kept))
    nf, nc = len(schema["numeric"]), len(schema["categorical"])
    total = sum(x[0]["n"] for _, _, kept in plan for x in kept)
    readings = sum(len(kept) for _, _, kept in plan)
    numeric = np.empty((total, nf), dtype=np.float64)
    categorical = np.empty((total, nc), dtype=np.int64)
    start = np.empty(readings, dtype=np.int64)
    n = np.empty(readings, dtype=np.int64)
    target = np.empty(readings, dtype=np.float64)
    seeds = np.empty(readings, dtype=np.int64)
    which = np.empty(readings, dtype=np.int64)
    t = np.empty(readings, dtype=np.int64)
    at, r = 0, 0
    for ri, (run, seed, kept) in enumerate(plan):
        with open(run / "tokens.bin", "rb") as f:
            raw = f.read()
        for e, a, b in kept:
            k = e["n"]
            numeric[at : at + k] = np.frombuffer(raw, dtype="<f8", count=k * nf, offset=a).reshape(k, nf)
            categorical[at : at + k] = np.frombuffer(raw, dtype="<u4", count=k * nc, offset=b).reshape(k, nc)
            start[r], n[r], seeds[r], which[r], t[r] = at, k, seed, ri, e["t"]
            target[r] = math.log2(e["truth"])
            at += k
            r += 1
    return Data(schema, [str(x) for x in runs], numeric, categorical, start, n, target, seeds, which, t)
