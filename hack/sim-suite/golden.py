#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The catalog's scoring macros (hack/simlab/sql/scoring.sql) against the
Python scoring suite.py had before them: what both print for the latest
farm experiments must be the same, line for line.

  hack/sim-suite/golden.py check [--exps E,...] [--n N] [--part I/K] [--local N] [--ref REV]
  hack/sim-suite/golden.py fixtures [--exps E,...] [--n N] [--ref REV]

`check` scores, for each experiment, every arm against its base three
ways and compares what they print: the reference (suite.py at REV,
REFERENCE by default, scoring its rows in Python), this checkout's
scoring (simlab.scoring: the macros) over the sides suite.py reads from
the farm's indexes, and over the experiment's arms as the catalog's
experiment_jobs has them (arm_side), all of an experiment's at one snapshot
of the catalog (catalog.pinned), the latest once its farm rows are read
(and indexed), and again at the latest where that one goes from under
them. Each
prints the arm score, ranked by
lag and for overhead (with no budget, and with one of 1.05), and the
scorecard, every metric and the default's, the macros' by the verdict's
collapse rule (scoring.VERDICT), which is the reference's, whatever swarm
controllers an experiment's arms ran. The reference's t table is the
macros' (t975), and both score the METRICS both have (ref_metrics: those
added since it, which it can't print, and those dropped since, which the
macros can't, are left out), the reference reading those METRICS read
otherwise as METRICS reads them (RESTATED), and its medians, its arm
score's order of seeds and its farm runs' host numbers the macros'
(TAUGHT), so the two differ by nothing but their code. Both sum as Python's sum() does (scoring.sql's
compensated_sum), so their effects are each other's bit for bit. The experiments are the latest N of each kind (--refs and
--sets runs) with two arms or more; an experiment's base is its index's, else the arm the
farm reused from an earlier run (an A/B's baseline), else its first.

`fixtures` writes suite_test.py's fixtures (testdata/golden/): for each
experiment the cells that exercise the most (a collapse, a broken
guardrail, the most marks), the catalog's tables of their runs (Parquet:
rows and verdicts with the columns METRICS reads, jobs, raw.runs,
experiment_jobs, experiment_cells), the sides, and what the reference
prints over those cells alone; and a made-up experiment (SYNTHETIC) for
what the farm's rarely show: one seed, zeros, an 18-seed cell, ties,
guardrails and the overhead ceiling.
"""

import argparse
import collections
import contextlib
import difflib
import gzip
import importlib.util
import io
import json
import re
import subprocess
import sys
import types
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
if str(ROOT / "hack") not in sys.path:
    sys.path.insert(0, str(ROOT / "hack"))
from simlab import catalog, scoring, sketch, store_host, suite as lab, verdict  # noqa: E402

# The last suite.py that scored in Python.
REFERENCE = "4eee6065"
WORK = ROOT / "target" / "golden"
FIXTURES = Path(__file__).with_name("testdata") / "golden"
RANKS = {"lag": (None,), "overhead": (None, 1.05)}
# The METRICS whose reading of a row is not the reference's, each with a
# getter that reads it as METRICS does, which the reference scores it by.
RESTATED = {
    # The row's field alone: no fallback to the middle of strims-sim's
    # meter_others, a name no sim writes.
    "meter_others_p50": lambda r: r.get("meter_others_p50"),
    # Renamed fields (fields.toml's `rename`): the current name, else the
    # one older rows hold, as the catalog's rows view reads them.
    "timeouts": lambda r: r.get("timeouts_honest", r.get("timeouts")),
    "hostile_lag_p99_ms": lambda r: r.get("lag_p99_ms_dishonest", r.get("lag_p99_ms_hostile")),
    "hostile_delivery": lambda r: r.get("delivery_dishonest", r.get("delivery_hostile")),
    "defector_gain": lambda r: (lambda d, h: d / h if d and h else None)(
        r.get("lag_p99_ms_dishonest", r.get("lag_p99_ms_hostile")), r.get("lag_p99_ms_honest")),
    # The depth shares added as METRICS' SQL adds them, depth_1 to depth_6
    # in order and a missing one as 0, where the reference's sum() of the
    # ones it has lands a last bit off.
    "depth_mean": lambda r: (lambda d: (1 * d[0] + 2 * d[1] + 3 * d[2] + 4 * d[3] + 5 * d[4] + 6 * d[5])
                             / (d[0] + d[1] + d[2] + d[3] + d[4] + d[5])
                             if d[0] + d[1] + d[2] + d[3] + d[4] + d[5] != 0 else None)(
        [r.get(f"depth_{k}") or 0 for k in range(1, 7)]),
}
# The reference taught the macros' arithmetic, and their reading of a farm
# run's host numbers, where it took others. Its medians, the quantile
# method the macros take (simlab.sketch: sketch_quantile's p50, the integer
# nearest rank read through the log sketch): the scorecard's medians over
# the seeds, and the lag ceiling's. Its arm score's pairs in seed order, as
# its scorecard's and effects_of's are, where it took its rows' order (the
# farm index's), which a sum can round otherwise. Its farm runs' wall_s
# and rss_mb their copy's in their flush (simdb.rows' `_wall_s` and
# `_rss_mb`, the runs table's), which METRICS reads (job_runs), where it
# took their index lines': a key that ran twice into one flush (a job and
# its verify copy on one host) has a line of each and one copy in the
# flush (store_host.fold keeps its batch's last), whose numbers needn't be
# the line's that load_rows keeps (an id's last). And the rule arm_score
# took since: a cell whose median dishonest lag p99 (hostile_lag_p99_ms,
# by the same method) is at SATURATED_WINDOWS (`_saturated`) of its
# runs' live window (live_window_ms, the greatest; every run has it) or
# past it in both arms waives defector_gain's guard (arm_cells_of's
# defector_saturated), which its line names. Each is its source's once.
TAUGHT = [
    ("med = lambda xs: sorted(xs)[len(xs) // 2]", "med = lambda xs: _sketch.quantile(xs, 50)"),
    ("ma = statistics.median(x for x, _ in lags)", "ma = _sketch.quantile([x for x, _ in lags], 50)"),
    ("mb = statistics.median(y for _, y in lags)", "mb = _sketch.quantile([y for _, y in lags], 50)"),
    ("for (cell, seed), ra in base_rows.items():", "for (cell, seed), ra in sorted(base_rows.items()):"),
    ('{**row, "_rss_mb": rec.get("max_rss_mb"), "_wall_s": rec.get("wall_s")}', "row"),
    ("    cells_out = []", "    cells_out, waived = [], {}"),
    ("        if e is not None and e[2] < 1:\n",
     "        fd = get[\"hostile_lag_p99_ms\"][0]\n"
     "        dis = [(fd(ra), fd(rb), ra.get(\"live_window_ms\"), rb.get(\"live_window_ms\"))\n"
     "               for (cell, seed), ra in sorted(base_rows.items())\n"
     "               if cell == c[\"name\"] and (rb := arm_rows.get((cell, seed))) is not None\n"
     "               and fd(ra) is not None and fd(rb) is not None]\n"
     "        whole = bool(dis) and all(d[2] is not None and d[3] is not None for d in dis)\n"
     "        da, db = (_sketch.quantile([d[i] for d in dis], 50) for i in (0, 1)) if dis else (None, None)\n"
     "        wa, wb = (max(d[i] for d in dis) for i in (2, 3)) if whole else (None, None)\n"
     "        if e is not None and whole and da >= _saturated * wa and db >= _saturated * wb:\n"
     "            waived[c[\"name\"]] = (da, db, _saturated, max(wa, wb))\n"
     "        elif e is not None and e[2] < 1:\n"),
    ('"cells": cells_out, "overhead": overhead}', '"cells": cells_out, "overhead": overhead, "waived": waived}'),
    ('Fisher p={fisher(ka, n, kb, n):.2f}  lag p99 {p}")',
     'Fisher p={fisher(ka, n, kb, n):.2f}  lag p99 {p}"\n'
     '              + ("  defector_gain waived (dishonest lag p99 {:.0f}->{:.0f} ms, saturated: {:g} x {:.0f} ms"\n'
     '                 " live window)"\n'
     '                 .format(*sc["waived"][cname]) if cname in sc["waived"] else ""))'),
]
# How many times an experiment is scored at one snapshot before a
# snapshot gone from under it fails the check (compared_pinned).
PIN_TRIES = 3


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


_suite = None


def suite():
    """This checkout's suite.py."""
    global _suite
    if _suite is None:
        _suite = load(Path(__file__).with_name("suite.py"), "suite")
    return _suite


