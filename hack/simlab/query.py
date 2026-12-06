# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The cache's selections and the queries over them, as results, and the
text hack/sim-db/simdb.py prints of each (its module docs say what they
are).

A Selection picks runs as simdb.py's options do (--src, --cell, --arm,
--seed, --since, --until, --bin, --pull-mb). `views` makes the views over
it in DuckDB (the canonical source of each key, the rows a farm run
reused, the suite's cells and arms, the derived tables, macros.sql's),
which a Views holds with a connection of its own; each query returns an
engine.Result (its values the CLI's JSON values by `records()`), and its
`*_text` renderer the text simdb.py prints of those records.

  views(sel, derived=True, fetch=True, say=None) -> Views
  sql(sel, query, reads=False, text=False) -> [engine.Result]
  pooled(sel, by="none") -> engine.Result
  aligned(sel, event, field="lag_p99", per="run", node=None, peer=None,
          detail=None, pool=False, before=10, after=60, nth=1) -> engine.Result
  events(sel) -> engine.Result
  osc(sel) -> engine.Result
  forecast(sel) -> Forecast(have, prediction)
  spec(sel, by="phase") -> Spec(requests, parks)
  selected_rows(sel, fields=None) -> [dict]
  pull_run(run, reads=False, cell=None, arm=None, seed=None, dry_run=False,
           commits=(), since=None) -> Pulled
  prune_run(run, commits=(), since=None, dry_run=False) -> Pruned
  pooled_text(rows, by), aligned_text(rows, ...), events_text(rows),
  osc_text(rows), forecast_text(rows), spec_text(requests, parks),
  pull_text(pulled), prune_text(pruned)

The forecast log comes in two schemas, told apart by their columns: the
HAVE samples' (first_sight, lazy) and the arrival models' predictions'
(extrapolated, and where logged tail_ms). A Forecast holds a Result for
each the selection has, and its records() are the HAVE samples' rows (as
they always were), then the predictions' (`kind` "prediction"). A table's
columns its era lacks read NULL in the queries over it (OPTIONAL_COLS),
the views keeping the files' own.

The views of seconds and bins (none_read: fields.toml declares their none
-1) read each numeric column's -1 but the ids' as NULL, by the lake's
views' rule (catalog.none_all_read): the legacy controller's counters
under another controller, which a sum (`aligned`, bins_by) would
otherwise take as counts. The other tables' views keep their files'
values, whose -1 ids and times their commands read as none.

The decision log's view, asks, is the table as the sims write it
(asks_log: what each request was decided on) with its truth, the peers'
holds joined from arrivals, as spec_requests' columns hold theirs
(asks_view, which makes the catalog's asks view too). The HAVE log's
view, haves, is main's table as written (haves_log) with the announcing
peer's hold from arrivals and the knowledge delay from it (haves_view).
The seed's sends, seed_sends, are the table as written (seed_sends_log)
with the peer's hold of each chunk from arrivals (seed_sends_view).

and the selection's parts, which other modules use too:

  asks_view(name, asks, arrivals, asks_cols, arrivals_cols) -> sql
  haves_view(name, haves, arrivals, haves_cols, arrivals_cols) -> sql
  seed_sends_view(name, sends, arrivals, sends_cols, arrivals_cols) -> sql
  columns(paths) -> {column}
  sources(patterns) -> [src]          (simlab.store's)
  reused(srcs, stored) -> (sql | None, [src])
  source_ranks(srcs) -> {src: rank}
  suite_index(run), suite_cells(names), arm_label(knob, sim, arm, env)
  rows(pairs) -> {(src, k): row}
  pull_sources(srcs) -> [src]

A query that the selection can't answer raises Refused (store's: a
SystemExit, its message why); a failing statement store_host.DuckError,
DuckDB's message. `say` takes the lines a selection says on the way (a
pull of what it reused, of its samples), stderr's by default.
"""

import contextlib
import dataclasses
import json
import shutil
from pathlib import Path

from . import engine, store, store_host, verdict, vocab
from .store import Refused, have_src, manifest_of, sources  # noqa: F401
from .store_host import SAMPLE_TABLES, TABLES, ident, q, struct
from .verdict import DERIVED, derived_dir, files, judge, load_series, plist, wanted

# The most a query pulls of the sample tables (SAMPLE_TABLES) by default
# (`--pull-mb`).
PULL_MB = 1000
# The settings a run writes a table under, as fields.toml's tables declare
# them (`knobs`): each knob's name after STRIMS_SIM_, any one of them
# writing it; a table not here every run with tables writes.
TABLE_KNOBS = {t: tuple(e["knobs"]) for t, e in vocab.fields()["tables"].items() if e.get("knobs")}
# macros.sql: the views' macros.
MACROS = Path(__file__).with_name("sql") / "macros.sql"
# The phase of a second past the verdict's (the vocabulary's):
# scoring.sql's viewer_phases_of gives a viewer's, `pooled` a read's
# through it, and `spec` a request's. The verdict's phases are the others.
TAIL = vocab.TAIL
# scoring.sql's macros the views over the cache hold too (where they have
# the tables each needs), so the lab's queries and the catalog's read one
# definition: the sketch's quantiles (every quantile the lab takes) among
# them.
SCORING_MACROS = ("sketch_exp", "sketch_lo", "sketch_floor", "sketch_quantile", "sketch_quantiles",
                  "viewer_phases_of", "playback_of")
# The retired kinds whose rows of a sim read as another kind by their
# value, as vocab.toml's notes on the kind say: {(id, sim): (value, current
# id)}, the row's value then none. strims-sim's parent_lost of -1, a
# departure its viewer never noticed, timed at the departure, is a
# parent_departed, with no stream count.
BY_VALUE = {("parent_lost", "strims-sim"): (-1, "parent_departed")}


@dataclasses.dataclass
class Selection:
    """The runs a query reads: `src` (cache paths, globs, default every
    one), `cell` and `arm` (globs) and `seed`; the reads' times `since`
    and `until` (s from the stream's start), the bins `bin` (ms) and the
    most of the sample tables a query pulls from S3, `pull_mb`."""
    src: list = None
    cell: list = None
    arm: list = None
    seed: list = None
    since: float = None
    until: float = None
    bin: int = 1000
    pull_mb: float = PULL_MB

    @classmethod
    def of(cls, a):
        """The selection simdb.py's options `a` (argparse's) give."""
        return cls(**{f.name: getattr(a, f.name, f.default) for f in dataclasses.fields(cls)})


@dataclasses.dataclass
class Views:
    """The SQL that makes a selection's views, the tables it has, and an
    in-memory DuckDB instance holding them, made at its first query and
    closed by `close` (or the end of a `with`), which removes its spill
    dir (store_host.spill_dir)."""
    sql: str
    have: set = dataclasses.field(default_factory=set)
    conn: object = dataclasses.field(default=None, repr=False)
    tmp: object = dataclasses.field(default=None, repr=False)

    def connection(self):
        if self.conn is None:
            engine.need_module()
            self.tmp = store_host.spill_dir()
            try:
                self.conn = engine.store(":memory:", None, None, self.tmp)
                store.shown(self.conn, self.sql)
            except BaseException:
                self.close()
                raise
        return self.conn

    def results(self, sql, text=False):
        """The Results of the statements of `sql` the CLI prints, over the
        views (store.shown)."""
        return store.shown(self.connection(), sql, text=text)

    def run(self, sql):
        """The last Result `sql` shows, or None."""
        got = self.results(sql)
        return got[-1] if got else None

    def records(self, sql):
        """The rows of the last statement `sql` shows, as the CLI's JSON
        gave them ([] for none)."""
        got = self.run(sql)
        return got.records() if got else []

    def close(self):
        if self.conn is not None:
            self.conn.close()
            self.conn = None
        if self.tmp is not None:
            shutil.rmtree(self.tmp, ignore_errors=True)
            self.tmp = None

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


def stderr(message):
    store.stderr(message)


def records(sql):
    """The rows of `sql`'s last shown statement, run in an instance of its
    own, as the CLI's JSON gave them."""
    return store.execute(sql)


# --- rows ---------------------------------------------------------------------


def rows(pairs):
    """The rows of `pairs` of (src, k) in the cache, {(src, k): row}: each
    the sim's row (less its series), its renamed fields under their current
    names (vocab.canonical_row, as the catalog's rows view), with
    `_verdict` and `_metrics` (simlab.verdict's) from its tables' series,
    `_wall_s` and `_rss_mb`."""
    pairs = sorted(set(pairs))
    runs = files(sorted({s for s, _ in pairs}), "runs")
    if not pairs or not runs:
        return {}
    with store.installed():
        got = load_series(pairs)
    out = {}
    for r in records(f"SELECT src, k, sim, row_json, wall_s, rss_mb FROM read_parquet({plist(runs)}, "
                     f"union_by_name=true) SEMI JOIN {wanted(pairs)} USING (src, k);"):
        row = vocab.canonical_row(json.loads(r["row_json"]), verdict.VOCAB_SIMS.get(r["sim"], r["sim"]))
        row["_wall_s"], row["_rss_mb"] = r["wall_s"], r["rss_mb"]
        _, s = got.get((r["src"], r["k"]), ({}, None))
        row["_verdict"], row["_metrics"] = judge(s)
        out[(r["src"], r["k"])] = row
    return out


def pull_sources(srcs):
    """Pulls the farm flushes among the sources `srcs` (farm/<run>/
    <instance>/<seq>) that the cache lacks, those alone, less their
    samples (store.pull_sources); returns those still missing (expired
    from S3, or never uploaded)."""
    return store.pull_sources(srcs)[1]


# --- derived tables -----------------------------------------------------------

# The derived tables a source has once judged (verdict.derive_source).
JUDGED = (*DERIVED, "verdicts")
# The processes `derive` judges more than one source in (verdict.derive's
# workers: None its default, 0 this process).
WORKERS = None


def judged(src):
    """Whether source `src` has its derived tables (verdict.derive_source)."""
    name = src.replace("/", "~") + ".parquet"
    return all((derived_dir(t) / name).exists() for t in JUDGED)


def derive(srcs):
    """Makes the derived tables of the sources `srcs` that lack them
    (verdict.derive): one in this process, more in a pool. Refused names
    those that failed; the runs the verdict failed on, which have no
    verdict, are said on stderr."""
    lacking = [s for s in srcs if not judged(s)]
    if not lacking:
        return
    with store.installed():
        got = verdict.derive(lacking, workers=0 if len(lacking) == 1 else WORKERS)
    for src, runs in sorted(got.unjudged.items()):
        stderr(verdict.unjudged_text(src, runs))
    if got.failed:
        raise Refused("\n".join(f"verdicts: {s}: {e}" for s, e in sorted(got.failed.items())))


def derived_paths(table, srcs):
    """Derived `table`'s files of the sources `srcs` that have one."""
    d = derived_dir(table)
    return [str(d / name) for name in (s.replace("/", "~") + ".parquet" for s in srcs) if (d / name).exists()]


def derived_files(table, srcs):
    """SQL reading derived `table`'s files of the sources `srcs`, as `x`,
    else None. The `v=` directory isn't a hive partition, and a `v` column
    a file holds (DuckDB's, from a file written there with hive
    partitioning on) is left out."""
    f = derived_paths(table, srcs)
    if not f:
        return None
    return (f"(SELECT COLUMNS(lambda c: c <> 'v') FROM read_parquet({plist(f)}, union_by_name=true, "
            "hive_partitioning=false)) x")


# --- selection and views ------------------------------------------------------


