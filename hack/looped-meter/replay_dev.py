#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The upload meters' replay harness: the one way a meter is scored on
recorded swarm sims while it is written, on a budget of 20 scored DEV runs
and 2 VALIDATION ones.

    hack/looped-meter/replay_dev.py build [--commit SHA]
    hack/looped-meter/replay_dev.py corpus [--db DIR]
    hack/looped-meter/replay_dev.py run --weights PATH --note "<what changed>" [--dry]
    hack/looped-meter/replay_dev.py run NAME --commit SHA --note "<what changed>" [--dry]
    hack/looped-meter/replay_dev.py validate --weights PATH [--dry]
    hack/looped-meter/replay_dev.py validate NAME --commit SHA [--dry]
    hack/looped-meter/replay_dev.py ledger

A meter is a program or a weights file. A program is the meter NAME
(`uplink`, `main`, any that bench::meter::meters::of_links makes but a looped
one) of meter_bench as it is at the commit SHA. A weights file is the looped
meter's, read by the frozen bench (below); `looped:PATH` as NAME is the same.

The corpus is the seed's observations in strims-sim runs, as sim_obs.py makes
them, which `meter_bench replay` reads: 41 cells (CELLS) over four stacks
(tcp, chromium, firefox, str0m) and two uplink buckets (off, profiles), no
hostile viewers, run at CORPUS_COMMIT. DEV is seeds 1-4 and VALIDATION seeds
5-8, 1312 runs each. Cells star-3-5, halve-7-20, thin-15-10 and mesh6-15-5
and every seed from 9 on are TEST's: another session scores them, once.
Which runs there are is constants here; no flag takes a cell, seed, stack or
bucket, and the runs any command touches are the two lists' alone.

# The rules

- Study the inputs, never score outside. Everything under study/ and obs/
  (below) is free to read, replay and compute over: token distributions,
  what a meter reads on them, what one meter reads against another. A
  meter's error against the truth comes from `run` (and once or twice
  `validate`), nowhere else: the truth, replay-truth/, the lakes it came from
  (meter_samples.avail_bps and the sims' logs) and the corpora other
  sessions made of them are off limits to whoever writes a meter.
- `run` is for choosing between meters. Each call costs one of 20, whatever
  it ends with. Its output is errors aggregated over runs (in groups of
  MIN_RUNS runs or more, to 3 places), and of the runs worst against the hand
  net their ids in order, without their errors.
- `validate` is not for tuning. It says what a meter already settled on DEV
  makes of other seeds. It costs one of 2 for the whole repository, prints
  aggregates alone, and its result decides nothing but whether to stop.
- TEST's cells and seeds are unreachable from here and stay so.

# What the inputs still say

A run is named by an opaque id, the same everywhere: no file or directory
name, no line of obs/, study/ or a run's readings and no fact names its cell,
seed, family or nominal rate, and the ids' salt is in the truth's directory
with the map from ids to names. A run's lines are its observations, and say
what any meter is asked to read: the stream's rate (every run's the same), the
links, when each joined and what each wrote and was told, the round trips,
the copies the seed made and whether its budget had been lowered, and by
their timing how the bucket and the uplink's share let its bytes through. So
the uplink can be guessed from them, better the fuller it runs, and some
families told apart by their links, joins and trips. Hiding the names doesn't
rule that out, and neither the obs nor the ids guarantee it: the lake, its
corpora and the truth are readable by anyone who looks. The rule is the
protection: the inputs' distributions are to be studied, and no error read
outside the harness.

Nor do the medians hide a run by their 3 places (0.07 % of a reading). A
group's median is one of its runs' scores, and what hides whose is not
knowing which run it is. Who is in the pool or a group by bucket, stack or
links is no secret, since the facts and lines say it (a group by family,
rate or step is of cells the ids hide). A meter crafted to tell one run from
its lines and read every other far off, half of them above and half below,
puts that run's score at the median, and its truth follows from its own
reading: a run's median for each of those groups and score columns, in each
use. (27 groups of DEV's have known members and 32 runs or more, so about 27
runs a use at most, of 1312.) A list of the worst runs in order, worst first, says
which differences are larger. MIN_RUNS keeps a group from being so small that
its members are known one by one, the 20 uses bound the rest, and the rule
above is what forbids it.

# The benches

The corpus's bench, whose readings of the hand net the candidates are put
beside, is frozen: $(git rev-parse --git-common-dir)/looped-meter/
frozen-bench/meter_bench, whose sha256 is the manifest's bench_sha256 (a use
refuses any other). `corpus` keeps it there where this checkout's is it. It
reads every weights file.

A program is code that could open any file the user can, so

- it is a commit's: its bench is built (release) from the commit's tree, as
  git archive has it, in a new directory (target/looped-meter/cand/build-*)
  with an empty target/, which goes after it, and kept as
  cand/bin/<commit>/meter_bench with its record (build.json). A commit is
  built once. The build, whose scripts and macros are the commit's code, runs
  in a sandbox (bwrap): it writes its target/ and a /tmp of its own, and reads
  its sources, at a path with nothing above them, the system's programs and
  libraries, the toolchain and cargo's downloads from crates.io, the one
  source its lock file may name. It has no network (`cargo fetch` runs before
  it, outside, and runs nothing of the commit's), no environment, no records,
  lake or repository, and nothing else of the home directory. Nothing a build
  writes is there for another.
- its replays run in another: the lines on stdin, the system's programs and
  libraries, the bench itself and an empty /out of its own, all but /out read
  only, and no network, environment, repository or home directory. A use
  checks that they aren't there before it is charged. What a replay may write
  is bounded (OUT_LIMIT), and a record holds a line of what it says.
- its bench must read CANARY's weights, byte for byte, as the frozen bench
  does and as the DEV uses of those weights left them (where a checkout has
  them), on a DEV run of each stack and bucket: its tokenizer, record and
  replay are then the ones the hand net's readings are of. Its own sha256 is
  logged and compared with nothing. A commit that changes the looped meter's
  schema can't load those weights, so no program of it can be used, whatever
  it is.
- on the same runs the meter must read at the frozen bench's times, the same
  bytes twice, and of the lines to a second alone, another in each run, the
  bytes its output of them all begins with: it reads the lines as they come
  and nothing else.

# The commands

`build` builds the release meter_bench from this checkout's working tree (up
to 14 minutes), or with --commit a program's. `corpus` builds the first and
`run` and `validate` a program's too, but give that 60 s, so what needs a real
build is refused, nothing spent, until `build` has made it.

