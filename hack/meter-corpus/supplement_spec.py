# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The upload meter corpus's supplement: runs added beside corpus_spec.py's
for the cells of node-seconds its runs fill too few of. They are families of
their own, so no run of the corpus's moves (a family's runs are dealt by its
count), recorded into a private directory and inputs of their own
(corpus.py's `--supplement`), and scored with the corpus's (scorer.py).
Constants, as the corpus's: SPEC_SHA is the sha256 of `runs()`.

Splits, seeds, stacks, buckets, the held-out uplink and stream rates, the
phases and the uplink-meter repeats of single-seed runs are the corpus's. No
run has a shape the corpus holds to test's variants: three renditions, a
seed-and-relay's second stream above the first's rate that every viewer
watches, Starlink, repeated competing uploads, or a multi-swarm variant's
disturbance. (streams-low is of two-streams, where every split may have the
second stream above the first and every viewer watching it.)

The families, and what each is for:

- seed-few: a seed of two or three viewers, so of few links.
- leaf-starved: streams of 4 Mbit/s or more to viewers most of whose uplinks
  are under 1 Mbit/s: those forward nothing, and their own control traffic
  waits part of the time. The rest have FAT_UP or more.
- renditions-four: four renditions from one seed.
- streams-low: two streams under 1 Mbit/s.
- sar-cross: seed-and-relay whose further seeds watch each other's swarms
  (STRIMS_SIM_CORPUS_CROSS), so nodes take part in three swarms or more.
- sar-low, sar-tight, sar-near, sar-big: seed-and-relay at low rates; whose
  further seeds are on DSL with uplinks little over their streams; near their
  viewers on wide uplinks; of high rates to many.
"""

import itertools

import corpus_spec
from corpus_spec import Draw, cal, conditions, seed_least, second_up

# Stream rates under 1 Mbit/s, kbit/s: test's held-out one among them is 750.
LOW_KBIT = (300, 500, 700)
LOW_HELD = tuple(k for k in corpus_spec.TEST_KBIT if k < 1000)
# A wide uplink, Mbit/s.
WIDE_UP = 40
# A starved leaf's uplink, Mbit/s.
STARVED = ("0.4", "0.5", "0.6", "0.7")
# The least uplink of the viewers that forward beside starved ones, Mbit/s.
FAT_UP = 20
# A tight further seed's uplink is at most TIGHT times the least that carries
# its stream, or TIGHT_UP Mbit/s where that is more.
TIGHT, TIGHT_UP = 1.4, 4


def seed_few(d):
    kbit = d.kbit("kbit")
    return cal(d, d.pick("viewers", (2, 3)), kbit, d.up("seed-up", least=seed_least(kbit)))


def leaf_starved(d):
    kbit = d.kbit("kbit", among=lambda k: k >= 4000)
    thin = d.pick("thin", STARVED)
    fat = d.up("fat-up", least=FAT_UP)
    return {
        "CORPUS": "residential",
        "CORPUS_KBIT": d.encoder("kbit", kbit),
        "VIEWERS": str(d.pick("viewers", (16, 24))),
        "CORPUS_SEED_UP_MBIT": str(d.up("seed-up", least=50)),
        # Some fat enough to forward, the rest starved.
        "VIEWER_UP_MBIT": d.pick("shape", (f"{fat},{thin},{thin}", f"{thin},{thin},{fat},{thin}")),
    }


def renditions_four(d):
    pool = d.kbits()
    # The held-out rates are three: the fourth is another's.
    if d.held_kbit:
        pool = (*pool, d.pick("fourth", (500, 1000, 1500, 3000)))
    rates = d.pick("rates", [c for c in itertools.combinations(sorted(pool, reverse=True), 4) if sum(c) <= 14000])
    env = {
        "CORPUS": "renditions",
        "CORPUS_KBIT": ",".join(d.encoder(f"kbit-{r}", k) for r, k in enumerate(rates)),
        "CORPUS_SEED_UP_MBIT": str(d.up("seed-up", least=seed_least(*rates))),
    }
    return conditions(d, env, d.pick("viewers", (8, 12, 20)))


def low_kbit(d, name):
    d.kbits()
    return d.pick(name, LOW_HELD if d.held_kbit else LOW_KBIT)


def two(d, first, second, seed_up, viewers, shares=(50, 75, 100)):
    """A `two-streams` run."""
    env = {
        "CORPUS": "two-streams",
        "CORPUS_KBIT": f"{d.encoder('kbit', first)},{d.encoder('kbit-2', second)}",
        "CORPUS_SECOND": f"{d.pick('share', shares)}:1",
        "CORPUS_SEED_UP_MBIT": str(seed_up),
    }
    return conditions(d, env, viewers)


def streams_low(d):
    first, second = low_kbit(d, "kbit"), low_kbit(d, "kbit-2")
    up = d.up("seed-up", least=seed_least(first, second), among=lambda u: u <= 20)
    return two(d, first, second, up, d.pick("viewers", (6, 8, 12, 16)))


def sar(d, first, second, seeds, viewers, further_up=None, shares=(50, 75), seed_up=None):
    """A `seed-and-relay` run."""
    env = {
        "CORPUS": "seed-and-relay",
        "CORPUS_KBIT": f"{d.encoder('kbit', first)},{d.encoder('kbit-2', second)}",
        "CORPUS_SECOND": f"{d.pick('share', shares)}:{seeds}",
        "CORPUS_SEED_UP_MBIT": str(seed_up or d.up("seed-up", least=seed_least(first))),
        "CORPUS_SECOND_UP_MBIT": str(further_up) if further_up else second_up(d, seed_least(second)),
    }
    return conditions(d, env, viewers, seeds)


def sar_cross(d):
    seeds = d.pick("seeds", (2, 2, 3))
    first = d.kbit("kbit", most=3000)
    second = d.kbit("kbit-2", most=first)
    env = sar(d, first, second, seeds, d.pick("viewers", (8, 12, 16)))
    env["CORPUS_CROSS"] = "1"
    return env


def sar_low(d):
    seeds = d.pick("seeds", (1, 2))
    first, second = low_kbit(d, "kbit"), low_kbit(d, "kbit-2")
    return sar(d, first, min(first, second), seeds, d.pick("viewers", (8, 12, 16)))


def sar_tight(d):
    seeds = d.pick("seeds", (1, 2))
    first = d.kbit("kbit", most=4000, among=lambda k: k >= 1500)
    second = d.kbit("kbit-2", most=first, among=lambda k: k >= 1500)
    least = seed_least(second)
    # Of the rates no split holds out, in every split: no held-out one is
    # tight over a stream of 4 Mbit/s or less, and Draw.up gives what is not
    # tight where nothing of its pool is.
    up = d.pick("second-up", [u for u in corpus_spec.UPS if least <= u <= max(TIGHT * least, TIGHT_UP)])
    env = sar(d, first, second, seeds, d.pick("viewers", (8, 12, 16)), up, shares=(75,))
    env["CORPUS_SECOND_ACCESS"] = "dsl"
    return env


def sar_near(d):
    seeds = d.pick("seeds", (1, 2))
    first = d.kbit("kbit", most=4000, among=lambda k: k >= 2000)
    second = d.kbit("kbit-2", most=first, among=lambda k: k >= 1500)
    up = d.up("second-up", least=max(seed_least(second), WIDE_UP))
    env = sar(d, first, second, seeds, d.pick("viewers", (6, 8, 12)), up)
    env["CORPUS_SEED_ACCESS"] = env["CORPUS_SECOND_ACCESS"] = "datacenter"
    env["CORPUS_ACCESS"] = corpus_spec.mix(("datacenter", "fiber"), int(env["VIEWERS"]))
    return env


def sar_big(d):
    first = d.kbit("kbit", among=lambda k: k >= 4000)
    second = d.kbit("kbit-2", most=first, among=lambda k: k >= 4000)
    up = d.up("second-up", least=50)
    return sar(d, first, second, 1, d.pick("viewers", (16, 24)), up, shares=(75,),
               seed_up=d.up("seed-up", least=WIDE_UP))


# The runs a family has in a split of 4 seeds; test has twice as many. The
# first group seeds one swarm.
SINGLE = (
    ("seed-few", 40),
    ("leaf-starved", 100),
)
MULTI = (
    ("renditions-four", 30),
    ("streams-low", 40),
    ("sar-cross", 60),
    ("sar-low", 40),
    ("sar-tight", 60),
    ("sar-near", 20),
    ("sar-big", 30),
)
BUILD = {
    "seed-few": seed_few,
    "leaf-starved": leaf_starved,
    "renditions-four": renditions_four,
    "streams-low": streams_low,
    "sar-cross": sar_cross,
    "sar-low": sar_low,
    "sar-tight": sar_tight,
    "sar-near": sar_near,
    "sar-big": sar_big,
}
# The roles a family's runs can show.
ROLES = {
    "seed-few": ("seed", "leaf"),
    "leaf-starved": ("seed", "relay", "leaf"),
    "renditions-four": ("multi-swarm-seed", "relay", "leaf"),
    "streams-low": ("multi-swarm-seed", "multi-swarm-relay", "relay", "leaf"),
    **{f: ("seed", "seed-and-relay", "multi-swarm-relay", "relay", "leaf")
       for f in ("sar-cross", "sar-low", "sar-tight", "sar-near", "sar-big")},
}


def counts(split):
    """(family, runs) of a split."""
    scale = len(corpus_spec.SPLITS[split]) // 4
    return [(f, n * scale) for f, n in SINGLE + MULTI]


def sim_of(run):
    """What makes two runs one sim, their phases aside."""
    return run.seed, run.exp, str(sorted((k, v) for k, v in run.env.items() if k != "CORPUS_PHASE_MS"))


def split_runs(split, taken):
    seeds = corpus_spec.SPLITS[split]
    out = []
    for family, n in counts(split):
        for i in range(n):
            d = Draw(split, family, i, n)
            stack = corpus_spec.STACKS[i % len(corpus_spec.STACKS)]
            bucket = corpus_spec.BUCKETS[(i // len(corpus_spec.STACKS)) % len(corpus_spec.BUCKETS)]
            env = {**BUILD[family](d), **corpus_spec.STACK_ENV[stack], **corpus_spec.BUCKET_ENV[bucket],
                   **corpus_spec.ENV, "CORPUS_PHASE_MS": str(corpus_spec.phase(split, family, i))}
            seed = seeds[(i + i // len(corpus_spec.STACKS)) % len(seeds)]
            run = corpus_spec.Run(split, family, i, stack, bucket, seed, corpus_spec.MAIN, env, d.held_up,
                                  d.held_kbit, d.variant())
            while sim_of(run) in taken:
                run.seed = seeds[(seeds.index(run.seed) + 1) % len(seeds)]
            taken.add(sim_of(run))
            out.append(run)
    single = {f for f, _ in SINGLE}
    again = sorted((r for r in out if r.family in single), key=lambda r: corpus_spec.digest("again", r.name))
    for r in again[: len(again) // 4]:
        out.append(corpus_spec.Run(split, r.family, r.i, r.stack, r.bucket, r.seed, corpus_spec.UPLINK, r.env,
                                   r.held_up, r.held_kbit, r.variant))
    return out


def runs():
    """Every run of the supplement: none is a sim of the corpus's."""
    taken = {sim_of(r) for r in corpus_spec.runs()}
    return [r for split in corpus_spec.SPLITS for r in split_runs(split, taken)]


SPLITS = corpus_spec.SPLITS
SPEC_SHA = "d7ba6f035f068ac2ecbd903002cb3a98860dc76dd7d47f671aea12b53565c5a8"
