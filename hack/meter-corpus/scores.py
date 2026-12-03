# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The upload meter corpus's scores (scorer.py's docs give the rules): pure
functions of what a split's runs read and of their truth. Nothing here reads a
file or prints a value of one run.

The truth is the link's: what the node's uplink could carry for it over the
second to a row, whatever else shares the link. Another app's upload takes
nothing off it.

A node's rows are its truth's, `[t_ms, avail, capacity, budget capacity,
rate, bytes]` (harness.py), `avail` the link's figure where the scorer has put
that in place of the leftover (harness.py, "The link figures"), those scored and each paired with every meter's
last reading at or before it, a reading of none (or none yet) counting as
1 B/s:

- those from WARM_MS after the node's first record (its first swarm's start,
  where it began before) to STREAM_MS, within its life as the truth holds it,
  whose `avail` is over 0 and whose `rate` is known;
- not the UP_STEP_MS after a step of its own uplink;
- those in a window of another app's upload at its host (and the second after
  it, which the truth's window still covers) are in every group their node's
  other rows are, and `competing` besides: reported on their own too.

A row's role is its node's records' over the second to it (ROLE_MS): the most
hybrid swarms of a tick, whether it seeded one, whether it had a child in one
it didn't seed. A row without a swarm there is left out. It is filled where
`rate >= FILL * avail`, which the scorer alone knows.

The error is log2(reading / truth). A node's part in a group counts where it
has MIN_ROWS rows or more there: its |err|, the median of its rows' |error|,
which the gate and the paired difference take; the e10, e50 and e90 of the
signed error and |e50|, the size of its bias; and shares within 25 %, low
(under 0.6) and high (over 1.5). A run's are the medians over its nodes, a
group's the medians over its runs. A group of fewer than MIN_RUNS runs isn't
told.

Every node is also replayed blind (meter_capture's inputs without the unsent
levels, bench::meter::inputs). Those readings are the `blind` groups: reported
apart, in no other group and no gate.
"""

import bisect
import math
import random
import sys
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent / "meterbench"))
import corpus_spec  # noqa: E402
import harness  # noqa: E402
import score as bench_score  # noqa: E402

FILL, WARM_MS, STREAM_MS, MIN_ROWS = harness.FILL, harness.WARM_MS, harness.STREAM_MS, harness.TALLY_ROWS
# After a step of a node's uplink.
UP_STEP_MS = 3000
# The truth reads the second to its row, and a role the node's ticks of it.
TRUTH_MS = ROLE_MS = 1000
# A reading less than this after a row's time is still at it: that time is
# whole milliseconds.
PAIR_MS = 1.0
# A group's least runs.
MIN_RUNS = 32
PLACES = 3
DRAWS = 2000
ROLES = (*corpus_spec.GATED_ROLES, "multi-swarm-leaf")
FILLS = ("filled", "unfilled")
# The groups a gate may name: multi-swarm leaves aren't gated.
GATEABLE = tuple((r, f) for r in corpus_spec.GATED_ROLES for f in FILLS)

METERS = ("candidate", "main", "uplink")
COLS = ("abs_err", "abs_e50", "e10", "e50", "e90", "in25", "low", "high")
KINDS = ("pooled", "role", "blind", "competing", "stack", "bucket", "family")
# The kinds a candidate is paired with main in.
PAIRED = ("pooled", "role", "blind", "competing")
WORST = 10
# The roles whose nodes seed a swarm.
SEEDS = ("seed", "multi-swarm-seed", "seed-and-relay")


class Bad(Exception):
    """What can't be scored. Its text holds no value."""


def role_of(swarms, seed, forwards):
    """A node's role (meter_capture's Replayed::role, "seed" being a
    single-swarm seed); None without a swarm."""
    if swarms == 0:
        return None
    if seed:
        return "seed-and-relay" if forwards else "multi-swarm-seed" if swarms > 1 else "seed"
    if forwards:
        return "multi-swarm-relay" if swarms > 1 else "relay"
    return "multi-swarm-leaf" if swarms > 1 else "leaf"


def up_steps(env, nodes):
    """{host: [ms from the first swarm's start, ...]} of the steps of a run's
    uplinks, from its STRIMS_SIM_UP_SCALE (`env["UP_SCALE"]`). `nodes` is the
    truth's, for the hosts of `seed`."""
    out = defaultdict(list)
    for group in (env.get("UP_SCALE") or "").split(";"):
        if not group.strip():
            continue
        try:
            who, pairs = group.split("@", 1)
            times = [float(p.split(":")[0]) * 1000 for p in pairs.split()]
            who = who.strip()
            if who == "seed":
                hosts = {n["host"] for n in nodes.values() if n["role"] in SEEDS}
            elif who == "all":
                hosts = {n["host"] for n in nodes.values()}
            elif who.startswith("hosts:"):
                hosts = {int(h) for h in who.removeprefix("hosts:").split(",")}
            else:
                raise ValueError
        except ValueError:
            raise Bad("a run's uplink steps don't read") from None
        for host in hosts:
            out[host] += times
    return dict(out)


