#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Trains a looped meter net from random weights on DEV token dumps and
exports it as a strims-looped/1 weights file the meter loads.

    uv run --project hack/looped-meter/train --locked \\
        python hack/looped-meter/train/train.py --arch <weights.json> --out <trained.json>
        [--data <dir> ...] [--seed 1] [--val-seeds 7,8] [--steps 1800]
        [--epochs 200] [--patience 5] [--wall 840] [--threads N] [--batch 256]
        [--lr 1e-3] [--weight-decay 0.01] [--loss huber|mse] [--delta 0.5]
        [--stride 1]

The architecture is the --arch file's: d, the heads with their d_k and
masks, d_hidden, the layers, F and C (which must be the dumps' schema's),
the loop rule and the readout's length. None of its weights is read, and
strims-looped stores a head's scale as a weight (Net::weight_count), so
every head takes the default scale 1/sqrt(d_k), fixed, not trained; every
other tensor starts at random. Before the dumps are read the template must
pass the meter's own check (strims-ppspp's looped_meter::check): its
meta.schema, where it names one, the dumps' schema, which must be the
meter's (strims-looped-meter/2), and its FLOPs over the schema's max_tokens
(45), by strims-looped's counting rule (model.flops), at most the schema's
max_flops (20 MFLOP). --data (repeatable) names directories of token dumps,
dev_run.py data's by default (this checkout's target/looped-meter/dev/data);
data.py reads them (readings with a positive truth, target log2(truth),
TEST's conditions refused).

Inputs. Each numeric field is standardised over the training readings'
tokens, x' = (x - mean) / std, and the export folds it into the embedding
(E_f / std_f, and the bias less sum_f mean_f E_f / std_f), so the file reads
the raw tokens. A field without spread in training (std 0, or under 1e-12 of
its mean) is read as 0 and its embedding row is 0 from the init on (its
gradient is exactly 0), so the export ignores it; meta's train_flat_fields
names those fields.

Initialisation (seeded by --seed, as is the batches' order): every matrix
entry is normal with variance 1/fan_in (LeCun): q, k, v, w1 and the
readout over d, o over heads·d_k, w2 over d_hidden, the embedding's rows
and tables over F + C (so h0 has unit variance); o and w2, the residual
branches' outputs, are scaled down a further 1/sqrt(2·layers·R), R the
passes over the longest training reading (GPT-2's residual scaling, over
the passes the shared block makes). Biases start at 0 but the readout's
first, which starts at the training targets' mean. meta's train_init states
the rule.

Training: out[0] against log2(truth), Huber (--delta, in log2 units) or
MSE, AdamW (--lr, betas 0.9 and 0.999, --weight-decay on the matrices
alone), gradients clipped to norm 1, mini-batches of readings that share R
(so no pass runs for a reading past its own), on CPU in float64 with
--threads threads (the cores but two by default). The runs of --val-seeds
are held out by seed, whole runs, never single readings: after each epoch
their loss decides early stopping (--patience epochs without a better one).
Training stops after --steps optimiser steps or --epochs epochs, the epoch
the step budget ends in scored as it stands, or on a loss that isn't
finite. Its budget is counted in steps, never in time, so the seed, the
options, the data, the template, --threads (torch splits its sums by
thread) and the torch build fix the net, and meta records them all.

--wall is an abort, not a budget: it bounds the whole command (reading the
dumps, training, evaluating, exporting and reading the export back) from
its start. Training stops early where the time left is under a step's, the
held-out evaluation's and CLOSING for the export, the epoch it is in scored
as it stands; meta then says train_cut_short yes and train_stopped wall.
A wall that leaves no step is an error, with nothing exported.

The export is the epoch of the lowest held-out loss; its meta holds schema
strims-looped-meter/2 and the run's record (train_*: the seed, the budget,
the epochs and steps, how training stopped, the losses, the threads, the
torch version, the init's rule, the flat fields, the template's and data's
paths and digests). It is read back and run over held-out readings of every
R they take against the trained net.

As a library: data.load(roots) reads the dumps, train(arch, data, Options())
trains, export(result, meta(...), path) writes the file.
"""

import argparse
import copy
import dataclasses
import hashlib
import json
import math
import os
import sys
import time
from dataclasses import dataclass
from pathlib import Path

import numpy as np
import torch

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent.parent
sys.path.insert(0, str(HERE))

import data as data_mod  # noqa: E402
import model  # noqa: E402

DEFAULT_DATA = REPO / "target" / "looped-meter" / "dev" / "data"
NOTE = "trained from random weights by hack/looped-meter/train"
INIT = (
    "lecun normal (variance 1/fan_in); o and w2 by 1/sqrt(2*layers*R) more; biases 0, readout.b[0] the targets'"
    " mean; every head's scale 1/sqrt(d_k), fixed; the template's masks; flat fields' embedding rows 0, held at 0"
)
# Seconds of --wall kept for the export once training stops: writing the
# file, reading it back and running it.
CLOSING = 30.0


# The default budget fits a DEV-sized run inside 14 minutes, every step
# costed at the most a reading takes. A step of a near-cap architecture
# (19.9 MFLOP at 45 tokens) over 256 readings of 45 tokens takes 298 ms on
# 14 threads (DEV's readings average 29 tokens), so 1800 steps take 536 s.
# DEV's hostile dumps hold 215,519 readings, 161,639 trained on (632 steps
# an epoch) and 53,880 held out, so 1800 steps score three held-out
# evaluations of about 21 s (forward alone, a third of a step a reading),
# 63 s. With 90 s for reading and hashing their 5.8 GiB of tokens and
# CLOSING, that is about 720 s, under the 840 s --wall.
@dataclass
class Options:
    seed: int = 1
    val_seeds: tuple = (7, 8)
    steps: int = 1800
    epochs: int = 200
    patience: int = 5
    wall: float = 840.0
    threads: int = max(1, (os.cpu_count() or 4) - 2)
    batch: int = 256
    lr: float = 1e-3
    weight_decay: float = 0.01
    loss: str = "huber"
    delta: float = 0.5
    stride: int = 1

    def check(self):
        """Refuses options that leave nothing to train or export."""
        for name in ("steps", "epochs", "patience", "threads", "batch", "stride"):
            if getattr(self, name) < 1:
                raise ValueError(f"--{name} {getattr(self, name)}: at least 1")
        if not self.wall > 0:
            raise ValueError(f"--wall {self.wall}: more than 0 s")
        if not self.val_seeds:
            raise ValueError("--val-seeds names no seed")


def sha256_file(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def bench_shas(roots):
    """The bench_sha256 of each root's data.json (dev_run.py data's record
    of the binary that made the dumps), in order, "" where it has none."""
    out = []
    for root in roots:
        try:
            out.append(str(json.loads((Path(root) / "data.json").read_text()).get("bench_sha256") or ""))
        except (OSError, ValueError, AttributeError):
            out.append("")
    return out


def data_digest(runs, roots=()):
    """sha256 over each run's index (tokens.jsonl, which names every
    reading's offsets, time and truth), schema and tokens.bin, in order,
    then each root's data.json bench_sha256 where it has one, so the same
    dumps anywhere give the same digest."""
    h = hashlib.sha256()
    for run in runs:
        run = Path(run)
        for name in ("tokens.jsonl", "schema.json", "tokens.bin"):
            h.update(bytes.fromhex(sha256_file(run / name)))
    for sha in bench_shas(roots):
        if sha:
            h.update(b"bench " + sha.encode() + b"\n")
    return h.hexdigest()


# --- the template --------------------------------------------------------


def architecture(arch):
    """The architecture trained from a template's: its own, every head at
    the default scale 1/sqrt(d_k) and its mask."""
    layers = tuple(
        dataclasses.replace(la, scales=tuple(model.default_scale(la.d_k) for _ in la.masks)) for la in arch.layers
    )
    return dataclasses.replace(arch, layers=layers)


def check_fields(arch, schema):
    """Refuses an architecture whose fields aren't the schema's."""
    nf = len(schema["numeric"])
    tables = tuple(len(c["values"]) for c in schema["categorical"])
    if arch.numeric != nf:
        raise ValueError(f"the architecture reads {arch.numeric} numeric fields, the dumps carry {nf}")
    if arch.categorical != tables:
        raise ValueError(f"the architecture's tables are {list(arch.categorical)}, the dumps' {list(tables)}")


def check_template(arch, schema, template_meta=None):
    """Refuses what the meter would refuse to load (looped_meter::check):
    another schema than the meter's, the template's meta.schema (where it
    names one) another than the dumps', other fields, or more FLOPs over
    the schema's max_tokens than its max_flops."""
    if schema.get("id") != data_mod.SCHEMA_ID:
        raise ValueError(f"the dumps' schema is {schema.get('id')!r}; the meter reads {data_mod.SCHEMA_ID!r}")
    named = template_meta.get("schema") if isinstance(template_meta, dict) else None
    if isinstance(named, str) and named != schema["id"]:
        raise ValueError(f"the template was written for schema {named!r}, the dumps follow {schema['id']!r}")
    check_fields(arch, schema)
    tokens, cap = schema.get("max_tokens"), schema.get("max_flops")
    if not (isinstance(tokens, int) and isinstance(cap, int)):
        raise ValueError(f"the dumps' schema names no max_tokens and max_flops ({tokens!r}, {cap!r})")
    cost = model.flops(arch, tokens)
    if cost > cap:
        raise ValueError(f"the architecture costs {cost} FLOPs over {tokens} tokens, past the meter's cap of {cap}")
    return cost


