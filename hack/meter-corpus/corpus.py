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
sim `link-build` made: once, for the corpus and the supplement alike.

With `--supplement`, `spec`, `build`, `record`, `status`, `retry`, `abandon`
and `link` are of the supplement (supplement_spec.py): its private directory is
`meter-corpus/supplement/`, with binaries and a pinned spec of its own, and its
inputs are `target/meter-corpus-supplement/`. The corpus's own are left as they
are.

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
import shutil
import signal
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import corpus_spec  # noqa: E402
import harness  # noqa: E402
import supplement_spec  # noqa: E402
from harness import Failed  # noqa: E402

REPO = HERE.parent.parent


def private_root():
    common = harness.git(REPO, "rev-parse", "--path-format=absolute", "--git-common-dir")
    if not common:
        raise Failed("no git repository to keep the truth in")
    return Path(common) / "meter-corpus"


def spec_lines(spec=corpus_spec):
    runs = spec.runs()
    yield f"{len(runs)} runs, spec sha {corpus_spec.spec_sha(runs)}"
    for split, seeds in corpus_spec.SPLITS.items():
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


# What the binaries and the harness are made of.
SOURCES = ("crates", "third_party", "Cargo.toml", "Cargo.lock", ".cargo", "rust-toolchain.toml", "hack/meter-corpus")


def checkout(repo):
    """(HEAD, whether anything the corpus is made of differs from it)."""
    status = harness.git(repo, "status", "--porcelain", "--", *SOURCES)
    return harness.git(repo, "rev-parse", "HEAD"), status != ""


def cargo():
    """The sim and meter_bench built from this checkout, by target name."""
    argv = ["nice", "cargo", "build", "--release", "-p", "strims-sim", "--test", "scenarios",
            "--example", "meter_bench", "--message-format=json-render-diagnostics"]
    got = subprocess.run(argv, cwd=REPO, stdout=subprocess.PIPE, text=True, timeout=14 * 60)
    if got.returncode:
        raise Failed("the build failed")
    built = {}
    for line in got.stdout.splitlines():
        m = json.loads(line)
        if m.get("reason") == "compiler-artifact" and m.get("executable"):
            built[m["target"]["name"]] = m["executable"]
    return built


def build(private, repo=REPO, make=cargo):
    """Builds the sim and meter_bench from this checkout, and keeps them."""
    if (private / "meta.json").exists():
        raise Failed("this corpus is recording with its binaries: building would replace them")
    before = checkout(repo)
    built = make()
    commit, dirty = checkout(repo)
    bin_dir = private / "bin"
    private.mkdir(parents=True, exist_ok=True)
    os.chmod(private, 0o700)
    bin_dir.mkdir(exist_ok=True)
    for name, target in (("sim", "scenarios"), ("meter_bench", "meter_bench")):
        tmp = bin_dir / f".{name}"
        shutil.copy2(built[target], tmp)
        os.replace(tmp, bin_dir / name)
    # A checkout that moved while it built is dirty too.
    dirty = dirty or before != (commit, dirty)
    record = {"commit": commit, "dirty": dirty}
    harness.write(bin_dir / "build.json", harness.dumps(record))
    print(f"built {commit}{' (dirty: `record` refuses it)' if dirty else ''}")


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
    parser.add_argument("--private", type=Path)
    parser.add_argument("--inputs", type=Path)
    parser.add_argument("--jobs", type=int, default=jobs())
    args = parser.parse_args(argv)
    spec = supplement_spec if args.supplement else corpus_spec
    try:
        if args.command == "spec":
            print("\n".join(spec_lines(spec)))
            return 0
        if corpus_spec.spec_sha(spec.runs()) != spec.SPEC_SHA:
            raise Failed(f"{spec.__name__}.py's runs aren't the ones SPEC_SHA pins")
        pilot = args.command in ("pilot", "tally")
        if pilot and args.supplement:
            raise Failed(f"the supplement has no {args.command}")
        root = args.private or private_root() / ("supplement" if args.supplement else "")
        # The link figures' binaries, in the corpus's directory for both.
        linker = (args.private or private_root()) / "link"
        if args.command == "link-build":
            build(linker)
            return 0
        if args.command == "build":
            build(root)
            return 0
        private = root / "pilot" if pilot and not args.private else root
        name = "meter-corpus-pilot" if pilot else "meter-corpus-supplement" if args.supplement else "meter-corpus"
        inputs = args.inputs or REPO / "target" / name
        runs = corpus_spec.pilot_runs() if pilot else spec.runs()
        limits = {"strict": False, "max_refused": 1, "max_refused_family": 1} if pilot else {}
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
                return 0 if corpus.link(tools(linker / "bin")["sim"], args.jobs) else 3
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
