#!/usr/bin/env python3
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The controller program's bench: its spec, its frozen objective and its
ledger of uses (ledger.py's docs: the rules), and the runner of its uses
(runner.py's docs). A thin command line over spec.py, feasibility.py,
objective.py, ledger.py, runner.py and view.py.

  bench.py spec        SPEC_SHA, each kind's cells, seeds and budget, DEV's
                       cells (VALIDATION's and TEST's by count alone, and
                       how many are novel or shared: spec.py's docs)
  bench.py margins     every DEV cell's margin, what binds it and over
                       which span, or the reason a scripted one is out, and
                       which are infeasible (feasibility.py's docs);
                       VALIDATION's and TEST's infeasible cells by count
  bench.py freeze      freezes the objective into the ledger's header, once,
                       before any use: its pins, HEAD's commit (refused
                       while a pinned file or tree differs from it) and
                       the reference fixture's judgements
  bench.py rebaseline --reason TEXT
                       takes a change to a pinned file or tree (the
                       bench's code, the lab's, any file the judgement
                       path reads), which every use refuses until
                       then, once it is committed: the latest header's
                       commit's code (in a temporary worktree of it) and
                       the code as it is each judge the reference
                       fixture, which must give what the latest header
                       recorded, and re-score every done use from the
                       sides it kept, which must give the verdict,
                       primary point and interval and gate items it
                       recorded; the header's commit's code compares and
                       appends a header line (its pins, commit and
                       reference, the reason, the pins changed and those
                       added, the reference judgements added, its time,
                       the uses re-scored, and those unverified: a use
                       whose rows are gone from its catalog isn't
                       re-scored, its recorded verdict standing, and
                       blocks nothing).
                       SPEC_SHA and every constant the verdict
                       reads are the objective itself: no rebaseline moves
                       them, drops a pin or shrinks the objective's list
                       (ledger.py's rules)
  bench.py status      every header (the freeze, then each rebaseline) and
                       whether any pin changed since the latest, the
                       budgets left, and every use with the rule its
                       collapses are counted by (verdict or outcome)
  bench.py use KIND --lane LANE --arm NAME=REF[:KEY=VALUE,...] ... --note TEXT
               [--local | --farm] [--only CELL,...] [--seeds SEEDS]
               [--slots N] [--mem-gib GIB] [--farm-args ARGS] [--yes]
               [--tokens N]
                       one use: the arms (the base first, then the judged
                       arm; DEV and the ceiling may add diagnostic ones;
                       a KEY is an upper-case identifier, and a VALUE runs
                       to the next `,KEY=`, its commas kept, as in
                       STRIMS_SIM_EXP=carried-meter,relay-probe; each
                       STRIMS_SIM_EXP flag is checked against the sim at
                       the arm's commit before anything is charged:
                       ledger.check_exp),
                       each REF resolved to its commit, built, charged,
                       run at every cell and seed of KIND, scored, and its
                       view printed (runner.py's docs: where it runs,
                       where its rows go). Every arm must run every one:
                       a job that fails fails the use, spent. A dev-core
                       use may declare a subset (`--only` cells, `--seeds`
                       FIRST-LAST or comma-separated), which still spends
                       a use and is recorded; the other kinds take none.
                       --local runs here (dev-core's default), --farm on
                       the sim farm (the others'): it prints farm.py's
                       quote and spends nothing without --yes;
                       --farm-args go to farm.py's estimate and run
                       (`--local` runs the farm's matrices here). --tokens
                       records what the use's session spent.
  bench.py resume ID [--slots N] [--mem-gib GIB] [--farm-args ARGS] [--yes]
                       runs interrupted VALIDATION or TEST use ID again
                       under its id, charged once, from where it stopped
                       (runner.py's docs: interrupts), and prints its view;
                       a farm use's quote is every job's, and without
                       --yes nothing runs. A ^C or a SIGTERM stops a use
                       or a resume as `farm.py stop` stops its farm run;
                       a VALIDATION or TEST use is then marked
                       interrupted, to resume, any other failed.
  bench.py use KIND ... --exp EXP[,EXP...] [--label NAME=ARM_LABEL ...]
               [--only CELL,...] [--seeds SEEDS] --farm-usd USD
                       a DEV or ceiling use of rows already run: the
                       arms are the experiments' arms of those labels (an
                       arm's name by default). A use's farm run is one
                       experiment holding all its arms; several
                       experiments, each label in one of them, take runs
                       written an arm each. The arms must hold every
                       cell and seed of the use (a dev-core use's
                       declared subset), each job checked against its
                       arm's commit (or, a farm job, its key at that
                       commit: ledger.arms_job) and its cell before
                       anything is charged.
                       VALIDATION's and TEST's uses run their own jobs
                       once charged: never rows already run.
"""

import argparse
import math
import re
import shlex
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import feasibility  # noqa: E402
import ledger as ledger_lib  # noqa: E402
import objective  # noqa: E402
import runner  # noqa: E402
import spec  # noqa: E402
from spec import Refused  # noqa: E402


# A setting's KEY: an upper-case identifier, as the sims' knobs are.
KEY = r"[A-Z_][A-Z0-9_]*"


def parse_arm(text):
    """NAME=REF[:KEY=VALUE,...] as (name, ref, env). A KEY is an upper-case
    identifier before `=`, and a value runs to the next `,KEY=`, its commas
    kept: STRIMS_SIM_EXP is itself a comma list."""
    name, _, rest = text.partition("=")
    ref, _, env = rest.partition(":")
    if not name or not ref:
        raise Refused(f"{text}: an arm is NAME=REF[:KEY=VALUE,...]")
    pairs = {}
    for kv in re.split(rf",(?={KEY}=)", env) if env else ():
        got = re.fullmatch(rf"({KEY})=(.*)", kv, re.DOTALL)
        if not got:
            raise Refused(f"{text}: an arm's settings are KEY=VALUE, KEY an upper-case identifier")
        if got[1] in pairs:
            raise Refused(f"{text}: the arm sets {got[1]} twice")
        pairs[got[1]] = got[2]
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
    dev = [c["name"] for c in spec.DEV if c["name"] in spec.INFEASIBLE]
    print(f"infeasible: DEV's {', '.join(dev) or 'none'}; VALIDATION {held_infeasible(spec.VALIDATION)}, "
          f"TEST {held_infeasible(spec.TEST)}")
    print("\nDEV-core:")
    for c in spec.cells_of("dev-core"):
        print(f"  {c['name']:40} {c['why']}")
    print(f"\nDEV ({len(spec.DEV)} cells):")
    for c in spec.DEV:
        print(f"  {c['name']:40} {c['why']}")
    print()
    for name, cells in (("VALIDATION", spec.VALIDATION), ("TEST", spec.TEST)):
        novel = sum(1 for c in cells if c["tag"] == "novel")
        print(f"{name}: {len(cells)} cells, {novel} novel, {len(cells) - novel} shared")


def held_infeasible(cells):
    """How many of held `cells` are infeasible, in words: no name."""
    out = [c for c in cells if c["name"] in spec.INFEASIBLE]
    scripted = sum(1 for c in out if c["test"] in feasibility.SCRIPTED)
    return f"{len(out)} infeasible" + (f" ({scripted} scripted)" if scripted else "")


def show_margins():
    print(f"margin: supply over demand at the cell's worst sustained span (feasibility.py), "
          f"infeasible under {feasibility.THRESHOLD:g} or scripted")
    print("\nDEV:")
    for name, m in feasibility.margins(spec.DEV).items():
        mark = "  infeasible" if name in spec.INFEASIBLE else ""
        if m.scripted:
            print(f"  {name:40} {'-':>7}  {m.binding}{mark}")
            continue
        span = ("" if m.span is None else f" from {m.span[0]:g} s on" if m.span[1] == math.inf
                else f" over {m.span[0]:g}-{m.span[1]:g} s")
        print(f"  {name:40} {m.value:7.3f}  {m.binding}{span}{mark}")
    print()
    for name, cells in (("VALIDATION", spec.VALIDATION), ("TEST", spec.TEST)):
        print(f"{name}: {len(cells)} cells, {held_infeasible(cells)}")


def rebaselined(h):
    """A rebaseline's header line `h` told: the pins it changed, those it
    added and the judgements its reference added (compared with nothing),
    the uses re-scored and unverified."""
    return (f"changed {', '.join(h.get('changed') or ()) or 'none'}"
            + (f"; added {', '.join(h['added'])}" if h.get("added") else "")
            + (f"; reference judgements added {', '.join(h['reference_added'])}" if h.get("reference_added") else "")
            + f"; re-scored {', '.join(h.get('rescored') or ()) or 'none'}"
            + (f"; unverified (rows gone) {', '.join(h['unverified'])}" if h.get("unverified") else ""))


def show_status(ledger):
    print(f"ledger: {ledger.path}")
    heads = ledger.headers()
    if not heads:
        print("not frozen: `bench.py freeze`")
    else:
        def at(h):
            return f" at {h['commit'][:12]}" if h.get("commit") else ""
        print(f"frozen {heads[0]['time']}{at(heads[0])}")
        for h in heads[1:]:
            print(f"rebaselined {h['time']}{at(h)}: {h.get('reason')}; {rebaselined(h)}")
        changed = ledger_lib.pins_changed(heads[-1]["pins"], objective.pins(spec.spec_sha()))
        print("every pin as the latest header has it" if not changed else
              f"CHANGED since: {', '.join(changed)} (uses refuse until `bench.py rebaseline`)")
    print("budgets: " + ", ".join(f"{ledger.left(k)} of {v['budget']} {k}" for k, v in spec.KINDS.items()))
    if bad := ledger.unreadable():
        print(f"{bad} lines that aren't a use: nothing is charged until they are seen to")
    print(f"\n{'id':15}{'time':27}{'status':11}{'lane':10}{'verdict':9}{'collapses':11}arms, note")
    for e in ledger.entries():
        verdict = "" if e.get("status") != "done" else "PASS" if e.get("passed") else "FAIL"
        arms = ", ".join(f"{a['name']}@{a['sha'][:9]}" for a in e.get("arms") or ())
        why = f"  ({e['reason']})" if e.get("reason") else ""
        print(f"{e['id']:15}{e.get('time', '-'):27}{e.get('status', '?'):11}{str(e.get('lane')):10}{verdict:9}"
              f"{ledger_lib.rule_told(e):11}{arms}; {e.get('note', '')}{why}")


def use(ledger, args):
    arms = []
    for text in args.arm:
        name, ref, env = parse_arm(text)
        arms.append(ledger_lib.arm(name, ref, env))
    only = [x for x in args.only.split(",") if x] if args.only is not None else None
    seeds = runner.parse_seeds(args.seeds) if args.seeds is not None else None
    if args.exp is None:
        if args.label or args.farm_usd is not None:
            raise Refused("--label and --farm-usd go with --exp; a use the runner runs records its own farm cost")
        entry = runner.use(ledger, args.kind, args.lane, arms, args.note, where=args.where, only=only, seeds=seeds,
                           tokens=args.tokens, slots=args.slots, mem_gib=args.mem_gib,
                           farm_args=shlex.split(args.farm_args or ""), yes=args.yes)
        if entry is None:
            return
    else:
        if args.where or args.farm_args or args.yes:
            raise Refused("--exp scores rows already run: no --local, --farm, --farm-args or --yes")
        if args.farm_usd is None:
            raise Refused("--exp takes --farm-usd, what its rows cost on the farm (0 for none)")
        labels = {a["name"]: a["name"] for a in arms}
        for text in args.label or ():
            name, eq, label = text.partition("=")
            if not eq or name not in labels:
                raise Refused(f"{text}: a label is NAME=ARM_LABEL of an arm's name")
            labels[name] = label
        ledger_lib.check_arms(args.kind, arms)
        sides = ledger_lib.rows_sides([x for x in args.exp.split(",") if x], labels, args.kind, arms, only, seeds)
        entry = ledger_lib.use(ledger, args.kind, args.lane, arms, lambda cells, seeds, charged: sides, args.note,
                               args.farm_usd, args.tokens, only=only, seeds=seeds)
    show(ledger, entry)


def show(ledger, entry):
    print()
    print(entry["view"])
    if entry.get("private"):
        print(f"the full tables are the coordinator's, kept in {entry['private']}; no designer is told them")
    print("budget: " + ", ".join(f"{ledger.left(k)} of {v['budget']} {k}" for k, v in spec.KINDS.items()))


def resume(ledger, args):
    entry = runner.resume(ledger, args.id, slots=args.slots, mem_gib=args.mem_gib,
                          farm_args=shlex.split(args.farm_args or ""), yes=args.yes)
    if entry is not None:
        show(ledger, entry)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("spec")
    sub.add_parser("margins")
    sub.add_parser("freeze")
    sub.add_parser("rebaseline").add_argument("--reason", required=True, help="why the pinned files changed")
    sub.add_parser("status")
    u = sub.add_parser("use")
    u.add_argument("kind", choices=list(spec.KINDS))
    u.add_argument("--lane", required=True)
    u.add_argument("--arm", action="append", required=True)
    u.add_argument("--note", required=True)
    u.add_argument("--tokens", type=int)
    where = u.add_mutually_exclusive_group()
    where.add_argument("--local", dest="where", action="store_const", const="local")
    where.add_argument("--farm", dest="where", action="store_const", const="farm")
    u.add_argument("--only", help="CELL,...: a dev-core use's subset of its cells")
    u.add_argument("--seeds", help="FIRST-LAST or comma-separated: a dev-core use's subset of its seeds")
    u.add_argument("--slots", type=int, default=runner.SLOTS)
    u.add_argument("--mem-gib", type=float, default=runner.MEM_GIB)
    u.add_argument("--farm-args", help="more arguments for farm.py estimate and run")
    u.add_argument("--yes", action="store_true", help="launch the quoted farm run")
    u.add_argument("--exp", help="EXP[,EXP...]: score rows already run of these experiments, each arm's label held "
                                 "by one of them (DEV and the ceiling)")
    u.add_argument("--label", action="append")
    u.add_argument("--farm-usd", type=float)
    r = sub.add_parser("resume")
    r.add_argument("id")
    r.add_argument("--slots", type=int, default=runner.SLOTS)
    r.add_argument("--mem-gib", type=float, default=runner.MEM_GIB)
    r.add_argument("--farm-args", help="more arguments for farm.py estimate and run")
    r.add_argument("--yes", action="store_true", help="launch the quoted farm run")
    args = ap.parse_args(argv)
    try:
        if args.cmd == "spec":
            show_spec()
            return
        if args.cmd == "margins":
            show_margins()
            return
        ledger = ledger_lib.Ledger()
        if args.cmd == "freeze":
            computed = spec.spec_sha()
            if computed != spec.SPEC_SHA:
                raise Refused("spec.py's constants aren't its SPEC_SHA: nothing is frozen")
            fields = ledger_lib.header_of(objective.pins(computed))
            with ledger.lock():
                ledger.freeze(**fields)
            print(f"frozen into {ledger.path}: " + ", ".join(f"{k} {v}" for k, v in ledger.header()["pins"].items()))
        elif args.cmd == "rebaseline":
            # A held use whose runner is gone is marked interrupted first,
            # as every use and resume does: only a use that runs holds it off.
            runner.recover(ledger)
            head = ledger_lib.rebaseline(ledger, args.reason)
            print(f"rebaselined into {ledger.path}: {rebaselined(head)}")
        elif args.cmd == "status":
            show_status(ledger)
        elif args.cmd == "resume":
            resume(ledger, args)
        else:
            use(ledger, args)
    except Refused as e:
        sys.exit(f"bench.py: {e}")
    except KeyboardInterrupt as e:
        print("bench.py: interrupted", file=sys.stderr)
        sys.exit(128 + getattr(e, "signum", 2))


if __name__ == "__main__":
    sys.path.insert(0, str(HERE.parent))
    from simlab import bootstrap

    bootstrap.engine(__file__)
    main()
