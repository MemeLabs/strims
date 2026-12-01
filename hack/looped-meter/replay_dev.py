#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The looped meter's replay harness: the one way a weights file is scored
on recorded swarm sims while its weights are written, on a budget of 20
scored DEV runs and 2 VALIDATION ones.

    hack/looped-meter/replay_dev.py build
    hack/looped-meter/replay_dev.py corpus [--db DIR]
    hack/looped-meter/replay_dev.py run <weights.json> --note "<what changed>"
    hack/looped-meter/replay_dev.py validate <weights.json>
    hack/looped-meter/replay_dev.py ledger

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
  what a net reads on them, what one net reads against another. A net's
  error against the truth comes from `run` (and once or twice `validate`),
  nowhere else: the truth, replay-truth/, the lakes it came from
  (meter_samples.avail_bps and the sims' logs) and the corpora other
  sessions made of them are off limits to whoever writes weights.
- `run` is for choosing between weights. Each call costs one of 20, whatever
  it ends with. Its output is errors aggregated over runs (in groups of
  MIN_RUNS runs or more, to 3 places), and of the runs worst against the hand
  net their ids in order, without their errors.
- `validate` is not for tuning. It says what weights already settled on DEV
  make of other seeds. It costs one of 2 for the whole repository, prints
  aggregates alone, and its result decides nothing but whether to stop.
- TEST's cells and seeds are unreachable from here and stay so.

# What the inputs still say

A run is named by an opaque id, the same everywhere: no file or directory
name, no line of obs/, study/ or a run's readings and no fact names its cell,
seed, family or nominal rate, and the ids' salt is in the truth's directory
with the map from ids to names. A run's lines are its observations, and say
what any net is asked to read: the stream's rate (every run's the same), the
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
links is no secret, since the facts and lines say it (a group by family or
rate is of cells the ids hide). A net crafted to tell one run from its tokens
and read every other far off, half of them above and half below, puts that
run's score at the median, and its truth follows from its own reading: a
run's median for each of those groups and score columns, in each use. (19
groups of DEV's have known members and 32 runs or more, so about 19 runs a
use at most, of 1312.) A list of the worst runs in order, worst first, says
which differences are larger. MIN_RUNS keeps a group from being so small that
its members are known one by one, the 20 uses bound the rest, and the rule
above is what forbids it.

# The commands

`build` builds the release meter_bench from this checkout's working tree (up
to 14 minutes). The others build it too but give that 60 s, so a tree that
needs a real build is refused, nothing spent, until `build` has made it.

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
               replay printed them

