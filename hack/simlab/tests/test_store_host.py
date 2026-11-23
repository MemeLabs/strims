#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The farm hosts' store as a host gets it: farm.py's HOST_FILES copied
into an empty directory, as its instances' farm/, and the worker imported
there by a Python with neither the repo nor any site-packages on its path
(`-I -S`, so no duckdb module), whose store (store_host.py, beside it)
folds and exports both sims' jobs (golden_cli's) through the pinned DuckDB
CLI into the manifest and files simdb.py's fold and export give; every
module the host loads is the standard library's or a file it was sent;
and processes spilling into one cache root at once, each into a dir of
its own (store_host.spill_dir):

  python3 hack/simlab/tests/test_store_host.py
"""

import json
import os
import shutil
import subprocess
import sys
import sysconfig
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HACK = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(HACK))

from simlab import bootstrap  # noqa: E402

if __name__ == "__main__":
    bootstrap.engine(__file__)

import golden_cli  # noqa: E402
from simlab import engine, store_host  # noqa: E402

# On the host: the worker, from the files it was sent, folds and exports
# a flush's jobs, and says what it loaded.
HOST = """
import json, sys
farm, jobs, db, dest = sys.argv[1:]
sys.path.insert(0, farm)
import worker
store = worker.store()
wrote = store.fold(db, json.loads(open(jobs).read()), "farm/sr0001-00+0more-aaaa/i-1/0", threads=2, memory="1GB")
manifest = store.export(db, dest, threads=2)
files = sorted({m.__file__ for m in list(sys.modules.values()) if getattr(m, "__file__", None)})
print(json.dumps({"wrote": wrote, "manifest": manifest, "store": store.__file__, "pins": store.DUCKDB_VERSION,
                  "files": files, "duckdb": "duckdb" in sys.modules}))
"""

# A process of the store's (store_host.py alone, in the CLI; or with
# simlab.store's executor, in the duckdb module) running a GROUP BY that
# needs more than its memory limit: DuckDB spills, and the rows come back
# from the spill, beside the spill dir the query had. The same query
# allowed no spill fails first (`control`, its error), so it does spill.
SPILL = """
import json, os, sys
sys.path.insert(0, sys.argv[1])
if sys.argv[3] == "module":
    sys.path.insert(0, os.path.dirname(sys.argv[1]))
    from simlab import store, store_host
    store.install()
else:
    import store_host
n = int(sys.argv[2])
query = ("SET preserve_insertion_order=false; SELECT count(*) AS n, sum(c) AS c, sum(s) AS s, "
         "current_setting('temp_directory') AS spill "
         f"FROM (SELECT x % 1500000 AS k, count(*) AS c, sum(x) AS s FROM range({n}) t(x) GROUP BY k)")
try:
    store_host.duck("SET max_temp_directory_size='0KB'; " + query, threads=2, memory="48MB")
    control = None
except store_host.DuckError as e:
    control = str(e)
rows = store_host.duck(query, threads=2, memory="48MB")
print(json.dumps({"rows": rows, "control": control}))
"""


def host_files():
    """farm.py's HOST_FILES, as an importer of farm.py reads them."""
    sys.path.insert(0, str(HACK / "sim-farm"))
    try:
        import farm
    finally:
        sys.path.remove(str(HACK / "sim-farm"))
    return farm.HOST_FILES