def taught(source):
    """The reference's `source` with its medians, its arm score's order of
    seeds and its farm runs' host numbers the macros' (TAUGHT)."""
    for old, new in TAUGHT:
        if source.count(old) != 1:
            sys.exit(f"golden: the reference has {source.count(old)} of {old!r}, not one")
        source = source.replace(old, new)
    return source


def reference(rev):
    """suite.py at `rev`, its verdicts simlab.verdict's (its analyze()),
    its t table the macros' (t975), and its medians, its arm score's order
    of seeds and its farm runs' host numbers theirs (taught)."""
    WORK.mkdir(parents=True, exist_ok=True)
    path = WORK / f"suite_{rev}.py"
    path.write_text(taught(subprocess.run(["git", "show", f"{rev}:hack/sim-suite/suite.py"], cwd=ROOT, check=True,
                                          capture_output=True, text=True).stdout))
    ref = load(path, "suite_ref")
    ref._sketch = sketch
    ref._saturated = lab.SATURATED_WINDOWS
    ref._simdb = suite().simdb()
    ref.analyze = lambda: verdict
    ref.T975 = {r["df"]: r["t"] for r in scoring.query(
        "SELECT df, t975_at(df) AS t FROM range(1, 1001) r(df) ORDER BY df;")}
    return ref


