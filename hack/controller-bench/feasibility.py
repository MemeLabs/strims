# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Whether any controller could serve a cell from its uplinks alone (C0):
each cell's margin, its swarm's supply over its demand at its worst
sustained span, from the cell's settings and its scenario's definition, with
no run. spec.INFEASIBLE is the cells whose margin is under THRESHOLD.

  margin(cell) -> Margin       the cell's margin and what binds it, pure
  margins(cells) -> {name: Margin}
  infeasible(cells) -> names   the cells whose margin is under THRESHOLD
  model(cell) -> Model         the hosts, swarms and schedules margin reads

# The bound

At every moment, the upload the swarms' honest hosts and their seeds can
give, less what competing uploads take, must carry every honest viewer's
stream with the protocol's wire overhead, and each seed must send each of
its swarms at least one copy. In the classical fluid bound of a live swarm
(Kumar, Liu and Ross, INFOCOM 2007) a stream of rate r reaches n viewers
iff r <= u_seed and n r <= u_seed + sum u_i; `margin` is the largest
factor of the stream rates the cell could carry by these constraints:

- seed copy: the first swarm's seed sends a copy to each part of the
  swarm the seed's removal leaves apart (calibration_star's star: every
  viewer; a chain topology: each chain), besides one of every other swarm
  it seeds (two streams, renditions);
