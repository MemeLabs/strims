-- Copyright 2026 Strims contributors
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- A fleetsim experiment's runs, long form: each row is one run's (cell,
-- arm, seed) value of one `metric`:
--
--   score            the run's score (fleet_runs_of), in its currency
--   cost             its cost, every kind
--   bad share        its bad viewer-minutes' share of its viewer-minutes
--   creates a day    the relays its controller created a day
--                    (fleet_churn_of)
--   rebuy share      the share of its deletes a create in the same hub
--                    replaced within $t minutes (fleet_rebuys_of)
--   life p50 (h)     its deleted relays' median life (fleet_churn_of)
WITH runs AS (
    SELECT list({'k': k, 'src': src}) AS r FROM experiment_jobs WHERE exp_id = $exp
), f AS (
    SELECT f.k, f.src, f.cell, f.arm, f.seed::BIGINT AS seed, f.score, f.cost, f.bad_share, c.creates_a_day,
           b.rebought_share, c.life_p50_h
    FROM fleet_runs_of((SELECT r FROM runs)) f
    JOIN fleet_churn_of((SELECT r FROM runs)) c USING (k, src)
    LEFT JOIN fleet_rebuys_of((SELECT r FROM runs), CAST($t AS DOUBLE) * 60) b USING (k, src)
)
SELECT cell, arm, seed, k, metric, value
FROM f UNPIVOT (value FOR metric IN (score AS 'score', cost AS 'cost', bad_share AS 'bad share',
                                     creates_a_day AS 'creates a day', rebought_share AS 'rebuy share',
                                     life_p50_h AS 'life p50 (h)'))
ORDER BY cell, metric, arm, seed;
