# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The controller program's spec: which cells and seeds each kind of use
runs. Everything here is a constant, and no flag of any command moves it;
SPEC_SHA is the sha256 of `spec()`, so a change to any of them (a cell's
env, a seed range, a budget, the infeasible cells) shows, and
tests/test_bench.py fails until SPEC_SHA is written anew. The cells are
built from suite.py's tiers and the meter corpus's specs, so a change to
those moves it too. The ledger's frozen header pins it (objective.pins),
so once frozen no use runs on another spec.

# The splits

Split by scenario, so that no scenario a designer screens on comes back
to judge them: DEV's cells run robust's, the browsers' and the closed-loop
screen's scenario tests, and VALIDATION's and TEST's run the `meter_corpus`
and `wan_cable_seed` tests alone.

- DEV: hack/simlab/suite.py's robust tier, its browsers tier (each cell
  named `<robust name>-browsers`), and the closed-loop screen's cells
  (screen_cells: competing uploads on robust's and the browsers' cells,
  and a seed that relays too). DEV-core is DEV_CORE's 16 of them, the
  sentinels first.
- VALIDATION: the upload meter corpus's families of VALIDATION_FAMILIES
  (hack/meter-corpus: corpus_spec.py and supplement_spec.py, the
  `meter_corpus` test) in closed loop, each on the tcp and the mixed stack
  at one draw of the corpus's VALIDATION split that takes its uplinks from
  the held-out VAL_UPS; and suite.py's scale tier.
- TEST: the same families at one draw of the corpus's TEST split that
  takes its uplinks from TEST_UPS and its stream rates from TEST_KBIT (one
  or the other where no draw takes both), and the corpus's TEST-only
  variants (corpus_spec.VARIANTS), each on the tcp and the mixed stack.
  Its families are VALIDATION's, held out as the corpus holds TEST out: by
  values no other split has (corpus_spec's docs).

A corpus cell is the least run of its family in the corpus's split whose
draw holds those values, as the corpus deals it (corpus_spec.split_runs:
the family's settings at its draw, the bucket it deals that run, its
phase), on the cell's stack, with the program's own knobs: suite.SS_BASE,
and the hostile mix where the corpus kept its runs honest.

Every cell carries the dishonest mix (STRIMS_SIM_HOSTILE=mix) unless it
names its own hostile setting (suite.with_mix: scale's grabbers and its
honest twin keep theirs).

FILE_KNOBS are settings whose value is a file's text (a chain's topology):
the runner writes it to a file and sets the knob to its path, as the
corpus's harness does. Farm jobs take no files: the runner runs those
cells where it can.

# Kinds of use and seeds

