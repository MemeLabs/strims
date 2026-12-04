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

DEV is disjoint from VALIDATION and TEST by (shape, parameters), so that
no cell a designer screens on comes back to judge them. A cell's shape
(`shape`) is its scenario and topology: the scenario its test builds
(SCENARIOS, a corpus family's CORPUS_SCENARIOS: the corpus's star family
runs calibration_star, its residential one wan_residential_seed's mesh,
...), and calibration_star's topology, `one-hop` (a star or a full mesh:
every viewer linked to the seed), `mesh6` or `chains`. Its parameters
(`params`) are its uplink rates, stream rates, viewer count and
competing-upload schedule, of the settings its test reads (`reads`: a
setting no part of its run reads changes nothing of it). A shape may recur in VALIDATION or TEST only
with held-out parameters, as the meter corpus holds its TEST out (the same
families, held-out rates): such a cell, `shared`, holds out at least one
(`held_out`): an uplink its split's corpus draw holds out (HELD_UPS, which
no DEV cell has), a stream rate TEST holds out (HELD_KBIT), or a viewer
count or competing-upload schedule no DEV cell of its shape has. A cell
whose shape no DEV cell has is `novel`. Each VALIDATION and TEST cell
carries its tag (`tag`), and their views give the primary over the novel
cells alone beside the whole split's (objective.py).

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

Their shapes (`bench.py spec` counts them): the corpus's chains, renditions
and cable seed, and the scale tier's cable seed, are novel; its stars,
meshes, residential and super-peer swarms, mobile viewers, two streams and
seeds that relay too are DEV's shapes at held-out uplinks (and, in TEST,
stream rates).

A corpus cell is the least run of its family in the corpus's split whose
draw holds those values, as the corpus deals it (corpus_spec.split_runs:
the family's settings at its draw, the bucket it deals that run, its
phase), on the cell's stack, with the program's own knobs: suite.SS_BASE,
and the hostile mix where the corpus kept its runs honest, but in the
families of HONEST.

Every cell carries the dishonest mix (STRIMS_SIM_HOSTILE=mix) unless it
names its own hostile setting (suite.with_mix: scale's grabbers and its
honest twin keep theirs) or is a corpus cell of HONEST's families, which
run honest as the corpus ran them: in a chain, with no discovery, a viewer
that serves nothing cuts off every viewer behind it, which the mix's draws
do in 57 to 98 % of a chain cell's seeds by its chains' depth. That cut is
the topology's, and no controller can cure it.

FILE_KNOBS are settings whose value is a file's text (a chain's topology):
the runner writes it to a file and sets the knob to its path, as the
corpus's harness does. Farm jobs take no files: the runner runs those
cells where it can.

# Kinds of use and seeds

