# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The controller program's frozen objective: whether an arm beats the base
on a use's cells and seeds. The ledger's header pins its source, the
bench's other code (spec, feasibility, ledger, view, runner, bench) and
its reference fixture, SPEC_SHA, every constant the verdict reads by its
value (`constants`), and the lab's scoring code and files (simlab's
scoring, catalog, semantic and verdict modules, scoring.sql,
metrics.toml), and the collapse verdict's inputs (simlab's vocab and
sketch modules, and vocab.toml, whose start anchor's horizon is
verdict.STARTUP_SECS), each by its sha256; and every tree and file the
judgement path reads or imports (TREES: the bench's, simlab's, sim-db's
and meter-corpus's trees, strims-wan's fields, metrics and vocab
documents) by its git object id as the working tree has it (git_id), and
the libraries it imports (LIBS) by their versions: PINNED, `pins`, freeze
in ledger.py. It records the
reference fixture's judgements too (`reference`). A use refuses once any
pin changes, until a rebaseline (ledger.py) takes a file's change: never
the spec's or a constant's, and only where the reference is judged as
the header recorded.

Over sides as simlab.scoring takes them ({(cell, seed): (k, src)}, the
base's and the arm's, paired by cell and seed):

  gather(cells, base, arm, title=None, seeds=None, collapse_rule=None) -> Data
                 what the objective reads of the catalog: arm_score's
                 breaks, collapses and wire, each pair's lag p99 and
                 collapses, the guardrails' effects (simlab.scoring), and
                 what the base's runs of media cells sent
  pair_margins(cells, output, infeasible=()) -> {cell: {seed: margin}}
                 each pair's margin at its seed, from that output
  judge(data, split, infeasible=(), novel=None) -> Judgement
                 the objective over Data, pure
  score(cells, base, arm, split, infeasible=(), title=None, seeds=None, novel=None,
        collapse_rule=None) -> (Judgement, Data)
                 judge(gather(...)) with its pairs' margins, and what it
                 judged
  reference(path=REFERENCE) -> {name: {judgement, waivers}}
                 the reference fixture's judgements under this code

# The gate

An arm passes when every gate item passes:

- primary: the geometric mean over the feasible cells (those not in
  `infeasible`) of each cell's lag p99 ratio, arm over base (the geometric
  mean over its feasible paired seeds of b/a, as effects_of takes a ratio:
  pairs with both values above 0), with a 95 % percentile interval from a
  paired bootstrap: BOOTSTRAP resamplings, each of every cell's pairs with
  replacement within the cell, the RNG seeded BOOTSTRAP_SEED. A pair is
  feasible unless its own margin (Data.margins: feasibility.margin over the
  stream the base's run at that seed sent, a media cell's, which no
  controller changes) is under feasibility.THRESHOLD: such a pair leaves the
  primary in both arms. It passes when the interval's upper bound is under
  PRIMARY_BOUND, the feasible pairs' collapsed runs, pooled, don't rise
  (the one-sided exact test, stratified by cell: each cell's arm collapses
  hypergeometric on its margins, as fisher_strata_p's strata, their sum's
  upper tail, has a p of ALPHA or more), and no pair is missing: every
  feasible cell has its collapses and, at every seed of the use
  (Data.seeds) but its infeasible pairs', a lag p99 above 0 and a verdict
  on both sides. A pair missing never leaves the primary unseen, and a pair
  without a verdict is in no count of collapses (collapse_test_of's), never
  a run that didn't collapse.
- collapsed, and each of suite.GUARDRAILS: arm_score's breaks, its rules
  unchanged (scoring.sql's arm_cells_of, ranked by lag): more collapsed
  runs with a Fisher p under 0.05, or seeds whose run on a side has no
  verdict (unjudged: COLLAPSE_KINDS, the collapsed item's both); delivery
  marked worse; a guard 'lo' metric's ratio interval past GUARD_RATIO in a
  cell the base never collapsed; defector_gain's under 1, but in a cell
  where both arms' median dishonest lag p99 is at SATURATED_WINDOWS (1.5)
  live windows or past them (the dishonest hosts saturated), which waives
  it (defector_saturated, no break). Every cell and pair counts here,
  feasible or not. In VALIDATION and TEST (HELD) a break counts only where
  it survives Holm's step-down at ALPHA across the split's cells, a family
  each break rule and metric (an unjudged break's apart from a collapsed
  one's): each break's p is its own test's (the collapse test's Fisher p;
  a t-interval's, two-sided, or for the one-sided rules twice the
  one-sided p, so that a break is a p under ALPHA), and every cell without
  the break stands in its family at p 1. An unjudged break has no test,
  its p is 0 (break_p), so it always counts.
- wire/useful: arm_score's geometric mean over cells of the wire per useful
  byte ratio is at most WIRE_BOUND.

Beside the gate, a VALIDATION or TEST use's judgement gives the primary
over its novel cells alone (`novel`: the feasible cells whose shape no DEV
cell has, spec.py), which gates nothing.

Whether a run collapsed is one rule's for every count above (the
primary's pooled collapses, the collapsed item's breaks, "the base never
collapsed"): `collapse_rule`, simlab.scoring's VERDICT (the verdict's) or
OUTCOME (delivery and lag alone, scoring.sql's outcome_collapsed_of),
which a use whose arms run different swarm controllers is judged by
(ledger.collapse_rule), every arm's runs alike; None leaves it to the
sides' jobs' settings (scoring.sql's collapse_rule_of).
"""

import dataclasses
import hashlib
import importlib.metadata
import json
import math
import os
import random
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
for _p in (HERE, ROOT / "hack"):
    if str(_p) not in sys.path:
        sys.path.append(str(_p))
import feasibility  # noqa: E402
from simlab import catalog, scoring, store_host, verdict  # noqa: E402
from simlab import suite as lab  # noqa: E402

ALPHA = 0.05
PRIMARY_BOUND = 1.00
WIRE_BOUND = 1.02
BOOTSTRAP = 10000
BOOTSTRAP_SEED = 20261204
HELD = ("validation", "test")
# The break kinds (arm_cells_of's) the gate's collapsed item reads: more
# collapsed runs, and seeds whose run on a side has no verdict, whose
# collapses no count holds.
COLLAPSE_KINDS = ("collapsed", "unjudged")
# The reference fixture: made-up runs of arms over cells and seeds, and
# judgements of them, which every ledger header records (`reference`); and
# its pin's name.
REFERENCE = HERE / "tests" / "testdata" / "reference.json"
REFERENCE_PIN = "hack/controller-bench/tests/testdata/reference.json"
# The files the ledger's header pins beside the spec, by their path from
# the checkout's root: the bench's code and its reference fixture, and what
# the lab scores and judges with.
LAB = ROOT / "hack" / "simlab"
# The trees and files the judgement path reads, its imports and its reads
# (the bench's code and fixture, the lab's code, SQL and the catalog's
# loaders, the corpus's cell specs spec.py imports, and the strims-wan
# documents the lab reads): tests/test_bench.py's JudgementPathTest
# derives them, and each is pinned as `git:<path>` by its git object id as
# the working tree has it (git_id), so a change to any file in one moves
# its pin.
TREES = ("hack/controller-bench", "hack/simlab", "hack/sim-db", "hack/meter-corpus", "crates/strims-wan/fields.toml",
         "crates/strims-wan/metrics.toml", "crates/strims-wan/vocab.toml")
# The libraries beyond Python's own it imports, each pinned as `lib:<name>`
# by its installed version.
LIBS = ("duckdb",)
PINNED = {
    **{f"hack/controller-bench/{n}": HERE / n
       for n in ("objective.py", "spec.py", "feasibility.py", "ledger.py", "view.py", "runner.py", "bench.py")},
    REFERENCE_PIN: REFERENCE,
    **{f"hack/simlab/{n}": LAB / n
       for n in ("scoring.py", "catalog.py", "semantic.py", "verdict.py", "vocab.py", "sketch.py")},
    "hack/simlab/sql/scoring.sql": LAB / "sql" / "scoring.sql",
    **{f"crates/strims-wan/{n}": ROOT / "crates" / "strims-wan" / n for n in ("metrics.toml", "vocab.toml")},
    **{f"git:{p}": ROOT / p for p in TREES},
}


def file_sha(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def git_out(cwd, *args, binary=False):
    """git's output in `cwd` (stripped text, or bytes); None where it fails."""
    got = subprocess.run(["git", "-C", str(cwd), *args], capture_output=True)
    if got.returncode:
        return None
    return got.stdout if binary else got.stdout.decode().strip()


def git_id(path):
    """The git object id of file or directory `path` as the working tree
    has it, in its repository's object format: a file's blob's, a
    directory's tree's of the files under it that git tracks or doesn't
    ignore (`ls-files --cached --others --exclude-standard`), each as it is
    on disk (its bytes, its executable bit, a link's target): the id `git
    add` and `git write-tree` would give it, HEAD's own (`git rev-parse
    HEAD:<path>`) where it is HEAD's."""
    path = Path(path).absolute()
    top = git_out(path if path.is_dir() else path.parent, "rev-parse", "--show-toplevel")
    if top is None:
        raise ValueError(f"{path} isn't in a git checkout")
    algo = git_out(top, "rev-parse", "--show-object-format") or "sha1"

    def obj(kind, data):
        return hashlib.new(algo, b"%s %d\0" % (kind, len(data)) + data).hexdigest()

    def blob(p):
        st = os.lstat(p)
        if stat.S_ISLNK(st.st_mode):
            return "120000", obj(b"blob", os.fsencode(os.readlink(p)))
        return ("100755" if st.st_mode & stat.S_IXUSR else "100644"), obj(b"blob", Path(p).read_bytes())

    if not path.is_dir():
        return blob(path)[1]
    rel = path.relative_to(top)
    listed = git_out(top, "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", str(rel),
                     binary=True)
    if listed is None:
        raise ValueError(f"git lists no files of {path}")
    tree = {}
    for name in sorted({n for n in listed.decode().split("\0") if n}):
        p = Path(top) / name
        if not os.path.lexists(p):
            continue
        node = tree
        *dirs, leaf = Path(name).relative_to(rel).parts
        for d in dirs:
            node = node.setdefault(d, {})
        node[leaf] = blob(p)

    def tree_id(node):
        entries = sorted(node.items(), key=lambda kv: kv[0].encode() + (b"/" if isinstance(kv[1], dict) else b""))
        data = b""
        for name, v in entries:
            mode, oid = ("40000", tree_id(v)) if isinstance(v, dict) else v
            data += f"{mode} {name}".encode() + b"\0" + bytes.fromhex(oid)
        return obj(b"tree", data)

    return tree_id(tree)


def lib_versions():
    """{`lib:<name>`: its installed version} of LIBS."""
    return {f"lib:{n}": importlib.metadata.version(n) for n in LIBS}


def constants():
    """Every constant the verdict reads, by its pin's name, as JSON keeps
    it: suite.py's GUARD_RATIO, SATURATED_WINDOWS and GUARDRAILS (its guard
    metrics and their rules, in order: the gate's items), this module's
    ALPHA, PRIMARY_BOUND, WIRE_BOUND, BOOTSTRAP, BOOTSTRAP_SEED and HELD,
    and feasibility.THRESHOLD."""
    return {"guard_ratio": lab.GUARD_RATIO, "saturated_windows": lab.SATURATED_WINDOWS,
            "guardrails": [[m, g] for m, g in lab.GUARDRAILS.items()], "alpha": ALPHA,
            "primary_bound": PRIMARY_BOUND, "wire_bound": WIRE_BOUND, "bootstrap": BOOTSTRAP,
            "bootstrap_seed": BOOTSTRAP_SEED, "held": list(HELD), "threshold": feasibility.THRESHOLD}


def pins(spec_sha, paths=None):
    """What a use is judged by, which the ledger's header freezes: the
    spec's SPEC_SHA (`spec_sha`, the one its constants give), each
    constant the verdict reads (`constants`), by its value, each of
    PINNED's (`paths`) by its name: a file's sha256, a `git:` tree's or
    file's git_id, and each of LIBS' version."""
    paths = PINNED if paths is None else paths
    return {"spec_sha": spec_sha, **constants(), **lib_versions(),
            **{name: git_id(path) if name.startswith("git:") else file_sha(path) for name, path in paths.items()}}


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
    known (an unjudged break's: seeds without a verdict are no test's)."""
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
    metric), effects_of's rows; the ArmScore itself (None in a fixture),
    whose text a DEV view shows; the use's seeds, each of which every cell
    owes a pair (None: every seed of `lag`); each pair's collapses, {cell:
    {seed: (base's, arm's)}}, None for a run without a verdict; what the
    base's run of each pair of a media cell sent, {cell: {seed: (its
    seconds' written, its sent_kbit, its stream_per_media)}}; and those
    pairs' margins, {cell: {seed: margin}} (pair_margins')."""
    cells: list
    lag: dict
    collapses: dict
    breaks: list
    effects: dict
    wire: float = None
    arm_score: object = None
    seeds: list = None
    fell: dict = dataclasses.field(default_factory=dict)
    output: dict = dataclasses.field(default_factory=dict)
    margins: dict = dataclasses.field(default_factory=dict)

    def json(self):
        return scoring.plain({
            "cells": self.cells, "seeds": self.seeds, "lag": {c: [list(p) for p in v] for c, v in self.lag.items()},
            "collapses": {c: dict(zip(("ka", "kb", "n", "p"), v)) for c, v in self.collapses.items()},
            "breaks": self.breaks, "effects": list(self.effects.values()), "wire": self.wire,
            "margins": {c: {str(s): v for s, v in m.items()} for c, m in self.margins.items()}})


@dataclasses.dataclass
class Judgement:
    """An arm against the base: its split; the primary ({ratio, lo, hi,
    cells, missing, collapsed, base_collapsed, collapse_p, passed}); every
    break, with its p and whether it counts; the wire ratio; the gate items
    [(name, passed)], in order; and in VALIDATION and TEST the primary
    over the novel cells alone (`novel`, gating nothing)."""
    split: str
    primary: dict
    breaks: list
    wire: float
    items: list
    novel: dict = None

    @property
    def passed(self):
        return all(ok for _, ok in self.items)

    def json(self):
        return scoring.plain({"split": self.split, "passed": self.passed, "primary": self.primary,
                              "novel": self.novel, "breaks": self.breaks, "wire": self.wire,
                              "items": [list(i) for i in self.items]})


def usable(a, b):
    """Whether a pair's lag p99s give a ratio: both above 0."""
    return a is not None and b is not None and a > 0 and b > 0


def dropped(data, c):
    """The seeds of cell `c` whose pair is infeasible: its margin under
    feasibility.THRESHOLD."""
    return {s for s, v in data.margins.get(c, {}).items() if v < feasibility.THRESHOLD}


def unjudged(data, c):
    """The seeds of cell `c` whose pair lacks a verdict on a side (Data.fell's
    None)."""
    return {s for s, ab in data.fell.get(c, {}).items() if None in ab}


def strata(data, c, out):
    """Cell `c`'s collapses (ka, kb, n) over its pairs but those of seeds
    `out`: arm_score's, or with any out its pairs' (Data.fell) that have
    both verdicts, as arm_score counts them."""
    if not out:
        return data.collapses[c][:3]
    kept = [ab for s, ab in data.fell.get(c, {}).items() if s not in out and None not in ab]
    return sum(1 for a, _ in kept if a), sum(1 for _, b in kept if b), len(kept)


def primary_of(data, cells, seeds):
    """The primary over `cells` (feasible ones) at `seeds`, each cell's
    infeasible pairs left out (dropped): the module's docs. `missing`
    counts each seed of a cell's feasible pairs without a usable pair or
    without both verdicts, and every one of a cell without its collapses;
    `dropped` the pairs left out."""
    groups, missing, out, strata_of = [], 0, 0, []
    for c in cells:
        drop = dropped(data, c) & set(seeds)
        kept = [s for s in seeds if s not in drop]
        pairs = {s: (a, b) for s, a, b in data.lag.get(c, ())}
        groups.append([math.log(pairs[s][1] / pairs[s][0]) for s in kept if s in pairs and usable(*pairs[s])])
        blind = unjudged(data, c)
        missing += sum(1 for s in kept if s not in pairs or not usable(*pairs[s]) or s in blind)
        missing += 0 if c in data.collapses else len(kept)
        out += len(drop)
        if c in data.collapses:
            strata_of.append(strata(data, c, drop))
    point, lo, hi = bootstrap(groups)
    collapse_p = rise_p(strata_of)
    return {"ratio": point, "lo": lo, "hi": hi, "cells": sum(1 for g in groups if g), "missing": missing,
            "dropped": out, "collapsed": sum(s[1] for s in strata_of), "base_collapsed": sum(s[0] for s in strata_of),
            "collapse_p": collapse_p,
            "passed": hi is not None and hi < PRIMARY_BOUND and collapse_p >= ALPHA and not missing}


def judge(data, split, infeasible=(), guardrails=None, guard_ratio=None, novel=None):
    """The objective over `data` in `split` (the module's docs);
    `infeasible` the cells that leave the primary, `novel` (VALIDATION's
    and TEST's) the cells whose primary it gives alone too."""
    guardrails = lab.GUARDRAILS if guardrails is None else guardrails
    guard_ratio = lab.GUARD_RATIO if guard_ratio is None else guard_ratio
    out = set(infeasible)
    feasible = [c for c in data.cells if c not in out]
    seeds = sorted(data.seeds if data.seeds is not None else {p[0] for c in data.cells for p in data.lag.get(c, ())})
    primary = primary_of(data, feasible, seeds)
    novel = None if novel is None else primary_of(data, [c for c in feasible if c in set(novel)], seeds)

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
        return not any(b["counted"] and (b["kind"] in COLLAPSE_KINDS if item == "collapsed" else
                                         b["kind"] not in COLLAPSE_KINDS and b["metric"] == item) for b in breaks)

    names = ["collapsed", *guardrails]
    names += sorted({b["metric"] for b in breaks if b["kind"] not in COLLAPSE_KINDS} - set(names))
    items = [("primary", primary["passed"]), *((n, clear(n)) for n in names), ("wire/useful", wire_ok)]
    return Judgement(split, primary, breaks, data.wire, items, novel)


# --- the catalog's side ------------------------------------------------------------


def gather(cells, base, arm, title=None, seeds=None, collapse_rule=None):
    """What judge reads of the catalog, side `arm` against side `base` over
    `cells` ({name, why}, a media cell's test and env too) at `seeds` (by
    default every seed either side ran): arm_score (simlab.scoring, titled
    `title`), and in the same session's terms each pair's lag p99
    (pairs_of), collapses (collapsed_of's, None for a run without a
    verdict) and the guardrails' effects (effects_of), and of each media
    cell's pairs (feasibility.media) what the base's run sent: its seconds'
    `written` and its row's sent_kbit and stream_per_media. Every collapse
    is `collapse_rule`'s (the module's docs): arm_score's, the pairs' and
    the effects' are by the one rule arm_score counted by, which no call
    derives again."""
    sc = scoring.arm_score(cells, base, arm, title or "arm against base", collapse_rule=collapse_rule)
    cl, ab = scoring.cell_list(cells), "(SELECT s FROM side_a), (SELECT s FROM side_b)"
    sides = "side_jobs((SELECT s FROM side_a)) sa JOIN side_jobs((SELECT s FROM side_b)) sb " \
            "ON sb.cell = sa.cell AND sb.seed = sa.seed"
    streams = [c for c in cells if "test" in c and feasibility.media(c)]
    # A lake that holds no media run has no `written` column: asked of a
    # media cell's runs alone.
    output = f""",
       (SELECT list({{'cell': cell, 'seed': seed, 'written': written, 'sent_kbit': sent_kbit,
                     'per_media': per_media}} ORDER BY cell, seed)
        FROM (SELECT sa.cell, sa.seed, list(x.written ORDER BY x.sec) AS written, any_value(r.sent_kbit) AS sent_kbit,
                     any_value(r.stream_per_media) AS per_media
              FROM side_jobs((SELECT s FROM side_a)) sa JOIN rows r ON r.k = sa.k AND r.src = sa.src
              JOIN seconds x ON x.k = sa.k AND x.src = sa.src
              WHERE list_contains({scoring.cell_list(streams)}, sa.cell) GROUP BY sa.cell, sa.seed)) AS output""" \
        if streams else ", NULL AS output"
    got = scoring.query(scoring.sides_sql(side_a=base, side_b=arm) + scoring.rule_sql(sc.collapse_rule) + f"""
WITH fell AS MATERIALIZED (FROM collapsed_of((SELECT s FROM side_a) || (SELECT s FROM side_b), {scoring.RULE}))
SELECT (SELECT list({{'cell': cell, 'seed': seed, 'a': a_value, 'b': b_value}} ORDER BY cell, seed)
        FROM pairs_of({ab}, {scoring.RULE}) WHERE metric = 'lag_p99_ms' AND list_contains({cl}, cell)) AS lag,
       (SELECT list({{'cell': e.cell, 'metric': e.metric, 'kind': e.kind, 'guard': m.guard, 'effect': e.effect,
                     'lo': e.lo, 'hi': e.hi, 'n': e.n, 'mark': e.mark}} ORDER BY e.cell_ord, e.ord)
        FROM effects_of({cl}, {ab}, {scoring.RULE}) e JOIN metric_defs m ON m.name = e.metric
        WHERE m.guard IS NOT NULL) AS effects,
       (SELECT list({{'cell': sa.cell, 'seed': sa.seed, 'a': va.collapsed, 'b': vb.collapsed}}
                    ORDER BY sa.cell, sa.seed)
        FROM {sides} LEFT JOIN fell va ON va.k = sa.k AND va.src = sa.src
        LEFT JOIN fell vb ON vb.k = sb.k AND vb.src = sb.src
        WHERE list_contains({cl}, sa.cell)) AS fell{output};""")[0]
    lag = {}
    for r in got["lag"] or []:
        lag.setdefault(r["cell"], []).append((r["seed"], number(r["a"]), number(r["b"])))
    effects = {(e["cell"], e["metric"]): {**e, **{k: number(e[k]) for k in ("effect", "lo", "hi")}}
               for e in got["effects"] or []}
    fell, wrote = {}, {}
    for r in got["fell"] or []:
        fell.setdefault(r["cell"], {})[r["seed"]] = (r["a"], r["b"])
    for r in got["output"] or []:
        wrote.setdefault(r["cell"], {})[r["seed"]] = (r["written"], number(r["sent_kbit"]), number(r["per_media"]))
    collapses = {c["cell"]: (c["ka"], c["kb"], c["n"], number(c["p"])) for c in sc.cells}
    breaks = [{**b, "x": number(b.get("x"))} for b in sc.breaks]
    seeds = sorted({s for _, s in base} | {s for _, s in arm}) if seeds is None else sorted(seeds)
    return Data([c["name"] for c in cells], lag, collapses, breaks, effects, number(sc.wire), sc, seeds, fell, wrote)


def pair_margins(cells, output, infeasible=()):
    """{cell: {seed: margin}} of `output`'s pairs (Data.output: what the
    base's run of each sent) of `cells` but the `infeasible` ones, which
    leave the primary whole: feasibility.margin over each run's stream (a
    run that wrote nothing, its stream_per_media 0, at the nominal rate)."""
    by = {c["name"]: c for c in cells}
    return {c: {s: feasibility.margin(by[c], feasibility.rates_of(written, sent), per or 1.0).value
                for s, (written, sent, per) in runs.items()}
            for c, runs in output.items() if c in by and c not in set(infeasible)}


def number(x):
    """A value of the catalog's JSON as a float: its non-finite floats come
    as text ("NaN", "Infinity", "-Infinity"); None stays None."""
    if x is None or isinstance(x, (int, float)):
        return x
    return float(x)


def score(cells, base, arm, split, infeasible=(), title=None, seeds=None, novel=None, collapse_rule=None):
    """Side `arm` against side `base` over `cells` at `seeds` in `split`,
    its collapses counted by `collapse_rule` (gather's): (its Judgement,
    the Data it judged, its pairs' margins in)."""
    data = gather(cells, base, arm, title, seeds, collapse_rule)
    data.margins = pair_margins(cells, data.output, infeasible)
    return judge(data, split, infeasible, novel=novel), data


# --- the reference fixture -----------------------------------------------------------

# The tables of the reference's DuckDB file (scoring.SCORE_DB), as the
# scoring reads them: the runs' rows, verdicts, the verdicts' seconds
# (their flags alone), jobs and seconds, and the others empty.
REFERENCE_TABLES = """
CREATE SCHEMA raw;
CREATE TABLE raw.runs (k VARCHAR, src VARCHAR, cell VARCHAR, arm VARCHAR, seed BIGINT, trace VARCHAR, wall_s DOUBLE,
    rss_mb DOUBLE, "at" VARCHAR);
CREATE TABLE jobs (k VARCHAR, src VARCHAR, sim VARCHAR, trace VARCHAR, reads_hash VARCHAR);
CREATE TABLE verdicts (k VARCHAR, src VARCHAR, collapsed BOOLEAN, startup_s BIGINT);
CREATE TABLE verdict_seconds (k VARCHAR, src VARCHAR, sec BIGINT, healthy BOOLEAN, trees_bad BOOLEAN,
    deliv_bad BOOLEAN, lag_high BOOLEAN, lag_rise BOOLEAN);
CREATE TABLE seconds (k VARCHAR, src VARCHAR, sec BIGINT, written BIGINT);
CREATE TABLE viewer_seconds (k VARCHAR, src VARCHAR, viewer BIGINT, sec BIGINT, lag_ms DOUBLE, frames BIGINT);
CREATE TABLE episodes (k VARCHAR, src VARCHAR, kind VARCHAR, len BIGINT);
CREATE TABLE experiment_jobs (exp_id VARCHAR, cell VARCHAR, arm_label VARCHAR, seed BIGINT, k VARCHAR, src VARCHAR,
    flush VARCHAR, matrix VARCHAR);
CREATE TABLE experiment_cells (exp_id VARCHAR, cell VARCHAR, why VARCHAR, matrix VARCHAR);
"""


def series_of(shape):
    """The verdict's series (simlab.verdict's) that a fixture's shape
    describes: `secs` seconds (60) of a stream of 100 one-frame chunks a
    second to `viewers` viewers (1), there throughout, a seed uplink no
    verdict reads as stepping; each second every viewer reads 100 frames at
    `lag` ms (100) and the swarm holds 100 hits a viewer. Then each of `set`,
    [field, from, to, value], sets seconds [from, to) of `lag`, `frames`
    (every viewer's, or a list of a value a viewer) or `hits`; and each of
    `ramp`, [field, from, to, start, step], sets a field's seconds [from, to)
    to start + step (second - from). A shape whose `hits` is false has no
    hits at all, as a series of another controller's may have none (the
    verdict reads no hit share in any second)."""
    n, viewers, rate = shape.get("secs", 60), shape.get("viewers", 1), 100
    s = {"secs": n, "present": [viewers] * n, "rate": rate, "chunk": 1, "frame": 1, "hits": [rate * viewers] * n,
         "lag": [[shape.get("lag", 100)] * n for _ in range(viewers)],
         "frames": [[rate] * n for _ in range(viewers)], "seed_up": [[0, 10 ** 9]], "viewer_up": 10 ** 9}
    for field, a, b, value in shape.get("set", ()):
        for k in range(a, b):
            if field == "hits":
                s["hits"][k] = value
            else:
                for i in range(viewers):
                    s[field][i][k] = value[i] if isinstance(value, list) else value
    for field, a, b, start, step in shape.get("ramp", ()):
        for k in range(a, b):
            for i in range(viewers):
                s[field][i][k] = start + step * (k - a)
    if shape.get("hits") is False:
        del s["hits"]
    return s


def reference_judged(fx):
    """The verdict of each of fixture `fx`'s series shapes: {name:
    verdict.verdict of its series}, as an index derives a run's."""
    return {name: verdict.verdict(series_of(shape)) for name, shape in fx["series"].items()}


def reference_verdicts(fx):
    """Whether each of fixture `fx`'s series shapes collapsed: {name:
    verdict.collapsed of its verdict (reference_judged)}."""
    return {name: verdict.collapsed(v) for name, v in reference_judged(fx).items()}


# The flags of a verdict's second, as verdict_seconds holds them.
FLAGS = ("healthy", "trees_bad", "deliv_bad", "lag_high", "lag_rise")


def reference_sql(fx, judged):
    """The SQL that writes fixture `fx`'s runs (reference's) into an empty
    DuckDB file: each run a job `<arm>/<cell>/<seed>` of source
    `reference`, its verdict its series shape's (`judged`:
    reference_judged's), as an index writes one: whether it collapsed, its
    startup and each second's flags; none for a run whose shape is None
    (one the index judged nothing of), its row's columns fx's columns. A
    run of fx's `lacks` ({arm: {cell: {seed: what}}}) has its verdict
    without its seconds (`seconds`) or its startup (`startup`), as a
    catalog that lacks them holds it."""
    def value(x):
        return "NULL" if x is None else repr(float(x))

    def flag(x):
        return str(bool(x)).lower()

    out = [REFERENCE_TABLES, f"CREATE TABLE rows (k VARCHAR, src VARCHAR, "
                             f"{', '.join(store_host.ident(c) + ' DOUBLE' for c in fx['columns'])});"]
    shaped, lacks = [], fx.get("lacks", {})
    for arm, cells in fx["runs"].items():
        for cell, runs in cells.items():
            for seed, (shape, *row) in runs.items():
                k = store_host.q(f"{arm}/{cell}/{seed}")
                verdict_sql = ""
                if shape is not None:
                    v, lack = judged[shape], lacks.get(arm, {}).get(cell, {}).get(seed)
                    if lack not in (None, "seconds", "startup"):
                        raise ValueError(f"{arm}/{cell}/{seed} lacks {lack!r}: seconds or startup")
                    startup = "NULL" if lack == "startup" else int(verdict.run_startup(v))
                    verdict_sql = (f"INSERT INTO verdicts VALUES ({k}, 'reference', {flag(verdict.collapsed(v))}, "
                                   f"{startup});\n")
                    if lack != "seconds":
                        shaped.append(f"({k}, {store_host.q(shape)})")
                out.append(f"INSERT INTO raw.runs (k, src, cell, arm, seed) VALUES ({k}, 'reference', "
                           f"{store_host.q(cell)}, {store_host.q(arm)}, {int(seed)});\n"
                           f"INSERT INTO jobs (k, src, sim) VALUES ({k}, 'reference', 'strims-sim');\n"
                           f"{verdict_sql}INSERT INTO rows VALUES ({k}, 'reference', {', '.join(map(value, row))});")
    seconds = [f"({store_host.q(name)}, {sec}, {', '.join(flag(v[f][sec]) for f in FLAGS)})"
               for name, v in judged.items() for sec in range(len(v["healthy"]))]
    if shaped and seconds:
        out.append(f"INSERT INTO verdict_seconds (k, src, sec, {', '.join(FLAGS)})\n"
                   f"SELECT r.k, 'reference', s.sec, {', '.join('s.' + f for f in FLAGS)}\n"
                   f"FROM (VALUES {', '.join(shaped)}) r(k, shape)\n"
                   f"JOIN (VALUES {', '.join(seconds)}) s(shape, sec, {', '.join(FLAGS)}) USING (shape);")
    for arm, cells in fx.get("written", {}).items():
        for cell, runs in cells.items():
            for seed, written in runs.items():
                k = store_host.q(f"{arm}/{cell}/{seed}")
                out.append("INSERT INTO seconds VALUES "
                           + ", ".join(f"({k}, 'reference', {i}, {int(w)})" for i, w in enumerate(written)) + ";")
    return "\n".join(out) + "\n"


def reference(path=REFERENCE):
    """The reference fixture's judgements as this code gives them: {name:
    {judgement (Judgement.json), waivers (arm_score's)}}. The fixture
    (`path`, its `about` says what it exercises) holds made-up runs of arms
    over cells and seeds, each run's verdict its series shape's
    (reference_judged: verdict.py judges each shape), written here into a
    DuckDB file of their own (scoring.SCORE_DB while they are scored), and
    judgements, each `score` of its arm against its base in its split over
    its cells (in their order) at its seeds, its sides those runs alone,
    with its infeasible and novel cells, its collapses counted by the rule
    of its `settings` ({base, arm}: the settings a use's arms would run
    them with, none by default; scoring.rule_of, as ledger.collapse_rule
    names a use's), as a use is judged. Every ledger header records them,
    and a rebaseline refuses a code whose judgements differ: so it shows
    the objective unchanged with no use to re-score. The fixture's cases
    sit on both sides of every threshold and comparison of the judgement
    path (tests/mutate_reference.py holds them to it)."""
    fx = json.loads(Path(path).read_text())
    by = {c["name"]: c for c in fx["cells"]}
    out = {}
    with tempfile.TemporaryDirectory(prefix="controller-bench-reference-") as tmp:
        db = Path(tmp) / "reference.duckdb"
        store_host.duck(reference_sql(fx, reference_judged(fx)), db=db, out=None)
        was, scoring.SCORE_DB = scoring.SCORE_DB, db
        try:
            for j in fx["judgements"]:
                cells, seeds = [by[c] for c in j["cells"]], j["seeds"]

                def side(arm):
                    return {(c["name"], s): (f"{arm}/{c['name']}/{s}", "reference") for c in cells for s in seeds
                            if str(s) in fx["runs"][arm].get(c["name"], {})}

                settings = j.get("settings", {})
                rule = scoring.rule_of([settings.get(a, {}) for a in ("base", "arm")])
                judged, data = score(cells, side(j["base"]), side(j["arm"]), j["split"], j["infeasible"], j["name"],
                                     seeds, j["novel"], collapse_rule=rule)
                out[j["name"]] = {"judgement": judged.json(), "waivers": scoring.plain(data.arm_score.waivers)}
        finally:
            scoring.SCORE_DB = was
    return json.loads(json.dumps(out))
