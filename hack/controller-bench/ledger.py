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
      .lock          held while a call reads or writes the ledger's lines
                     (never while a use runs), waited for LOCK_WAIT_S
      private/<id>/  a VALIDATION or TEST use's own (0600 files): its full
                     tables (tables.json), per cell, which its view never
                     tells; the cache sources its runs made (sources.json);
                     why its runs failed (failure.json); its farm run's
                     output (farm.log) and state (farm/)
      sim-db/        the private cache and lake of VALIDATION's and TEST's
                     rows (SIM_DB_ROOT of their runs and their scoring),
                     never the shared one's
      sim-suite/     the private local runs' work: matrices (farm/), and
                     each use's kept rows, store and outputs (<id>/)

# The rules

- Nothing is charged until the objective is frozen: `freeze` writes the
  header, objective.pins (objective.py's sha256, SPEC_SHA, scoring.sql's
  and metrics.toml's sha256s, GUARD_RATIO), once. A use refuses where any
  of them is no longer what the header froze, and spends nothing.
- Budgets are spec.KINDS': 40 DEV-core uses, 6 DEV-full, 3 VALIDATION, 1
  TEST, 2 of the ceiling. A use is charged (its line written, status
  started) before its arms run or are scored, so a use that crashes, or
  whose call is killed, is spent. A line that isn't a use (torn, or
  edited) stops every charge until it is seen to. A line is written by
  replacing the file, so a killed call leaves no torn one.
- A use's line: n, id (`<kind>-NN`), kind, lane, time, status (started,
  done or failed), arms ([{name, ref, sha, env}], the base first, then the
  judged arm, then any diagnostic ones (DEV and the ceiling alone)),
  commits (the arms' shas), spec_sha, pins, cells and runs, wall (s),
  farm_usd (given, or the runner's: its farm runs' costs lines), tokens
  (given), note, what the runner records (runner.py: `where` it ran, and
  a farm run's name, `farm_run`), and once done, passed and view (the
  designer's: view.py).
- TEST is charged only for an arm a VALIDATION use passed (its sha and
  env).
- A VALIDATION or TEST use scores only the runs it made once charged, in
  the private store: never rows already run (rows_sides refuses it), and
  runner.py refuses a row whose cache source predates the use's charge or
  whose farm line another run wrote.

# A use

`use(ledger, kind, lane, arms, sides_of, ...)` checks (preflight, which a
caller may run first, before it builds anything), charges, then calls
`sides_of(cells, seeds, charged)` for each arm's side ({arm name: {(cell,
seed): (k, src)}}): the seam. `charged` (Charged) is the use's id and
`record(**fields)`, which writes fields into its line at once (a farm
run's cost, as soon as it is known, so a use that fails after keeps it).
bench.py's `use --exp` passes the sides of rows already run (rows_sides,
which checks before anything is charged); runner.py builds and runs the
arms, locally or on the farm, after the charge, and checks its own jobs
the same way (check_jobs: each job its arm's binary, its cell's test and
settings).
"""

import contextlib
import fcntl
import functools
import hashlib
import json
import os
import re
import subprocess
import time
from datetime import datetime, timezone
from pathlib import Path

import objective
import spec
import view
from spec import Refused

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
NAME = "controller-bench"
SHA = re.compile(r"[0-9a-f]{40}")
ENV_TAG = re.compile(r"~([0-9a-f]{8})$")
# Diagnostic arms (beside the base and the judged one) in these kinds alone.
DIAGNOSTIC_KINDS = ("dev-core", "dev-full", "ceiling")
# How long a call waits for the ledger's lock, s: it is held only to read
# and write lines.
LOCK_WAIT_S = 60


def default_root(repo=REPO):
    """controller-bench/ in git's common directory."""
    got = subprocess.run(["git", "-C", str(repo), "rev-parse", "--path-format=absolute", "--git-common-dir"],
                         capture_output=True, text=True)
    if got.returncode:
        raise Refused(f"git doesn't say where {repo}'s common directory is")
    return Path(got.stdout.strip()) / NAME