def suite_index(run):
    """Suite farm run `run`'s index: the main checkout's
    target/sim-suite/farm-runs/<run>.json, or while suite.py keeps it apart
    (written by `farm --no-run`, the run started by hand) pending/<run>.json
    there; {} if neither."""
    d = store_host.main_checkout() / "target" / "sim-suite" / "farm-runs"
    for p in (d / f"{run}.json", d / "pending" / f"{run}.json"):
        try:
            return json.loads(p.read_text())
        except (OSError, ValueError):
            continue
    return {}


def arm_label(knob, sim, arm, env):
    """A suite farm job's arm, as simdb and suite.py both name it: when its
    run's index names a knob (`knob`, by sim: a `--sets` run's), the value
    the job's `env` gives its sim's, its set; else `arm`, its matrix's arm
    (a `--refs` name). views names its runs' arms this way in SQL."""
    k = (knob or {}).get(sim)
    return arm if k is None else (env or {}).get(k, arm)


def suite_cells(names):
    """The suite cells that farm matrices named `names` run: a suite farm
    run's matrices are <run>-<i>, the i-th cell of its index (suite_index),
    and a run's arms are named by arm_label, from the knob its index names.
    By matrix: (<cell>@<run>, knob), a name of the matrix alone, so a cell
    that two suite runs share (a farm run of several tiers, an A/B and its
    confirmation) is apart whichever of them a selection holds. Names no
    index tells are left out."""
    idx, got = {}, {}
    for n in names:
        run, _, i = (n or "").rpartition("-")
        if not (len(run) == 6 and run[0] == "s" and i.isdigit()):
            continue
        if run not in idx:
            idx[run] = suite_index(run)
        cells = idx[run].get("cells") or []
        if int(i) < len(cells):
            c = cells[int(i)]
            got[n] = (f"{c['name']}@{run}", (idx[run].get("knob") or {}).get(c.get("sim")))
    return got


def reused(srcs, stored):
    """The rows the farm runs of sources `srcs` count by reference, as SQL
    of (k, src, matrix, arm), else None, and the sources holding them: the
    lines of their matrices' indexes (the main checkout's
    target/sim-farm/<matrix>/index.jsonl) whose row ran for another job
    (`from` names the matrix of the job that ran it: an earlier run's, a
    matrix of its own that shares the job, or, for another arm of the
    matrix whose binary is the same bytes, the matrix itself, whose flush
    stores the row under the arm that ran it), and those without `from`
    whose row the flush stores under another cell or arm (a key that two
    jobs ran into one flush, which keeps one copy of it: two arms of one
    binary before the farm ran such a key once). `stored` is SQL of the
    runs of `srcs` (runs_of's), and a run's matrices are its state's list
    and the cells its rows there were stored under. A line of a row stored
    under its own cell and arm adds nothing: the views count a key once a
    cell and arm."""
    farm = store_host.main_checkout() / "target" / "sim-farm"
    names = {r["cell"] for r in records(f"SELECT DISTINCT cell FROM {stored} WHERE src LIKE 'farm/%';")}
    for run in {s.split("/")[1] for s in srcs if s.startswith("farm/")}:
        with contextlib.suppress(OSError):
            names |= set((farm / run / "matrices").read_text().split())
    paths = sorted(str(farm / n / "index.jsonl") for n in names if n and (farm / n / "index.jsonl").is_file())
    if not paths:
        return None, []
    matrix = r"regexp_extract(filename, '([^/]+)/index\.jsonl$', 1)"
    cols = struct({"key": "VARCHAR", "src": "VARCHAR", "arm": "VARCHAR", "from": "VARCHAR"})
    lines = (f"(SELECT key AS k, src, {matrix} AS matrix, arm, \"from\" AS ran_for FROM read_json({plist(paths)}, "
             f"format='newline_delimited', columns={cols}, filename=true, ignore_errors=true) "
             f"WHERE src IS NOT NULL)")
    sql = (f"(SELECT k, src, matrix, arm FROM {lines} WHERE ran_for IS NOT NULL "
           f"UNION SELECT l.k, l.src, l.matrix, l.arm FROM {lines} l "
           f"JOIN (SELECT DISTINCT k, src, cell, arm FROM {stored}) s ON s.k = l.k AND s.src = l.src "
           f"WHERE l.ran_for IS NULL AND (s.cell <> l.matrix OR s.arm IS DISTINCT FROM l.arm))")
    held = [r["src"] for r in records(f"SELECT DISTINCT src FROM {sql};")]
    return (sql if held else None), held


def source_ranks(srcs):
    """{src: rank} over the cache's sources `srcs`, the higher the rank the
    sooner the views take a key's tables from it: the source holding the
    most of the sims' tables (a farm run's reads come with `pull --reads`),
    then the later flush (its manifest's `at`), then a farm flush's later
    seq (farm/<run>/<instance>/<seq>, by number), then the name."""
    root = store_host.cache_root() / "cache"

    def key(s):
        last = s.rsplit("/", 1)[-1]
        seq = int(last) if s.startswith("farm/") and last.isdigit() else -1
        return sum((root / s / f"{t}.parquet").exists() for t in TABLES), manifest_of(s).get("at") or "", seq, s

    return {s: n for n, s in enumerate(sorted(srcs, key=key))}



def runs_of(srcs):
    """The runs of the cache sources `srcs`, as one relation: their runs
    files by name, less the columns older stores wrote and no sim fills
    (store_host.RETIRED_RUN_COLS)."""
    retired = ", ".join(q(c) for c in store_host.RETIRED_RUN_COLS)
    return (f"(SELECT COLUMNS(lambda c: c NOT IN ({retired})) "
            f"FROM read_parquet({plist(files(srcs, 'runs'))}, union_by_name=true))")

def views(sel, derived=True, fetch=True, say=None):
    """The views over selection `sel`'s sources (a Views). A farm source's
    runs name the suite cells and arms its matrices ran (suite_cells), and
    a farm run's cells hold the rows it reused (reused: their sources'
    tables join the views, pulled into the cache when it lacks them,
    unless not `fetch`); `matrix` is the matrix (or local cell) a run
    counts for. With `derived` the sources' derived tables are made where
    they lack them (derive) and join the views."""
    say = say or stderr
    srcs = sources(sel.src)
    if not srcs:
        raise Refused("no runs in the cache match --src")
    stored = runs_of(srcs)
    moved, held = None, []
    if any(s.startswith("farm/") for s in srcs):
        moved, held = reused(srcs, stored)
    lack = [s for s in held if not have_src(s)]
    if lack and not fetch:
        say(f"the cache lacks {len(lack)} flushes whose rows the selection's runs reused: left out")
    elif lack:
        say(f"pulling the {len(lack)} flushes whose rows the selection's runs reused")
        gone = pull_sources(lack)
        if gone:
            say(f"{len(gone)} of them are gone from S3 (a week's): their rows are left out")
    srcs = sorted({*srcs, *(s for s in held if have_src(s))})
    if derived:
        derive(srcs)
    read_runs = f"(SELECT *, cell AS matrix FROM {stored})"
    if moved:
        read_runs = (f"(SELECT * FROM {read_runs} UNION ALL BY NAME "
                     f"SELECT r.* REPLACE (m.matrix AS cell, m.arm AS arm), m.matrix "
                     f"FROM {runs_of(srcs)} r "
                     f"JOIN {moved} m USING (k, src))")
    cells = {}
    if any(s.startswith("farm/") for s in srcs):
        cells = suite_cells([r["matrix"] for r in records(f"SELECT DISTINCT matrix FROM {read_runs};")])
    if cells:
        pairs = ", ".join(f"({q(n)}, {q(c)}, {q(k) if k else 'NULL'})" for n, (c, k) in cells.items())
        # The arm as arm_label names it.
        read_runs = (
            f"(SELECT r.* REPLACE (coalesce(m.cell, r.cell) AS cell, CASE WHEN m.knob IS NULL THEN r.arm "
            f"ELSE coalesce(json_extract_string(r.env, '$.' || m.knob), r.arm) END AS arm) "
            f"FROM {read_runs} r LEFT JOIN (VALUES {pairs}) m(matrix, cell, knob) ON r.matrix = m.matrix)"
        )
    # A testbed run's cell is its knobs' (simlab.testbed.cell_sql), as the
    # index names it, and one with a node that never ran (no seconds of its
    # own: catalog.RAN) is no run here either.
    keying = []
    if "sim" in columns(files(srcs, "runs")) and records(
            f"SELECT count(*) AS n FROM {stored} WHERE sim = 'testbed';")[0]["n"]:
        from . import testbed

        keying = [testbed.tiers_sql("testbed_tiers"), testbed.cell_sql("testbed_tiers")]
        secs = files(srcs, "seconds")
        ran = (f"(r.sim IS DISTINCT FROM 'testbed' OR (r.k, r.src) IN (SELECT DISTINCT k, src FROM "
               f"read_parquet({plist(secs)}, union_by_name=true)))" if secs else "(r.sim IS DISTINCT FROM 'testbed')")
        read_runs = (f"(SELECT r.* REPLACE (CASE WHEN r.sim = 'testbed' THEN testbed_cell(json_transform(r.env, "
                     f"'\"MAP(VARCHAR, VARCHAR)\"')) ELSE r.cell END AS cell) FROM {read_runs} r WHERE {ran})")
    where = []
    if sel.cell:
        # A testbed run's cell is its tier's and its name's
        # (robust:halve-15-10@root-class): the name alone matches it where
        # the selection's runs hold it in one tier, and a glob of names
        # matches where they hold each name it matches in one tier; one
        # matching a name they hold in two is refused.
        named = "split_part(split_part(cell, '@', 1), ':', 2)"
        for c in sel.cell:
            two = records(
                "\n".join(keying) + f"\nSELECT {named} AS name, list(DISTINCT split_part(cell, ':', 1) "
                f"ORDER BY split_part(cell, ':', 1)) AS tiers FROM {read_runs} "
                f"WHERE contains(split_part(cell, '@', 1), ':') AND {named} GLOB {q(c)} GROUP BY ALL "
                f"HAVING len(tiers) > 1 ORDER BY name;")
            if two:
                raise Refused(f"--cell {c} names testbed cells of two tiers ("
                              + ", ".join(f"{t}:{r['name']}" for r in two for t in r["tiers"]) + "): name the one")
        where.append("(" + " OR ".join(f"cell GLOB {q(c)} OR split_part(cell, '@', 1) GLOB {q(c)} "
                                       f"OR (contains(split_part(cell, '@', 1), ':') AND {named} GLOB {q(c)})"
                                       for c in sel.cell) + ")")
    if sel.arm:
        where.append("(" + " OR ".join(f"arm GLOB {q(x)}" for x in sel.arm) + ")")
    if sel.seed:
        where.append(f"seed IN ({', '.join(str(int(s)) for s in sel.seed)})")
    rank = "(VALUES " + ", ".join(f"({q(s)}, {n})" for s, n in source_ranks(srcs).items()) + ") h(src, rank)"
    sql = [
        *keying,
        f"CREATE VIEW runs_all AS SELECT * FROM {read_runs};",
        # A key's tables come from one source, whatever cells it counts in
        # (the copies are one job's): the top of source_ranks. So (k) is a
        # key's whole identity in the views, and USING (k) joins the rows
        # USING (k, src) does.
        f"CREATE VIEW canon AS SELECT k, src FROM runs_all LEFT JOIN {rank} USING (src) "
        "QUALIFY row_number() OVER (PARTITION BY k ORDER BY coalesce(rank, -1) DESC) = 1;",
        # A key in two cells (a job the farm reused) or two arms of one (arms
        # whose binaries are the same bytes) counts in each, with its own
        # row (its copy in the key's source, else its top one).
        f"CREATE VIEW runs AS SELECT * FROM (SELECT r.* REPLACE (c.src AS src) FROM runs_all r JOIN canon c USING (k) "
        f"LEFT JOIN {rank} ON h.src = r.src QUALIFY row_number() OVER (PARTITION BY r.k, r.cell, r.arm "
        "ORDER BY r.src = c.src DESC, coalesce(h.rank, -1) DESC) = 1)"
        + (" WHERE " + " AND ".join(where) if where else "") + ";",
    ]
    have = {"runs"}
    for t in ("scalars", *TABLES):
        f = files(srcs, t)
        if f:
            cols = none_read(t, f)
            if t == "viewers":
                # strims-sim names a viewer's node its host: `node` in both
                # sims, as events, node_bins and forecast name it.
                got = {r["column_name"] for r in records(f"DESCRIBE SELECT * FROM read_parquet({plist(f)}, "
                                                         "union_by_name=true);")}
                if "host" in got:
                    cols = "x.* REPLACE (coalesce(x.node, x.host) AS node)" if "node" in got else "x.*, x.host AS node"
            join = ""
            if t == "events":
                # A retired kind's events read as its replacement's for the
                # run's sim (none where the runs don't name it: a retired
                # kind's replacement by sim then reads as it was written),
                # written_kind the id the run wrote.
                sim = "NULL::VARCHAR"
                if "sim" in columns(files(srcs, "runs")):
                    sim = ("CASE r_.sim " + " ".join(f"WHEN {q(a)} THEN {q(b)}" for a, b in verdict.VOCAB_SIMS.items())
                           + " ELSE r_.sim END")
                    join = "JOIN (SELECT DISTINCT k, src, sim FROM runs_all) r_ USING (k, src) "
                cols = (f"x.* REPLACE ({current_kind_sql('x.kind', sim, 'x.value')} AS kind, "
                        f"{current_value_sql('x.kind', sim, 'x.value')} AS value), x.kind AS written_kind")
            view = LOGGED.get(t, t)
            sql.append(f"CREATE VIEW {view} AS SELECT {cols} FROM read_parquet({plist(f)}, union_by_name=true) x "
                       f"{join}SEMI JOIN runs USING (k, src);")
            have.add(t)
    if "asks" in have:
        sql.append(asks_view("asks", "asks_log", "arrivals", columns(files(srcs, "asks")),
                             columns(files(srcs, "arrivals"))))
    if "haves" in have:
        sql.append(haves_view("haves", "haves_log", "arrivals", columns(files(srcs, "haves")),
                              columns(files(srcs, "arrivals"))))
    if "seed_sends" in have:
        sql.append(seed_sends_view("seed_sends", "seed_sends_log", "arrivals", columns(files(srcs, "seed_sends")),
                                   columns(files(srcs, "arrivals"))))
    if derived:
        for t in JUDGED:
            if f := derived_files(t, srcs):
                sql.append(f"CREATE VIEW {t} AS SELECT x.* FROM {f} SEMI JOIN runs USING (k, src);")
                have.add(t)
    # macros.sql's call scoring.sql's: those first.
    # A column need is judged by the table's files, a derived table's by
    # its derived files (derived_files leaves `v` out): a view that adds
    # columns (the asks' truth) holds more than they do.
    def cols(t):
        if derived and t in JUDGED:
            return columns(derived_paths(t, srcs)) - {"v"}
        return columns(files(srcs, t))

    sql += scoring_macros(have, cols)
    sql += macros(have)
    return Views("\n".join(sql), have)