@contextlib.contextmanager
def ref_metrics(ref):
    """The METRICS both sides have: simlab.suite's, which the macros score,
    without those the reference lacks, and the reference's without those
    simlab.suite lacks, each RESTATED one by its getter there. A metric
    added or dropped since the reference is no part of the comparison. The
    catalog's index (farm_rows') runs under simlab.suite's own METRICS:
    it makes the scoring objects every session reads of them."""
    ours, theirs = {m[0] for m in lab.METRICS}, {m[0] for m in ref.METRICS}
    restated = [(m[0], RESTATED.get(m[0], m[1]), *m[2:]) for m in ref.METRICS if m[0] in ours]
    own, index = lab.METRICS, lab.index_catalog

    def indexed(held_use=False):
        with mock.patch.object(lab, "METRICS", own):
            index(held_use)

    with mock.patch.object(lab, "METRICS", [m for m in lab.METRICS if m[0] in theirs]), \
            mock.patch.object(ref, "METRICS", restated), mock.patch.object(lab, "index_catalog", indexed):
        yield


def printed(fn):
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        fn()
    return out.getvalue()


def rank(kind, budget):
    return types.SimpleNamespace(rank=kind, lag_budget=budget,
                                 lag_ceiling=float(verdict.DELIVERY_TARGET_MS))


def experiments(n, names=None):
    """The experiments `check` scores: [{exp, cells, knob, base, arms}]."""
    s = suite()
    where = f"exp_id IN ({', '.join(s.q(e) for e in names)})" if names else "len(arm_labels) >= 2"
    got = s.catalog().lake(f"""
WITH e AS (SELECT exp_id, knob IS NOT NULL AS sets, base, arm_labels, started_at FROM experiments
           WHERE kind = 'farm' AND NOT pending AND {where}),
r AS (SELECT exp_id, arm_label, count(*) FILTER (WHERE reused) AS reused FROM experiment_jobs GROUP BY ALL),
x AS (SELECT e.exp_id, any_value(e.sets) AS sets, any_value(e.base) AS base, any_value(e.arm_labels) AS arm_labels,
             arg_max(r.arm_label, r.reused) AS reused_arm, max(r.reused) AS most_reused,
             any_value(e.started_at) AS started_at
      FROM e JOIN r USING (exp_id) GROUP BY e.exp_id)
SELECT *, row_number() OVER (PARTITION BY sets ORDER BY started_at DESC, exp_id) AS nth FROM x
ORDER BY started_at DESC, exp_id;""")
    out = []
    for e in got:
        if not names and e["nth"] > n:
            continue
        index = json.loads(s.farm_index(e["exp_id"]).read_text())
        labels = e["arm_labels"]
        base = (e["base"] if e["base"] in labels else e["reused_arm"] if e["most_reused"] else labels[0])
        out.append({"exp": e["exp_id"], "cells": index["cells"], "knob": index.get("knob"), "base": base,
                    "arms": [a for a in labels if a != base]})
    return out