def now():
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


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

    def header(self):
        return next((e for _, e in self.lines() if e and e["kind"] == "header"), None)

    def entries(self):
        return [e for _, e in self.lines() if e and e["kind"] != "header"]

    def unreadable(self):
        return sum(e is None for _, e in self.lines())

    def of(self, kind):
        return [e for e in self.entries() if e["kind"] == kind]

    def left(self, kind):
        return max(0, spec.KINDS[kind]["budget"] - len(self.of(kind)))

    def write(self, lines):
        """Replaces the file with `lines` (bytes each), synced."""
        tmp = self.path.with_name(self.path.name + ".tmp")
        with open(tmp, "wb") as f:
            f.write(b"".join(x + b"\n" for x in lines))
            f.flush()
            os.fsync(f.fileno())
        os.chmod(tmp, 0o600)
        os.replace(tmp, self.path)
        d = os.open(self.root, os.O_RDONLY)
        try:
            os.fsync(d)
        finally:
            os.close(d)

    def append(self, record):
        self.write([raw for raw, _ in self.lines()] + [json.dumps(record, sort_keys=True).encode()])

    def update(self, n, fields):
        """Fills `fields` into use `n`'s line, the others as they were."""
        self.write([json.dumps({**e, **fields}, sort_keys=True).encode() if e and e.get("n") == n else raw
                    for raw, e in self.lines()])

    # --- the frozen objective --------------------------------------------------

    def freeze(self, pins):
        """Writes the header: `pins` (objective.pins), once, before any use."""
        if self.header() is not None:
            raise Refused("the objective is frozen already")
        if self.lines():
            raise Refused(f"{self.path} has lines and no header: nothing is frozen until they are seen to")
        self.append({"kind": "header", "time": now(), "pins": pins})

    def check_pins(self, pins):
        """Refuses `pins` that aren't the header's."""
        head = self.header()
        if head is None:
            raise Refused("the objective isn't frozen: `bench.py freeze` comes before any use; nothing is spent")
        changed = sorted(k for k in set(head["pins"]) | set(pins) if head["pins"].get(k) != pins.get(k))
        if changed:
            raise Refused(f"{', '.join(changed)} changed since the objective was frozen; nothing is spent")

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
        d = self.private_of(uid)
        path = d / name
        tmp = d / f".{name}.tmp"
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w") as f:
            json.dump(tables, f, indent=1, sort_keys=True)
            f.write("\n")
        os.replace(tmp, path)
        return path


def arm(name, ref, env=None, repo=REPO):
    """An arm: {name, ref, sha, env}, `ref` resolved in `repo`."""
    got = subprocess.run(["git", "-C", str(repo), "rev-parse", "--verify", "--quiet", "--end-of-options",
                          f"{ref}^{{commit}}"], capture_output=True, text=True)
    if got.returncode or not SHA.fullmatch(got.stdout.strip()):
        raise Refused(f"{ref}: no such commit")
    return {"name": name, "ref": ref, "sha": got.stdout.strip(), "env": dict(env or {})}


def check_arms(kind, arms):
    names = [a["name"] for a in arms]
    if len(arms) < 2:
        raise Refused("a use takes the base and an arm at least; nothing is spent")
    if len(set(names)) != len(names):
        raise Refused("two arms share a name; nothing is spent")
    if len(arms) > 2 and kind not in DIAGNOSTIC_KINDS:
        raise Refused(f"a {kind} use takes the base and one arm alone; nothing is spent")
    for a in arms:
        if not SHA.fullmatch(a.get("sha") or "") or not isinstance(a.get("env"), dict):
            raise Refused(f"{a.get('name')}: an arm is a name, a commit's sha and its settings; nothing is spent")


def validated(ledger, candidate):
    """Whether a VALIDATION use passed `candidate` (its sha and env)."""
    return any(e.get("status") == "done" and e.get("passed") and len(e.get("arms") or ()) > 1
               and (e["arms"][1]["sha"], e["arms"][1]["env"]) == (candidate["sha"], candidate["env"])
               for e in ledger.of("validation"))


