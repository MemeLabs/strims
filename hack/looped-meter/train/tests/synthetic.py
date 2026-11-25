# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Token dumps written here in the bench's format (strims-sim's
bench::meter::dump), for the trainer's tests: a schema of the looped
meter's shape and runs of pseudo-random readings."""

import json
import math
import random
import struct
from pathlib import Path

SCHEMA_ID = "strims-looped-meter/2"
CATEGORICAL = [
    {"name": "kind", "values": ["query", "link", "bin"]},
    {"name": "role", "values": ["seed", "relay"]},
    {"name": "cut", "values": ["no", "yes"]},
]


def schema(raw=61, schema_id=SCHEMA_ID):
    """A schema of `raw` raw fields, each beside its lg twin (122 numeric
    fields by default, as the meter's), the meter's categorical fields and
    its cost cap."""
    names, units = [], []
    for i in range(raw):
        names += [f"f{i}", f"f{i}_lg"]
        units += ["B", "lg B"]
    return {
        "id": schema_id,
        "max_flops": 20_000_000,
        "max_tokens": 45,
        "numeric": names,
        "units": units,
        "categorical": CATEGORICAL,
    }


def write_dump(run, schema, readings, cond):
    """Writes `readings` ((t, truth, numeric rows, categorical rows)) and
    `cond` as condition.json into the run directory `run`."""
    run = Path(run)
    run.mkdir(parents=True, exist_ok=True)
    (run / "schema.json").write_text(json.dumps(schema))
    (run / "condition.json").write_text(json.dumps(cond))
    data = bytearray()
    lines = []
    for t, truth, num, cat in readings:
        a = len(data)
        for row in num:
            data += struct.pack(f"<{len(row)}d", *row)
        b = len(data)
        for row in cat:
            data += struct.pack(f"<{len(row)}I", *row)
        lines.append(json.dumps({"t": t, "n": len(num), "numeric": a, "categorical": b, "truth": truth}))
    (run / "tokens.bin").write_bytes(bytes(data))
    (run / "tokens.jsonl").write_text("".join(line + "\n" for line in lines))


def lg(v):
    return -math.log2(1 - v) if v < 0 else math.log2(1 + v)


def readings(rng, schema, count, n_max=12, truth=lambda i: 1e5 * (1 + i % 7), flat=()):
    """`count` readings 200 ms apart of 1-`n_max` tokens: raw fields up to
    10⁶ beside their lg (the raw fields numbered in `flat` always 5),
    valid categorical values, the query first."""
    nf = len(schema["numeric"])
    sizes = [len(c["values"]) for c in schema["categorical"]]
    out = []
    for i in range(count):
        n = rng.randint(1, n_max)
        num, cat = [], []
        for k in range(n):
            row = []
            for f in range(nf // 2):
                raw = rng.uniform(-1, 1) * 10 ** rng.randint(0, 6)
                if f in flat:
                    raw = 5.0
                row += [raw, lg(raw)]
            num.append(row)
            cat.append([0 if k == 0 else rng.randint(1, 2)] + [rng.randrange(s) for s in sizes[1:]])
        out.append((200_000 * i, truth(i), num, cat))
    return out


def cond(seed, transport="tcp", bucket="off", cls="steady"):
    return {"class": cls, "seed": seed, "transport": transport, "bucket": {"kind": bucket, "bytes": None, "peak": None}}


def dumps(root, seeds, count=6, n_max=12, schema_=None, seed=1, flat=()):
    """A run per seed under `root` (<cell>/s<seed>/main/), `count`
    readings of 1-`n_max` tokens each (readings' `flat`); their
    directories."""
    s = schema_ or schema()
    rng = random.Random(seed)
    out = []
    for sd in seeds:
        run = Path(root) / "steady-tcp-state" / f"s{sd}" / "main"
        write_dump(run, s, readings(rng, s, count, n_max, flat=flat), cond(sd))
        out.append(run)
    return out


def template(d=8, schema_=None, meta=True, d_hidden=16):
    """A small weights file over the schema's fields (zeros; the trainer
    reads its shapes alone): one layer of a plain and a causal head, the
    causal one at scale 0.4."""
    s = schema_ or schema()
    nf = len(s["numeric"])
    tables = [len(c["values"]) for c in s["categorical"]]

    def z(*shape):
        return {"shape": list(shape), "data": [0.0] * math.prod(shape)}

    w = {
        "format": "strims-looped/1",
        "d": d,
        "numeric": nf,
        "categorical": tables,
        "out": 2,
        "loops": {"c": 1, "lin": 1, "div": 8, "log2": 0},
        "embedding": {"bias": z(d), "numeric": z(nf, d), "tables": [z(t, d) for t in tables]},
        "layers": [
            {
                "d_k": 4,
                "d_hidden": d_hidden,
                "heads": [
                    {"mask": "none", "q": z(d, 4), "k": z(d, 4), "v": z(d, 4)},
                    {"mask": "causal", "scale": 0.4, "q": z(d, 4), "k": z(d, 4), "v": z(d, 4)},
                ],
                "o": z(8, d),
                "w1": z(d_hidden, d),
                "b1": z(d_hidden),
                "w2": z(d, d_hidden),
                "b2": z(d),
            }
        ],
        "readout": {"w": z(2, d), "b": z(2)},
    }
    if meta:
        w["meta"] = {"schema": s["id"], "net": "a template"}
    return w

