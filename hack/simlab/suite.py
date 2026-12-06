# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""suite.py's tiers, cells, metrics, local runs and farm matrices
(hack/sim-suite/suite.py's module docs say what each is for).

  TIERS          {tier: [cell]}, a cell {name, sim, test, env, mem_gib,
                 why, seeds}
  cells(tier, only=None, env=())
                 a tier's cells, `only` the ones named, each with --env's
                 settings (`env`, KEY=VALUE) set
  METRICS        [(name, its value as SQL, better, kind, tie band)], and
                 GUARDRAILS, HOST_METRICS, SHOWN and GUARD_RATIO: what the
                 catalog's scoring macros score (catalog.scoring_sql), as
                 crates/strims-wan/metrics.toml declares them
                 (simlab.semantic)
  base_binary(sha, sim, rebuild), tree_binary(sim, base)
                 a sim's test binary at a commit and in the working tree,
                 built once (target/sim-suite/bin/LABEL), beside the
                 record of what it was built from (provenance); a base
                 builds in the checkout's one base worktree, one build at
                 a time (target/sim-suite/build.lock), whatever the
                 invocations' `work`
  run_cells(cells, runs, slots, mem_gib, work=None, held_use=False)
      -> (sides, failures)
                 local runs of each cell at each binary's seeds, under its
                 settings and the binary's alone (never the environment's
                 STRIMS_SIM_*), their tables folded into the cache, each
                 with its binary's commit, sha256 and dirty flag, and
                 indexed: each label's side, {(cell, seed): (k, src)};
                 `work` keeps the kept rows, the invocation's store and
                 the runs' outputs (WORK by default)
  index_catalog(held_use=False)
                 the catalog indexed, the runs the verdict failed on said
                 on stderr; with `held_use` (a held use's private catalog,
                 the controller bench's, as run_cells and farm_jobs take
                 it) their count alone
  farm_rows(name, cells, knob) -> {arm: side}
                 a farm run's sides by arm, its tables pulled and indexed
  arm_rows(run, cells, arm, index, knob) -> side
                 one arm's side of a farm run, with or without its index
  write_matrices(cells, seeds, arms=None, sets=None, ref="HEAD", knob=None,
                 env=(), question=None, against=None, no_off=False,
                 work=None, place=True)
                 -> Matrices
                 a farm run's matrices (target/sim-suite/farm/, or
                 `work`'s farm/) and its index, as `suite.py farm
                 --no-run` writes them; without `place` the index isn't
                 kept in farm-runs/. `arms` is {name: ref}, an arm with
                 settings of its own {name: {"ref": ref, "env": {KEY:
                 VALUE}}}, which the index keeps as `arm_env` beside
                 `arms` ({name: sha})

Its state is the checkout's target/sim-suite (WORK: binaries, kept rows,
an invocation's store, matrices) and the main checkout's (farm_root():
the farm's state and the farm runs' indexes). stdlib alone: the store and
the catalog are simdb.py's and catalog.py's (simdb(), catalog()), and an
invocation's store folds and exports in the duckdb module where it
imports (simlab.store.installed: under the engine), else in the CLI.
"""

import collections
import concurrent.futures as cf
import dataclasses
import fcntl
import hashlib
import importlib.util
import itertools
import json
import math
import os
import re
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

import simlab
from simlab import semantic, store

ROOT = Path(__file__).resolve().parents[2]
WORK = ROOT / "target" / "sim-suite"
CARGO = WORK / "cargo"
# Cargo takes a unit as fresh while its sources are older than its last
# build, and a base's checkout rewrites only the files that differ from the
# last base's: had the working tree built in between, a base would take its
# units for every file it shares with the last base. The tree builds apart.
TREE_CARGO = WORK / "cargo-tree"
GiB = 1 << 30


SIM = "strims-sim"
# The test binaries: (package, test target, the package's directory).
BINARIES = {
    SIM: ("strims-sim", "scenarios", "crates/strims-sim"),
}

SS_BASE = {"STRIMS_SIM_JOB": "1", "STRIMS_SIM_TCP": "1", "STRIMS_SIM_SERIES": "1"}
SS_STAR = {**SS_BASE, "STRIMS_SIM_CAL_MESH": "full", "STRIMS_SIM_CHUNK": "4096", "STRIMS_SIM_MUNRO": "32768"}


def cable(viewers, mibit, **env):
    """wan_cable_seed's env: `viewers` residential viewers in North America
    and Europe of a cable seed in Chicago, a stream of `mibit` Mibit/s in 16
    Hybrid streams from the adaptive seed, 4 KiB chunks and 32 KiB munros,
    each viewer drawing 6 links and the seed 32; its stream a minute unless
    `env` sets STRIMS_SIM_STREAM_SECS."""
    return {**SS_BASE, "STRIMS_SIM_VIEWERS": str(viewers), "STRIMS_SIM_MBIT": str(mibit),
            "STRIMS_SIM_SEED_ACCESS": "cable", **env}


def cable_gib(viewers):
    """A wan_cable_seed cell's memory budget, in GiB: 0.3 GiB and 5 MiB a
    viewer, rounded up. Its peak is about 0.2 GiB and 4.6 MiB a viewer at
    a 10 s stream and grows with the stream: 2.2 GiB for 500 viewers at
    10 s, 2.6 GiB at 45 s; 4.7 GiB for 1000 at 10 s, 5.2 GiB at 30 s."""
    return math.ceil(0.3 + 5 * viewers / 1024)


def cell(name, sim, test, env, mem_gib, why, seeds=None):
    """A cell: `seeds` overrides the tier's seed count (cheap cells take
    more, for tighter intervals)."""
    return {"name": name, "sim": sim, "test": test, "env": env, "mem_gib": mem_gib, "why": why, "seeds": seeds}


CHEAP = 12
# Cells whose seeds split between healthy runs and collapsed ones: at 4
# seeds only a huge effect shows.
TIPPING = 8

# The knob that takes a race's flags and a farm run's sets.
DEFAULT_KNOB = "STRIMS_SIM_EXP"

# Each sim's audience knobs (see the module docs): when the viewers arrive,
# and who leaves for good.
ARRIVALS = {SIM: "STRIMS_SIM_ARRIVALS"}
DEPART = {SIM: "STRIMS_SIM_DEPART"}
# Each sim's knobs that schedule something at a time from the stream's
# start which its run must reach, or the sim refuses the setting (strims-sim's
# Scenario::in_run): uplink steps and competing uploads. A farm canary's
# short run moves their times inside it (canary_overrides).
TIMED = {SIM: ("STRIMS_SIM_UP_SCALE", "STRIMS_SIM_COMPETE")}
# The cells whose viewers trickle in (the audience default), by sim and
# name, and how: every scripted event of theirs comes after the last
# arrival and its grace. The rest keep every viewer at the start: the
# collapse reproducers (lock-in, star-31-5, the halvings, thin, the slow
# viewer), the fixed-fault cells (seed-starved, latency-step,
# seed-restart, viewer-churn, capped-seed, the capped hybrid), the cable
# seed's churn and its 1000 viewers (all of them there for the whole run:
# memory and depth at their most). The uplink step's arrivals come at a
# second each, done well before it, as its stream's first third would not
# be.
TRICKLE = {
    **{(SIM, n): "trickle" for n in ("star-15", "residential-uncapped", "residential-varying", "two-streams",
                                      "mobile-uncapped")},
    **{(SIM, f"star-{v}-{m}"): "trickle" for v in (3, 7, 15, 31) for m in (5, 10, 20) if (v, m) != (31, 5)},
    **{(SIM, n): "trickle" for n in ("mesh6-31-10", "mesh6-15-5", "jitter-15-10", "limited-15-10",
                                      "wan-residential-seed-adaptive", "wan-super-peer-adaptive",
                                      "wan-residential-seed", "wan-super-peer", "wan-global-audience",
                                      "wan-mobile-viewers", "wan-residential-two-streams",
                                      "wan-residential-seed-varying", "wan-super-peer-varying")},
    (SIM, "wan-residential-seed-step"): "trickle:1",
    **{(SIM, n): "trickle" for n in ("cable-100-4", "cable-200-4", "cable-100-6", "cable-50-6-grabbers", "cable-50-6",
                                      "cable-500-2")},
}


def audience(c, arrivals=None, depart=None, **env):
    """Cell `c` with its viewers arriving by `arrivals` (TRICKLE's by
    default; "t0" drops the knob) and `depart` leaving."""
    env = {**c["env"], **env}
    arrivals = arrivals or TRICKLE.get((c["sim"], c["name"]))
    if arrivals == "t0":
        env.pop(ARRIVALS[c["sim"]], None)
    elif arrivals:
        env[ARRIVALS[c["sim"]]] = arrivals
    if depart:
        env[DEPART[c["sim"]]] = depart
    return {**c, "env": env}


# The audience cells' profiles (see the module docs): a scheduled event's
# burst (a fifth of the viewers trickling in over its first 20 s, the rest
# within 10 s from there), its end (60 % of those there by 40 s leaving
# within 10 s, gracefully or abruptly), and both, the end 30 s after the
# burst, each with the stream it needs to run on past them.
EVENT = "event:20:20:10"
END = "60:40:10"
EVENT_END = "60:60:10"


def audience_cells(c, secs_key, name=None, why=None):
    """The audience cells of `c` (its name, or `name`): the event, the end
    gracefully and abruptly, and both, at the tier's seeds. `secs_key` is
    the knob for its stream's length."""
    name = name or c["name"]
    why = why or c["why"]
    out = []
    for suffix, arrivals, depart, secs, what in (
            ("event", EVENT, None, "60", "a scheduled event's burst into a warm fifth"),
            ("end", "trickle", END, "90", "60 % leaving within 10 s from 40 s in"),
            ("end-abrupt", "trickle", f"{END}:abrupt", "90", "60 % going silent within 10 s from 40 s in"),
            ("combined", EVENT, EVENT_END, "90", "an event's burst at 20 s, then 60 % leaving within 10 s from 60 s")):
        x = audience(c, arrivals, depart, **{secs_key: secs})
        out.append({**x, "name": f"{name}-{suffix}", "why": f"{why}: {what}", "seeds": None})
    return out


def robust_tier():
    """The real stack across shapes, for a change that must hold in
    general: stars of 3 to 31 viewers behind 5 to 20 Mbit/s seeds, steady
    and with the seed's uplink halved, sparse meshes, jitter, rate limits,
    small relay uplinks, and every WAN, step, starvation, churn and restart
    case of strims-sim's Hybrid streams, their viewers trickling in where
    TRICKLE says; then the audience cells (`audience_cells`) of a star of
    15 behind a 10 Mbit/s seed (a full mesh, which no departure can
    strand), a residential seed's event and the thin relays' shape
    trickling in (thin-15-10 itself reproduces a collapse)."""
    cells = robust_t0()
    by = {c["name"]: c for c in cells}
    star = by["star-15-10"]
    thin = audience(by["thin-15-10"], "trickle")
    out = [audience(c) for c in cells]
    out.append({**thin, "name": "thin-15-10-trickle", "why": f"{thin['why']}, trickling in"})
    out += audience_cells(star, "STRIMS_SIM_CAL_SECS")
    wan = by["wan-residential-seed"]
    out.append({**audience(wan, EVENT), "name": "wan-residential-seed-event",
                "why": f"{wan['why']}: a scheduled event's burst into a warm fifth"})
    return out


def robust_t0():
    """robust_tier's cells as they are with every viewer at the start."""
    star = lambda v, m, **env: {**SS_STAR, "STRIMS_SIM_CAL_VIEWERS": str(v), "STRIMS_SIM_CAL_SEED_UP_MBIT": str(m),
                                "STRIMS_SIM_CAL_SECS": "60", **env}
    cells = [cell(f"star-{v}-{m}", SIM, "calibration_star", star(v, m), 1, f"{v} viewers, a {m} Mbit/s seed")
             for v in (3, 7, 15, 31) for m in (5, 10, 20)]
    cells += [cell(f"halve-{v}-{m}", SIM, "calibration_star",
                   star(v, m, STRIMS_SIM_CAL_SECS="70", STRIMS_SIM_CAL_SEED_UP_SCALE="30:0.5"), 1,
                   f"{v} viewers, a {m} Mbit/s seed halved at 30 s")
              for v in (7, 15, 31) for m in (10, 20)]
    cells += [
        cell("mesh6-31-10", SIM, "calibration_star", star(31, 10, STRIMS_SIM_CAL_MESH="mesh6"), 1,
             "31 viewers in a 6-link mesh, a 10 Mbit/s seed"),
        cell("mesh6-15-5", SIM, "calibration_star", star(15, 5, STRIMS_SIM_CAL_MESH="mesh6"), 1,
             "15 viewers in a 6-link mesh, a 5 Mbit/s seed"),
        cell("jitter-15-10", SIM, "calibration_star", star(15, 10, STRIMS_SIM_CAL_JITTER="1"), 1,
             "15 viewers on jittery cable, a 10 Mbit/s seed"),
        cell("limited-15-10", SIM, "calibration_star", star(15, 10, STRIMS_SIM_CAL_RATE_LIMIT_PCT="80"), 1,
             "15 viewers, every node rate limited to 80 % of its uplink"),
        cell("thin-15-10", SIM, "calibration_star", star(15, 10, STRIMS_SIM_CAL_VIEWER_UP_MBIT="3"), 1,
             "15 viewers with 3 Mbit/s uplinks, a 10 Mbit/s seed"),
    ]
    cells += [cell(t.replace("_adaptive_uncapped", "").replace("_hybrid", "").replace("_", "-"), SIM, t, SS_BASE, 1, t)
              for t in ("wan_residential_seed_adaptive", "wan_super_peer_adaptive",
                        "wan_residential_seed_adaptive_uncapped", "wan_super_peer_adaptive_uncapped",
                        "wan_global_audience_adaptive_uncapped", "wan_mobile_viewers_adaptive_uncapped",
                        "wan_residential_two_streams_adaptive_uncapped", "wan_slow_viewer_adaptive_uncapped",
                        "wan_residential_seed_adaptive_uncapped_varying",
                        "wan_super_peer_adaptive_uncapped_varying", "wan_residential_seed_adaptive_uncapped_step",
                        "latency_step_hybrid", "capped_seed_hybrid", "seed_starved_hybrid", "viewer_churn_hybrid",
                        "seed_restart_hybrid")]
    return cells


# A browser audience for STRIMS_SIM_RTC: three hosts in four on Chromium's
# SCTP (Chrome, Edge and Safari run libwebrtc's dcSCTP), one on Firefox's
# usrsctp, so swarms have links between the stacks.
BROWSERS = "chromium,chromium,chromium,firefox"


def browsers_tier():
    """Robust's cells that run the window model (the stars and the uncapped
    WAN cases; the others run no data channel model), every host a browser
    (BROWSERS)."""
    return [{**c, "env": {**c["env"], "STRIMS_SIM_RTC": BROWSERS}, "why": f"{c['why']}, as browsers"}
            for c in TIERS["robust"] if c["test"] == "calibration_star" or "uncapped" in c["test"]]


# The net tier's cells, robust's names: as browsers, and these over TCP.
NET_RTC = ["star-7-5", "star-15-10", "star-15-20", "star-31-10", "star-31-20", "halve-15-10", "halve-31-20",
           "jitter-15-10", "thin-15-10", "wan-residential-seed", "wan-global-audience", "wan-mobile-viewers",
           "wan-residential-two-streams", "wan-slow-viewer", "wan-super-peer-varying", "wan-residential-seed-step",
           "star-15-10-event", "star-15-10-end", "star-15-10-end-abrupt", "star-15-10-combined"]
NET_TCP = ["star-15-10", "star-31-10", "thin-15-10", "wan-global-audience", "wan-residential-two-streams"]


def net_tier():
    """Organic networks (STRIMS_SIM_DISCOVERY): every host keeps only its
    link to the signalling relay and finds the others through transfer
    discovery, then links by peer exchange; robust's window-model stars and
    uncapped WAN cases across the conditions, as browsers (BROWSERS) and,
    some, over TCP; and a residential seed's event ending, gracefully and
    abruptly, where discovery replaces the neighbours that left (a static
    mesh would strand the viewers whose every link left)."""
    robust = {c["name"]: c for c in TIERS["robust"]}
    org = {"STRIMS_SIM_DISCOVERY": "1"}
    cells = [{**robust[n], "name": f"org-{n}", "env": {**robust[n]["env"], **org, "STRIMS_SIM_RTC": BROWSERS},
              "why": f"{robust[n]['why']}, as browsers, organic"} for n in NET_RTC]
    cells += [{**robust[n], "name": f"org-{n}-tcp", "env": {**robust[n]["env"], **org},
               "why": f"{robust[n]['why']}, organic"} for n in NET_TCP]
    wan = robust["wan-residential-seed"]
    ends = audience_cells(wan, "STRIMS_SIM_STREAM_SECS", "org-wan-residential-seed",
                          f"{wan['why']}, as browsers, organic")
    cells += [{**c, "env": {**c["env"], **org, "STRIMS_SIM_RTC": BROWSERS}} for c in ends
              if c["name"].endswith(("-end", "-end-abrupt"))]
    return cells


# The net-hostile tier's cells (net's names) and hostile kinds.
NET_HOSTILE = ["org-star-15-20", "org-star-31-10", "org-thin-15-10", "org-wan-residential-seed",
               "org-wan-global-audience"]


# The hostile kinds of strims-sim's hostile.rs that both hostile tiers run,
# in order; recip-hostile adds the pool's own, whitewashers and hogs.
HOSTILE_KINDS = ("free-rider", "liar", "grabber", "withholder", "colluder", "free-rider+echo", "liar+echo")


def kind_cell(c, kind, why=""):
    """Cell `c` with a fifth of its viewers hostile of `kind`
    (STRIMS_SIM_HOSTILE), named for the kind (`+` as `-`)."""
    base, _, mod = kind.partition("+")
    hosts = f"{base}s" + (f"+{mod}" if mod else "")
    return {**c, "name": f"{c['name']}-{kind.replace('+', '-')}",
            "env": {**c["env"], "STRIMS_SIM_HOSTILE": f"{kind}:0.2"}, "why": f"{c['why']}, a fifth {hosts}{why}"}


def net_hostile_tier():
    """The net tier's browser cells with a fifth of the viewers hostile
    (STRIMS_SIM_HOSTILE), each kind of HOSTILE_KINDS in turn: free riders,
    liars, grabbers, withholders, colluders, and free riders and liars
    greedy with their path probes' echoes. The row splits the honest
    viewers' lag and delivery from the hostile ones'."""
    net = {c["name"]: c for c in TIERS["net"]}
    return [kind_cell(net[n], k) for k in HOSTILE_KINDS for n in NET_HOSTILE]


# The streams the sign tiers run (strims_wan::live's encoders): audio alone
# at 128 kbit/s, then audio and video, CBR and VBR, to 6 Mbit/s.
SIGN_MEDIA = ["128c", "512c", "1500c", "1500v", "3000c", "6000c", "6000v"]
SIGN_CONFIRM_MEDIA = ["128c", "512c", "1500v", "3000c", "6000c"]
# The sign tier's VBR streams at other keyframe ratios and scene spreads.
SIGN_SENS_MEDIA = ["1500v:k3", "1500v:k12", "1500v:s0.35", "1500v:s1.2", "6000v:k12", "6000v:s1.2"]


def media_cells(cells, media, knob="STRIMS_SIM_MEDIA"):
    """Each of `cells` at each stream of `media`, set by `knob`."""
    return [cell(f"{c['name']}@{m}", c["sim"], c["test"], {**c["env"], knob: m}, c["mem_gib"],
                 f"{c['why']}, streaming {m}") for c in cells for m in media]


# The sign tiers' cells, robust's names: stars behind 10 and 20 Mbit/s
# seeds, a halving, a sparse mesh, residential and super-peer seeds on
# steady and varying uplinks, mobile viewers, a starved seed and viewers
# that crash.
SIGN_SIM = ["star-15-20", "star-15-10", "halve-15-20", "mesh6-31-10", "wan-residential-seed",
            "wan-residential-seed-varying", "wan-super-peer-varying", "wan-mobile-viewers", "seed-starved",
            "viewer-churn"]


def sign_cells(media):
    """SIGN_SIM's cells, each at each stream of `media`."""
    robust = {c["name"]: c for c in TIERS["robust"]}
    return media_cells([robust[n] for n in SIGN_SIM], media)


def sign_tier():
    """How a live stream signs early, for a screen of sign policies (the
    knob STRIMS_SIM_SIGN): SIGN_SIM's cells at each stream of SIGN_MEDIA."""
    return sign_cells(SIGN_MEDIA)


def sign_confirm_tier():
    """The sign tier's cells at SIGN_CONFIRM_MEDIA's streams, to confirm a
    screen's policies."""
    return sign_cells(SIGN_CONFIRM_MEDIA)


def sign_sens_tier():
    """The sign tier's cells at SIGN_SENS_MEDIA's streams: how much a
    policy's standing turns on the encoder model."""
    return sign_cells(SIGN_SENS_MEDIA)


TIERS = {
    "smoke": [
        cell("star-15", SIM, "calibration_star", {**SS_STAR, "STRIMS_SIM_CAL_VIEWERS": "15",
             "STRIMS_SIM_CAL_SEED_UP_MBIT": "10", "STRIMS_SIM_CAL_SECS": "20"}, 1, "the real stack runs", 1),
        cell("capped-hybrid", SIM, "capped_seed_hybrid", SS_BASE, 1, "pull behind a capped seed", 1),
        cell("cable-50-2", SIM, "wan_cable_seed", cable(50, 2, STRIMS_SIM_STREAM_SECS="10"), cable_gib(50),
             "a sized audience runs", 1),
    ],
    "peers": [
        cell("lock-in", SIM, "calibration_star", {**SS_STAR, "STRIMS_SIM_CAL_VIEWERS": "31",
             "STRIMS_SIM_CAL_SEED_UP_MBIT": "5", "STRIMS_SIM_CAL_SECS": "60"}, 1,
             "real stack: 31 viewers behind a 5 Mbit/s seed, the pull lock-in"),
        cell("star-15", SIM, "calibration_star", {**SS_STAR, "STRIMS_SIM_CAL_VIEWERS": "15",
             "STRIMS_SIM_CAL_SEED_UP_MBIT": "10", "STRIMS_SIM_CAL_SECS": "60"}, 1, "real stack: a healthy star", CHEAP),
        cell("slow-viewer", SIM, "wan_slow_viewer_adaptive_uncapped", SS_BASE, 1, "a viewer whose link blocks", CHEAP),
        cell("residential-uncapped", SIM, "wan_residential_seed_adaptive_uncapped", SS_BASE, 1,
             "a residential seed that doesn't know its uplink", CHEAP),
        cell("residential-varying", SIM, "wan_residential_seed_adaptive_uncapped_varying", SS_BASE, 1,
             "the same seed's uplink varying: every viewer gets every frame", CHEAP),
        cell("two-streams", SIM, "wan_residential_two_streams_adaptive_uncapped", SS_BASE, 1,
             "two streams from one residential seed share every uplink", CHEAP),
        cell("mobile-uncapped", SIM, "wan_mobile_viewers_adaptive_uncapped", SS_BASE, 1, "mobile viewers", CHEAP),
        cell("capped-hybrid", SIM, "capped_seed_hybrid", SS_BASE, 1, "pull behind a capped seed", CHEAP),
        cell("starved-hybrid", SIM, "seed_starved_hybrid", SS_BASE, 1, "a seed starved for a while", CHEAP),
        cell("viewer-churn", SIM, "viewer_churn_hybrid", SS_BASE, 1, "real stack: viewers crash and restart",
             CHEAP),
        cell("cable-100-4", SIM, "wan_cable_seed", cable(100, 4), cable_gib(100),
             "100 viewers of a cable seed at 4 Mibit/s in a sparse random graph"),
    ],
    # The cable seed's swarms at scale. A stream runs 45 s where its viewers
    # trickle in (all of them in its first 15 s, so the last one's join is
    # done 10 s before its end) and 30 s where they start with the seed;
    # churn's runs the scenario's minute, the churn from 20 s in.
    "scale": [
        cell("cable-200-4", SIM, "wan_cable_seed", cable(200, 4, STRIMS_SIM_STREAM_SECS="45"), cable_gib(200),
             "200 viewers at 4 Mibit/s: depth, under five copies from the seed's 20 Mbit/s", TIPPING),
        cell("cable-100-6", SIM, "wan_cable_seed", cable(100, 6, STRIMS_SIM_STREAM_SECS="45"), cable_gib(100),
             "100 viewers at 6 Mibit/s, three copies from the seed's 20 Mbit/s: overload", TIPPING),
        cell("cable-100-4-churn", SIM, "wan_cable_seed", cable(100, 4, STRIMS_SIM_CHURN="120:5"), cable_gib(100),
             "100 viewers at 4 Mibit/s, two a second leaving in turn and back 5 s on: trees repair or tip",
             TIPPING),
        cell("cable-50-6-grabbers", SIM, "wan_cable_seed",
             cable(50, 6, STRIMS_SIM_STREAM_SECS="45", STRIMS_SIM_HOSTILE="grabber:0.2"), cable_gib(50),
             "50 viewers at 6 Mibit/s, a fifth grabbers: answer backlogs, memory"),
        cell("cable-50-6", SIM, "wan_cable_seed", cable(50, 6, STRIMS_SIM_STREAM_SECS="45", STRIMS_SIM_HOSTILE="off"),
             cable_gib(50), "the grabbers' swarm with honest viewers only"),
        cell("cable-500-2", SIM, "wan_cable_seed", cable(500, 2, STRIMS_SIM_STREAM_SECS="45"), cable_gib(500),
             "500 viewers at 2 Mibit/s: depth, fan-out, relay use at scale"),
        cell("cable-1000-2", SIM, "wan_cable_seed", cable(1000, 2, STRIMS_SIM_STREAM_SECS="30"), cable_gib(1000),
             "1000 viewers at 2 Mibit/s, all there from the start: memory and depth"),
    ],
    "robust": robust_t0(),
}


def peers_audience(peers):
    """The peers tier's audience cells (`audience_cells`): the real stack's
    healthy star's, and the cable seed's 100 viewers' event (`peers`: the
    tier's cells). The cable seed's sparse graph keeps no departures: with
    60 % leaving, about one run in ten would strand a viewer whose every
    link left, which a full mesh can't."""
    by = {c["name"]: c for c in peers}
    event = [c for c in audience_cells(by["cable-100-4"], "STRIMS_SIM_STREAM_SECS") if c["name"].endswith("-event")]
    return audience_cells(by["star-15"], "STRIMS_SIM_CAL_SECS") + event


# Today's cells that the audience default moves, as an explicit stress test
# under their names, then the default and the audience cells.
TIERS["startup"] = [c for t in ("peers", "robust") for c in TIERS[t] if (c["sim"], c["name"]) in TRICKLE]
TIERS["peers"] = [audience(c) for c in TIERS["peers"]] + peers_audience(TIERS["peers"])
TIERS["scale"] = [audience(c) for c in TIERS["scale"]]
TIERS["robust"] = robust_tier()

# The measuring tiers' viewers include defectors by default: the dishonest
# mix (STRIMS_SIM_HOSTILE=mix, a run's draw of 10-20 % of the first swarm's
# viewers as free riders and liars), so a change is judged with them there.
# A cell that names its own hostile setting keeps it, `off` keeping it
# honest; the tiers built from these cells (browsers, net, sign, measure)
# inherit it.
MIX_TIERS = ("startup", "peers", "scale", "robust")


def with_mix(c):
    """Cell `c` with the dishonest mix, unless it names its own."""
    if c["sim"] != SIM or "STRIMS_SIM_HOSTILE" in c["env"]:
        return c
    return {**c, "env": {**c["env"], "STRIMS_SIM_HOSTILE": "mix"}}


for _t in MIX_TIERS:
    TIERS[_t] = [with_mix(c) for c in TIERS[_t]]


def recip_tier():
    """Organic browsers whose uplinks differ, for where strong ones sit
    (reciprocal topology): the super-peer cells, a residential crowd of 31
    and of 63, and the stars and WAN cells the pool touches most; the
    crowds trickle in, as organic cells do."""
    net = {c["name"]: c for c in TIERS["net"]}
    cells = [net[n] for n in ("org-wan-super-peer-varying", "org-star-31-10", "org-thin-15-10",
                              "org-wan-global-audience")]
    org = {"STRIMS_SIM_DISCOVERY": "1", "STRIMS_SIM_RTC": BROWSERS, "STRIMS_SIM_ARRIVALS": "trickle"}
    for test, name, crowd in (("wan_residential_crowd_adaptive_uncapped", "org-crowd-31", "31"),
                              ("wan_residential_crowd_adaptive_uncapped", "org-crowd-63", "63"),
                              ("wan_super_peer_crowd_adaptive_uncapped_varying", "org-super-peer-crowd-31", "31")):
        cells.append(cell(name, SIM, test, {**SS_BASE, **org, "STRIMS_SIM_CROWD": crowd}, 2,
                          f"{crowd} residential viewers, as browsers, organic"))
    return cells


# The honest pools of recip-hostile's hog cell (STRIMS_SIM_EXP): budgets by
# role, with trials, the pool PLAN.md's network construction would port.
HOG_POOL = "pool-role,pool-trial"


def recip_hostile_tier():
    """The residential crowd of 31 with a fifth of its viewers each kind of
    defector (free riders, liars, whitewashers, hogs, then the rest of
    HOSTILE_KINDS), and with viewers leaving and rejoining (churn: every
    viewer there from the start, as churn's cells keep them). Hogs link
    every host they find, which crowds honest viewers out only where their
    budgets are bounded: the hogs' cell gives honest pools `pool-role`
    with trials (HOG_POOL)."""
    crowd = next(c for c in TIERS["recip"] if c["name"] == "org-crowd-31")
    cells = [kind_cell(crowd, k) for k in HOSTILE_KINDS[:2] + ("whitewasher",)]
    hog = kind_cell(crowd, "hog", f", honest pools on {HOG_POOL}")
    cells.append({**hog, "env": {**hog["env"], "STRIMS_SIM_EXP": HOG_POOL}})
    cells += [kind_cell(crowd, k) for k in HOSTILE_KINDS[2:]]
    churn = audience(crowd, "t0", STRIMS_SIM_CHURN="0.5:5")
    cells.append({**churn, "name": "org-crowd-31-churn",
                  "why": f"{crowd['why']}, a viewer leaving for 5 s every 2 minutes"})
    return cells


# The seed-alloc tier's cells, robust's names: the WAN cases of the ppspp
# sim's seed allocation bounds (a residential seed's and a super-peer's,
# capped and uncapped), whose seed every viewer links to, and of its
# comparison (a worldwide audience, mobile viewers), whose seed links to a
# few.
SEED_ALLOC_LINKED = ["wan-residential-seed-adaptive", "wan-super-peer-adaptive", "wan-residential-seed",
                     "wan-super-peer"]
SEED_ALLOC = ["wan-global-audience", "wan-mobile-viewers"]


def seed_alloc_tier():
    """The first swarm's seed's allocation set from outside, for bounds
    on its own and comparisons with it, every viewer there from the start
    (robust_t0's cells) and the dishonest mix as the measuring tiers have
    it: SEED_ALLOC_LINKED's cells with the seed linked to every viewer
    (STRIMS_SIM_SEED_LINKS=all: a pin names viewers the seed links to, and
    robust's seeds link to a few, whose copies their uplinks pay for
    already), named `<cell>-linked`, and SEED_ALLOC's as they are, for
    the policies alone (a pin there has little left to choose). Their
    arms are STRIMS_SIM_SEED_PIN's (`farm --knob STRIMS_SIM_SEED_PIN --sets
    "admission;admission-qos;oracle-qos"`, `off` the cells' own adaptive
    seed): pins of random, whole, nearest, oracle or datacenter viewers,
    each with or without the seed's uplink shares by allocation, or the
    policy alone. The oracle pins honest viewers only, as an oracle would;
    the other pins take any viewer the seed links to, as the seed can't
    tell. dc-only needs a datacenter viewer: run it on the super-peer cells
    (`--only`), whose super-peer stays honest."""
    t0 = {c["name"]: c for c in robust_t0()}
    linked = [{**t0[n], "name": f"{n}-linked", "env": {**t0[n]["env"], "STRIMS_SIM_SEED_LINKS": "all"},
               "why": f"{t0[n]['why']}, the seed linked to every viewer"} for n in SEED_ALLOC_LINKED]
    return [with_mix(c) for c in linked + [t0[n] for n in SEED_ALLOC]]


TIERS["browsers"] = browsers_tier()
TIERS["net"] = net_tier()
TIERS["net-hostile"] = net_hostile_tier()
TIERS["recip"] = recip_tier()
TIERS["recip-hostile"] = recip_hostile_tier()
TIERS["sign"] = sign_tier()
TIERS["sign-confirm"] = sign_confirm_tier()
TIERS["sign-sens"] = sign_sens_tier()
TIERS["seed-alloc"] = seed_alloc_tier()

# The pushpull tier's cells, by tier and name: stars behind a 10 and a 5
# Mbit/s seed, a halving, thin relays, a worldwide WAN audience and the
# cable seed's 100 viewers; and the push modes (STRIMS_SIM_PUSH_MODE) each
# runs in, with the stream counts (STRIMS_SIM_STREAMS) of each mode. Streams
# are what Hybrid pushes: pull and eager HAVEs run the same run (its trace)
# at any count, so each runs once, at the cell's own.
PUSHPULL = [("robust", "star-15-10"), ("robust", "star-31-5"), ("robust", "halve-15-10"), ("robust", "thin-15-10"),
            ("robust", "wan-global-audience"), ("peers", "cable-100-4")]
PUSH_MODES = {"pull": (None,), "eager-have": (None,), "hybrid": (1, 4, 16)}


def pushpull_tier():
    """How pull, eager HAVEs and Hybrid push compare, Hybrid by stream
    count: each of PUSHPULL's cells, as its tier runs it (the dishonest mix
    and the audience included), in each mode of PUSH_MODES at each of its
    counts, a cell each, named `<cell>-<mode>` and `<cell>-hybrid-x<n>`."""
    out = []
    for tier, name in PUSHPULL:
        c = next(x for x in TIERS[tier] if x["name"] == name)
        for mode, counts in PUSH_MODES.items():
            for n in counts:
                env = {**c["env"], "STRIMS_SIM_PUSH_MODE": mode}
                if n is None:
                    out.append({**c, "name": f"{name}-{mode}", "env": env, "why": f"{c['why']}, {mode}"})
                    continue
                env["STRIMS_SIM_STREAMS"] = str(n)
                streams = "a stream" if n == 1 else f"{n} streams"
                out.append({**c, "name": f"{name}-{mode}-x{n}", "env": env, "why": f"{c['why']}, {mode} in {streams}"})
    return out


TIERS["pushpull"] = pushpull_tier()

# The measure tier's cells, by mechanism: robust's (steady, overload, the
# seed's uplink halved, thin relays, joins and departures, jitter), then
# peers' (mobile viewers).
MEASURE_ROBUST = ["star-15-10", "star-31-5", "halve-15-10", "halve-31-10", "thin-15-10", "star-15-10-event",
                  "star-15-10-end-abrupt", "jitter-15-10"]
MEASURE_PEERS = ["mobile-uncapped"]
# The logs a measurement keeps, by sim: the forecast log and its truth (the
# chunks each node stored), the scheduler's park and event logs, its parent
# checks, every node's timers, the seed's link log (its links' writes,
# reads and readings), its data channels' SCTP packets (a browser seed's;
# a native seed over TCP has none) and every packet it offered its uplink.
# The tables go to each job's output dir, as every job's do.
MEASURE_LOGS = {SIM: {"STRIMS_SIM_FORECAST": "1", "STRIMS_SIM_SPEC": "1", "STRIMS_SIM_PARENT_CHECKS": "1",
                      "STRIMS_SIM_TIMER_LOG": "all", "STRIMS_SIM_LINK_LOG": "seed",
                      "STRIMS_SIM_TRACE_SCTP": "seed", "STRIMS_SIM_PACKET_LOG": "seed"}}
MEASURE_SEEDS = 8
# The logs hold a row per neighbour per chunk: a run's memory grows with
# its viewers and its stream's length.
MEASURE_MEM_GIB = 3


def measure_tier():
    """The cells a forecast or request change is measured on, with every
    log on (MEASURE_LOGS) at MEASURE_SEEDS seeds each. The logs change no
    run, and the cells keep their tiers' names."""
    robust = {c["name"]: c for c in TIERS["robust"]}
    peers = {c["name"]: c for c in TIERS["peers"]}
    return [{**c, "env": {**c["env"], **MEASURE_LOGS[c["sim"]]}, "mem_gib": max(c["mem_gib"], MEASURE_MEM_GIB),
             "seeds": MEASURE_SEEDS, "why": f"{c['why']}, every log on"}
            for c in [robust[n] for n in MEASURE_ROBUST] + [peers[n] for n in MEASURE_PEERS]]


TIERS["measure"] = measure_tier()


def cells(tier, only=None, env=()):
    """Tier `tier`'s cells, but for those `only` names when given, each
    with `env` (--env's settings, KEY=VALUE) set as part of it, so the rows
    of one setting never stand for another's."""
    out = TIERS[tier]
    if only:
        want = set(only)
        out = [c for c in out if c["name"] in want]
    every = dict(kv.split("=", 1) for kv in env)
    if every:
        out = [{**c, "env": {**c["env"], **every}} for c in out]
    return out


# Metrics: (name, its value as SQL, better: "lower", "higher" or None,
# kind: "ratio" (geometric) or "diff" (absolute), tie band), each as
# crates/strims-wan/metrics.toml declares it, with what it measures. The SQL
# reads a job's row (r: the catalog's `rows`, a column a field), its verdict
# and run metrics (v: `verdicts`, simlab.verdict's) and its host's numbers
# (j: `jobs`); a field the catalog's rows lack reads NULL, and NULL is no
# value (simlab.catalog's job_metrics, scoring.sql's macros).
LOWER, HIGHER = "lower", "higher"
METRICS = semantic.scored()
# Its metrics a job's host sets as much as the change: shown, marked h, and
# kept out of the scorecard's totals.
HOST_METRICS = semantic.host_metrics()
# The metrics a scorecard shows in every cell, ties too.
SHOWN = semantic.shown()
# arm_score's guardrails, in the order it checks them: "worse" breaks an
# arm marked worse in a cell; "lo" one whose ratio interval lies past
# GUARD_RATIO in a cell the base never collapsed (past --lag-budget when
# ranked for overhead, and none without one); "hi" one whose ratio
# interval lies under 1, but in a cell where both arms' dishonest hosts
# are saturated (defector_gain's waiver, defector_saturated: see
# SATURATED_WINDOWS). More collapsed runs with a Fisher p under 0.05 break
# an arm too.
GUARDRAILS = semantic.guardrails()
GUARD_RATIO = 1.10
# The live windows (the row's live_window_ms, W) at which a median
# dishonest lag p99 is saturated, or past them: the dishonest hosts get
# nothing useful, so defector_gain's ratio carries nothing of them. A
# peer sends a chunk only while its store holds it, and a viewer reads
# one only while its own does (W each). A viewer that falls behind a gap
# reads only after its window moves past it (the store's underrun), from
# the window's tail, W behind the newest chunk it has. A dishonest host
# that still gets fresh chunks (the seed's pushes) has its newest one
# near the live edge and reads about W late; one that gets chunks only
# as they leave its senders' windows has its newest one about W old and
# reads about 2W late, the most a frame can be read at short of the
# stream's end. Half way between the two levels, 1.5 W, tells them
# apart. The controller bench's frozen objective pins it, as GUARD_RATIO
# (objective.pins).
SATURATED_WINDOWS = 1.5


# simdb.py's module, when a test sets its own.
_simdb = None


def simdb():
    """hack/sim-db/simdb.py (simlab.simdb()): the runs' tables, and the
    verdicts' (simlab.verdict) over them."""
    return _simdb or simlab.simdb()


def git(*args, cwd=ROOT):
    return subprocess.run(["git", *args], cwd=cwd, check=True, capture_output=True, text=True).stdout.strip()


_catalog = None


def catalog():
    """hack/sim-db/catalog.py: the sims' results catalog, which indexes the
    runs' tables and holds the scoring macros."""
    global _catalog
    if _catalog is None:
        spec = importlib.util.spec_from_file_location("catalog", ROOT / "hack" / "sim-db" / "catalog.py")
        _catalog = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(_catalog)
        _catalog._simdb = simdb()
    return _catalog


def index_catalog(held_use=False):
    """Brings the catalog up to date with the cache (catalog.index), so it
    holds every run this script scores. An index that fails leaves the
    catalog as it was: the runs it lacks then fail, and their rows stay
    kept for the next invocation to score. The runs the verdict failed on,
    which have no verdict and which no later index names, are said on
    stderr (catalog.unjudged_lines): each source's with their errors, or,
    `held_use` (a held use's private catalog, the controller bench's, whose
    run keys and errors could name its cells and seeds), their count
    alone, as the index's warnings say counts alone and a failure is told
    by its kind alone."""
    try:
        got = catalog().index(quiet=True, held_use=held_use)
    except SystemExit as e:
        why = "SystemExit" if held_use else e
        print(f"the catalog's index failed, scoring what it holds: {why}", file=sys.stderr)
        return
    for line in catalog().unjudged_lines(got, held_use):
        print(line, file=sys.stderr)


def q(s):
    return simdb().q(s)


# --- local runs -------------------------------------------------------------


def build(src, sim, dest, cargo=CARGO, commit=None):
    """Builds `sim`'s test binary at `src` in target dir `cargo` and copies
    it into `dest`; with `commit`, only if `src` is still checked out at it
    once cargo ends."""
    dest.mkdir(parents=True, exist_ok=True)
    env = {**os.environ, "CARGO_TARGET_DIR": str(cargo), "CARGO_INCREMENTAL": "0"}
    package, target, _ = BINARIES[sim]
    out = subprocess.run(
        ["cargo", "test", "--release", "--locked", "-p", package, "--test", target, "--no-run",
         "--message-format=json"],
        cwd=src, env=env, check=True, capture_output=True, text=True,
    ).stdout
    exe = None
    for line in out.splitlines():
        m = json.loads(line)
        if m.get("reason") == "compiler-artifact" and m.get("target", {}).get("name") == target and m.get("executable"):
            exe = m["executable"]
    if exe is None:
        sys.exit(f"no {target} binary from {src}")
    if commit is not None and (head := git("rev-parse", "HEAD", cwd=src)) != commit:
        sys.exit(f"{src} moved to {head[:12]} while {commit[:12]} built there: its binary is not kept")
    bin_path = dest / sim
    tmp = bin_path.with_suffix(".tmp")
    tmp.write_bytes(Path(exe).read_bytes())
    tmp.chmod(0o755)
    tmp.replace(bin_path)


# What the test binaries are built from.
BUILD_PATHS = ["crates", "third_party", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]


def builds_into(path, sim):
    """Whether a file under BUILD_PATHS goes into `sim`'s binary: every one
    but other packages' tests, so editing one sim keeps the other's rows."""
    parts = path.split("/")
    if len(parts) > 2 and parts[0] == "crates" and parts[2] == "tests":
        return "/".join(parts[:2]) == BINARIES[sim][2]
    return True


def build_key(sha, sim):
    """A key for `sim`'s binary at `sha`: its build inputs' hashes."""
    listing = git("ls-tree", "-r", sha, "--", *BUILD_PATHS)
    kept = [line for line in listing.splitlines() if builds_into(line.split("\t", 1)[1], sim)]
    return hashlib.sha1("\n".join(kept).encode()).hexdigest()[:12]


# A binary's record beside it: the commit it was built from, and whether
# the working tree's changes to that commit's build inputs went into it.
BUILT = "build.json"


def record_build(dest, commit, dirty, replace=True):
    """Records `dest`'s binary as built from `commit` (`dirty`: with the
    working tree's changes). Without `replace`, a record already there
    stays (the build it names made the binary), and a binary without one
    takes `commit`, whose build inputs (its label's key) are the
    binary's."""
    path = dest / BUILT
    if not replace and path.exists():
        return
    tmp = path.with_suffix(f".tmp{os.getpid()}")
    tmp.write_text(json.dumps({"commit": commit, "dirty": dirty}) + "\n")
    tmp.replace(path)


def provenance(bin_dir, sim):
    """The fold's provenance of the jobs `bin_dir`'s `sim` binary runs:
    `commit` and `dirty` from its record (None without one), and
    `binary_sha256`, its sha256 (None without the binary)."""
    try:
        rec = json.loads((Path(bin_dir) / BUILT).read_text())
    except (OSError, ValueError):
        rec = {}
    try:
        with open(Path(bin_dir) / sim, "rb") as f:
            digest = hashlib.file_digest(f, "sha256").hexdigest()
    except OSError:
        digest = None
    return {"commit": rec.get("commit"), "dirty": rec.get("dirty"), "binary_sha256": digest}


def base_binary(sha, sim, rebuild):
    """The base commit's `sim` binary: its label and directory, built once
    in a worktree of the commit, and recorded as built from it. A build
    holds WORK/build.lock from its checkout until its binary and record are
    in place, and keeps its binary only if the worktree is still at `sha`
    once cargo ends."""
    label = f"{sim}-{build_key(sha, sim)}"
    dest = WORK / "bin" / label
    if not rebuild and (dest / sim).exists():
        record_build(dest, sha, False, replace=False)
        return label, dest
    # One worktree, moved to each base: cargo's fingerprints hold paths, so
    # a worktree per commit would rebuild every crate. Another invocation's
    # checkout under this one's cargo would build its commit's binary under
    # this one's label.
    lock = WORK / "build.lock"
    lock.parent.mkdir(parents=True, exist_ok=True)
    with open(lock, "a") as f:
        try:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            print(f"waiting for another base build ({lock})", file=sys.stderr)
            fcntl.flock(f, fcntl.LOCK_EX)
        if not rebuild and (dest / sim).exists():
            record_build(dest, sha, False, replace=False)
            return label, dest
        src = WORK / "src" / "base"
        if not src.exists():
            git("worktree", "add", "--detach", str(src), sha)
        git("checkout", "--detach", "--quiet", sha, cwd=src)
        print(f"building base {sha[:8]} {sim} ({label})", file=sys.stderr)
        build(src, sim, dest, commit=sha)
        record_build(dest, sha, False)
    return label, dest


def tree_binary(sim, base):
    """The working tree's `sim` binary under a label naming its commit's
    build inputs and its changes to them: the base's own (`base`, its
    label and directory) when they are the same. It is recorded as built
    from HEAD, dirty when the tree changes what goes into it."""
    names = [f for f in git("diff", "HEAD", "--name-only", "--", *BUILD_PATHS).splitlines()
             if builds_into(f, sim)]
    diff = b""
    if names:
        diff = subprocess.run(["git", "diff", "HEAD", "--", *names], cwd=ROOT, check=True,
                              capture_output=True).stdout
    # New files under crates/ and third_party/ build too.
    for f in git("ls-files", "--others", "--exclude-standard", "crates", "third_party").splitlines():
        if builds_into(f, sim):
            diff += f.encode() + (ROOT / f).read_bytes()
    key = build_key("HEAD", sim)
    if not diff and base[0] == f"{sim}-{key}":
        return base
    label = f"tree-{sim}-{key}+{hashlib.sha1(diff).hexdigest()[:8]}" if diff else f"tree-{sim}-{key}"
    dest = WORK / "bin" / label
    head = git("rev-parse", "HEAD")
    if not (dest / sim).exists():
        print(f"building working tree {sim} ({label})", file=sys.stderr)
        build(ROOT, sim, dest, TREE_CARGO)
        record_build(dest, head, bool(diff))
    else:
        record_build(dest, head, bool(diff), replace=False)
    return label, dest


def job_id(label, c, seed):
    key = json.dumps([c["sim"], c["test"], sorted(c["env"].items()), seed])
    return f"{label}:{c['name']}:{seed}:{hashlib.sha1(key.encode()).hexdigest()[:12]}"


# A job's peak memory: the kernel keeps a process's peak across exec, so
# one forked from this script starts at the script's own, rows and all.
# GNU time forks the sim from its own small process and reports the sim's.
TIME_TAG = "SIM_SUITE_MAXRSS_KIB"
TIME = ["/usr/bin/time", "-f", f"{TIME_TAG} %M"] if Path("/usr/bin/time").exists() else []


def inherited():
    """The sims' settings (STRIMS_SIM_*) in this process's environment,
    which no job inherits (run_jobs)."""
    return {k: v for k, v in os.environ.items() if k.startswith("STRIMS_SIM_")}


def run_jobs(jobs, slots, mem_gib, need_gib):
    """Runs (label, bin_dir, cell, seed, extra) jobs, the heaviest first,
    under `slots` processes and `mem_gib` of memory, a job taking its
    cell's `need_gib`. A job's environment is this process's but its
    settings (inherited()), then its cell's env, its `extra` and its seed:
    the settings it runs under are those its caller names. Yields, each
    time jobs end, the (job, row, error) of every job that ended since the
    last yield."""
    lock = threading.Condition()
    used = [0.0]
    dropped = inherited()
    base_env = {k: v for k, v in os.environ.items() if k not in dropped}

    def one(job):
        _, bin_dir, c, seed, extra = job
        need = min(need_gib(c), mem_gib)
        with lock:
            lock.wait_for(lambda: used[0] + need <= mem_gib)
            used[0] += need
        try:
            env = {**base_env, **c["env"], **extra, SEED_KNOB[c["sim"]]: str(seed)}
            t0 = time.monotonic()
            p = subprocess.Popen(
                [*TIME, str(bin_dir / c["sim"]), "--exact", c["test"], "--include-ignored", "--nocapture",
                 "--test-threads", "1"],
                env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            )
            chunks = []
            with p.stdout:
                for chunk in iter(lambda: p.stdout.read(1 << 16), b""):
                    chunks.append(chunk)
            _, status, usage = os.wait4(p.pid, 0)
            p.returncode = os.waitstatus_to_exitcode(status)
            out = b"".join(chunks).decode(errors="replace")
            wall = time.monotonic() - t0
            at = out.find("ROW {")
            if at < 0 or p.returncode != 0:
                tail = "\n".join(out.splitlines()[-6:])
                return job, None, f"exit {p.returncode}: {tail}"
            row = json.loads(out[at + 4:].split("\n", 1)[0])
            row["_wall_s"] = round(wall, 2)
            kib = usage.ru_maxrss
            if TIME and (m := re.search(rf"^{TIME_TAG} (\d+)$", out, re.M)):
                kib = int(m.group(1))
            row["_rss_mb"] = round(kib / 1024)
            if kib * 1024 > c["mem_gib"] * GiB:
                return job, row, f"peak memory {kib // 1024} MiB past the cell's {c['mem_gib']} GiB"
            return job, row, None
        finally:
            with lock:
                used[0] -= need
                lock.notify_all()

    order = sorted(jobs, key=lambda j: -j[2]["mem_gib"])
    with cf.ThreadPoolExecutor(slots) as ex:
        waiting = [ex.submit(one, j) for j in order]
        while waiting:
            ended, _ = cf.wait(waiting, return_when=cf.FIRST_COMPLETED)
            yield [f.result() for f in waiting if f in ended]
            waiting = [f for f in waiting if f not in ended]


def load_rows(path):
    """A rows file's records by id, but lines that don't parse: a torn
    append's."""
    rows = {}
    if path.exists():
        for line in path.read_text().splitlines():
            try:
                r = json.loads(line)
            except ValueError:
                continue
            rows[r["id"]] = r
    return rows


# Each sim's output dir knob (hack/sim-db): the run writes its tables there.
OUT_KNOB = {SIM: "STRIMS_SIM_OUT"}
# Each sim's seed knob: the one seed a job runs.
SEED_KNOB = {SIM: "STRIMS_SIM_SEED"}
# Finished jobs fold into the invocation's store as they end, those that
# ended while the last fold ran together, at most this many a transaction.
FOLD_BATCH = 16


class Invocation:
    """One run_cells' store of its jobs' tables (hack/sim-db):
    store/<inv>.duckdb of its `work` (target/sim-suite by default; its
    runs' outputs are its out/<inv>/), held by a lock while the
    invocation lives, and exported to the cache, source
    suite/<worktree>/<inv>, when it ends. A store no process holds is a
    crashed invocation's, exported when the next one starts. While it
    lives, the store's scripts run in the duckdb module where it imports
    (simlab.store.installed)."""

    count = itertools.count()

    def __init__(self, work=None):
        work = WORK if work is None else Path(work)
        self.dir = work / "store"
        self.dir.mkdir(parents=True, exist_ok=True)
        with store.installed():
            simdb().recover(self.dir, self.dest)
        for d in (work / "out").glob("*"):
            if not (self.dir / f"{d.name}.lock").exists():
                shutil.rmtree(d, ignore_errors=True)
        self.inv = f"{time.strftime('%Y%m%dT%H%M%S')}-{os.getpid()}-{next(Invocation.count)}"
        self.lock = simdb().locked(self.dir / f"{self.inv}.lock")
        self.lock.__enter__()
        self.db = self.dir / f"{self.inv}.duckdb"
        self.out = work / "out" / self.inv
        self.src = f"suite/{ROOT.name}/{self.inv}"
        self.executor = store.installed()
        self.executor.__enter__()

    @staticmethod
    def dest(inv):
        return simdb().cache_root() / "cache" / "suite" / ROOT.name / inv

    def close(self):
        if self.db.exists():
            simdb().export(self.db, self.dest(self.inv))
        for p in (self.db, self.db.with_suffix(".duckdb.wal")):
            p.unlink(missing_ok=True)
        shutil.rmtree(self.out, ignore_errors=True)
        self.lock.__exit__(None, None, None)
        (self.dir / f"{self.inv}.lock").unlink(missing_ok=True)
        self.executor.__exit__(None, None, None)


def kept_rows(path):
    """A label's kept runs by id: the lines of rows/<label>.jsonl whose
    tables the cache still holds (a line names its source, `src`); the
    others' jobs run again."""
    return {i: r for i, r in load_rows(path).items() if r.get("src") and simdb().have_src(r["src"])}


def run_cells(cells, runs, slots, mem_gib, work=None, held_use=False):
    """Runs every binary of `runs` ({label: (bin_dir, seeds, sim, env)})
    at its seeds for the cells of its sim, each job under its cell's
    settings and `env` alone, as its row is kept (by its label, which tags
    `env`, and its cell) and folded (with its cell's settings): a
    STRIMS_SIM_* setting of this process's environment reaches no job, and
    is named in a warning. It skips runs kept (per label, in
    rows/<label>.jsonl of `work`, target/sim-suite by default, a line a
    run naming the cache source of its tables); returns each label's
    side, its runs' jobs by (cell, seed), and the failures. Each job
    writes its tables into an
    output dir, folded into the invocation's store (Invocation), with its
    binary's provenance, as soon as the job ends and then removed (a
    failed job's at once), so an
    invocation holds the CSV of the jobs running and folding alone; its
    line is written once they are folded. The invocation's tables go to
    the cache, and the catalog indexes them before a side is made of
    them: a run whose rows the catalog lacks fails. `held_use`: the
    catalog is a held use's private one (index_catalog's)."""
    if dropped := inherited():
        print(f"ignoring {' '.join(f'{k}={v}' for k, v in sorted(dropped.items()))} from the environment: a run "
              "takes its cell's settings and its arm's alone (suite.py's --env and --tree-env)", file=sys.stderr)
    work = WORK if work is None else Path(work)
    store = lambda label: work / "rows" / f"{label}.jsonl"
    (work / "rows").mkdir(parents=True, exist_ok=True)
    inv = Invocation(work)
    have = {label: kept_rows(store(label)) for label in runs}
    jobs = []
    for label, (bin_dir, seeds, sim, env) in runs.items():
        for c in cells:
            if c["sim"] != sim:
                continue
            for s in seeds(c):
                jid = job_id(label, c, s)
                if jid in have[label]:
                    continue
                out = inv.out / hashlib.sha1(jid.encode()).hexdigest()[:16]
                out.mkdir(parents=True, exist_ok=True)
                jobs.append((label, bin_dir, c, s, {**env, OUT_KNOB[sim]: str(out)}))
    # A job takes its cell's peak memory in kept rows, a quarter over, and
    # the declared budget until the cell has rows: budgets are worst cases,
    # and holding to them left most cores idle while the heavy cells ran.
    peaks = {}
    for kept in have.values():
        for rec in kept.values():
            if rec.get("_rss_mb"):
                peaks[rec["cell"]] = max(peaks.get(rec["cell"], 0), rec["_rss_mb"])
    need = lambda c: min(c["mem_gib"], 1.25 * peaks[c["name"]] / 1024) if c["name"] in peaks else c["mem_gib"]
    failures = []
    built = {}
    for _, bin_dir, c, _, _ in jobs:
        if (bin_dir, c["sim"]) not in built:
            built[(bin_dir, c["sim"])] = provenance(bin_dir, c["sim"])
    t0 = time.monotonic()
    files = {label: open(store(label), "a") for label in runs}

    def fold(pending):
        batch = [{"k": job_id(label, c, s), "dir": extra[OUT_KNOB[c["sim"]]], "sim": c["sim"], "test": c["test"],
                  "cell": c["name"], "arm": label, "seed": s, "env": c["env"], "row": row,
                  "wall_s": row.get("_wall_s"), "rss_mb": row.get("_rss_mb"), **built[(bin_dir, c["sim"])]}
                 for (label, bin_dir, c, s, extra), row in pending]
        try:
            simdb().fold(inv.db, batch, inv.src)
        except simdb().FoldError:
            # A job without tables: fold the others, and fail it.
            for j in batch:
                try:
                    simdb().fold(inv.db, [j], inv.src)
                except simdb().FoldError as e:
                    failures.append(f"{j['arm']} {j['cell']} seed {j['seed']}: {e}")
                    j["failed"] = True
        for j, ((label, _, c, s, _), row) in zip(batch, pending):
            shutil.rmtree(j["dir"], ignore_errors=True)
            if j.get("failed"):
                continue
            rec = {"id": j["k"], "cell": c["name"], "seed": s, "src": inv.src,
                   **({"trace": row["trace"]} if "trace" in row else {}),
                   "_wall_s": row.get("_wall_s"), "_rss_mb": row.get("_rss_mb")}
            have[label][rec["id"]] = rec
            files[label].write(json.dumps(rec) + "\n")
            files[label].flush()

    try:
        done = 0
        for ended in run_jobs(jobs, slots, mem_gib, need):
            pending = []
            for job, row, err in ended:
                label, _, c, s, extra = job
                if err:
                    failures.append(f"{label} {c['name']} seed {s}: {err}")
                if row is not None:
                    pending.append((job, row))
                else:
                    shutil.rmtree(extra[OUT_KNOB[c["sim"]]], ignore_errors=True)
            for i in range(0, len(pending), FOLD_BATCH):
                fold(pending[i:i + FOLD_BATCH])
            done += len(ended)
            print(f"\r{done}/{len(jobs)} runs, {time.monotonic() - t0:.0f} s", end="", file=sys.stderr)
    finally:
        print(file=sys.stderr)
        for f in files.values():
            f.close()
        inv.close()
    want = {(label, c["name"], s): have[label][job_id(label, c, s)]
            for label, (_, seeds, sim, _) in runs.items()
            for c in cells
            if c["sim"] == sim
            for s in seeds(c)
            if job_id(label, c, s) in have[label]}
    index_catalog(held_use)
    got = held([rec["id"] for rec in want.values()])
    rows = {label: {} for label in runs}
    for (label, cell_name, s), rec in want.items():
        if rec["id"] not in got:
            failures.append(f"{label} {cell_name} seed {s}: no tables in {rec['src']}")
            continue
        rows[label][(cell_name, s)] = (rec["id"], rec["src"])
    return rows, failures


def held(ks):
    """The jobs among `ks` whose rows the catalog holds."""
    if not ks:
        return set()
    rows = catalog().lake(f"SELECT k FROM rows WHERE k IN (SELECT unnest([{', '.join(q(k) for k in ks)}]));")
    return {r["k"] for r in rows}


# --- farm -------------------------------------------------------------------


def farm_root():
    """The main checkout, whose hack/sim-farm keeps the farm's config and
    state."""
    return Path(git("rev-parse", "--path-format=absolute", "--git-common-dir")).parent


def peak_gib(sha, work=None):
    """Each cell's peak memory, in GiB, over the kept rows (`work`'s,
    WORK's by default) of binaries built from `sha`'s build inputs (with
    knobs, or changes on top)."""
    keys = [f"{sim}-{build_key(sha, sim)}" for sim in BINARIES]
    peaks = {}
    for path in ((WORK if work is None else Path(work)) / "rows").glob("*.jsonl"):
        if not any(path.stem in (k, f"tree-{k}") or path.stem.startswith((f"{k}~", f"tree-{k}~", f"tree-{k}+"))
                   for k in keys):
            continue
        for rec in load_rows(path).values():
            m = rec.get("_rss_mb") or rec.get("row", {}).get("_rss_mb")
            if m:
                peaks[rec["cell"]] = max(peaks.get(rec["cell"], 0), m / 1024)
    return peaks


def farm_jobs(name, cells, held_use=False):
    """Farm run `name`'s jobs (its matrices are `cells`, in order): (cell,
    seed, index line) each. A matrix's index names each job's tables
    (`src`), which are pulled into the cache from S3 (hack/sim-db) and
    indexed by the catalog, as local runs' are (a held use's private one
    with `held_use`: index_catalog's); a job whose data has expired is left
    out, to run again."""
    want = []
    for i, c in enumerate(cells):
        seed_key = SEED_KNOB[c["sim"]]
        index = farm_root() / "target" / "sim-farm" / f"{name}-{i:02d}" / "index.jsonl"
        for rec in load_rows(index).values():
            if rec["test"] != c["test"]:
                sys.exit(f"{name}-{i:02d} ran {rec['test']}, not {c['name']}'s {c['test']}: "
                         "pass the run's --tier and --only")
            if rec.get("src"):
                want.append((c, seed_key, rec))
    gone = set(simdb().pull_sources({rec["src"] for _, _, rec in want}))
    if gone:
        print(f"{name}: {len(gone)} flushes' tables are gone from S3 (a week's): rerun their jobs",
              file=sys.stderr)
    index_catalog(held_use)
    return [(c, int(rec["env"][seed_key]), rec) for c, seed_key, rec in want if rec["src"] not in gone]


def by_arm(jobs, knob):
    """`jobs` (farm_jobs') as sides by arm, each its jobs by (cell, seed),
    the arm as hack/sim-db names it (simdb.arm_label): with `knob` (a
    `--sets` run's, by sim) a set, the value its job's env gives the knob,
    else its matrix's arm, a `--refs` name; and the arms that would hold
    two jobs at one cell and seed, which that naming doesn't keep apart."""
    rows, clash = collections.defaultdict(dict), set()
    for c, seed, rec in jobs:
        arm = simdb().arm_label(knob, c["sim"], rec["arm"], rec["env"])
        if rows[arm].setdefault((c["name"], seed), (rec["key"], rec["src"]))[0] != rec["key"]:
            clash.add(arm)
        rows[arm][(c["name"], seed)] = (rec["key"], rec["src"])
    return rows, clash


def farm_rows(name, cells, knob):
    """Farm run `name`'s sides (its matrices are `cells`, in order) by
    arm, each its jobs by (cell, seed): by_arm's, `knob` a `--sets` run's (its index's)
    and None for a `--refs` run's. An arm holding two jobs at one cell and
    seed is refused."""
    rows, clash = by_arm(farm_jobs(name, cells), knob)
    if clash:
        sys.exit(f"{name}: arm {', '.join(sorted(clash))} holds two jobs at one cell and seed: "
                 + ("its knob " + ", ".join(knob.values()) + " doesn't" if knob else "its matrices' arms don't")
                 + " name the run's arms")
    return rows


def farm_indexes(pending=False):
    """The main checkout's farm-runs/, where farm runs' indexes of their
    cells are (simdb's suite_index reads them too), or its pending/, where
    one waits for the farm to start its run."""
    runs = farm_root() / "target" / "sim-suite" / "farm-runs"
    return runs / "pending" if pending else runs


def farm_index(name, pending=False):
    return farm_indexes(pending) / f"{name}.json"


def farm_started(name, n):
    """Whether the farm has started any of farm run `name`'s `n` matrices:
    its run makes their state dirs, and an estimate doesn't."""
    state = farm_root() / "target" / "sim-farm"
    return any((state / f"{name}-{i:02d}").is_dir() for i in range(n))


def place_index(name, index, started):
    """Writes farm run `name`'s index in place once the farm has started the
    run, apart until then, so a run only quoted, or relaunched under another
    name, leaves none in place."""
    path, other = farm_index(name), farm_index(name, pending=True)
    if not started:
        path, other = other, path
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(index) + "\n")
    other.unlink(missing_ok=True)


def settle_indexes(days=7):
    """Moves each pending index whose run the farm has since started (by
    hand, `farm.py run`) into place, and drops one whose run hasn't started
    within `days`."""
    for p in farm_indexes(pending=True).glob("*.json"):
        try:
            n = len(json.loads(p.read_text())["cells"])
            if farm_started(p.stem, n):
                p.replace(farm_index(p.stem))
            elif time.time() - p.stat().st_mtime > days * 86400:
                p.unlink()
        except (OSError, ValueError, KeyError):
            continue


@dataclasses.dataclass
class Matrix:
    """One farm matrix: its file, its cell's name and the env it runs."""
    path: str
    cell: str
    env: dict


@dataclasses.dataclass
class Matrices:
    """A farm run's matrices: its name (the run's EC2 tag, s + 5 hex), its
    matrices in cell order, and its index (farm-runs/<name>.json)."""
    name: str
    matrices: list
    index: dict


def arm_spec(name, arm):
    """Arm `name` of write_matrices' `arms` as (ref, its settings): a ref
    alone, or {"ref": ref, "env": {KEY: VALUE}}, its settings {} where its
    env is empty, None or missing. ValueError for any other form, an env
    that isn't a mapping among them."""
    if isinstance(arm, str):
        return arm, {}
    env = arm.get("env") if isinstance(arm, dict) else None
    if (not isinstance(arm, dict) or not isinstance(arm.get("ref"), str) or set(arm) - {"ref", "env"}
            or not (env is None or isinstance(env, dict))
            or not all(isinstance(k, str) and isinstance(v, str) for k, v in (env or {}).items())):
        raise ValueError(f"arm {name}: a ref, or {{'ref': ref, 'env': {{KEY: VALUE}}}} of strings, not {arm!r}")
    return arm["ref"], dict(sorted((env or {}).items()))


BARE_KEY = re.compile(r"[A-Za-z0-9_-]+")


def toml_key(k):
    """`k` as a TOML key: bare where TOML takes it bare, else quoted (a
    JSON string is a TOML basic string)."""
    return k if BARE_KEY.fullmatch(k) else json.dumps(k)


# A farm canary's stream, in seconds (canary_overrides): long enough to
# show that the binary and its setup run alike everywhere.
CANARY_SECS = 5

# The values of the audience knobs the canary replaces, in forms strims-sim
# takes (its Arrivals::from_str and Departures::from_str): arrivals spread
# past the canary's stream (a trickle at a rate, an event), and a
# departure. Their numbers are NUMBERs: plain decimals, short enough for
# every one of strims-sim's number parsers to take.
NUMBER = re.compile(r"[0-9]{1,9}(?:\.[0-9]+)?")
SPREAD = re.compile(rf"trickle:(?P<rate>{NUMBER.pattern})|event:(?P<share>{NUMBER.pattern})"
                    rf"(?::{NUMBER.pattern}){{2}}")
DEPARTURE = re.compile(rf"(?P<share>{NUMBER.pattern})(?::{NUMBER.pattern}){{2}}(?::abrupt|:graceful)?")


def taken(form, v):
    """Whether audience knob value `v` is in `form` (SPREAD, DEPARTURE) as
    strims-sim takes it: a share of at most 100 %, a rate over 0."""
    m = form.fullmatch(v.strip())
    return bool(m) and float(m["share"] or 0) <= 100 and float(m.groupdict().get("rate") or 1) > 0


def canary_times(v):
    """TIMED knob value `v` (`<hosts>@<s>:<x> ...[;<hosts>@...]`) with each
    time `s` past CANARY_SECS moved to it where `s` is a NUMBER. Its hosts,
    its `x`s and whatever else it holds stay as they are, for strims-sim to
    refuse in the canary what it refuses in the job."""
    def pair(p):
        at, colon, x = p[0].partition(":")
        return f"{CANARY_SECS}:{x}" if colon and NUMBER.fullmatch(at) and float(at) > CANARY_SECS else p[0]
    return ";".join(hosts + at + re.sub(r"\S+", pair, pairs)
                    for hosts, at, pairs in (g.partition("@") for g in v.split(";")))


def canary_overrides(sim, env):
    """A matrix's [canary] for its first job's settings `env` under `sim`:
    farm.py runs that job with these over it, its stream CANARY_SECS long
    (the run ends 10 s after it). An audience that doesn't fit in it
    (arrivals spread past it, departures) starts with the seed and stays,
    and a TIMED knob's times past it move to its end (canary_times): the
    canary still runs the knob's hosts and amounts, and refuses what
    strims-sim refuses of them (a host set naming no host, a host without a
    WAN site, an upload without STRIMS_SIM_TCP=1, a step reaching its
    bucket's peak), only a time past the job's own run going unchecked. An
    audience value is replaced only where strims-sim takes it (`taken`):
    one it refuses, `off` arrivals among them, fails the canary as it fails
    every job."""
    out = {"STRIMS_SIM_STREAM_SECS": str(CANARY_SECS)}
    arrivals, depart = (env.get(knob[sim], "").strip() for knob in (ARRIVALS, DEPART))
    spread, departs = taken(SPREAD, arrivals), taken(DEPARTURE, depart)
    if spread or departs:
        if spread or arrivals in ("", "t0", "trickle"):
            out[ARRIVALS[sim]] = "t0"
        if departs or depart in ("", "off"):
            out[DEPART[sim]] = "off"
    for k in TIMED[sim]:
        moved = canary_times(env.get(k, ""))
        if moved != env.get(k, ""):
            out[k] = moved
    return out


def arm_line(name, sha, settings):
    """A matrix's [arms] line of arm `name`: its commit, or with
    `settings` an inline table of its commit (`ref`) and settings
    (`env`), as farm.py reads an arm."""
    if not settings:
        return f"{toml_key(name)} = {json.dumps(sha)}"
    env = ", ".join(f"{toml_key(k)} = {json.dumps(v)}" for k, v in sorted(settings.items()))
    return f"{toml_key(name)} = {{ ref = {json.dumps(sha)}, env = {{ {env} }} }}"


def write_matrices(cells, seeds, arms=None, sets=None, ref="HEAD", knob=None, env=(), question=None,
                   against=None, no_off=False, work=None, place=True):
    """Writes a farm run's matrices, target/sim-suite/farm/RUN-NN.toml (or
    `work`'s farm/, its slots sized by `work`'s kept rows), a
    matrix a cell of `cells` in order, whose axes are `seeds` (each cell
    alike) and, for a run of sets, the knob, and the run's index, kept
    apart (pending/) until the farm starts the run; without `place` the
    index is returned alone, kept in neither, so the shared catalog never
    names the run's cells. The arms are commits
    (`arms`, {name: ref}, the first the base: the matrices' arms) or one
    commit (`ref`) with the knob (`knob`, {sim: knob}, DEFAULT_KNOB's by
    default) at `off`, unless `no_off`, and at each of `sets` (each a set,
    its flags comma-separated). An arm of `arms` may carry settings of
    its own, {name: {"ref": ref, "env": {KEY: VALUE}}}: its matrices'
    arm is then a table of its commit and those settings, which farm.py
    lays over the cell's [env] (the axes over both), the first arm's in
    its canary too, and the settings name the run beside its commit; an
    arm with an empty env, or none, is its ref alone. The index keeps
    each arm's commit (`arms`, {name: sha}) and, where some arm has
    settings, those arms' (`arm_env`, {name: {KEY: VALUE}}). The others
    are scored against `against`, by default the first. `env` is --env's
    settings as given (KEY=VALUE), which `cells` carry (cells(env=)), and
    names the run with them;
    `question` is what the run asks. Raises ValueError for an arm that is
    neither a ref nor such a table, or whose settings set a seed axis;
    exits when `against` is none of the arms, its matrices written."""
    # Either one commit with the flag sets as an axis, or several commits
    # as the matrices' arms, each with its settings ({} for none).
    refs = bool(arms)
    settings = {}
    if refs:
        specs = {n: arm_spec(n, a) for n, a in arms.items()}
        axes = {SEED_KNOB[c["sim"]] for c in cells}
        for n, (_, e) in specs.items():
            if axes & set(e):
                raise ValueError(f"arm {n}: its env sets {', '.join(sorted(axes & set(e)))}, an axis")
        arms = {n: git("rev-parse", r) for n, (r, _) in specs.items()}
        settings = {n: e for n, (_, e) in specs.items() if e}
        values = list(arms)
    else:
        arms = {"x": git("rev-parse", ref)}
        values = ([] if no_off else ["off"]) + list(sets)
    knob = knob or {SIM: DEFAULT_KNOB}
    knob = {sim: knob[sim] for sim in BINARIES if sim in knob}
    seeds = [str(s) for s in seeds]
    # Matrix names are the run's EC2 tag, joined: keep them short, and
    # name the inputs so a rerun adopts the run. --env's settings and the
    # arms' join them only when given, so runs without keep their names. A
    # cell counts by its settings as well as its name: the browsers tier's
    # cells keep the robust tier's names.
    key = [sorted(arms.items()), values, knob, seeds, [[c["name"], sorted(c["env"].items())] for c in cells]]
    key += [sorted(env)] if env else []
    key += [{"arm_env": [[n, sorted(e.items())] for n, e in sorted(settings.items())]}] if settings else []
    key = json.dumps(key)
    name = "s" + hashlib.sha1(key.encode()).hexdigest()[:5]
    peaks = {}
    for r in arms.values():
        for cell_, g in peak_gib(r, work).items():
            peaks[cell_] = max(peaks.get(cell_, 0), g)
    out = (WORK if work is None else Path(work)) / "farm"
    out.mkdir(parents=True, exist_ok=True)
    first = settings.get(next(iter(arms)), {})
    matrices, mems = [], []
    for i, c in enumerate(cells):
        package, target, _ = BINARIES[c["sim"]]
        seed_key = SEED_KNOB[c["sim"]]
        mem = c["mem_gib"]
        if c["name"] in peaks:
            mem = min(mem, math.ceil(1.25 * peaks[c["name"]] * 2) / 2)
        mems.append(mem)
        # The canary is farm.py's first job of the first arm (canary_job),
        # whose env is the cell's with that arm's settings over it, and a
        # run of sets' knob at its first value over both.
        ran = {**c["env"], **first, **({} if refs or not values else {knob[c["sim"]]: values[0]})}
        canary = canary_overrides(c["sim"], ran)
        q = json.dumps
        text = "\n".join([
            f"# sim-suite farm {name}: {c['name']}, {c['why']}",
            f"package = {q(package)}",
            f"target = {q(target)}",
            f"test = {q(c['test'])}",
            f"slot_mem_gib = {mem}",
            "[arms]",
            *(arm_line(n, r, settings.get(n)) for n, r in arms.items()),
            "[env]",
            *(f"{toml_key(k)} = {q(v)}" for k, v in sorted(c["env"].items())),
            "[axes]",
            *([] if refs else [f"{toml_key(knob[c['sim']])} = {q(values)}"]),
            f"{toml_key(seed_key)} = {q(seeds)}",
            "[canary]",
            *(f"{toml_key(k)} = {q(v)}" for k, v in canary.items()),
            "",
        ])
        path = out / f"{name}-{i:02d}.toml"
        path.write_text(text)
        matrices.append(Matrix(str(path), c["name"], c["env"]))
    settle_indexes()
    keep = ("name", "sim", "test", "why", "env")
    base = values[0] if against is None else against
    if base not in values:
        sys.exit(f"--against {base!r} is none of the sets")
    # A `--sets` run's arms are its knob's values, which hack/sim-db labels
    # its runs by (arm_label).
    index = {
        "cells": [{**{k: c[k] for k in keep}, "mem_gib": mem} for c, mem in zip(cells, mems)],
        "arms": arms, **({"arm_env": settings} if settings else {}), "seeds": [int(s) for s in seeds], "base": base,
        **({"question": question} if question else {}),
        **({} if refs else {"knob": knob, "values": values}),
    }
    if place:
        place_index(name, index, farm_started(name, len(cells)))
    return Matrices(name, matrices, index)


def arm_rows(run, cells, arm, index, knob):
    """Arm `arm`'s side of farm run `run` (its matrices are `cells`), its
    jobs by (cell, seed): by its `index`, a `--sets` run's arm is a set (its
    index's knob's value) and a `--refs` run's a name. A run without an
    index is read both ways, the sets by `knob`, each way only where it
    keeps the jobs of a cell and seed apart; an arm both ways name, with
    other rows, is refused as ambiguous."""
    if index:
        if knob and index.get("knob") and any(knob.get(s) != index["knob"].get(s) for s in BINARIES):
            sys.exit(f"run {run}'s sets are its index's knob ({index['knob'].get(SIM)}), "
                     f"not --knob's ({knob.get(SIM)})")
        rows = farm_rows(run, cells, index.get("knob"))
        if arm not in rows:
            kind = "sets" if index.get("knob") else "--refs names"
            sys.exit(f"run {run} has no rows of arm {arm!r} (its arms are {kind}: "
                     f"{', '.join(sorted(rows)) or 'none'})")
        return rows[arm]
    jobs = farm_jobs(run, cells)
    named, have = [], set()
    for k in (knob or {SIM: DEFAULT_KNOB}, None):
        rows, clash = by_arm(jobs, k)
        have |= set(rows) - clash
        if arm in rows and arm not in clash:
            named.append(rows[arm])
    if not named:
        sys.exit(f"run {run} has no rows of arm {arm!r} (it has {', '.join(sorted(have)) or 'none'})")
    if len(named) > 1 and named[0] != named[1]:
        sys.exit(f"run {run} has no index, and {arm!r} names both a set (--knob's value) and a --refs name, "
                 "with other rows")
    return named[0]
