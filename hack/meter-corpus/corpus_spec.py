# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""The upload meter's corpus: which sims are run. Everything here is a
constant, and no flag of any command moves it; SPEC_SHA is the sha256 of the
runs `runs()` gives, so a change to any of them shows.

A run is one `meter_corpus` strims-sim test (its docs name the knobs) at one
seed. Each is a setting of its own: within a split and family the values of
each setting are dealt out evenly (`Draw.pick`), over the five stacks and the
two buckets in turn.

Splits and their seeds (SPLITS). Candidate-driven runs take the seeds from
DRIVEN_SEED on (driven_spec.py); none are listed here.

Every run exchanges PUSH_READs with main's meter driving (`push-read`). A
quarter of each split's single-seed runs (admission's apart, whose seed no
uplink meter reads) are run again with the current uplink program driving
(`uplink-meter`), at the same settings and seed.

What a split holds out:

- validation: the uplink rates VAL_UPS, which half of its runs draw their
  uplinks from.
- test: the uplink rates TEST_UPS and the stream rates TEST_KBIT, which half
  of its runs (not the same half) draw theirs from, and in half of the runs
  of six families a variant no other split has (VARIANTS): a deeper chain,
  three renditions, a second stream above the first's rate that every viewer
  watches, a Starlink and LTE audience, and repeated competing uploads at
  relays; and in the multi-swarm families' variants, a Starlink audience and
  a disturbance of its own (`conditions`).