- relay copy: in a fixed topology, a viewer the others of a part reach
  the seed through sends that part a copy (a chain's links);
- swarm: for every set S of swarms holding the first, the uplinks of the
  hosts in S's swarms cover S's demand, each seed's copies of its own
  swarms reserved first (Gale's supply-demand condition, which makes the
  first swarm's share of a host shared between swarms exact);
- downlink: each honest viewer's downlink takes its streams;
- receiving: a viewer whose uplink is out (0) acknowledges nothing, so it
  receives nothing;
- reach: in a fixed topology, hosts that serve nothing (below) cut off
  the viewers behind them. A cell whose hostile draws do that to an
  honest viewer more often than CUT_SHARE has margin 0.

Every swarm the cell has is owed its viewers' stream (its test's checks
say so), but the verdicts and the primary read the first swarm alone: the
other swarms are served at the share of their demand they could take with
the first swarm taking none (at most all of it), and the margin is the
first swarm's factor over what that leaves. Their own seeds' limits bind
them, never the first swarm.

Demand is the stream's nominal rate (an encoder's `c` or `v` rate, a
scenario's WAN_RATE or RATE) times WIRE_PER_USEFUL, the wire bytes every
uplink sent per stream byte an honest viewer read, measured on the base
rows of the lab's experiments by stack; FRAMING=profiles charges each
uplink its access's framing on a full packet besides (FRAMED).

# Who counts

Honest viewers are the demand: the verdicts and the primary read honest
viewers alone (verdict.measures leaves out a series' `hostile`, every
kind of them), so a hostile viewer is owed nothing. A free rider or a liar
(the dishonest mix's kinds) serves nothing either; a grabber serves as an
honest viewer does (hostile.rs: SERVES), so its uplink counts while it is
owed nothing. The mix draws round(n share) of the first swarm's n viewers,
the share uniform in MIX_SHARE, uniformly from those the scenario doesn't
keep honest: each such viewer counts at the draw's expected honest share,
its demand and its uplink alike, and the reach constraint enumerates the
draws. A residential viewer's access is a draw by weight (RESIDENTIAL): its
uplink counts at the draw's expectation, its downlink at the mix's least.
Without STRIMS_SIM_DISCOVERY a scenario's links are its topology: a full
mesh, mesh6 and the WAN scenarios' random meshes (each host dialing three
earlier ones, or a cable hub's graph) leave every viewer a way to the seed
past any few others, a star or a chain doesn't.

# Time

A cell's uplinks change on a schedule: steps (CAL_SEED_UP_SCALE,
STRIMS_SIM_UP_SCALE, a scenario's), competing uploads (each takes an even
share of its host's uplink with the node, as UploadIdeal::Half has it: the
node keeps 1 / (1 + the uploads); `varying`'s draws, at least 30 s each,
count at the seed throughout and at a viewer at their chance), late
arrivals (CORPUS_LATE), a seed's crash (an outage of its uplink). A span
whose supply falls short delays the stream, which the player absorbs up to
BUFFER_S: the longest delay the sims play at (strims-wan's
playout::DELAYS_MS, verdict.DELIVERY_MAX_MS), past which a viewer stalls.
So the stream made at x must arrive by x + BUFFER_S: for every s < t, k
times the demand of [s, t - BUFFER_S] must fit the supply of [s, t]
(`windowed`), so a dip shorter than the buffer passes and a longer one
counts. The state the stream ends in is sustained (the sims' minute stands
for a stream of any length): it counts at its own ratio.

Viewers the run draws away and back (STRIMS_SIM_ARRIVALS, DEPART, CHURN)
take their uplink and their demand away together, each a uniform draw over
the swarm's viewers, so the bound holds every viewer present: their
absence relieves it. A VBR stream counts at its nominal rate, its scenes'
mean (strims-wan's live::Encoder: log-normal scene complexities whose mean
is the nominal rate). Uplink bursts and slots (UPLINK_BURST, UPLINK_SLOTS)
shape when an uplink sends, not its rate.
"""

import dataclasses
import itertools
import math
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
if str(HERE.parent) not in sys.path:
    sys.path.append(str(HERE.parent))
from simlab import verdict  # noqa: E402

# Margins under this are infeasible.
THRESHOLD = 1.0
# A cell whose hostile draws cut an honest viewer off its seed more often
# than this has margin 0: its typical seed can't serve that viewer.
CUT_SHARE = 0.5
# The stream the player absorbs, s: its longest playout delay.
BUFFER_S = verdict.DELIVERY_MAX_MS / 1000
# The wire bytes of every uplink per stream byte the honest viewers read
# (`wire/useful`, rows' wire_per_useful), by stack: the median over the base
# arm's rows of honest-only runs that didn't collapse, of every experiment
# since 2026-11-10 (tcp: 15502 rows of 13 commits; webrtc: 10484 of 11):
#
#   simdb.py lake "SELECT CASE WHEN j.env['STRIMS_SIM_RTC'] IS NULL THEN 'tcp'
#     ELSE 'webrtc' END AS stack, count(*) AS n, sketch_quantile(r.wire_per_useful, 50)
#     FROM experiment_jobs e JOIN experiments x USING (exp_id) JOIN jobs j USING (k, src)
#     JOIN rows r USING (k, src) JOIN verdicts v USING (k, src)
#     WHERE e.arm_label = x.base AND j.ran_at >= '2026-11-10'
#       AND j.env['STRIMS_SIM_HOSTILE'] = 'off' AND NOT v.collapsed GROUP BY ALL"
#
# Mix runs' rows read higher (1.31 tcp), their uplinks serving the hostile
# viewers too, which the bound owes nothing. Every WebRTC stack takes the
# browsers' figure.
WIRE_PER_USEFUL = {"tcp": 1.15625, "webrtc": 1.3203125}

# Rates are Mbit/s throughout.
KIB_S = 1024 * 8 / 1e6
# calibration.rs's WAN_RATE and scenarios.rs's RATE.
WAN_RATE = 256 * KIB_S
RATE = 32 * KIB_S
# strims-wan's Access::profile: (down, up), and the bytes its framing
# (Access::framing) charges a 1500-byte packet.
ACCESS = {"datacenter": (1000, 1000), "fiber": (500, 500), "cable": (300, 20), "dsl": (50, 10), "lte": (30, 8),
          "starlink": (100, 12)}
FRAMED = {"datacenter": 1538, "fiber": 1518, "cable": 1518, "dsl": 1749, "lte": 1514, "starlink": 1514}
ETHERNET = 1514
# strims-wan's RESIDENTIAL: residential viewers' accesses by weight.
RESIDENTIAL = (("cable", 40), ("fiber", 30), ("dsl", 15), ("lte", 10), ("starlink", 5))
# hostile.rs: the mix's share of the first swarm's viewers and its kinds,
# and whether a kind serves the stream.
MIX_SHARE = (0.10, 0.20)
MIX_KINDS = ("free-rider", "liar")
SERVES = {"free-rider": False, "liar": False, "whitewasher": False, "hog": False, "colluder": False,
          "free-rider+echo": False, "liar+echo": False, "grabber": True, "withholder": True}

CORPUS_TEST = "meter_corpus::meter_corpus"


# --- the model ----------------------------------------------------------------


@dataclasses.dataclass
class Host:
    """A host: its uplink (Mbit/s; a drawn access's expectation), its
    downlink (a drawn access's least; inf without a site), its access
    ((name, weight), ...; none without a site), the share of its uplink its
    framing leaves, the node's rate limit as a share of its starting uplink
    (None: none), uplink steps [(t, up)], competing uploads [(start, stop)],
    the chance one runs throughout (a draw: `varying`), its arrival, and
    whether the mix leaves it honest."""
    up: float
    down: float = math.inf
    access: tuple = ()
    frame: float = 1.0
    limit: float = None
    steps: list = dataclasses.field(default_factory=list)
    compete: list = dataclasses.field(default_factory=list)
    compete_p: float = 0.0
    arrive: float = 0.0
    keep_honest: bool = False

    def upload(self, t):
        """What the host's uplink gives its node at `t`."""
        up = next((u for at, u in reversed(self.steps) if at <= t), self.up)
        if self.limit is not None:
            up = min(up, self.limit * self.up)
        shares = 1 + sum(1 for a, b in self.compete if a <= t < b)
        return up * self.frame / shares * (1 - self.compete_p / 2)


@dataclasses.dataclass
class Swarm:
    seed: int
    viewers: list
    rate: float


@dataclasses.dataclass
class Model:
    """A cell's hosts and swarms (the first is the one the verdicts read),
    its stack, its hostile setting, the stream's length (s, from the first
    swarm's start), and its links where they are a fixed topology that
    leaves a viewer behind another ({host: its neighbours}, the seed 0's
    included); None where every viewer reaches the seed past any other
    (a full mesh, mesh6, a random mesh)."""
    hosts: list
    swarms: list
    stack: str
    hostile: str
    stream: float = 60.0
    links: dict = None


@dataclasses.dataclass
class Margin:
    """A cell's margin: its value, the constraint that binds it, the span it
    binds over ((start, stop) s from the stream's start; stop inf for the
    state the stream ends in, None for a cut), and the share of the
    hostile draws that cut an honest viewer off its seed."""
    value: float
    binding: str
    span: tuple
    cut: float = 0.0

    @property
    def infeasible(self):
        return self.value < THRESHOLD


def knob(env, key, default=None):
    v = env.get(f"STRIMS_SIM_{key}")
    return default if v is None or not str(v).strip() else v


def hosts_of(sites):
    """A host at each of `sites` [(access, up)]: an access is a name, or
    ((name, weight), ...) drawn by weight; `up` its uplink where given,
    else its access's."""
    out = []
    for access, up in sites:
        mix = ((access, 1),) if isinstance(access, str) else tuple(access)
        mean = sum(w * ACCESS[a][1] for a, w in mix) / sum(w for _, w in mix)
        out.append(Host(up=mean if up is None else up, down=min(ACCESS[a][0] for a, _ in mix), access=mix))
    return out


def framing(h, kind):
    """The share of host `h`'s uplink a framing knob leaves on a full packet
    (`profiles`: its access's, a drawn access's expectation; `ethernet`:
    Ethernet's); a host without a site has none."""
    if kind in (None, "off") or not h.access:
        return 1.0
    if kind == "ethernet":
        return 1500 / ETHERNET
    return sum(w * 1500 / FRAMED[a] for a, w in h.access) / sum(w for _, w in h.access)


def encoders(env):
    """STRIMS_SIM_CORPUS_KBIT's rates, Mbit/s."""
    return [float(e.strip().rstrip("cv")) / 1000 for e in str(knob(env, "CORPUS_KBIT", "2000c")).split(",")]


def pairs(text):
    return [tuple(float(x) for x in p.split(":")) for p in str(text or "").split()]


def reach(links, start, without):
    """The hosts `links` reach from `start` past none of `without`."""
    seen, stack = set(), [start]
    while stack:
        x = stack.pop()
        if x not in seen and x not in without:
            seen.add(x)
            stack += links[x]
    return seen


def parts(links, h, seed):
    """The parts of the hosts `links` holds that removing `h` leaves apart
    from `seed` (for the seed itself, every part): each takes its copy of
    the stream from `h`."""
    rest = set(links) - {h}
    home = set() if h == seed else reach(links, seed, {h})
    count = 0
    while rest - home:
        home |= reach(links, min(rest - home), {h})
        count += 1
    return count


# --- scenarios ------------------------------------------------------------------


def calibration_star(env):
    """calibration.rs's calibration_star: cable sites at the CAL_ uplinks,
    no limits but CAL_RATE_LIMIT_PCT's (a share of each node's starting
    uplink), the seed's steps at CAL_SEED_UP_SCALE's times of stream, and a
    star unless a mesh or a topology links the viewers."""
    n = int(knob(env, "CAL_VIEWERS", 3))
    seed_up = float(knob(env, "CAL_SEED_UP_MBIT", 10))
    hosts = hosts_of([("cable", seed_up)] + [("cable", float(knob(env, "CAL_VIEWER_UP_MBIT", 20)))] * n)
    hosts[0].steps = [(at, f * seed_up) for at, f in pairs(knob(env, "CAL_SEED_UP_SCALE"))]
    if knob(env, "CAL_RATE_LIMIT_PCT"):
        for h in hosts:
            h.limit = float(knob(env, "CAL_RATE_LIMIT_PCT")) / 100
    m = Model(hosts, [Swarm(0, list(range(1, n + 1)), WAN_RATE)], "", "", float(knob(env, "CAL_SECS", 180)))
    # A full mesh and the farm's mesh6 topologies link every viewer to the
    # seed or to six others, which no draw of the mix's share cuts off (every
    # hack/sim-farm/matrices/topologies/mesh6-v*); a topology's text (the
    # bench writes it to the file the sim reads) or no mesh, a star, can.
    if knob(env, "CAL_MESH") not in ("full", "mesh6"):
        m.links = {h: [] for h in range(n + 1)}
        edges = [line.split()[1:] for line in str(knob(env, "CAL_TOPOLOGY", "")).splitlines()
                 if line.split()[:1] == ["link"]] or [(0, v) for v in range(1, n + 1)]
        for a, b in edges:
            m.links[int(a)].append(int(b))
            m.links[int(b)].append(int(a))
    return m


def residential(n):
    return [(RESIDENTIAL, None)] * n


def wan(seed, viewers, rate=WAN_RATE, stream=60.0):
    """scenarios.rs's `wan`: a seed and viewers in a random mesh, each host
    dialing earlier ones, so its viewers stay linked without the seed."""
    hosts = hosts_of([seed] + viewers)
    return Model(hosts, [Swarm(0, list(range(1, len(hosts))), rate)], "", "", stream)


def varying(m):
    """scenarios.rs's `varying`: the seed and a random third of the viewers
    run another app's upload for U[30, 120] s at a time, longer than any
    buffer: the seed's runs throughout, a viewer's with a third's chance."""
    m.hosts[0].compete_p = 1.0
    for v in m.swarms[0].viewers:
        m.hosts[v].compete_p = 1 / 3
    return m


def seed_and_relay(n):
    """scenarios.rs's seed_and_relay: the first viewer, on a New York cable
    uplink, seeds a second stream at half the rate to every second one of
    the others."""
    m = wan(("cable", None), [("cable", None)] + residential(n - 1))
    viewers = m.swarms[0].viewers
    m.swarms.append(Swarm(viewers[0], viewers[1::2], WAN_RATE / 2))
    return m


def cable_seed(env, n_default=50):
    """scenarios.rs's wan_cable_seed_scenario: STRIMS_SIM_MBIT Mibit/s from a
    seed on STRIMS_SIM_SEED_ACCESS to residential viewers, its hub and graph
    linking them without it."""
    n = int(knob(env, "VIEWERS", n_default))
    rate = float(knob(env, "MBIT", 6)) * 2 ** 20 / 1e6
    return wan((knob(env, "SEED_ACCESS", "cable"), None), residential(n), rate)


# scenarios.rs's `streaming` scenarios: (viewers, the seed's and each
# viewer's upload cap in KiB/s, the stream's (start, stop) s of the run);
# their hosts have no site.
HYBRID = {
    "latency_step_hybrid": (8, 2048, 1024, (3, 60)),
    "capped_seed_hybrid": (16, 96, 256, (3, 43)),
    "seed_starved_hybrid": (8, 1024, 1024, (3, 130)),
    "viewer_churn_hybrid": (10, 2048, 1024, (3, 45)),
    "seed_restart_hybrid": (8, 2048, 1024, (3, 50)),
}


def hybrid(test):
    """The `streaming` scenario `test` builds at RATE, with its seed's
    schedule (scenarios.rs)."""
    n, seed, viewer, (start, stop) = HYBRID[test]
    hosts = [Host(seed * KIB_S)] + [Host(viewer * KIB_S) for _ in range(n)]
    m = Model(hosts, [Swarm(0, list(range(1, n + 1)), RATE)], "", "", stop - start)
    if test == "seed_starved_hybrid":
        # The seed's uplink falls to half the stream at 10 s and comes back
        # at 90 s of the run.
        hosts[0].steps = [(10 - start, RATE / 2), (90 - start, seed * KIB_S)]
    if test == "seed_restart_hybrid":
        # The seed is down from 15 s to 18 s of the run: its uplink out.
        hosts[0].steps = [(15 - start, 0.0), (18 - start, seed * KIB_S)]
    return m


def wan_scenario(test, env):
    """The WAN scenario `test` builds (scenarios.rs)."""
    base = test.removesuffix("_varying").removesuffix("_step")
    if base in ("wan_residential_seed_adaptive", "wan_residential_seed_adaptive_uncapped",
                "wan_residential_two_streams_adaptive_uncapped", "wan_slow_viewer_adaptive_uncapped"):
        m = wan(("cable", None), residential(16))
    elif base in ("wan_super_peer_adaptive", "wan_super_peer_adaptive_uncapped"):
        m = wan(("cable", None), residential(16) + [("datacenter", None)])
        m.hosts[-1].keep_honest = True
    elif base == "wan_global_audience_adaptive_uncapped":
        m = wan(("datacenter", None), residential(16))
    elif base == "wan_mobile_viewers_adaptive_uncapped":
        m = wan(("datacenter", None), [("lte", None)] * 6 + [("cable", None)] * 6)
    elif base == "wan_seed_and_relay_adaptive_uncapped":
        m = seed_and_relay(int(knob(env, "VIEWERS", 12)))
    elif base == "wan_cable_seed":
        m = cable_seed(env)
    else:
        raise KeyError(test)
    if base in ("wan_residential_seed_adaptive", "wan_super_peer_adaptive"):
        # host_at caps each node at 90 % of its site's uplink.
        for h in m.hosts:
            h.limit = 0.9
    if base == "wan_residential_two_streams_adaptive_uncapped":
        m.swarms.append(Swarm(0, list(m.swarms[0].viewers), WAN_RATE))
    if base == "wan_slow_viewer_adaptive_uncapped":
        v = m.hosts[m.swarms[0].viewers[0]]
        v.down, v.keep_honest = 1.0, True
    if test.endswith("_varying"):
        varying(m)
    if test.endswith("_step"):
        # The seed's uplink halved from 60 s to 180 s of the run, the
        # stream from 5 s to 245 s.
        up = m.hosts[0].up
        m.hosts[0].steps = [(55, up / 2), (175, up)]
        m.stream = 240
    return m


# --- the meter corpus's families (meter_corpus.rs) --------------------------


def corpus_access(env):
    """STRIMS_SIM_CORPUS_ACCESS's viewers, [(access, None)], or None."""
    mix = knob(env, "CORPUS_ACCESS")
    if not mix:
        return None
    return [(a, None) for part in mix.split(",") for a, n in [part.split(":")] for _ in range(int(n))]


def watchers(of, share):
    n = min(max(math.ceil(len(of) * share / 100), 1), len(of))
    return [of[i * len(of) // n] for i in range(n)]


def second(env):
    share, _, seeds = str(knob(env, "CORPUS_SECOND", "50:1")).partition(":")
    return int(share), int(seeds or 1)


def corpus(env):
    family, rates = knob(env, "CORPUS"), encoders(env)
    rate = lambda i: rates[min(i, len(rates) - 1)]  # noqa: E731
    seed_site = (knob(env, "CORPUS_SEED_ACCESS", "cable"), None)
    audience = lambda default: corpus_access(env) or residential(int(knob(env, "VIEWERS", default)))  # noqa: E731
    if family == "star":
        m = calibration_star(env)
        m.swarms[0].rate = rate(0)
    elif family == "residential":
        m = wan(seed_site, residential(int(knob(env, "VIEWERS", 16))), rate(0))
    elif family == "super-peer":
        m = wan(seed_site, residential(int(knob(env, "VIEWERS", 16))) + [("datacenter", None)], rate(0))
    elif family == "cable":
        m = cable_seed(env)
        m.swarms[0].rate = rate(0)
    elif family == "mobile":
        m = wan(seed_site, corpus_access(env) or [("lte", None)] * 6 + [("cable", None)] * 6, rate(0))
    elif family == "renditions":
        m = wan(seed_site, audience(12), rate(0))
        vs = m.swarms[0].viewers
        m.swarms = [Swarm(0, vs[i::len(rates)], r) for i, r in enumerate(rates)]
    elif family == "two-streams":
        m = wan(seed_site, audience(16), rate(0))
        m.swarms.append(Swarm(0, watchers(m.swarms[0].viewers, second(env)[0]), rate(1)))
    elif family == "seed-and-relay":
        m = wan(seed_site, audience(16), rate(0))
        share, seeds = second(env)
        vs = m.swarms[0].viewers
        relays, others = vs[:seeds], vs[seeds:]
        access = knob(env, "CORPUS_SECOND_ACCESS", "cable")
        up = knob(env, "CORPUS_SECOND_UP_MBIT")
        for i, h in enumerate(relays):
            m.hosts[h] = hosts_of([(access, None if up is None else float(up))])[0]
            k = i * len(others) // seeds
            to = watchers(others[k:] + others[:k], share)
            if knob(env, "CORPUS_CROSS") == "1":
                to += [r for r in relays if r != h]
            m.swarms.append(Swarm(h, to, rate(1)))
    else:
        raise KeyError(family)
    if family != "star":
        if knob(env, "CORPUS_SEED_UP_MBIT"):
            m.hosts[m.swarms[0].seed].up = float(knob(env, "CORPUS_SEED_UP_MBIT"))
        m.stream = 60.0
    if knob(env, "CORPUS_LATE"):
        # Every `every`-th host that seeds no swarm arrives in turn over the
        # first `over` seconds.
        every, over = (int(x) for x in knob(env, "CORPUS_LATE").split(":"))
        seeds = {w.seed for w in m.swarms}
        late = [h for h in range(len(m.hosts)) if in_swarms(m, h) and h not in seeds][every - 1::every]
        for k, h in enumerate(late):
            m.hosts[h].arrive = over * (k + 1) / len(late)
    return m


def in_swarms(m, h):
    return any(h == w.seed or h in w.viewers for w in m.swarms)


# --- the sweep's knobs (sweep.rs) ---------------------------------------------------


def host_set(m, text):
    """HostSet::parse's hosts of `m`."""
    if text in ("all", "1"):
        return list(range(len(m.hosts)))
    if text == "seed":
        return sorted({w.seed for w in m.swarms})
    if text == "viewers":
        return sorted({v for w in m.swarms for v in w.viewers})
    return [int(x) for x in text.removeprefix("hosts:").split(",")]


def schedules(text):
    """`<hosts>@<s>:<x> ...[;<hosts>@...]`."""
    if not text or text == "off":
        return []
    return [(hosts, pairs(rest)) for group in text.split(";") for hosts, _, rest in [group.partition("@")]]


def model(cell):
    """Cell `cell`'s Model, its knobs applied as the sweep applies them."""
    env, test = cell["env"], cell["test"]
    if test == CORPUS_TEST:
        m = corpus(env)
    elif test == "calibration_star":
        m = calibration_star(env)
    elif test in HYBRID:
        m = hybrid(test)
    else:
        m = wan_scenario(test, env)
    m.stack = "webrtc" if knob(env, "RTC", "off") != "off" else "tcp"
    m.hostile = knob(env, "HOSTILE", "off")
    if knob(env, "STREAM_SECS"):
        m.stream = float(knob(env, "STREAM_SECS"))
    if knob(env, "VIEWER_UP_MBIT"):
        ups = [float(x) for x in knob(env, "VIEWER_UP_MBIT").split(",")]
        seeds = {w.seed for w in m.swarms}
        relays = [h for h in range(len(m.hosts)) if in_swarms(m, h) and h not in seeds]
        for h, up in zip(relays, itertools.cycle(ups)):
            m.hosts[h].up = up
    for hosts, steps in schedules(knob(env, "UP_SCALE")):
        for h in host_set(m, hosts):
            m.hosts[h].steps = [(at, f * m.hosts[h].up) for at, f in steps]
    for hosts, uploads in schedules(knob(env, "COMPETE")):
        for h in host_set(m, hosts):
            m.hosts[h].compete += [(at, at + d) for at, d in uploads]
    kind = knob(env, "FRAMING")
    for h in m.hosts:
        h.frame = framing(h, kind)
    return m


# --- the margin --------------------------------------------------------------------


def rounded(x):
    """x rounded half away from zero, as Rust's f64::round."""
    return math.floor(x + 0.5)


def mix_counts(n, eligible):
    """{count: chance} of the mix's hostile viewers among `n`, at most
    `eligible`: round(n share), the share uniform in MIX_SHARE."""
    lo, hi = n * MIX_SHARE[0], n * MIX_SHARE[1]
    out = {}
    for k in range(rounded(lo), rounded(hi) + 1):
        width = min(hi, k + 0.5) - max(lo, k - 0.5)
        if width > 0:
            out[min(k, eligible)] = out.get(min(k, eligible), 0.0) + width / (hi - lo)
    return out


def weights(m):
    """Each host's chance of serving and of being owed the stream, by the
    cell's hostile setting (the module's docs)."""
    serve, owed = [1.0] * len(m.hosts), [1.0] * len(m.hosts)
    vs = m.swarms[0].viewers
    n = len(vs)
    if m.hostile in ("off", None):
        return serve, owed
    if m.hostile == "mix":
        eligible = [v for v in vs if not m.hosts[v].keep_honest]
        p = sum(k * c for k, c in mix_counts(n, len(eligible)).items()) / len(eligible)
        for v in eligible:
            serve[v] = owed[v] = 1 - p
        return serve, owed
    # Scenario::hostile: round(n share) of each kind, spread evenly over the
    # viewers' order, the kinds interleaved.
    kinds = [(k, float(s)) for part in m.hostile.split(",") for k, _, s in [part.partition(":")]]
    counts = [min(rounded(n * s), n) for _, s in kinds]
    total = min(sum(counts), n)
    taken = [0] * len(kinds)
    for j in range(total):
        k = min((k for k in range(len(kinds)) if taken[k] < counts[k]),
                key=lambda k: (-((j + 1) * counts[k] - taken[k] * total), k))
        v = vs[int((j + 0.5) * n / total)]
        serve[v], owed[v] = (1.0 if SERVES[kinds[k][0]] else 0.0), 0.0
        taken[k] += 1
    return serve, owed


def cut_share(m, serve, owed):
    """The share of the cell's hostile draws in which hosts that serve
    nothing stand between an honest viewer of the first swarm and its seed
    in a fixed topology: the mix's draws enumerated, a fixed setting's one."""
    seed, vs = m.swarms[0].seed, m.swarms[0].viewers
    if m.links is None or all(seed in m.links[v] for v in vs):
        return 0.0

    def cut(hostile, silent):
        home = reach(m.links, seed, silent)
        return any(v not in home for v in vs if v not in hostile)

    if m.hostile != "mix":
        return float(cut({v for v in vs if not owed[v]}, {v for v in vs if not serve[v]}))
    eligible = [v for v in vs if not m.hosts[v].keep_honest]
    share = 0.0
    for k, chance in mix_counts(len(vs), len(eligible)).items():
        draws = [cut(set(h), set(h)) for h in itertools.combinations(eligible, k)]
        share += chance * sum(draws) / len(draws)
    return share


def constraints(m, t, serve, owed, w, relays):
    """{name: (supply, demand)} at `t`: the first swarm's stream factor k is
    feasible at t when k demand <= supply for each (the module's docs).
    `relays` holds the parts of a fixed topology behind each host but the
    seed, {host: parts}, and the seed's, each part a copy to take."""
    up = [h.upload(t) if h.arrive <= t else 0.0 for h in m.hosts]
    here = lambda h: m.hosts[h].arrive <= t  # noqa: E731
    sw = m.swarms
    exists = [serve[s.seed] for s in sw]
    copy = [exists[j] * sw[j].rate * w for j in range(len(sw))]
    owed_of = [exists[j] * sum(owed[v] for v in s.viewers if here(v)) * s.rate * w for j, s in enumerate(sw)]
    members = [{s.seed, *s.viewers} for s in sw]

    def hall(S, scale):
        """Supply and the first swarm's demand of swarm set S (the others
        at `scale` of theirs)."""
        hosts = set().union(*(members[j] for j in S))
        supply = sum(serve[h] * up[h] for h in hosts)
        others = sum(max(0.0, owed_of[j] - copy[j]) for j in S if j) + sum(
            copy[j] for j in range(1, len(sw)) if sw[j].seed in hosts)
        return supply - scale * others, (owed_of[0] if 0 in S else 0.0)

    # The other swarms' share of their demand, with the first taking none.
    scale = 1.0
    rest = range(1, len(sw))
    for r in range(1, len(sw)):
        for S in itertools.combinations(rest, r):
            supply, _ = hall(S, 0.0)
            need = sum(max(0.0, owed_of[j] - copy[j]) for j in S) + sum(
                copy[j] for j in rest if sw[j].seed in set().union(*(members[i] for i in S)))
            if need > 0:
                scale = min(scale, max(0.0, supply / need))
    for s in {sw[j].seed for j in rest}:
        need = sum(copy[j] for j in rest if sw[j].seed == s)
        if need > 0:
            scale = min(scale, up[s] * serve[s] / need)

    out = {}
    own = sum(copy[j] for j in rest if sw[j].seed == sw[0].seed)
    out["seed copy"] = (up[sw[0].seed] - scale * own, relays.get(sw[0].seed, 1) * copy[0])
    for h, n in relays.items():
        if h != sw[0].seed and n:
            out[f"relay copy of host {h}"] = (up[h], n * copy[0])
    for r in range(0, len(sw)):
        for S in itertools.combinations(rest, r):
            name = "swarm" if not S else "swarms " + "+".join(map(str, (0, *S)))
            out[name] = hall((0, *S), scale)
    for v in sw[0].viewers:
        if owed[v] > 0 and here(v):
            other = sum(sw[j].rate * w for j in rest if v in sw[j].viewers)
            out[f"downlink of host {v}"] = (m.hosts[v].down - scale * other, sw[0].rate * w)
            out[f"uplink of host {v}"] = (math.inf if up[v] > 0 else 0.0, 1.0)
    return out


def area(segs, k, a, b):
    """The integral over [a, b] of field `k` of `segs` [(t0, t1, supply,
    demand)]."""
    total = 0.0
    for seg in segs:
        lo, hi = max(a, seg[0]), min(b, seg[1])
        if hi > lo:
            total += seg[k] * (hi - lo)
    return total


def windowed(segs, buffer):
    """The largest factor k of a demand that `segs` [(t0, t1, supply,
    demand)], piecewise constant from 0 with the last running on, can carry
    within `buffer` s: data made at x must arrive by x + buffer, so for
    every s < t, k times the demand of [s, t - buffer] must fit the supply
    of [s, t] (a fluid queue fed at k demand and served at supply, all
    caught up at s). The ratio is least at a segment's start s and at a
    segment's start or one plus `buffer` t, or as t runs on, at the last
    segment's own ratio. (k, (s, t))."""
    t0, _, b, a = segs[-1]
    best = (b / a if a > 0 else math.inf, (t0, math.inf))
    starts = sorted({seg[0] for seg in segs})
    for s in starts:
        for t in sorted({x for p in starts for x in (p, p + buffer)}):
            if t <= s + buffer:
                continue
            den = area(segs, 3, s, t - buffer)
            if den > 0 and area(segs, 2, s, t) / den < best[0]:
                best = (area(segs, 2, s, t) / den, (s, t))
    return max(0.0, best[0]), best[1]


def margin(cell):
    """Cell `cell`'s Margin (the module's docs)."""
    m = model(cell)
    w = WIRE_PER_USEFUL[m.stack]
    serve, owed = weights(m)
    cut = cut_share(m, serve, owed)
    if cut > CUT_SHARE:
        return Margin(0.0, "hosts that serve nothing cut honest viewers off", None, cut)
    seed = m.swarms[0].seed
    relays = {h: parts(m.links, h, seed) for h in m.links} if m.links else {}
    times = {0.0}
    for h in m.hosts:
        times |= {at for at, _ in h.steps} | {x for c in h.compete for x in c} | {h.arrive}
    times = sorted(t for t in times if 0 <= t < m.stream)
    spans = list(zip(times, times[1:] + [math.inf]))
    at = [constraints(m, t0, serve, owed, w, relays) for t0, _ in spans]
    best = Margin(math.inf, None, None, cut)
    for name in dict.fromkeys(k for c in at for k in c):
        segs = [(t0, t1, *c.get(name, (0.0, 0.0))) for (t0, t1), c in zip(spans, at)]
        value, span = windowed(segs, BUFFER_S)
        if value < best.value:
            best = Margin(value, name, span, cut)
    return best


def margins(cells):
    """{name: Margin} of `cells`."""
    return {c["name"]: margin(c) for c in cells}


def infeasible(cells):
    """The names of `cells` whose margin is under THRESHOLD, in order."""
    return tuple(c["name"] for c in cells if margin(c).infeasible)
