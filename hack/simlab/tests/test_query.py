#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""simlab.query over golden_cli's fixture cache and farm state (the text
simdb.py prints of it is golden_cli's):

  Views        a selection's views and their connection; a declared
               counter's -1 read NULL, as in the lake; a selection of
               nothing refused
  Sql          a script's Results, their text the CLI's, an error's LINE
               the CLI's
  Commands     the commands' Results, their columns, a refusal, the rows
               by key and the selection's rows, a pull's dry run
  Logs         a job of the HAVE removal's logs beside the fixture's: the
               forecast's predictions and HAVE samples apart, read by their
               columns, the decision logs (spec), their fields aligned on a
               sim's event about a node (--peer)
  Arrivals     arrivals is a sample table: a worker uploads it with the
               samples, a pull fetches it with them, and a pull's lines name
               the sample tables the run's flushes hold (simdb_test's
               SamplesPull's scratch S3, one flush with arrivals and no
               forecast)
  Asks         asks (the HAVE removal's decision log, every rival kept)
               is a sample table too: a pull fetches it with the reads,
               and the catalog says whose rows hold an outcome
  TestbedCells a testbed run's cell by its name alone: a glob of names
               matches where one tier holds each name it matches, and is
               refused naming those two tiers hold

  python3 hack/simlab/tests/test_query.py
"""

import argparse
import importlib.util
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
import simlab  # noqa: E402
from simlab import catalog, engine, query, sketch, store, store_host  # noqa: E402

SUITE = query.Selection(src=["suite/**"])


class Fixture(unittest.TestCase):
    """golden_cli's fixture under a scratch root: the cache, the farm's and
    the suite's state; the main checkout is the root."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory(prefix="simlab-query-")
        cls.root = Path(cls.tmp.name)
        saved = os.environ.get("SIM_DB_ROOT")
        try:
            golden_cli.build(cls.root)
        finally:
            os.environ.pop("SIM_DB_ROOT", None)
            if saved is not None:
                os.environ["SIM_DB_ROOT"] = saved

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def setUp(self):
        for p in (mock.patch.dict(os.environ, {"SIM_DB_ROOT": str(self.root / "target" / "sim-db"), "TZ": "UTC"}),
                  mock.patch.object(store_host, "main_checkout", lambda: self.root),
                  mock.patch.object(simlab.simdb(), "main_checkout", lambda: self.root),
                  mock.patch.object(query, "stderr", lambda m: None)):
            p.start()
            self.addCleanup(p.stop)

    def cli(self, sql, out):
        """`sql` over SUITE's views in the DuckDB CLI."""
        v = query.views(SUITE)
        with mock.patch.object(store_host, "EXECUTOR", None):
            return store_host.duck(v.sql + "\n" + sql, out=out)


class Views(Fixture):
    def test_a_selections_views_and_their_connection(self):
        v = query.views(SUITE)
        self.assertTrue({"runs", "reads", "viewers", "events", "verdicts", "derived_events"} <= v.have)
        self.assertEqual(v.records("SELECT count(DISTINCT k) AS n FROM runs;"), [{"n": 6}])
        self.assertIsNotNone(v.conn)
        v.close()
        self.assertIsNone(v.conn)
        with query.views(SUITE, derived=False) as v:
            self.assertNotIn("verdicts", v.have)
            self.assertEqual(v.run("SELECT 1 AS one;").names, ["one"])
        self.assertIsNone(v.conn)

    def test_a_column_need_of_a_derived_table_reads_its_derived_files(self):
        # scoring_statements asks the views' columns of a table it judges
        # a column need by: a derived table's are its view's, not its
        # name's raw files'.
        asked = {}
        real = query.scoring_macros

        def spy(have, cols=None):
            asked["cols"] = cols
            return real(have, cols)

        with mock.patch.object(query, "scoring_macros", spy), query.views(SUITE) as v:
            for t in ("verdicts", "derived_events"):
                want = {r["column_name"] for r in v.records(f"DESCRIBE {t};")}
                self.assertTrue(want)
                self.assertEqual(asked["cols"](t), want)

    def test_the_runs_leave_out_the_columns_older_stores_wrote(self):
        # A runs file an older store wrote, with frames and bytes, beside
        # one without them.
        d = Path(tempfile.mkdtemp(dir=self.tmp.name))
        old, new = d / "old.parquet", d / "new.parquet"
        with mock.patch.object(store_host, "EXECUTOR", None):
            store_host.duck(
                f"COPY (SELECT 'k1' AS k, 'a' AS src, 't1' AS trace, 7::BIGINT AS frames, 9::BIGINT AS bytes) "
                f"TO {store_host.q(str(old))};"
                f"COPY (SELECT 'k2' AS k, 'b' AS src, 't2' AS trace) TO {store_host.q(str(new))};", out=None)
            for paths in ([old, new], [new]):
                with mock.patch.object(query, "files", lambda srcs, table, ps=paths: [str(p) for p in ps]):
                    rel = query.runs_of(["a", "b"])
                got = store_host.duck(f"SELECT * FROM {rel} ORDER BY k;")
                self.assertEqual([r["k"] for r in got], ["k1", "k2"][-len(paths):])
                for r in got:
                    self.assertFalse(set(store_host.RETIRED_RUN_COLS) & set(r), r)

    def test_a_counters_none_reads_null_as_in_the_lake(self):
        # A bins file of declared counters at -1 (the legacy controller's
        # under another), a numeric column fields.toml doesn't declare and a
        # text one: the view reads every numeric column's -1 but the ids'
        # NULL, declared or not, and the ids and the text as written, as the
        # lake's view does (the same columns: catalog.none_all_read); a
        # table without a none of -1 as written.
        from simlab import catalog

        d = Path(tempfile.mkdtemp(dir=self.tmp.name))
        f = str(d / "bins.parquet")
        with mock.patch.object(store_host, "EXECUTOR", None):
            store_host.duck(f"COPY (SELECT 'k' AS k, 's' AS src, -1::BIGINT AS bin, -1::BIGINT AS t_ms, "
                            "-1::BIGINT AS hits, -1::BIGINT AS seed_up_queue_ms, 5::BIGINT AS pushed, "
                            "-1::BIGINT AS seed_meter, -1::DECIMAL(9, 3) AS share, '-1' AS note) "
                            f"TO {store_host.q(f)};", out=None)
        got = store.execute(f"SELECT {query.none_read('bins', [f])} FROM read_parquet({store_host.q(f)}) x;")
        self.assertEqual(got, [{"k": "k", "src": "s", "bin": -1, "t_ms": -1, "hits": None, "seed_up_queue_ms": None,
                                "pushed": 5, "seed_meter": None, "share": None, "note": "-1"}])
        self.assertEqual(query.none_read("viewers", [f]), "x.*")
        lake = catalog.view_sql("bins", query.column_types([f]), "bins", {})
        nulled = {c for c in query.column_types([f]) if f"nullif(x.{store_host.ident(c)}, -1)" in lake}
        self.assertEqual(nulled, {"hits", "seed_up_queue_ms", "pushed", "seed_meter", "share"})

    def test_a_selection_of_nothing_is_refused(self):
        with self.assertRaises(query.Refused) as cm:
            query.views(query.Selection(src=["nowhere/*"]))
        self.assertIsInstance(cm.exception, SystemExit)
        self.assertEqual(str(cm.exception), "no runs in the cache match --src")

    def test_a_selection_of_simdbs_options(self):
        a = argparse.Namespace(src=["x"], cell=None, arm=["a*"], seed=[1], bin=500, since=2.0, until=None,
                               json=True)
        self.assertEqual(query.Selection.of(a), query.Selection(src=["x"], arm=["a*"], seed=[1], bin=500, since=2.0))
        self.assertEqual(query.Selection.of(argparse.Namespace(src=None, cell=None, arm=None, seed=None)),
                         query.Selection())


class Sql(Fixture):
    QUERY = "SELECT k, seed FROM runs ORDER BY k; CREATE TEMP TABLE t AS SELECT 1 AS x; SELECT 1.5::DECIMAL(4,2) AS d"

    def test_a_scripts_results_are_the_clis(self):
        got = query.sql(SUITE, self.QUERY)
        self.assertEqual([r.names for r in got], [["k", "seed"], ["d"]])
        self.assertEqual(got[-1].records(), self.cli(self.QUERY + ";", "json"))
        self.assertEqual(query.sql_text(query.sql(SUITE, self.QUERY, text=True)), self.cli(self.QUERY + ";", "text"))

    def test_an_errors_line_is_the_clis(self):
        bad = "\n  -- a comment\n  SELECT nope FROM runs"
        with self.assertRaises(store_host.DuckError) as cm:
            query.sql(SUITE, bad)
        self.assertIn("LINE 1: SELECT nope FROM runs;", str(cm.exception))
        with self.assertRaises(store_host.DuckError) as cli:
            self.cli(bad + ";", "json")
        self.assertEqual(str(cm.exception), str(cli.exception))


class Commands(Fixture):
    def test_the_commands_results(self):
        got = query.pooled(SUITE, "phase")
        self.assertEqual(got.names, ["cell", "arm", "g", "runs", "reads", "lag_p50", "lag_p90", "lag_p99", "lag_max",
                                     "mean_run_p99"])
        self.assertTrue({"after_down", "after_up"} <= {r["g"] for r in got.records()})
        band = query.aligned(SUITE, "onset", "lag_q", after=20)
        self.assertEqual(band.names, ["cell", "arm", "rel_ms", "n", "p10", "p50", "p90"])
        self.assertTrue(band.rows)
        pooled = query.aligned(SUITE, "first_read", "lag_ms", per="node", nth=0, pool=True, after=5)
        self.assertTrue(all(r["p10"] == r["p50"] == r["p90"] for r in pooled.records()))
        self.assertIn("runs", query.events(SUITE).names)
        self.assertIn("unhealthy_spells", query.osc(SUITE).names)
        self.assertEqual({r["pace"] for r in query.forecast(query.Selection()).records()}, {"lazy", "prompt"})

    def test_a_refusal_says_why(self):
        with self.assertRaises(query.Refused) as cm:
            query.aligned(SUITE, "onset", per="node")
        self.assertIn("onset is run-wide", str(cm.exception))
        with self.assertRaises(query.Refused) as cm:
            query.aligned(SUITE, "nothing")
        self.assertIn("the selection has no nothing event; its kinds: ", str(cm.exception))

    def test_the_rows_by_key_and_the_selections(self):
        lines = query.selected_rows(SUITE, ["trace"])
        self.assertEqual([list(r) for r in lines[:1]],
                         [["cell", "arm", "seed", "k", "src", "trace", "_verdict", "_collapsed"]])
        self.assertEqual(len(lines), 6)
        got = query.rows([(r["src"], r["k"]) for r in lines])
        self.assertEqual({(r["src"], r["k"]) for r in lines}, set(got))
        for line in lines:
            row = got[(line["src"], line["k"])]
            self.assertEqual(row["trace"], line["trace"])
            self.assertIn("onset", row["_verdict"])
            self.assertNotIn("_series", row)

    def test_a_pulls_dry_run(self):
        run = golden_cli.FARM.split("/")[1]
        p = query.pull_run(run, reads=True, dry_run=True)
        self.assertEqual((p.jobs, p.lost, [n for *_, n in p.files]), (2, 0, [2]))
        self.assertTrue(p.files[0][0].endswith("/i-2/3/reads.parquet"))
        self.assertTrue(query.pull_text(p).startswith(f"{run}: would GET 1 files, 0.0 MB, for 2 jobs' "))
        # Without the reads, the tables' pull previewed; a cell is a reads
        # pull's.
        self.assertTrue(query.pull_text(query.pull_run(run, dry_run=True)).startswith(
            f"{run}: a pull would sync sim-data/{run}/, every flush S3 holds under its name; the cache holds "))
        with self.assertRaises(query.Refused):
            query.pull_run(run, cell=["star-5*"])
        # The suite farm run's id, the run including its matrices.
        p = query.pull_run("sf0001", reads=True, dry_run=True)
        self.assertEqual((p.run, p.jobs), (run, 2))
        self.assertTrue(query.pull_text(p).startswith(
            f"sf0001: matrices sf0001-00 to sf0001-01 (2) of farm run {run}\n{run}: would GET 1 files, "))
        with self.assertRaises(query.Refused) as cm:
            query.pull_run("sf0002", reads=True, dry_run=True)
        self.assertTrue(str(cm.exception).startswith("sf0002: no farm run is or includes it: neither "))
        self.assertIn(f"; the nearest: sf0001 (in {run}), ", str(cm.exception))


def quantiles(xs, ps):
    """sketch_quantiles' (simlab.sketch's)."""
    return [sketch.quantile(xs, p) for p in ps]


class Logs(Fixture):
    """A job whose sim wrote the HAVE removal's logs: the forecast's
    predictions (extrapolated, tail_ms), speculative requests (without the
    predicted p90 and p99) and parks, and scheduler events about other
    nodes; and the fixture's HAVE-sample forecast (suite/wt/inv1)."""

    SRC = "suite/wt/logs"
    BOTH = query.Selection(src=[SRC, "suite/wt/inv1"])
    LOGS = query.Selection(src=[SRC])
    # t_ms, node, viewer, peer, peer_honest, live, run, stream, seq, sample_ms, mean_ms, horizon_ms, tail_ms,
    # samples, fresh, extrapolated, seen_ms, held_ms, channel_open_ms
    PREDICTIONS = [(1000, 1, 0, 2, True, True, 0, 0, 5, 30, 50, 80, 150, 4, True, False, 1000, 1100, 0),
                   (1010, 1, 0, 2, True, True, 0, 0, 6, 30, 50, 80, 150, 4, True, False, 1000, 1060, 0),
                   (1020, 1, 0, 2, True, True, 0, 0, 7, 30, 50, 80, 150, 4, True, False, 1000, None, 0),
                   (1030, 1, 0, 3, False, True, 0, 0, 8, 30, 50, 80, 150, 4, True, False, 1000, 1000, 0)]

    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        with mock.patch.dict(os.environ, {"SIM_DB_ROOT": str(cls.root / "target" / "sim-db")}):
            job = (cls.SRC, "k-logs", *golden_cli.JOBS[0][2:4], "logs-5", "strims-sim-logs", *golden_cli.JOBS[0][6:])
            d = cls.root / "jobs-logs" / "0"
            meta = golden_cli.job_dir(d, job)
            b = "BIGINT"
            golden_cli.write_table(d, "forecast", [
                ("t_ms", b), ("node", b), ("viewer", b), ("peer", b), ("peer_honest", "BOOLEAN"), ("live", "BOOLEAN"),
                ("run", b), ("stream", b), ("seq", b), ("sample_ms", b), ("mean_ms", b), ("horizon_ms", b),
                ("tail_ms", b), ("samples", b), ("fresh", "BOOLEAN"), ("extrapolated", "BOOLEAN"), ("seen_ms", b),
                ("held_ms", b), ("channel_open_ms", b)], cls.PREDICTIONS)
            golden_cli.write_table(d, "spec_requests", [
                ("t_ms", b), ("node", b), ("viewer", b), ("honest", "BOOLEAN"), ("peer", b),
                ("peer_honest", "BOOLEAN"), ("stream", b), ("seq", b), ("grace_ms", b), ("rtt_ms", b),
                ("predictor", "VARCHAR"), ("predicted_ms", b), ("outcome", "VARCHAR"), ("reason", "VARCHAR"),
                ("t_outcome_ms", b), ("held_ms", b), ("live", "BOOLEAN"), ("err_ms", b)],
                [(1000, 1, 0, True, 2, True, 0, 5, 100, 20, "model", 1050, "answered", None, 1040, 1060, True, 20),
                 (2000, 1, 0, True, 2, True, 0, 6, 100, 20, "model", 2050, "not_yet", None, 2010, 2030, True, 5),
                 (2500, 4, 3, False, 2, True, 0, 7, 100, 20, "model", 2550, "expired", "grace", 2600, None, True,
                  None)])
            golden_cli.write_table(d, "parks", [
                ("t_ms", b), ("node", b), ("viewer", b), ("honest", "BOOLEAN"), ("peer", b),
                ("peer_honest", "BOOLEAN"), ("stream", b), ("seq", b), ("grace_ms", b), ("had", "BOOLEAN"),
                ("outcome", "VARCHAR"), ("reason", "VARCHAR"), ("t_outcome_ms", b), ("held_ms", b)],
                [(1000, 2, 1, True, 1, True, 0, 5, 100, False, "released", None, 1050, 1040),
                 (1500, 2, 1, True, 1, True, 0, 6, 100, True, "refused", "full", 1500, 1400),
                 (2000, 2, 1, True, 1, True, 0, 7, 100, False, "expired", "dataless", 2100, None)])
            golden_cli.write_table(d, "events", [
                ("t_us", b), ("kind", "VARCHAR"), ("node", b), ("peer", b), ("value", b), ("detail", "VARCHAR")],
                [(0, "join", 1, 0, 0, ""), (5_000_000, "prune", 2, 1, 0, ""), (6_000_000, "prune", 3, 4, 0, "")])
            db = cls.root / "jobs-logs" / "logs.duckdb"
            store_host.fold(db, [meta], cls.SRC)
            store_host.export(db, store_host.cache_root() / "cache" / cls.SRC)

    def test_the_forecasts_two_schemas_apart(self):
        got = query.forecast(self.LOGS)
        self.assertIsNone(got.have)
        (r,) = got.prediction.records()
        self.assertEqual((r["kind"], r["n"], r["held"]), ("prediction", 4, 2))
        ps = [10, 50, 90, 99]
        for k, want in (("truth_q", quantiles([50, 10], ps)), ("truth90_q", quantiles([20, -20], ps))):
            self.assertEqual(len(r[k]), 4)
            for a, b in zip(r[k], want):
                self.assertAlmostEqual(a, b, places=9)
        self.assertEqual((r["under_p50"], r["under_p90"], r["under_p99"]), (0.0, 0.5, 1.0))
        self.assertAlmostEqual(r["censored"], 1 / 3)
        self.assertEqual(r["backlog"], 0.0)
        # Beside the HAVE samples, theirs are as they are alone.
        both = query.forecast(self.BOTH)
        alone = query.forecast(query.Selection(src=["suite/wt/inv1"]))
        self.assertIsNone(alone.prediction)
        self.assertEqual(both.have.records(), alone.have.records())
        self.assertEqual(both.records(), [*alone.have.records(), r])
        text = query.forecast_text(both.records()).splitlines()
        self.assertTrue(text[0].startswith("predictions (arrival models)"))
        self.assertIn("HAVE samples (announcement-lag estimates)", text)
        self.assertEqual(text[text.index("HAVE samples (announcement-lag estimates)") + 1:],
                         query.forecast_text(alone.records()).splitlines())

    def test_the_decision_logs(self):
        got = query.spec(self.LOGS, "none")
        (r,) = got.requests.records()
        self.assertEqual((r["predictor"], r["phase"], r["n"], r["runs"], r["answered"], r["not_yet"], r["expired"]),
                         ("model", "all", 2, 1, 0.5, 0.5, 0.0))
        self.assertEqual((r["answer_q"], r["held"], r["early"], r["under_p50"], r["under_p90"], r["never_held"]),
                         ([40.0, 40.0, 40.0], 2, 1.0, 0.5, None, 0.0))
        self.assertEqual(r["pred_err_q"], quantiles([10, -20], [10, 50, 90, 99]))
        (p,) = got.parks.records()
        self.assertEqual((p["n"], p["parked"], p["refused_full"], p["refused_had"], p["parked_released"],
                          p["released_frac_q"], p["released_wait_q"]),
                         (3, 2, 1 / 3, 1 / 3, 0.5, [0.5, 0.5, 0.5], [50.0, 50.0, 50.0]))
        text = query.spec_text(got.records()["spec"], got.records()["parks"])
        self.assertIn("parked and refused requests (honest holders), shares %", text)
        phases = {r["phase"] for r in query.spec(self.LOGS).requests.records()}
        self.assertTrue(phases)
        self.assertNotIn("all", phases)
        with self.assertRaisesRegex(query.Refused, r"the selection has no spec_requests, parks .*STRIMS_SIM_SPEC=1"):
            query.spec(query.Selection(src=["suite/wt/inv1"]))

    def test_the_logs_fields_around_an_event_about_a_node(self):
        got = {r["rel_ms"]: r["p50"] for r in query.aligned(self.LOGS, "prune", "spec_n", peer=1).records()}
        self.assertEqual(got, {-4000: 1.0, -3000: 1.0})
        got = {r["rel_ms"]: r["p50"] for r in query.aligned(self.LOGS, "prune", "park_n", peer=4).records()}
        self.assertEqual(got, {-5000: 2.0, -4000: 1.0})
        n = {r["rel_ms"]: r["p50"] for r in query.aligned(self.LOGS, "prune", "forecast_n", peer=1).records()}
        self.assertEqual(n, {-4000: 2.0})
        with self.assertRaisesRegex(query.Refused, "the selection has no prune event about node 9; its kinds: "):
            query.aligned(self.LOGS, "prune", "spec_n", peer=9)


PULL = golden_cli.simdb_test().SamplesPull


class Arrivals(unittest.TestCase):
    """SamplesPull's run (its scratch S3, the aws CLI stood in), with i-2's
    flush holding arrivals in its samples and no forecast."""

    setUp_pull, aws, gets, cli = PULL.setUp, PULL.aws, PULL.gets, PULL.cli
    RUN, C0 = golden_cli.simdb_test().RUN, golden_cli.simdb_test().C0

    def setUp(self):
        self.setUp_pull()
        st = golden_cli.simdb_test()
        data = self.s3 / "sim-data" / self.RUN / "i-2" / "0"
        samples = self.s3 / "sim-samples" / self.RUN / "i-2" / "0"
        (samples / "forecast.parquet").unlink()
        arrivals = samples / "arrivals.parquet"
        st.simdb.duck(f"COPY (SELECT 'k3' AS k, {st.simdb.q(st.src_of('i-2'))} AS src, 1 AS node, 5 AS seq) "
                      f"TO {st.simdb.q(arrivals)} (FORMAT parquet);", out=None)
        m = json.loads((data / "manifest.json").read_text())
        del m["tables"]["forecast"]
        m["tables"]["arrivals"] = {"rows": 1, "bytes": arrivals.stat().st_size, "sha256": st.simdb.sha256(arrivals)}
        (data / "manifest.json").write_text(json.dumps(m))

    def test_a_worker_uploads_it_with_the_samples(self):
        spec = importlib.util.spec_from_file_location("worker_for_arrivals", HACK / "sim-farm" / "worker.py")
        worker = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(worker)
        self.assertIn("arrivals", worker.store().SAMPLE_TABLES)
        sink = worker.Sink({"data": {"prefix": "sim-data/r/i/"}, "samples": {"prefix": "sim-samples/r/i/"}}, "r", "i")
        posted = []
        sink.post = lambda seq, pol, key, path, abort_at: posted.append(key)
        names = ["runs.parquet", "manifest.json", "reads.parquet", "arrivals.parquet"]
        self.assertTrue(sink.put(0, [(n, Path(n)) for n in names], None))
        self.assertEqual(posted, ["sim-data/r/i/0/runs.parquet", "sim-data/r/i/0/manifest.json",
                                  "sim-samples/r/i/0/reads.parquet", "sim-samples/r/i/0/arrivals.parquet"])

    def test_a_pull_fetches_it_with_the_samples_and_names_what_the_flushes_hold(self):
        self.cli("pull", "--run", self.RUN)
        cache = store_host.cache_root() / "cache" / "farm" / self.RUN
        self.assertEqual(list(cache.glob("**/arrivals.parquet")), [])
        out, _ = self.cli("pull", "--run", self.RUN, "--reads", "--dry-run")
        self.assertIn("would GET 4 files", out)
        self.assertIn("jobs' reads and arrivals; S3 holds none for 1 jobs", out)
        self.assertIn(f"s3://bkt/sim-samples/{self.RUN}/i-2/0/arrivals.parquet", out)
        self.calls.clear()
        _, err = self.cli("pull", "--run", self.RUN, "--reads", "--cell", self.C0)
        self.assertIn("pulling the reads and arrivals of 4 jobs the selection lacks: 2 flushes", err)
        self.assertIn(f"sim-samples/{self.RUN}/i-2/0/arrivals.parquet", self.gets())
        self.assertEqual([p.relative_to(cache).as_posix() for p in cache.glob("**/arrivals.parquet")],
                         ["i-2/0/arrivals.parquet"])
        with query.views(query.Selection(src=[f"farm/{self.RUN}/*/*"], cell=[self.C0]), derived=False) as v:
            self.assertEqual(v.records("SELECT k, seq FROM arrivals;"), [{"k": "k3", "seq": 5}])


class Asks(unittest.TestCase):
    """SamplesPull's run, with i-2's flush holding asks and arrivals in its
    samples: node 1's two requests of chunk 6, the first weighing peers 2
    (in its second incarnation, whose first hold of the chunk came at 150
    after its first's at 50), 3 (that never held it) and 4 (that held it
    before the channel opened), the second asking 2 again in the ms its
    hold, the requester's incarnation and the channel all began."""

    setUp_pull, aws, gets, cli = PULL.setUp, PULL.aws, PULL.gets, PULL.cli
    RUN, C0 = golden_cli.simdb_test().RUN, golden_cli.simdb_test().C0
    ASKS = ("t_ms, node, ask, round, picked, peer, seq, rtt_ms, predicted_ms, predicted_p90_ms, predicted_p99_ms, "
            "channel_open_ms, since_ms, peer_incarnation",
            [(100, 1, 0, "'spec'", "true", 2, 6, 20, 120, 160, 200, 10, 0, 1),
             (100, 1, 0, "'spec'", "false", 3, 6, 30, 90, 90, 90, 10, 0, 0),
             (100, 1, 0, "'spec'", "false", 4, 6, 40, "NULL", "NULL", "NULL", 95, 0, 0),
             (200, 1, 1, "'flight'", "true", 2, 6, 20, 150, 150, 150, 150, 150, 1)])
    ARRIVALS = ("t_ms, node, seq, incarnation", [(50, 2, 6, 0), (150, 2, 6, 1), (170, 2, 6, 1), (90, 4, 6, 0)])

    def setUp(self):
        self.setUp_pull()
        st = golden_cli.simdb_test()
        data = self.s3 / "sim-data" / self.RUN / "i-2" / "0"
        samples = self.s3 / "sim-samples" / self.RUN / "i-2" / "0"
        m = json.loads((data / "manifest.json").read_text())
        for t, (cols, rows) in {"asks": self.ASKS, "arrivals": self.ARRIVALS}.items():
            f = samples / f"{t}.parquet"
            values = ", ".join("(" + ", ".join(map(str, r)) + ")" for r in rows)
            st.simdb.duck(f"COPY (SELECT 'k3' AS k, {st.simdb.q(st.src_of('i-2'))} AS src, * FROM (VALUES {values}) "
                          f"v({cols})) TO {st.simdb.q(f)} (FORMAT parquet);", out=None)
            m["tables"][t] = {"rows": len(rows), "bytes": f.stat().st_size, "sha256": st.simdb.sha256(f)}
        (data / "manifest.json").write_text(json.dumps(m))

    def test_a_pull_fetches_it_with_the_samples(self):
        self.assertIn("asks", store_host.SAMPLE_TABLES)
        self.assertIn("Every rival kept", catalog.NORMALIZED["asks"])
        self.cli("pull", "--run", self.RUN)
        cache = store_host.cache_root() / "cache" / "farm" / self.RUN
        self.assertEqual(list(cache.glob("**/asks.parquet")), [])
        _, err = self.cli("pull", "--run", self.RUN, "--reads", "--cell", self.C0)
        self.assertIn("asks", err)
        self.assertIn(f"sim-samples/{self.RUN}/i-2/0/asks.parquet", self.gets())
        with query.views(query.Selection(src=[f"farm/{self.RUN}/*/*"], cell=[self.C0]), derived=False) as v:
            self.assertEqual(v.records("SELECT k, ask, round, picked, peer, seq FROM asks ORDER BY ask, peer;")[0],
                             {"k": "k3", "ask": 0, "round": "spec", "picked": True, "peer": 2, "seq": 6})

    def test_its_view_has_the_truth_of_the_peers_holds_in_their_incarnations(self):
        self.cli("pull", "--run", self.RUN, "--reads", "--cell", self.C0)
        truth = list(query.ASK_TRUTH)
        with query.views(query.Selection(src=[f"farm/{self.RUN}/*/*"], cell=[self.C0]), derived=False) as v:
            got = v.records(f"SELECT ask, peer, {', '.join(truth)} FROM asks ORDER BY ask, peer;")
            log = {r["column_name"] for r in v.records("DESCRIBE asks_log;")}
            cols = [r["column_name"] for r in v.records("DESCRIBE asks;")]
        self.assertFalse(log & set(truth))
        self.assertEqual(cols, [c for c in cols if c in log] + truth)
        # The line's asks predict quantiles, no horizon: held_by_horizon
        # NULL.
        want = [(0, 2, 150, True, 40, 30, False, True, True, None),
                (0, 3, None, False, None, None, None, None, None, None),
                (0, 4, 90, False, -30, None, None, None, None, None),
                (1, 2, 150, True, -60, 0, True, True, True, None)]
        self.assertEqual(got, [dict(zip(["ask", "peer", *truth], w)) for w in want])

    def test_a_pull_of_the_asks_brings_their_truth(self):
        self.cli("pull", "--run", self.RUN)
        self.gets()
        self.assertEqual(store.with_truth(("asks", "reads")), ("asks", "reads", "arrivals"))
        sel = query.Selection(src=[f"farm/{self.RUN}/*/*"], cell=[self.C0])
        with query.views(sel, derived=False) as v:
            self.assertTrue(store.pull_samples(v.sql, ("asks",), say=lambda m: None))
        self.assertEqual(self.gets(), {f"sim-samples/{self.RUN}/i-2/0/asks.parquet",
                                       f"sim-samples/{self.RUN}/i-2/0/arrivals.parquet"})
        with query.views(sel, derived=False) as v:
            self.assertEqual(v.records("SELECT peer, held_ms, live FROM asks WHERE ask = 0 ORDER BY peer;"),
                             [{"peer": 2, "held_ms": 150, "live": True}, {"peer": 3, "held_ms": None, "live": False},
                              {"peer": 4, "held_ms": 90, "live": False}])
            query.need(v.have, "asks")

    def test_a_log_that_carries_its_truth_keeps_it(self):
        new = "(SELECT 'k' AS k, 's' AS src, 2 AS peer, 6 AS seq, 1 AS peer_incarnation, 100 AS t_ms, 20 AS rtt_ms, " \
              "120 AS predicted_ms, 160 AS predicted_p90_ms, 200 AS predicted_p99_ms, 0 AS since_ms, " \
              "10 AS channel_open_ms, NULL::BIGINT AS held_ms, NULL::BOOLEAN AS live)"
        old = "(SELECT 'k' AS k, 's' AS src, 3 AS peer, 6 AS seq, NULL::BIGINT AS peer_incarnation, 100 AS t_ms, " \
              "20 AS rtt_ms, 120 AS predicted_ms, 160 AS predicted_p90_ms, 200 AS predicted_p99_ms, " \
              "NULL::BIGINT AS since_ms, 10 AS channel_open_ms, 90 AS held_ms, true AS live)"
        arrivals = "(SELECT 'k' AS k, 's' AS src, 150 AS t_ms, 2 AS node, 6 AS seq, 1 AS incarnation)"
        both = {"k", "src", "peer", "seq", "peer_incarnation", "t_ms", "rtt_ms", "predicted_ms", "predicted_p90_ms",
                "predicted_p99_ms", "since_ms", "channel_open_ms", "held_ms", "live"}
        view = query.asks_view("v", f"({new} UNION ALL {old})", arrivals, both, {"incarnation"})
        got = query.records(f"{view} SELECT peer, held_ms, live, err_ms FROM v ORDER BY peer;")
        self.assertEqual(got, [{"peer": 2, "held_ms": 150, "live": True, "err_ms": 40},
                               {"peer": 3, "held_ms": 90, "live": True, "err_ms": None}])
        self.assertEqual(query.asks_view("v", "x", "y", {"held_ms"}, set()), "CREATE OR REPLACE VIEW v AS SELECT * FROM x;")



class Haves(unittest.TestCase):
    """Main's HAVE log and request log: node 1 hears of chunk 6 from peer 2
    (its second incarnation held it at 150, its first at 50), from peer 3,
    which never held it, and from peer 4, which held it before the channel
    opened; it asks 2 for it, weighing 3 by its route."""

    ARRIVALS = ("(SELECT * FROM (VALUES ('k', 's', 50, 2, 6, 0), ('k', 's', 150, 2, 6, 1), "
                "('k', 's', 170, 2, 6, 1), ('k', 's', 90, 4, 6, 0)) v(k, src, t_ms, node, seq, incarnation))")
    HAVES = ("(SELECT * FROM (VALUES ('k', 's', 160, 1, 2, 6, 10, 1), ('k', 's', 180, 1, 3, 6, 10, 0), "
             "('k', 's', 100, 1, 4, 6, 95, 0)) v(k, src, t_ms, node, peer, seq, channel_open_ms, peer_incarnation))")

    def test_the_tables_are_kept_with_the_samples(self):
        self.assertIn("haves", store_host.TABLES)
        self.assertIn("haves", store_host.SAMPLE_TABLES)
        self.assertIn("knowledge delay", catalog.NORMALIZED["haves"])
        self.assertIn("'flight'", catalog.NORMALIZED["asks"])
        self.assertEqual(query.LOGGED["haves"], "haves_log")

    def test_its_view_has_the_announcing_peers_hold_and_the_knowledge_delay(self):
        cols = {"k", "src", "t_ms", "node", "peer", "seq", "channel_open_ms", "peer_incarnation"}
        view = query.haves_view("v", self.HAVES, self.ARRIVALS, cols, {"incarnation"})
        got = query.records(f"{view} SELECT peer, held_ms, delay_ms, live FROM v ORDER BY peer;")
        self.assertEqual(got, [{"peer": 2, "held_ms": 150, "delay_ms": 10, "live": True},
                               {"peer": 3, "held_ms": None, "delay_ms": None, "live": False},
                               {"peer": 4, "held_ms": 90, "delay_ms": 10, "live": False}])
        none = query.haves_view("v", self.HAVES, self.ARRIVALS, cols, set())
        self.assertEqual(query.records(f"{none} SELECT count(held_ms) AS n, count(live) AS live FROM v;"),
                         [{"n": 0, "live": 0}])

    def test_a_job_whose_holds_the_views_lack_has_no_truth(self):
        # Job k2's HAVE and ask, of a source the arrivals relation holds
        # nothing of: their truth unknown, not never held.
        haves = self.HAVES.replace("('k', 's', 100, 1, 4, 6, 95, 0)",
                                   "('k', 's', 100, 1, 4, 6, 95, 0), ('k2', 's2', 100, 1, 2, 6, 10, 0)")
        cols = {"k", "src", "t_ms", "node", "peer", "seq", "channel_open_ms", "peer_incarnation"}
        view = query.haves_view("v", haves, self.ARRIVALS, cols, {"incarnation"})
        got = query.records(f"{view} SELECT k, peer, held_ms, delay_ms, live FROM v ORDER BY k, peer;")
        self.assertEqual(got[-1], {"k": "k2", "peer": 2, "held_ms": None, "delay_ms": None, "live": None})
        self.assertEqual(got[1], {"k": "k", "peer": 3, "held_ms": None, "delay_ms": None, "live": False})
        asks = ("(SELECT * FROM (VALUES ('k', 's', 100, 1, 2, 6, 20, 120, 160, 200, 10, 0, 1), "
                "('k2', 's2', 100, 1, 2, 6, 20, 120, 160, 200, 10, 0, 1)) v(k, src, t_ms, node, peer, seq, rtt_ms, "
                "predicted_ms, predicted_p90_ms, predicted_p99_ms, channel_open_ms, since_ms, peer_incarnation))")
        cols = {"k", "src", "t_ms", "node", "peer", "seq", "rtt_ms", "predicted_ms", "predicted_p90_ms",
                "predicted_p99_ms", "channel_open_ms", "since_ms", "peer_incarnation"}
        view = query.asks_view("v", asks, self.ARRIVALS, cols, {"incarnation"})
        got = query.records(f"{view} SELECT k, held_ms, live, err_ms FROM v ORDER BY k;")
        self.assertEqual(got, [{"k": "k", "held_ms": 150, "live": True, "err_ms": 40},
                               {"k": "k2", "held_ms": None, "live": None, "err_ms": None}])

    def test_need_refuses_the_logs_without_their_truth(self):
        query.need({"asks", "haves", "arrivals"}, "asks", "haves")
        with self.assertRaisesRegex(store.Refused, r"^the selection has no arrivals \(nor does S3: run with "
                                                   r"STRIMS_SIM_FORECAST=1 or STRIMS_SIM_SPEC=1"):
            query.need({"asks", "reads"}, "asks", "reads")

    def test_mains_asks_take_the_view_of_the_lines(self):
        # A rival's route expectation is a mean and a horizon, no
        # quantiles: held_by_horizon is its truth, held_by_p90 NULL.
        asks = ("(SELECT * FROM (VALUES ('k', 's', 100, 1, 0, 'flight', true, 2, 6, 20, 500, NULL, NULL, NULL, NULL, "
                "95, 10, 0, 1), ('k', 's', 100, 1, 0, 'flight', false, 3, 6, 30, NULL, 130, NULL, NULL, 170, NULL, "
                "10, 0, 0), ('k', 's', 100, 1, 0, 'flight', false, 4, 6, 40, NULL, 80, NULL, NULL, 100, NULL, 10, 0, "
                "0)) v(k, src, t_ms, node, ask, round, picked, peer, seq, rtt_ms, timeout_ms, predicted_ms, "
                "predicted_p90_ms, predicted_p99_ms, predicted_horizon_ms, have_ms, channel_open_ms, since_ms, "
                "peer_incarnation))")
        cols = {"k", "src", "t_ms", "node", "ask", "round", "picked", "peer", "seq", "rtt_ms", "timeout_ms",
                "predicted_ms", "predicted_p90_ms", "predicted_p99_ms", "predicted_horizon_ms", "have_ms",
                "channel_open_ms", "since_ms", "peer_incarnation"}
        view = query.asks_view("v", asks, self.ARRIVALS, cols, {"incarnation"})
        got = query.records(f"{view} SELECT peer, held_ms, live, err_ms, pred_err_ms, held_by_p50, held_by_p90, "
                            "held_by_horizon FROM v ORDER BY peer;")
        none = {"pred_err_ms": None, "held_by_p50": None, "held_by_p90": None, "held_by_horizon": None}
        self.assertEqual(got, [{"peer": 2, "held_ms": 150, "live": True, "err_ms": 40, **none},
                               {"peer": 3, "held_ms": None, "live": False, "err_ms": None, **none},
                               {"peer": 4, "held_ms": 90, "live": True, "err_ms": -30, "pred_err_ms": 10,
                                "held_by_p50": False, "held_by_p90": None, "held_by_horizon": True}])

    def test_the_catalogs_view_is_the_same(self):
        sql = catalog.view_sql("haves", {"t_ms": "BIGINT"}, "haves", {}, {"incarnation": "BIGINT"})
        self.assertIn("delay_ms", sql)
        self.assertIn("h.incarnation = a.peer_incarnation", sql)


class MeterSamples(unittest.TestCase):
    """The meter samples: kept as a table, not a sample (a row per host per
    stats tick), written with every run's tables (no knob to name), with
    its keys and joins; its view reads no -1, the sim writing none empty."""

    def test_the_table_is_kept_with_its_keys(self):
        t = "meter_samples"
        self.assertIn(t, store_host.TABLES)
        self.assertNotIn(t, store_host.SAMPLE_TABLES)
        self.assertNotIn(t, query.TABLE_KNOBS)
        self.assertEqual(catalog.STANDARD_KEYS[t], "k, node, t_ms")
        self.assertEqual(catalog.STANDARD_JOINS[t], "viewers USING (k, src, node)")
        cols = {"k": "VARCHAR", "src": "VARCHAR", "t_ms": "BIGINT", "capacity_bps": "BIGINT", "role": "VARCHAR"}
        self.assertNotIn("nullif", catalog.view_sql(t, cols, t, {}))


class ParentChecks(unittest.TestCase):
    """The parent checks: kept as a table, not a sample (a few thousand
    rows a run), written under its knob, with its keys and joins; its view
    reads none as NULL, the sims writing none empty, so it nullifies
    nothing."""

    def test_the_table_is_kept_with_its_keys_and_knob(self):
        t = "parent_checks"
        self.assertIn(t, store_host.TABLES)
        self.assertNotIn(t, store_host.SAMPLE_TABLES)
        self.assertIn(t, catalog.NORMALIZED)
        self.assertEqual(query.TABLE_KNOBS[t], ("PARENT_CHECKS",))
        self.assertEqual(catalog.STANDARD_KEYS[t], "k, node, t_us, stream")
        self.assertEqual(catalog.STANDARD_JOINS[t], "viewers USING (k, src, node)")
        cols = {"k": "VARCHAR", "src": "VARCHAR", "t_us": "BIGINT", "chosen": "BIGINT", "action": "VARCHAR"}
        self.assertNotIn("nullif", catalog.view_sql(t, cols, t, {}))
        with self.assertRaisesRegex(query.Refused, r"parent_checks \(run with STRIMS_SIM_PARENT_CHECKS=1"):
            query.need(set(), "parent_checks")


class Decisions(unittest.TestCase):
    """The decisions: sampled (a row a decision, push hits the most, more
    bytes a run than the other tables), written under its knob, keyed by
    each node's decisions in order, joined to the viewers by node and to
    what the node had then by node and time; its view reads none as NULL,
    the sim writing none empty, so it nullifies nothing."""

    def test_the_table_is_sampled_with_its_keys_and_knob(self):
        t = "decisions"
        self.assertIn(t, store_host.TABLES)
        self.assertIn(t, store_host.SAMPLE_TABLES)
        self.assertIn(t, catalog.NORMALIZED)
        self.assertEqual(query.TABLE_KNOBS[t], ("DECISIONS",))
        self.assertEqual(catalog.STANDARD_KEYS[t], "k, node, n")
        joins = catalog.STANDARD_JOINS[t]
        self.assertTrue(joins.startswith("viewers USING (k, src, node); "), joins)
        for other in ("meter_samples", "peer_samples", "node_bins", "parents"):
            self.assertIn(other, joins)
        # The truth tables but meter_samples hold the first swarm's alone.
        self.assertIn("only where decisions.swarm = 0: peer_samples", joins)
        cols = {"k": "VARCHAR", "src": "VARCHAR", "t_ms": "BIGINT", "peer": "BIGINT", "kind": "VARCHAR",
                "counted": "BOOLEAN"}
        self.assertNotIn("nullif", catalog.view_sql(t, cols, t, {}))
        with self.assertRaisesRegex(query.Refused, r"^the selection has no decisions \(nor does S3: run with "
                                                   r"STRIMS_SIM_DECISIONS=1\)"):
            query.need({"reads"}, "decisions")
        query.need({"decisions"}, "decisions")


class SeedLog(unittest.TestCase):
    """The seed log's tables: kept as tables, not samples (a few thousand
    rows a run), with their notes, keys, joins and knob; both views read an
    older run's peer -1 (none) as NULL, as the sims now write it; the sends'
    view takes each chunk's hold by the peer from arrivals, its truth, which
    a job whose holds the views lack doesn't have, and which need and a
    pull bring along."""

    def test_the_tables_are_kept_with_their_notes(self):
        for t in ("seed_decisions", "seed_sends"):
            self.assertIn(t, store_host.TABLES)
            self.assertNotIn(t, store_host.SAMPLE_TABLES)
            self.assertIn(t, catalog.NORMALIZED)
            self.assertIn(t, catalog.STANDARD_KEYS)
            self.assertIn(t, catalog.STANDARD_JOINS)
            self.assertEqual(query.TABLE_KNOBS[t], ("SPEC",))
        self.assertIn("arrivals.incarnation = seed_sends.peer_incarnation", catalog.STANDARD_JOINS["seed_sends"])
        self.assertEqual({t: catalog.STANDARD_KEYS[t] for t in ("seed_decisions", "seed_sends")},
                         {"seed_decisions": "k, node, n", "seed_sends": "k, node, n"})
        with self.assertRaisesRegex(query.Refused, r"seed_sends \(run with STRIMS_SIM_SPEC=1"):
            query.need({"arrivals"}, "seed_sends")

    def test_the_views_read_no_peer_as_null(self):
        cols = {"k": "VARCHAR", "src": "VARCHAR", "t_ms": "BIGINT", "peer": "BIGINT", "kind": "VARCHAR"}
        sql = catalog.view_sql("seed_decisions", cols, "seed_decisions", {})
        self.assertIn('nullif(x."peer", -1) AS "peer"', sql)
        self.assertIn('x."kind"', sql)
        sends = catalog.view_sql("seed_sends", {**cols, "fate": "VARCHAR"}, "seed_sends", {})
        self.assertIn('nullif(x."peer", -1) AS "peer"', sends)
        self.assertIn("AS held_ms", sends)

    def test_the_sends_view_takes_the_peers_hold(self):
        # Pushes of chunk 6 to peer 2 (its second incarnation held it at
        # 150) and to peer 3 (never held it), an answer to peer 4 (held it
        # at 90), and job k2's push, of a source the arrivals relation
        # holds nothing of: unknown, not never held.
        sends = ("(SELECT * FROM (VALUES ('k', 's', 160, 0, 0, 2, 1, 'push', 6, 'written', 120), "
                 "('k', 's', 180, 0, 1, 3, 0, 'push', 6, 'written', 170), "
                 "('k', 's', 100, 0, 2, 4, 0, 'answer', 6, 'written', 80), "
                 "('k2', 's2', 100, 0, 0, 2, 1, 'push', 6, 'written', 90)) "
                 "v(k, src, t_ms, node, n, peer, peer_incarnation, how, seq, fate, queued_ms))")
        cols = {"k", "src", "t_ms", "node", "n", "peer", "peer_incarnation", "how", "seq", "fate", "queued_ms"}
        view = query.seed_sends_view("v", sends, Haves.ARRIVALS, cols, {"incarnation"})
        got = query.records(f"{view} SELECT k, n, held_ms FROM v ORDER BY k, n;")
        self.assertEqual(got, [{"k": "k", "n": 0, "held_ms": 150}, {"k": "k", "n": 1, "held_ms": None},
                               {"k": "k", "n": 2, "held_ms": 90}, {"k": "k2", "n": 0, "held_ms": None}])
        none = query.seed_sends_view("v", sends, Haves.ARRIVALS, cols, set())
        self.assertEqual(query.records(f"{none} SELECT count(held_ms) AS n FROM v;"), [{"n": 0}])
        self.assertEqual(query.LOGGED["seed_sends"], "seed_sends_log")

    def test_the_sends_bring_their_truth(self):
        self.assertEqual(store.with_truth(("seed_sends",)), ("seed_sends", "arrivals"))
        query.need({"seed_sends", "arrivals"}, "seed_sends")
        with self.assertRaisesRegex(store.Refused, r"^the selection has no arrivals \(nor does S3: run with "
                                                   r"STRIMS_SIM_FORECAST=1 or STRIMS_SIM_SPEC=1"):
            query.need({"seed_sends", "reads"}, "seed_sends", "reads")


class TimerLog(unittest.TestCase):
    """The timer log's table: sampled (a row a timer that fired, many
    thousand a run), with its notes, its key and its joins and knob, a
    negative lateness kept as it was read."""

    def test_the_table_is_sampled_with_its_notes(self):
        self.assertIn("timers", store_host.TABLES)
        self.assertIn("timers", store_host.SAMPLE_TABLES)
        self.assertEqual(catalog.STANDARD_KEYS["timers"], "k, node, n")
        self.assertEqual(catalog.STANDARD_JOINS["timers"], "hosts, viewers USING (k, src, node)")
        self.assertEqual(query.TABLE_KNOBS["timers"], ("TIMER_LOG",))
        with self.assertRaisesRegex(query.Refused, r"^the selection has no timers \(nor does S3: run with "
                                                   r"STRIMS_SIM_TIMER_LOG=1\)"):
            query.need({"reads"}, "timers")
        query.need({"timers"}, "timers")

    def test_the_view_keeps_each_column_as_read(self):
        cols = {"k": "VARCHAR", "src": "VARCHAR", "t_us": "BIGINT", "node": "BIGINT", "n": "BIGINT",
                "late_us": "BIGINT", "source": "VARCHAR"}
        sql = catalog.view_sql("timers", cols, "timers", {})
        self.assertIn('SELECT x.* FROM raw."timers" x', sql)


class LinkLog(unittest.TestCase):
    """The link log's tables: sampled (a row a write, read or reading of
    every link), with their keys, their joins (a write to its peer's read
    by their bytes) and their knob."""

    TABLES = ("link_writes", "link_reads", "link_samples")

    def test_the_tables_are_sampled_with_their_keys_and_joins(self):
        for t in self.TABLES:
            self.assertIn(t, store_host.TABLES)
            self.assertIn(t, store_host.SAMPLE_TABLES)
            self.assertEqual(query.TABLE_KNOBS[t], ("LINK_LOG",))
            self.assertIn("hosts USING (k, src, node)", catalog.STANDARD_JOINS[t])
        self.assertEqual({t: catalog.STANDARD_KEYS[t] for t in self.TABLES},
                         {"link_writes": "k, node, peer, link, off", "link_reads": "k, node, peer, link, off",
                          "link_samples": "k, node, peer, link, t_us, source, cause"})
        self.assertIn("link_reads.off + link_reads.bytes >= link_writes.off + link_writes.bytes",
                      catalog.STANDARD_JOINS["link_writes"])
        self.assertIn("link_writes.off <= link_reads.off", catalog.STANDARD_JOINS["link_reads"])
        with self.assertRaisesRegex(query.Refused, r"^the selection has no link_writes \(nor does S3: run with "
                                                   r"STRIMS_SIM_LINK_LOG=1\)"):
            query.need({"reads"}, "link_writes")
        query.need(set(self.TABLES), *self.TABLES)


class SctpLog(unittest.TestCase):
    """The SCTP log's table: sampled (a row a packet of every association
    of the hosts it names), with its keys, its joins (to the writes its
    association carried) and its knob."""

    def test_the_table_is_sampled_with_its_keys_and_joins(self):
        self.assertIn("sctp_events", store_host.TABLES)
        self.assertIn("sctp_events", store_host.SAMPLE_TABLES)
        self.assertEqual(query.TABLE_KNOBS["sctp_events"], ("TRACE_SCTP",))
        self.assertEqual(catalog.STANDARD_KEYS["sctp_events"], "k, node, peer, link, n")
        self.assertIn("hosts USING (k, src, node)", catalog.STANDARD_JOINS["sctp_events"])
        self.assertIn("link_writes ON (k, src, node, peer, link)", catalog.STANDARD_JOINS["sctp_events"])
        with self.assertRaisesRegex(query.Refused, r"^the selection has no sctp_events \(nor does S3: run with "
                                                   r"STRIMS_SIM_TRACE_SCTP=1\)"):
            query.need({"reads"}, "sctp_events")
        query.need({"sctp_events"}, "sctp_events")


# Testbed runs' knobs that key to three tier cells (simlab.testbed.cell_sql):
# robust's star-31-5, and thin-15-10 in robust and in browsers.
TESTBED_ENV = {"STRIMS_SIM_CAL_MESH": "full", "STRIMS_SIM_CAL_SECS": "60", "STRIMS_SIM_CAL_SEED_BURST": "3028",
               "STRIMS_SIM_CAL_SEED_LINK": "tbf", "STRIMS_SIM_CAL_SEED_UP_MBIT": "10", "STRIMS_SIM_CAL_VIEWERS": "15",
               "STRIMS_SIM_CAL_VIEWER_BURST": "3028", "STRIMS_SIM_CAL_VIEWER_LINK": "tbf",
               "STRIMS_SIM_CAL_VIEWER_UP_MBIT": "3", "STRIMS_SIM_CHUNK": "4096", "STRIMS_SIM_CLOCK_SKEW": "off",
               "STRIMS_SIM_HOSTILE": "off", "STRIMS_SIM_MUNRO": "32768", "STRIMS_SIM_TCP": "1",
               "TESTBED_QDISC": "clsact>ifb-netem>root-class"}
TESTBED_RUNS = {
    "star": {**{k: v for k, v in TESTBED_ENV.items() if k != "STRIMS_SIM_CAL_VIEWER_UP_MBIT"},
             "STRIMS_SIM_CAL_SEED_UP_MBIT": "5", "STRIMS_SIM_CAL_VIEWERS": "31"},
    "thin": TESTBED_ENV,
    "thin-b": {**TESTBED_ENV, "STRIMS_SIM_RTC": "chromium,chromium,chromium,firefox"},
}


class TestbedCells(unittest.TestCase):
    """--cell over testbed runs, each cell <tier>:<name>@<tree>: a glob of
    names takes the runs of every name it matches where one tier holds
    each, and is refused where a name it matches is held in two."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="simlab-query-tb-")
        root = Path(self.tmp.name)
        engine.need_module()
        # testbed/both: all three runs; testbed/apart: star (robust's) and
        # thin-b (browsers'), each name in one tier, the two tiers apart.
        for src, ks in (("testbed/both", ("star", "thin", "thin-b")), ("testbed/apart", ("star", "thin-b"))):
            d = root / "cache" / src
            d.mkdir(parents=True)
            runs = " UNION ALL ".join(
                f"SELECT {store_host.q(k)} AS k, {store_host.q(src)} AS src, 'testbed' AS sim, "
                f"'calibration_star' AS test, NULL::VARCHAR AS cell, 'testbed' AS arm, 1 AS seed, "
                f"{store_host.q(json.dumps(TESTBED_RUNS[k]))} AS env" for k in ks)
            engine.duckdb.sql(f"COPY ({runs}) TO {store_host.q(str(d / 'runs.parquet'))} (FORMAT parquet)")
            secs = " UNION ALL ".join(f"SELECT {store_host.q(k)} AS k, {store_host.q(src)} AS src, 0 AS sec"
                                      for k in ks)
            engine.duckdb.sql(f"COPY ({secs}) TO {store_host.q(str(d / 'seconds.parquet'))} (FORMAT parquet)")
        for p in (mock.patch.dict(os.environ, {"SIM_DB_ROOT": str(root)}),
                  mock.patch.object(query, "stderr", lambda m: None)):
            p.start()
            self.addCleanup(p.stop)
        self.addCleanup(self.tmp.cleanup)

    def cells(self, src, cell):
        with query.views(query.Selection(src=[src], cell=[cell]), derived=False) as v:
            return sorted((k, c.split("@")[0]) for k, c in v.connection().execute("SELECT k, cell FROM runs").fetchall())

    def test_a_glob_of_names_each_in_one_tier_takes_them_all(self):
        self.assertEqual(self.cells("testbed/apart", "*-*-*"),
                         [("star", "robust:star-31-5"), ("thin-b", "browsers:thin-15-10")])
        self.assertEqual(self.cells("testbed/both", "star-*"), [("star", "robust:star-31-5")])
        self.assertEqual(self.cells("testbed/both", "robust:thin-*"), [("thin", "robust:thin-15-10")])

    def test_a_glob_matching_a_name_two_tiers_hold_is_refused(self):
        for cell in ("thin-15-10", "*-*-*"):
            with self.assertRaises(query.Refused) as cm:
                self.cells("testbed/both", cell)
            self.assertEqual(str(cm.exception), f"--cell {cell} names testbed cells of two tiers "
                                                "(browsers:thin-15-10, robust:thin-15-10): name the one")


if __name__ == "__main__":
    unittest.main()