def by_value_sql(kind, sim, value):
    """SQL of whether an event is a BY_VALUE row, by its `kind`, `sim` and
    `value` (SQL of each, as current_kind_sql's), and the kind it reads
    as: [(condition, id)]."""
    return [(f"{kind} = {q(kid)} AND {sim} = {q(s)} AND {value} = {v}", c) for (kid, s), (v, c) in BY_VALUE.items()]


def current_kind_sql(kind, sim, value):
    """SQL of an event's kind as the vocabulary's current id: `kind`, SQL
    of the id its run wrote, a retired one as its replacement for the
    run's sim (`sim`, SQL of a vocab.SIMS name: vocab.current), a
    BY_VALUE row by its `value` (SQL), and a current one as it is. The
    events views read it, the catalog's and these, with
    current_value_sql's value."""
    whens = [f"WHEN {cond} THEN {q(c)}" for cond, c in by_value_sql(kind, sim, value)]
    for kid in vocab.retired():
        by = {s: c for s in vocab.SIMS if (c := vocab.current(kid, s))}
        if len(by) == len(vocab.SIMS) and len(set(by.values())) == 1:
            whens.append(f"WHEN {kind} = {q(kid)} THEN {q(by[vocab.SIMS[0]])}")
        else:
            sims = " ".join(f"WHEN {q(s)} THEN {q(c)}" for s, c in by.items())
            whens.append(f"WHEN {kind} = {q(kid)} THEN CASE {sim} {sims} ELSE {kind} END")
    return f"CASE {' '.join(whens)} ELSE {kind} END" if whens else kind


def current_value_sql(kind, sim, value):
    """SQL of an event's value as its current kind (current_kind_sql)
    holds it: none on a BY_VALUE row, else `value`."""
    conds = [f"({cond})" for cond, _ in by_value_sql(kind, sim, value)]
    return f"CASE WHEN {' OR '.join(conds)} THEN NULL ELSE {value} END" if conds else value


def columns(paths):
    """The columns of Parquet files `paths`, read by name (none for none)."""
    return set(column_types(paths))


def column_types(paths):
    """The columns of Parquet files `paths`, read by name, with their types:
    {name: DuckDB's type} (none for none)."""
    if not paths:
        return {}
    return {r["column_name"]: r["column_type"]
            for r in records(f"DESCRIBE SELECT * FROM read_parquet({plist(paths)}, union_by_name=true);")}


def none_read(t, paths):
    """The select list of table `t`'s view (its files `paths`): in a table
    fields.toml declares none -1 (catalog.NONE_ALL: seconds and bins, the
    per-second and per-bin counters `aligned` and bins_by sum), each
    numeric column but the ids read as NULL at -1, declared or not, and a
    text one as written (catalog.none_all_read, by which the lake's view
    reads it too: catalog.view_sql); every column as written in any other
    table."""
    from . import catalog

    if t not in catalog.NONE_ALL:
        return "x.*"
    none = sorted(catalog.none_all_read(column_types(paths)))
    if not none:
        return "x.*"
    return "x.* REPLACE (" + ", ".join(f"nullif(x.{ident(c)}, -1) AS {ident(c)}" for c in none) + ")"


# An ask's truth, as spec_requests' (catalog.NORMALIZED's asks), from h.held_ms: the
# peer's first hold of the chunk in its incarnation then; all NULL for a
# job whose holds the views lack (known). The holds, the asks and the
# channels' opens keep whole ms of finer clocks (the sim's 250 µs step, a
# testbed node's), as HAVE_TRUTH's do, so a hold in the ms its channel
# opened reads live and not a backlog, and an err_ms of 0 (spec_late's) is
# a hold within about a ms of the ask's arrival either way.
ASK_TRUTH = {
    "held_ms": "h.held_ms",
    "live": "coalesce(h.held_ms >= a.since_ms AND h.held_ms >= a.channel_open_ms, false)",
    "err_ms": "h.held_ms - (a.t_ms + a.rtt_ms // 2)",
    "pred_err_ms": "h.held_ms - a.predicted_ms",
    "held_by_p50": "h.held_ms <= a.predicted_ms",
    "held_by_p90": "h.held_ms <= a.predicted_p90_ms",
    "held_by_p99": "h.held_ms <= a.predicted_p99_ms",
    "held_by_horizon": "h.held_ms <= a.predicted_horizon_ms",
}
# ASK_TRUTH's columns that read a column some logs lack, with its type:
# NULL in their views (the park4 line's asks predict quantiles, main's a
# horizon).
ASK_TRUTH_NEEDS = {"held_by_horizon": ("predicted_horizon_ms", "BOOLEAN")}


# The tables whose views add their truth, and the views of the tables as
# the sims write them.
LOGGED = {"asks": "asks_log", "haves": "haves_log", "seed_sends": "seed_sends_log"}

# A HAVE's truth, from h.held_ms: the announcing peer's first hold of the
# chunk in its incarnation then; the knowledge delay, from that hold to
# the HAVE's arrival; live, held after the channel opened (an arrival the
# HAVE tracked, not a backlog the channel's first HAVEs announce).
HAVE_TRUTH = {
    "held_ms": "h.held_ms",
    "delay_ms": "a.t_ms - h.held_ms",
    "live": "coalesce(h.held_ms >= a.channel_open_ms, false)",
}


def known_relation(arrivals, arrivals_cols):
    """The (k, src) of the jobs whose holds the `arrivals` relation
    (columns `arrivals_cols`) holds, whose asks' and HAVEs' truth the views
    know; none without `incarnation`."""
    if "incarnation" in arrivals_cols:
        return f"SELECT DISTINCT k, src FROM {arrivals}"
    return "SELECT NULL::VARCHAR AS k, NULL::VARCHAR AS src WHERE false"


def known(expr):
    """Truth column `expr`, NULL for a job whose holds the views lack (the
    known_relation joined as kn)."""
    return f"CASE WHEN kn.k IS NOT NULL THEN {expr} END"


def held_relation(arrivals, arrivals_cols):
    """Each (k, src, node, seq, incarnation)'s first hold, `held_ms`, of the
    `arrivals` relation (columns `arrivals_cols`); none without
    `incarnation`."""
    if "incarnation" in arrivals_cols:
        return f"SELECT k, src, node, seq, incarnation, min(t_ms) AS held_ms FROM {arrivals} GROUP BY ALL"
    return ("SELECT NULL::VARCHAR AS k, NULL::VARCHAR AS src, NULL::BIGINT AS node, NULL::BIGINT AS seq, "
            "NULL::BIGINT AS incarnation, NULL::BIGINT AS held_ms WHERE false")


def haves_view(name, haves, arrivals, haves_cols, arrivals_cols):
    """The statement making view `name`: main's HAVE log `haves` (a
    relation of the table as the sims write it, its columns `haves_cols`)
    with HAVE_TRUTH from the announcing peer's first hold of the chunk in
    its incarnation at the HAVE, the `arrivals` relation's earliest row
    (columns `arrivals_cols`) of node = peer, seq and incarnation =
    peer_incarnation: held_ms, delay_ms (the HAVE's arrival less it) and
    live. NULL, live false, without such a hold; all NULL, live too, for a
    job the relation holds no hold of (known_relation), as where arrivals
    lacks `incarnation`: its truth unknown, not never held."""
    truth = ", ".join(f"{known(e)} AS {c}" for c, e in HAVE_TRUTH.items())
    return (f"CREATE OR REPLACE VIEW {name} AS SELECT a.*, {truth} FROM {haves} a LEFT JOIN "
            f"({held_relation(arrivals, arrivals_cols)}) h ON h.k = a.k AND h.src = a.src AND h.node = a.peer "
            "AND h.seq = a.seq AND h.incarnation = a.peer_incarnation "
            f"LEFT JOIN ({known_relation(arrivals, arrivals_cols)}) kn ON kn.k = a.k AND kn.src = a.src;")


# A seed send's truth (catalog.NORMALIZED's seed_sends), from h.held_ms: the
# peer's first hold of the chunk in its incarnation then; NULL for a job
# whose holds the views lack (known).
SEND_TRUTH = {"held_ms": "h.held_ms"}


