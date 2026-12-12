-- Copyright 2026 Strims contributors
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- One fleetsim run (an experiment's cell, arm and seed) as tracks on one
-- time axis, long form: each row is one series' value in one `track` for
-- the bin from t_h hours after the run's start. A bin is 10 minutes, or
-- the least multiple of 10 minutes that keeps the run to 2000 bins.
--
--   load     demand_mbps (the streams' viewers times their bitrates),
--            capacity_mbps (the serving relays') and egress_mbps (what the
--            nodes sent), each the mean of the bin's ticks
--   relays   live, serving and routed relays, each the mean of the bin's
--            ticks
--   bad      the fleet's bad viewer-minutes in the bin by cause
--            (fleet_bad_of's *_minutes)
--   actions  the controller's creates (refusals aside) and deletes in the
--            bin
WITH job AS (
    SELECT k, src FROM experiment_jobs
    WHERE exp_id = $exp AND cell = $cell AND arm_label = $arm AND seed = $seed
    LIMIT 1
), bin AS (
    SELECT greatest(1, ceil(max(t.t_s) / 2000 / 600)) * 600 AS s FROM job JOIN fleet_ticks t USING (k, src)
), ticks AS (
    SELECT floor(t.t_s / (SELECT s FROM bin)) * (SELECT s FROM bin) / 3600 AS t_h, t.demand_mbps, t.capacity_mbps, t.egress_mbps, t.relays_live,
           t.relays_serving, t.relays_routed
    FROM job JOIN fleet_ticks t USING (k, src)
), bad AS (
    SELECT floor(b.t_s / (SELECT s FROM bin)) * (SELECT s FROM bin) / 3600 AS t_h,
           sum(b.shortfall_minutes) AS shortfall_minutes, sum(b.stall_minutes) AS stall_minutes,
           sum(b.startup_minutes) AS startup_minutes, sum(b.outage_minutes) AS outage_minutes,
           sum(b.churn_minutes) AS churn_minutes, sum(b.stranded_minutes) AS stranded_minutes
    FROM fleet_bad_of((SELECT list({'k': k, 'src': src}) FROM job)) b GROUP BY 1
), acts AS (
    SELECT floor(a.t_s / (SELECT s FROM bin)) * (SELECT s FROM bin) / 3600 AS t_h, count(*) FILTER (WHERE a.kind = 'create' AND a.error IS NULL) AS creates,
           count(*) FILTER (WHERE a.kind = 'delete' AND a.error IS NULL) AS deletes
    FROM job JOIN fleet_actions a USING (k, src) GROUP BY 1
), bins AS (
    SELECT t_h, avg(demand_mbps) AS demand, avg(capacity_mbps) AS capacity, avg(egress_mbps) AS egress,
           avg(relays_live) AS live, avg(relays_serving) AS serving, avg(relays_routed) AS routed
    FROM ticks GROUP BY t_h
)
SELECT 'load' AS track, t_h, series, value
FROM bins UNPIVOT (value FOR series IN (demand, capacity, egress))
UNION ALL
SELECT 'relays', t_h, series, value FROM bins UNPIVOT (value FOR series IN (live, serving, routed))
UNION ALL
SELECT 'bad', t_h, series, value
FROM bad UNPIVOT (value FOR series IN (shortfall_minutes, stall_minutes, startup_minutes, outage_minutes, churn_minutes,
                                       stranded_minutes))
UNION ALL
SELECT 'actions', t_h, series, value FROM acts UNPIVOT (value FOR series IN (creates, deletes))
ORDER BY track, series, t_h;