class Reference:
    """A node's references, of `meter_bench inputs --reference`'s lines: its
    ticks' times (ns) and roles' facts, and main's and the uplink meter's
    readings."""

    def __init__(self, text):
        # The ticks' byte offsets in the unpacked capture.
        self.ticks, self.facts, self.uplink, self.offsets = [], [], [], []
        self.main_at, self.main = [], []
        # main's latest answer at each tick, as a candidate named main reads.
        self.main_at_tick = []
        last = None
        try:
            for line in text.splitlines():
                f = line.split(" ")
                if f[0] == "I" and len(f) == 3:
                    last = reading(f[2])
                    self.main_at.append(int(f[1]))
                    self.main.append(last)
                elif f[0] == "T" and len(f) == 7:
                    self.offsets.append(int(f[6]))
                    self.ticks.append(int(f[1]))
                    self.facts.append((int(f[2]), f[3] == "1", f[4] == "1"))
                    self.uplink.append(reading(f[5]))
                    self.main_at_tick.append(last)
                else:
                    raise ValueError
        except ValueError:
            raise Bad("not a reference's output") from None


def reading(text):
    """A replay's reading: a float, or None."""
    if text == "null":
        return None
    # float() takes more than a replay writes: inf, nan, _ and spaces.
    if not text or set(text) - set("0123456789.-e+"):
        raise ValueError
    x = float(text)
    if not math.isfinite(x):
        raise ValueError
    return x


def readings(text, ticks):
    """A candidate's readings, one a line, which must be `ticks` of them."""
    lines = text.split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    try:
        out = [reading(x) for x in lines]
    except ValueError:
        raise Bad("not readings") from None
    if len(out) != ticks:
        raise Bad("not a reading a tick")
    return out


def at_or_before(times, values, t):
    i = bisect.bisect_left(times, t + PAIR_MS)
    return values[i - 1] if i else None


def node_rows(node, ref, candidate, steps):
    """A node's scored rows: dicts of t (ms), truth, rate, role, filled,
    competing and each meter's reading (None for none). `node` is the truth's
    entry, `candidate` its readings by tick or None, `steps` its host's uplink
    steps (ms)."""
    if node["first_ms"] is None:
        return []
    t0 = node["t0_ns"]
    ticks = [(at - t0) / 1e6 for at in ref.ticks]
    mains = [(at - t0) / 1e6 for at in ref.main_at]
    since = max(node["first_ms"], 0) + WARM_MS
    out = []
    for row in node["rows"]:
        t, avail, rate = row[0], row[1], row[4]
        if not since <= t <= STREAM_MS or avail is None or avail <= 0 or rate is None:
            continue
        if any(at <= t < at + UP_STEP_MS for at in steps):
            continue
        lo, hi = bisect.bisect_right(ticks, t - ROLE_MS), bisect.bisect_left(ticks, t + PAIR_MS)
        facts = ref.facts[lo:hi]
        role = role_of(max((f[0] for f in facts), default=0), any(f[1] for f in facts), any(f[2] for f in facts))
        if role is None:
            continue
        values = {"main": at_or_before(mains, ref.main, t), "uplink": at_or_before(ticks, ref.uplink, t)}
        if candidate is not None:
            values["candidate"] = at_or_before(ticks, candidate, t)
        out.append({
            "t": t, "avail": avail, "rate": rate, "role": role,
            "filled": "filled" if rate >= FILL * avail else "unfilled",
            "competing": any(a <= t < b + TRUTH_MS for a, b in node["competing"]),
            **values,
        })
    return out


def error(value, truth):
    return math.log2(max(value if value is not None else 1.0, 1.0) / truth)


def stats(rows, meter):
    """A node's scores of `meter` over `rows`."""
    e = [error(r[meter], r["avail"]) for r in rows]
    share = [max(r[meter] if r[meter] is not None else 1.0, 1.0) / r["avail"] for r in rows]
    n = len(rows)
    e50 = bench_score.q(e, 0.5)
    return {
        "abs_err": bench_score.q([abs(x) for x in e], 0.5), "abs_e50": abs(e50), "e10": bench_score.q(e, 0.1), "e50": e50, "e90": bench_score.q(e, 0.9),
        "in25": sum(abs(x - 1) <= 0.25 for x in share) / n,
        "low": sum(x < 0.6 for x in share) / n,
        "high": sum(x > 1.5 for x in share) / n,
    }