`corpus` makes, once, this checkout's target/looped-meter/replay-dev/:

  obs/<split>/<id>.jsonl  a run's observation lines, 60 s of the stream
               (lines past the reading at 60 s change no reading scored),
               with cut="lowered" (sim_obs.py's docs give its two cuts; this
               is the one the looped net's docs define its input by)
  obs/<split>/<id>.json  the run's facts: split, stack, bucket, links (the
               viewers it wrote to), units (how many units went to 0-1, 2,
               3-4, 5-8 and 9+ links, the k-bins) and secs (60)
  study/<id>/  per DEV run, obs.jsonl and facts.json (the files above, hard
               links), and the looped meter's tokens by this checkout's bench
               (tokens.bin, tokens.jsonl, schema.json, which
               hack/looped-meter/tokens.py reads), every truth null, with
               their sha256s (sums.json); a rebuilt bench has them made again
               (study.json names it)
  runs/<use>/readings/  a scored DEV run's readings, <id>.jsonl, as the
               replay printed them (dry-dev the last dry one's)

The lines and facts are written in the ids' order and of one time, every copy
made before any takes a file's place, so that neither their inodes' order nor
their times are the lake's. No truth is in them. It
goes to replay-truth/ in the repository's shared git
directory, $(git rev-parse --path-format=absolute --git-common-dir)/
looped-meter/, beside the ledger, once for every checkout:

  <split>/<id>.json  what a run is scored against: at each of the sim's
               meter samples in 10-60 s, meter_samples.avail_bps (the truth),
               capacity_bps and budget_capacity_bps (main's own readings; a run
               with STRIMS_SIM_EXP=uplink-meter has its seed's uplink meter's,
               and is none to score against them), the links a unit went to
               (the median over the units whose last push was sent in the
               second before, 0 with none) and the hand net's reading; and by
               the second the bytes the seed wrote, its copies, its copy's rate
               and the links present, for over and under
  hand.json    the hand net read: crates/strims-ppspp/meter/looped.json when
               the truth was made, beside whose readings every candidate's are
               put
  salt, map.json  the ids' salt, and the run each names
  meta.json    hand's and the bench's sha256s and the commit
  manifest.json  once whole: meta, and each run's three files' sha256s. Every
               later use checks them, so a changed file is refused

`corpus` is idempotent, and with nothing to do writes nothing. What is missing
or damaged it takes from study/ or another checkout of the repository that
holds it whole (hard links, checked against the manifest), else makes from the
lake in DIR (a SIM_DB_ROOT whose catalog holds the corpus's runs; only those
are read of it, and the truth of a run is written, never printed); a study
directory is linked or dumped again where its files aren't those it recorded.
What it makes must be the manifest's, so the lake no longer makes a TCP run's
lines: the corpus's are of a sim_obs.py that placed a stream's frames otherwise
(its docs), and this one's are refused. They are linked, or made at the
manifest's commit; the other stacks' are made as they were. A run whose frames
aren't where its lines put them (sim_obs.wrong, of its tally) fails the call,
and none of its files are made. Work needs 60 GB free. A call stops taking work
at 12 minutes and exits 3: call it again.

`run` spends one of the 20 DEV runs and refuses once the ledger holds 20.
Before anything is spent it finds the meter's bench (above), loads the meter
in it on one reading (a name the bench has not, a schema mismatch, the FLOP
cap and bad JSON are refused, nothing spent, nothing logged), checks the DEV
runs' files and the truth against the manifest, and reads the canary. Then it
charges the run, its line "started" in the ledger, and only then replays
every DEV run (`meter_bench replay`, one process a run; the 1312 take about a
minute on the dev VM's 14 threads, so there is no subset), scores them and
prints the tables; summary.json holds the same. `validate` does the same over
VALIDATION's runs. With --dry either does all that but charge and score, and
logs nothing.

The ledger is replay-ledger.jsonl in that directory, one line a charged use
(kind dev or validate; status started, done or failed); a crash counts. A
weights file's has its sha256 and its writer's, the frozen bench's, and this
checkout's commit and whether it is dirty; a program's has its meter, its
commit (dirty false), its bench's sha256, the frozen bench's
(reference_bench_sha256), and this checkout's commit and dirt as harness. A
line that isn't a use (a kill tore it, or an edit) stays as it is and counts
as spent, of each kind, and an appended line starts on a line of its own. Its
small files are in replay/<use>/ (weights.json and write_weights.py when one
sat beside the weights, snapshot.json, tables.txt, summary.json); files of a use
the ledger doesn't hold are kept under another name (.aside-N). One call runs
at a time (.replay-lock). Every child runs without STRIMS_* variables in a
process group of its own, killed with the harness.

# The scores

A run's readings are the truth's samples (avail_bps positive, capacity_bps,
budget_capacity_bps and the hand net's reading all known), each paired with
the last reading at or before it, a reading the replay gave as null counting
as 1 B/s (a meter can't abstain). Definitions are hack/meterbench/score.py's,
its own track() and medians: e10/e50/e90 the quantiles of log2(reading /
truth) over a run's readings outside the 3 s after a step of the uplink
(halve-* at 30 s, wan-residential-seed-step at 55 s), in25 within 25 %, low
under 0.6 and high over 1.5 of the truth, over and under the bench's
(whether one more copy fits), then the median over runs; |e50| the median
over runs of |the run's e50|. Beside the candidate, on the same readings:
hand, main_capacity and main_budget. A group by links, rate or step takes a
run's part in it where it has 10 readings or more. rows counts readings
scored. The post-step groups, fall and rise, are the readings from a step of
the uplink (the runs' own, of a nominal rate to another) to where the truth
has been steady: within a quarter over the last 10 s, or else to the next
step or the end; the 3 s are among them. They take a run's part as the groups
by links and rate do, of 10 readings (MIN_ROWS) or more: of fewer, e10 and e90
are the ends. So wan-residential-seed-step, whose fall has 5, is in neither,
and since no cell's uplink rises, rise is told of none: fall is halve-*'s.
A group of fewer than MIN_RUNS runs (32, a cell's in a split) isn't told.
The pooled headline is over the runs, all cells alike.
"""

import argparse
import bisect
import contextlib
import fcntl
import hashlib
import hmac
import json
import multiprocessing
import os
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
from collections import defaultdict
from concurrent.futures import FIRST_COMPLETED, ProcessPoolExecutor, ThreadPoolExecutor, wait
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent / "meterbench"))
import dev_run  # noqa: E402
import score as bench_score  # noqa: E402
import sim_obs  # noqa: E402
from dev_run import Failed, Stopped, disk, finish, num, read_json, sha256, size, spawn, stop  # noqa: E402

REPO = HERE.parent.parent
HAND = REPO / "crates" / "strims-ppspp" / "meter" / "looped.json"
# The weights a candidate's bench must read as the frozen one does before a
# use of it is charged.
CANARY = REPO / "crates" / "strims-ppspp" / "meter" / "looped2.json"
CANARY_SHA = "bd6d8fa0c5c60fd3e1c42cf3e8c0e38a3e446f81fb61ea01a925a641338d2fe3"

DEV_BUDGET = 20
VALIDATE_BUDGET = 2
KINDS = {"dev": DEV_BUDGET, "validate": VALIDATE_BUDGET}
SPLIT_OF = {"dev": "dev", "validate": "validation"}

# The corpus. Every run of it, and nothing else, has these.
CORPUS_COMMIT = "838035e6f7f459891fa7edf6f75bf4615f36ae0c"
CORPUS_ENV = {
    "STRIMS_SIM_HOSTILE": "off",
    "STRIMS_SIM_LINK_LOG": "all",
    "STRIMS_SIM_SPEC": "1",
    "STRIMS_SIM_PACKET_LOG": "seed",
    "STRIMS_SIM_CHUNK": "4096",
    "STRIMS_SIM_MUNRO": "32768",
}
STACKS = ("tcp", "chromium", "firefox", "str0m")
BUCKETS = ("off", "profiles")
SPLITS = {"dev": (1, 2, 3, 4), "validation": (5, 6, 7, 8)}
RESERVED_CELLS = ("star-3-5", "halve-7-20", "thin-15-10", "mesh6-15-5")
RESERVED_SEED = 9  # this seed and every later one
VARYING = "varying"


# cell: (family, ((from second, the nominal uplink in Mbit/s), ...)).
CELLS = {
    **{f"star-{v}-{r}": ("star", ((0, str(r)),)) for v, rates in (
        (3, (10, 20)),
        (7, (3, 4, 5, 6, 7, 9, 10, 12, 14, 17, 20, 25, 30)),
        (15, (4, 5, 6, 7, 9, 10, 12, 14, 17, 20, 25, 30)),
        (31, (5, 10, 20)),
    ) for r in rates},
    **{f"halve-{v}-{r}": ("halve", ((0, str(r)), (30, str(r // 2)))) for v, r in ((7, 10), (15, 10), (15, 20))},
    "mesh6-31-10": ("mesh6", ((0, "10"),)),
    "jitter-15-10": ("jitter", ((0, "10"),)),
    # The seed's QoS limit, 80 % of its 10 Mbit/s.
    "limited-15-10": ("limited", ((0, "8"),)),
    "wan-residential-seed": ("wan", ((0, "20"),)),
    "wan-residential-seed-step": ("wan", ((0, "20"), (55, "10"))),
    "wan-residential-seed-varying": ("wan", ((0, VARYING),)),
    "wan-super-peer": ("wan", ((0, "20"),)),
    "wan-super-peer-varying": ("wan", ((0, VARYING),)),
}

CUT = "lowered"
WARM_S = 10
END_S = 60
END_US = END_S * 1_000_000
LINK_BINS = ("0-1", "2", "3-4", "5-8", "9+")
MIN_ROWS = 10
# The truth is steady where its samples over this many seconds (as many as a
# run's start is left out for) are within this factor of each other.
STEADY_S = WARM_S
STEADY = 1.25
# A group's least runs: a cell's in a split (4 stacks, 2 buckets, 4 seeds), the
# fewest any whole-run group has. A group by links is told only past it too,
# since who is in it is no secret (a run's links are in its lines).
MIN_RUNS = 32
PLACES = 3
METERS = ("candidate", "hand", "main_capacity", "main_budget")
COLS = ("e10", "e50", "e90", "in25", "low", "high", "over", "under")
WORST = 10

# The hand net's |e50| over DEV's runs, measured apart from this scorer (the
# median over runs the mean of the middle two, here the nearest rank). A hand
# net more than TOLERANCE away is another net's or another corpus's.
KNOWN = {"pooled": 0.504, "off": 0.328, "profiles": 0.648}
TOLERANCE = 0.03

CORPUS_LIMIT = 12 * 60
CHECK_LIMIT = 60
REPLAY_LIMIT = 10 * 60
FRESH_LIMIT = dev_run.FRESH_LIMIT
BATCH = 12
FREE_GB = 60


def threads():
    return dev_run.threads()


def provenance(repo):
    """HEAD, and whether the working tree has changes under what the replays
    and their scoring are made of; None where git can't say."""
    head = dev_run.git(repo, "rev-parse", "HEAD")
    status = dev_run.git(repo, "status", "--porcelain", "--", "crates", "hack/meterbench", "hack/looped-meter")
    return {"commit": head.strip() if head else None, "dirty": bool(status.strip()) if status is not None else None}


class Run:
    """A run of the corpus: its name, which the truth's directory alone holds,
    and its id, which names its files everywhere else."""

    def __init__(self, split, cell, stack, bucket, seed, salt=b""):
        self.split, self.cell, self.stack, self.bucket, self.seed = split, cell, stack, bucket, seed
        self.name = f"{cell}-{stack}-{bucket}-s{seed}"
        self.id = "r" + hmac.new(salt, self.name.encode(), "sha256").hexdigest()[:16]
        self.family, self.rates = CELLS[cell]

    def rate_at(self, t):
        return next(r for at, r in reversed(self.rates) if at <= t)


def runs(split, salt):
    """{id: Run} of a split, DEV or VALIDATION, in the ids' order: files are
    made in it, and so their times and order say nothing of the names'."""
    out = {}
    for cell in CELLS:
        for stack in STACKS:
            for bucket in BUCKETS:
                for seed in SPLITS[split]:
                    if cell in RESERVED_CELLS or seed >= RESERVED_SEED:
                        raise Failed(f"{cell} seed {seed} is TEST's, not the corpus's")
                    run = Run(split, cell, stack, bucket, seed, salt)
                    if run.id in out:
                        raise Failed("two runs have an id")
                    out[run.id] = run
    return dict(sorted(out.items()))


def everything(salt):
    out = {}
    for split in SPLITS:
        more = runs(split, salt)
        if set(out) & set(more):
            raise Failed("the splits share runs")
        out.update(more)
    return dict(sorted(out.items()))


def load_salt(truth_root):
    """The salt of the runs' ids."""
    try:
        return (Path(truth_root) / "salt").read_bytes()
    except OSError:
        raise Failed("no corpus: `replay_dev.py corpus` makes it") from None


# --- a run's files from its rows -------------------------------------------


def unit_links(run):
    """[(µs of its last push's sending, the links it went to), ...] of the
    units the seed pushed, in order."""
    links, last = defaultdict(set), {}
    for s in run["sends"]:
        if s[7] and s[6] == 0:
            u = s[4] // sim_obs.CHUNKS
            links[u].add(s[0])
            last[u] = max(last.get(u, 0), s[2] * 1000)
    return sorted((last[u], len(links[u])) for u in links)


def links_at(units, t_us):
    """The median links of the units whose last push was sent in the second
    to `t_us`, 0 with none."""
    ts = [t for t, _ in units]
    xs = sorted(n for _, n in units[bisect.bisect_left(ts, t_us - 1_000_000) : bisect.bisect_right(ts, t_us)])
    return xs[len(xs) // 2] if xs else 0


def link_bin(n):
    return "0-1" if n <= 1 else "2" if n == 2 else "3-4" if n <= 4 else "5-8" if n <= 8 else "9+"


def observations(run):
    """(the lines a replay reads, the context over and under read: {second:
    bytes written in the second to it} and [second, copies, copy's rate, links
    present] at each whole second)."""
    lines, wrote, checks, present = [], defaultdict(int), [], 0
    for o in sim_obs.lines(run, cut=CUT, end_us=END_US):
        lines.append(json.dumps(o, separators=(",", ":")))
        kind, t = o["o"], o["t"]
        if kind == "taken":
            wrote[-(-t // 1_000_000)] += o["bytes"]
        elif kind == "present":
            present += 1 if o["present"] else -1
        elif kind == "ctx":
            if t % 1_000_000 == 0:
                checks.append([t // 1_000_000, o["copies"], o["rate"], present])
            if t >= END_US:
                break
    return lines, dict(wrote), checks


def facts_of(run, info):
    """A run's facts, which say neither its cell nor its uplink."""
    counts = dict.fromkeys(LINK_BINS, 0)
    for t, n in unit_links(run):
        if t <= END_US:
            counts[link_bin(n)] += 1
    return {
        "split": info.split,
        "stack": info.stack,
        "bucket": info.bucket,
        "links": len(sim_obs.peers(run)),
        "units": counts,
        "secs": END_S,
    }


def truth_of_run(run, hand, wrote, checks, unplaced):
    """What a run is scored against, `hand` its hand net's readings
    [(t µs, reading or None), ...] and `unplaced` its sends without a
    message."""
    units = unit_links(run)
    ts = [t for t, _ in hand]
    rows = []
    for r in run["meter"]:
        t_ms, capacity, avail, budget = r[:4]
        if not WARM_S * 1000 <= t_ms <= END_S * 1000:
            continue
        i = bisect.bisect_right(ts, t_ms * 1000) - 1
        rows.append([t_ms, avail, capacity, budget, links_at(units, t_ms * 1000), hand[i][1] if i >= 0 else None])
    return {
        "rows": rows,
        "wrote": {str(k): v for k, v in sorted(wrote.items())},
        "checks": checks,
        "unplaced": unplaced,
    }


def file_sha(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def put(path, data, mode=0o444):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.{os.getpid()}")
    tmp.write_bytes(data if isinstance(data, bytes) else data.encode())
    os.chmod(tmp, mode)
    os.replace(tmp, path)


TOKENS = ("tokens.bin", "tokens.jsonl", "schema.json")


def tokens_whole(d):
    """Whether a study directory's tokens are those it recorded."""
    sums = read_json(d / "sums.json")
    if not isinstance(sums, dict) or set(sums) != set(TOKENS):
        return False
    try:
        return all(sha256((d / n).read_bytes()) == sums[n] for n in TOKENS)
    except OSError:
        return False


def relink(src, path):
    """Makes `path` a hard link of `src`."""
    path.parent.mkdir(parents=True, exist_ok=True)
    # Renaming one name of a file to another of its leaves both.
    if path.exists() and path.samefile(src):
        return
    tmp = path.with_name(f".{path.name}.{os.getpid()}")
    tmp.unlink(missing_ok=True)
    os.link(src, tmp)
    os.replace(tmp, path)


def dumps(o):
    return json.dumps(o, separators=(",", ":"), sort_keys=True) + "\n"


def replay_args(obs, weights):
    return ["replay", "--obs", str(obs), "--meters", f"looped:{weights}"]


def stdin_args(meter):
    """A replay of the lines on stdin."""
    return ["replay", "--meters", meter]


def is_reading(t, cap):
    # No nan or infinity, and no int a float doesn't hold.
    return type(t) is int and (cap is None or type(cap) in (int, float) and abs(cap) <= sys.float_info.max)


def read_readings(text, what):
    """[(t µs, capacity or None), ...] of a replay's output."""
    try:
        out = [(m["t"], m["cap"]) for m in map(json.loads, text.splitlines())]
    except (ValueError, KeyError, TypeError, RecursionError):
        raise Failed(f"{what}: the replay's output isn't readings") from None
    if not all(is_reading(t, cap) for t, cap in out):
        raise Failed(f"{what}: the replay's readings aren't numbers")
    if not out or any(a >= b for (a, _), (b, _) in zip(out, out[1:])) or out[-1][0] < END_US:
        raise Failed(f"{what}: the replay's readings don't reach {END_S} s in order")
    return out


def until(obs, secs):
    """The lines of the file `obs` to the reading at `secs` s."""
    out = []
    with open(obs, "rb") as f:
        for line in f:
            out.append(line)
            if b'"ctx"' in line and (o := json.loads(line))["o"] == "ctx" and o["t"] == secs * 1_000_000:
                return b"".join(out)
    raise Failed(f"{Path(obs).stem} has no reading at {secs} s")


def as_they_come(whole, again, start, cut, times):
    """Refuses a meter whose output of a run's lines, `whole`, isn't readings
    at `times`, isn't its output of them `again`, or to `cut` s isn't its
    output of the lines to there alone, `start` (it read later ones)."""
    if [t for t, _ in read_readings(whole, "its replay")] != times:
        raise Failed("its readings aren't at the frozen bench's times")
    if again != whole:
        raise Failed("a second replay isn't the first")
    n = sum(t <= cut * 1_000_000 for t in times)
    if start != b"".join(whole.splitlines(keepends=True)[:n]):
        raise Failed(f"its readings to {cut} s aren't those of the lines to {cut} s alone")


def obs_paths(root, info):
    base = Path(root) / "obs" / info.split / info.id
    return base.with_name(base.name + ".jsonl"), base.with_name(base.name + ".json")


def unplaced(run, what):
    """How many of a run's sends its tally leaves without a message; refuses a
    run whose frames aren't where its lines put them."""
    counts = sim_obs.tally(run)
    if why := sim_obs.wrong(counts):
        raise Failed(f"{what}: its frames aren't where its lines put them ({', '.join(why)})")
    return counts["unplaced"]


def make_run(run, info, root, truth_root, bench, hand):
    """A run's files: its lines and facts under `root`, and with `truth_root`
    what it is scored against."""
    lost = unplaced(run, info.id)
    lines, wrote, checks = observations(run)
    obs, facts_path = obs_paths(root, info)
    put(obs, "\n".join(lines) + "\n")
    put(facts_path, dumps(facts_of(run, info)))
    if truth_root is not None:
        got = subprocess.run([bench, *replay_args(obs, hand)], capture_output=True, text=True, env=dev_run.child_env())
        if got.returncode:
            raise RuntimeError(f"{info.id}: the hand net's replay failed: {got.stderr.strip()}")
        truth = truth_of_run(run, read_readings(got.stdout, info.id), wrote, checks, lost)
        put(Path(truth_root) / info.split / f"{info.id}.json", dumps(truth))


def worker_setup(db):
    """A worker's environment: no STRIMS_* variable, the lake its root, and
    killed with the harness."""
    for k in [k for k in os.environ if k.startswith("STRIMS_")]:
        del os.environ[k]
    os.environ["SIM_DB_ROOT"] = str(db)
    if dev_run.LIBC is not None:
        dev_run.LIBC.prctl(dev_run.PR_SET_PDEATHSIG, signal.SIGKILL, 0, 0, 0)


def make_batch(src, jobs, root, truth_root, bench, hand, salt):
    """Makes the files of some of a source's runs, [(k, id), ...]; how many."""
    info = everything(salt)
    rows = sim_obs.load_runs(src, [k for k, _ in jobs])
    for k, run in jobs:
        make_run(rows.pop(k), info[run], root, truth_root, bench, hand)
    return len(jobs)


# --- the truth ---------------------------------------------------------------


class Truth:
    """What a split's runs are scored against: read by `run` and `validate`
    after their charge, through the ids of their split's runs alone."""

    def __init__(self, root, split):
        self.root, self.split = Path(root), split
        self.runs = runs(split, load_salt(root))
        self.manifest = read_json(self.root / "manifest.json")
        if not self.manifest:
            raise Failed("no corpus: `replay_dev.py corpus` makes it")

    def path(self, run):
        if run not in self.runs:
            raise Failed(f"{run} is not one of {self.split}'s runs")
        return self.root / self.split / f"{run}.json"

    def bytes(self, run):
        data = self.path(run).read_bytes()
        if sha256(data) != self.manifest["runs"][run]["truth"]:
            raise Failed(f"{run}: what it is scored against isn't the manifest's")
        return data

    def verify(self):
        for run in self.runs:
            self.bytes(run)

    def read(self, run):
        return json.loads(self.bytes(run))


# --- scores ------------------------------------------------------------------


def finite(x):
    return x is not None and 0 < x < float("inf")


def rows_of(truth):
    """A run's scored samples [(ms, avail, capacity, budget, links, hand), ...]."""
    return [
        (t, avail, cap, budget, links, hand)
        for t, avail, cap, budget, links, hand in truth["rows"]
        if finite(avail) and finite(cap) and finite(budget) and finite(hand)
    ]


def post_steps(info, rows):
    """{"fall" or "rise": indices into `rows`} of a run's samples after its
    uplink's steps: from each to where the truth has been steady (STEADY_S,
    STEADY), or to the next step or the end. A step to or from a rate that
    varies has no direction."""
    out = {}
    for (_, old), (at, new), (until, _) in zip(info.rates, info.rates[1:], (*info.rates[2:], (END_S, None))):
        if VARYING in (old, new):
            continue
        part = out.setdefault("fall" if float(new) < float(old) else "rise", [])
        after = [i for i, r in enumerate(rows) if at * 1000 < r[0] <= until * 1000]
        for n, i in enumerate(after):
            part.append(i)
            since = rows[i][0] - STEADY_S * 1000
            span = [rows[k][1] for k in after[: n + 1] if rows[k][0] >= since]
            if rows[after[0]][0] <= since and max(span) <= STEADY * min(span):
                break
    return out


def stats(info, part, truth, rows, values, steps=True):
    """The scores of one meter's readings over `part` (indices into `rows`):
    score.py's track, or None without a reading. Without `steps` the seconds
    after a step are scored as any are."""
    rs = [(rows[i][0] / 1000, values[i]) for i in part]
    by_t = {rows[i][0] / 1000: rows[i][1] for i in part}
    ups = [(at, 1.0) for at, _ in info.rates[1:]] if steps else []
    cond = {"up": 1.0, "up_steps": ups, "secs": END_S}
    checks = [{"t": s * 1e6, "copies": c, "rate": r, "present": p} for s, c, r, p in truth["checks"]]
    wrote = {int(k): v for k, v in truth["wrote"].items()}
    got = bench_score.track(cond, rs, checks, wrote, WARM_S, by_t.get)
    if not got["e"]:
        return None
    out = {"n": len(got["e"]), **{k: got[k] for k in ("in25", "low", "high", "over", "under")}}
    out.update({f"e{p}": bench_score.q(got["e"], p / 100) for p in (10, 50, 90)})
    out["abs_e50"] = abs(out["e50"])
    return out


def score_run(info, truth, readings):
    """{part: {meter: scores}} of a run, its parts all, ("links", bin),
    ("rate", rate) and ("post-step", "fall" or "rise") of 10 rows and more;
    `readings` the candidate's, or None for the meters the corpus holds. Null
    readings and the rows' count too."""
    rows = rows_of(truth)
    values = {"hand": [r[5] for r in rows], "main_capacity": [r[2] for r in rows], "main_budget": [r[3] for r in rows]}
    nulls = 0
    if readings is not None:
        ts = [t for t, _ in readings]
        values["candidate"] = []
        for r in rows:
            i = bisect.bisect_right(ts, r[0] * 1000) - 1
            cap = readings[i][1] if i >= 0 else None
            nulls += cap is None
            values["candidate"].append(1.0 if cap is None else cap)
    parts = {"all": list(range(len(rows)))}
    for kind, key in (("links", lambda r: link_bin(r[4])), ("rate", lambda r: info.rate_at(r[0] / 1000))):
        for i, r in enumerate(rows):
            parts.setdefault((kind, key(r)), []).append(i)
    parts.update({("post-step", way): ix for way, ix in post_steps(info, rows).items()})
    out = {}
    for part, ix in parts.items():
        steps = part[0] != "post-step"
        got = {m: stats(info, ix, truth, rows, values[m], steps) for m in METERS if m in values}
        if not got["hand"] or part != "all" and got["hand"]["n"] < MIN_ROWS:
            continue
        out[part] = got
    return out, nulls, len(rows)


def groups_of(info, part):
    """The groups a run's part is in: [(kind, label), ...]."""
    if part == "all":
        return [
            ("pooled", "all"),
            ("bucket", info.bucket),
            ("stack", info.stack),
            ("stack,bucket", f"{info.stack},{info.bucket}"),
            ("family", info.family),
        ]
    kind, label = part
    if kind == "links":
        return [("links", label), ("bucket,links", f"{info.bucket} {label}")]
    return [(kind, label)]


def rounded(x):
    """A median to PLACES. The median of a group's runs is one run's score;
    what hides whose is that the group's readers don't know which run it is
    (the module's docs)."""
    return None if x is None else round(x, PLACES) + 0.0


def merge(results, groups=groups_of, counted="hand", kinds=None, key=None):
    """The summary's groups: {kind: {label: {meter: medians over runs}}}, of
    MIN_RUNS runs or more (by the runs of meter `counted`). `groups` gives a
    run's groups, `kinds` the kinds in order, `key` a label's sort key
    within a kind."""
    into = defaultdict(lambda: defaultdict(list))
    for info, parts in results:
        for part, meters in parts.items():
            for group in groups(info, part):
                for meter, s in meters.items():
                    if s:
                        into[group][meter].append(s)
    out = defaultdict(dict)
    for (kind, label), meters in into.items():
        if len(meters[counted]) < MIN_RUNS:
            continue
        out[kind][label] = {
            m: {
                "runs": len(ss),
                "rows": sum(s["n"] for s in ss),
                **{c: rounded(bench_score.med([s[c] for s in ss])) for c in (*COLS, "abs_e50")},
            }
            for m, ss in meters.items()
        }
    key = key or sort_key
    return {k: dict(sorted(out[k].items(), key=lambda kv: key(k, kv[0]))) for k in kinds or KINDS_ORDER if k in out}


KINDS_ORDER = ("pooled", "bucket", "stack", "stack,bucket", "links", "bucket,links", "family", "rate", "post-step")


def sort_key(kind, label):
    if kind == "stack,bucket":
        s, b = label.split(",")
        return (STACKS.index(s), BUCKETS.index(b))
    if kind == "rate":
        return (0, float(label)) if label != VARYING else (1, 0.0)
    if kind == "links":
        return LINK_BINS.index(label)
    if kind == "bucket,links":
        b, bin_ = label.split()
        return (b, LINK_BINS.index(bin_))
    return label


def worst(results):
    """The ids of the runs whose |e50| the candidate has most more of than the
    hand net, most first and by how much not told."""
    out = []
    for info, parts in results:
        c, h = parts["all"].get("candidate"), parts["all"].get("hand")
        if c and h and c["abs_e50"] > h["abs_e50"]:
            out.append((c["abs_e50"] - h["abs_e50"], info.id))
    return [run for _, run in sorted(out, reverse=True)[:WORST]]


def score(infos, truths, readings, with_worst):
    """The summary of a split's runs `infos` ({id: Run}): `truths` {id: what it
    is scored against}, `readings` {id: candidate's readings} or None."""
    split = next(iter(infos.values())).split
    results, nulls, rows = [], 0, 0
    for run, info in infos.items():
        parts, n, k = score_run(info, truths[run], readings[run] if readings is not None else None)
        nulls, rows = nulls + n, rows + k
        if "all" not in parts:
            raise Failed(f"{run} has no sample to score")
        results.append((info, parts))
    groups = merge(results)
    out = {"split": split, "runs": len(infos), "rows": rows, "headline": groups["pooled"]["all"], "groups": groups}
    if readings is not None:
        out["null_readings"] = nulls
        if with_worst:
            out["worst"] = worst(results)
    return out


def hand_check(summary):
    """Lines saying how far the hand net's |e50| over DEV is from KNOWN, and
    whether each is within TOLERANCE."""
    g = summary["groups"]
    got = {"pooled": g["pooled"]["all"]["hand"], **{b: g["bucket"][b]["hand"] for b in BUCKETS if b in g["bucket"]}}
    lines, ok = [], True
    for name, known in KNOWN.items():
        if name not in got:
            continue
        x = got[name]["abs_e50"]
        good = abs(x - known) <= TOLERANCE
        ok = ok and good
        past = "" if good else f", PAST {TOLERANCE}"
        lines.append(f"hand |e50| {name}: {x:.3f}, known {known:.3f} ({x - known:+.3f}{past})")
    return lines, ok


# The tables' columns: their heads, scores and widths.
COLUMNS = (
    ("|e50|", "abs_e50", 7),
    *((c, c, 7) for c in ("e10", "e50", "e90")),
    *((c, c, 6) for c in ("in25", "low", "high", "over", "under")),
)


def table(groups, order=METERS, width=34):
    out = [f"{'group':<{width}}{'meter':<15}{'runs':>5}{'rows':>7}" + "".join(f"{c:>{w}}" for c, _, w in COLUMNS)]
    for kind, labels in groups.items():
        for label, meters in labels.items():
            for meter in order:
                d = meters.get(meter)
                if not d:
                    continue
                name = label if kind == "pooled" else f"{kind}={label}"
                name = name if meter == next(m for m in order if m in meters) else ""
                out.append(
                    f"{name:<{width}}{meter:<15}{d['runs']:>5}{d['rows']:>7}" + "".join(num(d[k], 2, w) for _, k, w in COLUMNS)
                )
    return "\n".join(out)


# --- the ledger ----------------------------------------------------------------


class Ledger(dev_run.Ledger):
    """The uses of the DEV and VALIDATION runs, a line each. A line that isn't
    a use (torn by a kill, or edited) stays as it is and counts as a spent use
    of each kind."""

    def lines(self):
        """[(bytes, its use or None), ...], but the blank ones."""
        try:
            raw = self.path.read_bytes()
        except FileNotFoundError:
            return []
        out = []
        for line in raw.split(b"\n"):
            if not line.strip():
                continue
            try:
                e = json.loads(line)
            except ValueError:
                e = None
            ok = isinstance(e, dict) and e.get("kind") in KINDS and isinstance(e.get("id"), str)
            out.append((line, e if ok and type(e.get("n")) is int else None))
        return out

    def entries(self):
        return [e for _, e in self.lines() if e is not None]

    def unreadable(self):
        return sum(e is None for _, e in self.lines())

    def of(self, kind):
        return [e for e in self.entries() if e["kind"] == kind]

    def left(self, kind="dev"):
        return max(0, KINDS[kind] - len(self.of(kind)) - self.unreadable())

    def append(self, entry):
        with open(self.path, "ab+") as f:
            end = f.seek(0, os.SEEK_END)
            if end and (f.seek(end - 1), f.read(1))[1] != b"\n":
                f.write(b"\n")
            f.write((json.dumps(entry, sort_keys=True) + "\n").encode())
            f.flush()
            os.fsync(f.fileno())

    def update(self, n, fields):
        """Fills `fields` into use `n`'s line, the file replaced whole and its
        other lines as they were."""
        lines = [json.dumps({**e, **fields}, sort_keys=True).encode() if e and e["n"] == n else raw for raw, e in self.lines()]
        tmp = self.path.with_name(self.path.name + ".tmp")
        with open(tmp, "wb") as f:
            f.write(b"".join(x + b"\n" for x in lines))
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, self.path)
        d = os.open(self.path.parent, os.O_RDONLY)
        try:
            os.fsync(d)
        finally:
            os.close(d)


# --- the harness -----------------------------------------------------------------


class Overran(Failed):
    """A pool of children stopped at its limit."""


def one_line(text):
    """`text` as a line a record may hold: printable, REASON characters of it
    at most."""
    return "".join(c if c.isprintable() else "?" for c in text[:REASON])


def last_lines(err, n):
    """The last `n` lines of a child's stderr, the file `err` (of its last
    ERR_KEPT bytes)."""
    err.seek(max(0, err.seek(0, os.SEEK_END) - ERR_KEPT))
    return [one_line(x) for x in err.read().decode(errors="replace").strip().splitlines()[-n:]]


def last_line(err, code):
    """Why a child failed: the last line of its stderr, the file `err`, or its
    exit code `code`."""
    if code == 128 + signal.SIGXFSZ:
        return f"it wrote past {OUT_LIMIT >> 20} MiB"
    return (last_lines(err, 1) or [f"exit {code}"])[0]


def run_all(tasks, limit, cwd, done=None, slots=None):
    """Runs children, `tasks` a (name, command, stdout file) of each, and a
    file to read on stdin where a fourth is given, threads() (or `slots`) at a
    time and from this thread (a parent-death signal is its thread's), within
    `limit` s; `done(name)` as each succeeds. Their stderr goes to files, so
    none waits for a reader."""
    deadline = time.monotonic() + limit
    todo, live = iter(tasks), {}
    try:
        while True:
            while len(live) < (slots or threads()):
                task = next(todo, None)
                if task is None:
                    break
                name, cmd, out, *lines = task
                err = tempfile.TemporaryFile()
                try:
                    with open(out, "w") as f, open(lines[0] if lines else os.devnull) as given:
                        p = spawn(cmd, cwd, stdin=given, stdout=f, stderr=err)
                except BaseException:
                    err.close()
                    raise
                live[p] = name, err
            if not live:
                return
            for p in [p for p in live if p.poll() is not None]:
                name, err = live.pop(p)
                with err:
                    if p.returncode:
                        raise Failed(f"{name}: {last_line(err, p.returncode)}")
                if done:
                    done(name)
            if time.monotonic() > deadline:
                raise Overran(f"the children ran past {limit:.0f} s")
            time.sleep(0.005)
    finally:
        for p, (_, err) in live.items():
            stop(p)
            p.wait()
            err.close()


# --- what is scored --------------------------------------------------------------

BWRAP = "/usr/bin/bwrap"
PRLIMIT = "/usr/bin/prlimit"
BASH = "/bin/bash"
# Where the system's programs and libraries are, /usr but for these.
SYSTEM = ("bin", "sbin", "lib", "lib32", "lib64", "libx32")
# The most a candidate's replay may write to a file, its stdout one and its
# stderr one (a run's readings are some 30 KB); what of a child's stderr is
# read; and the characters a record holds of a reason.
OUT_LIMIT = 16 << 20
ERR_KEPT = 64 << 10
REASON = 400
# Where a candidate's build has its sources: the directories above them hold
# nothing else.
CAND = "/cand/src"
# The source its lock file may name, and that one's directories in cargo's
# registry.
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
CRATES_DIRS = "*/index.crates.io-*"
# The last lines of a failed build's stderr that are told.
BUILD_LINES = 20
# Whether the port $1 of this machine answers.
KNOCK = 'exec 3<>"/dev/tcp/127.0.0.1/$1"'
# Refuses what isn't a sandbox (and has no /dev): where there is an
# environment, a network (the port $1 answers) or a path $2 ..., or more than
# /out to write to.
LOOK = f"""
env | while IFS= read -r v; do case ${{v%%=*}} in PATH|PWD|SHLVL|_) ;; *) echo "${{v%%=*}} is set" >&2; exit 1;; esac; done || exit 1
if ({KNOCK}) 2>&-; then echo "the network is there" >&2; exit 1; fi
shift
for p; do if [ -e "$p" ]; then echo "$p is there" >&2; exit 1; fi; done
touch /out/x || exit 1
for d in / /usr /usr/bin /meter; do if [ -w "$d" ]; then echo "$d is writable" >&2; exit 1; fi; done
"""
# A program's name: one of the bench's meters that read their links alone.
METER = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,31}")
LOOPED = "looped:"
# A reading's lines, which a meter is loaded on before a use of it.
FEW_LINES = (
    '{"ev":"o","t":0,"o":"links","present":[true]}\n'
    '{"ev":"o","t":0,"o":"ctx","role":"seed","cut":false,"copies":1,"rate":1,"elapsed":0}\n'
)


def alone(path):
    """The words a sandbox starts with: namespaces of its own, no environment
    but PATH, which is `path`, and the system's programs and libraries, read
    only."""
    words = [BWRAP, "--unshare-all", "--die-with-parent", "--clearenv", "--setenv", "PATH", path, "--ro-bind", "/usr", "/usr"]
    for d in SYSTEM:
        there = Path("/", d)
        if there.is_symlink():
            words += ["--symlink", os.readlink(there), str(there)]
        elif there.is_dir():
            words += ["--ro-bind", str(there), str(there)]
    return words


def sandbox(program, files=(), memory=None, out_size=None):
    """The words that run `program` where it reads the system's programs and
    libraries, itself, the `files` ((a path there, a file), ...) and its stdin,
    writes its stdout and /out, a directory of its own that goes with it, and
    reaches no network, process, repository or home directory. No file it
    writes passes OUT_LIMIT; where given, its address space stays within
    `memory` bytes and /out within `out_size`. Its arguments follow them."""
    words = [PRLIMIT, f"--fsize={OUT_LIMIT}", *([f"--as={memory}"] if memory else []), *alone("/usr/bin:/bin")]
    for there, file in (("/meter", program), *files):
        words += ["--ro-bind", str(file), there]
    sized = ["--size", str(out_size)] if out_size else []
    return [*words, *sized, "--tmpfs", "/out", "--chdir", "/out", "--remount-ro", "/", "--", "/meter"]


class Frozen(dev_run.Bench):
    """The frozen bench, which made the hand net's readings the candidates'
    are put beside and which reads every weights file: the manifest's, kept in
    `state`."""

    def __init__(self, repo, state):
        super().__init__(repo)
        self.file = Path(state) / "frozen-bench" / "meter_bench"
        self.manifest = Path(state) / "replay-truth" / "manifest.json"

    def build(self, limit=0):
        """Its path, its bytes checked; nothing is built."""
        want = (read_json(self.manifest) or {}).get("bench_sha256")
        if not want:
            raise Failed("no corpus: `replay_dev.py corpus` makes it")
        got = file_sha(self.file) if self.file.is_file() else "missing"
        if got != want:
            raise Failed(f"{self.file} is {got[:12]}, and the frozen bench the manifest names is {want[:12]}: it is put back there")
        self.path = str(self.file)
        return self.path

    def keep(self, path):
        """Keeps the bench at `path`, a corpus's own, where it isn't yet."""
        if not self.file.is_file() or file_sha(self.file) != file_sha(path):
            put(self.file, Path(path).read_bytes(), 0o555)


def clear(d):
    """Removes a build's directory `d`, some of which it may have left
    unwritable."""
    try:
        subprocess.run(["chmod", "-R", "u+rwx", str(d)], check=True, capture_output=True)
        shutil.rmtree(d)
    except (OSError, subprocess.SubprocessError) as e:
        raise Failed(f"{d}, a build's, can't be removed ({e}): it is removed by hand first") from None


class Candidates:
    """The meter_bench of a commit: `root`'s bin/<commit>/ holds the binary
    and its record. A build runs the commit's own code (its build scripts and
    macros), so it has a sandbox, `shut`'s, and a directory of its own,
    `room`'s: nothing it writes is there for another, and the harness reads
    its messages and its bench alone."""

    def __init__(self, repo, root, home=None):
        self.repo, self.root = Path(repo), Path(root)
        self.home = Path(home) if home is not None else Path.home()

    def commit(self, rev):
        """The full name of the commit `rev` names."""
        got = dev_run.git(self.repo, "rev-parse", "--verify", "--quiet", "--end-of-options", f"{rev}^{{commit}}")
        if got is None:
            raise Failed(f"{rev} names no commit here")
        return got.strip()

    def built(self, commit):
        """(path, sha256) of `commit`'s binary, or None where it isn't built
        or isn't the one recorded."""
        d = self.root / "bin" / commit
        path, rec = d / "meter_bench", read_json(d / "build.json")
        if not isinstance(rec, dict) or not path.is_file():
            return None
        got = file_sha(path)
        return (str(path), got) if rec == {"commit": commit, "dirty": False, "bench_sha256": got} else None

    @contextlib.contextmanager
    def lock(self):
        """One build at a time, so that a directory `room` finds is of one
        that was killed."""
        self.root.mkdir(parents=True, exist_ok=True)
        with open(self.root / ".lock", "w") as f:
            try:
                fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise Failed(f"another call builds in {self.root}") from None
            yield

    @contextlib.contextmanager
    def room(self):
        """A build's directory, new, and removed after it; what a killed one
        left goes first."""
        for d in self.root.glob("build-*"):
            clear(d)
        d = Path(tempfile.mkdtemp(prefix="build-", dir=self.root))
        try:
            yield d
        finally:
            clear(d)

    def checkout(self, commit, d):
        """Puts `commit`'s tree in d/src: git runs in this repository, never
        where a build writes, and archives the tree rather than the commit,
        which it would fill the repository's names in (export-subst)."""
        tar, src = d / "tree.tar", d / "src"
        src.mkdir()
        if dev_run.git(self.repo, "archive", "--format=tar", f"--output={tar}", f"{commit}^{{tree}}") is None:
            raise Failed(f"git doesn't archive {commit[:12]}")
        try:
            with tarfile.open(tar) as f:
                # `data` refuses a link out of the tree, which the fetch,
                # outside the sandbox, would follow.
                f.extractall(src, filter="data")
        except tarfile.FilterError as e:
            raise Failed(f"a candidate's files are its commit's own, and {one_line(e.tarinfo.name)} isn't one") from None
        try:
            # Where the build's target/ is mounted, which a link of the
            # commit's would put elsewhere.
            (src / "target").mkdir()
        except FileExistsError:
            raise Failed("a candidate's target/ is its build's, and the commit has one") from None
        return src

    def fetch(self, src, d, limit):
        """Downloads what the lock file of `src` names, for the build, which
        has no network. None of the commit's code runs: cargo takes its
        settings and rustup its toolchain, which may name programs, from the
        working directory, the root. The target/ it writes to is d/fetch."""
        try:
            lock = tomllib.loads((src / "Cargo.lock").read_text())
            sources = {p.get("source", CRATES_IO) for p in lock.get("package", []) + lock.get("patch", {}).get("unused", [])}
        except (OSError, ValueError, AttributeError, TypeError):
            raise Failed("the commit has no Cargo.lock cargo would read") from None
        # cargo would fetch from any other too, a repository of this machine's
        # say, and the build hasn't those.
        if others := sources - {CRATES_IO}:
            raise Failed(f"a candidate's dependencies are its own and crates.io's, and its Cargo.lock names {one_line(min(map(str, others)))}")
        env = {k: v for k, v in dev_run.child_env().items() if not k.startswith(("CARGO", "RUST"))}
        cargo = shutil.which("cargo", path=f"{self.home}/.cargo/bin:/usr/bin:/bin")
        if cargo is None:
            raise Failed(f"no cargo in {self.home}/.cargo/bin or /usr/bin")
        with tempfile.TemporaryFile(dir=d) as err:
            cmd = [cargo, "fetch", "--locked", "--manifest-path", str(src / "Cargo.toml")]
            env = {**env, "HOME": str(self.home), "CARGO_TARGET_DIR": str(d / "fetch")}
            p = spawn(cmd, "/", env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=err)
            code, _, _ = finish(p, limit)
            if code is None:
                raise Failed(f"cargo fetch ran past {limit:.0f} s")
            if code:
                raise Failed(f"cargo fetch: {last_line(err, code)}")

    def shut(self, src, target):
        """The words that run a build of the sources `src` in `target`: it
        reads them, the system's programs and libraries, the toolchain and
        cargo's downloads from crates.io (its others may be a repository of
        this machine's), writes target/ and a /tmp of its own, and reaches no
        network, process, repository or anything else of the home directory.
        The sources are at CAND, so that cargo takes no settings from a
        directory above them; the toolchain and the downloads are where they
        are, since a binary holds their paths. The build is the sandbox's
        first process, so that nothing of it is left to write once it has
        ended, and no environment but its own is there to read."""

        def home(d):
            return str(self.home / d)

        words = [*alone(f"{home('.cargo/bin')}:/usr/bin:/bin"), "--as-pid-1", "--setenv", "HOME", str(self.home)]
        # The system's compiler is a link through it.
        words += ["--ro-bind-try", "/etc/alternatives", "/etc/alternatives"]
        # cargo has its locks in ~/.cargo.
        words += ["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", home(".cargo")]
        for p in (home(".cargo/bin"), *map(str, (self.home / ".cargo/registry").glob(CRATES_DIRS)), home(".rustup")):
            words += ["--ro-bind-try", p, p]
        words += ["--ro-bind", str(src), CAND, "--bind", str(target), f"{CAND}/target"]
        return [*words, "--chdir", CAND, "--remount-ro", "/", "--"]

    def messages(self, cmd, d, limit):
        """The stdout of the build `cmd`, within `limit` s. It has no stdin,
        and what it says goes to files of its own in `d`, since the caller's
        it could open again and read; past OUT_LIMIT in one it is stopped."""
        deadline = time.monotonic() + limit
        with tempfile.TemporaryFile(dir=d) as out, tempfile.TemporaryFile(dir=d) as err:
            p = spawn(cmd, "/", stdin=subprocess.DEVNULL, stdout=out, stderr=err)
            try:
                while p.poll() is None:
                    if time.monotonic() > deadline:
                        raise Failed(f"the build ran past {limit:.0f} s")
                    if max(os.fstat(f.fileno()).st_size for f in (out, err)) > OUT_LIMIT:
                        raise Failed(f"the build said more than {OUT_LIMIT >> 20} MiB")
                    time.sleep(0.02)
            except BaseException:
                stop(p)
                p.wait()
                raise
            if p.returncode:
                raise Failed("\n  ".join([f"the build failed (exit {p.returncode})", *last_lines(err, BUILD_LINES)]))
            out.seek(0)
            return out.read(OUT_LIMIT)

    def make(self, commit, limit):
        """The bytes of `commit`'s bench, built from nothing within `limit`
        s."""
        if not os.access(BWRAP, os.X_OK):
            raise Failed(f"no {BWRAP}: a candidate is built and run in its sandbox alone")
        deadline = time.monotonic() + limit
        with self.room() as d:
            src, target = self.checkout(commit, d), d / "target"
            target.mkdir()
            self.fetch(src, d, limit)
            print(f"building {commit[:12]}'s meter_bench (release)", file=sys.stderr, flush=True)
            cmd = [*self.shut(src, target), *dev_run.BUILD, "--locked", "--offline"]
            said = self.messages(cmd, d, max(1.0, deadline - time.monotonic()))
            try:
                path = Path(dev_run.artifact(said))
            except (ValueError, AttributeError, KeyError, TypeError):
                raise Failed("the build's messages aren't cargo's") from None
            if not path.is_relative_to(f"{CAND}/target"):
                raise Failed(f"the build's bench isn't in its target/ ({one_line(str(path))})")
            path = target / path.relative_to(f"{CAND}/target")
            # A link's file may be one the build couldn't read.
            if not path.is_file() or not path.resolve().is_relative_to(target.resolve()):
                raise Failed("the build's bench isn't a file of its target/")
            return path.read_bytes()

    def build(self, rev, limit):
        """(commit, path, sha256) of the bench of the commit `rev` names,
        built within `limit` s where it isn't."""
        commit = self.commit(rev)
        with self.lock():
            if got := self.built(commit):
                return commit, *got
            data = self.make(commit, limit)
            d = self.root / "bin" / commit
            put(d / "meter_bench", data, 0o555)
            rec = {"commit": commit, "dirty": False, "bench_sha256": sha256(data)}
            put(d / "build.json", json.dumps(rec, sort_keys=True) + "\n")
            return commit, *self.built(commit)

    def again(self, commit, sha, limit):
        """Refuses a kept bench of `commit`, `sha` its sha256, that another
        build of the commit, within `limit` s, isn't, byte for byte."""
        with self.lock():
            got = sha256(self.make(commit, limit))
        if got != sha:
            kept = self.root / "bin" / commit
            raise Failed(f"{commit[:12]} built from nothing is {got[:12]}, and the bench kept of it {sha[:12]}: {kept} is removed by hand first")


class Weights:
    """A weights file, which the frozen bench reads. Weights run nothing of
    their own, so their replays aren't sandboxed."""

    # What snapshot.json holds of a use's entry.
    HELD = ("note", "kind", "sha256", "write_weights_sha256", "commit", "bench_sha256", "dirty")

    def __init__(self, path):
        self.path = Path(path).resolve()

    def read(self):
        try:
            self.raw = self.path.read_bytes()
        except OSError as e:
            raise Failed(f"{self.path}: {e.strerror}")
        script = self.path.parent / "write_weights.py"
        self.script = script.read_bytes() if script.is_file() else None

    def prepare(self, h):
        """What a use's ledger entry says of it, its bench found."""
        self.bench = h.frozen.build()
        return {
            "sha256": sha256(self.raw),
            "write_weights_sha256": sha256(self.script) if self.script is not None else None,
            "bench_sha256": file_sha(self.bench),
            **provenance(h.repo),
        }

    def check(self, h):
        h.check(self.raw)

    def canary(self, h):
        """None: its bench is the frozen one."""

    def keep(self, d):
        """Its copies in a use's directory, which its replays read; what
        snapshot.json says of it."""
        self.copy = d / dev_run.SNAPSHOT
        self.copy.write_bytes(self.raw)
        if self.script is not None:
            (d / "write_weights.py").write_bytes(self.script)
        return {"weights": str(self.path)}

    def replay(self, run, obs, out):
        """A replay of a run's lines, run_all's task."""
        return run, [self.bench, *replay_args(obs, self.copy)], out

    def said(self, entry):
        """What summary.json says of a use of it."""
        return {"sha256": entry["sha256"]}


class Program:
    """The meter `meter` of the bench of the commit `rev` names. Its code is
    the candidate's, so it runs in the sandbox."""

    HELD = ("note", "kind", "meter", "commit", "bench_sha256", "reference_bench_sha256", "dirty", "harness")

    def __init__(self, meter, rev):
        self.meter, self.rev = meter, rev

    def read(self):
        if not METER.fullmatch(self.meter):
            raise Failed(f"{self.meter}: a program is named by one of the bench's meters")

    def prepare(self, h):
        try:
            commit, self.bench, sha = h.candidates.build(self.rev, FRESH_LIMIT)
        except Failed as e:
            raise Failed(f"{e}; nothing is spent (`{h.TOOL} build --commit {self.rev}` builds it)") from None
        h.frozen.build()
        return {
            "sha256": None,
            "write_weights_sha256": None,
            "meter": self.meter,
            "commit": commit,
            "dirty": False,
            "bench_sha256": sha,
            "reference_bench_sha256": h.frozen.sha256(),
            "harness": provenance(h.repo),
        }

    def check(self, h):
        h.check_sandbox()
        h.check_program(self.bench, self.meter)

    def canary(self, h):
        h.canary(self.bench, self.meter)

    def keep(self, d):
        """Nothing: its commit and its bench's sha256 are in the entry."""
        return {}

    def replay(self, run, obs, out):
        return run, [*sandbox(self.bench), *stdin_args(self.meter)], out, obs

    def said(self, entry):
        return {k: entry[k] for k in ("meter", "commit", "bench_sha256", "reference_bench_sha256")}


def one_each(infos):
    """The first of `infos` ({id: Run}) of each stack and bucket."""
    out = {}
    for n, i in infos.items():
        out.setdefault((i.stack, i.bucket), n)
    return {n: infos[n] for n in out.values()}


class Harness:
    """Over `state` (the repository's shared records) and `work` (this
    checkout's bulky files)."""

    # The lock's file, in `state`, and the tool it names in its refusal.
    LOCK, TOOL = ".replay-lock", "replay_dev.py"
    # This checkout's directory of the bulky files, in target/looped-meter/.
    WORK = "replay-dev"

    def __init__(self, state=None, work=None, bench=None, out=sys.stdout, repo=REPO, workers=None, candidates=None):
        self.repo = Path(repo)
        self.state = Path(state) if state is not None else dev_run.state_root(self.repo)
        self.work = Path(work) if work is not None else self.repo / "target" / "looped-meter" / self.WORK
        # This checkout's bench, which makes the corpus.
        self.bench = bench or dev_run.Bench(self.repo)
        self.frozen = Frozen(self.repo, self.state)
        self.candidates = candidates or Candidates(self.repo, self.repo / "target" / "looped-meter" / "cand")
        self.out = out
        self.truth_root = self.state / "replay-truth"
        self.ledger = Ledger(self.state / "replay-ledger.jsonl")
        self.workers = max(1, threads() // 2) if workers is None else workers
        # Whether a use is charged: what follows says what it can.
        self.charged = False

    def say(self, *lines):
        """Prints `lines`. Once a use is charged, a reader that went away (a
        closed pipe) is nothing to it."""
        if self.out is None:
            return
        try:
            for line in lines:
                print(line, file=self.out, flush=True)
        except OSError:
            if not self.charged:
                raise
            if self.out is sys.stdout:
                os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
            self.out = None

    def budgets(self):
        self.say("budget: " + ", ".join(f"{self.ledger.left(k)} of {n} {k} uses left" for k, n in KINDS.items()))

    def lock(self):
        self.state.mkdir(parents=True, exist_ok=True)
        f = open(self.state / self.LOCK, "w")
        try:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            f.close()
            raise Failed(f"another {self.TOOL} call holds {self.state / self.LOCK}")
        return f

    def tidy(self):
        """Removes what a killed call left half-made."""
        for d in (*self.work.glob("check-*"), *self.work.glob("study/.tmp-*")):
            shutil.rmtree(d, ignore_errors=True)
        for f in (*self.work.glob("obs/*/.*"), *self.work.glob("study/.*"), *self.work.glob("study/*/.*"),
                  *self.truth_root.glob(".*"), *self.truth_root.glob("*/.*")):
            if not f.is_dir():
                f.unlink(missing_ok=True)

    def room(self):
        if shutil.disk_usage(self.work if self.work.exists() else self.state).free < FREE_GB * 2**30:
            raise Failed(f"under {FREE_GB} GB free")

    def aside(self, d):
        """Keeps `d`, of a use the ledger doesn't hold, under another name."""
        k = 1
        while (to := d.with_name(f"{d.name}.aside-{k}")).exists():
            k += 1
        d.rename(to)
        self.say(f"{d} is of a use the ledger doesn't hold: kept as {to.name}")

    def fresh(self):
        try:
            self.bench.build(FRESH_LIMIT)
        except Failed as e:
            raise Failed(f"{e}; nothing is spent (`replay_dev.py build` builds it)")
        return {"bench_sha256": self.bench.sha256(), **provenance(self.repo)}

    def build(self, rev=None):
        with self.lock():
            self.budgets()
            if rev is not None:
                commit, path, sha = self.candidates.build(rev, dev_run.BUILD_LIMIT)
                self.say(f"meter_bench: {path}", f"sha256 {sha}, built from {commit}")
                return 0
            path = self.bench.build(dev_run.BUILD_LIMIT)
            p = provenance(self.repo)
            dirty = " with changes under crates/, hack/meterbench or hack/looped-meter" if p["dirty"] else ""
            self.say(f"meter_bench: {path}", f"sha256 {self.bench.sha256()}, built from {p['commit']}{dirty}")
            return 0

    # --- the corpus ---

    def manifest(self):
        return read_json(self.truth_root / "manifest.json")

    def files_of(self, info, root=None):
        obs, facts = obs_paths(root or self.work, info)
        return {"obs": obs, "facts": facts}

    def hashes(self, infos):
        """{id: {"obs": sha256 or None, "facts": ...}} of these runs' files
        here."""

        def one(item):
            run, info = item
            got = {}
            for k, path in self.files_of(info).items():
                try:
                    with open(path, "rb") as f:
                        got[k] = hashlib.file_digest(f, "sha256").hexdigest()
                except OSError:
                    got[k] = None
            return run, got

        with ThreadPoolExecutor(threads()) as ex:
            return dict(ex.map(one, infos.items()))

    def damaged(self, manifest, infos):
        """The runs of `infos` whose files here aren't the manifest's, the
        damage being a file missing or changed."""
        got = self.hashes(infos)
        return [n for n in infos if any(got[n][k] != manifest["runs"][n][k] for k in ("obs", "facts"))]

    def others(self):
        """The bulky files' directories of the repository's other checkouts."""
        out = []
        listed = dev_run.git(self.repo, "worktree", "list", "--porcelain") or ""
        for line in listed.splitlines():
            if line.startswith("worktree "):
                root = Path(line.removeprefix("worktree ")) / "target" / "looped-meter" / self.WORK
                if root.is_dir() and root.resolve() != self.work.resolve():
                    out.append(root)
        return out

    def link(self, todo, manifest, infos):
        """Hard-links the files of `todo` from study/ or the repository's
        other checkouts, those that are the manifest's; the rest still
        missing."""
        others = self.others()
        left = []
        for run in todo:
            mine, study = self.files_of(infos[run]), self.work / "study" / run
            held = [{"obs": study / "obs.jsonl", "facts": study / "facts.json"}]
            for theirs in held + [self.files_of(infos[run], root) for root in others]:
                try:
                    if any(sha256(theirs[k].read_bytes()) != manifest["runs"][run][k] for k in mine):
                        continue
                    for k, path in mine.items():
                        relink(theirs[k], path)
                    break
                except OSError:
                    continue
            else:
                left.append(run)
        return left

    def jobs(self, db, infos):
        """{id: (k, src)} of the lake's runs, which must be the corpus's runs
        exactly."""
        ids = {i.name: run for run, i in infos.items()}
        os.environ["SIM_DB_ROOT"] = str(db)
        cells = ", ".join(f"'{c}'" for c in CELLS)
        env = "".join(f" AND env['{k}'] = '{v}'" for k, v in CORPUS_ENV.items())
        seeds = ", ".join(str(s) for seeds in SPLITS.values() for s in seeds)
        rows = sim_obs.lake(
            "SELECT k, src, stored_cell AS cell, seed, env['STRIMS_SIM_RTC'] AS rtc, env['STRIMS_SIM_UPLINK_BURST'] AS burst"
            f" FROM jobs WHERE commit = '{CORPUS_COMMIT}' AND stored_cell IN ({cells}) AND seed IN ({seeds}){env}"
        )
        out = {}
        for r in rows:
            stack = "tcp" if r["rtc"] in (None, "off") else r["rtc"]
            name = f"{r['cell']}-{stack}-{r['burst'] or 'off'}-s{r['seed']}"
            if name not in ids:
                raise Failed(f"the lake's run {name} isn't the corpus's")
            if ids[name] in out:
                raise Failed(f"the lake has two runs of {name}")
            out[ids[name]] = (r["k"], r["src"])
        if missing := set(infos) - set(out):
            raise Failed(f"the lake lacks {len(missing)} of the corpus's {len(infos)} runs")
        return out

    def make(self, todo, db, meta, deadline, infos, salt):
        """Makes the files of `todo` from the lake at `db`, the truth too with
        `meta`; False if the deadline stopped it."""
        jobs = self.jobs(db, infos)
        by_src = defaultdict(list)
        for run in sorted(todo):
            by_src[jobs[run][1]].append((jobs[run][0], run))
        batches = [(s, v[i : i + BATCH]) for s, v in sorted(by_src.items()) for i in range(0, len(v), BATCH)]
        truth_root = self.truth_root if meta else None
        hand = self.truth_root / "hand.json"
        args = lambda b: (b[0], b[1], self.work, truth_root, self.bench.path, hand, salt)  # noqa: E731
        done = 0
        if self.workers == 0:
            for b in batches:
                done += make_batch(*args(b))
                if time.monotonic() > deadline:
                    break
        else:
            ctx = multiprocessing.get_context("spawn")
            with ProcessPoolExecutor(self.workers, mp_context=ctx, initializer=worker_setup, initargs=(str(db),)) as ex:
                left, live = iter(batches), set()
                try:
                    while True:
                        while len(live) < self.workers and time.monotonic() < deadline:
                            b = next(left, None)
                            if b is None:
                                break
                            live.add(ex.submit(make_batch, *args(b)))
                        if not live:
                            break
                        for f in wait(live, return_when=FIRST_COMPLETED).done:
                            live.remove(f)
                            done += f.result()
                            self.say(f"{done} of {len(todo)} runs made")
                finally:
                    for f in live:
                        f.cancel()
        return done == len(todo)

    def settle(self, infos):
        """Writes the lines and facts whose time isn't 0 again, all of time 0,
        in the ids' order. The order they were first made in is the lake's, and
        a file's inode has it; every copy is made before any takes its file's
        place, since a copy made once a file is freed takes its inode."""
        todo = [p for i in infos.values() for p in self.files_of(i).values() if p.stat().st_mtime != 0]
        if not todo:
            return
        copies = []
        for p in todo:
            tmp = p.with_name(f".{p.name}.{os.getpid()}")
            shutil.copyfile(p, tmp)
            os.chmod(tmp, 0o444)
            os.utime(tmp, (0, 0))
            copies.append(tmp)
        for tmp, p in zip(copies, todo):
            os.replace(tmp, p)

    def meta(self, key):
        """The meta of a truth that is being made, its hand net snapshotted:
        started by the first call, and started again over a changed bench or
        hand net."""
        if not HAND.exists():
            raise Failed(f"{HAND} is missing")
        want = {"hand_sha256": sha256(HAND.read_bytes()), "bench_sha256": key["bench_sha256"]}
        meta = read_json(self.truth_root / "meta.json")
        if meta and any(meta.get(k) != v for k, v in want.items()):
            self.say("the truth being made was another bench's or hand net's: starting again")
            shutil.rmtree(self.truth_root)
            shutil.rmtree(self.work / "obs", ignore_errors=True)
            meta = None
        if meta is None:
            self.truth_root.mkdir(parents=True, exist_ok=True)
            os.chmod(self.truth_root, 0o700)
            put(self.truth_root / "hand.json", HAND.read_bytes())
            put(self.truth_root / "salt", secrets.token_bytes(32))
            meta = {**want, "corpus_commit": CORPUS_COMMIT, "commit": key["commit"], "dirty": key["dirty"]}
            put(self.truth_root / "meta.json", json.dumps(meta, indent=1, sort_keys=True) + "\n")
        return meta

    def corpus(self, db=None):
        """Makes this checkout's corpus (the module's docstring)."""
        with self.lock():
            deadline = time.monotonic() + CORPUS_LIMIT
            self.tidy()
            self.budgets()
            key = self.fresh()
            manifest = self.manifest()
            if manifest is None:
                meta = self.meta(key)
                salt = load_salt(self.truth_root)
                infos = everything(salt)
                todo = [n for n, i in infos.items() if not all(p.exists() for p in self.files_of(i).values())
                        or not (self.truth_root / i.split / f"{n}.json").exists()]
            else:
                salt = load_salt(self.truth_root)
                infos = everything(salt)
                meta, todo = None, self.damaged(manifest, infos)
                if todo:
                    found = len(todo)
                    todo = self.link(todo, manifest, infos)
                    if found > len(todo):
                        self.say(f"{found - len(todo)} runs linked from study/ or another checkout")
            if todo:
                if db is None:
                    raise Failed(f"{len(todo)} of the {len(infos)} runs are missing: --db names the lake that holds them")
                if not Path(db).is_dir():
                    raise Failed(f"{db} isn't a directory")
                self.room()
                self.say(f"making {len(todo)} of {len(infos)} runs")
                if not self.make(todo, Path(db).resolve(), meta, deadline, infos, salt):
                    self.say("stopped at the call's limit: call again to go on")
                    return 3
            self.settle(infos)
            if manifest is None:
                manifest = self.close(meta, infos)
            elif bad := self.damaged(manifest, infos):
                raise Failed(f"{len(bad)} runs made here aren't the manifest's ({bad[0]})")
            Truth(self.truth_root, "dev").verify()
            Truth(self.truth_root, "validation").verify()
            if not self.study(key, deadline, runs("dev", salt)):
                self.say("stopped at the call's limit: call again to go on")
                return 3
            self.describe(infos, manifest)
            if key["bench_sha256"] == manifest["bench_sha256"]:
                self.frozen.keep(self.bench.path)
            else:
                self.say("meter_bench here isn't the frozen one the hand net's readings are of: study/'s tokens are this one's")
            truth = Truth(self.truth_root, "dev")
            lines, ok = hand_check(score(truth.runs, {n: truth.read(n) for n in truth.runs}, None, False))
            self.say("the hand net over DEV:", *(f"  {line}" for line in lines))
            if not ok:
                raise Failed("the hand net's readings over DEV aren't the corpus's")
            return 0

    def close(self, meta, infos):
        """Writes the manifest of a truth whose every file is made."""
        here = self.hashes(infos)
        out, unplaced = {}, 0
        for n, i in infos.items():
            data = (self.truth_root / i.split / f"{n}.json").read_bytes()
            unplaced += json.loads(data)["unplaced"]
            out[n] = {**here[n], "truth": sha256(data)}
            if None in out[n].values():
                raise Failed(f"{n} is missing a file")
        now = datetime.now(timezone.utc).isoformat(timespec="seconds")
        put(self.truth_root / "map.json", json.dumps({n: i.name for n, i in infos.items()}, indent=0) + "\n")
        manifest = {**meta, "made": now, "unplaced": unplaced, "runs": out}
        put(self.truth_root / "manifest.json", json.dumps(manifest, sort_keys=True) + "\n")
        return manifest

    def study(self, key, deadline, infos):
        """Makes study/, its runs' lines and facts as links of obs/ and their
        tokens; again what is damaged or another bench's. False if the deadline
        stopped it."""
        study = self.work / "study"
        head = json.dumps({**key, "cut": CUT}, sort_keys=True) + "\n"
        info = read_json(study / "study.json") or {}
        if study.exists() and info.get("bench_sha256") != key["bench_sha256"]:
            self.say("study/ was another bench's: making its tokens again")
            shutil.rmtree(study)
        if not (study / "study.json").exists() or (study / "study.json").read_text() != head:
            put(study / "study.json", head)
        with ThreadPoolExecutor(threads()) as ex:
            whole = dict(zip(infos, ex.map(lambda run: tokens_whole(study / run), infos)))
        empty, todo = study / ".no-truth", []
        for run, i in infos.items():
            if whole[run]:
                for k, name in (("obs", "obs.jsonl"), ("facts", "facts.json")):
                    relink(self.files_of(i)[k], study / run / name)
                continue
            tmp = study / f".tmp-{run}"
            cmd = [self.bench.path, "replay", "--obs", str(self.files_of(i)["obs"]), "--meters", "main"]
            todo.append((run, [*cmd, "--dump-tokens", str(tmp), "--truth", str(empty)], os.devnull))
        if not todo:
            return True
        self.room()
        empty.write_text("")
        for run, _, _ in todo:
            (study / f".tmp-{run}").mkdir()

        def done(run):
            tmp, d = study / f".tmp-{run}", study / run
            for line in (tmp / "tokens.jsonl").read_text().splitlines():
                if json.loads(line)["truth"] is not None:
                    raise Failed(f"{run}: a token dump with a truth")
            put(tmp / "sums.json", dumps({n: sha256((tmp / n).read_bytes()) for n in TOKENS}))
            for k, name in (("obs", "obs.jsonl"), ("facts", "facts.json")):
                relink(self.files_of(infos[run])[k], tmp / name)
            shutil.rmtree(d, ignore_errors=True)
            os.replace(tmp, d)

        self.say(f"dumping the tokens of {len(todo)} DEV runs")
        try:
            run_all(todo, max(0.0, deadline - time.monotonic()), self.repo, done)
        except Overran:
            return False
        finally:
            empty.unlink(missing_ok=True)
            for d in study.glob(".tmp-*"):
                shutil.rmtree(d, ignore_errors=True)
        return True

    def describe(self, infos, manifest):
        """The corpus's counts: by split, per rate, stack, bucket, family."""
        self.say(f"corpus: {len(infos)} runs of {len(CELLS)} cells in {self.work}")
        for split in SPLITS:
            by, n = defaultdict(lambda: defaultdict(int)), 0
            for i in (i for i in infos.values() if i.split == split):
                n += 1
                for k, v in (("stack", i.stack), ("bucket", i.bucket), ("family", i.family), ("first rate", i.rates[0][1])):
                    by[k][v] += 1
            self.say(f"{split}: {n} runs, seeds {SPLITS[split][0]}-{SPLITS[split][-1]}")
            for k, v in by.items():
                rank = (lambda x: (x == VARYING, float(x) if x != VARYING else 0)) if k == "first rate" else str
                self.say(f"  {k}: " + ", ".join(f"{x} {n}" for x, n in sorted(v.items(), key=lambda kv: rank(kv[0]))))
        self.say(f"sends without a message: {manifest['unplaced']}; truth in {self.truth_root} (meta"
                 f" {manifest['bench_sha256'][:12]}, hand {manifest['hand_sha256'][:12]})")

    # --- the scored uses ---

    def check(self, raw):
        """Loads the weights `raw` through the replay, in a directory deleted
        unread; raises Failed on a refusal."""
        self.work.mkdir(parents=True, exist_ok=True)
        check = Path(tempfile.mkdtemp(prefix="check-", dir=self.work))
        try:
            weights, obs = check / dev_run.SNAPSHOT, check / "obs.jsonl"
            weights.write_bytes(raw)
            obs.write_text(FEW_LINES)
            ok, err = self.frozen.sim(replay_args(obs, weights), CHECK_LIMIT)
        finally:
            shutil.rmtree(check, ignore_errors=True)
        if not ok:
            why = ((err or "").strip().splitlines() or ["no reason"])[-1].split(f"{weights}: ", 1)[-1]
            raise Failed(f"the replay refused the weights (nothing spent, nothing logged):\n  {why}")

    def tried(self, cmd, lines=""):
        """Runs `cmd` on `lines`, its output deleted unread; raises Failed
        with its last error line."""
        with tempfile.TemporaryFile("w+") as f, tempfile.TemporaryFile() as err:
            f.write(lines)
            f.seek(0)
            p = spawn(cmd, self.repo, stdin=f, stdout=subprocess.DEVNULL, stderr=err)
            code, _, _ = finish(p, CHECK_LIMIT)
            if code is None:
                raise Failed(f"it ran past {CHECK_LIMIT} s")
            if code:
                raise Failed(last_line(err, code))

    def check_sandbox(self):
        """Refuses a machine whose sandbox isn't there, or shows a candidate
        an environment, a network, the records, this checkout or the home
        directory, or lets it write outside /out."""
        hidden = [self.state, self.repo, self.work, Path.home()]
        try:
            for tool in (BWRAP, PRLIMIT, BASH):
                if not os.access(tool, os.X_OK):
                    raise Failed(f"no {tool}")
            with socket.create_server(("127.0.0.1", 0)) as server:
                port = str(server.getsockname()[1])
                try:
                    self.tried([BASH, "-c", KNOCK, "bash", port])
                except Failed as e:
                    raise Failed(f"nothing here tells whether it has a network ({e})") from None
                self.tried([*sandbox(BASH), "-c", LOOK, "bash", port, *map(str, hidden)])
        except Failed as e:
            raise Failed(f"the sandbox of a candidate's replays isn't one: {e}; nothing is spent") from None

    def check_program(self, bench, meter):
        """Loads `meter` in a candidate's `bench`; raises Failed on a
        refusal."""
        try:
            self.tried([*sandbox(bench), *stdin_args(meter)], FEW_LINES)
        except Failed as e:
            raise Failed(f"the bench refused {meter} (nothing spent, nothing logged):\n  {e}") from None

    def canary_runs(self):
        """The runs the canary is read on: DEV's, whatever the use, one a
        stack and bucket."""
        manifest = self.manifest()
        infos = one_each(runs("dev", load_salt(self.truth_root)))
        if bad := self.damaged(manifest, infos):
            raise Failed(f"{bad[0]}, which the canary is read on, is missing or changed here: `replay_dev.py corpus` makes it")
        return infos

    def canaries(self):
        """The directories of the readings DEV uses of the canary's weights
        left, here and in the other checkouts."""
        ids = [e["id"] for e in self.ledger.of("dev") if e.get("sha256") == CANARY_SHA and e.get("status") == "done"]
        roots = [self.work, *self.others()] if ids else []
        return [d for r in roots for n in ids if (d := r / "runs" / n / "readings").is_dir()]

    def canary(self, bench, meter):
        """Refuses a candidate's `bench` that doesn't read CANARY's weights,
        byte for byte, as the frozen bench does and as DEV uses of them did,
        and a `meter` of it that doesn't read the lines as they come
        (as_they_come)."""
        raw = CANARY.read_bytes() if CANARY.is_file() else b""
        if sha256(raw) != CANARY_SHA:
            raise Failed(f"{CANARY} isn't the canary's weights ({CANARY_SHA[:12]}); nothing is spent")
        infos, left = self.canary_runs(), self.canaries()
        self.work.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix="check-", dir=self.work) as d:
            d = Path(d)
            net, there = d / dev_run.SNAPSHOT, f"/{dev_run.SNAPSHOT}"
            net.write_bytes(raw)
            # The second each run's lines are cut at, to see the meter read
            # none past it: spread over those scored.
            cuts = {n: WARM_S + (END_S - WARM_S) * k // (len(infos) + 1) for k, n in enumerate(infos, 1)}
            tasks = []
            for n, i in infos.items():
                obs, start = self.files_of(i)["obs"], d / f"{n}.lines"
                start.write_bytes(until(obs, cuts[n]))
                tasks.append((f"the frozen bench's {n}", [self.frozen.path, *replay_args(obs, net)], d / f"{n}.frozen"))
                theirs = [*sandbox(bench, [(there, net)]), *stdin_args(LOOPED + there)]
                tasks.append((f"the candidate's {n}", theirs, d / f"{n}.theirs", obs))
                for what, lines in (("whole", obs), ("again", obs), ("start", start)):
                    tasks.append((f"{meter}'s {n}", [*sandbox(bench), *stdin_args(meter)], d / f"{n}.{what}", lines))
            try:
                run_all(tasks, CHECK_LIMIT, self.repo)
            except Failed as e:
                # A candidate that doesn't end in this time never does.
                raise (Failed if isinstance(e, Overran) else type(e))(f"the canary: {e}; nothing is spent") from None
            kept = set()
            for n in infos:
                frozen, theirs, whole, again, start = ((d / f"{n}.{x}").read_bytes() for x in ("frozen", "theirs", "whole", "again", "start"))
                wants = [frozen]
                for at in left:
                    with contextlib.suppress(OSError):
                        wants.append((at / f"{n}.jsonl").read_bytes())
                        kept.add(n)
                if any(theirs != w for w in wants):
                    raise Failed(f"the canary: the candidate's bench doesn't read {CANARY.name} as the frozen one and the DEV uses"
                                 f" of it did ({n}); nothing is spent")
                try:
                    as_they_come(whole, again, start, cuts[n], [t for t, _ in read_readings(frozen, "the frozen bench")])
                except Failed as e:
                    raise Failed(f"the canary: {meter}: {e} ({n}); nothing is spent") from None
        self.say(
            f"canary: {CANARY.name} reads as by the frozen bench on {len(infos)} runs, {len(kept)} of them as a DEV use left it;"
            f" {meter} reads at its times, the same twice, and the first {', '.join(map(str, cuts.values()))} s the same alone"
        )

    def replays(self, meter, infos, work, key):
        """The readings {id: [...]} of `infos` by `meter`, of the bench `key`
        names from first to last, their files in `work`."""
        (work / "readings").mkdir(parents=True)

        def same():
            if file_sha(meter.bench) != key["bench_sha256"]:
                raise Failed("meter_bench was rebuilt during the run")

        same()
        to = {n: work / "readings" / f"{n}.jsonl" for n in infos}
        run_all([meter.replay(n, self.files_of(i)["obs"], to[n]) for n, i in infos.items()], REPLAY_LIMIT, self.repo)
        same()
        return {n: read_readings(to[n].read_bytes(), n) for n in infos}

    def rehearse(self, kind, meter, infos, key, start):
        """A use's replays, neither scored, charged nor logged. DEV's readings
        stay, until the next; VALIDATION's are deleted unread."""
        work = self.work / "runs" / f"dry-{kind}"
        shutil.rmtree(work, ignore_errors=True)
        try:
            work.mkdir(parents=True)
            meter.keep(work)
            readings = self.replays(meter, infos, work, key)
        finally:
            if kind == "validate":
                shutil.rmtree(work, ignore_errors=True)
        n, nulls = sum(map(len, readings.values())), sum(c is None for r in readings.values() for _, c in r)
        self.say(
            f"dry: {len(infos)} runs replayed in {time.monotonic() - start:.0f} s, {n} readings, {nulls} of them null;"
            f" nothing is scored, spent or logged{f' ({work})' if kind == 'dev' else ''}"
        )

    def use(self, kind, meter, note, dry=False):
        """One scored use of `kind` (dev or validate) of `meter` (Weights or
        Program): its ledger entry. A `dry` one is replayed and no more:
        None."""
        split = SPLIT_OF[kind]
        with self.lock():
            self.tidy()
            self.budgets()
            if not dry and self.ledger.left(kind) <= 0:
                raise Failed(f"the ledger holds {KINDS[kind]} {kind} uses: that budget is spent")
            if not dry and kind == "dev" and not note.strip():
                raise Failed("--note says what changed")
            meter.read()
            start = time.monotonic()
            walls = {}
            truth = Truth(self.truth_root, split)
            infos = truth.runs
            key = meter.prepare(self)
            walls["build"] = round(time.monotonic() - start, 1)
            t = time.monotonic()
            meter.check(self)
            if bad := self.damaged(truth.manifest, infos):
                raise Failed(f"{len(bad)} of {split}'s runs' files are missing or changed here ({bad[0]}); nothing is spent:"
                             " `replay_dev.py corpus` makes them")
            truth.verify()
            meter.canary(self)
            walls["check"] = round(time.monotonic() - t, 1)
            if dry:
                return self.rehearse(kind, meter, infos, key, start)
            entries = self.ledger.entries()
            n = max((e["n"] for e in entries), default=0) + 1
            k = len(self.ledger.of(kind)) + self.ledger.unreadable() + 1
            while (uid := f"{kind}-{k:02d}") in {e["id"] for e in entries}:
                k += 1
            nn, work = self.state / "replay" / uid, self.work / "runs" / uid
            for d in (nn, work):
                if d.exists():
                    self.aside(d)
            entry = {
                "n": n,
                "id": uid,
                "kind": kind,
                "time": datetime.now(timezone.utc).isoformat(timespec="seconds"),
                "status": "started",
                "note": note,
                "summary": str(nn / "summary.json"),
                **key,
            }
            self.ledger.append(entry)
            self.charged = True
            self.say(f"{uid} charged ({self.ledger.left(kind)} {kind} uses left after it)")
            try:
                entry, summary = self.scored(entry, nn, work, meter, truth, infos, start, walls)
            except BaseException as e:
                if isinstance(e, KeyboardInterrupt):
                    reason = "interrupted"
                else:
                    reason = str(e) if isinstance(e, Failed) else f"{type(e).__name__}: {e}"
                done = {"wall": round(time.monotonic() - start, 1), "disk": disk(nn) + disk(work)}
                if not any(x["n"] == n and x.get("status") == "done" for x in self.ledger.entries()):
                    self.ledger.update(n, {"status": "failed", "reason": one_line(reason), **done})
                if isinstance(e, Failed):
                    raise type(e)(f"{e}; {uid} is spent, marked failed in the ledger") from None
                raise
            self.report(entry, summary, nn, work)
            return entry

    def scored(self, entry, nn, work, meter, truth, infos, start, walls):
        """A charged use's snapshot, replays, scores and summary: its entry
        and summary."""
        kind, uid = entry["kind"], entry["id"]
        nn.mkdir(parents=True)
        snapshot = {"id": uid, **meter.keep(nn), **{k: entry[k] for k in meter.HELD}}
        (nn / "snapshot.json").write_text(json.dumps(snapshot, indent=1, sort_keys=True) + "\n")
        t = time.monotonic()
        readings = self.replays(meter, infos, work, entry)
        walls["replay"] = round(time.monotonic() - t, 1)
        t = time.monotonic()
        summary = score(infos, {n: truth.read(n) for n in infos}, readings, kind == "dev")
        walls["score"] = round(time.monotonic() - t, 1)
        if kind == "validate":
            shutil.rmtree(work)
        summary.update(
            {
                "id": uid,
                "kind": kind,
                **meter.said(entry),
                "note": entry["note"],
                "cut": CUT,
                "reference": {k: truth.manifest[k] for k in ("hand_sha256", "bench_sha256", "commit", "corpus_commit")},
                "walls": walls,
            }
        )
        (nn / "tables.txt").write_text(table(summary["groups"]) + "\n")
        (nn / "summary.json").write_text(json.dumps(summary, indent=1, sort_keys=True) + "\n")
        wall = round(time.monotonic() - start, 1)
        done = {"status": "done", "wall": wall, "disk": disk(nn) + disk(work), "headline": summary["headline"]}
        self.ledger.update(entry["n"], done)
        return {**entry, **done}, summary

    def report(self, entry, summary, nn, work):
        """Prints a done use's tables."""
        kind, split, uid = entry["kind"], SPLIT_OF[entry["kind"]], entry["id"]
        walls = summary["walls"]
        wall = entry["wall"]
        counts = f"{summary['runs']} runs, {summary['rows']} rows, {summary['null_readings']} null readings"
        self.say("", f"{uid} ({split}: {counts})", table(summary["groups"]), "")
        if kind == "dev":
            self.say(f"the runs worst against the hand net ({WORST} at most, worst first):")
            self.say(*([f"  {run}" for run in summary["worst"]] or ["  none is worse"]))
            lines, ok = hand_check(summary)
            self.say("", *lines, *([] if ok else ["the hand net's own numbers moved: not the corpus or scorer they are of"]))
        h = summary["headline"]
        self.say(
            f"headline |e50|: candidate {num(h['candidate']['abs_e50'])}, hand {num(h['hand']['abs_e50'])},"
            f" main capacity {num(h['main_capacity']['abs_e50'])}, main budget {num(h['main_budget']['abs_e50'])}",
            f"wall {wall:.0f} s ({', '.join(f'{k} {v:.0f}' for k, v in walls.items())}); {size(entry['disk'])} in {nn} and {work}",
        )
        self.budgets()

    def show_ledger(self):
        self.say(f"{'id':<13}{'time':<27}{'status':<11}{'|e50|':>7}{'hand':>7}  note")
        for e in self.ledger.entries():
            h = e.get("headline") or {}
            status = e.get("status", "?")
            line = (
                f"{e['id']:<13}{e.get('time', '-'):<27}{'unfinished' if status == 'started' else status:<11}"
                f"{num((h.get('candidate') or {}).get('abs_e50'))}{num((h.get('hand') or {}).get('abs_e50'))}"
                f"  {e['meter'] + '@' + str(e.get('commit'))[:9] + ': ' if e.get('meter') else ''}{e.get('note', '')}"
            )
            if e.get("reason"):
                line += f"  ({e['reason']})"
            self.say(line)
        if bad := self.ledger.unreadable():
            self.say(f"{bad} lines that aren't a use: each counts as spent, of both kinds")
        self.say("(|e50|: the pooled candidate's, beside the hand net's; a use that is failed or unfinished is spent)")
        self.budgets()
        return 0


def named(meter, commit, weights):
    """The Weights or Program a command line names."""
    if weights is None and meter and meter.startswith(LOOPED):
        meter, weights = None, meter.removeprefix(LOOPED)
    if weights is not None:
        if meter or commit:
            raise Failed("weights are read by the frozen bench: they take neither another NAME nor --commit")
        return Weights(weights)
    if not meter or not commit:
        raise Failed("a program is `NAME --commit SHA`, and weights are `--weights PATH` (`run --weights PATH`)")
    return Program(meter, commit)


def main(argv=None, harness=None):
    p = argparse.ArgumentParser(
        prog="replay_dev.py",
        description="The looped meter's replay harness: the corpus of recorded sims, scored runs on a budget, the ledger.",
        allow_abbrev=False,
    )
    sub = p.add_subparsers(dest="cmd", required=True)
    b = sub.add_parser("build", help="build the release meter_bench (up to 14 minutes)", allow_abbrev=False)
    b.add_argument("--commit", metavar="SHA", help="a candidate's: the commit's, in a sandbox")
    c = sub.add_parser("corpus", help="make the corpus (once)", allow_abbrev=False)
    c.add_argument("--db", metavar="DIR", help="the SIM_DB_ROOT of the lake the runs come from, where no checkout has them")
    forms = "A weights file's is `{0} --weights PATH`, a program's `{0} NAME --commit SHA`."
    r = sub.add_parser(
        "run", help="one scored DEV run of a meter: `run --weights PATH` or `run NAME --commit SHA`", epilog=forms.format("run"), allow_abbrev=False
    )
    v = sub.add_parser(
        "validate", help="one scored VALIDATION use of a meter (2 in all), named as run's", epilog=forms.format("validate"), allow_abbrev=False
    )
    for q in (r, v):
        q.add_argument("meter", nargs="?", metavar="NAME", help="a program: a meter of the commit's bench (or looped:PATH, as --weights)")
        q.add_argument("--commit", metavar="SHA", help="the program's commit")
        q.add_argument("--weights", metavar="PATH", help="a weights file, read by the frozen bench")
        q.add_argument("--dry", action="store_true", help="check and replay: nothing is scored, spent or logged")
    r.add_argument("--note", default="", help="what changed")
    sub.add_parser("ledger", help="print the ledger and the budgets left", allow_abbrev=False)
    a = p.parse_args(argv)
    try:
        harness = harness or Harness()
        if a.cmd == "build":
            return harness.build(a.commit)
        if a.cmd == "corpus":
            return harness.corpus(a.db)
        if a.cmd == "run":
            harness.use("dev", named(a.meter, a.commit, a.weights), a.note, a.dry)
            return 0
        if a.cmd == "validate":
            harness.use("validate", named(a.meter, a.commit, a.weights), "", a.dry)
            return 0
        return harness.show_ledger()
    except Failed as e:
        print(f"replay_dev.py: {e}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("replay_dev.py: interrupted", file=sys.stderr)
        return 130
    except BrokenPipeError:
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
        return 1


def stopped(signum, _frame):
    raise Stopped(f"stopped by {signal.Signals(signum).name}")


if __name__ == "__main__":
    # The harness's own commands leave the machine's cores to others, and no
    # git or sim setting of the caller's moves the records or the children.
    os.nice(10)
    for k in [k for k in os.environ if k.startswith(("STRIMS_", "GIT_"))]:
        del os.environ[k]
    for s in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(s, stopped)
    sys.exit(main())
