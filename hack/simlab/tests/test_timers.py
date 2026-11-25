#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The timer bench's macros (scoring.sql's side_window_of,
timer_runs_of, timer_shares_of, timer_fit_of, timer_fit_spread_of,
alloc_steps_of and alloc_step_fit_of) over
a fixture of jobs, hosts, timers and seed decisions with known answers:
the shares of whole ms late by the hosts table's kind and by source, each
run weighed alike, over each run's window; a timer armed for a deadline
already past left out, one armed for now kept, a negative lateness read
as 0 ms, one with no lateness counted missing; the testbed's repeat
spread of each run's mean and p99 (sketch_quantile's) in a cell; the
fit's total-variation distance, and its mean and p99 checks within the
spread and a floor; the hold start, each period's earliest first poll
past its frame writer's due ms (a poll whose record says it is no
re-poll; one recorded without, of the polls armed at one µs, those past
as many as polls armed before it fired in the 20 µs to it, as over a
catalog without the column), as a source of its own, a run of fewer than
min_holds holds in none of its rows; a source the model keeps no rows of
expected (one it keeps rows of judged, though named) and any other
one-sided row failing; an empty or NULL side refused; and the seed's
allocation-check steps of each stream, on time or a tick late (each band
from its lower edge to below its upper), by its node's kind, with their
fit within the larger of 5 points and twice the difference's standard
error, a kind either side lacks failing. Over runs whose scans and
aggregates run on threads (Repeats), 20 queries of the fit give the same
bits.

  python3 hack/simlab/tests/test_timers.py
