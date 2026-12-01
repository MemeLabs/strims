#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The upload meters' replay TEST: meters that are settled, scored once on
recorded swarm sims that none was written on (replay_dev.py's corpus is the
one they were).

    hack/looped-meter/replay_test.py build [--commit SHA]
    hack/looped-meter/replay_test.py plan
    hack/looped-meter/replay_test.py sims
    hack/looped-meter/replay_test.py run --weights NAME=PATH [...] [--meters [NAME=]METER@SHA ...] --note "<what>"
    hack/looped-meter/replay_test.py run --restart REASON --weights ... --note "<what>"
    hack/looped-meter/replay_test.py score DIR

A meter is a weights file or a program, the meter METER of meter_bench at the
commit SHA (replay_dev.py's docs): weights are read by the frozen bench, and
a program's bench is built and runs in replay_dev.py's sandboxes. `--test
NAME` before the command names one of TESTS, whose name is its records' and
files'; the rest of this says `replay-test`, the first's.

TEST's runs are constants here and no flag moves them. Each is a strims-sim
run made new at CORPUS_COMMIT with the DEV corpus's environment
(replay_dev.py's CORPUS_ENV: no hostile viewers, sim logs on), over its four
stacks and two uplink buckets, in three groups:

  reserved  star-3-5, halve-7-20, thin-15-10 and mesh6-15-5 (the cells
            replay_dev.py keeps from its corpus), seeds 9-16: 256 runs
  new-rate  star-7 and star-15 at 11, 13, 16 and 22 Mbit/s, the nominal
            rate of no cell of DEV's, a star's, a step's, a QoS limit's or a
            WAN's, seeds 9-12: 256 runs (what competing uploads leave of the
            20 Mbit/s of DEV's varying WAN cells is no nominal rate, and may
            pass any of these)
  new-seed  star-7-10, star-15-10, wan-residential-seed and star-31-20,
            DEV's own cells, seeds 9-12: 128 runs

640 runs, none of them DEV's, VALIDATION's or another TEST's, all of seeds
from replay_dev.RESERVED_SEED on. Every command runs `spec_check` first, which
refuses a list that isn't these, each run whole (its name, group, family,
rates, test and settings, by SPEC_SHA, the sha256 in TESTS), or shares a name
with those, and a corpus made of another is refused too. replay_dev.py refuses
a corpus that holds one of the reserved cells or seeds.

# The rules

- TEST runs once for the repository, on one record every checkout shares:
  `run` charges it before any replay, a second is refused whatever the first
  ended with, and it is scored once. A crash counts: the same TEST, with its
  weights, programs, benches, tool and directory, goes on from the replays
  its record holds (`run` again with the same arguments, or `score` once the
  replays are whole), and nothing else does. A record that is lost or cut short is
  refused where its traces are (the start's marker and per-run.json beside
  the truth, replay-test/, DIR), never begun again.
- Meters are settled before `run`, on DEV and VALIDATION alone. TEST says
  what they make of cells and seeds they were not written on, and its result
  decides nothing but what is reported.
- The truth is never printed. A run's numbers are in the truth's directory
  (per-run.json) alone; the tables are aggregates over groups of MIN_RUNS
  runs or more, and nothing is printed or written until every one of them is
  in, so a failure says none.
- The sims' raw tables hold the truth, and are deleted once a batch's files
  are made.

# The commands