KINDS gives each kind of use its split, its seed range and its budget (the
ledger's: ledger.py). DEV-core runs DEV_CORE at 7001-7016, DEV-full every
DEV cell at the confirm seeds 7017-7048, VALIDATION 7101-7132, TEST
7201-7264, and the ceiling DEV's cells at 7301-7332. TESTBED_SEEDS are the
testbed's, of no use's. check_use refuses a use whose cells aren't its
kind's or whose seeds fall outside its range.

INFEASIBLE lists the cells no controller could serve from their uplinks (a
feasibility check fills it before the objective is frozen): they leave the
primary and stay under the guards (objective.py).
"""

import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
HACK = HERE.parent
for _p in (HACK, HACK / "meter-corpus"):
    if str(_p) not in sys.path:
        sys.path.append(str(_p))
import corpus_spec  # noqa: E402
import supplement_spec  # noqa: E402
from simlab import suite as lab  # noqa: E402


class Refused(Exception):
    """A use or a command refused, saying why."""


# --- DEV ---------------------------------------------------------------------

# The closed-loop screen's competing uploads: from 20 s after the stream's
# start, for 30 s; at the seed, or at eight relays.
UP = "@20:30"
RELAYS = "hosts:1,2,3,4,5,6,7,8" + UP
# DEV-core: the sentinels first, then ten of the closed-loop screen's cells.
DEV_CORE = ("halve-7-20", "star-3-10", "star-31-5", "thin-15-10", "wan-super-peer-varying", "mesh6-15-5-relays-up",
            "wan-residential-seed", "wan-mobile-viewers", "seed-and-relay", "star-15-10", "halve-15-10", "mesh6-15-5",
            "wan-residential-seed-varying-browsers", "seed-and-relay-seeds-up-browsers", "star-15-10-browsers",
            "mesh6-31-10-relays-up")


def knobs(env):
    return {f"STRIMS_SIM_{k}": v for k, v in env.items()}


def by_name(cells):
    return {c["name"]: c for c in cells}


def browsers_cells():
    """The browsers tier, each cell named for it: `<robust name>-browsers`."""
    return [{**c, "name": f"{c['name']}-browsers"} for c in lab.TIERS["browsers"]]


def screen_cells():
    """The closed-loop screen's cells: competing uploads the scenarios have
    (varying uplinks), competing uploads (STRIMS_SIM_COMPETE) at a star's
    seed, thin viewers and a sparse mesh's relays, a seed that relays too
    (wan_seed_and_relay, as the audience cells run it), and plain cells."""
    robust, browsers = by_name(lab.TIERS["robust"]), by_name(lab.TIERS["browsers"])

    def tier(name, cells=robust, suffix="", **env):
        c = cells[name]
        return {**c, "name": c["name"] + suffix, "env": {**c["env"], **knobs(env)}}

    def relay_seed(name, **env):
        base = {**lab.SS_BASE, "STRIMS_SIM_HOSTILE": "mix", "STRIMS_SIM_ARRIVALS": "trickle", **knobs(env)}
        return lab.cell(name, lab.SIM, "wan_seed_and_relay_adaptive_uncapped", base, 4, "a seed that relays too")

    return [
        tier("wan-residential-seed-varying"), tier("wan-super-peer-varying"),
        tier("wan-residential-seed-varying", browsers, "-browsers"),
        tier("wan-super-peer-varying", browsers, "-browsers"),
        tier("star-15-10", suffix="-seed-up", COMPETE="seed" + UP),
        tier("star-15-10", browsers, "-seed-up-browsers", COMPETE="seed" + UP),
        tier("thin-15-10-trickle", suffix="-viewers-up", COMPETE=RELAYS),
        tier("mesh6-15-5", suffix="-relays-up", COMPETE=RELAYS),
        tier("mesh6-31-10", suffix="-relays-up", COMPETE=RELAYS),
        relay_seed("seed-and-relay-seeds-up", COMPETE="seed" + UP),
        relay_seed("seed-and-relay-viewers-up", COMPETE=RELAYS),
        relay_seed("seed-and-relay-seeds-up-browsers", COMPETE="seed" + UP, RTC=lab.BROWSERS),
        tier("star-15-10"), tier("star-31-5"), tier("halve-15-10"), tier("thin-15-10"), tier("mesh6-15-5"),
        tier("wan-residential-seed"), tier("wan-mobile-viewers"), tier("star-15-10", browsers, "-browsers"),
        relay_seed("seed-and-relay"),
    ]


def merged(*groups):
    """The cells of `groups` in order, each name once; a name two groups
    give must be one cell."""
    out = {}
    for c in (c for g in groups for c in g):
        if out.setdefault(c["name"], c) != c:
            raise ValueError(f"two cells are named {c['name']}")
    return list(out.values())


def held(c):
    """Cell `c` as the program runs it: the dishonest mix unless it names
    its own hostile setting, and its seeds the kind's."""
    return {**lab.with_mix(c), "seeds": None}


# --- VALIDATION and TEST: the meter corpus's families in closed loop ---------

CORPUS_TEST = "meter_corpus::meter_corpus"
VALIDATION_FAMILIES = ("thin-relays", "chain", "churn", "depart", "flash", "wan-crowd", "wan-cable", "ups-differ",
                       "fall-recover", "compete", "outage-viewers", "outage-seed", "renditions", "two-streams",
                       "seed-few", "leaf-starved", "sar-cross", "sar-low", "sar-tight", "sar-near", "sar-big")
STACKS = ("tcp", "mixed")
MULTI = {f for f, _ in corpus_spec.MULTI + supplement_spec.MULTI}
# Memory budgets, GiB, until the runner keeps a cell's peak: a multi-swarm
# family's as the screen's seed that relays too has, a crowd's twice a
# star's.
CROWDS = ("wan-crowd", "wan-cable", "leaf-starved")
FILE_KNOBS = ("STRIMS_SIM_CAL_TOPOLOGY",)


def builder(family):
    """(the family's settings of a Draw, its (family, runs) by split)."""
    if family in corpus_spec.BUILD:
        return corpus_spec.BUILD[family], corpus_spec.counts
    return supplement_spec.BUILD[family], supplement_spec.counts


def draw(split, family, want):
    """(i, the Draw, the settings) of the least run i of `family` in the
    corpus's `split` whose Draw, its settings drawn, `want` takes; None
    where no run's does."""
    build, counts = builder(family)
    n = dict(counts(split))[family]
    for i in range(n):
        d = corpus_spec.Draw(split, family, i, n)
        settings = build(d)
        if want(d):
            return i, d, settings
    return None


def holds(d):
    """What of its split's own a Draw's settings hold, in words."""
    parts = [f"the {d.split} split's variant"] if d.variant() else []
    parts += [f"{d.split} uplinks"] if d.held_up else []
    parts += [f"{d.split} stream rates"] if d.held_kbit else []
    return " and ".join(parts) or "none of its split's own values"


def corpus_cell(name, split, family, found, stack):
    i, d, settings = found
    bucket = corpus_spec.BUCKETS[(i // len(corpus_spec.STACKS)) % len(corpus_spec.BUCKETS)]
    env = {**settings, **corpus_spec.STACK_ENV[stack], **corpus_spec.BUCKET_ENV[bucket],
           **{k: v for k, v in corpus_spec.ENV.items() if k != "HOSTILE"},
           "CORPUS_PHASE_MS": str(corpus_spec.phase(split, family, i))}
    mem = 4 if family in MULTI else 2 if family in CROWDS else 1
    return held(lab.cell(name, lab.SIM, CORPUS_TEST, {**lab.SS_BASE, **knobs(env)}, mem,
                         f"the meter corpus's {family} ({split} run {i}, bucket {bucket}): {holds(d)}, on {stack}"))


def validation_cells():
    out = []
    for family in VALIDATION_FAMILIES:
        found = draw("validation", family, lambda d: d.held_up)
        out += [corpus_cell(f"val-{family}-{stack}", "validation", family, found, stack) for stack in STACKS]
    return out + [held(c) for c in lab.TIERS["scale"]]


def test_cells():
    out = []
    for family in VALIDATION_FAMILIES:
        found = (draw("test", family, lambda d: d.held_up and d.held_kbit and not d.variant())
                 or draw("test", family, lambda d: (d.held_up or d.held_kbit) and not d.variant()))
        out += [corpus_cell(f"test-{family}-{stack}", "test", family, found, stack) for stack in STACKS]
    for family in corpus_spec.VARIANTS:
        found = (draw("test", family, lambda d: d.variant() and d.held_up and d.held_kbit)
                 or draw("test", family, lambda d: d.variant()))
        out += [corpus_cell(f"test-{family}-variant-{stack}", "test", family, found, stack) for stack in STACKS]
    return out


DEV = [held(c) for c in merged(lab.TIERS["robust"], browsers_cells(), screen_cells())]
VALIDATION = validation_cells()
TEST = test_cells()
SPLITS = {"dev": DEV, "validation": VALIDATION, "test": TEST}

# --- kinds of use ------------------------------------------------------------

# Each kind's split, seeds (first and last) and budget of uses.
KINDS = {
    "dev-core": {"split": "dev", "seeds": (7001, 7016), "budget": 40},
    "dev-full": {"split": "dev", "seeds": (7017, 7048), "budget": 6},
    "validation": {"split": "validation", "seeds": (7101, 7132), "budget": 3},
    "test": {"split": "test", "seeds": (7201, 7264), "budget": 1},
    "ceiling": {"split": "dev", "seeds": (7301, 7332), "budget": 2},
}
TESTBED_SEEDS = (7401, 7499)
# The cells no controller could serve from their uplinks.
INFEASIBLE = ()


def cells_of(kind):
    """The cells a use of `kind` runs, in order."""
    if kind not in KINDS:
        raise Refused(f"{kind}: a kind is one of {', '.join(KINDS)}")
    if kind == "dev-core":
        dev = by_name(DEV)
        return [dev[n] for n in DEV_CORE]
    return SPLITS[KINDS[kind]["split"]]


def seeds_of(kind):
    first, last = KINDS[kind]["seeds"]
    return list(range(first, last + 1))


def check_seeds(kind, seeds):
    """Refuses `seeds` of a use of `kind` unless every one is in its range."""
    first, last = KINDS[kind]["seeds"] if kind in KINDS else (None, None)
    if first is None:
        raise Refused(f"{kind}: a kind is one of {', '.join(KINDS)}")
    outside = sorted({int(s) for s in seeds if not first <= int(s) <= last})
    if outside:
        shown = ", ".join(map(str, outside[:5])) + (" ..." if len(outside) > 5 else "")
        raise Refused(f"seeds {shown} aren't {kind}'s ({first}-{last})")
    if not seeds:
        raise Refused(f"no seed of {kind}'s")


def check_use(kind, cells, seeds):
    """Refuses a use of `kind` over the cells named `cells` at `seeds`
    unless they are its kind's."""
    check_seeds(kind, seeds)
    own = {c["name"] for c in cells_of(kind)}
    foreign = sorted(set(cells) - own)
    if foreign:
        raise Refused(f"{len(foreign)} cells aren't {kind}'s")
    if not cells:
        raise Refused(f"no cell of {kind}'s")


# --- the hash ------------------------------------------------------------------


def cell_spec(c):
    return [c["name"], c["sim"], c["test"], sorted(c["env"].items()), c["mem_gib"], c["why"]]


def spec():
    """Everything SPEC_SHA covers."""
    return {"splits": {s: [cell_spec(c) for c in cells] for s, cells in SPLITS.items()},
            "dev_core": list(DEV_CORE), "kinds": {k: {**v, "seeds": list(v["seeds"])} for k, v in KINDS.items()},
            "testbed_seeds": list(TESTBED_SEEDS), "infeasible": list(INFEASIBLE), "file_knobs": list(FILE_KNOBS)}


def spec_sha():
    return hashlib.sha256(json.dumps(spec(), separators=(",", ":"), sort_keys=True).encode()).hexdigest()


SPEC_SHA = "5b294ea63513a172f739b2514babf08101eebb9e71ca28740afbbfeae03b0356"