# --- inputs ------------------------------------------------------------


def token_mask(d):
    """A mask over d's token rows: those of its readings."""
    # Each reading's span: +1 at its first token, -1 past its last.
    edge = np.zeros(len(d.numeric) + 1, dtype=np.int64)
    np.add.at(edge, d.start, 1)
    np.add.at(edge, d.start + d.n, -1)
    return np.cumsum(edge[:-1]) > 0


def standardisation(d, chunk=1 << 16):
    """(shift, inv) per numeric field over d's readings' tokens: their
    mean, and 1/std, 0 for a field without spread (its std 0 or vanishing
    beside the mean), which reads as 0."""
    mask = token_mask(d)
    nf = d.numeric.shape[1]
    count, total = 0, np.zeros(nf)
    for i in range(0, len(mask), chunk):
        rows = d.numeric[i : i + chunk][mask[i : i + chunk]]
        count += len(rows)
        total += rows.sum(axis=0)
    if not count:
        raise ValueError("no training tokens")
    mean = total / count
    sq = np.zeros(nf)
    for i in range(0, len(mask), chunk):
        rows = d.numeric[i : i + chunk][mask[i : i + chunk]]
        sq += ((rows - mean) ** 2).sum(axis=0)
    std = np.sqrt(sq / count)
    flat = (std == 0) | (std < 1e-12 * np.maximum(1.0, np.abs(mean)))
    inv = np.where(flat, 0.0, 1.0 / np.where(flat, 1.0, std))
    return torch.from_numpy(mean), torch.from_numpy(inv)


