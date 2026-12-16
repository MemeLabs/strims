# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The sims' results catalog: every sim result the machine knows of, in one
DuckLake, so that any question is one SQL statement over it.

  index(workers=None, progress=None, wait=True, held_use=False)
      -> Indexed | None
                 brings the catalog up to date (below); None when `wait`
                 is false and another index holds lake/index.lock (one
                 that waits for it then does only what it left); with
                 `held_use` (a held use's private catalog) its warnings
                 name no job, source, cell or seed
  fetch(exp, cells=None, arms=None, tables=(), workers=None, limit_mb=None,
        progress=None) -> Fetched
                 copies what S3 still holds of experiment `exp`'s jobs
                 into the cache, then indexes; what S3 charged for it
  lake(sql, write=False, out="json")
                 a script over the catalog, in a connection of its own:
                 a reader, or the indexer's writer
  connected(write=False, scoring=False)
                 lake's connection, as a block's, for a session of
                 several scripts (a reader of this process's own verdicts,
                 and with `scoring` scoring objects, where they aren't the
                 catalog's: below)
  pinned()       this thread's readers opened in the block at one
                 snapshot (below)
  pool(name, size=1, guard=engine.Guard()) -> engine.Pool
                 guarded readers of the catalog (the console's, ui.py's,
                 the Ask eval's, and simdb.py describe's), spilling under
                 the cache's tmp/<name>/, reading it as it serves every
                 session (the last index's verdicts and scoring objects)
  Readers()      a pool's query over lake's readers instead (the CLI's
                 lake --param and saved views): this process's own
                 verdicts and scoring objects where they aren't the
                 catalog's (below)
  schema(pool) -> dict
                 what the console's GET /console/schema answers, from an
                 engine.Pool's readers: {tables (each table's schema,
                 name and columns), table_catalog, metric_catalog,
                 event_kinds, experiments, catalog_info}; the console adds
                 its saved views
  state() -> dict
                 {info: catalog_info, current: whether an index would
                 find nothing to do}, or None without a catalog
  snapshot(lake=None) -> dict
                 {id, at}: the catalog's latest DuckLake snapshot, which
                 every index that changes it moves, or None (below)
  availability(exp=None) -> engine.Result
                 what the catalog holds of each job, table by table (of
                 experiment `exp`'s jobs)
  compact(keep_minutes=15) -> str | None
                 merges the written tables' small files, and while no
                 reader reads, lets go of the snapshots superseded more
                 than keep_minutes ago (below); why it kept them, if so
  wal() -> bool
                 puts the catalog's metadata in WAL mode (below), as each
                 index does
  scoring_sql(cols, temp=False, suite=None)
                 the scoring objects, as SQL (below)
  scoring_statements(names, have) -> [str]
                 scoring.sql's statements making `names`, for views over
                 the cache (simlab.query's) that take them
  docs_version() -> str
                 a hash of what the doc tables are made from but the
                 catalog's columns (below)
  docs_of(info) -> dict
                 whether this process's docs are main's, which the
                 shared catalog holds (below)
  owns(info) -> dict
                 whether this process's verdicts and scoring objects are
                 those the shared catalog serves (below)
  scoring_served(info) -> bool
                 whether the catalog's scoring objects are the ones this
                 process makes, or its readers make their own (below)
  served_note() -> str | None
                 the line a pool's reader prints where they aren't

hack/sim-db/simdb.py's index, fetch, lake, view and describe commands
call these (hack/sim-db/catalog.py's), printing an index's and a fetch's
Progress on stderr; the console's server runs index and fetch in a
forkserver child, sending their Progress to its streams. A failure raises
(SystemExit with a CLI's message where one said why): the catalog is then
as it was.

The catalog is a DuckLake (the `ducklake` extension, EXTENSIONS, from
simlab.engine, pins its build for the pinned DuckDB) whose metadata is SQLite,
<cache root>/lake/catalog.sqlite (the cache root is store_host's,
`SIM_DB_ROOT` or the main checkout's target/sim-db), and whose data are
Parquet files under lake/data/. One writer (`index`, engine.writer) and
any number of readers (engine.reader) coexist: a reader attaches it
read-only,

  LOAD ducklake; LOAD sqlite;
  ATTACH 'ducklake:sqlite:<lake>/catalog.sqlite' AS lake (READ_ONLY);
  USE lake;

and each query sees one snapshot, whatever the indexer is writing.
`connected`'s and `lake`'s readers are pinned (SNAPSHOT_VERSION) at the
latest snapshot as they open, so every statement of a script, or of a
session of several on one connection (simlab.scoring's), reads the
catalog as one index left it: the tables, views and macros an index
makes again stay under them. Inside `pinned()` every reader the thread
opens takes the block's one snapshot (the scorecards golden scores an
experiment in one); `index` and `compact` read the latest whatever pin
is set. Pools' readers (the console's, engine.Pool) aren't pinned: each
query reads the latest as it starts, and the console refreshes them.
A snapshot, and the files it reads, stay while any reader may read it:
a DuckLake reader whose snapshot goes while its transaction is open
reads on without an error, a table whose files went reading empty
(simlab.engine's docs). Every reader holds the catalog's readers' lock
(engine.reading, lake/readers.lock), `connected`'s and `lake`'s for
their connection, `pinned()` for its block, a pool's for each query,
and `compact` lets go of snapshots and files only while none holds it
(engine.alone), else keeping them for the next index's compacting. It
holds the lock for that step alone, its writer attached and its merges
done before. A reader that comes while it does waits for it up to
engine.READ_WAIT_S, then fails, saying compacting holds the catalog (a
compacting stopped or hung: store_host.DuckError, a pool's query's
QueryError within its timeout). Each reader then reads
every snapshot it may read, however long it runs; one pinned at a
snapshot `compact` let go of before it opened fails (DuckLake: no
snapshot at that version).
`snapshot` reads the latest from the SQLite metadata alone, without
DuckLake: a reader whose snapshot isn't it was opened before an index,
whichever process ran that one (the console refreshes its readers then).

The metadata's journal is WAL (`wal`, at the start of each index, under
its lock): a reader's transaction, which holds the metadata for the
whole of its query, never holds up the writer's commit, nor the commit a
reader, and other processes' connections, whatever code they run, read
and write it as WAL from then on. Every connection simlab opens to the
metadata is the sqlite extension's, one SQLite in the process: a second
(stdlib's sqlite3) lets go of the others' file locks when it closes the
file, and in WAL takes itself for the last connection and removes the
-wal under them. With a rollback journal (a catalog no
index has made WAL yet, or one whose readers kept the switch from its
lock for WAL_SWITCH_S: the next index tries again) a commit waits for
the readers in flight to finish, and the readers that come meanwhile for
the commit. Every connection waits out a lock for up to
engine.BUSY_TIMEOUT_S rather than fail (simlab.engine's docs), and the
index's writes (the transaction, the statistics' flag, compacting) are
tried again after each of WRITE_RETRY_S's waits while the lock refuses
them: a refusal SQLite gives at once, or one that outlasted the timeout.
Compacting that the lock refuses past them is skipped, the index saying
why and succeeding (its data are in), as is letting go of snapshots
while a reader holds the catalog (above); lake/compact.skipped says so
until an index compacts, the next one doing it even with nothing else to
do.

`index` brings the catalog up to date with the cache (the suite's and
the farm's flushes), the suite's and the farm's indexes, the farm's costs
and S3 ledger, and git; it does only what changed since its last run, is
idempotent, runs under lake/index.lock, and does nothing but look when
nothing changed. A cache source's sim tables are hard links of the
cache's own Parquet files, registered with the lake
(ducklake_add_data_files), so they cost no disk while the cache holds
them; a file whose column types differ from the lake table's (a column
new to the lake takes the type most of its files give it) is rewritten,
cast. A source gone from the cache (simdb.py gc) leaves the catalog at
the next index, and its files with it. The rows, the verdicts and the
metadata tables are written by the lake, and its small files are merged
at the end of each index (ducklake_merge_adjacent_files); snapshots
superseded more than 15 minutes before, the files only they read, and
those the merges replaced go then too, while no reader holds the
catalog (above): the 15 minutes spare readers that take no lock
(another checkout's older code, a DuckDB CLI) whose reads are shorter.
After each write the tables' statistics are marked as holding NULLs
(null_stats).

DuckDB writes the lake's Parquet files without fsync and commits the
SQLite metadata with one, so each write's commit first fsyncs the files
it adds under lake/data/, the links among them, with their directories
(durably): a crash leaves the catalog as a commit made it, never naming
files the disk lacks. Each index first checks that every file the latest
snapshot reads is on disk at the size the metadata gives it (damaged); a
table with one that isn't (a crash's, under older code) is dropped and
the index's record forgets what it held (repair_sql), so the same index
makes it again from the cache and the metadata files, the readers
failing on it meanwhile as they did on its files. A cache file that
isn't whole Parquet waits, the index saying so, until its source is run
or fetched again. recorded() raises Damaged, naming the tables and that
an index repairs them, or says a lock held it up. A catalog that keeps
another lake's data (a copy of a cache root's lake/, or one moved:
engine.home) is refused by every reader, and an index of it exits first,
leaving it as it was: a copy of a lake is its cache indexed anew.
The verdicts are the derived tables (simlab.verdict's derive_source:
verdict and run_metrics), made for every source that lacks them in a
pool of `workers` processes (verdict.derive). A run the verdict fails on
has none: the index's progress names it ("derive": how many of a
source's runs, the first few's errors, and their total), Indexed keeps
them (`unjudged`), which a quiet index's caller prints (unjudged_lines:
a held use's private catalog their count alone), since no later index
names them, and a scorecard or arm score of it counts it apart from
every collapse count (simlab.scoring).

`fetch` copies what S3 still holds of an experiment's jobs into the cache
(simlab.store's pulls, and with `tables` the bulky sample tables of the
jobs picked by `cells` and `arms`: store.pull_samples), indexes them,
and returns what S3 charged for it, from the farm's S3 ledger.

Progress events are Progress(kind, message, done, total): kind "index"
(the lock, a catalog made again, what it left as main's, the private
copy made again), "scan" (what changed), "derive" (the verdicts, the
catalog's or the private copy's: done of total sources), "write" (the
transaction, then
compacting, a write the lock refused and its next try, compacting
skipped), "pull" (a fetch's pulls) or "done"; message is the line the
CLI prints.

The tables (`table_catalog` holds this, by table, for the console and
for questions in plain language; `metric_catalog` holds each column and
metric, and crates/strims-wan/metrics.toml's lake metrics (tbl 'lake')
and dimensions (tbl 'dimension': fields their values, source the column
or macro that gives them), `event_kinds` each event kind, the vocabulary's,
crates/strims-wan/vocab.toml (simlab.vocab), with how many of each the
runs hold: an index warns on stderr of a kind the runs hold that it
lacks, of the fields and columns the runs hold that
crates/strims-wan/fields.toml doesn't declare (undeclared), which it
documents, and of a verdict table's columns without a doc; the views,
the doc tables and that warning leave out the ppspp sim's jobs
(SKIPPED_SIMS) and the fields and columns only its runs hold,
skipped_names'):

  experiments       one an experiment: a suite farm run (exp_id its name,
                    s7ae7e), a local suite invocation (exp_id its cache
                    source, suite/<worktree>/<invocation>), testbed runs
                    taken in together (simlab.testbed: exp_id their source,
                    testbed/<name>), or a farm run's testbed runs (exp_id
                    farm/<run>, over its flushes farm/<run>/<host>/<seq>)
  experiment_cells  one an experiment's cell (exp_id, cell)
  experiment_jobs   an experiment's jobs: (exp_id, cell, arm_label, seed)
                    names a job `k`; a job the farm reused counts in each
                    experiment it was reused for
  exp_runs          experiment_jobs with their jobs' columns
  jobs              one a job `k`: its sim, test, seed, commit, binary,
                    env (and the knobs promoted to columns), the source
                    its tables come from (`src`)
  commits           the commits the jobs and experiments name, from git
  costs, s3         the farm's cost lines and its S3 ledger's uses, priced
  availability      what the catalog holds of each job, table by table,
                    and what S3 still could give it (`fetch`)
  rows              each job's row, a column a field
  scalars           the rows' numbers, long form (name, value)
  seconds, viewer_seconds, viewers, events, bins, node_bins, reads,
  stalls, parents, forecast, and any table a sim writes
                    the sims' tables, normalized: viewers `node` in both
                    sims, `churned` BOOLEAN, `arrive_ms` NULL for a viewer
                    there from the start; viewer_seconds without the
                    seconds a viewer wasn't there; events' `kind` the
                    vocabulary's current id (a retired one's replacement
                    for the run's sim, strims-sim's parent_lost by its
                    value; `written_kind` the id written) and `detail`
                    also as a MAP where it is key=value; -1 for none or
                    no reading NULL
  verdicts, verdict_seconds, episodes, derived_events, viewer_phases,
  phase_windows
                    simlab.verdict's verdicts, of the current verdict_version
                    (catalog_info); <table>_all holds every version kept
  metric_defs, job_metrics, job_runs, t975
                    suite.py's METRICS (each one's SQL over a job's row,
                    verdict and run), every job's value of each, each
                    source's copy of a job with its own host's numbers, and
                    the t table the intervals use
  scoring.sql's macros
                    suite.py's scoring (scoring_sql), one implementation:
                    effects, collapse_test, traces, arm_cells and
                    arm_score score one experiment's arm against
                    another's, cell by cell, as `suite.py score` prints
                    them (the *_of macros take any two lists of runs);
                    structural(exp) gives the cells every arm collapsed on
                    at every seed, dynamics(exp) each arm and cell's lag by
                    phase, spikes past the playout delays, stalls and
                    spells, dynamics_phases(exp) its lag in each phase,
                    lag_since(exp) the lag against the seconds since each
                    phase window's anchor (phase_windows), all from
                    viewer_lag_of(jobs), the honest viewers' lag each
                    second. table_catalog describes each (kind 'macro' or
                    'table macro', keys its parameters)

Every table carries a job's key `k`, and the result tables and
experiment_jobs its source `src` too: a job's tables come from one cache
source, jobs.src (simdb.py's source_ranks: the one holding the most of
them, then the later flush, then the later seq), so a result table holds
one copy of a job, and any two join USING (k, src), as simdb.py's views
do. USING (k) joins the same rows, but USING (k, src) lets the source
prune the files a big table (reads, bins) reads: an experiment's reads
are `experiment_jobs e JOIN reads USING (k, src) WHERE e.exp_id = ...`.
`JOIN experiment_jobs USING (k, src)` gives a job's experiments, cells,
arms and seeds. Beside them the tables join on their own columns: reads,
viewer_seconds and stalls to viewers USING (k, src, viewer); events,
node_bins, meter_samples, peer_samples, sockets, timers, link_writes,
link_reads, link_samples, sctp_events, parents,
parent_checks, decisions, forecast, arrivals, spec_requests, parks, packets
and hosts to viewers USING (k, src, node), and packets and sctp_events to
hosts the same (a node's link spec, role, kind and stack); a decision to
what its node had then, by node and time: meter_samples ASOF ON (k, src,
node) with t_ms <= decisions.t_ms (the node's last sample at or before
it); and only where decisions.swarm = 0, peer_samples the same on its
peer too, node_bins ON (k, src, node) and bin = decisions.t_ms //
runs.bin_ms (the bin holding it), parents ON (k, src, node, stream) as a
history (its last change before the decision's ms). The decisions are
every swarm's; the tables they meet hold the first swarm's (peer_samples,
node_bins, parents, parent_checks, arrivals, seed_decisions, seed_sends,
viewers), but meter_samples every host's, its meter and truth node-wide
and its role, children and seed budget columns the first swarm's;
sctp_events to
link_writes ON (k, src, node, peer, link), the writes its association
carried; a shaper replay's packets to its source run's
ON (replay's env SOURCE_K = k, node, n), as shaper_fit_of joins them;
bins to node_bins USING (k, src, bin); seconds to verdict_seconds USING
(k, src, sec); a viewer's second (viewer_seconds, a read's or a stall's
t_ms // 1000) to
viewer_phases_of(runs) ON (k, src, viewer) with start <= sec < stop, its
phase (viewer_phases', then tail past the verdict's seconds); the request
and HAVE logs
(asks, haves, spec_requests, parks) to the holds in arrivals, as
table_catalog's joins say; the seed log (seed_decisions, seed_sends) to
viewers and arrivals on its peer (viewers.node = peer; a written push's
hold, arrivals.node = peer, seq, incarnation = peer_incarnation), to
parents as a history (the child's first change at or after a decision's
t_ms), and to each other ON (k, src, node, peer, peer_incarnation, seq)
with seed_sends.how = 'push': a cancel's push or none, a check's with
seed_sends.t_ms = due_ms; a send meets every CANCEL of its chunk; the
path probes (path_probes) to viewers on node and on peer, the link's
other end. fleetsim's tables: fleet_swarm_ticks to fleet_ticks USING (k,
src, tick), fleet_actions and fleet_relay_hours to fleet_relays USING (k,
src, account, node), and fleet_relays to fleet_bills USING (k, src,
account). relayload's tables:
relayload_stream_seconds to relayload_seconds USING (k, src, t_s),
relayload_seconds and relayload_viewers to relayload_steps USING (k, src,
step).

  SELECT e.cell, e.arm_label, count(*) AS runs, sum(c.collapsed::INT) AS collapsed
  FROM experiment_jobs e
  JOIN collapsed_of((SELECT list({'cell': cell, 'k': k}) FROM experiment_jobs WHERE exp_id = 'sa0755')) c
    USING (k, src)
  WHERE e.exp_id = 'sa0755' GROUP BY ALL ORDER BY ALL

  SELECT cell, metric, a_median, b_median, effect, lo, hi, mark
  FROM effects('s8ed1e', 'p4tf', 's8ed1e', 'vouch') WHERE mark <> ' ' ORDER BY cell_ord, ord

`index` makes the scoring objects from simlab.suite's METRICS and
sql/scoring.sql, again whenever either changes (catalog_info's
scoring_version); suite.py loads its own into each session, TEMP. It
makes the doc tables (table_catalog, metric_catalog and event_kinds:
catalogs_sql) with every change it makes, and on their own whenever the
docs they are made from change (catalog_info's docs_version: below),
the counts of what the runs hold kept as they were. The main checkout's
catalog, which every checkout indexes, holds main's docs: an index whose
docs aren't main's (a branch's worktree, a process older than main's
code; docs_of) indexes the data and leaves the doc tables as they are,
saying so, a table or column only it writes undocumented until its code
reaches main (catalog_info's docs_main, docs_behind).

It holds main's verdicts and scoring objects too, which every session
reads. An index whose verdicts or scoring objects aren't the catalog's
(owns: their version isn't, and its files aren't main's) leaves them as
they are, saying so: the sources it adds have no verdicts until main's
next index judges them, and the scoring objects are marked behind the
data it adds (catalog_info's scoring_behind), for main's next index to
make again. Its own verdicts are its checkout's private copy,
target/sim-db-private/verdicts.duckdb (made_private: every cache source
judged under its derived_version, their derived tables' files in one
database, made again by its index whenever those files changed), which
that process's readers read (connected's and lake's:
simlab.scoring's sessions, the reports', golden.py's): each verdict
table a TEMP view of the copy's, which a name's lookup finds before the
catalog's, in the catalog's views and macros too (privately). lake's
and Readers' (the CLI's lake --param and view) make the scoring objects
TEMP too wherever the catalog's aren't the ones this process makes
(scoring_served: another scoring_version, or behind the data, whoever
indexed), as simlab.scoring's sessions do always: a query scores by its
checkout's scoring.sql over any lake, the main checkout's or one
SIM_DB_ROOT names, with no index since scoring.sql changed. A
scoring.sql that doesn't load fails the query (store_host.DuckError,
saying so), as does one with a macro whose default is a list, a struct
or a map, which DuckLake commits and then can't read back
(nested_defaults): scoring_text refuses it before any statement runs,
and an index that would make the scoring objects refuses to run, saying
so, the catalog left as it was. The console's readers and ui.py's
(pool) read the catalog as it serves every session, the rows behind
what a console tab shows: served_note is the line they print where its
scoring objects aren't this checkout's.

An experiment's `tiers` are suite.py's TIERS (as they are now) its cells
came from: each cell is matched by its name, test and env (a farm cell's
env its index's, else its matrix's jobs', less their seeds and the run's
knob) to the cells of the tiers, and its tier is the one of those
holding the most of the experiment's cells (then the smaller tier, then
the name). A cell whose env no tier's cell of its name has (TIERS changed
since, or --env set more) is in none, nor is one with no env (its index
predates cells' env, and no matrix of its ran).

The physical tables are in schema `raw`, a source's rows each under its
`src`; the views above read them through `jobs`, without the columns
only the skipped sims' runs hold (counted).
"""

import collections
import contextlib
import dataclasses
import datetime
import functools
import hashlib
import inspect
import json
import math
import os
import re
import shutil
import statistics
import subprocess
import sys
import threading
import time
import tomllib
from pathlib import Path

from . import engine, query, semantic, sketch, store, store_host, verdict, vocab
from .engine import EXTENSIONS

ROOT = Path(__file__).resolve().parents[2]

# A change to the catalog's layout: the next index makes it again, whole.
CATALOG_VERSION = 1
# The env's knobs promoted to jobs' columns: the sim's setting of each
# (STRIMS_SIM_<NAME>).
PROMOTED = {"known_uplink": "KNOWN_UPLINK", "arrivals": "ARRIVALS", "depart": "DEPART", "exp": "EXP"}
# A job's own keys in its env, left out of env_hash: its seed and output.
JOB_KEYS = ("STRIMS_SIM_SEED", "STRIMS_SIM_OUT")
SIMS = verdict.SIM_NAMES
# The names a run's sim holds for the ppspp sim (crates/strims-ppspp/tests/sim.rs),
# a correctness harness whose runs the lab doesn't read: the index leaves
# their jobs out (jobs, experiment_cells, experiment_jobs), and every view
# with them (canon), and a farm job of SIM_ knobs alone with them; and the
# fields and columns only their runs hold (skipped_names) out of the views,
# the doc tables and the names fields.toml should declare (undeclared).
SKIPPED_SIMS = ("ppspp", "strims-ppspp:sim")
# The sims' tables that are a job's ids and times, not readings: kept as
# they are where -1 elsewhere is no reading.
ID_COLS = {"k", "src", "sec", "bin", "t_ms", "t_us", "node", "viewer", "seq", "stream"}
# The verdicts' tables (verdict.derive's): a source's verdicts and its
# derived tables.
VERDICT_TABLES = ("verdicts", *verdict.DERIVED)
# Written tables whose small files the index merges.
WRITTEN = ("rows", *VERDICT_TABLES, "farm_index", "fields")
# The one copy of raw.runs' (k, src) that a source holding a job twice is
# read at: the first by cell (a matrix that reused a row of its own run's
# holds it under two), then by its host numbers, then by rowid (the lake's
# row id, each row's own, kept through merges): a total order, so every
# read takes the same copy. One key's copies differ in nothing else (the
# sims are deterministic), its row and trace included; its host numbers can.
ONE_COPY = "QUALIFY row_number() OVER (PARTITION BY k, src ORDER BY cell, wall_s, rss_mb, rowid) = 1"
NAME = re.compile(r"^[a-z][a-z0-9_]*$")
# How long snapshot() waits out a busy catalog metadata before it gives up.
SNAPSHOT_BUSY_S = 2
# Why compact() left the snapshots and files it would let go of.
READ_HELD = (f"a reader held the catalog (lake/{engine.READERS_LOCK}): the snapshots and files it may read "
             "kept")
# How long the switch to WAL waits for the readers in flight: while it
# waits, readers that come wait for it, and a connection opened by older
# code fails past the sqlite extension's 5 s.
WAL_SWITCH_S = 2
# The waits (s) before each try again of a write the catalog's lock
# refused (the module docs).
WRITE_RETRY_S = (1, 4, 15)
# SQLite's refusals for a lock (SQLITE_BUSY's message, and SQLITE_LOCKED's).
LOCKED = re.compile(r"database (?:table )?is locked", re.I)
# A transaction statement that commits, and one that opens a transaction.
ENDS = re.compile(r"^\s*(?:COMMIT|END)\b", re.I)
OPENS = re.compile(r"^\s*BEGIN\b", re.I)
# The links link() made in lake/data/ that no commit has fsynced yet.
LINKED = set()
# This thread's pinned() snapshot (`version`), if any.
PIN = threading.local()
# snapshot()'s instance, made in each process that reads one (`pid`,
# `conn`), and the lock its reads take.
SNAPSHOTS = {"lock": threading.Lock()}

q, ident = store_host.q, store_host.ident


def simdb():
    """hack/sim-db/simdb.py (simlab.simdb()): the main checkout (its
    main_checkout, which tests patch)."""
    import simlab

    return simlab.simdb()


def lake_root():
    return store_host.cache_root() / "lake"


def catalog_path():
    return lake_root() / "catalog.sqlite"


def data_path():
    return lake_root() / "data"


@contextlib.contextmanager
def connected(write=False, threads=None, memory=None, scoring=False):
    """A connection to the catalog of its own, closed after the block
    (engine.close: a transaction left open rolls back, and the catalog's
    lock goes with it): a reader (engine.reader: READ_ONLY, pinned at the
    latest snapshot as it opens, or at pinned()'s) unless `write`, the
    indexer's writer (engine.writer: new data under lake/data/, none of it
    inlined), spilling to a dir of its own (store_host.spilling);
    store_host.DuckError when it doesn't attach, or when with `scoring`
    this checkout's scoring macros don't load (privately). A reader of a
    process whose verdicts aren't the ones the catalog serves reads its
    own (privately), and with `scoring` its own scoring objects wherever
    the catalog's aren't the ones it makes (scoring_served); one inside
    latest() reads the catalog as it is. A reader's reads are held against
    the catalog's compacting while the block runs (engine.reading)."""
    with store_host.spilling() as tmp, contextlib.ExitStack() as held:
        if not write:
            held.enter_context(engine.reading(lake_root()))
        try:
            if write:
                conn = engine.writer(lake_root(), threads, memory, tmp)
            else:
                conn = engine.reader(lake_root(), threads=threads, memory=memory, pin=True,
                                     version=getattr(PIN, "version", None))
        except engine.duckdb.Error as e:
            raise store_host.DuckError(str(e)) from None
        try:
            if not write:
                for x in engine.settings_sql(tmp=tmp):
                    conn.execute(x)
                if not getattr(PIN, "served", False):
                    privately(conn, scoring)
            yield conn
        finally:
            engine.close(conn)


def lake(sql, write=False, out="json", threads=None, memory=None):
    """Runs the script `sql` over the catalog in a connection of its own
    (connected, a reader's with this process's own verdicts and scoring
    objects where they aren't the catalog's): what store_host.duck returns
    for `out`, the last shown statement's rows, the -table text of every
    shown one, or None; store_host.DuckError, DuckDB's message, on a
    failure. A write's commits wait for its files to be on disk
    (durably)."""
    with connected(write, threads, memory, scoring=True) as conn:
        if not write:
            return store.results(conn, sql, out)
        got = durably(conn, sql, text=out == "text")
    if out == "json":
        return got[-1].records() if got else []
    return "".join(r.table() for r in got) if out == "text" else None


@contextlib.contextmanager
def pinned():
    """The readers this thread opens in the block (connected's, lake's) at
    one snapshot, the latest as the block starts (an enclosing block's, for
    one inside another); yields its id. The snapshot is held against the
    catalog's compacting until the block ends (engine.reading), connections
    or none. store_host.DuckError when the catalog can't be read."""
    have = getattr(PIN, "version", None)
    if have is not None:
        yield have
        return
    with engine.reading(lake_root()):
        try:
            conn = engine.connect()
            try:
                PIN.version = engine.latest_snapshot(conn, lake_root())
            finally:
                conn.close()
        except engine.duckdb.Error as e:
            raise store_host.DuckError(str(e)) from None
        try:
            yield PIN.version
        finally:
            PIN.version = None


@contextlib.contextmanager
def latest():
    """This thread's readers at the latest snapshot in the block, a pin
    set aside, and the catalog as it serves every session, no private
    view (an index's and compacting's own reads)."""
    saved = getattr(PIN, "version", None), getattr(PIN, "served", False)
    PIN.version, PIN.served = None, True
    try:
        yield
    finally:
        PIN.version, PIN.served = saved


def locked_out(e):
    """Whether failure `e` is the catalog's lock refusing it."""
    return bool(LOCKED.search(str(e)))


def retried(fn, say=None, what="write"):
    """fn(), a write to the catalog that rolls back whole where it fails,
    tried again after each of WRITE_RETRY_S's waits while the catalog's
    lock refuses it (saying so, as Progress "write", to `say`);
    store_host.DuckError once the waits run out, or at any other
    failure."""
    for wait in (*WRITE_RETRY_S, None):
        try:
            return fn()
        except store_host.DuckError as e:
            if wait is None or not locked_out(e):
                raise
            if say is not None:
                say("write", f"index: the catalog is locked ({what}): trying again in {wait} s")
            time.sleep(wait)


def written(sql, say=None, what="write"):
    """The write script `sql` (lake's, write=True), retried while the lock
    refuses it."""
    return retried(lambda: lake(sql, write=True, out=None), say, what)


def durably(conn, sql, text=False):
    """Runs the write script `sql` on the writer `conn` statement by
    statement, as store.shown does (the Results of those shown), each
    COMMIT only once the files the metadata will name are on disk: DuckDB
    writes a DuckLake's Parquet files without fsync and commits its SQLite
    metadata with one, so a crash soon after an index left committed files
    empty, every read of their tables failing. Before each commit the
    files under lake/data/ new or changed since the script began or last
    committed, and the links the process made there since (LINKED), are
    fsynced with their directories (synced). A statement outside a
    transaction of the script's own runs in one by itself, as it would
    commit by itself; one that writes nothing makes no snapshot.
    store_host.DuckError at the first that fails, the transaction open
    rolling back as the connection closes."""
    try:
        statements = conn.extract_statements(sql)
    except engine.duckdb.Error as e:
        raise store_host.DuckError(str(e)) from None
    got, seen, inside = [], listing(), False
    for s in statements:
        if s.type == engine.duckdb.StatementType.TRANSACTION:
            if inside and ENDS.match(s.query):
                seen = synced(seen)
            inside = bool(OPENS.match(s.query))
            got += store.shown(conn, s.query, text)
        elif inside:
            got += store.shown(conn, s.query, text)
        else:
            store.shown(conn, "BEGIN")
            got += store.shown(conn, s.query, text)
            seen = synced(seen)
            store.shown(conn, "COMMIT")
    return got


def listing():
    """What is under lake/data/: {path: (inode, bytes, mtime_ns)} for each
    file, {path: None} for each directory (data/ itself among them)."""
    out, dirs = {}, [str(data_path())]
    while dirs:
        d = dirs.pop()
        try:
            it = os.scandir(d)
        except FileNotFoundError:
            continue
        out[d] = None
        with it:
            for e in it:
                if e.is_dir(follow_symlinks=False):
                    dirs.append(e.path)
                elif e.is_file(follow_symlinks=False):
                    st = e.stat(follow_symlinks=False)
                    out[e.path] = (st.st_ino, st.st_size, st.st_mtime_ns)
    return out


def synced(seen):
    """fsyncs the files under lake/data/ that aren't as `seen` (listing()'s)
    has them and the links in LINKED, then the directories holding them
    and those new since `seen` (data/'s own holds it); the listing now.
    store_host.DuckError where an fsync fails."""
    now = listing()
    files = {p for p, v in now.items() if v is not None and seen.get(p) != v} | {p for p in LINKED if p in now}
    dirs = {os.path.dirname(p) for p in files}
    dirs |= {x for d, v in now.items() if v is None and d not in seen for x in (d, os.path.dirname(d))}
    for p in [*sorted(files), *sorted(dirs, key=len, reverse=True)]:
        try:
            fd = os.open(p, os.O_RDONLY)
        except FileNotFoundError:
            continue
        try:
            os.fsync(fd)
        except OSError as e:
            raise store_host.DuckError(f"fsync of {p}: {e}") from None
        finally:
            os.close(fd)
    LINKED.clear()
    return now


def wal():
    """Puts the catalog's SQLite metadata in WAL mode where its journal is
    still rollback's (the module docs), through the sqlite extension, the
    SQLite the lake's connections use, as their own open does it; one whose
    readers in flight keep the lock from it for WAL_SWITCH_S stays as it
    was. Whether it is WAL."""
    try:
        got = store.execute(f"LOAD sqlite; ATTACH {q(str(catalog_path()))} AS lake_meta (TYPE sqlite, "
                            f"JOURNAL_MODE 'wal', BUSY_TIMEOUT {max(1, round(WAL_SWITCH_S * 1000))});\n"
                            "SELECT journal_mode FROM sqlite_query('lake_meta', 'PRAGMA journal_mode');")
    except store_host.DuckError:
        return False
    return bool(got) and got[0]["journal_mode"] == "wal"


def duck(sql):
    """A script over the cache's files (no catalog), in memory: its last
    shown statement's rows."""
    return store.execute(sql)


def extensions():
    """Installs the extensions where missing and checks their builds."""
    try:
        engine.ensure_extensions()
    except engine.PinError as e:
        sys.exit(str(e))


# --- scanning -----------------------------------------------------------------


def iso(ts):
    return datetime.datetime.fromtimestamp(ts, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S+00:00")


def scan_cache():
    """The cache's sources: {src: {"files": {table: stat}, "manifest": {...}}},
    a source a dir holding runs.parquet, its tables its Parquet files."""
    root = store_host.cache_root() / "cache"
    out = {}
    if not root.is_dir():
        return out
    for d, dirs, names in os.walk(root):
        dirs[:] = sorted(x for x in dirs if ".tmp" not in x)
        if "runs.parquet" not in names:
            continue
        src = str(Path(d).relative_to(root))
        files = {}
        for n in names:
            t = n[:-len(".parquet")] if n.endswith(".parquet") else None
            if not t or not NAME.match(t):
                continue
            st = os.stat(Path(d) / n)
            files[t] = {"path": str(Path(d) / n), "bytes": st.st_size, "inode": st.st_ino, "mtime_ns": st.st_mtime_ns}
        out[src] = {"files": files, "manifest": store.manifest_of(src)}
    return out


def inputs():
    """The metadata files the catalog reads and the code making its
    tables, {path: (size, mtime_ns, kind)}; the files the doc tables are
    made from are docs_version's."""
    main = simdb().main_checkout() / "target"
    farm = main / "sim-farm"
    runs = main / "sim-suite" / "farm-runs"
    out = {}

    def add(p, kind):
        with contextlib.suppress(OSError):
            st = os.stat(p)
            out[str(p)] = (st.st_size, st.st_mtime_ns, kind)

    for p in sorted([*runs.glob("*.json"), *(runs / "pending").glob("*.json")]):
        add(p, "suite_index")
    if farm.is_dir():
        with os.scandir(farm) as it:
            for e in it:
                if e.is_dir():
                    add(Path(e.path) / "index.jsonl", "farm_index")
                    add(Path(e.path) / "matrices", "matrices")
    for n, kind in (("costs.jsonl", "costs"), ("s3.jsonl", "s3"), ("bin-hashes.json", "bin_hashes")):
        add(farm / n, kind)
    for p in (store.FARM_PY, ROOT / "hack" / "simlab" / "suite.py",
              ROOT / "hack" / "simlab" / "verdict.py", Path(__file__)):
        add(p, "code")
    return out


# --- metadata files -------------------------------------------------------------


def load_index(path):
    """A farm matrix's index lines as suite.py's load_rows reads them (the
    last line of an id; a torn line skipped), less their rows but the
    trace and reads digest."""
    by = {}
    with contextlib.suppress(OSError):
        for n, line in enumerate(Path(path).read_text().splitlines()):
            try:
                r = json.loads(line)
            except ValueError:
                continue
            if not isinstance(r, dict) or "id" not in r:
                continue
            row = r.get("row") if isinstance(r.get("row"), dict) else {}
            env = r.get("env") if isinstance(r.get("env"), dict) else {}
            by[r["id"]] = {
                "matrix": Path(path).parent.name, "path": str(path), "line": n, "id": r["id"], "k": r.get("key"),
                "arm": r.get("arm"), "commit": r.get("commit"), "binary_sha256": r.get("binary"),
                "test": r.get("test"), "env": {str(a): str(b) for a, b in env.items()},
                "verify_copy": r.get("copy") or None, "host": r.get("host"), "src": r.get("src"),
                "reused_from": r.get("from"), "wall_s": r.get("wall_s"), "rss_mb": r.get("max_rss_mb"),
                "ran_at": r.get("at"), "trace": None if row.get("trace") is None else str(row["trace"]),
                "reads_hash": row.get("reads_hash"), "samples": r.get("reads")}
    return list(by.values())


def load_ledger(path):
    """The farm's S3 ledger's lines, each with its place in the file
    (`line`: farm.py's s3_uses takes the later of a host's equal running
    totals); a torn line skipped."""
    out = []
    with contextlib.suppress(OSError):
        for n, line in enumerate(Path(path).read_text(errors="replace").splitlines()):
            try:
                r = json.loads(line)
            except ValueError:
                continue
            if isinstance(r, dict):
                out.append({**r, "line": n})
    return out


FARM_INDEX_COLS = {
    "matrix": "VARCHAR", "path": "VARCHAR", "line": "BIGINT", "id": "VARCHAR", "k": "VARCHAR", "arm": "VARCHAR",
    "commit": "VARCHAR", "binary_sha256": "VARCHAR", "test": "VARCHAR", "env": "MAP(VARCHAR, VARCHAR)",
    "verify_copy": "VARCHAR", "host": "VARCHAR", "src": "VARCHAR", "reused_from": "VARCHAR", "wall_s": "DOUBLE",
    "rss_mb": "DOUBLE", "ran_at": "TIMESTAMPTZ", "trace": "VARCHAR", "reads_hash": "VARCHAR", "samples": "BOOLEAN"}
SUITE_RUN_COLS = {
    "exp_id": "VARCHAR", "pending": "BOOLEAN", "knob": "MAP(VARCHAR, VARCHAR)", "sets": "VARCHAR[]",
    "arms": "MAP(VARCHAR, VARCHAR)", "seeds": "BIGINT[]", "base": "VARCHAR", "question": "VARCHAR",
    "written_at": "TIMESTAMPTZ"}
SUITE_CELL_COLS = {
    "exp_id": "VARCHAR", "i": "BIGINT", "cell": "VARCHAR", "sim": "VARCHAR", "test": "VARCHAR", "why": "VARCHAR",
    "env": "MAP(VARCHAR, VARCHAR)", "mem_gib": "DOUBLE"}
MATRIX_COLS = {"farm_run": "VARCHAR", "matrix": "VARCHAR"}
COST_COLS = {
    "run": "VARCHAR", "kind": "VARCHAR", "at": "VARCHAR", "regions": "VARCHAR[]", "interrupted": "BOOLEAN",
    "jobs": "BIGINT", "wall_s": "DOUBLE", "instances": "BIGINT", "spot_interrupted": "BIGINT", "cost": "DOUBLE",
    "boot_cost": "DOUBLE", "busy_cost": "DOUBLE", "idle_cost": "DOUBLE", "busy_slot_h": "DOUBLE",
    "estimate": "JSON", "s3": "JSON", "began": "VARCHAR"}
S3_COLS = {
    "run": "VARCHAR", "at": "VARCHAR", "source": "VARCHAR", "host": "VARCHAR", "region": "VARCHAR",
    "tier1": "MAP(VARCHAR, BIGINT)", "tier2": "MAP(VARCHAR, BIGINT)", "up": "MAP(VARCHAR, BIGINT)",
    "down": "MAP(VARCHAR, BIGINT)", "stored": "BIGINT", "line": "BIGINT"}


@contextlib.contextmanager
def scratch():
    """A scratch dir beside the lake (the same file system), removed after."""
    d = lake_root() / "tmp" / f"{os.getpid()}-{time.monotonic_ns()}"
    d.mkdir(parents=True)
    try:
        yield d
    finally:
        shutil.rmtree(d, ignore_errors=True)


def jsonl(path, recs):
    with open(path, "w") as f:
        for r in recs:
            f.write(json.dumps(r) + "\n")
    return path


def read_jsonl(path, cols):
    return (f"read_json({q(path)}, format='newline_delimited', columns={store_host.struct(cols)}, "
            "ignore_errors=true)")


def tier_cells():
    """suite.py's TIERS as they are now, a record a tier's cell."""
    try:
        suite = suite_module()
    except Exception:
        return []
    return [{"tier": t, "cell": c["name"], "sim": c["sim"], "env": {str(a): str(b) for a, b in c["env"].items()},
             "test": c.get("test")} for t, cells in suite.TIERS.items() for c in cells]


TIER_COLS = {"tier": "VARCHAR", "cell": "VARCHAR", "sim": "VARCHAR", "env": "MAP(VARCHAR, VARCHAR)", "test": "VARCHAR"}

# suite.py, whose module docs describe its metrics and rows.
SUITE_PY = ROOT / "hack" / "sim-suite" / "suite.py"


def suite_module():
    """simlab.suite: the tiers, METRICS and their uses."""
    from . import suite

    return suite


def suite_runs(paths):
    """The suite farm runs' indexes: (runs, cells) records."""
    runs, cells = [], []
    by = {}
    for p in sorted(paths, key=lambda p: "/pending/" in p):
        by.setdefault(Path(p).stem, p)
    for exp, p in sorted(by.items()):
        try:
            j = json.loads(Path(p).read_text())
        except (OSError, ValueError):
            continue
        cs = [c for c in j.get("cells") or [] if isinstance(c, dict) and c.get("name")]
        runs.append({"exp_id": exp, "pending": "/pending/" in p, "knob": j.get("knob"),
                     "sets": j.get("values"), "arms": j.get("arms"), "seeds": j.get("seeds"),
                     "base": j.get("base"), "question": j.get("question"),
                     "written_at": iso(os.stat(p).st_mtime)})
        for i, c in enumerate(cs):
            cells.append({"exp_id": exp, "i": i, "cell": c["name"], "sim": c.get("sim"), "test": c.get("test"),
                          "why": c.get("why"), "env": {str(a): str(b) for a, b in (c.get("env") or {}).items()},
                          "mem_gib": c.get("mem_gib")})
    return runs, cells


def matrices(paths):
    out = []
    for p in paths:
        with contextlib.suppress(OSError):
            out += [{"farm_run": Path(p).parent.name, "matrix": m} for m in Path(p).read_text().split()]
    return out


def s3_prices():
    """farm.py's S3 prices: {name: value} of its S3_* and GB constants
    (store.farm_constant: this checkout's farm.py), as floats."""
    return {n: float(store.farm_constant(n)) for n in ("S3_TIER1", "S3_TIER2", "S3_STORAGE_GB_MONTH", "S3_KEPT_DAYS",
                                                       "S3_INTER_REGION_GB", "S3_INTERNET_GB", "GB")}


# --- docs -----------------------------------------------------------------------

# The recorded names' document, crates/strims-wan/fields.toml (simlab.vocab's
# NAMES): the sims' tables, their columns and the rows' fields, each with its
# description, the sims' notes and its unit, which the doc tables take. An
# index reads it as it is then (field_docs), as docs_ids names it.
FIELDS = vocab.NAMES
# The metrics' and dimensions' document, crates/strims-wan/metrics.toml
# (simlab.semantic's METRICS): what the scored metrics, the run metrics,
# the collapse test, the lake metrics and the dimensions hold, read as
# FIELDS is.
METRICS_DOC = semantic.METRICS
# A table's knob in each sim: the setting's prefix.
KNOB_PREFIX = {"strims-sim": "STRIMS_SIM_", "fleetsim": "FLEETSIM_", "relayload": "RELAYLOAD_"}


# A sim's name in the docs' prose.
SIM_TEXT = {"strims-sim": "strims-sim", "fleetsim": "fleetsim", "relayload": "relayload"}


def field_text(e):
    """A declared name's (or a table's) doc, fields.toml's entry `e`: its
    description, then each sim's note, and a retired name's retirement
    (retired_text), each after a semicolon where what's before isn't a
    sentence."""
    out = e["description"]
    for s, n in sorted((e.get("notes") or {}).items()):
        out += f"{' ' if out.endswith('.') else '; '}{s}: {n}"
    if e.get("retired"):
        text = retired_text(e)
        out += f" {text}" if out.endswith(".") else f"; {text[0].lower()}{text[1:]}"
    return out


def retired_text(e):
    """A retired name's (fields.toml's entry `e`), a sentence: whose older
    runs hold it, and the name that took its place."""
    r = e.get("replaced_by")
    if r is None:
        took = "no name took its place"
    elif isinstance(r, dict):
        took = ", ".join(f"`{n}` in {SIM_TEXT[s]}" for s, n in r.items()) + " took its place"
    else:
        took = f"`{r}` took its place"
    if e.get("rename"):
        took += ", meaning the same, and the rows view reads its values under that name"
    return f"Retired: only the older runs of {' and '.join(SIM_TEXT[s] for s in e['retired'])} hold it; {took}."


def knob_text(knobs, sims):
    """The settings that write a table (`knobs`, without their prefix) in
    each of `sims`: ", with `STRIMS_SIM_SPEC=1` in strims-sim"."""
    if not knobs:
        return ""
    return ", with " + ", ".join(" or ".join(f"`{KNOB_PREFIX[s]}{k}=1`" for k in knobs) + f" in {SIM_TEXT[s]}"
                                 for s in sims)


def field_docs():
    """fields.toml's docs as the doc tables take them, read now: {"tables":
    {table: (grain, description)}, "rows": {name: (doc, unit)}, "columns":
    {table: {name: (doc, unit)}}}, a family's every name for a sim or a
    line (vocab.declared). A table's grain names the knobs that write it,
    in each sim (a table only lines write, in both)."""
    doc = tomllib.loads(Path(FIELDS).read_text())
    decl = vocab.declared(doc=doc)
    tables = {}
    for t, tab in doc.get("tables", {}).items():
        grain = (tab.get("grain") or f"a row of {t}") + knob_text(tab.get("knobs"), tab.get("sims") or vocab.SIMS)
        desc = field_text({**tab, "description": tab.get("description") or f"A sim's {t} table."})
        tables[t] = (grain, desc)

    def names(entries):
        return {n: (field_text(e), e.get("unit")) for n, (_, e) in entries.items()}

    return {"tables": tables, "rows": names(decl["rows"]),
            "columns": {t: names(cols) for t, cols in decl["columns"].items()}}


def metric_doc():
    """metrics.toml, read now (METRICS_DOC)."""
    return semantic.load(METRICS_DOC)


def run_metric_docs():
    """verdict.run_metrics' scalars, {name: (description, unit)}, as
    metrics.toml's run_metrics give them."""
    return {n: (e["description"], e.get("unit")) for n, e in metric_doc()["run_metrics"].items()}


def suite_metrics():
    """suite.py's METRICS, as metrics.toml says what each holds: (name,
    fields read, better, kind, tie, its SQL, its description, its note, its
    unit), each of the last three None where metrics.toml gives none."""
    by = {m["name"]: m for m in metric_doc()["scored"]}
    out = []
    for name, sql, better, kind, tie in suite_module().METRICS:
        m = by.get(name, {})
        fields = sorted({f for _, f in FIELD.findall(sql)})
        out.append((name, fields, better, kind, tie, sql, m.get("description"), m.get("note"), m.get("unit")))
    return out


def lake_docs():
    """metrics.toml's collapse test, lake metrics and dimensions, as
    metric_catalog takes them: (collapsed, {name: lake metric}, {name:
    dimension})."""
    doc = metric_doc()
    return doc["collapsed"], doc["lake"], doc["dimensions"]


# How suite.py's arm_score breaks an arm on a metric (its GUARDRAILS).
GUARD_TEXT = {"lo": "breaks arm_score: ratio CI low past GUARD_RATIO in a cell the base never collapsed",
              "worse": "breaks arm_score: marked worse in a cell",
              "hi": "breaks arm_score: ratio CI high under 1 in a cell, but where both arms' dishonest hosts are "
                    "saturated (defector_saturated: median lag p99 at SATURATED_WINDOWS live windows or past them)",
              "collapsed": "breaks arm_score: more collapsed runs with Fisher p < 0.05 in a cell"}
# A metric's SQL that reads one field, or the first of several it has.
PLAIN = re.compile(r"^(?:coalesce\()?[rvj]\.\w+(?:, [rvj]\.\w+)*\)?$")


def guards():
    """GUARD_TEXT by metric, from suite.py's GUARDRAILS."""
    return {**{m: GUARD_TEXT[g] for m, g in suite_module().GUARDRAILS.items()}, "collapsed": GUARD_TEXT["collapsed"]}


UNITS = ((r"_ms(_|$)", "ms"), (r"_us$", "us"), (r"(_s|_secs)(_|$)", "s"), (r"_per_min$|/min$", "per minute"),
         (r"_bps$", "bytes/s"), (r"bytes|_wire$|^up_|^down_", "bytes"), (r"share|_rate$|^delivery", "fraction"),
         (r"_mb$", "MB"), (r"_gib$", "GiB"), (r"/useful$", "per useful byte"), (r"_mbit", "Mbit/s"))


def unit_of(name):
    for pat, unit in UNITS:
        if re.search(pat, name):
            return unit
    return None


# --- the index ------------------------------------------------------------------

BASE_SQL = """
CREATE SCHEMA IF NOT EXISTS raw;
CREATE TABLE IF NOT EXISTS raw.sources (src VARCHAR, origin VARCHAR, run VARCHAR, flush VARCHAR, seq BIGINT,
    manifest_at VARCHAR, keys BIGINT, listed MAP(VARCHAR, BIGINT), n_tables BIGINT, verdicts VARCHAR,
    indexed_at TIMESTAMPTZ);
CREATE TABLE IF NOT EXISTS raw.files (src VARCHAR, tbl VARCHAR, path VARCHAR, cache_path VARCHAR, bytes BIGINT,
    inode BIGINT, mtime_ns BIGINT, how VARCHAR);
CREATE TABLE IF NOT EXISTS raw.fields (src VARCHAR, tbl VARCHAR, name VARCHAR, type VARCHAR, sims VARCHAR[]);
CREATE TABLE IF NOT EXISTS raw.inputs (path VARCHAR, size BIGINT, mtime_ns BIGINT, kind VARCHAR);
CREATE TABLE IF NOT EXISTS raw.info (key VARCHAR, value VARCHAR);
"""


def recorded():
    """The catalog's record of what it holds: (info, files, inputs, sources),
    or None without a catalog, or one of another CATALOG_VERSION (one
    without raw.info is none an index made). Where it can't be read, which
    is no reason to make it again: Damaged where the files it reads aren't
    whole (damaged()), else store_host.DuckError, saying so where a lock
    outlasted the busy timeout."""
    if not catalog_path().exists():
        return None
    try:
        with connected() as conn:
            rows = lambda sql: store.results(conn, sql)  # noqa: E731
            if not rows("SELECT count(*) AS n FROM information_schema.tables WHERE table_catalog = 'lake' "
                        "AND table_schema = 'raw' AND table_name = 'info';")[0]["n"]:
                return None
            info = {r["key"]: r["value"] for r in rows("SELECT key, value FROM raw.info;")}
            if info.get("catalog_version") != str(CATALOG_VERSION):
                return None
            files = {(r["src"], r["tbl"]): r for r in rows(
                "SELECT src, tbl, path, cache_path, bytes, inode, mtime_ns, how FROM raw.files;")}
            ins = {r["path"]: (r["size"], r["mtime_ns"], r["kind"]) for r in rows("SELECT * FROM raw.inputs;")}
            srcs = {r["src"]: r for r in rows("SELECT src, verdicts FROM raw.sources;")}
    except store_host.DuckError as e:
        if locked_out(e):
            raise store_host.DuckError(f"the catalog's record can't be read: its metadata stayed locked past the "
                                       f"busy timeout ({e}); nothing is damaged: index again once the lock "
                                       "goes") from None
        bad = damaged()
        if bad:
            raise Damaged(bad) from None
        raise
    return info, files, ins, srcs


class Damaged(store_host.DuckError):
    """The catalog's tables whose files aren't whole, `bad` (damaged()'s),
    and how to repair them."""

    def __init__(self, bad):
        self.bad = bad
        super().__init__(f"the catalog's files aren't whole: {damage_text(bad)}; an index "
                         "(python3 hack/sim-db/simdb.py index) makes their tables again")


def damage_text(bad, most=3):
    """damaged()'s `bad` in words: each table, how many of its files and
    the first `most` of them."""
    return "; ".join(f"{s}.{t} ({len(w)} file{'s' * (len(w) > 1)}: {', '.join(w[:most])}"
                     f"{', ...' if len(w) > most else ''})" for (s, t), w in sorted(bad.items()))


def short(path, size):
    """Why the file at `path` isn't the `size` bytes the catalog says it
    is (gone, or a size of its own), or None: a stat alone, so the check
    of every file an index makes costs no reads of their contents."""
    try:
        n = os.stat(path).st_size
    except OSError as e:
        return f"{path} can't be read ({e.strerror or e})"
    return None if n == size else f"{path} is {n} bytes, the catalog says {size}"


def unsound(path):
    """Why the file at `path` isn't a whole Parquet file (it can't be read,
    or lacks Parquet's PAR1 at either end), or None."""
    try:
        with open(path, "rb") as f:
            n = os.fstat(f.fileno()).st_size
            if n < 12:
                return f"{path} is {n} bytes"
            head = f.read(4)
            f.seek(-4, os.SEEK_END)
            tail = f.read(4)
    except OSError as e:
        return f"{path} can't be read ({e.strerror or e})"
    return None if head == tail == b"PAR1" else f"{path} isn't Parquet (no PAR1 at both ends)"


def damaged():
    """The catalog's tables whose files at the latest snapshot aren't on
    disk as it says (short: gone, or not the size it gives them),
    {(schema, table): [why, a line each]}: what a crash left of an index
    that committed before its files were on disk (durably), every read of
    the table failing. store_host.DuckError where the metadata can't be
    read."""
    out = collections.defaultdict(list)
    try:
        with latest(), connected() as conn:
            tables = conn.execute("SELECT table_schema, table_name FROM information_schema.tables WHERE "
                                  "table_catalog = 'lake' AND table_type = 'BASE TABLE'").fetchall()
            files = conn.execute(" UNION ALL ".join(
                f"SELECT {q(s)}, {q(t)}, data_file, data_file_size_bytes, delete_file, delete_file_size_bytes "
                f"FROM ducklake_list_files('lake', {q(t)}, schema => {q(s)})" for s, t in tables)).fetchall() \
                if tables else []
    except engine.duckdb.Error as e:
        raise store_host.DuckError(str(e)) from None
    for s, t, f, fb, d, db in files:
        out[(s, t)] += [why for p, n in ((f, fb), (d, db)) if p is not None and (why := short(p, n))]
    return {k: v for k, v in out.items() if v}


def repair_sql(bad, have):
    """The transaction that lets go of the damaged tables `bad` (damaged()'s)
    for the index to make them again, from the cache and the metadata
    files, in the transaction after it; `have` the raw tables. A damaged
    table can't be read, so it is dropped, not deleted from, and the
    index's record forgets what it held: a sim table's files (raw.files'
    and raw.fields' rows of it: its cache files are new again; the runs
    and the rows go together, the rows being the runs'; with raw.files or
    raw.fields themselves, every sim table), the sources' verdicts for a
    verdict table, every metadata file (raw.inputs, so the index reads
    them all again and makes the main tables again too). raw.sources,
    files, fields, inputs, info, runs and scalars are made again empty
    (raw.info with its catalog_version alone), and the main tables, the
    metadata tables and the rest as the index makes them. With it, whether
    a main table went: the doc tables may be among them, so the index
    makes them whoever's docs it has (main's next index makes them
    again where they aren't main's)."""
    raw = {t for s, t in bad if s == "raw"}
    sims = {t for t in have if t not in META} | {"runs", "scalars"}
    if raw & {"files", "fields"}:
        raw |= sims | {"rows", "files", "fields"}
    if raw & {"runs", "rows"}:
        raw |= {"runs", "rows"}
    sql = ["BEGIN;", *(f"DROP TABLE main.{ident(t)};" for s, t in sorted(bad) if s == "main"),
           *(f"DROP TABLE raw.{ident(t)};" for t in sorted(raw & have)), BASE_SQL]
    for t, c in (("runs", store_host.RUN_COLS), ("scalars", store_host.SCALAR_COLS)):
        if t in raw:
            sql.append(f"CREATE TABLE raw.{t} ({', '.join(f'{ident(n)} {ty}' for n, ty in c.items())});")
    if "info" in raw:
        sql.append(f"INSERT INTO raw.info VALUES ('catalog_version', {q(str(CATALOG_VERSION))});")
    if (forget := sorted(raw & sims)) and "files" not in raw:
        sql.append(f"DELETE FROM raw.files WHERE tbl IN ({', '.join(q(t) for t in forget)});")
        fields = [*forget, *(["rows"] if "rows" in raw else [])]
        sql.append(f"DELETE FROM raw.fields WHERE tbl IN ({', '.join(q(t) for t in fields)});")
    if raw & set(VERDICT_TABLES) and "sources" not in raw:
        sql.append("UPDATE raw.sources SET verdicts = NULL;")
    if "inputs" not in raw:
        sql.append("DELETE FROM raw.inputs;")
    sql.append("COMMIT;")
    return "\n".join(sql), any(s == "main" for s, _ in bad)


def repair(say):
    """Lets go of the catalog's damaged tables (damaged(), repair_sql),
    saying which, for the index to make them again: their names, and
    whether a main table went."""
    bad = damaged()
    if not bad:
        return [], False
    say("index", f"index: damaged files, their tables made again: {damage_text(bad)}")
    sql, docs = repair_sql(bad, set(lake_columns()))
    written(sql, say, "the repair")
    return sorted(f"{s}.{t}" for s, t in bad), docs


def look(rec, own=True):
    """What an index over the catalog's record `rec` (recorded()'s) finds
    to do: the cache's sources and the metadata files as they are, the
    verdicts' version, the sim tables' files gone, changed and new, the
    metadata files changed, the sources lacking verdicts of the version
    (none where the verdicts this process makes aren't the catalog's:
    `own`, owns') and those whose runs to read again. A changed or new file
    that isn't a whole Parquet file (unsound: a crash's) waits, {key: why}
    in `broken`, until its source is run or fetched again."""
    _, have, seen, done_srcs = rec
    cache = scan_cache()
    ins = inputs()
    version = verdict.derived_version()
    now = {(s, t): f for s, c in cache.items() for t, f in c["files"].items()}
    same = lambda a, b: (a["inode"], a["bytes"], a["mtime_ns"]) == (b["inode"], b["bytes"], b["mtime_ns"])  # noqa: E731
    broken = {key: why for key, f in now.items() if not (key in have and same(have[key], f))
              and (why := unsound(f["path"]))}
    changed = [key for key, f in now.items() if key in have and not same(have[key], f) and key not in broken]
    new = [key for key in now if key not in have and key not in broken]
    return {"cache": cache, "ins": ins, "version": version, "gone": [key for key in have if key not in now],
            "changed": changed, "new": new, "broken": broken,
            "ins_changed": {p for p, v in ins.items() if seen.get(p) != v} | {p for p in seen if p not in ins},
            "need_verdicts": sorted(s for s in cache if done_srcs.get(s, {}).get("verdicts") != version) if own else [],
            "runs_redo": sorted({s for s, t in [*changed, *new] if t == "runs"})}


def state():
    """The catalog's catalog_info, and whether an index would find nothing
    to do (`current`: this checkout's private copy too, where it makes
    one); None without a catalog, or one of another CATALOG_VERSION."""
    with latest():
        rec = recorded()
        if rec is None:
            return None
        info = rec[0]
        mine = owns(info)
        x = look(rec, mine["verdicts"])
        current = not any(x[k] for k in ("gone", "changed", "new", "ins_changed", "need_verdicts"))
        current = current and (info.get("verdict_version") == x["version"] or not mine["verdicts"])
        if current and mine["scoring"]:
            # Where an index would refuse (refused_scoring), not current.
            if refused_scoring():
                current = False
            else:
                _, sv = lake_scoring(lake_columns())
                current = not sv or info.get("scoring_version") == sv and not info.get("scoring_behind")
        current = current and not docs_of(info)["moved"]
        if current and not mine["verdicts"]:
            current = private_current(x["cache"])
    return {"info": info, "current": current}


def snapshot(lake=None):
    """The latest snapshot of the catalog at `lake` (lake_root() by
    default), {"id": its snapshot_id, "at": its time as iso writes it}:
    every index that changes the catalog (its sources, metadata, verdicts
    or scoring objects) moves it, whichever process runs the index, and
    one with nothing to do doesn't. It is one row of the SQLite metadata,
    read through the sqlite extension, attached read-only for that read
    alone, on one in-memory DuckDB instance this process keeps (cheap
    enough for every request): the SQLite the lake's own connections use,
    since a second SQLite in the process (stdlib's sqlite3) lets go of
    their file locks when it closes the file, and in WAL takes itself for
    the file's last connection and checkpoints and removes the -wal under
    them. None without a catalog, and while the metadata stays busy past
    SNAPSHOT_BUSY_S (a writer's commit, while its journal is rollback's:
    wal) or can't be read: callers keep the last one they read."""
    path = engine.catalog_file(lake_root() if lake is None else lake)
    if not path.is_file():
        return None
    with SNAPSHOTS["lock"]:
        try:
            if SNAPSHOTS.get("pid") != os.getpid():
                SNAPSHOTS.update(pid=os.getpid(), conn=engine.connect())
            conn = SNAPSHOTS["conn"]
            conn.execute(f"ATTACH {q(str(path.resolve()))} AS lake_snapshot (TYPE sqlite, READ_ONLY, "
                         f"BUSY_TIMEOUT {max(1, round(SNAPSHOT_BUSY_S * 1000))})")
            try:
                rows = conn.execute("SELECT snapshot_id, snapshot_time FROM lake_snapshot.ducklake_snapshot "
                                    "ORDER BY snapshot_id DESC LIMIT 1").fetchall()
            finally:
                conn.execute("DETACH lake_snapshot")
        except (engine.duckdb.Error, engine.PinError):
            return None
    if not rows:
        return None
    n, at = rows[0]
    try:
        at = iso(datetime.datetime.fromisoformat(at).timestamp())
    except (TypeError, ValueError):
        pass
    return {"id": n, "at": at}


def availability(exp=None):
    """The catalog's availability (each job's tables: local, on S3 or
    expired, their source and bytes), of experiment `exp`'s jobs alone
    when given, as an engine.Result."""
    sql = "SELECT * FROM availability ORDER BY k, tbl"
    if exp is not None:
        sql = ("SELECT a.* FROM availability a SEMI JOIN (SELECT k FROM experiment_jobs WHERE exp_id = $exp) e "
               "USING (k) ORDER BY k, tbl")
    with connected() as conn:
        try:
            return engine.run(conn, sql, {"exp": exp} if exp is not None else None)
        except engine.QueryError as e:
            raise store_host.DuckError(str(e)) from None


def wipe():
    """Removes the catalog, for a CATALOG_VERSION it wasn't made under."""
    for p in (catalog_path(), catalog_path().with_name(catalog_path().name + "-wal"),
              catalog_path().with_name(catalog_path().name + "-shm"), skipped_path()):
        p.unlink(missing_ok=True)
    shutil.rmtree(data_path(), ignore_errors=True)


def schemas(paths):
    """The Parquet files' columns, {path: {name: DuckDB type}}."""
    out = collections.defaultdict(dict)
    paths = list(paths)
    for i in range(0, len(paths), 500):
        part = paths[i:i + 500]
        for r in duck(f"SELECT file_name AS f, name, duckdb_type AS t FROM parquet_schema("
                      f"{verdict.plist(part)}) WHERE duckdb_type IS NOT NULL ORDER BY column_id;"):
            out[r["f"]][r["name"]] = r["t"]
    return out


def lake_columns():
    """The raw tables' columns, {table: {name: type}}."""
    out = collections.defaultdict(dict)
    for r in lake("SELECT table_name AS t, column_name AS c, data_type AS ty FROM information_schema.columns "
                  "WHERE table_catalog = 'lake' AND table_schema = 'raw' ORDER BY ordinal_position;"):
        out[r["t"]][r["c"]] = r["ty"]
    return out


def link(cache_file, tbl, src, inode):
    """A hard link of a cache file in the lake's data dir (a copy where the
    file systems differ), fsynced before the next commit (LINKED), under a
    name no file there has (unused)."""
    d = data_path() / "linked" / tbl
    d.mkdir(parents=True, exist_ok=True)
    dest = unused(d / f"{src.replace('/', '~')}.{inode}.parquet")
    try:
        os.link(cache_file, dest)
    except OSError:
        shutil.copyfile(cache_file, dest)
    LINKED.add(str(dest))
    return dest


def unused(path):
    """`path`, or the first of its name with .1, .2, ... before its suffix
    that no file has: a file the lake registered goes when the snapshots
    reading it do (ducklake_cleanup_old_files), so a name it had (a table
    made again: repair_sql; a cache file changed in place) is never
    registered again."""
    n, p = 0, path
    while p.exists():
        n += 1
        p = path.with_name(f"{path.stem}.{n}{path.suffix}")
    return p


def json_type(t):
    """A row field's DuckDB type from json_group_structure's, or None while
    only nulls were seen."""
    if isinstance(t, list):
        inner = t[0] if t else "NULL"
        if isinstance(inner, str) and inner in ("UBIGINT", "BIGINT", "HUGEINT", "UHUGEINT", "DOUBLE", "NULL"):
            return "DOUBLE[]"
        return "VARCHAR"
    if isinstance(t, dict):
        return "VARCHAR"
    if t in ("UBIGINT", "BIGINT", "HUGEINT", "UHUGEINT", "DOUBLE"):
        return "DOUBLE"
    if t == "BOOLEAN":
        return "BOOLEAN"
    if t == "NULL":
        return None
    return "VARCHAR"


@dataclasses.dataclass
class Progress:
    """A step of an index or a fetch: its kind (the module docs), the line
    the CLI prints, and how far it is (`done` of `total`, where counted)."""
    kind: str
    message: str
    done: int = 0
    total: int = 0


@dataclasses.dataclass
class Indexed:
    """What an index did: whether it changed the catalog (only its doc
    tables, `docs`, or its scoring objects, `scoring`, or both), and
    whether it left the doc tables as main's, its own docs not
    (`docs_kept`: docs_of), and the verdicts and the scoring objects
    (`verdicts_kept`, `scoring_kept`: owns); the cache sources whose files
    it added, replaced or let go, and how many files each way; the sources
    it judged for the catalog (their verdicts made, or found made), and
    those whose verdicts failed, {src: why} (they wait for the next
    index), and of the sources it judged, for the catalog or for this
    checkout's private copy (made_private), the runs the verdict failed
    on, {src: {k: why}} (`unjudged`: verdict.derive's, its progress naming
    them), which have no verdict and which no later index names, their
    sources judged (a quiet index's caller says them: unjudged_lines); why
    it skipped compacting (the catalog's lock refused it: the next index
    compacts), or None; the tables whose damaged files it made again
    (repair), "schema.table"; whether it made this checkout's private copy
    of its own verdicts again (`private`: made_private)."""
    changed: bool = False
    sources: list = dataclasses.field(default_factory=list)
    judged: list = dataclasses.field(default_factory=list)
    failed: dict = dataclasses.field(default_factory=dict)
    unjudged: dict = dataclasses.field(default_factory=dict)
    new: int = 0
    replaced: int = 0
    gone: int = 0
    scoring: bool = False
    docs: bool = False
    docs_kept: bool = False
    verdicts_kept: bool = False
    scoring_kept: bool = False
    elapsed_s: float = 0.0
    compact_skipped: str = None
    repaired: list = dataclasses.field(default_factory=list)
    private: bool = False


@dataclasses.dataclass
class Fetched:
    """What a fetch did: the flushes it pulled, those gone from S3 (to
    regenerate), and what S3 charged for its pulls (their `ledger_lines`
    lines of target/sim-farm/s3.jsonl, priced as farm.py prices them)."""
    exp: str
    s3_usd: float = 0.0
    ledger_lines: int = 0
    pulled: list = dataclasses.field(default_factory=list)
    gone: list = dataclasses.field(default_factory=list)


def unjudged_lines(got, held=False):
    """The lines saying index `got`'s (an Indexed, or None) runs the verdict
    failed on (its unjudged), which no later index names: each source's
    (verdict.unjudged_text: how many, the first few with their errors), or
    with `held` (a held use's private catalog, the controller bench's,
    whose run keys name its cells and seeds) their count alone
    (verdict.unjudged_total_text); empty where it found none. A quiet
    index's caller prints them on stderr (simdb.py index --quiet,
    simlab.suite's index_catalog, the bench's ledger.index); a progress
    hears each source's as derive judges it."""
    runs = (got.unjudged if got is not None else None) or {}
    if not runs:
        return []
    if held:
        return [verdict.unjudged_total_text(runs)]
    return [verdict.unjudged_text(src, r) for src, r in sorted(runs.items())]


def sayer(progress):
    """say(kind, message, done=0, total=0): a Progress to `progress`, if
    any."""
    def say(kind, message, done=0, total=0):
        if progress is not None:
            progress(Progress(kind, message, done, total))
    return say


def index(workers=None, progress=None, wait=True, held_use=False):
    """Brings the catalog up to date (the module docs); returns what it did,
    or None when `wait` is false and another index holds the lock. With
    `held_use` (a held use's private catalog, the controller bench's, whose
    job keys and sources could name its cells and seeds) its warnings say
    counts alone (warn_branch_ids, warn_not_ran)."""
    say = sayer(progress)
    t0 = time.monotonic()
    took = lambda: time.monotonic() - t0  # noqa: E731
    lake_root().mkdir(parents=True, exist_ok=True)
    with latest(), store_host.locked(lake_root() / "index.lock", block=wait) as mine:
        if not mine:
            say("index", "another index holds lake/index.lock")
            return None
        extensions()
        # A copy of another lake's catalog, before anything reads it (the
        # scoring check's record, a repair) or changes it.
        conn = engine.connect()
        try:
            engine.home(conn, lake_root())
        except engine.DataPathError as e:
            sys.exit(f"index: {e}")
        finally:
            conn.close()
        if why := refused_scoring():
            # Before anything changes the catalog (a repair, a catalog of
            # another CATALOG_VERSION wiped): refused where this checkout
            # would make its scoring objects, as it would make those of a
            # catalog it can't read or holds none of.
            try:
                held = recorded()
            except store_host.DuckError:
                held = None
            if owns(held[0] if held else {})["scoring"]:
                raise refusal(why)
        repaired, main_gone = repair(say) if catalog_path().exists() else ([], False)
        rec = recorded()
        fresh = rec is None
        if rec is None:
            if catalog_path().exists():
                say("index", f"the catalog isn't CATALOG_VERSION {CATALOG_VERSION}'s: making it again")
            wipe()
            data_path().mkdir(parents=True, exist_ok=True)
            # A cache source's runs and scalars hold the store's columns,
            # and an older one may lack some.
            own = [f"CREATE TABLE raw.{t} ({', '.join(f'{ident(n)} {ty}' for n, ty in c.items())});"
                   for t, c in (("runs", store_host.RUN_COLS), ("scalars", store_host.SCALAR_COLS))]
            lake(BASE_SQL + "\n".join(own), write=True, out=None)
            rec = ({}, {}, {}, {})
        wal()
        info, have, seen, done_srcs = rec
        mine = owns(info)
        x = look(rec, mine["verdicts"])
        cache, ins, version = x["cache"], x["ins"], x["version"]
        gone, changed, new, ins_changed = x["gone"], x["changed"], x["new"], x["ins_changed"]
        need_verdicts = x["need_verdicts"]
        docs = docs_of(info) | {"info": info, "fresh": fresh or main_gone}
        kept = not docs["own"] and docs["version"] != info.get("docs_version")
        held = {"verdicts_kept": not mine["verdicts"], "scoring_kept": not mine["scoring"]}
        if x["broken"]:
            say("index", f"index: {len(x['broken'])} cache files aren't whole, left out until their sources are run "
                f"or fetched again: {', '.join(list(x['broken'].values())[:3])}")
        for line in kept_lines(mine):
            say("index", line)
        if not (gone or changed or new or ins_changed or need_verdicts) and (
                info.get("verdict_version") == version or not mine["verdicts"]) and (
                info.get("main_version") == main_version()):
            cols = lake_columns()
            scoring, sv = lake_scoring(cols) if mine["scoring"] else ([], None)
            moved = ({"scoring_version": sv} if sv and (info.get("scoring_version") != sv or info.get("scoring_behind"))
                     else {})
            # The doc tables go with the scoring objects (scoring_docs), as
            # this process's docs only where they are main's.
            remade = docs["own"] and (docs["moved"] or bool(moved))
            if remade:
                moved |= {k: v for k, v in (("docs_version", docs["version"]), ("docs_main", docs["main"])) if v}
            if kept:
                say("index", docs_kept(docs))
            private, unjudged = (False, {}) if mine["verdicts"] else made_private(cache, workers, say)
            if not moved:
                skipped = owed(say)
                say("done", f"the catalog is up to date ({took():.1f} s)")
                return Indexed(unjudged=unjudged, docs_kept=kept, elapsed_s=took(), compact_skipped=skipped,
                               private=private, **held)
            # Only the docs or the scoring objects changed: the doc tables,
            # the scoring objects where theirs did, and the versions, alone;
            # the events counted again where an index left the doc tables
            # behind the data.
            gone_keys = [*moved, *(["docs_behind"] if remade else []),
                         *(["scoring_behind"] if "scoring_version" in moved else [])]
            # The columns as the views take them (counted), the skipped
            # sims' names left out.
            cols, hidden = counted(cols, skipped_names(fields_held()))
            if "scoring_version" in moved:
                scoring, _ = lake_scoring(cols)
            with scratch() as tmp:
                written("\n".join(["BEGIN;", *(catalogs_sql(cols, tmp, recount=bool(info.get("docs_behind")))
                                               + rows_views_sql(cols, hidden) if remade else []),
                                   *(scoring if "scoring_version" in moved else []),
                                   f"DELETE FROM raw.info WHERE key IN ({', '.join(q(k) for k in gone_keys)});",
                                   "INSERT INTO raw.info VALUES "
                                   + ", ".join(f"({q(k)}, {q(v)})" for k, v in moved.items()) + ";", "COMMIT;"]),
                        say, "the docs")
            warn_undocumented()
            skipped = owed(say)
            what = " and ".join(w for w, on in (("the scoring macros", "scoring_version" in moved), ("the docs", remade))
                                if on)
            say("done", f"index: {what} made again ({', '.join(f'{k} {v}' for k, v in moved.items())}; "
                f"{took():.1f} s)")
            return Indexed(changed=True, unjudged=unjudged, scoring="scoring_version" in moved, docs=remade,
                           docs_kept=kept, elapsed_s=took(), compact_skipped=skipped, private=private, **held)
        say("scan", f"index: {len(new)} new files, {len(changed)} changed, {len(gone)} gone; "
            f"{len(ins_changed)} metadata files changed; verdicts for {len(need_verdicts)} sources")
        kept = not docs["own"] and not docs["fresh"]
        if not docs["own"]:
            say("index", docs_kept(docs) if kept else
                f"index: the doc tables made from this checkout's docs (docs_version {docs['version']}), which "
                f"aren't main's: {'there were none to keep' if fresh else 'they were damaged'}")
        derived = verdict.derive(need_verdicts, workers, lambda m, done, total: say("derive", m, done, total))
        failed = derived.failed
        # Each source's verdicts, as raw.sources records them: of this
        # version, or the catalog's where they aren't this process's.
        judged = ({s: None if s in failed else version for s in cache} if mine["verdicts"]
                  else {s: done_srcs.get(s, {}).get("verdicts") for s in cache})
        with scratch() as tmp:
            kind_of = {p: v[2] for p, v in seen.items()} | {p: v[2] for p, v in ins.items()}
            sql = build(cache, have, gone, changed, new, x["runs_redo"], ins, ins_changed, kind_of,
                        [s for s in need_verdicts if s not in failed], version, tmp, docs, judged, mine)
            say("write", f"index: writing ({took():.0f} s in)")
            try:
                written(sql, say, "the transaction")
            except store_host.DuckError as e:
                # The transaction rolled back: the catalog is as it was. The
                # SQL and the files it read stay in lake/failed/.
                failed_dir = lake_root() / "failed"
                shutil.rmtree(failed_dir, ignore_errors=True)
                shutil.copytree(tmp, failed_dir)
                (failed_dir / "index.sql").write_text(sql.replace(str(tmp), str(failed_dir)))
                sys.exit(f"index: {e}\n(the SQL: {failed_dir / 'index.sql'}; the catalog is as it was)")
        try:
            retried(null_stats, say, "the statistics' NULLs")
        except store_host.DuckError as e:
            # Compacting marks them too, or the next index's.
            if not locked_out(e):
                raise
        warn_undocumented()
        warn_branch_ids(held_use)
        warn_not_ran(held_use)
        say("write", f"index: compacting ({took():.0f} s in)")
        skipped = compacted(say)
        private, unjudged = (False, {}) if mine["verdicts"] else made_private(cache, workers, say)
        say("done", f"index: done in {took():.0f} s")
        return Indexed(changed=True, sources=sorted({s for s, _ in [*new, *changed, *gone]}), judged=derived.judged,
                       failed=failed, unjudged={**derived.unjudged, **unjudged}, new=len(new), replaced=len(changed),
                       gone=len(gone), docs_kept=kept, elapsed_s=took(), compact_skipped=skipped, repaired=repaired,
                       private=private, **held)


def build(cache, have, gone, changed, new, runs_redo, ins, ins_changed, kind_of, need_verdicts, version, tmp, docs,
          judged, own=None):
    """The index's one transaction, as SQL; `docs` main_sql's, `judged`
    sources_sql's, and `own` owns' (None: both this process's). The
    verdicts it writes are of `version`, those of `need_verdicts`, where
    the verdicts it makes are the catalog's."""
    own = own or {"verdicts": True, "scoring": True}
    cols = lake_columns()
    pre, sql = [], ["BEGIN;"]
    # The store's runs columns, which the jobs table reads, before any file
    # holds the ones the store gained.
    for n, ty in store_host.RUN_COLS.items():
        if "runs" in cols and n not in cols["runs"]:
            sql.append(f"ALTER TABLE raw.runs ADD COLUMN {ident(n)} {ty};")
            cols["runs"][n] = ty
    drop = sorted({*gone, *changed})
    # A source's tables leave first: its files gone or changed.
    by_tbl = collections.defaultdict(list)
    for s, t in drop:
        by_tbl[t].append(s)
    for t, srcs in sorted(by_tbl.items()):
        lst = ", ".join(q(s) for s in srcs)
        if t in cols:
            sql.append(f"DELETE FROM raw.{ident(t)} WHERE src IN ({lst});")
        # The rows are the runs', and so are their fields.
        if t == "runs" and "rows" in cols:
            sql.append(f"DELETE FROM raw.rows WHERE src IN ({lst});")
        sql.append(f"DELETE FROM raw.fields WHERE tbl = {q('rows' if t == 'runs' else t)} AND src IN ({lst});")
    if drop:
        sql.append("DELETE FROM raw.files WHERE (src, tbl) IN (" + ", ".join(f"({q(s)}, {q(t)})" for s, t in drop)
                   + ");")
    # The sim tables' files, linked where their types are the lake's.
    add = sorted({*changed, *new})
    types = schemas([cache[s]["files"][t]["path"] for s, t in add])
    files_rows, fields_rows = [], []
    sims = sims_of(cache, add)
    # A column new to the lake takes the type most of the new files give
    # it; the files giving another are cast.
    votes = collections.defaultdict(collections.Counter)
    for s, t in add:
        for n, ty in types.get(cache[s]["files"][t]["path"], {}).items():
            if n not in cols.get(t, {}):
                votes[(t, n)][ty] += 1
    for s, t in add:
        f = cache[s]["files"][t]
        have_cols = types.get(f["path"], {})
        if not have_cols:
            continue
        table = cols.setdefault(t, {})
        new_cols = {n: votes[(t, n)].most_common(1)[0][0] for n in have_cols if n not in table}
        if not table:
            first = {"k": "VARCHAR", "src": "VARCHAR", **new_cols}
            sql.append(f"CREATE TABLE raw.{ident(t)} ({', '.join(f'{ident(n)} {ty}' for n, ty in first.items())});")
            table.update(first)
        for n, ty in new_cols.items():
            if n not in table:
                sql.append(f"ALTER TABLE raw.{ident(t)} ADD COLUMN {ident(n)} {ty};")
                table[n] = ty
        if all(table[n] == ty for n, ty in have_cols.items()):
            dest = link(f["path"], t, s, f["inode"])
            how = "linked"
        else:
            # Written beside the links, cast, before the transaction, and
            # registered as the links are.
            dest = unused(data_path() / "converted" / t / f"{s.replace('/', '~')}.{f['inode']}.parquet")
            dest.parent.mkdir(parents=True, exist_ok=True)
            casts = ", ".join(f"TRY_CAST({ident(n)} AS {table[n]}) AS {ident(n)}" for n in have_cols)
            pre.append(f"COPY (SELECT {casts} FROM read_parquet({q(f['path'])})) TO {q(str(dest))} "
                       "(FORMAT parquet, COMPRESSION zstd);")
            how = "converted"
        sql.append(f"CALL ducklake_add_data_files('lake', {q(t)}, {q(str(dest))}, schema => 'raw', "
                   "allow_missing => true);")
        files_rows.append({"src": s, "tbl": t, "path": str(dest), "cache_path": f["path"],
                           "bytes": f["bytes"], "inode": f["inode"], "mtime_ns": f["mtime_ns"], "how": how})
        if t != "runs":
            fields_rows += [{"src": s, "tbl": t, "name": n, "type": ty, "sims": sims.get(s, [])}
                            for n, ty in have_cols.items() if n not in ("k", "src")]
    if files_rows:
        sql.append(f"INSERT INTO raw.files BY NAME SELECT * FROM {read_jsonl(jsonl(tmp / 'files.jsonl', files_rows), FILE_COLS)};")
    new_fields = []
    if fields_rows:
        new_fields.append(read_jsonl(jsonl(tmp / "fields.jsonl", fields_rows), FIELD_COLS))
        sql.append(f"INSERT INTO raw.fields BY NAME SELECT * FROM {new_fields[-1]};")
    rows, row_fields = rows_sql(runs_redo, cache, cols, tmp)
    sql += rows
    new_fields += [row_fields] if row_fields else []
    # What raw.fields holds once the transaction commits, for the names only
    # skipped sims' runs hold: its records but those the transaction
    # deletes, and those it inserts.
    gone_fields = [{"src": s, "tbl": "rows" if t == "runs" else t} for s, t in drop]
    held = fields_held(
        add=" UNION ALL BY NAME ".join(f"SELECT * FROM {r}" for r in new_fields) or None,
        gone=read_jsonl(jsonl(tmp / "fields_gone.jsonl", gone_fields), {"src": "VARCHAR", "tbl": "VARCHAR"})
        if gone_fields else None)
    if own["verdicts"]:
        sql += verdicts_sql(need_verdicts, cache, cols, version)
    meta, parsed = metadata_sql(ins, ins_changed, kind_of, cols, tmp)
    sql += meta
    sql += sources_sql(cache, judged, tmp)
    for t in VERDICT_TABLES:
        if t in cols:
            sql.append(f"DELETE FROM raw.{t} WHERE src NOT IN (SELECT src FROM raw.sources);")
    sql.append("DELETE FROM raw.inputs;")
    sql.append("INSERT INTO raw.inputs BY NAME SELECT * FROM " + read_jsonl(
        jsonl(tmp / "inputs.jsonl", [{"path": p, "size": a, "mtime_ns": b, "kind": c} for p, (a, b, c) in ins.items()]),
        {"path": "VARCHAR", "size": "BIGINT", "mtime_ns": "BIGINT", "kind": "VARCHAR"}) + ";")
    shown, hidden = counted(cols, skipped_names(held))
    sql += main_sql(shown, version, tmp, ins, parsed, docs, run_commits(cache, add, types), own, hidden)
    sql.append("COMMIT;")
    return "\n".join([*pre, *sql])


def null_stats():
    """Marks every column of the lake's tables as holding NULLs in its
    table-wide statistics, in the SQLite catalog itself (DuckLake, attached,
    keeps it locked). The pinned DuckLake build doesn't mark a column a
    registered file lacks (allow_missing) as holding NULLs, and the
    optimizer folds `IS NULL` and coalesce() on the column by those
    statistics: the file's rows read NULL there, yet `x IS NULL` is false.
    The table-wide flag only loses that folding; the files' own statistics,
    which prune them, are right. A reader between the index's commit and
    this sees the folding for that moment."""
    store.execute(f"LOAD sqlite; ATTACH {q(str(catalog_path()))} AS lake_meta (TYPE sqlite, "
                  f"BUSY_TIMEOUT {engine.busy_ms()});\n"
                  "UPDATE lake_meta.ducklake_table_column_stats SET contains_null = 1 WHERE contains_null = 0;",
                  out=None)


FILE_COLS = {"src": "VARCHAR", "tbl": "VARCHAR", "path": "VARCHAR", "cache_path": "VARCHAR", "bytes": "BIGINT",
             "inode": "BIGINT", "mtime_ns": "BIGINT", "how": "VARCHAR"}
FIELD_COLS = {"src": "VARCHAR", "tbl": "VARCHAR", "name": "VARCHAR", "type": "VARCHAR", "sims": "VARCHAR[]"}


def sims_of(cache, keys):
    """The sims (normalized) of each source among `keys`' runs."""
    srcs = sorted({s for s, _ in keys if "runs" in cache.get(s, {}).get("files", {})})
    out = {}
    for i in range(0, len(srcs), 500):
        part = [cache[s]["files"]["runs"]["path"] for s in srcs[i:i + 500]]
        for r in duck(f"SELECT src, list(DISTINCT sim ORDER BY sim) AS sims FROM read_parquet("
                      f"{verdict.plist(part)}, union_by_name=true) GROUP BY src;"):
            out[r["src"]] = sorted({SIMS.get(x, x) for x in r["sims"] if x})
    return out


def run_commits(cache, keys, types):
    """The commits the runs among `keys` name (their sources' runs files
    with a commit column, by `types`, schemas' of them)."""
    paths = [cache[s]["files"][t]["path"] for s, t in keys if t == "runs"]
    paths = [p for p in paths if "commit" in types.get(p, {})]
    out = set()
    for i in range(0, len(paths), 500):
        out |= {r["c"] for r in duck(f"SELECT DISTINCT commit AS c FROM read_parquet("
                                     f"{verdict.plist(paths[i:i + 500])}, union_by_name=true) "
                                     "WHERE commit IS NOT NULL;")}
    return out


def rows_sql(srcs, cache, cols, tmp):
    """raw.rows from the sources' runs: a column a row field, of the type its
    values have (numbers DOUBLE, lists of them DOUBLE[], strings VARCHAR),
    the columns growing with the fields later rows hold; and raw.fields'
    record of each source's fields, the sims (normalized) whose rows hold
    it, which it returns too, as a relation (None without)."""
    srcs = [s for s in srcs if "runs" in cache.get(s, {}).get("files", {})]
    if not srcs:
        return [], None
    paths = [cache[s]["files"]["runs"]["path"] for s in srcs]
    struct = {}
    for i in range(0, len(paths), 200):
        got = duck(f"SELECT json_group_structure(row_json::JSON) AS s FROM read_parquet("
                   f"{verdict.plist(paths[i:i + 200])}, union_by_name=true) WHERE row_json IS NOT NULL;")
        s = got[0]["s"] if got else None
        if isinstance(s, str):
            try:
                s = json.loads(s)
            except ValueError:
                s = None
        for n, t in (s if isinstance(s, dict) else {}).items():
            ty = json_type(t)
            if ty and n not in ("k", "src") and NAME.match(n):
                struct.setdefault(n, ty)
    out = []
    table = cols.setdefault("rows", {})
    if not table:
        out.append("CREATE TABLE raw.rows (k VARCHAR, src VARCHAR);")
        table.update({"k": "VARCHAR", "src": "VARCHAR"})
    for n, ty in sorted(struct.items()):
        if n not in table:
            out.append(f"ALTER TABLE raw.rows ADD COLUMN {ident(n)} {ty};")
            table[n] = ty
    fields = {n: ty for n, ty in table.items() if n not in ("k", "src")}
    if not fields:
        return out, None
    shape = q(json.dumps({n: ty for n, ty in fields.items()}))
    lst = ", ".join(q(s) for s in srcs)
    # A flush holding one job twice holds its row twice: one is the job's.
    out.append(f"INSERT INTO raw.rows BY NAME SELECT k, src, unnest(json_transform(row_json, {shape})) "
               f"FROM raw.runs WHERE src IN ({lst}) {ONE_COPY};")
    recs = []
    for i in range(0, len(paths), 200):
        for r in duck(f"SELECT src, name, list(DISTINCT sim) FILTER (WHERE sim IS NOT NULL) AS sims FROM ("
                      f"SELECT src, sim, unnest(json_keys(row_json)) AS name FROM read_parquet("
                      f"{verdict.plist(paths[i:i + 200])}, union_by_name=true)) GROUP BY ALL;"):
            recs.append({"src": r["src"], "tbl": "rows", "name": r["name"], "type": None,
                         "sims": sorted({SIMS.get(x, x) for x in r["sims"] or []})})
    rel = read_jsonl(jsonl(tmp / "row_fields.jsonl", recs), FIELD_COLS) if recs else None
    if rel:
        out.append(f"INSERT INTO raw.fields BY NAME SELECT * FROM {rel};")
    out.append(f"UPDATE raw.fields f SET type = c.data_type FROM information_schema.columns c "
               f"WHERE f.tbl = 'rows' AND f.type IS NULL AND c.table_catalog = 'lake' AND c.table_schema = 'raw' "
               f"AND c.table_name = 'rows' AND c.column_name = f.name;")
    return out, rel


def verdicts_sql(srcs, cache, cols, version):
    """The verdict tables of `srcs` under `version`, from verdict.derive's
    files; versions but the current and the one before leave."""
    out = []
    tables = {**{t: dict(c) for t, c in verdict.DERIVED.items()}, "verdicts": dict(verdict.VERDICT_COLS)}
    for t, base in tables.items():
        files = [str(verdict.derived_dir(t) / (s.replace("/", "~") + ".parquet")) for s in srcs]
        files = [f for f in files if Path(f).exists()]
        have_cols = dict(base)
        if files:
            for f, c in schemas(files).items():
                for n, ty in c.items():
                    if n != "v":
                        have_cols.setdefault(n, ty)
        table = cols.setdefault(t, {})
        if not table:
            first = {**have_cols, "verdict_version": "VARCHAR"}
            out.append(f"CREATE TABLE raw.{t} ({', '.join(f'{ident(n)} {ty}' for n, ty in first.items())});")
            table.update(first)
        for n, ty in have_cols.items():
            if n not in table:
                out.append(f"ALTER TABLE raw.{t} ADD COLUMN {ident(n)} {ty};")
                table[n] = ty
        if srcs:
            out.append(f"DELETE FROM raw.{t} WHERE verdict_version = {q(version)} AND src IN "
                       f"({', '.join(q(s) for s in srcs)});")
        if files:
            out.append(f"INSERT INTO raw.{t} BY NAME SELECT COLUMNS(lambda c: c <> 'v'), {q(version)} AS verdict_version "
                       f"FROM read_parquet({verdict.plist(files)}, union_by_name=true, hive_partitioning=false);")
        out.append(f"DELETE FROM raw.{t} WHERE verdict_version NOT IN (SELECT {q(version)} UNION ALL "
                   f"SELECT value FROM raw.info WHERE key = 'verdict_version');")
    return out


def metadata_sql(ins, changed, kind_of, cols, tmp):
    """The farm's and the suite's metadata, from the files that `changed`
    (`kind_of` their kinds, theirs before too): the SQL, and the farm index
    lines it parsed."""
    out, parsed = [], []
    kinds = collections.defaultdict(list)
    for p, (_, _, kind) in ins.items():
        kinds[kind].append(p)
    moved = {kind_of.get(p) for p in changed}

    def table(name, spec):
        """Makes raw.`name`, or adds the columns of `spec` it lacks:
        whether it did either."""
        made = name not in cols
        if made:
            out.append(f"CREATE TABLE raw.{name} ({', '.join(f'{ident(n)} {ty}' for n, ty in spec.items())});")
            cols[name] = dict(spec)
        added = [n for n in spec if n not in cols[name]]
        for n in added:
            out.append(f"ALTER TABLE raw.{name} ADD COLUMN {ident(n)} {spec[n]};")
            cols[name][n] = spec[n]
        return made or bool(added)

    table("farm_index", FARM_INDEX_COLS)
    redo = sorted(p for p in changed if kind_of.get(p) == "farm_index")
    if redo:
        out.append(f"DELETE FROM raw.farm_index WHERE path IN ({', '.join(q(p) for p in redo)});")
        parsed = [r for p in redo if p in ins for r in load_index(p)]
        if parsed:
            out.append(f"INSERT INTO raw.farm_index BY NAME SELECT * FROM "
                       f"{read_jsonl(jsonl(tmp / 'farm_index.jsonl', parsed), FARM_INDEX_COLS)};")
    table("tier_cells", TIER_COLS)
    out.append("DELETE FROM raw.tier_cells;")
    if tiers := tier_cells():
        out.append(f"INSERT INTO raw.tier_cells BY NAME SELECT * FROM "
                   f"{read_jsonl(jsonl(tmp / 'tier_cells.jsonl', tiers), TIER_COLS)};")
    whole = {"suite_index": ("suite_runs", "suite_cells"), "matrices": ("matrices",), "costs": ("costs",),
             "s3": ("s3_ledger",), "bin_hashes": ("bin_hashes",)}
    specs = {"suite_runs": SUITE_RUN_COLS, "suite_cells": SUITE_CELL_COLS, "matrices": MATRIX_COLS,
             "costs": COST_COLS, "s3_ledger": S3_COLS, "bin_hashes": {"name": "VARCHAR", "sha256": "VARCHAR"}}
    for kind, names in whole.items():
        # A table that gained a column is filled again: its rows would
        # hold the column NULL until its file next changed.
        grown = [table(n, specs[n]) for n in names]
        if kind not in moved and not any(grown):
            continue
        for n in names:
            out.append(f"DELETE FROM raw.{n};")
        if kind == "suite_index":
            runs, cells = suite_runs(kinds[kind])
            for n, got in (("suite_runs", runs), ("suite_cells", cells)):
                if got:
                    out.append(f"INSERT INTO raw.{n} BY NAME SELECT * FROM "
                               f"{read_jsonl(jsonl(tmp / f'{n}.jsonl', got), specs[n])};")
        elif kind == "matrices":
            got = matrices(kinds[kind])
            if got:
                out.append(f"INSERT INTO raw.matrices BY NAME SELECT * FROM "
                           f"{read_jsonl(jsonl(tmp / 'matrices.jsonl', got), MATRIX_COLS)};")
        elif kind == "costs":
            for p in kinds[kind]:
                out.append(f"INSERT INTO raw.costs BY NAME SELECT * FROM {read_jsonl(p, COST_COLS)};")
        elif kind == "s3":
            got = [r for p in kinds[kind] for r in load_ledger(p)]
            if got:
                out.append(f"INSERT INTO raw.s3_ledger BY NAME SELECT * FROM "
                           f"{read_jsonl(jsonl(tmp / 's3_ledger.jsonl', got), S3_COLS)};")
        elif kind == "bin_hashes":
            for p in kinds[kind]:
                with contextlib.suppress(OSError, ValueError):
                    j = json.loads(Path(p).read_text())
                    got = [{"name": n, "sha256": v.get("sha256")} for n, v in j.items() if isinstance(v, dict)]
                    if got:
                        out.append(f"INSERT INTO raw.bin_hashes BY NAME SELECT * FROM "
                                   f"{read_jsonl(jsonl(tmp / 'bin_hashes.jsonl', got), specs['bin_hashes'])};")
    return out, parsed


def sources_sql(cache, judged, tmp):
    """raw.sources, a cache source each: its run, flush, manifest, the sim
    tables it holds and the verdict_version its verdicts are of (`judged`,
    {src: version}: none where simdb.derive failed, or where the catalog
    has none of its version)."""
    recs = []
    tables = set(store_host.TABLES)
    for s, c in cache.items():
        parts = s.split("/")
        m = c["manifest"]
        last = parts[-1]
        recs.append({
            "src": s, "origin": parts[0], "run": parts[1] if len(parts) > 1 else None,
            "flush": "/".join(parts[2:]) or None,
            "seq": int(last) if parts[0] == "farm" and last.isdigit() else -1,
            "manifest_at": m.get("at"), "keys": len(m.get("keys") or []),
            "listed": {t: (v or {}).get("bytes") for t, v in (m.get("tables") or {}).items()},
            "n_tables": sum(1 for t in c["files"] if t in tables),
            "verdicts": judged.get(s), "indexed_at": iso(time.time())})
    cols = {"src": "VARCHAR", "origin": "VARCHAR", "run": "VARCHAR", "flush": "VARCHAR", "seq": "BIGINT",
            "manifest_at": "VARCHAR", "keys": "BIGINT", "listed": "MAP(VARCHAR, BIGINT)", "n_tables": "BIGINT",
            "verdicts": "VARCHAR", "indexed_at": "TIMESTAMPTZ"}
    return ["DELETE FROM raw.sources;",
            f"INSERT INTO raw.sources BY NAME SELECT * FROM {read_jsonl(jsonl(tmp / 'sources.jsonl', recs), cols)};"]


# --- the main tables and views --------------------------------------------------


def sim_case(col):
    return f"CASE {' '.join(f'WHEN {col} = {q(a)} THEN {q(b)}' for a, b in SIMS.items())} ELSE {col} END"


def knob(env, name):
    return f"{env}['STRIMS_SIM_{name}']"


# A run of raw.runs (r) whose nodes ran: every sim run; a testbed run
# with its own `seconds` rows (a seed that ran writes them). A testbed run
# with a node that never ran isn't a job, whatever wrote its tables (a
# flush from before testbed_tables refused them holds a seed's events,
# runs, scalars and viewers alone): told apart by what the run holds. A
# run whose viewers ran and read nothing (starved) is a result and stays.
# With no raw.seconds at all (`seconds` not in `cols`), no testbed run ran.
def ran_sql(cols):
    """RAN's SQL over raw.runs r, for the raw tables `cols` holds."""
    if "seconds" not in cols:
        return "(r.sim IS DISTINCT FROM 'testbed')"
    return ("(r.sim IS DISTINCT FROM 'testbed' OR (r.k, r.src) IN "
            "(SELECT DISTINCT k, src FROM raw.seconds WHERE starts_with(k, 'tb-')))")


RAN = ran_sql({"seconds"})

# The runs of raw.runs (r) that are their source's experiment's, not a
# suite farm run's (whose experiments its index names): a suite
# invocation's (suite/...), a testbed ingest's or twins' (testbed/...), a
# fleetsim invocation's (fleet/..., simlab.fleet) and relay load runs'
# (relayload/..., simlab.relayload), each its source; and a farm run's
# testbed runs, each of its flushes' (farm/<run>/<host>/<seq>) the farm
# run's, farm/<run> (LOCAL_EXP).
LOCAL_RUNS = ("(r.src LIKE 'suite/%' OR r.src LIKE 'testbed/%' OR r.src LIKE 'fleet/%' "
              "OR r.src LIKE 'relayload/%' OR (r.sim = 'testbed' AND r.src LIKE 'farm/%'))")
LOCAL_EXP = ("CASE WHEN r.src LIKE 'farm/%' THEN 'farm/' || split_part(r.src, '/', 2) ELSE r.src END")

JOBS_SQL = """
CREATE OR REPLACE TABLE main.jobs AS
WITH cand AS (
    SELECT r.k, r.src, r.sim, r.test, r.cell, r.arm, r.seed, r.env, r.trace, r.wall_s, r.rss_mb,
           r."at", r.bin_ms, json_extract_string(r.row_json, '$.reads_hash') AS reads_hash, r.commit,
           r.binary_sha256, r.dirty,
           row_number() OVER (PARTITION BY r.k ORDER BY s.n_tables DESC, coalesce(s.manifest_at, '') DESC,
                              s.seq DESC, r.src DESC) AS rn
    FROM raw.runs r JOIN raw.sources s USING (src)
    WHERE {ran}),
canon AS (SELECT * EXCLUDE (rn) FROM cand WHERE rn = 1),
fi AS (SELECT k, arg_min(f, (f.reused_from IS NOT NULL AND f.reused_from <> f.matrix, f.ran_at, f.line)) AS f
       FROM raw.farm_index f WHERE k IS NOT NULL GROUP BY k),
held AS (SELECT src, list(tbl ORDER BY tbl) AS tables FROM raw.files GROUP BY src),
j AS (
    SELECT k, c.src AS csrc, c.sim AS csim, c.test AS ctest, c.seed AS cseed, c.cell, c.arm, c.trace AS ctrace,
           c.wall_s AS cwall, c.rss_mb AS crss, c."at" AS cat, c.bin_ms, c.reads_hash AS creads,
           c.commit AS ccommit, c.binary_sha256 AS cbinary, c.dirty AS cdirty, fi.f,
           coalesce(fi.f.env, json_transform(c.env, '"MAP(VARCHAR, VARCHAR)"')) AS env
    FROM (SELECT k FROM canon UNION SELECT k FROM fi) keys LEFT JOIN canon c USING (k) LEFT JOIN fi USING (k)),
s AS (
    SELECT *, coalesce({csim},
                       CASE WHEN len(list_filter(map_keys(env), lambda x: x LIKE 'STRIMS_SIM_%')) > 0 THEN 'strims-sim'
                            WHEN len(list_filter(map_keys(env), lambda x: x LIKE 'SIM_%')) > 0 THEN 'ppspp' END) AS nsim
    FROM j)
SELECT k, nsim AS sim, coalesce(ctest, f.test) AS test,
       coalesce(cseed, TRY_CAST(env['STRIMS_SIM_SEED'] AS BIGINT)) AS seed,
       coalesce(f.commit, ccommit) AS commit, CASE WHEN f.commit IS NOT NULL THEN false ELSE cdirty END AS dirty,
       coalesce(f.binary_sha256, cbinary) AS binary_sha256, env,
       CASE WHEN env['STRIMS_SIM_RTC'] IS NOT NULL THEN 'webrtc' WHEN env['STRIMS_SIM_TCP'] = '1' THEN 'tcp' END
           AS transport,
       env['STRIMS_SIM_RTC'] AS rtc_browsers,
       {promoted},
       md5(array_to_string(list_sort(list_transform(
           list_filter(map_entries(env), lambda e: NOT list_contains({job_keys}, e.key)),
           lambda e: e.key || '=' || e.value)), chr(10)))[1:16] AS env_hash,
       coalesce(ctrace, f.trace) AS trace, coalesce(creads, f.reads_hash) AS reads_hash,
       cwall AS wall_s, crss AS rss_mb,
       coalesce(TRY_CAST(cat AS TIMESTAMPTZ), f.ran_at) AS ran_at,
       coalesce(csrc, f.src) AS src, split_part(coalesce(csrc, f.src), '/', 1) AS origin,
       split_part(coalesce(csrc, f.src), '/', 2) AS run, csrc IS NOT NULL AS cached,
       coalesce(h.tables, []) AS tables,
       -- A testbed run's cell is its knobs' (simlab.testbed.cell_sql), on every path.
       CASE WHEN nsim = 'testbed' THEN testbed_cell(env) ELSE cell END AS stored_cell,
       coalesce(arm, f.arm) AS stored_arm, bin_ms
FROM s LEFT JOIN held h ON h.src = s.csrc
WHERE nsim IS NULL OR nsim NOT IN ({skipped});
"""

EXPERIMENTS_SQL = """
CREATE OR REPLACE TABLE main.experiment_cells AS
WITH fenv AS (
    SELECT matrix, arg_min(env, (reused_from IS NOT NULL AND reused_from <> matrix, line)) AS env
    FROM raw.farm_index GROUP BY matrix)
SELECT c.exp_id, c.cell, {csim} AS sim, c.test, c.why,
       CASE WHEN cardinality(c.env) > 0 THEN c.env ELSE map_from_entries(list_filter(map_entries(f.env),
           lambda e: NOT list_contains({job_keys} || coalesce(map_values(r.knob), []), e.key))) END AS env,
       c.mem_gib, f.matrix
FROM raw.suite_cells c JOIN raw.suite_runs r USING (exp_id)
LEFT JOIN fenv f ON f.matrix = c.exp_id || '-' || lpad(c.i::VARCHAR, 2, '0')
WHERE c.sim IS NULL OR c.sim NOT IN ({skipped})
UNION ALL BY NAME
SELECT exp_id, cell, any_value({rsim}) AS sim, any_value(test) AS test, any_value(env) AS env
FROM (SELECT {local_exp} AS exp_id, sim, test, json_transform(env, '"MAP(VARCHAR, VARCHAR)"') AS env,
             CASE WHEN sim = 'testbed' THEN testbed_cell(json_transform(env, '"MAP(VARCHAR, VARCHAR)"'))
                  ELSE cell END AS cell
      FROM raw.runs r WHERE {local} AND sim NOT IN ({skipped}) AND {ran})
GROUP BY exp_id, cell;

CREATE OR REPLACE TABLE main.experiment_jobs AS
SELECT u.* EXCLUDE (line), j.src FROM (
    SELECT c.exp_id, c.cell,
           CASE WHEN r.knob[c.sim] IS NULL THEN f.arm ELSE coalesce(f.env[r.knob[c.sim]], f.arm) END AS arm_label,
           f.arm AS ref, f.env[r.knob[c.sim]] AS knob_value, f.k,
           TRY_CAST(f.env['STRIMS_SIM_SEED'] AS BIGINT) AS seed,
           f.matrix, f.reused_from IS NOT NULL AND f.reused_from <> f.matrix AS reused, f.src AS flush, f.line
    FROM raw.suite_cells c JOIN raw.suite_runs r USING (exp_id)
    JOIN raw.farm_index f ON f.matrix = c.exp_id || '-' || lpad(c.i::VARCHAR, 2, '0')
    WHERE f.src IS NOT NULL AND f.k IS NOT NULL AND (c.sim IS NULL OR c.sim NOT IN ({skipped}))
    UNION ALL BY NAME
    SELECT {local_exp} AS exp_id,
           CASE WHEN sim = 'testbed' THEN testbed_cell(json_transform(env, '"MAP(VARCHAR, VARCHAR)"'))
                ELSE cell END AS cell,
           arm AS arm_label, arm AS ref, k, seed, false AS reused, src AS flush, 0 AS line
    FROM raw.runs r WHERE {local} AND sim NOT IN ({skipped}) AND {ran}) u
LEFT JOIN main.jobs j USING (k)
QUALIFY row_number() OVER (PARTITION BY u.exp_id, u.cell, u.arm_label, u.seed, u.k ORDER BY u.reused, u.line DESC) = 1;

CREATE OR REPLACE TABLE main.experiments AS
WITH ej AS (
    SELECT e.exp_id, count(*) AS jobs, count(DISTINCT e.cell) AS cells, list(DISTINCT e.seed ORDER BY e.seed) AS seeds_seen,
           list(DISTINCT e.arm_label ORDER BY e.arm_label) AS arm_labels,
           min(j.ran_at) FILTER (WHERE NOT e.reused) AS first_ran, max(j.ran_at) FILTER (WHERE NOT e.reused) AS last_ran
    FROM main.experiment_jobs e LEFT JOIN main.jobs j USING (k) GROUP BY e.exp_id),
-- A matrix's runs: its lines of the jobs that ran, those without `from`.
-- A line with one is of a row another job ran, a matrix's own other arm's
-- too (a key that arms whose binaries are the same bytes share runs once).
own AS (SELECT matrix, count(*) AS n FROM raw.farm_index WHERE reused_from IS NULL GROUP BY matrix),
runs AS (SELECT m.farm_run, m.matrix, coalesce(o.n, 0) AS n, sum(coalesce(o.n, 0)) OVER (PARTITION BY m.farm_run) AS total
         FROM raw.matrices m LEFT JOIN own o USING (matrix)),
cost AS (SELECT run AS farm_run, sum(cost) AS cost FROM raw.costs GROUP BY ALL),
s3 AS (SELECT farm_run, sum(cost_usd) AS s3 FROM main.s3 GROUP BY ALL),
share AS (
    SELECT c.exp_id, r.farm_run, sum(r.n) / nullif(any_value(r.total), 0) AS share
    FROM main.experiment_cells c JOIN runs r USING (matrix) GROUP BY ALL),
-- A suite farm run's every run is its experiment's (its name is its
-- inputs': a rerun resumes it), its cost and S3 shared out by the name's
-- jobs.
spend AS (
    SELECT exp_id, list(DISTINCT farm_run ORDER BY farm_run) AS farm_runs, sum(share * cost.cost) AS cost_usd,
           sum(share * s3.s3) AS s3_usd
    FROM share LEFT JOIN cost USING (farm_run) LEFT JOIN s3 USING (farm_run) GROUP BY exp_id),
-- A farm run's testbed runs (below) take the runs of its name that ran
-- them. Each run of a farm run's name (a costs line: one controller's, as
-- the same matrices run again share their name), from when it began to
-- its end: its line's began, its controller's start. A line from before
-- farm.py wrote one began at its controller's first ledger line or its
-- first launch (its end less its wall_s), the earlier, where it launched
-- after the line before it ended: its controller's first line is the
-- first of its name past that end and past the name's last host line
-- before its launch (a controller that died there, its hosts' lines).
-- One that launched before then (it adopted that line's hosts and times
-- its wall from their launch) began at its name's first controller line
-- past that end, or that end.
lines AS (
    SELECT farm_run, cost, ended, began, launched,
           coalesce(lag(ended) OVER (PARTITION BY farm_run ORDER BY ended, cost), '-infinity'::TIMESTAMPTZ) AS before
    FROM (SELECT run AS farm_run, cost, TRY_CAST("at" AS TIMESTAMPTZ) AS ended, TRY_CAST(began AS TIMESTAMPTZ) AS began,
                 TRY_CAST("at" AS TIMESTAMPTZ) - to_seconds(coalesce(wall_s, 0)) AS launched
          FROM raw.costs)),
ctl AS (SELECT run AS farm_run, source, TRY_CAST("at" AS TIMESTAMPTZ) AS at_ FROM raw.s3_ledger
        WHERE source IN ('controller', 'host')),
timed AS (
    SELECT farm_run, cost, ended, before, coalesce(began, CASE
               WHEN launched >= before THEN least(launched, (
                   SELECT min(c.at_) FROM ctl c
                   WHERE c.farm_run = l.farm_run AND c.source = 'controller' AND c.at_ <= l.ended
                     AND c.at_ > greatest(l.before, coalesce((
                         SELECT max(h.at_) FROM ctl h
                         WHERE h.farm_run = l.farm_run AND h.source = 'host' AND h.at_ > l.before
                           AND h.at_ < l.launched), l.before))))
               ELSE coalesce((SELECT min(c.at_) FROM ctl c
                              WHERE c.farm_run = l.farm_run AND c.source = 'controller' AND c.at_ > l.before
                                AND c.at_ <= l.ended), before) END) AS began
    FROM lines l),
-- A run of its name with no costs line (live, or a controller that died
-- before writing one), once a testbed run of its ran: one in each gap
-- between its name's runs (before the first's start, between one's end
-- and the next's start, past the last's end), from the ledger's first
-- controller or host line there to the next run's start, its end and
-- cost NULL.
gaps AS (
    SELECT farm_run, before AS lo, began AS hi FROM timed
    UNION ALL
    SELECT farm_run, max(ended), 'infinity'::TIMESTAMPTZ FROM timed GROUP BY farm_run
    UNION ALL
    SELECT DISTINCT farm_run, '-infinity'::TIMESTAMPTZ, 'infinity'::TIMESTAMPTZ FROM ctl
    WHERE farm_run NOT IN (SELECT farm_run FROM lines)),
live AS (
    SELECT g.farm_run, g.began, g.hi FROM (
        SELECT g.farm_run, g.hi, min(c.at_) AS began FROM gaps g
        JOIN ctl c ON c.farm_run = g.farm_run AND c.at_ > g.lo AND c.at_ < g.hi GROUP BY ALL) g
    WHERE EXISTS (SELECT 1 FROM main.experiment_jobs x JOIN main.jobs j USING (k)
                  WHERE x.exp_id = 'farm/' || g.farm_run AND j.ran_at >= g.began AND j.ran_at < g.hi)),
-- Each run's S3 is the ledger's from when it began (the name's first
-- run's, from the ledger's start) to the next run of its name's; its
-- testbed runs those that ran from its start to its end (an unlined
-- run's, to the next run's start).
inv AS (
    SELECT *, CASE WHEN n = 1 THEN '-infinity'::TIMESTAMPTZ ELSE began END AS s3_from
    FROM (SELECT *, row_number() OVER (PARTITION BY farm_run ORDER BY coalesce(ended, began), cost) AS n
          FROM (SELECT farm_run, cost, ended, began, ended AS until, true AS lined FROM timed
                UNION ALL BY NAME
                SELECT farm_run, began, hi AS until, false AS lined FROM live))),
-- A run's S3: the ledger's lines in its window (its pulls after it too),
-- each line of the latest run of its name begun by then; a host's use its
-- largest running total in the run less the largest it held in the runs
-- before (an instance a later controller adopted), as farm.py's s3_total
-- reads a run since it began.
led AS (
    SELECT l.farm_run, l.source, l.host, l.line, i.n, l.size, l.usd
    FROM (SELECT run AS farm_run, source, coalesce(host, '') AS host, line, TRY_CAST("at" AS TIMESTAMPTZ) AS at_,
                 coalesce(list_sum(map_values(tier1)), 0) + coalesce(list_sum(map_values(up)), 0) AS size,
                 {line_usd} AS usd
          FROM raw.s3_ledger) l
    ASOF JOIN inv i ON i.farm_run = l.farm_run AND l.at_ >= i.s3_from),
host_in AS (SELECT farm_run, host, n, arg_max(usd, (size, line)) AS usd FROM led WHERE source = 'host' GROUP BY ALL),
s3_in AS (
    SELECT farm_run, n, sum(usd) AS s3 FROM (
        SELECT farm_run, n, usd FROM led WHERE source IS DISTINCT FROM 'host'
        UNION ALL
        SELECT farm_run, n, greatest(0, usd - coalesce(max(usd) OVER (
            PARTITION BY farm_run, host ORDER BY n ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING), 0))
        FROM host_in)
    GROUP BY ALL),
cell_tiers AS (
    SELECT e.exp_id, e.cell, t.tier, t.size, count(*) OVER (PARTITION BY e.exp_id, t.tier) AS held
    FROM main.experiment_cells e
    JOIN (SELECT *, count(*) OVER (PARTITION BY tier) AS size FROM raw.tier_cells) t
      ON t.cell = e.cell AND (e.test IS NULL OR t.test = e.test)
     AND list_sort(map_entries(t.env)) = list_sort(map_entries(e.env))),
tiers AS (
    SELECT exp_id, list(DISTINCT tier ORDER BY tier) AS tiers FROM (
        SELECT exp_id, cell, arg_min(tier, (-held, size, tier)) AS tier FROM cell_tiers GROUP BY ALL)
    GROUP BY exp_id),
refs AS (
    SELECT e.exp_id, map_from_entries(list(DISTINCT {{'key': f.arm, 'value': f.commit}})) AS arms
    FROM main.experiment_cells e JOIN raw.farm_index f USING (matrix)
    WHERE f.arm IS NOT NULL AND f.commit IS NOT NULL AND (f.reused_from IS NULL OR f.reused_from = f.matrix)
    GROUP BY e.exp_id)
SELECT r.exp_id, 'farm' AS kind, coalesce(ej.first_ran, r.written_at) AS started_at, ej.last_ran AS finished_at,
       coalesce(t.tiers, []) AS tiers, coalesce(r.seeds, ej.seeds_seen) AS seeds, r.knob, r.sets,
       coalesce(r.arms, refs.arms) AS arms, ej.arm_labels, coalesce(r.base, r.sets[1]) AS base, r.question,
       r.pending, coalesce(ej.cells, 0) AS cells, coalesce(ej.jobs, 0) AS jobs, sp.farm_runs, sp.cost_usd, sp.s3_usd
FROM raw.suite_runs r LEFT JOIN ej USING (exp_id) LEFT JOIN spend sp USING (exp_id) LEFT JOIN tiers t USING (exp_id)
LEFT JOIN refs USING (exp_id)
UNION ALL BY NAME
SELECT * FROM (
    SELECT e.exp_id, CASE WHEN e.exp_id LIKE 'farm/%' THEN 'farm' ELSE 'local' END AS kind,
           min(j.ran_at) AS started_at, max(j.ran_at) AS finished_at, list(DISTINCT e.seed ORDER BY e.seed) AS seeds,
           list(DISTINCT e.arm_label ORDER BY e.arm_label) AS arm_labels, false AS pending,
           count(DISTINCT e.cell) AS cells, count(*) AS jobs
    FROM main.experiment_jobs e LEFT JOIN main.jobs j USING (k)
    WHERE e.exp_id IN (SELECT DISTINCT {local_exp} FROM raw.runs r WHERE {local}) GROUP BY e.exp_id)
LEFT JOIN (
    SELECT exp_id, map_from_entries(list({{'key': arm, 'value': commit}} ORDER BY arm)) AS arms
    FROM (SELECT {local_exp} AS exp_id, arm, arg_max(commit, "at") AS commit FROM raw.runs r
          WHERE {local} AND arm IS NOT NULL AND commit IS NOT NULL GROUP BY ALL)
    GROUP BY exp_id) USING (exp_id)
-- A farm run's testbed runs: each run of its name that ran one of them,
-- whole, its cost (NULL while one of them has no line) and S3 (s3_in's).
LEFT JOIN (
    SELECT 'farm/' || i.farm_run AS exp_id, [i.farm_run] AS farm_runs,
           CASE WHEN bool_and(i.lined) FILTER (WHERE r.n IS NOT NULL)
                THEN sum(i.cost) FILTER (WHERE r.n IS NOT NULL) END AS cost_usd,
           sum(coalesce(x.s3, 0)) FILTER (WHERE r.n IS NOT NULL) AS s3_usd
    FROM inv i
    LEFT JOIN (SELECT DISTINCT i.farm_run, i.n FROM main.experiment_jobs e JOIN main.jobs j USING (k)
               JOIN inv i ON e.exp_id = 'farm/' || i.farm_run AND j.ran_at >= i.began AND j.ran_at <= i.until) r
           USING (farm_run, n)
    LEFT JOIN s3_in x USING (farm_run, n)
    GROUP BY i.farm_run)
    USING (exp_id);
"""

# An S3 ledger line's cost, priced as farm.py prices it (S3Use.cost), over
# raw.s3_ledger's columns: its requests, its bytes between regions and out
# to the internet, and what it stores, kept its week.
S3_LINE_USD = """\
coalesce(list_sum(map_values(tier1)), 0) * {S3_TIER1} + coalesce(list_sum(map_values(tier2)), 0) * {S3_TIER2}
       + (coalesce(list_sum(list_transform(list_filter(map_entries(up), lambda e: e.key NOT IN ('here', region)),
                                           lambda e: e.value)), 0)
          + coalesce(list_sum(list_transform(list_filter(map_entries(down),
                                                         lambda e: e.key NOT IN ('internet', region)),
                                             lambda e: e.value)), 0)) / {GB} * {S3_INTER_REGION_GB}
       + coalesce(down['internet'], 0) / {GB} * {S3_INTERNET_GB}
       + coalesce(stored, 0) / {GB} * {S3_STORAGE_GB_MONTH} * {S3_KEPT_DAYS} / 30"""

COSTS_SQL = """
CREATE OR REPLACE VIEW main.costs AS
SELECT run AS farm_run, kind, TRY_CAST("at" AS TIMESTAMPTZ) AS finished_at, regions, interrupted, jobs, wall_s,
       instances, spot_interrupted, cost AS cost_usd, boot_cost AS boot_usd, busy_cost AS busy_usd,
       idle_cost AS idle_usd, busy_slot_h, TRY_CAST(s3->>'cost' AS DOUBLE) AS s3_usd,
       TRY_CAST(estimate->>'cost' AS DOUBLE) AS estimate_usd
FROM raw.costs;
CREATE OR REPLACE VIEW main.s3 AS
SELECT run AS farm_run, TRY_CAST("at" AS TIMESTAMPTZ) AS logged_at, source, host, region, tier1, tier2, up, down,
       stored, {line_usd} AS cost_usd
FROM raw.s3_ledger
QUALIFY source IS DISTINCT FROM 'host' OR row_number() OVER (
    PARTITION BY run, source, coalesce(host, '')
    ORDER BY coalesce(list_sum(map_values(tier1)), 0) + coalesce(list_sum(map_values(up)), 0) DESC, line DESC) = 1;
"""

AVAILABILITY_SQL = """
CREATE OR REPLACE TABLE main.availability AS
WITH loc AS (SELECT j.k, f.tbl, 'local' AS state, f.src, f.bytes FROM main.jobs j JOIN raw.files f USING (src)),
holders AS (SELECT DISTINCT k, src FROM raw.runs UNION SELECT DISTINCT k, src FROM raw.farm_index
            WHERE src IS NOT NULL AND k IS NOT NULL),
listed AS (
    SELECT h.k, e.key AS tbl, h.src, e.value AS bytes, TRY_CAST(s.manifest_at AS TIMESTAMPTZ) AS up_at
    FROM holders h JOIN raw.sources s USING (src), unnest(map_entries(s.listed)) AS t(e) WHERE s.origin = 'farm'),
unpulled AS (
    SELECT f.k, x.tbl, f.src, NULL::BIGINT AS bytes, f.ran_at AS up_at
    FROM raw.farm_index f, (VALUES ('sim-data'), ('sim-samples')) x(tbl)
    WHERE f.src IS NOT NULL AND f.k IS NOT NULL AND (x.tbl = 'sim-data' OR f.samples)
      AND f.src NOT IN (SELECT src FROM raw.sources) AND f.k NOT IN (SELECT k FROM raw.runs)),
remote AS (
    SELECT k, tbl, CASE WHEN up_at + INTERVAL {days} DAY > now() THEN 's3' ELSE 'expired' END AS state, src, bytes
    FROM (SELECT * FROM listed UNION ALL SELECT * FROM unpulled))
SELECT * FROM loc
UNION ALL
SELECT * FROM (SELECT * FROM remote ANTI JOIN loc USING (k, tbl))
QUALIFY row_number() OVER (PARTITION BY k, tbl ORDER BY state = 's3' DESC, bytes NULLS LAST, src) = 1;
"""

# exp_runs' host numbers are the copy's in the job's flush, as job_runs
# reads a copy (made later, with the scoring objects): the run its
# experiment scores (arm_side's src).
EXP_RUNS_SQL = f"""
CREATE OR REPLACE VIEW main.exp_runs AS
SELECT e.*, j.* EXCLUDE (k, seed, src) REPLACE (c.wall_s AS wall_s, c.rss_mb AS rss_mb)
FROM main.experiment_jobs e JOIN main.jobs j USING (k)
LEFT JOIN (SELECT k, src, wall_s, rss_mb FROM raw.runs {ONE_COPY}) c
    ON c.k = e.k AND c.src = e.flush;
CREATE OR REPLACE VIEW main.catalog_info AS SELECT key, value FROM raw.info;
"""


def star(hide=()):
    """`x.*` without the columns `hide` names."""
    return "x.*" + (f" EXCLUDE ({', '.join(ident(n) for n in hide)})" if hide else "")


def renamed_select(t, have, hide=()):
    """main.rows' or main.scalars' select list over raw.`t` (`have` its
    columns, and `hide` those it leaves out): `x.*`, a renamed field
    (vocab.renames, fields.toml's `rename`) read under its current name for
    the jobs of the sims it's renamed for, its own value where a row holds
    both. In rows its column goes where every sim it's retired for has its
    values renamed, else reads none for those that have; in scalars the
    name (a list's `name[i]` too) is the current one."""
    doc = vocab.fields(FIELDS)
    renames = vocab.renames(doc=doc)
    sims = lambda ss: f"j_.sim IN ({', '.join(q(s) for s in ss)})"
    if t == "scalars":
        whens = [f"WHEN {sims(ss)} AND (x.name = {q(old)} OR starts_with(x.name, {q(old + '[')})) "
                 f"THEN {q(new)} || x.name[{len(old) + 1}:]" for old, new, ss in renames]
        return f"{star(hide)} REPLACE (CASE {' '.join(whens)} ELSE x.name END AS name)" if whens else star(hide)
    renames = [r for r in renames if r[0] in have]
    if not renames:
        return star(hide)
    into, moved = {}, {}
    for old, new, ss in renames:
        into.setdefault(new, []).append((old, ss))
        moved.setdefault(old, set()).update(ss)
    retired = {old: set(doc["rows"][old]["retired"]) for old in moved}
    exclude = [*hide, *(o for o in moved if moved[o] >= retired[o])]
    replace, add = [], []
    for o in moved:
        if moved[o] < retired[o]:
            replace.append(f"CASE WHEN {sims(sorted(moved[o]))} THEN NULL ELSE x.{ident(o)} END AS {ident(o)}")
    for new, olds in into.items():
        own = [f"x.{ident(new)}"] if new in have else []
        case = " ".join(f"WHEN {sims(ss)} THEN coalesce({', '.join(own + [f'x.{ident(o)}'])})" for o, ss in olds)
        expr = f"CASE {case} ELSE {own[0] if own else 'NULL'} END AS {ident(new)}"
        (replace if own else add).append(expr)
    return (star(exclude) + (f" REPLACE ({', '.join(replace)})" if replace else "")
            + "".join(f", {a}" for a in add))


def rows_views_sql(cols, hidden=None):
    """main.rows and main.scalars, made again: the jobs' rows, renamed
    fields read under their current names (renamed_select), without the
    columns `hidden` names (counted's). fields.toml's renames are in its
    docs (retired_text), so an index that makes the doc tables again makes
    these too."""
    hidden = hidden or {}
    return [f"CREATE OR REPLACE VIEW main.{t} AS SELECT {renamed_select(t, cols[t], hidden.get(t, ()))} {canon(t)};"
            for t in ("rows", "scalars") if t in cols]


def canon(t):
    """A raw table's rows of the jobs' own sources (jobs.src). An inner
    join, a job a row of jobs: a filter on k reaches jobs through it, and
    the source it gives prunes the table's files (a dynamic filter on src),
    as a semi join's doesn't."""
    return f"FROM raw.{ident(t)} x JOIN main.jobs j_ ON j_.k = x.k AND j_.src = x.src"


NUMERIC = ("BIGINT", "INTEGER", "DOUBLE", "FLOAT", "HUGEINT", "SMALLINT", "TINYINT", "UBIGINT", "UINTEGER", "DECIMAL")
# The columns a sim table's view reads -1 in as none (NULL): those
# fields.toml declares none, or older none, -1; a table whose every numeric
# column but the ids does (its none) in NONE_ALL. A column it declares a
# negative time for none reads NULL below 0 (NONE_NEGATIVE).
VIEW_NONE = {t: frozenset(n for n, (_, e) in cols.items() if "-1" in (e.get("none"), e.get("older_none")))
             for t, cols in vocab.declared(FIELDS)["columns"].items()}
NONE_ALL = frozenset(t for t, e in vocab.fields(FIELDS)["tables"].items() if e.get("none") == "-1")
NONE_NEGATIVE = {t: frozenset(n for n, (_, e) in cols.items() if e.get("none") == "negative")
                 for t, cols in vocab.declared(FIELDS)["columns"].items()}
# arrivals' nodes the sims write -1 for none; its times they leave empty.


def none_all_read(cols):
    """The columns of a NONE_ALL table, its columns `cols` ({name: type}),
    whose -1 its views read as NULL: every numeric one (NUMERIC) but the
    ids (ID_COLS), declared or not; a text one as written. The lake's view
    (view_sql) and simlab.query's (none_read) both read them so."""
    return [c for c, ty in cols.items() if c not in ID_COLS and ty.split("(")[0] in NUMERIC]


def view_sql(t, cols, name, viewers, arrivals=None, hidden=None):
    """The view `name` of sim table `t` (its columns `cols`), normalized as
    the module docs say; `viewers` the viewers table's columns, for the
    viewers' stays, and `arrivals` the arrivals table's, for the asks'
    truth (simlab.query's asks_view); without the columns `hidden` names
    of each table (counted's)."""
    hidden = hidden or {}
    num = lambda c: cols[c].split("(")[0] in NUMERIC
    rest = [c for c in cols if c not in ("k", "src")]
    nullify = lambda c: f"nullif(x.{ident(c)}, -1) AS {ident(c)}" if num(c) else f"x.{ident(c)}"
    plain = lambda c: f"x.{ident(c)}"
    # fields.toml's none: -1 read as NULL, a negative time too
    none, negative = VIEW_NONE.get(t, frozenset()), NONE_NEGATIVE.get(t, frozenset())
    sentinel = lambda c: (nullify(c) if c in none else
                          f"CASE WHEN x.{ident(c)} >= 0 THEN x.{ident(c)} END AS {ident(c)}" if c in negative
                          else plain(c))
    kept = star(hidden.get(t, ()))
    replaced = lambda: (f"{kept} REPLACE (" + ", ".join(f"nullif(x.{ident(c)}, -1) AS {ident(c)}" for c in rest
                                                     if c in none) + ")" if any(c in none for c in rest) else kept)
    held = f"(SELECT {star(hidden.get('arrivals', ()))} {canon('arrivals')})"
    head = f"CREATE OR REPLACE VIEW main.{ident(name)} AS SELECT"
    if t == "viewers":
        node = ("coalesce(x.node, x.host)" if "node" in cols and "host" in cols else
                "x.node" if "node" in cols else "x.host" if "host" in cols else "NULL::BIGINT")
        sel = ["x.k", "x.src", "x.viewer", f"{node} AS node"]
        special = {"hostile": "coalesce(x.hostile, false) AS hostile", "churned": "x.churned::BOOLEAN AS churned"}
        sel += [special.get(c) or sentinel(c) for c in rest if c not in ("viewer", "node", "host")]
        return f"{head} {', '.join(sel)} {canon(t)};"
    if t == "viewer_seconds":
        stay = []
        if "arrive_ms" in viewers:
            stay.append("(w.arrive_ms IS NULL OR w.arrive_ms < 0 OR (x.sec + 1) * 1000 > w.arrive_ms)")
        if "depart_ms" in viewers:
            stay.append("(w.depart_ms IS NULL OR x.sec * 1000 < w.depart_ms)")
        sel = ["x.k", "x.src"] + [sentinel(c) for c in rest]
        join = "LEFT JOIN raw.viewers w ON w.k = x.k AND w.src = x.src AND w.viewer = x.viewer" if stay else ""
        return f"{head} {', '.join(sel)} {canon(t)} {join}" + (f" WHERE {' AND '.join(stay)}" if stay else "") + ";"
    if t == "events":
        sel = ["x.k", "x.src"]
        for c in rest:
            if c == "kind":
                sel += [f"{query.current_kind_sql('x.kind', 'j_.sim', 'x.value')} AS kind", "x.kind AS written_kind"]
                continue
            sel.append(f"{query.current_value_sql('x.kind', 'j_.sim', 'x.value')} AS value" if c == "value"
                       else sentinel(c))
            if c == "t_us":
                sel.append("x.t_us / 1000.0 AS t_ms")
        if "detail" in cols:
            sel.append("CASE WHEN contains(x.detail, '=') THEN map_from_entries(list_transform("
                       "string_split(trim(x.detail), ' '), lambda p: {'key': split_part(p, '=', 1), "
                       "'value': p[strpos(p, '=') + 1:]})) END AS detail_map")
        return f"{head} {', '.join(sel)} {canon(t)};"
    if t in NONE_ALL:
        none_all = set(none_all_read(cols))
        sel = ["x.k", "x.src"] + [nullify(c) if c in none_all else plain(c) for c in rest]
        return f"{head} {', '.join(sel)} {canon(t)};"
    if t in ("node_bins", "forecast", "arrivals", "seed_decisions"):
        sel = ["x.k", "x.src"] + [sentinel(c) for c in rest]
        return f"{head} {', '.join(sel)} {canon(t)};"
    if t == "parents":
        sel = ["x.k", "x.src"] + [sentinel(c) for c in rest]
        if "n" not in cols:
            sel.append("NULL::BIGINT AS n")
        return f"{head} {', '.join(sel)} {canon(t)};"
    if t == "seed_sends":
        return query.seed_sends_view(f"main.{ident(name)}", f"(SELECT {replaced()} {canon(t)})", held, cols,
                                     arrivals or {})
    if t == "asks":
        return query.asks_view(f"main.{ident(name)}", f"(SELECT {kept} {canon(t)})", held, cols, arrivals or {})
    if t == "haves":
        return query.haves_view(f"main.{ident(name)}", f"(SELECT {replaced()} {canon(t)})", held, cols,
                                arrivals or {})
    return f"{head} {kept} {canon(t)};"


# The catalog's own names, which a sim table's view doesn't take (it is
# sim_<table> then).
OWN = {"experiments", "experiment_cells", "experiment_jobs", "exp_runs", "jobs", "commits", "costs", "s3",
       "availability", "rows", "scalars", "catalog_info", "metric_catalog", "event_kinds", "table_catalog",
       *VERDICT_TABLES, *(f"{t}_all" for t in VERDICT_TABLES)}
# The raw tables that aren't sims' tables.
META = {"sources", "files", "fields", "inputs", "info", "runs", "rows", "scalars", "farm_index", "suite_runs",
        "suite_cells", "matrices", "costs", "s3_ledger", "bin_hashes", *VERDICT_TABLES, "tier_cells"}


def sim_tables(cols):
    """The raw tables that are sims' tables, {table: its view's name}."""
    return {t: (t if t not in OWN else f"sim_{t}") for t in sorted(cols) if t not in META}


def main_version():
    """The main tables' version: a digest of the SQL that makes the jobs and
    the experiments (JOBS_SQL, EXPERIMENTS_SQL, RAN, the testbed
    keying) and of the tiers' cells it keys testbed runs by, so a change to
    any makes them again at the next index, the data unchanged."""
    from . import testbed

    text = "\n".join([JOBS_SQL, EXPERIMENTS_SQL, RAN, LOCAL_RUNS, LOCAL_EXP, testbed.cell_sql("raw.tier_cells"),
                      json.dumps(tier_cells(), sort_keys=True)])
    return hashlib.sha256(text.encode()).hexdigest()[:12]


def main_sql(cols, version, tmp, ins, parsed, docs, commits=(), own=None, hidden=None):
    """The main tables, made again, and the views; the doc tables as
    `docs` (docs_of's, with the catalog_info it read, `info`, and whether
    the catalog is new, `fresh`) has them made; the scoring objects, and
    catalog_info's versions of them and of the verdicts, this process's
    where `own` (owns') has them its own, else the catalog's kept, the
    scoring objects marked behind the data (scoring_behind). `cols` and
    `hidden` are counted's: the views leave out the columns hidden names,
    and there is none of a sim table it leaves out."""
    own = own or {"verdicts": True, "scoring": True}
    hidden = hidden or {}
    skipped = ", ".join(q(s) for s in SKIPPED_SIMS)
    from . import testbed

    out = [testbed.cell_sql("raw.tier_cells"), JOBS_SQL.format(csim=sim_case("csim"), promoted=",\n       ".join(
        f"{knob('env', v)} AS {n}" for n, v in PROMOTED.items()),
        job_keys="[" + ", ".join(q(k) for k in JOB_KEYS) + "]", skipped=skipped, ran=ran_sql(cols))]
    line_usd = S3_LINE_USD.format(**{k: repr(v) for k, v in s3_prices().items()})
    out.append(COSTS_SQL.format(line_usd=line_usd))
    out.append(EXPERIMENTS_SQL.format(csim=sim_case("c.sim"), rsim=sim_case("sim"),
                                      job_keys="[" + ", ".join(q(k) for k in JOB_KEYS) + "]", skipped=skipped,
                                      ran=ran_sql(cols), local=LOCAL_RUNS, local_exp=LOCAL_EXP, line_usd=line_usd))
    out.append(AVAILABILITY_SQL.format(days=store.s3_kept_days()))
    out.append(EXP_RUNS_SQL)
    out += commits_sql(tmp, ins, parsed, commits)
    for t, name in sim_tables(cols).items():
        out.append(view_sql(t, cols[t], name, cols.get("viewers", {}), cols.get("arrivals", {}), hidden))
    # A sim table counted leaves out (only skipped sims' runs hold it) has
    # no view, an earlier index's going.
    for name in sim_tables({t: None for t in hidden if t not in cols}).values():
        out.append(f"DROP VIEW IF EXISTS main.{ident(name)};")
    out += rows_views_sql(cols, hidden)
    for t in VERDICT_TABLES:
        if t in cols:
            out.append(f"CREATE OR REPLACE VIEW main.{t}_all AS SELECT x.* {canon(t)};")
            out.append(f"CREATE OR REPLACE VIEW main.{t} AS SELECT * FROM main.{t}_all "
                       f"WHERE verdict_version = (SELECT value FROM raw.info WHERE key = 'verdict_version');")
    info = {"catalog_version": str(CATALOG_VERSION), "verdict_version": version, "main_version": main_version(),
            "analyze_verdict_version": verdict.VERDICT_VERSION, "duckdb_version": store_host.DUCKDB_VERSION,
            "ducklake_version": EXTENSIONS["ducklake"], "sqlite_version": EXTENSIONS["sqlite_scanner"],
            "indexed_at": iso(time.time())}
    if not own["verdicts"]:
        info |= {k: docs["info"][k] for k in ("verdict_version", "analyze_verdict_version") if k in docs["info"]}
    scoring, sv = lake_scoring(cols) if own["scoring"] else ([], None)
    if sv:
        info["scoring_version"] = sv
    if not own["scoring"]:
        info |= {k: docs["info"][k] for k in ("scoring_version",) if k in docs["info"]}
        info["scoring_behind"] = "1"
    # The doc tables: this process's docs where they are main's, or where
    # there are none to keep; else kept, behind the data.
    make = docs["own"] or docs["fresh"]
    if make and docs["version"]:
        info["docs_version"] = docs["version"]
    if make and docs["own"] and docs["main"]:
        info["docs_main"] = docs["main"]
    if not make:
        info |= {k: docs["info"][k] for k in ("docs_version", "docs_main") if k in docs["info"]}
        info["docs_behind"] = "1"
    out.append("DELETE FROM raw.info;")
    out.append("INSERT INTO raw.info VALUES " + ", ".join(f"({q(k)}, {q(v)})" for k, v in info.items()) + ";")
    # The catalogs first: the scoring macros read event_kinds.
    if make:
        out += catalogs_sql(cols, tmp)
    out += scoring
    return out


def lake_scoring(cols):
    """The catalog's scoring objects (scoring_sql, from this checkout's
    suite.py) over the raw tables' columns `cols`, and their
    scoring_version; none, with a warning, when suite.py doesn't load.
    Where scoring_text refuses scoring.sql, which an index checks before it
    changes anything (refused_scoring), the index's refusal, as there:
    scoring.sql changed since. The views main_sql makes of them are the
    database's tables (have), so a macro that needs one the catalog lacks
    fails saying so when called (needed): DuckDB binds a table macro as it
    makes it, and one reading a table that isn't there would fail the
    index."""
    have = {name: set(cols[t]) for t, name in sim_tables(cols).items()} | {t: set(c) for t, c in cols.items()}
    try:
        sv = scoring_version()
        return [scoring_sql(scoring_cols({t: cols.get(t, {}) for t in ("rows", "verdicts")}, have=have))], sv
    except store_host.DuckError as e:
        raise refusal(str(e)) from None
    except Exception as e:
        print(f"index: no scoring macros: suite.py's METRICS don't load ({e})", file=sys.stderr)
        return [], None


def commits_sql(tmp, ins, parsed, runs=()):
    """main.commits: the commits the farm's indexes, the suite's and the
    local runs' (`runs`, those of the sources this index adds) name, from
    git: subject, author, date, whether main holds it, and the local
    branches whose tip it is."""
    shas = set(runs)
    for t in ("farm_index", "runs"):
        # Before the catalog holds the table (or runs their commit column)
        # its query fails.
        with contextlib.suppress(store_host.DuckError):
            shas |= {r["c"] for r in lake(f"SELECT DISTINCT commit AS c FROM raw.{t} WHERE commit IS NOT NULL;")}
    for p, (_, _, kind) in ins.items():
        if kind == "suite_index":
            with contextlib.suppress(OSError, ValueError, AttributeError):
                shas |= {v for v in (json.loads(Path(p).read_text()).get("arms") or {}).values() if v}
    shas |= {r["commit"] for r in parsed if r.get("commit")}
    shas = sorted(s for s in shas if isinstance(s, str) and re.fullmatch(r"[0-9a-f]{7,40}", s))
    recs = []
    if shas:
        def run(*args, stdin=None):
            return subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True, input=stdin).stdout

        known = [line.split()[0] for line in run("cat-file", "--batch-check", stdin="\n".join(shas) + "\n").splitlines()
                 if line.split()[1:2] == ["commit"]]
        main = set(run("rev-list", "main").split())
        tips = collections.defaultdict(list)
        for line in run("for-each-ref", "--format=%(objectname) %(refname:short)", "refs/heads").splitlines():
            sha, _, ref = line.partition(" ")
            tips[sha].append(ref)
        log = run("log", "--no-walk=unsorted", "--format=%H%x1f%cI%x1f%an%x1f%s", *known) if known else ""
        for line in log.splitlines():
            sha, date, author, subject = (line.split("\x1f") + ["", "", ""])[:4]
            recs.append({"sha": sha, "committed_at": date, "author": author, "subject": subject,
                         "on_main": sha in main, "branches": sorted(tips.get(sha, []))})
        got = {r["sha"] for r in recs}
        recs += [{"sha": s, "branches": []} for s in shas if s not in got]
    cols = {"sha": "VARCHAR", "committed_at": "TIMESTAMPTZ", "author": "VARCHAR", "subject": "VARCHAR",
            "on_main": "BOOLEAN", "branches": "VARCHAR[]"}
    out = [f"CREATE OR REPLACE TABLE main.commits ({', '.join(f'{n} {t}' for n, t in cols.items())});"]
    if recs:
        out.append(f"INSERT INTO main.commits BY NAME SELECT * FROM "
                   f"{read_jsonl(jsonl(tmp / 'commits.jsonl', recs), cols)};")
    return out


# --- self-description -----------------------------------------------------------


def either(names):
    """`names` as a list in words: "a, b or c"."""
    names = list(names)
    return names[0] if len(names) == 1 else f"{', '.join(names[:-1])} or {names[-1]}"


def clause(text):
    """A description as a clause: its first letter lower case (but an
    acronym's), its full stop dropped."""
    text = text.strip().rstrip(".")
    if len(text) > 1 and text[0].isupper() and not text[1].isupper():
        text = text[0].lower() + text[1:]
    return text


def verdict_phases():
    """The phases the verdict gives a second: the vocabulary's, but
    query.TAIL (a read's past the verdict's seconds)."""
    return [p for p in vocab.phases() if p != query.TAIL]


def verdict_phases_text():
    """The verdict's phases, each with its description."""
    return either(f"{p} ({clause(vocab.entries('phases')[p]['description'])})" for p in verdict_phases())


def derived_text():
    """The derived kinds, each with what its value holds."""
    return ", ".join(kid + (f" (value: {v})" if (v := vocab.value_text(vocab.kind(kid))) else "")
                     for kid in vocab.derived())


# The catalog's tables: (kind, grain, keys, joins, description). The sims'
# tables add their own, from fields.toml (field_docs); the vocabulary gives
# the kinds and phases.
TABLE_DOCS = {
    "experiments": (
        "table", "an experiment", "exp_id", "experiment_cells, experiment_jobs USING (exp_id)",
        "A suite farm run (kind 'farm'; exp_id its name, as suite.py farm printed it) or a local suite invocation "
        "(kind 'local'; exp_id its cache source, suite/<worktree>/<invocation>, which holds the jobs it ran itself, "
        "not the ones it kept from earlier invocations), or testbed runs taken in together (kind 'local'; exp_id "
        "their source, testbed/<name>: simlab.testbed), or a farm run's testbed runs (kind 'farm'; exp_id "
        "farm/<run>, over its flushes farm/<run>/<host>/<seq>: testbed matrices, which have no suite index). "
        "started_at and finished_at: its own jobs' first and last "
        "ran_at (a farm run's pending index's time before any ran); tiers (a farm run's): suite.py's TIERS, as they "
        "are now, its cells came from, each cell's the tier holding the most of its cells among those with a cell of "
        "its name, test and env (none for a cell whose env no tier's has); seeds; knob (the env variable by sim) and "
        "sets of a --sets run; arms (name: commit; a farm run's from its index, a local one's its jobs' by label) "
        "and arm_labels (experiment_jobs' arms); base: the arm the others are scored against, where its index names "
        "it (a --sets run's first set else); question "
        "(suite.py farm --question); pending: its index still waits for the farm to start it; farm_runs: the farm "
        "runs that ran its matrices (a farm run's testbed runs: its own); cost_usd and s3_usd: a suite farm run's, "
        "every run of those names (a suite farm run's name is its inputs': a rerun resumes it), their costs and S3 "
        "uses (s3's rows), each shared out by the jobs its matrices ran of the name's (a key that arms whose "
        "binaries are the same bytes share ran once, for the matrix of the job that ran it); a farm run's testbed "
        "runs', the runs of its name that ran one of the testbed runs the catalog holds (the same matrices run "
        "again share their name), each whole: a costs line (one controller's, from its start, its line's began, or "
        "for a line from before farm.py wrote one its controller's first ledger line past the line before it and "
        "past the hosts' lines before its first launch, or that launch, its end less its wall_s, the earlier; a "
        "controller that adopted the line before's hosts from that line's end, its own first line where it wrote "
        "one; to its end) with the S3 the ledger holds from its start to the next run of its name's (its pulls "
        "after it too; the name's first run's from the ledger's start; a host's use its largest running total "
        "there less the largest it held in the runs before). A run with no costs line (still running, or a "
        "controller that died before writing one) that ran one of them is one in each gap between the name's "
        "runs, from the ledger's first controller or host line there to the next run's start, its S3 its own; "
        "cost_usd is NULL while a run it takes has no line."),
    "experiment_cells": (
        "table", "an experiment's cell", "exp_id, cell", "experiments USING (exp_id); experiment_jobs USING (exp_id, cell)",
        "A cell as the experiment ran it: sim, test, why, env (its settings: a farm run's, its matrix's [env], "
        "without the settings an arm of its own carries, which farm.py lays over them in that arm's jobs alone: "
        "read those in jobs.env against this env, by experiment_jobs.arm_label), mem_gib (the farm slot's), and "
        "the farm matrix that ran it (<exp_id>-<i>). Cell names repeat across tiers (browsers keeps robust's names "
        "with other settings): (exp_id, cell) is a cell."),
    "experiment_jobs": (
        "table", "an experiment's job", "exp_id, cell, arm_label, seed -> k",
        "jobs and every result table USING (k, src); experiment_cells USING (exp_id, cell)",
        "The jobs an experiment scored, by cell, arm and seed. arm_label is the arm as suite.py and simdb.py name "
        "it (simdb.arm_label): a --sets run's set (the value the job's env gives the run's knob), else the matrix's "
        "arm (a --refs name); ref is the matrix's arm, knob_value the env's value of the knob; src the job's source "
        "(jobs.src), which joins the result tables USING (k, src) and prunes their files; flush the source its "
        "index line names (a local job's src), whose copy's host numbers (job_runs at flush) its experiment's "
        "scores read (arm_side). A job the farm reused "
        "from another run or matrix (reused, its row from flush) counts in each experiment it was reused for, so "
        "a k can be in several experiments and cells. A farm job whose data left S3 stays listed (availability)."),
    "exp_runs": (
        "view", "an experiment's job", "exp_id, cell, arm_label, seed -> k", "as experiment_jobs",
        "experiment_jobs with its jobs' columns (jobs, but k and seed), wall_s and rss_mb its copy's in flush "
        "(job_runs'), which its experiment's scores read: none where the cache holds no copy there."),
    "jobs": (
        "table", "a job", "k", "every table USING (k, src); commits ON commits.sha = jobs.commit",
        "Every job the cache or the farm's indexes know but the ppspp sim's: sim ('strims-sim'), test, seed, commit (the "
        "one its binary was built from: a farm job's from its index, a local one's from its run), dirty (whether "
        "the working tree's changes to that commit's build inputs went into the binary; false for the farm's, "
        "which builds commits alone) and binary_sha256, env (its settings, MAP) and knobs promoted from it "
        "(transport: 'tcp' or 'webrtc' (rtc_browsers the browsers) or NULL for the sim's own model; known_uplink, "
        "arrivals, depart and exp: the sim's STRIMS_SIM_* settings), env_hash (its settings but seed and "
        "output, so equal settings match across experiments), trace and reads_hash (the digests a rerun must "
        "reproduce), wall_s and rss_mb (its host's numbers as src's copy holds them, job_runs at src, which "
        "job_metrics scores; none where the cache holds no copy; raw.farm_index has its index lines' own), "
        "ran_at, and src: the cache source its tables come from "
        "(simdb.py's source_ranks: the one holding the most tables, then the later flush, then the later seq), or "
        "the farm flush that holds them when the cache doesn't (cached false). tables: the tables src holds; "
        "stored_cell and stored_arm: the cell (a farm matrix, or a local cell) and arm its source stored it under; "
        "bin_ms: its bins' width."),
    "commits": (
        "table", "a commit", "sha", "jobs ON jobs.commit = commits.sha; experiments' arms values",
        "The commits the jobs and the experiments' arms name, from git: subject, author, committed_at, "
        "on_main (main holds it), branches (the local branches whose tip it is). One git doesn't know has NULLs."),
    "costs": (
        "view", "a farm run's cost line", "farm_run", "experiments' farm_runs",
        "The farm's cost of each run (target/sim-farm/costs.jsonl), a controller's run a row: cost_usd (boot, "
        "busy and idle), its jobs, wall time, instances, s3_usd (the S3 its line holds: the ledger's from its "
        "controller's start, its began, to its end; a line without its began holds every run of its name's until "
        "its end, so a rerun of the same matrices reads high there, where experiments' s3_usd takes each run's own "
        "window of the ledger) and the estimate's cost."),
    "s3": (
        "view", "a farm run's S3 use", "farm_run", "costs USING (farm_run)",
        "The farm's S3 ledger (target/sim-farm/s3.jsonl) as farm.py reads it (s3_uses), a row a use, its "
        "requests and bytes priced as farm.py prices them (cost_usd), so a run's rows sum to its S3 cost: each "
        "controller line, pull line (source 'controller', 'pull') or other as it is, and of each host's lines "
        "(source 'host'), every one its running total of the run so far, the largest (PUT/POST/LIST requests "
        "plus bytes in; the later line on a tie)."),
    "availability": (
        "table", "a job's table", "k, tbl", "jobs USING (k, src)",
        "Where each job's tables are: state 'local' (the catalog holds tbl of the job's source), 's3' (a farm flush "
        "of it lists tbl and S3 still keeps it: fetch copies it in) or 'expired' (S3 kept it 7 days); src the "
        "source, bytes its file's size (the flush's, shared by its jobs). A job no cache source ever held has "
        f"'sim-data' (its flush's tables) and, where its samples landed, 'sim-samples' "
        f"({', '.join(store_host.SAMPLE_TABLES)})."),
    "rows": (
        "view", "a job", "k", "jobs USING (k, src)",
        "Each job's row (the sims' one-line JSON result), a column a field: numbers DOUBLE, lists of them "
        "DOUBLE[], strings VARCHAR. Fields a sim or a commit doesn't write are NULL. metric_catalog describes each. "
        "A field fields.toml renames (a retired name whose replacement means the same) reads under its current "
        "name for the sims it's renamed for; raw.rows holds the rows as written."),
    "scalars": (
        "view", "a number of a job's row", "k, name", "jobs USING (k, src)",
        "The rows' numbers in long form, as simdb.py folds them: bools 1.0, list elements name[i], non-finite "
        "numbers and strings left out; a renamed field under its current name, as in rows."),
    "verdicts": (
        "view", "a job", "k", "jobs USING (k, src)",
        "simlab.verdict's verdict and run metrics of each job (simdb.py's derived `verdicts`), of the current "
        "verdict_version: onset (the first unhealthy trigger's second), trees, delivery, latency (each trigger's "
        "onset), recovered, absorbing, feasible ('True', 'False' or 'step'), unhealthy (the share of unhealthy "
        "seconds), lag_p50, lag_max, collapsed (an unhealthy spell of COLLAPSED_SECS lasting past startup_s), "
        "startup_s, then verdict.run_metrics' columns. verdicts_all holds every version kept."),
    "verdict_seconds": (
        "view", "a job's second", "k, sec", "jobs USING (k, src); seconds USING (k, src, sec)",
        f"Each second's verdict: phase, the vocabulary's: {verdict_phases_text()}; healthy and what judged it "
        "(trees_bad, deliv_bad, lag_high, lag_rise), hit_share, delivery and lag_q (the honest viewers' q0.9 lag)."),
    "episodes": (
        "view", "a job's spell", "k, kind, start", "jobs USING (k, src)",
        "A run's healthy, unhealthy and collapse spells: [start, stop) seconds, len."),
    "derived_events": (
        "view", "a job's derived event", "k, sec, kind", "jobs USING (k, src)",
        f"verdict.events, the vocabulary's derived kinds (event_kinds' sim 'derived'): {derived_text()}."),
    "viewer_phases": (
        "view", "a viewer's span of one phase", "k, viewer, start",
        "jobs USING (k, src); viewer_seconds, reads (t_ms // 1000) and stalls ON (k, src, viewer) with start <= "
        "sec < stop",
        "Each viewer's phases (verdict.viewer_phases), which viewer_phases_of(runs) reads a viewer-second's phase "
        "from (tail past the verdict's seconds): [start, stop) "
        "seconds in phase, the seconds it was there any part of, within the verdict's seconds: each incarnation's "
        "from its join's second (0 for a viewer there from the start) to its departure's, leave's or crash's. A "
        "second's phase is the window that holds it of the run's and the viewer's own joins' (phase_windows; the "
        "verdict's rule, verdict.timeline): startup while its own join's window holds it (each incarnation's), "
        "else the run's verdict_seconds phase. Every viewer's, the hostile too (viewers.hostile)."),
    "phase_windows": (
        "view", "a job's phase window", "k, anchor_s, kind", "jobs USING (k, src); viewer_phases ON (k, src) with "
        "phase and anchor_s <= viewer_phases.start + 0.5 < stop_s",
        "The windows the verdict's phases come from (verdict.timeline), unresolved, to explain a phase: one for "
        "the stream's start (kind start, the run's startup), then one for each event of a kind that anchors a "
        "phase (event_kinds' scenario kinds; the vocabulary's phase, until and horizon_s), at t > 0: kind, node "
        "(NULL for the start's), viewer (a join's viewer, whose own startup it is; NULL for a window of the run's), "
        "phase (a level's, uplink_rate's or rate_limit's, after_down or after_up by its value against the node's "
        "previous level), anchor_s (its event's time), end_s (a span's end: its until event's time, NULL without "
        "one or for a step), stop_s (when it stops holding seconds: anchor_s, or end_s or the run's end for a "
        "span, plus horizon_s) and horizon_s. A second k is in a window when anchor_s <= k + 0.5 < stop_s; of "
        "those holding it, the one whose latest event (end_s once it came, else anchor_s) is latest wins, a tie "
        "to the kind the vocabulary lists first. A series without events implies its windows: the viewers' "
        "joins and departures from their stays, the seed's uplink levels from seed_up."),
    "catalog_info": (
        "view", "a setting", "key", "",
        "The catalog's versions (catalog_version, verdict_version: the current verdicts', "
        "analyze_verdict_version: simlab.verdict's VERDICT_VERSION, the DuckDB and extension builds) and when it "
        "was last indexed."),
    "metric_catalog": (
        "table", "a column or metric", "tbl, name", "table_catalog ON table_catalog.name = metric_catalog.tbl",
        "Every column of the result tables and every suite.py metric (tbl 'suite'): type, unit (from its name), "
        "description (the sims' and simlab.verdict's docs), better ('lower', 'higher' or NULL), kind ('ratio' or "
        "'diff'), "
        "tie (the band suite.py calls a tie), guard (how suite.py's arm_score uses it), the fields a suite metric "
        "reads and its source, the sims that write it, and when it was first and last seen."),
    "event_kinds": (
        "table", "an event kind of a sim", "kind, sim", "events, derived_events ON kind",
        "Every kind of the vocabulary (crates/strims-wan/vocab.toml), a row for each sim whose runs may hold it "
        "(sim 'derived' for derived_events'; every sim for a kind only other builds write, under its knob), and "
        "each kind a sim's events hold that the vocabulary doesn't give that sim (documented false, the rest "
        f"NULL): class ({either(vocab.CLASSES)}), scope (whose seconds a scenario kind bears on: run, every "
        "viewer's, or viewer, its node's viewer's alone, as a join's), description, what node, peer, value "
        "(value_meaning, its unit after it) and detail hold, details (detail's values), notes (that sim's, where "
        "its kind differs), env_gate (the knob a sim writes it under), replaced_by (a retired kind's current id "
        "for that sim: its events of that sim read as that kind's in events.kind, written_kind keeping the id; "
        "strims-sim's parent_lost of value -1 as parent_departed), documented, n (how many events: "
        "0 for a kind no run has written), and when first and last seen."),
    "table_catalog": (
        "table", "a table", "name", "metric_catalog ON metric_catalog.tbl = table_catalog.name",
        "This list: each table's grain, keys, joins and description."),
}
# The sims' tables' registries, as fields.toml's tables declare them (read
# as this module loads): what each one's view changes, its keys and its
# joins.
TABLE_DOCS_OF = vocab.fields(FIELDS)["tables"]
NORMALIZED = {t: e["normalized"] for t, e in TABLE_DOCS_OF.items() if e.get("normalized")}
STANDARD_KEYS = {t: e["keys"] for t, e in TABLE_DOCS_OF.items() if e.get("keys")}
STANDARD_JOINS = {t: e["joins"] for t, e in TABLE_DOCS_OF.items() if e.get("joins")}
# The verdict tables' columns (verdict.DERIVED's, the verdicts'): a
# column's doc by its name, or by `table.column` where the name means
# another thing in each table (kind, sec, start, stop).
VERDICT_DOCS = {
    "onset": "the first second a trigger held (trees, delivery or latency), NULL if none",
    "trees": "the first second of TREES_SECS with the smoothed hit share under TREES_SHARE; NULL under another "
             "controller than the legacy one, whose series has no hits",
    "delivery": "the first second the delivery share fell under DELIVERY_SHARE",
    "latency": "the first second of LAG_HIGH_SECS of lag past LAG_HIGH_MS or rising past LAG_SLOPE",
    "recovered": "the first second of RECOVER_SECS healthy ones after the onset",
    "absorbing": "it never recovered, or only ABSORB_SECS past the seed's last step up",
    "feasible": "whether the seed's uplink could carry the stream ('True', 'False', 'step')",
    "unhealthy": "the share of unhealthy seconds", "lag_p50": "the median of the lag q0.9 series",
    "lag_max": "the largest lag q0.9", "collapsed": "an unhealthy spell of COLLAPSED_SECS lasting past startup_s",
    "startup_s": "the seconds a collapse must last past: those the run's startup holds from the stream's start "
                 "(STARTUP_SECS, fewer when another phase window takes over sooner)",
    "viewer": "the viewer (viewers.viewer); in phase_windows a join's, whose own startup it is, NULL for the run's",
    "node": "the node of the window's event (events.node, strims-sim's host); NULL for the start's",
    "anchor_s": "when the window's event came, s from the stream's start",
    "end_s": "when a span's until event came, s from the stream's start; NULL for a step, a level or no end",
    "stop_s": "when the window stops holding seconds: its anchor (a span's end, or the run's end) plus horizon_s",
    "horizon_s": "how long the window lasts past its anchor, or past its span's end (the vocabulary's horizon_s)",
    "phase": f"{either(verdict_phases())}: the vocabulary's phases, as the table's description gives them",
    "healthy": "no trigger held this second",
    "trees_bad": "the smoothed hit share under TREES_SHARE; false where it is NULL (under another controller than "
                 "the legacy one, every second)",
    "deliv_bad": "the delivery share under DELIVERY_SHARE", "lag_high": "the lag q0.9 past LAG_HIGH_MS",
    "lag_rise": "the lag rising past LAG_SLOPE ms/s over LAG_SLOPE_SECS while past LAG_SLOPE_FLOOR_MS",
    "hit_share": "the honest viewers' hits over what they needed, smoothed; NULL for a second without hits (the "
                 "series' -1 or none: under another controller than the legacy one, every second)",
    "lag_q": "the honest present viewers' p90 lag (simlab.sketch's), ms",
    "verdict_version": "the verdicts' version (simdb.derived_version)",
    # derived_events (verdict.events)
    "derived_events.sec": "when the event came, s from the stream's start: an uplink step at its time, a collapse "
                          "at its first second, the others at their second (start at 0)",
    "derived_events.kind": "which derived kind (event_kinds' sim 'derived'): start, the seed's uplink steps "
                           "(seed_down, seed_up), the viewers present rising or falling (present_join, "
                           "present_leave), the verdict's onset and recovered, and each collapse",
    "derived_events.value": "a step's new uplink over the old (seed_down, seed_up), how many viewers came or went "
                            "(present_join, present_leave), a collapse's length in seconds; NULL for start, onset "
                            "and recovered",
    # episodes (verdict.episodes)
    "episodes.kind": "healthy or unhealthy, a run of such seconds; collapse, an unhealthy one of COLLAPSED_SECS or "
                     "more that lasts past the run's startup, listed again as a collapse (the vocabulary's "
                     "episodes)",
    "episodes.start": "the spell's first second, from the stream's start",
    "episodes.stop": "the second after its last: its seconds are start <= sec < stop",
    "episodes.len": "its length in seconds, stop - start",
    # phase_windows (verdict.phase_windows)
    "phase_windows.kind": "the kind of the event that opened the window: start for the stream's start's, else a "
                          "scenario kind that anchors a phase (the vocabulary's phase, until and horizon_s)",
    # verdict_seconds and viewer_phases
    "verdict_seconds.sec": "the second, from the stream's start: second k is [k, k + 1) s after it, as seconds' "
                           "sec counts it",
    "viewer_phases.start": "the span's first second, from the stream's start",
    "viewer_phases.stop": "the second after its last: the viewer's seconds start <= sec < stop are in its phase",
}
# event_kinds' columns from the vocabulary, as kind_docs gives them.
KIND_COLS = {"kind": "VARCHAR", "sim": "VARCHAR", "class": "VARCHAR", "scope": "VARCHAR",
             "description": "VARCHAR", "value_meaning": "VARCHAR", "node": "VARCHAR", "peer": "VARCHAR",
             "detail": "VARCHAR", "details": "VARCHAR[]", "notes": "VARCHAR", "env_gate": "VARCHAR",
             "replaced_by": "VARCHAR"}
# The sim event_kinds names derived_events' kinds by.
DERIVED_SIM = "derived"


def kind_docs():
    """event_kinds' records of the vocabulary's kinds, retired ones too: a
    kind's for each sim whose runs may hold it (vocab.holders), with that
    sim's note and replacement; a derived kind's for DERIVED_SIM."""
    out = []
    for kid in [*vocab.kinds(), *vocab.retired()]:
        k = vocab.kind(kid)
        for sim in [DERIVED_SIM] if k["class"] == "derived" else vocab.holders(kid):
            out.append({"kind": kid, "sim": sim, "class": k["class"], "scope": vocab.scope(kid),
                        "description": k["description"],
                        "value_meaning": vocab.value_text(k), "node": k.get("node"), "peer": k.get("peer"),
                        "detail": k.get("detail"), "details": k.get("details"), "notes": vocab.notes(kid, sim),
                        "env_gate": k.get("env_gate"),
                        "replaced_by": vocab.current(kid, sim) if "replaced_by" in k else None})
    return out


def catalogs_sql(cols, tmp, recount=True):
    """metric_catalog, event_kinds and table_catalog, made again over the
    columns `cols` (counted's): the events of each kind counted again, or
    without `recount` kept as event_kinds holds them (the runs unchanged).
    The sims a column names, and when the sources holding it were made,
    are the jobs' sims' (not SKIPPED_SIMS')."""
    docs = field_docs()
    out = []
    # table_catalog
    tables = []
    for name, (kind, grain, keys, joins, desc) in TABLE_DOCS.items():
        tables.append({"name": name, "kind": kind, "grain": grain, "keys": keys, "joins": joins, "description": desc})
    for t, view in sim_tables(cols).items():
        grain, desc = docs["tables"].get(t, (f"a row of {t}", f"A sim's {t} table."))
        if t in NORMALIZED:
            desc += f" Normalized: {NORMALIZED[t]}"
        tables.append({"name": view, "kind": "view", "grain": grain, "keys": STANDARD_KEYS.get(t, "k"),
                       "joins": STANDARD_JOINS.get(t, "jobs USING (k)"), "description": desc})
    tables += scoring_docs()
    tcols = {"name": "VARCHAR", "kind": "VARCHAR", "grain": "VARCHAR", "keys": "VARCHAR", "joins": "VARCHAR",
             "description": "VARCHAR"}
    out.append(f"CREATE OR REPLACE TABLE main.table_catalog AS SELECT * FROM "
               f"{read_jsonl(jsonl(tmp / 'table_catalog.jsonl', tables), tcols)};")
    # metric_catalog: a sims' table's columns and the rows' fields as
    # fields.toml declares them, the unit unit_of's where it declares none
    rdocs = {n: d for n, (d, _) in docs["rows"].items()}
    mdocs = {n: d for n, (d, _) in run_metric_docs().items()}
    munits = {n: u for n, (_, u) in run_metric_docs().items() if u}
    metrics = suite_metrics()
    plain, guard = {}, guards()
    for name, fields, better, kind, tie, text, *_ in metrics:
        if PLAIN.match(text):
            for f in fields:
                plain.setdefault(f, (better, kind, tie, name))
    recs = []
    names = {"rows": "rows", **sim_tables(cols)}
    for t, view in [*names.items(), *((v, v) for v in VERDICT_TABLES)]:
        own = docs["rows"] if t == "rows" else docs["columns"].get(t, {})
        for c in cols.get(t, {}):
            if c in ("k", "src"):
                continue
            if t in VERDICT_TABLES:
                desc = VERDICT_DOCS.get(f"{t}.{c}") or VERDICT_DOCS.get(c) or mdocs.get(c) or rdocs.get(c)
                unit = munits.get(c)
            else:
                desc, unit = own.get(c, (None, None))
            better, kind, tie, metric = plain.get(c, (None, None, None, None))
            recs.append({"name": c, "tbl": view, "type": cols[t][c], "unit": unit or unit_of(c), "description": desc,
                         "better": better, "kind": kind, "tie": tie, "guard": guard.get(metric or c),
                         "fields": None, "source": None, "metric": metric})
    # a scored metric's own description, else its first field's (a row's,
    # a run metric's, a verdict's), then how it scores (its note)
    for name, fields, better, kind, tie, text, desc, note, unit in metrics:
        desc = desc or next((d for f in fields if (d := rdocs.get(f) or mdocs.get(f) or VERDICT_DOCS.get(f))), None)
        if note:
            desc = f"{desc} {note}" if desc else note
        recs.append({"name": name, "tbl": "suite", "type": "DOUBLE", "unit": unit, "description": desc,
                     "better": better, "kind": kind, "tie": tie, "guard": guard.get(name),
                     "fields": fields, "source": text, "metric": name})
    collapsed, lake_metrics, dimensions = lake_docs()
    recs.append({"name": "collapsed", "tbl": "suite", "type": "BOOLEAN", "unit": None,
                 "description": collapsed["description"], "better": collapsed["better"], "kind": collapsed["kind"],
                 "tie": None, "guard": guard["collapsed"], "fields": ["collapsed"], "source": collapsed["macro"],
                 "metric": "collapsed"})
    # the lab's macro metrics (tbl 'lake'), and the dimensions results are
    # cut by (tbl 'dimension': fields their values, source what gives them)
    for name, e in lake_metrics.items():
        recs.append({"name": name, "tbl": "lake", "type": None, "unit": e.get("unit"),
                     "description": e["description"], "better": None, "kind": None, "tie": None, "guard": None,
                     "fields": None, "source": e["macro"], "metric": None})
    for name, e in dimensions.items():
        values = e.get("values")
        recs.append({"name": name, "tbl": "dimension", "type": None, "unit": None, "description": e["description"],
                     "better": None, "kind": None, "tie": None, "guard": None,
                     "fields": None if values is None else [str(v) for v in values] if isinstance(values, list)
                     else [values], "source": e.get("column") or e.get("macro"), "metric": None})
    mcols = {"name": "VARCHAR", "tbl": "VARCHAR", "type": "VARCHAR", "unit": "VARCHAR", "description": "VARCHAR",
             "better": "VARCHAR", "kind": "VARCHAR", "tie": "DOUBLE", "guard": "VARCHAR", "fields": "VARCHAR[]",
             "source": "VARCHAR", "metric": "VARCHAR"}
    view_of = " ".join(f"WHEN f.tbl = {q(t)} THEN {q(v)}" for t, v in names.items())
    out.append(f"""CREATE OR REPLACE TABLE main.metric_catalog AS
WITH seen AS (
    SELECT CASE {view_of} ELSE f.tbl END AS tbl, f.name, list_distinct(flatten(list({unskipped('f.sims')}))) AS sims,
           min(TRY_CAST(s.manifest_at AS TIMESTAMPTZ)) AS first_seen,
           max(TRY_CAST(s.manifest_at AS TIMESTAMPTZ)) AS last_seen
    FROM raw.fields f LEFT JOIN raw.sources s USING (src) WHERE NOT {skipped_only('f.sims')} GROUP BY ALL)
SELECT d.name, d.tbl, d.type, d.unit, d.description, d.better, d.kind, d.tie, d.guard, d.fields, d.source,
       d.metric, list_sort(s.sims) AS sims, s.first_seen, s.last_seen
FROM {read_jsonl(jsonl(tmp / 'metric_catalog.jsonl', recs), mcols)} d LEFT JOIN seen s USING (tbl, name)
ORDER BY d.tbl, d.name;""")
    # event_kinds: the vocabulary's kinds, and the kinds the runs hold that
    # it lacks (undocumented warns of them)
    seen = []
    if not recount:
        seen.append("SELECT sim, kind, n, first_seen, last_seen FROM main.event_kinds WHERE n > 0")
    elif "events" in cols:
        # A run's kinds are its vocabulary's (a testbed run's, strims-sim's).
        vsim = " ".join(f"WHEN {q(a)} THEN {q(b)}" for a, b in verdict.VOCAB_SIMS.items())
        seen.append(f"SELECT CASE j.sim {vsim} ELSE j.sim END AS sim, e.kind, count(*) AS n, "
                    "min(j.ran_at) AS first_seen, max(j.ran_at) AS last_seen "
                    "FROM raw.events e JOIN main.jobs j USING (k, src) GROUP BY ALL")
    if recount and "derived_events" in cols:
        seen.append(f"SELECT {q(DERIVED_SIM)} AS sim, e.kind, count(*) AS n, min(j.ran_at) AS first_seen, "
                    "max(j.ran_at) AS last_seen "
                    "FROM main.derived_events e JOIN main.jobs j USING (k) GROUP BY ALL")
    seen_sql = " UNION ALL ".join(seen) or ("SELECT NULL::VARCHAR AS sim, NULL::VARCHAR AS kind, 0::BIGINT AS n, "
                                            "NULL::TIMESTAMPTZ AS first_seen, NULL::TIMESTAMPTZ AS last_seen WHERE false")
    doc_cols = ", ".join(f"d.{ident(c)}" for c in KIND_COLS if c not in ("kind", "sim"))
    out.append(f"""CREATE OR REPLACE TABLE main.event_kinds AS
WITH seen AS ({seen_sql}),
doc AS (SELECT * FROM {read_jsonl(jsonl(tmp / 'event_kinds.jsonl', kind_docs()), KIND_COLS)})
SELECT coalesce(d.kind, s.kind) AS kind, coalesce(d.sim, s.sim) AS sim, {doc_cols},
       d.kind IS NOT NULL AS documented, coalesce(s.n, 0) AS n, s.first_seen, s.last_seen
FROM doc d FULL JOIN seen s ON s.kind = d.kind AND s.sim = d.sim ORDER BY sim, kind;""")
    return out


def undocumented():
    """The kinds event_kinds holds that the vocabulary doesn't give the
    sims whose events hold them, {kind: [sim]}."""
    out = {}
    for r in lake("SELECT kind, sim FROM event_kinds WHERE NOT documented ORDER BY kind, sim;"):
        out.setdefault(r["kind"], []).append(r["sim"])
    return out


def skipped_list():
    """SKIPPED_SIMS as a SQL list."""
    return "[" + ", ".join(q(s) for s in SKIPPED_SIMS) + "]"


def unskipped(sims):
    """SQL: `sims`, a raw.fields record's list of sims, without the skipped
    sims (SKIPPED_SIMS)."""
    return f"list_filter({sims}, sim_ -> sim_ IS NULL OR NOT list_contains({skipped_list()}, sim_))"


def skipped_only(sims):
    """SQL: whether `sims`, a raw.fields record's list of sims, names
    skipped sims alone: false for a record of no sim known."""
    return f"coalesce(len({sims}) > 0 AND len({unskipped(sims)}) = 0, false)"


def fields_held(add=None, gone=None):
    """What raw.fields' records say of each name, {(table, name): (alone,
    among)}: alone where every record of it names skipped sims alone
    (skipped_only), among where every one names a skipped sim. With `add`
    a relation of records beside them, and `gone` one of (src, tbl) whose
    records leave: the index's transaction's, before it commits."""
    recs = "SELECT src, tbl, name, sims FROM raw.fields"
    if gone:
        recs += f" ANTI JOIN {gone} USING (src, tbl)"
    if add:
        recs += f" UNION ALL BY NAME SELECT src, tbl, name, sims FROM ({add})"
    return {(r["tbl"], r["name"]): (r["alone"], r["among"]) for r in lake(
        f"SELECT tbl, name, bool_and({skipped_only('sims')}) AS alone, "
        f"bool_and(coalesce(list_has_any(sims, {skipped_list()}), false)) AS among FROM ({recs}) GROUP BY ALL;")}


def skipped_names(held, decl=None):
    """The fields and columns only skipped sims' runs hold, {table: {name}},
    of `held` (fields_held's; `decl` vocab.declared's of fields.toml, read
    now where None). A row field's record names the sims whose rows hold
    it, so a field is theirs where every record of it names them alone. A
    table's record is its source's, which names each sim the source's runs
    have: a source of a skipped sim's jobs and another's names both for
    each column, either's jobs holding it. So a column is theirs where every
    record of it names them alone, or where every one names them and
    fields.toml, which declares no skipped sim's names, doesn't declare it.
    The views, the doc tables and undeclared leave them out (counted): sim
    data is ephemeral, and no source has held such jobs since the lab
    stopped running those sims."""
    decl = decl or vocab.declared(doc=tomllib.loads(Path(FIELDS).read_text()))
    out = {}
    for (t, n), (alone, among) in held.items():
        if n not in ("k", "src") and (alone or t != "rows" and among and n not in decl["columns"].get(t, {})):
            out.setdefault(t, set()).add(n)
    return out


def counted(cols, skipped):
    """The raw tables' columns `cols` ({table: {name: type}}) as the views
    and the doc tables take them, without `skipped`'s names
    (skipped_names'), a sim table with none but k and src left without;
    and the columns left out, {table: [name]}, a sim table left out
    with every one of its own."""
    shown, hidden = {}, {}
    for t, c in cols.items():
        keep = {n: ty for n, ty in c.items() if n not in skipped.get(t, ())}
        if len(keep) < len(c):
            hidden[t] = [n for n in c if n not in keep]
        if set(keep) - {"k", "src"} or t in META:
            shown[t] = keep
    return shown, hidden


def undeclared():
    """The fields and columns the sources hold (raw.fields) that fields.toml
    doesn't declare for any sim or line, {table: [name]}, the rows' as
    `rows`: undocumented in metric_catalog until it does. Those only
    skipped sims' runs hold (skipped_names) aren't among them."""
    decl = vocab.declared(doc=tomllib.loads(Path(FIELDS).read_text()))
    tables = set(decl["columns"]) | set(sim_tables(lake_columns()))
    held = fields_held()
    skipped = skipped_names(held, decl)
    out = {}
    for t, c in sorted(held):
        if c in ("k", "src") or (t != "rows" and t not in tables) or c in skipped.get(t, ()):
            continue
        if c not in (decl["rows"] if t == "rows" else decl["columns"].get(t, {})):
            out.setdefault(t, []).append(c)
    return out


def verdict_gaps():
    """The verdict tables' columns metric_catalog holds without a doc,
    {table: [column]}: catalog.VERDICT_DOCS and metrics.toml's run_metrics
    document them."""
    out = {}
    for r in lake("SELECT tbl, name FROM metric_catalog WHERE description IS NULL ORDER BY tbl, name;"):
        if r["tbl"] in VERDICT_TABLES:
            out.setdefault(r["tbl"], []).append(r["name"])
    return out


def names_text(names, most=8):
    return ", ".join(names[:most]) + (f" and {len(names) - most} more" if len(names) > most else "")


def warn_branch_ids(held=False):
    """Warns on stderr of the jobs that ran with the scheduler log on
    (SIM_SPEC) whose events hold parent_lost: a branch older than the
    vocabulary wrote them, whose scheduler named a parent's channel
    closing (parent_channel_closed's meaning) by that id too. The views
    read such rows as departures all the same (query.current_kind_sql),
    so the jobs want running again on a branch rebased onto it. It names
    the first few jobs' keys, or with `held` (a held use's private
    catalog, whose keys name its cells and seeds) their count alone."""
    try:
        r = lake("SELECT count(*) AS n, count(DISTINCT e.k) AS jobs, list(DISTINCT e.k ORDER BY e.k)[:3] AS some "
                 "FROM raw.events e SEMI JOIN (SELECT k, src FROM main.jobs WHERE "
                 f"coalesce({knob('env', 'SPEC')}, '') NOT IN ('', '0')) j USING (k, src) "
                 "WHERE e.kind = 'parent_lost';")[0]
    except store_host.DuckError:
        return
    if r["n"]:
        some = "" if held else f" ({', '.join(r['some'])}{', ...' if r['jobs'] > 3 else ''})"
        print(f"index: {r['n']} parent_lost events in {r['jobs']} jobs that ran with SIM_SPEC{some}: a branch older "
              "than the vocabulary wrote them, under which the id also names a parent's channel closing; the views "
              "read them as departures: run them again on a branch rebased onto the vocabulary", file=sys.stderr)


def warn_not_ran(held=False):
    """Warns on stderr of the testbed runs the jobs leave out for a node
    that never ran (RAN), naming the first few's sources, or with `held`
    (a held use's private catalog, whose sources could name its cells)
    their count alone."""
    try:
        r = lake(f"SELECT count(*) AS n, list(DISTINCT split_part(src, '/', 1) || '/' || split_part(src, '/', 2))[:3] "
                 f"AS some FROM raw.runs r WHERE NOT {RAN};")[0]
    except store_host.DuckError:
        return
    if r["n"]:
        print(f"index: {r['n']} testbed runs with a node that never ran aren't jobs (no seconds of their own"
              f"{'' if held else ': ' + ', '.join(r['some'])})", file=sys.stderr)


def warn_undocumented():
    """Warns on stderr of each kind of undocumented's, a kind the sims
    write that the vocabulary should name; of each table's fields or
    columns undeclared's, which fields.toml should declare; and of each
    verdict table's columns without a doc (verdict_gaps)."""
    for kind, sims in undocumented().items():
        print(f"index: event kind {kind} ({', '.join(sims)}) isn't in the vocabulary, "
              f"{vocab.DOCUMENT.relative_to(ROOT)}", file=sys.stderr)
    for t, names in undeclared().items():
        print(f"index: {t}'s {'fields' if t == 'rows' else 'columns'} {names_text(names)} aren't declared in "
              f"{relative(FIELDS)}", file=sys.stderr)
    for t, names in verdict_gaps().items():
        print(f"index: {t}'s columns without a doc (catalog.VERDICT_DOCS or metrics.toml's run_metrics): "
              f"{names_text(names)}", file=sys.stderr)


# --- scoring ----------------------------------------------------------------------

SCORING = Path(__file__).with_name("sql") / "scoring.sql"
# A metric's SQL reads a job's row (r), verdict (v) and job (j).
FIELD = re.compile(r"\b([rvj])\.([a-z_][a-z0-9_]*)\b")
CONST = re.compile(r"@\{([a-z_][a-z0-9_]*)\}")
ROW_FIELD = re.compile(r"@\{r\.([a-z0-9_]+)\}")
MACRO = re.compile(r"^CREATE OR REPLACE (MACRO|TABLE|VIEW) ([a-z_0-9]+)\s*(\([^)]*\))?", re.M)
TEMP = re.compile(r"^CREATE OR REPLACE (MACRO|TABLE|VIEW) ", re.M)
# A scoring.sql statement's comment line (`-- needs: ...`) naming the
# tables (table, or table.column) it reads that a catalog indexed by older
# code may lack.
NEEDS = re.compile(r"needs: (.+)")
# A scoring.sql statement's end: the `;` ending a line (one inside a
# string, an error's text, ends none).
STATEMENT_END = re.compile(r";[ \t]*$", re.M)
# A table macro's columns where its needs are missing: no rows of them,
# its `-- else none:` lines' columns in order.
ELSE_NONE = re.compile(r"else none: (.+)")
# A table macro's one column where its needs are missing: a row naming
# each need missing (`-- else lacking: name`), a VARCHAR.
ELSE_LACKING = re.compile(r"else lacking: ([a-z_][a-z0-9_]*)\s*$")
# The main tables an index makes by its own SQL whatever the raw tables
# hold (JOBS_SQL's jobs, experiment_jobs), with the columns that SQL gives
# them: a need of one holds where `have` doesn't list it, as an index's
# (the raw tables' columns) doesn't, and is checked where `have` does.
MADE = {"jobs", "experiment_jobs"}
# A name as SQL writes one: quoted, or bare.
SQL_NAME = r'"(?:[^"]|"")*"|[a-z_][a-z0-9_]*'
# A statement making a macro (DuckDB's MACRO or FUNCTION: TEMP or not, IF
# NOT EXISTS or not, its name in a schema or not), up to its first
# parameter list's `(`; its name, group 1.
MACRO_DEF = re.compile(rf"\bCREATE\s+(?:OR\s+REPLACE\s+)?(?:TEMP(?:ORARY)?\s+)?(?:MACRO|FUNCTION)\s+"
                       rf"(?:IF\s+NOT\s+EXISTS\s+)?(?:(?:{SQL_NAME})\s*\.\s*)*({SQL_NAME})\s*\(", re.I)
# A string literal or a quoted name, and a comment: what nested_defaults
# reads a statement's structure without (masked).
SQL_OPAQUE = re.compile(r"'(?:[^']|'')*'|\"(?:[^\"]|\"\")*\"|--[^\n]*|/\*.*?\*/", re.S)
# What macro_params splits a statement at, and the depth each bracket
# moves it by (a list's and a struct's commas are their own).
SQL_PUNCT = re.compile(r"[()\[\]{},;]")
DEPTH = {"(": 1, "[": 1, "{": 1, ")": -1, "]": -1, "}": -1}
# A default's type (DuckDB's typeof) that DuckLake (ducklake ac7595b0 over
# DuckDB 1.5.6) commits and then can't read back: a list, a struct or a
# map, however written ([100, 400], NULL::INT[], string_split(...),
# {'a': 1}). The session's next statement and every later ATTACH of the
# catalog fail (INTERNAL Error: Attempting to dereference an optional
# pointer that is not set) until the catalog is made again from the
# cache. A scalar or string default reads back; a fixed-size array, a
# union or a bare NULL fails the commit, which writes nothing.
NESTED_TYPE = re.compile(r"\[\]$|^(?:STRUCT|MAP)\(")


def masked(text):
    """`text` with its comments blanked (plain), and with its string
    literals' and quoted names' insides blanked too (code), offsets
    kept."""
    def blank(s):
        return re.sub(r"[^\n]", " ", s)

    def keep(m, inside):
        s = m.group()
        return (s[0] + inside(s[1:-1]) + s[-1]) if s[0] in "'\"" else blank(s)

    return SQL_OPAQUE.sub(lambda m: keep(m, str), text), SQL_OPAQUE.sub(lambda m: keep(m, blank), text)


def unquoted(name):
    return name[1:-1].replace('""', '"') if name.startswith('"') else name


def macro_params(code, at):
    """The spans of the parameters of the macro statement in `code`
    (masked's) whose first parameter list opens at `at`: those of that
    list and of each overload's (a `(` at the statement's top level right
    after a comma there), each split at its list's own commas, to the
    statement's top-level `;`. A parameter list's `name := ...` sits at
    its top level, so a call's named argument in a body isn't one."""
    out, depth, start, opens, i = [], 0, None, True, at
    for t in SQL_PUNCT.finditer(code, at):
        c, gap = t.group(), code[i:t.start()].strip()
        i = t.end()
        if depth == 0:
            if c == ";":
                break
            if c == "(" and opens and not gap:
                start = t.end()
            opens = c == ","
        elif depth == 1 and start is not None and c in ",)":
            out.append((start, t.start()))
            start = t.end() if c == "," else None
        depth += DEPTH.get(c, 0)
    return out


@functools.lru_cache(maxsize=16)
def default_types(exprs):
    """DuckDB's type (typeof) of each constant expression of the tuple
    `exprs`, in memory (store_host.duck: the module's executor, or the
    CLI), all in one query; where that fails, each alone, None for one
    that doesn't evaluate (its macro's CREATE says why)."""
    if not exprs:
        return ()
    try:
        row = store_host.duck("SELECT " + ", ".join(f"typeof(({e})) AS t{i}" for i, e in enumerate(exprs)) + ";")[0]
        return tuple(row[f"t{i}"] for i in range(len(exprs)))
    except store_host.DuckError:
        out = []
        for e in exprs:
            try:
                out.append(store_host.duck(f"SELECT typeof(({e})) AS t;")[0]["t"])
            except store_host.DuckError:
                out.append(None)
        return tuple(out)


def macro_defaults(text):
    """The defaults of the macros SQL `text` makes, as (macro, parameter,
    its default's SQL) in order: of every parameter list of each macro
    (macro_params), comments left out. A default's `:=` follows its
    parameter's name with no call before it, so a group of a body that
    macro_params takes for a list (`, (FROM f(x, g := 1)) AS b`) gives
    none."""
    plain, code = masked(text)
    out = []
    for m in MACRO_DEF.finditer(code):
        for lo, hi in macro_params(code, m.end() - 1):
            head, sep, _ = code[lo:hi].partition(":=")
            if sep and "(" not in head:
                name = re.match(rf"\s*({SQL_NAME})", plain[lo:hi], re.I)
                out.append((unquoted(plain[m.start(1):m.end(1)]), unquoted(name.group(1)) if name else head.strip(),
                            plain[lo + len(head) + 2:hi].strip()))
    return out


def nested_defaults(text):
    """The parameters of the macros SQL `text` makes whose default's type
    is a list, a struct or a map (NESTED_TYPE), however written, or can't
    be told (None: the default doesn't evaluate alone, as a call of
    another of the file's macros doesn't), as (macro, parameter, type) in
    order (macro_defaults, default_types)."""
    found = macro_defaults(text)
    types = default_types(tuple(e for *_, e in found))
    return [(m, p, t) for (m, p, _), t in zip(found, types) if t is None or NESTED_TYPE.search(t)]


def scoring_text(consts):
    """scoring.sql's text, its @{name} constants (`consts`) filled in;
    refused (store_host.DuckError) where a default of one of its macros
    is a list, a struct or a map, or one whose type can't be told
    (nested_defaults), before any session or index makes it."""
    text = CONST.sub(lambda m: str(consts[m.group(1)]), SCORING.read_text())
    if bad := nested_defaults(text):
        raise store_host.DuckError(
            f"this checkout's scoring macros ({relative(SCORING)}) don't load: "
            + ", ".join(f"{m}'s {p} has a default of type {t}" if t else
                        f"{m}'s {p} has a default that doesn't evaluate alone, its type unknown" for m, p, t in bad)
            + ": DuckLake commits a macro whose default is a list, a struct or a map and then can't read it "
            "back, every later ATTACH of the catalog failing; take scalars or a delimited string")
    return text


def refused_scoring():
    """scoring_text's refusal of this checkout's scoring.sql, its message;
    None where it loads, or where suite.py doesn't (lake_scoring warns of
    that)."""
    try:
        consts = scoring_consts()
    except Exception:
        return None
    try:
        scoring_text(consts)
    except store_host.DuckError as e:
        return str(e)
    return None


def refusal(why):
    """The exit of an index that would make the scoring objects where
    scoring_text refuses scoring.sql (`why`, refused_scoring's message):
    non-zero, before it changes the catalog."""
    return SystemExit(f"index: {why}\n(nothing indexed, the catalog left as it was: its scoring macros aren't "
                      "this checkout's until its scoring.sql loads)")


def comment_above(text, at):
    """The text of the `--` lines right above offset `at` of `text`."""
    before = text[:at].rstrip("\n").splitlines()
    out = []
    while before and before[-1].startswith("--"):
        out.insert(0, before.pop()[2:].strip())
    return out


def needed(text, have):
    """scoring.sql's `text` with each macro whose `-- needs:` names a table
    or column that `have` ({table: its columns}) lacks made one that fails
    saying so when called, so the others still score over a catalog its
    index made with older code, or a catalog without that table; or, for a
    table macro with a fallback (fallback's), its fallback. `text` as it is
    for `have` None (every one there)."""
    if have is None:
        return text

    def lacks(need):
        table, _, col = need.partition(".")
        if table not in have:
            return table not in MADE
        return bool(col) and col not in have[table]

    out, at = [], 0
    for m in MACRO.finditer(text):
        needs = [n for line in comment_above(text, m.start()) if (x := NEEDS.match(line)) for n in x.group(1).split()]
        missing = [n for n in needs if lacks(n)]
        if not missing or m.group(1) != "MACRO":
            continue
        end = STATEMENT_END.search(text, m.end()).start()
        why = q(f"{m.group(2)} reads {', '.join(missing)}, which this catalog lacks: index it with this checkout")
        body = fallback(text, m, missing) or (
            f"TABLE SELECT error({why}) AS error" if " AS TABLE" in text[m.end():m.end() + 20] else f"error({why})")
        out.append(f"{text[at:m.start()]}CREATE OR REPLACE MACRO {m.group(2)}{m.group(3) or '()'} AS {body}")
        at = end
    return "".join(out) + text[at:]


def fallback(text, m, missing):
    """The body of the table macro made at `m` (MACRO's match in `text`)
    over a catalog lacking its needs `missing`, where it has a fallback:
    with `-- else none:` lines of its columns (`name TYPE, ...`, the lines'
    in order), those columns and no rows, which its callers read as giving
    nothing; with an `-- else lacking: name` line, a row naming each of
    `missing`, in order, in that VARCHAR column, which its callers read as
    what the catalog lacks. None for a macro with neither, or a scalar
    one."""
    if " AS TABLE" not in text[m.end():m.end() + 20]:
        return None
    above = comment_above(text, m.start())
    lacking = [x.group(1) for line in above if (x := ELSE_LACKING.match(line))]
    if lacking:
        return f"TABLE SELECT unnest([{', '.join(q(n) for n in missing)}]::VARCHAR[]) AS {lacking[0]}"
    none = ", ".join(x.group(1) for line in above if (x := ELSE_NONE.match(line)))
    if not none:
        return None
    cols = [c.strip().split(None, 1) for c in none.split(",")]
    return "TABLE SELECT " + ", ".join(f"NULL::{ty} AS {name}" for name, ty in cols) + " WHERE false"


def scoring_consts(suite=None):
    """scoring.sql's @{name} constants: suite.py's and verdict.py's (the
    vocabulary's phases among them, the verdict's), and t975_at's
    expansion (t975_expansion)."""
    s, a = suite or suite_module(), verdict
    z, g = t975_expansion()
    return {"guard_ratio": s.GUARD_RATIO, "saturated_windows": double(s.SATURATED_WINDOWS),
            "lag_ceiling": a.DELIVERY_TARGET_MS,
            "delay_target_ms": a.DELIVERY_TARGET_MS, "delay_max_ms": a.DELIVERY_MAX_MS,
            # The collapse rule's spell (collapsed's), the spells' kinds
            # (the vocabulary's episodes) and the seed's uplink steps and
            # their windows (run_metrics'), as episodes_of, seed_steps_of
            # and spell_health_of read them.
            "collapsed_secs": a.COLLAPSED_SECS, "step_secs": a.STEP_SECS, "recover_secs": a.RECOVER_SECS,
            "episode_healthy": q(vocab.named("episodes", "healthy")),
            "episode_unhealthy": q(vocab.named("episodes", "unhealthy")),
            "episode_collapse": q(vocab.named("episodes", "collapse")),
            "kind_seed_down": q(vocab.named("kinds", "seed_down")), "kind_seed_up": q(vocab.named("kinds", "seed_up")),
            "t975_df": T975_DF, "t975_z": double(z),
            # The vocabulary's phases, in its order (dynamics_phases'), and
            # the one past the verdict's seconds (viewer_phases_of's and
            # coverage_chunks_in's); the event kinds coverage_causes_in
            # reads as a child's departure, and the one link_opens_of and
            # first_checks_of time from.
            "phases": "[" + ", ".join(q(p) for p in a.VOCAB["phases"]) + "]",
            "tail": q(query.TAIL), "steady": q(vocab.named("phases", "steady")),
            "kind_depart": q(vocab.named("kinds", "depart")), "kind_crash": q(vocab.named("kinds", "crash")),
            "kind_join": q(vocab.named("kinds", "join")),
            # simlab.sketch's buckets a doubling (sketch_floor's).
            "sketch_sub": sketch.SUB,
            **{f"t975_g{i}": double(c) for i, c in enumerate(g, 1)}}


def double(x):
    """`x` as a DuckDB DOUBLE literal, the float itself (a decimal literal
    is a DECIMAL, cast to DOUBLE through its unscaled integer)."""
    return f"'{x!r}'::DOUBLE"


# Student's t at 97.5 % is tabled (t975) to this many degrees of freedom,
# and past them taken from its expansion (t975_expansion).
T975_DF = 100


def incomplete_beta(a, b, x):
    """The regularized incomplete beta I_x(a, b): its continued fraction
    (Lentz's method), from whichever end converges."""
    if x <= 0 or x >= 1:
        return 0.0 if x <= 0 else 1.0
    if x > (a + 1) / (a + b + 2):
        return 1 - incomplete_beta(b, a, 1 - x)
    front = math.exp(math.lgamma(a + b) - math.lgamma(a) - math.lgamma(b) + a * math.log(x) + b * math.log1p(-x))
    tiny = 1e-300
    c, d = 1.0, 1 - (a + b) * x / (a + 1)
    d = 1 / (d if abs(d) > tiny else tiny)
    h = d
    for m in range(1, 1000):
        for num in (m * (b - m) * x / ((a + 2 * m - 1) * (a + 2 * m)),
                    -(a + m) * (a + b + m) * x / ((a + 2 * m) * (a + 2 * m + 1))):
            d = 1 + num * d
            d = 1 / (d if abs(d) > tiny else tiny)
            c = 1 + num / c
            c = c if abs(c) > tiny else tiny
            h *= d * c
        if abs(d * c - 1) < 1e-16:
            break
    return front * h / a


@functools.cache
def t975():
    """Student's t at 97.5 % for each df to T975_DF: the t whose two-sided
    tail, I_{df/(df+t^2)}(df/2, 1/2), is 0.05, by bisection to 1e-13."""
    out = {}
    for df in range(1, T975_DF + 1):
        lo, hi = 0.0, 100.0
        while hi - lo > 1e-13:
            mid = (lo + hi) / 2
            lo, hi = (mid, hi) if incomplete_beta(df / 2, 0.5, df / (df + mid * mid)) > 0.05 else (lo, mid)
        out[df] = (lo + hi) / 2
    return out


def t975_expansion():
    """The normal quantile z at 97.5 % and the coefficients of t's
    expansion in 1/df (Abramowitz and Stegun 26.7.5): t = z + g1/df +
    g2/df^2 + g3/df^3 + g4/df^4."""
    z = statistics.NormalDist().inv_cdf(0.975)
    return z, [(z ** 3 + z) / 4, (5 * z ** 5 + 16 * z ** 3 + 3 * z) / 96,
               (3 * z ** 7 + 19 * z ** 5 + 17 * z ** 3 - 15 * z) / 384,
               (79 * z ** 9 + 776 * z ** 7 + 1482 * z ** 5 - 1920 * z ** 3 - 945 * z) / 92160]


# The verdict's columns that read its healthy seconds, the trees trigger
# among them (verdict.verdict's onset, recovery and unhealthy share,
# verdict.collapsed and verdict.run_metrics' spells): a comparison by
# outcome alone (scoring.sql's collapse_rule_of) reads none of them as the
# verdict stored it. OUTCOME_HEALTH are those scoring.sql's
# spell_health_of gives by that rule, from the run's seconds without the
# trees trigger; a metric that reads another has no value there
# (outcome_metrics).
VERDICT_HEALTH = ("onset", "trees", "recovered", "absorbing", "unhealthy", "collapsed", "collapses", "flaps_per_min",
                  "healthy_dwell_p50_s", "healthy_dwell_p90_s", "unhealthy_dwell_p50_s", "unhealthy_dwell_p90_s",
                  "onset_after_drop_s", "onset_after_drop_censored", "recover_after_rise_s",
                  "recover_after_rise_censored")
OUTCOME_HEALTH = ("collapsed", "unhealthy", "collapses", "flaps_per_min", "unhealthy_dwell_p90_s",
                  "onset_after_drop_s", "recover_after_rise_s")


def getter_sql(sql, cols, ruled=False):
    """A metric's SQL with each field of r, v or j that `cols` (by table
    letter: a set of column names, or None for any) lacks read as NULL.
    With `ruled`, as job_metrics_of reads it by its `collapse_rule`: by
    'outcome' a field of the verdict's health (VERDICT_HEALTH) is
    spell_health_of's (h: OUTCOME_HEALTH), or NULL where it gives none;
    by 'verdict', and every other field, as without."""
    def sub(m):
        have = cols.get(m.group(1))
        null = "(NULL::DOUBLE[])" if sql[m.end():m.end() + 1] == "[" else "NULL::DOUBLE"
        own = m.group(0) if have is None or m.group(2) in have else null
        if not ruled or m.group(1) != "v" or m.group(2) not in VERDICT_HEALTH:
            return own
        by_outcome = f"h.{m.group(2)}" if m.group(2) in OUTCOME_HEALTH else null
        return f"(CASE WHEN collapse_rule = 'outcome' THEN {by_outcome} ELSE {own} END)"
    return FIELD.sub(sub, sql)


def outcome_metrics(suite=None):
    """The METRICS (`suite`'s, by default this checkout's) that read the
    verdict's health (VERDICT_HEALTH), as a comparison by outcome alone
    scores them: (computed, left_out), the names in METRICS' order of
    those whose health fields spell_health_of gives every one of
    (OUTCOME_HEALTH: scored by that rule, under the same name), and of
    those reading one it doesn't, which have no value there."""
    computed, left_out = [], []
    for name, sql, *_ in (suite or suite_module()).METRICS:
        health = {f for t, f in FIELD.findall(sql) if t == "v" and f in VERDICT_HEALTH}
        if health:
            (computed if health <= set(OUTCOME_HEALTH) else left_out).append(name)
    return computed, left_out


def scoring_sql(cols, temp=False, suite=None):
    """The scoring objects (scoring.sql's header) as SQL: metric_defs and
    job_metrics, from suite.py's METRICS (`suite` the module, by default
    this checkout's), then scoring.sql's tables and macros, its constants
    and row fields filled in. `cols` holds the columns of rows (r),
    verdicts (v) and job_runs (j), so a field they lack reads NULL, and
    the database's tables' (have: None for one holding every one a macro
    needs), so a macro needing one it lacks fails saying so (needed). With
    `temp` every object is TEMP, a session's own: one whose suite.py
    differs from the catalog's indexer's scores by its own METRICS."""
    s = suite or suite_module()
    defs = []
    for i, (name, sql, better, kind, tie) in enumerate(s.METRICS, 1):
        guard = s.GUARDRAILS.get(name)
        order = list(s.GUARDRAILS).index(name) + 1 if guard else None
        defs.append(f"({i}, {q(name)}, {q(sql)}, {q(better) if better else 'NULL'}, {q(kind)}, {float(tie)!r}, "
                    f"{str(name in s.HOST_METRICS).lower()}, {str(name in s.SHOWN).lower()}, "
                    f"{q(guard) if guard else 'NULL'}, {order if order else 'NULL'})")
    out = ["CREATE OR REPLACE TABLE metric_defs (ord BIGINT, name VARCHAR, getter VARCHAR, better VARCHAR, "
           "kind VARCHAR, tie DOUBLE, host BOOLEAN, shown BOOLEAN, guard VARCHAR, guard_ord BIGINT);",
           f"INSERT INTO metric_defs VALUES {', '.join(defs)};",
           "-- Student's t at 97.5 % by degrees of freedom (catalog.py's t975).",
           "CREATE OR REPLACE TABLE t975 (df BIGINT, t DOUBLE);",
           f"INSERT INTO t975 VALUES {', '.join(f'({df}, {double(t)})' for df, t in t975().items())};"]
    getters, ruled = (",\n       ".join(f"TRY_CAST(({getter_sql(sql, cols, by)}) AS DOUBLE) AS {ident(name)}"
                                         for name, sql, *_ in s.METRICS) for by in (False, True))
    out.append(f"""-- Every source's copy of a job (the catalog's raw.runs): its run's own
-- numbers, which another copy's needn't share (wall_s, rss_mb: its host's);
-- one copy of a source's (catalog.py's ONE_COPY).
CREATE OR REPLACE VIEW job_runs AS
SELECT k, src, cell, arm, seed, trace, wall_s, rss_mb FROM raw.runs
{ONE_COPY};
-- The metric values (metric_defs') of the runs in `runs`, a list of
-- {{'k', 'src'}}, one a metric a run has a value of: k, src (the run's
-- source, the job's own, jobs.src, where NULL), metric, value. A run reads
-- the job's row and verdict (r, v) and its own copy's numbers (j). By
-- `collapse_rule` 'outcome' (a comparison of arms that ran different swarm
-- controllers: collapse_rule_of) a metric that reads the verdict's health
-- (catalog.py's VERDICT_HEALTH) reads it by outcome alone, from the run's
-- seconds without the trees trigger (spell_health_of: OUTCOME_HEALTH), and
-- has no value where that gives none; by 'verdict', as the verdict stored
-- it; another name, or NULL, is an error, whatever the runs. DISTINCT goes
-- over the unnested columns, not in unnest's own SELECT: there DuckDB
-- (1.5.6) keeps a row per value of the first field alone.
CREATE OR REPLACE MACRO job_metrics_of(runs, collapse_rule := 'verdict') AS TABLE
SELECT k, src, metric, value FROM (UNPIVOT (
    SELECT u.k, coalesce(u.src, r.src) AS src,
       {ruled}
    FROM (SELECT DISTINCT k, src FROM (SELECT unnest(runs, recursive := true))) u JOIN rows r ON r.k = u.k
    LEFT JOIN verdicts v ON v.k = r.k AND v.src = r.src
    LEFT JOIN (SELECT * FROM spell_health_of(runs) WHERE collapse_rule = 'outcome') h ON h.k = r.k AND h.src = r.src
    LEFT JOIN job_runs j ON j.k = u.k AND j.src = coalesce(u.src, r.src)
) ON COLUMNS(* EXCLUDE (k, src)) INTO NAME metric VALUE value),
(SELECT CASE WHEN collapse_rule IN ('verdict', 'outcome') THEN true
             ELSE error('collapse rule ' || coalesce(collapse_rule, 'NULL') || ': verdict or outcome') END AS named) n_
WHERE n_.named;
-- Every job's metric values, its own source's (jobs.src), as
-- job_metrics_of gives them.
CREATE OR REPLACE VIEW job_metrics AS
SELECT k, src, metric, value FROM (UNPIVOT (
    SELECT r.k, r.src,
       {getters}
    FROM rows r LEFT JOIN verdicts v USING (k, src) LEFT JOIN job_runs j USING (k, src)
) ON COLUMNS(* EXCLUDE (k, src)) INTO NAME metric VALUE value);""")
    text = scoring_text(scoring_consts(s))
    text = ROW_FIELD.sub(lambda m: f"r.{m.group(1)}" if cols.get("r") is None or m.group(1) in cols["r"]
                         else "NULL::DOUBLE", text)
    out.append(needed(text, cols.get("have")))
    sql = "\n".join(out)
    return TEMP.sub(lambda m: f"CREATE OR REPLACE TEMP {m.group(1)} ", sql) if temp else sql


def scoring_statements(names, have, columns=None):
    """scoring.sql's statements making the objects `names`, their @{...}
    constants filled in, each one whose `-- needs:` are all held, and of a
    table macro with a fallback (fallback's) its fallback where they
    aren't, as needed makes it: the macros simlab.query's views over the
    cache take from it, so a definition both read is one. A table is held
    where `have` (a set of names) names it, a column (`table.col`) where
    `have` names it or its table is held and `columns(table)`, the table's
    columns, holds it; `columns` is asked only for the column needs of
    `names`' statements."""
    text = scoring_text(scoring_consts())
    have = set(have)

    def lacks(need):
        table, _, col = need.partition(".")
        if need in have:
            return False
        return not col or table not in have or columns is None or col not in columns(table)

    out = []
    for m in MACRO.finditer(text):
        if m.group(2) not in names:
            continue
        needs = [n for line in comment_above(text, m.start()) if (x := NEEDS.match(line)) for n in x.group(1).split()]
        missing = [n for n in needs if lacks(n)]
        if not missing:
            out.append(text[m.start():STATEMENT_END.search(text, m.end()).start() + 1])
        elif m.group(1) == "MACRO" and (body := fallback(text, m, missing)):
            out.append(f"CREATE OR REPLACE MACRO {m.group(2)}{m.group(3) or '()'} AS {body};")
    return out


def scoring_version(suite=None):
    """A hash of what scoring_sql makes: scoring.sql, METRICS and the
    rest of suite.py's it reads, the constants and scoring_sql itself."""
    s = suite or suite_module()
    parts = [SCORING.read_text(), repr([s.METRICS, s.GUARDRAILS, s.HOST_METRICS, s.SHOWN, scoring_consts(s),
                                        t975()]), *SCORING_SOURCES]
    return hashlib.sha256("\n".join(parts).encode()).hexdigest()[:12]


# scoring_sql's and getter_sql's sources, which scoring_version hashes: read
# as the module loads, so a process hashes the code it runs, as
# verdict.DERIVE_SOURCES is.
SCORING_SOURCES = (inspect.getsource(scoring_sql), inspect.getsource(getter_sql))


def scoring_cols(columns, have=None):
    """scoring_sql's `cols` from `columns`, {table: its columns}, and
    `have`, the database's tables (needed's: None for every one)."""
    return {"r": set(columns.get("rows", ())), "v": set(columns.get("verdicts", ())), "j": None, "have": have}


def scoring_docs():
    """table_catalog's records of scoring.sql's tables and macros, and of
    metric_defs and job_metrics: each one's comment."""
    recs = [{"name": "t975", "kind": "table", "grain": "a degree of freedom", "keys": "df",
             "joins": None,
             "description": "Student's t at 97.5 % (t) for df 1 to T975_DF: the t whose two-sided tail, the "
                            "regularized incomplete beta I_{df/(df+t^2)}(df/2, 1/2), is 0.05. t975_at gives "
                            "any df's."},
            {"name": "metric_defs", "kind": "table", "grain": "a suite.py metric", "keys": "name",
             "joins": "job_metrics ON job_metrics.metric = metric_defs.name",
             "description": "suite.py's METRICS, as the scoring macros read them: ord (its place), getter (its "
                            "value, SQL over a job's row r, verdict v and job j), better ('lower', 'higher' or "
                            "NULL), kind ('ratio' or 'diff'), tie (the band a tie is within), host (the host's "
                            "number, marked h and kept out of totals), shown (a scorecard shows it, ties too), "
                            "guard ('worse', 'lo' or 'hi': how arm_score breaks an arm on it) and guard_ord."},
            {"name": "job_metrics", "kind": "view", "grain": "a job's metric", "keys": "k, metric",
             "joins": "jobs USING (k, src); metric_defs ON metric_defs.name = job_metrics.metric",
             "description": "Each job's value of each metric_defs metric it has one of (value DOUBLE), its own "
                            "source's (jobs.src): the values suite.py's scorecards pair."},
            {"name": "job_metrics_of", "kind": "table macro", "grain": "a run's metric", "keys": "(runs)",
             "joins": "metric_defs ON metric_defs.name = job_metrics_of.metric",
             "description": "The metric values of the runs in `runs`, a list of {'k', 'src'}: k, src (the run's "
                            "source, jobs.src where NULL), metric, value. A run reads its job's row and verdict and "
                            "its own copy's host numbers (job_runs)."},
            {"name": "job_runs", "kind": "view", "grain": "a source's copy of a job", "keys": "k, src",
             "joins": "jobs USING (k)",
             "description": "Every cache source's copy of a job (raw.runs): cell and arm as it stored them, seed, "
                            "trace, and its own run's wall_s and rss_mb, which another copy of the "
                            "job (a rerun, a verify copy) needn't share. A flush holds one copy of a key: of "
                            "two runs of it on one host (a job and its verify copy, or two jobs of one key), "
                            "the one folded last, while its matrix's index has a line of each run, with its "
                            "own numbers (raw.farm_index: an id's last line)."}]
    consts = scoring_consts()
    text = CONST.sub(lambda m: str(consts[m.group(1)]), SCORING.read_text())
    header = []
    for line in text.splitlines()[3:]:
        if not line.startswith("--"):
            break
        header.append(line[2:].strip())
    for m in MACRO.finditer(text):
        kind, name, params = m.groups()
        comment = [c for c in comment_above(text, m.start())
                   if not NEEDS.match(c) and not ELSE_NONE.match(c) and not ELSE_LACKING.match(c)]
        body = text[m.end():text.find(";", m.end())]
        kind = ("table macro" if " AS TABLE" in body[:200] else "macro") if kind == "MACRO" else kind.lower()
        desc = " ".join(c for c in comment if c) or None
        recs.append({"name": name, "kind": kind, "grain": None, "keys": params and re.sub(r"\s+", " ", params),
                     "joins": None,
                     "description": desc})
    recs.append({"name": "scoring.sql", "kind": "macros", "grain": None, "keys": None, "joins": None,
                 "description": " ".join(h for h in header if h)})
    return recs


# --- the docs' version ------------------------------------------------------------


def docs_version():
    """A hash of what the doc tables (catalogs_sql's) are made from but the
    catalog's columns, which change only with an index that makes them
    again anyway: what the catalog reads of fields.toml (field_docs), of
    metrics.toml (suite.py's METRICS with what each holds, the run metrics,
    the collapse test, the lake metrics and the dimensions), of suite.py
    (GUARDRAILS), of scoring.sql (scoring_docs) and of the vocabulary
    (kind_docs), each as DOCS_VALUES gives it now; the registries
    (DOCS_DATA), as this process holds them; and the code that puts them
    together with the columns (DOCS_CODE), as it loaded."""
    parts = [canonical(f()) for f in DOCS_VALUES] + [canonical(globals()[n]) for n in DOCS_DATA]
    return hashlib.sha256("\n".join([repr(parts), *DOCS_SOURCES]).encode()).hexdigest()[:12]


def lake_docs_version():
    """docs_version; none, with a warning, when what it reads doesn't
    load."""
    try:
        return docs_version()
    except Exception as e:
        print(f"index: no docs_version: what the docs are made from doesn't load ({e})", file=sys.stderr)
        return None


def canonical(v):
    """`v` for repr to give the same text in every process: its sets
    sorted, its patterns their text."""
    if isinstance(v, re.Pattern):
        return v.pattern
    if isinstance(v, (set, frozenset)):
        return sorted((canonical(x) for x in v), key=repr)
    if isinstance(v, dict):
        return {k: canonical(x) for k, x in v.items()}
    if isinstance(v, (list, tuple)):
        return [canonical(x) for x in v]
    return v


# What the doc tables are made from, which docs_version hashes: the docs as
# the catalog reads them, each one's function; the registries, by name;
# and the code that puts them together with the columns, its source read
# as the module loads, so a process hashes the code it runs (as
# SCORING_SOURCES are). catalogs_sql reads nothing else but the columns and
# the SQL helpers (q, ident, jsonl, read_jsonl).
DOCS_VALUES = (field_docs, run_metric_docs, suite_metrics, lake_docs, guards, scoring_docs, kind_docs)
DOCS_DATA = ("TABLE_DOCS", "NORMALIZED", "STANDARD_KEYS", "STANDARD_JOINS", "VERDICT_DOCS", "VERDICT_TABLES",
             "KIND_COLS", "DERIVED_SIM", "UNITS", "PLAIN", "OWN", "META", "SKIPPED_SIMS")
DOCS_CODE = (catalogs_sql, sim_tables, unit_of, unskipped, skipped_only, skipped_list)
DOCS_SOURCES = tuple(inspect.getsource(f) for f in DOCS_CODE)


# --- whose docs ---------------------------------------------------------------------


def docs_of(info):
    """Whose docs an index over a catalog whose catalog_info is `info`
    makes: {"version": this process's docs_version (None where it doesn't
    load), "main": main's docs key (main_docs'; None where there is no main
    to keep the docs for), "own": whether this process's docs are main's,
    "moved": whether it makes the doc tables again with nothing else to
    do}. The shared catalog's docs are main's: a process whose doc files
    (docs_ids) are main's has main's docs; so has one whose docs_version is
    that of the doc tables made by such a process at main's docs key now
    (catalog_info's docs_version and docs_main). Any other (a branch's
    worktree, a process whose code is older than main's: the console
    server's) leaves the doc tables as they are; an index of its that
    changes the data marks them behind it (docs_behind), and the next
    index whose docs are main's makes them again, counting again."""
    dv = lake_docs_version()
    km, files = main_key()
    own = files or bool(dv) and info.get("docs_version") == dv and info.get("docs_main") == km
    moved = bool(dv) and own and (info.get("docs_version") != dv or bool(info.get("docs_behind"))
                                  or km is not None and info.get("docs_main") != km)
    return {"version": dv, "main": km, "own": own, "moved": moved}


def docs_kept(docs):
    """The line an index whose docs aren't main's prints."""
    return f"index: the doc tables left as main's (this checkout's docs, docs_version {docs['version']}, aren't main's)"


def main_key():
    """main's docs key (main_docs', hashed: None where there is no main to
    keep the catalog for), and whether this process's files (docs_ids) are
    main's, as they are where there is none."""
    main = main_docs()
    km = None if main is None else docs_key(main)
    return km, km is None or docs_key(docs_ids()) == km


def docs_ids():
    """The files the doc tables are made from, as this process has them,
    {path from the checkout's root: git blob id}: simlab's modules and the
    vocabulary as they loaded (LOADED_DOCS), fields.toml and metrics.toml
    (FIELDS, METRICS_DOC), suite.py and simlab's SQL as an index reads
    them."""
    out = dict(LOADED_DOCS)
    for p in (FIELDS, METRICS_DOC, SUITE_PY, *sorted(SCORING.parent.glob("*.sql"))):
        with contextlib.suppress(OSError):
            out[relative(p)] = blob_id(Path(p).read_bytes())
    return out


def main_docs():
    """The files docs_ids names as main holds them, {path: blob id}, from
    git; None for a lake other than the main checkout's (a fixture's, or
    one SIM_DB_ROOT puts elsewhere: its docs are its indexer's), or where
    git can't say (no repository, no main, or a main without simlab)."""
    try:
        common = Path(store_host.git("rev-parse", "--path-format=absolute", "--git-common-dir", cwd=ROOT)).parent
        if lake_root().resolve() != (common / "target" / "sim-db" / "lake").resolve():
            return None
        listed = store_host.git("ls-tree", "main", "--", "hack/simlab/", "hack/simlab/sql/",
                                *(relative(p) for p in (FIELDS, METRICS_DOC, SUITE_PY, vocab.DOCUMENT)), cwd=ROOT)
    except (subprocess.CalledProcessError, OSError):
        return None
    out = {}
    for line in listed.splitlines():
        meta, _, path = line.partition("\t")
        if meta.split()[1:2] == ["blob"] and docs_path(path):
            out[path] = meta.split()[2]
    return out if "hack/simlab/catalog.py" in out else None


def docs_path(path):
    """Whether `path` (from the checkout's root) is one of docs_ids'."""
    return (bool(re.fullmatch(r"hack/simlab/[^/]+\.py|hack/simlab/sql/[^/]+\.sql", path))
            or path in {relative(p) for p in (FIELDS, METRICS_DOC, SUITE_PY, vocab.DOCUMENT)})


def docs_key(ids):
    """docs_ids' or main_docs' {path: blob id}, hashed."""
    return hashlib.sha256(json.dumps(sorted(ids.items())).encode()).hexdigest()[:12]


def relative(p):
    """Path `p` from the checkout's root, as git names it."""
    with contextlib.suppress(ValueError):
        return Path(p).resolve().relative_to(ROOT).as_posix()
    return str(p)


def blob_id(data):
    """The git blob id of bytes `data`."""
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


# simlab's modules and the vocabulary, as this process loaded them (read as
# this module loads, as DOCS_SOURCES are, which in a process that indexes
# is with the modules it runs): a process that outlives an edit to them
# names the code it runs.
LOADED_DOCS = {relative(p): blob_id(p.read_bytes())
               for p in (*sorted(Path(__file__).parent.glob("*.py")), vocab.DOCUMENT) if p.exists()}


# --- whose verdicts and scoring objects ---------------------------------------------


def lake_scoring_version():
    """scoring_version; none where suite.py's METRICS don't load (an index
    then makes no scoring objects: lake_scoring)."""
    try:
        return scoring_version()
    except Exception:
        return None


def owns(info):
    """Whether the verdicts and the scoring objects this process makes are
    those the shared catalog serves every session, `info` its catalog_info:
    {"verdicts": ..., "scoring": ...}. Each is where this process's
    version of it (derived_version, scoring_version) is the catalog's, or
    the catalog holds none to keep; both are where its files are main's
    (main_key: the main checkout's code, or a lake other than the main
    checkout's). Any other process's (a branch's worktree, one older than
    main's code) aren't: its index leaves the catalog's as they are
    (main's), and its readers read their own (privately). It says whose
    index makes them, not whether they are made yet: those of a process
    whose files are main's are the catalog's however old the catalog's
    are (scoring_served)."""
    sv = lake_scoring_version()
    mine = {"verdicts": info.get("verdict_version") in (None, verdict.derived_version()),
            "scoring": sv is None or info.get("scoring_version") in (None, sv)}
    if all(mine.values()) or main_key()[1]:
        return {"verdicts": True, "scoring": True}
    return mine


def scoring_served(info):
    """Whether the scoring objects the catalog holds, `info` its
    catalog_info, are the ones this process makes: made at its
    scoring_version (scoring.sql, suite.py's METRICS and the code making
    them) over the data the catalog holds (not scoring_behind), or none it
    could make (suite.py's METRICS don't load). An index of other code
    made any others, though this process's index would make them again
    (owns): the main checkout's catalog before an index of main's latest
    scoring, or a lake outside it (SIM_DB_ROOT's) that an index from
    another checkout, or from this one before an edit, made. Its readers
    make their own (privately), so a query scores by this checkout's
    scoring.sql over any lake, indexed or not since it changed."""
    sv = lake_scoring_version()
    return sv is None or info.get("scoring_version") == sv and not info.get("scoring_behind")


def kept_lines(mine):
    """The lines an index whose verdicts or scoring objects (`mine`, owns')
    aren't the catalog's prints."""
    out = []
    if not mine["verdicts"]:
        out.append(f"index: the verdicts left as main's (this checkout's, derived_version "
                   f"{verdict.derived_version()}, aren't main's); its own are its private copy, {private_path()}")
    if not mine["scoring"]:
        out.append(f"index: the scoring objects left as main's (this checkout's, scoring_version "
                   f"{lake_scoring_version()}, aren't main's); its readers make their own")
    return out


# --- this checkout's own verdicts ---------------------------------------------------

# The private copy, as a reader attaches it.
PRIVATE = "private"
# What readers warned of, each once a process.
WARNED = set()


def private_root():
    """This checkout's own place for its verdicts' tables where they aren't
    the catalog's: target/sim-db-private/ under its root."""
    return ROOT / "target" / "sim-db-private"


def private_path():
    """The private copy: a DuckDB database of VERDICT_TABLES (each with its
    verdict_version), `sources` (those it holds) and `info` (what it was
    made of: derived_version, cache_root, key)."""
    return private_root() / "verdicts.duckdb"


def private_files(cache):
    """The derived files (verdict.derived_dir's, of this process's
    derived_version) of the sources of `cache` (scan_cache's) holding each
    of VERDICT_TABLES: {table: [path]}, those sources, and a key naming
    them as they are, which the copy made of them records."""
    files, judged, listing = {t: [] for t in VERDICT_TABLES}, [], []
    dirs = {t: verdict.derived_dir(t) for t in VERDICT_TABLES}
    for s in sorted(cache):
        name = s.replace("/", "~") + ".parquet"
        try:
            stats = {t: os.stat(d / name) for t, d in dirs.items()}
        except OSError:
            continue
        judged.append(s)
        for t, st in stats.items():
            files[t].append(str(dirs[t] / name))
            listing.append([t, name, st.st_size, st.st_mtime_ns])
    key = hashlib.sha256(json.dumps([verdict.derived_version(), str(store_host.cache_root()), listing]).encode())
    return files, judged, key.hexdigest()[:12]


def private_info():
    """The private copy's `info`, {} where there is none to read."""
    if not private_path().exists():
        return {}
    try:
        conn = engine.duckdb.connect(str(private_path()), read_only=True)
    except engine.duckdb.Error:
        return {}
    try:
        return dict(conn.execute("SELECT key, value FROM info").fetchall())
    except engine.duckdb.Error:
        return {}
    finally:
        conn.close()


def private_current(cache):
    """Whether made_private would find nothing to do: every source of
    `cache` judged under this process's derived_version, the copy made of
    them as they are."""
    _, judged, key = private_files(cache)
    return len(judged) == len(cache) and private_info().get("key") == key


def made_private(cache, workers=None, say=None):
    """Brings this checkout's private copy of its verdicts' tables up to
    date with the cache's sources (`cache`, scan_cache's), for an index
    whose verdicts aren't the catalog's: the sources lacking derived tables
    of its derived_version judged (verdict.derive, `workers` at a time),
    and the copy made again where their files aren't those it was made of
    (private_files' key), into a new file that then takes its place, so a
    reader keeps the one it attached. Whether it made it again, and the
    runs of the sources it judged that the verdict failed on, {src: {k:
    why}} (verdict.derive's unjudged); a failure to make it says why, the
    copy left as it was."""
    say = say or (lambda kind, message, done=0, total=0: None)
    _, judged, _ = private_files(cache)
    lacking = sorted(set(cache) - set(judged))
    unjudged = {}
    if lacking:
        unjudged = verdict.derive(lacking, workers, lambda m, done, total: say("derive", m, done, total)).unjudged
    files, judged, key = private_files(cache)
    if private_info().get("key") == key:
        return False, unjudged
    dv = verdict.derived_version()
    private_root().mkdir(parents=True, exist_ok=True)
    part = private_root() / f"verdicts.{os.getpid()}.part"
    part.unlink(missing_ok=True)
    try:
        conn = engine.duckdb.connect(str(part))
        try:
            for t in VERDICT_TABLES:
                if files[t]:
                    conn.execute(f"CREATE TABLE {t} AS SELECT COLUMNS(lambda c: c <> 'v'), {q(dv)} AS verdict_version "
                                 f"FROM read_parquet({verdict.plist(files[t])}, union_by_name=true, "
                                 "hive_partitioning=false);")
                else:
                    cols = verdict.VERDICT_COLS if t == "verdicts" else verdict.DERIVED[t]
                    conn.execute(f"CREATE TABLE {t} ({', '.join(f'{ident(n)} {ty}' for n, ty in cols.items())}, "
                                 "verdict_version VARCHAR);")
            conn.execute("CREATE TABLE sources AS SELECT unnest($1::VARCHAR[]) AS src;", [judged])
            rec = {"derived_version": dv, "analyze_verdict_version": verdict.VERDICT_VERSION,
                   "cache_root": str(store_host.cache_root()), "key": key, "made_at": iso(time.time())}
            conn.execute("CREATE TABLE info AS SELECT unnest($1::VARCHAR[]) AS key, unnest($2::VARCHAR[]) AS value;",
                         [list(rec), list(rec.values())])
        finally:
            conn.close()
        os.replace(part, private_path())
    except (engine.duckdb.Error, OSError) as e:
        part.unlink(missing_ok=True)
        say("index", f"index: this checkout's own verdicts weren't made again ({e}); its copy is as it was")
        return False, unjudged
    say("index", f"index: this checkout's own verdicts made again ({len(judged)} of {len(cache)} sources, "
        f"derived_version {dv}): {private_path()}")
    return True, unjudged


def warn_once(text):
    if text not in WARNED:
        WARNED.add(text)
        print(text, file=sys.stderr)


def privately(conn, scoring=False):
    """In the session of reader `conn`, this process's own verdicts where
    they aren't those the catalog serves (owns), and with `scoring` its
    own scoring objects where the catalog's aren't the ones it makes
    (scoring_served): each of VERDICT_TABLES (and its _all) a TEMP view of
    the private copy's (made_private), of the jobs' own sources (jobs.src)
    as the catalog's are, and the scoring objects TEMP (simlab.scoring.load)
    over them, store_host.DuckError where they don't load. A TEMP object
    comes first in a name's lookup, the catalog's views and macros' own
    included. Without a copy of this process's
    derived_version (an index from this checkout makes one) the catalog's
    are read, and a copy lacking sources the catalog holds has no verdicts
    of theirs; verdicts the catalog serves this process (owns) that an
    index of other code made are read as they are, until this checkout's
    index makes them again: each said on stderr, once a process."""
    try:
        info = dict(conn.execute("SELECT key, value FROM lake.raw.info").fetchall())
    except engine.duckdb.Error:
        return
    mine = owns(info)
    if not mine["verdicts"]:
        dv = verdict.derived_version()
        why = (f"catalog: this checkout's verdicts (derived_version {dv}) aren't the catalog's "
               f"({info.get('verdict_version')})")
        got = {}
        if private_path().exists():
            try:
                conn.execute(f"ATTACH {q(str(private_path()))} AS {PRIVATE} (READ_ONLY);")
                got = dict(conn.execute(f"SELECT key, value FROM {PRIVATE}.info;").fetchall())
            except engine.duckdb.Error:
                got = {}
        if got.get("derived_version") != dv or got.get("cache_root") != str(store_host.cache_root()):
            with contextlib.suppress(engine.duckdb.Error):
                conn.execute(f"DETACH DATABASE IF EXISTS {PRIVATE};")
            warn_once(f"{why}, and it has no copy of its own: reading the catalog's (simdb.py index from this "
                      "checkout makes its own)")
        else:
            for t in VERDICT_TABLES:
                conn.execute(f"CREATE OR REPLACE TEMP VIEW {t} AS SELECT x.* FROM {PRIVATE}.{t} x "
                             "JOIN lake.main.jobs j_ ON j_.k = x.k AND j_.src = x.src;")
                conn.execute(f"CREATE OR REPLACE TEMP VIEW {t}_all AS SELECT * FROM temp.main.{t};")
            n = conn.execute(f"SELECT count(*) FROM lake.raw.sources s ANTI JOIN {PRIVATE}.sources p "
                             "USING (src);").fetchone()[0]
            if n:
                warn_once(f"{why}: its own copy, {private_path()}, lacks {n} of the catalog's sources, read without "
                          "verdicts (simdb.py index from this checkout brings it up to date)")
    elif info.get("verdict_version") not in (None, verdict.derived_version()):
        warn_once(f"catalog: the catalog's verdicts (verdict_version {info['verdict_version']}) aren't this "
                  f"checkout's (derived_version {verdict.derived_version()}): reading the catalog's until simdb.py "
                  "index from this checkout makes them again")
    if scoring and not scoring_served(info):
        from . import scoring as session

        try:
            session.load(conn)
        except engine.duckdb.Error as e:
            raise store_host.DuckError(f"this checkout's scoring macros ({relative(SCORING)}) don't load: "
                                       f"{e}") from None


def served_note():
    """The line a reader of the catalog as it serves every session (the
    console's, ui.py's) prints where its scoring objects aren't the ones
    this checkout makes (scoring_served): what the catalog's are, that
    `simdb.py lake` and `view` run this checkout's, and which index makes
    the catalog's again (this checkout's where it owns them, else main's);
    None where they are the same, or where the catalog can't be read."""
    try:
        with latest():
            info = {r["key"]: r["value"] for r in lake("SELECT key, value FROM raw.info;")}
    except store_host.DuckError:
        return None
    if scoring_served(info):
        return None
    sv = lake_scoring_version()
    what = [f"scoring_version {info.get('scoring_version')}, this checkout's {sv}"
            if info.get("scoring_version") != sv else f"scoring_version {sv}, this checkout's too"]
    if info.get("scoring_behind"):
        what.append("made before data an index of other code added")
    again = ("simdb.py index from this checkout makes them again" if owns(info)["scoring"]
             else "run simdb.py index from the main checkout to make them again (this checkout's code isn't "
                  "main's, and its index leaves them)")
    return (f"catalog: the console serves the catalog's scoring macros ({'; '.join(what)}), not those simdb.py "
            f"lake and view run from this checkout: {again}")


# --- maintenance ------------------------------------------------------------------


def compact(keep_minutes=15):
    """Merges the written tables' small files, then, while no reader of the
    catalog reads (engine.alone, the module docs), lets go of the snapshots
    the next one superseded more than `keep_minutes` ago, and deletes the
    files that only those read or that merges replaced, scheduled for
    deletion more than `keep_minutes` ago: None, or why it left them for a
    later compacting (a reader held the catalog). It holds the readers'
    lock for that step alone: its writer attaches, and the merges run,
    before it takes the lock, so a reader waits for the step's own
    statements (engine.READ_WAIT_S). The latest snapshot stays
    whatever its age. The age spares the readers that take no lock (another
    checkout's older code, a DuckDB CLI) whose reads are shorter than it."""
    with latest():
        have = set(lake_columns())
        gone = [r["id"] for r in lake(
            "SELECT snapshot_id AS id FROM (SELECT snapshot_id, lead(snapshot_time) OVER (ORDER BY snapshot_id) AS "
            "next FROM ducklake_snapshots('lake')) "
            f"WHERE next < now() - INTERVAL {int(keep_minutes)} MINUTE ORDER BY id;")]
        merges = [f"CALL ducklake_merge_adjacent_files('lake', {q(t)}, schema => 'raw');" for t in WRITTEN if t in have]
        if merges:
            lake("\n".join(merges), write=True, out=None)
        versions = ", ".join(str(int(v)) for v in gone)
        sql = [f"CALL ducklake_expire_snapshots('lake', versions => [{versions}]);"] if gone else []
        sql.append(f"CALL ducklake_cleanup_old_files('lake', older_than => now() - INTERVAL "
                   f"{int(keep_minutes)} MINUTE);")
        # The writer attaches before the readers' lock is taken, so that
        # readers wait out the expire and delete step alone (READ_WAIT_S).
        with connected(write=True) as conn, engine.alone(lake_root()) as free:
            if free:
                durably(conn, "\n".join(sql))
        null_stats()
    return None if free else READ_HELD


def skipped_path():
    """lake/compact.skipped: why the last index to compact skipped it, or
    kept the snapshots (the module docs); there until an index compacts."""
    return lake_root() / "compact.skipped"


def compacted(say):
    """compact(), retried while the catalog's lock refuses it (each of its
    steps rolls back whole, and the merges again find what is left): None
    once done, or why it was skipped, the lock refusing it past the retries,
    or why it kept the snapshots and files it would let go of, a reader
    holding the catalog (skipped_path keeps either, and the next index
    compacts)."""
    try:
        why = retried(compact, say, "compacting")
    except store_host.DuckError as e:
        if not locked_out(e):
            raise
        why = f"the catalog stayed locked through {len(WRITE_RETRY_S) + 1} tries: " + " ".join(str(e).split())
        skipped_path().write_text(why + "\n")
        say("write", f"index: compacting skipped ({why}); the next index compacts")
        return why
    if why:
        skipped_path().write_text(why + "\n")
        say("write", f"index: compacting merged the files and kept the snapshots ({why}); the next index compacts")
        return why
    skipped_path().unlink(missing_ok=True)
    return None


def owed(say):
    """The compacting an earlier index skipped (skipped_path), done by an
    index with nothing else to do: compacted()'s, or None with none owed."""
    if not skipped_path().exists():
        return None
    say("write", "index: compacting (the last index skipped it)")
    return compacted(say)


# --- fetch ------------------------------------------------------------------------


def s3_spent(before, runs):
    """What the pulls of the farm runs `runs` the farm's S3 ledger logs past
    byte `before` cost, as farm.py prices them, and how many lines: a
    fetch's own, not the running totals and requests a live farm run's
    hosts and controller log meanwhile."""
    path = simdb().main_checkout() / "target" / "sim-farm" / "s3.jsonl"
    p = s3_prices()
    total = n = 0
    with contextlib.suppress(OSError):
        with open(path, "rb") as f:
            f.seek(before)
            for line in f.read().decode(errors="replace").splitlines():
                with contextlib.suppress(ValueError):
                    r = json.loads(line)
                    if not isinstance(r, dict) or r.get("source") != "pull" or r.get("run") not in runs:
                        continue
                    region = r.get("region", "")
                    cross = (sum(v for k, v in (r.get("up") or {}).items() if k not in ("here", region))
                             + sum(v for k, v in (r.get("down") or {}).items() if k not in ("internet", region)))
                    total += (sum((r.get("tier1") or {}).values()) * p["S3_TIER1"]
                              + sum((r.get("tier2") or {}).values()) * p["S3_TIER2"]
                              + cross / p["GB"] * p["S3_INTER_REGION_GB"]
                              + (r.get("down") or {}).get("internet", 0) / p["GB"] * p["S3_INTERNET_GB"]
                              + r.get("stored", 0) / p["GB"] * p["S3_STORAGE_GB_MONTH"]
                              * p["S3_KEPT_DAYS"] / 30)
                    n += 1
    return total, n


def ledger_size():
    with contextlib.suppress(OSError):
        return os.stat(simdb().main_checkout() / "target" / "sim-farm" / "s3.jsonl").st_size
    return 0


def fetch(exp, cells=None, arms=None, tables=(), workers=None, limit_mb=None, progress=None):
    """Copies what S3 holds of experiment `exp`'s jobs (`cells`, `arms`) into
    the cache, then indexes (`workers`, `progress` index's): the flushes
    holding their tables that the cache lacks (store.pull_sources: those
    alone), and with `tables` (of SAMPLE_TABLES) the fewest flushes giving the
    jobs those, and the tables their truth comes from (store's
    sample_plan and pull_samples, which refuses past `limit_mb`; asks,
    haves and seed_sends bring arrivals: seed_sends comes with sim-data,
    so `tables` takes it for its truth). Returns what it pulled and what S3
    charged for it."""
    say = sayer(progress)
    if not catalog_path().exists():
        index(workers, progress)
    bad = [t for t in tables if t not in store_host.SAMPLE_TABLES and t not in store.TRUTH]
    if bad:
        truth_of = ", ".join(t for t in store.TRUTH if t not in store_host.SAMPLE_TABLES)
        sys.exit(f"--tables {', '.join(bad)}: fetch takes the sample tables ({', '.join(store_host.SAMPLE_TABLES)}) "
                 f"and the tables whose truth they are ({truth_of}); the others come with a flush's sim-data")
    where = [f"exp_id = {q(exp)}"]
    if cells:
        where.append(f"cell IN ({', '.join(q(c) for c in cells)})")
    if arms:
        where.append(f"arm_label IN ({', '.join(q(a) for a in arms)})")
    keys = [r["k"] for r in lake(f"SELECT DISTINCT k FROM experiment_jobs WHERE {' AND '.join(where)};")]
    if not keys:
        sys.exit(f"experiment {exp} has no jobs" + (" of those cells and arms" if cells or arms else "")
                 + ": experiments lists them")
    before = ledger_size()
    out = Fetched(exp)
    with scratch() as tmp:
        jsonl(tmp / "keys.jsonl", [{"k": k} for k in keys])
        holders = lake(f"SELECT DISTINCT f.src FROM raw.farm_index f SEMI JOIN {read_jsonl(tmp / 'keys.jsonl', {'k': 'VARCHAR'})} w "
                       "USING (k) WHERE f.src LIKE 'farm/%';")
        # The farm runs its pulls can be of.
        runs = {r["src"].split("/")[1] for r in holders}
        lack = [r["src"] for r in holders if not store.have_src(r["src"])]
        if lack:
            say("pull", f"{exp}: pulling the {len(lack)} flushes the cache lacks", 0, len(lack))
            pulls, out.gone = store.pull_sources(lack)
            out.pulled = sorted({s for p in pulls for s in p.pulled})
            if out.gone:
                say("pull", f"{len(out.gone)} of them are gone from S3: their jobs' tables are left out")
        if tables:
            srcs = sorted({s for s in [r["src"] for r in holders] if store.have_src(s)} |
                          {r["src"] for r in lake(f"SELECT DISTINCT src FROM raw.runs SEMI JOIN "
                                                  f"{read_jsonl(tmp / 'keys.jsonl', {'k': 'VARCHAR'})} w USING (k);")
                           if store.have_src(r["src"])})
            runs |= {s.split("/")[1] for s in srcs if s.startswith("farm/")}
            v = (f"CREATE VIEW runs_all AS SELECT k, src FROM read_parquet({verdict.plist(verdict.files(srcs, 'runs'))}, "
                 f"union_by_name=true);\nCREATE VIEW runs AS SELECT k FROM "
                 f"{read_jsonl(tmp / 'keys.jsonl', {'k': 'VARCHAR'})};")
            store.pull_samples(v, tuple(tables), limit_mb=limit_mb, say=lambda m: say("pull", m))
    index(workers, progress)
    out.s3_usd, out.ledger_lines = s3_spent(before, runs)
    return out


# --- the readers ----------------------------------------------------------------------


def pool(name, size=1, guard=engine.Guard()):
    """An engine.Pool of `size` guarded readers of the catalog, `guard`'s
    limits theirs, spilling under the cache's tmp/<name>/; the extensions
    installed and checked first (extensions). They read the catalog as it
    serves every session, its verdicts and scoring objects the last
    index's, never a session's own (served_note says where those differ
    from this checkout's)."""
    extensions()
    return engine.Pool(lake_root(), store_host.cache_root() / "tmp" / name, size=size, guard=guard)


class Readers:
    """An engine.Pool's query over lake's readers: a connection of
    connected's for each query (with this process's own verdicts and
    scoring objects where they aren't the catalog's: privately), its one
    statement gated and its `$name`s bound as a pool's are (engine.run),
    or a script's, every statement gated before any runs (engine.script).
    The CLI's lake and saved views read through it, so they read what
    catalog.lake does. The extensions installed and checked first
    (extensions)."""

    def __init__(self):
        extensions()

    def query(self, sql, params=None, max_rows=None, timeout_s=None, text=False):
        """`sql`'s rows as engine.Pool.query gives them; store_host.DuckError
        where the catalog doesn't attach or this checkout's scoring macros
        don't load (connected)."""
        with connected(scoring=True) as conn:
            return engine.run(conn, sql, params, max_rows=max_rows, timeout_s=timeout_s, guard=True, text=text)

    def script(self, sql, params=None, text=False):
        """The Results of the statements of the script `sql` that the CLI
        prints, as engine.script gives them through the gate (`guard`), on
        one connection; store_host.DuckError where the catalog doesn't
        attach or this checkout's scoring macros don't load (connected)."""
        with connected(scoring=True) as conn:
            return engine.script(conn, sql, params, text=text, guard=True)


# --- the console's schema ------------------------------------------------------------

# What GET /console/schema answers, a query each, and how many rows each
# may hold.
SCHEMA = {
    "tables": "SELECT table_schema AS schema, table_name AS name, "
              "list({name: column_name, type: data_type} ORDER BY ordinal_position) AS columns "
              "FROM information_schema.columns WHERE table_catalog = 'lake' GROUP BY ALL ORDER BY ALL",
    "table_catalog": "SELECT * FROM table_catalog ORDER BY name",
    "metric_catalog": "SELECT * EXCLUDE (first_seen, last_seen) FROM metric_catalog ORDER BY tbl, name",
    "event_kinds": "SELECT * FROM event_kinds ORDER BY sim, kind",
    "experiments": "SELECT exp_id, kind, started_at, tiers, arm_labels, base, question, cells, jobs "
                   "FROM experiments ORDER BY started_at DESC NULLS LAST, exp_id",
    "catalog_info": "SELECT * FROM catalog_info",
}
SCHEMA_ROWS = 200_000


def schema(pool):
    """{part: [row]} of SCHEMA's queries over `pool` (an engine.Pool of the
    catalog's guarded readers), each row a dict of the console's JSON
    values (engine.Result.json)."""
    out = {}
    for part, sql in SCHEMA.items():
        j = pool.query(sql, max_rows=SCHEMA_ROWS, timeout_s=60).json()
        names = [c["name"] for c in j["columns"]]
        out[part] = [dict(zip(names, r)) for r in j["rows"]]
    return out
