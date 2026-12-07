#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""A fast, directional check of a change against a base commit: the
working tree's sims against the base's, cell by cell, paired by seed.

  hack/sim-suite/suite.py run [--base REF] [--tier smoke|peers|scale]
                              [--seeds N] [--slots N] [--mem-gib N]
                              [--only CELL,...] [--rebuild] [--all]
                              [--tree-env KEY=VALUE ...] [--env KEY=VALUE ...]
  hack/sim-suite/suite.py calibrate [--base REF] [--tier ...] [--seeds N]
                                    [--only CELL,...] [--env KEY=VALUE ...]
  hack/sim-suite/suite.py race --flags A,B,... [--knob STRIMS_SIM_EXP]
                               [--base REF] [--tier ...] [--keep N]
                               [--env KEY=VALUE ...]
  hack/sim-suite/suite.py farm (--sets "A,B;C" | --refs a=REF,b=REF) [--knob STRIMS_SIM_EXP]
                               [--ref REF] [--tier ...] [--seeds N]
                               [--first-seed N] [--against SET] [--question TEXT]
                               [--farm-args ARGS] [--no-run] [--env KEY=VALUE ...]
  hack/sim-suite/suite.py score RUN:ARM RUN:ARM [--tier ...] [--only CELL,...]
                                [--knob STRIMS_SIM_EXP] [--all]
  hack/sim-suite/suite.py list [--tier ...] [--only CELL,...]
  hack/sim-suite/suite.py neutral [--base REF ...] [--head REF] [--cells SET|CELL,...]
                                  [--seeds 2004,3033] [--expect TABLE[.COL] ...]
                                  [--renamed OLD=NEW ...] [--json] [--slots N] [--mem-gib N]

