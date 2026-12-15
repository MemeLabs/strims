# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""simlab.relayload: strims-relayload's runs into the cache.

  Ingest   runs folded as source relayload/<name>, each a job of its
           job.json's cell, arm and seed with its tables; a run another
           relayload source holds refused, an existing source refused,
           another sim's job refused

  python3 hack/simlab/tests/test_relayload.py
"""

import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
HACK = HERE.parents[1]
sys.path.insert(0, str(HACK))
sys.path.insert(0, str(HERE))

from simlab import bootstrap  # noqa: E402

if __name__ == "__main__":
    bootstrap.engine(__file__)

import golden_cli  # noqa: E402
from simlab import relayload, store_host  # noqa: E402


def tables(d):
    """A relayload run's tables, some of each one's columns, written in `d`
    as crates/strims-relayload's tables.rs writes them."""
    golden_cli.write_table(d, "relayload_seconds", [("t_s", "BIGINT"), ("step", "BIGINT"), ("viewers", "BIGINT"),
                                                    ("written_bps", "BIGINT"), ("relay_cpu", "DOUBLE"),
                                                    ("stalled_viewers", "BIGINT")],
                           [(0, 0, 10, 1_250_000, 0.25, 0), (1, 0, 10, None, None, 1)])
    golden_cli.write_table(d, "relayload_stream_seconds", [("stream", "BIGINT"), ("t_s", "BIGINT"),
                                                           ("stream_bps", "BIGINT"), ("weight", "BIGINT"),
                                                           ("fixed_viewers", "BIGINT"), ("viewers", "BIGINT")],
                           [(0, 0, 750_000, 1, None, 8), (1, 0, 375_000, None, 2, 2)])
    golden_cli.write_table(d, "relayload_steps", [("step", "BIGINT"), ("viewers", "BIGINT"),
                                                  ("stalled_share", "DOUBLE"), ("worst_stream", "BIGINT"),
                                                  ("healthy", "BOOLEAN")],
                           [(0, 10, 0.0, 0, True), (1, 20, None, None, False)])
    golden_cli.write_table(d, "relayload_viewers", [("viewer", "BIGINT"), ("step", "BIGINT"), ("stream", "BIGINT"),
                                                    ("startup_ms", "BIGINT"), ("counted", "BOOLEAN"),
                                                    ("served_bytes", "BIGINT")],
                           [(0, 0, 0, 850, True, 1_000_000), (9, 0, 1, None, False, 0)])


def run_dir(d, k, cell="cx33", arm="6M:1,3M=2", seed=1, sim="relayload"):
    """A relayload run's dir as strims-relayload writes it: its tables and
    its job.json."""
    d.mkdir(parents=True)
    tables(d)
    job = {"k": k, "sim": sim, "test": "ramp", "cell": cell, "arm": arm, "seed": seed,
           "env": {"RELAYLOAD_PROFILE": arm}, "wall_s": 61.5, "at": "2026-12-15T12:00:00Z",
           "row": {"relay_cpus": 4, "loadgen_cpus": 8, "profile_streams": 2, "profile_bps": 1_125_000,
                   "knee_viewers": 10, "knee_relay_cpu": None, "bound": "cpu", "viewer_served_bytes": 1_000_000}}
    (d / "job.json").write_text(json.dumps(job))
    return job


class Ingest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-relayload-")
        self.addCleanup(tmp.cleanup)
        self.d = Path(tmp.name)
        p = mock.patch.dict(os.environ, {"SIM_DB_ROOT": str(self.d / "sim-db")})
        p.start()
        self.addCleanup(p.stop)
        self.out = self.d / "relayload" / "cx33-a"
        run_dir(self.out / "1", "rl-1", seed=1)
        run_dir(self.out / "2", "rl-2", seed=2)
        run_dir(self.out / "3", "rl-3", arm="6M:1", seed=1)

    def manifest(self, src):
        return json.loads((store_host.cache_root() / "cache" / src / "manifest.json").read_text())

    def test_runs_are_a_source_of_their_jobs(self):
        src, jobs = relayload.ingest([self.out])
        self.assertEqual(src, "relayload/cx33-a")
        self.assertEqual(sorted((j["k"], j["cell"], j["arm"], j["seed"]) for j in jobs),
                         [("rl-1", "cx33", "6M:1,3M=2", 1), ("rl-2", "cx33", "6M:1,3M=2", 2),
                          ("rl-3", "cx33", "6M:1", 1)])
        tables = self.manifest(src)["tables"]
        for t in ("runs", "scalars", "relayload_seconds", "relayload_stream_seconds", "relayload_steps",
                  "relayload_viewers"):
            self.assertIn(t, tables)
        self.assertEqual(tables["relayload_viewers"]["rows"], 6)
        self.assertEqual(tables["runs"]["rows"], 3)

    def test_a_run_another_source_holds_is_refused(self):
        relayload.ingest([self.out])
        with self.assertRaisesRegex(ValueError, "relayload/cx33-a's already"):
            relayload.ingest([self.out], name="again")
        self.assertFalse((store_host.cache_root() / "cache" / "relayload" / "again").exists())
        # Replacing a source counts its own runs as not held.
        src, jobs = relayload.ingest([self.out], replace=True)
        self.assertEqual(len(jobs), 3)

    def test_an_existing_source_is_refused(self):
        relayload.ingest([self.out])
        with self.assertRaises(FileExistsError):
            relayload.ingest([self.out])

    def test_another_sims_job_is_refused(self):
        run_dir(self.out / "4", "fl-1", sim="fleetsim")
        with self.assertRaises(ValueError):
            relayload.ingest([self.out])

    def test_several_dirs_need_a_name(self):
        with self.assertRaises(ValueError):
            relayload.ingest([self.out / "1", self.out / "3"])
        src, jobs = relayload.ingest([self.out / "1", self.out / "3"], name="both")
        self.assertEqual((src, len(jobs)), ("relayload/both", 2))


if __name__ == "__main__":
    unittest.main()
