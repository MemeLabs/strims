# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The upload meter's corpus: records the sims corpus_spec.py names (and the
supplement's, supplement_spec.py), keeps
what a meter's designer may read of each node, and hides the truth.
corpus.py is the command line. Meters are scored on it by scorer.py (command
line replay.py).

# The rules

- Whoever writes a meter may not read corpus_spec.py, supplement_spec.py,
  crates/strims-sim/tests/scenarios/meter_corpus.rs, nor the sim sources'
  scenario code (strims-sim's tests and its spec, arrivals, skew and sweep):
  they say which hosts have what, and the runs are the seeds'.
- Study the inputs, never score outside. What is under the inputs directory's
  study/ (DEV's runs) is free to read and to compute over. A meter's error
  against the truth comes from the scorer (replay.py) alone: the private directory (the
  truth, the salt, the id map, the raw captures, which hold main's readings,
  and the sims' logs and tables) is off limits to whoever writes a meter, and
  so are replay/ (the other splits' inputs) and a lake or corpus that holds
  these runs. It is the rule that protects: the files are the user's and
  anyone who looks can read them.
- No truth is printed, by any command or in any error. What a command says of
  a run is its id and counts, bytes, times and memory.
- Which runs there are is constants (corpus_spec.py); no flag takes a split,
  family, stack or seed.

# What a designer reads

    <inputs>/study/<run id>/<node id>.ppcap.zst            DEV's
    <inputs>/replay/<split>/<run id>/<node id>.ppcap.zst   the others'

A file is a node's meter inputs over one run (one file an incarnation): a zstd
stream of a meter capture holding the log's version and its records, and
nothing else. `strims_sim::meter_capture::read` reads the file as it is:
`MeterRecord`s, their live reading (`read`) left out and every budget's
measured `slots` 0. A candidate meter (`strims_ppspp::candidate_meter`, whose
docs say what each record means) takes their inputs in order, without any
swarm's budget or which meter drove (`input::Delivered`, which
`meter_capture::study` hands its writer), and is asked at each `Tick`; what its writer may read besides is in
the DESIGNER.md beside it. The live meters replay the records whole
(`MeterReplay`) and are read at each `Info`.
strims-sim's `meter_capture` module docs give the format. A crashed node's
file ends early.

Times are the file's own (`meter_capture::Rebase`): its first timed record is
within 100 ms after `EXTRACT_ORIGIN`, whenever its node started, and its
stamps count from there. Nothing relates the times of two files.

A run's id and a node's are HMACs of their names by the corpus's salt: no
name, path or line under the inputs says a test, seed, family, host or rate.
What the records carry still does what inputs do (a stream's rate, how many
peers, when they came). A split's files are written once all of its runs are
in, in the ids' order and of one time, so that neither their inodes' order
nor their times are the sims'. Nodes of a run share its directory: their
errors are correlated.

The supplement (supplement_spec.py) is a corpus of its own beside this one:
its private directory is supplement/ in this one's, its inputs
target/meter-corpus-supplement/, with a salt, binaries, pinned spec, refusal
limits and published splits of its own. What is said of DEV's inputs holds for
its study/ too.

The candidate-driven set (driven_spec.py) is another: driven/ in this one's
private directory, its inputs target/meter-corpus-driven/, of the one split
`driven`, under replay/: no one who writes a meter reads it. Its binaries are
built at a commit (`corpus.py --driven build --commit SHA`) whose sim has the
driving meter, by a checkout whose hack/meter-corpus is clean (`record`
refuses them otherwise, as a dirty build), and its link figures are made by
its own sim, which writes them.

# The private directory

`$(git rev-parse --path-format=absolute --git-common-dir)/meter-corpus/`,
mode 0700, one for every checkout:

    salt             the ids' salt
    meta.json        the spec's sha, the binaries' sha256s, the commit
    map.json         by run id: its name, split, family, stack, bucket, seed,
                     exp, settings, whether it draws held-out rates or is a
                     variant; by node id: its run, host and incarnation
    bin/             the sim and meter_bench the corpus is recorded with
    truth/<split>/<run id>.json
    raw/<split>/<run id>/  the captures as the sim wrote them and their
                     manifest (meter-nodes.jsonl), zstd
    done/<run id>.json     a recorded or refused run
    failed/<run id>.log    a refused run's log; it stays refused
    link/, link-<split>.json    the link figures (below)
    attempts/        of runs that failed and may pass yet: <run id>.json, why
                     each attempt failed, and the attempts' logs
    manifest-<split>.json  once a split is whole: each run's files' sha256s
                     and its truth's
    work/, staged/   of runs under way and splits not yet whole
    score/           the scorer's (scorer.py)
    supplement/      the supplement's private directory
    driven/          the candidate-driven set's
    pilot/           the pilot's

A run's truth is `{"competing": [...], "nodes": {<node id>: {...}}}`, a node's
`host`, `incarnation`, `role` (over its file), `crashed`, `t0_ns` (where its
file's clock stands when the first swarm starts, the sim's `t_ms` 0: a record
at `at` is at `t_ms = (at - t0_ns) / 1e6`), `first_ms` and `last_ms` (its
records' first and last times so: a scorer takes its warm-up from these),
`competing` (its host's other apps' uploads, [start, stop] ms: its truth then
is what they left) and `rows`, `[t_ms, avail_bps, capacity_bps,
budget_capacity_bps, rate_bps, bytes_written]` of the sim's `meter_samples` of
its host within its incarnation, a crashed one's to `last_ms` (null where the
sim has none). `avail_bps` is what the link could carry for the node, less what
the other apps' uploads at its host took, and `rate_bps` the bytes the node was
writing. `capacity_bps` and `budget_capacity_bps` are the live meter's, so
main's only where the run's exp is push-read.

# The link figures

A meter's target is the link's capacity, whatever else shares it, not what
another upload left. That is `avail_bps` at every host but one with competing
uploads, whose truth holds the leftover alone. `link` adds the figure there,
changing nothing recorded, of each recorded run with competing uploads:

    link/<split>/<run id>.json   {<node id>: [link_bps, ...]}, of each node whose
                     host has competing uploads, a figure a row of its truth
    link-<split>.json    once all of a split's are in: by run, its file's sha256

The run is simulated again with a sim that writes the figure
(STRIMS_SIM_CORPUS_LINK; `corpus.py link-build`, into link/bin of the corpus's
private directory, which the supplement's uses too), its inputs extracted by the
recording's own `meter_bench`: they must be the recorded files bit for bit and
its truth, made anew, the recorded one, or nothing is kept of it. So the figures
are of the recorded runs, whatever commit the sim is of. They are truth as much
as truth/ is: private, never printed, and pinned by the ledger (scorer.py). A
split's are published whole, and stay.

# Recording

`record` refuses binaries built from a dirty checkout, and ones of a commit
without REQUIRED_COMMIT (before it honest peers' input was rejected after a
stalled link, which fails runs for a fault of the protocol's), before the
first run pins the corpus to them.

A run is one sim: it exits 0 and its capture's manifest says the row's check
passed (a job's failed check exits 0), then `meter_bench capture` (each file
replayed to the node's readings bit for bit) and `meter_bench extract` (the
inputs alone give them too), its truth from `meter_samples`, and the sim's raw
tables, which hold the truth, deleted.

A run is refused, for good, when its sim ran to its end and failed: its check
or an invariant (a manifest's failure, or the test's panic, exit 101); and in
a set with a driving meter (the driven set's), when `meter_bench capture`
counts no reading of that meter or one of another at any node. Its log is
kept and it is counted and left out. Everything else is a failed
attempt, which a later call makes again: a sim a signal killed or past
RUN_LIMIT, one out of memory or disk, a failed replay or extraction. A call
goes on past them (STOP_AFTER of them end it: something is wrong with the
machine); a run that failed MAX_ATTEMPTS times is stuck, tried no more, and
`corpus.py retry` clears its attempts or `abandon` refuses it. A split isn't
published while more than MAX_REFUSED of it, or MAX_REFUSED_FAMILY of a family
of it, is refused: what is refused isn't a random sample.

A call stops starting runs at CALL_LIMIT and publishing at PUBLISH_BY, and a
run has RUN_LIMIT in all, so that a call ends within 15 minutes; it exits 3:
call it again. Sims run in process groups of their own, which die with the
call; they hold its lock while they live, so that a killed call's leftovers
refuse the next. The binaries are pinned at the corpus's first run.
"""

import csv
import fcntl
import hashlib
import hmac
import io
import json
import os
import re
import secrets
import shutil
import signal
import stat
import subprocess
import threading
import time
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from pathlib import Path

TEST = "meter_corpus::meter_corpus"
# The test's name in the capture's path (sweep_n's).
SWEEP = "meter_corpus"
CALL_LIMIT = 8 * 60
PUBLISH_BY = 5 * 60
RUN_LIMIT = 6 * 60
FREE_GB = 60
MAX_ATTEMPTS = 3
STOP_AFTER = 8
MAX_REFUSED = 0.02
MAX_REFUSED_FAMILY = 0.10
# The commit the binaries' must hold: honest peers' STREAM_OPENs and reports
# aren't counted as rejected input after a stalled link.
REQUIRED_COMMIT = "63f231ff82d3a81f15360d5db69b904915df9786"
REPO = Path(__file__).resolve().parents[2]
# strims-sim's meter_capture::EXTRACT_GRID, ns.
GRID_NS = 100_000_000
# What says a sim failed for want of the machine's memory, disk or processes,
# which another attempt may have.
OUT_OF = re.compile(r"No space left|os error (?:11|12|24|28|122)\b|Cannot allocate memory|memory allocation of "
                    r"|Too many open files|Resource temporarily unavailable|failed to spawn thread")
# Every published file's and directory's times.
STAMP = 1_700_000_000
RUN_ID = re.compile(r"r[0-9a-f]{16}\Z")
NODE_FILE = re.compile(r"n[0-9a-f]{16}\.ppcap\.zst\Z")
BINARIES = ("sim", "meter_bench")
# `meter_bench capture`'s counts of a file's readings by the meter that
# answered them, which follow the node's picks.
METERS = ("main", "uplink", "carried")


class Failed(Exception):
    pass


class Attempt(Exception):
    """A run that may pass another time; its text holds no value."""


class Refused(Exception):
    """A run refused for good; its text holds no value."""


def sha256(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def write(path, data, mode=0o600):
    """Puts `data` at `path` whole."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.{os.getpid()}.{threading.get_ident()}")
    tmp.write_bytes(data if isinstance(data, bytes) else data.encode())
    os.chmod(tmp, mode)
    os.replace(tmp, path)


def dumps(o):
    return json.dumps(o, separators=(",", ":"), sort_keys=True) + "\n"


def read_json(path):
    return json.loads(Path(path).read_text())


def split_dir(split):
    return Path("study") if split == "dev" else Path("replay") / split


def name_id(salt, prefix, name):
    """A run's or a node's id: an HMAC of its name by a corpus's salt."""
    return prefix + hmac.new(salt, name.encode(), "sha256").hexdigest()[:16]


def recorded_walls(private, names):
    """{name: its sim's wall, s} of the runs named `names` that the corpus
    in `private` has done (recorded or refused) with a wall. Times alone:
    nothing else of a done marker is read."""
    try:
        salt = (Path(private) / "salt").read_bytes()
    except OSError:
        return {}
    out = {}
    for name in names:
        try:
            wall = read_json(Path(private) / "done" / f"{name_id(salt, 'r', name)}.json")["wall"]
        except (OSError, ValueError, KeyError, TypeError):
            continue
        if type(wall) in (int, float) and wall > 0:
            out[name] = float(wall)
    return out


class Corpus:
    """The corpus of `runs` (corpus_spec.Run), its private directory
    `private` and its inputs under `inputs`."""

    def __init__(self, private, inputs, runs, spec_sha, say=print, strict=True, max_refused=MAX_REFUSED,
                 max_refused_family=MAX_REFUSED_FAMILY, required=REQUIRED_COMMIT, repo=REPO, meter=None):
        """`strict`, as a corpus is: it takes binaries of a clean checkout of
        `repo` that holds `required` alone. A pilot isn't. `meter`, one of
        METERS, is the one every node of a recorded run must have had."""
        self.private, self.inputs = Path(private), Path(inputs)
        self.runs, self.spec_sha, self.say = list(runs), spec_sha, say
        self.strict, self.max_refused, self.max_refused_family = strict, max_refused, max_refused_family
        self.required, self.repo, self.meter = required, repo, meter
        self.lock_file = None
        self.children, self.stopping, self.mutex = set(), False, threading.Lock()
        if self.inputs.resolve().is_relative_to(self.private.resolve()):
            raise Failed("the inputs can't lie in the private directory")
        if self.private.resolve().is_relative_to(self.inputs.resolve()):
            raise Failed("the private directory can't lie among the inputs")

    # --- the private directory ---------------------------------------------

    def open(self):
        """Makes the private directory and its salt, or takes them, and its
        one lock."""
        self.private.mkdir(parents=True, exist_ok=True, mode=0o700)
        if stat.S_IMODE(self.private.stat().st_mode) != 0o700:
            os.chmod(self.private, 0o700)
        self.lock_file = open(self.private / ".lock", "a")
        try:
            fcntl.flock(self.lock_file, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            self.close()
            raise Failed("another call is at work on this corpus, or a sim a killed one left") from None
        salt = self.private / "salt"
        if not salt.exists():
            write(salt, secrets.token_bytes(32), 0o400)
        self.salt = salt.read_bytes()
        if len(self.salt) != 32:
            raise Failed("the salt isn't whole")
        self.by_id = {self.run_id(r): r for r in self.runs}
        if len(self.by_id) != len(self.runs):
            raise Failed("two runs have an id")

    def close(self):
        if self.lock_file:
            self.lock_file.close()
            self.lock_file = None

    def name_id(self, prefix, name):
        return name_id(self.salt, prefix, name)

    def run_id(self, run):
        return self.name_id("r", run.name)

    def node_id(self, run, host, incarnation):
        return self.name_id("n", f"{run.name}/{host}/{incarnation}")

    def check_tools(self, tools):
        """Refuses binaries a corpus can't be recorded with."""
        if not self.strict:
            return
        if tools.get("dirty") is not False or not tools.get("commit"):
            raise Failed("these binaries weren't built from a clean checkout: commit, then build them again")
        if git(self.repo, "merge-base", "--is-ancestor", self.required, tools["commit"]) is None:
            raise Failed(f"these binaries' commit {tools['commit']} doesn't hold {self.required}: nothing is "
                         "recorded with them")

    def pin(self, tools):
        """Takes `tools` as the corpus's, or refuses them if another's."""
        meta = {"spec_sha": self.spec_sha, **{n: sha256(tools[n]) for n in BINARIES}}
        path = self.private / "meta.json"
        if path.exists():
            kept = read_json(path)
            other = [k for k, v in meta.items() if kept.get(k) != v]
            if other:
                raise Failed(f"this corpus was recorded with another {', '.join(other)}: it takes its own alone, "
                             "or a new private directory")
        else:
            write(path, dumps({**meta, "commit": tools.get("commit"), "dirty": tools.get("dirty")}))

    def done(self, rid):
        path = self.private / "done" / f"{rid}.json"
        return read_json(path) if path.exists() else None

    # --- processes -----------------------------------------------------------

    def child(self, argv, limit, **popen):
        """Runs `argv` for `limit` seconds at most, in a process group of its
        own that holds the lock while any of it lives. Returns (exit status,
        negative by a signal, None past the limit; its rusage)."""
        # `timeout` ends what a killed call leaves.
        argv = ["timeout", "--signal=KILL", str(int(limit) + 60), "nice", *map(str, argv)]
        late = threading.Event()
        with self.mutex:
            if self.stopping:
                raise Attempt("the call stopped")
            held = (self.lock_file.fileno(),) if self.lock_file else ()
            p = subprocess.Popen(argv, start_new_session=True, pass_fds=held, **popen)
            self.children.add(p.pid)

        def end():
            late.set()
            kill_group(p.pid)

        timer = threading.Timer(limit, end)
        timer.start()
        try:
            _, raw, usage = os.wait4(p.pid, 0)
        finally:
            timer.cancel()
            # Whatever of the group outlived its leader.
            kill_group(p.pid)
            with self.mutex:
                self.children.discard(p.pid)
        p.returncode = os.waitstatus_to_exitcode(raw)
        return None if late.is_set() else p.returncode, usage

    def stop(self):
        """Kills every child, and starts no more."""
        with self.mutex:
            self.stopping = True
            for pid in self.children:
                kill_group(pid)

    # --- recording ----------------------------------------------------------

    def record(self, tools, jobs, limit=CALL_LIMIT, run_limit=RUN_LIMIT, free_gb=FREE_GB, publish_by=PUBLISH_BY):
        """Records what it can in `limit` seconds, then publishes the splits
        that are whole. Returns whether everything is done."""
        began = time.monotonic()
        self.stopping = False
        self.check_tools(tools)
        self.pin(tools)

        def full():
            return shutil.disk_usage(self.private).free < free_gb * 1e9

        if full():
            raise Failed(f"recording needs {free_gb} GB free")
        self.write_map()
        self.check_refusals()
        # Fewest attempts first, else in the ids' order, which says nothing
        # of the runs'.
        tried = {rid: len(self.attempts(rid)) for rid in self.by_id}
        todo = sorted((rid for rid in self.by_id if self.done(rid) is None and tried[rid] < MAX_ATTEMPTS),
                      key=lambda rid: (tried[rid], rid))
        new, failed, running = [], [], set()
        # check_refusals passed: it changes with a refused run alone.
        blocked = False
        with ThreadPoolExecutor(jobs) as pool:
            try:
                queue = iter(todo)
                while True:
                    while (len(running) < jobs and len(failed) < STOP_AFTER and time.monotonic() - began < limit
                           and not full() and not blocked):
                        rid = next(queue, None)
                        if rid is None:
                            break
                        running.add(pool.submit(self.record_run, rid, tools, run_limit))
                    if not running:
                        break
                    finished, running = wait(running, return_when=FIRST_COMPLETED)
                    for f in finished:
                        rid, marker, why = f.result()
                        if why is None:
                            new.append(marker)
                            blocked = blocked or ("refused" in marker and bool(self.over()))
                        else:
                            failed.append(f"{rid}: {why}")
            finally:
                # Anything raised here, a signal's exit too, ends the sims.
                if running:
                    self.stop()
        left = [rid for rid in self.by_id if self.done(rid) is None]
        stuck = sum(len(self.attempts(rid)) >= MAX_ATTEMPTS for rid in left)
        refused = [d for d in new if "refused" in d]
        self.say(f"recorded {len(new) - len(refused)}, refused {len(refused)}, failed attempts {len(failed)}, "
                 f"left {len(left)}, {stuck} of them stuck, in {time.monotonic() - began:.0f} s")
        for line in self.refusals():
            self.say(f"  {line}")
        for line in failed[:STOP_AFTER]:
            self.say(f"  failed, {line}")
        self.check_refusals()
        if len(failed) >= STOP_AFTER:
            raise Failed(f"{len(failed)} attempts failed in one call: look at the machine and attempts/")
        whole = self.publish_whole(began + publish_by)
        if left and stuck == len(left):
            raise Failed(f"{stuck} runs failed {MAX_ATTEMPTS} times: see attempts/, then `corpus.py retry` or "
                         "`abandon`")
        return not left and whole

    def attempts(self, rid):
        path = self.private / "attempts" / f"{rid}.json"
        return read_json(path) if path.exists() else []

    def stuck(self):
        return [rid for rid in sorted(self.by_id)
                if self.done(rid) is None and len(self.attempts(rid)) >= MAX_ATTEMPTS]

    def retry(self):
        """Forgets the stuck runs' attempts."""
        ids = self.stuck()
        for rid in ids:
            (self.private / "attempts" / f"{rid}.json").unlink()
        self.say(f"{len(ids)} stuck runs are to be tried again")

    def abandon(self):
        """Refuses the stuck runs."""
        ids = self.stuck()
        for rid in ids:
            marker = {"refused": f"abandoned, {self.attempts(rid)[-1]}", "wall": 0, "rss_kb": 0}
            write(self.private / "done" / f"{rid}.json", dumps(marker))
        self.say(f"{len(ids)} stuck runs are refused")

    def record_run(self, rid, tools, run_limit):
        """(rid, its done marker or None, why the attempt failed or None)."""
        work = self.private / "work" / rid
        try:
            marker = self.attempt(rid, tools, work, run_limit)
        except Exception as e:  # any: a run that can't be recorded mustn't end every call
            if self.stopping:
                return rid, None, "the call stopped"
            why = str(e) if isinstance(e, (Attempt, Failed)) else type(e).__name__
            why = why.removeprefix(f"{rid}: ")
            kept = self.attempts(rid)
            log = work / "log"
            to = self.private / "attempts" / f"{rid}.{len(kept) + 1}.log"
            to.parent.mkdir(exist_ok=True)
            if log.exists():
                os.replace(log, to)
            write(self.private / "attempts" / f"{rid}.json", dumps([*kept, why]))
            shutil.rmtree(work, ignore_errors=True)
            return rid, None, why
        return rid, marker, None

    def attempt(self, rid, tools, work, run_limit):
        run = self.by_id[rid]
        shutil.rmtree(work, ignore_errors=True)
        work.mkdir(parents=True)
        log = work / "log"
        deadline = time.monotonic() + run_limit
        status, wall, rss = self.sim(run, tools["sim"], work, log, run_limit)
        if status is None:
            raise Attempt("the sim ran past its limit")
        if status < 0:
            raise Attempt(f"signal {-status} killed the sim")
        if status not in (0, 101):
            raise Attempt(f"the sim exited {status}")
        text = log.read_text(errors="replace")
        # A job's failed check exits 0: the capture's manifest says it.
        failure = run_failure(work / "meter" / SWEEP / f"seed-{run.seed}") if status == 0 else text
        if status == 0 and failure is False:
            raise Attempt("the sim wrote no manifest")
        refused = None
        if failure is not None:
            if OUT_OF.search(failure):
                raise Attempt("the sim was out of memory, disk or processes")
            refused = refusal(failure)
        else:
            try:
                marker = {**self.keep(run, rid, tools["meter_bench"], work, text, deadline), "wall": wall,
                          "rss_kb": rss}
            except Refused as e:
                refused = str(e)
        if refused is not None:
            kept = self.private / "failed" / f"{rid}.log"
            kept.parent.mkdir(exist_ok=True)
            os.replace(log, kept)
            marker = {"refused": refused, "wall": wall, "rss_kb": rss}
        write(self.private / "done" / f"{rid}.json", dumps(marker))
        shutil.rmtree(work)
        return marker

    def sim(self, run, binary, work, log, run_limit, more=None):
        """Runs `run`'s sim in `work`, with the settings `more` besides: (exit
        status, or None past the limit, wall seconds, peak resident KiB)."""
        env = clean_env()
        settings = dict(run.env)
        if "CAL_TOPOLOGY" in settings:
            topology = work / "topology"
            topology.write_text(settings["CAL_TOPOLOGY"])
            settings["CAL_TOPOLOGY"] = str(topology)
        settings.update({"SEED": str(run.seed), "EXP": run.exp, "METER_CAPTURE": str(work / "meter"),
                         "OUT": str(work / "tables"), **(more or {})})
        env.update({f"STRIMS_SIM_{k}": v for k, v in settings.items()})
        began = time.monotonic()
        with open(log, "wb") as out:
            status, usage = self.child([binary, TEST, "--exact", "--include-ignored", "--nocapture"], run_limit,
                                       cwd=work, env=env, stdout=out, stderr=subprocess.STDOUT)
        return status, round(time.monotonic() - began, 2), usage.ru_maxrss

    def tool(self, argv, work, deadline, what):
        """The JSON lines of a meter_bench command, which must succeed within
        the run's time. Its output holds no truth: captures have none."""
        out, err = work / "tool.out", work / "tool.err"
        with open(out, "wb") as o, open(err, "wb") as e:
            status, _ = self.child(argv, max(1, deadline - time.monotonic()), stdout=o, stderr=e)
        if status is None:
            raise Attempt(f"{what} ran past the run's limit")
        if status:
            raise Attempt(f"{what} failed ({status}): {err.read_text(errors='replace').strip()[-300:]}")
        return [json.loads(x) for x in out.read_text().splitlines()]

    def keep(self, run, rid, bench, work, log, deadline):
        """Checks a passed run's captures and keeps its raw captures, inputs
        and truth. Returns its done marker."""
        captures = work / "meter" / SWEEP / f"seed-{run.seed}"
        checked = self.tool([bench, "capture", captures], work, deadline, "meter_bench capture")
        roles = {Path(x["file"]).name: x["role"] for x in checked[:-1] if "file" in x}
        summary = checked[-1] if checked else {}
        if summary.get("failed") != 0 or summary.get("mismatches") != 0 or len(roles) != summary.get("files"):
            raise Failed(f"{rid}: meter_bench capture didn't pass every file")
        if self.meter is not None:
            files = [x for x in checked[:-1] if "file" in x]
            others = [m for m in METERS if m != self.meter]
            if (any(x.get(m) != 0 for x in files for m in others)
                    or not sum(x.get(self.meter) or 0 for x in files)):
                raise Refused(f"not of the {self.meter} meter alone")
        extracted = self.tool([bench, "extract", captures, work / "inputs"], work, deadline, "meter_bench extract")
        if sorted(x["file"] for x in extracted) != sorted(roles) or not extracted:
            raise Failed(f"{rid}: not an extraction of every file")
        if len({x["t0_ns"] % GRID_NS for x in extracted}) != 1:
            raise Failed(f"{rid}: its hosts' clocks aren't off by whole grids, which its files would tell")
        competing = competing_of(log, rid)
        truth = self.truth(run, rid, extracted, roles, competing, meter_samples(work / "tables", rid))

        staged = self.private / "staged" / run.split / rid
        shutil.rmtree(staged, ignore_errors=True)
        staged.mkdir(parents=True)
        files = {}
        for x in extracted:
            nid = self.node_id(run, x["host"], x["incarnation"])
            to = staged / f"{nid}.ppcap.zst"
            os.replace(work / "inputs" / f"{x['file']}.zst", to)
            files[nid] = sha256(to)
        raw = self.private / "raw" / run.split / rid
        shutil.rmtree(raw, ignore_errors=True)
        raw.mkdir(parents=True)
        sources = sorted(p for p in captures.iterdir())
        for p in sources:
            pack(p, raw / f"{p.name}.zst", rid, max(1, deadline - time.monotonic()))
        write(self.private / "truth" / run.split / f"{rid}.json", dumps(truth))
        return {
            "files": files,
            "truth": sha256(self.private / "truth" / run.split / f"{rid}.json"),
            "records": sum(x["records"] for x in extracted),
            "readings": sum(x["readings"] for x in extracted),
            "raw_bytes": sum(p.stat().st_size for p in sources),
            "raw_zst_bytes": sum(p.stat().st_size for p in raw.iterdir()),
            "inputs_bytes": sum(p.stat().st_size for p in staged.iterdir()),
        }

    def truth(self, run, rid, extracted, roles, competing, samples):
        """A run's truth, its nodes' rows those of `samples` ({host: rows, each
        led by its t_ms, in time order}) within each one's incarnation."""
        nodes = {}
        by_host = {}
        for x in extracted:
            by_host.setdefault(x["host"], []).append(x)
        for host, files in by_host.items():
            files.sort(key=lambda x: x["incarnation"])
            # The sim's `t_ms` 0 on the file's clock, and its times as `t_ms`.
            t0s = [x["t0_ns"] - (x["shift_ns"] or 0) for x in files]
            ms = [None if x["first_ns"] is None else (x["first_ns"] - t0) / 1e6 for x, t0 in zip(files, t0s)]
            for k, (x, t0) in enumerate(zip(files, t0s)):
                first = ms[k]
                last = None if x["last_ns"] is None else (x["last_ns"] - t0) / 1e6
                later = [t for t in ms[k + 1:] if t is not None]
                until = later[0] if later else float("inf")
                # A crashed node took no input past its last.
                end = last if x["crashed"] and last is not None else float("inf")
                nodes[self.node_id(run, host, x["incarnation"])] = {
                    "host": host,
                    "incarnation": x["incarnation"],
                    "role": roles[x["file"]],
                    "crashed": x["crashed"],
                    "t0_ns": t0,
                    "first_ms": first,
                    "last_ms": last,
                    "competing": competing.get(host, []),
                    "rows": [] if first is None else
                    [r for r in samples.get(host, []) if first <= r[0] < until and r[0] <= end],
                }
        return {"competing": sorted(competing), "nodes": nodes}

    # --- the link figures ----------------------------------------------------

    def link(self, sim, jobs, limit=CALL_LIMIT, run_limit=RUN_LIMIT):
        """Adds what it can of the link figures in `limit` seconds with the
        sim binary `sim` (the module docs), then publishes the splits whose
        figures are whole. Returns whether all are."""
        began = time.monotonic()
        self.stopping = False
        meta = read_json(self.private / "meta.json") if (self.private / "meta.json").exists() else None
        bench = self.private / "bin" / "meter_bench"
        if meta is None or meta["spec_sha"] != self.spec_sha:
            raise Failed("there is no corpus of this spec's runs here")
        if sha256(bench) != meta["meter_bench"]:
            raise Failed("the recording's meter_bench isn't the one pinned")
        wanted = {}
        for split in self.splits():
            path = self.private / f"manifest-{split}.json"
            if not path.exists():
                raise Failed(f"{split} isn't published: `corpus.py record` comes first")
            for rid, entry in read_json(path).items():
                if self.recorded_truth(split, rid, entry)["competing"]:
                    wanted[rid] = (split, entry)

        def figures(rid):
            return self.private / "link" / wanted[rid][0] / f"{rid}.json"

        todo = [rid for rid in sorted(wanted) if not figures(rid).exists()]
        failed, running, new = [], set(), 0
        with ThreadPoolExecutor(jobs) as pool:
            try:
                queue = iter(todo)
                while True:
                    while len(running) < jobs and len(failed) < STOP_AFTER and time.monotonic() - began < limit:
                        rid = next(queue, None)
                        if rid is None:
                            break
                        running.add(pool.submit(self.link_run, rid, *wanted[rid], sim, bench, run_limit))
                    if not running:
                        break
                    finished, running = wait(running, return_when=FIRST_COMPLETED)
                    for f in finished:
                        rid, why = f.result()
                        if why is None:
                            new += 1
                        else:
                            failed.append(f"{rid}: {why}")
            finally:
                if running:
                    self.stop()
        left = sum(not figures(rid).exists() for rid in wanted)
        self.say(f"link figures: {new} added, {len(failed)} failed, {left} of {len(wanted)} runs with competing "
                 f"uploads left, in {time.monotonic() - began:.0f} s")
        for line in failed[:STOP_AFTER]:
            self.say(f"  failed, {line}")
        for split in self.splits():
            ids = sorted(rid for rid, (s, _) in wanted.items() if s == split)
            if not all(figures(rid).exists() for rid in ids):
                continue
            manifest = self.private / f"link-{split}.json"
            got = {rid: sha256(figures(rid)) for rid in ids}
            if not manifest.exists():
                write(manifest, dumps(got))
                self.say(f"published {split}'s link figures: {len(got)} runs")
            elif read_json(manifest) != got:
                raise Failed(f"{split}'s link figures aren't its link manifest's")
        if failed:
            raise Failed(f"{len(failed)} runs' link figures failed (their logs are in link/failed/)")
        return not left

    def recorded_truth(self, split, rid, entry):
        """A published run's truth, its file checked."""
        path = self.private / "truth" / split / f"{rid}.json"
        if not path.exists() or sha256(path) != entry["truth"]:
            raise Failed(f"{split}: {rid}'s truth isn't the one recorded")
        return read_json(path)

    def link_run(self, rid, split, entry, sim, bench, run_limit):
        """(rid, why its link figures failed or None)."""
        work = self.private / "work" / f"link-{rid}"
        try:
            self.link_attempt(rid, split, entry, sim, bench, work, run_limit)
        except Exception as e:  # any: one run mustn't end the call
            if self.stopping:
                return rid, "the call stopped"
            why = str(e) if isinstance(e, (Attempt, Failed)) else type(e).__name__
            if (work / "log").exists():
                kept = self.private / "link" / "failed" / f"{rid}.log"
                kept.parent.mkdir(parents=True, exist_ok=True)
                os.replace(work / "log", kept)
            return rid, why.removeprefix(f"{rid}: ")
        finally:
            shutil.rmtree(work, ignore_errors=True)
        return rid, None

    def link_attempt(self, rid, split, entry, sim, bench, work, run_limit):
        """Simulates a recorded run again and keeps its link figures, if it is
        the recorded run."""
        run = self.by_id[rid]
        shutil.rmtree(work, ignore_errors=True)
        work.mkdir(parents=True)
        log = work / "log"
        figures = work / "link.json"
        deadline = time.monotonic() + run_limit
        status, _, _ = self.sim(run, sim, work, log, run_limit, {"CORPUS_LINK": str(figures)})
        if status is None:
            raise Attempt("the sim ran past its limit")
        captures = work / "meter" / SWEEP / f"seed-{run.seed}"
        if status != 0 or run_failure(captures) is not None:
            raise Failed(f"the sim failed (exit {status}), as the recorded run didn't")
        extracted = self.tool([bench, "extract", captures, work / "inputs"], work, deadline, "meter_bench extract")
        nids = {x["file"]: self.node_id(run, x["host"], x["incarnation"]) for x in extracted}
        if {nid: sha256(work / "inputs" / f"{name}.zst") for name, nid in nids.items()} != entry["files"]:
            raise Failed("its inputs aren't the recorded ones: this isn't the recorded run")
        recorded = self.recorded_truth(split, rid, entry)
        roles = {name: recorded["nodes"][nid]["role"] for name, nid in nids.items()}
        competing = competing_of(log.read_text(errors="replace"), rid)
        again = self.truth(run, rid, extracted, roles, competing, meter_samples(work / "tables", rid))
        if hashlib.sha256(dumps(again).encode()).hexdigest() != entry["truth"]:
            raise Failed("its truth isn't the recorded one: this isn't the recorded run")
        if not figures.exists():
            raise Failed("the sim wrote no link figures: `corpus.py link-build` makes one that does")
        samples = link_samples(figures, rid)
        if set(samples) != set(competing):
            raise Failed("its link figures aren't of the hosts with competing uploads")
        linked = self.truth(run, rid, extracted, roles, competing, samples)["nodes"]
        out = {nid: link_column(node, linked[nid]["rows"], rid)
               for nid, node in recorded["nodes"].items() if node["competing"]}
        write(self.private / "link" / split / f"{rid}.json", dumps(out))

    def write_map(self):
        runs, nodes = {}, {}
        for rid, r in self.by_id.items():
            runs[rid] = {"name": r.name, "split": r.split, "family": r.family, "stack": r.stack,
                         "bucket": r.bucket, "seed": r.seed, "exp": r.exp, "env": r.env,
                         "held_up": r.held_up, "held_kbit": r.held_kbit, "variant": r.variant}
        for rid in self.by_id:
            path = self.private / "truth" / self.by_id[rid].split / f"{rid}.json"
            if path.exists():
                for nid, n in read_json(path)["nodes"].items():
                    nodes[nid] = {"run": rid, "host": n["host"], "incarnation": n["incarnation"]}
        write(self.private / "map.json", dumps({"runs": runs, "nodes": nodes}))

    # --- publishing ---------------------------------------------------------

    def splits(self):
        return list(dict.fromkeys(r.split for r in self.runs))

    def refused(self):
        """{split: {family: (refused, of how many)}}."""
        out = {}
        for rid, r in self.by_id.items():
            m = self.done(rid)
            counts = out.setdefault(r.split, {}).setdefault(r.family, [0, 0])
            counts[0] += bool(m and "refused" in m)
            counts[1] += 1
        return out

    def over(self):
        """Why splits can't be published: too many of their runs refused."""
        why = []
        for split, families in self.refused().items():
            n, of = (sum(x[i] for x in families.values()) for i in (0, 1))
            if n > self.max_refused * of:
                why.append(f"{split}: {n} of {of} refused, over {self.max_refused:.0%}")
            why += [f"{split} {f}: {n} of {of} refused, over {self.max_refused_family:.0%}"
                    for f, (n, of) in sorted(families.items()) if n > self.max_refused_family * of]
        return why

    def check_refusals(self):
        over = self.over()
        if over:
            raise Failed("too many runs refused to publish, so none more are recorded: " + "; ".join(over[:5]))

    def refusals(self):
        """A line a split and family with refusals, by why."""
        whys = {}
        for rid, r in self.by_id.items():
            m = self.done(rid)
            if m and "refused" in m:
                whys.setdefault((r.split, r.family), []).append(m["refused"])
        counts = self.refused()
        return [f"refused, {split} {family}: {len(w)} of {counts[split][family][1]} ("
                + ", ".join(f"{x} {w.count(x)}" for x in sorted(set(w))) + ")"
                for (split, family), w in sorted(whys.items())]

    def publish_whole(self, by=float("inf")):
        """Publishes every split whose runs are all done, starting none past
        `by`. Returns whether all are published."""
        self.check_refusals()
        whole = True
        for split in self.splits():
            ids = sorted(rid for rid, r in self.by_id.items() if r.split == split)
            markers = {rid: self.done(rid) for rid in ids}
            if any(m is None for m in markers.values()) or time.monotonic() > by:
                whole = False
                continue
            self.publish(split, {rid: m for rid, m in markers.items() if "refused" not in m})
        self.write_map()
        return whole

    def publish(self, split, markers):
        """Puts a whole split's inputs under the inputs directory, from what
        is staged; leaves a published one as it is."""
        manifest = self.private / f"manifest-{split}.json"
        wanted = {rid: {"files": m["files"], "truth": m["truth"]} for rid, m in markers.items()}
        if manifest.exists() and read_json(manifest) != wanted:
            raise Failed(f"{split}'s runs aren't its manifest's")
        for rid, m in wanted.items():
            truth = self.private / "truth" / split / f"{rid}.json"
            if not truth.exists() or sha256(truth) != m["truth"]:
                raise Failed(f"{split}: {rid}'s truth isn't the one recorded")
        out = self.inputs / split_dir(split)
        if manifest.exists() and published(out, wanted):
            return
        staged = self.private / "staged" / split
        for rid, m in wanted.items():
            for nid, sha in m["files"].items():
                source = staged / rid / f"{nid}.ppcap.zst"
                if not source.exists() or sha256(source) != sha:
                    raise Failed(f"{split}: no staged files to publish {rid} from; record it again")
        tmp = out.with_name(f".{out.name}.new")
        shutil.rmtree(tmp, ignore_errors=True)
        tmp.mkdir(parents=True)
        # In the ids' order: inodes and change times follow it.
        for rid in sorted(wanted):
            (tmp / rid).mkdir()
            for nid in sorted(wanted[rid]["files"]):
                to = tmp / rid / f"{nid}.ppcap.zst"
                shutil.copyfile(staged / rid / to.name, to)
                os.chmod(to, 0o444)
                os.utime(to, (STAMP, STAMP))
            os.utime(tmp / rid, (STAMP, STAMP))
        os.utime(tmp, (STAMP, STAMP))
        shutil.rmtree(out, ignore_errors=True)
        os.replace(tmp, out)
        found = leaks(self.inputs)
        if found:
            raise Failed(f"the published inputs leak: {found[0]}")
        write(manifest, dumps(wanted))
        self.say(f"published {split}: {len(wanted)} runs")

    # --- what there is --------------------------------------------------------

    def status(self):
        for split in self.splits():
            ids = [rid for rid, r in self.by_id.items() if r.split == split]
            markers = [self.done(rid) for rid in ids]
            kept = [m for m in markers if m and "refused" not in m]
            self.say(f"{split}: {len(ids)} runs, {len(kept)} recorded, "
                     f"{sum(bool(m and 'refused' in m) for m in markers)} refused, "
                     f"{sum(len(m['files']) for m in kept)} node files, "
                     f"raw {sum(m['raw_bytes'] for m in kept) / 1e9:.2f} GB, "
                     f"raw zstd {sum(m['raw_zst_bytes'] for m in kept) / 1e9:.2f} GB, "
                     f"inputs {sum(m['inputs_bytes'] for m in kept) / 1e9:.2f} GB, "
                     f"{'published' if (self.private / f'manifest-{split}.json').exists() else 'not published'}")
        for line in self.refusals():
            self.say(f"  {line}")
        stuck = self.stuck()
        if stuck:
            self.say(f"  {len(stuck)} runs are stuck")

    def tally(self):
        """{(family, role, filled): runs} of the recorded runs that have a
        node of the role with TALLY_ROWS rows or more filled, or unfilled,
        and (family, None, None): the runs recorded. Counts alone."""
        if any(r.split != "dev" for r in self.runs):
            raise Failed("a tally is of DEV's runs alone")
        out = {}
        for rid, r in self.by_id.items():
            m = self.done(rid)
            if m is None or "refused" in m:
                continue
            out[r.family, None, None] = out.get((r.family, None, None), 0) + 1
            truth = read_json(self.private / "truth" / r.split / f"{rid}.json")
            groups = set()
            for node in truth["nodes"].values():
                for filled, n in zip((True, False), fills(node)):
                    if n >= TALLY_ROWS:
                        groups.add((node["role"], filled))
            for role, filled in groups:
                out[r.family, role, filled] = out.get((r.family, role, filled), 0) + 1
        return out

    def table(self):
        """A line a done run, by family: its cost, and nothing of its truth."""
        rows = []
        for rid, r in self.by_id.items():
            m = self.done(rid)
            if m is None:
                continue
            what = f"{r.family}{'' if r.exp == 'push-read' else ' (um)'}"
            cost = f"wall {m['wall']:6.1f} s  peak {m['rss_kb'] / 1024:5.0f} MiB"
            if "refused" in m:
                rows.append(f"{what:22} {r.stack:8} {r.bucket:8} {cost}  refused, {m['refused']}")
            else:
                rows.append(f"{what:22} {r.stack:8} {r.bucket:8} {cost}  nodes {len(m['files']):3}  "
                            f"raw {m['raw_bytes'] / 1e6:6.1f} MB  zstd {m['raw_zst_bytes'] / 1e6:5.1f} MB  "
                            f"inputs {m['inputs_bytes'] / 1e6:5.1f} MB")
        return sorted(rows)


# The rows a node needs to count to a tally's group, the warm-up it is given,
# and where the stream ends, ms.
TALLY_ROWS = 10
WARM_MS = 10_000
STREAM_MS = 60_000
FILL = 0.7


def fills(node):
    """A node's rows past its warm-up and within the stream, filled and not,
    leaving out those under a competing upload."""
    out = [0, 0]
    if node["first_ms"] is None:
        return out
    since = max(node["first_ms"], 0) + WARM_MS
    for t, avail, _, _, rate, _ in node["rows"]:
        if since <= t <= STREAM_MS and avail and rate is not None and not any(a <= t < b for a, b in
                                                                             node["competing"]):
            out[0 if rate >= FILL * avail else 1] += 1
    return out


def kill_group(pid):
    try:
        os.killpg(pid, signal.SIGKILL)
    except ProcessLookupError:
        pass


def clean_env():
    return {k: v for k, v in os.environ.items() if not k.startswith("STRIMS_")}


def published(out, wanted):
    """Whether `out` holds `wanted`'s files, as they are."""
    if not out.is_dir() or sorted(p.name for p in out.iterdir()) != sorted(wanted):
        return False
    for rid, m in wanted.items():
        files = {p.name: p for p in (out / rid).iterdir()}
        if sorted(files) != sorted(f"{n}.ppcap.zst" for n in m["files"]):
            return False
        if any(sha256(files[f"{n}.ppcap.zst"]) != sha for n, sha in m["files"].items()):
            return False
    return True


def leaks(inputs, words=()):
    """What under `inputs` says more than the node files do: anything but
    study/ and replay/<split>/ (`driven` one of them) holding run directories
    of node files, a name
    of another form, a time that isn't STAMP, or any of `words` in a path or
    a file's unpacked bytes."""
    inputs = Path(inputs)
    found = []
    needles = [w.encode() for w in words]

    def timed(p):
        if int(p.stat().st_mtime) != STAMP:
            found.append(f"{p.relative_to(inputs)}: a time of its own")

    for top in sorted(inputs.iterdir()):
        if top.name == "study":
            splits = [top]
        elif top.name == "replay" and top.is_dir():
            splits = sorted(top.iterdir())
        else:
            found.append(f"{top.name}: not study/ or replay/")
            continue
        for split in splits:
            if split.parent != inputs and split.name not in ("validation", "test", "ceiling", "driven"):
                found.append(f"{split.relative_to(inputs)}: no split's")
                continue
            timed(split)
            for run in sorted(split.iterdir()):
                if not (RUN_ID.match(run.name) and run.is_dir() and not run.is_symlink()):
                    found.append(f"{run.relative_to(inputs)}: no run's directory")
                    continue
                timed(run)
                for node in sorted(run.iterdir()):
                    if not (NODE_FILE.match(node.name) and node.is_file() and not node.is_symlink()):
                        found.append(f"{node.relative_to(inputs)}: no node's file")
                        continue
                    timed(node)
                    if needles:
                        got = subprocess.run(["zstd", "-dcq", node], capture_output=True)
                        if got.returncode:
                            found.append(f"{node.relative_to(inputs)}: not a zstd stream")
                            continue
                        found.extend(f"{node.relative_to(inputs)}: holds {w.decode()!r}" for w in needles
                                     if w in got.stdout)
    for p in inputs.rglob("*"):
        found.extend(f"{p.relative_to(inputs)}: named {w!r}" for w in words if w in str(p.relative_to(inputs)))
    return found


def run_failure(captures):
    """What the manifest of the run's captures says failed it, None if it
    passed, False without one."""
    try:
        with open(captures / "meter-nodes.jsonl") as f:
            return json.loads(f.readline())["failure"]
    except (OSError, ValueError, KeyError):
        return False


def refusal(log):
    """Why a failed sim failed, in a few words that hold no value."""
    if "rejected as invalid" in log:
        return "messages rejected as invalid"
    if "invariant at" in log:
        return "another invariant"
    if "bad frames" in log:
        return "bad frames or regressions"
    if "not deterministic" in log:
        return "not deterministic"
    return "the sim failed"


def competing_of(log, rid):
    lines = [x for x in log.splitlines() if x.startswith("CORPUS_COMPETING ")]
    if len(lines) != 1:
        raise Failed(f"{rid}: the sim didn't say which hosts had competing uploads")
    return {int(h): v for h, v in json.loads(lines[0].split(" ", 1)[1]).items()}


def meter_samples(tables, rid):
    """{host: [[t_ms, avail, capacity, budget capacity], ...]} of the run's
    meter_samples. Errors say no value of it."""
    plain, packed = tables / "meter_samples.csv", tables / "meter_samples.csv.zst"
    try:
        if packed.exists():
            text = subprocess.run(["zstd", "-dcq", packed], capture_output=True, check=True).stdout.decode()
        else:
            text = plain.read_text()
        out = {}
        for row in csv.DictReader(io.StringIO(text)):
            values = [int(row[k]) if row[k] != "" else None
                      for k in ("t_ms", "avail_bps", "capacity_bps", "budget_capacity_bps", "rate_bps",
                                "bytes_written")]
            if values[0] is None:
                raise ValueError
            out.setdefault(int(row["node"]), []).append(values)
    except Exception:  # an exception's message could quote the truth
        raise Failed(f"{rid}: its meter_samples don't read") from None
    if not out:
        raise Failed(f"{rid}: no meter_samples")
    for rows in out.values():
        rows.sort(key=lambda r: r[0])
    return out


def link_samples(path, rid):
    """{host: [[t_ms, link_bps], ...]} of the sim's STRIMS_SIM_CORPUS_LINK,
    each in time order. Errors say no value of it."""
    try:
        return {int(h): sorted(([int(t), None if v is None else int(v)] for t, v in rows), key=lambda r: r[0])
                for h, rows in read_json(path).items()}
    except Exception:  # an exception's message could quote the truth
        raise Failed(f"{rid}: its link figures don't read") from None


def link_column(node, rows, rid):
    """A node's link figures, one a row of its truth, from `rows` ([t_ms,
    link_bps]), which must be at its truth's times, never under what the
    uploads left of the link, and just that until the first begins."""
    kept = node["rows"]
    first = min(a for a, _ in node["competing"])
    if [r[0] for r in rows] != [r[0] for r in kept] or any(
            (r[1] is None) != (v is None) or (v is not None and (v < r[1] or (r[0] <= first and v != r[1])))
            for r, (_, v) in zip(kept, rows)):
        raise Failed(f"{rid}: its link figures aren't its truth's rows'")
    return [v for _, v in rows]


def pack(source, to, rid, limit):
    got = subprocess.run(["zstd", "-q", "-3", "-o", to, source], capture_output=True, timeout=limit)
    if got.returncode:
        raise Failed(f"{rid}: zstd failed")


def git(repo, *args):
    got = subprocess.run(["git", "-C", repo, *args], capture_output=True, text=True)
    return got.stdout.strip() if got.returncode == 0 else None