def scorecard(cells, base, arm, base_name, arm_name):
    """The scorecard of side `arm` against side `base` over the cells both
    ran, as suite.py prints one (each cell's moved metrics and the shown
    ones)."""
    from simlab import scoring

    both = {c for c, _ in base} & {c for c, _ in arm}
    return scoring.scorecard([c for c in cells if c["name"] in both], base, arm, base_name, arm_name)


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
    if kind == "test" and not validated(ledger, arms[1]):
        raise Refused(f"no VALIDATION use passed {arms[1]['name']} at {arms[1]['sha'][:12]} with its settings; "
                      "nothing is spent")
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


def use(ledger, kind, lane, arms, sides_of, note, farm_usd, tokens=None, pins=None, say=print):
    """One use of `kind` by `lane` of `arms` (the base first, then the
    judged arm): its ledger entry, done. `sides_of(cells, seeds, charged)`
    gives each arm's side by its name, called once the use is charged.
    `pins` are objective.pins' (by default this checkout's). The ledger's
    lock is held to charge it and to write its line, not while it runs."""
    cells = spec.cells_of(kind)
    split = spec.KINDS[kind]["split"]
    with ledger.lock():
        pins = preflight(ledger, kind, lane, arms, note, farm_usd, pins)
        began = time.monotonic()
        entry = ledger.charge(kind, {
            "lane": lane, "arms": arms, "commits": [a["sha"] for a in arms], "spec_sha": spec.SPEC_SHA, "pins": pins,
            "farm_usd": farm_usd, "tokens": tokens, "note": note})
    n, uid = entry["n"], entry["id"]
    say(f"{uid} charged ({ledger.left(kind)} {kind} uses left after it)")
    charged = Charged(ledger, entry)
    try:
        sides = sides_of(cells, spec.seeds_of(kind), charged)
        ran = {(c, s) for side in sides.values() for c, s in side}
        spec.check_use(kind, sorted({c for c, _ in ran}), sorted({s for _, s in ran}))
        results, tables = [], []
        base = arms[0]
        for a in arms[1:]:
            judged, data = objective.score(cells, sides[base["name"]], sides[a["name"]], split,
                                           spec.INFEASIBLE, f"{a['name']} against {base['name']}")
            card = scorecard(cells, sides[base["name"]], sides[a["name"]], base["name"], a["name"])
            results.append((a["name"], judged, data.arm_score, card))
            tables.append({"arm": a["name"], "judgement": judged.json(), "data": data.json(),
                           "arm_score": data.arm_score.json() if data.arm_score else None,
                           "scorecard": card.json() if card else None})
        text = view.render(kind, base["name"], results)
        done = {"status": "done", "wall": round(time.monotonic() - began, 1), "passed": results[0][1].passed,
                "cells": len({c for c, _ in ran}), "runs": sum(len(s) for s in sides.values()), "view": text}
        if split in objective.HELD:
            done["private"] = str(ledger.keep_private(uid, {"id": uid, "arms": arms, "results": tables}))
        with ledger.lock():
            ledger.update(n, done)
    except BaseException as e:
        # Outside DEV a failure's text could quote a cell.
        reason = (str(e) if isinstance(e, Refused) else type(e).__name__ if split in objective.HELD
                  else f"{type(e).__name__}: {e}")
        with ledger.lock():
            ledger.update(n, {"status": "failed", "reason": reason[:300],
                              "wall": round(time.monotonic() - began, 1)})
        if isinstance(e, KeyboardInterrupt):
            raise
        raise Refused(f"{reason}; {uid} is spent, marked failed in the ledger") from None
    return {**entry, **charged.fields, **done}


# --- rows already run ------------------------------------------------------------


def env_of(value):
    """A jobs row's env (a MAP) as a dict, however the JSON gives it."""
    if isinstance(value, dict):
        return value
    if isinstance(value, list):
        return {x["key"]: x["value"] for x in value}
    return {}


def env_wrong(job, cell, arm, keys):
    """The keys of a job's recorded settings `job` that aren't its cell's
    and arm's, sorted: each of the cell's (but FILE_KNOBS') must be the
    cell's value, or the arm's where the arm sets it (a farm job records
    both, a local job its cell's alone), and each of `keys` (every key an
    arm sets) the arm's value or, where the job records none, unset."""
    wrong = [k for k, v in cell.items() if k not in spec.FILE_KNOBS and job.get(k) not in (v, arm.get(k, v))]
    return sorted(wrong + [k for k in keys - set(cell) if job.get(k, arm.get(k)) != arm.get(k)])


