# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The controller program's ledger and its uses: what each use ran, what it
was judged by, and what its designer was told. bench.py is the command
line; spec.py says what each kind of use runs, objective.py how it is
judged, view.py what a designer sees.

# The files

Under git's common directory (`git rev-parse --git-common-dir`), so every
worktree shares them, in a directory of mode 0700:

    controller-bench/
      ledger.jsonl   its header, the frozen pins (freeze), then a line a use
                     and a header line each rebaseline
      .lock          held while a call reads or writes the ledger's lines
                     (never while a use runs), waited for LOCK_WAIT_S
      scored/<id>.json
                     a done DEV or ceiling use's tables, as a held use's
                     tables.json: what rebaseline re-scores and compares
      private/<id>/  a VALIDATION or TEST use's own (0600 files): its full
                     tables (tables.json), per cell, which its view never
                     tells: each judged arm's judgement and data, and its
                     sides (each arm's job, k and cache source, by cell
                     and seed); the private cache's sources at its charge
                     (before.json) and those its runs made (sources.json);
                     why it failed (failure.json: the ledger and the
                     console are told only that it did); its farm run's
                     matrices (farm.json), output (farm.log) and state
                     (farm/); its run lock (run.lock), which its runner
                     holds while it runs
      sim-db/        the private cache and lake of VALIDATION's and TEST's
                     rows (SIM_DB_ROOT of their runs and their scoring),
                     never the shared one's
      sim-suite/     the private local runs' work: matrices (farm/), and
                     each use's kept rows, store and outputs (<id>/)

# The rules

- Nothing is charged until the objective is frozen: `freeze` writes the
  header once (header_of): objective.pins (SPEC_SHA, every constant the
  verdict reads by its value, objective.constants, the sha256 of the
  bench's code, its reference fixture and the lab's scoring code and
  files, the git object id of every tree and file the judgement path
  reads, `git:<path>`, and the version of each library it imports,
  `lib:<name>`: objective.PINNED, TREES and LIBS), the names that are the
  objective itself (`objective`: OBJECTIVE), HEAD's commit, refused while
  any pinned file or tree differs from it (a file under a tree that git
  tracks or doesn't ignore, changed or new), and the reference fixture's
  judgements under the code
  (`reference`: objective.reference, which tells each one's verdict,
  primary point and interval, gate items, breaks and waivers). A use
  refuses where any pin is no longer what the latest header holds, and
  spends nothing.
- A pinned file's change is taken by `rebaseline` (reason given), which
  appends a header line and never rewrites one: header_of's fields, the
  reason, the pins the latest header holds that changed (`changed`) and
  those it lacks (`added`, compared with nothing), the reference
  judgements it lacks (`reference_added`, likewise), its time, the uses it
  re-scored and those it couldn't (unverified, below). The code that
  judged the uses decides it: the latest header's commit's, in a
  temporary detached worktree of that commit (at_commit, removed after;
  rebaseline_side.py), gives the before of every comparison, makes them
  and appends the line, the code as it is giving the after alone, so a
  change can't approve itself by changing how it is compared. It
  holds the code to the latest header, never the other way: it refuses a
  pin the latest header holds and the code doesn't (none is dropped),
  OBJECTIVE leaving out a name the latest header's `objective` holds (a
  header from before headers kept the list holds every pin not a file's),
  and any change to one of those pins (the objective itself, which no
  rebaseline moves). It refuses while a pinned file differs from HEAD, so
  that the header's commit holds the change, and a header with no commit.
  The header's commit's code judges its reference fixture, which must give
  the header's judgements (else the environment changed); the code as it
  is judges its own, and any difference from the latest header's
  judgements is refused, naming the places: so a change that moves how
  any use would be judged is refused, done uses or not (a header from
  before headers recorded them has none to compare: its next rebaseline
  records the first). Each code re-scores every done use, from the sides
  the use kept (scored/<id>.json, a held use's
  private/<id>/tables.json): their jobs' rows in the catalog that scored
  them (the shared lake, a held use's the ledger's sim-db/), each catalog
  indexed first so that its verdicts are that code's. A use whose
  catalog has lost some of its runs' rows (pruned from the shared lake,
  say) is unverified: not re-scored, its recorded verdict standing, the
  reference fixture the proof that the scoring is unchanged; the header
  lists it (`unverified`), and it blocks nothing. It refuses, writing
  nothing, where any other use's verdict, primary point or interval, or
  gate item's result under either code differs from what the use
  recorded, naming them (a
  held use's without numbers); where a use kept no sides, or its re-score
  fails (a held use's told by its id and the error's kind alone, and its
  private catalog's index failing by the kind alone, the header's
  commit's side failing, while a held use is done, by its exit code
  alone); while a use's line
  says started (a use runs, scoring under the code before; a DEV use whose
  runner was killed outright stays so until its line is seen to); and
  where the ledger changed while it re-scored. A failed or interrupted
  use has no verdict to re-score: an interrupted one resumes under the
  latest header.
- Budgets are spec.KINDS': 40 DEV-core uses, 6 DEV-full, 3 VALIDATION, 1
  TEST, 2 of the ceiling. A use is charged (its line written, status
  started) before its arms run or are scored, so a use that crashes, or
  whose call is killed, is spent. A line that isn't a use (torn, or
  edited) stops every charge until it is seen to. A line is written by
  replacing the file, and so is every kept file (write_whole: a temp file
  synced, renamed over it, its directory synced), so a killed call or a
  crash leaves no torn one.
