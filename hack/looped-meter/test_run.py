#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The looped meter's TEST: the held-out meter bench conditions, run once on
the weights files the comparison settles on, beside main and the other
meters, and scored.

    hack/looped-meter/test_run.py build
    hack/looped-meter/test_run.py plan --looped NAME=PATH [--looped NAME=PATH ...]
    hack/looped-meter/test_run.py run --looped NAME=PATH [...] --out DIR
    hack/looped-meter/test_run.py run --restart REASON --looped NAME=PATH [...] --out DIR
    hack/looped-meter/test_run.py score DIR

TEST is fixed here and no flag moves it: seeds 101-132, every class of
strims-sim's bench::meter (the 15, byzantine and byzclean among them),
transports tcp, chromium, firefox and str0m, buckets cable, dsl and
powerboost, the have-off traffic mix. Every run reads main, main-known,
oracle, gcc, train-pool and each looped file (`looped:NAME`), and is
driven by main and then by each looped file: 180 cells (class, transport,
bucket) of 32 seeds and 1 + L drivers, 5760·(1 + L) runs. DEV (dev_run.py:
seeds 1-8, tcp and chromium, off and cable) is where weights are written;
TEST scores them where nothing was fitted.

NAME (1-9 letters, digits, - or _) names a file in the tables: the bench
reads a snapshot, <NAME>.json, so it logs as looped:NAME, inside score.py's
16-character name column.

`build` builds the release meter_bench from this checkout's working tree
(up to 14 minutes) and prints its sha256. `plan` and `run` give the build 60
s, so a tree that needs a real build is refused until `build` has made it.

`plan` prints TEST's cells, run count, drivers and meters, then times a
sample: TEST's grid at one seed outside DEV's and TEST's (SAMPLE_SEED), every
cell and driver, the looped files' snapshots read as in TEST (180·(1 + L)
runs, 1/32 of TEST, up to 10 minutes), and score.py over its main-driven
runs; the sample is deleted, unscored past that timing. From it, the
estimate: the runs' wall (180 cells, each its runs' CPU over the bench's
threads and one run's tail), scoring's (every run read twice over the
threads), the calls of `run` that takes, and the disk.

`run` runs TEST into DIR, resumably, a call at most CALL_LIMIT (14
minutes): a call that doesn't finish says so and exits 3, and the next call
with the same arguments goes on. TEST runs once for the repository, not
once per DIR: a DIR's first call (a start) appends a line to test.jsonl in
the repository's shared git directory,
$(git rev-parse --path-format=absolute --git-common-dir)/looped-meter/
(dev_run.py's ledger's, the same for every worktree and the main checkout,
and out of reach of `rm -rf target`): the time, DIR, the looped files'
names and sha256s, the meter_bench binary's sha256, the commit and
whether the tree was dirty. Once it holds a start, a start in another DIR
is refused, as is one in that DIR (whose test.json was lost) once TEST was
scored, or with other files or another binary than the TEST's latest (its
start's, or its last restart's). A call on a DIR's test.json, `run`'s
resume or `score`, is refused in any DIR but the recorded one, and where
test.json's binary isn't the record's latest (a restart cut short, which
`--restart` again finishes). Before the first of score.py's outputs is
written to DIR, by `run` or `score`, a scoring record is appended (the
time, the command, DIR, the files' sha256s, the binary's sha256, the
commit and whether the tree was dirty). A line of test.jsonl that isn't a
record (torn by a kill, or edited) fails every call, naming the line. It
refuses a DIR that holds a completed TEST (summary.json). A start loads
every file through the bench (one run of steady at SAMPLE_SEED, in a
check-* directory deleted unread; a refusal costs nothing and records
nothing), then records the start, snapshots the files and writes
test.json: the files' sources and sha256s, the binary's sha256, the
commit and whether the working tree had changes under crates/ or
hack/meterbench. A later call refuses other files (their names and
sha256s) and another binary, and runs the drivers and meters in the order
the start was given. Each call appends its provenance to test.json's
calls, and deletes any check-* or restart-* directory a killed call left.

`run --restart REASON` reruns the whole TEST on a rebuilt meter_bench. A
restart is for a defect of the bench found while TEST runs (a run that
can't complete), never for changed weights, and never once any of TEST's
output has been read: its runs say nothing until scored, and a restart
after a score would let what TEST said choose the binary that says it. So
it is refused unless DIR is the recorded TEST's, TEST was never scored (no
scoring record, and nothing in DIR: summary.json, tables.txt or anything
under scores/), a cell is still to run, the files are the TEST's (the
names and sha256s its start recorded, the sources test.json records, DIR's
snapshots), and the binary is one the TEST's records don't hold. It loads
the files through the new binary as a start does (a refusal records
nothing), moves DIR's runs/, staging/ and cells.jsonl into a restart-*
directory of DIR, each by one rename (one that can't move fails the
restart, recording nothing), appends a restart record to test.jsonl (the
time, REASON, DIR, the files' sha256s, the TEST's binary's sha256 and the
new one's, the cells discarded, the commit and whether the tree was
dirty), records the new binary and the restart in test.json, deletes the
restart-* directory, and goes on as a call of `run` does, from the first
cell. A restart killed after its record leaves test.json on the old
binary, refused by every resume; `--restart` again, with the recorded
binary, finishes it, recording nothing more.

A cell is one bench call (its 32 seeds, every driver) into DIR/staging/,
moved whole to DIR/runs/<cell>/ once every run in it closed its log with
its truth and the binary's sha256 is still the TEST's (one rebuilt under
the call fails it, the cell discarded): a cell killed at the call's limit,
or by a signal, leaves only staging/, which the next call deletes. A cell
starts only where the median cell so far (cells.jsonl) fits the call's
time left. Once every cell is in, the call scores: score.py (the sims'
truth, --by class) per driver over each class's cells (byzantine and
byzclean together, for the sensitivity), and over each class's cells of
each transport, side by side on the bench's threads, each output kept in
DIR/scores/ as it finishes, so a call cut short scores the rest next time.
`score DIR` does the same for a DIR whose runs are complete, and writes the
summary again.