KINDS gives each kind of use its split, its seed range and its budget (the
ledger's: ledger.py). DEV-core runs DEV_CORE at 7001-7016, DEV-full every
DEV cell at the confirm seeds 7017-7048, VALIDATION 7101-7132, TEST
7201-7264, and the ceiling DEV's cells at 7301-7332. TESTBED_SEEDS are the
testbed's, of no use's. `plan` gives a use's cells and seeds: every cell
of its kind at every seed of its range, which every arm must run (a job
missing fails the use), but DEV-core's, which may declare a subset of its
cells and seeds (SUBSET_KINDS; the ledger records it).

INFEASIBLE lists the cells no controller could serve: those whose margin
(feasibility.py's: supply over demand at the cell's worst sustained span)
is under feasibility.THRESHOLD, 1, and those whose scenario scripts what no
controller serves (feasibility.SCRIPTED: a viewer that can't keep up, a
seed's crash). They leave the primary and stay under the guards
(objective.py), as do the pairs (cell, seed) of a media cell whose own
run's stream its uplinks can't carry at that seed (feasibility's docs: A
VBR stream). `bench.py margins` prints every DEV cell's margin, and of
VALIDATION and TEST how many are infeasible.
"""

import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
HACK = HERE.parent
for _p in (HERE, HACK, HACK / "meter-corpus"):
    if str(_p) not in sys.path:
        sys.path.append(str(_p))
import corpus_spec  # noqa: E402
import feasibility  # noqa: E402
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
# The corpus's families that run honest, as the corpus ran them: the mix
# cuts a chain structurally, which no controller can cure (the module's
# docs).
HONEST = ("chain",)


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
           **{k: v for k, v in corpus_spec.ENV.items() if k != "HOSTILE" or family in HONEST},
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


# --- shapes and parameters: what VALIDATION and TEST hold out of DEV --------

# The scenario each test builds (crates/strims-sim/tests/scenarios.rs),
# where tests share one: an adaptive or uncapped seed, varying uplinks, an
# uplink step or a slow viewer is a setting of a scenario, not another.
SCENARIOS = {
    "calibration_star": "calibration_star",
    **dict.fromkeys(("wan_residential_seed_adaptive", "wan_residential_seed_adaptive_uncapped",
                     "wan_residential_seed_adaptive_uncapped_varying", "wan_residential_seed_adaptive_uncapped_step",
                     "wan_slow_viewer_adaptive_uncapped"), "wan_residential_seed"),
    **dict.fromkeys(("wan_super_peer_adaptive", "wan_super_peer_adaptive_uncapped",
                     "wan_super_peer_adaptive_uncapped_varying"), "wan_super_peer"),
    "wan_global_audience_adaptive_uncapped": "wan_global_audience",
    "wan_mobile_viewers_adaptive_uncapped": "wan_mobile_viewers",
    "wan_residential_two_streams_adaptive_uncapped": "wan_residential_two_streams",
    "wan_seed_and_relay_adaptive_uncapped": "wan_seed_and_relay",
    "wan_cable_seed": "wan_cable_seed",
    "latency_step_hybrid": "latency_step",
    "capped_seed_hybrid": "capped_seed",
    "seed_starved_hybrid": "seed_starved",
    "viewer_churn_hybrid": "viewer_churn",
    "seed_restart_hybrid": "seed_restart",
}
# The scenario of each of the meter corpus's STRIMS_SIM_CORPUS families
# (meter_corpus.rs): the same builders, or the same swarm as the scenario's.
CORPUS_SCENARIOS = {"star": "calibration_star", "residential": "wan_residential_seed",
                    "super-peer": "wan_super_peer", "cable": "wan_cable_seed", "mobile": "wan_mobile_viewers",
                    "renditions": "wan_renditions", "two-streams": "wan_residential_two_streams",
                    "seed-and-relay": "wan_seed_and_relay"}
# Each scenario's viewers where no knob sets them (a super-peer's swarm
# counts its datacenter viewer), and the rate it streams where the corpus's
# encoders don't set it: WAN_RATE, 256 KiB/s, in kbit/s (a seed that relays
# too seeds a second stream at half of it).
VIEWERS = {"calibration_star": 3, "wan_residential_seed": 16, "wan_super_peer": 17, "wan_global_audience": 16,
           "wan_mobile_viewers": 12, "wan_residential_two_streams": 16, "wan_seed_and_relay": 12,
           "wan_renditions": 12}
WAN_KBIT = 256 * 1024 * 8 / 1000
# What a VALIDATION or TEST cell may hold out of DEV's by its rates: the
# corpus's draw of its split's held-out uplinks, and of TEST's stream rates.
HELD_UPS = {"validation": corpus_spec.VAL_UPS, "test": corpus_spec.TEST_UPS}
HELD_KBIT = {"test": corpus_spec.TEST_KBIT}
PARAMS = ("ups", "kbit", "viewers", "compete")


def setting(c, key, default=None):
    return c["env"].get(f"STRIMS_SIM_{key}", default)


def scenario(c):
    """The scenario cell `c`'s test builds."""
    if c["test"] == CORPUS_TEST:
        return CORPUS_SCENARIOS[setting(c, "CORPUS")]
    return SCENARIOS[c["test"]]


def shape(c):
    """Cell `c`'s shape: its scenario, and calibration_star's topology
    (`one-hop`, `mesh6` or `chains`)."""
    s = scenario(c)
    if s != "calibration_star":
        return s
    top = ("chains" if setting(c, "CAL_TOPOLOGY") else "mesh6" if setting(c, "CAL_MESH") == "mesh6"
           else "one-hop")
    return f"{s}/{top}"


def rates(text):
    return [float(x.rstrip("cv")) for x in str(text or "").split(",") if x]


# The knobs `params` reads (STRIMS_SIM_<key>) and the runs that read each:
# the sweep's, every test (sweep.rs); calibration_star's (CAL_*), the
# calibration_star scenario, its test's and the corpus's star family's
# (calibration.rs); the corpus's, meter_corpus's families that each names
# (meter_corpus.rs); a viewer count, the scenarios.rs builders that take
# one (a seed that relays too, the cable seed) and every corpus family but
# the star (CAL_VIEWERS) and the mobile viewers (CORPUS_ACCESS); a cable
# stream's rate (MBIT), the cable seed.
SWEEP_KNOBS = ("VIEWER_UP_MBIT", "COMPETE")
CORPUS_KNOBS = {
    "CORPUS_KBIT": tuple(CORPUS_SCENARIOS),
    "CORPUS_SEED_UP_MBIT": tuple(f for f in CORPUS_SCENARIOS if f != "star"),
    "CORPUS_SECOND_UP_MBIT": ("seed-and-relay",),
    "CORPUS_ACCESS": ("mobile", "renditions", "two-streams", "seed-and-relay"),
    "CORPUS_VARY": ("residential", "super-peer"),
}
VIEWERS_READ = ("wan_seed_and_relay", "wan_cable_seed")


def reads(c, key):
    """Whether cell `c`'s run reads knob STRIMS_SIM_<key>, one `params`
    reads: a setting its test doesn't read changes nothing of its run."""
    s = scenario(c)
    family = setting(c, "CORPUS") if c["test"] == CORPUS_TEST else None
    if key in SWEEP_KNOBS:
        return True
    if key.startswith("CAL_"):
        return s == "calibration_star"
    if key in CORPUS_KNOBS:
        return family in CORPUS_KNOBS[key]
    if key == "VIEWERS":
        return family not in ("star", "mobile") if family else s in VIEWERS_READ
    if key == "MBIT":
        return s == "wan_cable_seed"
    raise KeyError(key)


def params(c):
    """Cell `c`'s parameters, of the settings its test reads (reads):
    {ups: the uplink rates it sets (Mbit/s; an access's own isn't one),
    kbit: its stream rates (kbit/s), viewers, compete: its competing
    uploads' schedule (STRIMS_SIM_COMPETE, `varying` for other apps'
    uploads that come and go, None for none)}."""
    s = scenario(c)

    def knob(key, default=None):
        return setting(c, key, default) if reads(c, key) else default

    ups = set()
    if s == "calibration_star":
        seed = float(knob("CAL_SEED_UP_MBIT", 10))
        ups |= {seed, float(knob("CAL_VIEWER_UP_MBIT", 20))}
        ups |= {seed * float(p.split(":")[1]) for p in knob("CAL_SEED_UP_SCALE", "").split()}
    for key in ("CORPUS_SEED_UP_MBIT", "CORPUS_SECOND_UP_MBIT", "VIEWER_UP_MBIT"):
        ups |= set(rates(knob(key)))
    if c["test"] == CORPUS_TEST:
        kbit = set(rates(knob("CORPUS_KBIT")))
    elif s == "wan_cable_seed":
        kbit = {float(knob("MBIT")) * 1024 * 1024 / 1000}
    elif s in VIEWERS:
        kbit = {WAN_KBIT, WAN_KBIT / 2} if s == "wan_seed_and_relay" else {WAN_KBIT}
    else:
        kbit = set()
    if s == "calibration_star":
        viewers = int(knob("CAL_VIEWERS", 3))
    elif knob("CORPUS_ACCESS"):
        viewers = sum(int(part.split(":")[1]) for part in knob("CORPUS_ACCESS").split(","))
    elif knob("VIEWERS"):
        viewers = int(knob("VIEWERS")) + (1 if s == "wan_super_peer" else 0)
    else:
        viewers = VIEWERS.get(s)
    varying = knob("CORPUS_VARY") == "1" or c["test"].endswith("_varying")
    return {"ups": frozenset(ups), "kbit": frozenset(kbit), "viewers": viewers,
            "compete": knob("COMPETE") or ("varying" if varying else None)}


def held_out(c, split, dev):
    """The parameters (PARAMS') in which VALIDATION or TEST (`split`) cell
    `c` holds out of `dev`'s cells of its shape: an uplink of HELD_UPS', a
    stream rate of HELD_KBIT's, or a viewer count or a competing-upload
    schedule none of them has. Every one, for a shape none has."""
    mine, theirs = params(c), [params(d) for d in dev if shape(d) == shape(c)]
    if not theirs:
        return list(PARAMS)
    return [p for p, ok in (("ups", mine["ups"] & set(HELD_UPS[split])),
                            ("kbit", mine["kbit"] & set(HELD_KBIT.get(split, ()))),
                            ("viewers", mine["viewers"] not in {t["viewers"] for t in theirs}),
                            ("compete", mine["compete"] not in {t["compete"] for t in theirs})) if ok]


def tagged(cells, dev):
    """`cells` each tagged `novel` (its shape none of `dev`'s) or `shared`."""
    shapes = {shape(d) for d in dev}
    return [{**c, "tag": "shared" if shape(c) in shapes else "novel"} for c in cells]


DEV = [held(c) for c in merged(lab.TIERS["robust"], browsers_cells(), screen_cells())]
VALIDATION = tagged(validation_cells(), DEV)
TEST = tagged(test_cells(), DEV)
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
# The kinds whose use may declare a subset of their cells and seeds.
SUBSET_KINDS = ("dev-core",)
# The cells no controller could serve: margin under 1, or scripted.
INFEASIBLE = feasibility.infeasible(DEV + VALIDATION + TEST)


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


def plan(kind, only=None, seeds=None):
    """(cells, seeds) of a use of `kind`: every cell of its kind at every
    seed of its range, or of a kind of SUBSET_KINDS the subset `only` (cell
    names) and `seeds` declare. Refuses a subset of another kind, and cells
    or seeds that aren't the kind's."""
    own = cells_of(kind)
    if (only is not None or seeds is not None) and kind not in SUBSET_KINDS:
        raise Refused(f"a {kind} use runs every cell of its kind at every seed of its range: it takes no subset")
    if only is not None:
        foreign = set(only) - {c["name"] for c in own}
        if foreign:
            raise Refused(f"{len(foreign)} cells aren't {kind}'s")
        if not only:
            raise Refused(f"no cell of {kind}'s")
    if seeds is not None:
        check_seeds(kind, seeds)
    cells = [c for c in own if only is None or c["name"] in set(only)]
    return cells, sorted({int(s) for s in seeds}) if seeds is not None else seeds_of(kind)


def subset(kind, cells, seeds):
    """A plan's subset as the ledger records it, {cells, seeds}; None for
    every cell of `kind` at every seed of its range."""
    if [c["name"] for c in cells] == [c["name"] for c in cells_of(kind)] and list(seeds) == seeds_of(kind):
        return None
    return {"cells": [c["name"] for c in cells], "seeds": list(seeds)}


# --- the hash ------------------------------------------------------------------


def cell_spec(c):
    return [c["name"], c["sim"], c["test"], sorted(c["env"].items()), c["mem_gib"], c["why"], c.get("tag")]


def spec():
    """Everything SPEC_SHA covers."""
    return {"splits": {s: [cell_spec(c) for c in cells] for s, cells in SPLITS.items()},
            "dev_core": list(DEV_CORE), "kinds": {k: {**v, "seeds": list(v["seeds"])} for k, v in KINDS.items()},
            "subset_kinds": list(SUBSET_KINDS), "testbed_seeds": list(TESTBED_SEEDS),
            "infeasible": list(INFEASIBLE), "file_knobs": list(FILE_KNOBS)}


def spec_sha():
    return hashlib.sha256(json.dumps(spec(), separators=(",", ":"), sort_keys=True).encode()).hexdigest()


SPEC_SHA = "522db7408414e4aba5b182e12bf1895f69c8234243be3b68437a09b1cbce4961"