def fold(net, shift, inv):
    """A copy of `net` that reads raw fields: the standardisation folded
    into its embedding."""
    out = copy.deepcopy(net)
    with torch.no_grad():
        e = net.emb_numeric * inv[:, None]
        out.emb_numeric.copy_(e)
        out.emb_bias.copy_(net.emb_bias - (shift[:, None] * e).sum(dim=0))
    return out


# --- initialisation ----------------------------------------------------


def init(net, gen, target_mean, passes, flat=None):
    """Every tensor of `net` at random (the module's docstring), the
    embedding rows of the numeric fields `flat` (a mask) at 0."""
    a = net.arch
    depth = max(1, len(a.layers) * passes)
    residual = 1.0 / math.sqrt(2 * depth)

    def normal(t, fan_in, gain=1.0):
        if t.numel():
            t.copy_(torch.randn(t.shape, generator=gen, dtype=torch.float64) * (gain / math.sqrt(max(1, fan_in))))

    with torch.no_grad():
        fields = a.numeric + len(a.categorical)
        net.emb_bias.zero_()
        normal(net.emb_numeric, fields)
        if flat is not None:
            net.emb_numeric[flat] = 0.0
        for t in net.tables:
            normal(t, fields)
        for la, m in zip(a.layers, net.layers):
            for t in (m.q, m.k, m.v):
                normal(t, a.d)
            normal(m.o, la.heads * la.d_k, residual)
            normal(m.w1, a.d)
            m.b1.zero_()
            normal(m.w2, la.d_hidden, residual)
            m.b2.zero_()
        normal(net.readout_w, a.d)
        net.readout_b.zero_()
        net.readout_b[0] = target_mean