The summary, DIR/summary.json (written last) and DIR/tables.txt:
  rows        per class-bucket row (score.py's: <class>-<bucket>), every
              transport pooled: tracking[driver][meter] (score.py's
              tracking columns, in the traffic `driver` drove) and
              loop[driver] (its closed-loop columns)
  transports  the same rows over each transport's cells, and their
              headline
  sensitivity byzantine sensitivity per driver and meter
  headline    per meter, over the rows (dev_run.py's headline): |e50| and
              in25 in the main-driven traffic; for each looped file and
              main, lag99 driving over main's, failures counted
  restarts    test.json's restarts, in order (none, or each one's time,
              REASON, binaries and cells discarded)
Drivers and meters are named as the bench logs them (main, looped:NAME).

Every child (cargo, meter_bench, score.py) runs without STRIMS_*
variables, in a process group of its own that the harness kills when it
stops on an error, its limit, ^C, SIGTERM or SIGHUP, and with SIGKILL as
its parent-death signal (dev_run.py's children).
"""

import argparse
import fcntl
import hashlib
import json
import math
import os
import re
import resource
import shutil
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import dev_run  # noqa: E402
from dev_run import Failed, Stopped, cell, disk, provenance, size  # noqa: E402

REPO = dev_run.REPO
SCORE = dev_run.SCORE

SEEDS = range(101, 133)
CLASSES = (
    "steady",
    "halve",
    "rise",
    "compete",
    "latency",
    "route",
    "loss",
    "lte",
    "starlink",
    "wifi",
    "slow",
    "byzantine",
    "churn",
    "thin",
    "byzclean",
)
TRANSPORTS = ("tcp", "chromium", "firefox", "str0m")
BUCKETS = ("cable", "dsl", "powerboost")
METERS = ("main", "main-known", "oracle", "gcc", "train-pool")
# Scored together: score.py pairs byzantine's runs with byzclean's.
GROUPS = tuple((c,) for c in CLASSES if c not in ("byzantine", "byzclean")) + (("byzantine", "byzclean"),)
# The sample's seed: neither DEV's (1-8) nor TEST's.
SAMPLE_SEED = 1001
NAME = re.compile(r"^[A-Za-z0-9_-]{1,9}$")

# Limits, seconds: a call of `run` ends inside CALL_LIMIT, the build's 60 s
# in it; `plan` adds up to 60 + 600 + 120.
BUILD_LIMIT = 14 * 60
FRESH_LIMIT = 60
CALL_LIMIT = 14 * 60
CHECK_LIMIT = 60
SAMPLE_LIMIT = 600
SAMPLE_SCORE_LIMIT = 120
# A cell starts only if the median cell so far, times this, fits.
MARGIN = 1.25
UNFINISHED = 3
# What a restart sets aside: every cell's runs and what timed them.
SET_ASIDE = ("runs", "staging", "cells.jsonl")
# test.json's restarts: these fields of each restart record.
RESTART_FIELDS = ("time", "restart", "old_bench_sha256", "bench_sha256", "cells_discarded", "commit", "dirty")
# test.jsonl's records, by kind: the fields each must hold, and their types.
RECORDS = {
    "start": {"time": str, "dir": str, "looped": dict, "bench_sha256": str},
    "restart": {"time": str, "restart": str, "dir": str, "looped": dict, "old_bench_sha256": str, "bench_sha256": str, "cells_discarded": int},
    "scoring": {"time": str, "scoring": str, "dir": str, "looped": dict, "bench_sha256": str},
}


def kind(record):
    """A test.jsonl record's kind: scoring, restart or start."""
    return "scoring" if "scoring" in record else "restart" if "restart" in record else "start"


def benches(records):
    """The records that set the TEST's binary: its starts and restarts."""
    return [r for r in records if kind(r) != "scoring"]


def cells():
    """TEST's cells, in order: (class, transport, bucket, cell directory)."""
    return [(c, t, b, cell(c, t, b)) for c in CLASSES for t in TRANSPORTS for b in BUCKETS]


def rows():
    """score.py's --by class rows of TEST, in order."""
    return [f"{c}-{b}" for c in CLASSES for b in BUCKETS]


def drivers(names):
    """The drivers as the bench logs them."""
    return ["main"] + [f"looped:{n}" for n in names]


def meters(names):
    return list(METERS) + [f"looped:{n}" for n in names]


def bench_args(out, classes, seeds, transports, buckets, snapshots, threads):
    """meter_bench's arguments for a sweep driven by main and each snapshot
    (NAME -> path), every run reading every meter."""
    looped = [f"looped:{p}" for p in snapshots.values()]
    return [
        "sim",
        "--out",
        str(out),
        "--classes",
        ",".join(classes),
        "--seeds",
        seeds,
        "--transports",
        ",".join(transports),
        "--have",
        "off",
        "--buckets",
        ",".join(buckets),
        "--drivers",
        ",".join(["main"] + looped),
        "--meters",
        ",".join(list(METERS) + looped),
        "--threads",
        str(threads),
    ]


def cell_args(out, c, t, b, snapshots, threads):
    return bench_args(out, [c], f"{SEEDS[0]}-{SEEDS[-1]}", [t], [b], snapshots, threads)


def sample_args(out, snapshots, threads):
    return bench_args(out, CLASSES, str(SAMPLE_SEED), TRANSPORTS, BUCKETS, snapshots, threads)


def check_args(out, snapshots):
    """Loads every snapshot in one run (steady at SAMPLE_SEED, tcp, cable,
    driven by main)."""
    args = bench_args(out, ["steady"], str(SAMPLE_SEED), ["tcp"], ["cable"], snapshots, 1)
    args[args.index("--drivers") + 1] = "main"
    args[args.index("--meters") + 1] = ",".join(f"looped:{p}" for p in snapshots.values())
    return args


def closed(run):
    """Whether the run directory `run` is whole: its condition, and node 0's
    log closed by a truth line (the bench's own test of a run)."""
    log = Path(run) / "node-0.jsonl"
    if not ((Path(run) / "condition.json").exists() and log.exists()):
        return False
    with open(log, "rb") as f:
        f.seek(max(0, log.stat().st_size - 4096))
        tail = f.read().decode("utf-8", "replace").rstrip()
    return tail.rsplit("\n", 1)[-1].startswith('{"ev":"truth",')


SCOPES = ("all",) + TRANSPORTS


def score_keys(names):
    """score.py's calls: [(key, scope, cells, driver)], scope `all` (every
    transport) or a transport, key <scope>/<group>-<driver> its output's
    path under DIR/scores."""
    out = []
    for scope in SCOPES:
        ts = TRANSPORTS if scope == "all" else (scope,)
        for group in GROUPS:
            cs = [cell(c, t, b) for c in group for t in ts for b in BUCKETS]
            for dv in drivers(names):
                out.append((f"{scope}/{'+'.join(group)}-{dv.replace(':', '_')}", scope, cs, dv))
    return out


def score_jobs(root, names):
    """score.py's calls over the runs at `root`: [(key, argv)]."""
    return [
        (key, [sys.executable, str(SCORE), str(root), "--by", "class", "--drivers", dv, "--cells", ",".join(cs)])
        for key, _, cs, dv in score_keys(names)
    ]


def parse_looped(specs):
    """--looped NAME=PATH arguments: {NAME: Path}, in order."""
    out = {}
    for s in specs or []:
        name, sep, path = s.partition("=")
        if not sep or not path:
            raise Failed(f"--looped {s}: NAME=PATH")
        if not NAME.match(name):
            raise Failed(f"--looped {s}: a NAME is 1-9 letters, digits, - or _ (it logs as looped:NAME in score.py's 16 columns)")
        if name in out:
            raise Failed(f"--looped: {name} is named twice")
        p = Path(path).resolve()
        if not p.is_file():
            raise Failed(f"--looped {s}: no file {p}")
        out[name] = p
    if not out:
        raise Failed("--looped NAME=PATH names a weights file to test")
    return out


def sha256_file(p):
    with open(p, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def write_json(path, obj):
    """Writes `obj` to `path` whole or not at all, its keys in order (the
    looped files', drivers' and meters' order is the one first given)."""
    tmp = Path(str(path) + ".tmp")
    tmp.write_text(json.dumps(obj, indent=1, allow_nan=True) + "\n")
    os.replace(tmp, path)


def names_of(test):
    """The looped files' names in test.json, in the order its start was
    given (its drivers')."""
    return [dv.split(":", 1)[1] for dv in test["drivers"] if dv != "main"]


# --- the bench ---------------------------------------------------------


class Bench(dev_run.Bench):
    """meter_bench and score.py for TEST: dev_run.py's Bench, its calls'
    exit codes (None past a limit) and score.py side by side."""

    def call(self, args, limit):
        """Runs meter_bench with `args` for up to `limit` s: (its exit code,
        None past the limit; its stderr)."""
        if not self.path:
            raise Failed("meter_bench isn't built")
        p = dev_run.spawn([self.path] + args, self.repo, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        code, _, err = dev_run.finish(p, max(0.0, limit))
        return code, err or ""

    def score_many(self, jobs, deadline, threads):
        """Runs score.py's calls `jobs` ([(key, argv)]) at most `threads` at
        a time until the monotonic `deadline`: {key: stdout} of those that
        finished. One that fails raises Failed; those still running at the
        deadline are killed."""
        done, running, queue = {}, {}, list(jobs)
        try:
            while queue or running:
                while queue and len(running) < threads and time.monotonic() < deadline:
                    key, argv = queue.pop(0)
                    out = tempfile.TemporaryFile("w+")
                    err = tempfile.TemporaryFile("w+")
                    running[key] = (dev_run.spawn(argv, self.repo, stdout=out, stderr=err), out, err)
                if not running:
                    break
                for key, (p, out, err) in list(running.items()):
                    if p.poll() is None:
                        continue
                    del running[key]
                    out.seek(0)
                    err.seek(0)
                    text, why = out.read(), err.read()
                    out.close()
                    err.close()
                    if p.returncode:
                        raise Failed(f"score.py ({key}): {why.strip()}")
                    done[key] = text
                if time.monotonic() >= deadline:
                    break
                time.sleep(0.05)
        finally:
            for p, out, err in running.values():
                dev_run.stop(p)
                p.wait()
                out.close()
                err.close()
        return done

    def score_one(self, argv, limit):
        """One score.py call, its output discarded: (its exit code, None
        past the limit; stderr)."""
        p = dev_run.spawn(argv, self.repo, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        code, _, err = dev_run.finish(p, limit)
        return code, err or ""


# --- the summary -------------------------------------------------------


def parse_scores(texts, names):
    """score.py's outputs ({key: text}, score_jobs's keys) as per-scope
    tables: {scope: {"tracking": {(driver, meter, row): cols}, "loop":
    {(driver, row): cols}, "sensitivity": {driver: {meter: s}}}}."""
    out = {s: {"tracking": {}, "loop": {}, "sensitivity": {}} for s in SCOPES}
    for key, scope, _, dv in score_keys(names):
        if key not in texts:
            continue
        try:
            p = dev_run.parse_score(texts[key])
        except ValueError as e:
            raise ValueError(f"{key}: {e}") from None
        t = out[scope]
        for (meter, row), cols in p["tracking"].items():
            t["tracking"][(dv, meter, row)] = cols
        for (driver, row), cols in p["loop"].items():
            if driver == dv:
                t["loop"][(dv, row)] = cols
        if p["sensitivity"]:
            t["sensitivity"].setdefault(dv, {}).update(p["sensitivity"])
    return out


def scope_rows(t, names):
    """The rows of one scope's tables, in TEST order."""
    out = []
    for row in rows():
        out.append(
            {
                "row": row,
                "tracking": {dv: {m: t["tracking"].get((dv, m, row)) for m in meters(names)} for dv in drivers(names)},
                "loop": {dv: t["loop"].get((dv, row)) for dv in drivers(names)},
            }
        )
    return out


def headlines(scope_rows_, names):
    """dev_run.py's headline for each meter over `scope_rows_`: tracking in
    the main-driven traffic, lag99 for main and each looped file driving,
    over main's."""
    out = {}
    for m in meters(names):
        drives = m in drivers(names)
        view = {
            "rows": [
                {
                    "tracking": {"x": r["tracking"]["main"][m]},
                    "loop": {"x": r["loop"][m] if drives else None, "main": r["loop"]["main"] if drives else None},
                }
                for r in scope_rows_
            ]
        }
        h = dev_run.headline(view, "x")
        if not drives:
            for k in ("lag99", "lag99_rows", "lag99_failures"):
                h[k] = None
        out[m] = h
    return out


def summarize(texts, names):
    """The summary's tables from score.py's outputs (module docstring)."""
    parsed = parse_scores(texts, names)
    all_rows = scope_rows(parsed["all"], names)
    summary = {
        "rows": all_rows,
        "headline": headlines(all_rows, names),
        "sensitivity": parsed["all"]["sensitivity"],
        "transports": {},
    }
    for t in TRANSPORTS:
        rs = scope_rows(parsed[t], names)
        summary["transports"][t] = {"rows": rs, "headline": headlines(rs, names), "sensitivity": parsed[t]["sensitivity"]}
    return summary


def num(x, p=2, w=7):
    if x is None:
        return f"{'-':>{w}}"
    if isinstance(x, float) and math.isinf(x):
        return f"{'inf':>{w}}"
    return f"{x:{w}.{p}f}"


def headline_table(h, title):
    lines = [title, f"{'meter':<16}{'|e50|':>7}{'in25':>7}{'lag99':>7}{'fail':>6}  rows"]
    for m, x in h.items():
        fail = "-" if x["lag99_failures"] is None else str(x["lag99_failures"])
        lines.append(
            f"{m:<16}{num(x['e50'])}{num(x['in25'])}{num(x['lag99'])}{fail:>6}"
            f"  {x['e50_rows']} of {x['rows']} with readings"
            + (f", lag99 over {x['lag99_rows']}" if x["lag99_rows"] is not None else "")
        )
    return lines


def row_table(rs, title, value, columns):
    """A table of rows × columns, value(row, column) each."""
    width = max(9, *(len(c) + 1 for c in columns))
    lines = [title, f"{'row':<20}" + "".join(f"{c:>{width}}" for c in columns)]
    for r in rs:
        lines.append(f"{r['row']:<20}" + "".join(num(value(r, c), 2, width) for c in columns))
    return lines


def tables(summary, names, test):
    """The summary as text: the headlines, then per class-bucket e50, in25
    and lag99, every transport pooled and per transport."""
    ms, ds = meters(names), drivers(names)
    head = [
        f"TEST: {test['runs']} runs, seeds {SEEDS[0]}-{SEEDS[-1]}, {len(CLASSES)} classes, transports {', '.join(TRANSPORTS)},"
        f" buckets {', '.join(BUCKETS)}; drivers {', '.join(ds)}",
        f"meter_bench {test['bench_sha256'][:12]}, commit {test['commit']}{' (dirty)' if test.get('dirty') else ''}",
        "looped files: " + ", ".join(f"{n} {v['sha256'][:12]} ({v['source']})" for n, v in test["looped"].items()),
    ]
    head += [
        f"restart {r['time']}: meter_bench {r['old_bench_sha256'][:12]} -> {r['bench_sha256'][:12]},"
        f" {r.get('cells_discarded')} cells discarded: {r['restart']}"
        for r in test.get("restarts", [])
    ] or ["restarts: none"]
    head.append("")
    note = "(|e50|: median |e50| over rows with readings; in25: share of rows at 0.5 or more, rows without readings under; lag99: driving over main's, median over rows, a row without one +inf)"
    lines = head + headline_table(summary["headline"], "headline, every transport (tracking: main-driven traffic)") + [note, ""]
    for t in TRANSPORTS:
        lines += headline_table(summary["transports"][t]["headline"], f"headline, {t}") + [""]

    def e50(r, m):
        return (r["tracking"]["main"][m] or {}).get("e50")

    def in25(r, m):
        return (r["tracking"]["main"][m] or {}).get("in25")

    def lag99(r, dv):
        return (r["loop"][dv] or {}).get("lag99")

    for scope, rs in [("every transport", summary["rows"])] + [(t, summary["transports"][t]["rows"]) for t in TRANSPORTS]:
        lines += row_table(rs, f"e50 by class-bucket, {scope} (main-driven traffic)", e50, ms) + [""]
        lines += row_table(rs, f"in25 by class-bucket, {scope} (main-driven traffic)", in25, ms) + [""]
        lines += row_table(rs, f"lag99 by class-bucket, {scope} (ms, each driving)", lag99, ds) + [""]
    sens = summary["sensitivity"]
    if sens:
        lines.append("byzantine sensitivity, every transport (median |log2| with the liars over without; med, max)")
        for dv, by in sens.items():
            for m, s in by.items():
                lines.append(f"  {dv:<16}{m:<16}{s['n']:>4}  {num(s['med'])}  {num(s['max'])}")
    return "\n".join(lines).rstrip() + "\n"


# --- the harness -------------------------------------------------------


class Test:
    """TEST over `bench` (Bench by default), its time from `clock` and its
    call limit `limit`."""

    def __init__(self, bench=None, out=sys.stdout, repo=REPO, clock=time.monotonic, limit=CALL_LIMIT, threads=None, state=None):
        self.repo = Path(repo)
        self.bench = bench or Bench(self.repo)
        self.out = out
        self.clock = clock
        self.limit = limit
        self.threads = threads or dev_run.threads()
        self.state = Path(state) if state is not None else None

    def state_dir(self):
        """Where TEST's starts are recorded: dev_run.py's state_root, the
        repository's shared git directory's looped-meter/ (or `state`)."""
        if self.state is None:
            self.state = dev_run.state_root(self.repo)
        return self.state

    def say(self, *lines):
        for line in lines:
            print(line, file=self.out, flush=True)

    def fresh(self):
        try:
            self.bench.build(FRESH_LIMIT)
        except Failed as e:
            raise Failed(f"{e}; `test_run.py build` builds it, in up to {BUILD_LIMIT // 60} minutes")
        return self.bench.sha256()

    def build(self):
        path = self.bench.build(BUILD_LIMIT)
        p = provenance(self.repo)
        dirty = " with changes under crates/ or hack/meterbench" if p["dirty"] else ""
        self.say(f"meter_bench: {path}", f"sha256 {self.bench.sha256()}, built from {p['commit']}{dirty}")
        return 0

    def grid(self, names):
        d = drivers(names)
        n = len(cells()) * len(SEEDS) * len(d)
        lines = [
            f"TEST: {len(cells())} cells (class × transport × bucket, have off) × {len(SEEDS)} seeds"
            f" ({SEEDS[0]}-{SEEDS[-1]}) × {len(d)} drivers = {n} runs",
            f"  drivers: {', '.join(d)}",
            f"  meters:  {', '.join(meters(names))}",
            "  cells:",
        ]
        for c in CLASSES:
            for b in BUCKETS:
                lines.append("    " + "  ".join(cell(c, t, b) for t in TRANSPORTS))
        return n, lines

    # --- plan --------------------------------------------------------

    def plan(self, looped):
        names = list(looped)
        n, lines = self.grid(names)
        self.say(*lines)
        self.fresh()
        work = self.repo / "target" / "looped-meter"
        work.mkdir(parents=True, exist_ok=True)
        tmp = Path(tempfile.mkdtemp(prefix="test-sample-", dir=work))
        try:
            snaps = {}
            for name, src in looped.items():
                snaps[name] = tmp / f"{name}.json"
                shutil.copyfile(src, snaps[name])
            d = len(drivers(names))
            want = len(cells()) * d
            self.say(f"sample: TEST's grid at seed {SAMPLE_SEED} (outside DEV and TEST), every driver: {want} runs on {self.threads} threads")
            before = resource.getrusage(resource.RUSAGE_CHILDREN)
            t = time.monotonic()
            code, err = self.bench.call(sample_args(tmp / "runs", snaps, self.threads), SAMPLE_LIMIT)
            wall = time.monotonic() - t
            after = resource.getrusage(resource.RUSAGE_CHILDREN)
            cpu = (after.ru_utime - before.ru_utime) + (after.ru_stime - before.ru_stime)
            if code not in (0, None):
                raise Failed("the sample failed:\n" + err.strip())
            whole = [r for r in (tmp / "runs").glob("*/s*/*") if closed(r)]
            if not whole:
                raise Failed(f"the sample made no whole run in {wall:.0f} s")
            cut = "" if code == 0 else f", cut at {SAMPLE_LIMIT} s"
            used = disk(tmp / "runs")
            self.say(f"  {len(whole)} of {want} runs in {wall:.0f} s wall, {cpu:.0f} s CPU{cut}, {size(used)}")
            main_runs = [r for r in whole if r.name == "main"]
            t = time.monotonic()
            code, err = self.bench.score_one([sys.executable, str(SCORE), str(tmp / "runs"), "--by", "class", "--drivers", "main"], SAMPLE_SCORE_LIMIT)
            score_wall = time.monotonic() - t
            if code != 0:
                raise Failed("score.py over the sample " + ("ran past its limit" if code is None else "failed: " + err.strip()))
            self.say(f"  score.py: {len(main_runs)} runs in {score_wall:.1f} s")
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
        est = estimate(n, len(whole), cpu, used, len(main_runs), score_wall, self.threads, d)
        self.say(
            f"estimate: runs {est['runs_wall'] / 60:.0f} min ({len(cells())} cells of ~{est['cell_wall']:.0f} s),"
            f" scoring {est['score_wall'] / 60:.0f} min: {est['wall'] / 60:.0f} min in about {est['calls']} calls of"
            f" `run` (each under {CALL_LIMIT // 60} min); disk {size(est['disk'])}"
        )
        return 0

    # --- run ---------------------------------------------------------

    def run(self, looped, out, restart=None):
        out = Path(out).resolve()
        if (out / "summary.json").exists():
            raise Failed(f"{out} holds a completed TEST (summary.json): TEST runs once")
        files = {n: {"source": str(p), "sha256": sha256_file(p)} for n, p in looped.items()}
        if restart is not None:
            # Refused before the build.
            self.may_restart(out, files, restart)
        elif not (out / "test.json").exists():
            # A start: refused before DIR is made where the repository's
            # TEST started elsewhere.
            self.may_start(out, files)
        out.mkdir(parents=True, exist_ok=True)
        with self.lock(out):
            if (out / "summary.json").exists():
                raise Failed(f"{out} holds a completed TEST (summary.json): TEST runs once")
            test = dev_run.read_json(out / "test.json")
            if restart is None and test is not None:
                # A resume: refused before the build, changing nothing.
                self.may_resume(out, test, "resumes")
                if test["looped"] != files:
                    theirs = ", ".join(f"{n} {v['sha256'][:12]}" for n, v in test["looped"].items())
                    raise Failed(f"{out} holds a TEST of other weights ({theirs}): a TEST resumes with the files it started with")
            start = self.clock()
            sha = self.fresh()
            if restart is not None:
                self.restart(out, looped, files, sha, restart)
                test = dev_run.read_json(out / "test.json")
            elif test is None:
                test = self.begin(out, looped, files, sha)
            elif test["bench_sha256"] != sha:
                raise Failed(f"meter_bench is {sha[:12]}, the TEST in {out} started with {test['bench_sha256'][:12]}: a TEST is one binary")
            self.tidy(out)
            names = names_of(test)
            snaps = {n: out / "weights" / f"{n}.json" for n in names}
            for n, p in snaps.items():
                if sha256_file(p) != test["looped"][n]["sha256"]:
                    raise Failed(f"{p} isn't the snapshot test.json records")
            before = len(self.done_cells(out))
            call = {"time": now(), **provenance(self.repo), "cells_before": before}
            if restart is not None:
                call["restart"] = restart
            try:
                complete = self.sweep(out, snaps, start, test["bench_sha256"])
                scored = complete and self.score_into(out, test, start + self.limit, "run")
            finally:
                call.update(cells_after=len(self.done_cells(out)), wall=round(self.clock() - start, 1))
                test["calls"].append(call)
                write_json(out / "test.json", test)
            if not scored:
                left = len(cells()) - len(self.done_cells(out))
                what = f"{left} of {len(cells())} cells to run" if left else "scoring to finish"
                self.say(f"TEST in {out}: {what}; call `run` again with the same arguments to go on")
                return UNFINISHED
            return self.finish(out, test, "run")

    def lock(self, out, name=".lock"):
        f = open(out / name, "w")
        try:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            f.close()
            raise Failed(f"another test_run.py call holds {out / name}")
        return f

    def records(self):
        """test.jsonl's records, in order: the TEST's start, its restarts, a
        start again where test.json was lost, its scoring. A line that isn't
        a record (torn by a kill, or edited) raises Failed naming it."""
        p = self.state_dir() / "test.jsonl"
        if not p.exists():
            return []
        out = []
        for i, line in enumerate(p.read_bytes().split(b"\n"), 1):
            if not line.strip():
                continue
            try:
                r = json.loads(line)
                why = None
            except ValueError as e:
                r, why = None, str(e)
            if why is None:
                fields = RECORDS[kind(r)] if isinstance(r, dict) else None
                if fields is None or any(not isinstance(r.get(k), t) for k, t in fields.items()):
                    why = "not a start, restart or scoring record"
                elif not out and kind(r) != "start":
                    why = "the first record isn't a start"
            if why is not None:
                raise Failed(f"{p}:{i}: a torn or invalid line ({why}): test.jsonl is TEST's record, so no call goes on until it is mended")
            out.append(r)
        return out

    def where(self, first):
        """Where and when the TEST of test.jsonl's `first` record started."""
        return f"this repository's TEST started in {first['dir']} at {first['time']} ({self.state_dir() / 'test.jsonl'})"

    def may_start(self, out, files, sha=None):
        """Refuses a start that isn't the repository's TEST: once
        test.jsonl holds a start, only its DIR starts again, before any of
        TEST was scored, with its files (names and sha256s) and, where
        `sha` is given, its latest binary (its start's, or its last
        restart's)."""
        records = self.records()
        if not records:
            return
        first = records[0]
        where = self.where(first)
        if first["dir"] != str(out):
            raise Failed(f"{where}: TEST runs once, and only that DIR resumes")
        scoring = [r for r in records if kind(r) == "scoring"]
        if scoring:
            raise Failed(f"{where} and was scored at {scoring[0]['time']}: TEST runs once, and doesn't start again once any of it was scored")
        mine = {n: v["sha256"] for n, v in files.items()}
        if first["looped"] != mine:
            theirs = ", ".join(f"{n} {v[:12]}" for n, v in first["looped"].items())
            raise Failed(f"{where} on other weights ({theirs}): TEST runs once")
        latest = benches(records)[-1]["bench_sha256"]
        if sha is not None and latest != sha:
            raise Failed(f"{where} with meter_bench {latest[:12]}, not {sha[:12]}: a TEST is one binary")

    def may_resume(self, out, test, what):
        """Refuses a call on `out`'s test.json `test` (`run`'s resume, or
        `score`, the call doing `what`) unless `out` is the recorded TEST's
        DIR and test.json's binary is the record's latest."""
        records = self.records()
        if not records:
            raise Failed(f"{out} holds a TEST, but no TEST started in this repository ({self.state_dir() / 'test.jsonl'}): TEST runs as recorded")
        first = records[0]
        if first["dir"] != str(out):
            raise Failed(f"{self.where(first)}: TEST runs once, and only that DIR {what}")
        latest = benches(records)[-1]
        mine = test["bench_sha256"]
        if mine != latest["bench_sha256"]:
            if kind(latest) == "restart" and latest["old_bench_sha256"] == mine:
                raise Failed(
                    f"the restart to meter_bench {latest['bench_sha256'][:12]} at {latest['time']} was cut short: {out}'s test.json is"
                    f" still on {mine[:12]}; `run --restart REASON` again, with meter_bench {latest['bench_sha256'][:12]}, finishes it"
                )
            raise Failed(
                f"{out}'s test.json is on meter_bench {mine[:12]}, the TEST's latest record on {latest['bench_sha256'][:12]}"
                f" ({self.state_dir() / 'test.jsonl'}): they disagree"
            )

    def scored(self, out):
        """What scoring has left in `out`: summary.json, tables.txt and
        what scores/ holds."""
        left = [p for p in (out / "summary.json", out / "tables.txt") if p.exists()]
        if (out / "scores").is_dir():
            left += sorted(p for p in (out / "scores").rglob("*") if not p.is_dir())
        return left

    def may_restart(self, out, files, reason, sha=None):
        """Refuses a restart (the module docstring's rule): REASON given,
        `out` the recorded TEST's DIR holding its test.json, TEST never
        scored, a cell to run, `files` the TEST's and DIR's snapshots its
        own, and, where `sha` (the new binary) is given, a binary the
        TEST's records don't hold, unless it finishes a restart cut short
        after its record, on that record's binary. Returns (test.json, the
        record of the restart cut short or None)."""
        if not reason.strip():
            raise Failed("--restart REASON: a restart says why the bench was rebuilt")
        records = self.records()
        if not records:
            raise Failed(f"no TEST started in this repository ({self.state_dir() / 'test.jsonl'}): nothing to restart")
        first = records[0]
        where = self.where(first)
        if first["dir"] != str(out):
            raise Failed(f"{where}: only that DIR restarts")
        test = dev_run.read_json(out / "test.json")
        if test is None:
            raise Failed(f"{out} holds no test.json: a restart is of a TEST under way")
        left = self.scored(out)
        if left:
            raise Failed(f"{out} holds TEST's scores ({left[0]}): a TEST restarts only before any of it is scored")
        scoring = [r for r in records if kind(r) == "scoring"]
        if scoring:
            raise Failed(f"{where} and was scored at {scoring[0]['time']} (by `{scoring[0]['scoring']}`): a TEST restarts only before any of it is scored")
        mine = {n: v["sha256"] for n, v in files.items()}
        recorded = {n: v["sha256"] for n, v in test["looped"].items()}
        if first["looped"] != mine or recorded != mine or test["looped"] != files:
            theirs = ", ".join(f"{n} {v[:12]}" for n, v in first["looped"].items())
            raise Failed(f"{where} on {theirs} (test.json's sources): a restart reruns those files alone, never other weights")
        for n in names_of(test):
            p = out / "weights" / f"{n}.json"
            if not p.is_file() or sha256_file(p) != test["looped"][n]["sha256"]:
                raise Failed(f"{p} isn't the snapshot test.json records: a restart reruns TEST on its snapshots, never other weights")
        if len(self.done_cells(out)) == len(cells()):
            raise Failed(f"every cell of the TEST in {out} is in: a restart is for a defect that stops TEST running, and `run` goes on to score it")
        latest = benches(records)[-1]
        old = test["bench_sha256"]
        if old != latest["bench_sha256"]:
            if kind(latest) != "restart" or latest["old_bench_sha256"] != old:
                raise Failed(
                    f"{out}'s test.json is on meter_bench {old[:12]}, the TEST's latest record on {latest['bench_sha256'][:12]}"
                    f" ({self.state_dir() / 'test.jsonl'}): they disagree"
                )
            if sha is not None and sha != latest["bench_sha256"]:
                raise Failed(
                    f"the restart to meter_bench {latest['bench_sha256'][:12]} at {latest['time']} was cut short ({out}'s test.json is"
                    f" still on {old[:12]}): `--restart` with that binary finishes it, not with {sha[:12]}"
                )
            return test, latest
        if sha == old:
            raise Failed(f"meter_bench is the TEST's ({sha[:12]}): a restart reruns TEST on a rebuilt bench")
        held = [r for r in benches(records) if r["bench_sha256"] == sha]
        if held:
            raise Failed(
                f"meter_bench {sha[:12]} is in the TEST's records (its {kind(held[0])} at {held[0]['time']}): a restart is to a binary TEST never ran on"
            )
        return test, None

    def restart(self, out, looped, files, sha, reason):
        """A restart on binary `sha`, under `out`'s lock and test.lock: the
        refusals again, the weights check, DIR's runs set aside, the record
        (one cut short already holds it), test.json on the new binary, the
        runs deleted."""
        self.state_dir().mkdir(parents=True, exist_ok=True)
        with self.lock(self.state_dir(), "test.lock"):
            test, cut = self.may_restart(out, files, reason, sha)
            self.check(out, looped, "nothing restarted")
            discarded = len(self.done_cells(out))
            aside = self.set_aside(out)
            entry = cut
            if entry is None:
                entry = {
                    "time": now(),
                    "restart": reason,
                    "dir": str(out),
                    "looped": {n: v["sha256"] for n, v in files.items()},
                    "old_bench_sha256": test["bench_sha256"],
                    "bench_sha256": sha,
                    "cells_discarded": discarded,
                    **provenance(self.repo),
                }
                self.record(entry)
        test["bench_sha256"] = sha
        test.setdefault("restarts", []).append({k: entry.get(k) for k in RESTART_FIELDS})
        write_json(out / "test.json", test)
        self.drop(aside)
        old, why = entry["old_bench_sha256"], entry["restart"]
        finished = f", finishing the restart recorded at {entry['time']}" if cut else ""
        self.say(f"TEST restarted in {out} on meter_bench {sha[:12]} (was {old[:12]}){finished}: {why}; every cell runs again")

    def set_aside(self, out):
        """Moves DIR's runs/, staging/ and cells.jsonl into a new restart-*
        directory of `out`, each by one rename, and returns it; one that
        can't move moves back those that had and raises Failed."""
        try:
            aside = Path(tempfile.mkdtemp(prefix="restart-", dir=out))
        except OSError as e:
            raise Failed(f"{out}: nowhere to set its runs aside ({e}): nothing restarted") from None
        moved = []
        try:
            for name in SET_ASIDE:
                if os.path.lexists(out / name):
                    os.rename(out / name, aside / name)
                    moved.append(name)
        except OSError as e:
            for n in reversed(moved):
                os.rename(aside / n, out / n)
            aside.rmdir()
            raise Failed(f"{out / name} can't be set aside ({e.strerror or e}): nothing restarted") from None
        return aside

    def drop(self, path):
        """Deletes `path`, runs a restart set aside, which nothing reads,
        saying so where it can't."""
        try:
            shutil.rmtree(path)
        except OSError as e:
            self.say(f"{path}, runs a restart set aside (read by nothing), wasn't deleted: {e}")

    def tidy(self, out):
        """Deletes, unread, any check-* or restart-* directory a killed call
        left."""
        for d in out.glob("check-*"):
            shutil.rmtree(d, ignore_errors=True)
        for d in out.glob("restart-*"):
            self.drop(d)

    def check(self, out, looped, nothing):
        """Loads the files `looped` through the bench in a check-* directory
        of `out`, deleted unread; a refusal raises Failed, `nothing` saying
        what it leaves undone."""
        check = Path(tempfile.mkdtemp(prefix="check-", dir=out))
        try:
            snaps = {}
            for n, p in looped.items():
                snaps[n] = check / f"{n}.json"
                shutil.copyfile(p, snaps[n])
            code, err = self.bench.call(check_args(check / "runs", snaps), CHECK_LIMIT)
        finally:
            shutil.rmtree(check, ignore_errors=True)
        if code != 0:
            why = [line.split(": ", 2)[-1] for line in err.splitlines() if line.startswith("failed ")]
            raise Failed(f"the bench refused the weights ({nothing}):\n  " + "\n  ".join(why or err.strip().splitlines()[-1:] or ["ran past its limit"]))

    def record(self, entry):
        """Appends `entry` to test.jsonl, durably."""
        with open(self.state_dir() / "test.jsonl", "a") as f:
            f.write(json.dumps(entry) + "\n")
            f.flush()
            os.fsync(f.fileno())

    def record_start(self, out, files, sha):
        self.record(
            {
                "time": now(),
                "dir": str(out),
                "looped": {n: v["sha256"] for n, v in files.items()},
                "bench_sha256": sha,
                **provenance(self.repo),
            }
        )

    def begin(self, out, looped, files, sha):
        """A DIR's first call: the check, the start's record, the
        snapshots, test.json; one start at a time for the repository."""
        self.state_dir().mkdir(parents=True, exist_ok=True)
        with self.lock(self.state_dir(), "test.lock"):
            self.may_start(out, files, sha)
            self.check(out, looped, "nothing started")
            self.record_start(out, files, sha)
        (out / "weights").mkdir(exist_ok=True)
        for n, p in looped.items():
            shutil.copyfile(p, out / "weights" / f"{n}.json")
        d = drivers(list(looped))
        test = {
            "looped": files,
            "bench_sha256": sha,
            **provenance(self.repo),
            "started": now(),
            "seeds": [SEEDS[0], SEEDS[-1]],
            "classes": list(CLASSES),
            "transports": list(TRANSPORTS),
            "buckets": list(BUCKETS),
            "drivers": d,
            "meters": meters(list(looped)),
            "runs": len(cells()) * len(SEEDS) * len(d),
            "calls": [],
        }
        write_json(out / "test.json", test)
        self.say(f"TEST started in {out}: {test['runs']} runs, meter_bench {sha[:12]}, commit {test['commit']}")
        return test

    def done_cells(self, out):
        return {c[3] for c in cells() if (out / "runs" / c[3]).is_dir()}

    def cell_walls(self, out):
        p = out / "cells.jsonl"
        if not p.exists():
            return []
        return [json.loads(line)["wall"] for line in p.read_text().splitlines() if line.strip()]

    def sweep(self, out, snaps, start, sha):
        """Runs cells until every one is in or the call's time is short:
        whether every one is in. A cell whose bench call ends with the
        binary's sha256 other than `sha` (the TEST's) fails the call."""
        staging = out / "staging"
        shutil.rmtree(staging, ignore_errors=True)
        (out / "runs").mkdir(exist_ok=True)
        done = self.done_cells(out)
        names = list(snaps)
        for c, t, b, name in cells():
            if name in done:
                continue
            left = start + self.limit - self.clock()
            typical = dev_run.median(self.cell_walls(out))
            if left <= 0 or (typical is not None and typical * MARGIN > left):
                self.say(f"{len(done)} of {len(cells())} cells done; the next (~{typical or 0:.0f} s) doesn't fit the {max(0, left):.0f} s left")
                return False
            shutil.rmtree(staging, ignore_errors=True)
            t0 = self.clock()
            code, err = self.bench.call(cell_args(staging, c, t, b, snaps, self.threads), left)
            wall = self.clock() - t0
            if code is None:
                shutil.rmtree(staging, ignore_errors=True)
                if left >= self.limit - FRESH_LIMIT - CHECK_LIMIT:
                    raise Failed(f"{name} ran past {left:.0f} s, nearly a whole call: a cell must fit one call of `run`")
                self.say(f"{name}: ran past the call's {left:.0f} s left, stopped; it runs again next call")
                return False
            if code:
                shutil.rmtree(staging, ignore_errors=True)
                raise Failed(f"{name}: the bench failed:\n" + err.strip())
            want = [staging / name / f"s{s}" / dv for s in SEEDS for dv in drivers(names)]
            short = [r for r in want if not closed(r)]
            if short:
                shutil.rmtree(staging, ignore_errors=True)
                raise Failed(f"{name}: {len(short)} of {len(want)} runs aren't whole after the bench (first {short[0]})")
            now_sha = self.bench.sha256()
            if now_sha != sha:
                shutil.rmtree(staging, ignore_errors=True)
                raise Failed(
                    f"{name}: meter_bench changed during the call ({now_sha[:12]}, the TEST's is {sha[:12]}); the cell is discarded: a TEST is one binary"
                )
            os.rename(staging / name, out / "runs" / name)
            with open(out / "cells.jsonl", "a") as f:
                f.write(json.dumps({"cell": name, "wall": round(wall, 1), "runs": len(want), "disk": disk(out / "runs" / name)}) + "\n")
            done.add(name)
            self.say(f"{name}: {len(want)} runs in {wall:.0f} s ({len(done)} of {len(cells())})")
        shutil.rmtree(staging, ignore_errors=True)
        return True

    # --- scoring -----------------------------------------------------

    def note_scoring(self, out, test, cmd):
        """Appends TEST's scoring record (by `cmd`) to test.jsonl, under
        test.lock, unless it holds one: called before any of score.py's
        output reaches DIR."""
        self.state_dir().mkdir(parents=True, exist_ok=True)
        with self.lock(self.state_dir(), "test.lock"):
            if any(kind(r) == "scoring" for r in self.records()):
                return
            self.record(
                {
                    "time": now(),
                    "scoring": cmd,
                    "dir": str(out),
                    "looped": {n: v["sha256"] for n, v in test["looped"].items()},
                    "bench_sha256": test["bench_sha256"],
                    **provenance(self.repo),
                }
            )

    def score_into(self, out, test, deadline, cmd):
        """Runs the score jobs DIR/scores lacks until `deadline`, the
        scoring record before the first output is written: whether every
        one is there."""
        scores = out / "scores"
        jobs = [(k, a) for k, a in score_jobs(out / "runs", names_of(test)) if not (scores / f"{k}.txt").exists()]
        if not jobs:
            return True
        self.say(f"scoring: {len(jobs)} score.py calls on {self.threads} threads")
        done = self.bench.score_many(jobs, deadline, self.threads)
        if done:
            self.note_scoring(out, test, cmd)
        for key, text in done.items():
            p = scores / f"{key}.txt"
            p.parent.mkdir(parents=True, exist_ok=True)
            tmp = p.with_name(p.name + ".tmp")
            tmp.write_text(text)
            os.replace(tmp, p)
        return len(done) == len(jobs)

    def texts(self, out, names):
        return {k: (out / "scores" / f"{k}.txt").read_text() for k, _, _, _ in score_keys(names)}

    def finish(self, out, test, cmd):
        """The summary from DIR/scores: summary.json (last) and tables.txt,
        the scoring record before them."""
        names = names_of(test)
        try:
            summary = summarize(self.texts(out, names), names)
        except ValueError as e:
            raise Failed(f"score.py's output didn't parse: {e}")
        summary.update(
            {
                "looped": test["looped"],
                "bench_sha256": test["bench_sha256"],
                "commit": test["commit"],
                "dirty": test["dirty"],
                "runs": test["runs"],
                "restarts": test.get("restarts", []),
                "disk": disk(out),
            }
        )
        text = tables(summary, names, test)
        self.note_scoring(out, test, cmd)
        (out / "tables.txt").write_text(text)
        write_json(out / "summary.json", summary)
        self.say(text.rstrip(), "", f"TEST complete: {out / 'summary.json'}, {out / 'tables.txt'}")
        return 0

    def score(self, out):
        """`score DIR`: the scoring a complete DIR, the recorded TEST's,
        lacks, then the summary."""
        out = Path(out).resolve()
        test = dev_run.read_json(out / "test.json")
        if test is None:
            raise Failed(f"{out} holds no TEST (test.json)")
        self.may_resume(out, test, "is scored")
        left = len(cells()) - len(self.done_cells(out))
        if left:
            raise Failed(f"{out}: {left} of {len(cells())} cells to run; `run` goes on with them")
        with self.lock(out):
            if not self.score_into(out, test, self.clock() + self.limit, "score"):
                self.say(f"scoring of {out} to finish: call `score` again")
                return UNFINISHED
            return self.finish(out, test, "score")


def now():
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def estimate(runs, sample_runs, cpu, used, score_runs, score_wall, threads, d):
    """TEST's wall and disk from a sample of `sample_runs` runs that took
    `cpu` s and `used` bytes, and score.py's `score_wall` s over
    `score_runs`: each cell's runs' CPU over the threads plus one run's
    tail, every run scored twice over the threads."""
    per_run = cpu / sample_runs
    per_cell = len(SEEDS) * d
    cell_wall = per_cell * per_run / threads + per_run
    runs_wall = len(cells()) * cell_wall
    score_wall_total = 2 * runs * (score_wall / max(1, score_runs)) / threads
    wall = runs_wall + score_wall_total
    usable = CALL_LIMIT - FRESH_LIMIT
    return {
        "per_run": per_run,
        "cell_wall": cell_wall,
        "runs_wall": runs_wall,
        "score_wall": score_wall_total,
        "wall": wall,
        "calls": math.ceil(wall / usable),
        "disk": used / sample_runs * runs,
    }


def main(argv=None, test=None):
    p = argparse.ArgumentParser(prog="test_run.py", description="The looped meter's TEST: run once, resumably, and scored.", allow_abbrev=False)
    sub = p.add_subparsers(dest="cmd", required=True)
    sub.add_parser("build", help="build the release meter_bench (up to 14 minutes)", allow_abbrev=False)
    pl = sub.add_parser("plan", help="TEST's cells and runs, and its wall and disk from a timed sample", allow_abbrev=False)
    pl.add_argument("--looped", action="append", metavar="NAME=PATH", required=True)
    r = sub.add_parser("run", help="run TEST into DIR (resumable; once)", allow_abbrev=False)
    r.add_argument("--looped", action="append", metavar="NAME=PATH", required=True)
    r.add_argument("--out", required=True, metavar="DIR")
    r.add_argument("--restart", metavar="REASON", help="rerun the whole TEST on a rebuilt bench (the module docstring's rule)")
    s = sub.add_parser("score", help="score a DIR whose runs are complete and write its summary", allow_abbrev=False)
    s.add_argument("dir")
    a = p.parse_args(argv)
    try:
        test = test or Test()
        if a.cmd == "build":
            return test.build()
        if a.cmd == "plan":
            return test.plan(parse_looped(a.looped))
        if a.cmd == "run":
            return test.run(parse_looped(a.looped), a.out, restart=a.restart)
        return test.score(a.dir)
    except Failed as e:
        print(f"test_run.py: {e}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("test_run.py: interrupted", file=sys.stderr)
        return 130


if __name__ == "__main__":
    import signal

    def stopped(signum, _frame):
        raise Stopped(f"stopped by {signal.Signals(signum).name}")

    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, stopped)
    sys.exit(main())
