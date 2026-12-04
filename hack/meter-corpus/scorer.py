# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The one way a candidate upload meter is scored on the corpus (harness.py),
on a budget. replay.py is the command line, scores.py the scores.

# The rules

- harness.py's rules hold: study what is under the inputs' study/ (DEV's
  runs), and read no error but what a `run` prints. The private directory,
  replay/ and the sims' scenario code are off limits to whoever writes a
  meter.
- Whoever writes a meter gets of a use its designer view alone
  (uses/<id>/designer.txt, scores.designer), never what the call prints or any
  other file.
- Only the coordinator spends: `run` one of 20 DEV uses, `validate` one of 2,
  `test` the one TEST use, of a candidate whose commit `validate` passed. A
  use is spent once charged, whatever it ends with. `driven` (below) is the
  coordinator's too, and spends none.
- `run` is for choosing between meters. `validate` and `test` are of a meter
  already settled; they tell aggregates alone and keep no readings.
- A use replays every node of its split four times, which takes minutes and
  of TEST a quarter of an hour or more. Run it, and ceiling-export, in the
  background with no timeout around the call: a call stopped after the charge
  spends the use. Its own limit (replay_limit, hours for TEST) stops a stuck
  candidate. It goes on where its output's reader goes away, and under nohup
  where its terminal does.
- No command names a run beside a value. The tables are medians over groups of
  scores.MIN_RUNS runs or more, to 3 places (smaller groups are left out), and
  of the DEV runs worst against main their ids alone, in order. A median is
  not a mix of its values, though: in a group of few nodes a run it is one
  node's median, or the mean of two.
- Outside DEV nothing a candidate writes is told or kept: not its readings and
  not its stderr.

# A candidate

A candidate is a name in strims_ppspp::candidate_meter::registry, in
`meter_bench` as it is at a commit (candidate_meter's docs: the interface and
the inputs; DESIGNER.md beside them: what its writer reads). To try one on a
node of DEV's:

    meter_bench inputs [--blind] NAME <inputs>/study/<run>/<node>.ppcap.zst

Its code is the commit's, so it is built and run in replay_dev.py's sandboxes
(hack/looped-meter, "The benches"): the build has the commit's tree, the
toolchain and crates.io's downloads, and no network, repository or truth; a
replay has the bench and one node's inputs on a pipe, and nothing else, within
REPLAY_MEMORY of address space and REPLAY_OUT of /out. So a process is one
node of one run. Every node is replayed twice, the second time blind
(scores.py).

# The truth

A meter is judged against the link's figure, whatever else shares the link
(scores.py): the truth/ files', and for a run with competing uploads the link
figures `corpus.py link` adds beside them (harness.py), which stand for their
`avail_bps`. A use and ceiling-export refuse a split whose link figures aren't
published.

# The reference

main (the busy time's meter) and the uplink meter's program are replayed from
the same inputs by one `meter_bench`, pinned once with `reference`, which
also reads each node's roles. A candidate's bench gives its readings alone.
Their readings of each node are deleted once scored.

A charged use records what it was scored against: the reference's commit and
sha256, corpus_spec.SPEC_SHA, and each published split's manifest, link manifest
and its runs' entries of map.json. A later use refuses where one of them is
another.

# The supplement

Runs added beside the corpus's (supplement_spec.py), recorded into a private
directory of their own, supplement/ in the corpus's. Once it is begun (its
first `record` writes its meta.json), a split is the corpus's runs and its: a
use and ceiling-export refuse a split it hasn't published. Their inputs are a
checkout's target/meter-corpus-supplement, or with `--inputs DIR`, DIR with
"-supplement" after its name. A use's pins add supplement_spec.SPEC_SHA and
the supplement's manifests, link manifests and map entries, as
supplement/<split>; the corpus's own are what they are without it.

The supplement is recorded before the gate is frozen: `freeze-gate` and
`ceiling-export` refuse until every split of it is published. A use pins
whether it was begun, so no later one scores more runs than it did.

# The driven set

`driven` scores a candidate on the candidate-driven set (driven_spec.py), in
driven/ in the corpus's private directory, its inputs a checkout's
target/meter-corpus-driven, or with `--inputs DIR`, DIR with "-driven" after
its name: every node replayed and scored as `run` scores DEV's, judged by the
frozen gate, its full tables told and kept (uses/<id>/), and no designer view
written. Its inputs are a held split's: nothing a candidate writes of them is
told or kept, and no run of it is named.

It scores the meter that drove the set alone: the candidate its driver runs
at the set's driving commit (its bin/build.json's; driven_spec.DRIVER_NAME
in DRIVER_SOURCE), at a commit whose candidates' source
(driven_spec.CANDIDATE_SOURCE: the registry and every candidate's file) is
the driving commit's. Any other is refused before anything is logged.

Its uses are the ledger's lines of kind `driven`, of no budget: none of them
spends or counts as a use of DEV, VALIDATION or TEST, or passes a candidate
for `test`. Each records what every use does, the corpus's pins and the gate
among them, and the set's own beside them (its spec, the commit and bench it
was recorded with, its manifest, link manifest and map entries), to which no
later use is held.

The set's nodes ran with a meter the reference's bench may not know the
inputs of, so its own recording bench, pinned in its meta.json, replays main
and the uplink meter there. Before anything is replayed, the canary checks
that bench reads each canary node of DEV's as the reference does, plain and
blind, byte for byte.

# Before a use is charged

The sandbox is looked at; the split's files are checked against the corpus's
manifest; and on one node of each stack and bucket of DEV's, picked by the
corpus's salt and the use, the candidate's bench must read its `main` as the
reference does, tick for tick, blind too, and the candidate must give a
reading a tick, the same bytes twice, blind too, and of the inputs cut before
a tick, what it reads of those ticks in the whole (it reads no input before
its time).

`--dry` does all that and replays the split, and neither scores nor charges;
it is logged.

# The gate

A file naming the gated (role, filled or unfilled) groups, frozen once with
`freeze-gate` before the first meter is designed and refused once a use is
charged. No use is charged without one. In every gated group the candidate's
|err| (scores.py) must be below main's, with the 95 % bootstrap interval of the
paired difference (the median over runs of candidate less main, resampled by
whole (cell, seed) clusters: a run's cell is its family and place in it, which
its repeat under the uplink meter shares) below 0.