def texts(cells, base_rows, arm_rows, exp, base, arm):
    """What simlab.scoring prints scoring side `arm_rows` against side
    `base_rows` over `cells`, by the verdict's rule, the reference's one,
    whatever controllers the arms ran: {name: text}."""
    out = {}
    for kind, budgets in RANKS.items():
        for budget in budgets:
            out[f"arm {kind} {budget}"] = scoring.arm_score(
                cells, base_rows, arm_rows, f"{exp}:{arm} against {exp}:{base}", kind, budget,
                collapse_rule=scoring.VERDICT).text()
    for show_all in (False, True):
        out[f"scorecard all={show_all}"] = scoring.scorecard(
            cells, base_rows, arm_rows, f"{exp}:{base}", f"{exp}:{arm}", show_all,
            collapse_rule=scoring.VERDICT).text()
    return out


def ref_texts(ref, cells, base_rows, arm_rows, exp, base, arm):
    """What the reference (a suite.py, `ref`) prints scoring `arm_rows`
    against `base_rows` over `cells`, its rows: {name: text}, as texts
    names them."""
    out = {}
    for kind, budgets in RANKS.items():
        for budget in budgets:
            r = rank(kind, budget)
            out[f"arm {kind} {budget}"] = printed(lambda: ref.print_arm_score(
                f"{exp}:{arm} against {exp}:{base}", ref.arm_score(cells, base_rows, arm_rows, r)))
    for show_all in (False, True):
        out[f"scorecard all={show_all}"] = printed(lambda: ref.scorecard(
            cells, base_rows, arm_rows, f"{exp}:{base}", f"{exp}:{arm}", show_all))
    return out


def unsigned_zeros(text):
    """`text` with each printed -0.000 as +0.000. Both sum as Python's sum()
    does (scoring.sql's compensated_sum), yet an effect that should be zero
    can land a last bit under it; the reference, suite.py at REFERENCE,
    prints that sign, and simlab.scoring.signed doesn't."""
    return re.sub(r"(?<![\d.])-0\.000(?!\d)", "+0.000", text)


def compare(name, want, got):
    """The lines `got` differs from `want` by, printed; whether none.
    Zeros compare without their sign (unsigned_zeros)."""
    want, got = unsigned_zeros(want), unsigned_zeros(got)
    if want == got:
        return True
    diff = list(difflib.unified_diff(want.splitlines(), got.splitlines(), "reference", name, lineterm="", n=1))
    print("\n".join(diff[:60]) + (f"\n... {len(diff) - 60} more" if len(diff) > 60 else ""))
    return False


def stats(text):
    """A scorecard's cells, lines with a mark, and totals line."""
    cells = sum(1 for line in text.splitlines() if re.match(r"^\S.*, \d+ seeds \(", line))
    marked = sum(1 for line in text.splitlines() if re.match(r"^   [-+~h] ", line))
    moved = next((line for line in text.splitlines() if line.startswith("moved:")), "")
    return cells, marked, moved


def local_cases(n):
    """The latest `n` local suite invocations that ran both the base and
    the working tree (`run`): their cells, and each arm's runs as `run`
    orders them (by label, then cell, then seed), base labels against tree
    ones."""
    s = suite()
    got = s.catalog().lake(f"""
SELECT exp_id FROM experiments WHERE kind = 'local' AND len(list_filter(arm_labels, lambda x: x LIKE 'tree-%')) > 0
  AND len(list_filter(arm_labels, lambda x: x NOT LIKE 'tree-%')) > 0
ORDER BY started_at DESC, exp_id LIMIT {int(n)};""")
    out = []
    for e in got:
        jobs = s.catalog().lake(f"SELECT cell, arm_label, seed, k, src FROM experiment_jobs WHERE exp_id = "
                                f"{s.q(e['exp_id'])} ORDER BY arm_label, cell, seed;")
        names = sorted({j["cell"] for j in jobs})
        cells = [{"name": c, "why": "local"} for c in names]
        order = {c: i for i, c in enumerate(names)}
        sides = {"base": {}, "tree": {}}
        for j in sorted(jobs, key=lambda j: (j["arm_label"], order[j["cell"]], j["seed"])):
            side = "tree" if j["arm_label"].startswith("tree-") else "base"
            sides[side][(j["cell"], j["seed"])] = (j["k"], j["src"])
        out.append({"exp": e["exp_id"], "cells": cells, "sides": sides})
    return out