"""

import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
HACK = HERE.parents[1]
sys.path.insert(0, str(HACK))

from simlab import bootstrap  # noqa: E402

if __name__ == "__main__":
    bootstrap.engine(__file__)

from simlab import catalog  # noqa: E402

MACROS = ("twin_window_of", "side_window_of", "timer_runs_of", "timer_shares_of", "timer_fit_of",
          "timer_fit_spread_of", "alloc_steps_of", "alloc_step_fit_of", "sketch_exp", "sketch_lo", "sketch_floor",
          "sketch_quantile", "compensated_sum")
HAVE = {"timers", "hosts", "seed_decisions", "jobs.env", "jobs.stored_cell"}
S = 1_000_000


def connect():
    """An in-memory DuckDB with the macros and the fixture: a testbed run
    (k `tb`) of a Chromium seed (node 0) and a native viewer (node 1), its
    repeat (`tb3`, the same cell), a testbed run (`tb2`) of a Firefox seed,
    and a twin (`tw`) of the first; and for the steps a testbed run and a
    twin of 40 steps each (`tb4`, `tw2`); and for the host pacer a testbed
    run and a twin of a Chromium seed's polls (`tb5`, `tw4`); for the hold
    start a testbed run and a twin of a Chromium seed's frame writer and
    its holds, 3 each (`tb6`, `tw6`), a testbed run of 10 in tb6's cell
    (`tb7`), a twin whose hold's first poll is armed as another poll
    fires (`tw7`), and one whose hold's first poll fires as it is armed
    (`tw8`); a twin whose polls say whether they re-poll, a hold's first
    poll armed as another poll fires and frees its writer and a re-poll
    armed 30 µs past its poll's fire (`tw9`), and the same polls recorded
    without (`tw10`); and a testbed run of a Firefox seed at node 1 whose steps
    lie at the bands' edges (`tb8`); every stream 60 s."""
    import duckdb

    conn = duckdb.connect()
    conn.execute("CREATE TABLE jobs (k VARCHAR, src VARCHAR, env MAP(VARCHAR, VARCHAR), stored_cell VARCHAR)")
    for k, src, cell in [("tb", "testbed/b", "cA"), ("tb3", "testbed/b", "cA"), ("tb2", "testbed/c", "cB"),
                         ("tw", "testbed/a", "tA"), ("tb4", "testbed/d", "cD"), ("tw2", "testbed/e", "tD"),
                         ("tw3", "testbed/f", "tD"), ("tb5", "testbed/p", "cP"), ("tw4", "testbed/q", "tP"),
                         ("tb6", "testbed/r", "cH"), ("tw6", "testbed/s", "tH"), ("tb7", "testbed/t", "cH"),
                         ("tb8", "testbed/u", "cE"), ("tw7", "testbed/v", "tC"),
                         ("tw8", "testbed/w", "tZ"), ("tw9", "testbed/x", "tY"), ("tw10", "testbed/y", "tY")]:
        conn.execute("INSERT INTO jobs VALUES (?, ?, MAP {'STRIMS_SIM_CAL_SECS': '60'}, ?)", [k, src, cell])
    conn.execute("CREATE TABLE hosts (k VARCHAR, src VARCHAR, node BIGINT, kind VARCHAR)")
    conn.executemany("INSERT INTO hosts VALUES (?, ?, ?, ?)", [
        ("tb", "testbed/b", 0, "chromium"), ("tb", "testbed/b", 1, "native"),
        ("tb2", "testbed/c", 0, "firefox"), ("tb2", "testbed/c", 1, "native"),
        ("tw", "testbed/a", 0, "chromium"), ("tw", "testbed/a", 1, "native"), ("tw", "testbed/a", 2, "native"),
        ("tb3", "testbed/b", 0, "chromium"), ("tb3", "testbed/b", 1, "native"),
        ("tb4", "testbed/d", 0, "chromium"), ("tw2", "testbed/e", 0, "chromium"), ("tw3", "testbed/f", 0, "chromium"),
        ("tb5", "testbed/p", 0, "chromium"), ("tw4", "testbed/q", 0, "chromium"),
        ("tb6", "testbed/r", 0, "chromium"), ("tw6", "testbed/s", 0, "chromium"),
        ("tb7", "testbed/t", 0, "chromium"), ("tb8", "testbed/u", 0, "native"), ("tb8", "testbed/u", 1, "firefox"),
        ("tw7", "testbed/v", 0, "chromium"), ("tw8", "testbed/w", 0, "chromium"),
        ("tw9", "testbed/x", 0, "chromium"), ("tw10", "testbed/y", 0, "chromium")])
    conn.execute("CREATE TABLE timers (k VARCHAR, src VARCHAR, t_us BIGINT, node BIGINT, n BIGINT, "
                 "source VARCHAR, armed_us BIGINT, deadline_us BIGINT, late_us BIGINT, requested_us BIGINT, "
                 "context VARCHAR, repoll BOOLEAN)")
    rows = []

    def add(k, src, node, source, lates, requested=1000, t=10 * S):
        for i, late in enumerate(lates):
            rows.append((k, src, t + i * 10_000, node, len(rows), source, 0, 0, late, requested, "task"))

    # The testbed's Chromium seed: 0 ms twice (-1500 reads as 0, and one
    # armed for now, at 0 ms), 1 ms and 3+ ms (4 ms), and one with no
    # lateness, missing; one armed for a past deadline, left out; and one
    # before the window and one at its end, left out.
    add("tb", "testbed/b", 0, "node_task", [-1500, 1500, 4000])
    add("tb", "testbed/b", 0, "node_task", [300], requested=0, t=11 * S)
    add("tb", "testbed/b", 0, "node_task", [None], t=12 * S)
    add("tb", "testbed/b", 0, "node_task", [9000], requested=-1000, t=13 * S)
    add("tb", "testbed/b", 0, "node_task", [9000], t=10 * S - 10_000)
    add("tb", "testbed/b", 0, "node_task", [9000], t=60 * S)
    # Its native viewer: 2 ms twice; its record timer, the model's none.
    add("tb", "testbed/b", 1, "node_task", [2000, 2999])
    add("tb", "testbed/b", 0, "record", [2000])
    # The Firefox run: 1 ms, once a 4-ms delay; its native viewer 0 ms
    # eight times, a cell of more timers weighed as one run.
    add("tb2", "testbed/c", 0, "node_task", [1000])
    add("tb2", "testbed/c", 0, "node_task", [1200], requested=4000)
    add("tb2", "testbed/c", 1, "node_task", [0] * 8)
    # The twin's seed: 0, 0, 1 and 2 ms; its two viewers 2 ms, three
    # times; and a source the testbed lacks.
    add("tw", "testbed/a", 0, "node_task", [0, 0, 1000, 2000])
    add("tw", "testbed/a", 1, "node_task", [2000, 2000])
    add("tw", "testbed/a", 2, "node_task", [2000])
    add("tw", "testbed/a", 1, "writer", [0])
    # The first run's repeat: its seed 0, 1, 1 and 2 ms (mean 1, p99 2);
    # its viewer 2 ms twice.
    add("tb3", "testbed/b", 0, "node_task", [0, 1000, 1000, 2000])
    add("tb3", "testbed/b", 1, "node_task", [2000, 2000])
    # A Chromium seed's host pacer polls, 5 ms each: the testbed's 0, 0, 1
    # and 0 ms late (mean 0.65 ms), the twin's whole ms at the same shares
    # (mean 0.25).
    add("tb5", "testbed/p", 0, "pacer", [400, 700, 1300, 200], requested=5000)
    add("tw4", "testbed/q", 0, "pacer", [0, 0, 1000, 0], requested=5000)

    def period(k, src, q_ms, holds):
        # The frame writer's write due at q_ms, run 300 µs late; each hold
        # its first poll armed `at` µs past q_ms's ms, and re-polled once,
        # armed as the first poll fires.
        rows.append((k, src, q_ms * 1000 + 300, 0, len(rows), "writer", q_ms * 1000 - 250_000, q_ms * 1000,
                     300, 250_000, "worker"))
        for at in holds:
            armed = q_ms * 1000 + at
            fired = (armed // 1000) * 1000 + 5000 + 200
            rows.append((k, src, fired, 0, len(rows), "pacer", armed, (armed // 1000) * 1000 + 5000,
                         fired - ((armed // 1000) * 1000 + 5000), 5000, "worker"))
            rows.append((k, src, fired + 5200, 0, len(rows), "pacer", fired, (fired // 1000) * 1000 + 5000,
                         200, 5000, "worker"))

    # The testbed's holds start 1.4, 1.4 and 0.6 ms past their periods'
    # ms, the twin's 1, 0 and 0; the period at a whole second, its hold
    # 1.4 ms on, counts in neither; the last period holds nothing.
    for k, src, starts in (("tb6", "testbed/r", (1400, 1400, 600)), ("tw6", "testbed/s", (1000, 0, 0))):
        for q_ms, at in zip((10_250, 10_500, 10_750), starts):
            period(k, src, q_ms, [at])
        period(k, src, 11_000, [1400])
        period(k, src, 11_250, [])
    # Ten periods whose holds each start 1.4 ms past their ms.
    for i in range(10):
        period("tb7", "testbed/t", 20_050 + 100 * i, [1400])

    def poll(k, src, armed, fired, repoll=None):
        rows.append((k, src, fired, 0, len(rows), "pacer", armed, (armed // 1000) * 1000 + 5000,
                     fired - ((armed // 1000) * 1000 + 5000), 5000, "worker", repoll))

    # A twin's period at 10.25 s whose writers re-poll as their polls
    # fire: one 0.5 ms past its ms, another 1 ms past, at the instant a
    # hold's first poll is armed; that hold re-polls once, and another
    # hold's first poll comes 3 ms past.
    rows.append(("tw7", "testbed/v", 10_250_300, 0, len(rows), "writer", 10_000_000, 10_250_000, 300, 250_000,
                 "worker"))
    poll("tw7", "testbed/v", 10_245_500, 10_250_500)
    poll("tw7", "testbed/v", 10_250_500, 10_255_500)
    poll("tw7", "testbed/v", 10_246_000, 10_251_000)
    poll("tw7", "testbed/v", 10_251_000, 10_256_000)
    poll("tw7", "testbed/v", 10_251_000, 10_256_000)
    poll("tw7", "testbed/v", 10_256_000, 10_261_000)
    poll("tw7", "testbed/v", 10_253_000, 10_258_000)
    # A twin's period at 10.25 s whose hold's first poll, 1 ms past its
    # ms, is due as it is armed and fires then, freeing its writer; another
    # hold's first poll comes 3 ms past.
    rows.append(("tw8", "testbed/w", 10_250_300, 0, len(rows), "writer", 10_000_000, 10_250_000, 300, 250_000,
                 "worker"))
    rows.append(("tw8", "testbed/w", 10_251_000, 0, len(rows), "pacer", 10_251_000, 10_251_000, 0, 0, "worker"))
    poll("tw8", "testbed/w", 10_253_000, 10_258_000)
    # A twin's period at 10.25 s: a hold's poll armed before it fires 0.5
    # ms past its ms and re-polls 30 µs on; another's fires 1 ms past and
    # frees its writer, re-arming none, as a hold's first poll is armed;
    # another hold's first poll comes 3 ms past. tw10 holds the same polls
    # with no record of which re-poll.
    for k, src, flag in (("tw9", "testbed/x", True), ("tw10", "testbed/y", False)):
        rows.append((k, src, 10_250_300, 0, len(rows), "writer", 10_000_000, 10_250_000, 300, 250_000, "worker",
                     None))
        for armed, fired, repoll in ((10_245_000, 10_250_500, False), (10_250_530, 10_255_530, True),
                                     (10_246_000, 10_251_000, False), (10_251_000, 10_256_000, False),
                                     (10_253_000, 10_258_000, False)):
            poll(k, src, armed, fired, repoll if flag else None)
    conn.executemany("INSERT INTO timers VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                     [r if len(r) == 12 else (*r, None) for r in rows])
    conn.execute("CREATE TABLE seed_decisions (k VARCHAR, src VARCHAR, t_ms BIGINT, node BIGINT, n BIGINT, "
                 "kind VARCHAR, why VARCHAR, stream BIGINT)")
    decisions = []

    def checks(k, src, node, times):
        for t in times:
            decisions.append((k, src, t, node, len(decisions), "window", "check", 0))

    # The testbed's seed: steps that end from 10 s of 1000, 1000, 1099,
    # 1001, 1100 and 3000 ms (a check that didn't run), one that ends
    # before; a first-wave window and a holder's check row, which aren't
    # checks.
    checks("tb", "testbed/b", 0, [8_000, 9_500, 10_500, 11_500, 12_599, 13_600, 14_700, 17_700])
    decisions.append(("tb", "testbed/b", 12_000, 0, len(decisions), "window", "first_wave", 0))
    decisions.append(("tb", "testbed/b", 12_100, 0, len(decisions), "check", None, 0))
    # The twin's: every step 1000 ms.
    checks("tw", "testbed/a", 0, [10_000, 11_000, 12_000, 13_000, 14_000])
    # 40 steps: the testbed's half slipped, the twin's none.
    checks("tb4", "testbed/d", 0, [10_000 + sum(1100 if i % 2 else 1000 for i in range(j)) for j in range(41)])
    checks("tw2", "testbed/e", 0, [10_000 + 1000 * j for j in range(41)])
    # A twin's 40 of which every fourth slipped.
    checks("tw3", "testbed/f", 0, [10_000 + sum(1100 if i % 4 == 3 else 1000 for i in range(j)) for j in range(41)])
    # A Firefox seed at node 1 (node 0 a native viewer): steps of 949,
    # 950, 1049, 1050, 1149 and 1150 ms, on each side of each band's
    # edges, the first ending at the window's start; then 1000 ms on
    # another stream begun 600 ms after the first stream's last check,
    # its step from that check none.
    checks("tb8", "testbed/u", 1, [9_051 + sum((949, 950, 1049, 1050, 1149, 1150)[:j]) for j in range(7)])
    for t in (15_948, 16_948):
        decisions.append(("tb8", "testbed/u", t, 1, len(decisions), "window", "check", 1))
    conn.executemany("INSERT INTO seed_decisions VALUES (?, ?, ?, ?, ?, ?, ?, ?)", decisions)
    for s in catalog.scoring_statements(MACROS, HAVE):
        conn.execute(s)
    return conn


class Timers(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.conn = connect()

    def q(self, sql, *args):
        return self.conn.execute(sql, args).fetchall()

    def test_the_macros_load(self):
        names = {r[0] for r in self.q("SELECT DISTINCT function_name FROM duckdb_functions() "
                                       "WHERE function_name IN ?", list(MACROS))}
        self.assertEqual(names, set(MACROS))

    def test_shares_are_by_whole_ms_kind_and_source(self):
        got = self.q("SELECT kind, source, runs, nodes, timers, missing, late_ms0, late_ms1, late_ms2, late_ms3, "
                     "round(mean_ms, 6) FROM timer_shares_of([{'k': 'tb'}]) ORDER BY kind, source")
        self.assertEqual(got, [("chromium", "node_task", 1, 1, 4, 1, 0.5, 0.25, 0.0, 0.25, 1.45),
                               ("chromium", "record", 1, 1, 1, 0, 0.0, 0.0, 1.0, 0.0, 2.0),
                               ("native", "node_task", 1, 1, 2, 0, 0.0, 0.0, 1.0, 0.0, 2.4995)])

    def test_each_run_weighs_alike(self):
        # The native viewers: 2 ms twice in one run, 0 ms eight times in
        # the other: half each, not a fifth.
        got = self.q("SELECT runs, nodes, timers, late_ms0, late_ms2, round(mean_ms, 6) "
                     "FROM timer_shares_of([{'k': 'tb'}, {'k': 'tb2'}]) WHERE kind = 'native'")
        self.assertEqual(got, [(2, 2, 10, 0.5, 0.5, 1.24975)])
        got = self.q("SELECT runs, nodes, timers FROM timer_shares_of([{'k': 'tw'}]) "
                     "WHERE kind = 'native' AND source = 'node_task'")
        self.assertEqual(got, [(1, 2, 3)])
        # The p99 is sketch_quantile's: the nearest rank, 2999 µs, at its
        # bucket's lower bound, 2992.
        got = self.q("SELECT p99_ms FROM timer_shares_of([{'k': 'tb'}]) WHERE kind = 'native'")
        self.assertEqual(got, [(2.992,)])

    def test_a_cells_repeats_spread_its_mean_and_p99(self):
        # The Chromium seed's means 1.45 and 1 ms, p99s 4 and 2, in one
        # cell; one run alone has none.
        got = self.q("SELECT runs, round(mean_ms, 6), p99_ms, round(mean_spread_ms, 6), p99_spread_ms "
                     "FROM timer_shares_of([{'k': 'tb'}, {'k': 'tb3'}]) "
                     "WHERE kind = 'chromium' AND source = 'node_task'")
        self.assertEqual(got, [(2, 1.225, 3.0, 0.45, 2.0)])
        got = self.q("SELECT mean_spread_ms, p99_spread_ms FROM timer_shares_of([{'k': 'tb'}, {'k': 'tb2'}]) "
                     "WHERE kind = 'native' AND source = 'node_task'")
        self.assertEqual(got, [(None, None)])
        got = self.q("SELECT k, cell, round(mean_ms, 6), p99_ms FROM timer_runs_of([{'k': 'tb'}, {'k': 'tb3'}]) "
                     "WHERE kind = 'chromium' AND source = 'node_task' ORDER BY k")
        self.assertEqual(got, [("tb", "cA", 1.45, 4.0), ("tb3", "cA", 1.0, 2.0)])

    def test_a_window_and_delays_split_them(self):
        got = self.q("SELECT kind, timers FROM timer_shares_of([{'k': 'tb'}], hi_s := 10.015) "
                     "WHERE source = 'node_task' ORDER BY kind")
        self.assertEqual(got, [("chromium", 2), ("native", 2)])
        got = self.q("SELECT delay_ms, timers FROM timer_shares_of([{'k': 'tb2'}], by_delay := true) "
                     "WHERE kind = 'firefox' ORDER BY delay_ms")
        self.assertEqual(got, [(1, 1), (4, 1)])

    def test_an_empty_side_is_refused(self):
        # A literal [], an empty list, and a src that names no job.
        nobody = "(SELECT list({'k': k}) FROM jobs WHERE src = 'testbed/typo')"
        for side in ["[]", "[{'k': 'none'}][:0]", nobody]:
            with self.assertRaisesRegex(Exception, "timer_runs_of: a side of no runs"):
                self.q(f"FROM timer_shares_of({side})")
            with self.assertRaisesRegex(Exception, "alloc_steps_of: a side of no runs"):
                self.q(f"FROM alloc_steps_of({side})")

    def test_the_fit_is_the_shares_total_variation_and_moments(self):
        got = self.q("SELECT kind, source, a_timers, b_timers, [a_ms0, a_ms1, a_ms2, a_ms3], "
                     "[b_ms0, b_ms1, b_ms2, b_ms3], tv, round(mean_diff_ms, 6), round(p99_diff_ms, 6), pass "
                     "FROM timer_fit_of([{'k': 'tw'}], [{'k': 'tb'}]) ORDER BY kind, source")
        # Chromium's node task: [0.5, 0.25, 0.25, 0] against [0.5, 0.25,
        # 0, 0.25], means 0.75 and 1.45 ms, p99s 2 and 4; the native
        # viewer's 2 ms on both sides, means 2 and 2.4995 ms, p99s 2 and
        # 2.992.
        self.assertEqual(got, [
            ("chromium", "node_task", 4, 4, [0.5, 0.25, 0.25, 0.0], [0.5, 0.25, 0.0, 0.25], 0.25, 0.7, 2.0, False),
            ("chromium", "record", None, 1, [None] * 4, [0.0, 0.0, 1.0, 0.0], None, None, None, None),
            ("native", "node_task", 3, 2, [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 1.0, 0.0], 0.0, 0.4995, 0.992, False),
            ("native", "writer", 1, None, [1.0, 0.0, 0.0, 0.0], [None] * 4, None, None, None, False)])
        # One testbed run has no spread: the bounds are the floors.
        got = self.q("SELECT kind, mean_bound, p99_bound FROM timer_fit_of([{'k': 'tw'}], [{'k': 'tb'}]) "
                     "WHERE source = 'node_task' ORDER BY kind")
        self.assertEqual(got, [("chromium", 0.1, 1.0), ("native", 0.1, 1.0)])
        # Each check within its bound passes, and each past it fails.
        fit = ("SELECT kind, pass FROM timer_fit_of([{'k': 'tw'}], [{'k': 'tb'}], bound := ?, mean_floor := ?, "
               "p99_floor := ?) WHERE source = 'node_task' ORDER BY kind")
        self.assertEqual(self.q(fit, 0.25, 0.7, 2.0), [("chromium", True), ("native", True)])
        self.assertEqual(self.q(fit, 0.24, 0.7, 2.0), [("chromium", False), ("native", True)])
        self.assertEqual(self.q(fit, 0.25, 0.69, 2.0), [("chromium", False), ("native", True)])
        self.assertEqual(self.q(fit, 0.25, 0.7, 1.99), [("chromium", False), ("native", True)])
        self.assertEqual(self.q(fit, 0.25, 0.49, 2.0), [("chromium", False), ("native", False)])
        self.assertEqual(self.q(fit, 0.25, 0.7, 0.99), [("chromium", False), ("native", False)])
        # The testbed's repeats widen the bounds by their spread: 0.45 and
        # 2 ms past the floors, so a mean 0.475 off and a p99 1 off pass.
        got = self.q("SELECT round(mean_bound, 6), p99_bound, round(mean_diff_ms, 6), p99_diff_ms, "
                     "abs(mean_diff_ms) <= mean_bound AND abs(p99_diff_ms) <= p99_bound "
                     "FROM timer_fit_of([{'k': 'tw'}], [{'k': 'tb'}, {'k': 'tb3'}]) "
                     "WHERE kind = 'chromium' AND source = 'node_task'")
        self.assertEqual(got, [(0.55, 3.0, 0.475, 1.0, True)])
        # Each side's runs its own: one twin run against two testbed runs.
        got = self.q("SELECT a_runs, b_runs, a_timers, b_timers FROM timer_fit_of([{'k': 'tw'}], "
                     "[{'k': 'tb'}, {'k': 'tb3'}]) WHERE kind = 'chromium' AND source = 'node_task'")
        self.assertEqual(got, [(1, 2, 4, 8)])
        # A held-out score: one testbed run, the spread its cell's repeats'.
        got = self.q("SELECT round(mean_bound, 6), p99_bound FROM timer_fit_spread_of([{'k': 'tw'}], [{'k': 'tb'}], "
                     "[{'k': 'tb'}, {'k': 'tb3'}]) WHERE kind = 'chromium' AND source = 'node_task'")
        self.assertEqual(got, [(0.55, 3.0)])
        # 0 ms against 2 ms: every share's difference counts.
        got = self.q("SELECT tv FROM timer_fit_of([{'k': 'tw'}], [{'k': 'tb2'}]) "
                     "WHERE kind = 'native' AND source = 'node_task'")
        self.assertEqual(got, [(1.0,)])

    def test_unmodelled_sources_are_named(self):
        got = self.q("SELECT source, pass FROM timer_fit_of([{'k': 'tw'}], [{'k': 'tb'}], unmodelled := 'pacer') "
                     "WHERE b_runs IS NULL OR a_runs IS NULL ORDER BY source")
        self.assertEqual(got, [("record", False), ("writer", False)])
        # A source named unmodelled that the model keeps rows of is judged
        # as any other: the pacer's polls, at the testbed's shares, pass a
        # mean floor of 0.5 ms and fail one of 0.1.
        fit = ("SELECT source, pass FROM timer_fit_of([{'k': 'tw4'}], [{'k': 'tb5'}], unmodelled := 'record,pacer', "
               "mean_floor := ?)")
        self.assertEqual(self.q(fit, 0.5), [("pacer", True)])
        self.assertEqual(self.q(fit, 0.1), [("pacer", False)])

    def test_the_host_pacer_is_judged(self):
        # The twin's polls at the testbed's shares, its mean 0.4 ms below:
        # judged by the pass rule as any source, failing the mean's floor
        # and passing a wider one.
        fit = ("SELECT kind, source, a_runs, b_runs, tv, round(mean_diff_ms, 6), pass "
               "FROM timer_fit_of([{'k': 'tw4'}], [{'k': 'tb5'}], mean_floor := ?)")
        self.assertEqual(self.q(fit, 0.1), [("chromium", "pacer", 1, 1, 0.0, 0.4, False)])
        self.assertEqual(self.q(fit, 0.5), [("chromium", "pacer", 1, 1, 0.0, 0.4, True)])
        # A twin without the polls fails them.
        got = self.q("SELECT a_runs, pass FROM timer_fit_of([{'k': 'tw'}], [{'k': 'tb5'}]) WHERE source = 'pacer'")
        self.assertEqual(got, [(None, False)])

    def test_the_hold_start_is_a_source_of_its_own(self):
        # Each period's earliest first poll past its writer's due ms: 1.4,
        # 1.4 and 0.6 ms on the testbed (the re-polls and the whole second's
        # period left out), 1, 0 and 0 in the twin.
        got = self.q("SELECT runs, timers, late_ms0, late_ms1, round(mean_ms, 6) "
                     "FROM timer_shares_of([{'k': 'tb6'}], min_holds := 3) WHERE source = 'hold'")
        self.assertEqual(got, [(1, 3, 1 / 3, 2 / 3, 1.133333)])
        got = self.q("SELECT kind, [a_ms0, a_ms1, a_ms2, a_ms3], [b_ms0, b_ms1, b_ms2, b_ms3], round(tv, 6), pass "
                     "FROM timer_fit_of([{'k': 'tw6'}], [{'k': 'tb6'}], min_holds := 3) WHERE source = 'hold'")
        self.assertEqual(got, [("chromium", [2 / 3, 1 / 3, 0.0, 0.0], [1 / 3, 2 / 3, 0.0, 0.0], 0.333333, False)])
        # A run whose node logs no pacer's polls, or no writer's, has none.
        self.assertEqual(self.q("SELECT count(*) FROM timer_runs_of([{'k': 'tb5'}]) WHERE source = 'hold'"), [(0,)])

    def test_a_hold_armed_as_another_poll_fires_starts_there(self):
        # Of tw7's two polls armed 1 ms past the period's ms, as a poll
        # fires, one is that poll's re-poll and the other a hold's first
        # poll: the hold starts there, not at the next hold's 3 ms. The
        # re-poll 0.5 ms past, the one poll armed as one fired, starts none.
        got = self.q("SELECT timers, ms0, ms1, ms3, mean_ms FROM timer_runs_of([{'k': 'tw7'}]) WHERE source = 'hold'")
        self.assertEqual(got, [(1, 0.0, 1.0, 0.0, 1.0)])

    def test_a_first_poll_that_fires_as_it_is_armed_starts_its_hold(self):
        # tw8's first poll 1 ms past fires at the µs it is armed: its own
        # fire is no earlier poll's, so it is no re-poll and its hold starts
        # there, not at the next hold's 3 ms.
        got = self.q("SELECT timers, ms0, ms1, ms3, mean_ms FROM timer_runs_of([{'k': 'tw8'}]) WHERE source = 'hold'")
        self.assertEqual(got, [(1, 0.0, 1.0, 0.0, 1.0)])

    def test_a_poll_that_says_it_is_no_re_poll_starts_its_hold(self):
        # tw9's first poll 1 ms past, armed as a poll fires that freed its
        # writer, starts its hold; the re-poll 0.5 ms past, 30 µs on from
        # its poll's fire, starts none.
        got = self.q("SELECT timers, ms0, ms1, ms3, mean_ms FROM timer_runs_of([{'k': 'tw9'}]) WHERE source = 'hold'")
        self.assertEqual(got, [(1, 0.0, 1.0, 0.0, 1.0)])

    def test_polls_recorded_without_the_flag_are_told_by_time(self):
        # tw10's polls, tw9's without the record: the re-poll 30 µs past its
        # poll's fire, no fire in its 20 µs, reads as a first poll and
        # starts the hold 0.53 ms past (the first poll armed as the freed
        # writer's poll fired reads as that poll's re-poll).
        got = self.q("SELECT timers, ms0, ms1, ms3, round(mean_ms, 6) FROM timer_runs_of([{'k': 'tw10'}]) "
                     "WHERE source = 'hold'")
        self.assertEqual(got, [(1, 1.0, 0.0, 0.0, 0.53)])

    def test_a_catalog_whose_timers_lack_the_flag_tells_polls_by_time(self):
        conn = connect()
        try:
            conn.execute("ALTER TABLE timers DROP COLUMN repoll")
            got = conn.execute("SELECT k, timers, ms0, ms1, round(mean_ms, 6) FROM timer_runs_of("
                               "[{'k': 'tw7'}, {'k': 'tw8'}, {'k': 'tw10'}]) WHERE source = 'hold' ORDER BY k"
                               ).fetchall()
        finally:
            conn.close()
        self.assertEqual(got, [("tw10", 1, 1.0, 0.0, 0.53), ("tw7", 1, 0.0, 1.0, 1.0), ("tw8", 1, 0.0, 1.0, 1.0)])

    def test_a_run_of_few_holds_is_in_no_hold_row(self):
        # tb6's 3 holds are fewer than min_holds' 10 and tb7's 10 aren't:
        # the row is tb7's alone, its spread none. At 3 both runs count,
        # alike, and their means spread.
        side = "[{'k': 'tb6'}, {'k': 'tb7'}]"
        got = self.q("SELECT runs, timers, late_ms0, late_ms1, round(mean_ms, 6), mean_spread_ms "
                     f"FROM timer_shares_of({side}) WHERE source = 'hold'")
        self.assertEqual(got, [(1, 10, 0.0, 1.0, 1.4, None)])
        got = self.q("SELECT runs, timers, round(late_ms0, 6), round(late_ms1, 6), round(mean_spread_ms, 6) "
                     f"FROM timer_shares_of({side}, min_holds := 3) WHERE source = 'hold'")
        self.assertEqual(got, [(2, 13, 0.166667, 0.833333, 0.266667)])
        # The other sources keep every run, however few its timers.
        others = ("SELECT source, runs, timers FROM timer_shares_of([{'k': 'tb6'}], min_holds := ?) "
                  "WHERE source <> 'hold' ORDER BY source")
        self.assertEqual(self.q(others, 1000), self.q(others, 1))
        self.assertEqual(self.q(others, 1000), [("pacer", 1, 8), ("writer", 1, 5)])
        # A fit whose model has no run of enough holds lacks them, and
        # fails; with no such run on either side it has no hold row.
        got = self.q("SELECT a_runs, b_runs, pass FROM timer_fit_of([{'k': 'tw6'}], [{'k': 'tb7'}]) "
                     "WHERE source = 'hold'")
        self.assertEqual(got, [(None, 1, False)])
        got = self.q("SELECT count(*) FROM timer_fit_of([{'k': 'tw6'}], [{'k': 'tb6'}]) WHERE source = 'hold'")
        self.assertEqual(got, [(0,)])

    def test_delays_pair_by_delay(self):
        got = self.q("SELECT delay_ms, a_timers, b_timers FROM timer_fit_of([{'k': 'tb2'}], [{'k': 'tb2'}], "
                     "by_delay := true) WHERE kind = 'firefox' ORDER BY delay_ms")
        self.assertEqual(got, [(1, 1, 1), (4, 1, 1)])

    def test_the_seeds_checks_step_on_time_or_a_tick_late(self):
        got = self.q("SELECT kind, runs, on_time, slipped, others, slipped_share FROM alloc_steps_of([{'k': 'tb'}])")
        self.assertEqual(got, [("chromium", 1, 3, 2, 1, 0.4)])
        # Each band from its lower edge to below its upper: 949 and 1150 ms
        # in neither, 950 and 1049 on time, 1050 and 1149 slipped; each
        # stream steps from its own last check, the second's first check
        # none; and the kind the seed's node's.
        got = self.q("SELECT kind, runs, on_time, slipped, others, slipped_share FROM alloc_steps_of([{'k': 'tb8'}])")
        self.assertEqual(got, [("firefox", 1, 3, 2, 2, 0.4)])
        # 0 of 4 against 2 of 5: se sqrt(0.4 0.6 / 5), 0.219; 0.4 is within
        # twice it, so few steps pass.
        got = self.q("SELECT kind, a_steps, b_steps, a_share, b_share, diff, round(se, 4), round(lo, 4), "
                     "round(hi, 4), round(allowance, 4), pass FROM alloc_step_fit_of([{'k': 'tw'}], [{'k': 'tb'}])")
        self.assertEqual(got, [("chromium", 4, 5, 0.0, 0.4, 0.4, 0.2191, -0.0382, 0.8382, 0.4382, True)])
        # 0 of 40 against 20 of 40: se 0.079; 0.5 is past twice it, and
        # past a bound of 0.4, within one of 0.5.
        got = self.q("SELECT a_steps, b_steps, diff, round(se, 4), round(allowance, 4), pass "
                     "FROM alloc_step_fit_of([{'k': 'tw2'}], [{'k': 'tb4'}])")
        self.assertEqual(got, [(40, 40, 0.5, 0.0791, 0.1581, False)])
        fit = "SELECT pass FROM alloc_step_fit_of([{'k': 'tw2'}], [{'k': 'tb4'}], bound := ?)"
        self.assertEqual(self.q(fit, 0.4), [(False,)])
        self.assertEqual(self.q(fit, 0.5), [(True,)])
        # Both sides' variance counts: 10 of 40 against 20 of 40, se
        # sqrt(0.25 0.75 / 40 + 0.25 / 40).
        got = self.q("SELECT a_share, b_share, round(se, 4) FROM alloc_step_fit_of([{'k': 'tw3'}], [{'k': 'tb4'}])")
        self.assertEqual(got, [(0.25, 0.5, 0.1046)])
        # A side's share is its slipped over its steps, pooled: 2 of 5
        # and 20 of 40 are 22 of 45.
        got = self.q("SELECT on_time, slipped, round(slipped_share, 4) FROM alloc_steps_of([{'k': 'tb'}, {'k': 'tb4'}])")
        self.assertEqual(got, [(23, 22, 0.4889)])
        # A kind one side lacks fails, whichever side lacks it.
        got = self.q("SELECT kind, pass FROM alloc_step_fit_of([{'k': 'tw'}], [{'k': 'tb2'}])")
        self.assertEqual(got, [("chromium", False)])
        got = self.q("SELECT kind, a_runs, b_runs, a_steps, b_steps, pass "
                     "FROM alloc_step_fit_of([{'k': 'tw'}], [{'k': 'tb8'}])")
        self.assertEqual(got, [("chromium", 1, None, 4, None, False), ("firefox", None, 1, None, 5, False)])


class Repeats(unittest.TestCase):
    """The fit over 40 testbed runs and 40 twin runs of a Chromium seed's
    5000 timers each, of two sources, 800,000 in all, more than a row
    group's 122,880, so their scans and aggregates run on threads: every
    column the same bits in each of 20 queries, the shares' distance, the
    means' and p99s' bounds and the pass too, whose means over the runs
    and the cells once added in the order the threads met their rows.
    Each cell holds four runs a side, the lateness a hash's of the run and
    the timer, 0 to 3.5 ms, so the runs' shares and means are no power of
    two's. The seed's 2000 allocation checks a run (160,000), each step
    1000 or 1100 ms by a hash, give the steps' fit the same bits too: its
    sums are of integers."""

    TIMERS = 5_000
    CHECKS = 2_000

    @classmethod
    def setUpClass(cls):
        import duckdb

        conn = cls.conn = duckdb.connect()
        conn.execute("CREATE TABLE jobs (k VARCHAR, src VARCHAR, env MAP(VARCHAR, VARCHAR), stored_cell VARCHAR)")
        for c in range(10):
            for i in range(4):
                for side in ("tb", "tw"):
                    conn.execute("INSERT INTO jobs VALUES (?, ?, MAP {'STRIMS_SIM_CAL_SECS': '60'}, ?)",
                                 [f"{side}{c}-{i}", f"testbed/{side}", f"{side}-c{c}"])
        conn.execute("CREATE TABLE hosts AS SELECT k, src, 0::BIGINT AS node, 'chromium' AS kind FROM jobs")
        conn.execute(f"""
            CREATE TABLE timers AS
            SELECT j.k, j.src, (10 * {S} + r.i * 9000)::BIGINT AS t_us, 0::BIGINT AS node, r.i::BIGINT AS n,
                   CASE WHEN r.i % 2 = 0 THEN 'pacer' ELSE 'node_task' END AS source, 0::BIGINT AS armed_us,
                   0::BIGINT AS deadline_us, (hash(j.k, r.i) % 3500)::BIGINT AS late_us,
                   5000::BIGINT AS requested_us, 'worker' AS context
            FROM jobs j, range({cls.TIMERS}) r(i)""")
        conn.execute(f"""
            CREATE TABLE seed_decisions AS
            WITH g AS (
                SELECT j.k, j.src, r.i, CASE WHEN hash(j.k, r.i) % 4 = 0 THEN 1100 ELSE 1000 END AS step
                FROM jobs j, range({cls.CHECKS}) r(i))
            SELECT k, src, (10000 + sum(step) OVER (PARTITION BY k ORDER BY i))::BIGINT AS t_ms, 0::BIGINT AS node,
                   i::BIGINT AS n, 'window' AS kind, 'check' AS why, 0::BIGINT AS stream
            FROM g""")
        conn.execute("UPDATE jobs SET env = MAP {'STRIMS_SIM_CAL_SECS': '3000'}")
        for s in catalog.scoring_statements(MACROS, HAVE):
            conn.execute(s)

    def test_the_steps_fit_gives_the_same_bits(self):
        tw = "(SELECT list({'k': k} ORDER BY k) FROM jobs WHERE src = 'testbed/tw')"
        tb = "(SELECT list({'k': k} ORDER BY k) FROM jobs WHERE src = 'testbed/tb')"
        fit = f"FROM alloc_step_fit_of({tw}, {tb})"
        got = {repr(self.conn.execute(fit).fetchall()) for _ in range(20)}
        self.assertEqual(len(got), 1)
        (row,) = self.conn.execute(f"SELECT a_steps, b_steps, a_share FROM ({fit})").fetchall()
        self.assertGreater(row[0], 70_000)
        self.assertGreater(row[2], 0.2)

    def test_every_query_gives_the_same_bits(self):
        tw = "(SELECT list({'k': k} ORDER BY k) FROM jobs WHERE src = 'testbed/tw')"
        tb = "(SELECT list({'k': k} ORDER BY k) FROM jobs WHERE src = 'testbed/tb')"
        fit = f"FROM timer_fit_of({tw}, {tb}) ORDER BY kind, source"
        # repr: a float's every bit.
        got = {repr(self.conn.execute(fit).fetchall()) for _ in range(20)}
        self.assertEqual(len(got), 1)
        rows = self.conn.execute(f"SELECT source, a_runs, b_runs, tv, mean_bound FROM ({fit})").fetchall()
        self.assertEqual([r[:3] for r in rows], [("node_task", 40, 40), ("pacer", 40, 40)])
        for r in rows:
            self.assertGreater(r[3], 0, r)
            self.assertGreater(r[4], 0.1, r)


if __name__ == "__main__":
    unittest.main()