The multi-swarm families' runs are dealt a disturbance each (none, uplinks
that fall and recover, competing uploads, churn, late arrivals, departures)
and their viewers' and seeds' accesses (`conditions`). Churn and departures
are the first swarm's viewers' (meter_corpus.rs's docs: rendition 0's of
renditions; every viewer of the others, a further swarm's seed among them).

No other split has a value of these, as a drawn rate or as one a fall scales
to. The accesses' own uplinks (a viewer without a drawn one) are every
split's.
"""

import hashlib
import itertools
import json

SPLITS = {
    "dev": (6001, 6002, 6003, 6004),
    "validation": (6101, 6102, 6103, 6104),
    "test": (6201, 6202, 6203, 6204, 6205, 6206, 6207, 6208),
    "ceiling": (6301, 6302, 6303, 6304),
}
DRIVEN_SEED = 6401

STACKS = ("tcp", "chromium", "firefox", "str0m", "mixed")
BUCKETS = ("off", "profiles")
STACK_ENV = {
    "tcp": {},
    "chromium": {"RTC": "chromium"},
    "firefox": {"RTC": "firefox"},
    "str0m": {"RTC": "str0m"},
    "mixed": {"RTC": "chromium,firefox,str0m"},
}
BUCKET_ENV = {
    "off": {"UPLINK_BURST": "off"},
    "profiles": {"UPLINK_BURST": "profiles", "FRAMING": "profiles", "UPLINK_SLOTS": "profiles"},
}
# Every run's.
ENV = {"TCP": "1", "HOSTILE": "off", "JOB": "1"}
MAIN, UPLINK = "push-read", "uplink-meter"

# Uplink rates, Mbit/s, and stream rates, kbit/s.
UPS = (3, 4, 5, 6, 8, 10, 12, 14, 17, 20, 25, 30, 40, 50, 80)
VAL_UPS = (7, 16, 33, 60)
TEST_UPS = (9, 22, 37, 70)
KBIT = (500, 1000, 1500, 2000, 3000, 4000, 6000)
TEST_KBIT = (750, 2500, 5000)
# A seed's uplink is at least this much of its streams' rates together.
SEED_HEADROOM = 1.2

SEED_DELAYS = (5, 10, 20, 40, 80)
VIEWER_DELAYS = (5, 10, 25, 50)
FALLS = ("0.1", "0.2", "0.35", "0.5")

# The runs a family has in a split of 4 seeds; test has twice as many, as it
# has seeds. The first group seeds one swarm.
SINGLE = (
    ("star", 30),
    ("thin-seed-fat", 20),
    ("thin-relays", 20),
    ("mesh6", 20),
    ("chain", 20),
    ("arrivals", 10),
    ("flash", 10),
    ("churn", 20),
    ("depart", 20),
    ("wan-residential", 20),
    ("wan-super-peer", 20),
    ("wan-crowd", 10),
    ("wan-varying", 20),
    ("wan-cable", 20),
    ("wan-mobile", 20),
    ("ups-differ", 20),
    ("fall-recover", 20),
    ("compete", 20),
    ("admission", 10),
    ("outage-viewers", 10),
    ("outage-seed", 10),
)
MULTI = (
    ("renditions", 60),
    ("two-streams", 70),
    ("seed-and-relay", 100),
)
NO_UPLINK_REPEAT = ("admission",)
# The families with a variant only test has.
VARIANTS = ("chain", "renditions", "two-streams", "seed-and-relay", "wan-mobile", "compete")

# The roles a family's runs can show (roles are derived from each node's own
# records when scored; these are what the scenario is built to give).
ROLES = {
    **{f: ("seed", "relay", "leaf") for f, _ in SINGLE},
    "star": ("seed", "leaf"),
    "chain": ("seed", "relay", "leaf"),
    "renditions": ("multi-swarm-seed", "relay", "leaf"),
    "two-streams": ("multi-swarm-seed", "multi-swarm-relay", "relay", "leaf"),
    "seed-and-relay": ("seed", "seed-and-relay", "multi-swarm-relay", "relay", "leaf"),
}
GATED_ROLES = ("seed", "multi-swarm-seed", "relay", "multi-swarm-relay", "seed-and-relay", "leaf")


def digest(*parts):
    return hashlib.sha256("|".join(map(str, parts)).encode()).digest()


class Draw:
    """The settings of run `i` of the `n` of `family` in `split`."""

    def __init__(self, split, family, i, n):
        self.split, self.family, self.i, self.n = split, family, i, n
        # The held-out rates this run drew from, if it drew any.
        self.held_up = self.held_kbit = False

    def rank(self, name):
        """Run i's place in an order of the family's runs of this setting's
        own, so that no two settings move together."""
        order = sorted(range(self.n), key=lambda j: digest(self.split, self.family, name, j))
        return order.index(self.i)

    def pick(self, name, values):
        """One of `values`, each dealt to as many of the runs as any."""
        return values[self.rank(name) % len(values)]

    def up(self, name, among=lambda u: True, least=0.0):
        """An uplink rate, Mbit/s: of those `among` and at least `least`.
        Half of validation's and test's runs draw theirs from the held-out
        rates."""
        pool, held = UPS, {"validation": VAL_UPS, "test": TEST_UPS}.get(self.split)
        if held and self.rank("held-up") % 2 == 0:
            pool, self.held_up = held, True
        fits = [u for u in pool if among(u) and u >= least]
        if not fits:
            # Nothing of the pool fits: the least that carry it, or the most.
            fits = [u for u in pool if u >= least][:3] or [pool[-1]]
        return self.pick(name, fits)

    def kbits(self):
        """The stream rates the run draws from. Half of test's runs draw
        theirs from the held-out rates."""
        if self.split == "test" and self.rank("held-kbit") % 2 == 0:
            self.held_kbit = True
            return TEST_KBIT
        return KBIT

    def kbit(self, name, most=max(KBIT), among=lambda k: True):
        """A stream rate, kbit/s."""
        pool = self.kbits()
        fits = [k for k in pool if k <= most and among(k)] or [min(pool)]
        return self.pick(name, fits)

    def encoder(self, name, kbit):
        """`kbit` at a constant or a variable rate."""
        return f"{kbit}{self.pick(name + '-mode', ('c', 'v'))}"

    def variant(self):
        """Whether this run is test's held-out variant of its family: every
        other ten, so every stack and bucket has both."""
        return self.split == "test" and self.family in VARIANTS and (self.i // 10) % 2 == 1


def seed_least(*kbits):
    return SEED_HEADROOM * sum(kbits) / 1000


def cal(d, viewers, kbit, seed_up, viewer_up=None, mesh=None, **more):
    """A `star` run: calibration_star's settings."""
    env = {
        "CORPUS": "star",
        "CORPUS_KBIT": d.encoder("kbit", kbit),
        "CAL_SECS": "60",
        "CAL_VIEWERS": str(viewers),
        "CAL_SEED_UP_MBIT": str(seed_up),
        "CAL_VIEWER_UP_MBIT": str(viewer_up if viewer_up else d.up("viewer-up")),
        "CAL_SEED_DELAY_MS": str(d.pick("seed-delay", SEED_DELAYS)),
        "CAL_VIEWER_DELAY_MS": str(d.pick("viewer-delay", VIEWER_DELAYS)),
        "CAL_JITTER": str(d.pick("jitter", (0, 1))),
    }
    if mesh:
        env["CAL_MESH"] = mesh
    env.update(more)
    return env


def mesh6(d, viewers=(7, 15, 31), **more):
    """A `star` run over the farm's mesh6."""
    v = d.pick("viewers", viewers)
    kbit = d.kbit("kbit", most=4000 if v >= 31 else 6000)
    return cal(d, v, kbit, d.up("seed-up", least=seed_least(kbit)), mesh="mesh6", **more)


def chains(viewers, depth):
    """A topology of `viewers` viewers in chains `depth` long off the seed."""
    out = []
    for v in range(1, viewers + 1):
        out.append(f"link {0 if (v - 1) % depth == 0 else v - 1} {v}\n")
    return "".join(out)


def hosts(n):
    return "hosts:" + ",".join(str(h) for h in range(1, n + 1))


def star(d):
    v = d.pick("viewers", (3, 7, 15, 31))
    kbit = d.kbit("kbit", most=3000 if v >= 31 else 6000)
    return cal(d, v, kbit, d.up("seed-up", least=seed_least(kbit)))


def thin_seed_fat(d):
    kbit = d.kbit("kbit", most=4000)
    least = seed_least(kbit)
    seed_up = d.up("seed-up", least=least, among=lambda u: u <= max(2.5 * least, 10))
    return cal(d, d.pick("viewers", (3, 7, 15)), kbit, seed_up, d.up("viewer-up", lambda u: u >= 25), "full")


def thin_relays(d):
    kbit = d.kbit("kbit", most=4000)
    seed_up = d.up("seed-up", least=seed_least(kbit), among=lambda u: u >= 8)
    return cal(d, d.pick("viewers", (7, 15)), kbit, seed_up, d.up("viewer-up", lambda u: u <= 9), "full")


def meshed(d):
    return mesh6(d)


def chain(d):
    viewers = d.pick("viewers", (7, 15))
    if d.variant():
        viewers, depth = d.pick("deep", ((15, 11), (15, 15), (31, 15), (31, 11)))
    else:
        depth = d.pick("depth", (3, 5, 7))
    kbit = d.kbit("kbit", most=3000)
    env = cal(d, viewers, kbit, d.up("seed-up", least=seed_least(kbit)), d.up("viewer-up", least=kbit / 1000))
    env["CAL_TOPOLOGY"] = chains(viewers, depth)
    return env


def arrivals(d):
    how = d.pick("arrivals", ("trickle", "trickle:0.5", "trickle:2"))
    # At half a viewer a second, 31 would still be arriving when the run ends.
    viewers = (7, 15) if how == "trickle:0.5" else (7, 15, 31)
    return mesh6(d, viewers, ARRIVALS=how)


def flash(d):
    return mesh6(d, (15, 31), ARRIVALS=d.pick("arrivals", ("event:25:20:5", "event:20:15:10", "event:50:30:5")))


def churn(d):
    return mesh6(d, (7, 15), CHURN=d.pick("churn", ("6:5", "12:5", "24:10", "12:15")))


def depart(d):
    how = ("40:30:10", "30:20:5", "50:35:5:abrupt", "40:30:10:abrupt")
    return mesh6(d, (15, 31), DEPART=d.pick("depart", how))


def wan(d, corpus, kbit, **more):
    env = {"CORPUS": corpus, "CORPUS_KBIT": d.encoder("kbit", kbit), **more}
    if "CORPUS_SEED_UP_MBIT" not in env:
        env["CORPUS_SEED_UP_MBIT"] = str(d.up("seed-up", least=seed_least(kbit)))
    return env


def viewer_ups(d, env, always=False):
    """Viewer uplinks that differ, in place of their accesses'."""
    if always or d.pick("own-ups", (False, True)):
        env["VIEWER_UP_MBIT"] = ",".join(str(d.up(f"viewer-up-{i}")) for i in range(3))
    return env


def wan_residential(d):
    kbit = d.kbit("kbit", most=4000)
    return viewer_ups(d, wan(d, "residential", kbit, VIEWERS=str(d.pick("viewers", (8, 16, 24)))))


def wan_super_peer(d):
    kbit = d.kbit("kbit", most=4000)
    env = wan(d, "super-peer", kbit, VIEWERS=str(d.pick("viewers", (8, 12, 16))))
    env["CORPUS_SEED_ACCESS"] = d.pick("access", ("cable", "cable", "fiber", "dsl"))
    return env


def wan_crowd(d):
    kbit = d.kbit("kbit", most=3000)
    return viewer_ups(d, wan(d, "residential", kbit, VIEWERS=str(d.pick("viewers", (32, 40)))))


def wan_varying(d):
    kbit = d.kbit("kbit", most=3000)
    return wan(d, d.pick("family", ("residential", "super-peer")), kbit,
               VIEWERS=str(d.pick("viewers", (8, 16, 24))), CORPUS_VARY="1")


def wan_cable(d):
    kbit = d.kbit("kbit", most=4000)
    return wan(d, "cable", kbit, VIEWERS=str(d.pick("viewers", (16, 24, 32))), MBIT="2",
               SEED_ACCESS=d.pick("access", ("cable", "fiber", "datacenter")))


def wan_mobile(d):
    if d.variant():
        mix = d.pick("variant-mix", ("starlink:6,lte:6", "starlink:4,lte:10", "starlink:8,lte:4"))
    else:
        mix = d.pick("mix", ("lte:6,cable:6", "lte:4,dsl:4,cable:4", "lte:8,fiber:4", "lte:12,cable:4"))
    kbit = d.kbit("kbit", most=3000)
    return wan(d, "mobile", kbit, CORPUS_ACCESS=mix)


def ups_differ(d):
    env = mesh6(d)
    return viewer_ups(d, env, always=True)


def held_elsewhere(split):
    """The uplink rates `split` may not have."""
    own = {"validation": VAL_UPS, "test": TEST_UPS}.get(split, ())
    return set(VAL_UPS + TEST_UPS) - set(own)


def scaled_fall(d, base, who, at, back):
    """`who`'s uplinks, of `base` Mbit/s, falling at `at` and back at `back`."""
    kept = held_elsewhere(d.split)
    factors = [f for f in FALLS if round(base * float(f), 6) not in kept]
    return f"{who}@{at}:{d.pick('factor', factors)} {back}:1"


def fall_recover(d):
    env = mesh6(d, (15, 31))
    at = d.pick("at", (15, 20, 30))
    back = at + d.pick("for", (10, 20, 25))
    if d.pick("who", (False, False, True)):
        who, base = "seed", env["CAL_SEED_UP_MBIT"]
    else:
        who, base = hosts(d.pick("hosts", (2, 4, 8))), env["CAL_VIEWER_UP_MBIT"]
    env["UP_SCALE"] = scaled_fall(d, int(base), who, at, back)
    return env


def compete(d):
    env = mesh6(d, (7, 15))
    n = d.pick("hosts", (2, 4, 7))
    at = d.pick("at", (10, 15, 25))
    if d.variant():
        again = d.pick("every", (10, 12, 15))
        uploads = " ".join(f"{at + k * again}:{d.pick('len', (4, 6, 8))}" for k in range(3))
    else:
        uploads = f"{at}:{d.pick('len', (20, 30))}"
    env["COMPETE"] = f"{hosts(n)}@{uploads}"
    return env


def admission(d):
    return mesh6(d, (7, 15), SEED_PIN="admission")


def outage(d, who):
    env = mesh6(d, (15,))
    at = d.pick("at", (15, 20, 30))
    env["UP_SCALE"] = f"{who}@{at}:0 {at + d.pick('for', (4, 6, 8))}:1"
    return env


def outage_viewers(d):
    return outage(d, hosts(d.pick("hosts", (2, 4, 8))))


def outage_seed(d):
    return outage(d, "seed")


# The multi-swarm families' disturbances, and test's variants' own.
DISTURB = ("none", "fall", "compete", "churn", "late", "depart")
VARIANT_DISTURB = ("flap", "repeat", "churn", "late", "depart")
# Their viewers' accesses, a mix's counts being shares of the viewers; none is
# residential. Test's variants' own have Starlink.
MIXES = ((), (), ("lte", "cable"), ("dsl", "fiber"), ("lte", "dsl", "datacenter"))
VARIANT_MIXES = (("starlink", "lte"), ("starlink", "fiber"))
SEED_ACCESSES = ("cable", "cable", "fiber", "datacenter")


def mix(kinds, viewers):
    """`viewers` on `kinds` in turn, as STRIMS_SIM_CORPUS_ACCESS has them."""
    return ",".join(f"{k}:{len(range(i, viewers, len(kinds)))}" for i, k in enumerate(kinds))


def conditions(d, env, viewers, seeds=0):
    """Deals a multi-swarm run its accesses and its disturbance. Its hosts are
    the first swarm's seed, 0, then `viewers` viewers, the first `seeds` of
    which seed a further swarm each."""
    variant = d.variant()
    env["VIEWERS"] = str(viewers)
    env["CORPUS_SEED_ACCESS"] = d.pick("seed-access", SEED_ACCESSES)
    if seeds:
        env["CORPUS_SECOND_ACCESS"] = d.pick("second-access", SEED_ACCESSES)
    kinds = d.pick("mix", VARIANT_MIXES if variant else MIXES)
    if kinds:
        env["CORPUS_ACCESS"] = mix(kinds, viewers)
    disturb = d.pick("disturb", VARIANT_DISTURB if variant else DISTURB)
    who = d.pick("who", ("seed", "viewers", "viewers", "second" if seeds else "viewers"))
    plain = list(range(1 + seeds, 1 + viewers))
    count = min(d.pick("hit", (2, 4, 7)), len(plain))
    hit = {"seed": [0], "viewers": plain[:count], "second": list(range(1, 1 + seeds))}[who]
    at_hosts = "hosts:" + ",".join(map(str, hit))
    at = d.pick("at", (10, 15, 20))
    if disturb in ("fall", "flap"):
        if who == "viewers":
            viewer_ups(d, env, always=True)
            ups = [float(x) for x in env["VIEWER_UP_MBIT"].split(",")]
            bases = [ups[(h - 1 - seeds) % len(ups)] for h in hit]
        else:
            bases = [float(env["CORPUS_SEED_UP_MBIT" if who == "seed" else "CORPUS_SECOND_UP_MBIT"])]
        factors = [f for f in FALLS if not {round(b * float(f), 6) for b in bases} & held_elsewhere(d.split)]
        f = d.pick("factor", factors)
        if disturb == "fall":
            back = at + d.pick("for", (10, 20, 25))
            env["UP_SCALE"] = f"{at_hosts}@{at}:{f} {back}:1"
        else:
            # Three falls, the last over before the stream stops.
            gap = d.pick("gap", (5, 6, 7))
            env["UP_SCALE"] = f"{at_hosts}@" + " ".join(
                f"{at + k * 2 * gap}:{f} {at + (k * 2 + 1) * gap}:1" for k in range(3))
    elif disturb == "compete":
        env["COMPETE"] = f"{at_hosts}@{at}:{d.pick('len', (20, 30))}"
    elif disturb == "repeat":
        every = d.pick("every", (10, 12, 15))
        env["COMPETE"] = f"{at_hosts}@" + " ".join(
            f"{at + k * every}:{d.pick('len', (4, 6, 8))}" for k in range(3))
    elif disturb == "churn":
        env["CHURN"] = d.pick("churn", ("30:3", "18:8") if variant else ("6:5", "12:10"))
    elif disturb == "late":
        env["CORPUS_LATE"] = d.pick("late", ("1:40", "2:45") if variant else ("2:20", "3:30"))
    elif disturb == "depart":
        how = ("40:30:10:abrupt", "60:20:15:abrupt") if variant else ("30:25:10", "50:35:5")
        env["DEPART"] = d.pick("depart", how)
    if who != "viewers" or disturb not in ("fall", "flap"):
        viewer_ups(d, env)
    return env


def renditions(d):
    pool = d.kbits()
    n = 3 if d.variant() else d.pick("count", (2, 2, 4))
    # Three are test's variants' alone, and the held-out rates are too few for
    # four.
    if n > len(pool):
        n = 2
    # Rates highest first, no two alike.
    top = max(4000, sorted(pool)[n - 1])
    rates = d.pick("rates", [c for c in itertools.combinations(sorted(pool, reverse=True), n) if c[0] <= top])
    env = {
        "CORPUS": "renditions",
        "CORPUS_KBIT": ",".join(d.encoder(f"kbit-{r}", k) for r, k in enumerate(rates)),
        "CORPUS_SEED_UP_MBIT": str(d.up("seed-up", least=seed_least(*rates))),
    }
    return conditions(d, env, d.pick("viewers", (8, 12, 20)))


def two_streams(d):
    first = d.kbit("kbit", most=3000)
    second = d.kbit("kbit-2", most=3000)
    env = {
        "CORPUS": "two-streams",
        "CORPUS_KBIT": f"{d.encoder('kbit', first)},{d.encoder('kbit-2', second)}",
        "CORPUS_SECOND": f"{d.pick('share', (50, 75, 100))}:1",
        "CORPUS_SEED_UP_MBIT": str(d.up("seed-up", least=seed_least(first, second))),
    }
    return conditions(d, env, d.pick("viewers", (8, 12, 16)))


def second_up(d, least):
    """A further swarm's seed's uplink: in half of the runs one its own stream
    and the first's relaying can fill."""
    tight = d.pick("second-tight", (False, True))
    return str(d.up("second-up", least=least, among=lambda u: not tight or u <= max(2.5 * least, 8)))


def seed_and_relay(d):
    seeds = d.pick("seeds", (1, 2))
    if d.variant():
        first = d.kbit("kbit", most=1500)
        second = d.kbit("kbit-2", most=4000, among=lambda k: k > first)
        share = 100
    else:
        first = d.kbit("kbit", most=4000)
        second = d.kbit("kbit-2", most=first)
        share = d.pick("share", (25, 50, 75))
    env = {
        "CORPUS": "seed-and-relay",
        "CORPUS_KBIT": f"{d.encoder('kbit', first)},{d.encoder('kbit-2', second)}",
        "CORPUS_SECOND": f"{share}:{seeds}",
        "CORPUS_SEED_UP_MBIT": str(d.up("seed-up", least=seed_least(first))),
        "CORPUS_SECOND_UP_MBIT": second_up(d, seed_least(second)),
    }
    return conditions(d, env, d.pick("viewers", (8, 12, 16)), seeds)


BUILD = {
    "star": star,
    "thin-seed-fat": thin_seed_fat,
    "thin-relays": thin_relays,
    "mesh6": meshed,
    "chain": chain,
    "arrivals": arrivals,
    "flash": flash,
    "churn": churn,
    "depart": depart,
    "wan-residential": wan_residential,
    "wan-super-peer": wan_super_peer,
    "wan-crowd": wan_crowd,
    "wan-varying": wan_varying,
    "wan-cable": wan_cable,
    "wan-mobile": wan_mobile,
    "ups-differ": ups_differ,
    "fall-recover": fall_recover,
    "compete": compete,
    "admission": admission,
    "outage-viewers": outage_viewers,
    "outage-seed": outage_seed,
    "renditions": renditions,
    "two-streams": two_streams,
    "seed-and-relay": seed_and_relay,
}


def phase(split, family, i):
    """A run's epoch phase, ms of the extraction's 100 ms grid: where its
    nodes' grids stand against its streams' writes. Every host's clock is off
    by whole grids besides, so it is the run's, and no host's or seed's."""
    return int.from_bytes(digest(split, family, "phase", i)[:4], "big") % 100


def competes(env):
    """Whether a run has competing uploads. Which hosts, the run says."""
    return "COMPETE" in env or env.get("CORPUS_VARY") == "1"


class Run:
    """One run: its name, which the private directory alone keeps, and the
    sim's settings (`env`, STRIMS_SIM_ left off; CAL_TOPOLOGY's value is the
    topology's text)."""

    def __init__(self, split, family, i, stack, bucket, seed, exp, env, held_up, held_kbit, variant):
        self.split, self.family, self.i, self.stack, self.bucket = split, family, i, stack, bucket
        self.seed, self.exp, self.env = seed, exp, env
        self.held_up, self.held_kbit, self.variant = held_up, held_kbit, variant
        self.name = f"{split}/{family}/{i}/{exp}"

    def spec(self):
        return [self.name, self.stack, self.bucket, self.seed, self.exp, sorted(self.env.items())]


def counts(split):
    """(family, runs) of a split."""
    scale = len(SPLITS[split]) // 4
    return [(f, n * scale) for f, n in SINGLE + MULTI]


def split_runs(split):
    seeds = SPLITS[split]
    out = []
    # The settings and seed of each run so far: no two runs are one sim.
    taken = set()
    for family, n in counts(split):
        for i in range(n):
            d = Draw(split, family, i, n)
            stack, bucket = STACKS[i % len(STACKS)], BUCKETS[(i // len(STACKS)) % len(BUCKETS)]
            seed = seeds[(i + i // len(STACKS)) % len(seeds)]
            env = {**BUILD[family](d), **STACK_ENV[stack], **BUCKET_ENV[bucket], **ENV}
            while (seed, str(sorted(env.items()))) in taken:
                seed = seeds[(seeds.index(seed) + 1) % len(seeds)]
            taken.add((seed, str(sorted(env.items()))))
            env["CORPUS_PHASE_MS"] = str(phase(split, family, i))
            out.append(Run(split, family, i, stack, bucket, seed, MAIN, env, d.held_up, d.held_kbit, d.variant()))
    single = {f for f, _ in SINGLE} - set(NO_UPLINK_REPEAT)
    again = sorted((r for r in out if r.family in single), key=lambda r: digest("again", r.name))
    for r in again[: len(again) // 4]:
        out.append(Run(split, r.family, r.i, r.stack, r.bucket, r.seed, UPLINK, r.env,
                       r.held_up, r.held_kbit, r.variant))
    return out


def runs():
    """Every run of the corpus."""
    return [r for split in SPLITS for r in split_runs(split)]


def spec_sha(all_runs=None):
    text = json.dumps([r.spec() for r in (all_runs or runs())], separators=(",", ":"))
    return hashlib.sha256(text.encode()).hexdigest()


# The pilot's runs, of DEV: enough of each family, over every stack and bucket,
# to tally its roles and fill by, and a few repeats under the uplink meter.
PILOT_SINGLE, PILOT_MULTI = 10, 40


def pilot_runs():
    dev = split_runs("dev")
    multi = {f for f, _ in MULTI}
    out = [r for r in dev if r.exp == MAIN and r.i < (PILOT_MULTI if r.family in multi else PILOT_SINGLE)]
    out.extend(sorted((r for r in dev if r.exp == UPLINK), key=lambda r: digest("pilot", r.name))[:3])
    return out


SPEC_SHA = "141091406e04d202d8b5a1eb0c82730a9b46d58532e4f7d56d13e015bb8fd06d"
