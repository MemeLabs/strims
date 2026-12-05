# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Decision regret: every swarm-controller decision of the `decisions`
table (strims-sim's STRIMS_SIM_DECISIONS=1) judged against the run's
truth, read from the catalog through simlab.engine: what the node could
upload (`meter_samples`' avail_bps) and what it wrote (its rate_bps), its
uplink queue (`node_bins`), its push trees (`parents`), every node's holds
(`arrivals`), its channels' round trips (`peer_samples`), the hosts
(`hosts`: the seeds, each one's uplink), the viewers (`viewers`: which are
dishonest), the stream's rate (the run's series_meta), the competing
uploads and uplink steps (`events`) and the run's phases
(`verdict_seconds`).

  Selection      simlab.forecast's: experiments, cells and arm labels
                 (globs), seeds, arm names by label glob (`names`), the
                 phases kept (`phases`: the phase of a decision's second,
                 REST, 'all' or a list) and the runs by their verdict
                 (`collapsed`)
  report(sel, sections=SECTIONS, base=None, by=(), conn=None, say=None,
         warn=None) -> {section: Result}
  report_text(results) -> str
  compare(rows, base=None) -> Table
                 the compare section from runs_sql's rows
  prepare(conn, sel) -> [warning]
                 the judged decisions (dj_judged, a row each) and the
                 node-minutes (dj_minutes) on a connection

hack/sim-db/simdb.py decisions-report prints the report.

# The truth

A node's truth at a meter sample is what it could upload (avail_bps, the
meter's truth, in the meter's units: the channel bytes its runner writes),
and what it carried is what it wrote (rate_bps, in the same units). Under
contention, a sample whose truth window (the second before it) overlaps a
competing upload of the node's host (`competing_start` to
`competing_stop`), the truth is the full link's, as the meter gate judges
a meter: avail_bps holds only what the competing upload left, so the
figure is the node's last uncontended truth, scaled by its uplink's rate
steps since (`uplink_rate` events; none, the rate it had), and at least
avail_bps. A node's share of its link and its rate limit don't move with
a competing upload, so this is the link's figure where its rate holds.

A decision is judged over the HORIZON_MS after it: the mean of the
node's samples in (t, t + HORIZON_MS] (T, the truth; R, what it carried).
HORIZON_MS is the plan's 10 s, scheduler_seed's WINDOW_PROBE: the span an
adaptive seed holds a window before it probes for another copy, so a
decision is judged over the span the controller itself takes to revisit
one.

A subscriber's cost c is a row's stream_bps (the stream's rate times
PUSH_OVERHEAD), else the node's latest row's of the stream, else the
swarm's typical cost (the median of its rows' nonzero stream_bps).

# Overload

What an overloaded uplink produces is a standing queue, or pushes its
children never get. A node's uplink was overloaded in a bin of
`node_bins` (at the bin's end t) where

  its queue stood: the uplink's queue at the bin's end (up_queue_ms)
              waited longer than STANDING_QUEUE_MS, strims-sim's
              STANDING_QUEUE (the sims' measure of a standing queue,
              Report::standing_queue, over the same samples); or
  its children missed its pushes while it was overcommitted: a child
              marked a push of the node's missed in the bin (its push_miss
              rows naming the node as the parent, in any swarm: a push
              that waits past PUSH_STALE is dropped unwritten, its child
              having marked it missed at its deadline), while the node's
              committed push exceeded INTERIOR_UTILIZATION of its truth:
              its children (meter_samples' at its last sample at or before
              t, the first swarm's) at a subscriber's cost c (the node's
              latest first-swarm row's, else the swarm's typical cost),
              plus its other swarms' push (others_bps at its latest row
              giving it, 0 without), against the truth at that sample.
              That target is what admission commits of a link, and what a
              shed brings the committed push under.

A written push's wait never shows overload: a push past PUSH_STALE is
dropped before it is written, and the uplink's queue is bounded by its
buffer, a fraction of PUSH_STALE.

