# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The reference fixture's mutation check: every threshold and comparison
the judgement path decides by, changed, must change the fixture's
judgements (objective.reference), so that a rebaseline, which refuses a
code whose judgements differ, refuses such a change too.

    python hack/controller-bench/tests/mutate_reference.py [--jobs N] [--only TEXT] [--part I/N]

The whole check is about 85 CPU-minutes (half a minute a mutant), past
the 15 minutes a run may block on a busy machine: run it as its parts,
`--part 1/4` to `--part 4/4` (part I of N is every Nth mutant from the
Ith, so the parts take about as long: some 4 minutes each at 8 jobs),
each under `timeout 900`; it passes where every part does.

MUTANTS are the judgement path's decisions: the collapse verdict's
(simlab.verdict's thresholds and comparisons as `collapsed` reads them,
a second's hits read as a share from 0 and as none at -1, a series
without hits as none, vocab.toml's startup), the rule that counts the
collapses of arms of different swarm controllers (scoring.py's rule_of
and controller_of, which rule collapsed_of and pairs_of read and the
objective's pairs with arm_score's, and outcome_collapsed_of's: each
flag episodes_of reads and the trees it doesn't, its spell's and
startup's comparisons, the spell's length, catalog.py's collapsed_secs,
the collapse spell that collapses a run, and outcome_collapsed's run
whose seconds or startup the catalog lacks), arm_score's
(collapse_test_of's runs without a verdict in no count, scoring.sql's
arm_cells_of rules and waiver, effects_of's pairs and intervals,
effect_mark's difference branch, which delivery's worse rule reads,
fisher_p's tail, suite.py's GUARD_RATIO and SATURATED_WINDOWS,
metrics.toml's delivery tie), the objective's (ALPHA, PRIMARY_BOUND,
WIRE_BOUND, the bootstrap's draws and percentiles, the primary's and
wire's comparisons, Holm's step and its families, a break rule and
metric each, an unknown test's p of 0, which pairs are usable, which
dropped and which lack a verdict, COLLAPSE_KINDS) and
feasibility.THRESHOLD. Each is a constant a step either way, a
comparison made strict or not and negated, or a rule's condition
dropped. Off the path, and so not here: what `collapsed` doesn't read
(the verdict's onset, recovery and absorbing rules), effect_mark's ratio
branch (no ratio's mark breaks anything ranked by lag), the overhead
ranking's rules (lag_ceiling, lag_budget), the collapse test's mark, the
arms' rank key and structural (no judgement reads them), the health
metrics by outcome and the views' health (spell_health_of and health_of:
the primary and the guards are none of them, and a judgement's
collapses are outcome_collapsed_of's), and what is refused or said
before or beside a judgement (the ledger's checks of arms, an index's
runs without a verdict), which test_bench, suite_test and test_catalog
hold.

Each mutant runs in a copy of objective.TREES of its own (one per job,
the mutated file put back after), in a process of its own; it is killed
when the judgements differ from the unmutated copy's, or when judging
fails (a crash: a rebaseline can't judge the fixture either). A mutant
that survives must be in EQUIVALENT, with the reason no input tells it
from the code; the check fails on any other survivor, and on an
EQUIVALENT mutant that is killed (its reason is wrong).
"""

import argparse
import concurrent.futures
import json
import os
import queue
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(HERE.parent))
import objective  # noqa: E402

VERDICT = "hack/simlab/verdict.py"
SCORING = "hack/simlab/scoring.py"
CATALOG = "hack/simlab/catalog.py"
VOCAB = "crates/strims-wan/vocab.toml"
SQL = "hack/simlab/sql/scoring.sql"
SUITE = "hack/simlab/suite.py"
METRICS = "crates/strims-wan/metrics.toml"
OBJECTIVE = "hack/controller-bench/objective.py"
FEASIBILITY = "hack/controller-bench/feasibility.py"


def mutants():
    """[(label, path, old, new)]: each mutant, `old` (which occurs once in
    the file at `path`) replaced by `new`."""
    out = []

    def at(path, old, *news):
        for new in news:
            out.append((f"{Path(path).name}: {old.strip()} -> {new.strip()}", path, old, new))

    def constant(path, name, value, *steps):
        for v in steps:
            out.append((f"{Path(path).name}: {name} {value} -> {v}", path, f"{name} = {value}", f"{name} = {v}"))

    def compare(path, before, op, after, ops):
        at(path, f"{before}{op}{after}", *(f"{before}{new}{after}" for new in ops))

    # The collapse verdict, as `collapsed` reads it.
    constant(VERDICT, "COLLAPSED_SECS", "8", "7", "9")
    constant(VERDICT, "TREES_SHARE", "0.5", "0.4", "0.6")
    constant(VERDICT, "TREES_SMOOTH", "3", "2", "4")
    constant(VERDICT, "DELIVERY_SHARE", "0.95", "0.94", "0.96")
    constant(VERDICT, "DELIVERY_SECS", "10", "9", "11")
    constant(VERDICT, "LAG_PERCENTILE", "90", "89", "91")
    constant(VERDICT, "LAG_HIGH_MS", "DELIVERY_MAX_MS", "DELIVERY_MAX_MS - 50", "DELIVERY_MAX_MS + 50")
    constant(VERDICT, "LAG_SLOPE", "50", "49", "51")
    constant(VERDICT, "LAG_SLOPE_SECS", "20", "19", "21")
    constant(VERDICT, "LAG_SLOPE_FLOOR_MS", "DELIVERY_TARGET_MS", "DELIVERY_TARGET_MS - 50",
             "DELIVERY_TARGET_MS + 50")
    for start in ("24", "26"):
        out.append((f"vocab.toml: start's horizon_s 25 -> {start}", VOCAB, 'phase = "startup"\nhorizon_s = 25',
                    f'phase = "startup"\nhorizon_s = {start}'))
    compare(VERDICT, "x is not None and x ", "<", " TREES_SHARE", ("<=", ">="))
    compare(VERDICT, "x is not None and x ", "<", " DELIVERY_SHARE", ("<=", ">="))
    compare(VERDICT, "x is not None and x ", ">", " LAG_HIGH_MS", (">=", "<="))
    compare(VERDICT, "rise.append(len(w) ", ">=", " LAG_SLOPE_SECS", (">", "<"))
    compare(VERDICT, "lag[k] ", ">", " LAG_SLOPE_FLOOR_MS", (">=", "<="))
    compare(VERDICT, "slope(w) ", ">", " LAG_SLOPE)", (">=", "<="))
    compare(VERDICT, "first is not None and k ", ">=", " first + DELIVERY_SECS - 1", (">", "<"))
    compare(VERDICT, "if run ", ">=", " COLLAPSED_SECS and k", (">", "<"))
    compare(VERDICT, "COLLAPSED_SECS and k ", ">=", " first:", (">", "<"))
    # A second's hits: 0 a share of 0, -1 (another controller's) none, and
    # a series without hits none in any second.
    at(VERDICT, "if hits[k] >= 0 and", "if hits[k] > 0 and", "if hits[k] >= -1 and")
    at(VERDICT, 'hits = s.get("hits") or [-1] * n', 'hits = s.get("hits") or [0] * n')

    # The rule that counts a comparison's collapses: the verdict's where
    # its arms run one swarm controller (unset, blank, off and legacy the
    # legacy one), else by outcome alone, the objective's pairs by
    # arm_score's rule.
    compare(SCORING, "for a in arms}) ", ">", " 1 for c in cells)", (">=", "<="))
    at(SCORING, "for a in arms}) > 1 for c in cells)", "for a in arms}) > 2 for c in cells)")
    at(SCORING, 'return "legacy" if value in ("", "off") else value',
       'return "legacy" if value in ("",) else value', 'return "" if value in ("", "off") else value')
    at(SCORING, 'value = (env.get("STRIMS_SIM_CONTROLLER") or "").strip()',
       'value = (env.get("STRIMS_SIM_CONTROLLER") or "")')
    compare(SQL, "SELECT v.k, v.src, v.collapsed FROM verdicts v SEMI JOIN u_ USING (k) WHERE (SELECT rule FROM r_) ",
            "=", " 'verdict'", ("<>",))
    compare(SQL, "FROM outcome_collapsed_of((SELECT list({'k': u_.k}) FROM u_, r_ WHERE r_.rule ", "=", " 'outcome'",
            ("<>",))
    # pairs_of's metrics by the same rule: the lag and the guards' pairs.
    out.append(("scoring.sql: pairs_of's rule = 'verdict' -> <> 'verdict'", SQL,
                "\n        WHERE (SELECT rule FROM r_) = 'verdict'",
                "\n        WHERE (SELECT rule FROM r_) <> 'verdict'"))
    compare(SQL, "FROM r_ WHERE rule ", "=", " 'outcome'), collapse_rule := 'outcome')", ("<>",))
    at(OBJECTIVE, "scoring.rule_sql(sc.collapse_rule)", "scoring.rule_sql(scoring.VERDICT)",
       "scoring.rule_sql(scoring.OUTCOME)")
    # The outcome: a spell of COLLAPSED_SECS seconds of little delivered or
    # a lag high or rising, the trees aside, lasting past the startup.
    at(SQL, "(trees AND s.trees_bad) OR s.deliv_bad OR s.lag_high OR s.lag_rise, false)",
       "(trees AND s.trees_bad) OR s.lag_high OR s.lag_rise, false)",
       "(trees AND s.trees_bad) OR s.deliv_bad OR s.lag_rise, false)",
       "(trees AND s.trees_bad) OR s.deliv_bad OR s.lag_high, false)",
       "s.trees_bad OR s.deliv_bad OR s.lag_high OR s.lag_rise, false)")
    at(SQL, "WHERE NOT e.healthy AND e.len >= @{collapsed_secs}", "WHERE e.len >= @{collapsed_secs}")
    compare(SQL, "WHERE NOT e.healthy AND e.len ", ">=", " @{collapsed_secs}", (">", "<"))
    compare(SQL, "@{collapsed_secs} AND e.stop - 1 ", ">=", " v.startup_s", (">", "<"))
    at(SQL, "e.len >= @{collapsed_secs} AND e.stop - 1 >= v.startup_s", "e.len >= @{collapsed_secs}")
    at(CATALOG, '"collapsed_secs": a.COLLAPSED_SECS,', '"collapsed_secs": a.COLLAPSED_SECS - 1,',
       '"collapsed_secs": a.COLLAPSED_SECS + 1,')
    # A run by its spells: one collapse spell collapses it; one whose
    # seconds or startup the catalog lacks is unjudged where the verdict
    # collapsed it, and uncollapsed where it didn't.
    compare(SQL, "THEN count(*) FILTER (WHERE e.kind = @{episode_collapse}) ", ">", " 0 END", (">=", "<="))
    at(SQL, "THEN count(*) FILTER (WHERE e.kind = @{episode_collapse}) > 0 END",
       "THEN count(*) FILTER (WHERE e.kind = @{episode_collapse}) > 1 END")
    at(SQL, "CASE WHEN count(e.k) > 0 AND any_value(v.startup_s) IS NOT NULL",
       "CASE WHEN any_value(v.startup_s) IS NOT NULL", "CASE WHEN count(e.k) > 0")
    at(SQL, "WHEN NOT by_verdict THEN false END", "ELSE false END", "END", "WHEN by_verdict THEN false END")
    at(SQL, "SELECT k, src, collapsed FROM j_ WHERE collapsed IS NOT NULL", "SELECT k, src, collapsed FROM j_")

    # The collapse test's runs without a verdict, in no count.
    at(SQL, "count(*) FILTER (WHERE va.k IS NOT NULL AND vb.k IS NOT NULL) AS n", "count(*) AS n")
    at(SQL, "count(*) FILTER (WHERE va.collapsed AND vb.k IS NOT NULL) AS ka",
       "count(*) FILTER (WHERE va.collapsed) AS ka")
    at(SQL, "count(*) FILTER (WHERE vb.collapsed AND va.k IS NOT NULL) AS kb",
       "count(*) FILTER (WHERE vb.collapsed) AS kb")
    at(SQL, "WHERE va.k IS NULL OR vb.k IS NULL", "WHERE va.k IS NULL AND vb.k IS NULL")

    # arm_score, ranked by lag.
    compare(SQL, "FROM c WHERE kb ", ">", " ka AND p < 0.05", (">=", "<="))
    compare(SQL, "FROM c WHERE unjudged ", ">", " 0", (">=", "<="))
    at(SQL, "FROM c WHERE unjudged > 0", "FROM c WHERE unjudged > 1")
    compare(SQL, "FROM c WHERE kb > ka AND p ", "<", " 0.05", ("<=", ">="))
    at(SQL, "FROM c WHERE kb > ka AND p < 0.05", "FROM c WHERE kb > ka AND p < 0.04",
       "FROM c WHERE kb > ka AND p < 0.06")
    compare(SQL, "WHERE e.guard = 'lo' AND c.ka ", "=", " 0", ("<>",))
    at(SQL, "WHERE e.guard = 'lo' AND c.ka = 0", "WHERE e.guard = 'lo' AND c.ka = 1",
       "WHERE e.guard = 'lo' AND c.ka = -1")
    compare(SQL, "AND e.lo ", ">", " CASE WHEN overhead", (">=", "<="))
    constant(SUITE, "GUARD_RATIO", "1.10", "1.09", "1.11")
    compare(SQL, "WHERE guard = 'hi' AND effect IS NOT NULL AND hi ", "<", " 1)", ("<=", ">="))
    at(SQL, "WHERE guard = 'hi' AND effect IS NOT NULL AND hi < 1)",
       "WHERE guard = 'hi' AND effect IS NOT NULL AND hi < 0.99)",
       "WHERE guard = 'hi' AND effect IS NOT NULL AND hi < 1.01)")
    compare(SQL, "AND s.a_mid ", ">=", " @{saturated_windows} * s.a_win", (">", "<"))
    compare(SQL, "AND s.b_mid ", ">=", " @{saturated_windows} * s.b_win", (">", "<"))
    constant(SUITE, "SATURATED_WINDOWS", "1.5", "1.4", "1.6")
    compare(SQL, "FROM e WHERE guard = 'worse' AND mark ", "=", " '-'", ("<>",))
    compare(SQL, "ELSE (lo_ ", ">", " 0 OR hi_ < 0)", (">=", "<="))
    compare(SQL, "ELSE (lo_ > 0 OR hi_ ", "<", " 0) AND abs", ("<=", ">="))
    compare(SQL, "0) AND abs(x_) ", ">", " tie_ END", (">=", "<="))
    compare(SQL, "x_ > 1 ELSE x_ ", ">", " 0 END)", (">=", "<="))
    out.append(("metrics.toml: delivery's tie 0.002 -> 0.001", METRICS,
                'score = { kind = "diff", tie = 0.002, guard = "worse"',
                'score = { kind = "diff", tie = 0.001, guard = "worse"'))
    out.append(("metrics.toml: delivery's tie 0.002 -> 0.003", METRICS,
                'score = { kind = "diff", tie = 0.002, guard = "worse"',
                'score = { kind = "diff", tie = 0.003, guard = "worse"'))
    compare(SQL, "CASE WHEN p.a_value ", ">", " 0 AND p.b_value", (">=", "<="))
    compare(SQL, "0 AND p.b_value ", ">", " 0\n", (">=", "<="))
    compare(SQL, "CASE WHEN n ", ">=", " 2 THEN t975_at", (">", "<"))
    at(SQL, "CASE WHEN n >= 2 THEN t975_at", "CASE WHEN n >= 1 THEN t975_at", "CASE WHEN n >= 3 THEN t975_at")
    compare(SQL, "WHEN n ", "<", " 2 THEN CASE WHEN kind", ("<=", ">="))
    at(SQL, "WHEN n < 2 THEN CASE WHEN kind", "WHEN n < 1 THEN CASE WHEN kind", "WHEN n < 3 THEN CASE WHEN kind")
    compare(SQL, "WHEN n ", "<", " 2 THEN 'inf'", ("<=", ">="))
    at(SQL, "WHEN n < 2 THEN 'inf'", "WHEN n < 1 THEN 'inf'", "WHEN n < 3 THEN 'inf'")
    compare(SQL, "lambda pr: pr ", "<=", " hypergeom_p", ("<", ">"))

    # The objective.
    constant(OBJECTIVE, "ALPHA", "0.05", "0.04", "0.06")
    constant(OBJECTIVE, "PRIMARY_BOUND", "1.00", "0.99", "1.01")
    constant(OBJECTIVE, "WIRE_BOUND", "1.02", "1.01", "1.03")
    constant(OBJECTIVE, "BOOTSTRAP", "10000", "9000", "11000")
    constant(OBJECTIVE, "BOOTSTRAP_SEED", "20261204", "20261203", "20261205")
    at(OBJECTIVE, "math.ceil(0.025 * reps)", "math.ceil(0.024 * reps)", "math.ceil(0.026 * reps)")
    at(OBJECTIVE, "math.ceil(0.975 * reps)", "math.ceil(0.974 * reps)", "math.ceil(0.976 * reps)")
    compare(OBJECTIVE, "hi is not None and hi ", "<", " PRIMARY_BOUND", ("<=", ">="))
    compare(OBJECTIVE, "PRIMARY_BOUND and collapse_p ", ">=", " ALPHA", (">", "<"))
    compare(OBJECTIVE, "if ps[i] ", ">", " alpha / (m - rank)", (">=", "<="))
    # Holm's families, a break rule and metric each (an unjudged break
    # apart from a collapsed one), and a break whose test isn't known (an
    # unjudged one) at p 0, counted.
    at(OBJECTIVE, 'families.setdefault((b["kind"], b["metric"]), [])', 'families.setdefault(b["metric"], [])')
    at(OBJECTIVE, "return 0.0 if t is None else", "return 1.0 if t is None else")
    compare(OBJECTIVE, "data.wire ", "<=", " WIRE_BOUND", ("<", ">"))
    compare(OBJECTIVE, "b is not None and a ", ">", " 0 and b > 0", (">=", "<="))
    compare(OBJECTIVE, "and a > 0 and b ", ">", " 0\n", (">=", "<="))
    compare(OBJECTIVE, "if v ", "<", " feasibility.THRESHOLD", ("<=", ">="))
    # A pair without a verdict: missing from the primary, in no stratum,
    # and its unjudged break the collapsed item's.
    at(OBJECTIVE, " or s in blind", "")
    at(OBJECTIVE, " and None not in ab", "")
    constant(OBJECTIVE, "COLLAPSE_KINDS", '("collapsed", "unjudged")', '("collapsed",)')
    constant(FEASIBILITY, "THRESHOLD", "1.0", "0.99", "1.01")
    return out


# The mutants no input tells from the code, by label, and why.
GRID = ("every lag the verdict reads is a sketch quantile, on the sketch's grid, which LAG_HIGH_MS (4250) and "
        "LAG_SLOPE_FLOOR_MS (1250) are not on")
EQUIVALENT = {
    "verdict.py: TREES_SMOOTH 3 -> 2": "the verdict reads it only as TREES_SMOOTH // 2, 1 for 2 and 3 alike",
    "verdict.py: x is not None and x < DELIVERY_SHARE -> x is not None and x <= DELIVERY_SHARE":
        "each second's delivery is a sketch median, on the sketch's grid (steps of 1/256 under 1), which "
        "DELIVERY_SHARE (0.95) is not on",
    "verdict.py: x is not None and x > LAG_HIGH_MS -> x is not None and x >= LAG_HIGH_MS": GRID,
    "verdict.py: lag[k] > LAG_SLOPE_FLOOR_MS -> lag[k] >= LAG_SLOPE_FLOOR_MS": GRID,
    "scoring.sql: FROM c WHERE kb > ka AND p < 0.05 -> FROM c WHERE kb >= ka AND p < 0.05":
        "where kb = ka the Fisher p is 1",
    "scoring.sql: FROM c WHERE kb > ka AND p < 0.05 -> FROM c WHERE kb > ka AND p <= 0.05":
        "no count of collapsed runs gives a Fisher p of 0.05 exactly (none of n up to 32, both sides' counts)",
    "scoring.sql: ELSE (lo_ > 0 OR hi_ < 0) -> ELSE (lo_ >= 0 OR hi_ < 0)":
        "an interval whose lo is 0 has a mean of 0 or more: its mark is never '-', the one mark that breaks",
    "scoring.sql: x_ > 1 ELSE x_ > 0 END) -> x_ > 1 ELSE x_ >= 0 END)":
        "a difference of 0 is within any tie, marked ' ' before the direction is read",
    "scoring.sql: CASE WHEN n >= 2 THEN t975_at -> CASE WHEN n >= 1 THEN t975_at":
        "with one pair lo and hi are set without the half-width",
    "scoring.sql: lambda pr: pr <= hypergeom_p -> lambda pr: pr < hypergeom_p":
        "the bound is the seen split's probability times 1 + 1e-9: the seen split is under it, and no split's "
        "probability is the bound itself",
}


def copy_tree(dst):
    """objective.TREES copied into `dst`, their caches left out."""
    for rel in objective.TREES:
        src, to = ROOT / rel, dst / rel
        to.parent.mkdir(parents=True, exist_ok=True)
        if src.is_dir():
            shutil.copytree(src, to, ignore=shutil.ignore_patterns("__pycache__", ".pytest_cache"))
        else:
            shutil.copy2(src, to)


JUDGE = """
import json, sys
sys.path.insert(0, sys.argv[1] + "/hack/controller-bench")
import objective
print(json.dumps(objective.reference(), sort_keys=True))
"""


def judge(copy):
    """The reference's judgements in `copy` (text), or None where judging
    fails, with its output. Its cache root is one that doesn't exist (in
    the copy, which no git checkout holds), so DuckDB spills nowhere."""
    env = dict(os.environ, PYTHONDONTWRITEBYTECODE="1", SIM_DB_ROOT=str(copy / "no-sim-db"))
    got = subprocess.run([sys.executable, "-c", JUDGE, str(copy)], cwd=copy, env=env, capture_output=True,
                         text=True, timeout=600)
    return (got.stdout, None) if got.returncode == 0 else (None, (got.stderr or got.stdout).strip()[-3000:])


def part(text):
    """`--part`'s I/N as (I, N), 1 <= I <= N."""
    try:
        i, n = map(int, text.split("/"))
    except ValueError:
        raise argparse.ArgumentTypeError(f"{text}: I/N") from None
    if not 1 <= i <= n:
        raise argparse.ArgumentTypeError(f"{text}: I from 1 to N")
    return i, n


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) - 2))
    ap.add_argument("--only", help="the mutants whose label holds TEXT")
    ap.add_argument("--part", type=part, default=(1, 1), metavar="I/N", help="every Nth of them from the Ith")
    args = ap.parse_args(argv)
    todo = [m for m in mutants() if not args.only or args.only in m[0]][args.part[0] - 1::args.part[1]]
    for label, path, old, _ in todo:
        n = (ROOT / path).read_text().count(old)
        if n != 1:
            sys.exit(f"{label}: {old!r} occurs {n} times in {path}")
    with tempfile.TemporaryDirectory(prefix="mutate-reference-") as tmp:
        copies = queue.Queue()
        for i in range(args.jobs):
            copy_tree(Path(tmp) / str(i))
            copies.put(Path(tmp) / str(i))
        base, err = judge(Path(tmp) / "0")
        if base is None:
            sys.exit(f"the unmutated copy doesn't judge the fixture: {err}")
        if json.loads(base) != objective.reference():
            sys.exit("the unmutated copy judges the fixture otherwise than the checkout: objective.TREES lacks a "
                     "file the judgement path reads")

        def run(m):
            label, path, old, new = m
            copy = copies.get()
            try:
                f = copy / path
                text = f.read_text()
                f.write_text(text.replace(old, new))
                try:
                    got, err = judge(copy)
                finally:
                    f.write_text(text)
            finally:
                copies.put(copy)
            return label, ("crashed" if got is None else "killed" if got != base else "survived"), err

        results = []
        with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
            for label, how, err in pool.map(run, todo):
                results.append((label, how))
                print(f"{how:9} {label}" + (f"\n          {err.splitlines()[-1]}" if err else ""), flush=True)
    killed = sum(1 for _, how in results if how != "survived")
    print(f"\n{killed} of {len(results)} mutants killed ({sum(1 for _, h in results if h == 'crashed')} by a crash)")
    bad = []
    for label, how in results:
        if how == "survived":
            print(f"survived: {label}: " + EQUIVALENT.get(label, "NOT EQUIVALENT: the fixture lacks a case"))
            if label not in EQUIVALENT:
                bad.append(label)
        elif label in EQUIVALENT:
            print(f"killed, though listed equivalent: {label}")
            bad.append(label)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