def check_local(ref, n):
    """`check` over local invocations (local_cases): the reference over
    simdb.rows' rows of the runs, as `run` scored them."""
    ok = True
    for e in local_cases(n):
        rows = ref.simdb().rows([v[::-1] for side in e["sides"].values() for v in side.values()])
        ref_rows = {n_: {at: rows[(src, k)] for at, (k, src) in side.items() if (src, k) in rows}
                    for n_, side in e["sides"].items()}
        want = ref_texts(ref, e["cells"], ref_rows["base"], ref_rows["tree"], e["exp"], "base", "tree")
        got = texts(e["cells"], e["sides"]["base"], e["sides"]["tree"], e["exp"], "base", "tree")
        same = all(compare(f"local {e['exp']} {k}", want[k], got[k]) for k in want)
        ok &= same
        cells, marked, moved = stats(want["scorecard all=False"])
        print(f"{e['exp']} tree against base: {'same' if same else 'DIFFERENT'}; {cells} cells, {marked} marked "
              f"lines, {moved}")
        sys.stdout.flush()
    return ok


def check(a):
    ref = reference(a.ref)
    with ref_metrics(ref):
        compared(a, ref)


def compared(a, ref):
    ok = True
    if a.local:
        ok &= check_local(ref, a.local)
    exps = experiments(a.n, a.exps) if a.n or a.exps else []
    if a.part:
        # Every K-th of them, from the I-th: K checks of about a K-th each.
        i, k = a.part
        exps = exps[i - 1::k]
    for e in exps:
        ref_rows = ref.farm_rows(e["exp"], e["cells"], e["knob"])
        new = suite().farm_rows(e["exp"], e["cells"], e["knob"])
        ok &= compared_pinned(ref, e, ref_rows, new)
    sys.exit(0 if ok else 1)


def compared_pinned(ref, e, ref_rows, new):
    """compared_experiment with every score at one snapshot of the catalog
    (catalog.pinned), whatever other checkouts index meanwhile; scored
    again at the latest, up to PIN_TRIES times, where that snapshot goes
    from under it (the block holds it against compacting, but for a
    compacting that takes no readers' lock, another checkout's older
    code's, which keeps it keep_minutes past the next), what it printed
    printed once."""
    for left in range(PIN_TRIES - 1, -1, -1):
        out, version = io.StringIO(), None
        try:
            with catalog.pinned() as version, contextlib.redirect_stdout(out):
                ok = compared_experiment(ref, e, ref_rows, new)
        except store_host.DuckError as err:
            if not left or "No snapshot found at version" not in str(err):
                raise
            print(f"{e['exp']}: snapshot {version} went while it scored: again at the latest", file=sys.stderr)
            continue
        print(out.getvalue(), end="")
        sys.stdout.flush()
        return ok


def compared_experiment(ref, e, ref_rows, new):
    """Each arm of experiment `e` against its base, the reference's text
    against the macros' over suite.py's sides (`new`) and arm_side's,
    printed; whether every one is the same."""
    ok = True
    cat = scoring.sides(e["exp"], [e["base"], *e["arms"]])
    for arm in e["arms"]:
        want = ref_texts(ref, e["cells"], ref_rows[e["base"]], ref_rows[arm], e["exp"], e["base"], arm)
        for how, sides in (("suite.py", new), ("arm_side", cat)):
            got = texts(e["cells"], sides[e["base"]], sides[arm], e["exp"], e["base"], arm)
            same = all(compare(f"{how} {e['exp']}:{arm} {k}", want[k], got[k]) for k in want)
            ok &= same
            cells, marked, moved = stats(want["scorecard all=False"])
            breaks = want["arm lag None"].splitlines()[1].split("guardrails ", 1)[-1]
            print(f"{e['exp']} {arm} against {e['base']} ({how}): {'same' if same else 'DIFFERENT'}; "
                  f"{cells} cells, {marked} marked lines, {moved}; guardrails {breaks[:100]}")
            sys.stdout.flush()
    return ok