def seed_sends_view(name, sends, arrivals, sends_cols, arrivals_cols):
    """The statement making view `name`: the seed's sends `sends` (a
    relation of the table as the sims write it, its columns `sends_cols`)
    with SEND_TRUTH from the peer's first hold of the chunk in its
    incarnation at the send's queueing, the `arrivals` relation's earliest
    row (columns `arrivals_cols`) of node = peer, seq and incarnation =
    peer_incarnation: held_ms, a written push's delivery where it comes
    after the queueing. NULL without such a hold (the peer never held the
    chunk in that incarnation); NULL too for a job the relation holds no
    hold of (known_relation), as where arrivals lacks `incarnation`: its
    truth unknown, not never held."""
    truth = ", ".join(f"{known(e)} AS {c}" for c, e in SEND_TRUTH.items())
    return (f"CREATE OR REPLACE VIEW {name} AS SELECT a.*, {truth} FROM {sends} a LEFT JOIN "
            f"({held_relation(arrivals, arrivals_cols)}) h ON h.k = a.k AND h.src = a.src AND h.node = a.peer "
            "AND h.seq = a.seq AND h.incarnation = a.peer_incarnation "
            f"LEFT JOIN ({known_relation(arrivals, arrivals_cols)}) kn ON kn.k = a.k AND kn.src = a.src;")


def asks_view(name, asks, arrivals, asks_cols, arrivals_cols):
    """The statement making view `name`: the decision log `asks` (a
    relation of the table as the sims write it, its columns `asks_cols`)
    with its truth, which the sims leave out, writing each ask as its log
    is taken, before the peers' later holds: ASK_TRUTH from the peer's
    first hold of the chunk in its incarnation at the request, the
    `arrivals` relation's earliest row (columns `arrivals_cols`) of node =
    peer, seq and incarnation = peer_incarnation. All NULL, `live` false,
    without such a hold; all NULL, `live` too, for a job the relation holds
    no hold of (known_relation), as where arrivals lacks `incarnation`:
    its truth unknown, not never held; and a truth whose column the log
    lacks (ASK_TRUTH_NEEDS) NULL. `live` is
    computed in whole ms, so a hold in the ms the requester's incarnation
    began or its channel opened counts, where spec_requests' (the sims')
    compares the times finer. A log that carries its truth (the branch's
    older asks, without peer_incarnation) keeps it."""
    if "peer_incarnation" not in asks_cols:
        return f"CREATE OR REPLACE VIEW {name} AS SELECT * FROM {asks};"
    held = held_relation(arrivals, arrivals_cols)
    own = [c for c in ASK_TRUTH if c in asks_cols]
    star = "a.*" + (f" EXCLUDE ({', '.join(own)})" if own else "")

    def expr(c, e):
        col, typ = ASK_TRUTH_NEEDS.get(c, (None, None))
        if col is not None and col not in asks_cols:
            return f"NULL::{typ}"
        return f"coalesce(a.{c}, {known(e)})" if c in own else known(e)
    truth = ", ".join(f"{expr(c, e)} AS {c}" for c, e in ASK_TRUTH.items())
    return (f"CREATE OR REPLACE VIEW {name} AS SELECT {star}, {truth} FROM {asks} a LEFT JOIN ({held}) h "
            "ON h.k = a.k AND h.src = a.src AND h.node = a.peer AND h.seq = a.seq "
            "AND h.incarnation = a.peer_incarnation "
            f"LEFT JOIN ({known_relation(arrivals, arrivals_cols)}) kn ON kn.k = a.k AND kn.src = a.src;")


def macros(have):
    """macros.sql's statements whose `-- needs:` tables the views have."""
    out, needs, cur = [], set(), []
    for line in MACROS.read_text().splitlines():
        if line.startswith("-- needs:"):
            needs = set(line.split(":", 1)[1].split())
        cur.append(line)
        if line.rstrip().endswith(";"):
            if needs <= have:
                out.append("\n".join(cur))
            cur, needs = [], set()
    return out


def knobs_text(table):
    """The settings that write `table` (TABLE_KNOBS: "STRIMS_SIM_SPEC=1"),
    alternatives joined by "or"; None for a table every run writes."""
    return " or ".join(f"STRIMS_SIM_{k}=1" for k in TABLE_KNOBS[table]) if table in TABLE_KNOBS else None


def scoring_macros(have, cols=None):
    """scoring.sql's SCORING_MACROS whose `-- needs:` the views have
    (simlab.catalog's scoring_statements): the tables `have`, their
    columns `cols(table)`."""
    from . import catalog

    return catalog.scoring_statements(SCORING_MACROS, have, cols)


def need(have, *tables):
    """Refused unless the views have every one of `tables` and the tables
    their truth comes from (store.TRUTH: asks', haves' and seed_sends'
    arrivals), saying
    of the missing ones the settings that write them (knobs_text) and, of a
    sample table (SAMPLE_TABLES), that S3 lacks it too: a query pulls
    those first."""
    def why(t):
        how = f"run with {knobs_text(t)}" if t in TABLE_KNOBS else None
        if t in SAMPLE_TABLES:
            return f"nor does S3{': ' + how if how else ''}"
        return how

    by = {}
    for t in store.with_truth(tables):
        if t not in have:
            by.setdefault(why(t), []).append(t)
    if by:
        raise Refused("the selection has no " + ", ".join(", ".join(ts) + (f" ({w})" if w else "")
                                                          for w, ts in by.items()))


# Columns a table's era may lack, NULL in the queries over it where it
# does: the forecast log's HAVE samples (`first_sight`, `lazy`) or its
# arrival models' predictions (`extrapolated`, and the 99th percentile's
# lag, `tail_ms`), the horizon and the channel's opening of older logs,
# and the speculative requests' predicted holds by the 90th and 99th
# percentiles.
OPTIONAL_COLS = {
    "forecast": {"first_sight": "BOOLEAN", "lazy": "BOOLEAN", "extrapolated": "BOOLEAN", "tail_ms": "BIGINT",
                 "horizon_ms": "BIGINT", "channel_open_ms": "BIGINT"},
    "spec_requests": {"predicted_p90_ms": "BIGINT", "predicted_p99_ms": "BIGINT"},
}


def columns_of(v, t):
    """View `t`'s columns."""
    return {r["column_name"] for r in v.records(f"DESCRIBE {t};")}


def filled(v, t):
    """SQL of view `t` with OPTIONAL_COLS' columns it lacks as NULLs, and
    for the forecast log each row's `kind`: 'prediction' where it has
    `extrapolated` (an arrival model's), else 'have' (a HAVE sample)."""
    got = columns_of(v, t)
    cols = "".join(f", NULL::{ty} AS {c}" for c, ty in OPTIONAL_COLS.get(t, {}).items() if c not in got)
    if t == "forecast":
        pred = "x.extrapolated IS NOT NULL" if "extrapolated" in got else "false"
        cols += f", CASE WHEN {pred} THEN 'prediction' ELSE 'have' END AS kind"
    return f"(SELECT x.*{cols} FROM {t} x)"


def with_samples(sel, v, tables, derived=True, say=None):
    """The views `v` of selection `sel` once the cache holds what S3 has of
    its jobs' sample `tables` (store.pull_samples, at most `sel.pull_mb`):
    new views when it pulled any."""
    if store.pull_samples(v.sql, tables, limit_mb=sel.pull_mb, say=say):
        v.close()
        return views(sel, derived, say=say)
    return v


def time_filter(sel, col="t_ms"):
    w = []
    if sel.since is not None:
        w.append(f"{col} >= {int(sel.since * 1000)}")
    if sel.until is not None:
        w.append(f"{col} < {int(sel.until * 1000)}")
    return w


# --- text ---------------------------------------------------------------------


def fmt(x, nd=0):
    if x is None:
        return "-"
    if isinstance(x, float):
        return f"{x:.{nd}f}"
    return str(x)


def short(arm):
    """An arm label for a table's header."""
    return arm if arm is None or len(arm) <= 24 else arm[:10] + "..." + arm[-11:]


# --- queries ------------------------------------------------------------------


def sql(sel, query, reads=False, text=False, say=None):
    """`query` (a script, its statements run in order) over selection
    `sel`'s views, with `reads` once the cache holds the selection's
    sample tables (with_samples): the Results of the statements the CLI
    prints, with `text` their values DuckDB's strings."""
    v = views(sel, say=say)
    if reads:
        v = with_samples(sel, v, SAMPLE_TABLES, say=say)
    with v:
        return v.results(query + ("" if query.rstrip().endswith(";") else ";"), text=text)


def sql_text(results):
    """`sql`'s text Results as the CLI's -table mode prints them."""
    return "".join(r.table() for r in results)


def pooled(sel, by="none", say=None):
    """Read lags pooled over the selection's runs, by cell and arm, and by
    `by` (none, phase: its viewer's, viewer_phases_of's, bin or viewer)."""
    v = with_samples(sel, views(sel, say=say), ("reads",), say=say)
    with v:
        need(v.have, "reads")
        if by == "phase":
            need(v.have, "viewer_phases", "verdict_seconds", "viewers")
        group = {"none": "NULL", "bin": f"(t_ms // {sel.bin}) * {sel.bin}", "viewer": "viewer",
                 "phase": "vp.phase"}[by]
        # A read's phase is its viewer's in the second it read in, none
        # where the viewer wasn't there.
        join = ("JOIN viewer_phases_of((SELECT list({'k': k, 'src': src}) FROM runs)) vp ON vp.k = x.k "
                "AND vp.src = x.src AND vp.viewer = x.viewer AND x.t_ms // 1000 >= vp.start "
                "AND x.t_ms // 1000 < vp.stop" if by == "phase" else "")
        where = time_filter(sel, "x.t_ms")
        # Every column is the group's: its runs are those with a read in it,
        # and each run's p99 is of its reads there.
        same = " AND ".join(f"pool.{c} IS NOT DISTINCT FROM runp.{c}" for c in ("cell", "arm", "g"))
        return v.run(f"""
WITH x AS (SELECT r.cell, r.arm, {group} AS g, x.* FROM reads x JOIN runs r USING (k, src) {join}
           {"WHERE " + " AND ".join(where) if where else ""}),
per AS (SELECT cell, arm, g, k, src, sketch_quantile(lag_ms, 99) AS p99 FROM x GROUP BY ALL),
runp AS (SELECT cell, arm, g, avg(p99) AS mean_run_p99, count(*) AS runs FROM per GROUP BY ALL),
pool AS (SELECT cell, arm, g, count(*) AS reads, sketch_quantiles(lag_ms, [50, 90, 99]) AS q, max(lag_ms) AS lag_max
         FROM x GROUP BY ALL)
SELECT pool.cell, pool.arm, pool.g, runs, reads, q[1] AS lag_p50, q[2] AS lag_p90, q[3] AS lag_p99, lag_max,
       mean_run_p99
FROM pool JOIN runp ON {same} ORDER BY pool.cell, pool.arm, pool.g;""")


def pooled_text(rows, by="none"):
    lines = [f"{'cell':22} {'arm':24} {by if by != 'none' else '':>10} {'runs':>5} {'reads':>9} "
             f"{'p50':>7} {'p90':>7} {'p99':>7} {'max':>7}  mean of runs' p99"]
    for r in rows:
        lines.append(f"{r['cell'] or '-':22} {short(r['arm']) or '-':24} {fmt(r['g']):>10} {r['runs']:5d} "
                     f"{r['reads']:9d} {fmt(r['lag_p50']):>7} {fmt(r['lag_p90']):>7} {fmt(r['lag_p99']):>7} "
                     f"{fmt(r['lag_max']):>7}  {fmt(r['mean_run_p99'])}")
    return "\n".join(lines)


READ_FIELDS = {"lag_p50": "sketch_quantile(lag_ms, 50)", "lag_p99": "sketch_quantile(lag_ms, 99)",
               "lag_max": "max(lag_ms)", "reads": "count(*)"}
