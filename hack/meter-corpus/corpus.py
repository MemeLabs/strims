#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The upload meter's corpus (harness.py: the rules, the files; corpus_spec.py:
the runs).

    hack/meter-corpus/corpus.py spec           how many runs, by split, family and role
    hack/meter-corpus/corpus.py build          the sim and meter_bench, into the private directory
    hack/meter-corpus/corpus.py record         the corpus, resumably: exit 3, call it again
    hack/meter-corpus/corpus.py pilot          some of DEV's runs, in directories of their own
    hack/meter-corpus/corpus.py status         what there is
    hack/meter-corpus/corpus.py link-build     the sim that writes the link figures
    hack/meter-corpus/corpus.py link           the link figures of a published corpus: exit 3, call it again
    hack/meter-corpus/corpus.py retry          try the stuck runs again
    hack/meter-corpus/corpus.py abandon        refuse the stuck runs
    hack/meter-corpus/corpus.py tally          the pilot's runs by role and filled or not, counts alone,
                                               and what they make of each split's

`link` adds the truth's link figures (harness.py, "The link figures") with the
sim `link-build` made: once, for the corpus and the supplement alike (the
driven set's are its own sim's).

With `--supplement`, `spec`, `build`, `record`, `status`, `retry`, `abandon`
and `link` are of the supplement (supplement_spec.py): its private directory is
`meter-corpus/supplement/`, with binaries and a pinned spec of its own, and its
inputs are `target/meter-corpus-supplement/`. The corpus's own are left as they
are.

With `--driven`, they are of the candidate-driven set (driven_spec.py), in
`meter-corpus/driven/` and `target/meter-corpus-driven/`, the corpus's and the
supplement's left as they are. `build --driven --commit SHA` builds at the
commit SHA, whose sim drives and records, in a worktree of it under
target/meter-corpus-driven-build/ with a target directory no other build uses,
and refuses a commit whose sim hasn't the driving meter (driven_spec.DRIVER) or
which doesn't hold driven_spec.REQUIRED_COMMIT; the build is dirty, and
`record` refuses it, where this checkout's hack/meter-corpus, which records,
is. `record` refuses a run whose nodes weren't all of the driving meter
(driven_spec.METER). Its `link` takes the set's own sim. Its `spec` says,
besides, how long `record` and `link` take of the machine at `--jobs`, from
the walls the corpus's and the supplement's DEV runs took to simulate (the
extraction and checks of a run come on top), with `--private DIR` those in
DIR and DIR/supplement.

