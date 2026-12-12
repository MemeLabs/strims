# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""fleetsim's runs (infra/cmd/fleetsim) into the sim lab's cache. An
invocation writes each run under OUT/<stamp>/CELL/ARM/SEED: its tables,
which crates/strims-wan/fields.toml declares for fleetsim, and its
job.json (sim.Job: its key, cell, arm, seed, settings and row). A fold of
an invocation's runs is the cache source fleet/<name>, its experiment
(catalog.LOCAL_RUNS): cells the scenarios, arms the controllers and their
settings, seeds the runs'.

  runs(dirs) -> [Path]          the run dirs under `dirs` (a job.json's), by
                                path
  cached_keys(but=None) -> {k}  the runs the cache's fleet sources hold,
                                source `but`'s aside
  ingest(dirs, name=None, replace=False) -> (src, jobs, skipped)
                                the runs under `dirs` folded into the cache
                                as source fleet/<name> (`name` that of the
                                one dir given, the invocation's stamp, by
                                default); runs the cache holds already are
                                skipped, the sim being deterministic
"""

import json
from pathlib import Path

from . import store_host, testbed

SIM = "fleetsim"


def runs(dirs):
    """The run dirs under `dirs`: each holding a job.json, by path."""
    return sorted({p.parent for d in dirs for p in Path(d).rglob("job.json")})


def cached_keys(but=None):
    """The keys of the runs the cache's fleet sources hold, source `but`'s
    aside."""
    root = store_host.cache_root() / "cache"
    paths = [p for p in sorted((root / "fleet").glob("*/runs.parquet")) if f"fleet/{p.parent.name}" != but]
    if not paths:
        return set()
    files = "[" + ", ".join(store_host.q(str(p)) for p in paths) + "]"
    return {r["k"] for r in store_host.duck(f"SELECT DISTINCT k FROM read_parquet({files});")}


def ingest(dirs, name=None, replace=False):
    """The runs under `dirs` folded into the cache as source fleet/<name>:
    (src, jobs folded, jobs skipped as the cache's already). `name` is the
    one dir's name (the invocation's stamp) by default. An existing source
    is refused unless `replace`. Nothing is written when every run is
    skipped."""
    dirs = [Path(d) for d in dirs]
    if name is None:
        if len(dirs) != 1:
            raise ValueError("several dirs: name their source (--name)")
        name = dirs[0].resolve().name
    src = f"fleet/{name}"
    testbed.refuse_existing(src, replace)
    found = runs(dirs)
    if not found:
        raise FileNotFoundError(f"no fleetsim runs (job.json) under {', '.join(map(str, dirs))}")
    have = cached_keys(but=src)
    jobs, skipped = [], []
    for d in found:
        job = json.loads((d / "job.json").read_text())
        if job.get("sim") != SIM:
            raise ValueError(f"{d}: a job of sim {job.get('sim')!r}, not {SIM}'s")
        (skipped if job["k"] in have else jobs).append({**job, "dir": str(d)})
    if jobs:
        testbed.export(src, jobs)
    return src, jobs, skipped