# --- training ----------------------------------------------------------


def passes_of(rule, n):
    """R for each reading of n tokens (an array)."""
    by_n = {int(k): rule.count(int(k)) for k in np.unique(n)}
    return np.array([by_n[int(k)] for k in n], dtype=np.int64)


def batches(r, size, rng=None):
    """Index arrays of at most `size` readings sharing R, the readings and
    then the batches shuffled by `rng` (in order without one)."""
    out = []
    for value in np.unique(r):
        idx = np.flatnonzero(r == value)
        if rng is not None:
            idx = rng.permutation(idx)
        out.extend(idx[i : i + size] for i in range(0, len(idx), size))
    if rng is not None:
        out = [out[i] for i in rng.permutation(len(out))]
    return out


def loss_fn(kind, delta):
    if kind == "huber":
        return lambda pred, y: torch.nn.functional.huber_loss(pred, y, delta=delta)
    if kind == "mse":
        return lambda pred, y: torch.nn.functional.mse_loss(pred, y)
    raise ValueError(f"loss {kind}: huber or mse")


def predict(net, shift, inv, d, idx):
    num, cat, lengths, y = d.batch(idx)
    out, _ = net((num - shift) * inv, cat, lengths)
    return out[:, 0], y


def evaluate(net, shift, inv, d, r, size, loss):
    """d's mean loss, median |error| (log2) and share within 25 %."""
    total, errs = 0.0, []
    with torch.no_grad():
        for idx in batches(r, size):
            pred, y = predict(net, shift, inv, d, idx)
            total += float(loss(pred, y)) * len(idx)
            errs.append((pred - y).numpy())
    e = np.concatenate(errs)
    return {
        "loss": total / len(d),
        "e50": float(np.median(np.abs(e))),
        "in25": float(np.mean(np.abs(np.exp2(e) - 1) <= 0.25)),
    }


@dataclass
class Result:
    net: object  # the best epoch's, reading raw fields
    trained: object  # the same before the fold, reading standardised ones
    shift: object
    inv: object
    flat: list  # the names of the fields without spread in training
    epochs: int
    best_epoch: int
    train_loss: float
    val: dict
    steps: int
    wall: float
    stopped: str  # epochs, steps, patience, diverged or wall
    history: list

    @property
    def cut_short(self):
        return self.stopped == "wall"