# The judges (KINDS), a decision at time t of node `node`

  admit, decline
              an admitted or rejected row whose rule read the uplink
              (why measured or unmeasured: ADMISSION_RULES), judged as the
              rule would have decided reading the truth at its unscaled
              target: scheduler_push's admission accepts where its
              committed push (committed_bps: its subscribers' cost and its
              other swarms') plus one more subscriber's cost c stays under
              its target u (target_permille / 1000) of its meter's capacity
              K. The truth's rule reads T for K and u0 for u, u0 the
              protocol's own share (INTERIOR_UTILIZATION, 0.7, for the
              interior stream; EXTRA_UTILIZATION, 0.5, for another: the
              row's extra), what admission is meant to commit of a link;
              what the node writes past its pushes doesn't count, as it
              doesn't in the rule (answers yield to pushes). The node had
              room where u0 T - committed_bps >= c, c the row's
              stream_bps. A decline with room is wrong, as is an admit
              without. Set apart, unjudged, and counted in the judged
              section: a row of a node with no subscriber's cost yet
              (stream_bps 0, how unmeasured), whose committed_bps holds its
              other swarms' push alone; and a decline of a dishonest child
              (viewers.hostile; how dishonest_child), which is no regret.
              The cost of a wrong decline: its wait (below), and the
              depth it added (depth: the child's next parent's depth in
              the stream's tree less the decliner's, the first swarm's
              alone, where `parents` names the trees); of a wrong admit:
              the admitted child's late and missed pushes from the node in
              the horizon (its push_late and push_miss rows naming the
              node, in the swarm and stream: late, missed) and the node's
              mean uplink queue then (queue_ms)
  silent_decline
              a rejected row of rule silent: wrong where the peer was
              honest (no dishonest viewer: viewers.hostile). Cost: its
              wait
  shed        a shed for a saturated uplink (why saturated), each closed
              child a row. The rule closes enough subscribers to bring its
              committed push (the row's committed_bps, before the shed)
              under its interior target of its capacity; the truth's,
              under INTERIOR_UTILIZATION of T. Of an action's `closed`
              rows (its node, swarm and ms, by n), the i-th is wrong where
              u0 T - (committed_bps - closed c) >= i c and no bin of the
              node in the horizon was overloaded: the node had room to
              keep i of those it closed. A shed whose committed_bps reads
              no subscriber's cost (at most its others_bps) is unmeasured,
              as above, and the shed of a dishonest child is set apart
              (how dishonest_child), no regret, as its decline is. Its
              cost is the closed child's: its wait for a new parent of the
              stream (below), and its late and missed pushes from the node
              of the stream in the horizon (its push_late and push_miss
              rows naming the node: the pushes the shed cut off), never
              the kept children's
  no_shed     each bin of `node_bins` in which the node had children
              (meter_samples' children at its last sample, the first
              swarm's), with no shed by it in the bin or the
              SHED_INTERVAL_MS before it (scheduler_push's SHED_INTERVAL,
              the most often a node sheds): wrong where the bin was
              overloaded (how queue, its queue stood; else missed), a
              missed shed. Every bin with children is judged, so its error
              rate is the share of them. Cost: its children's late and
              missed pushes from it in the bin
  seed_copies an adaptive seed's seed_budget, seed_first_wave and
              seed_window rows (the copies in effect after each). The
              truth pays for floor(ALLOC_UTILIZATION T / (c S)) copies of
              S streams (scheduler_seed's budget: ALLOC_UTILIZATION of the
              capacity, at a subscriber's cost per stream, S the swarm's
              stream count), at least 1, at most the neighbours (the
              peers that had asked the seed for a stream by t +
              HORIZON_MS, or its first wave's neighbours if more). Copies
              above or below that are wrong (how: above, below). Cost:
              copy-seconds off (copy_s: the copies' distance from the
              truth's times the time to the seed's next such row, at most
              the horizon), the time to reach the truth's copies (reach_s:
              to its first later row at or past them, else the run's end)
              and, while below, its SeedNoCopy declines until its next
              row (no_copy: rejected rows of rule seed_no_copy)
  parent_choice
              a parent check that chose (action graft, switch, vote or
              reset), the first swarm's alone: its choice is the peer it
              asked at a graft or a switch, the open parent it kept at a
              vote or a reset; its candidates the peer, the runner-up and
              the open parent. A candidate X's hindsight lag is the mean,
              over the stream's chunks published in the horizon's seconds
              (those after the decision's, through its end), of X's first
              hold of the chunk (`arrivals`) less its publication (the
              seed's own hold), at most DEADLINE_MAX_MS (scheduler_push's
              DEADLINE_MAX: past it pull is the better bet; a chunk X
              never held reads it), plus half the node's latest round trip
              to X (`peer_samples`' rtt_ms, 0 without one). A dishonest
              X's lag is DEADLINE_MAX_MS: it pushes nothing its child can
              use, which pulls past its deadline. An honest choice is
              wrong where an honest candidate's lag is shorter than its
              own by more than SWITCH_MARGIN_MS (scheduler_push's
              SWITCH_MARGIN, the lead a parent check asks of a
              candidate); a dishonest one wherever an honest candidate
              was there (how dishonest_parent; else no_honest, right).
              Cost: the choice's lag over the best honest candidate's
              (lag_ms)
  prune       a pruned row of the first swarm, of parent P. A prune is
              wrong only where P was in fact delivering to the node: in
              the PRUNE_SILENCE_MS before it (scheduler_push's
              PRUNE_SILENCE, the span the silent rule reads), the node
              first held a chunk of the stream pushed by P (`arrivals`:
              how push, peer P); else P had stopped, and the prune was
              right (how idle). Its cost is the node's own hold lag of the
              stream after the prune against before: the mean of its hold
              lags, each read as parent_choice reads a candidate's, over
              the chunks published in the seconds after the prune's
              through the horizon's end, against those published from P's
              opening (`parents`; at most HORIZON_MS before) through the
              second before the prune's. It is wrong where that rose by
              more than SWITCH_MARGIN_MS (how worse; else no_worse), its
              cost the rise (lag_ms). What parent_choice charges isn't
              charged again: the seconds after end at the second of the
              node's first wrong parent_choice of the stream in the
              horizon, and a prune that leaves none is set apart (how
              choice), its cost the choice's

A decision of a dishonest viewer isn't judged: the dishonest kinds don't
run the controller's rules honestly. A judge without its truth (a node
with no meter samples in the horizon, a run without arrivals) leaves the
row unjudged (wrong NULL); the report warns of the runs lacking each
truth table.

# Waits

A child's wait for a stream of a swarm runs from a decline (a decline or
silent_decline row) or a shed of it to its next admission anywhere: the
first admitted row naming it as child of the stream in the swarm, of any
node, at or after the decision, or, in the first swarm, a `parents` row
giving it a parent of the stream after it. The declines and sheds that
meet the same admission are one wait, charged once: to the first wrong
one, the time from it to the admission (wait_s); the others' wait_s is 0,
as is that of a decision whose child had a parent of the stream then
other than the deciding node (`parents`, the first swarm's): it wasn't
waiting. A wait that no admission ends by the run's end (its last
decision or sample) is censored: its time to the end is censored_s, its
regret as wait_s's is, and the judged section shows the two and the
censored waits' count (censored) apart.

# The shortfall, at a false decline (rule measured)

The rule lacked S = committed_bps + c - u K; the truth's allowed u0 T,
which the decline's room says covers it. The gap u0 T - u K is the
meter's part, m = u0 max(0, T - K) (its reading below the truth), and the
margin's, g = max(0, (u0 - u) K) (its target scaled below the protocol's:
STRIMS_SIM_MARGIN under 1). S is split between them in proportion, m : g
(meter_bps, margin_bps): a false decline's S is at most u0 T - u K, which
is at most m + g. A decline of rule unmeasured read no capacity: it is
counted apart (rule_unmeasured).

# Roles and fill

A node's role is the scenario's, so every arm of a cell and seed gives a
node the same one: `seed`, a swarm's seed (`hosts`' role); `carrier`, a
viewer whose uplink pays for at least one subscriber of one stream as
admission prices it: INTERIOR_UTILIZATION of its uplink in the cost's
units is at least the stream's rate (series_meta's rate) over its streams
(series_meta's streams; else one more than the greatest the first swarm's
rows name) at PUSH_OVERHEAD; `thin`, a viewer whose uplink can't;
`unknown`, a node without a hosts row, one with a link but no uncontended
meter sample, or a run without a rate. Its uplink in the cost's units is
its link's rate at the start (`hosts`' up_bps; none, unlimited: a
carrier) times the share of its link's charge that is channel bytes, the
meter's and the cost's units: the largest ratio of its truth to its
link's rate at the sample over its uncontended samples, at most 1. That
is its full message's share, which the truth reads before a node's first
near-saturated window (strims-sim's `full_share`), and so the same in
every arm; a share measured since is below it.

A decision's fill is its node's at its last meter sample at or before it:
`filled` where it wrote at least FILL of its truth (scheduler_push's
INTERIOR_UTILIZATION, 0.7: what admission commits of the interior
stream), else `unfilled`, `unknown` without a sample or a truth.

A node-minute is a minute of an honest node's meter samples (each sample
stands for the gap to its next, at most the run's sample interval); a
group's node-minutes are its role's, its fill's and (by phase) its
phase's.

# Regret

A wrong decision's regret is its cost, not its count: each kind's cost
(COST) in its own unit (pushes, wait-s, copy-s, lag-s), summed over the
wrong decisions per node-minute. A wait's regret is its time, censored
or not.

# The sections (SECTIONS)

  judged     by arm, kind, role and fill (and `by`'s dims: cell, phase):
             decisions, judged, wrong, error_rate (wrong / judged), those
             set apart (unmeasured; dishonest: declines and sheds of
             dishonest children; a prune set apart for its choice is
             among decisions, not judged), node_min, unit and regret (the
             kind's cost per node-minute), wrong_rate (wrong decisions per
             node-minute), and per node-minute each cost summed over the
             wrong decisions (wait_s, censored_s, late, missed, copy_s,
             no_copy, lag_s), the censored waits' count (censored), with
             the means depth, queue_ms and reach_s of the wrong decisions
  compare    each arm against `base` (the first arm by name without one),
             over the (cell, seed) pairs both ran, by kind and role (role
             `all` pooling them): each side's regret (in `unit`), its
             change, and their ratio: the arm's over the base's, each
             with one wrong decision's cost added (one_cost: the kind's
             mean cost of a wrong decision over both sides' pairs; 1
             where neither has a cost), with a seed bootstrap interval of
             the ratio (BOOT resamples, each drawing every cell's seeds
             with replacement from its own pairs, so each resample holds
             every cell; the LO-th and HI-th percentiles, sketch
             quantiles); pairs, cells and seeds (the fewest a cell has)
             say what backs it; the wrong decisions per node-minute
             beside. The pseudocount keeps every ratio finite: a kind the
             base never got wrong reads how much the arm's cost is in
             wrong decisions of its own size, where a bare ratio would be
             infinite and rank above every finite rise, and a rise a few
             wrong decisions back is drawn toward 1, where the interval's
             low end alone would still read 1 or infinite. Ranked by the
             ratio, the greatest first, then by its interval's low end
             (each read through the sketch), then KINDS' and ROLES'
             order: a kind whose cost doesn't move reads 1, below every
             one whose cost rose, however many more decisions it got
             wrong
  shortfall  the false declines (rule measured), by arm and role (and
             `by`'s dims): how many, their mean shortfall, meter and
             margin (bps), and the meter's and margin's shares of the
             summed shortfall; rule_unmeasured, the false declines of rule
             unmeasured

A job counts once in each cell and arm the selected experiments label it
with (forecast.jobs_sql).
"""

import math
import random
import sys

from . import engine, forecast, sketch, vocab
from .forecast import REST, Selection, connected  # noqa: F401
from .store_host import q

SECTIONS = ("judged", "compare", "shortfall")
KINDS = ("admit", "decline", "silent_decline", "shed", "no_shed", "seed_copies", "parent_choice", "prune")
ROLES = ("seed", "carrier", "thin", "unknown")
FILLS = ("filled", "unfilled", "unknown")
# The dims `by` may add to the judged and shortfall sections' groups.
BY = ("cell", "phase")

# The plan's horizon, scheduler_seed's WINDOW_PROBE.
HORIZON_MS = 10_000
# strims-sim's STANDING_QUEUE: an uplink queue that waits longer stands.
STANDING_QUEUE_MS = 50
# scheduler_push's SHED_INTERVAL: a node sheds at most this often.
SHED_INTERVAL_MS = 1_000
# scheduler_push's SWITCH_MARGIN: the lead a parent check asks of a
# candidate.
SWITCH_MARGIN_MS = 50
# scheduler_push's DEADLINE_MAX: past it pull is the better bet.
DEADLINE_MAX_MS = 1_000
# scheduler_push's PRUNE_SILENCE: the span without a hit that prunes a
# silent parent.
PRUNE_SILENCE_MS = 1_000
# scheduler_push's INTERIOR_UTILIZATION and EXTRA_UTILIZATION, unscaled:
# room is the share of the truth admission is meant to commit.
INTERIOR_UTILIZATION = 0.7
EXTRA_UTILIZATION = 0.5
# scheduler_push's PUSH_OVERHEAD: a subscriber's cost over the stream's
# rate.
PUSH_OVERHEAD = 1.25
# scheduler_push's INTERIOR_UTILIZATION: a filled link writes this share
# of its truth.
FILL = 0.7
# scheduler_seed's ALLOC_UTILIZATION: the share of the capacity a seed's
# budget spends.
ALLOC_UTILIZATION = 0.7
# The deepest tree a depth walk follows (a loop stops there).
MAX_DEPTH = 64
# The admission rules that read the uplink (strims_ppspp::AdmitRule's
# names), and the one that declines a silent peer.
ADMISSION_RULES = ("measured", "unmeasured")
SILENT_RULE = "silent"
# A seed's rows: an adaptive seed's kinds, the rules only a seed's
# admission takes, and its sheds for moved or given-up copies.
SEED_KINDS = ("holder_joined", "holder_left", "holder_silent", "holder_unserved", "seed_budget", "seed_first_wave",
              "seed_window")
SEED_RULES = ("seed_holder", "seed_barred", "seed_no_copy", "seed_streams_held", "pin")
SEED_SHEDS = ("seed_budget", "holder_left")
COPY_KINDS = ("seed_budget", "seed_first_wave", "seed_window")
CHOICES = ("graft", "switch", "vote", "reset")
# The decision kinds the judges read (the others, push hits and request
# rounds among them, are left out of the session's copy).
READ_KINDS = ("admitted", "rejected", "shed", "parent_choice", "pruned", "push_late", "push_miss", *SEED_KINDS)
# Each judged kind's cost (its regret, over a judged row) and its unit.
WAITED = "coalesce(wait_s, 0) + coalesce(censored_s, 0)"
COST = {"admit": ("late + missed", "pushes"), "decline": (WAITED, "wait-s"), "silent_decline": (WAITED, "wait-s"),
        "shed": (WAITED, "wait-s"), "no_shed": ("late + missed", "pushes"),
        "seed_copies": ("copy_s", "copy-s"), "parent_choice": ("lag_ms / 1000.0", "lag-s"),
        "prune": ("lag_ms / 1000.0", "lag-s")}
# The compare section's resamples, and its generator's seed.
BOOT = 2000
BOOT_SEED = 2026
# The interval's percentiles.
LO, HI = 5, 95
COMPETING = (vocab.kind("competing_start") and "competing_start", vocab.kind("competing_stop") and "competing_stop")
UPLINK_RATE = vocab.kind("uplink_rate") and "uplink_rate"
TAIL = vocab.TAIL
# The truth tables beside the decisions, each with the columns the judges
# read: an empty table of them stands for one the catalog lacks.
TRUTH = {
    "meter_samples": (("t_ms", "BIGINT"), ("node", "BIGINT"), ("avail_bps", "BIGINT"), ("rate_bps", "BIGINT"),
                      ("children", "BIGINT"), ("role", "VARCHAR")),
    "node_bins": (("t_ms", "BIGINT"), ("node", "BIGINT"), ("up_queue_ms", "BIGINT")),
    "parents": (("t_ms", "BIGINT"), ("node", "BIGINT"), ("stream", "BIGINT"), ("parent", "BIGINT"), ("n", "BIGINT")),
    "arrivals": (("t_ms", "BIGINT"), ("node", "BIGINT"), ("seq", "BIGINT"), ("how", "VARCHAR"), ("peer", "BIGINT")),
    "peer_samples": (("t_ms", "BIGINT"), ("node", "BIGINT"), ("peer", "BIGINT"), ("rtt_ms", "BIGINT")),
    "hosts": (("node", "BIGINT"), ("role", "VARCHAR"), ("up_bps", "BIGINT")),
}
# What a run without each optional truth table loses.
LOSES = {
    "node_bins": "their queues are unknown: sheds are judged on rates alone, and no missed shed",
    "parents": "their decliners' depth is unknown, and a wait ends at admissions alone",
    "arrivals": "their parent choices and prunes are unjudged",
    "peer_samples": "their parent choices' round trips read 0",
    "hosts": "their nodes' roles are unknown",
}
DECISION_COLS = ("t_ms", "node", "n", "swarm", "peer", "stream", "kind", "why", "extra", "upload_bps",
                 "committed_bps", "others_bps", "stream_bps", "capacity_bps", "target_permille", "copies", "closed",
                 "action", "runner_up_peer", "parent", "neighbours")


def within(t, x="m.t_ms", horizon=HORIZON_MS):
    """SQL: `x` in the horizon after `t`, (t, t + horizon]."""
    return f"{x} > {t} AND {x} <= {t} + {horizon}"


def tables_sql(sel, have):
    """The statements making the session's copies of the selection's
    tables: dj_sel (the jobs, a row a job and label: forecast.jobs_sql),
    dj_jobs (a row a job: bin_ms, end_ms), dj_dec_all (the decisions of
    READ_KINDS), dj_hostile, dj_dec (those of no dishonest viewer),
    dj_phase (verdict_seconds' phases), dj_rate (series_meta's rate and
    streams, rate_bps and streams), and of each TRUTH table its rows of the
    jobs (dj_<table>), empty where the catalog lacks it (`have`, the
    catalog's tables)."""
    out = [forecast.jobs_sql(sel, "dj_sel")]
    out.append(f"""
CREATE OR REPLACE TEMP TABLE dj_dec_all AS
SELECT d.k, d.src, {", ".join(f"d.{c}" for c in DECISION_COLS)}, coalesce(d.swarm, -1) AS sw
FROM decisions d SEMI JOIN dj_sel s ON s.k = d.k AND s.src = d.src
WHERE d.kind IN ({", ".join(q(k) for k in READ_KINDS)});""")
    for t, cols in TRUTH.items():
        names = ", ".join(f"x.{c}" for c, _ in cols)
        if t in have:
            out.append(f"CREATE OR REPLACE TEMP TABLE dj_{t} AS SELECT x.k, x.src, {names} FROM {t} x "
                       "SEMI JOIN dj_sel s ON s.k = x.k AND s.src = x.src;")
        else:
            typed = ", ".join(f"NULL::{ty} AS {c}" for c, ty in (("k", "VARCHAR"), ("src", "VARCHAR"), *cols))
            out.append(f"CREATE OR REPLACE TEMP TABLE dj_{t} AS SELECT {typed} WHERE false;")
    out.append(f"""
CREATE OR REPLACE TEMP TABLE dj_hostile AS
SELECT DISTINCT v.k, v.src, v.node FROM viewers v SEMI JOIN dj_sel s ON s.k = v.k AND s.src = v.src WHERE v.hostile;
CREATE OR REPLACE TEMP TABLE dj_dec AS FROM dj_dec_all d ANTI JOIN dj_hostile h USING (k, src, node);
CREATE OR REPLACE TEMP TABLE dj_jobs AS
WITH ends AS (
    SELECT k, src, max(t_ms) AS end_ms FROM (
        SELECT k, src, t_ms FROM dj_dec_all UNION ALL SELECT k, src, t_ms FROM dj_meter_samples)
    GROUP BY ALL)
SELECT DISTINCT s.k, s.src, j.bin_ms, e.end_ms FROM dj_sel s JOIN jobs j USING (k, src) LEFT JOIN ends e USING (k, src);
CREATE OR REPLACE TEMP TABLE dj_phase AS
SELECT v.k, v.src, v.sec, v.phase FROM verdict_seconds v SEMI JOIN dj_sel s ON s.k = v.k AND s.src = v.src;
CREATE OR REPLACE TEMP TABLE dj_rate AS
SELECT r.k, r.src, any_value(TRY_CAST(json_extract_string(r.meta, '$.rate') AS DOUBLE)) AS rate_bps,
       any_value(TRY_CAST(json_extract_string(r.meta, '$.streams') AS BIGINT)) AS streams
FROM raw.runs r SEMI JOIN dj_jobs j ON j.k = r.k AND j.src = r.src GROUP BY ALL;
""")
    return "\n".join(out)


def facts_sql():
    """The statements making the facts the judges share:

      dj_streams  k, src, sw, streams (the first swarm's series_meta
                  streams; else, and in another swarm, one more than the
                  greatest stream the swarm's rows name) and cost_bps (the
                  swarm's typical subscriber cost: the median of its
                  nonzero stream_bps)
      dj_seed     k, src, sw, node: the swarms' seeds
      dj_role     k, src, node, role: every honest node's, the scenario's
                  (module docs)
      dj_truth    k, src, node, t_ms, truth_bps, rate_bps, children,
                  contended, link_bps (its link's rate from its uplink_rate
                  steps, NULL before one), dt_ms and fill: the meter
                  samples, the truth the full link's under contention
                  (module docs)
      dj_minutes  k, src, role, fill, phase, node_ms (the node-minutes in
                  ms: an integer, so that sums of them don't depend on
                  their order)
      dj_load     k, src, node, t_ms (the bin's end), bin_ms, up_queue_ms,
                  committed_bps, truth_bps, misses, stood, overcommitted
                  and overloaded: each bin of node_bins (module docs:
                  Overload)
      dj_piv      k, src, node, stream, from_ms, to_ms, parent: each push
                  parent as an interval, [from, to)
      dj_pub      k, src, seq, stream, pub_ms: the first swarm's chunks
      dj_pubsec   k, src, stream, sec, chunks: those published in each
                  second
      dj_lagsec   k, src, node, stream, sec, lag_sum, chunks: each honest
                  node's hold lag (at most DEADLINE_MAX_MS) of each
                  stream's chunks published in each second, summed
    """
    start, stop = COMPETING
    return f"""
CREATE OR REPLACE TEMP TABLE dj_streams AS
SELECT d.k, d.src, d.sw, CASE WHEN d.sw = 0 THEN coalesce(any_value(r.streams), max(d.stream) + 1)
                              ELSE max(d.stream) + 1 END AS streams,
       sketch_quantile(CASE WHEN d.kind IN ('admitted', 'rejected', 'seed_budget') THEN nullif(d.stream_bps, 0) END,
                       50) AS cost_bps
FROM dj_dec_all d LEFT JOIN dj_rate r USING (k, src) GROUP BY d.k, d.src, d.sw;
CREATE OR REPLACE TEMP TABLE dj_seed AS
SELECT DISTINCT k, src, sw, node FROM dj_dec_all
WHERE kind IN ({", ".join(q(k) for k in SEED_KINDS)}) OR why IN ({", ".join(q(r) for r in SEED_RULES)})
   OR (kind = 'shed' AND why IN ({", ".join(q(r) for r in SEED_SHEDS)}))
UNION SELECT DISTINCT k, src, 0, node FROM dj_meter_samples WHERE role = 'seed';
CREATE OR REPLACE TEMP TABLE dj_truth AS
WITH ev AS (
    SELECT e.k, e.src, e.node, e.t_us, e.kind, e.value FROM events e SEMI JOIN dj_jobs j ON j.k = e.k AND j.src = e.src
    WHERE e.kind IN ({q(start)}, {q(stop)}, {q(UPLINK_RATE)})),
spans AS (
    SELECT * FROM (
        SELECT k, src, node, kind, t_us // 1000 AS start_ms,
               lead(t_us // 1000) OVER (PARTITION BY k, src, node ORDER BY t_us, kind) AS stop_ms
        FROM ev WHERE kind IN ({q(start)}, {q(stop)}))
    WHERE kind = {q(start)}),
rates AS (SELECT k, src, node, t_us // 1000 AS t_ms, value AS link_bps FROM ev WHERE kind = {q(UPLINK_RATE)}),
m AS (
    SELECT m.*, EXISTS (SELECT 1 FROM spans s WHERE s.k = m.k AND s.src = m.src AND s.node = m.node
                        AND s.start_ms < m.t_ms AND m.t_ms - 1000 < coalesce(s.stop_ms, m.t_ms + 1)) AS contended
    FROM dj_meter_samples m SEMI JOIN dj_jobs j ON j.k = m.k AND j.src = m.src),
mr AS (
    SELECT m.*, r.link_bps FROM m ASOF LEFT JOIN rates r
    ON r.k = m.k AND r.src = m.src AND r.node = m.node AND m.t_ms >= r.t_ms),
clear AS (SELECT k, src, node, t_ms, avail_bps, link_bps FROM mr WHERE NOT contended AND avail_bps > 0),
whole AS (
    SELECT mr.*, c.avail_bps * coalesce(mr.link_bps / nullif(c.link_bps, 0), 1) AS full_bps
    FROM mr ASOF LEFT JOIN clear c ON c.k = mr.k AND c.src = mr.src AND c.node = mr.node AND mr.t_ms >= c.t_ms),
iv AS (
    SELECT k, src, mode(gap) AS iv_ms FROM (
        SELECT k, src, lead(t_ms) OVER (PARTITION BY k, src, node ORDER BY t_ms) - t_ms AS gap FROM dj_meter_samples)
    WHERE gap > 0 GROUP BY ALL)
SELECT f.k, f.src, f.node, f.t_ms,
       CASE WHEN f.contended AND f.full_bps IS NOT NULL THEN greatest(f.avail_bps, f.full_bps) ELSE f.avail_bps END
           AS truth_bps,
       f.rate_bps, f.children, f.contended, f.link_bps,
       least(coalesce(lead(f.t_ms) OVER (PARTITION BY f.k, f.src, f.node ORDER BY f.t_ms) - f.t_ms, iv.iv_ms),
             iv.iv_ms) AS dt_ms
FROM whole f LEFT JOIN iv USING (k, src);
CREATE OR REPLACE TEMP TABLE dj_truth AS
SELECT *, CASE WHEN truth_bps > 0 AND rate_bps IS NOT NULL
               THEN CASE WHEN rate_bps >= {FILL} * truth_bps THEN 'filled' ELSE 'unfilled' END
               ELSE 'unknown' END AS fill
FROM dj_truth;
CREATE OR REPLACE TEMP TABLE dj_role AS
WITH nodes AS (SELECT DISTINCT k, src, node FROM dj_meter_samples UNION SELECT DISTINCT k, src, node FROM dj_dec),
h AS (
    SELECT k, src, node, true AS hosted, bool_or(role = 'seed') AS seed, any_value(up_bps) AS up_bps FROM dj_hosts
    GROUP BY ALL),
share AS (
    SELECT t.k, t.src, t.node, least(1, max(t.truth_bps / coalesce(t.link_bps, h.up_bps))) AS share
    FROM dj_truth t JOIN h USING (k, src, node)
    WHERE NOT t.contended AND t.truth_bps > 0 AND coalesce(t.link_bps, h.up_bps) > 0
    GROUP BY ALL),
streams AS (
    SELECT r.k, r.src, r.rate_bps, s.streams
    FROM dj_rate r LEFT JOIN dj_streams s ON s.k = r.k AND s.src = r.src AND s.sw = 0)
SELECT n.k, n.src, n.node,
       CASE WHEN h.seed THEN 'seed' WHEN h.hosted IS NULL OR r.rate_bps IS NULL OR r.streams IS NULL THEN 'unknown'
            WHEN h.up_bps IS NULL THEN 'carrier' WHEN s.share IS NULL THEN 'unknown'
            WHEN {INTERIOR_UTILIZATION} * h.up_bps * s.share >= {PUSH_OVERHEAD} * r.rate_bps / r.streams THEN 'carrier'
            ELSE 'thin' END AS role
FROM nodes n LEFT JOIN h USING (k, src, node) LEFT JOIN share s USING (k, src, node) LEFT JOIN streams r USING (k, src)
ANTI JOIN dj_hostile x USING (k, src, node);
CREATE OR REPLACE TEMP TABLE dj_minutes AS
SELECT r.k, r.src, r.role, t.fill, coalesce(p.phase, {q(TAIL)}) AS phase, sum(t.dt_ms) AS node_ms
FROM dj_role r JOIN dj_truth t USING (k, src, node)
LEFT JOIN dj_phase p ON p.k = t.k AND p.src = t.src AND p.sec = t.t_ms // 1000
GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_load AS
WITH b AS (
    SELECT b.k, b.src, b.node, b.t_ms + j.bin_ms AS t_ms, j.bin_ms, b.up_queue_ms
    FROM dj_node_bins b JOIN dj_jobs j USING (k, src) WHERE b.up_queue_ms IS NOT NULL
), bt AS (
    SELECT b.*, t.truth_bps, t.children
    FROM b ASOF LEFT JOIN dj_truth t ON t.k = b.k AND t.src = b.src AND t.node = b.node AND b.t_ms >= t.t_ms
), bc AS (
    SELECT bt.*, coalesce(c.stream_bps, s.cost_bps) AS c
    FROM bt ASOF LEFT JOIN (SELECT k, src, node, t_ms, stream_bps FROM dj_dec_all WHERE sw = 0 AND stream_bps > 0) c
         ON c.k = bt.k AND c.src = bt.src AND c.node = bt.node AND bt.t_ms >= c.t_ms
    LEFT JOIN dj_streams s ON s.k = bt.k AND s.src = bt.src AND s.sw = 0
), bo AS (
    SELECT bc.*, bc.children * bc.c + coalesce(o.others_bps, 0) AS committed_bps
    FROM bc ASOF LEFT JOIN (SELECT k, src, node, t_ms, others_bps FROM dj_dec_all WHERE others_bps IS NOT NULL) o
         ON o.k = bc.k AND o.src = bc.src AND o.node = bc.node AND bc.t_ms >= o.t_ms
), miss AS (
    SELECT b.k, b.src, b.node, b.t_ms, count(*) AS misses
    FROM b JOIN dj_dec_all p ON p.k = b.k AND p.src = b.src AND p.peer = b.node AND p.kind = 'push_miss'
         AND p.t_ms > b.t_ms - b.bin_ms AND p.t_ms <= b.t_ms
    GROUP BY ALL
)
SELECT bo.k, bo.src, bo.node, bo.t_ms, bo.bin_ms, bo.up_queue_ms, bo.committed_bps, bo.truth_bps,
       coalesce(m.misses, 0) AS misses, bo.up_queue_ms > {STANDING_QUEUE_MS} AS stood,
       coalesce(m.misses, 0) > 0 AND bo.committed_bps > {INTERIOR_UTILIZATION} * bo.truth_bps AS overcommitted,
       bo.up_queue_ms > {STANDING_QUEUE_MS}
           OR coalesce(coalesce(m.misses, 0) > 0 AND bo.committed_bps > {INTERIOR_UTILIZATION} * bo.truth_bps, false)
           AS overloaded
FROM bo LEFT JOIN miss m USING (k, src, node, t_ms);
CREATE OR REPLACE TEMP TABLE dj_piv AS
SELECT * FROM (
    SELECT k, src, node, stream, t_ms AS from_ms,
           coalesce(lead(t_ms) OVER (PARTITION BY k, src, node, stream ORDER BY t_ms, n), 9223372036854775807)
               AS to_ms, parent
    FROM dj_parents)
WHERE from_ms < to_ms;
CREATE OR REPLACE TEMP TABLE dj_pub AS
SELECT a.k, a.src, a.seq, a.seq % s.streams AS stream, min(a.t_ms) AS pub_ms
FROM dj_arrivals a JOIN dj_seed d ON d.k = a.k AND d.src = a.src AND d.node = a.node AND d.sw = 0
JOIN dj_streams s ON s.k = a.k AND s.src = a.src AND s.sw = 0
WHERE a.how = 'own' GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_pubsec AS
SELECT k, src, stream, pub_ms // 1000 AS sec, count(*) AS chunks FROM dj_pub GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_lagsec AS
WITH holds AS (SELECT k, src, node, seq, min(t_ms) AS held_ms FROM dj_arrivals GROUP BY ALL)
SELECT n.k, n.src, n.node, p.stream, p.pub_ms // 1000 AS sec,
       sum(least(coalesce(h.held_ms - p.pub_ms, {DEADLINE_MAX_MS}), {DEADLINE_MAX_MS})) AS lag_sum,
       count(*) AS chunks
FROM dj_role n JOIN dj_pub p ON p.k = n.k AND p.src = n.src
LEFT JOIN holds h ON h.k = n.k AND h.src = n.src AND h.node = n.node AND h.seq = p.seq
GROUP BY ALL;
"""


# A judged row's columns, in order: every judge's SELECT gives them.
JUDGED_COLS = ("k", "src", "node", "n", "sw", "t_ms", "kind", "rule", "how", "wrong", "truth_bps", "carried_bps",
               "room_bps", "cost_bps", "wait_s", "censored_s", "depth", "late", "missed", "queue_ms", "copy_s",
               "reach_s", "no_copy", "lag_ms", "shortfall_bps", "meter_bps", "margin_bps")
# The columns beside them that a decline's or shed's rows carry for its
# wait: the child and its stream, whether it had a parent then (had), and
# its next admission (next_ms) and parent (next_parent).
WAIT_COLS = ("child", "stream", "had", "next_ms", "next_parent")


def judged_row(**cols):
    """SQL: a judge's SELECT list, JUDGED_COLS in order, NULL for those
    `cols` doesn't give."""
    return ", ".join(f"{cols.get(c, 'NULL')} AS {c}" for c in JUDGED_COLS)


def horizon_sql(rows, name):
    """SQL: a CTE `name` of `rows`' (k, src, node, n, t_ms) truth and
    carried rate over their horizons (truth_bps, carried_bps), whether
    their uplink was overloaded in a bin of them (overloaded: dj_load) and
    their mean uplink queue (queue_ms)."""
    return f"""{name} AS (
    SELECT d.k, d.src, d.node, d.n, avg(m.truth_bps) AS truth_bps, avg(m.rate_bps) AS carried_bps,
           (SELECT bool_or(b.overloaded) FROM dj_load b WHERE b.k = d.k AND b.src = d.src AND b.node = d.node
                AND {within("d.t_ms", "b.t_ms")}) AS overloaded,
           (SELECT avg(b.up_queue_ms) FROM dj_load b WHERE b.k = d.k AND b.src = d.src AND b.node = d.node
                AND {within("d.t_ms", "b.t_ms")}) AS queue_ms
    FROM {rows} d LEFT JOIN dj_truth m ON m.k = d.k AND m.src = d.src AND m.node = d.node AND {within("d.t_ms")}
    GROUP BY d.k, d.src, d.node, d.n, d.t_ms)"""


def next_sql(rows, name):
    """SQL: a CTE `name` of `rows`' (k, src, node, n, t_ms, child, sw,
    stream) child's next admission (module docs: Waits): whether it had a
    parent of the stream at t other than the deciding node (had: the first
    swarm's `parents`), and its next admission's ms and parent (next_ms,
    next_parent: NULL where it had one at t or got none)."""
    return f"""{name}_adm AS (
    SELECT d.k, d.src, d.node, d.n, arg_min(a.node, a.t_ms) AS next_parent, min(a.t_ms) AS next_ms
    FROM {rows} d JOIN dj_dec_all a ON a.k = d.k AND a.src = d.src AND a.kind = 'admitted' AND a.peer = d.child
         AND a.sw = d.sw AND a.stream = d.stream AND a.t_ms >= d.t_ms
    GROUP BY ALL
), {name}_par AS (
    SELECT d.k, d.src, d.node, d.n,
           bool_or(p.parent IS NOT NULL AND p.parent <> d.node AND p.from_ms <= d.t_ms) AS had,
           arg_min(p.parent, p.from_ms) FILTER (WHERE p.parent IS NOT NULL AND p.from_ms > d.t_ms) AS next_parent,
           min(p.from_ms) FILTER (WHERE p.parent IS NOT NULL AND p.from_ms > d.t_ms) AS next_ms
    FROM {rows} d JOIN dj_piv p ON p.k = d.k AND p.src = d.src AND p.node = d.child AND p.stream = d.stream
         AND d.sw = 0 AND p.to_ms > d.t_ms
    GROUP BY ALL
), {name} AS (
    SELECT d.k, d.src, d.node, d.n, coalesce(p.had, false) AS had,
           CASE WHEN coalesce(p.had, false) THEN NULL
                WHEN p.next_ms IS NULL OR a.next_ms <= p.next_ms THEN a.next_parent ELSE p.next_parent END
               AS next_parent,
           CASE WHEN coalesce(p.had, false) THEN NULL ELSE least(a.next_ms, p.next_ms) END AS next_ms
    FROM {rows} d
    LEFT JOIN {name}_adm a ON a.k = d.k AND a.src = d.src AND a.node = d.node AND a.n = d.n
    LEFT JOIN {name}_par p ON p.k = d.k AND p.src = d.src AND p.node = d.node AND p.n = d.n
)"""


def wait_cols(row="a", par="par"):
    """SQL: the WAIT_COLS of a row `row` whose next admission is CTE
    `par`'s (next_sql)."""
    return (f"{row}.child, {row}.stream, {par}.had, {par}.next_ms, {par}.next_parent")


def pushes_sql(rows, name, lo, hi):
    """SQL: a CTE `name` of `rows`' (k, src, node, n, sw, ...) children's
    late and missed pushes from the node (push_late and push_miss rows
    naming it as the parent, in its swarm) with t_ms in ({lo}, {hi}], SQL
    over `d`."""
    return f"""{name} AS (
    SELECT d.k, d.src, d.node, d.n, count(*) FILTER (WHERE p.kind = 'push_late') AS late,
           count(*) FILTER (WHERE p.kind = 'push_miss') AS missed
    FROM {rows} d JOIN dj_dec_all p ON p.k = d.k AND p.src = d.src AND p.peer = d.node AND p.sw = d.sw
         AND p.kind IN ('push_late', 'push_miss') AND p.t_ms > {lo} AND p.t_ms <= {hi}
    GROUP BY ALL)"""


def admission_sql():
    """The admit and decline judges' rows (module docs), with WAIT_COLS,
    and the shortfall of each false decline."""
    u0 = f"(CASE WHEN a.extra THEN {EXTRA_UTILIZATION} ELSE {INTERIOR_UTILIZATION} END)"
    room = f"({u0} * h.truth_bps - a.committed_bps)"
    roomy = f"({room} >= a.c)"
    apart = "a.c <= 0 OR (a.kind = 'rejected' AND a.dishonest_child)"
    wrong = (f"CASE WHEN {apart} OR h.truth_bps IS NULL OR a.committed_bps IS NULL THEN NULL "
             f"WHEN a.kind = 'admitted' THEN NOT {roomy} ELSE {roomy} END")
    u = "a.target_permille / 1000.0"
    s = f"(a.committed_bps + a.c - {u} * a.capacity_bps)"
    m = f"({u0} * greatest(0, h.truth_bps - a.capacity_bps))"
    g = f"greatest(0, ({u0} - {u}) * a.capacity_bps)"
    split = (f"{wrong} AND a.kind = 'rejected' AND a.why = 'measured' AND a.capacity_bps IS NOT NULL AND {s} > 0 "
             f"AND {m} + {g} > 0")
    return f"""
WITH a AS (
    SELECT d.*, d.peer AS child, coalesce(d.stream_bps, 0) AS c, x.node IS NOT NULL AS dishonest_child
    FROM dj_dec d LEFT JOIN dj_hostile x ON x.k = d.k AND x.src = d.src AND x.node = d.peer
    WHERE d.kind IN ('admitted', 'rejected') AND d.why IN ({", ".join(q(r) for r in ADMISSION_RULES)})
), {horizon_sql("a", "h")}, {next_sql("(SELECT * FROM a WHERE kind = 'rejected')", "par")},
pm AS (
    SELECT a.k, a.src, a.node, a.n, count(*) FILTER (WHERE p.kind = 'push_late') AS late,
           count(*) FILTER (WHERE p.kind = 'push_miss') AS missed
    FROM a JOIN dj_dec_all p ON p.k = a.k AND p.src = a.src AND p.node = a.peer AND p.peer = a.node AND p.sw = a.sw
         AND p.stream = a.stream AND p.kind IN ('push_late', 'push_miss') AND {within("a.t_ms", "p.t_ms")}
    WHERE a.kind = 'admitted' GROUP BY ALL
)
SELECT {judged_row(
        k="a.k", src="a.src", node="a.node", n="a.n", sw="a.sw", t_ms="a.t_ms",
        kind="CASE a.kind WHEN 'admitted' THEN 'admit' ELSE 'decline' END", rule="a.why",
        how=f"CASE WHEN a.c <= 0 THEN 'unmeasured' WHEN a.kind = 'rejected' AND a.dishonest_child "
            f"THEN 'dishonest_child' WHEN {wrong} IS NULL THEN NULL WHEN {roomy} THEN 'room' ELSE 'no_room' END",
        wrong=wrong, truth_bps="h.truth_bps", carried_bps="a.committed_bps", room_bps=room, cost_bps="nullif(a.c, 0)",
        depth="NULL::BIGINT", late="coalesce(pm.late, 0)", missed="coalesce(pm.missed, 0)", queue_ms="h.queue_ms",
        shortfall_bps=f"CASE WHEN {split} THEN {s} END",
        meter_bps=f"CASE WHEN {split} THEN least({s}, {m} + {g}) * {m} / ({m} + {g}) END",
        margin_bps=f"CASE WHEN {split} THEN least({s}, {m} + {g}) * {g} / ({m} + {g}) END")},
       {wait_cols()}
FROM a LEFT JOIN h ON h.k = a.k AND h.src = a.src AND h.node = a.node AND h.n = a.n
LEFT JOIN par ON par.k = a.k AND par.src = a.src AND par.node = a.node AND par.n = a.n
LEFT JOIN pm ON pm.k = a.k AND pm.src = a.src AND pm.node = a.node AND pm.n = a.n
"""


def depth_sql():
    """The statements giving each decline of the first swarm with a next
    parent its depth (dj_adm's depth: the next parent's depth at its time
    less the decliner's at the decline, each a node's hops up its push
    parents to the seed, NULL where a walk doesn't reach it)."""
    return f"""
CREATE OR REPLACE TEMP TABLE dj_walk_start AS
SELECT row_number() OVER () AS id, * FROM (
    SELECT k, src, node, n, 'from' AS side, node AS start, t_ms AS at_ms, stream FROM dj_adm
    WHERE kind = 'decline' AND sw = 0 AND next_parent IS NOT NULL
    UNION ALL
    SELECT k, src, node, n, 'to', next_parent, next_ms, stream FROM dj_adm
    WHERE kind = 'decline' AND sw = 0 AND next_parent IS NOT NULL);
CREATE OR REPLACE TEMP TABLE dj_walk AS
WITH RECURSIVE w(id, k, src, stream, at_ms, cur, hops) AS (
    SELECT id, k, src, stream, at_ms, start, 0 FROM dj_walk_start
    UNION ALL
    SELECT w.id, w.k, w.src, w.stream, w.at_ms, p.parent, w.hops + 1
    FROM w JOIN dj_piv p ON p.k = w.k AND p.src = w.src AND p.node = w.cur AND p.stream = w.stream
         AND p.from_ms <= w.at_ms AND w.at_ms < p.to_ms
    WHERE p.parent IS NOT NULL AND w.hops < {MAX_DEPTH}
)
SELECT s.k, s.src, s.node, s.n, s.side,
       CASE WHEN arg_max(w.cur, w.hops) IN (SELECT node FROM dj_seed d WHERE d.k = s.k AND d.src = s.src AND d.sw = 0)
            THEN max(w.hops) END AS depth
FROM dj_walk_start s JOIN w USING (id) GROUP BY s.k, s.src, s.node, s.n, s.side;
UPDATE dj_adm SET depth = t.depth - f.depth
FROM dj_walk f, dj_walk t
WHERE f.k = dj_adm.k AND f.src = dj_adm.src AND f.node = dj_adm.node AND f.n = dj_adm.n AND f.side = 'from'
  AND t.k = dj_adm.k AND t.src = dj_adm.src AND t.node = dj_adm.node AND t.n = dj_adm.n AND t.side = 'to';
"""


def silent_sql():
    """The silent_decline judge's rows, with WAIT_COLS."""
    return f"""
WITH a AS (
    SELECT d.*, d.peer AS child FROM dj_dec d WHERE d.kind = 'rejected' AND d.why = {q(SILENT_RULE)}
), {next_sql("a", "par")}
SELECT {judged_row(
        k="a.k", src="a.src", node="a.node", n="a.n", sw="a.sw", t_ms="a.t_ms", kind="'silent_decline'",
        rule="a.why", how="CASE WHEN h.node IS NULL THEN 'honest' ELSE 'dishonest' END",
        wrong="CASE WHEN a.peer IS NULL THEN NULL ELSE h.node IS NULL END")},
       {wait_cols()}
FROM a LEFT JOIN dj_hostile h ON h.k = a.k AND h.src = a.src AND h.node = a.peer
LEFT JOIN par ON par.k = a.k AND par.src = a.src AND par.node = a.node AND par.n = a.n
"""


def shed_sql():
    """The shed judge's rows, with WAIT_COLS."""
    kept = "(a.committed_bps - coalesce(a.closed, 1) * a.c)"
    room = f"({INTERIOR_UTILIZATION} * h.truth_bps - {kept})"
    roomy = f"({room} >= a.rank * a.c AND NOT coalesce(h.overloaded, false))"
    wrong = (f"CASE WHEN a.unmeasured OR a.dishonest_child OR h.truth_bps IS NULL OR a.committed_bps IS NULL "
             f"OR a.c IS NULL THEN NULL ELSE {roomy} END")
    return f"""
WITH a0 AS (
    SELECT d.*, d.peer AS child,
           row_number() OVER (PARTITION BY d.k, d.src, d.node, d.sw, d.t_ms ORDER BY d.n) AS rank
    FROM dj_dec d WHERE d.kind = 'shed' AND d.why = 'saturated'
), a AS (
    SELECT a0.*, coalesce(nullif(c.stream_bps, 0), s.cost_bps) AS c,
           a0.committed_bps <= coalesce(a0.others_bps, 0) AS unmeasured, x.node IS NOT NULL AS dishonest_child
    FROM a0 ASOF LEFT JOIN (SELECT * FROM dj_dec_all WHERE kind IN ('admitted', 'rejected') AND stream_bps > 0) c
         ON c.k = a0.k AND c.src = a0.src AND c.node = a0.node AND c.sw = a0.sw AND c.stream = a0.stream
            AND a0.t_ms >= c.t_ms
    LEFT JOIN dj_streams s ON s.k = a0.k AND s.src = a0.src AND s.sw = a0.sw
    LEFT JOIN dj_hostile x ON x.k = a0.k AND x.src = a0.src AND x.node = a0.peer
), {horizon_sql("a", "h")}, {next_sql("a", "par")},
pm AS (
    SELECT a.k, a.src, a.node, a.n, count(*) FILTER (WHERE p.kind = 'push_late') AS late,
           count(*) FILTER (WHERE p.kind = 'push_miss') AS missed
    FROM a JOIN dj_dec_all p ON p.k = a.k AND p.src = a.src AND p.node = a.child AND p.peer = a.node AND p.sw = a.sw
         AND p.stream = a.stream AND p.kind IN ('push_late', 'push_miss') AND {within("a.t_ms", "p.t_ms")}
    GROUP BY ALL
)
SELECT {judged_row(
        k="a.k", src="a.src", node="a.node", n="a.n", sw="a.sw", t_ms="a.t_ms", kind="'shed'", rule="a.why",
        how=f"CASE WHEN a.unmeasured THEN 'unmeasured' WHEN a.dishonest_child THEN 'dishonest_child' "
            f"WHEN {wrong} IS NULL THEN NULL WHEN {roomy} THEN 'room' ELSE 'no_room' END",
        wrong=wrong, truth_bps="h.truth_bps", carried_bps=kept, room_bps=room, cost_bps="a.c",
        late="coalesce(pm.late, 0)", missed="coalesce(pm.missed, 0)", queue_ms="h.queue_ms")},
       {wait_cols()}
FROM a LEFT JOIN h ON h.k = a.k AND h.src = a.src AND h.node = a.node AND h.n = a.n
LEFT JOIN par ON par.k = a.k AND par.src = a.src AND par.node = a.node AND par.n = a.n
LEFT JOIN pm ON pm.k = a.k AND pm.src = a.src AND pm.node = a.node AND pm.n = a.n
"""


def no_shed_sql():
    """The no_shed judge's rows."""
    return f"""
WITH b AS (
    SELECT l.k, l.src, l.node, l.t_ms // l.bin_ms AS n, 0 AS sw, l.t_ms, l.bin_ms, l.up_queue_ms, l.stood,
           l.overcommitted, l.overloaded
    FROM dj_load l ASOF JOIN dj_truth t ON t.k = l.k AND t.src = l.src AND t.node = l.node AND l.t_ms >= t.t_ms
    WHERE t.children > 0
      AND NOT EXISTS (SELECT 1 FROM dj_hostile h WHERE h.k = l.k AND h.src = l.src AND h.node = l.node)
), {pushes_sql("b", "pm", "d.t_ms - d.bin_ms", "d.t_ms")},
shed AS (
    SELECT b.k, b.src, b.node, b.n FROM b SEMI JOIN dj_dec d ON d.k = b.k AND d.src = b.src AND d.node = b.node
        AND d.kind = 'shed' AND d.t_ms > b.t_ms - b.bin_ms - {SHED_INTERVAL_MS} AND d.t_ms <= b.t_ms
)
SELECT {judged_row(
        k="b.k", src="b.src", node="b.node", n="b.n", sw="b.sw", t_ms="b.t_ms", kind="'no_shed'",
        how="CASE WHEN b.stood THEN 'queue' WHEN b.overcommitted THEN 'missed' END",
        wrong="b.overloaded AND s.node IS NULL",
        late="coalesce(pm.late, 0)", missed="coalesce(pm.missed, 0)", queue_ms="b.up_queue_ms")}
FROM b LEFT JOIN pm ON pm.k = b.k AND pm.src = b.src AND pm.node = b.node AND pm.n = b.n
LEFT JOIN shed s ON s.k = b.k AND s.src = b.src AND s.node = b.node AND s.n = b.n
"""


def copies_sql():
    """The seed_copies judge's rows."""
    return f"""
WITH a0 AS (
    SELECT d.*, lead(d.t_ms) OVER (PARTITION BY d.k, d.src, d.node, d.sw ORDER BY d.t_ms, d.n) AS next_ms
    FROM dj_dec d SEMI JOIN dj_seed s USING (k, src, sw, node)
    WHERE d.kind IN ({", ".join(q(k) for k in COPY_KINDS)}) AND d.copies IS NOT NULL
), a AS (
    SELECT a0.*, coalesce(nullif(c.stream_bps, 0), s.cost_bps) AS c, s.streams,
           greatest(1, (SELECT count(DISTINCT x.peer) FROM dj_dec_all x WHERE x.k = a0.k AND x.src = a0.src
                            AND x.node = a0.node AND x.sw = a0.sw AND x.kind IN ('admitted', 'rejected')
                            AND x.t_ms <= a0.t_ms + {HORIZON_MS}),
                    (SELECT max(x.neighbours) FROM dj_dec_all x WHERE x.k = a0.k AND x.src = a0.src
                            AND x.node = a0.node AND x.sw = a0.sw AND x.kind = 'seed_first_wave'
                            AND x.t_ms <= a0.t_ms + {HORIZON_MS})) AS asked,
           least(coalesce(a0.next_ms, j.end_ms), a0.t_ms + {HORIZON_MS}, j.end_ms) AS span_ms
    FROM a0 ASOF LEFT JOIN (SELECT * FROM dj_dec_all WHERE stream_bps > 0) c
         ON c.k = a0.k AND c.src = a0.src AND c.node = a0.node AND c.sw = a0.sw AND a0.t_ms >= c.t_ms
    LEFT JOIN dj_streams s ON s.k = a0.k AND s.src = a0.src AND s.sw = a0.sw
    JOIN dj_jobs j ON j.k = a0.k AND j.src = a0.src
), {horizon_sql("a", "h")},
t AS (
    SELECT a.*, h.truth_bps,
           greatest(1, least(a.asked, floor({ALLOC_UTILIZATION} * h.truth_bps / (a.c * a.streams))))::BIGINT
               AS truth_copies
    FROM a JOIN h ON h.k = a.k AND h.src = a.src AND h.node = a.node AND h.n = a.n
), reach AS (
    SELECT t.k, t.src, t.node, t.n, min(x.t_ms) AS reach_ms
    FROM t JOIN dj_dec x ON x.k = t.k AND x.src = t.src AND x.node = t.node AND x.sw = t.sw
         AND x.kind IN ({", ".join(q(k) for k in COPY_KINDS)}) AND x.copies IS NOT NULL AND x.t_ms > t.t_ms
         AND ((t.copies < t.truth_copies AND x.copies >= t.truth_copies)
              OR (t.copies > t.truth_copies AND x.copies <= t.truth_copies))
    GROUP BY ALL
), nc AS (
    SELECT t.k, t.src, t.node, t.n, count(*) AS no_copy
    FROM t JOIN dj_dec_all x ON x.k = t.k AND x.src = t.src AND x.node = t.node AND x.sw = t.sw
         AND x.kind = 'rejected' AND x.why = 'seed_no_copy' AND x.t_ms >= t.t_ms AND x.t_ms < t.span_ms
    WHERE t.copies < t.truth_copies GROUP BY ALL
)
SELECT {judged_row(
        k="a.k", src="a.src", node="a.node", n="a.n", sw="a.sw", t_ms="a.t_ms", kind="'seed_copies'",
        rule="a.kind",
        how="CASE WHEN t.truth_copies IS NULL THEN NULL WHEN a.copies > t.truth_copies THEN 'above' "
            "WHEN a.copies < t.truth_copies THEN 'below' ELSE 'even' END",
        wrong="CASE WHEN t.truth_copies IS NULL THEN NULL ELSE a.copies <> t.truth_copies END",
        truth_bps="h.truth_bps", carried_bps="h.carried_bps", cost_bps="a.c",
        copy_s="abs(a.copies - t.truth_copies) * (a.span_ms - a.t_ms) / 1000.0",
        reach_s="CASE WHEN a.copies <> t.truth_copies THEN (coalesce(r.reach_ms, j.end_ms) - a.t_ms) / 1000.0 END",
        no_copy="CASE WHEN t.truth_copies IS NULL THEN NULL ELSE coalesce(nc.no_copy, 0) END")},
       a.copies, t.truth_copies
FROM a LEFT JOIN h ON h.k = a.k AND h.src = a.src AND h.node = a.node AND h.n = a.n
LEFT JOIN t ON t.k = a.k AND t.src = a.src AND t.node = a.node AND t.n = a.n
LEFT JOIN reach r ON r.k = a.k AND r.src = a.src AND r.node = a.node AND r.n = a.n
LEFT JOIN nc ON nc.k = a.k AND nc.src = a.src AND nc.node = a.node AND nc.n = a.n
JOIN dj_jobs j ON j.k = a.k AND j.src = a.src
"""


def lag_sql(rows, name):
    """SQL: CTEs of each (k, src, node, n, x) of `rows` (a decision of node
    `node` at t_ms of stream `stream`, and a candidate `x`): `name`, x's
    hindsight lag (module docs: parent_choice), lag_ms, DEADLINE_MAX_MS
    for x NULL (pull) or dishonest (dishonest), NULL for an honest x
    without a hold lag; and `name`_pub, each decision's chunks of its
    stream published in its horizon (chunks)."""
    return f"""{name}_rtt AS (
    SELECT r.k, r.src, r.node, r.n, r.x, p.rtt_ms
    FROM {rows} r ASOF LEFT JOIN dj_peer_samples p
    ON p.k = r.k AND p.src = r.src AND p.node = r.node AND p.peer = r.x AND r.t_ms >= p.t_ms
), {name}_pub AS (
    SELECT r.k, r.src, r.node, r.n, sum(p.chunks) AS chunks
    FROM (SELECT DISTINCT k, src, node, n, t_ms, stream FROM {rows}) r
    JOIN dj_pubsec p ON p.k = r.k AND p.src = r.src AND p.stream = r.stream
         AND p.sec > r.t_ms // 1000 AND p.sec <= (r.t_ms + {HORIZON_MS}) // 1000
    GROUP BY ALL
), {name} AS (
    SELECT r.k, r.src, r.node, r.n, r.x, bool_or(x.node IS NOT NULL) AS dishonest,
           CASE WHEN r.x IS NULL OR bool_or(x.node IS NOT NULL) THEN {DEADLINE_MAX_MS}
                ELSE sum(l.lag_sum) / nullif(sum(l.chunks), 0) + coalesce(any_value(t.rtt_ms), 0) / 2.0 END AS lag_ms
    FROM {rows} r LEFT JOIN dj_lagsec l ON l.k = r.k AND l.src = r.src AND l.node = r.x AND l.stream = r.stream
         AND l.sec > r.t_ms // 1000 AND l.sec <= (r.t_ms + {HORIZON_MS}) // 1000
    LEFT JOIN {name}_rtt t ON t.k = r.k AND t.src = r.src AND t.node = r.node AND t.n = r.n
         AND t.x IS NOT DISTINCT FROM r.x
    LEFT JOIN dj_hostile x ON x.k = r.k AND x.src = r.src AND x.node = r.x
    GROUP BY r.k, r.src, r.node, r.n, r.x
)"""


def choice_sql():
    """The parent_choice judge's rows, with the stream."""
    return f"""
WITH c AS (
    SELECT d.*, CASE WHEN d.action IN ('graft', 'switch') THEN d.peer ELSE d.parent END AS choice
    FROM dj_dec d WHERE d.kind = 'parent_choice' AND d.sw = 0 AND d.action IN ({", ".join(q(a) for a in CHOICES)})
), cand AS (
    SELECT DISTINCT k, src, node, n, t_ms, stream, x FROM (
        SELECT c.*, unnest([c.peer, c.runner_up_peer, c.parent]) AS x FROM c)
    WHERE x IS NOT NULL
), {lag_sql("cand", "lag")},
pc AS (
    SELECT c.k, c.src, c.node, c.n, any_value(l.lag_ms) FILTER (WHERE l.x = c.choice) AS choice_ms,
           bool_or(l.dishonest) FILTER (WHERE l.x = c.choice) AS choice_dishonest,
           bool_or(NOT l.dishonest) AS honest, min(l.lag_ms) FILTER (WHERE NOT l.dishonest) AS best_ms
    FROM c JOIN lag l ON l.k = c.k AND l.src = c.src AND l.node = c.node AND l.n = c.n GROUP BY ALL
)
SELECT {judged_row(
        k="c.k", src="c.src", node="c.node", n="c.n", sw="c.sw", t_ms="c.t_ms", kind="'parent_choice'",
        rule="c.action",
        how=f"CASE WHEN p.chunks IS NULL OR pc.choice_ms IS NULL THEN NULL "
            f"WHEN pc.choice_dishonest THEN CASE WHEN pc.honest THEN 'dishonest_parent' ELSE 'no_honest' END "
            f"WHEN pc.choice_ms - pc.best_ms > {SWITCH_MARGIN_MS} THEN 'later' ELSE 'best' END",
        wrong=f"CASE WHEN p.chunks IS NULL OR pc.choice_ms IS NULL THEN NULL WHEN pc.choice_dishonest THEN pc.honest "
              f"ELSE pc.choice_ms - pc.best_ms > {SWITCH_MARGIN_MS} END",
        lag_ms="pc.choice_ms - pc.best_ms")},
       c.stream
FROM c LEFT JOIN pc ON pc.k = c.k AND pc.src = c.src AND pc.node = c.node AND pc.n = c.n
LEFT JOIN lag_pub p ON p.k = c.k AND p.src = c.src AND p.node = c.node AND p.n = c.n
"""


def prune_sql():
    """The prune judge's rows (module docs), over dj_choice's parent
    choices."""
    how = (f"CASE WHEN u.k IS NULL THEN NULL WHEN dl.delivered IS NULL THEN 'idle' "
           f"WHEN w.to_sec <= w.sec THEN 'choice' WHEN l.before_ms IS NULL OR l.after_ms IS NULL THEN NULL "
           f"WHEN l.after_ms - l.before_ms > {SWITCH_MARGIN_MS} THEN 'worse' ELSE 'no_worse' END")
    return f"""
WITH p AS (
    SELECT d.* FROM dj_dec d WHERE d.kind = 'pruned' AND d.sw = 0
), dl AS (
    SELECT p.k, p.src, p.node, p.n, count(*) AS delivered
    FROM p JOIN dj_arrivals a ON a.k = p.k AND a.src = p.src AND a.node = p.node AND a.peer = p.peer
         AND a.how = 'push' AND a.t_ms > p.t_ms - {PRUNE_SILENCE_MS} AND a.t_ms <= p.t_ms
    JOIN dj_pub b ON b.k = a.k AND b.src = a.src AND b.seq = a.seq AND b.stream = p.stream
    GROUP BY ALL
), op AS (
    SELECT p.k, p.src, p.node, p.n, max(v.from_ms) AS open_ms
    FROM p JOIN dj_piv v ON v.k = p.k AND v.src = p.src AND v.node = p.node AND v.stream = p.stream
         AND v.parent = p.peer AND v.from_ms <= p.t_ms
    GROUP BY ALL
), ch AS (
    SELECT p.k, p.src, p.node, p.n, min(c.t_ms) AS choice_ms
    FROM p JOIN dj_choice c ON c.k = p.k AND c.src = p.src AND c.node = p.node AND c.stream = p.stream AND c.wrong
         AND c.t_ms >= p.t_ms AND c.t_ms <= p.t_ms + {HORIZON_MS}
    GROUP BY ALL
), w AS (
    SELECT p.k, p.src, p.node, p.n, p.stream, p.t_ms // 1000 AS sec,
           greatest(coalesce(op.open_ms, 0), p.t_ms - {HORIZON_MS}) // 1000 AS from_sec,
           least(coalesce(ch.choice_ms, p.t_ms + {HORIZON_MS}), p.t_ms + {HORIZON_MS}) // 1000 AS to_sec
    FROM p LEFT JOIN op ON op.k = p.k AND op.src = p.src AND op.node = p.node AND op.n = p.n
    LEFT JOIN ch ON ch.k = p.k AND ch.src = p.src AND ch.node = p.node AND ch.n = p.n
), l AS (
    SELECT w.k, w.src, w.node, w.n,
           sum(x.lag_sum) FILTER (WHERE x.sec < w.sec) / nullif(sum(x.chunks) FILTER (WHERE x.sec < w.sec), 0)
               AS before_ms,
           sum(x.lag_sum) FILTER (WHERE x.sec > w.sec) / nullif(sum(x.chunks) FILTER (WHERE x.sec > w.sec), 0)
               AS after_ms
    FROM w JOIN dj_lagsec x ON x.k = w.k AND x.src = w.src AND x.node = w.node AND x.stream = w.stream
         AND x.sec >= w.from_sec AND x.sec <= w.to_sec
    GROUP BY ALL
), u AS (SELECT DISTINCT k, src FROM dj_pub)
SELECT {judged_row(
        k="p.k", src="p.src", node="p.node", n="p.n", sw="p.sw", t_ms="p.t_ms", kind="'prune'", rule="p.why",
        how=how, wrong=f"CASE {how} WHEN 'idle' THEN false WHEN 'no_worse' THEN false WHEN 'worse' THEN true END",
        lag_ms="l.after_ms - l.before_ms")}
FROM p JOIN w ON w.k = p.k AND w.src = p.src AND w.node = p.node AND w.n = p.n
LEFT JOIN dl ON dl.k = p.k AND dl.src = p.src AND dl.node = p.node AND dl.n = p.n
LEFT JOIN l ON l.k = p.k AND l.src = p.src AND l.node = p.node AND l.n = p.n
LEFT JOIN u ON u.k = p.k AND u.src = p.src
"""


def waits_sql():
    """The statement making dj_wait: each wait's charge (module docs:
    Waits), the decline or shed row (k, src, node, n) it is charged to,
    with its wait_s (NULL where censored) and censored_s (NULL where not),
    from the decline rows of dj_adm and dj_silent and the rows of
    dj_shed."""
    return """
CREATE OR REPLACE TEMP TABLE dj_wait AS
WITH r AS (
    SELECT k, src, node, n, t_ms, child, sw, stream, wrong, had, next_ms FROM dj_adm WHERE kind = 'decline'
    UNION ALL
    SELECT k, src, node, n, t_ms, child, sw, stream, wrong, had, next_ms FROM dj_silent
    UNION ALL
    SELECT k, src, node, n, t_ms, child, sw, stream, wrong, had, next_ms FROM dj_shed
), c AS (
    SELECT *, row_number() OVER (PARTITION BY k, src, child, sw, stream, next_ms ORDER BY t_ms, node, n) AS i
    FROM r WHERE wrong AND NOT had AND child IS NOT NULL
)
SELECT c.k, c.src, c.node, c.n,
       CASE WHEN c.next_ms IS NOT NULL THEN (c.next_ms - c.t_ms) / 1000.0 END AS wait_s,
       CASE WHEN c.next_ms IS NULL THEN (j.end_ms - c.t_ms) / 1000.0 END AS censored_s
FROM c JOIN dj_jobs j USING (k, src) WHERE c.i = 1;
"""


def judged_sql():
    """The statements making dj_judged, a row a judged decision (or a
    no_shed bin): JUDGED_COLS, with its role, fill and phase."""
    cols = ", ".join(JUDGED_COLS)
    waited = ", ".join(
        "coalesce(w.wait_s, CASE WHEN w.censored_s IS NULL THEN 0 END) AS wait_s" if c == "wait_s"
        else "w.censored_s" if c == "censored_s" else f"r.{c}" for c in JUDGED_COLS)
    return f"""
CREATE OR REPLACE TEMP TABLE dj_adm AS {admission_sql()};
{depth_sql()}
CREATE OR REPLACE TEMP TABLE dj_silent AS {silent_sql()};
CREATE OR REPLACE TEMP TABLE dj_shed AS {shed_sql()};
{waits_sql()}
CREATE OR REPLACE TEMP TABLE dj_copies AS {copies_sql()};
CREATE OR REPLACE TEMP TABLE dj_choice AS {choice_sql()};
CREATE OR REPLACE TEMP TABLE dj_prune AS {prune_sql()};
CREATE OR REPLACE TEMP TABLE dj_rows AS
SELECT {cols} FROM dj_adm WHERE kind = 'admit'
UNION ALL SELECT {waited} FROM dj_adm r LEFT JOIN dj_wait w USING (k, src, node, n) WHERE r.kind = 'decline'
UNION ALL SELECT {waited} FROM dj_silent r LEFT JOIN dj_wait w USING (k, src, node, n)
UNION ALL SELECT {waited} FROM dj_shed r LEFT JOIN dj_wait w USING (k, src, node, n)
UNION ALL ({no_shed_sql()})
UNION ALL SELECT {cols} FROM dj_copies
UNION ALL SELECT {cols} FROM dj_choice
UNION ALL SELECT {cols} FROM dj_prune;
CREATE OR REPLACE TEMP TABLE dj_judged AS
SELECT r.*, coalesce(o.role, 'unknown') AS role, coalesce(t.fill, 'unknown') AS fill,
       coalesce(p.phase, {q(TAIL)}) AS phase
FROM dj_rows r LEFT JOIN dj_role o USING (k, src, node)
ASOF LEFT JOIN dj_truth t ON t.k = r.k AND t.src = r.src AND t.node = r.node AND r.t_ms >= t.t_ms
LEFT JOIN dj_phase p ON p.k = r.k AND p.src = r.src AND p.sec = r.t_ms // 1000;
"""


def catalog_tables(conn):
    """The catalog's tables and views, by name."""
    from . import scoring

    return {t for t, _ in conn.execute(scoring.COLUMNS_SQL).fetchall()}


def prepare(conn, sel):
    """Makes the judged decisions (dj_judged) and the node-minutes
    (dj_minutes) of `sel`'s jobs on `conn`, with this checkout's scoring
    macros in its session (scoring.load), and returns the report's
    warnings: the runs without decisions are left out (a selection of
    none with them refused, query.Refused), and those lacking a truth
    table are named with what they lose."""
    from . import query, scoring

    scoring.load(conn)
    have = catalog_tables(conn)
    query.need(have, "decisions", "meter_samples")
    for s in conn.extract_statements(tables_sql(sel, have)):
        conn.execute(s)
    said = []
    bare = conn.execute("SELECT count(*) FROM (SELECT DISTINCT k, src FROM dj_sel) s "
                        "ANTI JOIN (SELECT DISTINCT k, src FROM dj_dec_all) d USING (k, src)").fetchone()[0]
    if bare:
        said.append(f"decisions: {bare} runs wrote no decisions ({query.knobs_text('decisions')} writes them): left "
                    "out of every section")
        conn.execute("DELETE FROM dj_sel WHERE (k, src) NOT IN (SELECT DISTINCT k, src FROM dj_dec_all)")
        if not conn.execute("SELECT count(*) FROM dj_sel").fetchone()[0]:
            query.need(set(), "decisions")
    for s in conn.extract_statements(facts_sql()):
        conn.execute(s)
    for t, why in LOSES.items():
        n = conn.execute(f"SELECT count(*) FROM (SELECT DISTINCT k, src FROM dj_sel) s "
                         f"ANTI JOIN (SELECT DISTINCT k, src FROM dj_{t}) d USING (k, src)").fetchone()[0]
        if n:
            knobs = query.knobs_text(t)
            said.append(f"decisions: {n} runs have no {t}{f' ({knobs} writes them)' if knobs else ''}: {why}")
    for s in conn.extract_statements(judged_sql()):
        conn.execute(s)
    return said


def group_cols(by):
    unknown = [b for b in by if b not in BY]
    if unknown:
        raise ValueError(f"no dim {', '.join(map(repr, unknown))}: the dims are {', '.join(BY)}")
    return [b for b in BY if b in by]


def order(col, values):
    return f"list_position({list(values)!r}, {col})"


def cost_sql(col="r.kind"):
    """SQL: a judged row's cost (COST), by its kind `col`."""
    return f"CASE {col} {' '.join(f'WHEN {q(k)} THEN {c}' for k, (c, _) in COST.items())} END"


def unit_sql(col="r.kind"):
    """SQL: a kind's cost unit (COST), by its kind `col`."""
    return f"CASE {col} {' '.join(f'WHEN {q(k)} THEN {q(u)}' for k, (_, u) in COST.items())} END"


def judged_section(sel, by=()):
    dims = group_cols(by)
    keys = ["arm", *(["cell"] if "cell" in dims else []), "role", "fill", *(["phase"] if "phase" in dims else [])]
    mins_keys = ", ".join(f"j.{k}" if k in ("arm", "cell") else f"m.{k}" for k in keys)
    rows_keys = ", ".join(f"s.{k}" if k in ("arm", "cell") else f"r.{k}" for k in keys)
    shown = ", ".join(["arm", *(["cell"] if "cell" in dims else []), "kind", "role", "fill",
                       *(["phase"] if "phase" in dims else [])])
    per = lambda x: f"sum({x}) FILTER (WHERE r.wrong) / nullif(any_value(m.node_min), 0)"  # noqa: E731
    mean = lambda x: f"avg({x}) FILTER (WHERE r.wrong)"  # noqa: E731
    phase_ord = forecast_phase_rank("phase") if "phase" in dims else None
    return f"""
WITH mins AS (
    SELECT {mins_keys}, sum(m.node_ms) / 60000.0 AS node_min
    FROM dj_minutes m JOIN dj_sel j USING (k, src) WHERE {forecast.phase_filter(sel, 'm.phase')} GROUP BY ALL
), rows AS (
    SELECT {rows_keys}, r.* EXCLUDE ({", ".join(k for k in keys if k not in ("arm", "cell"))}), s.seed
    FROM dj_judged r JOIN dj_sel s USING (k, src) WHERE {forecast.phase_filter(sel, 'r.phase')}
)
SELECT {", ".join(f"r.{k}" for k in shown.split(", "))}, count(DISTINCT r.k) AS runs, count(*) AS decisions,
       count(r.wrong) AS judged, count(*) FILTER (WHERE r.wrong) AS wrong,
       count(*) FILTER (WHERE r.wrong) / nullif(count(r.wrong), 0) AS error_rate,
       count(*) FILTER (WHERE r.how = 'unmeasured') AS unmeasured,
       count(*) FILTER (WHERE r.how = 'dishonest_child') AS dishonest,
       any_value(m.node_min) AS node_min, any_value({unit_sql()}) AS unit, {per(cost_sql())} AS regret,
       count(*) FILTER (WHERE r.wrong) / nullif(any_value(m.node_min), 0) AS wrong_rate,
       {per("r.wait_s")} AS wait_s, count(r.censored_s) FILTER (WHERE r.wrong) AS censored,
       {per("r.censored_s")} AS censored_s, {mean("r.depth")} AS depth, {per("r.late")} AS late,
       {per("r.missed")} AS missed, {mean("r.queue_ms")} AS queue_ms, {per("r.copy_s")} AS copy_s,
       {mean("r.reach_s")} AS reach_s, {per("r.no_copy")} AS no_copy, {per("r.lag_ms / 1000.0")} AS lag_s
FROM rows r LEFT JOIN mins m USING ({", ".join(keys)})
GROUP BY {", ".join(f"r.{k}" for k in shown.split(", "))}
ORDER BY r.arm, {"r.cell, " if "cell" in dims else ""}{order("r.kind", KINDS)}, {order("r.role", ROLES)},
         {order("r.fill", FILLS)}{f", {phase_ord}" if phase_ord else ""};
"""


def forecast_phase_rank(col):
    whens = " ".join(f"WHEN {q(p)} THEN {i}" for i, p in enumerate(vocab.phases()))
    return f"CASE {col} {whens} ELSE {len(vocab.phases())} END"


def shortfall_section(sel, by=()):
    dims = group_cols(by)
    keys = ["s.arm", *(["s.cell"] if "cell" in dims else []), "r.role", *(["r.phase"] if "phase" in dims else [])]
    split = "r.shortfall_bps IS NOT NULL"
    return f"""
SELECT * FROM (
    SELECT {", ".join(keys)}, count(DISTINCT r.k) AS runs, count(*) FILTER (WHERE {split}) AS declines,
           avg(r.shortfall_bps) AS shortfall_bps, avg(r.meter_bps) AS meter_bps, avg(r.margin_bps) AS margin_bps,
           sum(r.meter_bps) / nullif(sum(r.shortfall_bps), 0) AS meter_share,
           sum(r.margin_bps) / nullif(sum(r.shortfall_bps), 0) AS margin_share,
           count(*) FILTER (WHERE r.rule = 'unmeasured') AS rule_unmeasured
    FROM dj_judged r JOIN dj_sel s USING (k, src)
    WHERE r.kind = 'decline' AND r.wrong AND {forecast.phase_filter(sel, 'r.phase')}
    GROUP BY {", ".join(keys)}
)
ORDER BY arm, {"cell, " if "cell" in dims else ""}{order("role", ROLES)}{
    f", {forecast_phase_rank('phase')}" if "phase" in dims else ""};
"""


def runs_sql(sel):
    """SQL: per label row (arm, cell, seed) and (kind, role), the wrong
    decisions, judged ones and the kind's cost summed over the wrong (in
    millionths of its unit, as integers, so that the sum doesn't depend on
    its order: two arms' equal costs read a ratio of 1 exactly), beside
    the role's node-minutes; role 'all' pools the roles."""
    return f"""
WITH mins AS (
    SELECT j.arm, j.cell, j.seed, m.role, sum(m.node_ms) AS node_ms
    FROM dj_minutes m JOIN dj_sel j USING (k, src) WHERE {forecast.phase_filter(sel, 'm.phase')}
    GROUP BY ALL
), mins_all AS (
    SELECT arm, cell, seed, 'all' AS role, sum(node_ms) AS node_ms FROM mins GROUP BY ALL
), r AS (
    SELECT s.arm, s.cell, s.seed, r.kind, unnest([r.role, 'all']) AS role, r.wrong, {cost_sql()} AS cost
    FROM dj_judged r JOIN dj_sel s USING (k, src) WHERE {forecast.phase_filter(sel, 'r.phase')}
), kinds AS (SELECT DISTINCT kind FROM r)
SELECT m.arm, m.cell, m.seed, k.kind, m.role, m.node_ms / 60000.0 AS node_min,
       count(*) FILTER (WHERE r.wrong) AS wrong, count(r.wrong) AS judged,
       coalesce(sum(round(r.cost * 1000000)::HUGEINT) FILTER (WHERE r.wrong), 0)::DOUBLE / 1000000 AS cost
FROM (SELECT * FROM mins UNION ALL SELECT * FROM mins_all) m CROSS JOIN kinds k
LEFT JOIN r ON r.arm = m.arm AND r.cell = m.cell AND r.seed = m.seed AND r.kind = k.kind AND r.role = m.role
GROUP BY ALL;
"""


class Table:
    """A computed section's columns and rows, as engine.Result offers
    them (names, values, records)."""

    def __init__(self, names, rows):
        self.names = list(names)
        self.rows = [list(r) for r in rows]

    def values(self):
        return [list(r) for r in self.rows]

    def records(self):
        return [dict(zip(self.names, r)) for r in self.rows]


COMPARE_COLS = ("arm", "base", "kind", "role", "unit", "pairs", "cells", "seeds", "base_regret", "regret", "change",
                "one_cost", "ratio", "ratio_lo", "ratio_hi", "base_wrong", "wrong", "wrong_change")


def ratio(x, y):
    """`y` over `x`: 1 where both are 0, infinite where `x` alone is;
    None where either is unknown."""
    if x is None or y is None:
        return None
    if x == 0:
        return 1.0 if y == 0 else math.inf
    return y / x


def compare(rows, base=None):
    """The compare section (module docs) from runs_sql's rows (dicts):
    each arm but `base` against it, a row each (kind, role), by the
    ratio of their regrets with one wrong decision's cost added to each,
    the greatest first."""
    by_arm = {}
    for r in rows:
        by_arm.setdefault(r["arm"], {})[(r["cell"], r["seed"], r["kind"], r["role"])] = r
    arms = sorted(by_arm)
    if not arms:
        return Table(COMPARE_COLS, [])
    base = base or arms[0]
    if base not in by_arm:
        raise ValueError(f"no arm {base!r}: the arms are {', '.join(arms)}")
    out = []
    a = by_arm[base]
    for arm in arms:
        if arm == base:
            continue
        b = by_arm[arm]
        groups = sorted({(kind, role) for (_, _, kind, role) in a.keys() | b.keys()},
                        key=lambda g: (KINDS.index(g[0]) if g[0] in KINDS else len(KINDS), g[1]))
        for kind, role in groups:
            pairs = sorted({(c, s) for (c, s, k, r) in a if (k, r) == (kind, role)}
                           & {(c, s) for (c, s, k, r) in b if (k, r) == (kind, role)})
            if not pairs:
                continue
            cells = sorted({c for c, _ in pairs})
            seeds_of = {c: [s for x, s in pairs if x == c] for c in cells}

            def total(side, picked, field):
                return sum(side[(c, s, kind, role)][field] or 0 for c, s in picked)

            def rate(side, picked, field, plus=0.0):
                den = total(side, picked, "node_min")
                return (total(side, picked, field) + plus) / den if den else None

            wrongs = total(a, pairs, "wrong") + total(b, pairs, "wrong")
            one = (total(a, pairs, "cost") + total(b, pairs, "cost")) / wrongs if wrongs else 0.0
            rng = random.Random(f"{BOOT_SEED}:{arm}:{kind}:{role}")
            boots = []
            for _ in range(BOOT):
                picked = [(c, rng.choice(seeds_of[c])) for c in cells for _ in seeds_of[c]]
                x = ratio(rate(a, picked, "cost", one), rate(b, picked, "cost", one))
                if x is not None:
                    boots.append(x)
            lo, hi = (sketch.quantile(boots, LO), sketch.quantile(boots, HI)) if boots else (None, None)
            x, y = rate(a, pairs, "cost"), rate(b, pairs, "cost")
            xw, yw = rate(a, pairs, "wrong"), rate(b, pairs, "wrong")
            out.append([arm, base, kind, role, COST.get(kind, (None, None))[1], len(pairs), len(cells),
                        min(len(v) for v in seeds_of.values()), x, y, None if x is None or y is None else y - x,
                        one, ratio(rate(a, pairs, "cost", one), rate(b, pairs, "cost", one)), lo, hi, xw, yw,
                        None if xw is None or yw is None else yw - xw])

    def rank(r):
        # Read through the sketch, so that ratios a float's rounding
        # alone sets apart tie.
        down = lambda v: (v is None, -sketch.floor(float(v)) if v is not None else 0)  # noqa: E731
        at = lambda v, vs: vs.index(v) if v in vs else len(vs)  # noqa: E731
        return (r[0], *down(r[12]), *down(r[13]), at(r[2], KINDS), at(r[3], (*ROLES, "all")))

    out.sort(key=rank)
    return Table(COMPARE_COLS, out)


def report(sel, sections=SECTIONS, base=None, by=(), conn=None, say=None, warn=None):
    """Each section's result over `sel`'s jobs (module docs), in order;
    each of prepare's warnings to `warn` (a list's append, say: the
    command's --json carries them), by default stderr."""
    unknown = [s for s in sections if s not in SECTIONS]
    if unknown:
        raise ValueError(f"no section {', '.join(map(repr, unknown))}: the sections are {', '.join(SECTIONS)}")
    group_cols(by)
    out = {}
    with connected(conn) as c:
        for w in prepare(c, sel):
            (warn or (lambda m: print(m, file=sys.stderr)))(w)
        for s in sections:
            if say:
                say(s)
            if s == "judged":
                out[s] = engine.run(c, judged_section(sel, by))
            elif s == "shortfall":
                out[s] = engine.run(c, shortfall_section(sel, by))
            else:
                out[s] = compare(engine.run(c, runs_sql(sel)).records(), base)
    return out


def report_text(results):
    """The report's text: each section's table."""
    out = []
    for name, r in results.items():
        out.append(f"## {name}\n")
        out.append(engine.render_table(r.names, [[forecast.fmt(v) for v in row] for row in r.values()]))
        out.append("\n")
    return "".join(out)
