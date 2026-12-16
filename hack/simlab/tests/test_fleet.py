# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""simlab.fleet: fleetsim's runs into the cache.

  Ingest   an invocation's runs folded as source fleet/<stamp>, each a job
           of its job.json's cell, arm and seed with its tables; runs the
           cache holds skipped, an existing source refused, another sim's
           job refused

  python3 hack/simlab/tests/test_fleet.py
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
from simlab import fleet, store_host  # noqa: E402


def tables(d):
    """A fleetsim run's tables, some of each one's columns, written in `d`
    as infra/pkg/fleet/worlds/sim writes them."""
    golden_cli.write_table(d, "fleet_ticks", [("tick", "BIGINT"), ("t_s", "DOUBLE"), ("relays_serving", "BIGINT"),
                                              ("charged", "DOUBLE")], [(0, 0.0, 2, 0.0), (1, 60.0, 3, 0.25)])
    golden_cli.write_table(d, "fleet_swarm_ticks", [("tick", "BIGINT"), ("swarm", "VARCHAR"), ("ingress", "VARCHAR"),
                                                    ("stall_minutes", "DOUBLE")],
                           [(0, "s0", None, 0.0), (1, "s0", "hetzner-1", 0.5)])
    golden_cli.write_table(d, "fleet_actions", [("seq", "BIGINT"), ("tick", "BIGINT"), ("kind", "VARCHAR"),
                                                ("account", "VARCHAR"), ("node", "VARCHAR"), ("error", "VARCHAR")],
                           [(0, 0, "create", "hetzner", "hetzner-1", None),
                            (1, 1, "create", "hetzner", None, "cloud: quota exceeded")])
    golden_cli.write_table(d, "fleet_relays", [("account", "VARCHAR"), ("node", "VARCHAR"), ("hub", "VARCHAR"),
                                               ("created_s", "DOUBLE"), ("deleted_s", "DOUBLE")],
                           [("hetzner", "hetzner-1", "new-york", 0.0, None)])
    golden_cli.write_table(d, "fleet_relay_hours", [("account", "VARCHAR"), ("node", "VARCHAR"), ("hour", "BIGINT"),
                                                    ("egress_bytes", "DOUBLE"), ("routed_s", "DOUBLE")],
                           [("hetzner", "hetzner-1", 0, 2.5e9, 3600.0)])
    golden_cli.write_table(d, "fleet_bills", [("account", "VARCHAR"), ("currency", "VARCHAR"), ("compute", "DOUBLE")],
                           [("hetzner", "EUR", 0.0105)])


def run_dir(d, k, cell="week", arm="milp", seed=1, sim="fleetsim"):
    """A fleetsim run's dir as infra/cmd/fleetsim writes it: its tables and
    its job.json."""
    d.mkdir(parents=True)
    tables(d)
    job = {"k": k, "sim": sim, "test": "week", "cell": cell, "arm": arm, "seed": seed,
           "env": {"FLEETSIM_SCENARIO": "week", "FLEETSIM_CONTROLLER": arm}, "wall_s": 1.5,
           "at": "2026-12-12T16:23:25Z", "row": {"score": 12.5, "creates": 1, "create_errors": 1}}
    (d / "job.json").write_text(json.dumps(job))
    return job


class Ingest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-fleet-")
        self.addCleanup(tmp.cleanup)
        self.d = Path(tmp.name)
        p = mock.patch.dict(os.environ, {"SIM_DB_ROOT": str(self.d / "sim-db")})
        p.start()
        self.addCleanup(p.stop)
        self.out = self.d / "fleet-sim" / "20261212T162325Z"
        run_dir(self.out / "week" / "milp" / "1", "fl-1", seed=1)
        run_dir(self.out / "week" / "milp" / "2", "fl-2", seed=2)
        run_dir(self.out / "week" / "reactive" / "1", "fl-3", arm="reactive", seed=1)

    def manifest(self, src):
        return json.loads((store_host.cache_root() / "cache" / src / "manifest.json").read_text())

    def test_an_invocations_runs_are_a_source_of_their_jobs(self):
        src, jobs, skipped = fleet.ingest([self.out])
        self.assertEqual(src, "fleet/20261212T162325Z")
        self.assertEqual(skipped, [])
        self.assertEqual(sorted((j["k"], j["cell"], j["arm"], j["seed"]) for j in jobs),
                         [("fl-1", "week", "milp", 1), ("fl-2", "week", "milp", 2), ("fl-3", "week", "reactive", 1)])
        tables = self.manifest(src)["tables"]
        for t in ("runs", "scalars", "fleet_ticks", "fleet_swarm_ticks", "fleet_actions", "fleet_relays",
                  "fleet_relay_hours", "fleet_bills"):
            self.assertIn(t, tables)
        self.assertEqual(tables["fleet_relays"]["rows"], 3)
        self.assertEqual(tables["runs"]["rows"], 3)

    def test_runs_the_cache_holds_are_skipped(self):
        fleet.ingest([self.out])
        src, jobs, skipped = fleet.ingest([self.out], name="again")
        self.assertEqual(jobs, [])
        self.assertEqual(sorted(j["k"] for j in skipped), ["fl-1", "fl-2", "fl-3"])
        self.assertFalse((store_host.cache_root() / "cache" / src).exists())
        # Replacing a source counts its own runs as not held.
        src, jobs, skipped = fleet.ingest([self.out], replace=True)
        self.assertEqual((len(jobs), skipped), (3, []))

    def test_an_existing_source_is_refused(self):
        fleet.ingest([self.out])
        with self.assertRaises(FileExistsError):
            fleet.ingest([self.out])

    def test_another_sims_job_is_refused(self):
        run_dir(self.out / "week" / "other" / "1", "x-1", sim="strims-sim")
        with self.assertRaises(ValueError):
            fleet.ingest([self.out])

    def test_several_dirs_need_a_name(self):
        with self.assertRaises(ValueError):
            fleet.ingest([self.out / "week" / "milp", self.out / "week" / "reactive"])
        src, jobs, _ = fleet.ingest([self.out / "week" / "milp", self.out / "week" / "reactive"], name="both")
        self.assertEqual((src, len(jobs)), ("fleet/both", 3))


if __name__ == "__main__":
    unittest.main()