def env_tag(env):
    """The tag a local arm's label ends in (`<label>~<tag>`, as the
    closed-loop screen names one): its settings' digest."""
    return hashlib.sha1(repr(sorted(env.items())).encode()).hexdigest()[:8]


def rows_sides(exp, labels, kind, arms):
    """The sides of rows already run: each arm's (by name) the arm `labels`
    gives it of experiment `exp` (simlab.scoring.sides), cut to `kind`'s
    cells. Refuses, before anything is charged, a run at a seed outside
    the kind's range, a label whose tag (env_tag) isn't its arm's
    settings', and a job check_jobs refuses. A local job records its
    cell's settings alone: its arm's settings are its label's word.
    VALIDATION's and TEST's uses are refused: their rows are the runs the
    runner makes once the use is charged, never rows already run."""
    from simlab import scoring

    if spec.KINDS[kind]["split"] in objective.HELD:
        raise Refused(f"a {kind} use runs its own jobs once it is charged (runner.py), never rows already run; "
                      "nothing is spent")
    for a in arms:
        tag = ENV_TAG.search(labels[a["name"]])
        if tag and tag.group(1) != env_tag(a["env"]):
            raise Refused(f"{labels[a['name']]} is tagged for other settings than {a['name']}'s; nothing is spent")
    cells = {c["name"]: c for c in spec.cells_of(kind)}
    got = scoring.sides(exp, sorted(set(labels.values())))
    sides = {a["name"]: {key: v for key, v in got.get(labels[a["name"]], {}).items() if key[0] in cells}
             for a in arms}
    ran = {key for side in sides.values() for key in side}
    if not ran:
        raise Refused(f"{exp} holds no run of {kind}'s cells under those arms; nothing is spent")
    try:
        spec.check_use(kind, sorted({c for c, _ in ran}), sorted({s for _, s in ran}))
    except Refused as e:
        raise Refused(f"{e}; nothing is spent") from None
    check_jobs(kind, arms, sides, "; nothing is spent")
    return sides


def same_build(commit, sha):
    """Whether a job recorded as run at `commit` ran arm commit `sha`'s
    binary: the same commit, or one of the same build inputs
    (simlab.suite.build_key: a local binary is recorded as built from the
    first commit of its inputs that built it)."""
    return commit == sha or build_key(commit) is not None and build_key(commit) == build_key(sha)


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
    (same_build, clean) or its cell's test and settings, the reason ending
    in `after`. A job's recorded settings hold its cell's (but
    FILE_KNOBS', whose value is a file's path where it ran); a farm job's
    hold its arm's too, and every key an arm sets must be the arm's value
    or unset there."""
    from simlab import scoring

    cells = {c["name"]: c for c in spec.cells_of(kind)}
    ks = sorted({k for side in sides.values() for k, _ in side.values()})
    jobs = {}
    for i in range(0, len(ks), 500):
        chunk = ", ".join(scoring.q(k) for k in ks[i:i + 500])
        for r in scoring.query(f"SELECT k, test, seed, commit, dirty, env FROM jobs WHERE k IN ({chunk});"):
            jobs[r["k"]] = r
    keys = {k for a in arms for k in a["env"]}
    for a in arms:
        for (cell, seed), (k, _) in sorted(sides[a["name"]].items()):
            j, c = jobs.get(k), cells[cell]
            where = f"{a['name']}'s job at {cell}, seed {seed}"
            if j is None:
                raise Refused(f"{where} isn't in the catalog{after}")
            if j["dirty"] or not same_build(j["commit"], a["sha"]):
                raise Refused(f"{where} ran {str(j['commit'])[:12]}{' dirty' if j['dirty'] else ''}, not "
                              f"{a['sha'][:12]}{after}")
            wrong = env_wrong(env_of(j["env"]), c["env"], a["env"], keys)
            if j["test"] != c["test"] or int(j["seed"]) != seed or wrong:
                raise Refused(f"{where} isn't the cell's run{' (' + ', '.join(wrong[:4]) + ')' if wrong else ''}"
                              f"{after}")
