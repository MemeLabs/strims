#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The controller program's bench: its spec, its frozen objective and its
ledger of uses (ledger.py's docs: the rules). A thin command line over
spec.py, objective.py, ledger.py and view.py.

  bench.py spec        SPEC_SHA, each kind's cells, seeds and budget, DEV's
                       cells (VALIDATION's and TEST's by count alone)
  bench.py freeze      freezes the objective into the ledger's header, once,
                       before any use
  bench.py status      the frozen pins and whether any changed since, the
                       budgets left, and every use
  bench.py use --kind KIND --lane LANE --arm NAME=REF[:KEY=VALUE,...] ...
               --exp EXP [--label NAME=ARM_LABEL ...] --farm-usd USD
               [--tokens N] --note TEXT
                       one use of rows already run: the arms (the base
                       first, then the judged arm; DEV and the ceiling may
                       add diagnostic ones) are the experiment EXP's arms
                       of those labels (an arm's name by default), each job
                       checked against its arm's commit and its cell before
                       anything is charged. VALIDATION's and TEST's rows
                       are read from the ledger's private lake. Prints the
                       designer's view (and where a held use's full tables
                       are kept). The runner that builds and runs the arms
                       comes next, on ledger.use's sides_of.
"""

import argparse
import os
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import ledger as ledger_lib  # noqa: E402
import objective  # noqa: E402
import spec  # noqa: E402
from spec import Refused  # noqa: E402


def parse_arm(text):
    """NAME=REF[:KEY=VALUE,...] as (name, ref, env)."""
    name, _, rest = text.partition("=")
    ref, _, env = rest.partition(":")
    if not name or not ref:
        raise Refused(f"{text}: an arm is NAME=REF[:KEY=VALUE,...]")
    pairs = {}
    for kv in filter(None, env.split(",")):
        key, eq, value = kv.partition("=")
        if not eq:
            raise Refused(f"{text}: an arm's settings are KEY=VALUE")
        pairs[key] = value
    return name, ref, pairs


def show_spec():
    computed = spec.spec_sha()
    print(f"SPEC_SHA {spec.SPEC_SHA}" + ("" if computed == spec.SPEC_SHA else
                                         f" (its constants give {computed}: SPEC_SHA is stale)"))
    for kind, k in spec.KINDS.items():
        first, last = k["seeds"]
        print(f"  {kind:11} {k['split']:11} {len(spec.cells_of(kind)):3} cells, seeds {first}-{last}, "
              f"budget {k['budget']}")
    print(f"  testbed seeds {spec.TESTBED_SEEDS[0]}-{spec.TESTBED_SEEDS[1]}")
    print(f"infeasible: {', '.join(spec.INFEASIBLE) or 'none'}")
    print("\nDEV-core:")
    for c in spec.cells_of("dev-core"):
        print(f"  {c['name']:40} {c['why']}")
    print(f"\nDEV ({len(spec.DEV)} cells):")
    for c in spec.DEV:
        print(f"  {c['name']:40} {c['why']}")
    print(f"\nVALIDATION: {len(spec.VALIDATION)} cells; TEST: {len(spec.TEST)} cells")


def show_status(ledger):
    print(f"ledger: {ledger.path}")
    head = ledger.header()
    if head is None:
        print("not frozen: `bench.py freeze`")
    else:
        now = objective.pins(spec.spec_sha())
        changed = sorted(k for k in set(head["pins"]) | set(now) if head["pins"].get(k) != now.get(k))
        print(f"frozen {head['time']}: " + ("every pin as frozen" if not changed else
                                            f"CHANGED since: {', '.join(changed)} (uses refuse)"))
    print("budgets: " + ", ".join(f"{ledger.left(k)} of {v['budget']} {k}" for k, v in spec.KINDS.items()))
    if bad := ledger.unreadable():
        print(f"{bad} lines that aren't a use: nothing is charged until they are seen to")
    print(f"\n{'id':15}{'time':27}{'status':11}{'lane':10}{'verdict':9}arms, note")
    for e in ledger.entries():
        verdict = "" if e.get("status") != "done" else "PASS" if e.get("passed") else "FAIL"
        arms = ", ".join(f"{a['name']}@{a['sha'][:9]}" for a in e.get("arms") or ())
        why = f"  ({e['reason']})" if e.get("reason") else ""
        print(f"{e['id']:15}{e.get('time', '-'):27}{e.get('status', '?'):11}{str(e.get('lane')):10}{verdict:9}"
              f"{arms}; {e.get('note', '')}{why}")


def use(ledger, args):
    arms = []
    for text in args.arm:
        name, ref, env = parse_arm(text)
        arms.append(ledger_lib.arm(name, ref, env))
    labels = {a["name"]: a["name"] for a in arms}
    for text in args.label or ():
        name, eq, label = text.partition("=")
        if not eq or name not in labels:
            raise Refused(f"{text}: a label is NAME=ARM_LABEL of an arm's name")
        labels[name] = label
    if spec.KINDS.get(args.kind, {}).get("split") in objective.HELD:
        if not (ledger.sim_db / "lake").is_dir():
            raise Refused(f"no private lake under {ledger.sim_db}: VALIDATION's and TEST's rows are run and "
                          "indexed there (the runner's); nothing is spent")
        os.environ["SIM_DB_ROOT"] = str(ledger.sim_db)
    ledger_lib.check_arms(args.kind, arms)
    sides = ledger_lib.rows_sides(args.exp, labels, args.kind, arms)
    entry = ledger_lib.use(ledger, args.kind, args.lane, arms, lambda cells, seeds: sides, args.note,
                           args.farm_usd, args.tokens)
    print()
    print(entry["view"])
    if entry.get("private"):
        print(f"the full tables are the coordinator's, kept in {entry['private']}; no designer is told them")
    print("budget: " + ", ".join(f"{ledger.left(k)} of {v['budget']} {k}" for k, v in spec.KINDS.items()))


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("spec")
    sub.add_parser("freeze")
    sub.add_parser("status")
    u = sub.add_parser("use")
    u.add_argument("--kind", required=True, choices=list(spec.KINDS))
    u.add_argument("--lane", required=True)
    u.add_argument("--arm", action="append", required=True)
    u.add_argument("--exp", required=True)
    u.add_argument("--label", action="append")
    u.add_argument("--farm-usd", type=float, required=True)
    u.add_argument("--tokens", type=int)
    u.add_argument("--note", required=True)
    args = ap.parse_args(argv)
    try:
        if args.cmd == "spec":
            show_spec()
            return
        ledger = ledger_lib.Ledger()
        if args.cmd == "freeze":
            computed = spec.spec_sha()
            if computed != spec.SPEC_SHA:
                raise Refused("spec.py's constants aren't its SPEC_SHA: nothing is frozen")
            with ledger.lock():
                ledger.freeze(objective.pins(computed))
            print(f"frozen into {ledger.path}: " + ", ".join(f"{k} {v}" for k, v in ledger.header()["pins"].items()))
        elif args.cmd == "status":
            show_status(ledger)
        else:
            use(ledger, args)
    except Refused as e:
        sys.exit(f"bench.py: {e}")


if __name__ == "__main__":
    sys.path.insert(0, str(HERE.parent))
    from simlab import bootstrap

    bootstrap.engine(__file__)
    main()
