#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The runner end to end, real sims, each use in a temporary ledger frozen
on this checkout's objective (never the real one): main's strims-sim
against itself with STRIMS_SIM_EXP=carried-meter.

  dev_core_local     a DEV-core use, 2 cells x 2 seeds x 2 arms, locally:
                     its rows in the shared lake, and run again, resumed
                     from its kept rows
  validation_local   a VALIDATION use of the chain cell (its topology a
                     file) x 1 seed, the split and its seeds narrowed to
                     them (a held use runs its whole plan): its rows in
                     the private store alone, no checkout's private copy
                     of the lake's verdicts made
  dev_core_farm      a DEV-core use through `farm.py run --local`, 1 cell:
                     quoted and spending nothing without yes, then run
  validation_farm    a VALIDATION use through `farm.py run --local`, 1
                     cell x 1 seed, narrowed so: its flushes in the
                     private cache, its farm state moved into the private
                     store

Each takes a few minutes once the binaries are built (simlab.suite's and
the farm's; the first build takes longer): run them one at a time, each
under `timeout 900`:

    python3 hack/controller-bench/tests/test_runner.py RunnerSimTest.test_dev_core_local
"""

import json
import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import spec  # noqa: E402  (first: it puts hack/ on the path)
import ledger as ledger_lib  # noqa: E402
import objective  # noqa: E402
import runner  # noqa: E402
from simlab import catalog, store  # noqa: E402
from simlab import suite as lab  # noqa: E402

ARMS = (("base", {}), ("cand", {"STRIMS_SIM_EXP": "carried-meter"}))
SLOTS = 8


def rows_lines(work):
    """Every kept rows line under `work`/rows, by its job id."""
    out = {}
    for p in (Path(work) / "rows").glob("*.jsonl"):
        out.update(lab.load_rows(p))
    return out


def in_lake(ks, root=None):
    """The jobs of `ks` the lake of cache root `root` (the shared one for
    None) holds rows of."""
    was = os.environ.pop("SIM_DB_ROOT", None)
    try:
        if root is not None:
            os.environ["SIM_DB_ROOT"] = str(root)
        return lab.held(sorted(ks)) if catalog.lake_root().exists() else set()
    finally:
        os.environ.pop("SIM_DB_ROOT", None)
        if was is not None:
            os.environ["SIM_DB_ROOT"] = was


class RunnerSimTest(unittest.TestCase):
    def setUp(self):
        self.assertNotIn("SIM_DB_ROOT", os.environ, "the shared lake is the main checkout's")
        (lab.ROOT / "target").mkdir(exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="controller-bench-test-", dir=lab.ROOT / "target"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.ledger = ledger_lib.Ledger(self.tmp / "controller-bench")
        self.arms = [ledger_lib.arm(name, "main", env) for name, env in ARMS]
        self.said = []

    def narrow(self, kind, cell, seed):
        """`kind`'s split narrowed to `cell` and its seeds to `seed`, its
        SPEC_SHA the narrowed spec's, before the ledger is frozen on it: a
        use of every cell of its plan at every seed, which a held use is."""
        split = spec.KINDS[kind]["split"]
        for p in (mock.patch.dict(spec.SPLITS, {split: [spec.by_name(spec.SPLITS[split])[cell]]}),
                  mock.patch.dict(spec.KINDS, {kind: {**spec.KINDS[kind], "seeds": (seed, seed)}})):
            p.start()
            self.addCleanup(p.stop)
        p = mock.patch.object(spec, "SPEC_SHA", spec.spec_sha())
        p.start()
        self.addCleanup(p.stop)

    def use(self, kind, **kw):
        if self.ledger.header() is None:
            with self.ledger.lock():
                self.ledger.freeze(objective.pins(spec.spec_sha()))
        return runner.use(self.ledger, kind, "runner-test", self.arms, "the runner's test", tokens=123,
                          slots=SLOTS, say=self.said.append, **kw)

    def line(self, uid):
        return next(e for e in self.ledger.entries() if e["id"] == uid)

    def test_dev_core_local(self):
        cells = ["star-3-10", "halve-7-20"]
        entry = self.use("dev-core", where="local", only=cells, seeds=[7001, 7002])
        self.assertEqual((entry["id"], entry["status"], entry["cells"], entry["runs"]), ("dev-core-01", "done", 2, 8))
        line = self.line("dev-core-01")
        self.assertEqual((line["where"], line["farm_usd"], line["tokens"]), ("local", 0.0, 123))
        self.assertEqual((sorted(line["subset"]["cells"]), line["subset"]["seeds"]), (sorted(cells), [7001, 7002]))
        self.assertGreater(line["wall"], 0)
        for c in cells:
            self.assertIn(c, line["view"])
        # Its rows are kept as any suite run's, and in the shared lake.
        kept = rows_lines(lab.WORK)
        label = lab.base_binary(self.arms[0]["sha"], lab.SIM, False)[0]
        labels = [label, f"{label}~{ledger_lib.env_tag(self.arms[1]['env'])}"]
        ks = {lab.job_id(lb, spec.by_name(spec.DEV)[c], s) for lb in labels for c in cells for s in (7001, 7002)}
        self.assertLessEqual(ks, set(kept))
        self.assertEqual(in_lake(ks), ks)
        # Again: resumed from its kept rows, nothing run.
        again = self.use("dev-core", where="local", only=cells, seeds=[7001, 7002])
        self.assertEqual((again["id"], again["status"], again["runs"]), ("dev-core-02", "done", 8))
        self.assertEqual({k: v for k, v in rows_lines(lab.WORK).items() if k in ks}, {k: kept[k] for k in ks})
        self.assertEqual(again["view"], entry["view"])

    def held_checks(self, entry, cell, copied):
        """A held use's rows: in the private store, nowhere shared; and no
        file of this checkout's private copy of verdicts (`copied` before
        it) made by its index."""
        uid = entry["id"]
        self.assertIsNone(self.line(uid)["subset"])
        self.assertEqual(private_copy(), copied)
        private = self.ledger.private / uid
        srcs = json.loads((private / "sources.json").read_text())["sources"]
        self.assertTrue(srcs)
        for src in srcs:
            self.assertTrue((self.ledger.sim_db / "cache" / src / "runs.parquet").exists(), src)
            self.assertFalse((store_host_root() / "cache" / src).exists(), src)
        tables = json.loads((private / "tables.json").read_text())
        self.assertIn(cell, json.dumps(tables))
        self.assertNotIn(cell, entry["view"])
        self.assertNotIn(cell, self.ledger.path.read_text())
        self.assertNotIn("SIM_DB_ROOT", os.environ)
        return srcs

    def test_validation_local(self):
        cell = "val-chain-tcp"
        self.narrow("validation", cell, 7101)
        copied = private_copy()
        entry = self.use("validation", where="local")
        self.assertEqual((entry["id"], entry["status"], entry["runs"]), ("validation-01", "done", 2))
        self.held_checks(entry, cell, copied)
        kept = rows_lines(self.ledger.root / "sim-suite" / "validation-01")
        self.assertEqual(len(kept), 2)
        self.assertFalse(set(kept) & set(rows_lines(lab.WORK)))
        self.assertEqual(in_lake(kept, self.ledger.sim_db), set(kept))
        self.assertEqual(in_lake(kept), set())
        # The topology ran from a file of the private store.
        topology = next((self.ledger.root / "sim-suite" / "validation-01" / "files").glob("*"))
        self.assertEqual(topology.read_text(), spec.by_name(spec.VALIDATION)[cell]["env"]["STRIMS_SIM_CAL_TOPOLOGY"])

    def test_dev_core_farm(self):
        kw = {"where": "farm", "only": ["star-3-10"], "seeds": [7003], "farm_args": ["--local", "--slots", "4"]}
        self.assertIsNone(self.use("dev-core", **kw))
        self.assertTrue(any(s.startswith("quote: ") for s in self.said))
        self.assertEqual(self.ledger.entries(), [])
        entry = self.use("dev-core", yes=True, **kw)
        self.assertEqual((entry["id"], entry["status"], entry["runs"]), ("dev-core-01", "done", 2))
        line = self.line("dev-core-01")
        self.assertEqual((line["where"], line["farm_usd"]), ("farm", 0.0))
        self.assertEqual(line["subset"], {"cells": ["star-3-10"], "seeds": [7003]})
        run = line["farm_run"]
        self.assertTrue(run)
        self.assertTrue((store.farm_state() / run).is_dir())
        self.assertIn("star-3-10", line["view"])

    def test_validation_farm(self):
        cell = "val-churn-tcp"
        self.narrow("validation", cell, 7101)
        copied = private_copy()
        entry = self.use("validation", where="farm", farm_args=["--local", "--slots", "4"], yes=True)
        self.assertEqual((entry["id"], entry["status"], entry["runs"]), ("validation-01", "done", 2))
        srcs = self.held_checks(entry, cell, copied)
        run = self.line("validation-01")["farm_run"]
        self.assertTrue(all(s.startswith(f"farm/{run}/") for s in srcs), srcs)
        # Its farm state is the private store's: the farm's and the shared indexes name none of it.
        moved = self.ledger.private / "validation-01" / "farm"
        self.assertTrue((moved / run).is_dir())
        self.assertFalse((store.farm_state() / run).exists())
        names = [p.name for p in moved.iterdir()]
        self.assertEqual(len(names), 3)  # the two arms' matrices and the run's own
        # Its farm run's output, whose report gives each matrix's (a cell's) numbers, is the private store's.
        self.assertIn("jobs have rows", (self.ledger.private / "validation-01" / "farm.log").read_text())
        for name in names:
            self.assertFalse((store.farm_state() / name).exists(), name)
            self.assertFalse(lab.farm_index(name.rsplit("-", 1)[0]).exists(), name)
            self.assertFalse(lab.farm_index(name.rsplit("-", 1)[0], pending=True).exists(), name)


def private_copy():
    """This checkout's private copy of a lake's verdicts
    (catalog.private_root): its files, by path, size and time."""
    root = catalog.private_root()
    return ({str(p): (p.stat().st_size, p.stat().st_mtime_ns) for p in root.rglob("*") if p.is_file()}
            if root.exists() else {})


def store_host_root():
    """The shared cache's root, the main checkout's target/sim-db."""
    return lab.farm_root() / "target" / "sim-db"


if __name__ == "__main__":
    sys.path.insert(0, str(HERE.parents[1]))
    from simlab import bootstrap

    bootstrap.engine(__file__)
    unittest.main()