# --- fixtures -------------------------------------------------------------------

# A made-up experiment: cells of rows and verdicts, each (name, why,
# [(seed, base row, arm row)]), a row's fields as METRICS read them and its
# verdict's `collapsed`.
def synthetic():
    def row(lag, unhealthy=0.0, collapsed=False, wall=1.0, **f):
        return {"lag_p99_ms": lag, "lag_p50_ms": lag / 2, "delivery": f.pop("delivery", 1.0), "_unhealthy": unhealthy,
                "_collapsed": collapsed, "_wall_s": wall, "_rss_mb": f.pop("rss", 100.0), **f}
    cells = [
        ("one-seed", "one seed: an interval of nothing", [(1, row(100), row(200))]),
        ("zeros", "ratios over zeros, a share falling", [(s, row(0 if s % 2 else 50, timeouts_honest=0, wasted=1,
                                                              chunks_read=10),
                                                       row(60, timeouts_honest=s, wasted=2, chunks_read=10))
                                                      for s in range(1, 9)]),
        ("eighteen", "18 seeds: the t table between 16 and 20",
         [(s, row(100 + s, unhealthy=0.01 * s), row(130 + 2 * s, unhealthy=0.02 * s, wall=1.5)) for s in range(1, 19)]),
        ("ties", "every pair equal", [(s, row(300, depth_1=3, depth_2=1), row(300, depth_1=3, depth_2=1))
                                      for s in range(1, 5)]),
        ("collapse", "the arm collapses where the base doesn't",
         [(s, row(800 + s, delivery=0.99), row(5000 + 10 * s, unhealthy=0.5, collapsed=s <= 6, delivery=0.9 - 0.01 * s))
          for s in range(1, 9)]),
        ("ceiling", "lag p99 past the overhead ceiling",
         [(s, row(1000 + 10 * s, wire_per_useful=1.3, lag_p99_ms_weak=900 + s, lag_p99_ms_dishonest=700 + s,
                  lag_p99_ms_honest=1000 + 10 * s),
           row(1600 + 30 * s, wire_per_useful=1.1, lag_p99_ms_weak=1500 + 3 * s, lag_p99_ms_dishonest=1000 + s,
               lag_p99_ms_honest=1600 + 30 * s)) for s in range(1, 9)]),
    ]
    return cells


def synthetic_case():
    """SYNTHETIC as a case: its tables' records, its cells and sides, and
    the reference's rows."""
    cells, recs, ref_rows, sides = [], collections.defaultdict(list), {"base": {}, "arm": {}}, {"base": {}, "arm": {}}
    for name, why, seeds in synthetic():
        cells.append({"name": name, "sim": "ppspp", "test": "synthetic", "why": why})
        for seed, *pair in seeds:
            for arm, r in zip(("base", "arm"), pair):
                k, src = f"syn:{arm}:{name}:{seed}", "suite/synthetic/0"
                fields = {f: v for f, v in r.items() if not f.startswith("_")}
                recs["rows"].append({"k": k, "src": src, **fields})
                recs["verdicts"].append({"k": k, "src": src, "collapsed": r["_collapsed"], "unhealthy": r["_unhealthy"]})
                recs["jobs"].append({"k": k, "src": src, "trace": f"t{seed}", "reads_hash": ""})
                recs["runs"].append({"k": k, "src": src, "cell": name, "arm": arm, "seed": seed, "trace": f"t{seed}",
                                     "wall_s": r["_wall_s"], "rss_mb": r["_rss_mb"]})
                recs["experiment_jobs"].append({"exp_id": "synthetic", "cell": name, "arm_label": arm, "seed": seed,
                                                "k": k, "src": src, "flush": src, "matrix": f"synthetic-{len(cells):02d}"})
                healthy = [True] * 20 + ([False] * 10 if r["_collapsed"] else [True] * 10)
                ref_rows[arm][(name, seed)] = {**fields, "trace": f"t{seed}", "_wall_s": r["_wall_s"],
                                               "_rss_mb": r["_rss_mb"], "_metrics": {},
                                               "_verdict": {"unhealthy": r["_unhealthy"], "healthy": healthy,
                                                            "startup": 15}}
                sides[arm][(name, seed)] = (k, src)
        recs["experiment_cells"].append({"exp_id": "synthetic", "cell": name, "why": why,
                                         "matrix": f"synthetic-{len(cells):02d}"})
    return cells, recs, ref_rows, sides


