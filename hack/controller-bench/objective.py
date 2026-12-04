# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The controller program's frozen objective: whether an arm beats the base
on a use's cells and seeds. Its source is pinned by the ledger's header
(pins, freeze in ledger.py) beside SPEC_SHA and the scoring macros' and
metrics' files, so a use refuses once any of them changes.

Over sides as simlab.scoring takes them ({(cell, seed): (k, src)}, the
base's and the arm's, paired by cell and seed):

  gather(cells, base, arm, title=None) -> Data
                 what the objective reads of the catalog: arm_score's
                 breaks, collapses and wire, each pair's lag p99 and the
                 guardrails' effects (simlab.scoring)
  judge(data, split, infeasible=()) -> Judgement
                 the objective over Data, pure
  score(cells, base, arm, split, infeasible=(), title=None) -> (Judgement, Data)
                 judge(gather(...)), and what it judged

# The gate

An arm passes when every gate item passes:

- primary: the geometric mean over the feasible cells (those not in
  `infeasible`) of each cell's lag p99 ratio, arm over base (the geometric
  mean over its paired seeds of b/a, as effects_of takes a ratio: pairs
  with both values above 0), with a 95 % percentile interval from a paired
  bootstrap: BOOTSTRAP resamplings, each of every cell's pairs with
  replacement within the cell, the RNG seeded BOOTSTRAP_SEED. It passes
  when the interval's upper bound is under PRIMARY_BOUND and the feasible
  cells' collapsed runs, pooled, don't rise: the one-sided exact test,
  stratified by cell (each cell's arm collapses hypergeometric on its
  margins, as fisher_strata_p's strata, their sum's upper tail), has a p of
  ALPHA or more.