VERDICT_FIELDS = {"healthy": "avg(healthy::INT)", "lag_q": "avg(lag_q)", "hit_share": "avg(hit_share)",
                  "delivery": "avg(delivery)"}
# viewer_seconds' fields over a bin: lag_ms the worst second's with a frame,
# frames (and any other) summed.
VIEWER_SECOND_FIELDS = {"lag_ms": "max(lag_ms) FILTER (WHERE lag_ms >= 0)::DOUBLE", "frames": "sum(frames)::DOUBLE"}
# The series' own columns, not fields.
ID_COLS = {"k", "src", "bin", "t_ms", "sec", "node", "viewer"}
# The forecast log's fields: (table, aggregate) over a bin's samples (a
# forecast's node is a viewer), as `forecast` judges them against the
# truth: each sample (a HAVE's first of its stream that didn't set the
# chunk's first sight, or a prediction) from an honest peer the sim saw
# hold the chunk as it arrived (`live`); the error is held - (seen + mean),
# the true hold less the estimate's median (a prediction's median hold).
FORECAST_LIVE = ("peer_honest AND live AND run = 0 AND coalesce(NOT first_sight, true) AND mean_ms >= 0 "
                 "AND held_ms >= 0")
# The decision logs' fields: (table, aggregate) over a bin's rows of
# honest nodes (`honest`), per run or per node (the requester's or the
# holder's). The early/late error counts where the sim knows the truth as
# it arrived (`live`, an honest holder).
SPEC_JUDGED = "peer_honest AND live"
LOG_FIELDS = {
    "forecast_n": ("forecast", f"count(*) FILTER (WHERE {FORECAST_LIVE})::DOUBLE"),
    "forecast_err_p50": ("forecast",
                         f"sketch_quantile(CASE WHEN {FORECAST_LIVE} THEN held_ms - (seen_ms + mean_ms) END, 50)"),
    "forecast_err_p90": ("forecast",
                         f"sketch_quantile(CASE WHEN {FORECAST_LIVE} THEN held_ms - (seen_ms + mean_ms) END, 90)"),
    "forecast_abs_err_p50": (
        "forecast", f"sketch_quantile(CASE WHEN {FORECAST_LIVE} THEN abs(held_ms - (seen_ms + mean_ms)) END, 50)"),
    "forecast_abs_err_p90": (
        "forecast", f"sketch_quantile(CASE WHEN {FORECAST_LIVE} THEN abs(held_ms - (seen_ms + mean_ms)) END, 90)"),
    "spec_n": ("spec_requests", "count(*) FILTER (WHERE honest)::DOUBLE"),
    **{f"spec_{o}": ("spec_requests", f"avg((outcome = '{o}')::INT) FILTER (WHERE honest)")
       for o in ("answered", "not_yet", "expired", "cancelled")},
    "spec_err_p50": ("spec_requests", f"sketch_quantile(CASE WHEN honest AND {SPEC_JUDGED} THEN err_ms END, 50)"),
    "spec_err_p90": ("spec_requests", f"sketch_quantile(CASE WHEN honest AND {SPEC_JUDGED} THEN err_ms END, 90)"),
    "spec_early": ("spec_requests", f"avg((err_ms > 0)::INT) FILTER (WHERE honest AND {SPEC_JUDGED})"),
    "spec_late": ("spec_requests", f"avg((err_ms <= 0)::INT) FILTER (WHERE honest AND {SPEC_JUDGED})"),
    "park_n": ("parks", "count(*) FILTER (WHERE honest)::DOUBLE"),
    "park_expired": ("parks", "avg((outcome = 'expired')::INT) FILTER (WHERE honest AND outcome <> 'refused')"),
}


def field_source(sel, v, field, per):
    """Where `field` comes from: (series, a table or a query; time column
    in ms; aggregate). Per node (`per` "node") each of the series' rows
    has its `node`: a viewer's reads and viewer_seconds by `viewers`."""
    f, per_node, have = field, per == "node", v.have

    def by_node(t):
        need(have, "viewers")
        return f"(SELECT x.*, w.node FROM {t} x JOIN viewers w USING (k, src, viewer))"

    if f in READ_FIELDS:
        need(have, "reads")
        return (by_node("reads") if per_node else "reads"), "t_ms", READ_FIELDS[f]
    if f in LOG_FIELDS:
        t, agg = LOG_FIELDS[f]
        need(have, t)
        return filled(v, t), "t_ms", agg

    def columns(t):
        return {r["column_name"] for r in v.records(f"DESCRIBE {t};")} - ID_COLS if t in have else set()

    def check_bin(t):
        unit = 1000 if t in ("seconds", "viewer_seconds") else (
            v.records("SELECT max(bin_ms) AS b FROM runs;")[0]["b"] or 1)
        if sel.bin % unit:
            raise Refused(f"{f} comes in {unit} ms bins: --bin must be a multiple of {unit} "
                          "(or rerun with a smaller SIM_BIN_MS / STRIMS_SIM_BIN_MS)")

    nodes = [t for t in ("node_bins", "viewer_seconds") if f in columns(t)]
    if per_node:
        if nodes:
            t = nodes[0]
            check_bin(t)
            if t == "node_bins":
                return "node_bins", "t_ms", f"sum({ident(f)})::DOUBLE"
            return by_node("viewer_seconds"), "sec * 1000", VIEWER_SECOND_FIELDS.get(f, f"sum({ident(f)})::DOUBLE")
        wide = "a verdict" if f in VERDICT_FIELDS else next(
            (f"a {t}" for t in ("bins", "seconds") if f in columns(t)), None)
        if wide:
            raise Refused(f"{f} is run-wide ({wide} column): --per node aligns a node's own fields, its reads' "
                          f"({', '.join(READ_FIELDS)}), viewer_seconds' ({', '.join(VIEWER_SECOND_FIELDS)}) and "
                          "node_bins' columns"
                          + ("" if "node_bins" in have else
                             f" (the selection has no node_bins: {knobs_text('node_bins')} write them)"))
    else:
        if f in VERDICT_FIELDS:
            if sel.bin % 1000:
                raise Refused(f"{f} is per second: --bin must be a multiple of 1000")
            return "verdict_seconds", "sec * 1000", VERDICT_FIELDS[f]
        for t, tcol in (("bins", "t_ms"), ("seconds", "sec * 1000")):
            if f in columns(t):
                check_bin(t)
                return t, tcol, f"sum({ident(f)})::DOUBLE"
        if nodes:
            raise Refused(f"{f} is a node's (a {nodes[0]} column): align it --per node")
    raise Refused(f"no field {f!r}: a read lag ({', '.join(READ_FIELDS)}), "
                  + ("a viewer_seconds column or a node_bins one" if per_node else
                     f"a verdict column ({', '.join(VERDICT_FIELDS)}), or a seconds or bins column"))


def aligned(sel, event, field="lag_p99", per="run", node=None, peer=None, detail=None, pool=False, before=10,
            after=60, nth=1, say=None):
    """Bands across the selection's runs (`per` "run") or their nodes
    (`per` "node") around their `nth` `event` (0: every one, a window
    each) of `node` and about `peer` where given (a sim's events'): per
    bin of `sel.bin` ms from `before` to `after` seconds, the median and
    p10/p90 of `field` over the windows, or with `pool` the field over
    every window's rows of a cell and arm (its value thrice)."""
    say = say or stderr
    v = views(sel, say=say)
    if field in READ_FIELDS:
        v = with_samples(sel, v, ("reads",), say=say)
    elif field in LOG_FIELDS:
        v = with_samples(sel, v, (LOG_FIELDS[field][0],), say=say)
    with v:
        have = v.have
        need(have, "derived_events")
        per_node = per == "node"
        if per_node:
            need(have, "events")
        series, tcol, agg = field_source(sel, v, field, per)
        lo, hi = int(-before * 1000), int(after * 1000)
        on = "" if node is None else f" AND node = {int(node)}"
        on += "" if peer is None else f" AND peer = {int(peer)}"
        keys = "k, src, node" if per_node else "k, src"
        kind = f"kind = {q(event)}"
        sims = (f"(SELECT count(*) FROM events WHERE {kind}{on}) AS sims, "
                f"(SELECT count(*) FROM events WHERE {kind}{on} AND node >= 0) AS nodes"
                if "events" in have else "0 AS sims, 0 AS nodes")
        # A derived event has no node.
        derived = (f"(SELECT count(*) FROM derived_events WHERE {kind}"
                   f"{'' if node is None and peer is None else ' AND false'})")
        got = v.records(f"SELECT {derived} AS derived, {sims}, "
                        "(SELECT list(DISTINCT kind ORDER BY kind) FROM ev) AS kinds;")[0]
        if got["derived"] and got["sims"]:
            raise Refused(f"{event} is both a derived event and a sim's: verdict.events must name its own apart "
                          "(DERIVED_KINDS)")
        if not got["derived"] and not got["sims"]:
            raise Refused(f"the selection has no {event} event" + (f" of node {node}" if node is not None else "")
                          + (f" about node {peer}" if peer is not None else "")
                          + f"; its kinds: {', '.join(got['kinds'] or [])}")
        if per_node:
            if not got["nodes"]:
                raise Refused(f"{event} is run-wide (a derived event, or a sim's with no node): align it --per run")
            on += " AND node >= 0"
        if detail is not None:
            on += f" AND detail GLOB {q(detail)}"
        on += "".join(f" AND {w}" for w in time_filter(sel))
        # The nth occurrence, or every one (`nth` 0), each its own window.
        pick = "" if int(nth) == 0 else f" WHERE nth = {int(nth)}"
        query = f"""
WITH e AS (SELECT {keys}, t_ms AS e_ms, nth AS eid FROM
              (SELECT *, row_number() OVER (PARTITION BY {keys} ORDER BY t_ms) AS nth
               FROM ev WHERE kind = {q(event)}{on}){pick}),
x AS (SELECT x.*, e.eid, floor(({tcol} - e.e_ms) / {sel.bin}) * {sel.bin} AS rel
      FROM {series} x JOIN e USING ({keys})
      WHERE {tcol} - e.e_ms >= {lo} AND {tcol} - e.e_ms < {hi}),"""
        if pool:
            # Every window's rows of a cell and arm in one pool a bin.
            query += f"""
pool AS (SELECT r.cell, r.arm, x.rel, count(*) AS n, {agg} AS v FROM x JOIN runs r USING (k, src) GROUP BY ALL)
SELECT cell, arm, rel::BIGINT AS rel_ms, n, v AS p10, v AS p50, v AS p90 FROM pool WHERE v IS NOT NULL
ORDER BY cell, rel_ms, arm;"""
        else:
            query += f"""
per AS (SELECT * FROM (SELECT {keys}, eid, rel, {agg} AS v FROM x GROUP BY ALL) WHERE v IS NOT NULL),
band AS (SELECT r.cell, r.arm, rel::BIGINT AS rel_ms, count(*) AS n, sketch_quantiles(v, [10, 50, 90]) AS q
         FROM per JOIN runs r USING (k, src) GROUP BY ALL)
SELECT cell, arm, rel_ms, n, q[1] AS p10, q[2] AS p50, q[3] AS p90 FROM band ORDER BY cell, rel_ms, arm;"""
        out = v.run(query)
    if per_node and not out.rows:
        say(f"no node with a {event} event has a {field} series around it")
    return out