class Host(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-host-")
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        p = mock.patch.dict(os.environ, {"SIM_DB_ROOT": str(self.dir / "here")})
        p.start()
        self.addCleanup(p.stop)
        (self.dir / "here").mkdir()

    def test_a_relative_cache_root_is_made_absolute(self):
        # The catalog keeps the lake's data path as an index gives it: a
        # relative one would read from whatever directory a reader runs in.
        cwd = Path.cwd()
        self.addCleanup(os.chdir, cwd)
        os.chdir(self.dir)
        with mock.patch.dict(os.environ, {"SIM_DB_ROOT": "here"}):
            self.assertEqual(store_host.cache_root(), self.dir / "here")
        self.assertEqual(store_host.cache_root(), self.dir / "here")

    def test_a_host_folds_and_exports_with_the_files_it_is_sent(self):
        farm = self.dir / "farm"
        farm.mkdir()
        sent = host_files()
        for f in sent:
            shutil.copy2(f, farm / Path(f).name)
        self.assertIn("store_host.py", {Path(f).name for f in sent})
        jobs = [golden_cli.job_dir(self.dir / "jobs" / f"{i:02d}", j) for i, j in enumerate(golden_cli.JOBS[:4])]
        self.assertEqual({j["sim"] for j in jobs}, {"strims-sim"})
        (self.dir / "jobs.json").write_text(json.dumps(jobs))
        cli = store_host.duckdb_bin()
        env = {"PATH": os.environ.get("PATH", ""), "HOME": str(self.dir), "SIM_DB_ROOT": str(self.dir / "store"),
               "SIM_DUCKDB": str(cli)}
        (self.dir / "store").mkdir()
        p = subprocess.run([sys.executable, "-I", "-S", "-c", HOST, str(farm), str(self.dir / "jobs.json"),
                            str(self.dir / "store" / "gen-0.duckdb"), str(self.dir / "flush")],
                           cwd=self.dir / "store", env=env, capture_output=True, text=True)
        self.assertEqual(p.returncode, 0, p.stderr)
        got = json.loads(p.stdout)
        self.assertEqual(Path(got["store"]), farm / "store_host.py")
        self.assertEqual(got["pins"], engine.DUCKDB_VERSION)
        self.assertFalse(got["duckdb"])
        stdlib = [Path(sysconfig.get_paths()[k]).resolve() for k in ("stdlib", "platstdlib")]
        for f in map(lambda x: Path(x).resolve(), got["files"]):
            self.assertTrue(f.parent == farm.resolve() or any(f.is_relative_to(d) for d in stdlib), f)
        # What simdb.py's fold and export (the same store, in the CLI)
        # give of the same jobs.
        sm = golden_cli.simdb_test().simdb
        with mock.patch.object(store_host, "EXECUTOR", None):
            wrote = sm.fold(self.dir / "here.duckdb", jobs, "farm/sr0001-00+0more-aaaa/i-1/0", threads=2)
            want = sm.export(self.dir / "here.duckdb", self.dir / "want", threads=2)
        self.assertEqual(got["wrote"], wrote)
        self.assertEqual(dict(got["manifest"], at=None), dict(want, at=None))
        self.assertEqual(sorted(p.name for p in (self.dir / "flush").iterdir()),
                         sorted(p.name for p in (self.dir / "want").iterdir()))


class Spill(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-spill-")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "root"
        self.root.mkdir()
        p = mock.patch.dict(os.environ, {"SIM_DB_ROOT": str(self.root)})
        p.start()
        self.addCleanup(p.stop)

    def test_processes_spilling_into_one_root_at_once_keep_their_own_files(self):
        # Spilling into one shared dir, the two fail ("Could not read
        # enough bytes from file .../duckdb_temp_storage_*.tmp") or read
        # each other's blocks back.
        env = {"PATH": os.environ.get("PATH", ""), "HOME": os.environ.get("HOME", ""),
               "SIM_DB_ROOT": str(self.root), "SIM_DUCKDB": str(store_host.duckdb_bin())}
        ns = (3_000_001, 3_000_002)
        for how, flags in (("cli", ["-I", "-S"]), ("module", [])):
            with self.subTest(how):
                procs = [subprocess.Popen([sys.executable, *flags, "-c", SPILL, str(HACK / "simlab"), str(n), how],
                                          env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                         for n in ns]
                got = []
                for proc in procs:
                    out, err = proc.communicate(timeout=120)
                    self.assertEqual(proc.returncode, 0, err)
                    got.append(json.loads(out))
                spills = []
                for n, g in zip(ns, got):
                    self.assertIsNotNone(g["control"])
                    self.assertIn("max_temp_directory_size", g["control"])
                    [row] = g["rows"]
                    spills.append(Path(row.pop("spill")))
                    self.assertEqual(row, {"n": 1_500_000, "c": n, "s": n * (n - 1) // 2})
                    self.assertEqual(spills[-1].parent, self.root / "tmp")
                self.assertNotEqual(spills[0], spills[1])
                self.assertEqual(list((self.root / "tmp").iterdir()), [])

    def test_a_spill_dir_goes_when_its_block_fails(self):
        with self.assertRaises(KeyError):
            with store_host.spilling() as d:
                self.assertTrue(d.is_dir())
                raise KeyError(d)
        self.assertFalse(d.exists())

    def test_the_spill_dirs_of_ended_processes_are_swept(self):
        ended = subprocess.Popen([sys.executable, "-c", ""])
        ended.wait()
        tmp = self.root / "tmp"
        for name in (f"{ended.pid}-1", f"{os.getpid()}-1", "testbed-x1", "console"):
            (tmp / name).mkdir(parents=True)
            (tmp / name / "duckdb_temp_storage_S32K-0.tmp").write_bytes(b"x")
        d = store_host.spill_dir()
        self.assertEqual(sorted(p.name for p in tmp.iterdir()),
                         sorted([d.name, f"{os.getpid()}-1", "testbed-x1", "console"]))

    def test_names_no_pid_can_have_are_kept(self):
        # os.kill raises OverflowError past a pid_t's range.
        tmp = self.root / "tmp"
        for name in ("20261123070000-1", f"{2**64}-1"):
            (tmp / name).mkdir(parents=True)
        d = store_host.spill_dir()
        self.assertEqual(sorted(p.name for p in tmp.iterdir()), sorted([d.name, "20261123070000-1", f"{2**64}-1"]))

    def test_without_a_cache_root_nothing_spills(self):
        shutil.rmtree(self.root)
        self.assertIsNone(store_host.spill_dir())
        with store_host.spilling() as d:
            self.assertIsNone(d)


if __name__ == "__main__":
    unittest.main()
