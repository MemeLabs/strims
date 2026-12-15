# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""strims-relayload's runs (crates/strims-relayload) into the sim lab's
cache. A run writes its dir: its tables, which crates/strims-wan/fields.toml
declares for relayload, and its job.json (its key, cell, arm, seed,
settings and row). A fold of runs is the cache source relayload/<name>, its
experiment (catalog.LOCAL_RUNS): cells the relay hosts, arms the profiles,
seeds the runs'.

  cached_keys(but=None) -> {k: src}
                                the runs the cache's relayload sources hold,
                                source `but`'s aside
  ingest(dirs, name=None, replace=False) -> (src, jobs)
                                the runs under `dirs` (fleet.runs) folded
                                into the cache as source relayload/<name>
                                (`name` that of the one dir given by
                                default); a run another relayload source
                                holds is refused, a measurement being no
                                rerun of a deterministic sim
"""

import json
from pathlib import Path

from . import fleet, store_host, testbed

SIM = "relayload"


def cached_keys(but=None):
    """The runs the cache's relayload sources hold, source `but`'s aside:
    their sources by key."""
    root = store_host.cache_root() / "cache"
    paths = [p for p in sorted((root / SIM).glob("*/runs.parquet")) if f"{SIM}/{p.parent.name}" != but]
    if not paths:
        return {}
    files = "[" + ", ".join(store_host.q(str(p)) for p in paths) + "]"
    return {r["k"]: r["src"] for r in store_host.duck(f"SELECT DISTINCT k, src FROM read_parquet({files});")}


def ingest(dirs, name=None, replace=False):
    """The runs under `dirs` folded into the cache as source
    relayload/<name>: (src, jobs). `name` is the one dir's name by default.
    An existing source is refused unless `replace`, and so is a run another
    relayload source holds."""
    dirs = [Path(d) for d in dirs]
    if name is None:
        if len(dirs) != 1:
            raise ValueError("several dirs: name their source (--name)")
        name = dirs[0].resolve().name
    src = f"{SIM}/{name}"
    testbed.refuse_existing(src, replace)
    found = fleet.runs(dirs)
    if not found:
        raise FileNotFoundError(f"no relayload runs (job.json) under {', '.join(map(str, dirs))}")
    have = cached_keys(but=src)
    jobs = []
    for d in found:
        job = json.loads((d / "job.json").read_text())
        if job.get("sim") != SIM:
            raise ValueError(f"{d}: a job of sim {job.get('sim')!r}, not {SIM}'s")
        if job["k"] in have:
            raise ValueError(f"{d}: run {job['k']} is {have[job['k']]}'s already")
        jobs.append({**job, "dir": str(d)})
    testbed.export(src, jobs)
    return src, jobs
