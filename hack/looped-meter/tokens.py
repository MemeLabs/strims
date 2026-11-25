#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Reads the looped meter's tokens a meter bench run dumped (meter_bench sim
--dump-tokens; strims-sim's bench::meter::dump documents the format).

    hack/looped-meter/tokens.py <run dir> [--json]

prints a summary of the run's readings: their count and times, the tokens
per reading, the truth they pair with, and each raw field's range over the
tokens of its kind (q_ query, l_ link, b_ bin). --json prints the readings
instead, one JSON line each: t (µs), n, truth (bytes per second or null),
numeric (n lists of F floats) and categorical (n lists of C ints).

As a library, read(run_dir) returns a Dump: its schema (schema.json) and its
readings, each a Reading with those fields; Dump.field(name) is a numeric
field's index in a token.
"""

import json
import os
import struct
import sys
from dataclasses import dataclass


@dataclass
class Reading:
    t: int
    n: int
    truth: int | None
    numeric: list
    categorical: list


@dataclass
class Dump:
    schema: dict
    readings: list

    def field(self, name):
        return self.schema["numeric"].index(name)


def read(run):
    """The tokens dumped into the run directory `run`. Raises ValueError if
    an index line's offsets don't match its tokens' sizes or the blocks
    don't tile tokens.bin."""
    with open(os.path.join(run, "schema.json")) as f:
        schema = json.load(f)
    nf = len(schema["numeric"])
    nc = len(schema["categorical"])
    with open(os.path.join(run, "tokens.bin"), "rb") as f:
        data = f.read()
    readings = []
    at = 0
    with open(os.path.join(run, "tokens.jsonl")) as f:
        for i, line in enumerate(f):
            e = json.loads(line)
            n, a, b = e["n"], e["numeric"], e["categorical"]
            end = b + 4 * n * nc
            if a != at or b != a + 8 * n * nf or end > len(data):
                raise ValueError(f"reading {i}: offsets {a}, {b} for {n} tokens at byte {at} of {len(data)}")
            nums = struct.unpack_from(f"<{n * nf}d", data, a)
            cats = struct.unpack_from(f"<{n * nc}I", data, b)
            readings.append(
                Reading(
                    t=e["t"],
                    n=n,
                    truth=e["truth"],
                    numeric=[list(nums[k * nf : (k + 1) * nf]) for k in range(n)],
                    categorical=[list(cats[k * nc : (k + 1) * nc]) for k in range(n)],
                )
            )
            at = end
    if at != len(data):
        raise ValueError(f"tokens.bin has {len(data) - at} bytes past its last reading")
    return Dump(schema=schema, readings=readings)


def summary(dump):
    """The summary's lines."""
    rs = dump.readings
    out = []
    if not rs:
        return ["no readings"]
    ns = [r.n for r in rs]
    truths = [r.truth for r in rs if r.truth is not None]
    out.append(f"{len(rs)} readings from {rs[0].t / 1e6:.2f} s to {rs[-1].t / 1e6:.2f} s, {min(ns)}-{max(ns)} tokens each")
    if truths:
        out.append(f"truth {len(truths)} of them, {min(truths)}-{max(truths)} B/s")
    kinds = dump.schema["categorical"][0]["values"]
    counts = [0] * len(kinds)
    for r in rs:
        for c in r.categorical:
            counts[c[0]] += 1
    out.append("tokens by kind: " + ", ".join(f"{k} {c}" for k, c in zip(kinds, counts)))
    prefix = {f"{k[0]}_": i for i, k in enumerate(kinds)}
    for i, name in enumerate(dump.schema["numeric"]):
        if name.endswith("_lg"):
            continue
        kind = prefix.get(name[:2])
        xs = [tok[i] for r in rs for tok, c in zip(r.numeric, r.categorical) if c[0] == kind]
        if xs:
            unit = dump.schema["units"][i]
            out.append(f"  {name:<24} {min(xs):>14.6g} {max(xs):>14.6g}  {unit}")
    return out


def main():
    args = sys.argv[1:]
    as_json = "--json" in args
    args = [a for a in args if a != "--json"]
    if len(args) != 1:
        print(__doc__)
        sys.exit(2)
    dump = read(args[0])
    if as_json:
        for r in dump.readings:
            print(json.dumps(r.__dict__, allow_nan=False))
    else:
        print("\n".join(summary(dump)))


if __name__ == "__main__":
    main()
