# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The catalog's scoring macros (hack/simlab/sql/scoring.sql) over two
arms' runs, as scorecards and arm scores, each of which prints what
suite.py prints (`text`) and goes to the console as JSON (`json`).

A side is an arm's runs, {(cell, seed): (k, src)}: the catalog's job k
for each cell and seed, and the source of the run's own copy (its farm
index line's flush, its local invocation's), whose host numbers it reads.
simlab.suite's run_cells and farm_rows give sides, and so does `sides`, an
experiment's arms as the catalog's experiment_jobs has them (arm_side). A
cell is {name, why}. Every query runs in a session of its own holding the
scoring objects as simlab.suite defines its METRICS
(catalog.scoring_sql, TEMP), so a branch's METRICS score its runs, over
the catalog, or over SCORE_DB.

  query(sql) -> [row]
                 the rows of `sql` (the CLI's JSON values) in such a
                 session
  load(conn)     the scoring objects made in an engine connection's
                 session, as query's (simlab.coverage's reports)
  scorecard(cells, a, b, a_label, b_label, show_all=False, traces=True,
            collapse_rule=None) -> Scorecard
                 side B against side A over `cells`: per cell, the collapse
                 test and each metric's paired effect, the marks' totals
                 and how many runs B ran as A did
  arm_score(cells, base, arm, title=None, rank="lag", lag_budget=None,
            lag_ceiling=None, collapse_rule=None) -> ArmScore
                 an arm against the base on the same seeds: collapses,
                 lag p99 and wire per useful byte, the guardrails it broke,
                 the guards its cells waived and its rank key (ranked by
                 lag, or for overhead)
  controller_of(env) -> str
                 the swarm controller a run of settings `env` runs
  rule_of(arms, cells=({},)) -> str
                 the collapse rule of a comparison of arms with the
                 settings `arms` over cells of the settings `cells`
  collapse_rule(*sides) -> str
                 the collapse rule of a comparison of `sides`, by their
                 jobs' settings
  sides(exp, arms) -> {arm: side}
  cells_of(exp_a, exp_b=None, only=None) -> [cell]
                 the cells of exp_b (exp_a) that exp_a has too, in exp_b's
                 order, `only` those named
  score(exp_a, arm_a, exp_b, arm_b, cells=None, show_all=False,
        traces=True) -> Scorecard
                 arm_b of exp_b against arm_a of exp_a over their cells, as
                 `suite.py score exp_a:arm_a exp_b:arm_b` prints it
  arm_scores(exp, base, arms=None, cells=None, rank="lag",
             lag_budget=None, lag_ceiling=None) -> [ArmScore]
                 each arm of `exp` (every one but `base` by default)
                 against `base`, best first
  structural(exp) -> [row]
                 the cells where every arm collapsed at every seed
  dynamics(exp) -> [row]
                 each arm and cell's lag by phase, spikes, stalls, startup
                 and unhealthy spells

A run without a verdict (a source the index hasn't judged yet, or one
whose run the verdict failed on: verdict.derive_source) is in no collapse
count: a scorecard's cell says how many of its seeds lack one, and an arm
score breaks the arm in that cell (arm_cells_of's unjudged), so it ranks
with the broken arms, and among them as though each such seed's run had
collapsed (rank_key's collapsed: arm_score_from's), never ahead on the
collapses it wasn't counted for.

A comparison's collapses are counted by one rule (scoring.sql's
collapse_rule_of): the verdict's (VERDICT), or, where in some cell its
arms ran different swarm controllers, delivery and lag alone (OUTCOME:
outcome_collapsed_of), every run alike. The metrics that read the
verdict's health (catalog.VERDICT_HEALTH: unhealthy, collapses and the
spells') follow the rule under their own names: by OUTCOME each is read
from the run's seconds without the trees trigger (spell_health_of), and
one with no such form has no row (catalog.outcome_metrics). The catalog
knows a farm job's controller by its settings; a local run's job records
its cell's settings alone, so a caller that gave a local arm its
controller passes the rule (`collapse_rule`: rule_of over the arms'
settings). A scorecard and an arm score say so where the rule is OUTCOME,
a scorecard naming the metrics it holds for and those left out.

