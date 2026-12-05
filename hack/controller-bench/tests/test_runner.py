#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The runner end to end, real sims, each use in a temporary ledger frozen
on this checkout's objective (never the real one): main's strims-sim
against itself with STRIMS_SIM_EXP=carried-meter.

  dev_core_local     a DEV-core use, 2 cells x 2 seeds x 2 arms, locally:
                     its rows in the shared lake, and run again, resumed
                     from its kept rows; then a rebaseline re-scoring
                     both from their kept sides, as they recorded
  validation_local   a VALIDATION use of the chain cell (its topology a
                     file) x 1 seed, the split and its seeds narrowed to
                     them (a held use runs its whole plan): its rows in
                     the private store alone, no checkout's private copy
                     of the lake's verdicts made, by its run or by a
                     rebaseline's re-score, as it recorded
  dev_core_farm      a DEV-core use through `farm.py run --local`, 1 cell:
                     quoted and spending nothing without yes, then run,
                     its run one experiment of the shared lake holding
                     both arms
  validation_farm    a VALIDATION use through `farm.py run --local`, 1
                     cell x 1 seed, narrowed so: its flushes in the
                     private cache, its farm state moved into the private
                     store
  validation_farm_interrupted
                     that use's runner, a process of its own, sent a ^C
                     once its farm run runs: its farm.py stopped as
                     `farm.py stop` does, the run's state moved into the
                     private store, the use interrupted; its resume's
                     runner then killed outright, its farm.py left running
                     in its own session, recovered once that is stopped;
                     and resumed here to its end, under its first id,
                     charged once

