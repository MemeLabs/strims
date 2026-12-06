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
  resume(ledger, uid, slots=SLOTS, mem_gib=MEM_GIB, farm_args=(), yes=False,
         say=print) -> interrupted VALIDATION or TEST use `uid`'s entry,
                 run again under its id to its end, charged once; None
                 when only quoted
  recover(ledger, say=print)
                 what killed runners left (below); every use and resume
                 does it first
  parse_seeds(text) -> [seed]
                 "7001-7004", "7001,7003" or a mix

Before anything is charged: no STRIMS_SIM_* variable in the runner's own
environment (a local job inherits it, and would run other settings than
its cell's and arm's), recover(), the ledger's preflight (frozen pins,
budget, TEST's validated base and arm), the use's plan (spec.plan: every
cell of its kind at every seed, or a DEV-core use's declared subset,
`only` and `seeds`), and every arm's commit built. A use runs every cell
of its plan at every seed under every arm, all of them or it fails
(spent), and its jobs are checked as rows already run are
(ledger.check_jobs: each its arm's binary, its cell's test and exactly its
cell's and arm's settings).

# Where

A use's runs are one experiment of the catalog that indexes them, holding
every arm it compares, but for each place's caveats below.

- local (dev-core's default): simlab.suite's base_binary builds each
  commit's strims-sim once (target/sim-suite/bin, by its build inputs), and
  one run_cells invocation runs every arm's jobs, resumably: kept rows
  aren't run again. An arm with settings runs under its binary's label
  tagged with their digest (`<label>~<ledger.env_tag>`, as the closed-loop
  screen named them): a local job records its cell's settings alone, its
  arm's being its label's tag. The invocation is the catalog's experiment
  (its cache source, suite/<worktree>/<inv>), the labels its arms; a kept
  row stays in the experiment of the invocation that ran it, and a use
  whose rows were all kept makes no experiment of its own.
- farm (every other kind's default): one `farm.py run` of the main
  checkout's farm.py over the use's matrices (simlab.suite's
  write_matrices, a matrix a cell), every arm an arm of each, under its
  name; an arm with settings is a table of its commit and settings
  (`name = { ref = "SHA", env = { KEY = "VALUE" } }`), which farm.py lays
  over the cell's [env], its jobs, ids and keys those of the settings in
  [env]. The catalog indexes the run as one experiment by its index in
  the shared farm-runs/, the arms' names its arm labels; a held use's run
  has none there (below), so no catalog makes it an experiment. Before
  anything is charged `farm.py build` builds the arms and `farm.py
  estimate` quotes the run, which is printed; without `yes` that is all,
  and nothing is spent. The quote names every job farm.py would take as
  done and the line it takes (its `taken`), and each is decided then, by
  the farm's own key (ledger.reused_counts): a DEV row counts where the
  line is the job's key's, which the run copies under the arm's commit
  and the job check takes (ledger.arms_job), a held use's never. A run
  with any row that wouldn't count is fresh (farm.py --fresh: no other
  run's line is taken), and a held use's always is, so a use never fails
  after its charge for a row it couldn't count. Once the run ends the use
  records its farm_usd (its costs.jsonl lines since it started: EC2 and
  the run's S3) and the run's name, and its rows are pulled
  (simlab.suite's farm_jobs), each arm's side its jobs under its name
  (simlab.suite's by_arm). `farm_args` go to farm.py's run and estimate
  (`--local` runs the matrices here, without AWS).
- A cell with a FILE_KNOBS setting (a chain's topology, its value the
  file's text) runs locally wherever the use runs: the runner writes the
  text into a file named for its digest and sets the knob to the file's
  path. A farm job takes no files ([files] is the testbed matrices'). A
  farm use with such cells is two experiments: its farm run's and its
  local invocation's.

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
target/sim-farm/<matrix>/ dirs, whose index and pending lines name the
flushes, with each one's farm.log, and the run's own dir) into
private/<id>/farm/, whether the run ends, fails or is interrupted, so no
shared index, `simdb.py fetch` or suite.py pull names them after. While
the run runs, its index lines are in the farm's state, where a shared
`simdb.py index` reads them as metadata (a job's settings, trace and
flush), never its tables: only a pull brings a flush's rows into a lake,
and only one naming the run would.

A held use's matrices are named for it once it is charged: their run's
name by their inputs (simlab.suite's write_matrices), then
`-<id>-<digest>`, the digest of the ledger's path, the use's id and its
charge (own_names). No other run's matrices, of this ledger or another,
share their names, and its run is fresh (farm.py --fresh), so farm.py
takes no other run's line as done, though another run's job shares a
key. A resumed use's matrices are its first run's, whose lines it takes,
while write_matrices names their inputs as it did (Interrupts, below).
They are listed in private/<id>/farm.json before farm.py runs.

A held use scores only rows it made once charged: every row's cache source
must be new to the private cache since the charge (the sources it found
there then, kept in private/<id>/before.json, can't count), and every farm
line must be its own run's (its flush that run's, its line written since
the charge, never a line farm.py reused from another run); the sources are
kept in private/<id>/sources.json. Its failures and refused jobs, which
name cells, go to private/<id>/failure.json, the ledger and the console
told only that the use failed (ledger.use), and its farm run's output
(whose end report gives each matrix's numbers, a cell's) to
private/<id>/farm.log. Its index is of the private cache under the
ledger's sim-db/, a lake other than the main checkout's, whose verdicts
are that lake's own (simlab.catalog.owns): none goes to a checkout's
private copy (target/sim-db-private), and of the runs the verdict
failed on it says how many alone, never their keys or errors
(simlab.suite's index_catalog).

# Interrupts

farm.py run runs in a session of its own, so a terminal's ^C reaches the
runner alone. A SIGINT or a SIGTERM to the runner (interruptible) stops
it as `farm.py stop` does: one SIGINT to the farm.py, then a wait while it
cleans up (its jobs given back, its flushes landed, its instances
terminated), however many signals come meanwhile; then the run's state
moves into private/<id>/farm/ and the use is marked interrupted
(ledger.py). A held use interrupted, its runner killed outright included,
resumes under its own id, charged once (`resume`): its matrices are named
again (own_names), the state kept in private/<id>/farm/ of the matrices of
those names and of their runs goes back into the farm's, every other dir
kept there staying where it is, and farm.py takes the jobs whose lines it
holds as done and runs the others. Their names are the first run's unless
write_matrices names their inputs otherwise (a change to the cells, or to
its name's key, between the interrupt and the resume: hack/simlab isn't
pinned); then the resumed run takes none of the first's lines and runs
those jobs again, charged once as ever, and the first run's state stays in
private/<id>/farm/. Local jobs resume from their kept rows in
sim-suite/<id>/.

recover() takes what a killed runner left (each held use's run lock in its
private dir free, ledger.py): the state of its farm run (of the matrices
private/<id>/farm.json lists, its last run's) left in the farm's, once no
farm.py runs it (a live run is named and left: `farm.py stop RUN` stops
it), moves into its private dir, and a use left started is marked
interrupted.
"""

import contextlib
import fcntl
import hashlib
import json
import os
import shutil
import signal
import subprocess
import sys
import threading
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
                path = own_dir(where / "files") / ledger_lib.file_name(k, env[k])
                if not path.exists():
                    tmp = path.with_name(path.name + ".tmp")
                    tmp.write_bytes(env[k].encode())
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


def check_environment(environ=None):
    """Refuses a runner whose own environment (`environ`, os.environ's by
    default) sets any STRIMS_SIM_* variable, naming them: a local job
    inherits the runner's environment (simlab.suite's run_jobs), so it
    would run settings other than exactly its cell's and arm's."""
    found = sorted(k for k in (os.environ if environ is None else environ) if k.startswith("STRIMS_SIM_"))
    if found:
        raise Refused(f"the runner's environment sets {', '.join(found)}, which a local job would inherit: "
                      "unset them; nothing is spent")


# --- interrupts ------------------------------------------------------------------


class Interrupted(KeyboardInterrupt):
    """A SIGTERM to the runner, taken as a ^C is (interruptible)."""

    def __init__(self, signum):
        super().__init__(f"signal {signum}")
        self.signum = signum


@contextlib.contextmanager
def interruptible():
    """In the block, a SIGINT raises KeyboardInterrupt (though the runner
    started where it's ignored, a non-interactive shell's background job)
    and a SIGTERM Interrupted, so that both stop a use the one way; the
    handlers as they were after. Signals reach the main thread alone: in
    another, the block runs as it is."""
    if threading.current_thread() is not threading.main_thread():
        yield
        return

    def term(signum, _frame):
        raise Interrupted(signum)

    was = signal.signal(signal.SIGINT, signal.default_int_handler), signal.signal(signal.SIGTERM, term)
    try:
        yield
    finally:
        signal.signal(signal.SIGINT, was[0])
        signal.signal(signal.SIGTERM, was[1])


# --- local runs ----------------------------------------------------------------


class Local:
    """A use's local runs: each arm's binary (built at construction) and
    label, and run(work), every arm's jobs in one run_cells invocation
    (one experiment): each arm's side and the failures. A held use's
    (`held`) index of them says only how many runs the verdict failed on
    (simlab.suite's index_catalog)."""

    def __init__(self, cells, seeds, arms, slots, mem_gib, say, held=False):
        self.cells, self.arms, self.slots, self.mem_gib, self.held = cells, arms, slots, mem_gib, held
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
        rows, failures = lab.run_cells(file_cells(self.cells, work), self.runs, self.slots, self.mem_gib, work=work,
                                       held_use=self.held)
        return {a["name"]: rows.get(self.labels[a["name"]], {}) for a in self.arms}, failures


# --- the farm --------------------------------------------------------------------


def farm_py():
    """The main checkout's farm.py, which keeps the farm's config and state."""
    return lab.farm_root() / "hack" / "sim-farm" / "farm.py"


def farm(*args, capture=False):
    """farm.py with `args` (build, estimate): its output captured, or as it
    comes."""
    return subprocess.run([sys.executable, str(farm_py()), *map(str, args)], stdin=subprocess.DEVNULL,
                          capture_output=capture, text=True)


def farm_run(args, log=None, say=print):
    """`farm.py run` with `args`, in a session of its own (a terminal's ^C
    reaches the runner alone), its output written to file `log` or as it
    comes: its exit code. Interrupted (KeyboardInterrupt, or a SIGTERM
    under interruptible), it stops farm.py as `farm.py stop` does, with one
    SIGINT, waits while farm.py cleans up, however many signals come
    meanwhile, and raises again."""
    with open(log, "a") if log is not None else contextlib.nullcontext() as out:
        proc = subprocess.Popen([sys.executable, str(farm_py()), "run", *map(str, args)], stdin=subprocess.DEVNULL,
                                stdout=out, stderr=None if out is None else subprocess.STDOUT, start_new_session=True)
        try:
            return proc.wait()
        except KeyboardInterrupt:
            proc.send_signal(signal.SIGINT)
            said = (f"interrupted: sent farm.py run {proc.pid} one SIGINT, as `farm.py stop` does; waiting while it "
                    "cleans up")
            while True:
                try:
                    say(said)
                    proc.wait()
                    break
                except KeyboardInterrupt:
                    said = f"still waiting while farm.py run {proc.pid} cleans up"
            say(f"farm.py run {proc.pid} exited {proc.returncode}")
            raise


def live_matrices():
    """The matrices of the farm runs a farm.py runs: those whose lock
    (target/sim-farm/live/<run>.pid, farm.py's hold_run) a process holds,
    probed with a shared lock as farm.py's held() does, each lock file's
    matrices (its run's name's parts before the file is written)."""
    out = set()
    for path in sorted((store.farm_state() / "live").glob("*.pid")):
        try:
            fd = os.open(path, os.O_RDONLY)
        except OSError:
            continue
        try:
            fcntl.flock(fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
            continue
        except BlockingIOError:
            pass
        finally:
            os.close(fd)
        try:
            rec = json.loads(path.read_text())
        except (OSError, ValueError):
            rec = None
        listed = rec.get("matrices") if isinstance(rec, dict) else None
        out.update(listed or path.stem.split("+"))
    return out


def run_dirs(state, names):
    """The dirs in farm state `state` of runs of matrices of `names` alone:
    a run's own dir is named for its matrices (farm.py's run_name: joined
    with "+", or past EC2's tag limit the first's, how many more and a
    hash)."""
    names = set(names)
    out = []
    with contextlib.suppress(OSError), os.scandir(state) as it:
        for e in it:
            parts = e.name.split("+")
            if e.is_dir() and parts[0] in names and (set(parts) <= names or len(parts) == 2
                                                      and store.MORE.fullmatch(parts[1])):
                out.append(Path(e.path))
    return out


def take_state(names, dest):
    """Moves the farm's state of the matrices of `names` and of their runs
    (their dirs in target/sim-farm) into `dest`: the names it moved."""
    state = store.farm_state()
    moved = []
    for d in sorted({state / n for n in names} | set(run_dirs(state, names))):
        if not d.is_dir():
            continue
        if (own_dir(dest) / d.name).exists():
            raise Refused(f"{dest / d.name} is there already: the farm's {d.name} stays where it is")
        shutil.move(str(d), str(dest / d.name))
        moved.append(d.name)
    return moved


def put_state(src, names):
    """Moves the farm state kept in `src` (take_state's) of the matrices of
    `names` and of their runs back into target/sim-farm, every other dir in
    `src` left where it is: the names it moved."""
    state = store.farm_state()
    kept = sorted({src / n for n in names if (src / n).is_dir()} | set(run_dirs(src, names)))
    there = [p.name for p in kept if (state / p.name).exists()]
    if there:
        raise Refused(f"the farm's state holds {', '.join(there[:3])} already: its run's state stays in {src}")
    for p in kept:
        shutil.move(str(p), str(state / p.name))
    return [p.name for p in kept]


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
    """A use's farm run: its matrices (written at construction, named by
    their inputs), a matrix a cell with every arm in each, build(),
    quote(), and run(charged), each arm's side."""

    def __init__(self, cells, seeds, arms, held, work, farm_args, say):
        self.cells, self.seeds, self.arms, self.held, self.work = cells, seeds, arms, held, work
        self.farm_args, self.say = list(farm_args), say
        self.run_name = None
        # Whether farm.py takes no other run's line as done (--fresh): a held
        # use's always, which counts only rows its own run made, and another
        # use's once its quote finds a job whose rows wouldn't count (quote).
        self.fresh = held
        self.write()
        say(f"farm: {len(cells)} cells x {len(seeds)} seeds x {len(arms)} arms, {len(self.matrices)} matrices")

    def write(self, suffix=""):
        """Writes the use's matrices (simlab.suite's write_matrices, a
        matrix a cell, in order): every arm (the base first) an arm of each,
        one with settings a table of its commit and settings, which farm.py
        lays over the cell's [env]. Their run's name (`self.suite_name`) is
        theirs, by their inputs, with `suffix` after it, and `self.index`
        its index. An arm write_matrices can't write (a setting's value not
        a string, or a setting of the seed's knob) is refused, named, at
        construction: nothing is spent."""
        arms = {a["name"]: {"ref": a["sha"], "env": dict(a["env"])} if a["env"] else a["sha"] for a in self.arms}
        try:
            m = lab.write_matrices(self.cells, self.seeds, arms=arms, work=self.work, place=not self.held)
        except ValueError as e:
            raise Refused(f"the farm's matrices can't take {e}; nothing is spent") from None
        self.suite_name, self.index = m.name + suffix, m.index
        self.matrices = []
        for i, x in enumerate(m.matrices):
            if suffix:
                path = Path(x.path)
                own = path.with_name(f"{self.suite_name}-{i:02d}.toml")
                own.write_text(path.read_text().replace(f"# sim-suite farm {m.name}:",
                                                        f"# sim-suite farm {self.suite_name}:", 1))
                x.path = str(own)
            self.matrices.append(x.path)

    def names(self):
        return [Path(p).stem for p in self.matrices]

    def own_names(self, charged):
        """A held use's matrices written again under names of its own:
        `-<id>-<digest>` after their run's name, the digest of the ledger's
        path, the use's id and its charge's time, so that no other run's
        matrices, of this ledger or another, share their names, and a
        resumed use's are its first run's while write_matrices names their
        inputs as it did."""
        digest = hashlib.sha1(f"{Path(charged.ledger.root).resolve()}\0{charged.id}\0{charged.time}".encode())
        self.write(f"-{charged.id}-{digest.hexdigest()[:6]}")

    def build(self):
        got = farm("build", *self.matrices)
        if got.returncode:
            raise Refused(f"farm.py build exited {got.returncode}; nothing is spent")

    def fresh_args(self):
        return ["--fresh"] if self.fresh else []

    def estimate(self):
        """farm.py estimate's JSON, its text printed."""
        got = farm("estimate", "--json", *self.matrices, *self.farm_args, *self.fresh_args(), capture=True)
        if got.stderr.strip():
            self.say(got.stderr.rstrip())
        if got.returncode:
            raise Refused(f"farm.py estimate exited {got.returncode}; nothing is spent")
        return json.loads(got.stdout)

    def quote(self, kind):
        """farm.py estimate's quote for a use of `kind`, printed; its JSON.
        Before anything is charged it decides, for every job farm.py would
        take as done (the estimate's `taken`: the line each takes), whether
        that row would count once the use is charged (ledger.reused_counts,
        by the farm's own key); where any wouldn't, the run is fresh (farm.py
        --fresh takes no other run's line), quoted again, so no use fails
        after its charge for a row it couldn't count."""
        est = self.estimate()
        if not self.fresh:
            wont = [t for t in est.get("taken") or () if not ledger_lib.reused_counts(kind, t, t.get("line") or {})]
            if wont:
                self.say(f"{len(wont)} of the jobs with rows take a line a {kind} use wouldn't count (another "
                         "key's): the run is fresh, farm.py runs them again (--fresh)")
                self.fresh = True
                est = self.estimate()
        self.say(f"quote: {est.get('jobs')} jobs ({est.get('have_rows') or 0} with rows"
                 f"{', none of another run' if self.fresh else ''}), about "
                 f"{(est.get('wall_s') or 0) / 60:.0f} min, ${est.get('cost') or 0:.2f} EC2 + "
                 f"${est.get('s3_cost') or 0:.2f} S3")
        return est

    def run(self, charged, private=None):
        """Runs the matrices as one farm run, records its cost (since the
        use's charge) and name, and gives each arm's side ({arm name:
        {(cell, seed): (k, src)}}, its jobs by its matrices' arm). A held
        run (`private` its use's private dir) runs under its use's own
        names (own_names, listed in private/farm.json), the state kept in
        private/farm/ of its matrices and their runs (a resumed use's whose
        names are its first run's) back in the farm's first, every other dir
        there left where it is; it logs to private/farm.log, whose end
        report tells each matrix's (a cell's) numbers, its lines must be its
        own (the module's docs), and its state goes to private/farm/ however
        the run ends: done, failed or interrupted."""
        began = at(charged.time)
        log = None
        if self.held:
            self.own_names(charged)
            charged.ledger.keep_private(charged.id, {"id": charged.id, "matrices": self.names()}, "farm.json")
            log = private / "farm.log"
            self.say(f"the farm run logs to {log}")
            put_state(private / "farm", self.names())
        else:
            lab.place_index(self.suite_name, self.index, True)
        try:
            code = None
            try:
                code = farm_run([*self.matrices, *self.farm_args, *self.fresh_args()], log, self.say)
            finally:
                names = set(self.names())
                self.run_name = next((r for r, ms in store.farm_runs().items() if set(ms) == names), None)
                charged.record(farm_usd=round(cost_since(self.run_name, began), 4), farm_run=self.run_name)
            if code:
                raise Refused(f"farm.py run exited {code}")
            jobs = lab.farm_jobs(self.suite_name, self.cells, held_use=self.held)
            if self.held:
                self.own(jobs, began)
            rows, clash = lab.by_arm(jobs, None)
            if clash:
                raise Refused(f"{self.suite_name}: arm {', '.join(sorted(clash))} holds two jobs at one cell and "
                              "seed")
            return {a["name"]: rows.get(a["name"], {}) for a in self.arms}
        except SystemExit as e:
            raise Refused(f"the farm run's rows: {e}") from None
        finally:
            if self.held:
                take_state(self.names(), private / "farm")

    def own(self, jobs, began):
        """Refuses a job line of `jobs` (farm_jobs') that isn't this run's:
        its flush another run's, or its line written before `began`."""
        for c, seed, rec in jobs:
            parts, written = str(rec.get("src") or "").split("/"), at(rec.get("at"))
            if parts[:2] != ["farm", self.run_name] or written is None or written < began:
                raise Refused(f"{c['name']}, seed {seed}: its farm line is another run's ({rec.get('src')}, "
                              f"{rec.get('at')})")


# --- what killed runners left ------------------------------------------------------


def recover(ledger, say=print):
    """Each held use whose run lock is free (its runner gone, ledger.py):
    the state of its farm run (private/<id>/farm.json's matrices) that is
    left in the farm's moves into private/<id>/farm/, unless a farm.py runs
    it still, which is named and left; and the use, if left started, is
    marked interrupted, to resume under its id."""
    with ledger.lock():
        live = None
        for e in ledger.entries():
            uid = e["id"]
            if not is_held(e["kind"]) or not (ledger.private / uid).is_dir():
                continue
            hold = ledger.hold(uid)
            if hold is None:
                continue
            try:
                names = (ledger.read_private(uid, "farm.json") or {}).get("matrices") or []
                state = store.farm_state()
                if names and (any((state / n).exists() for n in names) or run_dirs(state, names)):
                    live = live_matrices() if live is None else live
                    if live & set(names):
                        say(f"{uid}: a farm.py runs its farm run still, whose state stays in the farm's until it "
                            f"ends: `python3 hack/sim-farm/farm.py stop {sorted(names)[0]}` stops it")
                        continue
                    moved = take_state(names, ledger.private_of(uid) / "farm")
                    say(f"{uid}: its farm run's state, left in the farm's ({len(moved)} dirs), moved into its "
                        "private dir")
                if e.get("status") == "started":
                    ledger.update(e["n"], {"status": "interrupted", "reason": ledger_lib.HELD_INTERRUPTED})
                    say(f"{uid}: its runner stopped short; marked interrupted: `bench.py resume {uid}` resumes it")
            finally:
                os.close(hold)


# --- a use ---------------------------------------------------------------------------


cache_root = ledger_lib.cache_root


def use(ledger, kind, lane, arms, note, where=None, only=None, seeds=None, tokens=None, slots=SLOTS,
        mem_gib=MEM_GIB, farm_args=(), yes=False, say=print):
    """One use of `kind` by `lane` of `arms` (ledger.arm's, the base first),
    run `where` (local or farm, default_where's by default): the module's
    docs. Returns its ledger entry, or None when a farm use is only quoted
    (without `yes`)."""
    check_environment()
    with interruptible():
        recover(ledger, say)
        where = where or default_where(kind)
        if where not in WHERE:
            raise Refused(f"{where}: a use runs local or farm")
        ledger_lib.preflight(ledger, kind, lane, arms, note, 0.0)
        cells, seeds = spec.plan(kind, only, seeds)
        held = is_held(kind)
        if held:
            own_dir(ledger.root)
            own_dir(ledger.sim_db)
        with cache_root(ledger.sim_db if held else None):
            return run_use(ledger, kind, lane, arms, note, where, cells, seeds, held, tokens, slots, mem_gib,
                           farm_args, yes, say)


def resume(ledger, uid, slots=SLOTS, mem_gib=MEM_GIB, farm_args=(), yes=False, say=print):
    """Runs interrupted VALIDATION or TEST use `uid` again under its id, to
    its end, charged once (ledger.resume): where it ran, its matrices named
    again, the kept state of those names and its kept rows taken up (the
    module's docs).
    Returns its ledger entry, or None when its farm run is only quoted
    (without `yes`): the quote of every job, an upper bound, since farm.py
    runs only those whose lines the interrupted run doesn't hold."""
    check_environment()
    with interruptible():
        recover(ledger, say)
        e = ledger_lib.resumable(ledger, uid)
        kind = e["kind"]
        where = "farm" if "farm" in (e.get("where") or default_where(kind)) else "local"
        cells, seeds = spec.plan(kind)
        with cache_root(ledger.sim_db):
            return run_use(ledger, kind, e["lane"], e["arms"], e["note"], where, cells, seeds, True, e.get("tokens"),
                           slots, mem_gib, farm_args, yes, say, resumed=uid)


def run_use(ledger, kind, lane, arms, note, where, cells, seeds, held, tokens, slots, mem_gib, farm_args, yes, say,
            resumed=None):
    """use's work, its cache root set: `cells` and `seeds` its plan; of
    use `resumed` (its id) run again, if given."""
    here = [c for c in cells if where == "local" or has_file_knob(c)]
    away = [c for c in cells if c not in here]
    if away and here:
        say(f"{len(here)} cells set a file (spec.FILE_KNOBS), which a farm job can't take: they run here")
    local = Local(here, seeds, arms, slots, mem_gib, say, held) if here else None
    remote = (Farm(away, seeds, arms, held, own_dir(ledger.root / "sim-suite") if held else None, farm_args, say)
              if away else None)
    if remote:
        remote.build()
        remote.quote(kind)
        if not yes:
            say("quoted; nothing is spent: --yes launches it")
            return None

    def sides_of(_cells, _seeds, charged):
        charged.record(where=" and ".join(w for w, x in (("farm", remote), ("local", local)) if x))
        before = set()
        if held:
            # The private cache's sources at the charge: a resumed use's are
            # its first run's.
            kept = ledger.read_private(charged.id, "before.json")
            if kept is None:
                kept = {"id": charged.id, "sources": store.sources(None)}
                ledger.keep_private(charged.id, kept, "before.json")
            before = set(kept["sources"])
        sides = run(charged)
        if held:
            ledger.keep_private(charged.id, {"id": charged.id, "sources": own_sources(sides, before)},
                                "sources.json")
        return sides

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

    if resumed is not None:
        return ledger_lib.resume(ledger, resumed, sides_of, say=say)
    sub = spec.subset(kind, cells, seeds) or {}
    return ledger_lib.use(ledger, kind, lane, arms, sides_of, note, 0.0, tokens, only=sub.get("cells"),
                          seeds=sub.get("seeds"), say=say)


def own_sources(sides, before):
    """The cache sources of `sides`' rows, sorted; refused where any is one
    of `before` (the cache's when the use was charged)."""
    srcs = sorted({src for side in sides.values() for _, src in side.values()})
    old = [s for s in srcs if s in before]
    if old:
        raise Refused(f"{len(old)} of the rows' sources were in the private cache before the use was charged: "
                      f"{', '.join(old[:3])}")
    return srcs