`record` takes every run of every split: no flag chooses. `pilot` takes the
runs corpus_spec.pilot_runs names, in `meter-corpus/pilot/` beside the
corpus's private files and `target/meter-corpus-pilot/`, with the binaries
`build` made, which it doesn't hold to be clean or of any commit.
`--private DIR` and `--inputs DIR` put either elsewhere (a trial's);
`--jobs N` sets how many sims run at once.
"""

import argparse
import collections
import json
import os
import re
import shutil
import signal
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import corpus_spec  # noqa: E402
import driven_spec  # noqa: E402
import harness  # noqa: E402
import supplement_spec  # noqa: E402
from harness import Failed  # noqa: E402

REPO = HERE.parent.parent
# The commands of the driven set.
DRIVEN = ("spec", "build", "record", "status", "retry", "abandon", "link")
# Under target/: where `build --driven` checks its commit out and builds.
DRIVEN_BUILD = "meter-corpus-driven-build"


def private_root():
    common = harness.git(REPO, "rev-parse", "--path-format=absolute", "--git-common-dir")
    if not common:
        raise Failed("no git repository to keep the truth in")
    return Path(common) / "meter-corpus"


def dirs(pilot=False, supplement=False, driven=False, private=None, inputs=None, top=None):
    """(the private directory whose bin/ the recording's binaries are in,
    the one recorded into, the inputs, the directory of the binaries whose
    sim makes the link figures) of a call; `top` is the corpus's private
    directory, private_root() where None."""
    top = Path(top) if top is not None else private_root()
    own = "supplement" if supplement else "driven" if driven else None
    root = Path(private) if private else top / own if own else top
    name = "meter-corpus" + (f"-{own}" if own else "-pilot" if pilot else "")
    linker = root / "bin" if driven else (Path(private) if private else top) / "link" / "bin"
    into = root / "pilot" if pilot and not private else root
    return root, into, Path(inputs) if inputs else REPO / "target" / name, linker


def spec_lines(spec=corpus_spec):
    runs = spec.runs()
    yield f"{len(runs)} runs, spec sha {corpus_spec.spec_sha(runs)}"
    for split, seeds in spec.SPLITS.items():
        rs = [r for r in runs if r.split == split]
        um = sum(r.exp == corpus_spec.UPLINK for r in rs)
        yield (f"\n{split}: seeds {seeds[0]}-{seeds[-1]}, {len(rs)} runs, {um} of them uplink-meter; "
               f"{sum(r.held_up for r in rs)} draw held-out uplinks, {sum(r.held_kbit for r in rs)} held-out stream "
               f"rates, {sum(r.variant for r in rs)} are variants, "
               f"{sum(corpus_spec.competes(r.env) for r in rs)} have competing uploads")
        for family, n in sorted(collections.Counter(r.family for r in rs).items()):
            yield f"  {family:16} {n:4}"
        yield "  runs that can show each role:"
        for role in corpus_spec.GATED_ROLES:
            yield f"    {role:18} {sum(role in spec.ROLES[r.family] for r in rs):4}"


def driven_lines(runs, walls, jobs):
    """What `record --driven` and `link --driven` take of the machine at
    `jobs` sims at once of the driven set's `runs`: the sims' walls, each a
    DEV run's of its settings in `walls` ({DEV run's name: wall, s}), its
    family's mean where that run has none, or every run's."""
    again = [r for r in runs if corpus_spec.competes(r.env)]
    if not walls:
        yield "no DEV run's wall is recorded here to say how long the set takes"
        return
    families = collections.defaultdict(list)
    for r in runs:
        if driven_spec.dev_name(r) in walls:
            families[r.family].append(walls[driven_spec.dev_name(r)])
    every = sum(walls.values()) / len(walls)

    def wall(r):
        own = families.get(r.family)
        return walls.get(driven_spec.dev_name(r), sum(own) / len(own) if own else every)

    took = sum(map(wall, runs)) + sum(map(wall, again))
    own = sum(driven_spec.dev_name(r) in walls for r in runs)
    others = ", the others their family's mean" if own < len(runs) else ""
    yield (f"estimated wall at --jobs {jobs}: {took / jobs / 3600:.1f} h of sims, {len(runs)} recorded and "
           f"{len(again)} again for their link figures, from DEV's recorded walls ({own} of the {len(runs)} runs' "
           f"own{others}); the extraction and checks of each run come on top")


# What the binaries and the harness are made of; the harness alone.
SOURCES = ("crates", "third_party", "Cargo.toml", "Cargo.lock", ".cargo", "rust-toolchain.toml", "hack/meter-corpus")
HARNESS = ("hack/meter-corpus",)


def checkout(repo, sources=SOURCES):
    """(HEAD, whether anything of `sources` differs from it)."""
    status = harness.git(repo, "status", "--porcelain", "--", *sources)
    return harness.git(repo, "rev-parse", "HEAD"), status != ""


def cargo(cwd=REPO, env=None, locked=False):
    """The sim and meter_bench built from the checkout `cwd`, by target
    name."""
    argv = ["nice", "cargo", "build", "--release", *(["--locked"] if locked else []), "-p", "strims-sim",
            "--test", "scenarios", "--example", "meter_bench", "--message-format=json-render-diagnostics"]
    try:
        got = subprocess.run(argv, cwd=cwd, env=env, stdout=subprocess.PIPE, text=True, timeout=14 * 60)
    except subprocess.TimeoutExpired:
        raise Failed("the build ran past 14 minutes: call it again, which goes on from what it built") from None
    if got.returncode:
        raise Failed("the build failed")
    built = {}
    for line in got.stdout.splitlines():
        m = json.loads(line)
        if m.get("reason") == "compiler-artifact" and m.get("executable"):
            built[m["target"]["name"]] = m["executable"]
    return built


def cargo_at(repo, commit, make=cargo):
    """The sim and meter_bench built at `commit`, by target name: in a
    worktree of it under target/DRIVEN_BUILD/src, made for the build and
    removed after it, into target/DRIVEN_BUILD/cargo, which no other build
    uses. A worktree made for a build is newer than everything built there
    before it, so cargo builds every workspace crate from it."""
    room = Path(repo) / "target" / DRIVEN_BUILD
    src = room / "src"

    def remove():
        if src.exists():
            harness.git(repo, "worktree", "remove", "--force", str(src))
            shutil.rmtree(src, ignore_errors=True)
        harness.git(repo, "worktree", "prune")

    remove()
    room.mkdir(parents=True, exist_ok=True)
    if harness.git(repo, "worktree", "add", "--detach", str(src), commit) is None:
        raise Failed(f"git doesn't check {commit[:12]} out")
    try:
        env = {**harness.clean_env(), "CARGO_TARGET_DIR": str(room / "cargo"), "CARGO_INCREMENTAL": "0"}
        return make(src, env, True)
    finally:
        remove()


def holds_flag(repo, commit, flag):
    """Whether the sim at `commit` takes `flag` in STRIMS_SIM_EXP: its
    spec.rs's EXP_FLAGS names it."""
    text = harness.git(repo, "show", f"{commit}:crates/strims-sim/src/spec.rs") or ""
    flags = re.search(r"pub const EXP_FLAGS: &\[&str\] = &\[(.*?)\];", text, re.S)
    return bool(flags) and f'"{flag}"' in flags.group(1)