The catalog's queries need the duckdb module (simlab.bootstrap.engine);
SCORE_DB's run in store_host.duck (the CLI, or its executor).
"""

import collections
import dataclasses
import math

from . import catalog, engine, store, store_host, verdict

q = store_host.q

# The DuckDB file scores are computed over, None for the catalog: a file
# holding the tables the scoring reads (rows, verdicts, jobs, raw.runs,
# experiment_jobs, experiment_cells), as the tests' fixtures do.
SCORE_DB = None


# The database's tables and their columns, as scoring_cols takes them: a
# TEMP one's where the session has one of the name (catalog.privately's
# verdicts), as the macros read it.
COLUMNS_SQL = ("SELECT table_name AS t, list(column_name) AS c FROM duckdb_columns() WHERE database_name IN "
               "(current_database(), 'temp') AND schema_name = 'main' GROUP BY table_name, database_name "
               "QUALIFY row_number() OVER (PARTITION BY table_name ORDER BY database_name = 'temp' DESC) = 1;")


def query(sql):
    """The rows of `sql` over the catalog (or SCORE_DB) in a session holding
    the scoring objects as simlab.suite defines them (catalog.scoring_sql,
    TEMP: its METRICS, whatever the catalog's indexer had); a macro that
    reads a table the catalog's indexer didn't make fails saying so, and
    the others still score. Over the catalog the session is one reader,
    pinned at one snapshot (catalog.connected)."""
    if SCORE_DB is None:
        with catalog.connected() as conn:
            return scored(lambda s: store.results(conn, s), sql)
    return scored(lambda s: store_host.duck(s, db=SCORE_DB), sql)


def scored(run, sql):
    """query's session over `run` (a script's rows)."""
    cols = {r["t"]: set(r["c"]) for r in run(COLUMNS_SQL)}
    return run(catalog.scoring_sql(catalog.scoring_cols(cols, have=cols), temp=True) + "\n" + sql)


def load(conn):
    """The scoring objects, as query's sessions hold them, made TEMP in the
    session of `conn` (an engine connection using the catalog): this
    checkout's macros, whatever the catalog's indexer had."""
    cols = {t: set(c) for t, c in conn.execute(COLUMNS_SQL).fetchall()}
    for s in conn.extract_statements(catalog.scoring_sql(catalog.scoring_cols(cols, have=cols), temp=True)):
        conn.execute(s)


def sides_sql(**sides):
    """SQL making a TEMP table of each side, `name`: one row, `s` the side as
    scoring.sql takes one (in its order)."""
    out = []
    for name, side in sides.items():
        items = ", ".join(f"{{'cell': {q(c)}, 'seed': {int(s)}, 'k': {q(k)}, 'src': {q(src)}}}"
                          for (c, s), (k, src) in side.items())
        out.append(f"CREATE OR REPLACE TEMP TABLE {name} AS SELECT "
                   f"[{items}]::STRUCT(cell VARCHAR, seed BIGINT, k VARCHAR, src VARCHAR)[] AS s;")
    return "\n".join(out) + "\n"


def cell_list(cells):
    return "[" + ", ".join(q(c["name"]) for c in cells) + "]::VARCHAR[]"


# The collapse rules (scoring.sql's collapse_rule_of): the verdict's, and
# delivery and lag alone.
VERDICT, OUTCOME = "verdict", "outcome"
# How a session's statements pass its rule to the macros (rule_sql's
# variable): a constant when each is planned, so that under VERDICT none
# plans a scan of the runs' seconds.
RULE = "collapse_rule := getvariable('collapse_rule')"
OUTCOME_TEXT = "collapses by delivery and lag alone: the arms ran different swarm controllers"


def controller_of(env):
    """The swarm controller a run of settings `env` runs, as strims-sim
    reads STRIMS_SIM_CONTROLLER (scoring.sql's controller_of): its value
    trimmed, and the legacy one (`legacy`) where it is unset, blank, `off`
    or `legacy`."""
    value = (env.get("STRIMS_SIM_CONTROLLER") or "").strip()
    return "legacy" if value in ("", "off") else value


def rule_of(arms, cells=({},)):
    """The collapse rule of a comparison of arms with the settings `arms`
    over cells of the settings `cells` (an arm's go over its cell's):
    OUTCOME where in some cell they run different swarm controllers
    (controller_of), else VERDICT."""
    return OUTCOME if any(len({controller_of({**c, **a}) for a in arms}) > 1 for c in cells) else VERDICT


def rule_sql(collapse_rule, runs="(SELECT s FROM side_a) || (SELECT s FROM side_b)"):
    """SQL setting a session's `collapse_rule` variable, which its later
    statements pass the macros (RULE) and return: the rule of a comparison
    of the runs `runs` (SQL, its sides together), `collapse_rule` where
    given, else by their jobs' controllers (collapse_rule_of)."""
    return (f"SET VARIABLE collapse_rule = (SELECT collapse_rule_of({runs}, "
            f"collapse_rule := {q(collapse_rule or '')}));\n")


def collapse_rule(*sides):
    """The collapse rule of a comparison of `sides`, by the controllers
    their jobs' settings name (collapse_rule_of); VERDICT, unasked, of
    sides without a run."""
    runs = sorted({(cell, k) for side in sides for (cell, _), (k, _) in side.items()})
    if not runs:
        return VERDICT
    runs = ", ".join(f"{{'cell': {q(c)}, 'k': {q(k)}}}" for c, k in runs)
    return query(f"SELECT collapse_rule_of([{runs}]::STRUCT(cell VARCHAR, k VARCHAR)[]) AS rule;")[0]["rule"]


def plain(x):
    """`x` with its non-finite floats as the console's JSON gives them
    ("NaN", "Infinity", "-Infinity"), in lists and dicts too."""
    if isinstance(x, float):
        return engine.float_json(x)
    if isinstance(x, dict):
        return {k: plain(v) for k, v in x.items()}
    if isinstance(x, (list, tuple)):
        return [plain(v) for v in x]
    return x


# --- scorecards -------------------------------------------------------------


def fmt(x):
    if x is None:
        return "-"
    if isinstance(x, float) and abs(x) < 10:
        return f"{x:.3g}"
    return f"{x:.0f}"


def signed(x):
    """A difference to three places with its sign, a zero at that precision
    as +0.000: a sum in another order can land a last-bit hair either side
    of zero, and a printed -0.000 would read as a move."""
    text = f"{x:+.3f}"
    return "+0.000" if text == "-0.000" else text


def seeds_text(n, unjudged):
    """A collapse test's seeds (collapse_test_of's n and unjudged) as the
    scorecard and the arm score name them: "N seeds", every seed both
    sides ran, and where some lack a verdict on either side, ", M without a
    verdict" (n is the others)."""
    unjudged = unjudged or 0
    return f"{n + unjudged} seeds" + (f", {unjudged} without a verdict" if unjudged else "")


def effect_text(e):
    """An effect (effects_of's) as the scorecard prints it."""
    if e["effect"] is None:
        return "-"
    if e["kind"] == "ratio":
        return f"x{e['effect']:.2f} [{e['lo']:.2f},{e['hi']:.2f}]"
    return f"{signed(e['effect'])} [{signed(e['lo'])},{signed(e['hi'])}]"


@dataclasses.dataclass
class Scorecard:
    """Side B against side A over cells: each cell's name and why, its
    effects (effects_of's rows, in METRICS' order) and its collapse test
    (collapse_test_of's row, None where it has none), and how many runs B
    ran as A did in each cell the sides share (traces_of's rows). The text
    shows each cell's moved metrics and SHOWN's (every one with
    `show_all`), and the traces with `show_traces`; a cell whose seeds
    lack a verdict on either side (the test's unjudged) says how many,
    beside the seeds both sides ran. `collapse_rule` is the rule its
    collapses and its health metrics were counted by, said (text and JSON)
    where it is OUTCOME, with the metrics read by it (`by_outcome`) and
    those it has no form of, which have no row (`left_out`:
    catalog.outcome_metrics)."""
    a_label: str
    b_label: str
    cells: list = dataclasses.field(default_factory=list)
    traces: list = dataclasses.field(default_factory=list)
    show_all: bool = False
    show_traces: bool = True
    collapse_rule: str = VERDICT
    by_outcome: list = dataclasses.field(default_factory=list)
    left_out: list = dataclasses.field(default_factory=list)

    def totals(self):
        """The marks' counts, {mark: n}: every effect but the host metrics',
        and every collapse test that has one."""
        out = collections.Counter()
        for c in self.cells:
            out.update(e["mark"] for e in c["effects"] if not e["host"])
            if c["collapse"] and c["collapse"]["mark"] is not None:
                out[c["collapse"]["mark"]] += 1
        return out

    def text(self):
        out = [f"A = {self.a_label}   B = {self.b_label}",
               "legend: + better  - worse  ~ moved  (ratio B/A or difference B-A, 95 % t-interval over seeds)"]
        if self.collapse_rule == OUTCOME:
            out.append(OUTCOME_TEXT)
            if self.by_outcome:
                out.append(f"by that rule too: {', '.join(self.by_outcome)}")
            if self.left_out:
                out.append(f"left out, the verdict's alone: {', '.join(self.left_out)}")
        for c in self.cells:
            lines = [f"   {e['mark']} {e['metric']:20} {fmt(e['a_median']):>9} {fmt(e['b_median']):>9}  "
                     f"{effect_text(e)}" for e in c["effects"]
                     if e["mark"] != " " or e["shown"] or self.show_all]
            # Whether a run collapses is near all-or-nothing, and a change
            # redraws which seeds do: the counts, not the pairs, carry it.
            t = c["collapse"] or {"ka": 0, "kb": 0, "n": 0, "mark": None}
            ka, kb, n = t["ka"], t["kb"], t["n"]
            if t["mark"] is not None:
                lines.insert(0, f"   {t['mark']} {'collapsed':20} {ka:>7}/{n} {kb:>7}/{n}  Fisher p={t['p']:.2f}")
            out.append(f"\n{c['name']}, {seeds_text(n, t.get('unjudged'))} ({c['why']})")
            out.append("\n".join(lines) if lines else "   (no rows)")
        totals = self.totals()
        out.append(f"\nmoved: {totals['+']} better, {totals['-']} worse, {totals['~']} changed; {totals[' ']} ties")
        total = sum(t["runs"] for t in self.traces)
        if self.show_traces and total:
            same = sum(t["same"] for t in self.traces)
            differ = sorted((t for t in self.traces if t["same"] < t["runs"]), key=lambda t: t["same"] - t["runs"])
            cells = ", ".join(f"{t['cell']} ({t['runs'] - t['same']})" for t in differ[:8])
            more = f" and {len(differ) - 8} more" if len(differ) > 8 else ""
            out.append(f"traces: {same} of {total} runs as A's" + (f"; differ in {cells}{more}" if 0 < same < total
                                                                   else ""))
        return "".join(line + "\n" for line in out)

    def json(self):
        totals = self.totals()
        return plain({"a": self.a_label, "b": self.b_label,
                      "cells": [{"name": c["name"], "why": c["why"], "collapse": c["collapse"],
                                 "effects": c["effects"]} for c in self.cells],
                      "moved": {"better": totals["+"], "worse": totals["-"], "changed": totals["~"],
                                "ties": totals[" "]},
                      "traces": self.traces,
                      **({"collapse_rule": self.collapse_rule, "by_outcome": self.by_outcome,
                          "left_out": self.left_out} if self.collapse_rule == OUTCOME else {})})


def scorecard(cells, a, b, a_label, b_label, show_all=False, traces=True, collapse_rule=None):
    """Side `b` against side `a` over `cells` (effects_of, collapse_test_of
    and traces_of), its collapses and health metrics counted by
    `collapse_rule`, or for None by the rule the sides' jobs' controllers
    give (rule_sql)."""
    cl, ab = cell_list(cells), "(SELECT s FROM side_a), (SELECT s FROM side_b)"
    got = query(sides_sql(side_a=a, side_b=b) + rule_sql(collapse_rule) + f"""
SELECT (SELECT list(e ORDER BY cell_ord, ord) FROM effects_of({cl}, {ab}, {RULE}) e) AS effects,
       (SELECT list(c) FROM collapse_test_of({cl}, {ab}, {RULE}) c) AS collapses,
       (SELECT list(t ORDER BY a_first) FROM traces_of({ab}) t) AS traces,
       getvariable('collapse_rule') AS collapse_rule;""")[0]
    effects = collections.defaultdict(list)
    for e in got["effects"] or []:
        effects[e["cell"]].append(e)
    tests = {c["cell"]: c for c in got["collapses"] or []}
    by_outcome, left_out = catalog.outcome_metrics() if got["collapse_rule"] == OUTCOME else ([], [])
    return Scorecard(a_label, b_label, [{"name": c["name"], "why": c["why"], "effects": effects.get(c["name"], []),
                                         "collapse": tests.get(c["name"])} for c in cells],
                     got["traces"] or [], show_all, traces, got["collapse_rule"], by_outcome, left_out)


# --- arm scores -------------------------------------------------------------


def break_text(b):
    """A guardrail an arm broke (arm_cells_of's), as the arm score names it."""
    if b["kind"] == "collapsed":
        return f"{b['cell']} collapsed {b['ka']}->{b['kb']}/{b['n']}"
    if b["kind"] == "unjudged":
        return f"{b['cell']} {seeds_text(b['n'], int(b['x']))}"
    if b["kind"] == "lag_ceiling":
        return f"{b['cell']} lag p99 {b['a']:.0f}->{b['b']:.0f} ms past {b['x']:.0f}"
    if b["kind"] == "worse":
        return f"{b['cell']} {b['metric']}"
    return f"{b['cell']} {b['metric']} x{b['x']:.2f}"


def waiver_text(w):
    """A guard a cell holds no arm to (arm_cells_of's waivers), as the arm
    score's line of the cell names it."""
    if w["kind"] == "defector_saturated":
        return (f"{w['metric']} waived (dishonest lag p99 {w['a']:.0f}->{w['b']:.0f} ms, saturated: "
                f"{catalog.suite_module().SATURATED_WINDOWS:g} x {w['x']:.0f} ms live window)")
    return f"{w['metric']} waived ({w['kind']})"


def ratio_text(x):
    return "-" if x is None else f"x{x:.3f}"


def unjudged_text(c):
    """What an arm score's line of cell `c` (arm_cells_of's) adds where
    some of its seeds lack a verdict: their count, and every seed's
    (seeds_text); nothing where none does."""
    return f"  {seeds_text(c['n'], c['unjudged'])}" if c.get("unjudged") else ""


@dataclasses.dataclass
class ArmScore:
    """An arm against the base on the same seeds (arm_cells_of, and
    arm_score_from over the same rows): its collapsed runs and the base's,
    the geometric means over cells of its lag p99 ratio (p99) and its wire
    bytes per useful byte (wire), the guardrails it broke (GUARDRAILS;
    arm_cells_of's breaks, an unjudged one where a cell's seeds lack a
    verdict), each cell's collapses, lag p99 ratio, waived guards and
    seeds without a verdict (arm_cells_of's rows, the last in its line
    only where it has some), whether it was ranked for overhead, its
    rank key (broken arms last, then fewer collapsed runs and seeds
    without a verdict, then the lower lag p99 ratio, or wire per useful
    byte when ranked for overhead), the guards its cells waived
    (arm_cells_of's waivers), and the rule its collapses were counted by
    (`collapse_rule`), said (text and JSON) where it is OUTCOME."""
    title: str
    collapsed: int
    base_collapsed: int
    p99: float
    wire: float
    breaks: list
    cells: list
    overhead: bool
    rank_key: tuple
    waivers: list = dataclasses.field(default_factory=list)
    collapse_rule: str = VERDICT

    @property
    def broken(self):
        return [break_text(b) for b in self.breaks]

    @property
    def waived(self):
        return [f"{w['cell']} {waiver_text(w)}" for w in self.waivers]

    def text(self):
        out = [f"\n{self.title}: collapsed {self.collapsed} ({self.base_collapsed}), p99 {ratio_text(self.p99)}, "
               f"wire/useful {ratio_text(self.wire)}, guardrails {'; '.join(self.broken) or 'ok'}"]
        if self.collapse_rule == OUTCOME:
            out.append(f"   {OUTCOME_TEXT}")
        for c in self.cells:
            lag = "-" if c["lag"] is None else f"x{c['lag']:.2f} [{c['lag_lo']:.2f},{c['lag_hi']:.2f}]"
            out.append(f"   {c['cell']:22} collapsed {c['ka']:>3} -> {c['kb']:>3} of {c['n']:<3} Fisher p={c['p']:.2f}"
                       f"  lag p99 {lag}" + "".join(f"  {waiver_text(w)}" for w in c.get("waivers") or [])
                       + unjudged_text(c))
        return "".join(line + "\n" for line in out)

    def json(self):
        return plain({"title": self.title, "collapsed": self.collapsed, "base_collapsed": self.base_collapsed,
                      "p99": self.p99, "wire": self.wire, "broken": self.broken, "breaks": self.breaks,
                      "waived": self.waived, "waivers": self.waivers, "cells": self.cells, "overhead": self.overhead,
                      "rank_key": list(self.rank_key),
                      **({"collapse_rule": self.collapse_rule} if self.collapse_rule == OUTCOME else {})})


def arm_score(cells, base, arm, title=None, rank="lag", lag_budget=None, lag_ceiling=None, collapse_rule=None):
    """Side `arm` against side `base` over `cells`, ranked by lag or for
    overhead (`rank`). Ranked for overhead, a cell whose median lag p99 the
    base kept under `lag_ceiling` (the delivery target by default:
    verdict.DELIVERY_TARGET_MS) breaks a guardrail when the arm's isn't, and
    its lag ratios are guarded only by `lag_budget`, when one is given.
    Ranked either way, a cell whose median dishonest lag p99 is at
    SATURATED_WINDOWS (simlab.suite's) of its runs' live window or past
    it on both sides waives defector_gain's guard (arm_cells_of's
    defector_saturated). The cells are evaluated once, into a TEMP table,
    and the header is summed from those rows (arm_score_from): it is its
    cell lines' sums, whatever two evaluations of arm_cells_of would read.
    Its collapses are counted by `collapse_rule`, or for None by the rule
    the sides' jobs' controllers give (rule_sql)."""
    overhead = rank == "overhead"
    # No budget is an infinite one.
    budget = lag_budget if overhead and lag_budget is not None else math.inf
    ceiling = lag_ceiling if overhead and lag_ceiling is not None else verdict.DELIVERY_TARGET_MS
    opts = (f"overhead := {str(overhead).lower()}, lag_ceiling := {float(ceiling)!r}, "
            f"lag_budget := '{float(budget)!r}'::DOUBLE")
    cl, ab = cell_list(cells), "(SELECT s FROM side_a), (SELECT s FROM side_b)"
    got = query(sides_sql(side_a=base, side_b=arm) + rule_sql(collapse_rule) + f"""
CREATE OR REPLACE TEMP TABLE arm_cells_got AS
SELECT (SELECT list(c ORDER BY cell_ord) FROM arm_cells_of({cl}, {ab}, {opts}, {RULE}) c) AS cells;
SELECT (SELECT cells FROM arm_cells_got) AS cells,
       (SELECT s FROM arm_score_from((SELECT cells FROM arm_cells_got), overhead := {str(overhead).lower()}) s)
           AS score, getvariable('collapse_rule') AS collapse_rule;""")[0]
    sc, key = got["score"], got["score"]["rank_key"]
    return ArmScore(title, sc["collapsed"], sc["base_collapsed"], sc["p99"], sc["wire"], sc["breaks"],
                    got["cells"] or [], overhead, (key["broken"], key["collapsed"], key["by"]), sc["waivers"] or [],
                    got["collapse_rule"])


# --- experiments ------------------------------------------------------------


def sides(exp, arms):
    """Experiment `exp`'s arms `arms` as sides (arm_side: experiment_jobs),
    {arm: side}."""
    out = {}
    for arm in arms:
        rows = query(f"SELECT unnest(arm_side({q(exp)}, {q(arm)}), recursive := true);")
        out[arm] = {(r["cell"], r["seed"]): (r["k"], r["src"]) for r in rows}
    return out


def cells_of(exp_a, exp_b=None, only=None):
    """The cells of `exp_b` (by default `exp_a`) that `exp_a` has too, in
    exp_b's order (exp_cells), but for those `only` names when given: [{name,
    why}]."""
    exp_b = exp_b or exp_a
    rows = query(f"""
WITH w AS (SELECT exp_cells({q(exp_a)}, {q(exp_b)}) AS l)
SELECT cell AS name, arg_min(why, matrix) AS why FROM experiment_cells, w
WHERE exp_id = {q(exp_b)} AND list_contains(w.l, cell) GROUP BY cell, w.l ORDER BY list_position(w.l, cell);""")
    return [r for r in rows if not only or r["name"] in set(only)]


def score(exp_a, arm_a, exp_b, arm_b, cells=None, show_all=False, traces=True):
    """Arm `arm_b` of `exp_b` against arm `arm_a` of `exp_a` over their
    cells (cells_of: `cells` names some), labelled EXP:ARM."""
    a, b = sides(exp_a, [arm_a])[arm_a], sides(exp_b, [arm_b])[arm_b]
    return scorecard(cells_of(exp_a, exp_b, cells), a, b, f"{exp_a}:{arm_a}", f"{exp_b}:{arm_b}", show_all, traces)


def arm_scores(exp, base, arms=None, cells=None, rank="lag", lag_budget=None, lag_ceiling=None):
    """Each of `arms` of `exp` (its every arm but `base` by default: the
    experiment's arm_labels) against `base` over its cells (`cells` names
    some), titled EXP:ARM against EXP:BASE, best first (rank_key), every
    arm's collapses counted by the one rule of them all (collapse_rule)."""
    if arms is None:
        labels = query(f"SELECT arm_labels FROM experiments WHERE exp_id = {q(exp)};")
        arms = [x for x in (labels[0]["arm_labels"] if labels else []) if x != base]
    got, where = sides(exp, [base, *arms]), cells_of(exp, only=cells)
    # One arm's rule is its own query's.
    rule = collapse_rule(*got.values()) if len(arms) > 1 else None
    out = [arm_score(where, got[base], got[arm], f"{exp}:{arm} against {exp}:{base}", rank, lag_budget, lag_ceiling,
                     rule)
           for arm in arms]
    return sorted(out, key=lambda sc: sc.rank_key)


def arms_rule_sql(exp):
    """SQL setting a session's `collapse_rule` variable (rule_sql's) to the
    rule of a comparison of all `exp`'s arms (arms_rule)."""
    return f"SET VARIABLE collapse_rule = (SELECT arms_rule({q(exp)}));\n"


def structural(exp):
    """The cells where every arm of `exp` collapsed at every seed it ran
    (structural, by the rule its arms' controllers give): {cell, arms,
    runs}."""
    return query(arms_rule_sql(exp) + f"SELECT * FROM structural({q(exp)}, {RULE});")


def dynamics(exp):
    """Each arm and cell of `exp` in the terms that tell a startup tail from
    a steady spike (dynamics: scoring.sql says what each column is), its
    collapses and unhealthy spells by the rule its arms' controllers give."""
    return query(arms_rule_sql(exp) + f"SELECT * FROM dynamics({q(exp)}, {RULE});")
