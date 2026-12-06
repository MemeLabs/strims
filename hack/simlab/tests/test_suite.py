#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""simlab.suite: write_matrices called as the console calls it writes what
`suite.py farm --no-run` writes (golden_suite's golden), and an arm with
settings of its own as farm.py reads one, the run named and indexed by
them; the canary, as farm.py runs it, is the first job with an audience
and uplink steps' and competing uploads' times (the timed knobs) that fit
its short run, a value strims-sim refuses left for it to refuse, and a
second arm's settings its own; run_cells runs a cell's
seeds under a binary, folds their tables into the cache (in the duckdb
module) as each ends, with its binary's commit, dirty flag and sha256,
indexes them and gives their sides, keeping them for the next call, over
a scratch cache and main checkout with a stand-in sim that writes
golden_cli's job dirs; base_binary builds one base at a time, each under
its own commit's label, over a scratch repo with a stand-in cargo:

  python3 hack/simlab/tests/test_suite.py
"""

import concurrent.futures as cf
import functools
import hashlib
import importlib.util
import io
import json
import os
import sys
import tempfile
import time
import tomllib
import unittest
from pathlib import Path
from unittest import mock

import golden_cli
import golden_suite
import goldens

HACK = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(HACK))

from simlab import store, store_host  # noqa: E402
from simlab import suite as lab  # noqa: E402


@functools.cache
def farm_py():
    """This checkout's hack/sim-farm/farm.py as a module of its own (it
    imports worker beside it): the authority on a matrix's canary job."""
    if str(HACK / "sim-farm") not in sys.path:
        sys.path.insert(0, str(HACK / "sim-farm"))
    spec = importlib.util.spec_from_file_location("sim_farm_farm_suite", HACK / "sim-farm" / "farm.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


# A sim binary as run_jobs runs one: it writes the job dir made for its
# seed into its output dir and prints its row, or fails without one. With
# FAKE_ENVS, it writes its STRIMS_SIM_* settings and RUST_LOG into a file
# of its own there.
SIM = f"""#!{sys.executable}
import json, os, shutil, sys
d = os.path.join(os.environ["FAKE_JOBS"], os.environ["STRIMS_SIM_SEED"])
if not os.path.isdir(d):
    sys.exit("no job for this seed")
if "FAKE_ENVS" in os.environ:
    with open(os.path.join(os.environ["FAKE_ENVS"], f"{{os.getpid()}}.json"), "w") as f:
        json.dump({{k: v for k, v in os.environ.items() if k.startswith("STRIMS_SIM_") or k == "RUST_LOG"}}, f)
shutil.copytree(d, os.environ["STRIMS_SIM_OUT"], dirs_exist_ok=True, ignore=shutil.ignore_patterns("row.json"))
print("ROW " + open(os.path.join(d, "row.json")).read())
"""

# cargo as suite.build runs it in a scratch repo's worktree: its "binary"
# (in FAKE_CARGO_OUT) holds the worktree's crates/x as it is once cargo
# ends, FAKE_CARGO_SECS after it marks its start in FAKE_CARGO_STARTED;
# with FAKE_CARGO_MOVE, it first checks the worktree out at that commit.
CARGO = f"""#!{sys.executable}
import json, os, pathlib, subprocess, time
if os.environ.get("FAKE_CARGO_STARTED"):
    pathlib.Path(os.environ["FAKE_CARGO_STARTED"]).touch()
if os.environ.get("FAKE_CARGO_MOVE"):
    subprocess.run(["git", "checkout", "--detach", "--quiet", os.environ["FAKE_CARGO_MOVE"]], check=True)
time.sleep(float(os.environ.get("FAKE_CARGO_SECS", "0")))
exe = pathlib.Path(os.environ["FAKE_CARGO_OUT"]) / f"scenarios-{{os.getpid()}}"
exe.write_text(pathlib.Path("crates/x").read_text())
print(json.dumps({{"reason": "compiler-artifact", "target": {{"name": "scenarios"}}, "executable": str(exe)}}))
"""


class Matrices(unittest.TestCase):
    def written(self, cell_env=(), **kw):
        """The files write_matrices writes for `kw` over the smoke tier,
        its cells with `cell_env` (KEY=VALUE, cells(env=)), as
        golden_suite names them, and its Matrices."""
        with tempfile.TemporaryDirectory(prefix="simlab-matrices-") as tmp:
            tmp = Path(tmp)
            with mock.patch.object(lab, "WORK", tmp / "work"), \
                    mock.patch.object(lab, "farm_root", lambda: tmp / "main"):
                m = lab.write_matrices(lab.cells("smoke", env=cell_env), range(2001, 2033), **kw)
            text = "".join(f"=== {f.relative_to(tmp)}\n{f.read_text()}"
                           for f in sorted(p for p in tmp.rglob("*") if p.is_file()))
            return text, m, tmp

    def golden(self, name):
        return goldens.read(golden_suite.GOLDEN)[name].split("--- exit 0\n", 1)[1]

    def test_sets_as_the_cli_writes_them(self):
        text, m, tmp = self.written(sets=["x", "y,z"], ref=golden_suite.A,
                                    knob={"strims-sim": "STRIMS_SIM_EXP"})
        self.assertEqual(text, self.golden("smoke-sets"))
        cells = lab.cells("smoke")
        self.assertEqual([(Path(x.path).relative_to(tmp / "work" / "farm").name, x.cell, x.env) for x in m.matrices],
                         [(f"{m.name}-{i:02d}.toml", c["name"], c["env"]) for i, c in enumerate(cells)])
        self.assertEqual((m.index["base"], m.index["values"], m.index["knob"]),
                         ("off", ["off", "x", "y,z"], {"strims-sim": "STRIMS_SIM_EXP"}))

    def test_refs_as_the_cli_writes_them(self):
        text, m, _ = self.written(arms={"base": golden_suite.A, "new": golden_suite.B})
        self.assertEqual(text, self.golden("smoke-refs"))
        self.assertEqual((m.index["arms"], m.index["base"]), ({"base": golden_suite.A, "new": golden_suite.B}, "base"))
        self.assertNotIn("knob", m.index)

    def test_an_arm_without_settings_is_its_ref(self):
        """An arm whose env is empty, None or missing writes, names and
        indexes its run as its ref alone does."""
        for new in ({"ref": golden_suite.B}, {"ref": golden_suite.B, "env": None}):
            with self.subTest(new=new):
                text, m, _ = self.written(arms={"base": {"ref": golden_suite.A, "env": {}}, "new": new})
                self.assertEqual(text, self.golden("smoke-refs"))
                self.assertNotIn("arm_env", m.index)

    def canaries(self, written):
        """Each matrix's [canary] of write_matrices' `written` (as
        self.written gives it), by its cell."""
        text, m, tmp = written
        files = dict(f.split("\n", 1) for f in text.split("=== ")[1:])
        return {x.cell: tomllib.loads(files[str(Path(x.path).relative_to(tmp))])["canary"] for x in m.matrices}

    def farm_jobs(self, written):
        """Each matrix of write_matrices' `written` as farm.py reads and
        resolves it (its keys hashing a stand-in binary), by its cell: its
        canary job's env, and each arm's jobs' envs in farm.py's order."""
        text, m, tmp = written
        files = dict(f.split("\n", 1) for f in text.split("=== ")[1:])
        fp, out = farm_py(), {}
        with tempfile.TemporaryDirectory(prefix="simlab-farm-matrices-") as d, \
                mock.patch.object(fp, "bin_hash", lambda name: "h"):
            for x in m.matrices:
                path = Path(d) / Path(x.path).name
                path.write_text(files[str(Path(x.path).relative_to(tmp))])
                matrix = fp.Matrix(str(path))
                matrix.resolve()
                jobs = {}
                for j in matrix.jobs():
                    jobs.setdefault(j.arm, []).append(dict(j.env))
                out[x.cell] = dict(matrix.canary_job().env), jobs
        return out

    def test_the_canary_runs_the_first_arms_audience(self):
        """farm.py's canary is the first arm's first job: where that arm's
        settings give an audience the canary's stream can't hold, every
        viewer starts with the seed and stays, as for the same settings in
        the cell's env; another arm's settings don't reach it."""
        event = {"STRIMS_SIM_ARRIVALS": lab.EVENT}
        held = {"STRIMS_SIM_STREAM_SECS": "5", "STRIMS_SIM_ARRIVALS": "t0", "STRIMS_SIM_DEPART": "off"}
        cells = [c["name"] for c in lab.cells("smoke")]
        own = self.canaries(self.written(arms={"base": {"ref": golden_suite.A, "env": event},
                                               "new": golden_suite.B}))
        folded = self.canaries(self.written(cell_env=[f"STRIMS_SIM_ARRIVALS={lab.EVENT}"],
                                            arms={"base": golden_suite.A, "new": golden_suite.B}))
        self.assertEqual(own, folded)
        self.assertEqual(own, {c: held for c in cells})
        second = self.canaries(self.written(arms={"base": golden_suite.A,
                                                  "new": {"ref": golden_suite.B, "env": event}}))
        self.assertEqual(second, {c: {"STRIMS_SIM_STREAM_SECS": "5"} for c in cells})

    def test_the_canary_replaces_only_an_audience_strims_sim_takes(self):
        """A run of sets of an audience knob, `off` first unless no_off: a
        departures knob's off is no departure, so the canary keeps the
        first job's trickle; an arrivals knob's off, which strims-sim
        refuses, stays the canary's, which fails as that knob's every off
        job would, as does any audience value that doesn't parse, the
        other knob's value replaced where strims-sim takes it."""
        arrivals, depart = "STRIMS_SIM_ARRIVALS", "STRIMS_SIM_DEPART"
        secs = {"STRIMS_SIM_STREAM_SECS": str(lab.CANARY_SECS)}
        held = {**secs, arrivals: "t0", depart: "off"}
        for knob, value, cell_env, no_off, first, want in [
            (depart, lab.END, [f"{arrivals}=trickle"], False, {arrivals: "trickle", depart: "off"}, secs),
            (depart, lab.END, [f"{arrivals}=trickle"], True, {arrivals: "trickle", depart: lab.END}, held),
            (arrivals, "trickle:1", [], False, {arrivals: "off"}, secs),
            (arrivals, "trickle:1", [], True, {arrivals: "trickle:1"}, held),
            (depart, lab.END, [f"{arrivals}=burst:5"], True, {arrivals: "burst:5", depart: lab.END},
             {**secs, depart: "off"}),
            (arrivals, lab.EVENT, [f"{depart}=60:40"], True, {arrivals: lab.EVENT, depart: "60:40"},
             {**secs, arrivals: "t0"}),
        ]:
            with self.subTest(knob=knob, cell_env=cell_env, no_off=no_off):
                written = self.written(cell_env=cell_env, sets=[value], no_off=no_off, ref=golden_suite.A,
                                       knob={"strims-sim": knob})
                for canary, jobs in self.farm_jobs(written).values():
                    job = jobs["x"][0]
                    self.assertEqual({k: job.get(k) for k in first}, first)
                    self.assertEqual(canary, {**job, **want})

    def test_the_canary_moves_timed_settings_inside_its_run(self):
        """A first job with a competing upload or an uplink step, from the
        cell, the first arm or a run of sets' first value, gets a canary,
        as farm.py runs it, whose times past its stream (CANARY_SECS) move
        to the stream's end: strims-sim refuses a time past the run's end
        (Scenario::in_run). The rest of the setting (its hosts, uploads'
        lengths, steps' factors) and the job's other settings stay as they
        are, so strims-sim refuses in the canary what it refuses of them in
        the job; a time inside the stream, a setting off or blank and a
        time that doesn't parse aren't moved, and a second arm's settings
        stay its own."""
        compete, scale = "STRIMS_SIM_COMPETE", "STRIMS_SIM_UP_SCALE"
        timed = {compete: "seed@20:30", scale: "viewers@3:0.5 60:1"}
        moved = {compete: "seed@5:30", scale: "viewers@3:0.5 5:1"}
        secs = {"STRIMS_SIM_STREAM_SECS": str(lab.CANARY_SECS)}
        refs = {"base": golden_suite.A, "new": golden_suite.B}
        for how, kw in [
            ("cell", dict(cell_env=[f"{k}={v}" for k, v in timed.items()], arms=refs)),
            ("arm", dict(arms={"base": {"ref": golden_suite.A, "env": timed}, "new": golden_suite.B})),
        ]:
            with self.subTest(how=how):
                for canary, jobs in self.farm_jobs(self.written(**kw)).values():
                    self.assertEqual({k: jobs["base"][0][k] for k in timed}, timed)
                    self.assertEqual(canary, {**jobs["base"][0], **secs, **moved})
        # A run of sets whose knob is one: its first value's job.
        written = self.written(sets=["seed@20:30"], no_off=True, ref=golden_suite.A, knob={"strims-sim": compete})
        for canary, jobs in self.farm_jobs(written).values():
            self.assertEqual(jobs["x"][0][compete], "seed@20:30")
            self.assertEqual(canary, {**jobs["x"][0], **secs, compete: "seed@5:30"})
        # Nothing to move: the canary runs the job's own value.
        for v in ("seed@5:30", "seed@20s:30", "off", ""):
            with self.subTest(v=v):
                for canary, jobs in self.farm_jobs(self.written(cell_env=[f"{compete}={v}"], arms=refs)).values():
                    self.assertEqual(canary, {**jobs["base"][0], **secs})
                    self.assertEqual(canary[compete], v)
        # A second arm's: the canary, the first arm's job, has none, and
        # the second arm's jobs keep theirs.
        written = self.written(arms={"base": golden_suite.A, "new": {"ref": golden_suite.B, "env": timed}})
        for canary, jobs in self.farm_jobs(written).values():
            self.assertEqual(canary, {**jobs["base"][0], **secs})
            self.assertFalse(set(timed) & set(canary))
            self.assertTrue(jobs["new"])
            self.assertTrue(all({k: env[k] for k in timed} == timed for env in jobs["new"]))

    def test_arm_settings_in_the_matrices_name_and_index(self):
        told = {"STRIMS_SIM_KNOWN_UPLINK": "full", "X.Y": 'a "b"'}
        text, m, tmp = self.written(arms={"base": golden_suite.A, "told": {"ref": golden_suite.A, "env": told}})
        plain = self.written(arms={"base": golden_suite.A, "told": golden_suite.A})[1]
        self.assertNotEqual(m.name, plain.name)
        self.assertNotIn("arm_env", plain.index)
        files = dict(f.split("\n", 1) for f in text.split("=== ")[1:])
        # Each matrix's arms as farm.py reads them: a string, or a table of
        # ref and env, its keys quoted where TOML wouldn't take them bare.
        for x in m.matrices:
            doc = tomllib.loads(files[str(Path(x.path).relative_to(tmp))])
            self.assertEqual(doc["arms"], {"base": golden_suite.A, "told": {"ref": golden_suite.A, "env": told}})
            self.assertEqual(doc["env"], x.env)
        self.assertIn('told = { ref = "%s", env = { STRIMS_SIM_KNOWN_UPLINK = "full", "X.Y" = "a \\"b\\"" } }'
                      % golden_suite.A, text)
        self.assertEqual((m.index["arms"], m.index["arm_env"]),
                         ({"base": golden_suite.A, "told": golden_suite.A}, {"told": told}))
        self.assertEqual(json.loads(files[f"main/target/sim-suite/farm-runs/pending/{m.name}.json"]), m.index)
        # One arm's settings alone tell two runs apart.
        other = self.written(arms={"base": golden_suite.A,
                                   "told": {"ref": golden_suite.A, "env": {**told, "STRIMS_SIM_KNOWN_UPLINK": "half"}}})
        self.assertNotEqual(other[1].name, m.name)
        moved = self.written(arms={"base": {"ref": golden_suite.A, "env": told}, "told": golden_suite.A})
        self.assertNotEqual(moved[1].name, m.name)

    def test_an_arm_of_another_form_is_refused(self):
        a = golden_suite.A
        for arm in ({"ref": a, "commit": "x"}, {"env": {"A": "1"}}, {"ref": a, "env": {"A": 1}},
                    {"ref": a, "env": "A=1"}, {"ref": a, "env": {"STRIMS_SIM_SEED": "1"}},
                    *({"ref": a, "env": falsy} for falsy in ("", [], 0, False))):
            with self.subTest(arm=arm), self.assertRaises(ValueError):
                self.written(arms={"base": golden_suite.A, "told": arm})

    def test_cells(self):
        every = lab.cells("peers", ["viewer-churn", "star-15"], ["STRIMS_SIM_DEPART=60:40:10", "X=a=b"])
        self.assertEqual([c["name"] for c in every], ["star-15", "viewer-churn"])
        self.assertEqual([(c["env"]["STRIMS_SIM_DEPART"], c["env"]["X"]) for c in every], [("60:40:10", "a=b")] * 2)
        self.assertEqual(lab.cells("smoke"), lab.TIERS["smoke"])


class LocalRuns(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-runs-")
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        jobs = root / "jobs"
        for seed in (1, 2):
            job = golden_cli.JOBS[2][:6] + (seed,) + golden_cli.JOBS[2][7:]
            j = golden_cli.job_dir(jobs / str(seed), job)
            (jobs / str(seed) / "row.json").write_text(json.dumps(j["row"]))
        # The cache and the catalog's main checkout are the scratch dir's
        # (golden_cli's fixtures load simdb_test, which sets simlab.suite's
        # simdb: its own).
        sm = lab.simdb()
        (root / "main").mkdir()
        for p in (mock.patch.object(lab, "_simdb", sm), mock.patch.object(lab, "_catalog", None),
                  mock.patch.object(lab, "WORK", root / "work"),
                  mock.patch.object(sm, "main_checkout", lambda: root / "main"),
                  mock.patch.dict(os.environ, {"SIM_DB_ROOT": str(root / "sim-db")})):
            p.start()
            self.addCleanup(p.stop)
        self.bin = root / "bin"
        self.bin.mkdir()
        (self.bin / lab.SIM).write_text(SIM)
        (self.bin / lab.SIM).chmod(0o755)
        self.cell = lab.cell("halve-5", lab.SIM, "calibration_star", {**golden_cli.SS_ENV, "FAKE_JOBS": str(jobs)}, 1,
                             "a halving")

    def run_cells(self):
        runs = {"fake": (self.bin, lambda c: [1, 2, 3], lab.SIM, {})}
        real, self.ran = store.execute, []

        def execute(*a, **kw):
            self.ran.append(a)
            return real(*a, **kw)

        with mock.patch.object(sys, "stderr", io.StringIO()), mock.patch.object(store, "execute", execute):
            got = lab.run_cells([self.cell], runs, 2, 4)
        # The CLI is back for what follows.
        self.assertIsNone(store_host.EXECUTOR)
        return got

    def test_runs_fold_and_keep(self):
        rows, failures = self.run_cells()
        # The invocation's store folded and exported in the module.
        self.assertTrue(self.ran)
        self.assertEqual(len(failures), 1)
        self.assertRegex(failures[0], r"^fake halve-5 seed 3: exit 1: .*no job for this seed")
        side = rows["fake"]
        self.assertEqual(set(side), {("halve-5", 1), ("halve-5", 2)})
        for (_, seed), (k, src) in side.items():
            self.assertEqual(k, lab.job_id("fake", self.cell, seed))
            self.assertRegex(src, rf"^suite/{lab.ROOT.name}/\d{{8}}T\d{{6}}-\d+-\d+$")
        self.assertEqual(lab.held([k for k, _ in side.values()]), {k for k, _ in side.values()})
        kept = lab.load_rows(lab.WORK / "rows" / "fake.jsonl")
        self.assertEqual({r["id"]: (r["seed"], r["trace"]) for r in kept.values()},
                         {k: (seed, f"tr-{golden_cli.JOBS[2][1]}") for (_, seed), (k, _) in side.items()})
        # The next call runs only the seed it lacks, and keeps the rest.
        again, failures = self.run_cells()
        self.assertEqual(again, rows)
        self.assertEqual(len(failures), 1)

    def test_jobs_carry_their_binary(self):
        """A recorded binary's jobs come out of the fold and the index with
        the commit it was built from, its dirty flag and its sha256: in
        the store's runs, in jobs, as their experiment's arm, and in
        commits; a binary without a record has none but its sha256."""
        head = lab.git("rev-parse", "HEAD")
        digest = hashlib.sha256((self.bin / lab.SIM).read_bytes()).hexdigest()
        lab.record_build(self.bin, head, True)
        # A record already there stays; the binary's own sha256 is hashed.
        lab.record_build(self.bin, "0" * 40, False, replace=False)
        self.assertEqual(lab.provenance(self.bin, lab.SIM), {"commit": head, "dirty": True, "binary_sha256": digest})
        bare = self.bin.parent / "bare"
        bare.mkdir()
        (bare / lab.SIM).write_text(SIM)
        (bare / lab.SIM).chmod(0o755)
        runs = {"fake": (self.bin, lambda c: [1, 2], lab.SIM, {}), "bare": (bare, lambda c: [1], lab.SIM, {})}
        with mock.patch.object(sys, "stderr", io.StringIO()):
            rows, failures = lab.run_cells([self.cell], runs, 2, 4)
        self.assertEqual(failures, [])
        (src,) = {s for side in rows.values() for _, s in side.values()}
        stored = store.execute(f"SELECT k, commit, dirty, binary_sha256 FROM read_parquet("
                               f"{store_host.q(lab.Invocation.dest(src.rsplit('/', 1)[1]) / 'runs.parquet')}) "
                               "ORDER BY k;")
        bare_digest = hashlib.sha256((bare / lab.SIM).read_bytes()).hexdigest()
        want = {lab.job_id("fake", self.cell, s): (head, True, digest) for s in (1, 2)}
        want[lab.job_id("bare", self.cell, 1)] = (None, None, bare_digest)
        self.assertEqual({r["k"]: (r["commit"], r["dirty"], r["binary_sha256"]) for r in stored}, want)
        cat = lab.catalog()
        got = cat.lake("SELECT k, commit, dirty, binary_sha256, origin FROM jobs ORDER BY k;")
        self.assertEqual({r["k"]: (r["commit"], r["dirty"], r["binary_sha256"]) for r in got}, want)
        self.assertEqual({r["origin"] for r in got}, {"suite"})
        (exp,) = cat.lake(f"SELECT kind, arms, arm_labels FROM experiments WHERE exp_id = {store_host.q(src)};")
        self.assertEqual((exp["kind"], exp["arms"], exp["arm_labels"]), ("local", {"fake": head}, ["bare", "fake"]))
        (c,) = cat.lake("SELECT c.sha, c.subject FROM jobs j JOIN commits c ON c.sha = j.commit GROUP BY ALL;")
        self.assertEqual((c["sha"], c["subject"]), (head, lab.git("log", "-1", "--format=%s", head)))

    def test_each_job_folds_as_it_ends(self):
        """One slot, seed 3 (which fails) first: each job folds once it
        ends, alone, and the output dirs of the jobs before it, folded or
        failed, are gone by then."""
        sm = lab.simdb()
        real, folds = sm.fold, []

        def fold(db, jobs, src, **kw):
            jobs = list(jobs)
            out = Path(jobs[0]["dir"]).parent
            folds.append(([j["seed"] for j in jobs], len(list(out.iterdir()))))
            return real(db, jobs, src, **kw)

        runs = {"fake": (self.bin, lambda c: [3, 1, 2], lab.SIM, {})}
        with mock.patch.object(sys, "stderr", io.StringIO()), mock.patch.object(sm, "fold", fold):
            rows, failures = lab.run_cells([self.cell], runs, 1, 4)
        self.assertEqual(folds, [([1], 2), ([2], 1)])
        self.assertEqual(set(rows["fake"]), {("halve-5", 1), ("halve-5", 2)})
        self.assertEqual(len(failures), 1)

    def test_jobs_run_under_their_settings_alone(self):
        """A STRIMS_SIM_* setting exported in the caller's environment
        reaches no job, which runs under its cell's settings and its arm's
        alone, and run_cells names it; other variables pass. The runs keep
        their rows in a `work` dir of their own."""
        envs = self.bin.parent / "envs"
        envs.mkdir()
        cell = {**self.cell, "env": {**self.cell["env"], "FAKE_ENVS": str(envs)}}
        runs = {"fake": (self.bin, lambda c: [1, 2], lab.SIM, {"STRIMS_SIM_EXP": "x"})}
        err = io.StringIO()
        work = self.bin.parent / "own-work"
        with mock.patch.dict(os.environ, {"STRIMS_SIM_KNOWN_UPLINK": "full", "RUST_LOG": "warn"}), \
                mock.patch.object(sys, "stderr", err):
            rows, failures = lab.run_cells([cell], runs, 2, 4, work=work)
        self.assertEqual(failures, [])
        self.assertEqual(set(rows["fake"]), {("halve-5", 1), ("halve-5", 2)})
        self.assertEqual(set(lab.load_rows(work / "rows" / "fake.jsonl")), {k for k, _ in rows["fake"].values()})
        settings = {k: v for k, v in cell["env"].items() if k.startswith("STRIMS_SIM_")}
        got = [json.loads(f.read_text()) for f in envs.iterdir()]
        for e in got:
            del e["STRIMS_SIM_OUT"]
        self.assertEqual(sorted(got, key=lambda e: e["STRIMS_SIM_SEED"]),
                         [{**settings, "STRIMS_SIM_EXP": "x", "STRIMS_SIM_SEED": str(s), "RUST_LOG": "warn"}
                          for s in (1, 2)])
        self.assertIn("ignoring STRIMS_SIM_KNOWN_UPLINK=full from the environment", err.getvalue())
        # The fold records the cell's settings, the label tagging the arm's.
        got = lab.catalog().lake("SELECT env FROM jobs;")
        self.assertEqual([r["env"] for r in got], [cell["env"]] * 2)


class BaseBuilds(unittest.TestCase):
    """base_binary over a scratch repo of two commits, `a` and `b`, which
    build binaries holding "a" and "b" (CARGO)."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-bases-")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        repo = self.root / "repo"
        (repo / "crates").mkdir(parents=True)
        real = lab.git
        git = lambda *a, cwd=repo: real(*a, cwd=cwd)
        git("init", "--quiet")
        self.shas = {}
        for x in ("a", "b"):
            (repo / "crates" / "x").write_text(x)
            git("add", "crates/x")
            git("-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "--quiet",
                "-m", x)
            self.shas[x] = git("rev-parse", "HEAD")
        fake = self.root / "fakebin"
        fake.mkdir()
        (fake / "cargo").write_text(CARGO)
        (fake / "cargo").chmod(0o755)
        (self.root / "cargo-out").mkdir()
        for p in (mock.patch.object(lab, "git", git), mock.patch.object(lab, "WORK", self.root / "work"),
                  mock.patch.dict(os.environ, {"PATH": f"{fake}{os.pathsep}{os.environ['PATH']}",
                                               "FAKE_CARGO_OUT": str(self.root / "cargo-out")}),
                  mock.patch.object(sys, "stderr", io.StringIO())):
            p.start()
            self.addCleanup(p.stop)

    def built(self, label, dest):
        return (dest / lab.SIM).read_text(), json.loads((dest / lab.BUILT).read_text())["commit"]

    def test_bases_build_one_at_a_time(self):
        """Two invocations building other bases at once: the second's
        checkout waits for the first's build, so each label's binary and
        record are its own commit's."""
        started = self.root / "started"
        with mock.patch.dict(os.environ, {"FAKE_CARGO_SECS": "1", "FAKE_CARGO_STARTED": str(started)}), \
                cf.ThreadPoolExecutor(2) as ex:
            first = ex.submit(lab.base_binary, self.shas["a"], lab.SIM, False)
            deadline = time.monotonic() + 60
            while not started.exists() and not first.done() and time.monotonic() < deadline:
                time.sleep(0.01)
            second = ex.submit(lab.base_binary, self.shas["b"], lab.SIM, False)
            got = [first.result(), second.result()]
        self.assertEqual([self.built(*g) for g in got], [("a", self.shas["a"]), ("b", self.shas["b"])])
        self.assertEqual([g[0] for g in got], [f"{lab.SIM}-{lab.build_key(self.shas[x], lab.SIM)}" for x in "ab"])
        # Kept: a base built already isn't built again.
        with mock.patch.dict(os.environ, {"FAKE_CARGO_MOVE": "nonexistent"}):
            self.assertEqual(lab.base_binary(self.shas["a"], lab.SIM, False), got[0])

    def test_a_base_moved_under_its_build_is_not_kept(self):
        """The base worktree checked out at another commit while cargo
        built: the build fails, and nothing goes under the base's label."""
        with mock.patch.dict(os.environ, {"FAKE_CARGO_MOVE": self.shas["b"]}), \
                self.assertRaisesRegex(SystemExit, f"moved to {self.shas['b'][:12]} while {self.shas['a'][:12]}"):
            lab.base_binary(self.shas["a"], lab.SIM, False)
        label = f"{lab.SIM}-{lab.build_key(self.shas['a'], lab.SIM)}"
        self.assertFalse((lab.WORK / "bin" / label / lab.SIM).exists())


if __name__ == "__main__":
    unittest.main()
