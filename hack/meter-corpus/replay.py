#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Scores candidate upload meters on the corpus (scorer.py: the rules;
scores.py: the scores).

    hack/meter-corpus/replay.py build --commit SHA         a candidate's meter_bench, sandboxed
    hack/meter-corpus/replay.py reference --commit SHA     pin the reference bench
    hack/meter-corpus/replay.py freeze-gate FILE           freeze the gated groups, once
    hack/meter-corpus/replay.py run NAME --commit SHA --note "<what changed>" [--dry]
    hack/meter-corpus/replay.py validate NAME --commit SHA [--dry]
    hack/meter-corpus/replay.py test NAME --commit SHA [--dry]
    hack/meter-corpus/replay.py driven NAME --commit SHA [--note "<why>"]
    hack/meter-corpus/replay.py ledger
    hack/meter-corpus/replay.py ceiling-export --out DIR

`run`, `validate` and `test` each charge a use: only the coordinator calls
them without `--dry`, in the background with no timeout around the call
(scorer.py). `driven` scores the candidate-driven set as `run` scores DEV,
of the candidate that drove it alone, logged in the ledger and of no budget,
its tables the coordinator's alone (scorer.py, "The driven set"); it is
called as a use is. `--inputs DIR`
names the corpus's inputs where they aren't in a checkout's
target/meter-corpus.
"""

import argparse
import os
import signal
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import corpus  # noqa: E402
import harness  # noqa: E402
import scorer  # noqa: E402
from dev_run import Failed, Stopped  # noqa: E402

KIND = {"run": "dev", "validate": "validation", "test": "test", "driven": scorer.DRIVEN}


def stopped(signum, _frame):
    raise Stopped(f"stopped by {signal.Signals(signum).name}")


def trap():
    """A SIGTERM or SIGHUP stops a call, one it was started ignoring (nohup)
    aside."""
    for s in (signal.SIGTERM, signal.SIGHUP):
        if signal.getsignal(s) != signal.SIG_IGN:
            signal.signal(s, stopped)


def main(argv=None, made=None):
    parser = argparse.ArgumentParser(prog="replay.py", description=__doc__, allow_abbrev=False,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="cmd", required=True)

    def add(name, *flags):
        p = sub.add_parser(name, allow_abbrev=False)
        for flag, kw in flags:
            p.add_argument(flag, **kw)
        return p

    commit = ("--commit", {"required": True, "metavar": "SHA"})
    inputs = ("--inputs", {"type": Path})
    name = ("name", {"metavar": "NAME"})
    dry = ("--dry", {"action": "store_true", "help": "check and replay: logged, and nothing is scored or spent"})
    add("build", commit)
    add("reference", commit)
    add("freeze-gate", ("file", {"type": Path}))
    add("run", name, commit, ("--note", {"default": ""}), dry, inputs)
    add("validate", name, commit, dry, inputs)
    add("test", name, commit, dry, inputs)
    add("driven", name, commit, ("--note", {"default": ""}), inputs)
    add("ledger")
    add("ceiling-export", ("--out", {"required": True, "type": Path}), inputs)
    a = parser.parse_args(argv)
    try:
        s = made or scorer.Scorer(corpus.private_root(), getattr(a, "inputs", None))
        if a.cmd == "build":
            s.build(a.commit)
        elif a.cmd == "reference":
            s.pin_reference(a.commit)
        elif a.cmd == "freeze-gate":
            s.freeze_gate(a.file)
        elif a.cmd in KIND:
            s.use(KIND[a.cmd], a.name, a.commit, getattr(a, "note", ""), getattr(a, "dry", False))
        elif a.cmd == "ledger":
            s.show_ledger()
        else:
            s.ceiling_export(a.out)
        return 0
    except (Failed, harness.Failed) as e:
        print(f"replay.py: {e}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("replay.py: interrupted", file=sys.stderr)
        return 130


if __name__ == "__main__":
    # No git or sim setting of the caller's moves the records or the children,
    # which leave the machine's cores to others.
    os.nice(10)
    for k in [k for k in os.environ if k.startswith(("STRIMS_", "GIT_"))]:
        del os.environ[k]
    trap()
    sys.exit(main())