def keep(private, built, record):
    """Keeps the built sim and meter_bench in `private`, and `record` of
    them."""
    bin_dir = private / "bin"
    private.mkdir(parents=True, exist_ok=True)
    os.chmod(private, 0o700)
    bin_dir.mkdir(exist_ok=True)
    for name, target in (("sim", "scenarios"), ("meter_bench", "meter_bench")):
        tmp = bin_dir / f".{name}"
        shutil.copy2(built[target], tmp)
        os.replace(tmp, bin_dir / name)
    harness.write(bin_dir / "build.json", harness.dumps(record))


def unpinned(private):
    if (private / "meta.json").exists():
        raise Failed("this corpus is recording with its binaries: building would replace them")


def build(private, repo=REPO, make=cargo):
    """Builds the sim and meter_bench from this checkout, and keeps them."""
    unpinned(private)
    before = checkout(repo)
    built = make()
    commit, dirty = checkout(repo)
    # A checkout that moved while it built is dirty too.
    dirty = dirty or before != (commit, dirty)
    keep(private, built, {"commit": commit, "dirty": dirty})
    print(f"built {commit}{' (dirty: `record` refuses it)' if dirty else ''}")


def build_driven(private, rev, repo=REPO, make=cargo_at):
    """Builds the driven set's sim and meter_bench at the commit `rev`,
    which must have the driving meter, and keeps them; dirty where the
    harness of the checkout `repo`, which records with them, is."""
    unpinned(private)
    commit = harness.git(repo, "rev-parse", "--verify", "--quiet", "--end-of-options", f"{rev}^{{commit}}")
    if not commit:
        raise Failed(f"{rev} names no commit here")
    if not holds_flag(repo, commit, driven_spec.DRIVER):
        raise Failed(f"{commit[:12]}'s sim has no STRIMS_SIM_EXP={driven_spec.DRIVER}: nothing is built")
    if harness.git(repo, "merge-base", "--is-ancestor", driven_spec.REQUIRED_COMMIT, commit) is None:
        raise Failed(f"{commit[:12]} doesn't hold {driven_spec.REQUIRED_COMMIT[:12]}: nothing is built")
    before = checkout(repo, HARNESS)
    built = make(repo, commit)
    after = checkout(repo, HARNESS)
    # A checkout that moved while it built is dirty too.
    dirty = after[1] or before != after
    keep(private, built, {"commit": commit, "dirty": dirty})
    print(f"built {commit}, whose sim drives with {driven_spec.DRIVER}"
          + (" (this checkout's hack/meter-corpus is dirty: `record` refuses it)" if dirty else ""))


def tools(bin_dir):
    out = {name: bin_dir / name for name in harness.BINARIES}
    if not all(p.exists() for p in out.values()):
        raise Failed("no binaries: `corpus.py build` makes them")
    return {**out, **harness.read_json(bin_dir / "build.json")}