def aligned_text(rows, event, field="lag_p99", per="run", nth=1, pool=False):
    arms = sorted({r["arm"] for r in rows})
    lines = []
    per_node = per == "node"
    which = "every one" if int(nth) == 0 else f"#{nth}"
    around = f"each node's own {event} ({which})" if per_node else f"{event} ({which})"
    over = "nodes of runs" if per_node else "runs"
    if int(nth) == 0:
        over = f"windows ({over}' every event)"
    if pool:
        over = "the windows' pooled rows (the pool's value thrice)"
    for cell in sorted({r["cell"] for r in rows}):
        lines.append(f"\n{cell}: {field} around {around}, median [p10, p90] over {over} (n)")
        lines.append(f"{'rel_s':>8} " + " ".join(f"{short(x) or '-':>34}" for x in arms))
        by = {(r["rel_ms"], r["arm"]): r for r in rows if r["cell"] == cell}
        for rel in sorted({k for k, _ in by}):
            cells = []
            for x in arms:
                r = by.get((rel, x))
                cells.append(f"{'-':>34}" if r is None else
                             f"{fmt(r['p50'], 2):>10} [{fmt(r['p10'], 2)}, {fmt(r['p90'], 2)}] ({r['n']})".rjust(34))
            lines.append(f"{rel / 1000:8.2f} " + " ".join(cells))
    return "\n".join(lines)


def events(sel, say=None):
    """The run metrics pooled by cell and arm: collapses, onset after a
    step down and recovery after a step up (with the runs they censored),
    excess lag, flaps."""
    with views(sel, say=say) as v:
        need(v.have, "verdicts")
        return v.run("""
SELECT r.cell, r.arm, count(*) AS runs, sum(collapsed::INT)::BIGINT AS collapsed, sum(collapses)::BIGINT AS collapses,
       sketch_quantile(onset_after_drop_s, 50) AS onset_after_drop_s,
       sum(onset_after_drop_censored::INT)::BIGINT AS onset_censored,
       count(onset_after_drop_s) AS drops,
       sketch_quantile(recover_after_rise_s, 50) AS recover_after_rise_s,
       sum(recover_after_rise_censored::INT)::BIGINT AS recover_censored,
       count(recover_after_rise_s) AS rises,
       sketch_quantile(excess_lag_area_ms_s, 50) AS excess_area_p50,
       sketch_quantile(excess_lag_area_ms_s, 90) AS excess_area_p90,
       sketch_quantile(excess_lag_peak_ms, 50) AS excess_peak_p50, sketch_quantile(flaps_per_min, 50) AS flaps_per_min
FROM verdicts JOIN runs r USING (k, src) GROUP BY ALL ORDER BY ALL;""")


def events_text(rows):
    lines = [f"{'cell':22} {'arm':24} {'runs':>4} {'coll':>4} {'onset_s (cens/n)':>17} {'recover_s (cens/n)':>19} "
             f"{'excess p50 p90':>15} {'peak':>6} {'flaps':>6}"]
    for r in rows:
        lines.append(
            f"{r['cell'] or '-':22} {short(r['arm']) or '-':24} {r['runs']:4d} {r['collapsed'] or 0:4d} "
            f"{fmt(r['onset_after_drop_s'], 1):>7} ({r['onset_censored'] or 0}/{r['drops']})".ljust(73)
            + f" {fmt(r['recover_after_rise_s'], 1):>7} ({r['recover_censored'] or 0}/{r['rises']})".ljust(20)
            + f" {fmt(r['excess_area_p50']):>7} {fmt(r['excess_area_p90']):>7} {fmt(r['excess_peak_p50']):>6}"
            f" {fmt(r['flaps_per_min'], 2):>6}")
    return "\n".join(lines)


def osc(sel, say=None):
    """Oscillation by cell and arm: spells and their dwell times, flaps,
    the lag's autocorrelation period and amplitude."""
    with views(sel, say=say) as v:
        need(v.have, "verdicts", "episodes")
        return v.run("""
WITH sp AS (SELECT r.cell, r.arm, e.kind, e.len FROM episodes e JOIN runs r USING (k, src)),
d AS (SELECT cell, arm,
             sketch_quantile(CASE WHEN kind = 'healthy' THEN len END, 50) AS healthy_p50,
             sketch_quantile(CASE WHEN kind = 'healthy' THEN len END, 90) AS healthy_p90,
             sketch_quantile(CASE WHEN kind = 'unhealthy' THEN len END, 50) AS unhealthy_p50,
             sketch_quantile(CASE WHEN kind = 'unhealthy' THEN len END, 90) AS unhealthy_p90,
             count(*) FILTER (WHERE kind = 'unhealthy') AS unhealthy_spells
      FROM sp GROUP BY ALL),
m AS (SELECT r.cell, r.arm, count(*) AS runs, sketch_quantile(flaps_per_min, 50) AS flaps_per_min,
             max(collapses)::BIGINT AS max_collapses, count(osc_period_s) AS periodic,
             sketch_quantile(osc_period_s, 50) AS period_s, sketch_quantile(osc_acf, 50) AS acf,
             sketch_quantile(osc_amp_ms, 50) AS amp_ms,
             sketch_quantile(osc_amp_ms, 90) AS amp_p90_ms
      FROM verdicts JOIN runs r USING (k, src) GROUP BY ALL)
SELECT * FROM m JOIN d USING (cell, arm) ORDER BY ALL;""")


def osc_text(rows):
    lines = [f"{'cell':22} {'arm':24} {'runs':>4} {'flaps/min':>9} {'unhealthy spells':>16} "
             f"{'dwell s: healthy p50 p90':>24} {'unhealthy p50 p90':>18} {'periodic':>8} {'period_s':>8} "
             f"{'acf':>5} {'amp_ms p50 p90':>15}"]
    for r in rows:
        lines.append(
            f"{r['cell'] or '-':22} {short(r['arm']) or '-':24} {r['runs']:4d} {fmt(r['flaps_per_min'], 2):>9} "
            f"{r['unhealthy_spells']:>16} {fmt(r['healthy_p50']):>15} {fmt(r['healthy_p90']):>8} "
            f"{fmt(r['unhealthy_p50']):>9} {fmt(r['unhealthy_p90']):>8} {r['periodic']:>8} "
            f"{fmt(r['period_s'], 1):>8} {fmt(r['acf'], 2):>5} {fmt(r['amp_ms']):>7} {fmt(r['amp_p90_ms']):>7}")
    return "\n".join(lines)


@dataclasses.dataclass
class Forecast:
    """`forecast`'s Results: the HAVE samples' and the predictions', None
    for a kind the selection lacks."""
    have: object = None
    prediction: object = None

    def records(self):
        """The HAVE samples' rows, then the predictions'."""
        return [*(self.have.records() if self.have else []), *(self.prediction.records() if self.prediction else [])]


def forecast(sel, say=None):
    """The forecast logs pooled by sim, cell and arm: the HAVE samples by
    the pace asked of the HAVEs, the predictions apart (simdb.py's docs)."""
    v = with_samples(sel, views(sel, derived=False, say=say), ("forecast",), derived=False, say=say)
    with v:
        need(v.have, "forecast")
        f = filled(v, "forecast")
        kinds = {r["kind"] for r in v.records(f"SELECT DISTINCT kind FROM {f} x;")}
        out = Forecast()
        if "have" in kinds:
            w = " AND ".join(["kind = 'have'", "run = 0", "NOT first_sight", "mean_ms >= 0", *time_filter(sel)])
            out.have = v.run(f"""
WITH f AS (SELECT r.sim, r.cell, r.arm, CASE WHEN lazy THEN 'lazy' ELSE 'prompt' END AS pace,
                  sample_ms - mean_ms AS err, sample_ms <= horizon_ms AS covered, held_ms,
                  peer_honest,
                  peer_honest AND held_ms >= 0 AND held_ms < channel_open_ms AS backlog,
                  CASE WHEN peer_honest AND live THEN held_ms - (seen_ms + mean_ms) END AS truth_err,
                  CASE WHEN peer_honest AND live THEN seen_ms + sample_ms - held_ms END AS late
           FROM {f} x JOIN runs r USING (k, src) WHERE {w})
SELECT sim, cell, arm, pace, count(*) AS n,
       sketch_quantiles(err, [10, 50, 90, 99]) AS err_q, avg(covered::INT) AS coverage,
       count(truth_err) AS held, sketch_quantiles(truth_err, [10, 50, 90, 99]) AS truth_q,
       sketch_quantiles(late, [10, 50, 90, 99]) AS late_q,
       avg((held_ms IS NULL OR held_ms < 0)::INT) FILTER (WHERE peer_honest) AS censored,
       avg(backlog::INT) FILTER (WHERE peer_honest) AS backlog
FROM f GROUP BY ALL ORDER BY ALL;""")
        if "prediction" in kinds:
            w = " AND ".join(["kind = 'prediction'", "run = 0", *time_filter(sel)])
            q4s = "[10, 50, 90, 99]"
            out.prediction = v.run(f"""
WITH f AS (SELECT r.sim, r.cell, r.arm, held_ms, peer_honest,
                  peer_honest AND held_ms >= 0 AND held_ms < channel_open_ms AS backlog,
                  peer_honest AND live AND mean_ms >= 0 AND held_ms >= 0 AS predicted,
                  held_ms - (seen_ms + mean_ms) AS err50, held_ms - (seen_ms + horizon_ms) AS err90,
                  held_ms <= seen_ms + mean_ms AS in50, held_ms <= seen_ms + horizon_ms AS in90,
                  held_ms <= seen_ms + tail_ms AS in99
           FROM {f} x JOIN runs r USING (k, src) WHERE {w})
SELECT sim, cell, arm, 'prediction' AS kind, count(*) AS n, count(*) FILTER (WHERE predicted) AS held,
       sketch_quantiles(CASE WHEN predicted THEN err50 END, {q4s}) AS truth_q,
       sketch_quantiles(CASE WHEN predicted THEN err90 END, {q4s}) AS truth90_q,
       avg(in50::INT) FILTER (WHERE predicted) AS under_p50,
       avg(in90::INT) FILTER (WHERE predicted) AS under_p90,
       avg(in99::INT) FILTER (WHERE predicted) AS under_p99,
       avg((held_ms IS NULL OR held_ms < 0)::INT) FILTER (WHERE peer_honest) AS censored,
       avg(backlog::INT) FILTER (WHERE peer_honest) AS backlog
FROM f GROUP BY ALL ORDER BY ALL;""")
        return out


def q4(x):
    return "-" if not x else " ".join(fmt(y) for y in x)


def forecast_text(rows):
    """Forecast.records()' text: the predictions' table, then the HAVE
    samples', each titled when the selection has both."""
    preds = [r for r in rows if r.get("kind") == "prediction"]
    haves = [r for r in rows if r.get("kind") != "prediction"]
    lines = []
    if preds:
        lines.append("predictions (arrival models): the true hold less the predicted one, by the median and the "
                     "90th percentile; and the share of true holds by the predicted p50, p90 and p99 holds")
        lines.append(f"{'sim':10} {'cell':20} {'arm':24} {'n':>8} {'held':>7} {'err@p50 p10 p50 p90 p99':>26} "
                     f"{'err@p90 p10 p50 p90 p99':>26} {'<=p50':>5} {'<=p90':>5} {'<=p99':>5} {'cens':>5} "
                     f"{'backlog':>7}")
        for r in preds:
            lines.append(
                f"{r['sim'] or '-':10} {r['cell'] or '-':20} {short(r['arm']) or '-':24} {r['n']:8d} "
                f"{r['held']:7d} {q4(r['truth_q']):>26} {q4(r['truth90_q']):>26} {fmt(r['under_p50'], 2):>5} "
                f"{fmt(r['under_p90'], 2):>5} {fmt(r['under_p99'], 2):>5} {fmt(r['censored'], 3):>5} "
                f"{fmt(r['backlog'], 3):>7}")
    if haves or not preds:
        if preds:
            lines += ["", "HAVE samples (announcement-lag estimates)"]
        lines.append(f"{'sim':10} {'cell':20} {'arm':24} {'pace':6} {'n':>8} {'err ms p10 p50 p90 p99':>23} "
                     f"{'cover':>5} {'held':>7} {'truth err p10 p50 p90 p99':>26} {'HAVE late p10 p50 p90 p99':>26} "
                     f"{'cens':>5} {'backlog':>7}")
    for r in haves:
        lines.append(
            f"{r['sim'] or '-':10} {r['cell'] or '-':20} {short(r['arm']) or '-':24} {r['pace']:6} {r['n']:8d} "
            f"{q4(r['err_q']):>23} {fmt(r['coverage'], 2):>5} {r['held']:7d} {q4(r['truth_q']):>26} "
            f"{q4(r['late_q']):>26} {fmt(r['censored'], 3):>5} {fmt(r['backlog'], 3):>7}")
    return "\n".join(lines)