`build --commit` builds a program's bench (up to 14 minutes); `run` gives it
60 s. `build` alone names the frozen one. `plan` prints TEST's runs, the sims' estimated wall and disk (the batches'
sizes and the DEV runs' times) and where the corpus and the record stand,
and changes nothing.

`sims` makes TEST's runs, resumably (a call stops taking work at CALL_LIMIT
and exits 3, and the next goes on), in the repository's shared
replay-test-truth/ directory ($(git rev-parse --path-format=absolute
--git-common-dir)/looped-meter/) and this checkout's
target/looped-meter/replay-test/. It builds the sim binary at CORPUS_COMMIT
(simlab.suite's base_binary, its label and build record checked against
SIM_LABEL), then shows that it makes DEV's runs: a run of star-7-10, a DEV
cell, per stack (CONTROL) goes through the whole pipeline, sim to lines, and
its lines and facts must be, byte for byte, the DEV corpus's of the same
runs (their sha256s in its manifest). It does so once a binary and sim_obs.py
(both sha256s, in meta.json's control). DEV's TCP runs are of a sim_obs.py that
placed a stream's frames otherwise (its docs), so this one's stop at the
control: no TEST's corpus can be made until DEV's, which it is checked against,
is made again by this one. A corpus under way is one sim_obs.py's, which its
meta names, and a call with another is refused. Then TEST's runs, a batch at a
time: sims, folded into a private lake the batch deletes, and the lines, facts
and truth made from it by sim_obs.py as DEV's are. A run whose observations
sim_obs.py refuses (a viewer's link past its first) has no lines: it is left
out, recorded in refused.json, and counted by group, as is one without a
sample any meter could be scored on; whatever else is wrong with a run (frames
that aren't where its lines put them, by its tally: sim_obs.wrong) fails the
call. Once every run is made or left out the manifest is written and the
files' order and times made their ids'. With a whole corpus, `sims` makes the
lines and facts a checkout lacks or has changed again (linked from another,
else their sims run again after the control) and refuses any that aren't the
manifest's: the corpus needs no checkout. Another sim_obs.py than the corpus's
(the manifest's sim_obs_sha256; a corpus without one is of the older placement)
is held to both the control and the manifest, so nothing it makes otherwise is
mixed in: those lines can be linked, or made again at a commit whose sim_obs.py
is the corpus's, and the older placement's TCP runs only so. A file that isn't
whole (lines that don't reach their end) isn't made, and everything is on disk
before the manifest is.

It makes:
  obs/test/<id>.jsonl, <id>.json   a run's observation lines and facts
                      (replay_dev.py's, its ids an HMAC by this corpus's own
                      salt, names nothing), in this checkout
  <git dir>/looped-meter/replay-test-truth/
    test/<id>.json    what a run is scored against (replay_dev.py's, but the
                      hand net's reading, which `run` reads)
    salt, map.json    the ids' salt, and by id each run's name, its group and
                      its nominal uplink ([[from second, Mbit/s], ...]): no
                      file elsewhere says a run's cell or rate, and nothing
                      printed but the tables' group=, family= and rate= rows
    meta.json         the spec's and binary's provenance
    refused.json      runs left out, and why
    manifest.json     once whole: each run's three files' sha256s; every
                      later use checks them
    started.json      once TEST has started: its start's record
    per-run.json      once scored: each run's scores (never printed)

No study/ is made: nobody studies TEST's inputs. The sims use this checkout's
target/sim-suite for the binary and 60 GB of free space in all.

`run` takes two meters or more, one of them the weights looped.json: the hand
net DEV's corpus was made with (its manifest's hand_sha256), so that main's
columns and the hand net's are put beside the candidates. NAME is 1-14
letters, digits, - or _, a program's its meter's unless another is given. It
refuses before anything is spent: a corpus that isn't whole, a file that
isn't the manifest's, a meter its bench refuses, a program whose sandbox or
canary fails (replay_dev.py's, the canary on TEST's own lines), a program
whose kept bench isn't what its commit, built again from nothing, makes (some
90 s a commit, at the start alone), other meters than a TEST already started
with, and a second TEST. It replays the hand net, and leaves out the runs it
reads nothing to score in, counted by group in the tables and held by the
start's record. It replays every program over every run, and each must be
whole, its readings deleted unread: one that can't finish costs nothing. Then
it records the start (the charge) in replay-test.jsonl (below), marks it beside
the truth (started.json), copies the weights and the benches (meter_bench the
frozen one, benches/NAME a program's) into DIR (this checkout's
target/looped-meter/replay-test/run) and replays every run with every meter
(`meter_bench replay` by DIR's copies alone, one process a run). A pass of
replays whose bench isn't the record's when it ends is discarded; else the
record takes a sha256 of every file of DIR/readings, and a call that finds
others there discards them all. A call that can't finish
the replays in CALL_LIMIT exits 3, and the next with the same arguments goes
on. Once they are whole they are scored: the record takes the readings'
sha256 and the scores' files', all on disk before it, then the tables are
written and printed.
`score DIR`, the recorded directory's in its own checkout, scores whole
replays a failed call left, and once TEST is scored prints the same tables
again: other readings, bench, tool, corpus or scores are refused, and no file
of the scores is written over. A restart (`--restart REASON`) is for a defect
of the bench or of this tool found before any score (a replay that can't
complete): it reruns the replays from nothing, with the same weights and the
same programs, on a bench or tool the record doesn't hold, and is refused once
TEST is scored, with other weights or programs or without a change, or with no
reason. The bench it is for is the frozen one. A program is settled at the
start, its meter, commit and bench's sha256, and no resume or restart takes
another: that could be one tuned on the readings the start left.

The record is <git dir>/looped-meter/replay-test.jsonl, appended to and
never edited: a start, passes of replays, failed calls, restarts and the
scoring. A start, a restart and the scoring hold the weights' sha256s; those
and a pass of replays hold, of programs, the meter, commit and bench's sha256
(meters). A line that isn't a record stops every call. Copies of the tables
and summary are in <git dir>/looped-meter/replay-test/.

# The scores

replay_dev.py's: its samples (the hand net's reading known, read by `run`),
its scorer (e10, e50, e90, in25, low, high, over, under and |e50| over a
run, medians over runs), its MIN_RUNS and groups: pooled, bucket, stack, stack
and bucket together, links, group (reserved, new-rate, new-seed), rate, family
and after a step, each meter beside main's capacity and budget.
"""

import argparse
import bisect
import hashlib
import hmac
import json
import multiprocessing
import os
import re
import secrets
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor, as_completed
from datetime import datetime, timezone
from pathlib import Path
from typing import Callable, NamedTuple

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent))
import dev_run  # noqa: E402
import replay_dev as rd  # noqa: E402
import sim_obs  # noqa: E402
from dev_run import Failed, read_json, sha256, size, spawn  # noqa: E402
from replay_dev import CORPUS_COMMIT, file_sha  # noqa: E402

REPO = rd.REPO

RESERVED_SEEDS = tuple(range(9, 17))
NEW_SEEDS = (9, 10, 11, 12)
NEW_RATES = (11, 13, 16, 22)
NEW_RATE_VIEWERS = (7, 15)
NEW_SEED_CELLS = ("star-7-10", "star-15-10", "wan-residential-seed", "star-31-20")

# The sim binary: strims-sim's test binary at CORPUS_COMMIT, whose build
# inputs (simlab.suite's build_key) name its label.
SIM_LABEL = "strims-sim-00ac891bbbc0"

# Limits, seconds.
CALL_LIMIT = 12 * 60
BUILD_LIMIT = dev_run.BUILD_LIMIT
FRESH_LIMIT = dev_run.FRESH_LIMIT
REPLAY_LIMIT = rd.REPLAY_LIMIT
# A batch's runs, and the sims at once.
BATCH = 48
SLOTS = 9
# The disk a run's lines and facts take, and a batch's sims' tables, about.
RUN_BYTES = 4 << 20
BATCH_BYTES = 3 << 30
# The sims a batch's overhead adds, as a share of its sims' wall: fold, index
# and the lines.
OVERHEAD = 1.35
UNFINISHED = 3
NAME = re.compile(r"[A-Za-z0-9_-]{1,14}")
RESERVED_NAMES = ("main_capacity", "main_budget")
# A run's facts' and truth's keys.
FACTS = {"split", "stack", "bucket", "links", "units", "secs"}
TRUTH = {"rows", "wrote", "checks", "unplaced"}
# No readings' sha256.
NOTHING = hashlib.sha256().hexdigest()
# What a run left out of the corpus is left out for.
RELINKED = "a viewer's link past its first"
UNSCORABLE = "no sample to score"
QUIET = "no sample the hand net reads"

# --- the spec ------------------------------------------------------------------

BASE = {"STRIMS_SIM_JOB": "1", "STRIMS_SIM_TCP": "1", "STRIMS_SIM_SERIES": "1"}
STAR = {
    **BASE,
    "STRIMS_SIM_CAL_MESH": "full",
    "STRIMS_SIM_CHUNK": "4096",
    "STRIMS_SIM_MUNRO": "32768",
}
TRICKLE = {"STRIMS_SIM_ARRIVALS": "trickle"}


def star_env(viewers, rate, **env):
    """A star's env (simlab.suite's robust tier's)."""
    return {
        **STAR,
        "STRIMS_SIM_CAL_VIEWERS": str(viewers),
        "STRIMS_SIM_CAL_SEED_UP_MBIT": str(rate),
        "STRIMS_SIM_CAL_SECS": "60",
        **env,
    }


def spec_cells():
    """{cell: {"group", "family", "rates", "seeds", "test", "env"}} of TEST."""
    star = "calibration_star"
    out = {
        "star-3-5": ("reserved", "star", ((0, "5"),), star, star_env(3, 5, **TRICKLE)),
        "halve-7-20": (
            "reserved",
            "halve",
            ((0, "20"), (30, "10")),
            star,
            star_env(7, 20, STRIMS_SIM_CAL_SECS="70", STRIMS_SIM_CAL_SEED_UP_SCALE="30:0.5"),
        ),
        "thin-15-10": ("reserved", "thin", ((0, "10"),), star, star_env(15, 10, STRIMS_SIM_CAL_VIEWER_UP_MBIT="3")),
        "mesh6-15-5": (
            "reserved",
            "mesh6",
            ((0, "5"),),
            star,
            star_env(15, 5, STRIMS_SIM_CAL_MESH="mesh6", **TRICKLE),
        ),
    }
    for v in NEW_RATE_VIEWERS:
        for r in NEW_RATES:
            out[f"star-{v}-{r}"] = ("new-rate", "star", ((0, str(r)),), star, star_env(v, r, **TRICKLE))
    for cell in NEW_SEED_CELLS:
        family, rates = rd.CELLS[cell]
        if cell == "wan-residential-seed":
            test, env = "wan_residential_seed_adaptive_uncapped", {**BASE, **TRICKLE}
        else:
            v, r = cell.split("-")[1:]
            test, env = star, star_env(int(v), int(r), **TRICKLE)
        out[cell] = ("new-seed", family, rates, test, env)
    return {
        cell: {
            "group": group,
            "family": family,
            "rates": rates,
            "seeds": RESERVED_SEEDS if group == "reserved" else NEW_SEEDS,
            "test": test,
            "env": {**env, **rd.CORPUS_ENV},
        }
        for cell, (group, family, rates, test, env) in out.items()
    }


# The DEV cell the control's runs are of, whatever the TEST's cells.
CONTROL_CELL = "star-7-10"
CONTROL = spec_cells()[CONTROL_CELL]


def cell_rule(cell, c):
    """Whether a cell of a group is one the group may hold."""
    nominal = {r for _, rates in rd.CELLS.values() for _, r in rates}
    reserved = cell in rd.RESERVED_CELLS
    dev = cell in rd.CELLS
    if c["group"] == "reserved":
        return reserved and not dev and tuple(c["seeds"]) == RESERVED_SEEDS
    if c["group"] == "new-rate":
        v, r = cell.split("-")[1:]
        ok = not reserved and not dev and int(v) in NEW_RATE_VIEWERS and tuple(c["seeds"]) == NEW_SEEDS
        return ok and int(r) in NEW_RATES and r not in nominal and c["rates"] == ((0, r),)
    return c["group"] == "new-seed" and cell in NEW_SEED_CELLS and dev and tuple(c["seeds"]) == NEW_SEEDS


class Spec(NamedTuple):
    """A TEST: the groups of its runs, its cells ({cell: {"group", "family",
    "rates", "seeds", "test", "env"}}), whether a cell follows its group's
    rule, and spec_sha() of its runs: a list that differs in any run's name,
    group, family, rates, test or settings, or lacks one, isn't it."""

    groups: tuple
    cells: dict
    rule: Callable
    sha: str


# The TESTs by name. A TEST's name is its lock's, its record's and its files':
# NAME.jsonl, NAME-truth/ and NAME/ beside the ledger, NAME/ in a checkout.
TESTS = {
    "replay-test": Spec(
        groups=("reserved", "new-rate", "new-seed"),
        cells=spec_cells(),
        rule=cell_rule,
        sha="75969e2a4adb3377d56030adacdf5964db1d84b701cfc6a17c4a85bac919e164",
    ),
}


def choose(name):
    """Makes the TEST `name` the one everything here is of."""
    global TEST, GROUPS, CELLS, RULE, SPEC_SHA
    TEST, (GROUPS, CELLS, RULE, SPEC_SHA) = name, TESTS[name]


choose("replay-test")


def names(cells):
    """The names of the runs of `cells`."""
    each = ((cell, seed) for cell, c in cells.items() for seed in c["seeds"])
    return {f"{cell}-{stack}-{bucket}-s{seed}" for cell, seed in each for stack in rd.STACKS for bucket in rd.BUCKETS}


def spec_check():
    """Refuses a TEST that isn't its rules' (the module's docstring), or
    shares a run with DEV, VALIDATION or another TEST."""
    for cell, c in CELLS.items():
        if not RULE(cell, c) or min(c["seeds"]) < rd.RESERVED_SEED:
            raise Failed(f"the {c['group']} runs hold a cell, a rate or a seed that isn't TEST's")
    if spec_sha() != SPEC_SHA:
        raise Failed("the runs aren't TEST's: one is missing, or its settings, rates or family are others")
    mine = names(CELLS)
    for split in rd.SPLITS:
        if mine & {i.name for i in rd.runs(split, b"").values()}:
            raise Failed(f"a run of {TEST}'s is one of {split}'s")
    for other, spec in TESTS.items():
        if other != TEST and mine & names(spec.cells):
            raise Failed(f"a run of {TEST}'s is one of {other}'s")


class Run(rd.Run):
    """A run of TEST: its name, which the truth's directory alone holds, and
    its id, which names its files everywhere else."""

    def __init__(self, cell, stack, bucket, seed, salt=b""):
        c = CELLS[cell]
        self.split, self.cell, self.stack, self.bucket, self.seed = "test", cell, stack, bucket, seed
        self.group, self.family, self.rates = c["group"], c["family"], c["rates"]
        self.name = f"{cell}-{stack}-{bucket}-s{seed}"
        self.id = "r" + hmac.new(salt, self.name.encode(), "sha256").hexdigest()[:16]


def settings(cell):
    """The test and settings of a cell of TEST's, or the control's."""
    return CONTROL if cell == CONTROL_CELL and cell not in CELLS else CELLS[cell]


def sim_env(run):
    """The sim's settings of a run (no STRIMS_ variable but these, the seed
    and the output directory)."""
    env = settings(run.cell)["env"]
    return {**env, "STRIMS_SIM_RTC": "off" if run.stack == "tcp" else run.stack, "STRIMS_SIM_UPLINK_BURST": run.bucket}


def everything(salt):
    """{id: Run} of TEST, in the ids' order."""
    spec_check()
    out = {}
    for cell, c in CELLS.items():
        for stack in rd.STACKS:
            for bucket in rd.BUCKETS:
                for seed in c["seeds"]:
                    run = Run(cell, stack, bucket, seed, salt)
                    if run.id in out:
                        raise Failed("two runs have an id")
                    out[run.id] = run
    return dict(sorted(out.items()))


def listed():
    """TEST's runs, in the list's order, their ids without a salt."""
    for cell, c in CELLS.items():
        for stack in rd.STACKS:
            for bucket in rd.BUCKETS:
                for seed in c["seeds"]:
                    yield Run(cell, stack, bucket, seed)


def spec_sha():
    """The sha256 of what the corpus is made from: the sims' commit and
    binary, and every run whole."""
    runs = [[i.name, i.group, i.family, i.rates, CELLS[i.cell]["test"], sorted(sim_env(i).items())] for i in listed()]
    return sha256(json.dumps([CORPUS_COMMIT, SIM_LABEL, sorted(runs)]).encode())


def load_salt(truth_root):
    try:
        return (Path(truth_root) / "salt").read_bytes()
    except OSError:
        raise Failed("no TEST corpus: `replay_test.py sims` makes it") from None


# --- the truth -----------------------------------------------------------------


class Truth(rd.Truth):
    """What TEST's runs are scored against, read after the charge through
    their ids alone; replay_dev.Truth over TEST's manifest."""

    def __init__(self, root):
        self.root, self.split = Path(root), "test"
        self.manifest = read_json(self.root / "manifest.json")
        if not self.manifest:
            raise Failed("no TEST corpus: `replay_test.py sims` makes it")
        if self.manifest.get("spec") != SPEC_SHA:
            raise Failed("TEST's corpus isn't this spec's")
        infos = everything(load_salt(root))
        self.infos = infos
        self.runs = {n: i for n, i in infos.items() if n in self.manifest["runs"]}
        if set(infos) != set(self.manifest["runs"]) | set(self.manifest["refused"]):
            raise Failed("TEST's corpus isn't this spec's")


# --- the sims ------------------------------------------------------------------


def sim_command(binary, test, env, seed, out):
    """A sim's command, its output all on stdout."""
    settings = {**env, "STRIMS_SIM_SEED": str(seed), "STRIMS_SIM_OUT": str(out)}
    sim = [str(binary), "--exact", test, "--include-ignored", "--nocapture", "--test-threads", "1"]
    return ["/usr/bin/env", *(f"{k}={v}" for k, v in sorted(settings.items())), "/bin/sh", "-c", 'exec "$0" "$@" 2>&1', *sim]


def sim_row(path):
    """The row a sim's stdout ends with."""
    text = Path(path).read_text(errors="replace")
    at = text.find("ROW {")
    try:
        if at < 0:
            raise ValueError("no row")
        return json.loads(text[at + 4 :].split("\n", 1)[0])
    except ValueError as e:
        raise Failed(f"{Path(path).stem}: the sim's output holds no row ({e})") from None


class Sims:
    """The sim binary and the fold of its runs' tables into a lake, each in a
    child process group of its own."""

    def __init__(self, repo=REPO):
        self.repo = Path(repo)

    def child(self, args, limit, env=None):
        """Runs a hidden command of this script for up to `limit` s: its
        stdout."""
        old = {k: os.environ.get(k) for k in env or {}}
        os.environ.update(env or {})
        try:
            p = spawn([sys.executable, str(Path(__file__).resolve()), *args], self.repo, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            code, out, err = dev_run.finish(p, limit)
        finally:
            for k, v in old.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
        if code is None:
            raise rd.Overran(f"{args[0]} ran past {limit:.0f} s")
        if code:
            raise Failed(f"{args[0]}: {(err.strip().splitlines() or ['exit ' + str(code)])[-1]}")
        return out

    def binary(self, limit):
        """(the sim binary's path, its label, its provenance) at
        CORPUS_COMMIT, built if it isn't."""
        print("sim binary at " + CORPUS_COMMIT[:9], file=sys.stderr, flush=True)
        got = json.loads(self.child(["_binary"], limit).strip().splitlines()[-1])
        return got["path"], got["label"], got["provenance"]

    def fold(self, jobs, staging, limit):
        """Folds `jobs` into a lake of its own under `staging`, and indexes
        it. The lake's root is the one SIM_DB_ROOT of the reads after."""
        db = staging / "db"
        spec = {
            "db": str(staging / "store.duckdb"),
            "src": "suite/replay-test/batch",
            "dest": str(db / "cache" / "suite" / "replay-test" / "batch"),
            "jobs": jobs,
        }
        path = staging / "jobs.json"
        path.write_text(json.dumps(spec))
        os.chmod(path, 0o600)
        self.child(["_fold", str(path)], limit, {"SIM_DB_ROOT": str(db)})


def make_run(run, info, root, truth_root):
    """A run's files: its lines and facts under `root`, and with `truth_root`
    what it is scored against, but the hand net's readings (replay_dev's
    make_run, whose corpus they are)."""
    lost = rd.unplaced(run, info.id)
    lines, wrote, checks = rd.observations(run)
    obs, facts = rd.obs_paths(root, info)
    rd.put(obs, "\n".join(lines) + "\n")
    rd.put(facts, rd.dumps(rd.facts_of(run, info)))
    if truth_root is not None:
        rd.put(Path(truth_root) / info.split / f"{info.id}.json", rd.dumps(rd.truth_of_run(run, [], wrote, checks, lost)))


def extract(src, infos, root, truth_root):
    """Makes the files of a batch's runs `infos` ({id: Run}) from the lake
    SIM_DB_ROOT names, all of `src`: the runs with a peer's link past its
    first, whose rows are more than one link's, {id: why}. Anything else
    sim_obs.check refuses a run for fails the batch."""
    rows = {r["k"]: r for r in sim_obs.lake(sim_obs.RUN, src=src, ks=list(infos))}
    if missing := set(infos) - set(rows):
        raise Failed(f"the batch's lake lacks {len(missing)} of its {len(infos)} runs")
    refused = {}
    for k, run in rows.items():
        try:
            sim_obs.check({**run, "relinked": 0})
        except ValueError as e:
            raise Failed(f"{k}: {e}") from None
        if run["relinked"]:
            refused[k] = f"{RELINKED}: {run['relinked']} rows"
            continue
        make_run(run, infos[k], root, truth_root)
    return refused


# --- the ledger ----------------------------------------------------------------

RECORDS = {
    "start": {
        "time": str,
        "dir": str,
        "weights": dict,
        "note": str,
        "hand": str,
        "quiet": list,
        "spec_sha256": str,
        "corpus_sha256": str,
        "dev_bench_sha256": str,
        "bench_sha256": str,
        "tool_sha256": str,
    },
    "restart": {
        "time": str,
        "restart": str,
        "dir": str,
        "weights": dict,
        "quiet": list,
        "old_bench_sha256": str,
        "bench_sha256": str,
        "old_tool_sha256": str,
        "tool_sha256": str,
        "discarded": int,
    },
    "replayed": {"time": str, "dir": str, "bench_sha256": str, "readings_sha256": str, "missing": int},
    "failed": {"time": str, "dir": str, "reason": str},
    "scored": {
        "time": str,
        "dir": str,
        "weights": dict,
        "bench_sha256": str,
        "tool_sha256": str,
        "readings_sha256": str,
        "per_run_sha256": str,
        "tables_sha256": str,
        "summary_sha256": str,
        "by": str,
    },
}


class Ledger:
    """TEST's record, appended to and never edited: a line that isn't a
    record (torn by a kill, or edited) stops every call."""

    def __init__(self, path):
        self.path = Path(path)

    def records(self):
        try:
            raw = self.path.read_bytes()
        except FileNotFoundError:
            return []
        out = []
        for i, line in enumerate(raw.split(b"\n"), 1):
            if not line.strip():
                continue
            try:
                r = json.loads(line)
            except ValueError as e:
                r, why = None, str(e)
            else:
                fields = RECORDS.get(r.get("kind")) if isinstance(r, dict) else None
                bad = fields is None or any(not isinstance(r.get(k), t) for k, t in fields.items())
                bad = bad or not isinstance(r.get("meters", {}), dict)
                why = "not a start, restart, replayed, failed or scored record" if bad else None
                why = why or ("the first record isn't a start" if not out and r["kind"] != "start" else None)
                why = why or ("a second start" if out and r["kind"] == "start" else None)
                why = why or ("a second scoring" if r["kind"] == "scored" and scored_of(out) else None)
            if why:
                raise Failed(f"{self.path}:{i}: a torn or invalid line ({why}): TEST's record, so no call goes on until it is mended")
            out.append(r)
        return out

    def append(self, record):
        self.path.parent.mkdir(parents=True, exist_ok=True)
        with open(self.path, "ab+") as f:
            # A last record without its newline is whole, and stays so.
            end = f.seek(0, os.SEEK_END)
            if end and (f.seek(end - 1), f.read(1))[1] != b"\n":
                f.write(b"\n")
            f.write((json.dumps(record) + "\n").encode())
            f.flush()
            os.fsync(f.fileno())
        sync_dir(self.path.parent)


def now():
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


# What a corpus's lines are made of its runs' rows with.
EXTRACTOR = HERE / "sim_obs.py"
# What TEST is made and scored with.
TOOL_FILES = (HERE / "replay_test.py", HERE / "replay_dev.py", EXTRACTOR, HERE / "dev_run.py", HERE.parent / "meterbench" / "score.py")


def tool_sha():
    """The sha256 of the code that makes and scores TEST."""
    h = hashlib.sha256()
    for f in TOOL_FILES:
        h.update(f.read_bytes())
    return h.hexdigest()


# --- the scores ----------------------------------------------------------------

KINDS_ORDER = ("pooled", "bucket", "stack", "stack,bucket", "links", "group", "rate", "family", "post-step")


def groups_of(info, part):
    """The groups a run's part is in: [(kind, label), ...], replay_dev's of
    these kinds and the TEST's own."""
    own = [("group", info.group)] if part == "all" else []
    return [g for g in rd.groups_of(info, part) if g[0] in KINDS_ORDER] + own


def sort_key(kind, label):
    if kind == "group":
        return GROUPS.index(label)
    if kind == "stack":
        return rd.STACKS.index(label)
    return rd.sort_key(kind, label)


def with_hand(truth, hand):
    """`truth` with the hand net's readings in its rows: the last at or before
    each sample (replay_dev.truth_of_run's)."""
    ts = [t for t, _ in hand]
    rows = []
    for r in truth["rows"]:
        i = bisect.bisect_right(ts, r[0] * 1000) - 1
        rows.append([*r[:5], hand[i][1] if i >= 0 else None])
    return {**truth, "rows": rows}


def scores(infos, truths, readings, hand):
    """(results [(Run, {part: {meter: scores}}), ...], nulls by weights,
    rows) over TEST's runs: `readings` {weights: {id: readings}}, the hand
    net's `hand`."""
    results, nulls, rows = [], dict.fromkeys(readings, 0), 0
    for run, info in infos.items():
        truth = with_hand(truths[run], readings[hand][run])
        parts = {}
        for name, theirs in readings.items():
            got, n, k = rd.score_run(info, truth, theirs[run])
            nulls[name] += n
            for part, meters in got.items():
                mine = parts.setdefault(part, {})
                mine[name] = meters["candidate"]
                mine["main_capacity"], mine["main_budget"] = meters["main_capacity"], meters["main_budget"]
        rows += k
        if "all" not in parts or parts["all"][hand] is None:
            raise Failed("a run has no sample to score")
        results.append((info, parts))
    return results, nulls, rows


def summarize(infos, truths, readings, hand):
    """TEST's summary and each run's scores {id: {meter: scores}}."""
    results, nulls, rows = scores(infos, truths, readings, hand)
    groups = rd.merge(results, groups_of, counted=hand, kinds=KINDS_ORDER, key=sort_key)
    per_run = {info.id: {m: s for m, s in parts["all"].items()} for info, parts in results}
    summary = {
        "runs": len(infos),
        "rows": rows,
        "null_readings": nulls,
        "headline": groups.get("pooled", {}).get("all", {}),
        "groups": groups,
    }
    return summary, per_run


def meters_of(readings):
    return [*readings, "main_capacity", "main_budget"]


# --- the harness ---------------------------------------------------------------

def sync_dir(path):
    """Syncs the file or directory at `path`."""
    d = os.open(path, os.O_RDONLY)
    try:
        os.fsync(d)
    finally:
        os.close(d)


def durably(path, data):
    """Writes `data` to `path` whole, on disk when it returns."""
    tmp = path.with_name(f".{path.name}.{os.getpid()}")
    with open(tmp, "wb") as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
    os.chmod(tmp, 0o444)
    os.replace(tmp, path)
    sync_dir(path.parent)


def sync_tree(root):
    """Syncs every file and directory under `root`, and `root`."""
    for p in (*sorted(root.rglob("*")), root):
        sync_dir(p)


def whole_json(path, keys):
    """Whether `path` holds a JSON object of these keys."""
    got = read_json(path)
    return isinstance(got, dict) and set(got) == keys


def whole_lines(path):
    """Whether a run's lines reach their end, the reading at END_S."""
    try:
        with open(path, "rb") as f:
            f.seek(max(0, f.seek(0, os.SEEK_END) - 4096))
            tail = f.read()
        last = json.loads(tail[:-1].rsplit(b"\n", 1)[-1])
    except (OSError, ValueError):
        return False
    return tail.endswith(b"\n") and isinstance(last, dict) and last.get("o") == "ctx" and last.get("t") == rd.END_US


def whole_readings(path):
    """A replay's readings, or None where its output isn't whole."""
    try:
        return rd.read_readings(path.read_text(), path.stem)
    except (OSError, Failed, ValueError, KeyError, TypeError):
        return None


def scorable(info, truth, hand=None):
    """Whether a run has a sample to score, with the hand net's readings
    `hand`, or with a hand net that always reads."""
    known = with_hand(truth, [(0, 1.0)] if hand is None else hand)
    return "all" in rd.score_run(info, known, None)[0]


def left_out(infos, why):
    """Lines counting the runs left out, `why` {id: reason}, by group and
    reason."""
    counts = defaultdict(int)
    for n, reason in why.items():
        counts[(GROUPS.index(infos[n].group), reason.split(":")[0])] += 1
    return [
        f"  {GROUPS[g]}: {n} of {sum(i.group == GROUPS[g] for i in infos.values())} runs left out ({reason})"
        for (g, reason), n in sorted(counts.items())
    ]


def latest_of(records):
    """The record that set TEST's bench and tool: its start, or its last
    restart."""
    return [r for r in records if r["kind"] in ("start", "restart")][-1]


def scored_of(records):
    """The scoring record, or None."""
    return next((r for r in records if r["kind"] == "scored"), None)


def said(programs):
    """What a refusal says of `programs` ({NAME: {"meter", ...}})."""
    return ", ".join(f"{n} ({m['meter']}@{m['commit'][:12]}, meter_bench {m['bench_sha256'][:12]})" for n, m in programs.items()) or "no program"


def programs_of(records):
    """TEST's programs, its start's: {NAME: {"meter", "commit",
    "bench_sha256"}}."""
    return records[0].get("meters", {})


def replayed_of(records):
    """The last record of what DIR's readings are, since TEST's latest start
    or restart (None before a pass of them)."""
    last = [r for r in records if r["kind"] in ("start", "restart", "replayed")][-1]
    return last if last["kind"] == "replayed" else None


class Test(rd.Harness):
    """TEST over `state` (the repository's shared record) and `work` (this
    checkout's bulky files)."""

    TOOL = "replay_test.py"

    def __init__(
        self, state=None, work=None, bench=None, out=sys.stdout, repo=REPO, workers=None, sims=None, clock=time.monotonic, limit=CALL_LIMIT,
        candidates=None,
    ):
        self.LOCK, self.WORK = f".{TEST}-lock", TEST
        super().__init__(state=state, work=work, bench=bench, out=out, repo=repo, workers=workers, candidates=candidates)
        # The weights' bench is the frozen one.
        self.bench = self.frozen = bench or self.frozen
        self.truth_root = self.state / f"{TEST}-truth"
        self.ledger = Ledger(self.state / f"{TEST}.jsonl")
        self.small = self.state / TEST
        self.marker = self.truth_root / "started.json"
        self.dir = self.work / "run"
        self.own = self.dir / "meter_bench"
        self.runner = sims or Sims(self.repo)
        self.clock, self.limit = clock, limit

    def spent(self):
        return "TEST is charged already" if self.charged else "nothing is spent"

    def fresh(self):
        try:
            self.bench.build(FRESH_LIMIT)
        except Failed as e:
            raise Failed(f"{e}; {self.spent()}") from None
        return {"bench_sha256": self.bench.sha256(), **rd.provenance(self.repo)}

    def unspent(self, call, *args):
        """`call(*args)`, replay_dev's, whose refusal says what is spent."""
        try:
            return call(*args)
        except Failed as e:
            why = str(e).replace("nothing spent, nothing logged", self.spent()).replace("nothing is spent", self.spent())
            raise type(e)(why) from None

    def check(self, raw):
        self.unspent(super().check, raw)

    def check_sandbox(self):
        self.unspent(super().check_sandbox)

    def check_program(self, bench, meter):
        self.unspent(super().check_program, bench, meter)

    def canary(self, bench, meter):
        self.unspent(super().canary, bench, meter)

    def canary_runs(self):
        return rd.one_each(Truth(self.truth_root).runs)

    def canaries(self):
        """No use of the canary's weights left readings of TEST's runs."""
        return []

    def budgets(self):
        self.say(f"record: {self.standing()}")

    def standing(self):
        records = self.ledger.records()
        try:
            self.marked(records)
        except Failed as e:
            return str(e)
        if not records:
            return "TEST hasn't been started"
        return f"{len(records)} lines in {self.ledger.path}: started {records[0]['time']}, {'' if scored_of(records) else 'not '}scored"

    def build(self, rev=None):
        spec_check()
        if rev is not None:
            return super().build(rev)
        with self.lock():
            self.budgets()
            self.say(f"meter_bench: {self.bench.build(BUILD_LIMIT)}", f"sha256 {self.bench.sha256()}, the frozen bench")
            return 0

    def tidy(self):
        """Removes what a killed call left half-made."""
        super().tidy()
        for kind in ("sims", "control", "remade"):
            for d in self.truth_root.glob(f".{kind}-*"):
                shutil.rmtree(d, ignore_errors=True)

    # --- the record ---

    def outputs(self):
        """{path: which of the scores' files it is}, whether or not there."""
        out = {self.truth_root / "per-run.json": "per_run"}
        for d in (self.dir, self.small):
            out[d / "tables.txt"], out[d / "summary.json"] = "tables", "summary"
        return out

    def marked(self, records):
        """Refuses a record that isn't the one this repository's TEST left
        elsewhere: none (lost) beside a start's marker, scores or a DIR, or
        one cut short of its scoring, or another's."""
        if not records:
            traces = (self.marker, self.truth_root / "per-run.json", self.small, self.dir)
            if left := [p for p in traces if p.exists()]:
                raise Failed(
                    f"{left[0]} is of a TEST the record doesn't hold: {self.ledger.path} is lost, and TEST runs once"
                    " (the record is put back, never begun again)"
                )
            return
        if self.marker.exists() and read_json(self.marker) != records[0]:
            raise Failed(f"{self.ledger.path} isn't the record of the TEST {self.marker} marks the start of")
        if scored_of(records) is None and (left := [p for p in self.outputs() if p.exists()]):
            raise Failed(f"{left[0]} holds scores the record doesn't: {self.ledger.path} was cut short, and TEST runs once")

    def mark(self, start):
        """Marks TEST's start beside its truth, before any replay."""
        if not self.marker.exists():
            durably(self.marker, (json.dumps(start) + "\n").encode())

    def readings_sha(self):
        """What DIR's readings are: a sha256 over every file's path and
        bytes."""
        root, h = self.dir / "readings", hashlib.sha256()
        for p in sorted(root.rglob("*")):
            if not p.is_dir():
                h.update(f"{p.relative_to(root)}\0{file_sha(p)}\n".encode())
        return h.hexdigest()

    def discard(self, why):
        """Deletes DIR's readings; a failure to stops the call."""
        root = self.dir / "readings"
        if not root.exists():
            return 0
        n = sum(p.is_file() for p in root.rglob("*.jsonl"))
        try:
            shutil.rmtree(root)
        except OSError as e:
            raise Failed(f"{root} can't be removed ({e.strerror or e}): {why}") from None
        return n

    # --- plan ---

    def plan(self):
        spec_check()
        salt = self.salt()
        infos = everything(salt)
        self.say(f"TEST: {len(infos)} runs ({len(rd.STACKS)} stacks x {len(rd.BUCKETS)} buckets, seeds from {rd.RESERVED_SEED} on)")
        by = defaultdict(lambda: defaultdict(int))
        for i in infos.values():
            by[i.group][i.cell] += 1
        for group in GROUPS:
            each = "/".join(str(n) for n in sorted(set(by[group].values())))
            seeds = sorted({i.seed for i in infos.values() if i.group == group})
            self.say(
                f"{group}: {sum(by[group].values())} runs, {len(by[group])} cells of {each} runs, seeds {seeds[0]}-{seeds[-1]}"
            )
        made = sum(self.made(n, i) for n, i in infos.items())
        refused = read_json(self.truth_root / "refused.json") or {}
        wall = sum(seconds(i.cell) for i in infos.values()) / SLOTS * OVERHEAD
        self.say(
            f"sims: about {wall / 60:.0f} min of wall ({SLOTS} at once, batches of {BATCH}, calls of up to {CALL_LIMIT // 60} min);"
            f" {made} of {len(infos)} made, {len(refused)} left out"
        )
        free = shutil.disk_usage(self.work if self.work.exists() else self.repo).free
        self.say(
            f"disk: about {size(int(len(infos) * RUN_BYTES))} of lines and facts here, up to {size(BATCH_BYTES)} more while"
            f" a batch's sims run; {size(free)} free, {rd.FREE_GB} GB needed"
        )
        self.budgets()
        return 0

    def salt(self):
        """The corpus's salt, or one for a spec not yet made (no id is written
        by it)."""
        try:
            return load_salt(self.truth_root)
        except Failed:
            return b"plan"

    # --- sims ---

    def meta(self, label, provenance):
        """The meta of a corpus under way, its salt and the binary's provenance:
        made by the first call, refused where another spec's, commit's or
        sim_obs.py's began it."""
        meta = read_json(self.truth_root / "meta.json")
        want = {
            "spec": spec_sha(),
            "label": label,
            "commit": provenance["commit"],
            "corpus_commit": CORPUS_COMMIT,
            "sim_obs_sha256": file_sha(EXTRACTOR),
        }
        if meta and {k: meta.get(k) for k in want} != want:
            raise Failed(
                f"TEST's corpus is under way from another spec, binary or sim_obs.py: remove {self.truth_root.name}/ and"
                f" target/looped-meter/{self.WORK}/ to start it again (nothing is charged)"
            )
        if meta is None:
            self.truth_root.mkdir(parents=True, exist_ok=True)
            os.chmod(self.truth_root, 0o700)
            durably(self.truth_root / "salt", secrets.token_bytes(32))
            meta = {**want, "binary_sha256": provenance["binary_sha256"], "control": []}
            durably(self.truth_root / "meta.json", (json.dumps(meta, indent=1, sort_keys=True) + "\n").encode())
        return meta

    def check_binary(self, label, provenance):
        """Refuses a sim binary that isn't the DEV corpus's: built from
        CORPUS_COMMIT, clean, of the inputs SIM_LABEL names."""
        built, dirty = provenance["commit"], provenance["dirty"]
        if label != SIM_LABEL or built != CORPUS_COMMIT or dirty is not False or not provenance["binary_sha256"]:
            raise Failed(
                f"the sim binary is {label}, built from {(built or 'no commit')[:12]} (dirty: {dirty}):"
                f" TEST's is {SIM_LABEL} at {CORPUS_COMMIT[:12]}"
            )

    def control_runs(self):
        """The DEV runs TEST's pipeline is checked against, in the DEV
        corpus's ids: one a stack, CONTROL_CELL's, seed 1."""
        root = self.state / "replay-truth"
        manifest = read_json(root / "manifest.json")
        if not manifest:
            raise Failed("no DEV corpus: the sims can't be shown to be its")
        names = {f"{CONTROL_CELL}-{stack}-{rd.BUCKETS[i % len(rd.BUCKETS)]}-s1" for i, stack in enumerate(rd.STACKS)}
        infos = {i.id: i for i in rd.runs("dev", rd.load_salt(root)).values() if i.name in names}
        if len(infos) != len(names) or any(n not in manifest["runs"] for n in infos):
            raise Failed("DEV's corpus lacks a control run")
        return infos, manifest

    def control(self, sim, meta, deadline):
        """Shows, once a binary and sim_obs.py, that the pipeline makes DEV's
        runs: refuses lines or facts that aren't the DEV corpus's."""
        _, _, provenance = sim
        key = [provenance["binary_sha256"], file_sha(EXTRACTOR)]
        if key in meta["control"]:
            return
        self.say("checking the pipeline against DEV's runs")
        infos, manifest = self.control_runs()
        with tempfile.TemporaryDirectory(prefix=".control-", dir=self.truth_root) as d:
            if self.batch(infos, sim, Path(d), None, deadline):
                raise Failed("the control runs were refused")
            self.same(infos, Path(d), manifest, "a control run's lines aren't the DEV corpus's: the sims, the binary or sim_obs.py isn't DEV's")
        meta["control"] = [*meta["control"], key]
        durably(self.truth_root / "meta.json", (json.dumps(meta, indent=1, sort_keys=True) + "\n").encode())
        self.say("the control runs' lines are DEV's")

    def same(self, infos, root, manifest, why):
        """Refuses runs whose lines or facts under `root` aren't the
        manifest's."""
        for n, i in infos.items():
            for key, p in self.files_of(i, root).items():
                if file_sha(p) != manifest["runs"][n][key]:
                    raise Failed(why)

    def other_maker(self, manifest):
        """What to say of a corpus another sim_obs.py made."""
        made = manifest.get("sim_obs_sha256")
        if made == file_sha(EXTRACTOR):
            return ""
        return f": the corpus's lines are of {'a sim_obs.py it has no sha256 of' if made is None else 'sim_obs.py ' + made[:12]}, not of this one"

    def batch(self, infos, sim, root, truth_root, deadline):
        """Runs the sims of `infos` ({id: Run}), makes their lines, facts and
        truth, and deletes the sims' tables: the runs refused {id: why}."""
        path, label, provenance = sim
        staging = Path(tempfile.mkdtemp(prefix=".sims-", dir=self.truth_root))
        try:
            logs, out = staging / "logs", staging / "out"
            logs.mkdir()
            tasks = []
            for run, info in infos.items():
                (out / run).mkdir(parents=True)
                cmd = sim_command(path, settings(info.cell)["test"], sim_env(info), info.seed, out / run)
                tasks.append((run, cmd, logs / run))
            try:
                rd.run_all(tasks, max(1.0, deadline - self.clock()), self.repo, slots=SLOTS)
            except (rd.Overran, dev_run.Stopped):
                raise
            except Failed as e:
                kept = self.truth_root / "failed"
                shutil.copytree(logs, kept, dirs_exist_ok=True)
                raise Failed(f"a sim failed ({e}); its output is in {kept}") from None
            jobs = []
            for run, info in infos.items():
                jobs.append(
                    {
                        "k": run,
                        "dir": str(out / run),
                        "sim": "strims-sim",
                        "test": settings(info.cell)["test"],
                        "cell": info.cell,
                        "arm": label,
                        "seed": info.seed,
                        "env": sim_env(info),
                        "row": sim_row(logs / run),
                        **{k: provenance[k] for k in ("commit", "dirty", "binary_sha256")},
                    }
                )
            self.runner.fold(jobs, staging, max(1.0, deadline - self.clock()))
            return self.make(infos, staging / "db", root, truth_root)
        finally:
            shutil.rmtree(staging, ignore_errors=True)

    def make(self, infos, db, root, truth_root):
        """The files of a batch's runs, made from its lake `db` by worker
        processes: the runs refused {id: why}."""
        os.environ["SIM_DB_ROOT"] = str(db)
        src = "suite/replay-test/batch"
        if self.workers == 0:
            return extract(src, infos, root, truth_root)
        runs = sorted(infos)
        chunks = [runs[i :: self.workers] for i in range(min(self.workers, len(runs)))]
        refused = {}
        ctx = multiprocessing.get_context("spawn")
        with ProcessPoolExecutor(len(chunks), mp_context=ctx, initializer=rd.worker_setup, initargs=(str(db),)) as ex:
            live = [ex.submit(extract, src, {r: infos[r] for r in c}, root, truth_root) for c in chunks]
            for f in as_completed(live):
                refused.update(f.result())
        return refused

    def sims(self):
        with self.lock():
            deadline = self.clock() + self.limit
            self.tidy()
            spec_check()
            records = self.ledger.records()
            self.marked(records)
            if (self.truth_root / "manifest.json").exists():
                return self.mend(deadline)
            if records:
                raise Failed("TEST was charged but its corpus isn't whole")
            self.room()
            started = self.clock()
            walls = []
            try:
                sim = self.sim(deadline)
                meta = self.meta(sim[1], sim[2])
                infos = everything(load_salt(self.truth_root))
                self.control(sim, meta, deadline)
                refused = read_json(self.truth_root / "refused.json") or {}
                todo = [n for n, i in infos.items() if n not in refused and not self.made(n, i)]
                for ids in self.batches(todo, walls, deadline):
                    started = self.clock()
                    more = self.batch({n: infos[n] for n in ids}, sim, self.work, self.truth_root, deadline)
                    walls.append(self.clock() - started)
                    refused = self.leave_out(refused, more)
                    done = sum(self.made(n, i) for n, i in infos.items())
                    self.say(f"{done} of {len(infos)} runs made, {len(refused)} left out")
            except rd.Overran as e:
                return self.overran(e, walls, deadline - started)
            if any(n not in refused and not self.made(n, i) for n, i in infos.items()):
                return self.unfinished()
            refused = self.leave_out(refused, self.unscorable(infos, refused))
            self.settle({n: i for n, i in infos.items() if n not in refused})
            return self.close(meta, infos, refused)

    def batches(self, todo, walls, deadline):
        """`todo` in batches, while the next fits the call."""
        for at in range(0, len(todo), BATCH):
            left = deadline - self.clock()
            typical = dev_run.median(walls) if walls else None
            if left < 60 or (typical and typical * 1.25 > left):
                return
            yield todo[at : at + BATCH]

    def unfinished(self):
        self.say("stopped at the call's limit: call again to go on")
        return UNFINISHED

    def overran(self, e, walls, left):
        """What a batch (or the build, or the control) stopped at the call's
        limit comes to: the next call's, unless it had nearly a whole one."""
        if not walls and left > 0.8 * self.limit:
            raise Failed(f"{e}: nearly a whole call, and it must fit one") from None
        return self.unfinished()

    def sim(self, deadline):
        """(the sim binary's path, its label, its provenance), checked."""
        path, label, provenance = self.runner.binary(max(1.0, min(BUILD_LIMIT, deadline - self.clock())))
        self.check_binary(label, provenance)
        return path, label, provenance

    def made(self, run, info):
        """Whether a run's files are whole: its lines to their end, its facts
        and its truth."""
        files = self.files_of(info)
        return (
            whole_lines(files["obs"])
            and whole_json(files["facts"], FACTS)
            and whole_json(self.truth_root / info.split / f"{run}.json", TRUTH)
        )

    def leave_out(self, refused, more):
        """`refused` with `more`, recorded."""
        if more:
            refused = {**refused, **more}
            durably(self.truth_root / "refused.json", (json.dumps(refused, sort_keys=True, indent=0) + "\n").encode())
        return refused

    def unscorable(self, infos, refused):
        """The made runs without a sample any meter could be scored on, {id:
        why}."""
        out = {}
        for n, i in infos.items():
            if n not in refused and not scorable(i, read_json(self.truth_root / i.split / f"{n}.json")):
                out[n] = UNSCORABLE
        return out

    def mend(self, deadline):
        """Makes a whole corpus's lines and facts that are missing or damaged
        here again: linked from another checkout, else their sims run again,
        and refused where they aren't the manifest's."""
        truth = Truth(self.truth_root)
        infos = truth.runs
        bad = self.damaged(truth.manifest, infos)
        left = self.link(bad, truth.manifest, infos) if bad else []
        if len(bad) > len(left):
            self.say(f"{len(bad) - len(left)} runs linked from another checkout")
        if left:
            self.room()
            self.say(f"making {len(left)} of {len(infos)} runs' lines and facts again")
            started = self.clock()
            walls = []
            try:
                sim = self.sim(deadline)
                meta = read_json(self.truth_root / "meta.json") or {"control": truth.manifest["control"]}
                self.control(sim, meta, deadline)
                for ids in self.batches(left, walls, deadline):
                    started = self.clock()
                    some = {n: infos[n] for n in ids}
                    with tempfile.TemporaryDirectory(prefix=".remade-", dir=self.truth_root) as d:
                        if self.batch(some, sim, Path(d), None, deadline):
                            raise Failed("a run of the corpus was refused when it was made again")
                        self.same(some, Path(d), truth.manifest, f"a run made again isn't the manifest's{self.other_maker(truth.manifest)}")
                        for i in some.values():
                            for p, made in zip(self.files_of(i).values(), self.files_of(i, Path(d)).values()):
                                rd.put(p, made.read_bytes())
                    walls.append(self.clock() - started)
            except rd.Overran as e:
                return self.overran(e, walls, deadline - started)
            if self.damaged(truth.manifest, infos):
                return self.unfinished()
        self.settle(infos)
        self.say(f"TEST's corpus is whole: {len(infos)} runs, {len(truth.manifest['refused'])} left out")
        return 0

    def close(self, meta, infos, refused):
        """Writes the map, and the manifest of a corpus whose every run is
        made or left out."""
        kept = {n: i for n, i in infos.items() if n not in refused}
        here = self.hashes(kept)
        runs, unplaced = {}, 0
        for n, i in kept.items():
            if not self.made(n, i):
                raise Failed(f"{n}'s files aren't whole: `sims` again makes them")
            data = (self.truth_root / i.split / f"{n}.json").read_bytes()
            unplaced += json.loads(data)["unplaced"]
            runs[n] = {**here[n], "truth": sha256(data)}
        named = {n: {"name": i.name, "group": i.group, "uplink": i.rates} for n, i in infos.items()}
        durably(self.truth_root / "map.json", (json.dumps(named, indent=0) + "\n").encode())
        manifest = {**meta, "made": now(), "unplaced": unplaced, "refused": refused, "runs": runs}
        # What the manifest stands for is on disk before it is.
        os.sync()
        durably(self.truth_root / "manifest.json", (json.dumps(manifest, sort_keys=True) + "\n").encode())
        self.say(f"TEST's corpus: {len(runs)} runs of {len(infos)}; {unplaced} sends without a message", *left_out(infos, refused))
        return 0

    # --- the one use ---

    def weights(self, specs):
        """{NAME: bytes} of the --weights arguments, read once."""
        out = {}
        for s in specs or []:
            name, sep, path = s.partition("=")
            if not sep or not path:
                raise Failed(f"--weights {s}: NAME=PATH")
            if not NAME.fullmatch(name) or name in RESERVED_NAMES:
                raise Failed(f"--weights {s}: a NAME is 1-14 letters, digits, - or _")
            if name in out:
                raise Failed(f"--weights: {name} is named twice")
            p = Path(path).resolve()
            if not p.is_file():
                raise Failed(f"--weights {s}: no file {p}")
            out[name] = p.read_bytes()
        return out

    def programs(self, specs, weights):
        """{NAME: rd.Program} of the --meters arguments, its name none of
        `weights`."""
        out = {}
        for s in specs or []:
            named, sep, program = s.rpartition("=")
            meter, at, rev = program.partition("@")
            if not at or not rev:
                raise Failed(f"--meters {s}: [NAME=]METER@SHA")
            name = named if sep else meter
            if not NAME.fullmatch(name) or name in RESERVED_NAMES:
                raise Failed(f"--meters {s}: a NAME is 1-14 letters, digits, - or _")
            if name in out or name in weights:
                raise Failed(f"--meters: {name} is named twice")
            out[name] = rd.Program(meter, rev)
            out[name].read()
        return out

    def built(self, programs):
        """{NAME: {"meter", "commit", "bench_sha256"}} of `programs`, their
        benches found."""
        out = {}
        for name, p in programs.items():
            try:
                commit, p.bench, sha = self.candidates.build(p.rev, FRESH_LIMIT)
            except Failed as e:
                raise Failed(f"{e}; {self.spent()} (`replay_test.py build --commit {p.rev}` builds it)") from None
            out[name] = {"meter": p.meter, "commit": commit, "bench_sha256": sha}
        return out

    def rebuilt(self, made, deadline):
        """Refuses a start on a kept bench that its commit, built from
        nothing, doesn't make again."""
        for commit, sha in sorted({(m["commit"], m["bench_sha256"]) for m in made.values()}):
            self.say(f"building {commit[:12]} again")
            try:
                self.candidates.again(commit, sha, max(1.0, min(BUILD_LIMIT, deadline - self.clock())))
            except Failed as e:
                raise type(e)(f"{e}; {self.spent()}") from None

    def hand(self, files):
        """The name of the hand net among a start's `files` ({NAME: sha256}):
        the one DEV's corpus was made with."""
        manifest = read_json(self.state / "replay-truth" / "manifest.json")
        if not manifest:
            raise Failed(f"no DEV corpus: its manifest says which weights are the hand net; {self.spent()}")
        hand = [n for n, s in files.items() if s == manifest["hand_sha256"]]
        if len(hand) != 1:
            raise Failed(f"one weights file is looped.json, the hand net DEV's corpus was made with (its sha256); {self.spent()}")
        return hand[0], manifest["bench_sha256"]

    def run(self, specs, note, restart=None, meters=()):
        spec_check()
        weights = self.weights(specs)
        programs = self.programs(meters, weights)
        if len(weights) + len(programs) < 2:
            raise Failed("TEST scores two meters or more: looped.json and the candidates")
        files = {n: sha256(raw) for n, raw in weights.items()}
        if not note.strip():
            raise Failed("--note says what the weights are")
        if restart is not None and not restart.strip():
            raise Failed("--restart REASON: a restart says what was wrong")
        with self.lock():
            deadline = self.clock() + self.limit
            self.tidy()
            records = self.ledger.records()
            self.marked(records)
            self.charged = bool(records)
            if records:
                self.goes_on(records, files)
            elif restart is not None:
                raise Failed("TEST hasn't started: there is nothing to restart")
            truth = Truth(self.truth_root)
            if records and file_sha(self.truth_root / "manifest.json") != records[0]["corpus_sha256"]:
                raise Failed("TEST's corpus changed since it started")
            hand, dev_bench = (None, None) if records else self.hand(files)
            key = self.fresh()
            made = self.built(programs)
            if records and programs_of(records) != made:
                raise Failed(
                    f"this repository's TEST started at {records[0]['time']} on {said(programs_of(records))}, and these are {said(made)}:"
                    " TEST runs once, and with those programs, of those commits and benches"
                )
            tool = tool_sha()
            if bad := self.damaged(truth.manifest, truth.runs):
                raise Failed(
                    f"{len(bad)} of TEST's runs' files are missing or changed here ({bad[0]}); {self.spent()}:"
                    " `replay_test.py sims` makes them again"
                )
            truth.verify()
            if records and restart is None:
                latest = latest_of(records)
                if latest["bench_sha256"] != key["bench_sha256"] or latest["tool_sha256"] != tool:
                    raise Failed(
                        "the bench or this tool changed since TEST's latest start: a defect is `run --restart REASON`"
                        " (nothing has been scored), else the change is put back"
                    )
            else:
                for raw in weights.values():
                    self.check(raw)
                for p in programs.values():
                    p.check(self)
            if restart is not None:
                self.may_restart(records, key, tool)
            if not records:
                self.rebuilt(made, deadline)
            try:
                quiet = None
                if not records or restart is not None:
                    for p in programs.values():
                        p.canary(self)
                    quiet = self.quiet(weights[records[0]["hand"] if records else hand], truth, deadline)
                    self.whole(programs, truth, deadline)
            except rd.Overran:
                return self.unfinished()
            if records and restart is not None:
                self.restart(records, files, restart, key, tool, quiet)
            if not records:
                start = {
                    "kind": "start",
                    "time": now(),
                    "dir": str(self.dir),
                    "weights": files,
                    **({"meters": made} if made else {}),
                    "note": note,
                    "hand": hand,
                    "quiet": quiet,
                    "spec_sha256": SPEC_SHA,
                    "corpus_sha256": file_sha(self.truth_root / "manifest.json"),
                    "dev_bench_sha256": dev_bench,
                    "bench_sha256": key["bench_sha256"],
                    "tool_sha256": tool,
                    "commit": key["commit"],
                    "dirty": key["dirty"],
                }
                self.ledger.append(start)
                self.charged = True
                records = [start]
                self.say(f"TEST charged ({self.ledger.path}): its one use, {len(truth.runs) - len(quiet)} runs, {', '.join([*files, *made])}")
            try:
                self.mark(records[0])
                return self.replays(records[0], weights, programs, truth, deadline)
            except BaseException as e:
                if isinstance(e, KeyboardInterrupt):
                    reason = "interrupted"
                else:
                    reason = str(e) if isinstance(e, Failed) else f"{type(e).__name__}: {e}"
                scored = scored_of(self.ledger.records())
                self.ledger.append({"kind": "failed", "time": now(), "dir": str(self.dir), "reason": rd.one_line(reason)})
                if isinstance(e, Failed):
                    then = f"TEST is scored: `score {self.dir}` writes its tables" if scored else (
                        "TEST is spent: `run` with the same arguments goes on with it")
                    raise type(e)(f"{e}; {then}") from None
                raise

    def goes_on(self, records, files):
        """Refuses a call on a TEST that has started: scored, or of other
        weights, or in another checkout."""
        first = records[0]
        if Path(first["dir"]).resolve() != self.dir.resolve():
            raise Failed(
                f"this repository's TEST started in {first['dir']} at {first['time']}:"
                " TEST runs once, and only that directory goes on"
            )
        if first["weights"] != files:
            theirs = ", ".join(f"{n} {s[:12]}" for n, s in first["weights"].items())
            raise Failed(f"this repository's TEST started at {first['time']} on {theirs}: TEST runs once, and with those weights")
        if scored := scored_of(records):
            raise Failed(
                f"this repository's TEST was scored at {scored['time']} (its tables are in {self.small}, and"
                f" `score {self.dir}` prints them): TEST runs once"
            )

    def quiet(self, hand, truth, deadline):
        """The ids of the runs the hand net reads nothing to score in, by a
        replay of it alone in a directory deleted unread but for that: TEST
        leaves them out, before its charge. Its bench is the one built."""
        self.work.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix="check-", dir=self.work) as d:
            net = Path(d) / dev_run.SNAPSHOT
            net.write_bytes(hand)
            to = {n: Path(d) / f"{n}.jsonl" for n in truth.runs}
            tasks = [(n, [self.bench.path, *rd.replay_args(rd.obs_paths(self.work, i)[0], net)], to[n]) for n, i in truth.runs.items()]
            rd.run_all(tasks, min(REPLAY_LIMIT, max(1.0, deadline - self.clock())), self.repo)
            out = []
            for n, i in truth.runs.items():
                readings = whole_readings(to[n])
                if readings is None:
                    raise Failed(f"the hand net's replay of {n} isn't whole; {self.spent()}")
                if not scorable(i, truth.read(n), readings):
                    out.append(n)
        if len(out) == len(truth.runs):
            raise Failed(f"the hand net reads nothing to score in any run; {self.spent()}")
        self.say(*left_out(truth.infos, dict.fromkeys(out, QUIET)))
        return out

    def whole(self, programs, truth, deadline):
        """Refuses a program one of whose replays, over every one of TEST's
        runs, isn't whole, in a directory deleted unread but for that: a
        program that can't finish costs nothing."""
        with tempfile.TemporaryDirectory(prefix="check-", dir=self.work) as d:
            for name, p in programs.items():
                to = {n: Path(d) / f"{n}.jsonl" for n in truth.runs}
                tasks = [(f"{name}'s {n}", *p.replay(n, rd.obs_paths(self.work, i)[0], to[n])[1:]) for n, i in truth.runs.items()]
                try:
                    rd.run_all(tasks, min(REPLAY_LIMIT, max(1.0, deadline - self.clock())), self.repo)
                except rd.Overran:
                    raise
                except Failed as e:
                    raise type(e)(f"{e}; {self.spent()}") from None
                if bad := [n for n in truth.runs if whole_readings(to[n]) is None]:
                    raise Failed(f"{name}'s replay of {bad[0]} isn't whole; {self.spent()}")

    def told(self, records, truth):
        """The runs TEST replays and scores: {id: Run}."""
        quiet = set(latest_of(records)["quiet"])
        return {n: i for n, i in truth.runs.items() if n not in quiet}

    def may_restart(self, records, key, tool):
        """Refuses a restart on a bench and tool the record holds, at its
        start or any restart."""
        held = {(r["bench_sha256"], r["tool_sha256"]) for r in records if r["kind"] in ("start", "restart")}
        if (key["bench_sha256"], tool) in held:
            raise Failed("a restart is for a bench or tool defect fixed: the record holds this bench and this tool already")

    def restart(self, records, files, reason, key, tool, quiet):
        """Reruns TEST's replays from nothing on another bench or tool."""
        latest, programs = latest_of(records), programs_of(records)
        discarded = self.discard("nothing restarted")
        self.ledger.append(
            {
                "kind": "restart",
                "time": now(),
                "restart": reason,
                "dir": str(self.dir),
                "weights": files,
                **({"meters": programs} if programs else {}),
                "quiet": quiet,
                "old_bench_sha256": latest["bench_sha256"],
                "bench_sha256": key["bench_sha256"],
                "old_tool_sha256": latest["tool_sha256"],
                "tool_sha256": tool,
                "discarded": discarded,
                "commit": key["commit"],
                "dirty": key["dirty"],
            }
        )
        self.say(f"TEST restarted ({reason}): {discarded} replays discarded")

    def snapshots(self, weights, start):
        """The weights as the start recorded them, snapshotted in DIR. One
        that isn't it may have made the readings here: they are discarded, and
        it is written again."""
        out = {}
        (self.dir / "weights").mkdir(parents=True, exist_ok=True)
        for name, want in start["weights"].items():
            snap = self.dir / "weights" / f"{name}.json"
            if not snap.is_file() or file_sha(snap) != want:
                if snap.exists() and (n := self.discard("its weights were changed")):
                    self.say(f"{snap} was changed: {n} replays discarded")
                rd.put(snap, weights[name])
            if file_sha(snap) != want:
                raise Failed(f"{snap} isn't the weights TEST started with")
            out[name] = snap
        return out

    def copied(self, own, bench, want):
        """DIR's copy `own` of the bench `want` (a sha256) names, which alone
        replays. One that isn't it may have made the readings here: they are
        discarded, and it is copied again from `bench`."""
        if not own.is_file() or file_sha(own) != want:
            if own.exists() and (n := self.discard("its bench was changed")):
                self.say(f"{own} was changed: {n} replays discarded")
            own.parent.mkdir(parents=True, exist_ok=True)
            tmp = own.with_name(f".{own.name}.{os.getpid()}")
            shutil.copyfile(bench, tmp)
            os.chmod(tmp, 0o555)
            os.replace(tmp, own)
            if file_sha(own) != want:
                raise Failed("meter_bench isn't the one TEST was charged with")
        return own

    def own_bench(self, want):
        """DIR's copy of the weights' bench."""
        return self.copied(self.own, self.bench.path, want)

    def program_bench(self, name):
        """DIR's copy of a program's bench."""
        return self.dir / "benches" / name

    def wants(self, records):
        """{DIR's copies of the benches: the sha256 the record holds}."""
        theirs = {self.program_bench(n): m["bench_sha256"] for n, m in programs_of(records).items()}
        return {self.own: latest_of(records)["bench_sha256"], **theirs}

    def reading(self, name, run):
        return self.dir / "readings" / name / f"{run}.jsonl"

    def replays(self, start, weights, programs, truth, deadline):
        """Replays what TEST lacks, then scores it: 0, or UNFINISHED."""
        records = self.ledger.records()
        wants = self.wants(records)
        meters = {}
        for name, snap in self.snapshots(weights, start).items():
            meters[name] = rd.Weights(snap)
            meters[name].copy = snap
        own = str(self.own_bench(wants[self.own]))
        for name, p in programs.items():
            theirs = self.program_bench(name)
            meters[name] = rd.Program(p.meter, p.rev)
            meters[name].bench = str(self.copied(theirs, p.bench, wants[theirs]))
        for name in weights:
            meters[name].bench = own
        for p in (self.dir / "readings").rglob("*.part"):
            p.unlink()
        last = replayed_of(records)
        if self.readings_sha() != (last["readings_sha256"] if last else NOTHING):
            if n := self.discard("they aren't the record's"):
                self.say(f"{n} replays the record doesn't hold (a killed call's, or changed) discarded")
        infos = self.told(records, truth)
        paths = {(name, run): self.reading(name, run) for name in meters for run in infos}
        todo = [t for t, p in paths.items() if whole_readings(p) is None]
        if todo:
            limit = min(REPLAY_LIMIT, deadline - self.clock())
            if limit < 30:
                return self.unfinished()
            self.say(f"replaying {len(todo)} of {len(paths)} runs with the meters")
            if not self.replay(todo, paths, infos, meters, wants, programs_of(records), limit):
                return self.unfinished()
        return self.publish("run", start, truth)

    def replay(self, todo, paths, infos, meters, wants, programs, limit):
        """A pass of replays, recorded with the `programs` TEST started on:
        whether it finished. They are discarded where a bench isn't what
        `wants` says by its end."""
        made, error = [], None

        def part(task):
            return paths[task].with_name(paths[task].name + ".part")

        def done(task):
            if whole_readings(part(task)) is None:
                raise Failed("a replay's readings aren't whole")
            os.replace(part(task), paths[task])
            made.append(task)

        for task in todo:
            paths[task].parent.mkdir(parents=True, exist_ok=True)
            paths[task].unlink(missing_ok=True)
        tasks = [meters[t[0]].replay(t, rd.obs_paths(self.work, infos[t[1]])[0], part(t)) for t in todo]
        try:
            rd.run_all(tasks, limit, self.repo, done)
        except BaseException as e:
            error = e
        for task in todo:
            part(task).unlink(missing_ok=True)
        for bench, want in wants.items():
            if not bench.is_file() or file_sha(bench) != want:
                for task in made:
                    paths[task].unlink(missing_ok=True)
                raise Failed(f"{bench} changed under its replays: the {len(made)} of this call are discarded") from error
        missing = sum(not p.exists() for p in paths.values())
        self.ledger.append(
            {
                "kind": "replayed",
                "time": now(),
                "dir": str(self.dir),
                "bench_sha256": wants[self.own],
                **({"meters": programs} if programs else {}),
                "readings_sha256": self.readings_sha(),
                "missing": missing,
            }
        )
        if isinstance(error, rd.Overran):
            return False
        if error is not None:
            raise error
        return True

    def publish(self, by, start, truth):
        """Scores DIR's readings, records the scoring, and writes and prints
        the tables; once scored, only what the record holds, over nothing."""
        t = self.clock()
        records = self.ledger.records()
        latest, scored, last = latest_of(records), scored_of(records), replayed_of(records)
        for bench, want in self.wants(records).items():
            if not bench.is_file() or file_sha(bench) != want:
                raise Failed(f"{bench} isn't the bench TEST's replays are recorded with")
        held = scored or last
        if last is None or last["missing"] or last["bench_sha256"] != latest["bench_sha256"]:
            raise Failed(f"the replays of TEST in {self.dir} aren't whole: `run` goes on with them")
        if self.readings_sha() != held["readings_sha256"] or held["readings_sha256"] != last["readings_sha256"]:
            raise Failed(f"the replays in {self.dir} aren't those the record holds: nothing is scored")
        programs = programs_of(records)
        hand, names = start["hand"], [*start["weights"], *programs]
        infos = self.told(records, truth)
        readings = {name: {run: whole_readings(self.reading(name, run)) for run in infos} for name in names}
        if any(x is None for xs in readings.values() for x in xs.values()):
            raise Failed(f"the replays of TEST in {self.dir} aren't whole: `run` goes on with them")
        summary, per_run = summarize(infos, {n: truth.read(n) for n in infos}, readings, hand)
        out = {**truth.manifest["refused"], **dict.fromkeys(latest["quiet"], QUIET)}
        summary.update(
            {
                "weights": start["weights"],
                **({"meters": programs} if programs else {}),
                "hand": hand,
                "note": start["note"],
                "reference": {
                    "corpus_commit": CORPUS_COMMIT,
                    "corpus_sha256": start["corpus_sha256"],
                    "spec_sha256": start["spec_sha256"],
                    "bench_sha256": latest["bench_sha256"],
                    "left_out": [x.strip() for x in left_out(truth.infos, out)],
                },
            }
        )
        text = self.text(summary, meters_of(readings), start, latest, truth.infos, out)
        data = {
            "per_run": json.dumps(per_run, sort_keys=True) + "\n",
            "tables": text + "\n",
            "summary": json.dumps(summary, indent=1, sort_keys=True) + "\n",
        }
        shas = {f"{k}_sha256": sha256(v.encode()) for k, v in data.items()}
        if scored and any(scored[k] != v for k, v in shas.items()):
            raise Failed("the scores aren't the record's: nothing is written or printed")
        for path, what in self.outputs().items():
            if path.exists() and (not scored or file_sha(path) != shas[f"{what}_sha256"]):
                raise Failed(f"{path} isn't TEST's as it was scored, and is never overwritten")
        if not scored:
            # What the record stands for is on disk before it is.
            sync_tree(self.dir / "readings")
            os.sync()
            self.ledger.append(
                {
                    "kind": "scored",
                    "time": now(),
                    "dir": str(self.dir),
                    "weights": start["weights"],
                    **({"meters": programs} if programs else {}),
                    "bench_sha256": latest["bench_sha256"],
                    "tool_sha256": latest["tool_sha256"],
                    "readings_sha256": last["readings_sha256"],
                    "by": by,
                    **shas,
                }
            )
        for path, what in self.outputs().items():
            if not path.exists():
                path.parent.mkdir(parents=True, exist_ok=True)
                durably(path, data[what].encode())
        self.say(text, "", f"TEST scored in {self.clock() - t:.0f} s: {self.dir / 'tables.txt'} and {self.small}")
        return 0

    def text(self, summary, names, start, latest, infos, out):
        bench = latest["bench_sha256"]
        same = "the DEV corpus's" if start["dev_bench_sha256"] == bench else "not the DEV corpus's"
        head = [
            f"TEST: {summary['runs']} runs of {len(infos)} ({len(out)} left out), {summary['rows']} rows",
            *left_out(infos, out),
            "weights: " + ", ".join(f"{n} {s[:12]}" for n, s in start["weights"].items()) + f"; hand net: {start['hand']}",
            *(
                f"program {n}: {m['meter']} at {m['commit'][:12]}, meter_bench {m['bench_sha256'][:12]}"
                for n, m in start.get("meters", {}).items()
            ),
            f"sims {CORPUS_COMMIT[:12]}, meter_bench {bench[:12]} ({same}); null readings "
            + ", ".join(f"{n} {k}" for n, k in summary["null_readings"].items()),
            f"groups of fewer than {rd.MIN_RUNS} runs aren't told",
            "",
        ]
        return "\n".join([*head, rd.table(summary["groups"], names)])

    # --- score ---

    def score(self, dir_):
        spec_check()
        with self.lock():
            records = self.ledger.records()
            self.marked(records)
            if not records:
                raise Failed("no TEST has started in this repository")
            self.charged = True
            start = records[0]
            mine = Path(start["dir"]).resolve()
            if Path(dir_).resolve() != mine or self.dir.resolve() != mine:
                raise Failed(f"{start['dir']} is this repository's TEST: only that directory is scored, from its own checkout")
            truth = Truth(self.truth_root)
            if file_sha(self.truth_root / "manifest.json") != start["corpus_sha256"]:
                raise Failed("TEST's corpus changed since it started")
            if tool_sha() != latest_of(records)["tool_sha256"]:
                then = f"its tables are in {self.small}" if scored_of(records) else "`run --restart REASON` is for a defect"
                raise Failed(f"this tool changed since TEST's latest start: {then}")
            truth.verify()
            return self.publish("score", start, truth)


# Seconds a sim of a cell takes, about (DEV's own means over the stacks).
SECONDS = {
    "star-3": 3,
    "star-7": 7,
    "star-15": 20,
    "star-31": 50,
    "halve-7": 10,
    "thin-15": 25,
    "mesh6-15": 25,
    "wan-residential-seed": 18,
}


def seconds(cell):
    """The seconds a sim of `cell` takes, about."""
    for prefix in sorted(SECONDS, key=len, reverse=True):
        if cell.startswith(prefix):
            return SECONDS[prefix]
    return 20


# --- the command line ----------------------------------------------------------


def sim_binary():
    """The hidden _binary command: the sim binary at CORPUS_COMMIT, built if
    it isn't, as JSON."""
    from simlab import suite as lab

    label, dest = lab.base_binary(CORPUS_COMMIT, lab.SIM, False)
    print(json.dumps({"path": str(dest / lab.SIM), "label": label, "provenance": lab.provenance(dest, lab.SIM)}))
    return 0


def fold_jobs(path):
    """The hidden _fold command: a spec's jobs folded, exported and indexed
    in the lake SIM_DB_ROOT names."""
    from simlab import bootstrap

    bootstrap.engine(__file__)
    from simlab import suite as lab

    spec = json.loads(Path(path).read_text())
    Path(spec["dest"]).parent.mkdir(parents=True, exist_ok=True)
    lab.simdb().fold(spec["db"], spec["jobs"], spec["src"])
    lab.simdb().export(spec["db"], spec["dest"])
    lab.catalog().index(quiet=True)
    return 0


def main(argv=None, test=None):
    p = argparse.ArgumentParser(prog="replay_test.py", description="The looped meter's replay TEST, run once.", allow_abbrev=False)
    p.add_argument("--test", choices=list(TESTS), default=TEST, help="which TEST")
    sub = p.add_subparsers(dest="cmd", required=True)
    b = sub.add_parser("build", help="the frozen meter_bench, or a program's, built (up to 14 minutes)", allow_abbrev=False)
    b.add_argument("--commit", metavar="SHA", help="the program's commit")
    sub.add_parser("plan", help="TEST's runs, the sims' wall and disk, and the record", allow_abbrev=False)
    sub.add_parser("sims", help="make TEST's corpus (resumable, no scoring)", allow_abbrev=False)
    r = sub.add_parser("run", help="TEST's one use: replay and score the meters", allow_abbrev=False)
    r.add_argument("--weights", action="append", metavar="NAME=PATH", required=True, help="a weights file, read by the frozen bench")
    r.add_argument("--meters", action="append", metavar="[NAME=]METER@SHA", help="a program: a meter of a commit's bench")
    r.add_argument("--note", required=True, help="what the meters are")
    r.add_argument("--restart", metavar="REASON", help="rerun TEST's replays after a bench or tool defect (the module docstring's rule)")
    s = sub.add_parser("score", help="score the recorded TEST's whole replays again", allow_abbrev=False)
    s.add_argument("dir")
    a = p.parse_args(argv)
    try:
        if a.test != TEST:
            choose(a.test)
        test = test or Test()
        if a.cmd == "build":
            return test.build(a.commit)
        if a.cmd == "plan":
            return test.plan()
        if a.cmd == "sims":
            return test.sims()
        if a.cmd == "run":
            return test.run(a.weights, a.note, restart=a.restart, meters=a.meters)
        return test.score(a.dir)
    except Failed as e:
        print(f"replay_test.py: {e}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("replay_test.py: interrupted", file=sys.stderr)
        return 130


if __name__ == "__main__":
    if sys.argv[1:2] == ["_fold"]:
        sys.exit(fold_jobs(sys.argv[2]))
    if sys.argv[1:2] == ["_binary"]:
        sys.exit(sim_binary())
    os.nice(10)
    for k in [k for k in os.environ if k.startswith(("STRIMS_", "GIT_"))]:
        del os.environ[k]
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, rd.stopped)
    sys.exit(main())
