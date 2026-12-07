# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""What a designer sees of a use (ledger.py writes it into the use's line):

- DEV-core, DEV-full and the ceiling: everything. Each judged arm's gate
  (objective.py: each item, the primary with its interval, collapse test
  and the infeasible pairs it left out, every break with its cell and p),
  arm_score's text and the scorecard against the base.
- VALIDATION and TEST: of the judged arm, pass or fail per gate item, the
  primary with its interval, the primary over the novel cells alone (those
  whose shape no DEV cell has: spec.py) with its interval, and the breaks'
  counts by kind (those that survive Holm, of those arm_score found). No
  cell's name and no cell's number: those stay in the ledger's private
  store.

Every view's first line says the rule the use's collapses were counted by
(ledger.use_rule), which its caller gives.

  render(kind, base, results, collapse_rule) -> str
                 results [(arm name, Judgement, ArmScore or None,
                 Scorecard or None)], in the arms' order
"""

import objective
import spec

KINDS = ("collapsed", "worse", "guard", "below_one")
# A view's words for each collapse rule (simlab.scoring's).
RULES = {objective.scoring.VERDICT: "collapses by the verdict",
         objective.scoring.OUTCOME: "collapses by delivery and lag alone, the arms running different swarm controllers"}


def word(ok):
    return "pass" if ok else "FAIL"


def ratio(x):
    return "-" if x is None else f"x{x:.3f}"


def primary_line(p):
    interval = "" if p["lo"] is None else f" [{p['lo']:.3f}, {p['hi']:.3f}]"
    missing = f"; {p['missing']} pairs missing" if p.get("missing") else ""
    return (f"lag p99 {ratio(p['ratio'])}{interval} (95 %, bound {objective.PRIMARY_BOUND:.2f}); "
            f"collapses don't rise: {word(p['collapse_p'] >= objective.ALPHA)}{missing}")


def held(name, base, j):
    """A VALIDATION or TEST arm's view: aggregates alone, every kind of
    KINDS and any other kind found (unjudged: seeds without a verdict)."""
    kinds = [*KINDS, *sorted({b["kind"] for b in j.breaks} - set(KINDS))]
    counted = {k: sum(1 for b in j.breaks if b["kind"] == k and b["counted"]) for k in kinds}
    found = {k: sum(1 for b in j.breaks if b["kind"] == k) for k in kinds}
    out = [f"{name} against {base}: {'PASS' if j.passed else 'FAIL'}",
           f"  primary: {primary_line(j.primary)}"]
    if j.novel is not None:
        out.append(f"  primary over the novel cells alone (gates nothing): {primary_line(j.novel)}")
    out.append("  gate:")
    out += [f"    {item:22} {word(ok)}" for item, ok in j.items]
    out.append("  breaks by kind (surviving Holm, of those found): "
               + ", ".join(f"{k} {counted[k]} ({found[k]})" for k in kinds)
               + f", wire/useful {0 if dict(j.items)['wire/useful'] else 1}")
    return "\n".join(out) + "\n"


def break_text(b):
    p = "-" if b["p"] is None else f"{b['p']:.3g}"
    what = "collapsed" if b["kind"] == "collapsed" else f"{b['metric']} ({b['kind']})"
    x = "" if b.get("x") is None else f" x={b['x']:.3g}"
    return f"    {b['cell']:38} {what:30} p={p}{x}{'' if b['counted'] else '  (not counted)'}"


def full(name, base, j, score=None, card=None):
    """A DEV or ceiling arm's view: everything."""
    p = j.primary
    dropped = f" ({p['dropped']} pairs out, infeasible at their seeds)" if p.get("dropped") else ""
    out = [f"{name} against {base}: {'PASS' if j.passed else 'FAIL'}",
           f"  primary: {primary_line(p)}; over {p['cells']} cells{dropped}, collapsed {p['collapsed']} "
           f"(base {p['base_collapsed']}), stratified p={p['collapse_p']:.3g}",
           f"  wire/useful {ratio(j.wire)} (bound {objective.WIRE_BOUND:.2f})",
           "  gate:"]
    out += [f"    {item:22} {word(ok)}" for item, ok in j.items]
    out.append(f"  breaks: {len(j.breaks)}")
    out += [break_text(b) for b in j.breaks]
    text = "\n".join(out) + "\n"
    if score is not None:
        text += score.text()
    if card is not None:
        text += "\n" + card.text()
    return text


def render(kind, base, results, collapse_rule):
    split = spec.KINDS[kind]["split"]
    parts = []
    for name, j, score, card in results:
        parts.append(held(name, base, j) if split in objective.HELD else full(name, base, j, score, card))
    return f"{kind} use, {split} split; {RULES[collapse_rule]}\n\n" + "\n".join(parts)