def train(arch, d, opts, log=print, clock=time.monotonic, deadline=None):
    """Trains a net of `arch` (every head at the default scale) from random
    on `d` (data.Data), holding out opts.val_seeds' runs: the Result of its
    best epoch. `deadline` (on `clock`, opts.wall from now by default) is
    the wall's: training stops where the time left wouldn't hold another
    step, the evaluation and CLOSING."""
    opts.check()
    arch = architecture(arch)
    check_template(arch, d.schema)
    torch.set_num_threads(opts.threads)
    tr, va = d.split(opts.val_seeds)
    if not len(tr):
        raise ValueError(f"no training readings outside seeds {list(opts.val_seeds)}")
    if not len(va):
        raise ValueError(f"no held-out readings in seeds {list(opts.val_seeds)}")
    start = clock()
    deadline = start + opts.wall if deadline is None else deadline
    gen = torch.Generator().manual_seed(opts.seed)
    rng = np.random.default_rng(opts.seed)
    shift, inv = standardisation(tr)
    flat = inv == 0
    r_tr, r_va = passes_of(arch.loops, tr.n), passes_of(arch.loops, va.n)
    net = model.LoopedNet(arch)
    init(net, gen, float(tr.target.mean()), int(r_tr.max()), flat)
    loss = loss_fn(opts.loss, opts.delta)
    decay = [p for name, p in net.named_parameters() if p.dim() >= 2]
    rest = [p for name, p in net.named_parameters() if p.dim() < 2]
    opt = torch.optim.AdamW(
        [{"params": decay, "weight_decay": opts.weight_decay}, {"params": rest, "weight_decay": 0.0}],
        lr=opts.lr,
        betas=(0.9, 0.999),
    )
    best, best_val, best_epoch, best_train, best_v = None, math.inf, 0, math.nan, None
    history, steps, stopped, epoch = [], 0, "epochs", 0
    step_wall, eval_wall = 0.0, None
    names = [n for n, f in zip(d.schema["numeric"], flat.tolist()) if f]
    log(
        f"training {len(tr)} readings ({len(set(tr.run.tolist()))} runs), holding out {len(va)}"
        f" ({len(set(va.run.tolist()))} runs, seeds {list(opts.val_seeds)}); {sum(p.numel() for p in net.parameters())}"
        f" weights, R {int(r_tr.min())}-{int(r_tr.max())}, {opts.threads} threads; {opts.steps} steps at most,"
        f" {len(names)} fields without spread"
    )

    def fits(now):
        """Whether a step, the evaluation and the export fit before the
        deadline (the evaluation, before its first, as long as the
        held-out readings' share of a step)."""
        per_step = step_wall / steps if steps else 0.0
        scoring = eval_wall if eval_wall is not None else per_step * math.ceil(len(va) / opts.batch)
        return now + per_step + scoring + CLOSING <= deadline

    for epoch in range(1, opts.epochs + 1):
        total, seen, cut, diverged = 0.0, 0, False, None
        for idx in batches(r_tr, opts.batch, rng):
            if steps >= opts.steps:
                break
            t0 = clock()
            if not fits(t0):
                cut = True
                break
            pred, y = predict(net, shift, inv, tr, idx)
            value = loss(pred, y)
            if not torch.isfinite(value):
                diverged = f"epoch {epoch}, step {steps + 1}: the loss is {float(value)}"
                break
            opt.zero_grad(set_to_none=True)
            value.backward()
            torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0)
            opt.step()
            with torch.no_grad():
                net.emb_numeric[flat] = 0.0
            steps += 1
            total += value.item() * len(idx)
            seen += len(idx)
            step_wall += clock() - t0
        if cut and not seen:
            # Cut before this epoch's first step: the last epoch stands.
            epoch -= 1
            stopped = "wall"
            break
        v = None
        if not diverged:
            t0 = clock()
            v = evaluate(net, shift, inv, va, r_va, opts.batch * 4, loss)
            eval_wall = max(eval_wall or 0.0, clock() - t0)
        if v is not None and not math.isfinite(v["loss"]):
            diverged = f"epoch {epoch}: the held-out loss is {v['loss']}"
        if diverged:
            if best is None:
                raise FloatingPointError(diverged)
            log(f"{diverged}: training stops at epoch {best_epoch}'s weights")
            stopped = "diverged"
            break
        t = total / max(1, seen)
        history.append({"epoch": epoch, "steps": steps, "train": t, **v, "wall": round(clock() - start, 1)})
        mark = ""
        if v["loss"] < best_val:
            best, best_val, best_epoch, best_train, best_v = copy.deepcopy(net.state_dict()), v["loss"], epoch, t, v
            mark = " *"
        log(
            f"epoch {epoch:3d}  step {steps:5d}  train {t:.5f}  held out {v['loss']:.5f}  |e|50 {v['e50']:.3f}"
            f"  in25 {v['in25']:.3f}  {clock() - start:.0f} s{mark}"
        )
        if cut:
            stopped = "wall"
            break
        if steps >= opts.steps:
            stopped = "steps"
            break
        if epoch - best_epoch >= opts.patience:
            stopped = "patience"
            break
    if best is None:
        raise ValueError(f"the wall ({opts.wall:g} s from the command's start) left no time for a step: nothing to export")
    if stopped == "wall":
        log(f"the wall ({opts.wall:g} s) cut training short at step {steps}: the export says so in train_cut_short")
    net.load_state_dict(best)
    return Result(
        net=fold(net, shift, inv),
        trained=net,
        shift=shift,
        inv=inv,
        flat=names,
        epochs=epoch,
        best_epoch=best_epoch,
        train_loss=best_train,
        val=best_v,
        steps=steps,
        wall=round(clock() - start, 1),
        stopped=stopped,
        history=history,
    )