# The private files

Under the corpus's private directory, score/:

    reference/    the pinned bench and its commit
    gate.json     the frozen gate
    ledger.jsonl  a line a charged use; while a line of it isn't one, no use
                  is charged
    log.jsonl     a line a dry use and a ceiling-export
    uses/<id>/    a use's summary.json and tables.txt, of aggregates, and
                  designer.txt, the designer's view (none of a driven use; a
                  failed use's says no more than that it failed)
    works.json    the checkouts' work directories calls have run in

A call that was killed outright can leave readings in its work directory,
target/meter-corpus-score/; the next call, from any checkout, removes what a
use doesn't keep (Scorer.sweep).

# ceiling-export

Gives a diagnostic agent, who never writes a meter, the CEILING split's inputs
joined to its truth, and no other split's. Into a new directory of its own,
outside the repository, its worktrees and the corpus, and logged:

    inputs/<run>/<node>.ppcap.zst   the split's inputs
    truth/<run>/<node>.csv          a row a truth sample of the node:
        at_ns          its time on the file's clock
        t_ms           and from the first swarm's start
        truth_bps      the truth: the link's figure
        rate_bytes     what the node was writing, bytes per second
        scored         1 where the scorer scores it (scores.py), and of those:
        role, filled, competing, main, uplink
    runs.json     by run: family, stack, bucket, seed, exp, i, held_up,
                  held_kbit, variant, env; by node: host, role, t0_ns,
                  first_ms, last_ms, crashed, steps (its uplink's, ms)
"""

import contextlib
import csv
import fcntl
import hashlib
import hmac
import io
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent / "looped-meter"))
import corpus_spec  # noqa: E402
import dev_run  # noqa: E402
import driven_spec  # noqa: E402
import harness  # noqa: E402
import replay_dev  # noqa: E402
import scores  # noqa: E402
import supplement_spec  # noqa: E402
from dev_run import Failed, spawn  # noqa: E402

REPO = HERE.parent.parent
# The supplement's and the driven set's private directories, in the corpus's,
# and the name of the corpus's inputs directory.
SUPPLEMENT = "supplement"
DRIVEN = driven_spec.SPLIT
INPUTS = "meter-corpus"
KINDS = {"dev": 20, "validation": 2, "test": 1}
# The kinds of use of no budget.
UNBUDGETED = (DRIVEN,)
# A candidate's build inside a use, and `build`'s and `reference`'s.
FRESH_LIMIT = 60
BUILD_LIMIT = 14 * 60
CHECK_LIMIT = 120
# A split's replays in all (replay_limit): REPLAY_BASE s, and REPLAY_EACH s of
# wall time a replay, about ten times what one takes of four loaded cores.
REPLAY_BASE = 30 * 60
REPLAY_EACH = 0.1
REFERENCE = "--reference"
# A use's designer view, beside its tables.
VIEW = "designer.txt"
# A replay's address space and its /out.
REPLAY_MEMORY = 1 << 30
REPLAY_OUT = 64 << 20
# What a replayed node's readings are kept under: the reference's, and the
# candidate's, plain and blind.
REFS = ("ref", "ref-blind")
SIDES = (("ref", REFERENCE, False), ("cand", None, False), ("ref-blind", REFERENCE, True), ("cand-blind", None, True))
# Where the canary cuts a node's inputs: in these thousandths of its ticks.
CUTS = ((300, 450), (600, 900))


class Ledger(replay_dev.Ledger):
    """replay_dev.py's, of these kinds and UNBUDGETED's, but a line that
    isn't a use is charged to none: Scorer.use charges nothing while there is
    one. A line is appended by replacing the file, so that a killed call
    leaves no torn one."""

    def lines(self):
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
            ok = isinstance(e, dict) and e.get("kind") in (*KINDS, *UNBUDGETED) and isinstance(e.get("id"), str)
            out.append((line, e if ok and type(e.get("n")) is int else None))
        return out

    def left(self, kind):
        return max(0, KINDS[kind] - len(self.of(kind)))

    def append(self, entry):
        kept = b"".join(raw + b"\n" for raw, _ in self.lines())
        tmp = self.path.with_name(self.path.name + ".tmp")
        with open(tmp, "wb") as f:
            f.write(kept + (json.dumps(entry, sort_keys=True) + "\n").encode())
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, self.path)
        d = os.open(self.path.parent, os.O_RDONLY)
        try:
            os.fsync(d)
        finally:
            os.close(d)


def file_sha(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def replay_limit(replays):
    """The seconds `replays` replays have in all, which only a stuck one
    reaches."""
    return REPLAY_BASE + replays * REPLAY_EACH


def map_sha(mapped, manifest):
    """The sha256 of the map's entries of a split's runs, those of
    `manifest`."""
    try:
        runs = {rid: mapped["runs"][rid] for rid in manifest}
    except (KeyError, TypeError):
        raise Failed("the corpus's map doesn't read") from None
    return dev_run.sha256(json.dumps(runs, sort_keys=True).encode())


def sandbox(program):
    """The words that run `program` as a replay is run."""
    return replay_dev.sandbox(program, memory=REPLAY_MEMORY, out_size=REPLAY_OUT)


def piped(bench, name, source, blind=False):
    """The words that replay the packed capture `source` through `name` of
    `bench` in its sandbox, on a pipe, blind or not."""
    return [replay_dev.BASH, "-c", 'set -o pipefail; zstd -dcq -- "$1" | { shift; exec "$@"; }', "bash", str(source),
            *sandbox(bench), "inputs", *(["--blind"] if blind else []), name]


def provenance(repo):
    """HEAD, and whether the working tree has changes under what the replays
    and their scoring are made of; None where git can't say."""
    head = dev_run.git(repo, "rev-parse", "HEAD")
    status = dev_run.git(repo, "status", "--porcelain", "--", "crates", "hack/meterbench", "hack/looped-meter",
                         "hack/meter-corpus")
    return {"commit": head.strip() if head else None, "dirty": bool(status.strip()) if status is not None else None}


def passed(verdict):
    return bool(verdict) and all(word == "pass" for _, word in verdict)


class Split:
    """A published split: its runs' truth and settings, and its inputs under
    `inputs`, checked against the manifest of the corpus in `private`. With
    `supplement`, the supplement's inputs, its runs of the split are the
    split's too. `flag` is corpus.py's of the corpus in `private`. Errors say
    no value."""

    def __init__(self, private, inputs, split, supplement=None, flag=""):
        self.private, self.name = Path(private), split
        parts = [("", self.private, Path(inputs), flag)]
        if supplement is not None:
            parts.append(("the supplement's ", self.private / SUPPLEMENT, Path(supplement), " --supplement"))
        # The inputs directories.
        self.roots = [root for _, _, root, _ in parts]
        # By run: its manifest's entry, its settings, and the private and the
        # split's inputs directories that hold it; and of the runs with link
        # figures, their files' sha256s.
        self.manifest, self.runs, self.privates, self.dirs, self.links = {}, {}, {}, {}, {}
        for whose, private, root, of in parts:
            manifest = dev_run.read_json(private / f"manifest-{split}.json")
            if not manifest:
                raise Failed(f"{whose}{split} isn't published: `corpus.py record{of}` makes it")
            mapped = dev_run.read_json(private / "map.json")
            links = dev_run.read_json(private / f"link-{split}.json")
            if links is None:
                raise Failed(f"{whose}{split} has no link figures: `corpus.py link{of}` makes them")
            if set(links) - set(manifest):
                raise Failed(f"{whose}{split} has link figures of runs that aren't its manifest's")
            self.links.update(links)
            if set(manifest) & set(self.manifest):
                raise Failed(f"{whose}{split} holds a run of the corpus's")
            try:
                for rid in sorted(manifest):
                    run = dict(mapped["runs"][rid])
                    if run["split"] != split:
                        raise Failed(f"{whose}{split}'s manifest holds another split's run")
                    run["i"] = int(run["name"].split("/")[2])
                    self.runs[rid], self.manifest[rid] = run, manifest[rid]
                    self.privates[rid], self.dirs[rid] = private, root / harness.split_dir(split)
            except (KeyError, TypeError, ValueError, IndexError):
                raise Failed("the corpus's map doesn't read") from None

    def file(self, rid, nid):
        return self.dirs[rid] / rid / f"{nid}.ppcap.zst"

    def nodes(self):
        return [(rid, nid) for rid in self.runs for nid in sorted(self.manifest[rid]["files"])]

    def verify(self):
        def bad(item):
            rid, nid = item
            try:
                return file_sha(self.file(rid, nid)) != self.manifest[rid]["files"][nid]
            except OSError:
                return True

        with ThreadPoolExecutor(dev_run.threads()) as ex:
            changed = sum(ex.map(bad, self.nodes()))
        if changed:
            where = " and ".join(map(str, self.roots))
            raise Failed(f"{changed} of {self.name}'s input files are missing or changed under {where}")
        for rid in self.runs:
            self.truth(rid)

    def truth(self, rid):
        """A run's truth, its files checked, each node's `avail` the link's
        figure."""
        try:
            data = (self.privates[rid] / "truth" / self.name / f"{rid}.json").read_bytes()
        except OSError:
            raise Failed(f"{rid}: no truth") from None
        if dev_run.sha256(data) != self.manifest[rid]["truth"]:
            raise Failed(f"{rid}: its truth isn't the manifest's")
        out = json.loads(data)
        if set(out["nodes"]) != set(self.manifest[rid]["files"]):
            raise Failed(f"{rid}: its truth isn't of its files")
        if bool(out["competing"]) != (rid in self.links):
            raise Failed(f"{rid}: its link figures aren't those of a run with competing uploads")
        if rid in self.links:
            self.put_link(rid, out)
        return out

    def put_link(self, rid, truth):
        """Puts a run's link figures in place of its truth's `avail`."""
        try:
            data = (self.privates[rid] / "link" / self.name / f"{rid}.json").read_bytes()
        except OSError:
            raise Failed(f"{rid}: no link figures") from None
        if dev_run.sha256(data) != self.links[rid]:
            raise Failed(f"{rid}: its link figures aren't the link manifest's")
        linked = json.loads(data)
        competing = {nid: node for nid, node in truth["nodes"].items() if node["competing"]}
        if set(linked) != set(competing) or any(len(linked[n]) != len(v["rows"]) for n, v in competing.items()):
            raise Failed(f"{rid}: its link figures aren't of its truth's rows")
        for nid, node in competing.items():
            for row, figure in zip(node["rows"], linked[nid]):
                row[1] = figure


def find_inputs(repo, split, name=INPUTS):
    """The first of this checkout's target/`name` and the repository's other
    checkouts' that holds `split`."""
    roots = [Path(repo)]
    listed = dev_run.git(repo, "worktree", "list", "--porcelain") or ""
    roots += [Path(x.removeprefix("worktree ")) for x in listed.splitlines() if x.startswith("worktree ")]
    for root in roots:
        found = root / "target" / name
        if (found / harness.split_dir(split)).is_dir():
            return found
    raise Failed(f"no checkout's target/{name} holds {split}'s inputs: --inputs names them")


class Scorer:
    """Over the corpus's private directory `private` and its `inputs` (found
    where None), with its bulky files in `work`."""

    # The supplement's splits that supplement_spec.py names runs of.
    supplement_splits = tuple(supplement_spec.SPLITS)

    def __init__(self, private, inputs=None, work=None, repo=REPO, candidates=None, out=sys.stdout):
        self.repo, self.private = Path(repo), Path(private)
        self.inputs = Path(inputs) if inputs is not None else None
        self.state = self.private / "score"
        self.work = Path(work) if work is not None else self.repo / "target" / "meter-corpus-score"
        self.candidates = candidates or replay_dev.Candidates(self.repo, self.work / "cand")
        self.ledger = Ledger(self.state / "ledger.jsonl")
        self.out = out
        self.charged = False

    def say(self, *lines):
        if self.out is None:
            return
        try:
            for line in lines:
                print(line, file=self.out, flush=True)
        except OSError:
            # A reader that went away is nothing to a charged use.
            if not self.charged:
                raise
            self.out = None

    def budgets(self):
        self.say("budget: " + ", ".join(f"{self.ledger.left(k)} of {n} {k} uses left" for k, n in KINDS.items()))

    @contextlib.contextmanager
    def lock(self):
        if not self.private.is_dir():
            raise Failed(f"no corpus at {self.private}")
        self.state.mkdir(exist_ok=True, mode=0o700)
        with open(self.state / ".lock", "w") as f:
            try:
                fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise Failed("another scorer's call holds the lock") from None
            self.sweep()
            yield

    def sweep(self):
        """Removes what killed calls left in this work directory and every one
        a call has run in: the canary's and ceiling-export's files, and of a
        use's readings what it doesn't keep (clear). Only under the lock, so
        no call's are in use."""
        listed = self.state / "works.json"
        works = set(dev_run.read_json(listed) or [])
        here = str(self.work.resolve())
        if here not in works:
            works.add(here)
            replay_dev.put(listed, replay_dev.dumps(sorted(works)), 0o600)
        for work in map(Path, works):
            for d in work.glob("check-*"):
                shutil.rmtree(d, ignore_errors=True)
            for d in work.glob("runs/*"):
                self.clear("dev" if d.name.startswith(("dev-", "dry-dev")) else "test", d)

    def supplemented(self):
        """Whether the supplement is begun."""
        return (self.private / SUPPLEMENT / "meta.json").exists()

    def require_supplement(self):
        """Refuses while a split of the supplement's isn't published."""
        missing = [s for s in self.supplement_splits
                   if not (self.supplemented() and (self.private / SUPPLEMENT / f"manifest-{s}.json").is_file())]
        if missing:
            raise Failed(f"the supplement's {', '.join(missing)} isn't published: `corpus.py record --supplement` "
                         "makes it")

    def split(self, name):
        if name == DRIVEN:
            inputs = (self.inputs.with_name(f"{self.inputs.name}-{DRIVEN}") if self.inputs
                      else find_inputs(self.repo, name, f"{INPUTS}-{DRIVEN}"))
            return Split(self.private / DRIVEN, inputs, name, flag=" --driven")
        inputs = self.inputs or find_inputs(self.repo, name)
        supplement = None
        if self.supplemented():
            supplement = (self.inputs.with_name(f"{self.inputs.name}-{SUPPLEMENT}") if self.inputs
                          else find_inputs(self.repo, name, f"{INPUTS}-{SUPPLEMENT}"))
        return Split(self.private, inputs, name, supplement)

    # --- the benches, the gate ---------------------------------------------

    def build(self, rev):
        with self.lock():
            commit, path, sha = self.candidates.build(rev, BUILD_LIMIT)
            self.say(f"meter_bench: {path}", f"sha256 {sha}, built from {commit}")

    def pin_reference(self, rev):
        """Takes the bench of the commit `rev` as the reference."""
        with self.lock():
            if self.ledger.lines():
                raise Failed("a use was charged against the reference there is: it stays")
            commit, path, sha = self.candidates.build(rev, BUILD_LIMIT)
            d = self.state / "reference"
            replay_dev.put(d / "meter_bench", Path(path).read_bytes(), 0o555)
            replay_dev.put(d / "reference.json", replay_dev.dumps({"commit": commit, "sha256": sha}), 0o600)
            self.say(f"the reference is {commit}'s bench, sha256 {sha}")

    def reference(self):
        """(path, {"commit", "sha256"}) of the pinned reference."""
        d = self.state / "reference"
        meta = dev_run.read_json(d / "reference.json")
        if not meta or not (d / "meter_bench").is_file():
            raise Failed("no reference: `replay.py reference --commit SHA` pins it")
        if file_sha(d / "meter_bench") != meta["sha256"]:
            raise Failed("the reference's bench isn't the one pinned")
        return d / "meter_bench", meta

    def driven_bench(self):
        """(path, the set's meta.json) of the bench the driven set was
        recorded with."""
        d = self.private / DRIVEN
        meta = dev_run.read_json(d / "meta.json")
        if not isinstance(meta, dict):
            raise Failed("there is no driven set: `corpus.py build --driven --commit SHA`, then `record --driven`")
        if meta.get("spec_sha") != driven_spec.SPEC_SHA:
            raise Failed("the driven set isn't of driven_spec.py's runs")
        bench = d / "bin" / "meter_bench"
        if not bench.is_file() or file_sha(bench) != meta.get("meter_bench"):
            raise Failed("the driven set's meter_bench isn't the one it was recorded with")
        return bench, meta

    def check_driver(self, name, commit, meta):
        """Refuses a driven use of anything but the meter that drove the set:
        `name` is the candidate the driver runs at the set's driving commit
        (bin/build.json's, the one it was recorded with), and the candidates'
        source at `commit` is that commit's."""
        built = dev_run.read_json(self.private / DRIVEN / "bin" / "build.json")
        driving = built.get("commit") if isinstance(built, dict) else None
        if not driving or driving != meta.get("commit"):
            raise Failed("the driven set's build.json doesn't name the commit it was recorded at; nothing is spent")
        why = "a driven use scores the meter that drove the set alone; nothing is spent"
        source = dev_run.git(self.repo, "show", f"{driving}:{driven_spec.DRIVER_SOURCE}") or ""
        carried = re.search(driven_spec.DRIVER_NAME, source)
        if not carried or carried.group(1) != name:
            ran = f" ({carried.group(1)})" if carried else ""
            raise Failed(f"{name} isn't the candidate the driver ran{ran} at the set's driving commit {driving[:12]}: "
                         f"{why}")
        trees = {dev_run.git(self.repo, "rev-parse", "--verify", "--quiet", "--end-of-options",
                             f"{c}:{driven_spec.CANDIDATE_SOURCE}") for c in (driving, commit)}
        if len(trees) != 1 or None in trees:
            raise Failed(f"{name}'s source at {commit[:12]} ({driven_spec.CANDIDATE_SOURCE}/: the registry and the "
                         f"candidates' files) isn't the set's driving commit {driving[:12]}'s: {why}")

    def driven_pins(self, split, meta):
        """What a driven use is scored on of the set's own."""
        d = self.private / DRIVEN
        manifest = d / f"manifest-{split.name}.json"
        return {"spec_sha256": driven_spec.SPEC_SHA, "commit": meta.get("commit"), "bench_sha256": meta["meter_bench"],
                "manifest": file_sha(manifest), "links": file_sha(d / f"link-{split.name}.json"),
                "map": map_sha(dev_run.read_json(d / "map.json"), split.manifest)}

    def freeze_gate(self, path):
        with self.lock():
            if (self.state / "gate.json").exists():
                raise Failed("the gate is frozen already")
            if self.ledger.lines():
                raise Failed("a use is charged: a gate is frozen before the first one alone")
            self.require_supplement()
            try:
                gate = json.loads(Path(path).read_text())
                groups = scores.gate_groups(gate)
            except (OSError, ValueError, scores.Bad) as e:
                raise Failed(str(e)) from None
            replay_dev.put(self.state / "gate.json", replay_dev.dumps({"gated": [list(g) for g in groups]}), 0o400)
            self.say("the gate is frozen: " + ", ".join(f"{r} {f}" for r, f in groups))

    def gate(self):
        """(the frozen gate or None, its sha256 or None), the same as every
        charged use's."""
        path = self.state / "gate.json"
        gate, sha = (None, None) if not path.exists() else (dev_run.read_json(path), file_sha(path))
        if any(e.get("gate_sha256") not in (None, sha) for e in self.ledger.entries()):
            raise Failed("the gate isn't the one the ledger's uses were judged by")
        return gate, sha

    # --- what the uses are held to ------------------------------------------

    def pins(self):
        """What a use is scored against, which every later one's must be."""
        _, meta = self.reference()
        begun = self.supplemented()
        parts = [("", self.private)] + ([(f"{SUPPLEMENT}/", self.private / SUPPLEMENT)] if begun else [])
        manifests, links, maps = {}, {}, {}
        for prefix, private in parts:
            mapped = dev_run.read_json(private / "map.json")
            for split in sorted(corpus_spec.SPLITS):
                path = private / f"manifest-{split}.json"
                if path.is_file():
                    manifests[prefix + split] = file_sha(path)
                    maps[prefix + split] = map_sha(mapped, dev_run.read_json(path) or {})
                if (private / f"link-{split}.json").is_file():
                    links[prefix + split] = file_sha(private / f"link-{split}.json")
        return {"reference_commit": meta["commit"], "reference_sha256": meta["sha256"],
                "spec_sha256": corpus_spec.SPEC_SHA,
                "supplement_spec_sha256": supplement_spec.SPEC_SHA if begun else None,
                "manifests": manifests, "links": links, "map": maps}

    def check_pins(self, pins):
        """Refuses `pins` that aren't those a charged use recorded."""
        names = {"reference_commit": "reference", "reference_sha256": "reference", "spec_sha256": "corpus's spec",
                 "supplement_spec_sha256": "supplement's spec"}
        for e in self.ledger.entries():
            was = e.get("pins") or {}
            for key, what in names.items():
                if key in was and was[key] != pins[key]:
                    raise Failed(f"the {what} isn't the one {e['id']} was charged against; nothing is spent")
            for split, sha in was.get("manifests", {}).items():
                if pins["manifests"].get(split) != sha:
                    raise Failed(f"{split}'s manifest isn't the one {e['id']} was charged against; nothing is spent")
            for split, sha in was.get("links", {}).items():
                if pins["links"].get(split) != sha:
                    raise Failed(f"{split}'s link figures aren't those {e['id']} was charged against; nothing is spent")
            for split, sha in was.get("map", {}).items():
                if pins["map"].get(split) != sha:
                    raise Failed(f"the map's {split} runs aren't those {e['id']} was charged against; nothing is spent")

    def log(self, entry):
        """A line of what ran and charged nothing."""
        entry = {"time": datetime.now(timezone.utc).isoformat(timespec="seconds"), **entry,
                 "harness": provenance(self.repo)}
        with open(self.state / "log.jsonl", "a") as f:
            f.write(json.dumps(entry, sort_keys=True) + "\n")
            f.flush()
            os.fsync(f.fileno())

    # --- checks -------------------------------------------------------------

    def tried(self, cmd):
        with tempfile.TemporaryFile() as err:
            p = spawn(cmd, self.repo, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=err)
            code, _, _ = dev_run.finish(p, CHECK_LIMIT)
            if code is None:
                raise Failed(f"it ran past {CHECK_LIMIT} s")
            if code:
                raise Failed(replay_dev.last_line(err, code))

    def check_sandbox(self, *inputs):
        """Refuses a machine whose sandbox shows a candidate an environment, a
        network, the corpus, this checkout or the home directory, or lets it
        write outside /out."""
        hidden = [self.private, *inputs, self.repo, self.work, Path.home()]
        try:
            for tool in (replay_dev.BWRAP, replay_dev.PRLIMIT, replay_dev.BASH):
                if not os.access(tool, os.X_OK):
                    raise Failed(f"no {tool}")
            with socket.create_server(("127.0.0.1", 0)) as server:
                port = str(server.getsockname()[1])
                self.tried([replay_dev.BASH, "-c", replay_dev.KNOCK, "bash", port])
                self.tried([*sandbox(replay_dev.BASH), "-c", replay_dev.LOOK, "bash", port,
                            *map(str, hidden)])
        except Failed as e:
            raise Failed(f"the sandbox of a candidate's replays isn't one: {e}; nothing is spent") from None

    def canary_files(self, dev, key):
        """A DEV node's file of each stack and bucket, picked by `key`."""
        def order(item):
            return hmac.new(key, "/".join(item).encode(), "sha256").digest()

        out = {}
        for rid, nid in sorted(dev.nodes(), key=order):
            out.setdefault((dev.runs[rid]["stack"], dev.runs[rid]["bucket"]), (rid, nid))
        return [out[k] for k in sorted(out)]

    def canary(self, bench, name, reference, dev, use, driven=None):
        """The checks of the candidate `name` of `bench` (the module's docs),
        and with `driven`, a driven set's bench, that it reads as `reference`
        does; returns how many files and cuts."""
        key = (self.private / "salt").read_bytes() + use.encode()
        files = self.canary_files(dev, key)
        for rid, nid in files:
            if file_sha(dev.file(rid, nid)) != dev.manifest[rid]["files"][nid]:
                raise Failed("a canary's input file isn't the manifest's; nothing is spent")
        self.work.mkdir(parents=True, exist_ok=True)
        cuts = 0
        with tempfile.TemporaryDirectory(prefix="check-", dir=self.work) as d:
            d = Path(d)
            try:
                tasks = []
                for k, (rid, nid) in enumerate(files):
                    source = dev.file(rid, nid)
                    tasks.append((f"the reference on canary {k}", piped(reference, REFERENCE, source), d / f"{k}.ref"))
                    tasks.append((f"the candidate's bench's main on canary {k}", piped(bench, "main", source),
                                  d / f"{k}.main"))
                    tasks.append((f"the reference, blind, on canary {k}", piped(reference, REFERENCE, source, True),
                                  d / f"{k}.bref"))
                    tasks.append((f"the candidate's bench's main, blind, on canary {k}",
                                  piped(bench, "main", source, True), d / f"{k}.bmain"))
                    for what in ("whole", "again"):
                        tasks.append((f"the candidate on canary {k}", piped(bench, name, source), d / f"{k}.{what}"))
                    for what in ("blind", "blind-again"):
                        tasks.append((f"the candidate, blind, on canary {k}", piped(bench, name, source, True),
                                      d / f"{k}.{what}"))
                    if driven is not None:
                        tasks.append((f"the driven set's bench on canary {k}", piped(driven, REFERENCE, source),
                                      d / f"{k}.driven"))
                        tasks.append((f"the driven set's bench, blind, on canary {k}",
                                      piped(driven, REFERENCE, source, True), d / f"{k}.bdriven"))
                replay_dev.run_all(tasks, CHECK_LIMIT, self.repo)
                tasks, short = [], []
                for k, (rid, nid) in enumerate(files):
                    if driven is not None and any((d / f"{k}.{a}").read_bytes() != (d / f"{k}.{b}").read_bytes()
                                                  for a, b in (("driven", "ref"), ("bdriven", "bref"))):
                        raise Failed("the driven set's bench doesn't read DEV as the reference does")
                    ref = scores.Reference((d / f"{k}.ref").read_text())
                    n = len(ref.ticks)
                    if scores.readings((d / f"{k}.main").read_text(), n) != ref.main_at_tick:
                        raise Failed("its bench doesn't read main as the reference does")
                    blind = scores.Reference((d / f"{k}.bref").read_text())
                    if scores.readings((d / f"{k}.bmain").read_text(), n) != blind.main_at_tick:
                        raise Failed("its bench doesn't read main, blind, as the reference does")
                    whole = (d / f"{k}.whole").read_bytes()
                    scores.readings(whole.decode(errors="replace"), n)
                    if (d / f"{k}.again").read_bytes() != whole:
                        raise Failed("a second replay isn't the first")
                    scores.readings((d / f"{k}.blind").read_text(errors="replace"), n)
                    if (d / f"{k}.blind-again").read_bytes() != (d / f"{k}.blind").read_bytes():
                        raise Failed("a second blind replay isn't the first")
                    data = subprocess.run(["zstd", "-dcq", "--", dev.file(rid, nid)], capture_output=True,
                                          check=True).stdout
                    draw = hmac.new(key, f"cut/{nid}".encode(), "sha256").digest()
                    for j, (lo, hi) in enumerate(CUTS):
                        # Before a tick's record: the cut capture is a whole
                        # one, of the ticks before it.
                        at = n * (lo + draw[j] * (hi - lo) // 256) // 1000
                        if at >= n:
                            continue
                        cut = d / f"{k}.cut{j}.zst"
                        subprocess.run(["zstd", "-q", "-o", cut], input=data[:ref.offsets[at]], check=True)
                        tasks.append((f"the candidate on a cut of canary {k}", piped(bench, name, cut),
                                      d / f"{k}.cut{j}"))
                        short.append((d / f"{k}.cut{j}", b"".join(whole.splitlines(keepends=True)[:at])))
                replay_dev.run_all(tasks, CHECK_LIMIT, self.repo)
                for path, wanted in short:
                    if path.read_bytes() != wanted:
                        raise Failed("its readings of inputs cut short aren't those it reads of them whole: it reads "
                                     "later inputs, or isn't deterministic")
                    cuts += 1
            except (Failed, scores.Bad) as e:
                raise Failed(f"the canary: {e}; nothing is spent") from None
        return len(files), cuts

    # --- a use --------------------------------------------------------------

    def replay(self, split, bench, name, reference, work):
        """Every node of `split` through the reference and the candidate, plain
        and blind, into a directory of `work` a side (SIDES). Outside DEV a
        failure says nothing of what failed: it could quote the inputs."""
        for sub, _, _ in SIDES:
            (work / sub).mkdir(parents=True)
        tasks = []
        for rid, nid in split.nodes():
            source = split.file(rid, nid)
            for sub, who, blind in SIDES:
                words = piped(reference, who, source, blind) if who else piped(bench, name, source, blind)
                tasks.append((f"{sub} on {nid}", words, work / sub / nid))
        try:
            replay_dev.run_all(tasks, replay_limit(len(tasks)), self.repo)
        except replay_dev.Overran:
            raise
        except Failed:
            if split.name == "dev":
                raise
            raise Failed("a replay failed (outside DEV, which and why aren't told)") from None

    def score(self, split, work):
        """(the tally, null readings, ticks) of a replayed split."""
        tally = scores.Tally()
        nulls = ticks = 0
        for rid, run in split.runs.items():
            truth = split.truth(rid)
            try:
                steps = scores.up_steps(run["env"], truth["nodes"])
                nodes, blind = [], []
                for nid, node in truth["nodes"].items():
                    for sides, into in ((("ref", "cand"), nodes), (("ref-blind", "cand-blind"), blind)):
                        ref = scores.Reference((work / sides[0] / nid).read_text())
                        candidate = scores.readings((work / sides[1] / nid).read_text(errors="replace"),
                                                    len(ref.ticks))
                        if into is nodes:
                            nulls += candidate.count(None)
                            ticks += len(candidate)
                        into.append(scores.node_rows(node, ref, candidate, steps.get(node["host"], ())))
                tally.add(rid, run, nodes, blind)
            except scores.Bad as e:
                raise Failed(f"{rid}: {e}" if split.name == "dev" else f"a run doesn't score: {e}") from None
            except Exception as e:  # its message could quote the truth
                who = rid if split.name == "dev" else "a run"
                raise Failed(f"{who}: scoring failed ({type(e).__name__})") from None
        return tally, nulls, ticks

    def use(self, kind, name, rev, note="", dry=False):
        """One use of `kind` (KINDS or UNBUDGETED) of the candidate `name` at
        the commit `rev`: its ledger entry. A `dry` one is replayed and no
        more: None."""
        budgeted = kind in KINDS
        with self.lock():
            self.budgets()
            if not replay_dev.METER.fullmatch(name):
                raise Failed(f"{name}: a candidate is named by one of its bench's")
            if not dry and self.ledger.unreadable():
                raise Failed(f"a line of {self.ledger.path} isn't a use: nothing is charged until it is seen to")
            if not dry and budgeted and self.ledger.left(kind) <= 0:
                raise Failed(f"the ledger holds {KINDS[kind]} {kind} uses: that budget is spent")
            if not dry and kind == "dev" and not note.strip():
                raise Failed("--note says what changed")
            gate, gate_sha = self.gate()
            if not dry and gate is None:
                raise Failed("no frozen gate: `freeze-gate` comes before any charged use; nothing is spent")
            began = time.monotonic()
            reference, ref_meta = self.reference()
            # The bench that replays main and the uplink meter on the split.
            replayer, driven = reference, None
            if kind == DRIVEN:
                replayer, meta = self.driven_bench()
            try:
                commit, bench, sha = self.candidates.build(rev, FRESH_LIMIT)
            except Failed as e:
                raise Failed(f"{e}; nothing is spent (`replay.py build --commit {rev}` builds it)") from None
            if kind == DRIVEN:
                self.check_driver(name, commit, meta)
            pins = self.pins()
            self.check_pins(pins)
            if kind == "test" and not dry and not any(
                    e["kind"] == "validation" and e.get("status") == "done" and e.get("candidate") == name
                    and e.get("commit") == commit and passed(e.get("verdict")) for e in self.ledger.entries()):
                raise Failed(f"`validate` hasn't passed {name} at {commit[:12]}; nothing is spent")
            split = self.split(kind)
            dev = split if kind == "dev" else self.split("dev")
            self.check_sandbox(*split.roots)
            split.verify()
            if kind == DRIVEN:
                # The set's own pins.
                driven = self.driven_pins(split, meta)
            entries = self.ledger.entries()
            n = max((e["n"] for e in entries), default=0) + 1
            k = len(self.ledger.of(kind)) + 1
            while (uid := f"{kind}-{k:02d}") in {e["id"] for e in entries}:
                k += 1
            if dry:
                uid = f"dry-{kind}"
                self.log({"cmd": "dry", "kind": kind, "candidate": name, "commit": commit, "bench_sha256": sha})
            files, cuts = self.canary(bench, name, reference, dev, uid, replayer if driven else None)
            self.say(f"canary: on {files} DEV nodes main reads as the reference does, and {name} the same twice and "
                     f"of {cuts} cuts what it does of the whole"
                     + ("; the driven set's bench reads them as the reference does" if driven else ""))
            work = self.work / "runs" / uid
            if dry:
                shutil.rmtree(work, ignore_errors=True)
                try:
                    self.replay(split, bench, name, replayer, work)
                finally:
                    self.clear(kind, work)
                self.say(f"dry: {len(split.runs)} runs, {len(split.nodes())} nodes replayed in "
                         f"{time.monotonic() - began:.0f} s; logged, and nothing is scored or spent")
                return None
            kept = self.state / "uses" / uid
            if kept.exists() or work.exists():
                raise Failed(f"{uid} has files and no ledger line: move {kept} and {work} aside; nothing is spent")
            entry = {
                "n": n, "id": uid, "kind": kind, "status": "started", "note": note, "candidate": name,
                "time": datetime.now(timezone.utc).isoformat(timespec="seconds"), "commit": commit,
                "bench_sha256": sha, "reference_commit": ref_meta["commit"], "reference_sha256": ref_meta["sha256"],
                "pins": pins, "gate_sha256": gate_sha, "harness": provenance(self.repo),
                **({DRIVEN: driven} if driven else {}),
            }
            self.ledger.append(entry)
            self.charged = True
            self.say(f"{uid} charged ({self.ledger.left(kind)} {kind} uses left after it)" if budgeted else
                     f"{uid} logged (of no budget: it spends no use)")
            spent = "is spent, marked failed" if budgeted else "is marked failed"
            try:
                self.replay(split, bench, name, replayer, work)
                tally, nulls, ticks = self.score(split, work)
                summary = scores.summarize(tally)
                judged = scores.verdict(summary, gate)
                self.keep(kept, entry, summary, judged, tally)
                if budgeted:
                    self.view(kept, entry, scores.designer(summary, judged, nulls, ticks,
                                                           scores.worst(tally) if kind == "dev" else None))
                done = {"status": "done", "wall": round(time.monotonic() - began, 1),
                        "headline": summary.get("pooled", {}).get("all"), "verdict": judged}
                self.ledger.update(n, done)
            except BaseException as e:
                reason = str(e) if isinstance(e, Failed) else type(e).__name__
                self.ledger.update(n, {"status": "failed", "reason": replay_dev.one_line(reason),
                                       "wall": round(time.monotonic() - began, 1)})
                if budgeted:
                    with contextlib.suppress(OSError):
                        self.view(kept, entry, "the use failed and is spent: there are no figures\n")
                        self.say(f"for the designer, this file alone: {kept / VIEW}")
                if isinstance(e, Failed):
                    raise Failed(f"{e}; {uid} {spent} in the ledger") from None
                if isinstance(e, KeyboardInterrupt):
                    raise
                raise Failed(f"{type(e).__name__}; {uid} {spent} in the ledger") from None
            finally:
                self.clear(kind, work)
            self.report(kind, uid, split, tally, summary, judged, nulls, ticks)
            return {**entry, **done}

    def clear(self, kind, work):
        """Removes of a use's readings the references', and outside DEV all."""
        for d in [work / sub for sub in REFS] if kind == "dev" else [work]:
            shutil.rmtree(d, ignore_errors=True)

    def keep(self, d, entry, summary, judged, tally):
        d.mkdir(parents=True)
        out = {**{k: entry[k] for k in ("id", "kind", "candidate", "commit", "note", "reference_commit")},
               "runs": tally.runs, "rows": tally.rows, "groups": summary, "verdict": judged}
        replay_dev.put(d / "summary.json", json.dumps(out, indent=1) + "\n", 0o600)
        replay_dev.put(d / "tables.txt", scores.table(summary) + "\n", 0o600)

    def view(self, d, entry, text):
        """Writes a use's designer view: `text` under what names the use."""
        head = f"{entry['id']}: {entry['candidate']} at {entry['commit']}"
        replay_dev.put(d / VIEW, f"{head}\n\n{text}", 0o600)

    def report(self, kind, uid, split, tally, summary, judged, nulls, ticks):
        self.say("", f"{uid} ({split.name}: {tally.runs} runs, {tally.rows} rows; the candidate read nothing at "
                     f"{nulls} of {ticks} ticks)", scores.table(summary), "")
        if kind == "dev":
            self.say(f"the runs worst against main ({scores.WORST} at most, worst first):")
            self.say(*([f"  {rid}" for rid in scores.worst(tally)] or ["  none is worse"]))
        self.say("verdict:", *(f"  {group:28} {word}" for group, word in judged))
        self.say("PASS" if all(word == "pass" for _, word in judged) else "FAIL")
        self.budgets()
        if kind in KINDS:
            self.say(f"for the designer, this file alone: {self.state / 'uses' / uid / VIEW}")
        else:
            self.say(f"the tables are the coordinator's, kept in {self.state / 'uses' / uid}; no designer is told them")

    def show_ledger(self):
        # Sweeps, unless another call runs.
        with contextlib.suppress(Failed), self.lock():
            pass
        self.say(f"{'id':<15}{'time':<27}{'status':<11}candidate")
        for e in self.ledger.entries():
            status = "unfinished" if e.get("status") == "started" else e.get("status", "?")
            judged = e.get("verdict")
            word = "" if not judged else f" {'PASS' if all(w == 'pass' for _, w in judged) else 'FAIL'}"
            self.say(f"{e['id']:<15}{e.get('time', '-'):<27}{status:<11}{e.get('candidate')}@"
                     f"{str(e.get('commit'))[:9]}{word}  {e.get('note', '')}"
                     f"{'  (' + e['reason'] + ')' if e.get('reason') else ''}")
        if bad := self.ledger.unreadable():
            self.say(f"{bad} lines that aren't a use: nothing is charged until they are seen to")
        self.budgets()

    # --- the ceiling --------------------------------------------------------

    def ceiling_export(self, out):
        """The CEILING split's inputs joined to its truth into `out`, a new
        directory (the module's docs)."""
        with self.lock():
            self.require_supplement()
            reference, _ = self.reference()
            self.check_pins(self.pins())
            split = self.split("ceiling")
            split.verify()
            out = Path(out).resolve()
            held = [self.private.resolve(), *(root.resolve() for root in split.roots)]
            if any(out.is_relative_to(h) for h in held):
                raise Failed("--out can't lie in the corpus")
            if any(out.is_relative_to(h) for h in self.checkouts()):
                raise Failed("--out can't lie in the repository or a worktree of it")
            if out.exists():
                raise Failed(f"{out} is there already")
            self.log({"cmd": "ceiling-export", "out": str(out)})
            out.mkdir(parents=True, mode=0o700)
            self.work.mkdir(parents=True, exist_ok=True)
            runs, rows = {}, 0
            with tempfile.TemporaryDirectory(prefix="check-", dir=self.work) as d:
                d = Path(d)
                tasks = [(f"the reference on {nid}", piped(reference, REFERENCE, split.file(rid, nid)), d / nid)
                         for rid, nid in split.nodes()]
                replay_dev.run_all(tasks, replay_limit(len(tasks)), self.repo)
                for rid, run in split.runs.items():
                    truth = split.truth(rid)
                    try:
                        rows += self.export_run(out, split, rid, run, truth, d, runs)
                    except OSError:
                        raise
                    except Exception as e:  # its message could quote the truth
                        raise Failed(f"{rid}: it doesn't export ({type(e).__name__})") from None
            (out / "runs.json").write_text(json.dumps(runs, indent=1, sort_keys=True) + "\n")
            self.say(f"{len(runs)} runs of CEILING's, {sum(len(r['nodes']) for r in runs.values())} nodes, {rows} "
                     f"truth rows in {out}")

    def checkouts(self):
        """The repository's worktrees and its shared git directory."""
        listed = dev_run.git(self.repo, "worktree", "list", "--porcelain")
        common = dev_run.git(self.repo, "rev-parse", "--path-format=absolute", "--git-common-dir")
        if not listed or not common:
            raise Failed("git doesn't say where the repository's checkouts are")
        found = [x.removeprefix("worktree ") for x in listed.splitlines() if x.startswith("worktree ")]
        return [Path(x).resolve() for x in (*found, common.strip(), self.repo)]

    def export_run(self, out, split, rid, run, truth, replayed, runs):
        steps = scores.up_steps(run["env"], truth["nodes"])
        (out / "inputs" / rid).mkdir(parents=True)
        (out / "truth" / rid).mkdir(parents=True)
        nodes, n = {}, 0
        for nid, node in sorted(truth["nodes"].items()):
            shutil.copyfile(split.file(rid, nid), out / "inputs" / rid / f"{nid}.ppcap.zst")
            ref = scores.Reference((replayed / nid).read_text())
            host_steps = steps.get(node["host"], [])
            scored = {r["t"]: r for r in scores.node_rows(node, ref, None, host_steps)}
            text = io.StringIO()
            w = csv.writer(text, lineterminator="\n")
            w.writerow(("at_ns", "t_ms", "truth_bps", "rate_bytes", "scored", "role", "filled", "competing", "main",
                        "uplink"))
            for row in node["rows"]:
                t = row[0]
                s = scored.get(t)
                rest = ((1, s["role"], int(s["filled"] == "filled"), int(s["competing"]), s["main"], s["uplink"])
                        if s else (0, None, None, None, None, None))
                w.writerow((node["t0_ns"] + t * 1_000_000, t, row[1], row[4], *rest))
                n += 1
            (out / "truth" / rid / f"{nid}.csv").write_text(text.getvalue())
            nodes[nid] = {**{k: node[k] for k in ("host", "role", "t0_ns", "first_ms", "last_ms", "crashed")},
                          "steps": host_steps}
        runs[rid] = {**{k: run[k] for k in ("family", "stack", "bucket", "seed", "exp", "i", "held_up", "held_kbit",
                                            "variant", "env")}, "nodes": nodes}
        return n
