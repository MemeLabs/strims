-- Copyright 2026 Strims contributors
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- An experiment's runs by cell and seed, per arm, in a run state of the
-- vocabulary's (crates/strims-wan/vocab.toml's run_states): healthy, a
-- ramp (a collapse whose honest q0.9 lag never passed DELIVERY_MAX_MS,
-- 4250 ms: viewers some seconds behind who catch up), or a collapse (an
-- unhealthy spell of 8 s or more past startup). A structural cell (the
-- scoring macros' structural: every arm collapses on every seed it ran)
-- says nothing about the arms, and the grid greys it.
-- Every count is by one rule, `collapse_rule`, that of all the
-- experiment's arms (collapse_rule_of): 'verdict', simlab.verdict's, or
-- 'outcome', delivery and lag alone, where in some cell the arms ran
-- different swarm controllers. `collapsed` (the state's), `onset` and
-- `unhealthy` are health_of's by it; `lag_max` is the verdict's by either.
WITH view_rule AS MATERIALIZED (
    -- The rule the view's runner set the session's from (simlab.engine's set_rule), else read here.
    SELECT arms_rule($exp) AS collapse_rule
), ej AS MATERIALIZED (
    SELECT arm_label, cell, seed, k, src FROM experiment_jobs WHERE exp_id = $exp
), runs AS (
    SELECT e.arm_label AS arm, e.cell, e.seed, e.k, h.collapsed, v.lag_max, h.onset, h.unhealthy
    FROM ej e JOIN verdicts v USING (k, src)
    JOIN health_of((SELECT coalesce(list({'cell': cell, 'k': k}), []) FROM ej),
                   collapse_rule := session_rule((SELECT collapse_rule FROM view_rule))) h USING (k, src)
), structural AS (
    SELECT cell FROM structural($exp, collapse_rule := session_rule((SELECT collapse_rule FROM view_rule)))
)
SELECT r.arm, r.cell, r.seed, r.k,
       CASE WHEN NOT r.collapsed THEN 'healthy'
            WHEN r.lag_max < 4250 THEN 'ramp'
            ELSE 'collapse' END AS state,
       s.cell IS NOT NULL AS structural,
       r.onset, round(r.unhealthy, 3) AS unhealthy, r.lag_max,
       -- Per arm: its collapses (ramps among them), and those outside the structural cells.
       sum(r.collapsed::INT) OVER (PARTITION BY r.arm) AS arm_collapsed,
       sum((r.collapsed AND s.cell IS NULL)::INT) OVER (PARTITION BY r.arm) AS arm_collapsed_not_structural,
       (SELECT collapse_rule FROM view_rule) AS collapse_rule
FROM runs r LEFT JOIN structural s USING (cell)
ORDER BY r.arm, r.cell, r.seed
