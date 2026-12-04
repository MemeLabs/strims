# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The controller bench's runner: builds and runs a use's arms, locally or
on the sim farm, and hands their sides to ledger.use, which charges the use
before they run and scores them with objective.py. bench.py's `use` is its
command line.

  use(ledger, kind, lane, arms, note, where=None, only=None, seeds=None,
      tokens=None, slots=SLOTS, mem_gib=MEM_GIB, farm_args=(), yes=False,
      say=print) -> the use's ledger entry, done; None for a farm use only
                 quoted (nothing spent)
  plan(kind, only=None, seeds=None) -> (cells, seeds)
                 a use's cells and seeds, refused unless they are its kind's
  parse_seeds(text) -> [seed]
                 "7001-7004", "7001,7003" or a mix

Before anything is charged: the ledger's preflight (frozen pins, budget,
TEST's validated arm), the cells and seeds checked against the kind's
(spec.check_use), and every arm's commit built. A use runs every cell at
every seed under every arm, all of them or it fails (spent), and its jobs
are checked as rows already run are (ledger.check_jobs: each its arm's
binary, its cell's test and settings).

# Where

- local (dev-core's default): simlab.suite's base_binary builds each
  commit's strims-sim once (target/sim-suite/bin, by its build inputs), and
  run_cells runs the jobs, resumably: kept rows aren't run again. An arm
  with settings runs under its binary's label tagged with their digest
  (`<label>~<ledger.env_tag>`, as the closed-loop screen named them): a
  local job records its cell's settings alone.
- farm (every other kind's default): each arm's matrices (simlab.suite's
  write_matrices, a matrix a cell, the arm its one --refs arm, its settings
  in every cell's [env]), every arm's in one `farm.py run` of the main
  checkout's farm.py. Before anything is charged `farm.py build` builds the
  arms and `farm.py estimate` quotes the run, which is printed; without
  `yes` that is all, and nothing is spent. Once the run ends the use
  records its farm_usd (its costs.jsonl lines since it started: EC2 and
  the run's S3) and the run's name, and its rows are pulled
  (simlab.suite's farm_jobs). `farm_args` go to farm.py's run and estimate
  (`--local` runs the matrices here, without AWS).
- A cell with a FILE_KNOBS setting (a chain's topology, its value the
  file's text) runs locally wherever the use runs: the runner writes the
  text into a file named for its digest and sets the knob to the file's
  path. A farm job takes no files ([files] is the testbed matrices').

# Where the rows go

DEV's (dev-core, dev-full, the ceiling) go to the shared cache and lake
(SIM_DB_ROOT's, by default the main checkout's target/sim-db), as any suite
run's do, their kept rows to the checkout's target/sim-suite.

VALIDATION's and TEST's go to the ledger's private store alone (ledger.py's
files). SIM_DB_ROOT is its sim-db/ for the whole use: the cache its runs
fold into, the catalog that indexes and scores them, and a --local farm
run's flushes. Its local runs keep their rows, store and outputs in
sim-suite/<id>/, a dir of the use's own; its farm matrices are written to
sim-suite/farm/, with no index in the shared farm-runs/, so the shared
catalog never names their cells. Its farm run's flushes land in S3, which
is shared and keeps them a week under the run's name: the runner pulls
them into the private cache alone, then moves the run's state (the farm's
target/sim-farm/<matrix>/ dirs, whose index lines name the flushes, and
the run's own dir) into private/<id>/farm/, so no shared index, `simdb.py
fetch` or suite.py pull names them after, and no later run reuses its
lines. While the run runs, its index lines are in the farm's state, where
a shared `simdb.py index` reads them as metadata (a job's settings, trace
and flush), never its tables: only a pull brings a flush's rows into a
lake, and only one naming the run would.

A held use scores only rows it made once charged: every row's cache source
must be new to the private cache since the charge (the sources it found
there then can't count), and every farm line must be its own run's (its
flush that run's, its line written since the charge, never a line farm.py
reused from another run); the sources are kept in private/<id>/
sources.json. Its failures and refused jobs, which name cells, go to
private/<id>/failure.json, the ledger and the console told only that the
runs failed, and its farm run's output (whose end report gives each
matrix's numbers, a cell's) to private/<id>/farm.log.
"""

import contextlib
import hashlib
import json
import os
import shutil
import subprocess
import sys
from datetime import datetime
from pathlib import Path

import ledger as ledger_lib
import objective
import spec
from spec import Refused
from simlab import store
from simlab import suite as lab

# Local runs: every core but one, as suite.py's, and the memory they take.
SLOTS = max(1, (os.cpu_count() or 2) - 1)
MEM_GIB = 40
WHERE = ("local", "farm")


def default_where(kind):
    return "local" if kind == "dev-core" else "farm"


def parse_seeds(text):
    """Seeds as `text` gives them: comma-separated, each N or FIRST-LAST."""
    out = []
    for part in filter(None, (p.strip() for p in str(text).split(","))):
        first, dash, last = part.partition("-")
        try:
            out += list(range(int(first), int(last) + 1)) if dash else [int(first)]
        except ValueError:
            raise Refused(f"{text}: seeds are N or FIRST-LAST, comma-separated") from None
    return out


def plan(kind, only=None, seeds=None):
    """A use's cells (its kind's, `only` those named) and seeds (its kind's,
    or `seeds`), refused unless they are its kind's."""
    seeds = sorted(set(seeds)) if seeds else spec.seeds_of(kind)
    spec.check_use(kind, sorted(set(only)) if only else [c["name"] for c in spec.cells_of(kind)], seeds)
    cells = [c for c in spec.cells_of(kind) if not only or c["name"] in set(only)]
    return cells, seeds


def is_held(kind):
    return spec.KINDS[kind]["split"] in objective.HELD


def own_dir(path):
    """`path`, made a dir only its owner reads."""
    path.mkdir(parents=True, exist_ok=True, mode=0o700)
    os.chmod(path, 0o700)
    return path


def file_cells(cells, where):
    """`cells` with each FILE_KNOBS value (a file's text) written into a
    file of `where`/files/ named for its digest, the knob its path."""
    out = []
    for c in cells:
        env = dict(c["env"])
        for k in spec.FILE_KNOBS:
            if k in env:
                text = env[k].encode()
                path = own_dir(where / "files") / f"{hashlib.sha256(text).hexdigest()[:16]}.{k.lower()}"
                if not path.exists():
                    tmp = path.with_name(path.name + ".tmp")
                    tmp.write_bytes(text)
                    tmp.replace(path)
                env[k] = str(path)
        out.append({**c, "env": env})
    return out


def has_file_knob(c):
    return any(k in c["env"] for k in spec.FILE_KNOBS)


def at(text):
    """An ISO time as a datetime; None for none."""
    try:
        return datetime.fromisoformat(text) if text else None
    except ValueError:
        return None


# --- local runs ----------------------------------------------------------------


class Local:
    """A use's local runs: each arm's binary (built at construction) and
    label, and run(work), each arm's side and the failures."""

    def __init__(self, cells, seeds, arms, slots, mem_gib, say):
        self.cells, self.arms, self.slots, self.mem_gib = cells, arms, slots, mem_gib
        self.labels, self.runs = {}, {}
        built = {}
        for a in arms:
            if a["sha"] not in built:
                built[a["sha"]] = lab.base_binary(a["sha"], lab.SIM, False)
            label, bin_dir = built[a["sha"]]
            if a["env"]:
                label += "~" + ledger_lib.env_tag(a["env"])
            self.labels[a["name"]] = label
            self.runs[label] = (bin_dir, lambda c: seeds, lab.SIM, dict(a["env"]))
        say(f"local: {len(cells)} cells x {len(seeds)} seeds x {len(arms)} arms "
            f"({len(cells) * len(seeds) * len(self.runs)} runs at most)")

    def run(self, work):
        rows, failures = lab.run_cells(file_cells(self.cells, work), self.runs, self.slots, self.mem_gib, work=work)
        return {a["name"]: rows.get(self.labels[a["name"]], {}) for a in self.arms}, failures


# --- the farm --------------------------------------------------------------------


def farm_py():
    """The main checkout's farm.py, which keeps the farm's config and state."""
    return lab.farm_root() / "hack" / "sim-farm" / "farm.py"


def farm(*args, capture=False, log=None):
    """farm.py with `args`: its output captured, written to file `log`, or
    as it comes."""
    if log is not None:
        with open(log, "a") as f:
            return subprocess.run([sys.executable, str(farm_py()), *map(str, args)], stdin=subprocess.DEVNULL,
                                  stdout=f, stderr=subprocess.STDOUT, text=True)
    return subprocess.run([sys.executable, str(farm_py()), *map(str, args)], stdin=subprocess.DEVNULL,
                          capture_output=capture, text=True)


def cost_since(run, began):
    """What farm run `run` cost from `began` (a datetime) on: its
    costs.jsonl lines' EC2 and S3, in USD; 0 for none (a --local run writes
    none)."""
    total = 0.0
    try:
        lines = (store.farm_state() / "costs.jsonl").read_text().splitlines()
    except OSError:
        return total
    for line in lines:
        try:
            r = json.loads(line)
        except ValueError:
            continue
        if run is None or r.get("run") != run or (at(r.get("began")) or began) < began:
            continue
        total += (r.get("cost") or 0) + ((r.get("s3") or {}).get("cost") or 0)
    return total


class Farm:
    """A use's farm run: each arm's matrices (written at construction),
    build(), quote(), and run(charged), each arm's side."""

    def __init__(self, cells, seeds, arms, held, work, farm_args, say):
        self.arms, self.held, self.farm_args, self.say = arms, held, list(farm_args), say
        self.of = {}  # arm name -> (its matrices' run name, its cells in their order, its index)
        paths = {}
        for a in arms:
            arm_cells = [{**c, "env": {**c["env"], **a["env"]}} for c in cells]
            m = lab.write_matrices(arm_cells, seeds, arms={a["name"]: a["sha"]}, work=work, place=not held)
            self.of[a["name"]] = (m.name, arm_cells, m.index)
            paths.update(dict.fromkeys(x.path for x in m.matrices))
        self.matrices = list(paths)
        self.run_name = None
        say(f"farm: {len(cells)} cells x {len(seeds)} seeds x {len(arms)} arms, {len(self.matrices)} matrices")

    def build(self):
        got = farm("build", *self.matrices)
        if got.returncode:
            raise Refused(f"farm.py build exited {got.returncode}; nothing is spent")

    def quote(self):
        """farm.py estimate's quote, printed; its JSON."""
        got = farm("estimate", "--json", *self.matrices, *self.farm_args, capture=True)
        if got.stderr.strip():
            self.say(got.stderr.rstrip())
        if got.returncode:
            raise Refused(f"farm.py estimate exited {got.returncode}; nothing is spent")
        est = json.loads(got.stdout)
        self.say(f"quote: {est.get('jobs')} jobs ({est.get('have_rows') or 0} with rows), about "
                 f"{(est.get('wall_s') or 0) / 60:.0f} min, ${est.get('cost') or 0:.2f} EC2 + "
                 f"${est.get('s3_cost') or 0:.2f} S3")
        return est

    def run(self, charged, private=None):
        """Runs the matrices as one farm run, records its cost and name, and
        gives each arm's side. A held run (`private` its use's private dir)
        logs to private/farm.log, whose end report tells each matrix's (a
        cell's) numbers, its lines must be its own (the module's docs), and
        its state goes to private/farm/ once its rows are pulled."""
        began = at(charged.time)
        if not self.held:
            for name, _, index in self.of.values():
                lab.place_index(name, index, True)
        log = None if private is None else private / "farm.log"
        if log is not None:
            self.say(f"the farm run logs to {log}")
        code = None
        try:
            code = farm("run", *self.matrices, *self.farm_args, log=log).returncode
        finally:
            names = {Path(p).stem for p in self.matrices}
            self.run_name = next((r for r, ms in store.farm_runs().items() if set(ms) == names), None)
            charged.record(farm_usd=round(cost_since(self.run_name, began), 4), farm_run=self.run_name)
        try:
            if code:
                raise Refused(f"farm.py run exited {code}")
            sides = {}
            for a in self.arms:
                name, cells, _ = self.of[a["name"]]
                jobs = lab.farm_jobs(name, cells)
                if self.held:
                    self.own(jobs, began)
                rows, clash = lab.by_arm(jobs, None)
                if clash:
                    raise Refused(f"{name}: an arm holds two jobs at one cell and seed")
                sides[a["name"]] = rows.get(a["name"], {})
            return sides
        except SystemExit as e:
            raise Refused(f"the farm run's rows: {e}") from None
        finally:
            if self.held and private is not None:
                self.keep_state(private / "farm")

    def own(self, jobs, began):
        """Refuses a job line of `jobs` (farm_jobs') that isn't this run's:
        its flush another run's, or its line written before `began`."""
        for c, seed, rec in jobs:
            parts, written = str(rec.get("src") or "").split("/"), at(rec.get("at"))
            if parts[:2] != ["farm", self.run_name] or written is None or written < began:
                raise Refused(f"{c['name']}, seed {seed}: its farm line is another run's ({rec.get('src')}, "
                              f"{rec.get('at')})")

    def keep_state(self, dest):
        """Moves the run's state (its matrices' dirs and its own) out of the
        farm's state into `dest`."""
        state = store.farm_state()
        own_dir(dest)
        for name in sorted({Path(p).stem for p in self.matrices} | ({self.run_name} if self.run_name else set())):
            if (state / name).is_dir():
                shutil.move(str(state / name), str(dest / name))


# --- a use ---------------------------------------------------------------------------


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


def use(ledger, kind, lane, arms, note, where=None, only=None, seeds=None, tokens=None, slots=SLOTS,
        mem_gib=MEM_GIB, farm_args=(), yes=False, say=print):
    """One use of `kind` by `lane` of `arms` (ledger.arm's, the base first),
    run `where` (local or farm, default_where's by default): the module's
    docs. Returns its ledger entry, or None when a farm use is only quoted
    (without `yes`)."""
    where = where or default_where(kind)
    if where not in WHERE:
        raise Refused(f"{where}: a use runs local or farm")
    ledger_lib.preflight(ledger, kind, lane, arms, note, 0.0)
    cells, seeds = plan(kind, only, seeds)
    held = is_held(kind)
    if held:
        own_dir(ledger.root)
        own_dir(ledger.sim_db)
    with cache_root(ledger.sim_db if held else None):
        return run_use(ledger, kind, lane, arms, note, where, cells, seeds, held, tokens, slots, mem_gib, farm_args,
                       yes, say)


def run_use(ledger, kind, lane, arms, note, where, cells, seeds, held, tokens, slots, mem_gib, farm_args, yes, say):
    """use's work, its cache root set."""
    here = [c for c in cells if where == "local" or has_file_knob(c)]
    away = [c for c in cells if c not in here]
    if away and here:
        say(f"{len(here)} cells set a file (spec.FILE_KNOBS), which a farm job can't take: they run here")
    local = Local(here, seeds, arms, slots, mem_gib, say) if here else None
    remote = (Farm(away, seeds, arms, held, own_dir(ledger.root / "sim-suite") if held else None, farm_args, say)
              if away else None)
    if remote:
        remote.build()
        remote.quote()
        if not yes:
            say("quoted; nothing is spent: --yes launches it")
            return None

    def sides_of(_cells, _seeds, charged):
        charged.record(where=" and ".join(w for w, x in (("farm", remote), ("local", local)) if x))
        before = set(store.sources(None)) if held else set()
        try:
            sides = run(charged)
            if held:
                ledger.keep_private(charged.id, {"id": charged.id, "sources": own_sources(sides, before)},
                                    "sources.json")
            return sides
        except Refused as e:
            if not held:
                raise
            ledger.keep_private(charged.id, {"failure": str(e)}, "failure.json")
            raise Refused("the use's runs failed; why is in the private store") from None

    def run(charged):
        sides = {a["name"]: {} for a in arms}
        failures = []
        if remote:
            for name, side in remote.run(charged, ledger.private_of(charged.id) if held else None).items():
                sides[name].update(side)
        if local:
            got, failures = local.run(own_dir(ledger.root / "sim-suite" / charged.id) if held else lab.WORK)
            for name, side in got.items():
                sides[name].update(side)
        want = len(cells) * len(seeds)
        short = {name: want - len(side) for name, side in sides.items() if len(side) < want}
        if failures or short:
            shown = "; ".join(failures[:5]) + (f" (and {len(failures) - 5} more)" if len(failures) > 5 else "")
            raise Refused(f"{len(failures)} runs failed" + (f": {shown}" if failures else "")
                          + (f"; runs missing by arm: {short}" if short else ""))
        ledger_lib.check_jobs(kind, arms, sides)
        return sides

    return ledger_lib.use(ledger, kind, lane, arms, sides_of, note, 0.0, tokens, say=say)


def own_sources(sides, before):
    """The cache sources of `sides`' rows, sorted; refused where any is one
    of `before` (the cache's when the use was charged)."""
    srcs = sorted({src for side in sides.values() for _, src in side.values()})
    old = [s for s in srcs if s in before]
    if old:
        raise Refused(f"{len(old)} of the rows' sources were in the private cache before the use was charged: "
                      f"{', '.join(old[:3])}")
    return srcs
