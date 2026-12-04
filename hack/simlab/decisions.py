# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Decision regret: every swarm-controller decision of the `decisions`
table (strims-sim's STRIMS_SIM_DECISIONS=1) judged against the run's
truth, read from the catalog through simlab.engine: what the node could
upload (`meter_samples`' avail_bps) and what it wrote (its rate_bps), its
queues (`node_bins`), its push trees (`parents`), every node's holds
(`arrivals`), its channels' round trips (`peer_samples`), the viewers
(`viewers`: which are dishonest), the competing uploads and uplink steps
(`events`) and the run's phases (`verdict_seconds`).

  Selection      simlab.forecast's: experiments, cells and arm labels
                 (globs), seeds, arm names by label glob (`names`), the
                 phases kept (`phases`: the phase of a decision's second,
                 REST, 'all' or a list) and the runs by their verdict
                 (`collapsed`)
  report(sel, sections=SECTIONS, base=None, by=(), conn=None, say=None,
         warn=None) -> {section: Result}
  report_text(results) -> str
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

A node's queue in a bin of `node_bins` is its uplink queue's wait at the
bin's end (up_queue_ms) plus the median wait of the pushes it wrote in the
bin (push_wait_p50_ms, 0 for none): what a push queued then waits before
it leaves the uplink. It *stood* where it passes PUSH_STALE_MS
(scheduler_push's PUSH_STALE, 1 s): past it a provider drops the pushes
it queued, as stale.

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
              room where u0 T - committed_bps >= c. c is the row's
              stream_bps (a subscriber's cost, the stream's rate times
              PUSH_OVERHEAD), else the swarm's typical cost (the median of
              its rows' nonzero stream_bps): a row before a span was
              stored reads 0. A decline with room is wrong, as is an admit
              without. The cost of a wrong decline: the declined child's
              time to a parent of the stream (parent_s, below) and the
              depth it added (depth: its next parent's depth in the
              stream's tree less the decliner's, the first swarm's alone,
              where `parents` names the trees); of a wrong admit: the
              admitted child's late and missed pushes from the node in
              the horizon (its push_late and push_miss rows naming the
              node: late, missed) and the node's mean uplink queue then
              (queue_ms)
  silent_decline
              a rejected row of rule silent: wrong where the peer was
              honest (no dishonest viewer: viewers.hostile). Cost: its
              time to a parent
  shed        a shed for a saturated uplink (why saturated), each closed
              child a row. The rule closes enough subscribers to bring its
              committed push (the row's committed_bps, before the shed)
              under its interior target of its capacity; the truth's,
              under INTERIOR_UTILIZATION of T. Of an action's `closed`
              rows (its node, swarm and ms, by n), the i-th is wrong where
              u0 T - (committed_bps - closed c) >= i c and the queue
              didn't stand in the horizon: the node had room to keep i of
              those it closed. c is the node's latest admission row's
              stream_bps of the stream, else the swarm's typical cost.
              Cost: its children's late and missed pushes from it in the
              horizon (late, missed), and the closed child's time to a
              parent
  no_shed     each bin of `node_bins` in which the node had children
              (meter_samples' children at its last sample, the first
              swarm's) and its queue stood, with no shed by it in the bin
              or the SHED_INTERVAL_MS before it (scheduler_push's
              SHED_INTERVAL, the most often a node sheds): a missed shed,
              always wrong; every bin with children is judged, so its
              error rate is the share of them. Cost: its children's late
              and missed pushes from it in the bin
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
              (those after the decision's, through its end), of X's first hold
              of the chunk (`arrivals`) less its publication (the seed's
              own hold), at most DEADLINE_MAX_MS (scheduler_push's
              DEADLINE_MAX: past it pull is the better bet; a chunk X
              never held reads it), plus half the node's latest round
              trip to X (`peer_samples`' rtt_ms, 0 without one). The
              choice is wrong where another candidate's lag is shorter by
              more than SWITCH_MARGIN_MS (scheduler_push's SWITCH_MARGIN,
              the lead a parent check asks of a candidate). Cost: the
              choice's lag over the best (lag_ms)
  prune       a pruned row of the first swarm: the replacement is the
              node's next parent of the stream within the horizon
              (`parents`), else pull, whose lag is DEADLINE_MAX_MS. The
              prune is false where the pruned parent's hindsight lag
              beats the replacement's by more than SWITCH_MARGIN_MS.
              Cost: the replacement's lag over the pruned parent's
              (lag_ms)

A decision of a dishonest viewer isn't judged: the dishonest kinds don't
run the controller's rules honestly. A judge without its truth (a node
with no meter samples in the horizon, a run without arrivals) leaves the
row unjudged (wrong NULL); the report warns of the runs lacking each
truth table.

The time to a parent (parent_s) of a child and stream from t: 0 where the
child had a parent of the stream at t (`parents`, the first swarm's),
else the time to its next one, the first of an admitted row naming it as
child of the stream (any node, any swarm) and a `parents` row giving it a
parent; censored at the run's end (its last decision or sample).

# The shortfall, at a false decline (rule measured)

The rule lacked S = committed_bps + c - u K; the truth's allowed u0 T,
which the decline's room says covers it. The gap u0 T - u K is the
meter's part, m = u0 max(0, T - K) (its reading below the truth), and the
margin's, g = max(0, (u0 - u) K) (its target scaled below the protocol's:
STRIMS_SIM_MARGIN under 1). S is split between them in proportion, m : g
(meter_bps, margin_bps): a false decline's S is at most u0 T - u K, which
is at most m + g. A decline of rule unmeasured read no capacity: it is
counted apart (unmeasured).

# Roles and fill

A node's role in a swarm: `seed`, the swarm's seed (an adaptive seed's
rows, a pin's, or the first swarm's seed in meter_samples); `relay`, a
node that admitted a child of the swarm; `leaf`, every other. A decision's
fill is its node's at its last meter sample at or before it: `filled`
where it wrote at least FILL of its truth (scheduler_push's
INTERIOR_UTILIZATION, 0.7: what admission commits of the interior
stream), else `unfilled`, `unknown` without a sample or a truth.

A node-minute is a minute of a node's meter samples (each sample stands
for the gap to its next, at most the run's sample interval), in each role
it has (a swarm each); a group's node-minutes are its role's, its fill's
and (by phase) its phase's.

# The sections (SECTIONS)

  judged     by arm, kind, role and fill (and `by`'s dims: cell, phase):
             decisions, judged, wrong, error_rate (wrong / judged),
             node_min, regret (wrong decisions per node-minute), and per
             node-minute each cost summed over the wrong decisions
             (parent_s, late, missed, copy_s, no_copy, lag_s), with the
             means depth, queue_ms and reach_s of the wrong decisions
  compare    each arm against `base` (the first arm by name without one),
             over the (cell, seed) pairs both ran, by kind and role (role
             `all` pooling them): regret and the kind's cost (COST, per
             node-minute, summed over the pairs' wrong decisions over
             their node-minutes) of each side, their difference, and a
             seed bootstrap interval of it (BOOT resamples of the seeds
             with replacement, each with every cell of its pairs; the 5th
             and 95th percentiles, sketch quantiles), ordered by the
             regret's rise
  shortfall  the false declines (rule measured), by arm and role (and
             `by`'s dims): how many, their mean shortfall, meter and
             margin (bps), and the meter's and margin's shares of the
             summed shortfall; unmeasured, the false declines of rule
             unmeasured

A job counts once in each cell and arm the selected experiments label it
with (forecast.jobs_sql).
"""

import random
import sys

from . import engine, forecast, sketch, vocab
from .forecast import REST, Selection, connected  # noqa: F401
from .store_host import q

SECTIONS = ("judged", "compare", "shortfall")
KINDS = ("admit", "decline", "silent_decline", "shed", "no_shed", "seed_copies", "parent_choice", "prune")
ROLES = ("seed", "relay", "leaf")
FILLS = ("filled", "unfilled", "unknown")
# The dims `by` may add to the judged and shortfall sections' groups.
BY = ("cell", "phase")

# The plan's horizon, scheduler_seed's WINDOW_PROBE.
HORIZON_MS = 10_000
# scheduler_push's PUSH_STALE: a queue past it drops the pushes it holds.
PUSH_STALE_MS = 1_000
# scheduler_push's SHED_INTERVAL: a node sheds at most this often.
SHED_INTERVAL_MS = 1_000
# scheduler_push's SWITCH_MARGIN: the lead a parent check asks of a
# candidate.
SWITCH_MARGIN_MS = 50
# scheduler_push's DEADLINE_MAX: past it pull is the better bet.
DEADLINE_MAX_MS = 1_000
# scheduler_push's INTERIOR_UTILIZATION and EXTRA_UTILIZATION, unscaled:
# room is the share of the truth admission is meant to commit.
INTERIOR_UTILIZATION = 0.7
EXTRA_UTILIZATION = 0.5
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
# Each judged kind's cost in the compare section, and its unit.
COST = {"admit": ("late + missed", "pushes"), "decline": ("parent_s", "s"), "silent_decline": ("parent_s", "s"),
        "shed": ("late + missed", "pushes"), "no_shed": ("late + missed", "pushes"),
        "seed_copies": ("copy_s", "copy-s"), "parent_choice": ("lag_ms / 1000.0", "s"),
        "prune": ("lag_ms / 1000.0", "s")}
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
    "node_bins": (("t_ms", "BIGINT"), ("node", "BIGINT"), ("up_queue_ms", "BIGINT"), ("push_wait_p50_ms", "BIGINT")),
    "parents": (("t_ms", "BIGINT"), ("node", "BIGINT"), ("stream", "BIGINT"), ("parent", "BIGINT"), ("n", "BIGINT")),
    "arrivals": (("t_ms", "BIGINT"), ("node", "BIGINT"), ("seq", "BIGINT"), ("how", "VARCHAR")),
    "peer_samples": (("t_ms", "BIGINT"), ("node", "BIGINT"), ("peer", "BIGINT"), ("rtt_ms", "BIGINT")),
}
# What a run without each optional truth table loses.
LOSES = {
    "node_bins": "their queues are unknown: admissions and sheds are judged on rates alone, and no missed shed",
    "parents": "their decliners' depth is unknown, and the time to a parent reads admissions alone",
    "arrivals": "their parent choices and prunes are unjudged",
    "peer_samples": "their parent choices' round trips read 0",
}
DECISION_COLS = ("t_ms", "node", "n", "swarm", "peer", "stream", "kind", "why", "extra", "upload_bps",
                 "committed_bps", "stream_bps", "capacity_bps", "target_permille", "copies", "closed", "action",
                 "runner_up_peer", "parent", "neighbours")


def within(t, x="m.t_ms", horizon=HORIZON_MS):
    """SQL: `x` in the horizon after `t`, (t, t + horizon]."""
    return f"{x} > {t} AND {x} <= {t} + {horizon}"


def tables_sql(sel, have):
    """The statements making the session's copies of the selection's
    tables: dj_sel (the jobs, a row a job and label: forecast.jobs_sql),
    dj_jobs (a row a job: bin_ms, end_ms), dj_dec_all (the decisions of
    READ_KINDS), dj_hostile, dj_dec (those of no dishonest viewer), and of
    each TRUTH table its rows of the jobs (dj_<table>), empty where the
    catalog lacks it (`have`, the catalog's tables)."""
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
""")
    return "\n".join(out)


def facts_sql():
    """The statements making the facts the judges share:

      dj_streams  k, src, sw, streams (one more than the greatest stream
                  the swarm's rows name) and cost_bps (the swarm's typical
                  subscriber cost: the median of its nonzero stream_bps)
      dj_seed     k, src, sw, node: the swarms' seeds
      dj_role     k, src, sw, node, role: every honest node that decided
                  in a swarm
      dj_truth    k, src, node, t_ms, truth_bps, rate_bps, children, dt_ms
                  and fill: the meter samples, the truth the full link's
                  under contention (module docs)
      dj_minutes  k, src, role, fill, phase, node_ms (the node-minutes in
                  ms: an integer, so that sums of them don't depend on
                  their order)
      dj_queue    k, src, node, t_ms (the bin's end), bin_ms, up_queue_ms,
                  queue_ms (module docs)
      dj_piv      k, src, node, stream, from_ms, to_ms, parent: each push
                  parent as an interval, [from, to)
      dj_pub      k, src, seq, stream, pub_ms: the first swarm's chunks
      dj_lagsec   k, src, node, stream, sec, lag_sum, chunks: each node's
                  hold lag (at most DEADLINE_MAX_MS) of each stream's
                  chunks published in each second, summed
    """
    start, stop = COMPETING
    return f"""
CREATE OR REPLACE TEMP TABLE dj_streams AS
SELECT k, src, sw, max(stream) + 1 AS streams,
       sketch_quantile(CASE WHEN kind IN ('admitted', 'rejected', 'seed_budget') THEN nullif(stream_bps, 0) END, 50)
           AS cost_bps
FROM dj_dec_all GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_seed AS
SELECT DISTINCT k, src, sw, node FROM dj_dec_all
WHERE kind IN ({", ".join(q(k) for k in SEED_KINDS)}) OR why IN ({", ".join(q(r) for r in SEED_RULES)})
   OR (kind = 'shed' AND why IN ({", ".join(q(r) for r in SEED_SHEDS)}))
UNION SELECT DISTINCT k, src, 0, node FROM dj_meter_samples WHERE role = 'seed';
CREATE OR REPLACE TEMP TABLE dj_role AS
SELECT d.k, d.src, d.sw, d.node,
       CASE WHEN bool_or(s.node IS NOT NULL) THEN 'seed' WHEN bool_or(d.kind = 'admitted') THEN 'relay'
            ELSE 'leaf' END AS role
FROM dj_dec d LEFT JOIN dj_seed s USING (k, src, sw, node) GROUP BY ALL;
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
       f.rate_bps, f.children, f.contended,
       least(coalesce(lead(f.t_ms) OVER (PARTITION BY f.k, f.src, f.node ORDER BY f.t_ms) - f.t_ms, iv.iv_ms),
             iv.iv_ms) AS dt_ms
FROM whole f LEFT JOIN iv USING (k, src);
CREATE OR REPLACE TEMP TABLE dj_truth AS
SELECT *, CASE WHEN truth_bps > 0 AND rate_bps IS NOT NULL
               THEN CASE WHEN rate_bps >= {FILL} * truth_bps THEN 'filled' ELSE 'unfilled' END
               ELSE 'unknown' END AS fill
FROM dj_truth;
CREATE OR REPLACE TEMP TABLE dj_minutes AS
SELECT r.k, r.src, r.role, t.fill, coalesce(p.phase, {q(TAIL)}) AS phase, sum(t.dt_ms) AS node_ms
FROM dj_role r JOIN dj_truth t USING (k, src, node)
LEFT JOIN dj_phase p ON p.k = t.k AND p.src = t.src AND p.sec = t.t_ms // 1000
GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_queue AS
SELECT b.k, b.src, b.node, b.t_ms + j.bin_ms AS t_ms, j.bin_ms, b.up_queue_ms,
       b.up_queue_ms + coalesce(b.push_wait_p50_ms, 0) AS queue_ms
FROM dj_node_bins b JOIN dj_jobs j USING (k, src) WHERE b.up_queue_ms IS NOT NULL;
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
CREATE OR REPLACE TEMP TABLE dj_lagsec AS
WITH holds AS (SELECT k, src, node, seq, min(t_ms) AS held_ms FROM dj_arrivals GROUP BY ALL),
nodes AS (SELECT DISTINCT k, src, node FROM dj_role WHERE sw = 0)
SELECT n.k, n.src, n.node, p.stream, p.pub_ms // 1000 AS sec,
       sum(least(coalesce(h.held_ms - p.pub_ms, {DEADLINE_MAX_MS}), {DEADLINE_MAX_MS})) AS lag_sum,
       count(*) AS chunks
FROM nodes n JOIN dj_pub p ON p.k = n.k AND p.src = n.src
LEFT JOIN holds h ON h.k = n.k AND h.src = n.src AND h.node = n.node AND h.seq = p.seq
GROUP BY ALL;
"""


# A judged row's columns, in order: every judge's SELECT gives them.
JUDGED_COLS = ("k", "src", "node", "n", "sw", "t_ms", "kind", "rule", "how", "wrong", "truth_bps", "carried_bps",
               "room_bps", "cost_bps", "parent_s", "depth", "late", "missed", "queue_ms", "copy_s", "reach_s",
               "no_copy", "lag_ms", "shortfall_bps", "meter_bps", "margin_bps")


def judged_row(**cols):
    """SQL: a judge's SELECT list, JUDGED_COLS in order, NULL for those
    `cols` doesn't give."""
    return ", ".join(f"{cols.get(c, 'NULL')} AS {c}" for c in JUDGED_COLS)


def horizon_sql(rows, name):
    """SQL: a CTE `name` of `rows`' (k, src, node, n, t_ms) truth and
    carried rate over their horizons (truth_bps, carried_bps), the most
    their queues stood (queue_max_ms) and their mean uplink queue
    (queue_ms)."""
    return f"""{name} AS (
    SELECT d.k, d.src, d.node, d.n, avg(m.truth_bps) AS truth_bps, avg(m.rate_bps) AS carried_bps,
           (SELECT max(b.queue_ms) FROM dj_queue b WHERE b.k = d.k AND b.src = d.src AND b.node = d.node
                AND {within("d.t_ms", "b.t_ms")}) AS queue_max_ms,
           (SELECT avg(b.up_queue_ms) FROM dj_queue b WHERE b.k = d.k AND b.src = d.src AND b.node = d.node
                AND {within("d.t_ms", "b.t_ms")}) AS queue_ms
    FROM {rows} d LEFT JOIN dj_truth m ON m.k = d.k AND m.src = d.src AND m.node = d.node AND {within("d.t_ms")}
    GROUP BY d.k, d.src, d.node, d.n, d.t_ms)"""


def parent_sql(rows, name):
    """SQL: a CTE `name` of `rows`' (k, src, node, n, t_ms, child, sw,
    stream) time to a parent (parent_s: module docs) and the child's next
    parent and when (next_parent, next_ms; NULL where it had one at t or
    got none)."""
    return f"""{name}_adm AS (
    SELECT d.k, d.src, d.node, d.n, arg_min(a.node, a.t_ms) AS next_parent, min(a.t_ms) AS next_ms
    FROM {rows} d JOIN dj_dec_all a ON a.k = d.k AND a.src = d.src AND a.kind = 'admitted' AND a.peer = d.child
         AND a.sw = d.sw AND a.stream = d.stream AND a.t_ms >= d.t_ms
    GROUP BY ALL
), {name}_par AS (
    SELECT d.k, d.src, d.node, d.n,
           bool_or(p.parent IS NOT NULL AND p.from_ms <= d.t_ms) AS had,
           arg_min(p.parent, p.from_ms) FILTER (WHERE p.parent IS NOT NULL AND p.from_ms > d.t_ms) AS next_parent,
           min(p.from_ms) FILTER (WHERE p.parent IS NOT NULL AND p.from_ms > d.t_ms) AS next_ms
    FROM {rows} d JOIN dj_piv p ON p.k = d.k AND p.src = d.src AND p.node = d.child AND p.stream = d.stream
         AND d.sw = 0 AND p.to_ms > d.t_ms
    GROUP BY ALL
), {name} AS (
    SELECT d.k, d.src, d.node, d.n,
           CASE WHEN coalesce(p.had, false) THEN 0
                ELSE (coalesce(least(a.next_ms, p.next_ms), j.end_ms) - d.t_ms) / 1000.0 END AS parent_s,
           CASE WHEN coalesce(p.had, false) THEN NULL
                WHEN p.next_ms IS NULL OR a.next_ms <= p.next_ms THEN a.next_parent ELSE p.next_parent END
               AS next_parent,
           CASE WHEN coalesce(p.had, false) THEN NULL ELSE least(a.next_ms, p.next_ms) END AS next_ms
    FROM {rows} d JOIN dj_jobs j USING (k, src)
    LEFT JOIN {name}_adm a ON a.k = d.k AND a.src = d.src AND a.node = d.node AND a.n = d.n
    LEFT JOIN {name}_par p ON p.k = d.k AND p.src = d.src AND p.node = d.node AND p.n = d.n
)"""


def pushes_sql(rows, name, lo, hi):
    """SQL: a CTE `name` of `rows`' (k, src, node, n, sw, ...) children's
    late and missed pushes from the node (push_late and push_miss rows
    naming it as the parent) with t_ms in ({lo}, {hi}], SQL over `d`; an
    optional `only_child` column of `rows` limits them to one child and
    its stream."""
    return f"""{name} AS (
    SELECT d.k, d.src, d.node, d.n, count(*) FILTER (WHERE p.kind = 'push_late') AS late,
           count(*) FILTER (WHERE p.kind = 'push_miss') AS missed
    FROM {rows} d JOIN dj_dec_all p ON p.k = d.k AND p.src = d.src AND p.peer = d.node AND p.sw = d.sw
         AND p.kind IN ('push_late', 'push_miss') AND p.t_ms > {lo} AND p.t_ms <= {hi}
         AND (d.only_child IS NULL OR (p.node = d.only_child AND p.stream = d.stream))
    GROUP BY ALL)"""


def admission_sql():
    """The admit and decline judges' rows (module docs), and the
    shortfall of each false decline."""
    u0 = f"(CASE WHEN a.extra THEN {EXTRA_UTILIZATION} ELSE {INTERIOR_UTILIZATION} END)"
    room = f"({u0} * h.truth_bps - a.committed_bps)"
    roomy = f"({room} >= a.c)"
    wrong = (f"CASE WHEN h.truth_bps IS NULL OR a.committed_bps IS NULL OR a.c IS NULL THEN NULL "
             f"WHEN a.kind = 'admitted' THEN NOT {roomy} ELSE {roomy} END")
    u = "a.target_permille / 1000.0"
    s = f"(a.committed_bps + a.c - {u} * a.capacity_bps)"
    m = f"({u0} * greatest(0, h.truth_bps - a.capacity_bps))"
    g = f"greatest(0, ({u0} - {u}) * a.capacity_bps)"
    split = (f"a.kind = 'rejected' AND a.why = 'measured' AND a.capacity_bps IS NOT NULL AND {s} > 0 "
             f"AND {m} + {g} > 0")
    return f"""
WITH a AS (
    SELECT d.*, d.peer AS child, NULL::BIGINT AS only_child,
           coalesce(nullif(d.stream_bps, 0), s.cost_bps) AS c
    FROM dj_dec d LEFT JOIN dj_streams s USING (k, src, sw)
    WHERE d.kind IN ('admitted', 'rejected') AND d.why IN ({", ".join(q(r) for r in ADMISSION_RULES)})
), {horizon_sql("a", "h")}, {parent_sql("(SELECT * FROM a WHERE kind = 'rejected')", "par")},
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
        how=f"CASE WHEN {wrong} IS NULL THEN NULL WHEN {roomy} THEN 'room' ELSE 'no_room' END",
        wrong=wrong, truth_bps="h.truth_bps", carried_bps="a.committed_bps", room_bps=room, cost_bps="a.c",
        parent_s="par.parent_s", depth="NULL::BIGINT", late="coalesce(pm.late, 0)", missed="coalesce(pm.missed, 0)",
        queue_ms="h.queue_ms",
        shortfall_bps=f"CASE WHEN {split} THEN {s} END",
        meter_bps=f"CASE WHEN {split} THEN least({s}, {m} + {g}) * {m} / ({m} + {g}) END",
        margin_bps=f"CASE WHEN {split} THEN least({s}, {m} + {g}) * {g} / ({m} + {g}) END")},
       par.next_parent, par.next_ms, a.peer AS child, a.stream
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
    """The silent_decline judge's rows."""
    return f"""
WITH a AS (
    SELECT d.*, d.peer AS child FROM dj_dec d WHERE d.kind = 'rejected' AND d.why = {q(SILENT_RULE)}
), {parent_sql("a", "par")}
SELECT {judged_row(
        k="a.k", src="a.src", node="a.node", n="a.n", sw="a.sw", t_ms="a.t_ms", kind="'silent_decline'",
        rule="a.why", how="CASE WHEN h.node IS NULL THEN 'honest' ELSE 'dishonest' END",
        wrong="CASE WHEN a.peer IS NULL THEN NULL ELSE h.node IS NULL END", parent_s="par.parent_s")}
FROM a LEFT JOIN dj_hostile h ON h.k = a.k AND h.src = a.src AND h.node = a.peer
LEFT JOIN par ON par.k = a.k AND par.src = a.src AND par.node = a.node AND par.n = a.n
"""


def shed_sql():
    """The shed and no_shed judges' rows."""
    kept = "(a.committed_bps - coalesce(a.closed, 1) * a.c)"
    room = f"({INTERIOR_UTILIZATION} * h.truth_bps - {kept})"
    roomy = f"({room} >= a.rank * a.c AND NOT coalesce(h.queue_max_ms > {PUSH_STALE_MS}, false))"
    wrong = f"CASE WHEN h.truth_bps IS NULL OR a.committed_bps IS NULL OR a.c IS NULL THEN NULL ELSE {roomy} END"
    return f"""
WITH a0 AS (
    SELECT d.*, d.peer AS child, NULL::BIGINT AS only_child,
           row_number() OVER (PARTITION BY d.k, d.src, d.node, d.sw, d.t_ms ORDER BY d.n) AS rank
    FROM dj_dec d WHERE d.kind = 'shed' AND d.why = 'saturated'
), a AS (
    SELECT a0.*, coalesce(nullif(c.stream_bps, 0), s.cost_bps) AS c
    FROM a0 ASOF LEFT JOIN (SELECT * FROM dj_dec_all WHERE kind IN ('admitted', 'rejected') AND stream_bps > 0) c
         ON c.k = a0.k AND c.src = a0.src AND c.node = a0.node AND c.sw = a0.sw AND c.stream = a0.stream
            AND a0.t_ms >= c.t_ms
    LEFT JOIN dj_streams s ON s.k = a0.k AND s.src = a0.src AND s.sw = a0.sw
), {horizon_sql("a", "h")}, {parent_sql("a", "par")},
{pushes_sql("a", "pm", "d.t_ms", f"d.t_ms + {HORIZON_MS}")}
SELECT {judged_row(
        k="a.k", src="a.src", node="a.node", n="a.n", sw="a.sw", t_ms="a.t_ms", kind="'shed'", rule="a.why",
        how=f"CASE WHEN {wrong} IS NULL THEN NULL WHEN {roomy} THEN 'room' ELSE 'no_room' END", wrong=wrong,
        truth_bps="h.truth_bps", carried_bps=kept, room_bps=room,
        cost_bps="a.c", parent_s="par.parent_s", late="coalesce(pm.late, 0)", missed="coalesce(pm.missed, 0)",
        queue_ms="h.queue_ms")}
FROM a LEFT JOIN h ON h.k = a.k AND h.src = a.src AND h.node = a.node AND h.n = a.n
LEFT JOIN par ON par.k = a.k AND par.src = a.src AND par.node = a.node AND par.n = a.n
LEFT JOIN pm ON pm.k = a.k AND pm.src = a.src AND pm.node = a.node AND pm.n = a.n
UNION ALL
SELECT * FROM (
    WITH b AS (
        SELECT q.k, q.src, q.node, q.t_ms // q.bin_ms AS n, 0 AS sw, q.t_ms, q.bin_ms, q.queue_ms, q.up_queue_ms,
               NULL::BIGINT AS only_child, NULL::BIGINT AS stream
        FROM dj_queue q ASOF JOIN dj_truth t ON t.k = q.k AND t.src = q.src AND t.node = q.node AND q.t_ms >= t.t_ms
        WHERE t.children > 0
          AND NOT EXISTS (SELECT 1 FROM dj_hostile h WHERE h.k = q.k AND h.src = q.src AND h.node = q.node)
    ), {pushes_sql("b", "pm", "d.t_ms - d.bin_ms", "d.t_ms")},
    shed AS (
        SELECT b.k, b.src, b.node, b.n FROM b SEMI JOIN dj_dec d ON d.k = b.k AND d.src = b.src AND d.node = b.node
            AND d.kind = 'shed' AND d.t_ms > b.t_ms - b.bin_ms - {SHED_INTERVAL_MS} AND d.t_ms <= b.t_ms
    )
    SELECT {judged_row(
            k="b.k", src="b.src", node="b.node", n="b.n", sw="b.sw", t_ms="b.t_ms", kind="'no_shed'",
            how=f"CASE WHEN b.queue_ms > {PUSH_STALE_MS} THEN 'stood' END",
            wrong=f"b.queue_ms > {PUSH_STALE_MS} AND s.node IS NULL",
            late="coalesce(pm.late, 0)", missed="coalesce(pm.missed, 0)", queue_ms="b.up_queue_ms")}
    FROM b LEFT JOIN pm ON pm.k = b.k AND pm.src = b.src AND pm.node = b.node AND pm.n = b.n
    LEFT JOIN shed s ON s.k = b.k AND s.src = b.src AND s.node = b.node AND s.n = b.n
)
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
    """SQL: a CTE `name` of each (k, src, node, n, x) of `rows` (a
    decision of node `node` at t_ms of stream `stream`, and a candidate
    `x`): x's hindsight lag (module docs: parent_choice), lag_ms, NULL
    without a chunk published in the horizon or for x NULL (pull, which
    reads DEADLINE_MAX_MS)."""
    return f"""{name}_rtt AS (
    SELECT r.k, r.src, r.node, r.n, r.x, p.rtt_ms
    FROM {rows} r ASOF LEFT JOIN dj_peer_samples p
    ON p.k = r.k AND p.src = r.src AND p.node = r.node AND p.peer = r.x AND r.t_ms >= p.t_ms
), {name} AS (
    SELECT r.k, r.src, r.node, r.n, r.x,
           CASE WHEN r.x IS NULL THEN {DEADLINE_MAX_MS}
                ELSE sum(l.lag_sum) / nullif(sum(l.chunks), 0) + coalesce(any_value(t.rtt_ms), 0) / 2.0 END AS lag_ms,
           sum(l.chunks) AS chunks
    FROM {rows} r LEFT JOIN dj_lagsec l ON l.k = r.k AND l.src = r.src AND l.node = r.x AND l.stream = r.stream
         AND l.sec > r.t_ms // 1000 AND l.sec <= (r.t_ms + {HORIZON_MS}) // 1000
    LEFT JOIN {name}_rtt t ON t.k = r.k AND t.src = r.src AND t.node = r.node AND t.n = r.n
         AND t.x IS NOT DISTINCT FROM r.x
    GROUP BY r.k, r.src, r.node, r.n, r.x
)"""


def parent_choice_sql():
    """The parent_choice and prune judges' rows."""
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
           min(l.lag_ms) AS best_ms, sum(l.chunks) FILTER (WHERE l.x = c.choice) AS chunks
    FROM c JOIN lag l ON l.k = c.k AND l.src = c.src AND l.node = c.node AND l.n = c.n GROUP BY ALL
)
SELECT {judged_row(
        k="c.k", src="c.src", node="c.node", n="c.n", sw="c.sw", t_ms="c.t_ms", kind="'parent_choice'",
        rule="c.action",
        how=f"CASE WHEN pc.chunks IS NULL THEN NULL WHEN pc.choice_ms - pc.best_ms > {SWITCH_MARGIN_MS} THEN 'later' "
            "ELSE 'best' END",
        wrong=f"CASE WHEN pc.chunks IS NULL THEN NULL ELSE pc.choice_ms - pc.best_ms > {SWITCH_MARGIN_MS} END",
        lag_ms="pc.choice_ms - pc.best_ms")}
FROM c LEFT JOIN pc ON pc.k = c.k AND pc.src = c.src AND pc.node = c.node AND pc.n = c.n
UNION ALL
SELECT * FROM (
    WITH p AS (
        SELECT d.*, (SELECT arg_min(v.parent, v.from_ms) FROM dj_piv v WHERE v.k = d.k AND v.src = d.src
                         AND v.node = d.node AND v.stream = d.stream AND v.parent IS NOT NULL
                         AND v.from_ms >= d.t_ms AND v.from_ms <= d.t_ms + {HORIZON_MS}) AS next_parent
        FROM dj_dec d WHERE d.kind = 'pruned' AND d.sw = 0
    ), cand AS (
        SELECT k, src, node, n, t_ms, stream, peer AS x FROM p
        UNION ALL SELECT k, src, node, n, t_ms, stream, next_parent FROM p
    ), {lag_sql("cand", "lag")},
    pr AS (
        SELECT p.k, p.src, p.node, p.n, any_value(a.lag_ms) AS pruned_ms, any_value(b.lag_ms) AS next_ms,
               any_value(a.chunks) AS chunks
        FROM p JOIN lag a ON a.k = p.k AND a.src = p.src AND a.node = p.node AND a.n = p.n AND a.x = p.peer
        JOIN lag b ON b.k = p.k AND b.src = p.src AND b.node = p.node AND b.n = p.n
             AND b.x IS NOT DISTINCT FROM p.next_parent
        GROUP BY ALL
    )
    SELECT {judged_row(
            k="p.k", src="p.src", node="p.node", n="p.n", sw="p.sw", t_ms="p.t_ms", kind="'prune'", rule="p.why",
            how=f"CASE WHEN pr.chunks IS NULL THEN NULL WHEN pr.next_ms - pr.pruned_ms > {SWITCH_MARGIN_MS} "
                "THEN 'pruned_sooner' ELSE 'replaced' END",
            wrong=f"CASE WHEN pr.chunks IS NULL THEN NULL ELSE pr.next_ms - pr.pruned_ms > {SWITCH_MARGIN_MS} END",
            lag_ms="pr.next_ms - pr.pruned_ms")}
    FROM p LEFT JOIN pr ON pr.k = p.k AND pr.src = p.src AND pr.node = p.node AND pr.n = p.n
)
"""


def judged_sql():
    """The statements making dj_judged, a row a judged decision (or a
    no_shed bin): JUDGED_COLS, with its role, fill and phase."""
    cols = ", ".join(JUDGED_COLS)
    return f"""
CREATE OR REPLACE TEMP TABLE dj_adm AS {admission_sql()};
{depth_sql()}
CREATE OR REPLACE TEMP TABLE dj_copies AS {copies_sql()};
CREATE OR REPLACE TEMP TABLE dj_rows AS
SELECT {cols} FROM dj_adm
UNION ALL ({silent_sql()})
UNION ALL ({shed_sql()})
UNION ALL SELECT {cols} FROM dj_copies
UNION ALL ({parent_choice_sql()});
CREATE OR REPLACE TEMP TABLE dj_judged AS
SELECT r.*, coalesce(o.role, 'leaf') AS role, coalesce(t.fill, 'unknown') AS fill,
       coalesce(p.phase, {q(TAIL)}) AS phase
FROM dj_rows r LEFT JOIN dj_role o USING (k, src, sw, node)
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
       any_value(m.node_min) AS node_min,
       count(*) FILTER (WHERE r.wrong) / nullif(any_value(m.node_min), 0) AS regret,
       {per("r.parent_s")} AS parent_s, {mean("r.depth")} AS depth, {per("r.late")} AS late,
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
           count(*) FILTER (WHERE r.rule = 'unmeasured') AS unmeasured
    FROM dj_judged r JOIN dj_sel s USING (k, src)
    WHERE r.kind = 'decline' AND r.wrong AND {forecast.phase_filter(sel, 'r.phase')}
    GROUP BY {", ".join(keys)}
)
ORDER BY arm, {"cell, " if "cell" in dims else ""}{order("role", ROLES)}{
    f", {forecast_phase_rank('phase')}" if "phase" in dims else ""};
"""


def runs_sql(sel):
    """SQL: per label row (arm, cell, seed) and (kind, role), the wrong
    decisions, judged ones and the kind's cost summed over the wrong,
    beside the role's node-minutes; role 'all' pools the roles."""
    cost = " ".join(f"WHEN {q(k)} THEN {c}" for k, (c, _) in COST.items())
    return f"""
WITH mins AS (
    SELECT j.arm, j.cell, j.seed, m.role, sum(m.node_ms) AS node_ms
    FROM dj_minutes m JOIN dj_sel j USING (k, src) WHERE {forecast.phase_filter(sel, 'm.phase')}
    GROUP BY ALL
), mins_all AS (
    SELECT arm, cell, seed, 'all' AS role, sum(node_ms) AS node_ms FROM mins GROUP BY ALL
), r AS (
    SELECT s.arm, s.cell, s.seed, r.kind, unnest([r.role, 'all']) AS role, r.wrong,
           CASE r.kind {cost} END AS cost
    FROM dj_judged r JOIN dj_sel s USING (k, src) WHERE {forecast.phase_filter(sel, 'r.phase')}
), kinds AS (SELECT DISTINCT kind FROM r)
SELECT m.arm, m.cell, m.seed, k.kind, m.role, m.node_ms / 60000.0 AS node_min,
       count(*) FILTER (WHERE r.wrong) AS wrong, count(r.wrong) AS judged,
       coalesce(sum(r.cost) FILTER (WHERE r.wrong), 0) AS cost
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


COMPARE_COLS = ("arm", "base", "kind", "role", "pairs", "seeds", "base_regret", "regret", "regret_change",
                "regret_lo", "regret_hi", "cost_unit", "base_cost", "cost", "cost_change", "cost_lo", "cost_hi")


def compare(rows, base=None):
    """The compare section (module docs) from runs_sql's rows (dicts):
    each arm but `base` against it, a row each (kind, role), by the
    regret's rise, the greatest first."""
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
            seeds = sorted({s for _, s in pairs})
            cells_of = {s: [c for c, x in pairs if x == s] for s in seeds}

            def rates(picked, side, field):
                num = sum(side[(c, s, kind, role)][field] for s in picked for c in cells_of[s])
                den = sum(side[(c, s, kind, role)]["node_min"] or 0 for s in picked for c in cells_of[s])
                return num / den if den else None

            def change(picked, field):
                x, y = rates(picked, a, field), rates(picked, b, field)
                return None if x is None or y is None else y - x

            rng = random.Random(f"{BOOT_SEED}:{arm}:{kind}:{role}")
            boots = {"wrong": [], "cost": []}
            for _ in range(BOOT):
                picked = [rng.choice(seeds) for _ in seeds]
                for f in boots:
                    d = change(picked, f)
                    if d is not None:
                        boots[f].append(d)
            ci = {f: (sketch.quantile(v, LO), sketch.quantile(v, HI)) if v else (None, None) for f, v in boots.items()}
            out.append([arm, base, kind, role, len(pairs), len(seeds), rates(seeds, a, "wrong"),
                        rates(seeds, b, "wrong"), change(seeds, "wrong"), *ci["wrong"], COST.get(kind, (None, None))[1],
                        rates(seeds, a, "cost"), rates(seeds, b, "cost"), change(seeds, "cost"), *ci["cost"]])
    out.sort(key=lambda r: (r[0], -(r[8] if r[8] is not None else float("-inf")), r[2], r[3]))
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