def jobs():
    return max(1, min(12, os.cpu_count() - 4))


def tally_lines(tally):
    """The pilot's runs of each gated group, and how many that makes of each
    split's, family by family."""
    ran = {f: n for (f, role, _), n in tally.items() if role is None}
    yield f"{sum(ran.values())} pilot runs recorded; a group needs 32 runs a split"
    yield f"{'role':18} {'':8} {'pilot':>5}  " + "  ".join(f"{s:>10}" for s in corpus_spec.SPLITS)
    for role in corpus_spec.GATED_ROLES:
        for filled in (True, False):
            got = {f: n for (f, r, x), n in tally.items() if (r, x) == (role, filled)}
            of = [sum(n * got.get(f, 0) / ran[f] for f, n in corpus_spec.counts(split) if f in ran)
                  for split in corpus_spec.SPLITS]
            yield (f"{role:18} {'filled' if filled else 'unfilled':8} {sum(got.values()):5}  "
                   + "  ".join(f"{x:10.0f}" for x in of))


def interrupt(signum, _frame):
    raise SystemExit(128 + signum)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("spec", "build", "record", "pilot", "status", "retry", "abandon",
                                            "tally", "link-build", "link"))
    parser.add_argument("--supplement", action="store_true", help="of the supplement's runs")
    parser.add_argument("--driven", action="store_true", help="of the candidate-driven set's runs")
    parser.add_argument("--commit", metavar="SHA", help="--driven build's: the commit whose sim drives and records")
    parser.add_argument("--private", type=Path)
    parser.add_argument("--inputs", type=Path)
    parser.add_argument("--jobs", type=int, default=jobs())
    args = parser.parse_args(argv)
    spec = supplement_spec if args.supplement else driven_spec if args.driven else corpus_spec
    try:
        if args.supplement and args.driven:
            raise Failed("--supplement or --driven, not both")
        if args.driven and args.command not in DRIVEN:
            raise Failed(f"the driven set has no {args.command}")
        if (args.commit is not None) != (args.driven and args.command == "build"):
            raise Failed("`build --driven` takes --commit SHA, and nothing else does")
        pilot = args.command in ("pilot", "tally")
        if pilot and args.supplement:
            raise Failed(f"the supplement has no {args.command}")
        root, private, inputs, linker = dirs(pilot, args.supplement, args.driven, args.private, args.inputs)
        if args.command == "spec":
            print("\n".join(spec_lines(spec)))
            if args.driven:
                top, runs = args.private or private_root(), driven_spec.runs()
                names = [driven_spec.dev_name(r) for r in runs]
                walls = {**harness.recorded_walls(top, names), **harness.recorded_walls(top / "supplement", names)}
                print("\n".join(driven_lines(runs, walls, args.jobs)))
            return 0
        if corpus_spec.spec_sha(spec.runs()) != spec.SPEC_SHA:
            raise Failed(f"{spec.__name__}.py's runs aren't the ones SPEC_SHA pins")
        if args.command == "link-build":
            build(linker.parent)
            return 0
        if args.command == "build":
            if args.driven:
                build_driven(root, args.commit)
            else:
                build(root)
            return 0
        runs = corpus_spec.pilot_runs() if pilot else spec.runs()
        limits = {"strict": False, "max_refused": 1, "max_refused_family": 1} if pilot else {}
        if args.driven:
            limits.update(required=driven_spec.REQUIRED_COMMIT, meter=driven_spec.METER)
        corpus = harness.Corpus(private, inputs, runs, spec.SPEC_SHA, **limits)
        corpus.open()
        try:
            if args.command == "status":
                corpus.status()
                return 0
            if args.command == "retry":
                corpus.retry()
                return 0
            if args.command == "abandon":
                corpus.abandon()
                return 0
            if args.command == "tally":
                print("\n".join(tally_lines(corpus.tally())))
                return 0
            for caught in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
                signal.signal(caught, interrupt)
            if args.command == "link":
                return 0 if corpus.link(tools(linker)["sim"], args.jobs) else 3
            done = corpus.record(tools(root / "bin"), args.jobs)
            corpus.status()
            if pilot:
                print("\n".join(corpus.table()))
            return 0 if done else 3
        finally:
            corpus.close()
    except Failed as e:
        print(f"corpus: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