# --- export ------------------------------------------------------------


def meta(result, opts, d, roots, template, digest=None):
    """The exported file's meta: the schema and the run's record. `digest`
    is data_digest's over d's runs and the roots (computed when not
    given)."""
    num = lambda x: repr(float(x))  # noqa: E731
    return {
        "schema": d.schema["id"],
        "net": NOTE,
        "train_seed": str(opts.seed),
        "train_budget": f"steps {opts.steps} epochs {opts.epochs} patience {opts.patience}",
        "train_epochs": str(result.epochs),
        "train_best_epoch": str(result.best_epoch),
        "train_steps": str(result.steps),
        "train_stopped": result.stopped,
        "train_cut_short": "yes" if result.cut_short else "no",
        "train_loss": num(result.train_loss),
        "train_val_loss": num(result.val["loss"]),
        "train_val_e50": num(result.val["e50"]),
        "train_val_in25": num(result.val["in25"]),
        "train_objective": f"huber {opts.delta}" if opts.loss == "huber" else "mse",
        "train_optimizer": f"adamw lr {opts.lr} weight_decay {opts.weight_decay} batch {opts.batch} clip 1",
        "train_init": INIT,
        "train_flat_fields": ",".join(result.flat),
        "train_val_seeds": ",".join(map(str, opts.val_seeds)),
        "train_stride": str(opts.stride),
        "train_threads": str(opts.threads),
        "train_torch": torch.__version__,
        "train_wall_limit": num(opts.wall),
        "train_wall": num(result.wall),
        "train_template": str(Path(template).resolve()),
        "train_template_sha256": sha256_file(template),
        "train_data": ",".join(str(Path(r).resolve()) for r in roots),
        "train_data_runs": str(len(d.runs)),
        "train_data_readings": str(len(d)),
        "train_data_bench_sha256": ",".join(bench_shas(roots)),
        "train_data_sha256": digest if digest is not None else data_digest(d.runs, roots),
    }


def export(result, notes, out):
    """Writes the result's net with `notes` as its meta to `out`, whole or
    not at all; the weights as written."""
    w = result.net.to_weights(notes)
    out = Path(out)
    tmp = out.with_name(out.name + ".tmp")
    with open(tmp, "w") as f:
        json.dump(w, f, allow_nan=False)
        f.write("\n")
    os.replace(tmp, out)
    return w