- collapsed, and each of suite.GUARDRAILS: arm_score's breaks, its rules
  unchanged (scoring.sql's arm_cells_of, ranked by lag): more collapsed
  runs with a Fisher p under 0.05; delivery marked worse; a guard 'lo'
  metric's ratio interval past GUARD_RATIO in a cell the base never
  collapsed; defector_gain's under 1. Every cell counts here, feasible or
  not. In VALIDATION and TEST (HELD) a break counts only where it
  survives Holm's step-down at ALPHA across the split's cells, a family
  each break rule and metric: each break's p is its own test's (the
  collapse test's Fisher p; a t-interval's, two-sided, or for the one-sided
  rules twice the one-sided p, so that a break is a p under ALPHA), and
  every cell without the break stands in its family at p 1.
- wire/useful: arm_score's geometric mean over cells of the wire per useful
  byte ratio is at most WIRE_BOUND.
"""

import dataclasses
import hashlib
import math
import random
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
if str(ROOT / "hack") not in sys.path:
    sys.path.append(str(ROOT / "hack"))
from simlab import catalog, scoring  # noqa: E402
from simlab import suite as lab  # noqa: E402

ALPHA = 0.05
PRIMARY_BOUND = 1.00
WIRE_BOUND = 1.02
BOOTSTRAP = 10000
BOOTSTRAP_SEED = 20261204
HELD = ("validation", "test")
# The files the ledger's header pins beside the spec.
PINNED = {"objective": Path(__file__).resolve(), "scoring.sql": ROOT / "hack" / "simlab" / "sql" / "scoring.sql",
          "metrics.toml": ROOT / "crates" / "strims-wan" / "metrics.toml"}


def file_sha(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def pins(spec_sha, paths=None):
    """What a use is judged by, which the ledger's header freezes: this
    file's sha256, the spec's SPEC_SHA (`spec_sha`, the one its constants
    give), scoring.sql's and metrics.toml's sha256s, and GUARD_RATIO, which
    the macros take from suite.py."""
    paths = paths or PINNED
    return {"objective_sha256": file_sha(paths["objective"]), "spec_sha": spec_sha,
            "scoring_sql_sha256": file_sha(paths["scoring.sql"]),
            "metrics_toml_sha256": file_sha(paths["metrics.toml"]), "guard_ratio": lab.GUARD_RATIO}


# --- statistics ----------------------------------------------------------------


def bootstrap(groups, reps=BOOTSTRAP, seed=BOOTSTRAP_SEED):
    """(point, lo, hi) of exp of the mean over `groups` (lists of ln ratios,
    each in seed order) of each group's mean: the point over the groups as
    they are, and the 2.5 % and 97.5 % nearest-rank percentiles of `reps`
    resamplings, each of every group's values with replacement within the
    group, by an RNG seeded `seed`. (None, None, None) for no group."""
    groups = [list(g) for g in groups if g]
    if not groups:
        return None, None, None
    point = math.exp(sum(sum(g) / len(g) for g in groups) / len(groups))
    rng = random.Random(seed)
    stats = sorted(sum(sum(rng.choices(g, k=len(g))) / len(g) for g in groups) / len(groups) for _ in range(reps))
    return point, math.exp(stats[math.ceil(0.025 * reps) - 1]), math.exp(stats[math.ceil(0.975 * reps) - 1])


def rise_p(strata):
    """The one-sided exact p that the arm's collapsed runs rise: `strata`
    (ka, kb, n) a cell each, the base's ka and the arm's kb of n paired
    runs. Conditional on each stratum's margins the arm's count is
    hypergeometric, their sum the convolution of theirs; the p is the sum's
    upper tail from the arm's total. 1 for no collapse."""
    dist, low, seen = [1.0], 0, 0
    for ka, kb, n in strata:
        k = ka + kb
        if not n or not k:
            continue
        lo, hi = max(0, k - n), min(k, n)
        whole = math.comb(2 * n, k)
        pm = [math.comb(n, x) * math.comb(n, k - x) / whole for x in range(lo, hi + 1)]
        out = [0.0] * (len(dist) + len(pm) - 1)
        for i, p in enumerate(dist):
            for j, q in enumerate(pm):
                out[i + j] += p * q
        dist, low, seen = out, low + lo, seen + kb
    return min(1.0, math.fsum(dist[seen - low:]))


def holm(ps, m, alpha=ALPHA):
    """Which of `ps` Holm's step-down rejects at `alpha` among `m`
    hypotheses (the others not rejected, as if at p 1): a bool each, in
    ps's order."""
    if len(ps) > m:
        raise ValueError(f"{len(ps)} p values of {m} hypotheses")
    out = [False] * len(ps)
    for rank, i in enumerate(sorted(range(len(ps)), key=lambda i: ps[i])):
        if ps[i] > alpha / (m - rank):
            break
        out[i] = True
    return out


def t975_at(df):
    """Student's t at 97.5 % at `df` degrees of freedom, as scoring.sql's
    t975_at takes it."""
    table = catalog.t975()
    if df in table:
        return table[df]
    z, g = catalog.t975_expansion()
    return z + sum(c / df ** i for i, c in enumerate(g, 1))


def upper_t(t, df):
    """P(T > t) for Student's T at `df` degrees of freedom."""
    if math.isnan(t):
        return 1.0
    if math.isinf(t):
        return 0.0 if t > 0 else 1.0
    tail = 0.5 * catalog.incomplete_beta(df / 2, 0.5, df / (df + t * t))
    return tail if t >= 0 else 1 - tail


def effect_t(e, at=0.0):
    """An effect's (effects_of's) t statistic against `at` (ln of a ratio,
    or a difference), from its 95 % t-interval; None where it has none."""
    n = e.get("n") or 0
    if n < 2 or e.get("effect") is None or e.get("lo") is None or e.get("hi") is None:
        return None
    if e["kind"] == "ratio":
        if e["effect"] <= 0 or e["lo"] <= 0:
            return None
        mean, half = math.log(e["effect"]), (math.log(e["hi"]) - math.log(e["lo"])) / 2
    else:
        mean, half = e["effect"], (e["hi"] - e["lo"]) / 2
    if not half > 0:
        return math.copysign(math.inf, mean - at) if mean != at else 0.0
    return (mean - at) * t975_at(n - 1) / half


def break_p(b, data, guard_ratio):
    """A break's (arm_cells_of's) p, on the scale where it broke under
    ALPHA: the collapse test's Fisher p, a 'worse' metric's two-sided t p,
    twice a one-sided rule's p. 0, so that it counts, where its test isn't
    known."""
    if b["kind"] == "collapsed":
        return data.collapses[b["cell"]][3]
    e = data.effects.get((b["cell"], b["metric"]))
    t = None
    if e is not None and b["kind"] == "worse":
        t = effect_t(e)
        t = None if t is None else abs(t)
    elif e is not None and b["kind"] == "guard":
        t = effect_t(e, math.log(guard_ratio))
    elif e is not None and b["kind"] == "below_one":
        t = effect_t(e)
        t = None if t is None else -t
    return 0.0 if t is None else min(1.0, 2 * upper_t(t, e["n"] - 1))


# --- the objective ---------------------------------------------------------------


@dataclasses.dataclass
class Data:
    """What the objective reads of a base and an arm: the use's cells (names,
    in order); each cell's paired lag p99s, [(seed, base's, arm's)]; each
    cell both ran's collapses, (ka, kb, n, Fisher p); arm_score's breaks
    (arm_cells_of's dicts) and wire; the guardrails' effects by (cell,
    metric), effects_of's rows; and the ArmScore itself (None in a
    fixture), whose text a DEV view shows."""
    cells: list
    lag: dict
    collapses: dict
    breaks: list
    effects: dict
    wire: float = None
    arm_score: object = None

    def json(self):
        return scoring.plain({
            "cells": self.cells, "lag": {c: [list(p) for p in v] for c, v in self.lag.items()},
            "collapses": {c: dict(zip(("ka", "kb", "n", "p"), v)) for c, v in self.collapses.items()},
            "breaks": self.breaks, "effects": list(self.effects.values()), "wire": self.wire})


@dataclasses.dataclass
class Judgement:
    """An arm against the base: its split; the primary ({ratio, lo, hi,
    cells, collapsed, base_collapsed, collapse_p, passed}); every break,
    with its p and whether it counts; the wire ratio; and the gate items
    [(name, passed)], in order."""
    split: str
    primary: dict
    breaks: list
    wire: float
    items: list

    @property
    def passed(self):
        return all(ok for _, ok in self.items)

    def json(self):
        return scoring.plain({"split": self.split, "passed": self.passed, "primary": self.primary,
                              "breaks": self.breaks, "wire": self.wire, "items": [list(i) for i in self.items]})


def judge(data, split, infeasible=(), guardrails=None, guard_ratio=None):
    """The objective over `data` in `split` (the module's docs);
    `infeasible` the cells that leave the primary."""
    guardrails = lab.GUARDRAILS if guardrails is None else guardrails
    guard_ratio = lab.GUARD_RATIO if guard_ratio is None else guard_ratio
    out = set(infeasible)
    feasible = [c for c in data.cells if c not in out]
    groups = [[math.log(b / a) for _, a, b in sorted(data.lag.get(c, ()))
               if a is not None and b is not None and a > 0 and b > 0] for c in feasible]
    point, lo, hi = bootstrap(groups)
    strata = [data.collapses[c][:3] for c in feasible if c in data.collapses]
    collapse_p = rise_p(strata)
    primary = {"ratio": point, "lo": lo, "hi": hi, "cells": sum(1 for g in groups if g),
               "collapsed": sum(s[1] for s in strata), "base_collapsed": sum(s[0] for s in strata),
               "collapse_p": collapse_p,
               "passed": hi is not None and hi < PRIMARY_BOUND and collapse_p >= ALPHA}

    breaks = [{**b, "p": break_p(b, data, guard_ratio), "counted": True} for b in data.breaks]
    if split in HELD:
        families = {}
        for b in breaks:
            families.setdefault((b["kind"], b["metric"]), []).append(b)
        for family in families.values():
            for b, ok in zip(family, holm([b["p"] for b in family], len(data.cells))):
                b["counted"] = ok
    wire_ok = data.wire is not None and data.wire <= WIRE_BOUND

    def clear(item):
        return not any(b["counted"] and (b["kind"] == "collapsed" if item == "collapsed" else
                                         b["kind"] != "collapsed" and b["metric"] == item) for b in breaks)

    names = ["collapsed", *guardrails]
    names += sorted({b["metric"] for b in breaks if b["kind"] != "collapsed"} - set(names))
    items = [("primary", primary["passed"]), *((n, clear(n)) for n in names), ("wire/useful", wire_ok)]
    return Judgement(split, primary, breaks, data.wire, items)


# --- the catalog's side ------------------------------------------------------------


def gather(cells, base, arm, title=None):
    """What judge reads of the catalog, side `arm` against side `base` over
    `cells` ({name, why}): arm_score (simlab.scoring, titled `title`), and
    in the same session's terms each pair's lag p99 (pairs_of) and the
    guardrails' effects (effects_of)."""
    sc = scoring.arm_score(cells, base, arm, title or "arm against base")
    cl, ab = scoring.cell_list(cells), "(SELECT s FROM side_a), (SELECT s FROM side_b)"
    got = scoring.query(scoring.sides_sql(side_a=base, side_b=arm) + f"""
SELECT (SELECT list({{'cell': cell, 'seed': seed, 'a': a_value, 'b': b_value}} ORDER BY cell, seed)
        FROM pairs_of({ab}) WHERE metric = 'lag_p99_ms' AND list_contains({cl}, cell)) AS lag,
       (SELECT list({{'cell': e.cell, 'metric': e.metric, 'kind': e.kind, 'guard': m.guard, 'effect': e.effect,
                     'lo': e.lo, 'hi': e.hi, 'n': e.n, 'mark': e.mark}} ORDER BY e.cell_ord, e.ord)
        FROM effects_of({cl}, {ab}) e JOIN metric_defs m ON m.name = e.metric
        WHERE m.guard IS NOT NULL) AS effects;""")[0]
    lag = {}
    for r in got["lag"] or []:
        lag.setdefault(r["cell"], []).append((r["seed"], number(r["a"]), number(r["b"])))
    effects = {(e["cell"], e["metric"]): {**e, **{k: number(e[k]) for k in ("effect", "lo", "hi")}}
               for e in got["effects"] or []}
    collapses = {c["cell"]: (c["ka"], c["kb"], c["n"], number(c["p"])) for c in sc.cells}
    breaks = [{**b, "x": number(b.get("x"))} for b in sc.breaks]
    return Data([c["name"] for c in cells], lag, collapses, breaks, effects, number(sc.wire), sc)


def number(x):
    """A value of the catalog's JSON as a float: its non-finite floats come
    as text ("NaN", "Infinity", "-Infinity"); None stays None."""
    if x is None or isinstance(x, (int, float)):
        return x
    return float(x)


def score(cells, base, arm, split, infeasible=(), title=None):
    """Side `arm` against side `base` over `cells` in `split`: (its
    Judgement, the Data it judged)."""
    data = gather(cells, base, arm, title)
    return judge(data, split, infeasible), data