- A use's line: n, id (`<kind>-NN`), kind, lane, time, status (started,
  done, failed, or a held use's interrupted), arms ([{name, ref, sha,
  env}], the base first, then the judged arm, then any diagnostic ones
  (DEV and the ceiling alone)), commits (the arms' shas), spec_sha, pins,
  subset (a DEV-core use's declared cells and seeds, None for every one:
  spec.plan), cells and runs, wall (s, every run of it), farm_usd (given,
  or the runner's: its farm runs' costs lines since its charge), tokens
  (given), note, collapse_rule (the rule its collapses are counted by,
  its arms' as it is charged: collapse_rule's), what the runner records
  (runner.py: `where` it ran, and a farm run's name, `farm_run`), resumed
  (the times it was resumed), once done, passed and view (the designer's:
  view.py), and once failed or interrupted, its reason (a held use's:
  that it failed, why in its private dir, or that it was interrupted).
- A VALIDATION or TEST use interrupted (KeyboardInterrupt: a ^C or the
  runner's SIGTERM) is marked interrupted, and `resume` runs it again
  under its id, charged once, its runs taken up where they stopped
  (runner.py). Its runner holds its run lock from its charge, or its
  resume, until its line says how it ended: a lock free while its line
  says started is a runner killed outright, whose use runner.recover marks
  interrupted. Every other use interrupted fails, spent.
- Every arm runs every cell of the use's plan at every seed (spec.plan):
  a job missing, or one not of the plan, fails the use, charged by then.
- No arm sets a setting that a cell of any split sets (check_arms): an arm
  over a cell's setting would run that cell honest-only, say, or on
  another split's uplinks. No arm sets a STRIMS_SIM_EXP that strims-sim at
  its commit would refuse (check_exp: a flag its spec.rs's EXP_FLAGS lacks,
  or two its sweep.rs's exp_knob refuses together, read at that commit),
  which would panic every run once the use is charged.
- No arm sets a STRIMS_SIM_CONTROLLER that strims-sim at its commit
  would refuse or ignore (check_controller, read at that commit as
  check_exp reads its flags: controller_rules): a name its ppspp
  registry lacks, or another than the legacy one with STRIMS_SIM_LOOPS=1
  or a STRIMS_SIM_EXP flag its sweep.rs's controller_takes refuses, which
  would panic every run once charged; or another than the legacy one at a
  commit whose sweep.rs reads no STRIMS_SIM_CONTROLLER, which would run
  the legacy one, or whose registry table or controller_takes the bench
  can't read, which it can't check (an unset or legacy arm always passes).
- A use whose arms run different swarm controllers (controller_of: an
  arm's STRIMS_SIM_CONTROLLER, unset, blank, `off` and `legacy` the
  legacy one) counts every arm's collapses by outcome alone
  (collapse_rule: simlab.scoring's OUTCOME, delivery and lag): the
  verdict's trees trigger reads the legacy controller's push hits, which
  another controller's runs don't have, so it would judge the arms by
  different rules. A use whose arms run one controller counts them by
  the verdict. Its line, its view and `bench.py status` say which, and
  it is scored by that rule alone (use_rule): a resume, or a rebaseline's
  re-score, under a code that gives its arms another is refused, naming
  both.
- No two arms have the same settings at commits of one build (check_arms,
  same_build; their STRIMS_SIM_CONTROLLER as controller_of reads it, so
  unset, blank, `off` and `legacy` are one setting): they would run the
  same binary alike, and the sims are deterministic, so their rows would
  be the same rows: an A/A use that spends its budget telling nothing.
- TEST is charged only for a base and an arm a VALIDATION use passed:
  the same base commit and settings, the same arm commit and settings.
- A VALIDATION or TEST use scores only the runs it made once charged, in
  the private store: never rows already run (rows_sides refuses it), and
  runner.py refuses a row whose cache source predates the use's charge or
  whose farm line another run wrote.
- Every job's recorded settings are exactly its cell's and arm's
  (check_jobs): a local job's its cell's alone, its label tagged with its
  arm's settings' digest; a farm job's its cell's, its arm's and its seed.
- Every job ran its arm's binary (arms_job): clean, of its arm's commit or
  one of the same build inputs, or a farm job whose key the farm's index
  holds a line of at the arm's commit. farm.py takes a job as done by its
  key alone (the binary's bytes, how it runs, the job's settings) and
  copies the line under the reusing arm's commit, so a row the farm took
  from a run at another commit of the same binary is the arm's; which
  rows a farm run would take is decided at its quote, before the charge
  (reused_counts, runner.py), so none fails the use after it.

# A use

`use(ledger, kind, lane, arms, sides_of, ..., only=None, seeds=None)`
checks (preflight, which a caller may run first, before it builds
anything), charges, then calls `sides_of(cells, seeds, charged)` for each
arm's side ({arm name: {(cell, seed): (k, src)}}): the seam. `charged`
(Charged) is the use's id and `record(**fields)`, which writes fields into
its line at once (a farm run's cost, as soon as it is known, so a use that
fails after keeps it). bench.py's `use --exp` passes the sides of rows
already run (rows_sides, of one experiment, as a use's farm run is with
all its arms, or of several, each arm in one; it checks before anything
is charged);
runner.py builds and runs the arms, locally or on the farm, after the
charge, and checks its own jobs the same way (check_jobs: each job its
arm's binary, its cell's test and settings). `resume(ledger, uid,
sides_of)` calls the seam again for interrupted use `uid`, its `charged`
the same id and charge, with no new one (resumable refuses it before
anything runs). Once scored, a use keeps its tables and sides
(scored/<id>.json, a held use's private/<id>/tables.json) before its line
says done.

`rebaseline(ledger, reason, pins=None, paths=None)` takes a pinned file's
change (the rules; `pins` objective.pins' of `paths`, by default this
checkout's PINNED): the header it appended.
"""

import contextlib
import fcntl
import functools
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

import objective
import rebaseline_side
import spec
import view
from spec import Refused

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
# The rebaseline's side at the latest header's commit, where that commit
# lacks its own (at_commit).
SIDE = HERE / "rebaseline_side.py"
NAME = "controller-bench"
SHA = re.compile(r"[0-9a-f]{40}")
ENV_TAG = re.compile(r"~([0-9a-f]{8})$")
# Diagnostic arms (beside the base and the judged one) in these kinds alone.
DIAGNOSTIC_KINDS = ("dev-core", "dev-full", "ceiling")
# How long a call waits for the ledger's lock, s: it is held only to read
# and write lines.
LOCK_WAIT_S = 60
# The pins that are the objective itself, which no rebaseline moves: the
# spec's, and every constant the verdict reads, by its value. A header
# records them (its `objective`), and a rebaseline holds the code to the
# latest header's list, never the other way.
OBJECTIVE = ("spec_sha", *objective.constants())


def default_root(repo=REPO):
    """controller-bench/ in git's common directory."""
    got = subprocess.run(["git", "-C", str(repo), "rev-parse", "--path-format=absolute", "--git-common-dir"],
                         capture_output=True, text=True)
    if got.returncode:
        raise Refused(f"git doesn't say where {repo}'s common directory is")
    return Path(got.stdout.strip()) / NAME


def now():
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def write_whole(path, data):
    """`data` (bytes) written to `path` (0600) whole or not at all, and
    kept: a temp file beside it, synced, renamed over it, and its
    directory synced. The ledger's lines and every kept file are written
    so."""
    tmp = path.with_name(f".{path.name}.tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "wb") as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
    os.chmod(tmp, 0o600)
    os.replace(tmp, path)
    d = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(d)
    finally:
        os.close(d)
    return path


def keep_json(path, record):
    """`record` written to `path` (0600) as JSON, whole or not at all
    (write_whole)."""
    return write_whole(path, (json.dumps(record, indent=1, sort_keys=True) + "\n").encode())


def pins_changed(was, pins):
    """The names whose pin differs between `was` and `pins`, sorted: one
    missing on a side counts."""
    return sorted(k for k in set(was) | set(pins) if was.get(k) != pins.get(k))


def objective_of(head):
    """The names header `head` holds the objective itself: its own list
    (`objective`), or, in a header written before headers kept one, its
    pins that aren't a file's, a tree's or a library's (no `/` or `:` in
    the name)."""
    if isinstance(head.get("objective"), list):
        return head["objective"]
    return sorted(k for k in head["pins"] if "/" not in k and ":" not in k)


def git(repo, *args):
    """git's output in `repo`, stripped; None where it fails."""
    got = subprocess.run(["git", "-C", str(repo), *args], capture_output=True, text=True)
    return None if got.returncode else got.stdout.strip()


def head_commit(paths):
    """HEAD's commit of the checkout holding `paths` ({name: path}, every
    pinned file and `git:` tree), refused while any of them differs from
    HEAD (a file changed, staged or not tracked; a tree whose git_id, any
    file under it that git tracks or doesn't ignore, isn't HEAD's): a
    header's pins are then that commit's files, and its change is git's
    history."""
    paths = {name: Path(p).absolute() for name, p in paths.items()}
    first = next(iter(paths.values()))
    top = git(first if first.is_dir() else first.parent, "rev-parse", "--show-toplevel")
    if top is None:
        raise Refused("the pinned files aren't in a git checkout: a header records its commit; nothing is written")
    rel = {}
    for name, p in sorted(paths.items()):
        if not p.is_relative_to(top):
            raise Refused(f"{name} isn't in {top}, the other pinned files' checkout; nothing is written")
        rel[name] = str(p.relative_to(top))
    trees = {n: r for n, r in rel.items() if n.startswith("git:")}
    files = {n: r for n, r in rel.items() if n not in trees}
    untracked = [n for n, r in files.items() if git(top, "ls-files", "--error-unmatch", "--", r) is None]
    differs = set((git(top, "diff", "--name-only", "HEAD", "--", *files.values()) or "").splitlines())
    def worktree_id(p):
        try:
            return objective.git_id(p)
        except (OSError, ValueError):
            return None

    moved = [n for n, r in trees.items() if worktree_id(paths[n]) != git(top, "rev-parse", "--verify", "--quiet",
                                                                         f"HEAD:{r}")]
    differs = sorted(untracked + [n for n, r in files.items() if r in differs] + moved)
    if differs:
        raise Refused(f"{', '.join(differs)} differ from HEAD: commit the pinned files first, so that the header's "
                      "commit holds them; nothing is written")
    return git(top, "rev-parse", "HEAD")


def header_of(pins, paths=None, say=print):
    """What a header line records beside its time: `pins` (objective.pins
    of `paths`, PINNED by default), OBJECTIVE's names (`objective`), HEAD's
    commit (head_commit, refused while a pinned file differs from it) and
    the reference fixture's judgements under this code (`reference`:
    objective.reference of `paths`' fixture)."""
    paths = objective.PINNED if paths is None else paths
    commit = head_commit(paths)
    say(f"judging the reference fixture at {commit[:12]}")
    return {"pins": pins, "objective": list(OBJECTIVE), "commit": commit,
            "reference": objective.reference(paths.get(objective.REFERENCE_PIN, objective.REFERENCE))}


def leaves_differ(a, b, at=""):
    """The places (dotted) where JSON values `a` and `b` differ, in order."""
    if isinstance(a, dict) and isinstance(b, dict):
        return [x for k in [*a, *(k for k in b if k not in a)]
                for x in leaves_differ(a.get(k), b.get(k), f"{at}.{k}" if at else str(k))]
    if isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        return [x for i, (u, v) in enumerate(zip(a, b)) for x in leaves_differ(u, v, f"{at}.{i}")]
    return [] if a == b else [at or "."]


def reference_differences(was, got):
    """What of the reference fixture's judgements `got` differs from `was`
    (a header's): a "<name>: <places>" each, a judgement dropped too. The
    fixture is made up: its places are told."""
    out = []
    for name, a in was.items():
        if name not in got:
            out.append(f"{name}: no longer judged")
            continue
        places = leaves_differ(a, got[name])
        if places:
            shown = ", ".join(places[:6]) + (f" and {len(places) - 6} more" if len(places) > 6 else "")
            out.append(f"{name}: {shown}")
    return out


@contextlib.contextmanager
def cache_root(path):
    """SIM_DB_ROOT `path` in the block (unchanged for None), as it was
    after."""
    if path is None:
        yield
        return
    was = os.environ.get("SIM_DB_ROOT")
    os.environ["SIM_DB_ROOT"] = str(path)
    try:
        yield
    finally:
        if was is None:
            os.environ.pop("SIM_DB_ROOT", None)
        else:
            os.environ["SIM_DB_ROOT"] = was


class Ledger:
    def __init__(self, root=None):
        self.root = Path(root) if root is not None else default_root()
        self.path = self.root / "ledger.jsonl"
        self.private = self.root / "private"
        self.sim_db = self.root / "sim-db"

    @contextlib.contextmanager
    def lock(self, wait=LOCK_WAIT_S):
        """The ledger's lock, waited for up to `wait` s: held only to read
        and write lines (a charge, a line's update, the freeze), never while
        a use runs, so lanes' uses run at once."""
        self.root.mkdir(parents=True, exist_ok=True, mode=0o700)
        os.chmod(self.root, 0o700)
        deadline = time.monotonic() + wait
        with open(self.root / ".lock", "w") as f:
            while True:
                try:
                    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    break
                except BlockingIOError:
                    if time.monotonic() >= deadline:
                        raise Refused(f"another call held the ledger's lock for {wait:g} s") from None
                    time.sleep(0.1)
            yield

    # --- lines ---------------------------------------------------------------

    def lines(self):
        """[(bytes, its record or None)], but the blank ones: a record is the
        header or a use."""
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
            header = isinstance(e, dict) and e.get("kind") == "header" and isinstance(e.get("pins"), dict)
            use = (isinstance(e, dict) and e.get("kind") in spec.KINDS and isinstance(e.get("id"), str)
                   and type(e.get("n")) is int)
            out.append((line, e if header or use else None))
        return out

    def headers(self):
        """Every header line, the frozen one first, then each rebaseline's."""
        return [e for _, e in self.lines() if e and e["kind"] == "header"]

    def header(self):
        """The latest header, which a use checks its pins against; None
        before the freeze."""
        return next(iter(self.headers()[::-1]), None)

    def entries(self):
        return [e for _, e in self.lines() if e and e["kind"] != "header"]

    def unreadable(self):
        return sum(e is None for _, e in self.lines())

    def of(self, kind):
        return [e for e in self.entries() if e["kind"] == kind]

    def left(self, kind):
        return max(0, spec.KINDS[kind]["budget"] - len(self.of(kind)))

    def write(self, lines):
        """Replaces the file with `lines` (bytes each), synced (write_whole)."""
        write_whole(self.path, b"".join(x + b"\n" for x in lines))

    def append(self, record):
        self.write([raw for raw, _ in self.lines()] + [json.dumps(record, sort_keys=True).encode()])

    def update(self, n, fields):
        """Fills `fields` into use `n`'s line, the others as they were."""
        self.write([json.dumps({**e, **fields}, sort_keys=True).encode() if e and e.get("n") == n else raw
                    for raw, e in self.lines()])

    # --- the frozen objective --------------------------------------------------

    def freeze(self, pins, **fields):
        """Writes the header: `pins` (objective.pins) and `fields` (the
        rest of header_of's), once, before any use."""
        if self.header() is not None:
            raise Refused("the objective is frozen already")
        if self.lines():
            raise Refused(f"{self.path} has lines and no header: nothing is frozen until they are seen to")
        self.append({"kind": "header", "time": now(), "pins": pins, **fields})

    def check_pins(self, pins):
        """Refuses `pins` that aren't the latest header's."""
        head = self.header()
        if head is None:
            raise Refused("the objective isn't frozen: `bench.py freeze` comes before any use; nothing is spent")
        changed = pins_changed(head["pins"], pins)
        if changed:
            raise Refused(f"{', '.join(changed)} changed since the objective was frozen or last rebaselined "
                          "(`bench.py rebaseline` takes a pinned file's change); nothing is spent")

    # --- uses --------------------------------------------------------------------

    def charge(self, kind, fields):
        """Writes a use's line, status started: the use is spent from here."""
        entries = self.entries()
        n = max((e["n"] for e in entries), default=0) + 1
        k = len(self.of(kind)) + 1
        ids = {e["id"] for e in entries}
        while (uid := f"{kind}-{k:02d}") in ids:
            k += 1
        entry = {"n": n, "id": uid, "kind": kind, "status": "started", "time": now(), **fields}
        self.append(entry)
        return entry

    def private_of(self, uid):
        """A held use's private dir, private/<uid>/ (0700)."""
        d = self.private / uid
        d.mkdir(parents=True, exist_ok=True, mode=0o700)
        os.chmod(self.private, 0o700)
        return d

    def keep_private(self, uid, tables, name="tables.json"):
        """A held use's JSON `name` in private/<uid>/ (0600): its full
        tables, by default."""
        return keep_json(self.private_of(uid) / name, tables)

    def keep_scored(self, uid, tables):
        """A DEV or ceiling use's tables, scored/<uid>.json (0600)."""
        d = self.root / "scored"
        d.mkdir(parents=True, exist_ok=True, mode=0o700)
        return keep_json(d / f"{uid}.json", tables)

    def kept(self, e):
        """The tables use `e` kept once scored (its sides among them): a
        held use's private/<id>/tables.json, another's scored/<id>.json;
        None for none."""
        if is_held(e):
            return self.read_private(e["id"], "tables.json")
        try:
            return json.loads((self.root / "scored" / f"{e['id']}.json").read_text())
        except (OSError, ValueError):
            return None

    def read_private(self, uid, name):
        """A held use's JSON `name` of private/<uid>/ (keep_private's), or
        None for none."""
        try:
            return json.loads((self.private / uid / name).read_text())
        except (OSError, ValueError):
            return None

    def hold(self, uid):
        """Takes held use `uid`'s run lock, an exclusive flock of
        private/<uid>/run.lock, without waiting: its fd, held while the use
        runs and closed once its line says how it ended (its children don't
        inherit it), or None when another process holds it."""
        fd = os.open(self.private_of(uid) / "run.lock", os.O_RDWR | os.O_CREAT, 0o600)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            os.close(fd)
            return None
        return fd

    def entry(self, uid):
        """Use `uid`'s line, or None."""
        return next((e for e in self.entries() if e["id"] == uid), None)


def arm(name, ref, env=None, repo=REPO):
    """An arm: {name, ref, sha, env}, `ref` resolved in `repo`."""
    got = subprocess.run(["git", "-C", str(repo), "rev-parse", "--verify", "--quiet", "--end-of-options",
                          f"{ref}^{{commit}}"], capture_output=True, text=True)
    if got.returncode or not SHA.fullmatch(got.stdout.strip()):
        raise Refused(f"{ref}: no such commit")
    return {"name": name, "ref": ref, "sha": got.stdout.strip(), "env": dict(env or {})}


# strims-sim's sources that say what STRIMS_SIM_EXP takes: spec.rs's
# EXP_FLAGS, and sweep.rs's exp_knob, which panics on any other flag and on
# the pairs it refuses together.
SIM_FLAGS = "crates/strims-sim/src/spec.rs"
SIM_KNOB = "crates/strims-sim/src/sweep.rs"
# ppspp's swarm controller registry, whose names STRIMS_SIM_CONTROLLER
# takes (sweep.rs's parse_controller).
CONTROLLER_REGISTRY = "crates/strims-ppspp/src/swarm_controller/registry.rs"


@functools.cache
def exp_rules(sha, repo=REPO):
    """What strims-sim at commit `sha` of `repo` takes in STRIMS_SIM_EXP,
    read from its source there, never a list of the bench's own: (its
    flags, EXP_FLAGS's; the pairs exp_knob refuses together). None where
    the commit's source names no EXP_FLAGS."""
    flags = re.search(r"pub const EXP_FLAGS: &\[&str\] = &\[(.*?)\];", git(repo, "show", f"{sha}:{SIM_FLAGS}") or "",
                      re.S)
    if not flags:
        return None
    knob = re.search(r"\bfn exp_knob\(\).*?\n}", git(repo, "show", f"{sha}:{SIM_KNOB}") or "", re.S)
    together = re.findall(r'flags\.contains\(&"([^"]+)"\)\s*&&\s*flags\.contains\(&"([^"]+)"\)',
                          knob.group(0) if knob else "")
    return tuple(re.findall(r'"([^"]+)"', flags.group(1))), tuple(together)


def exp_flags(a):
    """Arm `a`'s STRIMS_SIM_EXP flags as exp_knob reads them: `off` none,
    else its comma-separated pieces, trimmed, blanks skipped."""
    value = a["env"].get("STRIMS_SIM_EXP")
    if value is None or value.strip() == "off":
        return []
    return [f.strip() for f in value.split(",") if f.strip()]


def check_exp(a):
    """Refuses arm `a`'s STRIMS_SIM_EXP where strims-sim at its commit
    would refuse it, a panic once the use is charged: a flag it doesn't
    know, or two it refuses together (exp_rules). Its flags are
    exp_flags'."""
    flags = exp_flags(a)
    if not flags:
        return
    rules = exp_rules(a["sha"])
    at = f"strims-sim at {a['sha'][:12]}"
    if rules is None:
        raise Refused(f"{a['name']} sets STRIMS_SIM_EXP, but {at} names no EXP_FLAGS ({SIM_FLAGS}) to check it "
                      "against; nothing is spent")
    known, together = rules
    unknown = [f for f in flags if f not in known]
    if unknown:
        raise Refused(f"{a['name']} sets STRIMS_SIM_EXP {', '.join(unknown)}, which {at} doesn't know (its "
                      "EXP_FLAGS); nothing is spent")
    for x, y in together:
        if x in flags and y in flags:
            raise Refused(f"{a['name']} sets STRIMS_SIM_EXP {x} and {y} together, which {at} refuses (its "
                          "exp_knob); nothing is spent")


def cell_settings():
    """Every setting a cell of any split sets."""
    return {k for cells in spec.SPLITS.values() for c in cells for k in c["env"]}


def controller_of(a):
    """Arm `a`'s swarm controller: its STRIMS_SIM_CONTROLLER, trimmed, as
    strims-sim's controller_knob reads it, the legacy one (`legacy`)
    where it is unset, blank, `off` or `legacy`. Unset (blank, `off`) is
    the legacy one because the knob then leaves each scenario its own
    controller, and every scenario's is the legacy one (spec.rs's
    Scenario default, SwarmControllerKind::LEGACY): a scenario of another
    would make this name it."""
    return objective.scoring.controller_of(a["env"])


def collapse_rule(arms):
    """The rule a use of `arms` counts every arm's collapses by
    (simlab.scoring's rule_of over the arms' settings): OUTCOME, delivery
    and lag alone, where they run different swarm controllers
    (controller_of), else VERDICT, the verdict's. The bench names it to
    the scoring: a local job records its cell's settings alone."""
    return objective.scoring.rule_of([a["env"] for a in arms])


class RuleDiffers(Refused):
    """A use whose line records another collapse rule than the code gives
    its arms: its text names the use and the two rules, no cell or seed."""


def use_rule(e):
    """The rule use `e` (its line) counts every arm's collapses by, which
    its run, its view and every re-score of it take from here:
    collapse_rule of its arms, refused (RuleDiffers) where its line
    records another. A line records its rule as it is charged; a done one
    that records none was counted by the verdict."""
    rule = collapse_rule(e["arms"])
    recorded = e.get("collapse_rule") or (objective.scoring.VERDICT if e.get("status") == "done" else rule)
    if recorded != rule:
        raise RuleDiffers(f"{e['id']} counts its collapses by the rule its line records, `{recorded}`, and this "
                          f"code gives its arms `{rule}`: it is scored by no other rule")
    return rule


def rule_told(e):
    """Use `e`'s collapse rule as `bench.py status` tells it: its line's,
    a done line's that records none the verdict's, else none yet."""
    return e.get("collapse_rule") or (objective.scoring.VERDICT if e.get("status") == "done" else "-")


def settings_of(a):
    """Arm `a`'s settings as its run takes them: its STRIMS_SIM_CONTROLLER
    as controller_of reads it, left out for the legacy one, so that unset,
    blank, `off` and `legacy` are one setting (check_arms compares arms of
    one build so)."""
    env = {k: v for k, v in a["env"].items() if k != "STRIMS_SIM_CONTROLLER"}
    controller = controller_of(a)
    return env if controller == "legacy" else {**env, "STRIMS_SIM_CONTROLLER": controller}


def rust_fn(source, name):
    """Rust function `name`'s text in `source` (its signature to the first
    closing brace at a line's start), or ""."""
    got = re.search(rf"\bfn {name}\(.*?\n}}", source, re.S)
    return got.group(0) if got else ""


# A Rust token as array_heads reads one: a string, a comment, a bracket, a
# comma, a lone quote (a string that doesn't close), or a run of anything
# else.
RUST_TOKEN = re.compile(r'"(?:\\.|[^"\\])*"|//[^\n]*|/\*.*?\*/|[()\[\]{},"]|[^\s()\[\]{},"]+', re.S)
RUST_OPEN = {"(": ")", "[": "]", "{": "}"}


def array_heads(source, pos):
    """The first element, as written (its tokens joined), of each tuple of
    the Rust array whose elements start at `pos` of `source` (after its
    `[`), up to its closing `]`; or None where an element isn't a tuple of
    two or more, a bracket doesn't match, or the array doesn't close.
    Comments are skipped and strings read whole."""
    heads, stack, head = [], [], None
    for m in RUST_TOKEN.finditer(source, pos):
        t = m.group(0)
        if t.startswith(("//", "/*")):
            continue
        if t == '"':
            return None
        if not stack:
            if t == "]":
                return tuple(heads)
            if t == "(":
                stack.append(")")
                head = []
            elif t != ",":
                return None
            continue
        if t in RUST_OPEN:
            stack.append(RUST_OPEN[t])
        elif t in RUST_OPEN.values():
            if stack.pop() != t:
                return None
            if not stack:
                if head is not None:
                    return None
                continue
        elif t == "," and len(stack) == 1:
            if head is not None:
                heads.append("".join(head))
                head = None
            continue
        if head is not None:
            head.append(t)
    return None


@functools.cache
def controller_rules(sha, repo=REPO):
    """What strims-sim at commit `sha` of `repo` takes in
    STRIMS_SIM_CONTROLLER, read from its source there, never a list of the
    bench's own: {names: ppspp's registry's (registry.rs's const
    CONTROLLERS array, each pair's name a string or a const of the
    registry naming one), legacy: its LEGACY, off: whether sweep.rs's
    parse_controller takes `off` for none, loops: whether its
    controller_takes refuses STRIMS_SIM_LOOPS=1 beside another controller
    than the legacy one, prefixes: the STRIMS_SIM_EXP flags' prefixes it
    refuses there, unread: what of these it can't read (no such array, an
    entry naming no string it reads, such as a const of another module or
    a path to one, or no controller_takes), for which check_controller
    takes the legacy controller alone}. None where the commit's sweep.rs
    reads no STRIMS_SIM_CONTROLLER: its sim runs the legacy controller
    whatever the knob says."""
    sweep = git(repo, "show", f"{sha}:{SIM_KNOB}") or ""
    if 'env("STRIMS_SIM_CONTROLLER")' not in sweep:
        return None
    registry = git(repo, "show", f"{sha}:{CONTROLLER_REGISTRY}") or ""
    consts = dict(re.findall(r'\bconst ([A-Z][A-Z0-9_]*): &(?:\'static )?str = "([^"\\]*)";', registry))
    table = re.search(r"\bconst CONTROLLERS\s*:[^=;]*=\s*&\[", registry)
    heads = array_heads(registry, table.end()) if table else None
    unread = []
    if table is None:
        unread.append("its registry has no const CONTROLLERS array")
    elif heads is None:
        unread.append("its registry's CONTROLLERS isn't an array of pairs")
    names = []
    for h in heads or ():
        got = re.fullmatch(r'"([^"\\]*)"', h)
        name = got.group(1) if got else consts.get(h)
        if name is None:
            unread.append(f"its registry's CONTROLLERS entry {h or '(blank)'} is no string or const of the registry")
        else:
            names.append(name)
    takes = rust_fn(sweep, "controller_takes")
    if not takes:
        unread.append("its sweep.rs has no controller_takes")
    return {"names": tuple(names), "legacy": consts.get("LEGACY", "legacy"),
            "off": '"off"' in rust_fn(sweep, "parse_controller"), "loops": bool(re.search(r"\bif loops\b", takes)),
            "prefixes": tuple(re.findall(r'starts_with\("([^"]+)"\)', takes)), "unread": tuple(unread)}


def loops_on(a):
    """Whether arm `a` sets STRIMS_SIM_LOOPS=1 as strims-sim reads it (an
    unsigned integer, trimmed, of 1)."""
    value = (a["env"].get("STRIMS_SIM_LOOPS") or "").strip()
    return bool(re.fullmatch(r"\+?[0-9]+", value)) and int(value) == 1


def check_controller(a):
    """Refuses arm `a`'s STRIMS_SIM_CONTROLLER where strims-sim at its
    commit (controller_rules) would panic on it once the use is charged,
    or run another controller than controller_of names: a name its
    registry lacks (`off` too, where its parse_controller takes no
    `off`); another than the legacy one with STRIMS_SIM_LOOPS=1 or a
    STRIMS_SIM_EXP flag (exp_flags') its controller_takes refuses; or
    another than the legacy one where its sweep.rs reads no
    STRIMS_SIM_CONTROLLER, which runs the legacy one, or where the bench
    can't read its registry's names or its controller_takes (the rules'
    unread), which it then can't check. Unset or blank is the legacy
    controller at any commit, and its name passes whatever is unread."""
    value = a["env"].get("STRIMS_SIM_CONTROLLER")
    if value is None or not value.strip():
        return
    name, at = value.strip(), f"strims-sim at {a['sha'][:12]}"
    rules = controller_rules(a["sha"])
    if rules is None:
        if controller_of(a) != "legacy":
            raise Refused(f"{a['name']} sets STRIMS_SIM_CONTROLLER {name}, but {at} reads no STRIMS_SIM_CONTROLLER "
                          f"({SIM_KNOB}): it would run the legacy controller; nothing is spent")
        return
    if name == "off" and rules["off"]:
        return
    if rules["unread"]:
        if name == rules["legacy"]:
            return
        raise Refused(f"{a['name']} sets STRIMS_SIM_CONTROLLER {name}, but the bench can't read what {at} takes "
                      f"({'; '.join(rules['unread'])}), so it takes the legacy controller alone there; nothing is "
                      "spent")
    if name not in rules["names"]:
        raise Refused(f"{a['name']} sets STRIMS_SIM_CONTROLLER {name}, which names no swarm controller of {at} (its "
                      f"registry's: {', '.join(rules['names']) or 'none'}); nothing is spent")
    if name == rules["legacy"]:
        return
    if rules["loops"] and loops_on(a):
        raise Refused(f"{a['name']} sets STRIMS_SIM_LOOPS=1 with STRIMS_SIM_CONTROLLER {name}, which {at} refuses "
                      "(its controller_takes: the loops read the legacy controller's logs); nothing is spent")
    bad = [f for f in exp_flags(a) if f.startswith(rules["prefixes"])] if rules["prefixes"] else []
    if bad:
        raise Refused(f"{a['name']} sets STRIMS_SIM_EXP {', '.join(bad)} with STRIMS_SIM_CONTROLLER {name}, which "
                      f"{at} refuses (its controller_takes: they read the legacy controller's stats); nothing is "
                      "spent")


def check_arms(kind, arms):
    """Refuses arms a use of `kind` can't take: fewer than two, a name
    twice, diagnostic arms outside DIAGNOSTIC_KINDS, an arm that isn't a
    name, a sha and settings, an arm setting what a cell of any split sets
    (cell_settings), which would run that cell otherwise than the split
    holds it, a STRIMS_SIM_EXP its commit's sim would refuse (check_exp),
    a STRIMS_SIM_CONTROLLER its commit's sim would refuse or ignore
    (check_controller), and two arms of the same settings (settings_of:
    the controller as it runs, unset, blank, `off` and `legacy` one
    setting) whose commits are one build (same_build). Those run the same
    binary alike, and the sims are deterministic, so their rows would be
    the same rows: an A/A use that spends its budget telling nothing. Arms
    may run different swarm controllers: the use's collapses are then
    counted by outcome alone (collapse_rule)."""
    names = [a["name"] for a in arms]
    if len(arms) < 2:
        raise Refused("a use takes the base and an arm at least; nothing is spent")
    if len(set(names)) != len(names):
        raise Refused("two arms share a name; nothing is spent")
    if len(arms) > 2 and kind not in DIAGNOSTIC_KINDS:
        raise Refused(f"a {kind} use takes the base and one arm alone; nothing is spent")
    cells = None
    for a in arms:
        if not SHA.fullmatch(a.get("sha") or "") or not isinstance(a.get("env"), dict):
            raise Refused(f"{a.get('name')}: an arm is a name, a commit's sha and its settings; nothing is spent")
        cells = cell_settings() if cells is None else cells
        over = sorted(set(a["env"]) & cells)
        if over:
            raise Refused(f"{a['name']} sets {', '.join(over)}, which cells set: an arm changes no cell's "
                          "settings; nothing is spent")
        check_exp(a)
        check_controller(a)
    for i, a in enumerate(arms):
        for b in arms[:i]:
            if settings_of(a) == settings_of(b) and same_build(b["sha"], a["sha"]):
                raise Refused(f"{b['name']} and {a['name']} are one build of strims-sim ({b['sha'][:12]}, "
                              f"{a['sha'][:12]}) with the same settings: their rows would be the same rows; "
                              "nothing is spent")


def validated(ledger, base, candidate):
    """Whether a VALIDATION use passed `candidate` against `base`: the same
    commits and settings, each in its place."""
    same = lambda a, b: (a["sha"], a["env"]) == (b["sha"], b["env"])  # noqa: E731
    return any(e.get("status") == "done" and e.get("passed") is True and len(e.get("arms") or ()) == 2
               and same(e["arms"][0], base) and same(e["arms"][1], candidate)
               for e in ledger.of("validation"))


def scorecard(cells, base, arm, base_name, arm_name, rule):
    """The scorecard of side `arm` against side `base` over the cells both
    ran, as suite.py prints one (each cell's moved metrics and the shown
    ones), its collapses counted by `rule` (collapse_rule's)."""
    from simlab import scoring

    both = {c for c, _ in base} & {c for c, _ in arm}
    return scoring.scorecard([c for c in cells if c["name"] in both], base, arm, base_name, arm_name,
                             collapse_rule=rule)


def preflight(ledger, kind, lane, arms, note, farm_usd, pins=None):
    """Refuses a use that `use` would refuse before charging it: its pins
    (objective.pins', by default this checkout's), as checked."""
    check_arms(kind, arms)
    if not str(lane or "").strip():
        raise Refused("--lane names whose use this is; nothing is spent")
    if not str(note or "").strip():
        raise Refused("--note says what changed; nothing is spent")
    if farm_usd is None or not farm_usd >= 0:
        raise Refused("--farm-usd gives what the use's runs cost on the farm (0 for none); nothing is spent")
    computed = spec.spec_sha()
    if computed != spec.SPEC_SHA:
        raise Refused("spec.py's constants aren't its SPEC_SHA; nothing is spent")
    pins = pins or objective.pins(computed)
    ledger.check_pins(pins)
    if ledger.unreadable():
        raise Refused(f"a line of {ledger.path} isn't a use: nothing is charged until it is seen to")
    if ledger.left(kind) <= 0:
        raise Refused(f"the ledger holds {spec.KINDS[kind]['budget']} {kind} uses: that budget is spent")
    if kind == "test" and not validated(ledger, arms[0], arms[1]):
        raise Refused(f"no VALIDATION use passed {arms[1]['name']} at {arms[1]['sha'][:12]} with its settings "
                      f"against {arms[0]['name']} at {arms[0]['sha'][:12]} with its; nothing is spent")
    return pins


class Charged:
    """A use once charged, as its seam sees it: its id, when it was charged
    (`time`, its line's), and record(), which writes fields into its line
    at once."""

    def __init__(self, ledger, entry):
        self.ledger, self.n, self.id, self.time = ledger, entry["n"], entry["id"], entry["time"]
        self.fields = {}

    def record(self, **fields):
        self.fields.update(fields)
        with self.ledger.lock():
            self.ledger.update(self.n, fields)


def check_ran(arms, sides, cells, seeds, after=""):
    """Refuses `sides` unless every arm ran every cell of `cells` at every
    one of `seeds`, and nothing else: counts alone, the reason ending in
    `after`."""
    want = {(c["name"], s) for c in cells for s in seeds}
    for a in arms:
        got = set((sides or {}).get(a["name"]) or ())
        missing, extra = len(want - got), len(got - want)
        if missing or extra:
            raise Refused(f"{a['name']} ran {len(got & want)} of the use's {len(want)} runs"
                          + (f", {missing} missing" if missing else "") + (f", {extra} not the use's" if extra else "")
                          + after)


# A held use's failure and interruption, as its ledger line and the console
# tell them.
HELD_FAILURE = "the use failed; why is in its private dir"
HELD_INTERRUPTED = "the use was interrupted; `bench.py resume` runs it again under its id, charged once"


def use(ledger, kind, lane, arms, sides_of, note, farm_usd, tokens=None, pins=None, only=None, seeds=None,
        say=print):
    """One use of `kind` by `lane` of `arms` (the base first, then the
    judged arm): its ledger entry, done. Its cells and seeds are
    spec.plan's (`only` and `seeds` a DEV-core use's subset), every one of
    which every arm must run. `sides_of(cells, seeds, charged)` gives each
    arm's side by its name, called once the use is charged. `pins` are
    objective.pins' (by default this checkout's). The ledger's lock is held
    to charge it and to write its line, not while it runs; a held use's
    run lock (Ledger.hold) from its charge until its line says how it
    ended. A held use's failure is told as HELD_FAILURE, its text kept in
    private/<id>/failure.json; interrupted, it is marked so, to resume."""
    cells, seeds = spec.plan(kind, only, seeds)
    held = spec.KINDS[kind]["split"] in objective.HELD
    with ledger.lock():
        pins = preflight(ledger, kind, lane, arms, note, farm_usd, pins)
        entry = ledger.charge(kind, {
            "lane": lane, "arms": arms, "commits": [a["sha"] for a in arms], "spec_sha": spec.SPEC_SHA, "pins": pins,
            "subset": spec.subset(kind, cells, seeds), "farm_usd": farm_usd, "tokens": tokens, "note": note,
            "collapse_rule": collapse_rule(arms)})
        hold = ledger.hold(entry["id"]) if held else None
    say(f"{entry['id']} charged ({ledger.left(kind)} {kind} uses left after it)")
    return run_charged(ledger, entry, sides_of, hold, say)


def resumable(ledger, uid, pins=None):
    """Use `uid`'s line, refused unless it is a VALIDATION or TEST use
    marked interrupted, the objective unchanged since it was frozen (`pins`
    objective.pins', by default this checkout's), its collapse rule its
    line's (use_rule) and every line a use."""
    e = ledger.entry(uid)
    if e is None:
        raise Refused(f"{uid}: no such use in {ledger.path}")
    if spec.KINDS[e["kind"]]["split"] not in objective.HELD:
        raise Refused(f"{uid}: only a VALIDATION or TEST use resumes; another use interrupted fails")
    if e.get("status") != "interrupted":
        raise Refused(f"{uid} is {e.get('status')}: only an interrupted use resumes")
    computed = spec.spec_sha()
    if computed != spec.SPEC_SHA:
        raise Refused("spec.py's constants aren't its SPEC_SHA; nothing is run")
    ledger.check_pins(pins or objective.pins(computed))
    use_rule(e)
    if ledger.unreadable():
        raise Refused(f"a line of {ledger.path} isn't a use: nothing runs until it is seen to")
    return e


def resume(ledger, uid, sides_of, pins=None, say=print):
    """Interrupted held use `uid` (resumable's) run again under its id, its
    charge the same: `sides_of` as use's, its `charged` the use's. Its
    ledger entry, done."""
    with ledger.lock():
        e = resumable(ledger, uid, pins)
        hold = ledger.hold(uid)
        if hold is None:
            raise Refused(f"another call runs {uid}")
        ledger.update(e["n"], {"status": "started", "resumed": [*(e.get("resumed") or ()), now()]})
        e = ledger.entry(uid)
    say(f"{uid} resumed under its id, charged once ({e['time']})")
    return run_charged(ledger, e, sides_of, hold, say)


def plan_of(entry):
    """Use `entry`'s cells and seeds: spec.plan's of its kind and subset."""
    sub = entry.get("subset") or {}
    return spec.plan(entry["kind"], sub.get("cells"), sub.get("seeds"))


def score_arms(kind, arms, cells, seeds, sides, cards=True, *, rule):
    """Each judged arm of `arms` (every one but the base, the first)
    against the base over `sides` at `cells` and `seeds`, as `kind`'s split
    judges (objective.score): (results [(name, Judgement, ArmScore or None,
    Scorecard or None)], tables [{arm, judgement, data, arm_score,
    scorecard}], in the arms' order). No scorecard without `cards`. Every
    arm's collapses are counted by `rule`, the use's one rule (use_rule:
    that of all its arms, the diagnostic ones too)."""
    split = spec.KINDS[kind]["split"]
    novel = [c["name"] for c in cells if c.get("tag") == "novel"] if split in objective.HELD else None
    base = arms[0]
    results, tables = [], []
    for a in arms[1:]:
        judged, data = objective.score(cells, sides[base["name"]], sides[a["name"]], split,
                                       spec.INFEASIBLE, f"{a['name']} against {base['name']}", seeds, novel,
                                       collapse_rule=rule)
        card = (scorecard(cells, sides[base["name"]], sides[a["name"]], base["name"], a["name"], rule)
                if cards else None)
        results.append((a["name"], judged, data.arm_score, card))
        tables.append({"arm": a["name"], "judgement": judged.json(), "data": data.json(),
                       "arm_score": data.arm_score.json() if data.arm_score else None,
                       "scorecard": card.json() if card else None})
    return results, tables


def sides_json(sides):
    """`sides` ({arm name: {(cell, seed): (k, src)}}) as JSON keeps them:
    {arm name: [[cell, seed, k, src], ...]}, by cell and seed."""
    return {name: [[c, s, k, src] for (c, s), (k, src) in sorted(side.items())] for name, side in sides.items()}


def json_sides(kept):
    """sides_json's `kept` as sides again."""
    return {name: {(c, s): (k, src) for c, s, k, src in side} for name, side in kept.items()}


def run_charged(ledger, entry, sides_of, hold=None, say=print):
    """A charged use's run, scoring and line, `hold` its run lock (closed
    once its line says how it ended): use's and resume's."""
    kind, arms, n, uid = entry["kind"], entry["arms"], entry["n"], entry["id"]
    cells, seeds = plan_of(entry)
    split = spec.KINDS[kind]["split"]
    began, before = time.monotonic(), entry.get("wall") or 0
    wall = lambda: round(before + time.monotonic() - began, 1)  # noqa: E731
    charged = Charged(ledger, entry)
    try:
        rule = use_rule(entry)
        sides = sides_of(cells, seeds, charged)
        check_ran(arms, sides, cells, seeds)
        results, tables = score_arms(kind, arms, cells, seeds, sides, rule=rule)
        text = view.render(kind, arms[0]["name"], results, rule)
        done = {"status": "done", "wall": wall(), "passed": results[0][1].passed, "collapse_rule": rule,
                "cells": len(cells), "runs": sum(len(s) for s in sides.values()), "view": text,
                **({"reason": None} if "reason" in entry else {})}
        kept = {"id": uid, "arms": arms, "results": tables, "sides": sides_json(sides)}
        if split in objective.HELD:
            done["private"] = str(ledger.keep_private(uid, kept))
        else:
            ledger.keep_scored(uid, kept)
        with ledger.lock():
            ledger.update(n, done)
    except BaseException as e:
        # A held use's failure could quote a cell or a seed: its text is
        # kept privately, and the ledger and the console told only that it
        # failed, or that it was interrupted, to resume.
        interrupted = isinstance(e, KeyboardInterrupt) and split in objective.HELD
        reason = f"{type(e).__name__}: {e}" if not isinstance(e, Refused) else str(e)
        if interrupted:
            reason = HELD_INTERRUPTED
        elif split in objective.HELD:
            ledger.keep_private(uid, {"id": uid, "failure": reason}, "failure.json")
            reason = HELD_FAILURE
        with ledger.lock():
            ledger.update(n, {"status": "interrupted" if interrupted else "failed", "reason": reason[:300],
                              "wall": wall()})
        if interrupted:
            say(f"{uid} interrupted: `bench.py resume {uid}` runs it again under its id, charged once")
        if isinstance(e, KeyboardInterrupt):
            raise
        raise Refused(f"{reason}; {uid} is spent, marked failed in the ledger") from None
    finally:
        if hold is not None:
            os.close(hold)
    return {**entry, **charged.fields, **done}


# --- rebaseline --------------------------------------------------------------------


def is_held(e):
    """Whether use `e` is a VALIDATION or TEST use."""
    return spec.KINDS[e["kind"]]["split"] in objective.HELD


def index(root=None, held=False):
    """Brings the catalog of cache root `root` (the shared one for None) up
    to date with its cache (simlab.catalog's index), its verdicts this
    checkout's verdict.py's: what a re-score reads. The ledger's private
    catalog (`held`) failing is told by the error's kind alone: its text
    could name a held cell or seed. The runs the verdict failed on, which
    no later index names, are said on stderr (simlab.catalog's
    unjudged_lines): the shared catalog's each source's with their
    errors, the private one's their count alone, as its index's warnings
    say counts alone (held_use)."""
    from simlab import suite as lab

    with cache_root(root):
        try:
            cat = lab.catalog()
            got = cat.index(quiet=True, held_use=held)
        except (Exception, SystemExit) as e:
            if held:
                raise Refused(f"the ledger's private catalog's index failed ({type(e).__name__}); nothing is "
                              "written") from None
            if isinstance(e, SystemExit):
                raise Refused(f"the catalog's index failed ({e}); nothing is written") from None
            raise
        for line in cat.unjudged_lines(got, held):
            print(line, file=sys.stderr)


def rows_gone(sides):
    """How many of `sides`' jobs the catalog holds no rows of, as scoring's
    side_jobs reads a side: at the job's source."""
    from simlab import scoring

    ks = sorted({k for side in sides.values() for k, _ in side.values()})
    if not ks:
        return 0
    got = scoring.query(f"SELECT j.k FROM jobs j SEMI JOIN rows r ON r.k = j.k AND r.src = j.src "
                        f"WHERE j.k IN (SELECT unnest([{', '.join(scoring.q(k) for k in ks)}]));")
    return len(set(ks) - {r["k"] for r in got})


def differences(e, kept, got):
    """What of use `e`'s re-score `got` ([{arm, judgement}]) differs from
    its `kept` results: a "<id> <arm>: ..." for each arm whose verdict,
    primary point, primary interval or gate items differ, the numbers but
    a held use's."""
    held = is_held(e)
    was = {r.get("arm"): r.get("judgement") or {} for r in kept}

    def nums(fmt, a, b):
        sa, sb = fmt(a), fmt(b)
        return "" if held else f" {sa} -> {sb}" if sa != sb else f" {a!r} -> {b!r}"

    def ratio(x):
        return f"x{x:.3f}" if isinstance(x, float) else str(x)

    def interval(p):
        return "[" + ", ".join(f"{x:.3f}" if isinstance(x, float) else str(x) for x in p) + "]"

    def word(ok):
        return "-" if ok is None else "pass" if ok else "FAIL"

    out = []
    for r in got:
        if r["arm"] not in was:
            out.append(f"{e['id']} {r['arm']}: no judgement kept")
            continue
        a, b = was[r["arm"]], r["judgement"]
        what = []
        if a.get("passed") != b.get("passed"):
            what.append(f"verdict {'PASS' if a.get('passed') else 'FAIL'} -> {'PASS' if b.get('passed') else 'FAIL'}")
        pa, pb = a.get("primary") or {}, b.get("primary") or {}
        if pa.get("ratio") != pb.get("ratio"):
            what.append("primary point" + nums(ratio, pa.get("ratio"), pb.get("ratio")))
        ia, ib = (pa.get("lo"), pa.get("hi")), (pb.get("lo"), pb.get("hi"))
        if ia != ib:
            what.append("primary interval" + nums(interval, ia, ib))
        items_a, items_b = dict(map(tuple, a.get("items") or ())), dict(map(tuple, b.get("items") or ()))
        for item in [*items_a, *(k for k in items_b if k not in items_a)]:
            if items_a.get(item) != items_b.get(item):
                what.append(f"{'' if item == 'primary' else 'guard '}{item} {word(items_a.get(item))} -> "
                            f"{word(items_b.get(item))}")
        if what:
            out.append(f"{e['id']} {r['arm']}: {', '.join(what)}")
    return out


def rescore_failed(e, error):
    """How use `e`'s re-score failing with `error` is told: a held use's by
    its id and the error's kind alone, whatever the error (its text could
    name a cell or a seed) but a RuleDiffers, another's whole."""
    if is_held(e) and not isinstance(error, RuleDiffers):
        return f"{e['id']}: its re-score failed ({type(error).__name__})"
    if isinstance(error, Refused):
        return str(error)
    return f"{e['id']}: its re-score failed ({type(error).__name__}: {error})"


def rebaselinable(ledger, pins):
    """(the latest header, the names whose pins `pins` change, the done
    uses), refused where rebaseline refuses before it re-scores (the
    module's rules): the pins and the objective's names checked against
    the latest header's, never against this code's alone."""
    head = ledger.header()
    if head is None:
        raise Refused("the objective isn't frozen: `bench.py freeze` comes first; nothing is written")
    changed = pins_changed(head["pins"], pins)
    if not changed:
        raise Refused("every pin is the latest header's: nothing to rebaseline")
    dropped = sorted(set(head["pins"]) - set(pins))
    if dropped:
        raise Refused(f"{', '.join(dropped)} pinned by the latest header, not now: no rebaseline drops a pin; "
                      "nothing is written")
    was = objective_of(head)
    shrunk = sorted(set(was) - set(OBJECTIVE))
    if shrunk:
        raise Refused(f"OBJECTIVE leaves out {', '.join(shrunk)}, which the latest header holds the objective "
                      "itself: no rebaseline shrinks it; nothing is written")
    moved = [k for k in dict.fromkeys([*was, *OBJECTIVE]) if k in head["pins"] and k in changed]
    if moved:
        raise Refused(f"{', '.join(moved)} changed: the objective itself, which no rebaseline moves; "
                      "nothing is written")
    if ledger.unreadable():
        raise Refused(f"a line of {ledger.path} isn't a use: nothing is written until it is seen to")
    entries = ledger.entries()
    started = [e["id"] for e in entries if e.get("status") == "started"]
    if started:
        raise Refused(f"{', '.join(started)} started: a use runs, scoring under the code before (a DEV use "
                      "whose runner was killed outright stays started until its line is seen to); nothing is "
                      "written")
    return head, changed, [e for e in entries if e.get("status") == "done"]


def checkout_of(paths):
    """The git checkout holding pinned `paths` ({name: path})."""
    first = Path(next(iter(paths.values()))).absolute()
    top = git(first if first.is_dir() else first.parent, "rev-parse", "--show-toplevel")
    if top is None:
        raise Refused("the pinned files aren't in a git checkout; nothing is written")
    return Path(top)


@contextlib.contextmanager
def at_commit(repo, commit, say=print):
    """(run, dir): `run(mode, *args)` runs rebaseline_side's `mode` at
    `commit`'s code, in a detached worktree of `repo` at it (removed after),
    and returns its output, which it writes into `dir`: the commit's own
    rebaseline_side.py, or, at a commit older than it, this one with the
    commit's modules first on the path. Its failure is refused, its
    output told only while no held use is done (else by its exit code
    alone)."""
    tmp = Path(tempfile.mkdtemp(prefix="controller-bench-rebaseline-"))
    wt = tmp / "header"
    if git(repo, "worktree", "add", "--detach", "--quiet", str(wt), commit) is None:
        shutil.rmtree(tmp, ignore_errors=True)
        raise Refused(f"the latest header's commit {commit[:12]} can't be checked out of {repo}; nothing is written")
    try:
        own = wt / "hack" / "controller-bench" / "rebaseline_side.py"
        script, code = (own, []) if own.exists() else (SIDE, ["--code", str(own.parent)])
        if code:
            say(f"{commit[:12]} predates rebaseline_side.py: its modules run under this checkout's")

        def run(mode, *args, held=False):
            out = tmp / f"{mode}.json"
            got = subprocess.run([sys.executable, str(script), mode, *map(str, args), str(out), *code], cwd=wt,
                                 env=dict(os.environ, PYTHONDONTWRITEBYTECODE="1"), stdin=subprocess.DEVNULL,
                                 capture_output=True, text=True)
            if got.returncode or not out.exists():
                told = "" if held else ": " + ((got.stderr or got.stdout).strip().splitlines() or [""])[-1]
                raise Refused(f"the rebaseline's {mode} at the header's commit {commit[:12]} failed (exit "
                              f"{got.returncode}){told}; nothing is written")
            return json.loads(out.read_text())

        yield run, tmp
    finally:
        git(repo, "worktree", "remove", "--force", str(wt))
        shutil.rmtree(tmp, ignore_errors=True)


def rebaseline(ledger, reason, pins=None, paths=None, say=print):
    """Takes a pinned file's change (the module's rules), `pins`
    objective.pins' of `paths` (PINNED, this checkout's, by default): the
    pinned files must be HEAD's; the latest header's commit's code
    (at_commit: rebaseline_side's) judges its reference fixture and
    re-scores every done use, the before; this code gives the after, its
    pins, commit, reference judgements and re-scores (each catalog indexed
    first); and the header's commit's code holds them to the header and
    appends the header line (rebaseline_side.decide), which it returns. The
    ledger's lock is held to read and to append, not while it judges and
    re-scores."""
    if not str(reason or "").strip():
        raise Refused("--reason says why the pinned files changed; nothing is written")
    computed = spec.spec_sha()
    if computed != spec.SPEC_SHA:
        raise Refused("spec.py's constants aren't its SPEC_SHA; nothing is written")
    pins = pins or objective.pins(computed, paths)
    # This code's rules first, to spend nothing on a change they refuse;
    # the header's commit's decide.
    with ledger.lock():
        head, changed, done = rebaselinable(ledger, pins)
    if not head.get("commit"):
        raise Refused("the latest header records no commit, whose code would judge the change; nothing is written")
    fields = header_of(pins, paths, say)
    held = any(is_held(e) for e in done)
    with at_commit(checkout_of(paths or objective.PINNED), head["commit"], say) as (run, tmp):
        say(f"judging the reference fixture and re-scoring {len(done)} done uses at the header's commit "
            f"{head['commit'][:12]}")
        run("before", ledger.root, held=held)
        moved, added = [k for k in changed if k in head["pins"]], [k for k in changed if k not in head["pins"]]
        say(f"{', '.join(moved) or 'no pin'} changed" + (f", {', '.join(added)} added" if added else "")
            + f": re-scoring {len(done)} done uses under the code as it is")
        after = {"header": head, "done": [e["id"] for e in done], "fields": fields,
                 "uses": rebaseline_side.rescores(sys.modules[__name__], ledger, done)}
        (tmp / "after.json").write_text(json.dumps(after))
        got = run("decide", ledger.root, tmp / "before.json", tmp / "after.json", reason.strip(), held=held)
    for s in got["said"]:
        say(s)
    if "refused" in got:
        raise Refused(got["refused"])
    return got["record"]


# --- rows already run ------------------------------------------------------------


def env_of(value):
    """A jobs row's env (a MAP) as a dict, however the JSON gives it."""
    if isinstance(value, dict):
        return value
    if isinstance(value, list):
        return {x["key"]: x["value"] for x in value}
    return {}


def file_name(key, text):
    """The file a FILE_KNOBS setting `key`'s value (`text`) is written to
    where a local job runs it (runner.file_cells): named for its digest."""
    return f"{hashlib.sha256(text.encode()).hexdigest()[:16]}.{key.lower()}"


def env_wrong(job, cell, arm, origin, seed):
    """The keys of a job's recorded settings `job` that aren't exactly its
    cell's and arm's, sorted: any key missing, any key more, any value
    other. A local job (`origin` suite) records its cell's settings alone,
    a FILE_KNOBS one the path of the file named for its text (file_name);
    a farm job its cell's, its arm's (no cell's: check_arms) and its seed
    (STRIMS_SIM_SEED)."""
    want = dict(cell) if origin == "suite" else {**cell, **arm, "STRIMS_SIM_SEED": str(seed)}
    wrong = set(want).symmetric_difference(job)
    for k in set(want) & set(job):
        if origin == "suite" and k in spec.FILE_KNOBS:
            if Path(str(job[k])).name != file_name(k, want[k]):
                wrong.add(k)
        elif job[k] != want[k]:
            wrong.add(k)
    return sorted(wrong)


def env_tag(env):
    """The tag a local arm's label ends in (`<label>~<tag>`, as the
    closed-loop screen names one): its settings' digest."""
    return hashlib.sha1(repr(sorted(env.items())).encode()).hexdigest()[:8]


def label_wrong(label, arm):
    """Whether a local job's label (`<label>~<tag>`) isn't arm `arm`'s: its
    tag env_tag of the arm's settings, and no tag for an arm without."""
    tag = ENV_TAG.search(str(label or ""))
    return (tag.group(1) if tag else None) != (env_tag(arm["env"]) if arm["env"] else None)


def rows_sides(exp, labels, kind, arms, only=None, seeds=None):
    """The sides of rows already run: each arm's (by name) the arm `labels`
    gives it of experiment `exp`, or of the one of experiments `exp` (a
    list, each arm's rows in one of them: runs written an arm each) that
    holds it (simlab.scoring.sides), cut to the use's plan (spec.plan:
    `only` and `seeds` a DEV-core use's subset). Refuses a label two of
    them hold, and, before anything is charged, arms check_arms refuses, a
    run of the kind's cells at a seed outside its range, a run of the plan
    missing (check_ran), a label whose tag (env_tag) isn't its arm's
    settings', and a job check_jobs refuses. A local job records its
    cell's settings alone: its arm's settings are its label's tag.
    VALIDATION's and TEST's uses are refused: their rows are the runs the
    runner makes once the use is charged, never rows already run."""
    from simlab import scoring

    if spec.KINDS[kind]["split"] in objective.HELD:
        raise Refused(f"a {kind} use runs its own jobs once it is charged (runner.py), never rows already run; "
                      "nothing is spent")
    check_arms(kind, arms)
    try:
        cells, seeds = spec.plan(kind, only, seeds)
    except Refused as e:
        raise Refused(f"{e}; nothing is spent") from None
    for a in arms:
        tag = ENV_TAG.search(labels[a["name"]])
        if tag and tag.group(1) != env_tag(a["env"]):
            raise Refused(f"{labels[a['name']]} is tagged for other settings than {a['name']}'s; nothing is spent")
    own = {c["name"] for c in spec.cells_of(kind)}
    exps = [exp] if isinstance(exp, str) else list(exp)
    got, held_by = {}, {}
    for x in exps:
        for label, side in scoring.sides(x, sorted(set(labels.values()))).items():
            if not side:
                continue
            if label in got:
                raise Refused(f"{held_by[label]} and {x} both hold arm {label}: an arm's rows are one experiment's; "
                              "nothing is spent")
            got[label], held_by[label] = side, x
    sides = {a["name"]: {key: v for key, v in got.get(labels[a["name"]], {}).items() if key[0] in own}
             for a in arms}
    ran = {key for side in sides.values() for key in side}
    if not ran:
        raise Refused(f"{', '.join(exps)} hold no run of {kind}'s cells under those arms; nothing is spent")
    try:
        spec.check_seeds(kind, sorted({s for _, s in ran}))
    except Refused as e:
        raise Refused(f"{e}; nothing is spent") from None
    want = {(c["name"], s) for c in cells for s in seeds}
    sides = {name: {key: v for key, v in side.items() if key in want} for name, side in sides.items()}
    check_ran(arms, sides, cells, seeds, "; nothing is spent")
    check_jobs(kind, arms, sides, "; nothing is spent")
    return sides


def same_build(commit, sha):
    """Whether a job recorded as run at `commit` ran arm commit `sha`'s
    binary: the same commit, or one of the same build inputs
    (simlab.suite.build_key: a local binary is recorded as built from the
    first commit of its inputs that built it)."""
    return commit == sha or build_key(commit) is not None and build_key(commit) == build_key(sha)


def arms_job(job, sha):
    """Whether catalog job `job` (check_jobs' row: its commit, dirty, origin
    and farm_commits) ran arm commit `sha`'s binary: clean, and of the same
    build (same_build), or a farm job whose key the farm's index holds a
    line of at `sha` (farm_commits). The farm takes a job as done by its
    key alone (farm.py: the binary's sha256, how the worker runs it, the
    job's test and settings) and copies the line it takes under the
    reusing arm's commit, so a job run at another commit whose binary is
    the same bytes (a change outside what the sim links) is that arm's."""
    if job["dirty"]:
        return False
    return same_build(job["commit"], sha) or job["origin"] == "farm" and sha in (job.get("farm_commits") or ())


def reused_counts(kind, job, line):
    """Whether farm job `job` ({key}, an estimate's `taken`) of a use of
    `kind`, taking `line` (the index line farm.py takes it from) as done,
    would count once the use is charged: never in VALIDATION or TEST, which
    score only rows their own run makes once charged (runner.py), and
    elsewhere where the line is the job's key's, which farm.py copies under
    the job's arm's commit (arms_job)."""
    if spec.KINDS[kind]["split"] in objective.HELD:
        return False
    return bool(line.get("key")) and line.get("key") == job.get("key")


@functools.cache
def build_key(sha):
    """strims-sim's build key at commit `sha`, None for no such commit."""
    from simlab import suite as lab

    try:
        return lab.build_key(sha, lab.SIM)
    except (subprocess.CalledProcessError, TypeError):
        return None


def check_jobs(kind, arms, sides, after=""):
    """Refuses a job of `sides` ({arm name: {(cell, seed): (k, src)}},
    `arms` by name) that the catalog lacks, or that isn't its arm's binary
    (arms_job) or its cell's test, seed and settings, the reason ending in
    `after`. Its recorded settings must be exactly its cell's and arm's
    (env_wrong), and a local job's label its arm's (label_wrong)."""
    from simlab import scoring

    cells = {c["name"]: c for c in spec.cells_of(kind)}
    ks = sorted({k for side in sides.values() for k, _ in side.values()})
    jobs = {}
    for i in range(0, len(ks), 500):
        chunk = ", ".join(scoring.q(k) for k in ks[i:i + 500])
        for r in scoring.query(f"SELECT j.k, j.test, j.seed, j.commit, j.dirty, j.env, j.origin, j.stored_arm, "
                               f"(SELECT list(DISTINCT f.commit ORDER BY f.commit) FROM raw.farm_index f "
                               f"WHERE f.k = j.k AND f.commit IS NOT NULL) AS farm_commits "
                               f"FROM jobs j WHERE j.k IN ({chunk});"):
            jobs[r["k"]] = r
    for a in arms:
        for (cell, seed), (k, _) in sorted(sides[a["name"]].items()):
            j, c = jobs.get(k), cells[cell]
            where = f"{a['name']}'s job at {cell}, seed {seed}"
            if j is None:
                raise Refused(f"{where} isn't in the catalog{after}")
            if j["origin"] not in ("suite", "farm"):
                raise Refused(f"{where} is neither a local run's nor a farm run's ({j['origin']}){after}")
            if not arms_job(j, a["sha"]):
                raise Refused(f"{where} ran {str(j['commit'])[:12]}{' dirty' if j['dirty'] else ''}, not "
                              f"{a['sha'][:12]}, and the farm holds no line of its key at {a['sha'][:12]}{after}")
            wrong = env_wrong(env_of(j["env"]), c["env"], a["env"], j["origin"], seed)
            if j["origin"] == "suite" and label_wrong(j["stored_arm"], a):
                wrong.append("its label's settings tag")
            if j["test"] != c["test"] or int(j["seed"]) != seed or wrong:
                raise Refused(f"{where} isn't the cell's run{' (' + ', '.join(wrong[:4]) + ')' if wrong else ''}"
                              f"{after}")