def groups_of(row, run):
    """The groups a row is in; `run` has the run's stack, bucket and family."""
    part = f"{row['role']} {row['filled']}"
    return [("pooled", "all"), ("role", part), ("stack", run["stack"]), ("bucket", run["bucket"]),
            ("family", run["family"]), *([("competing", part)] if row["competing"] else [])]


class Tally:
    """The scores of a split's runs, a run at a time."""

    def __init__(self, meters=METERS):
        self.meters = meters
        # {group: {run: {"cluster", "rows", "nodes": {meter: [scores]}}}}
        self.groups = defaultdict(dict)
        self.rows = self.runs = 0

    def add(self, rid, run, nodes, blind=()):
        """`run` has stack, bucket, family, i and seed; `nodes` is each node's
        rows, `blind` each node's of its blind replay."""
        self.runs += 1
        for rows in nodes:
            self.rows += len(rows)
            self.node(rid, run, rows, lambda row: groups_of(row, run))
        for rows in blind:
            self.node(rid, run, rows, lambda row: [("blind", f"{row['role']} {row['filled']}")])

    def node(self, rid, run, rows, groups):
        """Takes one node's rows into the groups `groups` gives each."""
        by = defaultdict(list)
        for row in rows:
            for g in groups(row):
                by[g].append(row)
        for g, part in by.items():
            if len(part) < MIN_ROWS:
                continue
            kept = self.groups[g].setdefault(rid, {
                "cluster": (run["family"], run["i"], run["seed"]), "rows": 0, "nodes": defaultdict(list)})
            kept["rows"] += len(part)
            for m in self.meters:
                kept["nodes"][m].append(stats(part, m))

    def run_scores(self, group):
        """{run: (cluster, rows, {meter: its scores})}."""
        return {rid: (r["cluster"], r["rows"],
                      {m: {c: bench_score.med([s[c] for s in ss]) for c in COLS} for m, ss in r["nodes"].items()})
                for rid, r in self.groups.get(group, {}).items()}


def interval(clusters, seed, draws=DRAWS):
    """The 95 % bootstrap interval of the median of the values of `clusters`
    ({cluster: [values]}), whole clusters drawn."""
    keys = sorted(clusters)
    rng = random.Random(seed)
    meds = [bench_score.med([x for k in rng.choices(keys, k=len(keys)) for x in clusters[k]]) for _ in range(draws)]
    return bench_score.q(meds, 0.025), bench_score.q(meds, 0.975)


def rounded(x):
    return None if x is None else round(x, PLACES) + 0.0


def order(kind, label):
    if kind in ("role", "blind", "competing"):
        role, fill = label.split(" ")
        return (ROLES.index(role), FILLS.index(fill))
    return label


def summarize(tally):
    """{kind: {label: group}}: of a group of MIN_RUNS runs or more {"runs",
    "rows", "meters": {meter: medians}} and, of a candidate's PAIRED groups,
    "paired": {"abs_err": median over runs of candidate less main, "lo",
    "hi"}; else {"few": True}."""
    out = {}
    for kind in KINDS:
        labels = sorted((label for k, label in tally.groups if k == kind), key=lambda x: order(kind, x))
        for label in labels:
            runs = tally.run_scores((kind, label))
            if len(runs) < MIN_RUNS:
                out.setdefault(kind, {})[label] = {"few": True}
                continue
            group = {
                "runs": len(runs),
                "rows": sum(rows for _, rows, _ in runs.values()),
                "meters": {m: {c: rounded(bench_score.med([s[m][c] for _, _, s in runs.values()])) for c in COLS}
                           for m in tally.meters},
            }
            if "candidate" in tally.meters and kind in PAIRED:
                clusters = defaultdict(list)
                for rid in sorted(runs):
                    cluster, _, s = runs[rid]
                    clusters[cluster].append(s["candidate"]["abs_err"] - s["main"]["abs_err"])
                lo, hi = interval(clusters, f"{kind}/{label}")
                group["paired"] = {"abs_err": rounded(bench_score.med([x for v in clusters.values() for x in v])),
                                   "lo": rounded(lo), "hi": rounded(hi), "clusters": len(clusters)}
                # What a verdict takes, before rounding.
                group["passes"] = bool(
                    bench_score.med([s["candidate"]["abs_err"] for _, _, s in runs.values()])
                    < bench_score.med([s["main"]["abs_err"] for _, _, s in runs.values()]) and hi < 0)
            out.setdefault(kind, {})[label] = group
    return out