The lines and facts are written in the ids' order and of one time, every copy
made before any takes a file's place, so that neither their inodes' order nor
their times are the lake's. No truth is in them. It
goes to replay-truth/ in the repository's shared git
directory, $(git rev-parse --path-format=absolute --git-common-dir)/
looped-meter/, beside the ledger, once for every checkout:

  <split>/<id>.json  what a run is scored against: at each of the sim's
               meter samples in 10-60 s, meter_samples.avail_bps (the truth),
               capacity_bps and budget_capacity_bps (main's own readings),
               the links a unit went to (the median over the units whose last
               push was sent in the second before, 0 with none) and the hand
               net's reading; and by the second the bytes the seed wrote, its
               copies, its copy's rate and the links present, for over and
               under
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
Work needs 60 GB free. A call stops taking work at 12 minutes and exits 3:
call it again.

`run` spends one of the 20 DEV runs and refuses once the ledger holds 20.
Before anything is spent it refuses a bench that isn't the manifest's (the
hand net's readings are that bench's, beside which a changed tokenizer's
would be another's; a build of one tree has one sha256 wherever it is), loads
the weights through the replay (one reading, in a directory deleted unread: a
schema mismatch, the FLOP cap and bad JSON are refused, nothing spent, nothing
logged) and checks the DEV runs' files. Then it charges the run, its line "started" in the ledger, and only
then replays every DEV run (`meter_bench replay`, one process a run; the
1312 take about a minute on the dev VM's 14 threads, so there is no subset),
scores them and prints the tables; summary.json holds the same.
`validate` does the same over VALIDATION's runs.

The ledger is replay-ledger.jsonl in that directory, one line a charged use
(kind dev or validate; status started, done or failed); a crash counts. A
line that isn't a use (a kill tore it, or an edit) stays as it is and counts
as spent, of each kind, and an appended line starts on a line of its own. Its
small files are in replay/<use>/ (weights.json, write_weights.py when one sat
beside the weights, snapshot.json, tables.txt, summary.json); files of a use
the ledger doesn't hold are kept under another name (.aside-N). One call runs
at a time (.replay-lock). Every child runs without STRIMS_* variables in a
process group of its own, killed with the harness.

# The scores

A run's readings are the truth's samples (avail_bps positive, capacity_bps,
budget_capacity_bps and the hand net's reading all known), each paired with
the last reading at or before it, a reading the replay gave as null counting
as 1 B/s (a net can't abstain). Definitions are hack/meterbench/score.py's,
its own track() and medians: e10/e50/e90 the quantiles of log2(reading /
truth) over a run's readings outside the 3 s after a step of the uplink
(halve-* at 30 s, wan-residential-seed-step at 55 s), in25 within 25 %, low
under 0.6 and high over 1.5 of the truth, over and under the bench's
(whether one more copy fits), then the median over runs; |e50| the median
over runs of |the run's e50|. Beside the candidate, on the same readings:
hand, main_capacity and main_budget. A group by links or rate takes a run's
part in it where it has 10 readings or more. rows counts readings scored.
A group of fewer than MIN_RUNS runs (32, a cell's in a split) isn't told.
The pooled headline is over the runs, all cells alike.
"""

import argparse
import bisect
import fcntl
import hashlib
import hmac
import json
import multiprocessing
import os
import secrets
import shutil
import signal
import subprocess
import sys
import tempfile
import time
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
from dev_run import Failed, Stopped, disk, num, read_json, sha256, size, spawn, stop  # noqa: E402

REPO = HERE.parent.parent
HAND = REPO / "crates" / "strims-ppspp" / "meter" / "looped.json"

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


def truth_of_run(run, hand, wrote, checks):
    """What a run is scored against, `hand` its hand net's readings
    [(t µs, reading or None), ...]."""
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
        "unplaced": sim_obs.tally(run)["unplaced"],
    }


def put(path, data):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.{os.getpid()}")
    tmp.write_bytes(data if isinstance(data, bytes) else data.encode())
    os.chmod(tmp, 0o444)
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


def read_readings(text, what):
    """[(t µs, capacity or None), ...] of a replay's output."""
    out = [(m["t"], m["cap"]) for m in map(json.loads, text.splitlines())]
    if not out or any(a >= b for (a, _), (b, _) in zip(out, out[1:])) or out[-1][0] < END_US:
        raise Failed(f"{what}: the replay's readings don't reach {END_S} s in order")
    return out


def obs_paths(root, info):
    base = Path(root) / "obs" / info.split / info.id
    return base.with_name(base.name + ".jsonl"), base.with_name(base.name + ".json")


def make_run(run, info, root, truth_root, bench, hand):
    """A run's files: its lines and facts under `root`, and with `truth_root`
    what it is scored against. Returns the unplaced sends' count."""
    lines, wrote, checks = observations(run)
    obs, facts_path = obs_paths(root, info)
    put(obs, "\n".join(lines) + "\n")
    put(facts_path, dumps(facts_of(run, info)))
    if truth_root is not None:
        got = subprocess.run([bench, *replay_args(obs, hand)], capture_output=True, text=True, env=dev_run.child_env())
        if got.returncode:
            raise RuntimeError(f"{info.id}: the hand net's replay failed: {got.stderr.strip()}")
        truth = truth_of_run(run, read_readings(got.stdout, info.id), wrote, checks)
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


def stats(info, part, truth, rows, values):
    """The scores of one meter's readings over `part` (indices into `rows`):
    score.py's track, or None without a reading."""
    rs = [(rows[i][0] / 1000, values[i]) for i in part]
    by_t = {rows[i][0] / 1000: rows[i][1] for i in part}
    ups = [(at, 1.0) for at, _ in info.rates[1:]]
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
    """{part: {meter: scores}} of a run, its parts all, ("links", bin) and
    ("rate", rate) of 10 rows and more; `readings` the candidate's, or None
    for the meters the corpus holds. Null readings and the rows' count too."""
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
    out = {}
    for part, ix in parts.items():
        got = {m: stats(info, ix, truth, rows, values[m]) for m in METERS if m in values}
        if not got["hand"] or part != "all" and got["hand"]["n"] < MIN_ROWS:
            continue
        out[part] = got
    return out, nulls, len(rows)


def groups_of(info, part):
    """The groups a run's part is in: [(kind, label), ...]."""
    if part == "all":
        return [("pooled", "all"), ("bucket", info.bucket), ("stack", info.stack), ("family", info.family)]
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


KINDS_ORDER = ("pooled", "bucket", "stack", "links", "bucket,links", "family", "rate")


def sort_key(kind, label):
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


def table(groups, order=METERS, width=28):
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


def run_all(tasks, limit, cwd, done=None, slots=None):
    """Runs children, `tasks` a (name, command, stdout file) of each, threads()
    (or `slots`) at a time and from this thread (a parent-death signal is its
    thread's), within `limit` s; `done(name)` as each succeeds."""
    deadline = time.monotonic() + limit
    todo, live = iter(tasks), {}
    try:
        while True:
            while len(live) < (slots or threads()):
                task = next(todo, None)
                if task is None:
                    break
                name, cmd, out = task
                with open(out, "w") as f:
                    p = spawn(cmd, cwd, stdin=subprocess.DEVNULL, stdout=f, stderr=subprocess.PIPE)
                live[p] = name
            if not live:
                return
            for p in [p for p in live if p.poll() is not None]:
                name = live.pop(p)
                err = p.stderr.read()
                p.stderr.close()
                if p.returncode:
                    raise Failed(f"{name}: {(err.strip().splitlines() or ['exit ' + str(p.returncode)])[-1]}")
                if done:
                    done(name)
            if time.monotonic() > deadline:
                raise Overran(f"the children ran past {limit:.0f} s")
            time.sleep(0.005)
    finally:
        for p in live:
            stop(p)
            p.wait()
            p.stderr.close()


class Harness:
    """Over `state` (the repository's shared records) and `work` (this
    checkout's bulky files)."""

    # The lock's file, in `state`, and the tool it names in its refusal.
    LOCK, TOOL = ".replay-lock", "replay_dev.py"
    # This checkout's directory of the bulky files, in target/looped-meter/.
    WORK = "replay-dev"

    def __init__(self, state=None, work=None, bench=None, out=sys.stdout, repo=REPO, workers=None):
        self.repo = Path(repo)
        self.state = Path(state) if state is not None else dev_run.state_root(self.repo)
        self.work = Path(work) if work is not None else self.repo / "target" / "looped-meter" / self.WORK
        self.bench = bench or dev_run.Bench(self.repo)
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

    def build(self):
        with self.lock():
            self.budgets()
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

    def link(self, todo, manifest, infos):
        """Hard-links the files of `todo` from study/ or the repository's
        other checkouts, those that are the manifest's; the rest still
        missing."""
        others = []
        listed = dev_run.git(self.repo, "worktree", "list", "--porcelain") or ""
        for line in listed.splitlines():
            if line.startswith("worktree "):
                root = Path(line.removeprefix("worktree ")) / "target" / "looped-meter" / self.WORK
                if root.is_dir() and root.resolve() != self.work.resolve():
                    others.append(root)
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
            if key["bench_sha256"] != manifest["bench_sha256"]:
                self.say("meter_bench here isn't the one the hand net's readings are of: `run` and `validate` refuse it")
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
            obs.write_text(
                '{"ev":"o","t":0,"o":"links","present":[true]}\n'
                '{"ev":"o","t":0,"o":"ctx","role":"seed","cut":false,"copies":1,"rate":1,"elapsed":0}\n'
            )
            ok, err = self.bench.sim(replay_args(obs, weights), CHECK_LIMIT)
        finally:
            shutil.rmtree(check, ignore_errors=True)
        if not ok:
            why = ((err or "").strip().splitlines() or ["no reason"])[-1].split(f"{weights}: ", 1)[-1]
            raise Failed(f"the replay refused the weights (nothing spent, nothing logged):\n  {why}")

    def use(self, kind, weights, note):
        """One scored use of `kind` (dev or validate) of the weights at
        `weights`. Returns its ledger entry."""
        split = SPLIT_OF[kind]
        with self.lock():
            self.tidy()
            self.budgets()
            if self.ledger.left(kind) <= 0:
                raise Failed(f"the ledger holds {KINDS[kind]} {kind} uses: that budget is spent")
            if kind == "dev" and not note.strip():
                raise Failed("--note says what changed")
            weights = Path(weights).resolve()
            try:
                raw = weights.read_bytes()
            except OSError as e:
                raise Failed(f"{weights}: {e.strerror}")
            script = weights.parent / "write_weights.py"
            script_raw = script.read_bytes() if script.is_file() else None
            start = time.monotonic()
            walls = {}
            key = self.fresh()
            walls["build"] = round(time.monotonic() - start, 1)
            t = time.monotonic()
            truth = Truth(self.truth_root, split)
            infos = truth.runs
            if key["bench_sha256"] != truth.manifest["bench_sha256"]:
                raise Failed(f"meter_bench here is {key['bench_sha256'][:12]}, and the hand net's readings beside which"
                             f" weights are put are {truth.manifest['bench_sha256'][:12]}'s: the columns would be two benches';"
                             " nothing is spent")
            self.check(raw)
            if bad := self.damaged(truth.manifest, infos):
                raise Failed(f"{len(bad)} of {split}'s runs' files are missing or changed here ({bad[0]}); nothing is spent:"
                             " `replay_dev.py corpus` makes them")
            truth.verify()
            walls["check"] = round(time.monotonic() - t, 1)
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
                "sha256": sha256(raw),
                "write_weights_sha256": sha256(script_raw) if script_raw is not None else None,
                "note": note,
                "summary": str(nn / "summary.json"),
                **key,
            }
            self.ledger.append(entry)
            self.charged = True
            self.say(f"{uid} charged ({self.ledger.left(kind)} {kind} uses left after it)")
            try:
                entry, summary = self.scored(entry, nn, work, weights, raw, script_raw, truth, infos, start, walls)
            except BaseException as e:
                if isinstance(e, KeyboardInterrupt):
                    reason = "interrupted"
                else:
                    reason = str(e) if isinstance(e, Failed) else f"{type(e).__name__}: {e}"
                done = {"wall": round(time.monotonic() - start, 1), "disk": disk(nn) + disk(work)}
                if not any(x["n"] == n and x.get("status") == "done" for x in self.ledger.entries()):
                    self.ledger.update(n, {"status": "failed", "reason": reason, **done})
                if isinstance(e, Failed):
                    raise type(e)(f"{e}; {uid} is spent, marked failed in the ledger") from None
                raise
            self.report(entry, summary, nn, work)
            return entry

    def scored(self, entry, nn, work, weights, raw, script_raw, truth, infos, start, walls):
        """A charged use's snapshot, replays, scores and summary: its entry
        and summary."""
        kind, uid = entry["kind"], entry["id"]
        nn.mkdir(parents=True)
        (work / "readings").mkdir(parents=True)
        snap = nn / dev_run.SNAPSHOT
        snap.write_bytes(raw)
        if script_raw is not None:
            (nn / "write_weights.py").write_bytes(script_raw)
        held = ("note", "kind", "sha256", "write_weights_sha256", "commit", "bench_sha256", "dirty")
        snapshot = {"id": uid, "weights": str(weights), **{k: entry[k] for k in held}}
        (nn / "snapshot.json").write_text(json.dumps(snapshot, indent=1, sort_keys=True) + "\n")
        if self.bench.sha256() != entry["bench_sha256"]:
            raise Failed("meter_bench was rebuilt during the run")
        t = time.monotonic()
        to = {n: work / "readings" / f"{n}.jsonl" for n in infos}
        obs = {n: self.files_of(i)["obs"] for n, i in infos.items()}
        run_all([(n, [self.bench.path, *replay_args(obs[n], snap)], to[n]) for n in infos], REPLAY_LIMIT, self.repo)
        walls["replay"] = round(time.monotonic() - t, 1)
        t = time.monotonic()
        readings = {n: read_readings(to[n].read_text(), n) for n in infos}
        summary = score(infos, {n: truth.read(n) for n in infos}, readings, kind == "dev")
        walls["score"] = round(time.monotonic() - t, 1)
        if kind == "validate":
            shutil.rmtree(work)
        summary.update(
            {
                "id": uid,
                "kind": kind,
                "sha256": entry["sha256"],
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
                f"  {e.get('note', '')}"
            )
            if e.get("reason"):
                line += f"  ({e['reason']})"
            self.say(line)
        if bad := self.ledger.unreadable():
            self.say(f"{bad} lines that aren't a use: each counts as spent, of both kinds")
        self.say("(|e50|: the pooled candidate's, beside the hand net's; a use that is failed or unfinished is spent)")
        self.budgets()
        return 0


def main(argv=None, harness=None):
    p = argparse.ArgumentParser(
        prog="replay_dev.py",
        description="The looped meter's replay harness: the corpus of recorded sims, scored runs on a budget, the ledger.",
        allow_abbrev=False,
    )
    sub = p.add_subparsers(dest="cmd", required=True)
    sub.add_parser("build", help="build the release meter_bench (up to 14 minutes)", allow_abbrev=False)
    c = sub.add_parser("corpus", help="make the corpus (once)", allow_abbrev=False)
    c.add_argument("--db", metavar="DIR", help="the SIM_DB_ROOT of the lake the runs come from, where no checkout has them")
    r = sub.add_parser("run", help="one scored DEV run of a weights file", allow_abbrev=False)
    r.add_argument("weights")
    r.add_argument("--note", required=True, help="what changed")
    v = sub.add_parser("validate", help="one scored VALIDATION use of a weights file (2 in all)", allow_abbrev=False)
    v.add_argument("weights")
    sub.add_parser("ledger", help="print the ledger and the budgets left", allow_abbrev=False)
    a = p.parse_args(argv)
    try:
        harness = harness or Harness()
        if a.cmd == "build":
            return harness.build()
        if a.cmd == "corpus":
            return harness.corpus(a.db)
        if a.cmd == "run":
            harness.use("dev", a.weights, a.note)
            return 0
        if a.cmd == "validate":
            harness.use("validate", a.weights, "")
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
