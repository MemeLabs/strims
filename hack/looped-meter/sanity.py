#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Writes the looped meter's sanity weights: a net over the meter's token
schema (meter_bench schema) whose block is zeros and whose readout is the
query token's q_taken_1s_lg, lg of the bytes its links took over the last
second (push, answer and control), so the meter's 2^out - 1 is the node's
write rate. Its meta.schema is the schema's id, which the meter checks.

    meter_bench schema > schema.json
    hack/looped-meter/sanity.py [schema.json] > sanity.json

reads the schema from the file, or from stdin without one. As a library,
weights(schema) returns the weights as a dict.
"""

import json
import sys

# The residual width; dimension 0 carries the field.
D = 4
FIELD = "q_taken_1s_lg"


def tensor(shape, data):
    return {"shape": list(shape), "data": [float(x) for x in data]}


def zeros(*shape):
    n = 1
    for s in shape:
        n *= s
    return tensor(shape, [0.0] * n)


def weights(schema):
    """The sanity net for `schema` (the meter's schema JSON, parsed)."""
    names = schema["numeric"]
    f = names.index(FIELD)
    numeric = [0.0] * (len(names) * D)
    numeric[f * D] = 1.0
    tables = [len(c["values"]) for c in schema["categorical"]]
    layer = {
        "d_k": 1,
        "d_hidden": 1,
        "heads": [{"q": zeros(D, 1), "k": zeros(D, 1), "v": zeros(D, 1)}],
        "o": zeros(1, D),
        "w1": zeros(1, D),
        "b1": zeros(1),
        "w2": zeros(D, 1),
        "b2": zeros(D),
    }
    return {
        "format": "strims-looped/1",
        "d": D,
        "numeric": len(names),
        "categorical": tables,
        "out": 1,
        "loops": {"c": 1, "lin": 0, "div": 1, "log2": 0},
        "embedding": {
            "bias": zeros(D),
            "numeric": tensor((len(names), D), numeric),
            "tables": [zeros(t, D) for t in tables],
        },
        "layers": [layer],
        "readout": {"w": tensor((1, D), [1.0] + [0.0] * (D - 1)), "b": zeros(1)},
        "meta": {"schema": schema["id"], "net": f"sanity: out = {FIELD}"},
    }


def main():
    args = sys.argv[1:]
    if len(args) > 1 or args[:1] in (["-h"], ["--help"]):
        print(__doc__)
        sys.exit(2)
    if args:
        with open(args[0]) as f:
            schema = json.load(f)
    else:
        schema = json.load(sys.stdin)
    json.dump(weights(schema), sys.stdout, allow_nan=False)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