def pick_cells(text_arm, text_card, cells):
    """Two cells of a scorecard that exercise the most: the first broken
    guardrail's, else the one with the most collapses; and the one with the
    most marked lines."""
    marks, collapses, cur = collections.Counter(), collections.Counter(), None
    for line in text_card.splitlines():
        m = re.match(r"^(\S.*), \d+ seeds \(", line)
        if m:
            cur = m.group(1)
        elif cur and re.match(r"^   [-+~h] ", line):
            marks[cur] += 1
        if cur and "collapsed" in line and "/" in line:
            m = re.search(r"(\d+)/\d+\s+(\d+)/\d+", line)
            if m:
                collapses[cur] = int(m.group(1)) + int(m.group(2))
    names = [c["name"] for c in cells]
    broke = re.search(r"guardrails (\S+)", text_arm.splitlines()[1])
    want = []
    if broke and broke.group(1) in names:
        want.append(broke.group(1))
    for counter in ((marks,) if want else (collapses, marks)):
        for name, _ in counter.most_common():
            if name not in want:
                want.append(name)
                break
    return [c for c in cells if c["name"] in want]


def fixtures(a):
    ref = reference(a.ref)
    with ref_metrics(ref):
        write_fixtures(a, ref)


def write_fixtures(a, ref):
    s = suite()
    FIXTURES.mkdir(parents=True, exist_ok=True)
    cases, runs = [], set()
    for e in experiments(a.n, a.exps):
        ref_rows = ref.farm_rows(e["exp"], e["cells"], e["knob"])
        new = s.farm_rows(e["exp"], e["cells"], e["knob"])
        arm = e["arms"][0]
        full = ref_texts(ref, e["cells"], ref_rows[e["base"]], ref_rows[arm], e["exp"], e["base"], arm)
        cells = pick_cells(full["arm lag None"], full["scorecard all=False"], e["cells"])
        names = {c["name"] for c in cells}
        sub = lambda rows: {at: r for at, r in rows.items() if at[0] in names}
        want = ref_texts(ref, cells, sub(ref_rows[e["base"]]), sub(ref_rows[arm]), e["exp"], e["base"], arm)
        sides = {n: sub(new[n]) for n in (e["base"], arm)}
        runs |= {v for side in sides.values() for v in side.values()}
        cases.append({"exp": e["exp"], "base": e["base"], "arm": arm, "cells": cells, "want": want,
                      "sides": {n: [[c, seed, k, src] for (c, seed), (k, src) in side.items()]
                                for n, side in sides.items()}})
        print(f"{e['exp']}: {', '.join(sorted(names))}", file=sys.stderr)
    # The catalog's tables of those runs: the columns METRICS reads.
    used = collections.defaultdict(set)
    for _, sql, *_ in s.METRICS:
        for t, f in re.findall(r"\b([rvj])\.([a-z_][a-z0-9_]*)\b", sql):
            used[t].add(f)
    have = {r["t"]: set(r["c"]) for r in s.catalog().lake(
        "SELECT table_name AS t, list(column_name) AS c FROM duckdb_columns() WHERE database_name = "
        "current_database() AND schema_name = 'main' AND table_name IN ('rows', 'verdicts') GROUP BY ALL;")}
    rcols = ", ".join(s.catalog().ident(c) for c in sorted(used["r"] & have["rows"]))
    vcols = ", ".join(s.catalog().ident(c) for c in sorted((used["v"] | {"collapsed"}) & have["verdicts"]))
    pairs = ", ".join(f"({s.q(k)}, {s.q(src)})" for k, src in sorted(runs))
    ks = f"(SELECT DISTINCT k FROM (VALUES {pairs}) w(k, src))"
    exps = ", ".join(s.q(c["exp"]) for c in cases)
    queries = {
        "rows": f"SELECT k, src, {rcols} FROM rows WHERE k IN {ks}",
        "verdicts": f"SELECT k, src, {vcols} FROM verdicts WHERE k IN {ks}",
        "jobs": f"SELECT k, src, trace, reads_hash FROM jobs WHERE k IN {ks}",
        "runs": f"SELECT r.k, r.src, r.cell, r.arm, r.seed, r.trace, r.wall_s, r.rss_mb FROM raw.runs r "
                f"JOIN (SELECT k, src FROM (VALUES {pairs}) w(k, src) UNION SELECT k, src FROM jobs WHERE k IN {ks}) w "
                f"USING (k, src) QUALIFY row_number() OVER (PARTITION BY r.k, r.src ORDER BY r.cell) = 1",
        "experiment_jobs": f"SELECT exp_id, cell, arm_label, seed, k, src, flush, matrix FROM experiment_jobs "
                           f"WHERE exp_id IN ({exps}) AND k IN {ks}",
        "experiment_cells": f"SELECT exp_id, cell, why, matrix FROM experiment_cells WHERE exp_id IN ({exps})",
    }
    syn_cells, syn_recs, syn_ref, syn_sides = synthetic_case()
    syn_want = ref_texts(ref, syn_cells, syn_ref["base"], syn_ref["arm"], "synthetic", "base", "arm")
    cases.append({"exp": "synthetic", "base": "base", "arm": "arm", "cells": syn_cells, "want": syn_want,
                  "sides": {n: [[c, seed, k, src] for (c, seed), (k, src) in side.items()]
                            for n, side in syn_sides.items()}})
    for t, sql in queries.items():
        path = FIXTURES / f"{t}.parquet"
        syn = WORK / f"synthetic-{t}.jsonl"
        syn.write_text("".join(json.dumps(r) + "\n" for r in syn_recs.get(t, [])))
        both = (f"SELECT * FROM ({sql}) UNION ALL BY NAME SELECT * FROM read_json({s.q(str(syn))}, "
                f"format = 'newline_delimited')" if syn_recs.get(t) else sql)
        s.catalog().lake(f"COPY ({both} ORDER BY ALL) TO {s.q(str(path))} (FORMAT parquet, COMPRESSION zstd);",
                         out=None)
    (FIXTURES / "golden.json.gz").write_bytes(gzip.compress(
        (json.dumps({"reference": a.ref, "cases": cases}, indent=1) + "\n").encode(), mtime=0))
    size = sum(p.stat().st_size for p in FIXTURES.iterdir())
    print(f"{len(cases)} cases, {len(runs)} runs, {size / 1024:.0f} KiB in {FIXTURES}", file=sys.stderr)