Each takes a few minutes once the binaries are built (simlab.suite's and
the farm's; the first build takes longer): run them one at a time, each
under `timeout 900`:

    python3 hack/controller-bench/tests/test_runner.py RunnerSimTest.test_dev_core_local
"""

import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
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
FARM_ARGS = ["--local", "--slots", "4"]


def narrowed(kind, cell, seed):
    """The patches that narrow `kind`'s split to `cell` and its seeds to
    `seed`, its SPEC_SHA the narrowed spec's (the last, made once the
    others are started): a use of every cell of its plan at every seed,
    which a held use is."""
    split = spec.KINDS[kind]["split"]
    yield mock.patch.dict(spec.SPLITS, {split: [spec.by_name(spec.SPLITS[split])[cell]]})
    yield mock.patch.dict(spec.KINDS, {kind: {**spec.KINDS[kind], "seeds": (seed, seed)}})
    yield mock.patch.object(spec, "SPEC_SHA", spec.spec_sha())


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
        """`kind`'s split narrowed to `cell` and its seeds to `seed`
        (narrowed), before the ledger is frozen on it."""
        for p in narrowed(kind, cell, seed):
            p.start()
            self.addCleanup(p.stop)

    def freeze(self):
        """The ledger frozen on this checkout as `bench.py freeze` freezes
        one: its pins, HEAD's commit (its pinned files committed) and the
        reference's judgements."""
        if self.ledger.header() is None:
            fields = ledger_lib.header_of(objective.pins(spec.spec_sha()), say=self.said.append)
            with self.ledger.lock():
                self.ledger.freeze(**fields)

    def use(self, kind, **kw):
        self.freeze()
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
        # A pinned file's change taken: both re-scored from their kept
        # sides in the shared lake, as they recorded.
        self.assertEqual(self.rebaseline()["rescored"], ["dev-core-01", "dev-core-02"])

    def rebaseline(self):
        """A rebaseline of this checkout's pins, catalog.py's made other:
        the real reference, index and re-score."""
        pins = {**objective.pins(spec.spec_sha()), "hack/simlab/catalog.py": "0" * 64}
        head = ledger_lib.rebaseline(self.ledger, "the runner's test", pins=pins, say=self.said.append)
        self.assertEqual(head["changed"], ["hack/simlab/catalog.py"])
        self.assertEqual(head["reference"], self.ledger.headers()[0]["reference"])
        self.assertNotIn("SIM_DB_ROOT", os.environ)
        return head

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
        # Re-scored in the private store, as it recorded.
        self.assertEqual(self.rebaseline()["rescored"], ["validation-01"])
        self.assertEqual(private_copy(), copied)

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
        # One experiment holds both arms: the run's matrix (one cell's) is its
        # index's, the arms its matrix's.
        exp = store.suite_id(run)
        (got,) = lab.catalog().lake(f"SELECT arm_labels, arms FROM experiments WHERE exp_id = {lab.q(exp)};")
        self.assertEqual(sorted(got["arm_labels"]), ["base", "cand"])
        self.assertEqual(dict(got["arms"]), {a["name"]: a["sha"] for a in self.arms})

    def test_validation_farm(self):
        cell = "val-churn-tcp"
        self.narrow("validation", cell, 7101)
        copied = private_copy()
        entry = self.use("validation", where="farm", farm_args=FARM_ARGS, yes=True)
        self.assertEqual((entry["id"], entry["status"], entry["runs"]), ("validation-01", "done", 2))
        srcs = self.held_checks(entry, cell, copied)
        run = self.line("validation-01")["farm_run"]
        self.assertTrue(all(s.startswith(f"farm/{run}/") for s in srcs), srcs)
        # Its farm state is the private store's: the farm's and the shared indexes name none of it.
        moved = self.ledger.private / "validation-01" / "farm"
        self.assertTrue((moved / run).is_dir())
        self.assertFalse((store.farm_state() / run).exists())
        names = [p.name for p in moved.iterdir()]
        # One cell: the run's one matrix, holding every arm, the run named for it (its own dir the matrix's).
        self.assertEqual(names, [run])
        # Its farm run's output, whose report gives each matrix's (a cell's) numbers, is the private store's.
        self.assertIn("jobs have rows", (self.ledger.private / "validation-01" / "farm.log").read_text())
        for name in names:
            self.assertFalse((store.farm_state() / name).exists(), name)
            self.assertFalse(lab.farm_index(name.rsplit("-", 1)[0]).exists(), name)
            self.assertFalse(lab.farm_index(name.rsplit("-", 1)[0], pending=True).exists(), name)


    def child(self, action, cell, seed):
        """A runner in a process of its own (`--child`): the use (`use`) or
        its resume (`resume`) of a VALIDATION use of `cell` at `seed`, in
        this test's ledger; its output in the test's dir."""
        out = open(self.tmp / f"child-{action}.log", "a")
        self.addCleanup(out.close)
        return subprocess.Popen([sys.executable, __file__, "--child", str(self.ledger.root), cell, str(seed), action],
                                stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT)

    def running(self, uid, child, action):
        """The matrices of use `uid`'s farm run, once a farm.py runs them
        and has made their state (its builds done)."""
        for _ in range(1200):
            names = (self.ledger.read_private(uid, "farm.json") or {}).get("matrices") or []
            if names and set(names) <= runner.live_matrices() and (store.farm_state() / names[0]).is_dir():
                return names
            self.assertIsNone(child.poll(), (self.tmp / f"child-{action}.log").read_text()[-3000:])
            time.sleep(0.5)
        self.fail(f"{uid}'s farm run didn't start")

    def stop_live(self, names):
        """Stops the live farm run of `names` as `farm.py stop` does and
        waits until it has exited: whether one ran."""
        if not set(names) & runner.live_matrices():
            return False
        subprocess.run([sys.executable, str(runner.farm_py()), "stop", names[0], "--no-wait"])
        for _ in range(600):
            if not set(names) & runner.live_matrices():
                return True
            time.sleep(0.5)
        self.fail(f"{names}: farm.py didn't stop")

    def leave_no_state(self, names):
        """What of the farm run of `names` a failed test left: its farm.py
        stopped, its state moved into the test's dir."""
        self.stop_live(names)
        runner.take_state(names, self.tmp / "left")

    def test_validation_farm_interrupted(self):
        cell, seed, uid = "val-churn-tcp", 7101, "validation-01"
        self.narrow("validation", cell, seed)
        self.freeze()
        copied = private_copy()
        private = self.ledger.private / uid
        # ^C: the runner stops its farm.py as `farm.py stop` does, waits for
        # its cleanup, and keeps the run's state privately; the use is
        # interrupted, charged once.
        children = [self.child("use", cell, seed)]
        self.addCleanup(lambda: [c.kill() for c in children if c.poll() is None])
        names = self.running(uid, children[0], "use")
        self.addCleanup(self.leave_no_state, names)
        children[0].send_signal(signal.SIGINT)
        self.assertEqual(children[0].wait(timeout=600), 130)
        line = self.line(uid)
        run = line["farm_run"]
        self.assertEqual((line["status"], line["reason"]), ("interrupted", ledger_lib.HELD_INTERRUPTED))
        self.assertTrue(run)
        self.assertFalse(set(names) & runner.live_matrices())
        for name in [*names, run]:
            self.assertFalse((store.farm_state() / name).exists(), name)
            self.assertTrue((private / "farm" / name).is_dir(), name)
        log = (private / "farm.log").read_text()
        self.assertRegex(log, r"\] interrupted\n")
        self.assertIn("one SIGINT, as `farm.py stop` does", (self.tmp / "child-use.log").read_text())
        # Killed: a resume's runner killed outright leaves its farm.py
        # running in its own session, its use started; recovery leaves the
        # run's state while the farm.py runs, and takes it once stopped.
        children.append(self.child("resume", cell, seed))
        self.assertEqual(self.running(uid, children[1], "resume"), names)
        children[1].kill()
        children[1].wait()
        self.assertEqual(self.line(uid)["status"], "started")
        said = []
        if self.stop_live(names) is False:
            said.append("its farm run ended before it was stopped")
        else:
            self.assertTrue((store.farm_state() / names[0]).is_dir())
        runner.recover(self.ledger, said.append)
        self.assertEqual(self.line(uid)["status"], "interrupted", said)
        for name in [*names, run]:
            self.assertFalse((store.farm_state() / name).exists(), name)
        # Resumed here, to its end: its lines are its run's, charged once.
        entry = runner.resume(self.ledger, uid, slots=SLOTS, farm_args=FARM_ARGS, yes=True, say=self.said.append)
        self.assertEqual((entry["id"], entry["status"], entry["runs"]), (uid, "done", 2))
        line = self.line(uid)
        self.assertEqual((line["farm_run"], len(line["resumed"])), (run, 2))
        self.assertEqual(len(self.ledger.of("validation")), 1)
        self.assertEqual(self.ledger.left("validation"), 2)
        srcs = self.held_checks(entry, cell, copied)
        self.assertTrue(all(s.startswith(f"farm/{run}/") for s in srcs), srcs)
        for name in [*names, run]:
            self.assertFalse((store.farm_state() / name).exists(), name)


def child(root, cell, seed, action):
    """test_validation_farm_interrupted's runner: the use or the resume of
    a VALIDATION use of `cell` at `seed`, the split narrowed so, in the
    ledger at `root`; exits 130 once interrupted."""
    for p in narrowed("validation", cell, seed):
        p.start()
    led = ledger_lib.Ledger(root)
    kw = {"slots": SLOTS, "farm_args": FARM_ARGS, "yes": True}
    try:
        if action == "use":
            arms = [ledger_lib.arm(name, "main", env) for name, env in ARMS]
            runner.use(led, "validation", "runner-test", arms, "the runner's test", where="farm", **kw)
        else:
            runner.resume(led, "validation-01", **kw)
    except KeyboardInterrupt:
        sys.exit(130)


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
    if sys.argv[1:2] == ["--child"]:
        child(sys.argv[2], sys.argv[3], int(sys.argv[4]), sys.argv[5])
    else:
        unittest.main()