SPEC_OUTCOMES = ("answered", "not_yet", "expired", "cancelled", "closed")
PARK_OUTCOMES = ("released", "expired", "cancelled", "closed", "refused")
REFUSALS = ("full", "behind_window", "ahead", "no_grace", "range", "dropped", "outside")


@dataclasses.dataclass
class Spec:
    """`spec`'s Results: the speculative requests' and the parks', None for
    a log the selection lacks."""
    requests: object = None
    parks: object = None

    def records(self):
        """{"spec": the requests' rows, "parks": the parks'}."""
        return {"spec": self.requests.records() if self.requests else [],
                "parks": self.parks.records() if self.parks else []}


def spec(sel, by="phase", say=None):
    """The decision logs pooled over honest nodes' rows, by sim, cell, arm
    and `by` the verdict's phase (or none): the speculative requests by
    predictor, the parked and refused requests (simdb.py's docs)."""
    with views(sel, derived=by == "phase", say=say) as v:
        if "spec_requests" not in v.have and "parks" not in v.have:
            need(v.have, "spec_requests", "parks")
        phase = f"coalesce(vs.phase, {q(TAIL)})" if by == "phase" else "'all'"
        join = ("LEFT JOIN verdict_seconds vs ON vs.k = x.k AND vs.src = x.src AND vs.sec = x.t_ms // 1000"
                if by == "phase" else "")
        w = " AND ".join(["x.honest", *time_filter(sel, "x.t_ms")])
        shares = lambda vals: ", ".join(f"avg((outcome = {q(o)})::INT) AS {o}" for o in vals)  # noqa: E731
        out = Spec()
        if "spec_requests" in v.have:
            out.requests = v.run(f"""
WITH x AS (SELECT r.sim, r.cell, r.arm, {phase} AS phase, x.*, x.t_outcome_ms - x.t_ms AS after_ms,
                  x.peer_honest AND x.live AS judged
           FROM {filled(v, "spec_requests")} x JOIN runs r USING (k, src) {join} WHERE {w})
SELECT sim, cell, arm, predictor, phase, count(*) AS n, count(DISTINCT k) AS runs, {shares(SPEC_OUTCOMES)},
       sketch_quantiles(CASE WHEN outcome = 'answered' THEN after_ms END, [50, 90, 99]) AS answer_q,
       sketch_quantiles(grace_ms, [10, 50, 90]) AS grace_q,
       count(err_ms) FILTER (WHERE judged) AS held,
       sketch_quantiles(CASE WHEN judged THEN err_ms END, [10, 50, 90, 99]) AS err_q,
       avg((err_ms > 0)::INT) FILTER (WHERE judged) AS early,
       sketch_quantiles(CASE WHEN judged AND predicted_ms IS NOT NULL THEN held_ms - predicted_ms END,
                        [10, 50, 90, 99]) AS pred_err_q,
       avg((held_ms <= predicted_ms)::INT) FILTER (WHERE judged AND predicted_ms IS NOT NULL) AS under_p50,
       avg((held_ms <= predicted_p90_ms)::INT) FILTER (WHERE judged AND predicted_p90_ms IS NOT NULL) AS under_p90,
       avg((held_ms <= predicted_p99_ms)::INT) FILTER (WHERE judged AND predicted_p99_ms IS NOT NULL) AS under_p99,
       avg((held_ms IS NULL)::INT) FILTER (WHERE peer_honest) AS never_held
FROM x GROUP BY sim, cell, arm, predictor, phase ORDER BY ALL;""")
        if "parks" in v.have:
            refused = ", ".join(f"avg((outcome = 'refused' AND reason = {q(r)})::INT) AS refused_{r}"
                                for r in REFUSALS)
            out.parks = v.run(f"""
WITH x AS (SELECT r.sim, r.cell, r.arm, {phase} AS phase, x.*, x.t_outcome_ms - x.t_ms AS wait_ms
           FROM parks x JOIN runs r USING (k, src) {join} WHERE {w})
SELECT sim, cell, arm, phase, count(*) AS n, count(DISTINCT k) AS runs, {shares(PARK_OUTCOMES)}, {refused},
       avg((outcome = 'refused' AND had)::INT) AS refused_had,
       avg((outcome = 'released' AND reason = 'queue_full')::INT) AS queue_full,
       count(*) FILTER (WHERE outcome IN ('released', 'expired', 'cancelled', 'closed')) AS parked,
       avg((outcome = 'released')::INT) FILTER (WHERE outcome <> 'refused') AS parked_released,
       avg((outcome = 'expired')::INT) FILTER (WHERE outcome <> 'refused') AS parked_expired,
       sketch_quantiles(CASE WHEN outcome <> 'refused' THEN grace_ms END, [10, 50, 90]) AS grace_q,
       sketch_quantiles(CASE WHEN outcome = 'released' AND grace_ms > 0 THEN wait_ms::DOUBLE / grace_ms END,
                        [10, 50, 90]) AS released_frac_q,
       sketch_quantiles(CASE WHEN outcome = 'released' THEN wait_ms END, [50, 90, 99]) AS released_wait_q
FROM x GROUP BY sim, cell, arm, phase ORDER BY ALL;""")
        return out


def spec_text(requests, parks):
    """Spec.records()' text: its "spec" rows, then its "parks"."""
    def q3(x, nd=0):
        return "-" if not x else " ".join(fmt(y, nd) for y in x)

    def pct(x):
        return "-" if x is None else f"{100 * x:.1f}"

    lines = ["speculative requests (honest requesters), outcome shares %"]
    lines.append(f"{'sim':10} {'cell':22} {'arm':24} {'pred':8} {'phase':8} {'n':>7} "
                 + " ".join(f"{o[:6]:>6}" for o in SPEC_OUTCOMES)
                 + f" {'answer ms p50 p90 p99':>21} {'grace p10 p50 p90':>17} {'held':>6} "
                 f"{'err ms p10 p50 p90 p99':>22} {'early':>5} {'pred err p10 p50 p90 p99':>24} "
                 f"{'<=p50':>5} {'<=p90':>5} {'<=p99':>5} {'never':>5}")
    for r in requests:
        lines.append(f"{r['sim'] or '-':10} {r['cell'] or '-':22} {short(r['arm']) or '-':24} {r['predictor']:8} "
                     f"{r['phase']:8} {r['n']:7d} "
                     + " ".join(f"{pct(r[o]):>6}" for o in SPEC_OUTCOMES)
                     + f" {q3(r['answer_q']):>21} {q3(r['grace_q']):>17} {r['held']:6d} {q3(r['err_q']):>22} "
                     f"{pct(r['early']):>5} {q3(r['pred_err_q']):>24} {pct(r['under_p50']):>5} "
                     f"{pct(r['under_p90']):>5} {pct(r['under_p99']):>5} {pct(r['never_held']):>5}")
    lines.append("\nparked and refused requests (honest holders), shares %")
    lines.append(f"{'sim':10} {'cell':22} {'arm':24} {'phase':8} {'n':>7} "
                 + " ".join(f"{o[:6]:>6}" for o in PARK_OUTCOMES)
                 + " " + " ".join(f"{r[:6]:>6}" for r in REFUSALS)
                 + f" {'had':>5} {'qfull':>5} {'parked':>6} {'rel/p':>5} {'exp/p':>5} {'grace p10 p50 p90':>17} "
                 f"{'wait/grace p10 p50 p90':>22} {'wait ms p50 p90 p99':>19}")
    for r in parks:
        lines.append(f"{r['sim'] or '-':10} {r['cell'] or '-':22} {short(r['arm']) or '-':24} {r['phase']:8} "
                     f"{r['n']:7d} "
                     + " ".join(f"{pct(r[o]):>6}" for o in PARK_OUTCOMES)
                     + " " + " ".join(f"{pct(r['refused_' + x]):>6}" for x in REFUSALS)
                     + f" {pct(r['refused_had']):>5} {pct(r['queue_full']):>5} {r['parked']:6d} "
                     f"{pct(r['parked_released']):>5} {pct(r['parked_expired']):>5} "
                     f"{q3(r['grace_q']):>17} {q3(r['released_frac_q'], 2):>22} {q3(r['released_wait_q']):>19}")
    return "\n".join(lines)


def selected_rows(sel, fields=None, say=None):
    """The selection's runs' rows, each a dict of its cell, arm, seed, key
    and source, then the row's `fields` (all by default), its `_verdict`'s
    onset, recovered, absorbing, unhealthy and lag_p50, and `_collapsed`;
    ordered by cell, arm and seed, a key in each of its cells from its own
    copy."""
    with views(sel, derived=False, say=say) as v:
        keys = v.records("SELECT src, k, cell, arm, seed FROM runs ORDER BY cell, arm, seed;")
    got = rows([(r["src"], r["k"]) for r in keys])
    out = []
    for r in keys:
        row = got.get((r["src"], r["k"]))
        if row is None:
            continue
        # A key counts in each of its cells: each prints its own copy.
        row = dict(row)
        v_ = row.pop("_verdict") or {}
        line = {"cell": r["cell"], "arm": r["arm"], "seed": r["seed"], "k": r["k"], "src": r["src"]}
        line.update({f: row.get(f) for f in fields} if fields else row)
        line["_verdict"] = {x: v_.get(x) for x in ("onset", "recovered", "absorbing", "unhealthy", "lag_p50")}
        line["_collapsed"] = verdict.collapsed(v_) if v_ else None
        out.append(line)
    return out


# --- pulls --------------------------------------------------------------------


@dataclasses.dataclass
class Pulled:
    """What pull_run did, or with `dry_run` would do: a whole run's pull
    (its directory `dest` in the cache and its `sources` there; with
    `reads` their samples, the `files` it fetched), the selection's
    samples pulled (`fetched`), or the samples' `files` a pull would GET
    ((url, bytes, jobs)) for `jobs` jobs; `lost` jobs S3 holds none for;
    `tables` the sample tables the run's flushes hold, which its lines
    name (store.listed_samples); `named` the run the name given names
    (store.farm_run), whose line says so where it named matrices; `only`
    the run's flushes the pull took, where it took some
    (store.run_flushes), `missing` how many of those the cache lacks
    after it (S3 held none of them; for a dry run, those it hasn't
    pulled), and `others` how many other flushes of the run the cache
    holds. A dry run without `reads` previews the tables' pull: `preview`
    the picked flushes, each (src, whether the cache holds it), or for
    every flush the run's `lines` (store.run_lines), `cached` the run's
    flushes the cache holds. An unfiltered reads pull's `lacks` are the
    flushes the run's lines name that the cache doesn't, of no run earlier
    than its (store.lacking);
    `bare` how many of its flushes lack a manifest (store.unmanifested)."""
    run: str
    dry_run: bool = False
    reads: bool = False
    named: store.Named = None
    dest: Path = None
    sources: int = 0
    fetched: bool = False
    files: list = dataclasses.field(default_factory=list)
    jobs: int = 0
    lost: int = 0
    tables: tuple = SAMPLE_TABLES
    only: store.Flushes = None
    missing: int = 0
    others: int = 0
    preview: list = None
    lines: list = None
    cached: set = dataclasses.field(default_factory=set)
    lacks: dict = dataclasses.field(default_factory=dict)
    bare: int = 0


