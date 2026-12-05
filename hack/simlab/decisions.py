# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""Decision regret: every swarm-controller decision of the `decisions`
table (strims-sim's STRIMS_SIM_DECISIONS=1) judged against the run's
truth, read from the catalog through simlab.engine: what the node could
upload (`meter_samples`' avail_bps) and what it wrote (its rate_bps), what
its uplink carried and its queue (`node_bins`), its push trees
(`parents`), every node's holds (`arrivals`), its channels' round trips
(`peer_samples`), the hosts
(`hosts`: the seeds, each one's uplink), the viewers (`viewers`: which are
dishonest), the pushes each child got and missed (`decisions`' push_hit,
push_miss and push_late rows), the stream's rate (the run's series_meta),
the competing uploads and uplink steps (`events`) and the run's phases
(`verdict_seconds`).

  Selection      simlab.forecast's: experiments, cells and arm labels
                 (globs), seeds, arm names by label glob (`names`), the
                 phases kept (`phases`: the phase of a decision's second,
                 REST, 'all' or a list) and the runs by their verdict
                 (`collapsed`)
  report(sel, sections=SECTIONS, base=None, by=(), conn=None, say=None,
         warn=None) -> {section: Result}
  report_text(results) -> str
                 each judge's standing (STANDING), then each section's
                 table
  standing_text(indent="  ", width=72) -> str
  compare(rows, base=None) -> Table
                 the compare section from runs_sql's rows
  prepare(conn, sel) -> [warning]
                 the judged decisions (dj_judged, a row each) and the
                 node-minutes (dj_minutes) on a connection

hack/sim-db/simdb.py decisions-report prints the report.

Every judge holds to three tests, and its standing on each is given
below (Standing):

  (a) each cost counts once, across all judges: a missed push, a second
      of a child's wait, a chunk's lag is charged to one wrong decision;
  (b) a decision is wrong only where the protocol's own rule, reading the
      truth in place of the node's estimates, would have decided
      otherwise;
  (c) the cost is net of what the alternative, the decision that rule
      would have made, would have lost.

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
avail_bps, rounded to a whole bps. A node's share of its link and its
rate limit don't move with a competing upload, so this is the link's
figure where its rate holds.

A decision is judged over the HORIZON_MS after it: the mean of the
node's samples in (t, t + HORIZON_MS] (T, the truth; R, what it carried).
HORIZON_MS is the plan's 10 s, scheduler_seed's WINDOW_PROBE: the span an
adaptive seed holds a window before it probes for another copy, so a
decision is judged over the span the controller itself takes to revisit
one. The truth is the link's, which no decision moves, so the horizon
after a decision is no hindsight; what the node's peers did after it is
(Availability).

A subscriber's cost c is a row's own stream_bps (the stream's rate times
PUSH_OVERHEAD), else the node's latest row's before it giving one (by n,
the node's own order of its decisions), else the swarm's typical cost
(the median of its rows' nonzero stream_bps). A node's other swarms' push
is its rows' others_bps the same way. Read at a time rather than at a
decision of the node (a bin's end, another node's decision), each is the
node's last row of the latest ms at or before it giving one, of the first
swarm: a row of another swarm counts the first swarm's push among its
others.

# Overload

The shed rule (scheduler_push's shed) runs where the node's uplink was
busy SHED_UTILIZATION of its window or more (the share of its meter's
window, BUSY_WINDOW_MS, with data queued) and its committed push exceeds
INTERIOR_UTILIZATION of its capacity. The truth's rule reads the
uplink's true busy share in place of the node's reading, and the truth in
place of its capacity.

A bin of `node_bins` (ending at t) was busy the share of its time its
uplink carried: the bytes the link carried for the node in it (up_bytes,
its pure acknowledgements' and SACKs' in: the link's charge) over what
the link's rate carries in a bin (the latest uplink_rate level at or
before the bin's start, else `hosts`' up_bps), plus, where its truth
sample (the node's first meter sample at or after t, whose second holds
it) was contended, the competing upload's share of the full link (1 -
avail_bps / the truth), at most 1, in thousandths (busy_bin): the full
link is the truth under a competing upload, as the meter's is, and the
link is busy carrying either. A server's busy share is its utilization,
and the uplink is the node's server. The busy share at t (busy_permille)
is the mean of busy_bin over the node's bins ending in the
BUSY_WINDOW_MS to t, the protocol's window. A node is busy at a time where
its latest bin ending in the bin before it is busy SHED_UTILIZATION or
more; one without a bin then has no busy truth, nor one without its
link's rate or its bins' bytes.

A bin was overloaded where busy while the node's committed push
exceeded INTERIOR_UTILIZATION of its truth: its children (meter_samples'
at its last sample at or before t, the first swarm's) at a subscriber's
cost c plus its other swarms' push, against the truth at that sample
(excess_bps, the committed push past that target). That target is what
admission commits of a link and what the shed rule brings the committed
push under: a busy uplink whose committed push the truth's target covers
is busy with what closing a subscriber doesn't relieve (a competing
upload, pull answers: a closed subscriber's pushes turn into pulls), and
the rule reading the truth closes no one. A standing queue or a child's
missed push isn't the rule's gate: a queue stands behind any burst, and a
child misses the pushes of chunks its parent got late.

# Charged once

A missed push is a push_miss row counted against the stream's open
parent (`counted`; every one where the catalog lacks the column) that
the parent dropped: it held the chunk (its first hold, `arrivals`) early
enough that its push, written at once, would have crossed the path (half
the child's latest round trip to it, `peer_samples`, 0 without one) before
the child released the chunk to pull (the row's ms), so the push waited
in its queue: dropped there past PUSH_STALE, or written late. A chunk the
parent held later reached it late from upstream, and no decision of the
parent's would have pushed it in time; a run without arrivals, or a row
without its chunk, counts every counted row. A push_late row is a push
released to pull past its deadline, which follows its chunk's push_miss
of the same child and parent: it is no second miss, and late counts the
missed pushes one followed. Each missed
push is charged to at most one decision: the latest admit or shed by its
parent of its child, swarm and stream before it (the last of its ms by
n), within the horizon, where that one was wrong. A miss no wrong admit
or shed owns is free, and a missed shed is charged free misses alone.

A child's waiting second is charged once (Waits); a refused graft's
parentless seconds once, to the first wrong decision that caused them; a
chunk's lag once: a wrong parent choice's chunks end at the node's next
wrong choice of the stream, and a prune's after it at the first wrong
choice, wrong refused graft or charged wait of its node and stream.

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
              alone, where `parents` names the trees). Of a wrong admit:
              the admitted child's missed pushes the admit is charged
              (missed, late among them: Charged once), less those
              declining it would have lost (lost: its pushes from the node
              in the swarm and stream, push_hit rows, in (t, t +
              ALT_WAIT_MS]: a declined child goes without the decliner's
              pushes until its next parent's, at most its next parent
              check, PARENT_CHECK_INTERVAL_MS on, and that graft's answer,
              OPEN_TIMEOUT_MS after), at least 0; beside it the node's
              mean uplink queue then (queue_ms)
  silent_decline
              a rejected row of rule silent (a peer that announced
              nothing it was pushed): the rule reading the truth declines
              a dishonest peer (viewers.hostile; how dishonest, right) and
              answers an honest one as admission would, so it is wrong
              where the peer was honest and the node had room for it
              (u0 T - committed_bps >= c, the row's committed_bps and
              stream_bps; how honest; else no_room); a row with no cost is
              unmeasured. Cost: its wait
  shed        a shed for a saturated uplink (why saturated), each closed
              child a row. The rule (scheduler_push's shed) runs where its
              uplink is busy past its shed target, and closes n =
              ceil(excess s / c) subscribers, at least 1 and at most those
              it closed, excess its committed push (the row's
              committed_bps, before the shed) past its interior target of
              its capacity and s its children's share of it (committed
              less others_bps, over committed), extra streams first, then
              the newest. The truth's rule: the node busy at the shed
              (Overload; without a busy truth, as the node read it, busy),
              and n_T from the excess past INTERIOR_UTILIZATION of T, none
              without one. Of an action's rows (its node, swarm and ms, by
              n: the rule's order), the i-th is wrong where i > n_T (how
              room, or not_saturated where the uplink wasn't busy; else
              excess). A shed whose
              committed_bps reads no subscriber's cost (at most its
              others_bps) is unmeasured, as above, and the shed of a
              dishonest child is set apart (how dishonest_child), no
              regret, as its decline is. Its cost is the closed child's:
              its wait for a new parent of the stream (below), and its
              missed pushes from the node of the stream after the shed it
              is charged (late, missed: the pushes the shed cut off),
              never the kept children's
  no_shed     each bin of `node_bins` in which the node had children
              (meter_samples' children at its last sample, the first
              swarm's), of an honest node whose protocol runs the shed
              rule (not an adaptive seed, whose copies' rows show it runs
              its budget's check instead, nor a pinned node: its pin
              answers), with no shed by it in the bin or the
              SHED_INTERVAL_MS before it (scheduler_push's SHED_INTERVAL,
              the most often a node sheds): wrong where the bin was
              overloaded (how excess), a missed shed; busy but within the
              target is right (how no_excess), as is a bin not busy; one
              without a busy truth or, busy, without a truth is unjudged.
              The rule reading the truth would have closed n_T
              of its children (as a shed's, from excess_bps, at most its
              children), taken from its children of the stream trees at
              the bin's end (`parents`) in the rule's order: streams but
              its interior one (that of its latest admission at the
              interior target, extra false) first, then the newest. Cost:
              the kept children's free misses of its pushes in the next
              bin (missed, late among them), what closing those would have
              saved, less the closed ones' pushes from it then (lost),
              what they would have gone without, at least 0
  seed_copies an adaptive seed's seed_budget, seed_first_wave and
              seed_window rows (the copies in effect after each). The
              truth pays for floor(floor(max(0, ALLOC_UTILIZATION T -
              others) / c) / S) copies of S streams (scheduler_seed's
              budget: ALLOC_UTILIZATION of the capacity less its other
              swarms' push, in subscribers at a subscriber's cost, over
              the swarm's S streams; c and others the row's own, else the
              seed's latest row's before it), at least 1, at most the
              neighbours (the peers that had asked the seed for a stream
              by t + HORIZON_MS, or its first wave's neighbours if more).
              Copies above or below that are wrong (how: above, below).
              Cost: copy-seconds off (copy_s: the copies' distance from
              the truth's times the time to the seed's next such row, at
              most the horizon), the time to reach the truth's copies
              (reach_s: to its first later row at or past them, else the
              run's end) and, while below, its SeedNoCopy declines until
              its next row (no_copy: rejected rows of rule seed_no_copy)
  parent_choice
              a parent check that chose (action graft, switch, vote or
              reset), the first swarm's alone, but a graft its peer
              refused (refused_graft's): its candidates are the peer it
              asked or voted for, the runner-up and the open parent, each
              counted where it would have taken the node (below:
              Availability); its choice is the peer at a graft or a
              switch that peer took, the open parent it kept at a vote, a
              reset or a switch its peer refused. A candidate's lag is
              the lag it would give the node as its parent (below: A
              parent's lag); a dishonest one's is DEADLINE_MAX_MS
              (scheduler_push's DEADLINE_MAX: past it pull is the better
              bet): it pushes nothing its child can use, which pulls past
              its deadline. The rule (scheduler_push's parent check)
              grafts the best candidate, and with an open parent switches
              to a candidate that beats the parent by its margin
              (SWITCH_MARGIN_MS, scheduler_push's SWITCH_MARGIN, or a
              quarter of the parent's lag if more) at SWITCH_CHECKS checks
              in a row, never within SWITCH_HOLD_MS of the parent's open;
              its reset ends a run of votes where no candidate beats the
              parent. The truth's choice: at a graft, the best counted
              candidate; at a vote, the parent (a vote keeps it whatever
              the candidates read); at a switch, the best counted rival
              where it beats the parent by the margin, else the parent;
              at a reset, the same where the check would have been the
              run's SWITCH_CHECKS-th (votes + 1) outside the hold (how
              held where inside), else the parent. A choice is wrong
              where its lag exceeds the truth's choice's by more than the
              margin (SWITCH_MARGIN_MS at a graft): how later, or
              dishonest_parent where the choice was dishonest (with no
              counted honest candidate, no_honest, right); else best, or
              vote. Cost: the node's own lag over the truth's choice's,
              at least 0 (lag_ms), for each chunk of the stream published
              from the second after its own through the end of its span
              (chunks): the choice's tenure (the node's next parent of the
              stream that isn't it), its next wrong choice of the stream,
              the horizon or the run's end, whichever comes first. The
              node's own lag is its mean hold lag of those chunks
              (`arrivals`, at most DEADLINE_MAX_MS, one it never held
              DEADLINE_MAX_MS), whether pushed or pulled: what the choice
              gave it, where its push lag counts only what the choice
              pushed in time. A span without the node's holds reads the
              choice's lag; a right choice's lag_ms is its choice's lag
              over the truth's choice's
  refused_graft
              a parent check's graft (the first swarm's) whose peer
              didn't take the node: its first answer to the request
              within OPEN_TIMEOUT_MS (scheduler_push's OPEN_TIMEOUT, past
              which the node cancels it) rejected it, or it gave none.
              The node stays without a parent of the stream until its
              next graft of it or its next parent (`parents`), at most
              the horizon or the run's end: wait_s, its parentless time,
              charged once (below: Waits). A refusal that was a wrong
              decline or silent_decline of the node is the decliner's
              (how decliner), and a graft inside a wait a wrong decline or
              shed charges is that one's (how waiting). Else the time is
              the chooser's where the rule reading the truth would have
              asked another: a counted honest candidate of the check whose
              lag beats the asked peer's by SWITCH_MARGIN_MS (how
              available). A graft of the best candidate is right, though
              it refused (how not_better: the rule reading the truth asks
              it too), as is one with no counted honest candidate (how
              unavailable). Cost: wait_s
  prune       a pruned row of the first swarm, of parent P. The rule
              prunes a parent silent for PRUNE_SILENCE, or lossy: missing
              more than PRUNE_MISS_RATE of its chunks once it was expected
              to deliver PRUNE_MIN_EXPECTED and had been the parent for
              PRUNE_MIN_AGE. The truth's: silent where the node first held
              no chunk of the stream pushed by P (`arrivals`: how push,
              peer P) in the PRUNE_SILENCE_MS before it (how idle); lossy
              where, of the stream's last PRUNE_MIN_EXPECTED chunks
              published since P's opening (`parents`; at least that many,
              P open PRUNE_MIN_AGE_MS or more), more than PRUNE_MISS_RATE
              were first held other than by P's push (how lossy). Either is
              right. Else the rule reading the truth keeps P, and the
              prune is wrong where it cost the node: its own hold lag of
              the stream after the prune against before, the mean of its
              hold lags, each read as parent_choice reads a candidate's,
              over the chunks published in the seconds after the prune's
              through the horizon's end, against those published from P's
              opening (at most HORIZON_MS before) through the second
              before the prune's. It is wrong where that rose by more than
              SWITCH_MARGIN_MS (how worse; else no_worse), its cost the
              rise (lag_ms) for each chunk after (chunks). What
              parent_choice, refused_graft and the waits charge isn't
              charged again: the seconds after end at the node's first
              wrong parent choice or refused graft of the stream, or the
              start of a charged wait of it, in the horizon, and a prune
              that leaves none is set apart (how cut), its cost theirs

# Availability

A candidate X of a parent check of node v at t, for stream s, counts
where it would have taken v. Its answers after t can't say so: the
check's outcome causes them (a refused graft sends v to its next
candidate, which then answers it, and an admission fills a room), so they
would judge the decision by what it caused. Its answers at or before t
can, held as the protocol holds an answer: a STREAM_REQUEST is answered
by STREAM_OPEN (an admitted row of X naming v) or STREAM_CLOSE (a
rejected row), and a peer that declined or timed out isn't asked for the
stream again for DECLINE_BACKOFF, the span the protocol holds a refusal
to stand; so its latest answer in the DECLINE_BACKOFF_MS before t stands
for its answer at t. X counts

  - as the open parent: it holds the node;
  - as the peer a graft or a switch asked: where its first answer to that
    request, within OPEN_TIMEOUT_MS after t, admitted v (the decision's
    own outcome, which no other evidence precedes);
  - else, where its latest answer to a request of v for s, in the
    DECLINE_BACKOFF_MS before t, admitted v (how own);
  - else, where its latest answer to another child's request for s in that
    span, by a rule that reads only X's own state (ADMISSION_RULES: its
    committed push, its capacity and the stream's target, the same for
    every child of the stream), admitted that child (how stream);
  - else a swarm's seed by its latest answer to another child in that
    span, by a seed rule (SEED_RULES), with the holders and copies it
    read: an adaptive seed takes a node only as a holder of a copy, and
    it counts where that answer left a copy free (its holders, and the
    child where it joined as a primary holder at that answer, fewer than
    its copies; how seed_copy). A seed that answered no one in the span
    doesn't count (how seed): a copy too few is seed_copies' to charge,
    with the SeedNoCopy declines it causes;
  - else a relay counts where the truth had room for v (how room): its
    rule commits its capacity at the stream's target, which the admission
    judge holds to the truth's room, so with no answer of its own to
    read, the truth's room is what its rule is meant to decide: u0 T -
    committed >= c, T its mean truth over the horizon, committed its
    children at its last meter sample at or before t at a subscriber's
    cost c plus its other swarms' push (the first swarm's rows'), u0
    INTERIOR_UTILIZATION where s is its interior stream (that of its
    latest admission at the interior target, extra false, at or before t;
    any stream before one), else EXTRA_UTILIZATION.

# A parent's lag

The lag a parent X gives v of stream s is v's own hold lag of the chunks
X pushed it (`arrivals`' first holds, how push, peer X): each one's
hold less its publication (the seed's own hold), at most DEADLINE_MAX_MS,
averaged over those published in the horizon's seconds (those after the
decision's, through its end). A push leaves X once X holds the chunk,
waits in X's push queue behind its other children's copies, then in its
uplink's queue, and crosses the path to v; v's hold lag of it is all of
these. A chunk X failed to push in time comes by pull, which prune
judges, so both sides of a comparison are push lags.

A candidate that pushed v nothing in those seconds is estimated by the
same parts from the truth: X's own hold lag (its first hold of each of
s's chunks published in those seconds, less its publication, at most
DEADLINE_MAX_MS; one X never held reads it), plus its push queue's wait
(`node_bins`' push_wait_p50_ms over X's bins ending in those seconds,
weighted by the pushes written in each, push_waits; 0 where it wrote
none, as a first child's push meets no queue), plus its uplink's queue
(the mean up_queue_ms of those bins, 0 without one), plus half v's latest
round trip to X at or before t (`peer_samples`' rtt_ms, 0 without one),
the path one way.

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
censored waits' count (censored) apart. A wrong decline's or shed's wait
is net of its alternative: by the truth the node had room to keep the
child, so keeping it costs its other children nothing.

A refused graft's parentless time is a wait of the node too, and each of
its seconds is charged once, to the first wrong decision that caused it:
a refusal that was a wrong decline or silent_decline is the decliner's
wait; a graft inside a wait those charge (from its first wrong decline or
shed to the node's next admission, or the run's end) is that wait's; the
chooser is charged the rest, its graft's time to its next graft or
parent. A graft's time ends at its next graft, so a run of refused
grafts charges each its own.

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
(COST) in its own unit, summed over the wrong decisions per node-minute:
pushes (missed pushes less those the alternative loses), wait-s (a
child's seconds without a parent, censored or not), copy-s (copies off
times seconds) and lag-s (seconds of lag summed over the chunks it
delayed).

# Standing

Each judge's standing on the three tests (above), with what it leaves
out, is STANDING's: the report's text heads with it, and
`simdb.py --help` lists it (standing_text). Two hold to (c) only in
part: no_shed nets a bin's closed children's pushes but not their
waits, and seed_copies' copy-seconds aren't netted at all.

# Determinism

The report is a function of the catalog: two runs over it give the same
bytes. A node's reading at a time is its last row of the latest ms (by
n) and at its own decision its last row before it (by n), never one of
a ms's rows at random; a first hold's ties go by how and peer; the truth
is a whole bps, so its means are exact; and the sections sum costs as
integers in millionths of their unit (SCALE), which no order of a
parallel sum moves.

# The sections (SECTIONS)

  judged     by arm, kind, role and fill (and `by`'s dims: cell, phase):
             decisions, judged, wrong, error_rate (wrong / judged), those
             set apart (unmeasured; dishonest: declines and sheds of
             dishonest children; a prune set apart for its cut is among
             decisions, not judged), node_min, unit and regret (the
             kind's cost per node-minute), wrong_rate (wrong decisions per
             node-minute), and per node-minute each cost summed over the
             wrong decisions (wait_s, censored_s, late, missed, lost,
             copy_s, no_copy, lag_s), the censored waits' count
             (censored), with the means depth, queue_ms and reach_s of the
             wrong decisions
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
import textwrap

from . import engine, forecast, sketch, vocab
from .forecast import REST, Selection, connected  # noqa: F401
from .store_host import q

SECTIONS = ("judged", "compare", "shortfall")
KINDS = ("admit", "decline", "silent_decline", "shed", "no_shed", "seed_copies", "parent_choice", "refused_graft",
         "prune")
ROLES = ("seed", "carrier", "thin", "unknown")
FILLS = ("filled", "unfilled", "unknown")
# The dims `by` may add to the judged and shortfall sections' groups.
BY = ("cell", "phase")

# The plan's horizon, scheduler_seed's WINDOW_PROBE.
HORIZON_MS = 10_000
# scheduler_push's SHED_UTILIZATION, unscaled: the share of its window the
# uplink is busy at which the shed rule runs.
SHED_UTILIZATION = 0.9
# The same in thousandths, as the busy shares are read.
BUSY_GATE = round(1000 * SHED_UTILIZATION)
# upload_meter's busy window (BUSY_INTERVALS of BUSY_INTERVAL): the span
# the shed rule's busy share is of.
BUSY_WINDOW_MS = 2_000
# scheduler_push's SHED_INTERVAL: a node sheds at most this often.
SHED_INTERVAL_MS = 1_000
# scheduler_push's SWITCH_MARGIN: the lead a parent check asks of a
# candidate (or a quarter of the parent's lag, if more).
SWITCH_MARGIN_MS = 50
# scheduler_push's SWITCH_CHECKS: the checks in a row a candidate beats
# the parent at before the node switches to it.
SWITCH_CHECKS = 3
# scheduler_push's SWITCH_HOLD: no switch this soon after the parent's
# STREAM_OPEN.
SWITCH_HOLD_MS = 5_000
# scheduler_push's PARENT_CHECK_INTERVAL: how often a node checks its
# parents.
PARENT_CHECK_INTERVAL_MS = 500
# scheduler_push's DEADLINE_MAX: past it pull is the better bet.
DEADLINE_MAX_MS = 1_000
# scheduler_push's PRUNE_SILENCE: the span without a hit that prunes a
# silent parent.
PRUNE_SILENCE_MS = 1_000
# scheduler_push's PRUNE_MISS_RATE, PRUNE_MIN_EXPECTED and PRUNE_MIN_AGE:
# the miss rate that prunes a lossy parent, once it was expected to
# deliver so many chunks and has been the parent so long.
PRUNE_MISS_RATE = 0.25
PRUNE_MIN_EXPECTED = 64
PRUNE_MIN_AGE_MS = 2_000
# scheduler_push's OPEN_TIMEOUT: a request answered by neither OPEN nor
# CLOSE in this long is cancelled.
OPEN_TIMEOUT_MS = 1_000
# scheduler_push's DECLINE_BACKOFF: a peer that declined or timed out
# isn't asked for the stream again for this long.
DECLINE_BACKOFF_MS = 3_000
# The longest a declined child goes without the decliner's pushes before
# its next parent's, by the protocol: its next parent check and that
# graft's answer.
ALT_WAIT_MS = PARENT_CHECK_INTERVAL_MS + OPEN_TIMEOUT_MS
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
# names), the one that declines a silent peer, and a pinned node's.
ADMISSION_RULES = ("measured", "unmeasured")
SILENT_RULE = "silent"
PIN_RULE = "pin"
# A seed's rows: an adaptive seed's kinds, the rules only a seed's
# admission takes, and its sheds for moved or given-up copies.
SEED_KINDS = ("holder_joined", "holder_left", "holder_silent", "holder_unserved", "seed_budget", "seed_first_wave",
              "seed_window")
SEED_RULES = ("seed_holder", "seed_barred", "seed_no_copy", "seed_streams_held", "pin")
SEED_SHEDS = ("seed_budget", "holder_left")
COPY_KINDS = ("seed_budget", "seed_first_wave", "seed_window")
CHOICES = ("graft", "switch", "vote", "reset")
# The decision kinds the judges read (the others, push hits and request
# rounds among them, are left out of the session's copy: the hits the
# judges count are read where they need them, dj_hitcum).
READ_KINDS = ("admitted", "rejected", "shed", "parent_choice", "pruned", "push_late", "push_miss", *SEED_KINDS)
# Each judged kind's cost (its regret, over a judged row) and its unit.
WAITED = "coalesce(wait_s, 0) + coalesce(censored_s, 0)"
NET = "greatest(0, coalesce(missed, 0) - coalesce(lost, 0))"
LAGGED = "coalesce(lag_ms, 0) * coalesce(chunks, 0) / 1000.0"
COST = {"admit": (NET, "pushes"), "decline": (WAITED, "wait-s"), "silent_decline": (WAITED, "wait-s"),
        "shed": (WAITED, "wait-s"), "no_shed": (NET, "pushes"), "seed_copies": ("copy_s", "copy-s"),
        "parent_choice": (LAGGED, "lag-s"), "refused_graft": (WAITED, "wait-s"), "prune": (LAGGED, "lag-s")}
# Each judge's standing on the three tests (module docs), with what it
# leaves out: the report's text heads with it, and simdb.py's help lists
# it (standing_text).
STANDING = {
    "admit": "(a) its charged misses, each once: a counted miss of a chunk its parent held in time, charged to the "
             "latest admit or shed of the parent and child; (b) admission's rule at u0 T; (c) net: less the pushes "
             "declining would have lost until the child's next parent",
    "decline": "(a) its wait, once: charged to the first wrong decline or shed the same admission ends, to the run's "
               "end where none does (censored); (b) as admit; (c) net: with the room the truth gave, admitting "
               "costs the node's other children nothing",
    "silent_decline": "(a), (c) as decline; (b) the silent rule reading who is honest, then admission's at u0 T",
    "shed": "(a) its wait, as decline's (its regret), and its charged misses (missed), each once; (b) the shed "
            "rule's gate, count and order at the true busy share and T; (c) as decline",
    "no_shed": "(a) free misses alone, those no admit or shed is charged; (b) the shed rule's gate and count at the "
               "true busy share and T, of nodes that run it; (c) partly net: a bin's saved misses less a bin of the "
               "closed children's pushes, not their waits for a parent",
    "seed_copies": "(a) a copy-second once, rows splitting the time; (b) the seed's budget at T; (c) not net: "
                   "copy-s is a distance from the truth's copies, read in its own unit",
    "parent_choice": "(a) a chunk once, to the latest wrong choice; (b) the check's rule at true lags with its "
                     "margin, votes and hold, candidates by the answers before it; (c) net: the node's own lag over "
                     "the truth's choice's, at least 0. A check where the rule did nothing writes no row, so a "
                     "parent the truth would have left with no candidate the node ranked better goes unjudged",
    "refused_graft": "(a) its parentless seconds once, as a wait; (b) wrong where the rule at true lags asks a "
                     "counted candidate instead; (c) net: the time that candidate would have spared",
    "prune": "(a) the chunks after it but those its node's next wrong parent choice, refused graft or wait is "
             "charged; (b) the silent and lossy rules at the truth, then the lag it cost; (c) net: against the "
             "node's lag before it, under the pruned parent",
}
# The sections' sums are of integers, millionths of their unit: a sum of
# floats depends on the order DuckDB's threads add it in.
SCALE = 1_000_000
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
    "node_bins": (("t_ms", "BIGINT"), ("node", "BIGINT"), ("up_queue_ms", "BIGINT"), ("push_waits", "BIGINT"),
                  ("push_wait_p50_ms", "BIGINT"), ("up_bytes", "BIGINT"), ("up_ack_bytes", "BIGINT"),
                  ("up_sack_bytes", "BIGINT")),
    "parents": (("t_ms", "BIGINT"), ("node", "BIGINT"), ("stream", "BIGINT"), ("parent", "BIGINT"), ("n", "BIGINT")),
    "arrivals": (("t_ms", "BIGINT"), ("node", "BIGINT"), ("seq", "BIGINT"), ("how", "VARCHAR"), ("peer", "BIGINT")),
    "peer_samples": (("t_ms", "BIGINT"), ("node", "BIGINT"), ("peer", "BIGINT"), ("rtt_ms", "BIGINT")),
    "hosts": (("node", "BIGINT"), ("role", "VARCHAR"), ("up_bps", "BIGINT")),
}
# What a run without each optional truth table loses.
LOSES = {
    "node_bins": "their uplinks' busy share is unknown: a shed's busy gate stands as the node read it, no missed "
                 "shed is judged, and a parent estimated from the truth has no push queue",
    "parents": "their decliners' depth is unknown, a wait ends at admissions alone, a missed shed's cost isn't net of "
               "the children it would close, and a parent choice's cost runs to the horizon",
    "arrivals": "their parent choices and prunes are unjudged, and a counted miss is its parent's whenever the parent "
                "got the chunk",
    "peer_samples": "their parent choices' round trips read 0, as does a missed push's path",
    "hosts": "their nodes' roles are unknown, and a viewer's uplink rate: its busy share is unknown, a shed's busy "
             "gate stands as it read it and no missed shed of it is judged",
}
# The decisions' columns the judges read, a column the catalog lacks NULL.
DECISION_COLS = (("t_ms", "BIGINT"), ("node", "BIGINT"), ("n", "BIGINT"), ("swarm", "BIGINT"), ("peer", "BIGINT"),
                 ("stream", "BIGINT"), ("kind", "VARCHAR"), ("why", "VARCHAR"), ("extra", "BOOLEAN"),
                 ("upload_bps", "BIGINT"), ("committed_bps", "BIGINT"), ("others_bps", "BIGINT"),
                 ("stream_bps", "BIGINT"), ("capacity_bps", "BIGINT"), ("target_permille", "BIGINT"),
                 ("copies", "BIGINT"), ("closed", "BIGINT"), ("action", "VARCHAR"), ("runner_up_peer", "BIGINT"),
                 ("parent", "BIGINT"), ("neighbours", "BIGINT"), ("holders", "BIGINT"), ("satellite", "BOOLEAN"),
                 ("votes", "BIGINT"), ("counted", "BOOLEAN"), ("seq", "BIGINT"))


def within(t, x="m.t_ms", horizon=HORIZON_MS):
    """SQL: `x` in the horizon after `t`, (t, t + horizon]."""
    return f"{x} > {t} AND {x} <= {t} + {horizon}"


def exact_sum(x, where=None):
    """SQL: the sum of `x` (over the rows `where` keeps) in millionths,
    an integer sum, as a DOUBLE: the same whatever order the rows are
    added in."""
    keep = f" FILTER (WHERE {where})" if where else ""
    return f"(CAST(sum(round(({x}) * {SCALE})::HUGEINT){keep} AS DOUBLE) / {SCALE})"


def exact_mean(x, where=None):
    """SQL: the mean of `x` (over the rows `where` keeps), from
    exact_sum."""
    keep = f" FILTER (WHERE {where})" if where else ""
    return f"({exact_sum(x, where)} / nullif(count({x}){keep}, 0))"


def tables_sql(sel, have):
    """The statements making the session's copies of the selection's
    tables: dj_sel (the jobs, a row a job and label: forecast.jobs_sql),
    dj_jobs (a row a job: bin_ms, end_ms), dj_dec_all (the decisions of
    READ_KINDS), dj_hostile, dj_dec (those of no dishonest viewer),
    dj_phase (verdict_seconds' phases), dj_rate (series_meta's rate and
    streams, rate_bps and streams), and of each TRUTH table its rows of the
    jobs (dj_<table>), empty where the catalog lacks it (`have`, the
    catalog's tables and their columns), a column it lacks NULL."""
    out = [forecast.jobs_sql(sel, "dj_sel")]
    cols = ", ".join(f"d.{c}" if c in have.get("decisions", ()) else f"NULL::{ty} AS {c}" for c, ty in DECISION_COLS)
    out.append(f"""
CREATE OR REPLACE TEMP TABLE dj_dec_all AS
SELECT d.k, d.src, {cols}, coalesce(d.swarm, -1) AS sw
FROM decisions d SEMI JOIN dj_sel s ON s.k = d.k AND s.src = d.src
WHERE d.kind IN ({", ".join(q(k) for k in READ_KINDS)});""")
    for t, cols in TRUTH.items():
        names = ", ".join(f"x.{c}" if c in have.get(t, ()) else f"NULL::{ty} AS {c}" for c, ty in cols)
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
SELECT r.k, r.src, max(TRY_CAST(json_extract_string(r.meta, '$.rate') AS DOUBLE)) AS rate_bps,
       max(TRY_CAST(json_extract_string(r.meta, '$.streams') AS BIGINT)) AS streams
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
      dj_unshed   k, src, node: the nodes whose protocol runs no shed gate
                  in the first swarm: an adaptive seed (its copies' rows)
                  and a pinned node (its pin answers)
      dj_cost, dj_others
                  k, src, node, sw, t_ms, n and stream_bps (its rows'
                  nonzero subscriber cost) or others_bps: each node's
                  readings, row by row, for a lookup of its own latest
                  (by n, its own order)
      dj_cost_ms, dj_others_ms
                  the same, the last row's of each ms, for a lookup by
                  time (another node's, a bin's): one row a ms, so the
                  latest at or before a time is one row
      dj_interior k, src, node, t_ms, stream: each node's interior stream,
                  that of its admissions at the interior target, the last
                  of each ms
      dj_role     k, src, node, role: every honest node's, the scenario's
                  (module docs)
      dj_rates    k, src, node, t_ms, link_bps: each host's uplink_rate
                  levels, the last of each ms
      dj_truth    k, src, node, t_ms, truth_bps (an integer: an average of
                  integers is exact), avail_bps, rate_bps, children,
                  contended, link_bps (its link's rate from its uplink_rate
                  steps, NULL before one), dt_ms and fill: the meter
                  samples, the truth the full link's under contention
                  (module docs)
      dj_minutes  k, src, role, fill, phase, node_ms (the node-minutes in
                  ms: an integer, so that sums of them don't depend on
                  their order)
      dj_miss     k, src, child, parent, sw, stream, t_ms, n, seq and late:
                  each counted push_miss its parent dropped (module docs:
                  Charged once), late where a push_late of its chunk,
                  child and parent followed it
      dj_load     k, src, node, t_ms (the bin's end), bin_ms, up_queue_ms,
                  push_waits, push_wait_ms (their p50), children, cost_bps,
                  others_bps, committed_bps, truth_bps, busy_bin and
                  busy_permille (the bin's busy share, and the window's to
                  its end, in thousandths), excess_bps and overloaded: each
                  bin of node_bins (module docs: Overload)
      dj_loadsec  k, src, node, sec, pushes, wait_sum, queue_sum, bins:
                  each node's bins ending in each second, the pushes
                  written in them and their p50 waits summed over them, and
                  their uplink queues summed
      dj_piv      k, src, node, stream, from_ms, to_ms, parent: each push
                  parent as an interval, [from, to)
      dj_pub      k, src, seq, stream, pub_ms: the first swarm's chunks
      dj_pubsec   k, src, stream, sec, chunks: those published in each
                  second
      dj_holds    k, src, node, seq, held_ms, how, peer: each honest node's
                  first hold of each chunk, how it came and from whom
      dj_lagsec   k, src, node, stream, sec, lag_sum, chunks: each honest
                  node's hold lag (at most DEADLINE_MAX_MS) of each
                  stream's chunks published in each second, summed
      dj_pushsec  k, src, node, peer, stream, sec, lag_sum, chunks: the
                  same of the chunks each peer pushed it (its first hold's
                  how push)
    """
    start, stop = COMPETING
    return f"""
CREATE OR REPLACE TEMP TABLE dj_streams AS
SELECT d.k, d.src, d.sw, CASE WHEN d.sw = 0 THEN coalesce(max(r.streams), max(d.stream) + 1)
                              ELSE max(d.stream) + 1 END AS streams,
       sketch_quantile(CASE WHEN d.kind IN ('admitted', 'rejected', 'seed_budget') THEN nullif(d.stream_bps, 0) END,
                       50) AS cost_bps
FROM dj_dec_all d LEFT JOIN dj_rate r USING (k, src) GROUP BY d.k, d.src, d.sw;
CREATE OR REPLACE TEMP TABLE dj_seed AS
SELECT DISTINCT k, src, sw, node FROM dj_dec_all
WHERE kind IN ({", ".join(q(k) for k in SEED_KINDS)}) OR why IN ({", ".join(q(r) for r in SEED_RULES)})
   OR (kind = 'shed' AND why IN ({", ".join(q(r) for r in SEED_SHEDS)}))
UNION SELECT DISTINCT k, src, 0, node FROM dj_meter_samples WHERE role = 'seed';
CREATE OR REPLACE TEMP TABLE dj_unshed AS
SELECT DISTINCT k, src, node FROM dj_dec_all
WHERE sw = 0 AND (kind IN ({", ".join(q(k) for k in COPY_KINDS)})
                  OR (kind IN ('admitted', 'rejected') AND why = {q(PIN_RULE)}));
CREATE OR REPLACE TEMP TABLE dj_cost AS
SELECT k, src, node, sw, t_ms, n, stream_bps FROM dj_dec_all WHERE stream_bps > 0;
CREATE OR REPLACE TEMP TABLE dj_cost_ms AS
SELECT k, src, node, sw, t_ms, arg_max(stream_bps, n) AS stream_bps FROM dj_cost GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_others AS
SELECT k, src, node, sw, t_ms, n, others_bps FROM dj_dec_all WHERE others_bps IS NOT NULL;
CREATE OR REPLACE TEMP TABLE dj_others_ms AS
SELECT k, src, node, sw, t_ms, arg_max(others_bps, n) AS others_bps FROM dj_others GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_interior AS
SELECT k, src, node, t_ms, arg_max(stream, n) AS stream FROM dj_dec_all
WHERE sw = 0 AND kind = 'admitted' AND NOT extra AND peer IS NOT NULL AND stream IS NOT NULL GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_rates AS
SELECT e.k, e.src, e.node, e.t_us // 1000 AS t_ms, arg_max(e.value, e.t_us) AS link_bps
FROM events e SEMI JOIN dj_jobs j ON j.k = e.k AND j.src = e.src WHERE e.kind = {q(UPLINK_RATE)} GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_truth AS
WITH ev AS (
    SELECT e.k, e.src, e.node, e.t_us, e.kind, e.value FROM events e SEMI JOIN dj_jobs j ON j.k = e.k AND j.src = e.src
    WHERE e.kind IN ({q(start)}, {q(stop)})),
spans AS (
    SELECT * FROM (
        SELECT k, src, node, kind, t_us // 1000 AS start_ms,
               lead(t_us // 1000) OVER (PARTITION BY k, src, node ORDER BY t_us, kind) AS stop_ms
        FROM ev)
    WHERE kind = {q(start)}),
m AS (
    SELECT m.*, EXISTS (SELECT 1 FROM spans s WHERE s.k = m.k AND s.src = m.src AND s.node = m.node
                        AND s.start_ms < m.t_ms AND m.t_ms - 1000 < coalesce(s.stop_ms, m.t_ms + 1)) AS contended
    FROM dj_meter_samples m SEMI JOIN dj_jobs j ON j.k = m.k AND j.src = m.src),
mr AS (
    SELECT m.*, r.link_bps FROM m ASOF LEFT JOIN dj_rates r
    ON r.k = m.k AND r.src = m.src AND r.node = m.node AND m.t_ms >= r.t_ms),
clear AS (SELECT k, src, node, t_ms, avail_bps, link_bps FROM mr WHERE NOT contended AND avail_bps > 0),
whole AS (
    SELECT mr.*, c.avail_bps * coalesce(mr.link_bps / nullif(c.link_bps, 0), 1) AS full_bps
    FROM mr ASOF LEFT JOIN clear c ON c.k = mr.k AND c.src = mr.src AND c.node = mr.node AND mr.t_ms >= c.t_ms),
gaps AS (
    SELECT k, src, gap, count(*) AS cnt FROM (
        SELECT k, src, lead(t_ms) OVER (PARTITION BY k, src, node ORDER BY t_ms) - t_ms AS gap FROM dj_meter_samples)
    WHERE gap > 0 GROUP BY ALL),
iv AS (SELECT k, src, arg_max(gap, [cnt, -gap]) AS iv_ms FROM gaps GROUP BY ALL)
SELECT f.k, f.src, f.node, f.t_ms,
       round(CASE WHEN f.contended AND f.full_bps IS NOT NULL THEN greatest(f.avail_bps, f.full_bps)
                  ELSE f.avail_bps END)::BIGINT AS truth_bps,
       f.avail_bps, f.rate_bps, f.children, f.contended, f.link_bps,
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
    SELECT k, src, node, true AS hosted, bool_or(role = 'seed') AS seed, max(up_bps) AS up_bps FROM dj_hosts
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
    SELECT b.k, b.src, b.node, b.t_ms + j.bin_ms AS t_ms, j.bin_ms, b.up_queue_ms, b.push_waits,
           b.push_wait_p50_ms AS push_wait_ms,
           b.up_bytes + coalesce(b.up_ack_bytes, 0) + coalesce(b.up_sack_bytes, 0) AS link_bytes
    FROM dj_node_bins b JOIN dj_jobs j USING (k, src)
), br AS (
    SELECT b.*, coalesce(r.link_bps, h.up_bps) AS link_bps
    FROM b ASOF LEFT JOIN dj_rates r ON r.k = b.k AND r.src = b.src AND r.node = b.node AND b.t_ms - b.bin_ms >= r.t_ms
    LEFT JOIN (SELECT k, src, node, max(up_bps) AS up_bps FROM dj_hosts GROUP BY ALL) h
         ON h.k = b.k AND h.src = b.src AND h.node = b.node
), bs AS (
    SELECT br.*, CASE WHEN s.contended AND s.truth_bps > 0 THEN greatest(0, 1 - s.avail_bps / s.truth_bps) ELSE 0 END
                     AS competing
    FROM br ASOF LEFT JOIN dj_truth s ON s.k = br.k AND s.src = br.src AND s.node = br.node AND s.t_ms >= br.t_ms
), bb AS (
    SELECT bs.*, CASE WHEN bs.link_bytes IS NOT NULL AND bs.link_bps > 0
                      THEN round(1000 * least(1, bs.link_bytes / (bs.link_bps * bs.bin_ms / 1000.0) + bs.competing))
                               ::BIGINT END AS busy_bin
    FROM bs
), bw AS (
    SELECT bb.*, sum(bb.busy_bin * bb.bin_ms) OVER w / sum(CASE WHEN bb.busy_bin IS NOT NULL THEN bb.bin_ms END) OVER w
                     AS busy_permille
    FROM bb
    WINDOW w AS (PARTITION BY bb.k, bb.src, bb.node ORDER BY bb.t_ms
                 RANGE BETWEEN {BUSY_WINDOW_MS - 1} PRECEDING AND CURRENT ROW)
), bt AS (
    SELECT b.*, t.truth_bps, t.children
    FROM bw b ASOF LEFT JOIN dj_truth t ON t.k = b.k AND t.src = b.src AND t.node = b.node AND b.t_ms >= t.t_ms
), bc AS (
    SELECT bt.*, coalesce(c.stream_bps, s.cost_bps) AS cost_bps
    FROM bt ASOF LEFT JOIN (SELECT * FROM dj_cost_ms WHERE sw = 0) c
         ON c.k = bt.k AND c.src = bt.src AND c.node = bt.node AND bt.t_ms >= c.t_ms
    LEFT JOIN dj_streams s ON s.k = bt.k AND s.src = bt.src AND s.sw = 0
), bo AS (
    SELECT bc.*, coalesce(o.others_bps, 0) AS others_bps,
           bc.children * bc.cost_bps + coalesce(o.others_bps, 0) AS committed_bps
    FROM bc ASOF LEFT JOIN (SELECT * FROM dj_others_ms WHERE sw = 0) o
         ON o.k = bc.k AND o.src = bc.src AND o.node = bc.node AND bc.t_ms >= o.t_ms
)
SELECT bo.k, bo.src, bo.node, bo.t_ms, bo.bin_ms, bo.up_queue_ms, bo.push_waits, bo.push_wait_ms, bo.children,
       bo.cost_bps, bo.others_bps, bo.committed_bps, bo.truth_bps, bo.busy_bin, bo.busy_permille,
       bo.committed_bps - {INTERIOR_UTILIZATION} * bo.truth_bps AS excess_bps,
       CASE WHEN bo.busy_permille IS NULL THEN NULL WHEN bo.busy_permille < {BUSY_GATE} THEN false
            ELSE bo.committed_bps > {INTERIOR_UTILIZATION} * bo.truth_bps END AS overloaded
FROM bo;
CREATE OR REPLACE TEMP TABLE dj_loadsec AS
SELECT k, src, node, t_ms // 1000 AS sec,
       sum(push_waits) FILTER (WHERE push_waits > 0 AND push_wait_ms IS NOT NULL) AS pushes,
       sum(push_waits * push_wait_ms) FILTER (WHERE push_waits > 0 AND push_wait_ms IS NOT NULL) AS wait_sum,
       sum(up_queue_ms) AS queue_sum, count(up_queue_ms) AS bins
FROM dj_load GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_piv AS
SELECT * FROM (
    SELECT k, src, node, stream, t_ms AS from_ms,
           coalesce(lead(t_ms) OVER (PARTITION BY k, src, node, stream
                                     ORDER BY t_ms, n NULLS LAST, parent NULLS FIRST), 9223372036854775807)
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
CREATE OR REPLACE TEMP TABLE dj_holds AS
SELECT k, src, node, seq, t_ms AS held_ms, how, peer FROM (
    SELECT a.k, a.src, a.node, a.seq, a.t_ms, a.how, a.peer,
           row_number() OVER (PARTITION BY a.k, a.src, a.node, a.seq ORDER BY a.t_ms, a.how, a.peer) AS i
    FROM dj_arrivals a SEMI JOIN dj_role n USING (k, src, node))
WHERE i = 1;
CREATE OR REPLACE TEMP TABLE dj_miss AS
WITH m AS (
    SELECT m.k, m.src, m.node AS child, m.peer AS parent, m.sw, m.stream, m.t_ms, m.n, m.seq
    FROM dj_dec_all m WHERE m.kind = 'push_miss' AND m.peer IS NOT NULL AND coalesce(m.counted, true)
), path AS (
    SELECT m.*, r.rtt_ms
    FROM m ASOF LEFT JOIN (SELECT k, src, node, peer, t_ms, min(rtt_ms) AS rtt_ms FROM dj_peer_samples GROUP BY ALL) r
         ON r.k = m.k AND r.src = m.src AND r.node = m.child AND r.peer = m.parent AND m.t_ms >= r.t_ms
)
SELECT p.k, p.src, p.child, p.parent, p.sw, p.stream, p.t_ms, p.n, p.seq, l.seq IS NOT NULL AS late
FROM path p
LEFT JOIN dj_holds h ON h.k = p.k AND h.src = p.src AND h.node = p.parent AND h.seq = p.seq
LEFT JOIN (SELECT DISTINCT k, src FROM dj_pub) u ON u.k = p.k AND u.src = p.src
LEFT JOIN (SELECT DISTINCT k, src, node, peer, seq FROM dj_dec_all WHERE kind = 'push_late' AND seq IS NOT NULL) l
     ON l.k = p.k AND l.src = p.src AND l.node = p.child AND l.peer = p.parent AND l.seq = p.seq
WHERE p.seq IS NULL OR u.k IS NULL OR h.held_ms + coalesce(p.rtt_ms, 0) / 2.0 < p.t_ms;
CREATE OR REPLACE TEMP TABLE dj_lagsec AS
SELECT n.k, n.src, n.node, p.stream, p.pub_ms // 1000 AS sec,
       sum(least(coalesce(h.held_ms - p.pub_ms, {DEADLINE_MAX_MS}), {DEADLINE_MAX_MS})) AS lag_sum,
       count(*) AS chunks
FROM dj_role n JOIN dj_pub p ON p.k = n.k AND p.src = n.src
LEFT JOIN dj_holds h ON h.k = n.k AND h.src = n.src AND h.node = n.node AND h.seq = p.seq
GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_pushsec AS
SELECT h.k, h.src, h.node, h.peer, p.stream, p.pub_ms // 1000 AS sec,
       sum(least(h.held_ms - p.pub_ms, {DEADLINE_MAX_MS})) AS lag_sum, count(*) AS chunks
FROM dj_holds h JOIN dj_pub p USING (k, src, seq)
WHERE h.how = 'push' AND h.peer IS NOT NULL
GROUP BY ALL;
"""


# A judged row's columns, in order: every judge's SELECT gives them.
JUDGED_COLS = ("k", "src", "node", "n", "sw", "t_ms", "kind", "rule", "how", "wrong", "truth_bps", "carried_bps",
               "room_bps", "cost_bps", "wait_s", "censored_s", "depth", "late", "missed", "lost", "queue_ms",
               "copy_s", "reach_s", "no_copy", "lag_ms", "chunks", "shortfall_bps", "meter_bps", "margin_bps")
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
    carried rate over their horizons (truth_bps, carried_bps) and their
    mean uplink queue (queue_ms)."""
    return f"""{name} AS (
    SELECT d.k, d.src, d.node, d.n, avg(m.truth_bps) AS truth_bps, avg(m.rate_bps) AS carried_bps,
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
    SELECT d.k, d.src, d.node, d.n, arg_min(a.node, [a.t_ms, a.node, a.n]) AS next_parent, min(a.t_ms) AS next_ms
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
    return f"{row}.child, {row}.stream, {par}.had, {par}.next_ms, {par}.next_parent"


def room_sql(u0, truth, committed, c):
    """SQL: the room the truth leaves a node for one more subscriber, at
    the protocol's target u0 of its truth less its committed push, and
    whether that pays for a subscriber's cost c."""
    room = f"({u0} * {truth} - {committed})"
    return room, f"({room} >= {c})"


def admission_sql():
    """The admit and decline judges' rows (module docs), with WAIT_COLS,
    and the shortfall of each false decline. An admit's charged pushes and
    the alternative's loss (late, missed, lost) are charges_sql's."""
    u0 = f"(CASE WHEN a.extra THEN {EXTRA_UTILIZATION} ELSE {INTERIOR_UTILIZATION} END)"
    room, roomy = room_sql(u0, "h.truth_bps", "a.committed_bps", "a.c")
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
), {horizon_sql("a", "h")}, {next_sql("(SELECT * FROM a WHERE kind = 'rejected')", "par")}
SELECT {judged_row(
        k="a.k", src="a.src", node="a.node", n="a.n", sw="a.sw", t_ms="a.t_ms",
        kind="CASE a.kind WHEN 'admitted' THEN 'admit' ELSE 'decline' END", rule="a.why",
        how=f"CASE WHEN a.c <= 0 THEN 'unmeasured' WHEN a.kind = 'rejected' AND a.dishonest_child "
            f"THEN 'dishonest_child' WHEN {wrong} IS NULL THEN NULL WHEN {roomy} THEN 'room' ELSE 'no_room' END",
        wrong=wrong, truth_bps="h.truth_bps", carried_bps="a.committed_bps", room_bps=room, cost_bps="nullif(a.c, 0)",
        depth="NULL::BIGINT", queue_ms="h.queue_ms",
        shortfall_bps=f"CASE WHEN {split} THEN {s} END",
        meter_bps=f"CASE WHEN {split} THEN least({s}, {m} + {g}) * {m} / ({m} + {g}) END",
        margin_bps=f"CASE WHEN {split} THEN least({s}, {m} + {g}) * {g} / ({m} + {g}) END")},
       {wait_cols()}
FROM a LEFT JOIN h ON h.k = a.k AND h.src = a.src AND h.node = a.node AND h.n = a.n
LEFT JOIN par ON par.k = a.k AND par.src = a.src AND par.node = a.node AND par.n = a.n
"""


def depth_sql():
    """The statements giving each decline of the first swarm with a next
    parent its depth (dj_adm's depth: the next parent's depth at its time
    less the decliner's at the decline, each a node's hops up its push
    parents to the seed, NULL where a walk doesn't reach it)."""
    return f"""
CREATE OR REPLACE TEMP TABLE dj_walk_start AS
SELECT row_number() OVER (ORDER BY k, src, node, n, side) AS id, * FROM (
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
    u0 = f"(CASE WHEN a.extra THEN {EXTRA_UTILIZATION} ELSE {INTERIOR_UTILIZATION} END)"
    room, roomy = room_sql(u0, "h.truth_bps", "a.committed_bps", "a.c")
    unknown = "a.c <= 0 OR h.truth_bps IS NULL OR a.committed_bps IS NULL"
    return f"""
WITH a AS (
    SELECT d.*, d.peer AS child, coalesce(d.stream_bps, 0) AS c FROM dj_dec d
    WHERE d.kind = 'rejected' AND d.why = {q(SILENT_RULE)}
), {horizon_sql("a", "h")}, {next_sql("a", "par")}
SELECT {judged_row(
        k="a.k", src="a.src", node="a.node", n="a.n", sw="a.sw", t_ms="a.t_ms", kind="'silent_decline'",
        rule="a.why",
        how=f"CASE WHEN a.peer IS NULL THEN NULL WHEN x.node IS NOT NULL THEN 'dishonest' WHEN a.c <= 0 "
            f"THEN 'unmeasured' WHEN {unknown} THEN NULL WHEN {roomy} THEN 'honest' ELSE 'no_room' END",
        wrong=f"CASE WHEN a.peer IS NULL THEN NULL WHEN x.node IS NOT NULL THEN false WHEN {unknown} THEN NULL "
              f"ELSE {roomy} END",
        truth_bps="h.truth_bps", carried_bps="a.committed_bps", room_bps=room, cost_bps="nullif(a.c, 0)")},
       {wait_cols()}
FROM a LEFT JOIN dj_hostile x ON x.k = a.k AND x.src = a.src AND x.node = a.peer
LEFT JOIN h ON h.k = a.k AND h.src = a.src AND h.node = a.node AND h.n = a.n
LEFT JOIN par ON par.k = a.k AND par.src = a.src AND par.node = a.node AND par.n = a.n
"""


def shed_sql():
    """The shed judge's rows, with WAIT_COLS. A closed child's charged
    pushes (late, missed) are charges_sql's."""
    excess = f"(a.committed_bps - {INTERIOR_UTILIZATION} * h.truth_bps)"
    busy = f"coalesce(s.busy_permille, {BUSY_GATE}) >= {BUSY_GATE}"
    closes = (f"CASE WHEN NOT {busy} OR {excess} <= 0 THEN 0 "
              f"ELSE least(coalesce(a.closed, a.rank), greatest(1, ceil({excess} * (a.committed_bps - a.others) "
              f"/ a.committed_bps / a.c))) END")
    wrong = (f"CASE WHEN a.unmeasured OR a.dishonest_child OR h.truth_bps IS NULL OR a.committed_bps IS NULL "
             f"OR a.c IS NULL THEN NULL ELSE a.rank > {closes} END")
    return f"""
WITH a0 AS (
    SELECT d.*, d.peer AS child,
           row_number() OVER (PARTITION BY d.k, d.src, d.node, d.sw, d.t_ms ORDER BY d.n) AS rank
    FROM dj_dec d WHERE d.kind = 'shed' AND d.why = 'saturated'
), a AS (
    SELECT a0.*, coalesce(c.stream_bps, s.cost_bps) AS c, coalesce(a0.others_bps, 0) AS others,
           a0.committed_bps <= coalesce(a0.others_bps, 0) AS unmeasured, x.node IS NOT NULL AS dishonest_child
    FROM a0 ASOF LEFT JOIN dj_cost c ON c.k = a0.k AND c.src = a0.src AND c.node = a0.node AND c.sw = a0.sw
         AND a0.n >= c.n
    LEFT JOIN dj_streams s ON s.k = a0.k AND s.src = a0.src AND s.sw = a0.sw
    LEFT JOIN dj_hostile x ON x.k = a0.k AND x.src = a0.src AND x.node = a0.peer
), {horizon_sql("a", "h")}, {next_sql("a", "par")},
s AS (
    SELECT a.k, a.src, a.node, a.n, CASE WHEN b.t_ms > a.t_ms - b.bin_ms THEN b.busy_permille END AS busy_permille
    FROM a ASOF LEFT JOIN dj_load b ON b.k = a.k AND b.src = a.src AND b.node = a.node AND a.t_ms >= b.t_ms
)
SELECT {judged_row(
        k="a.k", src="a.src", node="a.node", n="a.n", sw="a.sw", t_ms="a.t_ms", kind="'shed'", rule="a.why",
        how=f"CASE WHEN a.unmeasured THEN 'unmeasured' WHEN a.dishonest_child THEN 'dishonest_child' "
            f"WHEN {wrong} IS NULL THEN NULL WHEN NOT {wrong} THEN 'excess' "
            f"WHEN NOT {busy} THEN 'not_saturated' ELSE 'room' END",
        wrong=wrong, truth_bps="h.truth_bps", carried_bps="a.committed_bps",
        room_bps=f"{INTERIOR_UTILIZATION} * h.truth_bps - a.committed_bps", cost_bps="a.c",
        queue_ms="h.queue_ms")},
       {wait_cols()}
FROM a LEFT JOIN h ON h.k = a.k AND h.src = a.src AND h.node = a.node AND h.n = a.n
LEFT JOIN par ON par.k = a.k AND par.src = a.src AND par.node = a.node AND par.n = a.n
LEFT JOIN s ON s.k = a.k AND s.src = a.src AND s.node = a.node AND s.n = a.n
"""


def charges_sql():
    """The statements charging each counted push miss once (module docs:
    Charged once): dj_owner (the admits and sheds that may own a child's
    misses from their node: the last of each ms), dj_charged (each miss a
    wrong one owns: the latest admit or shed of its parent about its child
    and stream before it, within the horizon), dj_free (the misses no
    wrong admit or shed owns), and dj_charges (each owner's charged
    misses, missed, and of them pushed late, late)."""
    return f"""
CREATE OR REPLACE TEMP TABLE dj_owner AS
SELECT k, src, node, child, sw, stream, t_ms, n, kind, wrong FROM (
    SELECT *, row_number() OVER (PARTITION BY k, src, node, child, sw, stream, t_ms ORDER BY n DESC) AS i
    FROM (SELECT k, src, node, child, sw, stream, t_ms, n, kind, wrong FROM dj_adm WHERE kind = 'admit'
          UNION ALL SELECT k, src, node, child, sw, stream, t_ms, n, kind, wrong FROM dj_shed))
WHERE i = 1 AND child IS NOT NULL;
CREATE OR REPLACE TEMP TABLE dj_charged AS
SELECT m.k, m.src, m.child, m.n, m.late, o.kind AS owner_kind, o.node AS owner, o.n AS owner_n
FROM dj_miss m ASOF JOIN dj_owner o ON o.k = m.k AND o.src = m.src AND o.node = m.parent AND o.child = m.child
     AND o.sw = m.sw AND o.stream = m.stream AND m.t_ms > o.t_ms
WHERE m.t_ms <= o.t_ms + {HORIZON_MS} AND o.wrong;
CREATE OR REPLACE TEMP TABLE dj_free AS
SELECT m.* FROM dj_miss m ANTI JOIN dj_charged c USING (k, src, child, n);
CREATE OR REPLACE TEMP TABLE dj_charges AS
SELECT k, src, owner_kind AS kind, owner AS node, owner_n AS n, count(*) AS missed,
       count(*) FILTER (WHERE late) AS late
FROM dj_charged GROUP BY ALL;
"""


def no_shed_sql():
    """The statements making the no_shed judge's bins (dj_ns: each bin of
    a node with children whose protocol sheds, and where the truth's rule
    sheds and the node didn't, the subscribers it would close, victims)
    and those subscribers (dj_ns_kids: the node's children of the bin's
    end by the rule's order, extra streams first, then the newest, each
    with whether the truth's rule closes it)."""
    return f"""
CREATE OR REPLACE TEMP TABLE dj_ns AS
WITH b AS (
    SELECT l.*, l.t_ms // l.bin_ms AS n
    FROM dj_load l
    WHERE l.children > 0
      AND NOT EXISTS (SELECT 1 FROM dj_hostile h WHERE h.k = l.k AND h.src = l.src AND h.node = l.node)
      AND NOT EXISTS (SELECT 1 FROM dj_unshed u WHERE u.k = l.k AND u.src = l.src AND u.node = l.node)
), shed AS (
    SELECT DISTINCT b.k, b.src, b.node, b.n FROM b JOIN dj_dec d ON d.k = b.k AND d.src = b.src AND d.node = b.node
        AND d.kind = 'shed' AND d.t_ms > b.t_ms - b.bin_ms - {SHED_INTERVAL_MS} AND d.t_ms <= b.t_ms
)
SELECT b.*, s.node IS NOT NULL AS shed,
       CASE WHEN b.overloaded AND s.node IS NULL
            THEN least(b.children, greatest(1, ceil(b.excess_bps * b.children / b.committed_bps)))::BIGINT END
           AS victims
FROM b LEFT JOIN shed s USING (k, src, node, n);
CREATE OR REPLACE TEMP TABLE dj_ns_kids AS
WITH c AS (
    SELECT c.k, c.src, c.node, c.n, c.t_ms, c.bin_ms, c.victims, i.stream AS interior
    FROM (SELECT * FROM dj_ns WHERE victims IS NOT NULL) c
    ASOF LEFT JOIN dj_interior i ON i.k = c.k AND i.src = c.src AND i.node = c.node AND c.t_ms >= i.t_ms
)
SELECT c.k, c.src, c.node, c.n, c.t_ms, c.bin_ms, p.node AS child, p.stream,
       row_number() OVER (PARTITION BY c.k, c.src, c.node, c.n
                          ORDER BY coalesce(p.stream <> c.interior, false) DESC, p.from_ms DESC, p.node, p.stream)
           <= c.victims AS victim
FROM c JOIN dj_piv p ON p.k = c.k AND p.src = c.src AND p.parent = c.node AND p.from_ms <= c.t_ms
     AND p.to_ms > c.t_ms;
"""


def hits_sql():
    """The statements counting the on-time pushes the judges' alternatives
    would lose (module docs: The alternative's loss): dj_hitwin (each
    window: a wrong admit's child's pushes from its node until its next
    parent's, ALT_WAIT_MS; a missed shed's victims' pushes in its bin),
    dj_hitcum (each pushed pair's push_hit rows counted in order, the
    count at the last of each ms) and dj_hits (each window's pushes)."""
    return f"""
CREATE OR REPLACE TEMP TABLE dj_hitwin AS
SELECT 'admit' AS kind, k, src, node AS parent, n, child, sw, stream, t_ms AS lo, t_ms + {ALT_WAIT_MS} AS hi
FROM dj_adm WHERE kind = 'admit' AND wrong AND child IS NOT NULL
UNION ALL
SELECT 'no_shed', k, src, node, n, child, 0, stream, t_ms, t_ms + bin_ms FROM dj_ns_kids WHERE victim;
CREATE OR REPLACE TEMP TABLE dj_hitcum AS
WITH p AS (SELECT DISTINCT k, src, parent, child, sw, stream FROM dj_hitwin)
SELECT k, src, parent, child, sw, stream, t_ms, max(cum) AS cum FROM (
    SELECT d.k, d.src, d.peer AS parent, d.node AS child, coalesce(d.swarm, -1) AS sw, d.stream, d.t_ms,
           row_number() OVER (PARTITION BY d.k, d.src, d.peer, d.node, coalesce(d.swarm, -1), d.stream
                              ORDER BY d.t_ms, d.n) AS cum
    FROM decisions d SEMI JOIN p ON p.k = d.k AND p.src = d.src AND p.parent = d.peer AND p.child = d.node
         AND p.sw = coalesce(d.swarm, -1) AND p.stream = d.stream
    WHERE d.kind = 'push_hit')
GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_hits AS
WITH hi AS (
    SELECT w.*, coalesce(h.cum, 0) AS upto FROM dj_hitwin w
    ASOF LEFT JOIN dj_hitcum h ON h.k = w.k AND h.src = w.src AND h.parent = w.parent AND h.child = w.child
         AND h.sw = w.sw AND h.stream = w.stream AND w.hi >= h.t_ms
)
SELECT hi.kind, hi.k, hi.src, hi.parent AS node, hi.n, sum(hi.upto - coalesce(h.cum, 0)) AS hits
FROM hi ASOF LEFT JOIN dj_hitcum h ON h.k = hi.k AND h.src = hi.src AND h.parent = hi.parent AND h.child = hi.child
     AND h.sw = hi.sw AND h.stream = hi.stream AND hi.lo >= h.t_ms
GROUP BY ALL;
"""


def no_shed_rows_sql():
    """The no_shed judge's rows, over dj_ns, dj_ns_kids, dj_free and
    dj_hits."""
    return f"""
WITH saved AS (
    SELECT b.k, b.src, b.node, b.n, count(*) AS missed, count(*) FILTER (WHERE f.late) AS late
    FROM (SELECT * FROM dj_ns WHERE victims IS NOT NULL) b
    JOIN dj_free f ON f.k = b.k AND f.src = b.src AND f.parent = b.node AND f.sw = 0
         AND f.t_ms > b.t_ms AND f.t_ms <= b.t_ms + b.bin_ms
    ANTI JOIN (SELECT * FROM dj_ns_kids WHERE victim) v
         ON v.k = b.k AND v.src = b.src AND v.node = b.node AND v.n = b.n AND v.child = f.child AND v.stream = f.stream
    GROUP BY ALL
)
SELECT {judged_row(
        k="b.k", src="b.src", node="b.node", n="b.n", sw="0", t_ms="b.t_ms", kind="'no_shed'",
        how="CASE WHEN b.shed THEN 'shed' WHEN b.overloaded THEN 'excess' WHEN NOT b.overloaded "
            f"AND b.busy_permille >= {BUSY_GATE} THEN 'no_excess' END",
        wrong="CASE WHEN b.shed THEN false ELSE b.overloaded END", truth_bps="b.truth_bps",
        carried_bps="b.committed_bps",
        room_bps=f"{INTERIOR_UTILIZATION} * b.truth_bps - b.committed_bps", cost_bps="b.cost_bps",
        late="CASE WHEN b.victims IS NOT NULL THEN coalesce(s.late, 0) END",
        missed="CASE WHEN b.victims IS NOT NULL THEN coalesce(s.missed, 0) END",
        lost="CASE WHEN b.victims IS NOT NULL THEN coalesce(h.hits, 0) END", queue_ms="b.up_queue_ms")}
FROM dj_ns b LEFT JOIN saved s ON s.k = b.k AND s.src = b.src AND s.node = b.node AND s.n = b.n
LEFT JOIN (SELECT * FROM dj_hits WHERE kind = 'no_shed') h ON h.k = b.k AND h.src = b.src AND h.node = b.node
     AND h.n = b.n
"""


def copies_sql():
    """The seed_copies judge's rows."""
    return f"""
WITH a0 AS (
    SELECT d.*, lead(d.t_ms) OVER (PARTITION BY d.k, d.src, d.node, d.sw ORDER BY d.t_ms, d.n) AS next_ms
    FROM dj_dec d SEMI JOIN dj_seed s USING (k, src, sw, node)
    WHERE d.kind IN ({", ".join(q(k) for k in COPY_KINDS)}) AND d.copies IS NOT NULL
), a AS (
    SELECT a0.*, coalesce(c.stream_bps, s.cost_bps) AS c, coalesce(o.others_bps, 0) AS others, s.streams,
           greatest(1, (SELECT count(DISTINCT x.peer) FROM dj_dec_all x WHERE x.k = a0.k AND x.src = a0.src
                            AND x.node = a0.node AND x.sw = a0.sw AND x.kind IN ('admitted', 'rejected')
                            AND x.t_ms <= a0.t_ms + {HORIZON_MS}),
                    (SELECT max(x.neighbours) FROM dj_dec_all x WHERE x.k = a0.k AND x.src = a0.src
                            AND x.node = a0.node AND x.sw = a0.sw AND x.kind = 'seed_first_wave'
                            AND x.t_ms <= a0.t_ms + {HORIZON_MS})) AS asked,
           least(coalesce(a0.next_ms, j.end_ms), a0.t_ms + {HORIZON_MS}, j.end_ms) AS span_ms
    FROM a0 ASOF LEFT JOIN dj_cost c ON c.k = a0.k AND c.src = a0.src AND c.node = a0.node AND c.sw = a0.sw
         AND a0.n >= c.n
    ASOF LEFT JOIN dj_others o ON o.k = a0.k AND o.src = a0.src AND o.node = a0.node AND o.sw = a0.sw
         AND a0.n >= o.n
    LEFT JOIN dj_streams s ON s.k = a0.k AND s.src = a0.src AND s.sw = a0.sw
    JOIN dj_jobs j ON j.k = a0.k AND j.src = a0.src
), {horizon_sql("a", "h")},
t AS (
    SELECT a.*, h.truth_bps,
           greatest(1, least(a.asked, floor(floor(greatest(0, {ALLOC_UTILIZATION} * h.truth_bps - a.others) / a.c)
                                            / a.streams)))::BIGINT AS truth_copies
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
    `node` at t_ms of stream `stream`, and a candidate `x`): `name`, the
    lag x would give the node as its parent (module docs: A parent's lag),
    lag_ms, DEADLINE_MAX_MS for x NULL (pull) or dishonest (dishonest),
    NULL for an honest x with neither pushes to the node nor a hold lag,
    beside its parts: pushed_ms (the node's hold lag of x's pushes),
    hold_ms (x's own), wait_ms (its push queue's), queue_ms (its
    uplink's) and rtt_ms; and
    `name`_pub, each decision's chunks of its stream published in its
    horizon (chunks)."""
    secs = (lambda t: f"{t}.sec > r.t_ms // 1000 AND {t}.sec <= (r.t_ms + {HORIZON_MS}) // 1000")
    return f"""{name}_rtt AS (
    SELECT r.k, r.src, r.node, r.n, r.x, p.rtt_ms
    FROM {rows} r ASOF LEFT JOIN (SELECT k, src, node, peer, t_ms, min(rtt_ms) AS rtt_ms FROM dj_peer_samples
                                  GROUP BY ALL) p
    ON p.k = r.k AND p.src = r.src AND p.node = r.node AND p.peer = r.x AND r.t_ms >= p.t_ms
), {name}_pub AS (
    SELECT r.k, r.src, r.node, r.n, sum(p.chunks) AS chunks
    FROM (SELECT DISTINCT k, src, node, n, t_ms, stream FROM {rows}) r
    JOIN dj_pubsec p ON p.k = r.k AND p.src = r.src AND p.stream = r.stream AND {secs("p")}
    GROUP BY ALL
), {name}_hold AS (
    SELECT r.k, r.src, r.node, r.n, r.x, sum(l.lag_sum) / nullif(sum(l.chunks), 0) AS hold_ms
    FROM {rows} r JOIN dj_lagsec l ON l.k = r.k AND l.src = r.src AND l.node = r.x AND l.stream = r.stream
         AND {secs("l")}
    GROUP BY ALL
), {name}_pushed AS (
    SELECT r.k, r.src, r.node, r.n, r.x, sum(l.lag_sum) / nullif(sum(l.chunks), 0) AS pushed_ms
    FROM {rows} r JOIN dj_pushsec l ON l.k = r.k AND l.src = r.src AND l.node = r.node AND l.peer = r.x
         AND l.stream = r.stream AND {secs("l")}
    GROUP BY ALL
), {name}_wait AS (
    SELECT r.k, r.src, r.node, r.n, r.x, sum(w.wait_sum) / nullif(sum(w.pushes), 0) AS wait_ms,
           sum(w.queue_sum) / nullif(sum(w.bins), 0) AS queue_ms
    FROM {rows} r JOIN dj_loadsec w ON w.k = r.k AND w.src = r.src AND w.node = r.x AND {secs("w")}
    GROUP BY ALL
), {name} AS (
    SELECT r.k, r.src, r.node, r.n, r.x, x.node IS NOT NULL AS dishonest, p.pushed_ms, h.hold_ms,
           coalesce(w.wait_ms, 0) AS wait_ms, coalesce(w.queue_ms, 0) AS queue_ms, t.rtt_ms,
           CASE WHEN r.x IS NULL OR x.node IS NOT NULL THEN {DEADLINE_MAX_MS}
                ELSE coalesce(p.pushed_ms, h.hold_ms + coalesce(w.wait_ms, 0) + coalesce(w.queue_ms, 0)
                                           + coalesce(t.rtt_ms, 0) / 2.0) END AS lag_ms
    FROM (SELECT DISTINCT k, src, node, n, x FROM {rows}) r
    LEFT JOIN {name}_rtt t ON t.k = r.k AND t.src = r.src AND t.node = r.node AND t.n = r.n
         AND t.x IS NOT DISTINCT FROM r.x
    LEFT JOIN {name}_hold h ON h.k = r.k AND h.src = r.src AND h.node = r.node AND h.n = r.n AND h.x = r.x
    LEFT JOIN {name}_pushed p ON p.k = r.k AND p.src = r.src AND p.node = r.node AND p.n = r.n AND p.x = r.x
    LEFT JOIN {name}_wait w ON w.k = r.k AND w.src = r.src AND w.node = r.node AND w.n = r.n AND w.x = r.x
    LEFT JOIN (SELECT DISTINCT k, src, node FROM dj_hostile) x ON x.k = r.k AND x.src = r.src AND x.node = r.x
)"""


def checks_sql():
    """The statements making the parent checks' facts (module docs:
    parent_choice, Availability, A parent's lag):

      dj_check    each parent check that chose, the first swarm's: k, src,
                  node, n, sw, t_ms, stream, action, peer, runner_up_peer,
                  parent, votes, asked (the peer a graft or a switch
                  asked), took (its first answer within OPEN_TIMEOUT_MS
                  admitted the node), choice (NULL for a refused graft)
                  and held (the open parent opened within SWITCH_HOLD_MS)
      dj_cand     each check's candidates x: dishonest, available and basis
                  (the rule that counted it or not: parent, asked, own,
                  stream, seed_copy, seed, room)
      dj_lag      each candidate's lag (lag_sql's), with its check's
                  chunks in the horizon

    beside the answers they read, each a node's last of its ms (by n):
    dj_ans_own (by peer and stream: whether it admitted, took),
    dj_ans_stream (by stream, at ADMISSION_RULES) and dj_ans_seed (a seed
    rule's: its peer, whether it left a copy free, free, and the same of
    its latest answer before it to another peer, prev_ms and prev_free:
    the last of the run of answers before its own run of answers to one
    peer).
    """
    answers = "dj_answers"

    def latest(c, table, on, col="took"):
        """SQL: each candidate of `c` with its latest answer of `table` at
        or before its check (`on` matching it), within
        DECLINE_BACKOFF_MS: `col` (took)."""
        return f"""
    SELECT c.k, c.src, c.node, c.n, c.x, a.{col} AS took
    FROM {c} c ASOF JOIN {table} a ON a.k = c.k AND a.src = c.src AND a.node = c.x AND {on} AND c.t_ms >= a.t_ms
    WHERE a.t_ms >= c.t_ms - {DECLINE_BACKOFF_MS}"""

    return f"""
CREATE OR REPLACE TEMP TABLE {answers} AS
SELECT k, src, t_ms, node, n, peer, stream, kind, why, extra, holders, copies FROM dj_dec_all
WHERE sw = 0 AND kind IN ('admitted', 'rejected') AND peer IS NOT NULL;
CREATE OR REPLACE TEMP TABLE dj_joined AS
SELECT DISTINCT k, src, node, peer, t_ms FROM dj_dec_all
WHERE sw = 0 AND kind = 'holder_joined' AND peer IS NOT NULL AND NOT coalesce(satellite, false);
CREATE OR REPLACE TEMP TABLE dj_ans_own AS
SELECT k, src, node, peer, stream, t_ms, arg_max(kind = 'admitted', n) AS took FROM {answers}
WHERE stream IS NOT NULL GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_ans_stream AS
SELECT k, src, node, stream, t_ms, arg_max(kind = 'admitted', n) AS took FROM {answers}
WHERE stream IS NOT NULL AND why IN ({", ".join(q(r) for r in ADMISSION_RULES)}) GROUP BY ALL;
CREATE OR REPLACE TEMP TABLE dj_ans_seed AS
WITH a AS (
    SELECT a.k, a.src, a.node, a.peer, a.t_ms, a.n,
           a.holders + CASE WHEN a.kind = 'admitted' AND j.node IS NOT NULL THEN 1 ELSE 0 END < a.copies AS free
    FROM {answers} a
    LEFT JOIN dj_joined j ON j.k = a.k AND j.src = a.src AND j.node = a.node AND j.peer = a.peer
         AND j.t_ms = a.t_ms
    WHERE a.why IN ({", ".join(q(r) for r in SEED_RULES)}) AND a.holders IS NOT NULL AND a.copies IS NOT NULL
), r AS (
    SELECT *, sum(CASE WHEN starts THEN 1 ELSE 0 END) OVER (PARTITION BY k, src, node ORDER BY t_ms, n) AS run
    FROM (SELECT *, lag(peer) OVER (PARTITION BY k, src, node ORDER BY t_ms, n) IS DISTINCT FROM peer AS starts
          FROM a)
), last AS (
    SELECT k, src, node, run + 1 AS run, max(t_ms) AS prev_ms, arg_max(free, n) AS prev_free FROM r GROUP BY ALL
)
SELECT r.k, r.src, r.node, r.t_ms, arg_max(r.peer, r.n) AS peer, arg_max(r.free, r.n) AS free,
       arg_max(l.prev_ms, r.n) AS prev_ms, arg_max(l.prev_free, r.n) AS prev_free
FROM r LEFT JOIN last l USING (k, src, node, run)
GROUP BY r.k, r.src, r.node, r.t_ms;
CREATE OR REPLACE TEMP TABLE dj_check AS
WITH c AS (
    SELECT d.k, d.src, d.node, d.n, d.sw, d.t_ms, d.stream, d.action, d.peer, d.runner_up_peer, d.parent, d.votes,
           CASE WHEN d.action IN ('graft', 'switch') THEN d.peer END AS asked
    FROM dj_dec d WHERE d.kind = 'parent_choice' AND d.sw = 0 AND d.action IN ({", ".join(q(a) for a in CHOICES)})
), ans AS (
    SELECT c.k, c.src, c.node, c.n, arg_min(a.kind = 'admitted', [a.t_ms, a.n]) AS took
    FROM c JOIN {answers} a ON a.k = c.k AND a.src = c.src AND a.node = c.asked AND a.peer = c.node
         AND a.stream = c.stream AND a.t_ms >= c.t_ms AND a.t_ms <= c.t_ms + {OPEN_TIMEOUT_MS}
    GROUP BY ALL
), opened AS (
    SELECT c.k, c.src, c.node, c.n, max(p.from_ms) AS since
    FROM c JOIN dj_piv p ON p.k = c.k AND p.src = c.src AND p.node = c.node AND p.stream = c.stream
         AND p.parent = c.parent AND p.from_ms <= c.t_ms AND p.to_ms > c.t_ms
    GROUP BY ALL
)
SELECT c.*, coalesce(a.took, false) AS took,
       CASE WHEN c.asked IS NOT NULL AND coalesce(a.took, false) THEN c.asked ELSE c.parent END AS choice,
       coalesce(c.t_ms - o.since < {SWITCH_HOLD_MS}, false) AS held
FROM c LEFT JOIN ans a USING (k, src, node, n) LEFT JOIN opened o USING (k, src, node, n);
CREATE OR REPLACE TEMP TABLE dj_cand AS
WITH x AS (
    SELECT DISTINCT k, src, node, n, t_ms, stream, asked, took, parent, x FROM (
        SELECT c.*, unnest([c.peer, c.runner_up_peer, c.parent]) AS x FROM dj_check c)
    WHERE x IS NOT NULL
), x1 AS (
    SELECT * FROM x WHERE x IS DISTINCT FROM parent AND x IS DISTINCT FROM asked
), own AS ({latest("x1", "dj_ans_own", "a.peer = c.node AND a.stream = c.stream")}
), x2 AS (
    SELECT * FROM x1 ANTI JOIN own USING (k, src, node, n, x)
), stream AS ({latest("x2", "dj_ans_stream", "a.stream = c.stream")}
), x3 AS (
    SELECT x2.*, s.node IS NOT NULL AS seed
    FROM x2 ANTI JOIN stream USING (k, src, node, n, x)
    LEFT JOIN (SELECT DISTINCT k, src, node FROM dj_seed WHERE sw = 0) s
         ON s.k = x2.k AND s.src = x2.src AND s.node = x2.x
), copy AS (
    SELECT c.k, c.src, c.node, c.n, c.x,
           CASE WHEN a.peer IS DISTINCT FROM c.node THEN CASE WHEN a.t_ms >= c.t_ms - {DECLINE_BACKOFF_MS} THEN a.free END
                WHEN a.prev_ms >= c.t_ms - {DECLINE_BACKOFF_MS} THEN a.prev_free END AS took
    FROM (SELECT * FROM x3 WHERE seed) c
    ASOF JOIN dj_ans_seed a ON a.k = c.k AND a.src = c.src AND a.node = c.x AND c.t_ms >= a.t_ms
), relay AS (
    SELECT * FROM x3 WHERE NOT seed
), rt AS (
    SELECT r.k, r.src, r.node, r.n, r.x, avg(m.truth_bps) AS truth_bps
    FROM relay r JOIN dj_truth m ON m.k = r.k AND m.src = r.src AND m.node = r.x AND {within("r.t_ms")}
    GROUP BY ALL
), rc AS (
    SELECT r.*, t.children FROM relay r ASOF LEFT JOIN dj_truth t
    ON t.k = r.k AND t.src = r.src AND t.node = r.x AND r.t_ms >= t.t_ms
), rcc AS (
    SELECT r.*, coalesce(c.stream_bps, s.cost_bps) AS c
    FROM rc r ASOF LEFT JOIN (SELECT * FROM dj_cost_ms WHERE sw = 0) c
         ON c.k = r.k AND c.src = r.src AND c.node = r.x AND r.t_ms >= c.t_ms
    LEFT JOIN dj_streams s ON s.k = r.k AND s.src = r.src AND s.sw = 0
), rco AS (
    SELECT r.*, coalesce(o.others_bps, 0) AS others_bps
    FROM rcc r ASOF LEFT JOIN (SELECT * FROM dj_others_ms WHERE sw = 0) o
         ON o.k = r.k AND o.src = r.src AND o.node = r.x AND r.t_ms >= o.t_ms
), rci AS (
    SELECT r.*, i.stream AS interior
    FROM rco r ASOF LEFT JOIN dj_interior i ON i.k = r.k AND i.src = r.src AND i.node = r.x AND r.t_ms >= i.t_ms
), room AS (
    SELECT r.k, r.src, r.node, r.n, r.x,
           CASE WHEN r.interior IS NULL OR r.interior = r.stream THEN {INTERIOR_UTILIZATION}
                ELSE {EXTRA_UTILIZATION} END
               * t.truth_bps - (coalesce(r.children, 0) * r.c + r.others_bps) >= r.c AS took
    FROM rci r LEFT JOIN rt t USING (k, src, node, n, x)
)
SELECT x.k, x.src, x.node, x.n, x.x, h.node IS NOT NULL AS dishonest,
       CASE WHEN x.x = x.parent THEN true WHEN x.x = x.asked THEN x.took
            ELSE coalesce(o.took, s.took, y.took, r.took, false) END AS available,
       CASE WHEN x.x = x.parent THEN 'parent' WHEN x.x = x.asked THEN 'asked' WHEN o.took IS NOT NULL THEN 'own'
            WHEN s.took IS NOT NULL THEN 'stream' WHEN y.took IS NOT NULL THEN 'seed_copy' WHEN x3.seed THEN 'seed'
            ELSE 'room' END AS basis
FROM x LEFT JOIN own o USING (k, src, node, n, x)
LEFT JOIN stream s USING (k, src, node, n, x)
LEFT JOIN x3 USING (k, src, node, n, x)
LEFT JOIN copy y USING (k, src, node, n, x)
LEFT JOIN room r USING (k, src, node, n, x)
LEFT JOIN (SELECT DISTINCT k, src, node FROM dj_hostile) h ON h.k = x.k AND h.src = x.src AND h.node = x.x;
CREATE OR REPLACE TEMP TABLE dj_lag AS
WITH cand AS (
    SELECT c.k, c.src, c.node, c.n, c.t_ms, c.stream, x.x FROM dj_check c JOIN dj_cand x USING (k, src, node, n)
),
{lag_sql("cand", "lag")}
SELECT l.*, p.chunks FROM lag l LEFT JOIN lag_pub p USING (k, src, node, n);
"""


def choice_sql():
    """The parent_choice judge's rows, with the stream and the choice:
    every check of dj_check but a refused graft. Its charged chunks are
    span_sql's."""
    later = "x.choice_ms - x.alt_ms > x.margin"
    known = "x.chunks IS NULL OR x.choice_ms IS NULL"
    return f"""
WITH cl AS (
    SELECT l.k, l.src, l.node, l.n, l.x, l.lag_ms, l.chunks, a.dishonest, a.available AND NOT a.dishonest AS counted
    FROM dj_lag l JOIN dj_cand a USING (k, src, node, n, x)
), pc AS (
    SELECT c.k, c.src, c.node, c.n,
           any_value(cl.lag_ms) FILTER (WHERE cl.x = c.choice) AS choice_ms,
           bool_or(cl.dishonest) FILTER (WHERE cl.x = c.choice) AS choice_dishonest,
           any_value(cl.lag_ms) FILTER (WHERE cl.x = c.parent) AS parent_ms,
           bool_or(cl.counted) AS honest, min(cl.lag_ms) FILTER (WHERE cl.counted) AS best_ms,
           min(cl.lag_ms) FILTER (WHERE cl.counted AND cl.x IS DISTINCT FROM c.parent) AS rival_ms,
           max(cl.chunks) AS chunks
    FROM dj_check c JOIN cl USING (k, src, node, n) WHERE c.choice IS NOT NULL GROUP BY ALL
), t AS (
    SELECT c.*, pc.choice_ms, pc.choice_dishonest, pc.parent_ms, pc.honest, pc.best_ms, pc.rival_ms, pc.chunks,
           CASE WHEN c.action = 'graft' THEN {SWITCH_MARGIN_MS}
                ELSE greatest({SWITCH_MARGIN_MS}, pc.parent_ms / 4.0) END AS margin
    FROM dj_check c LEFT JOIN pc USING (k, src, node, n) WHERE c.choice IS NOT NULL
), x AS (
    SELECT t.*,
           CASE t.action WHEN 'graft' THEN t.best_ms WHEN 'vote' THEN t.choice_ms
                ELSE CASE WHEN (t.action = 'switch' OR (NOT t.held AND t.votes + 1 >= {SWITCH_CHECKS}))
                               AND t.rival_ms + t.margin < t.parent_ms THEN t.rival_ms ELSE t.parent_ms END
           END AS alt_ms
    FROM t
)
SELECT {judged_row(
        k="x.k", src="x.src", node="x.node", n="x.n", sw="x.sw", t_ms="x.t_ms", kind="'parent_choice'",
        rule="x.action",
        how=f"CASE WHEN {known} THEN NULL WHEN x.action = 'vote' THEN 'vote' "
            f"WHEN x.action = 'reset' AND x.held THEN 'held' "
            f"WHEN x.choice_dishonest AND NOT coalesce(x.honest, false) THEN 'no_honest' "
            f"WHEN coalesce({later}, false) THEN CASE WHEN x.choice_dishonest THEN 'dishonest_parent' ELSE 'later' END "
            f"ELSE 'best' END",
        wrong=f"CASE WHEN {known} THEN NULL ELSE coalesce({later}, false) END",
        lag_ms="x.choice_ms - x.alt_ms")},
       x.stream, x.choice, x.alt_ms
FROM x
"""


def refused_sql():
    """The refused_graft judge's rows (module docs), with the stream, over
    the decline judges' rows and their charged waits (dj_wait)."""
    return f"""
WITH r AS (
    SELECT * FROM dj_check WHERE action = 'graft' AND choice IS NULL
), decliner AS (
    SELECT r.k, r.src, r.node, r.n, bool_or(w.wrong) AS wrong
    FROM r JOIN (SELECT k, src, node, child, sw, stream, t_ms, wrong FROM dj_adm WHERE kind = 'decline'
                 UNION ALL SELECT k, src, node, child, sw, stream, t_ms, wrong FROM dj_silent) w
         ON w.k = r.k AND w.src = r.src AND w.node = r.asked AND w.child = r.node AND w.sw = 0 AND w.stream = r.stream
         AND w.t_ms >= r.t_ms AND w.t_ms <= r.t_ms + {OPEN_TIMEOUT_MS}
    GROUP BY ALL
), waiting AS (
    SELECT DISTINCT r.k, r.src, r.node, r.n
    FROM r JOIN dj_wait w ON w.k = r.k AND w.src = r.src AND w.child = r.node AND w.sw = 0 AND w.stream = r.stream
         AND w.from_ms <= r.t_ms AND r.t_ms < w.to_ms
), stood AS (
    SELECT r.k, r.src, r.node, r.n, bool_or(a.available AND NOT a.dishonest) AS stood,
           bool_or(a.available AND NOT a.dishonest AND l.lag_ms + {SWITCH_MARGIN_MS} < ak.lag_ms) AS better
    FROM r JOIN dj_cand a ON a.k = r.k AND a.src = r.src AND a.node = r.node AND a.n = r.n
    JOIN dj_lag l ON l.k = a.k AND l.src = a.src AND l.node = a.node AND l.n = a.n AND l.x = a.x
    LEFT JOIN dj_lag ak ON ak.k = r.k AND ak.src = r.src AND ak.node = r.node AND ak.n = r.n AND ak.x = r.asked
    GROUP BY ALL
), graft AS (
    SELECT r.k, r.src, r.node, r.n, min(d.t_ms) AS next_ms
    FROM r JOIN dj_check d ON d.k = r.k AND d.src = r.src AND d.node = r.node AND d.stream = r.stream
         AND d.action = 'graft' AND d.t_ms > r.t_ms
    GROUP BY ALL
), opened AS (
    SELECT r.k, r.src, r.node, r.n, min(p.from_ms) AS next_ms
    FROM r JOIN dj_piv p ON p.k = r.k AND p.src = r.src AND p.node = r.node AND p.stream = r.stream
         AND p.parent IS NOT NULL AND p.from_ms > r.t_ms
    GROUP BY ALL
), h AS (
    SELECT r.k, r.src, r.node, r.n,
           CASE WHEN coalesce(d.wrong, false) THEN 'decliner' WHEN w.k IS NOT NULL THEN 'waiting'
                WHEN coalesce(s.better, false) THEN 'available' WHEN coalesce(s.stood, false) THEN 'not_better'
                ELSE 'unavailable' END AS how,
           (least(coalesce(g.next_ms, j.end_ms), coalesce(o.next_ms, j.end_ms), r.t_ms + {HORIZON_MS}, j.end_ms)
            - r.t_ms) / 1000.0 AS wait_s
    FROM r JOIN dj_jobs j USING (k, src)
    LEFT JOIN decliner d USING (k, src, node, n) LEFT JOIN waiting w USING (k, src, node, n)
    LEFT JOIN stood s USING (k, src, node, n) LEFT JOIN graft g USING (k, src, node, n)
    LEFT JOIN opened o USING (k, src, node, n)
)
SELECT {judged_row(
        k="r.k", src="r.src", node="r.node", n="r.n", sw="r.sw", t_ms="r.t_ms", kind="'refused_graft'",
        rule="r.action", how="h.how", wrong="h.how = 'available'", wait_s="greatest(h.wait_s, 0)")},
       r.stream
FROM r JOIN h USING (k, src, node, n)
"""


def prune_sql():
    """The prune judge's rows (module docs), over dj_choice's parent
    choices, dj_refused's refused grafts and dj_wait's charged waits."""
    lossy = (f"(lo.expected >= {PRUNE_MIN_EXPECTED} AND lo.missed > {PRUNE_MISS_RATE} * lo.expected "
             f"AND op.open_ms <= p.t_ms - {PRUNE_MIN_AGE_MS})")
    how = (f"CASE WHEN u.k IS NULL THEN NULL WHEN dl.delivered IS NULL THEN 'idle' "
           f"WHEN coalesce({lossy}, false) THEN 'lossy' "
           f"WHEN w.to_sec <= w.sec THEN 'cut' WHEN l.before_ms IS NULL OR l.after_ms IS NULL THEN NULL "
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
), lo AS (
    SELECT e.k, e.src, e.node, e.n, count(*) AS expected,
           count(*) FILTER (WHERE NOT coalesce(h.how = 'push' AND h.peer = e.peer, false)) AS missed
    FROM (
        SELECT p.k, p.src, p.node, p.n, p.peer, b.seq,
               row_number() OVER (PARTITION BY p.k, p.src, p.node, p.n ORDER BY b.pub_ms DESC, b.seq DESC) AS i
        FROM p JOIN op ON op.k = p.k AND op.src = p.src AND op.node = p.node AND op.n = p.n
        JOIN dj_pub b ON b.k = p.k AND b.src = p.src AND b.stream = p.stream AND b.pub_ms >= op.open_ms
             AND b.pub_ms < p.t_ms) e
    LEFT JOIN dj_holds h ON h.k = e.k AND h.src = e.src AND h.node = e.node AND h.seq = e.seq
    WHERE e.i <= {PRUNE_MIN_EXPECTED}
    GROUP BY ALL
), ch AS (
    SELECT p.k, p.src, p.node, p.n, min(c.t_ms) AS cut_ms
    FROM p JOIN (SELECT k, src, node, stream, t_ms FROM dj_choice WHERE wrong
                 UNION ALL SELECT k, src, node, stream, t_ms FROM dj_refused WHERE wrong
                 UNION ALL SELECT k, src, child, stream, from_ms FROM dj_wait WHERE sw = 0) c
         ON c.k = p.k AND c.src = p.src AND c.node = p.node AND c.stream = p.stream
         AND c.t_ms >= p.t_ms AND c.t_ms <= p.t_ms + {HORIZON_MS}
    GROUP BY ALL
), nx AS (
    SELECT p.k, p.src, p.node, p.n, min(x.t_ms) AS cut_ms
    FROM p JOIN p x ON x.k = p.k AND x.src = p.src AND x.node = p.node AND x.stream = p.stream
         AND (x.t_ms > p.t_ms OR (x.t_ms = p.t_ms AND x.n > p.n)) AND x.t_ms <= p.t_ms + {HORIZON_MS}
    GROUP BY ALL
), w AS (
    SELECT p.k, p.src, p.node, p.n, p.stream, p.t_ms // 1000 AS sec,
           greatest(coalesce(op.open_ms, 0), p.t_ms - {HORIZON_MS}) // 1000 AS from_sec,
           least(ch.cut_ms, nx.cut_ms, p.t_ms + {HORIZON_MS}) // 1000 AS to_sec
    FROM p LEFT JOIN op ON op.k = p.k AND op.src = p.src AND op.node = p.node AND op.n = p.n
    LEFT JOIN ch ON ch.k = p.k AND ch.src = p.src AND ch.node = p.node AND ch.n = p.n
    LEFT JOIN nx ON nx.k = p.k AND nx.src = p.src AND nx.node = p.node AND nx.n = p.n
), l AS (
    SELECT w.k, w.src, w.node, w.n,
           sum(x.lag_sum) FILTER (WHERE x.sec < w.sec) / nullif(sum(x.chunks) FILTER (WHERE x.sec < w.sec), 0)
               AS before_ms,
           sum(x.lag_sum) FILTER (WHERE x.sec > w.sec) / nullif(sum(x.chunks) FILTER (WHERE x.sec > w.sec), 0)
               AS after_ms,
           sum(x.chunks) FILTER (WHERE x.sec > w.sec) AS chunks
    FROM w JOIN dj_lagsec x ON x.k = w.k AND x.src = w.src AND x.node = w.node AND x.stream = w.stream
         AND x.sec >= w.from_sec AND x.sec <= w.to_sec
    GROUP BY ALL
), u AS (SELECT DISTINCT k, src FROM dj_pub)
SELECT {judged_row(
        k="p.k", src="p.src", node="p.node", n="p.n", sw="p.sw", t_ms="p.t_ms", kind="'prune'", rule="p.why",
        how=how,
        wrong=f"CASE {how} WHEN 'idle' THEN false WHEN 'lossy' THEN false WHEN 'no_worse' THEN false "
              f"WHEN 'worse' THEN true END",
        lag_ms="l.after_ms - l.before_ms", chunks="l.chunks")}
FROM p JOIN w ON w.k = p.k AND w.src = p.src AND w.node = p.node AND w.n = p.n
LEFT JOIN dl ON dl.k = p.k AND dl.src = p.src AND dl.node = p.node AND dl.n = p.n
LEFT JOIN op ON op.k = p.k AND op.src = p.src AND op.node = p.node AND op.n = p.n
LEFT JOIN lo ON lo.k = p.k AND lo.src = p.src AND lo.node = p.node AND lo.n = p.n
LEFT JOIN l ON l.k = p.k AND l.src = p.src AND l.node = p.node AND l.n = p.n
LEFT JOIN u ON u.k = p.k AND u.src = p.src
"""


def span_sql():
    """The statement making dj_span: each wrong parent choice's charged
    chunks (module docs: Charged once): its stream's chunks published in
    the seconds after its own through the end of its choice's tenure (the
    node's next change of parent of the stream to another), its next wrong
    parent choice of the stream, the horizon's end or the run's,
    whichever comes first; and real_ms, the node's own mean hold lag of
    them (dj_lagsec's), NULL without one."""
    return f"""
CREATE OR REPLACE TEMP TABLE dj_span AS
WITH c AS (
    SELECT k, src, node, n, t_ms, stream, choice FROM dj_choice WHERE wrong
), ten AS (
    SELECT c.k, c.src, c.node, c.n, min(p.from_ms) AS end_ms
    FROM c JOIN dj_piv p ON p.k = c.k AND p.src = c.src AND p.node = c.node AND p.stream = c.stream
         AND p.from_ms > c.t_ms AND p.parent IS DISTINCT FROM c.choice
    GROUP BY ALL
), nx AS (
    SELECT c.k, c.src, c.node, c.n, min(x.t_ms) AS end_ms
    FROM c JOIN c x ON x.k = c.k AND x.src = c.src AND x.node = c.node AND x.stream = c.stream
         AND (x.t_ms > c.t_ms OR (x.t_ms = c.t_ms AND x.n > c.n))
    GROUP BY ALL
), e AS (
    SELECT c.k, c.src, c.node, c.n, c.t_ms, c.stream,
           least(c.t_ms + {HORIZON_MS}, t.end_ms, x.end_ms, j.end_ms) AS end_ms
    FROM c JOIN dj_jobs j USING (k, src)
    LEFT JOIN ten t USING (k, src, node, n) LEFT JOIN nx x USING (k, src, node, n)
), pub AS (
    SELECT e.k, e.src, e.node, e.n, coalesce(sum(p.chunks), 0) AS chunks
    FROM e LEFT JOIN dj_pubsec p ON p.k = e.k AND p.src = e.src AND p.stream = e.stream
         AND p.sec > e.t_ms // 1000 AND p.sec <= e.end_ms // 1000
    GROUP BY ALL
), own AS (
    SELECT e.k, e.src, e.node, e.n, sum(l.lag_sum) / nullif(sum(l.chunks), 0) AS real_ms
    FROM e JOIN dj_lagsec l ON l.k = e.k AND l.src = e.src AND l.node = e.node AND l.stream = e.stream
         AND l.sec > e.t_ms // 1000 AND l.sec <= e.end_ms // 1000
    GROUP BY ALL
)
SELECT p.k, p.src, p.node, p.n, p.chunks, o.real_ms FROM pub p LEFT JOIN own o USING (k, src, node, n);
"""


def waits_sql():
    """The statement making dj_wait: each wait's charge (module docs:
    Waits), the decline or shed row (k, src, node, n) it is charged to,
    with its wait_s (NULL where censored) and censored_s (NULL where not),
    and its span: the child, sw and stream waiting, from_ms (the
    decision's) and to_ms (the admission's, or the run's end), from the
    decline rows of dj_adm and dj_silent and the rows of dj_shed."""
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
       CASE WHEN c.next_ms IS NULL THEN (j.end_ms - c.t_ms) / 1000.0 END AS censored_s,
       c.child, c.sw, c.stream, c.t_ms AS from_ms, coalesce(c.next_ms, j.end_ms) AS to_ms
FROM c JOIN dj_jobs j USING (k, src) WHERE c.i = 1;
"""


def select_cols(over):
    """SQL: JUDGED_COLS in order, each `r`'s but those `over` gives."""
    return ", ".join(f"{over[c]} AS {c}" if c in over else f"r.{c}" for c in JUDGED_COLS)


def judged_sql():
    """The statements making dj_judged, a row a judged decision (or a
    no_shed bin): JUDGED_COLS, with its role, fill and phase."""
    cols = ", ".join(JUDGED_COLS)
    waited = {"wait_s": "coalesce(w.wait_s, CASE WHEN w.censored_s IS NULL THEN 0 END)",
              "censored_s": "w.censored_s"}
    charged = {"late": "CASE WHEN r.wrong THEN coalesce(ch.late, 0) END",
               "missed": "CASE WHEN r.wrong THEN coalesce(ch.missed, 0) END"}
    charges = (lambda kind: f"LEFT JOIN dj_charges ch ON ch.k = r.k AND ch.src = r.src AND ch.node = r.node "
               f"AND ch.n = r.n AND ch.kind = {q(kind)}")
    return f"""
CREATE OR REPLACE TEMP TABLE dj_adm AS {admission_sql()};
{depth_sql()}
CREATE OR REPLACE TEMP TABLE dj_silent AS {silent_sql()};
CREATE OR REPLACE TEMP TABLE dj_shed AS {shed_sql()};
{waits_sql()}
{charges_sql()}
{no_shed_sql()}
{hits_sql()}
CREATE OR REPLACE TEMP TABLE dj_noshed AS {no_shed_rows_sql()};
CREATE OR REPLACE TEMP TABLE dj_copies AS {copies_sql()};
{checks_sql()}
CREATE OR REPLACE TEMP TABLE dj_choice AS {choice_sql()};
CREATE OR REPLACE TEMP TABLE dj_refused AS {refused_sql()};
CREATE OR REPLACE TEMP TABLE dj_prune AS {prune_sql()};
{span_sql()}
CREATE OR REPLACE TEMP TABLE dj_rows AS
SELECT {select_cols({**charged, "lost": "CASE WHEN r.wrong THEN coalesce(hi.hits, 0) END"})}
FROM dj_adm r {charges("admit")}
LEFT JOIN dj_hits hi ON hi.k = r.k AND hi.src = r.src AND hi.node = r.node AND hi.n = r.n AND hi.kind = 'admit'
WHERE r.kind = 'admit'
UNION ALL SELECT {select_cols(waited)} FROM dj_adm r LEFT JOIN dj_wait w USING (k, src, node, n)
    WHERE r.kind = 'decline'
UNION ALL SELECT {select_cols(waited)} FROM dj_silent r LEFT JOIN dj_wait w USING (k, src, node, n)
UNION ALL SELECT {select_cols({**waited, **charged})} FROM dj_shed r LEFT JOIN dj_wait w USING (k, src, node, n)
    {charges("shed")}
UNION ALL SELECT {cols} FROM dj_noshed
UNION ALL SELECT {cols} FROM dj_copies
UNION ALL SELECT {select_cols({"chunks": "CASE WHEN r.wrong THEN s.chunks END",
                               "lag_ms": "CASE WHEN r.wrong AND s.real_ms IS NOT NULL "
                                         "THEN greatest(0, s.real_ms - r.alt_ms) ELSE r.lag_ms END"})}
    FROM dj_choice r LEFT JOIN dj_span s USING (k, src, node, n)
UNION ALL SELECT {cols} FROM dj_refused
UNION ALL SELECT {cols} FROM dj_prune;
CREATE OR REPLACE TEMP TABLE dj_judged AS
SELECT r.*, coalesce(o.role, 'unknown') AS role, coalesce(t.fill, 'unknown') AS fill,
       coalesce(p.phase, {q(TAIL)}) AS phase
FROM dj_rows r LEFT JOIN dj_role o USING (k, src, node)
ASOF LEFT JOIN dj_truth t ON t.k = r.k AND t.src = r.src AND t.node = r.node AND r.t_ms >= t.t_ms
LEFT JOIN dj_phase p ON p.k = r.k AND p.src = r.src AND p.sec = r.t_ms // 1000;
"""


def catalog_tables(conn):
    """The catalog's tables and views, by name, each its columns' names."""
    from . import scoring

    return {t: set(c) for t, c in conn.execute(scoring.COLUMNS_SQL).fetchall()}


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
    per = lambda x: f"{exact_sum(x, 'r.wrong')} / nullif(any_value(m.node_min), 0)"  # noqa: E731
    mean = lambda x: exact_mean(x, "r.wrong")  # noqa: E731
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
       {per("r.missed")} AS missed, {per("r.lost")} AS lost, {mean("r.queue_ms")} AS queue_ms,
       {per("r.copy_s")} AS copy_s, {mean("r.reach_s")} AS reach_s, {per("r.no_copy")} AS no_copy,
       {per(LAGGED.replace("lag_ms", "r.lag_ms").replace("chunks", "r.chunks"))} AS lag_s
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
           {exact_mean("r.shortfall_bps")} AS shortfall_bps, {exact_mean("r.meter_bps")} AS meter_bps,
           {exact_mean("r.margin_bps")} AS margin_bps,
           {exact_sum("r.meter_bps")} / nullif({exact_sum("r.shortfall_bps")}, 0) AS meter_share,
           {exact_sum("r.margin_bps")} / nullif({exact_sum("r.shortfall_bps")}, 0) AS margin_share,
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


def standing_text(indent="  ", width=72):
    """STANDING as a list: each kind at `indent`, its text beside it,
    wrapped at `width` columns."""
    return "\n".join(textwrap.fill(STANDING[k], width, initial_indent=f"{indent}{k:<16}",
                                   subsequent_indent=indent + " " * 16, break_on_hyphens=False,
                                   break_long_words=False) for k in KINDS)


def report_text(results):
    """The report's text: each judge's standing on the three tests
    (STANDING), then each section's table."""
    out = ["## standing\n", standing_text(), "\n\n"]
    for name, r in results.items():
        out.append(f"## {name}\n")
        out.append(engine.render_table(r.names, [[forecast.fmt(v) for v in row] for row in r.values()]))
        out.append("\n")
    return "".join(out)