def worst(tally):
    """The runs whose pooled |err| the candidate has most more of than main,
    most first, and by how much not told."""
    out = []
    for rid, (_, _, s) in tally.run_scores(("pooled", "all")).items():
        d = s["candidate"]["abs_err"] - s["main"]["abs_err"]
        if d > 0:
            out.append((-d, rid))
    return [rid for _, rid in sorted(out)[:WORST]]


def gate_groups(gate):
    """The (role, fill) groups of a gate file's value, {"gated": [[role,
    fill], ...]}."""
    try:
        groups = [(str(r), str(f)) for r, f in gate["gated"]]
    except (KeyError, TypeError, ValueError):
        raise Bad('a gate is {"gated": [[role, "filled" or "unfilled"], ...]}') from None
    if not groups or len(set(groups)) != len(groups) or set(groups) - set(GATEABLE):
        raise Bad("a gate names each of its groups once, of: " + ", ".join(f"{r} {f}" for r, f in GATEABLE))
    return groups


def verdict(summary, gate):
    """[(group label, "pass", "fail" or "fail: too few runs"), ...] of the
    gated groups."""
    out = []
    for role, fill in gate_groups(gate):
        group = summary.get("role", {}).get(f"{role} {fill}")
        word = "fail: too few runs" if group is None or group.get("few") else "pass" if group["passes"] else "fail"
        out.append((f"{role} {fill}", word))
    return out


HEADS = (("|err|", "abs_err"), ("|e50|", "abs_e50"), ("e10", "e10"), ("e50", "e50"), ("e90", "e90"), ("in25", "in25"), ("low", "low"),
         ("high", "high"))


def number(x, width=7, places=2):
    return " " * (width - 1) + "-" if x is None else f"{x:{width}.{places}f}"


def table(summary, meters=METERS, width=44):
    out = [f"{'group':<{width}}{'meter':<10}{'runs':>5}{'rows':>8}" + "".join(f"{h:>7}" for h, _ in HEADS)
           + "   candidate - main |err| [95 %]"]
    few = 0
    for kind, labels in summary.items():
        for label, group in labels.items():
            name = label if kind in ("pooled", "role") else f"{kind}={label}"
            if group.get("few"):
                few += 1
                continue
            for k, meter in enumerate(meters):
                d = group["meters"][meter]
                line = (f"{name if k == 0 else '':<{width}}{meter:<10}{group['runs']:>5}{group['rows']:>8}"
                        + "".join(number(d[c]) for _, c in HEADS))
                p = group.get("paired")
                if p and meter == "candidate":
                    line += f"   {number(p['abs_err'], places=3)} [{number(p['lo'], places=3)}," \
                            f"{number(p['hi'], places=3)}]"
                out.append(line)
    if few:
        out.append(f"groups of fewer than {MIN_RUNS} runs, left out: {few}")
    return "\n".join(out)


def designer(summary, judged, nulls, ticks, worst=None):
    """What a candidate's designer is told of a use (DESIGNER.md, "What comes
    back"), as text. It is made of what it names alone: of the PAIRED kinds'
    groups of MIN_RUNS runs or more the candidate's own figures and its paired
    difference, the verdict, the ticks it read nothing at, and `worst`'s run
    ids, where given."""
    width = 44
    out = [f"{'group':<{width}}{'runs':>5}{'rows':>8}" + "".join(f"{h:>7}" for h, _ in HEADS)
           + "   candidate - main |err| [95 %]"]
    for kind in PAIRED:
        for label, group in summary.get(kind, {}).items():
            if group.get("few"):
                continue
            name = kind if kind == "pooled" else label if kind == "role" else f"{kind}={label}"
            d, p = group["meters"]["candidate"], group["paired"]
            out.append(f"{name:<{width}}{group['runs']:>5}{group['rows']:>8}" + "".join(number(d[c]) for _, c in HEADS)
                       + f"   {number(p['abs_err'], places=3)} [{number(p['lo'], places=3)},"
                         f"{number(p['hi'], places=3)}]")
    out += ["", f"the candidate read nothing at {nulls} of {ticks} ticks", "", "verdict:",
            *(f"  {group:28} {word}" for group, word in judged),
            "PASS" if all(word == "pass" for _, word in judged) else "FAIL"]
    if worst is not None:
        out += ["", f"the runs worst against main ({WORST} at most, worst first):",
                *([f"  {rid}" for rid in worst] or ["  none is worse"])]
    return "\n".join(out) + "\n"