def picked_flushes(named, commits=(), since=None):
    """The flushes of `named`'s run (store.farm_run's) that its matrices'
    lines name of jobs of any of `commits` (prefixes of shas) that ran at
    or after `since` (an ISO 8601 time, store.instant's), a store.Flushes
    (store.run_flushes); None for neither (every flush the run's name
    holds)."""
    if not commits and since is None:
        return None
    if not named.known:
        raise Refused(store.unknown(named.asked))
    return store.run_flushes(named.run, commits, None if since is None else store.instant(since))


def pull_run(run, reads=False, cell=None, arm=None, seed=None, dry_run=False, say=None, commits=(), since=None):
    """simdb.py pull: the flushes of the farm run that `run` names
    (store.farm_run: the run, or a matrix or a suite farm run's id that one
    run includes) copied into the cache (a sync of the run's sim-data),
    or with `dry_run` that pull previewed, asking S3 nothing (the flushes
    the run's lines name, those the cache holds); with `reads` their
    samples instead, a GET a file: those of the run's flushes the cache
    holds (store.flushes_plan; their tables pulled first where it holds
    none, and again for a flush lacking its manifest), or of the jobs
    `cell`, `arm` and `seed` select there (store.sample_plan), which
    `dry_run` lists, asking S3 nothing: what the pull fetches of the
    flushes the cache holds. An unfiltered reads pull names the flushes
    the run's lines name that the cache lacks of commits whose jobs ran as
    late as its earliest (store.lacking: a rerun's, an A/B's other arm's,
    never an earlier run's), with the pull that takes them. With
    `commits` or `since`, the flushes the run's matrices' lines name of
    jobs of those commits that ran since then (picked_flushes) alone, as
    the run's: the pull, the selection and the dry run take those, so one
    run of a name comes in where S3 holds several. Refused where the pull
    finds none of its flushes, saying where it looked (store.unpulled)."""
    picked = cell or arm or seed
    if picked and not reads:
        raise Refused("--cell, --arm and --seed are of a pull's reads: give --reads")
    named = store.farm_run(run)
    run = named.run
    out = Pulled(run, dry_run, reads, named=named, only=picked_flushes(named, commits, since))
    only = None if out.only is None else set(out.only.srcs)

    def held():
        """The run's flushes in the cache that the pull takes."""
        return [s for s in sources([f"farm/{run}"]) if only is None or s in only]

    def counted(srcs):
        if only is not None:
            out.missing, out.others = len(only) - len(srcs), len(sources([f"farm/{run}"])) - len(srcs)
        return srcs

    def lines():
        """The run's lines, or None where they can't all be read."""
        try:
            return store.run_lines(run)
        except Refused:
            return None

    if not reads and dry_run:
        # The tables' pull previewed: what the lines name, which the cache
        # holds.
        if not named.known:
            raise Refused(store.unknown(run))
        out.cached = set(sources([f"farm/{run}"]))
        if only is not None:
            out.preview = [(s, s in out.cached) for s in out.only.srcs]
            counted([s for s in out.only.srcs if s in out.cached])
        else:
            out.lines = lines()
        return out
    if not reads:
        out.dest = store.pull(run, out.only and out.only.srcs).dest
        out.sources = len(counted(held()))
        if not out.sources:
            raise Refused(store.unpulled(named, out.only))
        return out
    # The reads: the samples of the flushes the cache holds (the pull's), the
    # tables naming their jobs pulled first where it lacks them.
    srcs = held()
    if not srcs and dry_run:
        if not named.known:
            raise Refused(store.unknown(run))
        if only is not None:
            lacks = (f"the cache holds none of the {len(only)} flushes those lines name: simdb.py pull --run {run} "
                     f"{out.only.args()} copies their tables")
        else:
            named_n = len({r["src"] for r in lines() or ()})
            lacks = (f"the cache holds none of its flushes"
                     + (f" (its matrices' lines name {named_n})" if named_n else "")
                     + f": simdb.py pull --run {run} copies their tables, every flush under its name (--commit takes "
                     "one run's)")
        raise Refused((f"{named.text()}; " if named.text() else f"{run}: ") + lacks
                      + ", whose samples a dry run then lists")
    if not dry_run and (not srcs or only is not None and len(srcs) < len(only)):
        store.pull(run, flushes=None if only is None else sorted(only - set(srcs)))
        srcs = held()
        if not srcs:
            raise Refused(store.unpulled(named, out.only))
    # A flush whose sync stopped before its manifest came: its tables
    # again, else its samples can't be listed.
    if (bare := store.unmanifested(srcs)) and not dry_run:
        store.pull(run, flushes=bare)
        bare = store.unmanifested(srcs)
    out.bare = len(bare)
    counted(srcs)
    if only is None:
        out.lacks = store.lacking(run, set(sources([f"farm/{run}"])))
    if picked:
        sel = Selection(src=[f"farm/{run}"] if only is None else srcs, cell=cell, arm=arm, seed=seed)
        v = views(sel, derived=False, fetch=not dry_run, say=say)
        if not dry_run:
            out.fetched = store.pull_samples(v.sql, SAMPLE_TABLES, say=say)
            out.tables = tuple(store.listed_samples(held()))
            return out
        plan, out.lost = store.sample_plan(v.sql, SAMPLE_TABLES)
    else:
        # The whole run's: each flush's in the cache.
        plan, out.lost = store.flushes_plan(srcs)
    out.tables = tuple(store.listed_samples(srcs))
    if not dry_run:
        gone = store.fetch_plan(plan)
        out.lost += sum(plan[s][2] for s in gone)
        plan = {s: x for s, x in plan.items() if s not in gone}
        out.fetched, out.dest, out.sources = bool(plan), store_host.cache_root() / "cache" / "farm" / run, len(srcs)
    bucket, _, _ = store.farm_bucket()
    out.files = [(f"s3://{bucket}/sim-samples/{s.split('/', 1)[1]}/{t}.parquet", manifest_of(s)["tables"][t]["bytes"],
                  n) for s, (tables, _, n) in plan.items() for t in tables]
    out.jobs = sum(n for *_, n in plan.values())
    return out


def pull_text(p):
    lines = [p.named.text()] if p.named and p.named.text() else []
    if p.only is not None:
        lines.append(p.only.text())
    gone = f"; S3 holds none for {p.lost} jobs (expired, or never landed)" if p.lost else ""
    files = (f"{len(p.files)} files, {sum(b for _, b, _ in p.files) / 1e6:.1f} MB, for {p.jobs} jobs' "
             f"{' and '.join(p.tables)}")
    if p.preview is not None:
        held = sum(h for _, h in p.preview)
        lines.append(f"{p.run}: a pull would sync the tables of the {len(p.preview) - held} of them the cache lacks"
                     f"; it holds {held}")
        lines += [f"  {s}{'  (in the cache)' if h else ''}" for s, h in p.preview]
    elif p.dry_run and not p.reads:
        named = f", its matrices' lines naming {len({r['src'] for r in p.lines})} by commit:" if p.lines else ""
        lines.append(f"{p.run}: a pull would sync sim-data/{p.run}/, every flush S3 holds under its name; the cache "
                     f"holds {len(p.cached)} of the run's flushes{named}")
        if p.lines:
            lines.append(store.commits_text(p.lines, p.cached))
    elif not p.dry_run and p.dest is not None:
        reads = ("" if not p.reads else f"; fetched {files}{gone}" if p.files else
                 f"; the cache holds what S3 has of their samples{gone}")
        lines.append(f"{p.run}: {p.sources} sources in {p.dest}"
                     + (f"; S3 holds none of {p.missing} of those flushes (expired, or never landed)"
                        if p.missing else "") + reads)
    elif not p.dry_run:
        lines.append(f"{p.run}: the selection's {' and '.join(p.tables)} in "
                     f"{store_host.cache_root() / 'cache' / 'farm'}")
    elif not p.files:
        lines.append(f"{p.run}: nothing to pull: the cache holds what S3 has of the jobs' samples{gone}")
    else:
        lines.append(f"{p.run}: would GET {files}{gone}")
        lines += [f"  {url}  {b / 1e6:.1f} MB  {n} jobs" for url, b, n in p.files]
    if p.dry_run and p.reads and p.missing:
        lines.append(f"{p.run}: the cache lacks {p.missing} of those flushes, whose samples a pull GETs once it has "
                     "copied their tables")
    if p.bare:
        lines.append(f"{p.run}: {p.bare} of the flushes lack their manifest.json, which lists their samples "
                     + ("(a sync stopped short): a pull syncs their tables again first" if p.dry_run else
                        "(a sync stopped short), and syncing their tables again didn't bring it: their samples are "
                        "left out"))
    for c, (srcs, times) in p.lacks.items():
        pull = f": simdb.py pull --run {p.run} --commit {c[:12]}" if store.COMMIT_PREFIX.fullmatch(c) else ""
        lines.append(f"{p.run}: the run's lines name {len(srcs)} flushes the cache lacks (commit {c[:12]}"
                     f"{store.ran_text(times)}){pull}")
    if p.others:
        lines.append(f"{p.run}: the cache also holds {p.others} flushes of the run that those lines don't name (an "
                     f"earlier run's of its name, say): simdb.py prune --run {p.run} {p.only.args()} removes them"
                     + p.only.beside_text())
    return "\n".join(lines)


@dataclasses.dataclass
class Pruned:
    """What prune_run did, or with `dry_run` would do: of the flushes of
    farm run `run` that `only` (store.Flushes) names, those the cache
    holds (`kept`), and the cache's other flushes of the run, removed
    (`removed`); `named` as Pulled's."""
    run: str
    only: store.Flushes
    kept: list
    removed: list
    dry_run: bool = False
    named: store.Named = None


def prune_run(run, commits=(), since=None, dry_run=False):
    """simdb.py prune: the cache's flushes of the farm run `run` names
    (store.farm_run) removed with their derived tables but those its
    matrices' lines name of jobs of `commits` that ran at or after `since`
    (picked_flushes), or with `dry_run` listed (store.prune). Refused for
    neither `commits` nor `since`."""
    if not commits and since is None:
        raise Refused("prune: give --commit or --since, the jobs whose flushes the cache keeps")
    named = store.farm_run(run)
    only = picked_flushes(named, commits, since)
    kept, removed = store.prune(named.run, only.srcs, dry_run)
    return Pruned(named.run, only, kept, removed, dry_run, named)


def prune_text(p):
    lines = [p.named.text()] if p.named and p.named.text() else []
    lines.append(p.only.text())
    lines.append(f"{p.run}: kept {len(p.kept)} of its flushes in the cache, "
                 f"{'would remove' if p.dry_run else 'removed'} {len(p.removed)}"
                 + (": simdb.py index drops them from the catalog" if p.removed and not p.dry_run else "")
                 + (p.only.beside_text() if p.removed else ""))
    if p.dry_run:
        lines += [f"  {s}" for s in p.removed]
    if lacks := len(p.only.srcs) - len(p.kept):
        lines.append(f"{p.run}: the cache lacks {lacks} of the flushes it keeps: simdb.py pull --run {p.run} "
                     f"{p.only.args()} copies them")
    return "\n".join(lines)