def check_export(path, result, d, opts, count=256):
    """The file at `path` read back and fed raw fields against the trained
    net fed standardised ones, over up to `count` held-out readings of each
    R the held-out readings take: (the largest |out[0]| difference, the
    fold's rounding; those Rs)."""
    back = model.LoopedNet.from_weights(json.loads(Path(path).read_text()))
    _, va = d.split(opts.val_seeds)
    r = passes_of(back.arch.loops, va.n)
    worst, covered = 0.0, []
    for idx in batches(r, count):
        rv = int(r[idx[0]])
        if rv in covered:
            continue
        covered.append(rv)
        with torch.no_grad():
            num, cat, lengths, _ = va.batch(idx)
            a, _ = back(num, cat, lengths)
            b, _ = predict(result.trained, result.shift, result.inv, va, idx)
        worst = max(worst, float((a[:, 0] - b).abs().max()))
    return worst, covered


def main(argv=None, log=print, clock=time.monotonic):
    start = clock()
    p = argparse.ArgumentParser(prog="train.py", description=__doc__.split("\n\n")[0], allow_abbrev=False)
    p.add_argument("--arch", required=True, help="a strims-looped/1 file whose architecture is trained")
    p.add_argument("--out", required=True, help="the trained weights file to write")
    p.add_argument("--data", action="append", help=f"token dumps (repeatable; default {DEFAULT_DATA})")
    o = Options()
    p.add_argument("--seed", type=int, default=o.seed)
    p.add_argument("--val-seeds", default=",".join(map(str, o.val_seeds)), help="held-out seeds, whole runs")
    p.add_argument("--steps", type=int, default=o.steps, help="optimiser steps at most (the budget)")
    p.add_argument("--epochs", type=int, default=o.epochs, help="epochs at most")
    p.add_argument("--patience", type=int, default=o.patience)
    p.add_argument("--wall", type=float, default=o.wall, help="seconds the whole command may take (an abort)")
    p.add_argument("--threads", type=int, default=o.threads)
    p.add_argument("--batch", type=int, default=o.batch)
    p.add_argument("--lr", type=float, default=o.lr)
    p.add_argument("--weight-decay", type=float, default=o.weight_decay)
    p.add_argument("--loss", choices=("huber", "mse"), default=o.loss)
    p.add_argument("--delta", type=float, default=o.delta, help="Huber's delta, log2 units")
    p.add_argument("--stride", type=int, default=o.stride, help="every k-th reading of a run")
    a = p.parse_args(argv)
    opts = Options(
        seed=a.seed,
        val_seeds=tuple(int(s) for s in a.val_seeds.split(",") if s),
        steps=a.steps,
        epochs=a.epochs,
        patience=a.patience,
        wall=a.wall,
        threads=a.threads,
        batch=a.batch,
        lr=a.lr,
        weight_decay=a.weight_decay,
        loss=a.loss,
        delta=a.delta,
        stride=a.stride,
    )
    opts.check()
    roots = a.data or [DEFAULT_DATA]
    template = json.loads(Path(a.arch).read_text())
    arch = architecture(model.arch_of(template))
    runs = data_mod.find_runs(roots)
    if not runs:
        raise ValueError(f"no token dumps under {', '.join(map(str, roots))}")
    cost = check_template(arch, json.loads((runs[0] / "schema.json").read_text()), template.get("meta"))
    t = clock()
    d = data_mod.load(roots, stride=opts.stride)
    digest = data_digest(d.runs, roots)
    log(
        f"read {len(d)} readings, {len(d.numeric)} tokens from {len(d.runs)} runs in {clock() - t:.0f} s"
        f" ({d.numeric.nbytes / 2**30:.2f} GiB); the net costs {cost} FLOPs a reading at most"
    )
    result = train(arch, d, opts, log, clock=clock, deadline=start + opts.wall)
    export(result, meta(result, opts, d, roots, a.arch, digest), a.out)
    diff, covered = check_export(a.out, result, d, opts)
    log(
        f"wrote {a.out}: epoch {result.best_epoch} of {result.epochs}, step {result.steps} ({result.stopped}),"
        f" held-out loss {result.val['loss']:.5f}, |e|50 {result.val['e50']:.3f}, in25 {result.val['in25']:.3f};"
        f" read back over R {','.join(map(str, covered))}, out[0] within {diff:.2e}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