`run` builds strims-sim's scenarios from the working tree (the checkout
this script is in, changes and all) and from `--base` (default `main`,
checked out in the suite's worktree, target/sim-suite/src/base), runs
every cell of the tier at seeds 1..N under each, and prints a scorecard.
The binary, and its rows, are kept by what it is built from: crates/, the
vendored crates of third_party/ and the workspace's Cargo and toolchain
files, less other packages' tests. A change to scripts, or to another
package's tests, reuses them; later runs against the same base run only
the working tree, and a binary the working tree leaves as the base's
isn't run twice.
Rows are the sims' `ROW` objects with each run's wall time and peak
memory; runs are deterministic, so a cell and seed always give the same
row. Each run also writes its tables (hack/sim-db: its seconds, every
read, finer bins), which fold into a store of the invocation's and go to
the cache every worktree shares (the main checkout's target/sim-db),
where `simdb.py` queries them; a run's line in target/sim-suite/rows/
names its source there, and the verdicts read its series from them. A
run whose tables have left the cache runs again. `--env` sets a variable
for every arm's runs as part of each cell, so the rows of one setting
never stand for another's; a STRIMS_SIM_* setting exported in the shell
reaches no run of `run`, `calibrate` or `race` (a warning names it), as
their rows are kept and folded under their cells' settings and their
arms'. Invocations from one checkout build
their bases one at a time (target/sim-suite/build.lock).

Tiers:

  smoke   a handful of short cells, one seed: does anything break.
  robust  the real stack across shapes (stars of 3-31 viewers behind 5-20
          Mbit/s seeds, halvings, sparse meshes, jitter, rate limits, thin
          relays, every WAN and fault case), for a change that must hold in
          general: run it with --seeds 8 or more.
  peers   the directional tier: the pull lock-in, a healthy star and its
          audience cells, a slow viewer, residential seeds on steady and
          varying uplinks, two streams, mobile viewers, a capped and a
          starved seed, viewers that crash, and a cable seed's 100 viewers
          in a sparse random graph (wan_cable_seed), steady and in an
          event's burst.
  scale   opt-in, memory and depth at scale: the cable seed's swarms of
          200 viewers, 100 overloaded, 100 churning, 50 with a fifth
          grabbers and without, 500 and 1000.
  browsers
          robust's cells under the window model with every host a browser
          (STRIMS_SIM_RTC=BROWSERS): WebRTC links on the model's data
          channels, three hosts in four on Chromium's SCTP and one on
          Firefox's. Its cells keep robust's names, so `score` pairs a
          browsers run with a robust one.
  startup today's cells with every viewer starting with the seed, as the
          cells the audience default (below) moved ran before: the
          near-pathological start, as an explicit stress test, under the
          names and settings those cells had, so their rows still pair.
  sign, sign-confirm, sign-sens
          live streams signed early (STRIMS_SIM_MEDIA, a screen of policies
          by STRIMS_SIM_SIGN): stars, a halving, a sparse mesh, residential
          and super-peer seeds, mobile viewers, a starved seed and viewers
          that crash (SIGN_SIM), at each stream of SIGN_MEDIA, of
          SIGN_CONFIRM_MEDIA to confirm a screen, and of SIGN_SENS_MEDIA's
          other keyframe ratios and scene spreads.
  pushpull
          how pull, eager HAVEs and Hybrid push compare, Hybrid by stream
          count: stars behind a 10 and a 5 Mbit/s seed, a halving, thin
          relays, a worldwide WAN audience and the cable seed's 100 viewers
          (PUSHPULL), each as its tier runs it, defectors included, in
          each push mode (STRIMS_SIM_PUSH_MODE), a cell each: pull and
          eager-have once (`<cell>-pull`, `<cell>-eager-have`: their runs
          are the same at any stream count), hybrid at 1, 4 and 16 streams
          (STRIMS_SIM_STREAMS, `<cell>-hybrid-x<n>`); a run's scorecard
          compares two arms at every point of the matrix.
  seed-alloc
          the seed's allocation set from outside (STRIMS_SIM_SEED_PIN, a
          farm run's knob): residential and super-peer seeds, capped and
          uncapped, every viewer linked to them (STRIMS_SIM_SEED_LINKS),
          a worldwide audience and mobile viewers, every viewer there from
          the start, with the dishonest mix; arms pin random,
          whole, nearest, oracle or datacenter viewers, with or without
          the seed's uplink shares by allocation, or set its policy alone.

The audience: a cell's viewers trickle in (`STRIMS_SIM_ARRIVALS` =
trickle: all of them within the stream's first third, at random) where
its scripted events come after they're in (TRICKLE), as a broadcast's
audience does; the collapse reproducers and the fixed-fault cells keep
every viewer at the start (t0), and the sims' tests keep it by default
(the testbed twin, CI and the sweeps). The
audience cells (`audience_cells`, in peers, robust, browsers and net) add
a scheduled event's burst into a warm swarm, an event's end (60 % leaving
within 10 s, gracefully and abruptly, as separate cells) and the two
together; strims-sim's run on stars and organic networks, where those
leaving can't strand the rest. The verdicts count each viewer from its own
join (simlab.verdict), so trickle cells need the stream to run past the last
arrival and its grace.

The scorecard, per cell, shows the seeds whose runs collapsed (8 unhealthy
seconds in a row lasting past the run's startup) under each, with a
Fisher exact test. One rule says which seconds are unhealthy, for both
sides: the verdict's (the push trees fail, too little is delivered, or
the lag is high or rising), or, where in some cell the sides ran
different swarm controllers, delivery and lag alone (the trees trigger
reads the legacy controller's push hits). The scorecard says when it is
the second, and which metrics it then holds for (unhealthy, collapses and
the spells', read from the seconds by that rule under their own names).
Then each metric's base and working-tree medians
and the paired effect over seeds: the geometric mean ratio of B to A for
rates and times, the mean difference for shares, with a 95 % t-interval. A metric moved when the interval excludes no change and the
effect passes its tie band; it is then marked better (+) or worse (-) by
the metric's direction, or changed (~) where no direction is better.
Wall time and memory move with whatever else loads the machine: they are
marked h when they move and left out of the totals.
Last, how many runs give
the same trace as A's at the same cell and seed, and the same reads where
both rows carry their digest (`reads_hash`: the trace covers what the nodes
did, so a change that moves only readers keeps it): all of them for a
change that leaves the sims' behaviour alone, and which cells differ when
only some do. Hard failures (a run without a row, a panic, memory past the
cell's budget) are listed first. Four seeds show direction, not effect sizes:
take what moves to the farm. Cheap cells run more seeds, and so do cells
that tip between healthy and collapsed by seed.

The sims' results catalog (hack/simlab/catalog.py) computes every score
here: the runs' tables go to the cache, the catalog indexes them (each
run's row and simlab.verdict's verdict), and its scoring macros
(hack/simlab/sql/scoring.sql, over METRICS) pair two arms' runs and give the
effects, collapse tests, traces and guardrails this script prints. A
session loads the macros as this script defines them, so a branch's
METRICS score its runs. golden.py checks the macros against the Python
scoring suite.py had at golden.py's REFERENCE.

`race` finds the best combination of the working tree's flags (a knob
naming them comma-separated, by default STRIMS_SIM_EXP): round
0 runs a two-level fractional factorial over them (each flag's main effect
free of two-flag interactions) at half the cells' seeds, then each round
keeps the better half at more seeds (all of them, then twice), and the
last few are confirmed at fresh seeds (1001 on). An arm scores, against
the base on the same seeds, by its collapsed runs over all cells, then by
the geometric mean over cells of its lag p99 ratio; it is out if a cell's
delivery falls significantly, a cell collapses more often (Fisher p under
0.05: a sum over cells would let one cell's losses buy another's gains),
a cell where the base never collapsed gets a lag p99, weak viewers' lag
p99, join p90 or caught-up p90 ratio (the viewers' own joins, with
arrivals) whose interval lies past 1.10, or defecting comes to pay more
(`defector_gain`), but for a cell where the dishonest hosts' median lag
p99 is at 1.5 live windows or past them in both arms (`live_window_ms`:
they read only what leaves their senders' windows, about two windows
late), which waives that guard. Rounds print their tables, each arm's
waived cells beside its guardrails, round 0 each flag's main effects,
and the confirmation each cell's collapses, lag p99 ratio and waivers,
as the arm score's line of the cell names them.

`--rank overhead` (race, farm, score) spends latency on bytes: arms rank
by collapsed runs, then by the geometric mean over cells of their wire
bytes per byte of the stream read (`wire_per_useful`, the sims' `up_*`
ledger). Lag up to the delivery target is the room a trade may spend: a
cell whose median lag p99 the base kept under `--lag-ceiling` (verdict.py's
DELIVERY_TARGET_MS, delivery's share of the 2 s glass-to-glass target) is
out when the arm's isn't, and no ratio guards lag below it unless
`--lag-budget` sets one.

`calibrate` scores the base against itself at other seeds (seeds 1..N
against N+1..2N, paired in order): what moves there is seed noise, an
upper bound on what a change that only perturbs the timeline shows, and
a metric that moves in it needs a wider tie band.

`farm` confirms flag sets on the sim farm (the main checkout's
hack/sim-farm, which keeps its config and state, also when this script
runs in a worktree). The farm builds commits, never the working tree, so
it runs one commit (`--ref`, default HEAD) with a matrix per cell whose
axes are the seeds (`--seeds` of them from `--first-seed`, every cell
alike) and the knob (`--knob`) at `off` and at each set, the tier's matrices in one
farm run (one boot of its instances, one tail). Each set is scored
against `off`, which stands for the base: with its flags off the commit
must reproduce the base's traces (`score` against a farm run of the base
shows whether it does). It prints each set's collapses and lag
p99 by cell, then its scorecard, against `off` or the set `--against`
names.
With `--refs` the arms are commits instead (the matrices' arms, no knob
axis), scored against the first. `--no-run` writes the matrices
(target/sim-suite/farm/RUN-NN.toml) and reports the rows the farm has
without launching anything: to quote them (`farm.py estimate`), or to run
several tiers' in one farm run (`farm.py run`) and report each after.

`score` scores arm B of one farm run against arm A of another (or the
same) run, paired by cell and seed: a new arm against base rows an earlier
run holds, without running the base again. RUN is the run's name as
`farm` prints it, ARM a `--refs` name or a `--sets` set (`off` for none).
`farm` keeps each run's index in the main checkout's
target/sim-suite/farm-runs/RUN.json once the farm has started the run, and
in farm-runs/pending/ until then (`--no-run`): the first `farm` or `score`
after the farm starts it moves it into place, and one whose run hasn't
started within a week is dropped. The index holds its cells as their
matrices ran them (name, sim, test, why, env and the slot's mem_gib), the
matrices' arms (name: commit), the seeds, the arm the others are scored
against (`base`), what the run asks (`--question`, for the sims'
catalog: hack/simlab/catalog.py) and for a `--sets` run its knob and
sets. A job's arm is named as hack/sim-db names it (simdb's
arm_label): in a run whose index has a knob, its set, the value its env
gives the knob; else its matrix's arm, a `--refs` name. So a `--sets`
run's arms are its sets alone, and a ref name never stands for one. A
run without an index is read as the cells of `--tier` and `--only` in the
order `farm` wrote them, which must be the run's, and its arms both ways,
its sets by `--knob`'s value: an ARM naming a set and a ref with other
rows is refused as ambiguous. A farm canary runs the first job of a
matrix (its settings the cell's, the first arm's over them, or a `--sets`
run's first value over both) with a stream simlab.suite's CANARY_SECS
long, so it starts every viewer with the seed and lets none leave where
the first job's audience wouldn't fit in it (an event, a trickle at a
rate, departures), and moves the first job's uplink steps and competing
uploads (`STRIMS_SIM_UP_SCALE`, `STRIMS_SIM_COMPETE`) that come later to
the stream's end, since strims-sim refuses a time past the run's end
(simlab.suite's canary_overrides).

`list` prints a tier's cells: each one's sim, test, audience (arrivals
and departures), seeds and settings.

`neutral` is the trace-neutral check of a change that adds a log or a
metric (simlab.neutral): the head (`--head`, HEAD by default: a commit,
which the evidence names, built from a tree that edits made while the
check runs can't reach; `.` for a snapshot of the working tree, untracked
files in) against each base (`--base`, by default the head's parents; a
merge commit against every parent as well), each commit built in a
worktree and target dir of its own, every cell (`--cells`: the audit's
nine by default, a suite tier, or cells) run at each seed under each with
every table and log on, and compared byte for byte: each run's trace and
reads, its row's fields, each table (`.zst` ones decompressed) and
series_meta. `--expect TABLE.COL` (or TABLE, `row`, `series_meta`)
allows what the change means to move; anything else that moved is
unexpected, reported with the rows and columns it moved in, and exits 1
(2 for a build or run that failed). `--renamed OLD=NEW` compares the
base's row field (or series_meta key) OLD with the head's NEW, a rename's
(fields.toml's `rename`) values alone. A commit's binaries and runs are kept
(target/neutral): a check against the same base runs the head alone. Its
runs take the shell's STRIMS_SIM_* settings under each cell's, and are
kept by them.

The tiers, cells and metrics, the local runs and the farm's matrices are
simlab.suite's (hack/simlab/suite.py), and the scorecards and arm scores
simlab.scoring's (hack/simlab/scoring.py): this script parses the
commands and prints what they give.
"""

import argparse
import hashlib
import itertools
import json
import math
import os
import shlex
import subprocess
import sys
import types
from pathlib import Path

HACK = Path(__file__).resolve().parents[1]
if str(HACK) not in sys.path:
    sys.path.insert(0, str(HACK))
from simlab import bootstrap, neutral, scoring, suite as lab, verdict  # noqa: E402


# --- race -------------------------------------------------------------------


def design(flags):
    """Round 0's arms: a two-level fractional factorial over `flags`, the
    first five crossed in full and each further one the product of three of
    them (resolution IV: main effects aren't aliased with two-flag
    interactions). The all-off arm, the base itself, is left out."""
    k = len(flags)
    n = min(k, 5)
    gens = list(itertools.combinations(range(n), 3))[: k - n]
    arms = []
    for i in range(2 ** n):
        bits = [(i >> j) & 1 for j in range(n)]
        bits += [bits[a] ^ bits[b] ^ bits[c] for a, b, c in gens]
        arm = tuple(f for f, b in zip(flags, bits) if b)
        if arm:
            arms.append(arm)
    return arms


def ranked(a):
    """scoring.arm_score's ranking, as --rank gives it, with --lag-budget's
    and --lag-ceiling's when ranked for overhead."""
    if a.rank != "overhead":
        return {"rank": a.rank}
    return {"rank": a.rank, "lag_budget": a.lag_budget, "lag_ceiling": a.lag_ceiling}


def few(xs):
    """The first three of `xs`, and an ellipsis for more."""
    return "; ".join(xs[:3]) + (" ..." if len(xs) > 3 else "")


def race_table(title, scores, per_cell=False):
    """A race round's table, its lines: each arm of `scores` ({arm, a flag
    tuple: scoring.ArmScore}) in rank order, with its collapsed runs, its
    ratios, the guardrails it broke and the guards its cells waived (a cell
    and metric each); with `per_cell`, each cell's collapses and lag p99
    ratio under it, and the cell's waivers and seeds without a verdict as
    the arm score's line of the cell names them (ArmScore.text). Under
    its title, the rule the scores' collapses were counted by where it is
    by outcome alone (ArmScore.collapse_rule: the race's one, race_rule)."""
    by_outcome = any(sc.collapse_rule == scoring.OUTCOME for sc in scores.values())
    out = [f"\n{title}: {len(scores)} arms", *([f"   {scoring.OUTCOME_TEXT}"] if by_outcome else []),
           f"   {'arm':58} collapsed (base)   p99 ratio  wire ratio   guardrails"]
    for arm in sorted(scores, key=lambda x: scores[x].rank_key):
        sc = scores[arm]
        p99, wire = scoring.ratio_text(sc.p99), scoring.ratio_text(sc.wire)
        waived = [f"{w['cell']} {w['metric']}" for w in sc.waivers]
        out.append(f"   {','.join(arm):58} {sc.collapsed:5} ({sc.base_collapsed:3})   {p99:>9}  {wire:>10}   "
                   f"{few(sc.broken) or 'ok'}" + (f"   waived {few(waived)}" if waived else ""))
        for c in sc.cells if per_cell else ():
            p99 = "-" if c["lag"] is None else f"x{c['lag']:.2f} [{c['lag_lo']:.2f},{c['lag_hi']:.2f}]"
            out.append(f"      {c['cell']:22} collapsed {c['ka']:>3} -> {c['kb']:>3} of {c['n']:<3}  lag p99 {p99}"
                       + "".join(f"  {scoring.waiver_text(w)}" for w in c.get("waivers") or [])
                       + scoring.unjudged_text(c))
    return out


def local_rule(cells, envs):
    """The collapse rule (scoring.rule_of) of local arms with the settings
    `envs` over `cells`: the catalog's job of a local run records its
    cell's settings alone."""
    return scoring.rule_of(envs, [c["env"] for c in cells])


def race_rule(cells, knob, arms):
    """The one collapse rule of a race of `arms` (flag tuples of `knob`,
    design's) and its base over `cells` (local_rule): every round's scores
    are counted by it, whichever arms the round keeps."""
    return local_rule(cells, [{}, *({knob: ",".join(arm)} for arm in arms)])


def race(a, cells, count, sha, base, sims, union):
    flags = [f.strip() for f in a.flags.split(",") if f.strip()]
    knob = a.knob.strip()
    tree = {sim: lab.tree_binary(sim, base[sim]) for sim in sims}
    rule = race_rule(cells, knob, design(flags))

    def arm_runs(arm, seeds):
        env = {knob: ",".join(arm)}
        tag = hashlib.sha1(json.dumps(sorted(env.items())).encode()).hexdigest()[:8]
        return {f"{label}~{tag}": (bin_dir, seeds, sim, env) for sim, (label, bin_dir) in tree.items()}

    def play(arms, seeds, title, per_cell=False):
        runs = {label: (bin_dir, seeds, sim, {}) for sim, (label, bin_dir) in base.items()}
        labels = {}
        for arm in arms:
            r = arm_runs(arm, seeds)
            labels[arm] = list(r)
            runs.update(r)
        rows, failures = lab.run_cells(cells, runs, a.slots, a.mem_gib)
        base_rows = union(rows, [label for label, _ in base.values()])
        scores = {arm: scoring.arm_score(cells, base_rows, union(rows, labels[arm]), **ranked(a), collapse_rule=rule)
                  for arm in arms}
        print("\n".join(race_table(title, scores, per_cell)))
        for f in failures:
            print("   FAILURE " + f)
        sys.stdout.flush()
        return scores

    upto = lambda mult: (lambda c: list(range(1, max(2, math.ceil(count(c) * mult)) + 1)))
    arms = design(flags)
    scores = play(arms, upto(0.5), "round 0 (fractional factorial, half the seeds)")
    # Main effects: the mean with a flag on less the mean with it off.
    print("\nmain effects (round 0): log p99 ratio, collapsed runs, arms out")
    for f in flags:
        on = [scores[x] for x in arms if f in x]
        # The base itself, all off.
        base_arm = types.SimpleNamespace(collapsed=scores[arms[0]].base_collapsed, p99=1.0, breaks=[])
        off = [scores[x] for x in arms if f not in x] + [base_arm]
        lp = lambda xs: sum(math.log(x.p99) for x in xs if x.p99) / max(1, sum(1 for x in xs if x.p99))
        col = lambda xs: sum(x.collapsed for x in xs) / max(1, len(xs))
        out = lambda xs: sum(1 for x in xs if x.breaks) / max(1, len(xs))
        print(f"   {f:18} {lp(on) - lp(off):+.3f}   {col(on) - col(off):+6.2f}   {out(on):.0%} vs {out(off):.0%}")
    for mult in (1.0, 2.0):
        live = sorted(arms, key=lambda x: scores[x].rank_key)
        live = [x for x in live if not scores[x].breaks] or live[:1]
        arms = live[: max(a.keep, math.ceil(len(live) / 2))]
        scores = play(arms, upto(mult), f"round at {mult:g}x the seeds")
    best = sorted(arms, key=lambda x: scores[x].rank_key)[: a.keep]
    fresh = lambda c: list(range(1001, 1001 + max(2, count(c))))
    play(best, fresh, "confirmation at fresh seeds", per_cell=True)


def farm(a, cells):
    arms = {n.strip(): r.strip() for n, r in (x.split("=", 1) for x in a.refs.split(","))} if a.refs else None
    m = lab.write_matrices(
        cells, range(a.first_seed, a.first_seed + a.seeds), arms=arms,
        sets=None if a.refs else [x.strip() for x in a.sets.split(";") if x.strip()], ref=a.ref,
        knob={lab.SIM: a.knob.strip()}, env=a.env,
        question=a.question, against=a.against.strip() if a.against else None, no_off=a.no_off)
    name, index = m.name, m.index
    arms, base = index["arms"], index["base"]
    values = list(arms) if a.refs else index["values"]
    sha = next(iter(arms.values()))
    if not a.no_run:
        lab.place_index(name, index, True)
        print(f"farm run {name}: {len(cells)} matrices, {len(values)} arms x {len(index['seeds'])} seeds",
              file=sys.stderr)
        # One run for the tier: one boot of its instances, and one tail.
        farm_py = lab.farm_root() / "hack" / "sim-farm" / "farm.py"
        subprocess.run([sys.executable, str(farm_py), "run", *(x.path for x in m.matrices),
                        *shlex.split(a.farm_args)])
        if not lab.farm_started(name, len(cells)):
            lab.place_index(name, index, False)
    rows = lab.farm_rows(name, cells, index.get("knob"))
    others = [v for v in values if v != base]
    # A --refs arm is its own commit; a --sets arm runs the one commit.
    label = (lambda v: f"{arms[v][:8]} {v}") if a.refs else (lambda v: f"{sha[:8]} {v}")
    # Every arm of the run by the one rule; one arm's is its own query's.
    rule = scoring.collapse_rule(rows[base], *(rows[v] for v in others)) if len(others) > 1 else None
    for v in others:
        title = f"{label(v)} against {label(base)}" if a.refs else f"{v} against {base} at {sha[:8]}"
        print(scoring.arm_score(cells, rows[base], rows[v], title, **ranked(a), collapse_rule=rule).text(), end="")
    for v in others:
        print()
        print(scoring.scorecard(cells, rows[base], rows[v], label(base), label(v), a.all, collapse_rule=rule).text(),
              end="")


def list_cells(a):
    """`list`: each cell of the tier (every tier's without one), with its
    audience and settings, the base envs' common keys left out."""
    common = lab.SS_BASE
    for tier in [a.tier] if a.tier else lab.TIERS:
        cells = lab.cells(tier, a.only.split(",") if a.only else None)
        print(f"{tier}: {len(cells)} cells")
        for c in cells:
            env = dict(c["env"])
            arrivals = env.pop(lab.ARRIVALS[c["sim"]], "t0")
            depart = env.pop(lab.DEPART[c["sim"]], "")
            rest = " ".join(f"{short(k)}={v}" for k, v in sorted(env.items()) if common.get(k) != v)
            print(f"   {c['name']:32} {c['sim']:10} {c['test']:46} {arrivals:15} {depart or '-':16} "
                  f"seeds {c['seeds'] or '-':<3} {rest}")


def short(k):
    """A knob's name without its sim's prefix."""
    for p in ("STRIMS_SIM_CAL_", "STRIMS_SIM_"):
        if k.startswith(p):
            return k[len(p):]
    return k


def score(a, cells):
    knob = {lab.SIM: a.knob.strip()} if a.knob else None
    lab.settle_indexes()
    picked = []
    for arg in (a.a, a.b):
        run, sep, arm = arg.rpartition(":")
        if not sep or not run:
            sys.exit(f"{arg!r} isn't RUN:ARM")
        index = lab.farm_index(run)
        index = json.loads(index.read_text()) if index.exists() else None
        run_cells = index["cells"] if index else cells
        picked.append((run_cells, lab.arm_rows(run, run_cells, arm, index, knob)))
    (a_cells, a_rows), (b_cells, b_rows) = picked
    names = {c["name"] for c in a_cells}
    both = [c for c in b_cells if c["name"] in names]
    if a.only:
        both = [c for c in both if c["name"] in set(a.only.split(","))]
    if a.rank == "overhead":
        print(scoring.arm_score(both, a_rows, b_rows, f"{a.b} against {a.a}", **ranked(a)).text(), end="")
        print()
    print(scoring.scorecard(both, a_rows, b_rows, a.a, a.b, a.all).text(), end="")


def neutral_check(a):
    """`neutral`: simlab.neutral.check's report, its exit status this
    script's."""
    try:
        cells = neutral.cell_set(a.cells)
        seeds = [int(s) for s in a.seeds.split(",") if s.strip()]
    except ValueError as e:
        sys.exit(f"neutral: {e}")
    try:
        report = neutral.check(a.base, a.head, cells, seeds, a.expect, a.slots, a.mem_gib, renamed=a.renamed)
    except (neutral.GitError, ValueError) as e:
        sys.exit(f"neutral: {e}")
    print(json.dumps(report.json(), indent=1) if a.json else report.text(), end="\n" if a.json else "")
    sys.exit(report.exit_code())


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    cal = sub.add_parser("calibrate")
    cal.add_argument("--base", default="main")
    cal.add_argument("--tier", default="peers", choices=sorted(lab.TIERS))
    cal.add_argument("--seeds", type=int, default=4)
    cal.add_argument("--slots", type=int, default=max(1, (os.cpu_count() or 2) - 1))
    cal.add_argument("--mem-gib", type=float, default=40)
    cal.add_argument("--only", help="cells, comma-separated")
    cal.add_argument("--rebuild", action="store_true")
    r = sub.add_parser("run")
    r.add_argument("--base", default="main")
    r.add_argument("--tier", default="peers", choices=sorted(lab.TIERS))
    r.add_argument("--seeds", type=int, default=4)
    r.add_argument("--slots", type=int, default=max(1, (os.cpu_count() or 2) - 1))
    r.add_argument("--mem-gib", type=float, default=40)
    r.add_argument("--only", help="cells, comma-separated")
    r.add_argument("--rebuild", action="store_true", help="rebuild the base's binaries")
    r.add_argument("--all", action="store_true", help="every metric, ties too")
    r.add_argument("--tree-env", action="append", default=[], metavar="KEY=VALUE",
                   help="set for the working tree's runs only, e.g. a knob that turns a change on")
    rc = sub.add_parser("race")
    rc.add_argument("--flags", required=True, help="the flags to race, comma-separated")
    rc.add_argument("--knob", default=lab.DEFAULT_KNOB,
                    help="the environment knob that takes the flags")
    rc.add_argument("--base", default="main")
    rc.add_argument("--tier", default="peers", choices=sorted(lab.TIERS))
    rc.add_argument("--seeds", type=int, default=4)
    rc.add_argument("--slots", type=int, default=max(1, (os.cpu_count() or 2) - 1))
    rc.add_argument("--mem-gib", type=float, default=40)
    rc.add_argument("--only", help="cells, comma-separated")
    rc.add_argument("--rebuild", action="store_true")
    rc.add_argument("--keep", type=int, default=3, help="arms the confirmation keeps")
    fc = sub.add_parser("farm")
    fc.add_argument("--sets", help="flag sets, ;-separated, each comma-separated")
    fc.add_argument("--refs", help="commits instead, name=ref,...: the matrices' arms, the first the base")
    fc.add_argument("--knob", default=lab.DEFAULT_KNOB,
                    help="the environment knob that takes a set")
    fc.add_argument("--ref", default="HEAD", help="the commit the farm builds")
    fc.add_argument("--tier", default="peers", choices=sorted(lab.TIERS))
    fc.add_argument("--seeds", type=int, default=32, help="seeds per cell, every cell alike")
    fc.add_argument("--first-seed", type=int, default=2001)
    fc.add_argument("--against", help="the set or arm the others are scored against (off, or the first ref)")
    fc.add_argument("--question", help="what the run asks, kept in its index (the sims' catalog's experiments)")
    fc.add_argument("--only", help="cells, comma-separated")
    fc.add_argument("--all", action="store_true", help="every metric, ties too")
    fc.add_argument("--farm-args", default="", help="more arguments for farm.py run")
    fc.add_argument("--no-run", action="store_true",
                    help="write the matrices and report the rows the farm has, launching nothing")
    fc.add_argument("--no-off", action="store_true", help="run only the sets given, not `off` beside them")
    sc = sub.add_parser("score")
    sc.add_argument("a", metavar="RUN:ARM", help="the base: a farm run's name and one of its arms")
    sc.add_argument("b", metavar="RUN:ARM", help="the arm scored against it")
    sc.add_argument("--tier", default="peers", choices=sorted(lab.TIERS),
                    help="a run's cells when it has no index: the tier it ran")
    sc.add_argument("--only", help="cells, comma-separated (the run's, when it has no index)")
    sc.add_argument("--knob", help="the knob that took the sets of a --sets run without an index "
                                   f"(default {lab.DEFAULT_KNOB}; an index names its own)")
    sc.add_argument("--all", action="store_true", help="every metric, ties too")
    ls = sub.add_parser("list")
    ls.add_argument("--tier", choices=sorted(lab.TIERS), help="one tier (default: every one)")
    ls.add_argument("--only", help="cells, comma-separated")
    nt = sub.add_parser("neutral")
    nt.add_argument("--base", action="append", default=[], metavar="REF",
                    help="a commit the head is checked against (default: the head's parents)")
    nt.add_argument("--head", default="HEAD", help="the commit checked, or . for the working tree (default HEAD)")
    nt.add_argument("--cells", default=neutral.DEFAULT_SET,
                    help=f"a cell set ({', '.join(neutral.SETS)}), a tier, or cells, comma-separated")
    nt.add_argument("--seeds", default=",".join(map(str, neutral.SEEDS)), help="comma-separated")
    nt.add_argument("--expect", nargs="+", action="extend", default=[], metavar="TABLE[.COL]",
                    help="what the change means to move: a table, row or series_meta, or one column or key")
    nt.add_argument("--renamed", nargs="+", action="extend", default=[], metavar="OLD=NEW",
                    help="a row field or series_meta key the base writes as OLD and the head as NEW")
    nt.add_argument("--json", action="store_true", help="the report as JSON")
    nt.add_argument("--slots", type=int, default=None, help="runs at once (default: the cores but one)")
    nt.add_argument("--mem-gib", type=float, default=None,
                    help="the runs' memory budget (default: three quarters of what is available)")
    for p in (cal, r, rc, fc):
        p.add_argument("--env", action="append", default=[], metavar="KEY=VALUE",
                       help="set for every arm's runs, as part of each cell")
    for p in (rc, fc, sc):
        p.add_argument("--rank", choices=("lag", "overhead"), default="lag",
                       help="rank arms after collapses by lag p99, or by wire bytes per useful byte")
        p.add_argument("--lag-budget", type=float, default=None,
                       help="with --rank overhead: a ratio guarding lag below the ceiling (none by default)")
        p.add_argument("--lag-ceiling", type=float, default=verdict.DELIVERY_TARGET_MS,
                       help="with --rank overhead: the lag p99 (ms) a cell under it must stay under "
                            "(delivery's share of the latency target, simlab.verdict's)")
    a = ap.parse_args()

    if a.cmd == "list":
        list_cells(a)
        return
    if a.cmd == "neutral":
        neutral_check(a)
    only = a.only.split(",") if a.only else None
    if a.cmd == "score":
        score(a, lab.cells(a.tier, only))
        return
    cells = lab.cells(a.tier, only, a.env)
    if a.cmd == "farm":
        farm(a, cells)
        return
    count = lambda c: c["seeds"] or a.seeds
    seeds = lambda c: list(range(1, count(c) + 1))
    sha = lab.git("rev-parse", a.base)
    sims = sorted({c["sim"] for c in cells})
    base = {sim: lab.base_binary(sha, sim, a.rebuild) for sim in sims}
    union = lambda rows, labels: {k: r for label in labels for k, r in rows[label].items()}
    if a.cmd == "race":
        race(a, cells, count, sha, base, sims, union)
        return
    if a.cmd == "calibrate":
        both = lambda c: list(range(1, 2 * count(c) + 1))
        runs = {label: (bin_dir, both, sim, {}) for sim, (label, bin_dir) in base.items()}
        rows, failures = lab.run_cells(cells, runs, a.slots, a.mem_gib)
        every = union(rows, runs)
        per = {c["name"]: count(c) for c in cells}
        b = {(c, s - per[c]): r for (c, s), r in every.items() if s > per[c]}
        a_rows = {k: r for k, r in every.items() if k[1] <= per[k[0]]}
        report = lambda: scoring.scorecard(cells, a_rows, b, f"{a.base} {sha[:8]} at seeds 1..N",
                                           "the same at seeds N+1..2N", True, traces=False)
    else:
        tree = {sim: lab.tree_binary(sim, base[sim]) for sim in sims}
        # The working tree's knobs name its rows apart from the same binary's
        # without them.
        env = dict(kv.split("=", 1) for kv in a.tree_env)
        if env:
            tag = hashlib.sha1(json.dumps(sorted(env.items())).encode()).hexdigest()[:8]
            tree = {sim: (f"{label}~{tag}", bin_dir) for sim, (label, bin_dir) in tree.items()}
        runs = {label: (bin_dir, seeds, sim, {}) for sim, (label, bin_dir) in base.items()}
        runs.update({label: (bin_dir, seeds, sim, env) for sim, (label, bin_dir) in tree.items()})
        rows, failures = lab.run_cells(cells, runs, a.slots, a.mem_gib)
        a_rows = union(rows, [label for label, _ in base.values()])
        b_rows = union(rows, [label for label, _ in tree.values()])
        tree_labels = ", ".join(label for label, _ in tree.values())
        knobs = " ".join(a.tree_env)
        report = lambda: scoring.scorecard(cells, a_rows, b_rows, f"{a.base} {sha[:8]}",
                                           f"working tree ({tree_labels}){' with ' + knobs if knobs else ''}",
                                           a.all, collapse_rule=local_rule(cells, [{}, env]))
    if failures:
        print("FAILURES")
        for f in failures:
            print("  " + f)
    print(report().text(), end="")
    if failures:
        sys.exit(1)


def __getattr__(name):
    """simlab.suite's names (the tiers, metrics, runs and farm matrices this
    script's commands call), else simlab.scoring's (its scorecards and arm
    scores), for the scripts that read them here."""
    if hasattr(lab, name):
        return getattr(lab, name)
    return getattr(scoring, name)


if __name__ == "__main__":
    bootstrap.engine(__file__)
    main()
