#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""simlab.engine over a catalog of its own (a DuckLake written as
catalog.py writes one): the pins; the guards (every statement refused,
reads outside the lake, the settings locked); the values against the
console's API (testdata/json_types.json, its JSON for every DuckDB type)
and the CLI (simdb.duck's JSON and -table text); parameters;
the timeout's interrupt and its race with the next query; the pool and
its refresh, its queries holding off compacting (alone) and an idle one
not; a reader that compacting holds off failing within its bound, a
pool's query within its timeout; the readers' lock taken with read
access alone; scripts as the CLI runs them:

  python3 hack/simlab/tests/test_engine.py
"""

import fcntl
import importlib.util
import json
import os
import re
import shutil
import sys
import tempfile
import threading
import time
import tomllib
import unittest
from pathlib import Path
from unittest import mock

HACK = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(HACK))

from simlab import bootstrap  # noqa: E402

if __name__ == "__main__":
    bootstrap.engine(__file__)

import duckdb  # noqa: E402

from simlab import engine, store_host  # noqa: E402

TESTDATA = Path(__file__).with_name("testdata")
# The console API's golden query: a column of each DuckDB type.
TYPES_SQL = (TESTDATA / "json_types.sql").read_text()
API = json.loads((TESTDATA / "json_types.json").read_text())


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


simdb = load(HACK / "sim-db" / "simdb.py", "simdb_for_engine_test")
catalog = load(HACK / "sim-db" / "catalog.py", "catalog_for_engine_test")


def make_lake(lake):
    """A catalog with a few of the tables the server reads, and `nums`
    (100,000 rows)."""
    (lake / "data").mkdir(parents=True)
    w = engine.writer(lake)
    try:
        w.execute("""
CREATE SCHEMA raw;
CREATE TABLE experiments AS SELECT 'e1' AS exp_id, 'farm' AS kind, TIMESTAMPTZ '2026-11-10 10:00:00+00' AS started_at,
  ['robust'] AS tiers, MAP {'base': 'aaaa', 'new': 'bbbb'} AS arms, 2::BIGINT AS cells;
CREATE TABLE raw.tier_cells AS SELECT * FROM (VALUES ('robust', 'calm', MAP {'SIM_VIEWERS': '8'})) t(tier, cell, env);
CREATE TABLE nums AS SELECT range AS i FROM range(100000);""")
    finally:
        w.close()


def within(fn, seconds):
    """What fn() returned or raised, and how long it took (s), run in a
    thread of its own: AssertionError where it still runs after
    `seconds`."""
    out = []

    def go():
        t0 = time.monotonic()
        try:
            got = fn()
        except Exception as e:
            got = e
        out.append((got, time.monotonic() - t0))

    t = threading.Thread(target=go, daemon=True)
    t.start()
    t.join(seconds)
    if not out:
        raise AssertionError(f"still waiting after {seconds} s")
    return out[0]


def read(lake):
    """engine.reading's block over `lake`, run empty."""
    with engine.reading(lake):
        return "read"


class Lake(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory(prefix="simlab-engine-")
        cls.dir = Path(cls.tmp.name)
        cls.lake = cls.dir / "lake"
        make_lake(cls.lake)
        cls.pool = engine.Pool(cls.lake, cls.dir / "spill", size=2, guard=engine.Guard("1GB", 2, "1GiB"))

    @classmethod
    def tearDownClass(cls):
        cls.pool.close()
        cls.tmp.cleanup()

    def query(self, sql, params=None, **kw):
        return self.pool.query(sql, params, **kw)

    def status(self, sql, params=None, **kw):
        try:
            self.query(sql, params, **kw)
        except engine.QueryError as e:
            return e.status, str(e)
        return 200, ""


class Pins(unittest.TestCase):
    def test_the_pins_are_simdb_pyprojects_and_the_modules(self):
        self.assertEqual(engine.DUCKDB_VERSION, simdb.DUCKDB_VERSION)
        self.assertEqual("v" + duckdb.__version__, engine.DUCKDB_VERSION)
        deps = tomllib.loads((HACK / "pyproject.toml").read_text())["project"]["dependencies"]
        self.assertIn(f"duckdb=={duckdb.__version__}", deps)
        self.assertIs(catalog.EXTENSIONS, engine.EXTENSIONS)

    def test_the_extensions_are_the_pinned_builds(self):
        engine.ensure_extensions()
        c = engine.connect()
        try:
            engine.check_pins(c)
            saved = dict(engine.EXTENSIONS)
            try:
                engine.EXTENSIONS["ducklake"] = "0000000"
                with self.assertRaisesRegex(engine.PinError, "not the pinned"):
                    engine.check_pins(c)
            finally:
                engine.EXTENSIONS.update(saved)
        finally:
            c.close()


class Guards(Lake):
    def test_queries_and_their_kin_run(self):
        for q in ["SELECT count(*) FROM nums", "EXPLAIN SELECT count(*) FROM nums",
                  "EXPLAIN ANALYZE SELECT count(*) FROM nums", "-- a comment\nEXPLAIN (ANALYZE, FORMAT json) SELECT 1",
                  "/* a block */ DESCRIBE nums", "SUMMARIZE nums", "SHOW TABLES", "FROM nums LIMIT 1",
                  "WITH x AS (SELECT 1 AS a) SELECT * FROM x", "SELECT 1;"]:
            self.assertEqual(self.status(q), (200, ""), q)

    def test_every_statement_but_a_select_is_refused_before_it_binds(self):
        data = self.lake / "data"
        refused = [
            "INSERT INTO nums VALUES (1)",
            "UPDATE nums SET i = 0",
            "DELETE FROM nums",
            "CREATE TABLE t AS SELECT 1",
            "CREATE TEMP TABLE t AS SELECT 1",
            "DROP TABLE nums",
            f"COPY (SELECT 1) TO '{data}/x.csv'",
            f"COPY nums TO '{data}/y.parquet'",
            f"EXPORT DATABASE '{data}/z'",
            "ATTACH ':memory:' AS m",
            f"ATTACH '{data}/w.duckdb' AS m",
            "DETACH lake",
            "INSTALL httpfs",
            "LOAD httpfs",
            "SET threads = 64",
            "SET enable_external_access = true",
            "RESET lock_configuration",
            "USE memory",
            "PRAGMA enable_profiling",
            "CALL ducklake_snapshots('lake')",
            f"EXPLAIN ANALYZE COPY (SELECT 1) TO '{data}/v.csv'",
        ]
        self.assertEqual(len(refused), 21)
        for q in refused:
            status, message = self.status(q)
            self.assertEqual(status, 403, f"{q}: {message}")
            self.assertRegex(message, r"^only SELECT and EXPLAIN SELECT run here, not [A-Z]+", q)
        self.assertEqual(self.status("EXPLAIN SELECT 1; COPY nums TO '/tmp/x.csv'")[0], 403)
        self.assertEqual(self.status("SELECT 1; SELECT 2"), (400, "a query is one statement, not 2"))
        status, message = self.status(f"SELECT * FROM query('COPY (SELECT 1) TO ''{data}/u.csv''')")
        self.assertEqual(status, 400, message)
        self.assertEqual(self.status("SELEC 1")[0], 400)
        for f in ["x.csv", "y.parquet", "z", "w.duckdb", "v.csv", "u.csv"]:
            self.assertFalse((data / f).exists(), f)
        self.assertEqual(self.query("SELECT count(*) AS n FROM nums").values(), [[100000]])

    def test_it_reads_only_the_lakes_files_its_settings_locked(self):
        for q in ["SELECT * FROM read_csv('/etc/passwd')", "SELECT * FROM read_text('/etc/hostname')",
                  "SELECT * FROM glob('/etc/*')", f"SELECT * FROM read_text('{__file__}')"]:
            status, message = self.status(q)
            self.assertEqual(status, 400, q)
            self.assertRegex(message, "Permission Error|disabled", q)
        r = self.query("SELECT current_setting('enable_external_access') AS ext, "
                       "current_setting('lock_configuration') AS lock, "
                       "current_setting('autoload_known_extensions') AS autoload, "
                       "current_setting('threads') AS threads, "
                       "current_setting('memory_limit') AS mem, "
                       "(SELECT readonly FROM duckdb_databases() WHERE database_name = 'lake') AS ro, "
                       "current_database() AS db")
        self.assertEqual(r.values(), [[False, True, False, 2, "953.6 MiB", True, "lake"]])
        files = self.query(f"SELECT count(*) AS n FROM read_parquet('{self.lake / 'data'}/**/*.parquet')")
        self.assertGreater(files.values()[0][0], 0)


class Values(Lake):
    def test_json_is_the_apis(self):
        c = engine.connect()
        c.execute("SET TimeZone = 'America/Los_Angeles'")
        r = engine.run(c, TYPES_SQL)
        j = r.json()
        self.assertEqual([[c["name"], c["type"]] for c in j["columns"]], API["columns"])
        self.assertEqual(json.dumps(j["rows"], separators=(",", ":")), API["rows"])
        t = engine.run(c, TYPES_SQL, temporal_text=True).json()
        self.assertEqual((t["columns"], t["rows"]), (j["columns"], j["rows"]))

    def test_temporal_text_is_duckdbs_where_the_module_cant_hold_the_value(self):
        c = engine.connect()
        c.execute("SET TimeZone = 'America/Los_Angeles'")
        sql = ("SELECT TIMESTAMP_NS '2026-01-01 01:02:03.000000005' AS ns, TIMESTAMP 'infinity' AS inf, "
               "DATE '-infinity' AS ninf, TIMESTAMPTZ '20000-01-01 00:00:00+00' AS far, $t::TIMESTAMPTZ AS t, "
               "[TIMESTAMP '2026-01-01 00:00:00.5'] AS nested, 1 AS ns ORDER BY 1")
        r = engine.run(c, sql, {"t": "2026-07-01 12:00:00+00"}, temporal_text=True)
        self.assertEqual([(col.name, col.type) for col in r.columns], [
            ("ns", "TIMESTAMP_NS"), ("inf", "TIMESTAMP"), ("ninf", "DATE"), ("far", "TIMESTAMP WITH TIME ZONE"),
            ("t", "TIMESTAMP WITH TIME ZONE"), ("nested", "TIMESTAMP[]"), ("ns", "INTEGER")])
        want = ["2026-01-01 01:02:03.000000005", "infinity", "-infinity", "19999-12-31 16:00:00-08",
                "2026-07-01 05:00:00-07", ["2026-01-01 00:00:00.5"], 1]
        self.assertEqual(r.json()["rows"], [want])
        self.assertEqual(r.values(), [want])
        # Without it, the module's values: nanoseconds and the infinities lost.
        self.assertEqual(engine.run(c, sql, {"t": "2026-07-01 12:00:00+00"}).json()["rows"][0][:3],
                         ["2026-01-01 01:02:03", "9999-12-31 23:59:59.999999", "0001-01-01"])
        # What DESCRIBE can't take, or has no times, runs as it is.
        for q in ["DESCRIBE SELECT 1 AS a", "SHOW TABLES", "SUMMARIZE SELECT DATE '2026-01-01' AS d", "SELECT 1 AS a"]:
            a, b = engine.run(c, q, temporal_text=True).json(), engine.run(c, q).json()
            self.assertEqual((a["columns"], a["rows"]), (b["columns"], b["rows"]), q)
        rows = engine.run(c, "SELECT DATE '2026-01-01' + range::INTEGER AS d FROM range(5) ORDER BY d DESC",
                          temporal_text=True).values()
        self.assertEqual(rows, [[f"2026-01-0{i}"] for i in range(5, 0, -1)])
        c.close()

    def test_a_json_column_is_varchar(self):
        r = engine.run(engine.connect(), "SELECT '{\"a\": 1}'::JSON AS j, ['[]'::JSON] AS l")
        self.assertEqual([col.type for col in r.columns], ["VARCHAR", "VARCHAR[]"])
        self.assertEqual(r.json()["rows"], [['{"a": 1}', ["[]"]]])

    def test_values_and_tables_are_the_clis(self):
        c = engine.connect()
        for sql in [TYPES_SQL,
                    "SELECT 1e20::DOUBLE a, 0.1::FLOAT b, 1/3 c, -0.0::DOUBLE d, 1.0::DECIMAL(3,0) e, "
                    "[1.5::DECIMAL(3,1)] f, 7::HUGEINT g, INTERVAL 90 MINUTE h, INTERVAL 3 DAY + INTERVAL 1 SECOND i, "
                    "TIME '01:02:03.25' j, TIMESTAMP '0999-01-02 03:04:05' k",
                    "SELECT 'a' AS x, 'bb' AS x, NULL AS y",
                    "SELECT '' AS empty, ' pad ' AS sp, '中文字符' AS cjk, 'é' AS comb, 'tab\there' AS tab, "
                    "'two\nlines' AS nl",
                    "SELECT range AS i FROM range(3) WHERE false",
                    "SELECT * FROM (VALUES (1, 'x'), (2, NULL)) t(n, s)"]:
            # As JSON: NaN is NaN there.
            self.assertEqual(json.dumps(engine.run(c, sql).records()), json.dumps(simdb.duck(sql + ";")), sql)
            self.assertEqual(engine.run(c, sql, text=True).table(), simdb.duck(sql + ";", out="text"), sql)
        c.close()

    def test_type_names_quote_struct_fields_at_any_depth(self):
        r = engine.run(engine.connect(), "SELECT MAP {'k': {'a b': [1]}} AS m, [{'x': {'y': 1}}] AS l, "
                                         "{'a': [1, 2]::INTEGER[2]} AS s")
        self.assertEqual([c.type for c in r.columns], ['MAP(VARCHAR, STRUCT("a b" INTEGER[]))',
                                                       'STRUCT("x" STRUCT("y" INTEGER))[]',
                                                       'STRUCT("a" INTEGER[2])'])

    def test_rows_stop_at_max_rows(self):
        r = self.query("SELECT i FROM nums ORDER BY i", max_rows=10)
        self.assertEqual((len(r.rows), r.truncated), (10, True))
        r = self.query("SELECT i FROM nums LIMIT 10", max_rows=10)
        self.assertEqual((len(r.rows), r.truncated), (10, False))


class Parameters(Lake):
    def test_they_bind_by_name_whole_numbers_as_bigint(self):
        r = self.query("SELECT $exp || '!' AS s, $seed + 1 AS n, typeof($seed) AS t, $xs AS xs, typeof($f) AS f, "
                       "typeof($whole) AS w, typeof($big) AS b, $yes AS y, $none IS NULL AS z, typeof($ns) AS ns",
                       {"exp": "e1", "seed": 2001, "xs": ["a", "b"], "f": 2.5, "whole": 2.0, "big": 2 ** 60,
                        "yes": True, "none": None, "ns": [1, 2], "unused": 1})
        self.assertEqual(r.values(), [["e1!", 2002, "BIGINT", ["a", "b"], "DOUBLE", "BIGINT", "DOUBLE", True, True,
                                       "INTEGER[]"]])

    def test_a_missing_or_unbindable_one_fails(self):
        self.assertEqual(self.status("SELECT $exp", {}), (400, "no value for $exp"))
        self.assertEqual(self.status("SELECT $exp", {"exp": {"a": 1}}),
                         (400, "$exp is no string, number, boolean or list"))
        self.assertEqual(self.status("SELECT $a, $b", {"b": 1}), (400, "no value for $a"))

    def test_a_list_takes_numbers_and_the_strings_of_the_rest(self):
        r = self.query("SELECT $xs AS xs", {"xs": ["a", True, None, 3]})
        self.assertEqual(r.values(), [[["a", "true", "null", "3"]]])


class Rule(unittest.TestCase):
    """A statement naming its comparison's collapse rule (RULE_CALL) runs
    with the session's rule set to it, over stand-ins for scoring.sql's
    arms_rule and pair_rule: the session's rule where one is set, as
    scoring.sql's take it (session_rule), else 'outcome' for experiment x,
    a name that is no rule for `bad` and 'verdict' for any other, a pair
    of one arm 'verdict' in every experiment."""

    SEEN = "getvariable('collapse_rule') AS seen"

    def setUp(self):
        self.conn = duckdb.connect()
        self.addCleanup(self.conn.close)
        self.conn.execute("CREATE MACRO own_rule(e) AS CASE e WHEN 'x' THEN 'outcome' WHEN 'bad' THEN 'trees' "
                          "ELSE 'verdict' END")
        self.conn.execute("CREATE MACRO arms_rule(e) AS coalesce(getvariable('collapse_rule'), own_rule(e))")
        self.conn.execute("CREATE MACRO pair_rule(e, a, b) AS coalesce(getvariable('collapse_rule'), "
                          "CASE WHEN a = b THEN 'verdict' ELSE own_rule(e) END)")

    def row(self, sql, **params):
        return engine.run(self.conn, sql, params, guard=True).rows[0]

    def seen(self, sql, **params):
        return self.row(sql, **params)[0]

    def left(self):
        return self.conn.execute("SELECT getvariable('collapse_rule')").fetchone()[0]

    def test_the_session_holds_the_statements_rule_while_it_runs(self):
        self.assertEqual(self.seen(f"SELECT {self.SEEN}, arms_rule($exp) AS own", exp="x"), "outcome")
        self.assertIsNone(self.left())
        self.assertEqual(self.seen(f"SELECT {self.SEEN}, arms_rule($exp) AS own", exp="y"), "verdict")
        self.assertEqual(self.seen(f"SELECT {self.SEEN} FROM (SELECT pair_rule( $exp ,$arm, $arm2 ) AS own)",
                                   exp="x", arm="a", arm2="b"), "outcome")
        self.assertEqual(self.seen(f"SELECT {self.SEEN}, pair_rule($exp, $arm, $arm2) AS own", exp="x", arm="a",
                                   arm2="a"), "verdict")
        # Its text and its top-level dates' text are planned under it too.
        for kw in ({"text": True}, {"temporal_text": True}):
            r = engine.run(self.conn, f"SELECT {self.SEEN}, arms_rule($exp) AS own", {"exp": "x"}, guard=True, **kw)
            self.assertEqual(r.rows[0][0], "outcome", kw)
        self.assertIsNone(self.left())

    def test_a_statement_naming_no_rule_sets_none(self):
        # No call, one in a comment, a string or a quoted name, one over
        # anything but its own `$name`s, and a rule that is no rule's name.
        for sql, params in ((f"SELECT {self.SEEN}", {}),
                            (f"SELECT {self.SEEN} -- arms_rule($exp)", {}),
                            (f"SELECT {self.SEEN}, 'arms_rule($exp)' AS s /* arms_rule($exp) */", {}),
                            (f'SELECT {self.SEEN}, 1 AS "arms_rule($exp)", 2 AS "it\'s ""arms_rule($exp)"""',
                             {"exp": "x"}),
                            (f"SELECT {self.SEEN}, arms_rule('x') AS own", {}),
                            (f"SELECT {self.SEEN}, arms_rule($exp) AS own", {"exp": "bad"})):
            self.assertIsNone(self.seen(sql, **params), sql)

    def test_a_statement_naming_two_rules_sets_none(self):
        # Calls that differ are each a comparison of their own: the
        # session holds no rule, and a same-controller pair beside a
        # cross-controller one, or two experiments, each count by their
        # own, in either order.
        pairs = ("pair_rule($exp, $off, $off)", "pair_rule($exp, $a, $off)")
        exps = ("arms_rule($exp)", "arms_rule($exp2)")
        for (first, second), want in ((pairs, ["verdict", "outcome"]), (pairs[::-1], ["outcome", "verdict"]),
                                      (exps, ["outcome", "verdict"]), (exps[::-1], ["verdict", "outcome"]),
                                      ((pairs[0], exps[0]), ["verdict", "outcome"]),
                                      # One of them over anything but its own `$name`s.
                                      ((pairs[0], "pair_rule('x', 'a', 'off')"), ["verdict", "outcome"]),
                                      (("arms_rule($exp2 || '')", exps[0]), ["verdict", "outcome"])):
            sql = f"SELECT {self.SEEN}, {first} AS first, {second} AS second"
            self.assertEqual(self.row(sql, exp="x", exp2="y", a="a", off="off"), [None, *want], sql)
        # One call written twice, whitespace aside, names one rule.
        for sql in (f"SELECT {self.SEEN}, arms_rule($exp) AS first, arms_rule( $exp ) AS second",
                    f"SELECT {self.SEEN}, pair_rule($exp, $a, $off) AS first, pair_rule($exp,$a,\n$off) AS second"):
            self.assertEqual(self.row(sql, exp="x", a="a", off="off"), ["outcome"] * 3, sql)
        self.assertIsNone(self.left())

    def test_a_statement_that_fails_leaves_no_rule(self):
        with self.assertRaisesRegex(engine.QueryError, "boom"):
            engine.run(self.conn, "SELECT arms_rule($exp), error('boom')", {"exp": "x"}, guard=True)
        self.assertIsNone(self.left())
        # A rule that can't be read sets none: the statement's own run says why.
        self.conn.execute("DROP MACRO arms_rule")
        with self.assertRaisesRegex(engine.QueryError, "arms_rule"):
            engine.run(self.conn, f"SELECT {self.SEEN}, arms_rule($exp) AS own", {"exp": "x"}, guard=True)
        self.assertIsNone(self.left())


class Timeout(Lake):
    LONG = "SELECT sum(hash(i)) FROM range(100000000000) t(i)"

    def test_a_long_query_is_interrupted_and_its_connection_works_after(self):
        t0 = time.time()
        status, message = self.status(self.LONG, timeout_s=1)
        self.assertEqual((status, message), (408, "interrupted at the timeout (1 s)"))
        self.assertLess(time.time() - t0, 5)
        for _ in range(3):
            self.assertEqual(self.query("SELECT 1 AS x").values(), [[1]])

    def test_a_streaming_query_is_interrupted_while_it_fetches(self):
        c = engine.connect()
        with self.assertRaises(engine.QueryError) as cm:
            engine.run(c, "SELECT range FROM range(20000000000)", max_rows=10 ** 9, timeout_s=0.5)
        self.assertEqual(cm.exception.status, 408)
        self.assertEqual(engine.run(c, "SELECT 7 AS x").values(), [[7]])
        c.close()

    def test_an_interrupt_never_reaches_the_next_query(self):
        # Timeouts about as long as the query itself: when one fires just
        # as its query ends, the next query on the connection must run.
        # Passes of 300, each timed by the query just before it, until one
        # has timed out (a minute at most): how soon a timer fires is the
        # host's.
        c = engine.connect()
        sql = "SELECT sum(range) AS s FROM range(200000)"
        timed_out, end = 0, time.monotonic() + 60
        while not timed_out and time.monotonic() < end:
            took = []
            for _ in range(5):
                start = time.perf_counter()
                engine.run(c, sql)
                took.append(time.perf_counter() - start)
            each = max(min(took), 0.0005)
            for n in range(300):
                try:
                    engine.run(c, sql, timeout_s=each * (0.5 + (n % 7) / 4))
                except engine.QueryError as e:
                    self.assertEqual(e.status, 408)
                    timed_out += 1
                self.assertEqual(engine.run(c, sql).values(), [[19999900000]])
        c.close()
        self.assertGreater(timed_out, 0)

    def test_a_closed_deadline_never_fires(self):
        c = engine.connect()
        # Closed long before its time: close() stops its timer and returns.
        d = engine.Deadline(c, 3600)
        closing = threading.Thread(target=d.close, daemon=True)
        closing.start()
        closing.join(10)
        self.assertFalse(closing.is_alive(), "close() waited for the timer")
        self.assertFalse(d._timer.is_alive())
        self.assertFalse(d.fired)
        # A timer that woke as close() ran finds the deadline closed.
        d._fire()
        self.assertFalse(d.fired)
        # Past its time: it fires once its timer runs, and stays fired
        # through close(); the connection's next query runs.
        d = engine.Deadline(c, 0.01)
        d._timer.join(10)
        self.assertFalse(d._timer.is_alive(), "the timer never ran")
        self.assertTrue(d.fired)
        d.close()
        self.assertTrue(d.fired)
        self.assertEqual(engine.run(c, "SELECT 1 AS x").values(), [[1]])
        c.close()


class Pool(Lake):
    def test_a_query_waits_for_a_free_reader(self):
        held, release = [], threading.Event()

        def hold():
            with self.pool.connection() as conn:
                held.append(conn)
                release.wait(10)

        holders = [threading.Thread(target=hold) for _ in range(2)]
        for t in holders:
            t.start()
        while len(held) < 2:
            time.sleep(0.01)
        done = []
        waiter = threading.Thread(target=lambda: done.append(self.query("SELECT 42 AS x").values()))
        waiter.start()
        time.sleep(0.3)
        self.assertEqual(done, [])
        release.set()
        waiter.join(10)
        for t in holders:
            t.join(10)
        self.assertEqual(done, [[[42]]])

    def test_a_refresh_lets_running_queries_finish_on_theirs(self):
        self.query("SELECT 1")
        before = self.pool.generation
        old_tmp = self.pool._gen.tmp
        with self.pool.connection() as conn:
            self.pool.refresh()
            # The next query opens new readers, while this one still works.
            self.assertEqual(self.query("SELECT 2 AS x").values(), [[2]])
            self.assertEqual(self.pool.generation, before + 1)
            self.assertEqual(engine.run(conn, "SELECT 3 AS x", guard=True).values(), [[3]])
            self.assertTrue(old_tmp.exists())
        self.assertFalse(old_tmp.exists())
        self.assertEqual(self.query("SELECT 4 AS x").values(), [[4]])
        self.assertEqual(self.pool.generation, before + 1)

    def test_a_refresh_while_readers_open_opens_them_again(self):
        pool = engine.Pool(self.lake, self.dir / "spill2", size=1, guard=engine.Guard("1GB", 1, "1GiB"))
        opened = pool._open
        calls = []

        def racing():
            gen = opened()
            if not calls:
                pool.refresh()
            calls.append(gen)
            return gen

        pool._open = racing
        try:
            self.assertEqual(pool.query("SELECT 5 AS x").values(), [[5]])
            self.assertEqual(len(calls), 2)
            self.assertFalse(calls[0].tmp.exists())
        finally:
            pool.close()
        self.assertEqual(pool._gen, None)
        with self.assertRaises(engine.QueryError) as cm:
            pool.query("SELECT 1")
        self.assertEqual(cm.exception.status, 503)

    def test_a_query_holds_off_compacting_and_an_idle_pool_holds_nothing(self):
        self.query("SELECT 1")
        with self.pool.connection():
            with engine.alone(self.lake) as free:
                self.assertFalse(free)
        with engine.alone(self.lake) as free:
            self.assertTrue(free)
            # Its own thread's reads take no lock; another's wait for it.
            self.assertEqual(self.query("SELECT 6 AS x").values(), [[6]])
            done = []
            waiter = threading.Thread(target=lambda: done.append(self.query("SELECT 7 AS x").values()))
            waiter.start()
            time.sleep(0.3)
            self.assertEqual(done, [])
        waiter.join(10)
        self.assertEqual(done, [[[7]]])

    def test_a_reader_waiting_on_compacting_fails_within_its_bound(self):
        # Another compacting's hold, stopped there (Ctrl-Z): an flock of an
        # open file of its own.
        fd = os.open(self.lake / engine.READERS_LOCK, os.O_RDONLY | os.O_CREAT, 0o644)
        fcntl.flock(fd, fcntl.LOCK_EX)
        try:
            with mock.patch.object(engine, "READ_WAIT_S", 0.5):
                got, took = within(lambda: read(self.lake), 5)
                self.assertIsInstance(got, engine.CompactingHeld)
                self.assertIsInstance(got, store_host.DuckError)
                self.assertRegex(str(got), r"^compacting holds the catalog at .*readers\.lock stayed held exclusively "
                                           r"through this reader's 0\.5 s wait")
                self.assertGreaterEqual(took, 0.5)
                # The console's query: its timeout counts from before the
                # wait, and where shorter than the bound it ends it (408).
                got, took = within(lambda: self.query("SELECT 1", timeout_s=0.3), 5)
                self.assertEqual((type(got), got.status), (engine.QueryError, 408))
                self.assertRegex(str(got), r"^interrupted at the timeout \(0\.3 s\): compacting holds the catalog")
                self.assertLess(took, 0.5)
                got, _ = within(lambda: self.query("SELECT 1", timeout_s=30), 5)
                self.assertEqual((type(got), got.status), (engine.QueryError, 503))
                self.assertRegex(str(got), r"^compacting holds the catalog .* 0\.5 s wait")
        finally:
            os.close(fd)
        self.assertEqual(self.query("SELECT 8 AS x", timeout_s=30).values(), [[8]])

    def test_the_lock_needs_only_read_access(self):
        lake = self.dir / "read-only"
        lake.mkdir()
        self.addCleanup(lake.chmod, 0o755)
        # A dir it can't write, without the lock file: no compacting of
        # this process's can run there, and it reads unheld.
        lake.chmod(0o555)
        with engine.reading(lake):
            self.assertFalse((lake / engine.READERS_LOCK).exists())
        # The file made (by the dir's owner, whose compacting holds it),
        # read-only to this reader: it holds it shared.
        lake.chmod(0o755)
        with engine.alone(lake) as free:
            self.assertTrue(free)
        (lake / engine.READERS_LOCK).chmod(0o444)
        lake.chmod(0o555)
        with engine.reading(lake):
            with engine.alone(lake) as free:
                self.assertFalse(free)

    def test_new_tables_reach_the_readers_after_a_refresh(self):
        w = engine.writer(self.lake)
        try:
            w.execute("CREATE OR REPLACE TABLE added AS SELECT 1 AS a")
        finally:
            w.close()
        self.pool.refresh()
        self.assertEqual(self.query("SELECT a FROM added").values(), [[1]])


class Copies(unittest.TestCase):
    """A catalog copied or moved from another lake's dir keeps that lake's
    data path (DuckLake's metadata) and its files' paths under it: every
    reader of it and its writer refuse it, naming how a lake is copied,
    rather than read the other lake's files."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="simlab-engine-copies-")
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        self.lake = self.dir / "a" / "lake"
        make_lake(self.lake)

    def refusals(self, lake):
        """What each way of opening the catalog at `lake` raised: a reader,
        a pinned one, a guarded one, a pool's query and the writer."""
        guard = engine.Guard("1GB", 1, "1GiB")
        pool = engine.Pool(lake, self.dir / "spill", size=1, guard=guard)
        out = []
        for open_ in (lambda: engine.reader(lake), lambda: engine.reader(lake, pin=True),
                      lambda: engine.reader(lake, guard, self.dir / "spill"), lambda: pool.query("SELECT 1"),
                      lambda: engine.writer(lake)):
            try:
                got = open_()
            except Exception as e:  # noqa: BLE001 - each way's failure is the result
                out.append(e)
            else:
                out.append(None)
                if not isinstance(got, engine.Result):
                    engine.close(got)
        pool.close()
        return out

    def count(self, lake):
        conn = engine.reader(lake)
        try:
            return conn.execute("SELECT count(*) FROM nums").fetchone()[0]
        finally:
            engine.close(conn)

    def test_a_copied_lake_reads_nothing_of_the_original(self):
        copy = self.dir / "b" / "lake"
        shutil.copytree(self.lake, copy)
        for e in self.refusals(copy):
            self.assertIsInstance(e, store_host.DuckError)
            self.assertIn(f"the catalog at {copy} keeps its data under {self.lake / 'data'}, not its own "
                          f"{copy / 'data'}", str(e))
            self.assertIn(f"remove {copy} and run SIM_DB_ROOT={copy.parent} python3 hack/sim-db/simdb.py index",
                          str(e))
        self.assertEqual(self.count(self.lake), 100000)

    def test_a_moved_lake_is_refused(self):
        moved = self.dir / "c" / "lake"
        moved.parent.mkdir()
        self.lake.rename(moved)
        for e in self.refusals(moved):
            self.assertIsInstance(e, store_host.DuckError)
            self.assertIn(f"keeps its data under {self.lake / 'data'}", str(e))

    def test_a_lake_read_through_a_symlink_is_its_own(self):
        via = self.dir / "via"
        via.symlink_to(self.dir / "a")
        self.assertEqual(self.count(via / "lake"), 100000)

    def test_a_relative_data_path_reads_from_the_working_directory(self):
        # A lake made at a relative path keeps it relative: its own from
        # the directory it was made in, refused from another, saying so.
        cwd = Path.cwd()
        self.addCleanup(os.chdir, cwd)
        os.chdir(self.dir)
        make_lake(Path("r") / "lake")
        self.assertEqual(self.count(Path("r") / "lake"), 100000)
        os.chdir(self.dir / "a")
        with self.assertRaises(engine.DataPathError) as e:
            engine.reader(self.dir / "r" / "lake")
        self.assertIn(f"keeps its data under the relative path {Path('r') / 'lake' / 'data'} (an index's with a "
                      "relative SIM_DB_ROOT), which reads from the working directory", str(e.exception))

    def test_metadata_it_cant_read_is_a_duck_error(self):
        lake = self.dir / "d" / "lake"
        lake.mkdir(parents=True)
        (lake / "catalog.sqlite").write_bytes(b"not a database, " * 64)
        conn = engine.connect()
        self.addCleanup(conn.close)
        with self.assertRaises(store_host.DuckError) as e:
            engine.home(conn, lake)
        self.assertNotIsInstance(e.exception, engine.DataPathError)
        self.assertIn(str(lake / "catalog.sqlite"), str(e.exception))
        # An empty one holds no DuckLake's metadata: nothing to check.
        (lake / "catalog.sqlite").write_bytes(b"")
        engine.home(conn, lake)


class Scripts(unittest.TestCase):
    def test_a_script_shows_what_the_cli_shows(self):
        sql = ("CREATE TABLE t AS SELECT range AS i FROM range(3); INSERT INTO t VALUES (9); SET threads = 2; "
               "SELECT i, i * 2 AS j FROM t ORDER BY i; PRAGMA version; SELECT 'x' AS s;")
        c = engine.connect()
        got = "".join(r.table() for r in engine.script(c, sql, text=True))
        c.close()
        self.assertEqual(re.sub(r"[0-9a-f]{10}", "SOURCE", got),
                         re.sub(r"[0-9a-f]{10}", "SOURCE", simdb.duck(sql, out="text")))

    def test_parameters_bind_statement_by_statement(self):
        c = engine.connect()
        got = engine.script(c, "SELECT $a AS a; SELECT $b AS b, $a AS a2", {"a": 1, "b": "x"})
        self.assertEqual([r.values() for r in got], [[[1]], [["x", 1]]])
        c.close()

    def test_a_guarded_script_runs_nothing_where_a_statement_is_not_a_select(self):
        with tempfile.TemporaryDirectory(prefix="simlab-engine-script-") as tmp:
            c = engine.connect()
            c.execute("CREATE TABLE nums AS SELECT range AS i FROM range(5)")
            refused = [
                f"COPY (SELECT 1 AS a) TO '{tmp}/a.parquet' (FORMAT parquet)",
                f"-- a comment\nCOPY (\n  SELECT i FROM nums\n) TO '{tmp}/b.parquet' (FORMAT parquet)",
                f"/* a block */ copy nums to '{tmp}/c.csv'",
                f"SELECT 1; COPY nums TO '{tmp}/d.csv'",
                f"WITH x AS (SELECT 1 AS a) SELECT * FROM x; CoPy (SELECT 1) To '{tmp}/e.csv'",
                f"EXPORT DATABASE '{tmp}/f'",
                f"SELECT 1;\n-- then\nexport database '{tmp}/g'",
                f"ATTACH '{tmp}/h.duckdb' AS h; CREATE TABLE h.t AS SELECT 1 AS a",
                "CREATE TEMP TABLE t AS SELECT 1 AS a",
                "CREATE MACRO m() AS 1; SELECT m()",
                "INSERT INTO nums VALUES (9)",
                "SELECT 1; DELETE FROM nums",
                "PRAGMA enable_profiling",
                "SET threads = 1; SELECT 1",
                "select 1; set enable_external_access = false",
                "INSTALL httpfs",
                "LOAD httpfs",
                f"EXPLAIN ANALYZE COPY nums TO '{tmp}/i.csv'",
            ]
            for q in refused:
                with self.assertRaises(engine.QueryError, msg=q) as e:
                    engine.script(c, q, guard=True)
                self.assertEqual(e.exception.status, 403, q)
                self.assertRegex(str(e.exception), r"^only SELECT and EXPLAIN SELECT run here, not [A-Z]+", q)
            self.assertEqual(sorted(os.listdir(tmp)), [])
            self.assertEqual(c.execute("SELECT count(*), max(i) FROM nums").fetchall(), [(5, 4)])
            self.assertEqual(c.execute("SELECT current_setting('threads') > 1, "
                                       "(SELECT count(*) FROM duckdb_databases() WHERE database_name = 'h'), "
                                       "(SELECT count(*) FROM duckdb_tables() WHERE table_name = 't')").fetchall(),
                             [(True, 0, 0)])
            c.execute(f"COPY nums TO '{tmp}/own.parquet' (FORMAT parquet)")
            got = engine.script(c, "-- why\nWITH x AS (SELECT $n AS a) SELECT * FROM x; select count(*) AS n FROM nums; "
                                   "DESCRIBE nums; FROM nums ORDER BY i DESC LIMIT 1; EXPLAIN SELECT 1; "
                                   f"SELECT count(*) AS m FROM read_parquet('{tmp}/*.parquet')",
                                {"n": 7}, guard=True)
            self.assertEqual([got[0].values(), got[1].values(), got[2].values()[0][:1], got[3].values(),
                              got[5].values()], [[[7]], [[5]], ["i"], [[4]], [[5]]])
            self.assertEqual(len(got), 6)
            c.close()


if __name__ == "__main__":
    unittest.main()