def part(text):
    """--part's I/K, 1 <= I <= K."""
    i, _, k = text.partition("/")
    try:
        i, k = int(i), int(k)
    except ValueError:
        raise argparse.ArgumentTypeError(f"{text}: I/K") from None
    if not 1 <= i <= k:
        raise argparse.ArgumentTypeError(f"{text}: 1 <= I <= K")
    return i, k


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("check", "fixtures"):
        p = sub.add_parser(name)
        p.add_argument("--exps", type=lambda x: [e.strip() for e in x.split(",") if e.strip()],
                       help="experiments, comma-separated (default: the latest of each kind)")
        p.add_argument("--n", type=int, default=5, help="the latest experiments of each kind")
        p.add_argument("--ref", default=REFERENCE, help="the reference suite.py's commit")
    sub.choices["check"].add_argument("--local", type=int, default=0,
                                      help="also the latest N local invocations of `run`")
    sub.choices["check"].add_argument("--part", type=part, help="I/K: the I-th of K parts of the experiments, every "
                                      "K-th of them from the I-th, as golden.py's scorecards sets split them")
    a = ap.parse_args()
    {"check": check, "fixtures": fixtures}[a.cmd](a)


if __name__ == "__main__":
    from simlab import bootstrap

    bootstrap.engine(__file__)
    main()
