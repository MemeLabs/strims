# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""A rebaseline's side at the latest header's commit (ledger.py's rules):
the code that judged the uses and wrote the header gives the "before" of
every comparison, and compares and decides, so that a change can't
approve itself by changing how it is compared. ledger.rebaseline runs it
in a detached worktree of that commit (at_commit), the commit's own copy
of this file; a commit older than this file has its modules run under
this one (`--code`, the old checkout's bench directory first on the path),
which calls nothing they lack.

    rebaseline_side.py before LEDGER OUT [--code DIR]
        the fixture's judgements under this code and each done use's
        re-score (rescores): {reference, uses} as JSON into OUT
    rebaseline_side.py decide LEDGER BEFORE AFTER REASON OUT [--code DIR]
        BEFORE and AFTER held to the latest header by this code's rules;
        the header line appended, or why not: {said, record} or {said,
        refused} into OUT

The files are what every later commit's ledger.rebaseline writes and
reads, so their keys stay: AFTER is {header, done, fields, uses}, the
latest header and the done uses' ids as the code as it is read them,
header_of's fields under it (pins, objective, commit, reference) and its
re-score of each done use, as before's `uses` ({id: [{arm, judgement}],
None for a use whose rows are gone, or {error}}).
"""

import json
import sys
from pathlib import Path


def rescores(ledger, L, done):
    """Each of `done`'s re-score under the code loaded, from the sides it
    kept, in the catalog that scored it, each catalog indexed first: {id:
    [{arm, judgement}]}, None for a use whose catalog lost some of its
    runs' rows, {error} where it fails (rescore_failed: a held use's by its
    kind alone), as where its line records another collapse rule than the
    code gives its arms (use_rule)."""
    roots = []
    for e in done:
        if (root := L.sim_db if ledger.is_held(e) else None) not in roots:
            roots.append(root)
    for root in roots:
        ledger.index(root, held=root is not None)
    out = {}
    for e in done:
        try:
            kept = L.kept(e)
            if not isinstance(kept, dict) or not isinstance(kept.get("sides"), dict):
                raise ledger.Refused(f"{e['id']} kept no sides: it can't be re-scored")
            sides = ledger.json_sides(kept["sides"])
            cells, seeds = ledger.plan_of(e)
            with ledger.cache_root(L.sim_db if ledger.is_held(e) else None):
                if ledger.rows_gone(sides):
                    out[e["id"]] = None
                    continue
                # A commit's ledger without use_rule names its own rule.
                rule = {"rule": ledger.use_rule(e)} if hasattr(ledger, "use_rule") else {}
                _, tables = ledger.score_arms(e["kind"], e["arms"], cells, seeds, sides, cards=False, **rule)
            out[e["id"]] = [{"arm": t["arm"], "judgement": json.loads(json.dumps(t["judgement"]))} for t in tables]
        except (Exception, SystemExit) as x:
            out[e["id"]] = {"error": ledger.rescore_failed(e, x)}
    return out


def done_of(L):
    return [e for e in L.entries() if e.get("status") == "done"]


def before(ledger, objective, root):
    """The before of every comparison: this code's judgements of its
    reference fixture and its re-score of each done use."""
    L = ledger.Ledger(root)
    # A commit from before the fixture judges none.
    judged = objective.reference() if hasattr(objective, "reference") else None
    return {"reference": judged, "uses": rescores(ledger, L, done_of(L))}


def decide(ledger, root, was, after, reason, say):
    """Holds `after` (the code as it is's: the module's AFTER) to the
    latest header, `was` (before's) the header's commit's own: its rules
    on the pins and the objective's names (rebaselinable, its names held to
    the after's too), its fixture judged as the header recorded and every
    done use re-scored as recorded (else the environment changed), and
    then the after's judgements of every fixture name the header has and
    of every done use as recorded; refused where the header or the done
    uses aren't those the after read. Appends the header line, which it
    returns: `changed` the pins the header holds that differ, `added`
    those it lacks (compared with nothing), and `reference_added` the
    judgements it lacks."""
    L = ledger.Ledger(root)
    got = after["fields"]

    def moved(head, done):
        if head != after["header"] or [e["id"] for e in done] != after["done"]:
            raise ledger.Refused("the ledger changed while its uses were re-scored; nothing is written: run it again")
    with L.lock():
        head, _, done = ledger.rebaselinable(L, got["pins"])
    moved(head, done)
    shrunk = sorted(set(ledger.objective_of(head)) - set(got["objective"]))
    if shrunk:
        raise ledger.Refused(f"OBJECTIVE leaves out {', '.join(shrunk)}, which the latest header holds the objective "
                             "itself: no rebaseline shrinks it; nothing is written")
    changed = sorted(k for k in head["pins"] if k in got["pins"] and head["pins"][k] != got["pins"][k])
    added = sorted(k for k in got["pins"] if k not in head["pins"])
    reference_added = []
    if head.get("reference") is None:
        say("the latest header records no reference judgements (it predates them): this one records the first")
    else:
        if bad := ledger.reference_differences(head["reference"], was["reference"] or {}):
            raise ledger.Refused("the header's commit doesn't judge its reference fixture as the header recorded, "
                                 "so what it compares with isn't the header's (the environment changed); nothing "
                                 "is written: " + "; ".join(bad))
        if bad := ledger.reference_differences(head["reference"], got["reference"]):
            raise ledger.Refused("the reference fixture isn't judged as the latest header recorded, so the objective "
                                 "isn't the header's; nothing is written: " + "; ".join(bad))
        reference_added = sorted(n for n in got["reference"] if n not in head["reference"])
        say(f"the reference judged as recorded ({len(head['reference'])} judgements)"
            + (f"; {', '.join(reference_added)} added, compared with nothing" if reference_added else ""))
    bad, rescored, unverified = [], [], []
    for e in done:
        missing = {"error": f"{e['id']}: not re-scored"}
        b, a = was["uses"].get(e["id"], missing), after["uses"].get(e["id"], missing)
        errors = ([f"at the header's commit: {b['error']}"] if isinstance(b, dict) and "error" in b else []) \
            + ([a["error"]] if isinstance(a, dict) and "error" in a else [])
        if errors:
            bad += errors
            continue
        if b is None or a is None:
            unverified.append(e["id"])
            continue
        kept = (L.kept(e) or {}).get("results") or []
        bad += [f"at the header's commit (the environment changed): {d}" for d in ledger.differences(e, kept, b)]
        bad += ledger.differences(e, kept, a)
        rescored.append(e["id"])
    if bad:
        raise ledger.Refused("a re-score isn't what its use recorded, so the scoring isn't the header's; nothing is "
                             "written: " + "; ".join(bad))
    if unverified:
        say(f"{', '.join(unverified)} unverified: some of their runs' rows are gone from their catalog, so they "
            "aren't re-scored; their recorded verdicts stand, the reference showing the scoring unchanged")
    with L.lock():
        again, _, still = ledger.rebaselinable(L, got["pins"])
        moved(again, still)
        record = {"kind": "header", "time": ledger.now(), **got, "reason": reason, "changed": changed,
                  "added": added, "reference_added": reference_added, "rescored": rescored, "unverified": unverified}
        L.append(record)
    return record


def side(ledger, objective, mode, args):
    """`mode` (before or decide) with `args`, under the modules given: its
    output, as main writes it."""
    if mode == "before":
        return before(ledger, objective, args[0])
    said = []
    try:
        record = decide(ledger, args[0], json.loads(Path(args[1]).read_text()), json.loads(Path(args[2]).read_text()),
                        args[3], said.append)
        return {"said": said, "record": record}
    except ledger.Refused as x:
        return {"said": said, "refused": str(x)}


def main(argv):
    args = list(argv)
    code = None
    if "--code" in args:
        i = args.index("--code")
        code = args[i + 1]
        del args[i:i + 2]
    # The modules of `code` (an older commit's checkout) first, not this
    # file's directory, which Python put first.
    here = str(Path(__file__).resolve().parent)
    sys.path[:] = [p for p in sys.path if p != here]
    sys.path.insert(0, code or here)
    import ledger
    import objective
    *args, out = args
    Path(out).write_text(json.dumps(side(ledger, objective, args[0], args[1:])))


if __name__ == "__main__":
    main(sys.argv[1:])
