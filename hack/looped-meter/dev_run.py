#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The looped meter's DEV harness: the one way a weights file is scored
while its weights are written, on a budget of 20 scored runs.

    hack/looped-meter/dev_run.py build
    hack/looped-meter/dev_run.py data [--phase honest|hostile]
    hack/looped-meter/dev_run.py run <weights.json> --note "<what changed>"
                                     [--phase honest|hostile]
    hack/looped-meter/dev_run.py ledger

DEV is a fixed set of meter bench conditions (strims-sim's bench::meter, run
by the meter_bench example): seeds 1-8, transports tcp and chromium, buckets
off and cable, the have-off traffic mix, and the classes of a phase (honest,
the default: steady, halve, rise, compete, latency, route, loss, lte,
starlink, wifi, slow, churn, thin; hostile adds byzantine and byzclean).
The conditions are constants here, and no flag takes a seed, transport,
bucket or class. TEST (seeds 101-132, transports firefox and str0m, buckets
dsl and powerboost) is held out: another session runs it once, on the
weights the writer settles on, and nothing here reaches it. The budget
bounds how far the weights can be fitted to DEV's draws; their accuracy is
TEST's to say.

`build` builds the release meter_bench from this checkout's working tree
(up to 14 minutes) and prints its sha256. `data` and `run` build it too,
before anything else, but give that build 60 s, so a tree that needs a real
build is refused (nothing spent) until `build` has made it. A `run` after
`build` then ends inside 15 minutes: the build 60 s, the check 60 s, each
sweep 330 s, scoring 90 s (DEV's sweeps take about 90 s).

The record is the repository's, not a checkout's: every worktree and the
main checkout share one ledger and one budget, and `cargo clean`, `rm -rf
target` or a removed worktree can't erase it. It lives in the shared git
directory, $(git rev-parse --git-common-dir)/looped-meter/ (dev_run.py
refuses to run where git names none):

  ledger.jsonl one line per charged run: n, time (ISO, UTC, when charged),
               status (started, done or failed), reason (a failed run's),
               sha256 (the weights'), write_weights_sha256, note, phase,
               summary (its path), sweeps (the sweeps' directory), commit,
               bench_sha256, dirty, and once done or failed wall (seconds,
               the whole call) and disk (bytes of both <NN>/), and once done
               headline.
  .lock        held by build, data and run: one call at a time.
  <NN>/        `run` number NN's small files: weights.json (the weights, as
               scored), write_weights.py when one sat beside them,
               snapshot.json (their sha256s, the note, the phase, the
               commit, bench_sha256: the sha256 of the meter_bench binary
               the sweeps ran, and dirty: whether `git status --porcelain --
               crates hack/meterbench` listed anything, since the bench is
               built from the working tree and HEAD alone doesn't say what
               ran), score-main.txt and score-looped.txt (score.py's output
               over each sweep) and summary.json.

The bulky output, which a rerun makes again, stays in this checkout's
target/looped-meter/dev/:

  data/        `data`: the main-driven sweep of a phase's DEV conditions,
               read with --meters main,oracle --record --dump-tokens, each
               run's observations in node 0's log and its looped-meter
               tokens beside it (hack/looped-meter/tokens.py reads them;
               hack/meterbench/score.py scores the directory). Free to
               study. Made once: a call that finds every run whole (the
               bench's own test: its condition, its tokens, node 0's log
               closed by a truth line) runs nothing, and one that finds
               some missing runs the bench, which keeps the whole ones.
               data.json records the bench_sha256, commit and dirty of the
               build that made it (written before its sweep) and the
               sweep's wall and disk. A data/ whose data.json names another
               bench_sha256 than the current build's, or has none, is
               stale: `data` says so, removes it and makes it again. The
               binary decides; the commit is provenance.
  <NN>/        run NN's two sweeps, main/ and looped/.
  check-*/     the check's dry run while it runs, deleted unread when it
               ends and, if a killed call left one, by the next call.

Every child (cargo, meter_bench, score.py) runs without the harness's
STRIMS_* variables (the bench and the sims read STRIMS_SIM_* settings, such
as STRIMS_SIM_TICK_US, which would move DEV off its conditions), in a
process group of its own that the harness kills when it stops on an error,
a timeout, ^C, SIGTERM or SIGHUP, and, on Linux, with SIGKILL as its
parent-death signal, so a harness killed outright takes its bench with it.

`run` spends one of the 20 runs both phases share, and refuses once the
ledger holds 20. Before anything is spent it builds the bench (above) and
loads the weights through it in one DEV condition (steady, seed 1, tcp,
off; about 3 s, in a check-* directory deleted unread): a refusal there (a
schema mismatch, the FLOP cap, bad JSON) costs nothing and logs nothing.
Then it charges the run, appending its ledger line with status "started",
and sweeps the phase's conditions twice, without --record or --dump-tokens
and into fresh directories: main/ driven by main and looped/ driven by the
looped meter, each reading main, oracle and the looped meter
(`looped:weights`). It scores each with score.py (the sims' truth, --by
class), writes the summary, fills in the ledger line (status "done") and
prints the tables. A call that fails after the charge (a sweep that fails
or overruns, the bench rebuilt under it, a scoring or parsing error, ^C or
a signal) marks its line "failed" with the reason; one killed outright
leaves it "started", which `ledger` shows as unfinished. Either way the run
is spent and its files stay.

summary.json holds, per row (score.py's --by class row: a class, with
-cable past it for the cable bucket), in DEV order:
  tracking         the looped meter's and main's tracking columns (n, e10,
                   e50, e90, in25, low, high, drop, rise, over, under) in
                   the main-driven sweep, where both read the same traffic
  tracking_closed  the same in the looped-driven sweep
  loop             the closed-loop columns (n, lag50, lag99, late, ans99,
                   slow99, copies, oracle, probe) of the looped-driven
                   sweep (looped) and the main-driven one (main)
A drop or rise censored at the next step (score.py's '>N') is N with
drop_censored (rise_censored) true; a column score.py printed as '-' is
null. With the hostile phase, sensitivity holds score.py's byzantine
sensitivity per sweep and meter. The headline (the ledger's, and
summary.json's headline; reference is main's own), over its `rows`:
  e50   the median over rows of |e50|, the looped meter's main-driven
        tracking, over the e50_rows rows with readings
  in25  the share of rows whose in25 is at least 0.5; the rows without
        readings (rows less in25_rows) count as under
  lag99 the median over rows of the looped-driven lag99 over the
        main-driven one, over the lag99_rows rows where main's is a
        number. A row whose looped-driven lag99 is null there (no pushed
        unit reached a child; lag99_failures of them) is a failure, its
        ratio +inf (Infinity in the JSON when the median lands on one).
"""

import argparse
import ctypes
import fcntl
import hashlib
import json
import math
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
SCORE = REPO / "hack" / "meterbench" / "score.py"

BUDGET = 20
SEEDS = range(1, 9)
TRANSPORTS = ("tcp", "chromium")
BUCKETS = ("off", "cable")
HONEST = (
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
    "churn",
    "thin",
)
PHASES = {"honest": HONEST, "hostile": HONEST + ("byzantine", "byzclean")}
# The condition the weights are loaded in before a run is spent.
CHECK = ("steady", 1, "tcp", "off")
# Limits, seconds. Every command on the dev VM ends inside 15 minutes: the
# `build` command's build gets BUILD_LIMIT, and a `run` (FRESH_LIMIT for its
# build, CHECK_LIMIT, two SWEEP_LIMITs, SCORE_LIMIT) adds up to 14.5.
BUILD_LIMIT = 14 * 60
FRESH_LIMIT = 60
CHECK_LIMIT = 60
SWEEP_LIMIT = 330
SCORE_LIMIT = 90
# The snapshot's name, so the meter logs (and the bench names its driver
# directory) `looped:weights`, inside score.py's 16-character name column.
SNAPSHOT = "weights.json"
LOOPED = "looped:weights"

TRACK_COLS = ("n", "e10", "e50", "e90", "in25", "low", "high", "drop", "rise", "over", "under")
LOOP_COLS = ("n", "lag50", "lag99", "late", "ans99", "slow99", "copies", "oracle", "probe")


def threads():
    """The bench's threads: the VM's cores but two."""
    return max(1, (os.cpu_count() or 4) - 2)


def cell(cls, transport, bucket):
    """The bench's cell directory of a DEV condition (have off)."""
    c = f"{cls}-{transport}-state"
    return c if bucket == "off" else f"{c}-{bucket}"


def runs(phase):
    """Every DEV condition of `phase`: (cell, seed)."""
    return [(cell(c, t, b), s) for c in PHASES[phase] for t in TRANSPORTS for b in BUCKETS for s in SEEDS]


def rows(phase):
    """score.py's --by class rows of `phase`, in DEV order."""
    return [c if b == "off" else f"{c}-{b}" for c in PHASES[phase] for b in BUCKETS]


def sweep_args(out, phase, driver, meters, record=False, dump=False):
    """meter_bench's arguments for a sweep of `phase`'s DEV conditions."""
    args = [
        "sim",
        "--out",
        str(out),
        "--classes",
        ",".join(PHASES[phase]),
        "--seeds",
        f"{SEEDS[0]}-{SEEDS[-1]}",
        "--transports",
        ",".join(TRANSPORTS),
        "--have",
        "off",
        "--buckets",
        ",".join(BUCKETS),
        "--drivers",
        driver,
        "--meters",
        ",".join(meters),
        "--threads",
        str(threads()),
    ]
    if record:
        args.append("--record")
    if dump:
        args.append("--dump-tokens")
    return args


def check_args(out, weights):
    """meter_bench's arguments for loading `weights` in the CHECK condition."""
    cls, seed, transport, bucket = CHECK
    return [
        "sim",
        "--out",
        str(out),
        "--classes",
        cls,
        "--seeds",
        str(seed),
        "--transports",
        transport,
        "--have",
        "off",
        "--buckets",
        bucket,
        "--drivers",
        "main",
        "--meters",
        f"looped:{weights}",
        "--threads",
        "1",
    ]


def whole(run):
    """Whether the bench keeps the run dumped at `run`: its condition, its
    tokens, and node 0's log closed by a truth line (meter_bench's done)."""
    log = run / "node-0.jsonl"
    if not ((run / "condition.json").exists() and (run / "tokens.jsonl").exists() and log.exists()):
        return False
    with open(log, "rb") as f:
        f.seek(max(0, log.stat().st_size - 4096))
        tail = f.read().decode("utf-8", "replace").rstrip()
    return tail.rsplit("\n", 1)[-1].startswith('{"ev":"truth",')


def disk(path):
    """Bytes `path` takes on disk."""
    total = 0
    for d, _, files in os.walk(path):
        for name in files:
            try:
                total += os.lstat(os.path.join(d, name)).st_blocks * 512
            except OSError:
                pass
    return total


def size(n):
    for unit in ("B", "KB", "MB", "GB"):
        if n < 1024 or unit == "GB":
            return f"{n:.0f} {unit}" if unit == "B" else f"{n:.1f} {unit}"
        n /= 1024


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def read_json(path):
    try:
        return json.loads(Path(path).read_text())
    except (OSError, ValueError):
        return None


class Failed(Exception):
    """A call that stops, with its message."""


class Stopped(Failed):
    """A call stopped by SIGTERM or SIGHUP."""


# --- git -----------------------------------------------------------------


def git(repo, *args):
    """git's stdout in `repo`, or None when it fails."""
    try:
        out = subprocess.run(["git", *args], cwd=repo, capture_output=True, text=True)
    except OSError:
        return None
    return out.stdout if out.returncode == 0 else None


def state_root(repo=REPO):
    """looped-meter/ in `repo`'s shared git directory: the same for every
    worktree and the main checkout."""
    common = git(repo, "rev-parse", "--path-format=absolute", "--git-common-dir")
    if not (common and common.strip()):
        raise Failed(f"git names no common directory for {repo}: the DEV ledger lives there, so nothing runs without it")
    return Path(common.strip()).resolve() / "looped-meter"


def provenance(repo=REPO):
    """HEAD, and whether the working tree has changes under crates/ or
    hack/meterbench (what the bench is built from); None where git can't
    say."""
    head = git(repo, "rev-parse", "HEAD")
    status = git(repo, "status", "--porcelain", "--", "crates", "hack/meterbench")
    return {"commit": head.strip() if head else None, "dirty": bool(status.strip()) if status is not None else None}


# --- children ------------------------------------------------------------

PR_SET_PDEATHSIG = 1
# keyctl(2)'s number (x86-64's) and its command for a new session keyring.
KEYCTL, JOIN_SESSION_KEYRING = 250, 1
try:
    LIBC = ctypes.CDLL(None, use_errno=True) if sys.platform.startswith("linux") else None
except OSError:
    LIBC = None


def child_env():
    """The harness's environment without its STRIMS_* variables."""
    return {k: v for k, v in os.environ.items() if not k.startswith("STRIMS_")}


def tied(parent):
    """A preexec_fn: the child gets SIGKILL when `parent` (the harness)
    dies, and dies at once if it already has. Its session keyring is its own:
    the caller's would keep what one child leaves there for the next."""

    def setup():
        if LIBC is not None:
            LIBC.prctl(PR_SET_PDEATHSIG, signal.SIGKILL, 0, 0, 0)
            LIBC.syscall(KEYCTL, JOIN_SESSION_KEYRING, 0)
        if os.getppid() != parent:
            os.kill(os.getpid(), signal.SIGKILL)

    return setup


def spawn(cmd, cwd, env=None, **kw):
    """Starts `cmd` in a process group of its own, without STRIMS_*
    variables (or in `env`), tied to the harness."""
    env = child_env() if env is None else env
    return subprocess.Popen(cmd, cwd=cwd, env=env, start_new_session=True, preexec_fn=tied(os.getpid()), text=True, **kw)


def stop(p):
    """Kills `p`'s process group."""
    try:
        os.killpg(p.pid, signal.SIGKILL)
    except (ProcessLookupError, PermissionError):
        pass


def finish(p, limit):
    """Waits up to `limit` s for `p`: (its exit code, None past the limit;
    stdout; stderr). Past the limit, or on any exception (^C, a signal), it
    kills `p`'s group first."""
    try:
        out, err = p.communicate(timeout=limit)
        return p.returncode, out, err
    except subprocess.TimeoutExpired:
        stop(p)
        out, err = p.communicate()
        return None, out, err
    except BaseException:
        stop(p)
        p.wait()
        raise


# --- score.py's output -------------------------------------------------

# A column's value by its format in score.py: an int (n), a float to 0-3
# places (fmt), or a time to detect (fmt_t: '>N' censored); '-' is none.
# Fixed places keep a value that overflows its width apart from the next.
VALUE = {
    "i": r"\d+",
    "0": r"-?\d+",
    "1": r"-?\d+\.\d",
    "2": r"-?\d+\.\d\d",
    "3": r"-?\d+\.\d{3}",
    "t": r">\s*\d+|-?\d+\.\d",
}
TRACK_FMT = ("2", "2", "2", "2", "2", "2", "t", "t", "2", "2")
LOOP_FMT = ("0", "0", "3", "0", "0", "1", "1", "3")
HEADER = re.compile(r"^(meter|driver)\s+(class|cell)\s+n\b")
SENS = re.compile(r"^(\S+)\s+(\d+)\s+med\s+(-|-?\d+\.\d\d)\s+max\s+(-|-?\d+\.\d\d)\s*$")


def parse_values(text, kinds):
    """The values of a row's columns past n, one per kind."""
    out, at = [], 0
    for kind in kinds:
        m = re.compile(rf"\s*({VALUE[kind]}|-(?![\d.]))").match(text, at)
        if not m:
            raise ValueError(f"can't read {text[at:]!r}")
        at = m.end()
        v = m.group(1)
        if v == "-":
            out.append(None)
        elif v.startswith(">"):
            out.append((float(v[1:]), True))
        else:
            out.append(float(v))
    if text[at:].strip():
        raise ValueError(f"left over: {text[at:]!r}")
    return out


def parse_score(text):
    """score.py's output as {"tracking": {(meter, row): cols}, "loop":
    {(driver, row): cols}, "sensitivity": {meter: {n, med, max}}}."""
    out = {"tracking": {}, "loop": {}, "sensitivity": {}}
    table, n_end = None, None
    for line in text.splitlines():
        if line.startswith("tracking against"):
            table = "tracking"
            continue
        if line.startswith("closed loop"):
            table = "loop"
            continue
        if line.startswith("byzantine sensitivity"):
            table = "sensitivity"
            continue
        if not line.strip() or table is None:
            continue
        if table == "sensitivity":
            m = SENS.match(line)
            if not m:
                raise ValueError(f"can't read {line!r}")
            med, mx = (None if v == "-" else float(v) for v in m.group(3, 4))
            out["sensitivity"][m.group(1)] = {"n": int(m.group(2)), "med": med, "max": mx}
            continue
        h = HEADER.match(line)
        if h:
            n_end = h.end()
            continue
        if n_end is None:
            raise ValueError(f"a row before its header: {line!r}")
        # The name (16 wide) and the row, then n (4 wide, right-aligned).
        head = line[: n_end - 4]
        parts = head.split()
        name, row = parts if len(parts) == 2 else (head[:16].strip(), head[16:].strip())
        n = int(line[n_end - 4 : n_end])
        cols = TRACK_COLS if table == "tracking" else LOOP_COLS
        values = parse_values(line[n_end:], TRACK_FMT if table == "tracking" else LOOP_FMT)
        d = {"n": n}
        for col, v in zip(cols[1:], values):
            if isinstance(v, tuple):
                d[col], d[f"{col}_censored"] = v
            else:
                d[col] = v
                if col in ("drop", "rise"):
                    d[f"{col}_censored"] = False
        out[table][(name, row)] = d
    return out


# --- the summary -------------------------------------------------------


def median(xs):
    xs = sorted(x for x in xs if x is not None)
    if not xs:
        return None
    k = len(xs) // 2
    return xs[k] if len(xs) % 2 else (xs[k - 1] + xs[k]) / 2


def headline(summary, meter="looped"):
    """The headline of `meter`'s columns (the module's docstring)."""
    e50, good, read, ratios, failures = [], 0, 0, [], 0
    for r in summary["rows"]:
        t = r["tracking"].get(meter) or {}
        if t.get("e50") is not None:
            e50.append(abs(t["e50"]))
        if t.get("in25") is not None:
            read += 1
            good += t["in25"] >= 0.5
        lo = (r["loop"].get(meter) or {}).get("lag99")
        lm = (r["loop"].get("main") or {}).get("lag99")
        if not lm:
            continue
        if lo is None:
            failures += 1
            ratios.append(math.inf)
        else:
            ratios.append(lo / lm)
    n = len(summary["rows"])
    return {
        "rows": n,
        "e50": median(e50),
        "e50_rows": len(e50),
        "in25": good / n if n else None,
        "in25_rows": read,
        "lag99": median(ratios),
        "lag99_rows": len(ratios),
        "lag99_failures": failures,
    }


def summarize(phase, main_text, looped_text, meter=LOOPED):
    """The summary of a run from score.py's output over its main-driven
    sweep (`main_text`) and its looped-driven one (`looped_text`)."""
    by_main, by_looped = parse_score(main_text), parse_score(looped_text)
    out = []
    for row in rows(phase):
        out.append(
            {
                "row": row,
                "tracking": {
                    "looped": by_main["tracking"].get((meter, row)),
                    "main": by_main["tracking"].get(("main", row)),
                },
                "tracking_closed": {
                    "looped": by_looped["tracking"].get((meter, row)),
                    "main": by_looped["tracking"].get(("main", row)),
                },
                "loop": {
                    "looped": by_looped["loop"].get((meter, row)),
                    "main": by_main["loop"].get(("main", row)),
                },
            }
        )
    summary = {"phase": phase, "meter": meter, "rows": out}
    sens = {}
    for sweep, parsed in (("main_driven", by_main), ("looped_driven", by_looped)):
        s = parsed["sensitivity"]
        if s:
            sens[sweep] = {"looped": s.get(meter), "main": s.get("main")}
    if sens:
        summary["sensitivity"] = sens
    summary["headline"] = headline(summary)
    summary["reference"] = headline(summary, "main")
    return summary


def num(x, p=2, w=7):
    return f"{'-':>{w}}" if x is None else f"{x:{w}.{p}f}"


def compare(summary):
    """The looped meter beside main, per row: e50 and in25 in the
    main-driven sweep, lag99 and copies each driving."""
    lines = [
        "looped beside main (e50, in25: main-driven sweep; lag99, copies: each driving)",
        f"{'row':<16}{'e50':>8}{'main':>7}{'in25':>8}{'main':>7}{'lag99':>9}{'main':>8}{'copies':>8}{'main':>6}",
    ]
    for r in summary["rows"]:
        lt, mt = r["tracking"]["looped"] or {}, r["tracking"]["main"] or {}
        ll, ml = r["loop"]["looped"] or {}, r["loop"]["main"] or {}
        lines.append(
            f"{r['row']:<16}{num(lt.get('e50'), 2, 8)}{num(mt.get('e50'))}{num(lt.get('in25'), 2, 8)}"
            f"{num(mt.get('in25'))}{num(ll.get('lag99'), 0, 9)}{num(ml.get('lag99'), 0, 8)}"
            f"{num(ll.get('copies'), 1, 8)}{num(ml.get('copies'), 1, 6)}"
        )
    return "\n".join(lines)


def head_text(h):
    """The headline's three statistics, each with the rows it covers."""
    n = h["rows"]
    return [
        f"  |e50|      {num(h['e50'], 2, 6)}  over {h['e50_rows']} of {n} rows ({n - h['e50_rows']} without readings)",
        f"  in25>=0.5  {num(h['in25'], 2, 6)}  of {n} rows ({n - h['in25_rows']} without readings, counted under)",
        f"  lag99      {'x' + num(h['lag99'], 2, 0):>6}  over {h['lag99_rows']} rows, {h['lag99_failures']} failed"
        f" (no looped-driven lag99, +inf); {n - h['lag99_rows']} rows where main has none",
    ]


# --- the ledger --------------------------------------------------------


class Ledger:
    def __init__(self, path):
        self.path = Path(path)

    def entries(self):
        if not self.path.exists():
            return []
        out = []
        for line in self.path.read_text().splitlines():
            if line.strip():
                out.append(json.loads(line))
        return out

    def left(self):
        return max(0, BUDGET - len(self.entries()))

    def append(self, entry):
        with open(self.path, "a") as f:
            f.write(json.dumps(entry, sort_keys=True) + "\n")
            f.flush()
            os.fsync(f.fileno())

    def update(self, n, fields):
        """Fills `fields` into run `n`'s line, the file replaced whole."""
        entries = self.entries()
        for e in entries:
            if e.get("n") == n:
                e.update(fields)
        tmp = self.path.with_name(self.path.name + ".tmp")
        with open(tmp, "w") as f:
            for e in entries:
                f.write(json.dumps(e, sort_keys=True) + "\n")
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, self.path)
        d = os.open(self.path.parent, os.O_RDONLY)
        try:
            os.fsync(d)
        finally:
            os.close(d)


# --- the bench ---------------------------------------------------------


BUILD = ("cargo", "build", "--release", "-p", "strims-sim", "--example", "meter_bench", "--message-format=json-render-diagnostics")


def artifact(out):
    """The meter_bench a BUILD's messages, its stdout, name."""
    path = None
    for line in out.splitlines():
        m = json.loads(line)
        if m.get("reason") == "compiler-artifact" and m["target"]["name"] == "meter_bench" and m.get("executable"):
            path = m["executable"]
    if not path:
        raise Failed("the build named no meter_bench")
    return path


class Bench:
    """The release meter_bench, built once per call, and score.py."""

    def __init__(self, repo=REPO):
        self.repo = Path(repo)
        self.path = None

    def build(self, limit):
        """Builds meter_bench within `limit` s; its path."""
        if self.path:
            return self.path
        print("building meter_bench (release)", file=sys.stderr, flush=True)
        p = spawn(BUILD, self.repo, stdout=subprocess.PIPE)
        code, out, _ = finish(p, limit)
        if code is None:
            raise Failed(f"the build ran past {limit} s")
        if code:
            raise Failed("the build failed")
        self.path = artifact(out)
        return self.path

    def sha256(self):
        """The built binary's sha256."""
        with open(self.path, "rb") as f:
            return hashlib.file_digest(f, "sha256").hexdigest()

    def sim(self, args, limit):
        """Runs the built meter_bench with `args` for up to `limit` s: (ok,
        its stderr)."""
        if not self.path:
            raise Failed("meter_bench isn't built")
        p = spawn([self.path] + args, self.repo, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        code, _, err = finish(p, limit)
        if code is None:
            return False, (err or "") + f"\nran past {limit} s, stopped"
        return code == 0, err

    def score(self, roots, limit=SCORE_LIMIT):
        """score.py's output over each root (--by class, the sims' truth),
        run side by side, all within `limit` s."""
        deadline = time.monotonic() + limit
        procs, outs = [], []
        try:
            for r in roots:
                cmd = [sys.executable, str(SCORE), str(r), "--by", "class"]
                procs.append(spawn(cmd, self.repo, stdout=subprocess.PIPE, stderr=subprocess.PIPE))
            for r, p in zip(roots, procs):
                code, stdout, stderr = finish(p, max(0.0, deadline - time.monotonic()))
                if code is None:
                    raise Failed(f"score.py {r} ran past {limit} s")
                if code:
                    raise Failed(f"score.py {r}: {stderr.strip()}")
                outs.append(stdout)
        finally:
            for p in procs:
                if p.poll() is None:
                    stop(p)
                    p.wait()
        return outs


# --- the harness -------------------------------------------------------


class Dev:
    """The harness over `state` (the ledger's directory; the repository's
    by default) and `work` (the bulky output's; this checkout's)."""

    def __init__(self, state=None, work=None, bench=None, out=sys.stdout, repo=REPO):
        self.repo = Path(repo)
        self.state = Path(state) if state is not None else state_root(self.repo)
        self.work = Path(work) if work is not None else self.repo / "target" / "looped-meter" / "dev"
        self.bench = bench or Bench(self.repo)
        self.out = out
        self.ledger = Ledger(self.state / "ledger.jsonl")

    def say(self, *lines):
        for line in lines:
            print(line, file=self.out, flush=True)

    def budget(self):
        n = self.ledger.left()
        self.say(f"budget: {n} of {BUDGET} DEV runs left")
        return n

    def lock(self):
        self.state.mkdir(parents=True, exist_ok=True)
        f = open(self.state / ".lock", "w")
        try:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            f.close()
            raise Failed(f"another dev_run.py call holds {self.state / '.lock'}")
        return f

    def tidy(self):
        """Deletes, unread, any check a killed call left."""
        for d in self.work.glob("check-*"):
            shutil.rmtree(d, ignore_errors=True)

    def fresh(self):
        """The bench, built within FRESH_LIMIT, and its provenance:
        {bench_sha256, commit, dirty}."""
        try:
            self.bench.build(FRESH_LIMIT)
        except Failed as e:
            raise Failed(f"{e}; nothing is spent (`dev_run.py build` builds it, in up to {BUILD_LIMIT // 60} minutes)")
        return {"bench_sha256": self.bench.sha256(), **provenance(self.repo)}

    def build(self):
        """Builds the bench within BUILD_LIMIT."""
        with self.lock():
            self.budget()
            path = self.bench.build(BUILD_LIMIT)
            p = provenance(self.repo)
            dirty = " with changes under crates/ or hack/meterbench" if p["dirty"] else ""
            self.say(f"meter_bench: {path}", f"sha256 {self.bench.sha256()}, built from {p['commit']}{dirty}")
            return 0

    def data(self, phase="honest"):
        """Makes `phase`'s DEV data in data/ (the module's docstring)."""
        with self.lock():
            self.tidy()
            self.budget()
            key = self.fresh()
            data = self.work / "data"
            if data.exists():
                info = read_json(data / "data.json") or {}
                if info.get("bench_sha256") != key["bench_sha256"]:
                    made = (
                        f"meter_bench {info['bench_sha256'][:12]} (commit {info.get('commit')})"
                        if info.get("bench_sha256")
                        else "an unrecorded meter_bench"
                    )
                    self.say(
                        f"data: {data} is stale: made by {made}, not this build's {key['bench_sha256'][:12]}"
                        f" (commit {key['commit']}); removing it to make it again"
                    )
                    shutil.rmtree(data)
            todo = [r for r in runs(phase) if not whole(data / r[0] / f"s{r[1]}" / "main")]
            if not todo:
                self.say(
                    f"data: {phase} is complete in {data} ({len(runs(phase))} runs, {size(disk(data))};"
                    f" meter_bench {key['bench_sha256'][:12]})"
                )
                return 0
            self.say(f"data: {len(todo)} of {len(runs(phase))} {phase} runs to make in {data}")
            data.mkdir(parents=True, exist_ok=True)
            info = {**key, "phase": phase, "runs": len(todo), "wall": None, "disk": None}
            (data / "data.json").write_text(json.dumps(info, sort_keys=True) + "\n")
            start = time.monotonic()
            ok, err = self.bench.sim(sweep_args(data, phase, "main", ["main", "oracle"], record=True, dump=True), SWEEP_LIMIT)
            wall = time.monotonic() - start
            self.say(err.rstrip())
            if not ok:
                raise Failed(f"data: the sweep failed after {wall:.0f} s; a call again keeps its whole runs")
            info.update(wall=round(wall, 1), disk=disk(data))
            (data / "data.json").write_text(json.dumps(info, sort_keys=True) + "\n")
            self.say(f"data: {phase} complete: {len(todo)} runs in {wall:.0f} s, {size(info['disk'])} in {data}")
            return 0

    def run(self, weights, note, phase="honest"):
        """One scored DEV run of the weights at `weights` (the module's
        docstring). Returns the ledger entry."""
        with self.lock():
            self.tidy()
            left = self.budget()
            if left <= 0:
                raise Failed(f"the ledger holds {BUDGET} runs: the DEV budget is spent")
            if not note.strip():
                raise Failed("--note says what changed")
            weights = Path(weights).resolve()
            try:
                raw = weights.read_bytes()
            except OSError as e:
                raise Failed(f"{weights}: {e.strerror}")
            script = weights.parent / "write_weights.py"
            script_raw = script.read_bytes() if script.is_file() else None
            start = time.monotonic()
            key = self.fresh()
            walls = {"build": round(time.monotonic() - start, 1)}
            t = time.monotonic()
            self.check(raw)
            walls["check"] = round(time.monotonic() - t, 1)
            n = len(self.ledger.entries()) + 1
            nn, sweeps = self.state / f"{n:02d}", self.work / f"{n:02d}"
            for d in (nn, sweeps):
                if d.exists():
                    self.say(f"clearing {d}, a run the ledger doesn't hold")
                    shutil.rmtree(d)
            entry = {
                "n": n,
                "time": datetime.now(timezone.utc).isoformat(timespec="seconds"),
                "status": "started",
                "sha256": sha256(raw),
                "write_weights_sha256": sha256(script_raw) if script_raw is not None else None,
                "note": note,
                "phase": phase,
                "summary": str(nn / "summary.json"),
                "sweeps": str(sweeps),
                **key,
            }
            self.ledger.append(entry)
            self.say(f"run {n:02d} charged ({BUDGET - n} left after it)")
            try:
                return self.sweep(entry, nn, sweeps, weights, raw, script_raw, start, walls)
            except BaseException as e:
                if isinstance(e, KeyboardInterrupt):
                    reason = "interrupted"
                else:
                    reason = str(e) if isinstance(e, Failed) else f"{type(e).__name__}: {e}"
                done = {"wall": round(time.monotonic() - start, 1), "disk": disk(nn) + disk(sweeps)}
                self.ledger.update(n, {"status": "failed", "reason": reason, **done})
                if isinstance(e, Failed):
                    raise type(e)(f"{e}; run {n:02d} is spent, marked failed in the ledger") from None
                raise

    def sweep(self, entry, nn, sweeps, weights, raw, script_raw, start, walls):
        """A charged run's snapshot, sweeps, scores and summary."""
        n, phase = entry["n"], entry["phase"]
        nn.mkdir(parents=True)
        sweeps.mkdir(parents=True)
        snap = nn / SNAPSHOT
        snap.write_bytes(raw)
        if script_raw is not None:
            (nn / "write_weights.py").write_bytes(script_raw)
        snapshot = {
            "n": n,
            "weights": str(weights),
            **{k: entry[k] for k in ("note", "phase", "sha256", "write_weights_sha256", "commit", "bench_sha256", "dirty")},
        }
        (nn / "snapshot.json").write_text(json.dumps(snapshot, indent=1, sort_keys=True) + "\n")
        meters = ["main", "oracle", f"looped:{snap}"]
        for name, driver in (("main", "main"), ("looped", f"looped:{snap}")):
            if self.bench.sha256() != entry["bench_sha256"]:
                raise Failed("meter_bench was rebuilt during the run")
            t = time.monotonic()
            ok, err = self.bench.sim(sweep_args(sweeps / name, phase, driver, meters), SWEEP_LIMIT)
            walls[name] = round(time.monotonic() - t, 1)
            self.say(f"sweep {name}-driven: {walls[name]:.0f} s")
            if not ok:
                self.say(err.rstrip())
                raise Failed(f"the {name}-driven sweep failed")
        t = time.monotonic()
        main_text, looped_text = self.bench.score([sweeps / "main", sweeps / "looped"])
        walls["score"] = round(time.monotonic() - t, 1)
        (nn / "score-main.txt").write_text(main_text)
        (nn / "score-looped.txt").write_text(looped_text)
        try:
            summary = summarize(phase, main_text, looped_text)
        except ValueError as e:
            raise Failed(f"score.py's output didn't parse: {e}")
        summary.update({"n": n, "sha256": entry["sha256"], "note": entry["note"], "walls": walls, "sweeps": str(sweeps)})
        (nn / "summary.json").write_text(json.dumps(summary, indent=1, sort_keys=True) + "\n")
        wall = round(time.monotonic() - start, 1)
        done = {"status": "done", "wall": wall, "disk": disk(nn) + disk(sweeps), "headline": summary["headline"]}
        self.ledger.update(n, done)
        entry = {**entry, **done}
        self.say(
            "",
            f"== main-driven sweep ({sweeps / 'main'})",
            main_text.rstrip(),
            "",
            f"== looped-driven sweep ({sweeps / 'looped'})",
            looped_text.rstrip(),
            "",
            compare(summary),
            "",
            f"run {n:02d} ({phase}):",
            *head_text(summary["headline"]),
            "main for reference:",
            *head_text(summary["reference"]),
            f"wall {wall:.0f} s (build {walls['build']:.0f}, check {walls['check']:.0f}, main {walls['main']:.0f},"
            f" looped {walls['looped']:.0f}, score {walls['score']:.0f}); {size(entry['disk'])} in {nn} and {sweeps}",
        )
        self.budget()
        return entry

    def check(self, raw):
        """Loads the weights `raw` through the bench in the CHECK condition,
        in a directory deleted unread; raises Failed on a refusal."""
        self.work.mkdir(parents=True, exist_ok=True)
        check = Path(tempfile.mkdtemp(prefix="check-", dir=self.work))
        try:
            (check / SNAPSHOT).write_bytes(raw)
            ok, err = self.bench.sim(check_args(check / "out", check / SNAPSHOT), CHECK_LIMIT)
        finally:
            shutil.rmtree(check, ignore_errors=True)
        if not ok:
            # The bench's "failed <run dir>: <weights path>: <why>".
            at = f"{check / SNAPSHOT}: "
            why = [line.split(at, 1)[-1] for line in err.splitlines() if line.startswith("failed ")]
            raise Failed("the bench refused the weights (nothing spent, nothing logged):\n  " + "\n  ".join(why or err.strip().splitlines()[-1:]))

    def show_ledger(self):
        entries = self.ledger.entries()
        self.say(f"{'n':>2}  {'time':<25} {'phase':<8}{'status':<11}{'|e50|':>6}{'in25':>6}{'lag99':>7}{'fail':>5}  note")
        for e in entries:
            status = e.get("status", "done")
            h = e.get("headline") or {}
            line = (
                f"{e['n']:>2}  {e['time']:<25} {e.get('phase', '-'):<8}{'unfinished' if status == 'started' else status:<11}"
                f"{num(h.get('e50'), 2, 6)}{num(h.get('in25'), 2, 6)}{num(h.get('lag99'), 2, 7)}"
                f"{h['lag99_failures'] if 'lag99_failures' in h else '-':>5}  {e['note']}"
            )
            if e.get("reason"):
                line += f"  ({e['reason']})"
            self.say(line)
        self.say(
            "(|e50|: median over the rows with readings; in25: share of rows at 0.5 or more; lag99: looped over main,"
            " median over the rows where main has one; fail: of those, rows with no looped-driven lag99, each +inf;"
            " a run that is failed or unfinished is spent)"
        )
        self.budget()
        return 0


def main(argv=None, dev=None):
    p = argparse.ArgumentParser(
        prog="dev_run.py",
        description="The looped meter's DEV harness: DEV data, scored DEV runs on a budget of 20, the ledger.",
        allow_abbrev=False,
    )
    sub = p.add_subparsers(dest="cmd", required=True)
    sub.add_parser("build", help="build the release meter_bench (up to 14 minutes)", allow_abbrev=False)
    d = sub.add_parser("data", help="make the DEV data (once)", allow_abbrev=False)
    d.add_argument("--phase", choices=sorted(PHASES), default="honest")
    r = sub.add_parser("run", help="one scored DEV run of a weights file", allow_abbrev=False)
    r.add_argument("weights")
    r.add_argument("--note", required=True, help="what changed")
    r.add_argument("--phase", choices=sorted(PHASES), default="honest")
    sub.add_parser("ledger", help="print the ledger and the budget left", allow_abbrev=False)
    a = p.parse_args(argv)
    try:
        dev = dev or Dev()
        if a.cmd == "build":
            return dev.build()
        if a.cmd == "data":
            return dev.data(a.phase)
        if a.cmd == "run":
            dev.run(a.weights, a.note, a.phase)
            return 0
        return dev.show_ledger()
    except Failed as e:
        print(f"dev_run.py: {e}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("dev_run.py: interrupted", file=sys.stderr)
        return 130


def stopped(signum, _frame):
    raise Stopped(f"stopped by {signal.Signals(signum).name}")


if __name__ == "__main__":
    for s in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(s, stopped)
    sys.exit(main())
