-- Copyright 2026 Strims contributors
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- suite.py's scoring as the catalog's macros: what its scorecards, arm
-- scores and races compute, here once (suite.py prints what they return).
-- catalog.py loads them (scoring_sql) after what it makes itself:
-- metric_defs, job_runs, job_metrics and job_metrics_of from suite.py's
-- METRICS, and t975, Student's t. It fills in each @{...}: a constant of
-- suite.py's, verdict.py's or its own, or a row field (r.<field>), the
-- field where the rows have it, else NULL. A macro's `-- needs:` line names
-- the tables (or table.column) it reads that a catalog indexed by older
-- code may lack: a session's own objects over such a catalog make it one
-- that fails saying so (catalog.needed). A table macro read as a fallback
-- gives instead, with `-- else none:` lines of its columns, those columns
-- and no rows, and with an `-- else lacking:` line of a column, a row in
-- it naming each need the catalog lacks.
--
-- A side is one arm's runs, a list of {'cell', 'seed', 'k', 'src'}
-- structs: the job k is that arm's run of the cell at the seed, and src
-- the source of the run's own copy (a farm index line's flush, a local
-- invocation's), whose host numbers (job_runs' wall_s, rss_mb) it reads,
-- or NULL for the job's (jobs.src); a job's row and verdict are its own
-- source's, which every copy shares. Two sides pair by (cell, seed): the
-- seeds of A in a cell that B has too (calibrate pairs one arm's seeds
-- N+1..2N with its 1..N by naming them 1..N). A side's order is its runs'
-- order: traces_of breaks ties between cells by it.
-- Only runs whose row the catalog holds count. arm_side(exp, arm) is an
-- experiment's arm as a side (experiment_jobs), and exp_cells(exp_a, exp_b)
-- the cells of exp_b that exp_a has, in exp_b's order: pairs, effects,
-- collapse_test, traces, arm_cells and arm_score take (exp_a, arm_a,
-- exp_b, arm_b) and score arm_b of exp_b against arm_a of exp_a over those
-- cells, as `suite.py score exp_a:arm_a exp_b:arm_b` does; the *_of macros
-- take a cell list and two sides.
--
--   SELECT cell, metric, effect, lo, hi, mark FROM effects('s8ed1e', 'p4tf', 's8ed1e', 'vouch')
--   WHERE mark <> ' ' ORDER BY cell_ord, ord;

-- The binary exponent of a positive a: floor(log2(a)), one less or more
-- where log2 rounds across a power of two (sketch_floor's).
CREATE OR REPLACE MACRO sketch_exp(a) AS
    floor(log2(a)) - (pow(2.0, floor(log2(a))) > a)::INT + (pow(2.0, floor(log2(a)) + 1) <= a)::INT;

-- The lower bound of the bucket of a positive a at binary exponent e:
-- 2^e (1 + m/@{sketch_sub}), m the top bits of a / 2^e - 1, every step
-- exact for a double (sketch_floor's).
CREATE OR REPLACE MACRO sketch_lo(a, e) AS
    pow(2.0, e) * (1 + floor((a / pow(2.0, e) - 1) * @{sketch_sub}) / @{sketch_sub});

-- x read through the lab's and the sims' log sketch (simlab.sketch,
-- strims_base::stats::sketch): the greatest point of its grid not above x,
-- @{sketch_sub} buckets a doubling. A positive x reads as its bucket's
-- lower bound (never above it, at most 1/129 under, integers under 256
-- exactly), 0 as itself, a negative x as its magnitude rounded up to the
-- grid, negated; NaN and the infinities as they are. A DOUBLE, an integer
-- x (to 2^53) as the integer it reads as.
CREATE OR REPLACE MACRO sketch_floor(x) AS
    CASE WHEN NOT isfinite(x) THEN x::DOUBLE
         WHEN x > 0 THEN sketch_lo(x, sketch_exp(x))
         WHEN x < 0 THEN CASE WHEN sketch_lo(-x, sketch_exp(-x)) = -x THEN x::DOUBLE
                              ELSE -(sketch_lo(-x, sketch_exp(-x)) + pow(2.0, sketch_exp(-x)) / @{sketch_sub}) END
         WHEN x = 0 THEN 0::DOUBLE END;

-- The p-th percentile (an integer from 0 to 100, a constant) of the values
-- x, read through the sketch (sketch_floor): the value of rank max(1,
-- ceil(p n / 100)) of x's n, NULLs left out, as quantile_disc gives it
-- for p / 100 as a DECIMAL, whose rank it computes in integers
-- (test_sketch holds it to the rank for every n to 1000 and p 0 to 100).
-- NULL for no values. FILTER is an aggregate's alone: over a subset,
-- sketch_quantile(CASE WHEN ... THEN x END, p).
CREATE OR REPLACE MACRO sketch_quantile(x, p) AS sketch_floor(quantile_disc(x, p * 0.01));

-- sketch_quantile of each of the percentiles ps (a constant list of
-- integers), as a list in their order.
CREATE OR REPLACE MACRO sketch_quantiles(x, ps) AS
    list_transform(quantile_disc(x, list_transform(ps, lambda sk_p: sk_p * 0.01)), lambda sk_v: sketch_floor(sk_v));

-- Student's t at 97.5 % at df_ degrees of freedom: t975's (catalog.py's
-- t975, df 1 to @{t975_df}), and past them the Cornish-Fisher expansion in
-- 1/df (Abramowitz and Stegun 26.7.5) to 1/df^4, within 1e-10 there.
CREATE OR REPLACE MACRO t975_at(df_) AS
    coalesce((SELECT t FROM t975 WHERE df = df_),
             @{t975_z} + @{t975_g1} / df_ + @{t975_g2} / pow(df_, 2) + @{t975_g3} / pow(df_, 3)
             + @{t975_g4} / pow(df_, 4));

-- The sum of the DOUBLEs xs in their order as Python's sum() adds floats
-- (3.12 on): Neumaier's compensated summation, each addition's rounding
-- error carried apart and added to the sum once at the end, where it is
-- finite and not zero. The scorecards' sums are this: effects_of's means
-- and the sums of squares under their intervals, arm_score_of's geometric
-- means and fisher_p's sum, so those are the Python scoring's bit for bit
-- (hack/sim-suite/golden.py's reference): a left fold strays from it by
-- last bits, which a value on a tie at the places a scorecard prints shows.
-- Every other mean or sum of DOUBLEs a reading takes is this too, of a
-- list in an order of its own (sctp_fit_of's shares and total variation
-- distances, timer_shares_of's means over runs and cells, twin_runs_of's
-- competitor shares, twin_fit_rows' and twin_criterion_rows' means,
-- geometric means and correlations, pearson's, and dynamics' means of the
-- rows' playback fields), so that a query's bits are the same every time:
-- an aggregate's sum of DOUBLEs adds in the order its threads meet the
-- rows, and a distance or a bound a value is at would pass or fail it by
-- them. The rest are of integers, which DuckDB's sum and avg add exactly,
-- and a metric's own SQL (metrics.toml's: depth_mean's six terms) adds as
-- written, as the reference restates it. 0 for an empty list, NULL for
-- NULL or a NULL among xs.
CREATE OR REPLACE MACRO compensated_sum(xs) AS
    list_transform([list_reduce(list_transform(xs, lambda cs_x: {'s': cs_x::DOUBLE, 'c': 0.0::DOUBLE}),
                                lambda cs_acc, cs_y: {'s': cs_acc.s + cs_y.s,
                                                      'c': cs_acc.c + CASE WHEN abs(cs_acc.s) >= abs(cs_y.s)
                                                                           THEN (cs_acc.s - (cs_acc.s + cs_y.s)) + cs_y.s
                                                                           ELSE (cs_y.s - (cs_acc.s + cs_y.s)) + cs_acc.s
                                                                           END},
                                {'s': 0.0::DOUBLE, 'c': 0.0::DOUBLE})],
                   lambda cs_acc: CASE WHEN cs_acc.c <> 0 AND isfinite(cs_acc.c) THEN cs_acc.s + cs_acc.c
                                       ELSE cs_acc.s END)[1];

-- Pearson's correlation of the DOUBLEs xs against ys (lists of one length
-- with no NULL, in an order of their own) in two passes, each sum
-- compensated_sum's, so that it reads the same bits every time where
-- DuckDB's corr adds in the order its threads meet the rows. NULL for
-- fewer than two pairs or a list of one value (where corr is NaN), or for
-- NULL lists.
CREATE OR REPLACE MACRO pearson(xs, ys) AS
    list_transform([{'mx': compensated_sum(xs) / len(xs), 'my': compensated_sum(ys) / len(ys)}],
                   lambda pe_m: list_transform(
                       [{'xy': compensated_sum(list_transform(range(len(xs)),
                                                              lambda pe_i: (xs[pe_i + 1] - pe_m.mx)
                                                                           * (ys[pe_i + 1] - pe_m.my))),
                         'xx': compensated_sum(list_transform(xs, lambda pe_x: (pe_x - pe_m.mx) ** 2)),
                         'yy': compensated_sum(list_transform(ys, lambda pe_y: (pe_y - pe_m.my) ** 2))}],
                       lambda pe_s: CASE WHEN pe_s.xx > 0 AND pe_s.yy > 0
                                         THEN pe_s.xy / sqrt(pe_s.xx * pe_s.yy) END)[1])[1];

-- The hypergeometric probability of x of hits_ in the first n_ of n_ + n2_.
CREATE OR REPLACE MACRO hypergeom_p(x_, n_, n2_, hits_) AS
    exp(lgamma(n_ + 1) - lgamma(x_ + 1) - lgamma(n_ - x_ + 1)
        + lgamma(n2_ + 1) - lgamma(hits_ - x_ + 1) - lgamma(n2_ - hits_ + x_ + 1)
        - lgamma(n_ + n2_ + 1) + lgamma(hits_ + 1) + lgamma(n_ + n2_ - hits_ + 1));

-- The two-sided Fisher exact p of k_ in n_ against m_ in n2_: the
-- probabilities, in order, of every split no likelier than the one seen.
CREATE OR REPLACE MACRO fisher_p(k_, n_, m_, n2_) AS
    least(1.0::DOUBLE, compensated_sum(list_filter(
        list_transform(range(greatest(0, k_ + m_ - n2_), least(n_, k_ + m_) + 1),
                       lambda x: hypergeom_p(x, n_, n2_, k_ + m_)),
        lambda pr: pr <= hypergeom_p(k_, n_, n2_, k_ + m_) * (1 + 1e-9))));

-- The two-sided exact p of strata ({k, n, m, n2} each, non-NULL BIGINT
-- counts: k hits of the first side's n against m of the second's n2)
-- sharing one hit rate within each stratum, whatever the rates between
-- them: conditional on each stratum's margins (n, n2 and k + m), the first
-- side's total hits are the sum of independent hypergeometric counts, whose
-- distribution is the convolution of theirs (each fisher_p's), and the p is
-- the probabilities, in order, of every total no likelier than the one
-- seen, with fisher_p's tolerance. Pooling the strata into one fisher_p
-- instead tests the pooled shares, which differ wherever the strata's rates
-- differ and the sides' runs across them aren't in proportion, however
-- alike the sides are within each. It tests the total alone, so strata
-- shifted in opposite directions offset, and a shift that cancels over
-- them goes unseen. A stratum missing a side (n or n2 0) drops out; one
-- stratum gives fisher_p's bits, as each convolution's first step
-- multiplies by 1; no stratum gives 1, as fisher_p of none does; strata in
-- the caller's order, so a reading's bits are the same every time.
CREATE OR REPLACE MACRO fisher_strata_p(strata) AS
    list_transform([list_reduce(
        list_transform(list_filter(strata, lambda fs_s: fs_s.n > 0 AND fs_s.n2 > 0),
                       lambda fs_s: {'lo': greatest(0, fs_s.k + fs_s.m - fs_s.n2)::BIGINT, 'k': fs_s.k::BIGINT,
                                     'p': list_transform(range(greatest(0, fs_s.k + fs_s.m - fs_s.n2),
                                                               least(fs_s.n, fs_s.k + fs_s.m) + 1),
                                                         lambda fs_x: hypergeom_p(fs_x, fs_s.n, fs_s.n2,
                                                                                  fs_s.k + fs_s.m))}),
        lambda fs_a, fs_b: {'lo': fs_a.lo + fs_b.lo, 'k': fs_a.k + fs_b.k,
                            'p': list_transform(range(len(fs_a.p) + len(fs_b.p) - 1), lambda fs_i: compensated_sum(
                                     list_transform(range(greatest(0, fs_i - len(fs_b.p) + 1),
                                                          least(fs_i, len(fs_a.p) - 1) + 1),
                                                    lambda fs_j: fs_a.p[fs_j + 1] * fs_b.p[fs_i - fs_j + 1])))},
        {'lo': 0::BIGINT, 'k': 0::BIGINT, 'p': [1.0::DOUBLE]})],
        lambda fs_d: least(1.0::DOUBLE, compensated_sum(list_filter(
            fs_d.p, lambda fs_pr: fs_pr <= fs_d.p[fs_d.k - fs_d.lo + 1] * (1 + 1e-9)))))[1];

-- A paired effect's mark: + better, - worse, ~ moved where no direction is
-- better, ' ' a tie. It moved when its interval excludes no change (1 for
-- a ratio, 0 for a difference) and it passes the tie band (|ln x| past
-- ln(1 + tie), |x| past tie).
CREATE OR REPLACE MACRO effect_mark(better_, kind_, tie_, x_, lo_, hi_) AS
    CASE WHEN x_ IS NULL THEN ' '
         WHEN NOT CASE WHEN kind_ = 'ratio' THEN (lo_ > 1 OR hi_ < 1) AND abs(ln(x_)) > ln(1 + tie_)
                       ELSE (lo_ > 0 OR hi_ < 0) AND abs(x_) > tie_ END THEN ' '
         WHEN better_ IS NULL THEN '~'
         WHEN (CASE WHEN kind_ = 'ratio' THEN x_ > 1 ELSE x_ > 0 END) = (better_ = 'higher') THEN '+'
         ELSE '-' END;

-- A side's runs that the catalog holds a row of: cell, seed, k, src (the
-- job's source), run_src (the run's: src where the side names none) and
-- i, the run's place in the side.
CREATE OR REPLACE MACRO side_jobs(side) AS TABLE
    SELECT u.cell, u.seed::BIGINT AS seed, u.k, j.src, coalesce(u.src, j.src) AS run_src, u.i
    FROM (SELECT unnest(side, recursive := true), generate_subscripts(side, 1) AS i) u
    JOIN jobs j ON j.k = u.k
    SEMI JOIN rows r ON r.k = j.k AND r.src = j.src
    QUALIFY row_number() OVER (PARTITION BY u.cell, u.seed ORDER BY u.i) = 1;

-- Every metric both sides' runs at a cell and seed have a value of
-- (job_metrics_of): cell, seed, metric, a_value, b_value, and the runs'
-- jobs, a_k and b_k. The metrics that read the verdict's health are the
-- comparison's rule's (collapse_rule_of over the sides, or the rule
-- `collapse_rule` names): the verdict's, or by outcome alone where in
-- some cell the sides ran different swarm controllers (job_metrics_of's
-- outcome).
CREATE OR REPLACE MACRO pairs_of(a_jobs, b_jobs, collapse_rule := '') AS TABLE
    WITH sa AS (FROM side_jobs(a_jobs)), sb AS (FROM side_jobs(b_jobs)),
    r_ AS MATERIALIZED (SELECT collapse_rule_of(a_jobs || b_jobs, collapse_rule := collapse_rule) AS rule),
    ab AS (
        SELECT sa.cell, sa.seed, sa.k AS a_k, sa.run_src AS a_src, sb.k AS b_k, sb.run_src AS b_src
        FROM sa JOIN sb ON sb.cell = sa.cell AND sb.seed = sa.seed),
    runs AS (SELECT cell, seed, a_k AS k, a_src AS src, true AS is_a FROM ab
             UNION ALL SELECT cell, seed, b_k, b_src, false FROM ab),
    m_ AS (
        SELECT k, src, metric, value
        FROM job_metrics_of(list_transform(a_jobs || b_jobs, lambda s: {'k': s.k, 'src': s.src}))
        WHERE (SELECT rule FROM r_) = 'verdict'
        UNION ALL
        -- No run's seconds are read for another rule: none planned where
        -- `collapse_rule` names the verdict's, none scanned where r_ gives it.
        SELECT k, src, metric, value
        FROM job_metrics_of((SELECT list_transform(a_jobs || b_jobs, lambda s: {'k': s.k, 'src': s.src})
                             FROM r_ WHERE rule = 'outcome'), collapse_rule := 'outcome')
        WHERE collapse_rule IS DISTINCT FROM 'verdict'),
    vals AS (
        SELECT u.cell, u.seed, u.is_a, u.k, v.metric, v.value
        FROM runs u JOIN m_ v ON v.k = u.k AND v.src = u.src)
    SELECT cell, seed, metric, any_value(value) FILTER (WHERE is_a) AS a_value,
           any_value(value) FILTER (WHERE NOT is_a) AS b_value, any_value(k) FILTER (WHERE is_a) AS a_k,
           any_value(k) FILTER (WHERE NOT is_a) AS b_k
    FROM vals GROUP BY cell, seed, metric
    HAVING count(*) FILTER (WHERE is_a) > 0 AND count(*) FILTER (WHERE NOT is_a) > 0;

-- Each metric's paired effect of B against A in each cell of cell_list:
-- pairs (the seeds paired), a_median and b_median (each side's median
-- over them, sketch_quantile's p50), n (the pairs it is over: a ratio's
-- those with both values above 0), effect (the geometric mean ratio, exp
-- of the mean ln(b/a), or the mean difference b - a, over the seeds in
-- order), lo and hi (its 95 % t-interval; one pair gives 0 or -inf to inf),
-- their sums compensated_sum's, mark (effect_mark; h for a host metric that
-- moved) and metric_defs' columns. The pairs are pairs_of's, by its
-- `collapse_rule`.
CREATE OR REPLACE MACRO effects_of(cell_list, a_jobs, b_jobs, collapse_rule := '') AS TABLE
    WITH p AS (
        SELECT p.*, m.ord, m.kind, m.better, m.tie, m.host, m.shown,
               CASE WHEN m.kind = 'ratio' THEN CASE WHEN p.a_value > 0 AND p.b_value > 0
                                                    THEN ln(p.b_value / p.a_value) END
                    ELSE p.b_value - p.a_value END AS x
        FROM pairs_of(a_jobs, b_jobs, collapse_rule := collapse_rule) p JOIN metric_defs m ON m.name = p.metric
        WHERE list_contains(cell_list, p.cell)),
    g AS (
        SELECT cell, metric, any_value(ord) AS ord, any_value(kind) AS kind, any_value(better) AS better,
               any_value(tie) AS tie, any_value(host) AS host, any_value(shown) AS shown, count(*) AS pairs,
               sketch_quantile(a_value, 50) AS a_median, sketch_quantile(b_value, 50) AS b_median,
               list(x ORDER BY seed) FILTER (WHERE x IS NOT NULL) AS xs
        FROM p GROUP BY cell, metric),
    s AS (SELECT *, len(xs) AS n, compensated_sum(xs) / len(xs) AS mean FROM g),
    h AS (
        SELECT *, CASE WHEN n >= 2 THEN t975_at(n - 1)
                       * sqrt(compensated_sum(list_transform(xs, lambda y: (y - mean) ** 2)) / (n - 1)) / sqrt(n)
                  END AS half
        FROM s),
    e AS (
        SELECT *,
               CASE WHEN kind = 'ratio' THEN exp(mean) ELSE mean END AS effect,
               CASE WHEN n IS NULL THEN NULL
                    WHEN n < 2 THEN CASE WHEN kind = 'ratio' THEN 0.0::DOUBLE ELSE '-inf'::DOUBLE END
                    WHEN kind = 'ratio' THEN exp(mean - half) ELSE mean - half END AS lo,
               CASE WHEN n IS NULL THEN NULL WHEN n < 2 THEN 'inf'::DOUBLE
                    WHEN kind = 'ratio' THEN exp(mean + half) ELSE mean + half END AS hi
        FROM h)
    SELECT cell, list_position(cell_list, cell) AS cell_ord, metric, ord, kind, better, tie, host, shown, pairs,
           a_median, b_median, n, effect, lo, hi,
           CASE WHEN host AND effect_mark(better, kind, tie, effect, lo, hi) <> ' ' THEN 'h'
                ELSE effect_mark(better, kind, tie, effect, lo, hi) END AS mark
    FROM e;

-- The swarm controller a job's settings (jobs.env) run, as strims-sim
-- reads STRIMS_SIM_CONTROLLER: its value trimmed, and 'legacy', the
-- legacy one, where it is unset, blank, off or legacy.
CREATE OR REPLACE MACRO controller_of(env) AS
    CASE WHEN coalesce(regexp_replace(env['STRIMS_SIM_CONTROLLER'], '^\s+|\s+$', '', 'g'), '') IN ('', 'off')
         THEN 'legacy' ELSE regexp_replace(env['STRIMS_SIM_CONTROLLER'], '^\s+|\s+$', '', 'g') END;

-- The swarm controllers (controller_of) the jobs of `runs` (structs with
-- a run's `cell` and its job's `k`) ran in each cell, a row each: cell,
-- controller. A farm job's settings are its cell's, its arm's and its
-- seed's; a local run's job holds its cell's alone (its arm's are its
-- label's tag), so a caller that gave a local arm its controller names
-- the rule itself (collapse_rule_of).
-- needs: jobs.env
-- else none: cell VARCHAR, controller VARCHAR
CREATE OR REPLACE MACRO controllers_of(runs) AS TABLE
    SELECT DISTINCT u.cell, controller_of(j.env) AS controller
    FROM (SELECT unnest(list_transform(runs, lambda s: {'cell': s.cell, 'k': s.k}), recursive := true)) u
    JOIN jobs j ON j.k = u.k;

-- The rule that says whether each run of a comparison's arms collapsed,
-- `runs` their sides together (structs with a run's `cell` and its job's
-- `k`): 'verdict', the verdict's (verdicts.collapsed), where in every
-- cell the arms ran one swarm controller (controllers_of), and 'outcome',
-- delivery and lag alone (outcome_collapsed_of), where in some cell they
-- ran different ones: the verdict's trees trigger reads the legacy
-- controller's push hits, which another controller's runs don't have, so
-- it would judge the arms by different rules. Every run of the
-- comparison is then judged by the one rule, the legacy controller's
-- too. Where `collapse_rule` isn't '' it names the rule (another name,
-- or NULL, is an error), and no job's settings are read: where it is a
-- constant, none planned.
CREATE OR REPLACE MACRO collapse_rule_of(runs, collapse_rule := '') AS
    CASE WHEN collapse_rule IN ('verdict', 'outcome') THEN collapse_rule
         WHEN collapse_rule IS DISTINCT FROM ''
         THEN error('collapse rule ' || coalesce(collapse_rule, 'NULL') || ': verdict or outcome')
         WHEN EXISTS (SELECT 1 FROM controllers_of(runs) WHERE collapse_rule = ''
                      GROUP BY cell HAVING count(*) > 1) THEN 'outcome'
         ELSE 'verdict' END;

-- The collapse rule a statement's calls take: the session's (its variable
-- collapse_rule, which the statement's runner sets before it is planned:
-- simlab.engine's set_rule, simlab.scoring's rule_sql), a constant as the
-- statement is planned, so that under 'verdict' no call plans a scan of
-- the runs' seconds; `otherwise` in a session that set none.
CREATE OR REPLACE MACRO session_rule(otherwise) AS
    CASE WHEN getvariable('collapse_rule') IS NULL THEN otherwise ELSE getvariable('collapse_rule') END;

-- The collapse rule of a statement comparing arms of experiment exp_name,
-- all of them (arms_rule) or two (pair_rule): the session's
-- (session_rule), else collapse_rule_of over those arms' runs. A statement
-- names its rule by one call of either over its own `$name`s, which its
-- runner reads to set the session's (simlab.engine's set_rule), and passes
-- each macro `collapse_rule := session_rule(<the call's value>)`. A
-- statement holding calls that differ compares more than one set of
-- arms: its runner sets no session rule, and each call reads its own
-- arms'.
CREATE OR REPLACE MACRO arms_rule(exp_name) AS
    collapse_rule_of((SELECT coalesce(list({'cell': cell, 'k': k}), []) FROM experiment_jobs
                      WHERE exp_id = exp_name), collapse_rule := session_rule(''));
CREATE OR REPLACE MACRO pair_rule(exp_name, arm_a, arm_b) AS
    collapse_rule_of((SELECT coalesce(list({'cell': cell, 'k': k}), []) FROM experiment_jobs
                      WHERE exp_id = exp_name AND arm_label IN (arm_a, arm_b)), collapse_rule := session_rule(''));

-- The spells of the runs `runs` (structs with a job's `k`) from their
-- seconds (verdict_seconds), as `episodes` holds the verdict's: every run
-- of healthy seconds (kind @{episode_healthy}) and of unhealthy ones
-- (@{episode_unhealthy}), and the unhealthy ones that make a collapse
-- (@{collapsed_secs} seconds or more, lasting to the end of the run's
-- startup, verdicts.startup_s, or past it) again as @{episode_collapse}:
-- k, src (each source holding a verdict of the job: a run's own is its
-- job's, jobs.src), kind, start, stop (the second after its last) and
-- len. A second is unhealthy by its outcome alone: too little delivered,
-- or the lag high or rising (deliv_bad, lag_high, lag_rise), which is the
-- verdict's rule (verdict.verdict's `healthy`) with the trees trigger left
-- out. With `trees` the trees failing (trees_bad) makes a second
-- unhealthy too: the verdict's own rule, whose rows are episodes'. A run
-- without startup_s has no collapse rows, and a run without seconds no
-- rows. The jobs are semi-joined by k alone, a list the planner takes as
-- small: joined by (k, src) through jobs, it hashes every run's seconds.
-- needs: verdict_seconds.trees_bad verdict_seconds.deliv_bad verdict_seconds.lag_high verdict_seconds.lag_rise verdicts.startup_s
-- else none: k VARCHAR, src VARCHAR, kind VARCHAR, start BIGINT, stop BIGINT, len BIGINT
CREATE OR REPLACE MACRO episodes_of(runs, trees := false) AS TABLE
    WITH u_ AS MATERIALIZED (SELECT DISTINCT k FROM (SELECT unnest(list_transform(runs, lambda s: s.k)) AS k)),
    s_ AS (
        SELECT s.k, s.src, s.sec,
               NOT coalesce((trees AND s.trees_bad) OR s.deliv_bad OR s.lag_high OR s.lag_rise, false) AS healthy
        FROM verdict_seconds s SEMI JOIN u_ USING (k)),
    -- A spell's seconds share their second less their place among the run's seconds of its kind.
    g_ AS (SELECT *, sec - row_number() OVER (PARTITION BY k, src, healthy ORDER BY sec) AS g FROM s_),
    e_ AS (
        SELECT k, src, healthy, min(sec) AS start, max(sec) + 1 AS stop, count(*) AS len
        FROM g_ GROUP BY k, src, healthy, g)
    SELECT k, src, CASE WHEN healthy THEN @{episode_healthy} ELSE @{episode_unhealthy} END AS kind, start, stop, len
    FROM e_
    UNION ALL
    SELECT e.k, e.src, @{episode_collapse}, e.start, e.stop, e.len
    FROM e_ e JOIN verdicts v ON v.k = e.k AND v.src = e.src
    WHERE NOT e.healthy AND e.len >= @{collapsed_secs} AND e.stop - 1 >= v.startup_s;

-- The seed's uplink steps in the runs `runs` (structs with a job's `k`),
-- derived_events' @{kind_seed_down} and @{kind_seed_up}: k, src, t (s
-- from the stream's start), kind, and i, the step's place among its
-- run's.
-- needs: derived_events
-- else none: k VARCHAR, src VARCHAR, t DOUBLE, kind VARCHAR, i BIGINT
CREATE OR REPLACE MACRO seed_steps_of(runs) AS TABLE
    SELECT d.k, d.src, d.sec AS t, d.kind, row_number() OVER (PARTITION BY d.k, d.src ORDER BY d.sec, d.kind) AS i
    FROM derived_events d
    SEMI JOIN (SELECT DISTINCT k FROM (SELECT unnest(list_transform(runs, lambda s: s.k)) AS k)) u USING (k)
    WHERE d.kind IN (@{kind_seed_down}, @{kind_seed_up});

-- Each of the runs `runs` (structs with a job's `k`) by the health of its
-- seconds, from its spells (episodes_of, by outcome alone, or with
-- `trees` the verdict's own), as verdict.py takes each from the verdict's
-- healthy seconds: k, src, collapsed (a collapse spell), unhealthy (the
-- share of unhealthy seconds), collapses (collapse spells), flaps_per_min
-- (changes between healthy and unhealthy seconds from the run's startup's
-- end, verdicts.startup_s, on, a minute; NULL for a run that ends with
-- it), unhealthy_dwell_p90_s (sketch_quantile's p90 of the unhealthy
-- spells' lengths), and how the run took its seed's first uplink step
-- down (seed_steps_of; NULL without one, or over a catalog without
-- derived_events): onset_after_drop_s (the seconds from the step to the
-- first unhealthy second in its window, which ends at the next step,
-- @{step_secs} s on or the run's end; the window's length where none is)
-- and recover_after_rise_s (the seconds from the first step up after it
-- to the first of @{recover_secs} healthy seconds in a row; to the run's
-- end where none is; NULL without a step up). With `trees` each is
-- verdicts' column of its name. A row for each run with a verdict and
-- seconds; collapsed, collapses and flaps_per_min are NULL for one
-- without startup_s. The runs' seconds are read once.
-- needs: verdict_seconds.trees_bad verdict_seconds.deliv_bad verdict_seconds.lag_high verdict_seconds.lag_rise verdicts.startup_s
-- else none: k VARCHAR, src VARCHAR, collapsed BOOLEAN, unhealthy DOUBLE, collapses BIGINT, flaps_per_min DOUBLE, unhealthy_dwell_p90_s DOUBLE, onset_after_drop_s DOUBLE, recover_after_rise_s DOUBLE
CREATE OR REPLACE MACRO spell_health_of(runs, trees := false) AS TABLE
    WITH e_ AS MATERIALIZED (FROM episodes_of(runs, trees := trees)),
    h_ AS MATERIALIZED (
        SELECT e.k, e.src, max(e.stop) AS n, any_value(v.startup_s) AS first,
               coalesce(sum(e.len) FILTER (WHERE e.kind = @{episode_healthy}), 0) AS healthy_s,
               count(*) FILTER (WHERE e.kind = @{episode_collapse}) AS collapses,
               -- A spell that starts past the startup's end starts with a change.
               count(*) FILTER (WHERE e.kind <> @{episode_collapse} AND e.start > v.startup_s) AS flaps,
               sketch_quantile(CASE WHEN e.kind = @{episode_unhealthy} THEN e.len END, 90) AS unhealthy_dwell_p90_s
        FROM e_ e JOIN verdicts v ON v.k = e.k AND v.src = e.src
        GROUP BY e.k, e.src),
    d_ AS MATERIALIZED (FROM seed_steps_of(runs)),
    down_ AS (SELECT k, src, min(i) AS i FROM d_ WHERE kind = @{kind_seed_down} GROUP BY k, src),
    next_ AS (
        -- The first step after the step down, and the first step up after it.
        SELECT w.k, w.src, min(x.t) AS t, min(x.t) FILTER (WHERE x.kind = @{kind_seed_up}) AS up
        FROM down_ w JOIN d_ x ON x.k = w.k AND x.src = w.src AND x.i > w.i GROUP BY w.k, w.src),
    w_ AS (
        -- The step down, the window it opens and the seconds the two measures start at.
        SELECT n.k, n.src, n.n, d.t, greatest(0, ceil(d.t - 0.5)::BIGINT) AS k0,
               least(n.n::DOUBLE, d.t + @{step_secs}, x.t) AS stop, x.up,
               greatest(0, ceil(x.up - 0.5)::BIGINT) AS k1
        FROM down_ w JOIN d_ d ON d.k = w.k AND d.src = w.src AND d.i = w.i
        JOIN h_ n ON n.k = w.k AND n.src = w.src
        LEFT JOIN next_ x ON x.k = w.k AND x.src = w.src),
    s_ AS (
        SELECT w.k, w.src,
               coalesce((min(greatest(e.start, w.k0)) FILTER (WHERE e.kind = @{episode_unhealthy} AND e.stop > w.k0
                                                                AND greatest(e.start, w.k0) < floor(w.stop)::BIGINT))::DOUBLE,
                        any_value(w.stop)) - any_value(w.t) AS onset_after_drop_s,
               coalesce(min(greatest(e.start, w.k1)) FILTER (WHERE e.kind = @{episode_healthy}
                                                               AND e.stop - greatest(e.start, w.k1) >= @{recover_secs}),
                        any_value(w.n))::DOUBLE - any_value(w.up) AS recover_after_rise_s
        FROM w_ w JOIN e_ e ON e.k = w.k AND e.src = w.src
        GROUP BY w.k, w.src)
    SELECT h.k, h.src, CASE WHEN h.first IS NOT NULL THEN h.collapses > 0 END AS collapsed,
           1 - h.healthy_s::DOUBLE / h.n AS unhealthy,
           CASE WHEN h.first IS NOT NULL THEN h.collapses END AS collapses,
           CASE WHEN h.n > h.first THEN (h.flaps * 60)::DOUBLE / (h.n - h.first) END AS flaps_per_min,
           h.unhealthy_dwell_p90_s, s.onset_after_drop_s, s.recover_after_rise_s
    FROM h_ h LEFT JOIN s_ s ON s.k = h.k AND s.src = h.src;

-- Whether a run collapsed by its outcome alone, from `spells` (whether its
-- spells by that rule hold a collapse, episodes_of's; NULL for a run
-- whose seconds or startup the catalog lacks) and `by_verdict`
-- (verdicts.collapsed): the spells', and false for a run without them
-- that the verdict didn't collapse, its unhealthy seconds among the
-- verdict's. NULL, unjudged, for one without them that the verdict
-- collapsed: its collapse may be the trees' alone.
CREATE OR REPLACE MACRO outcome_collapsed(spells, by_verdict) AS
    CASE WHEN spells IS NOT NULL THEN spells WHEN NOT by_verdict THEN false END;

-- Whether each judged run of `runs` (structs with a job's `k`) collapsed
-- by its outcome alone: a collapse spell among its spells by that rule
-- (episodes_of: @{collapsed_secs} seconds in a row with too little
-- delivered or the lag high or rising, lasting past its startup), which
-- is the verdict's rule (verdict.collapsed) with the trees trigger
-- (trees_bad) left out. k, src (each source holding a verdict of the job)
-- and collapsed (outcome_collapsed). A run without a verdict has no row,
-- and neither has one the verdict collapsed whose seconds or startup
-- (verdicts.startup_s) the catalog lacks: it is no count's.
-- needs: verdict_seconds.trees_bad verdict_seconds.deliv_bad verdict_seconds.lag_high verdict_seconds.lag_rise verdicts.startup_s
-- else none: k VARCHAR, src VARCHAR, collapsed BOOLEAN
CREATE OR REPLACE MACRO outcome_collapsed_of(runs) AS TABLE
    WITH u_ AS MATERIALIZED (SELECT DISTINCT k FROM (SELECT unnest(list_transform(runs, lambda s: s.k)) AS k)),
    j_ AS (
        SELECT v.k, v.src,
               outcome_collapsed(CASE WHEN count(e.k) > 0 AND any_value(v.startup_s) IS NOT NULL
                                      THEN count(*) FILTER (WHERE e.kind = @{episode_collapse}) > 0 END,
                                 any_value(v.collapsed)) AS collapsed
        FROM verdicts v SEMI JOIN u_ USING (k) LEFT JOIN episodes_of(runs) e ON e.k = v.k AND e.src = v.src
        GROUP BY v.k, v.src)
    SELECT k, src, collapsed FROM j_ WHERE collapsed IS NOT NULL;

-- Whether each judged run of `runs` (structs with a run's `cell` and its
-- job's `k`) collapsed, as a comparison of arms counts it, by the rule
-- collapse_rule_of gives (`runs` the comparison's sides together): k, src
-- (as outcome_collapsed_of's) and collapsed, the verdict's or
-- outcome_collapsed_of's; no row for a run without a verdict.
CREATE OR REPLACE MACRO collapsed_of(runs, collapse_rule := '') AS TABLE
    WITH u_ AS MATERIALIZED (SELECT DISTINCT k FROM (SELECT unnest(list_transform(runs, lambda s: s.k)) AS k)),
    r_ AS MATERIALIZED (SELECT collapse_rule_of(runs, collapse_rule := collapse_rule) AS rule)
    SELECT v.k, v.src, v.collapsed FROM verdicts v SEMI JOIN u_ USING (k) WHERE (SELECT rule FROM r_) = 'verdict'
    UNION ALL
    -- No run's seconds are read for another rule: none planned where
    -- `collapse_rule` names the verdict's, none scanned where r_ gives it.
    SELECT k, src, collapsed
    FROM outcome_collapsed_of((SELECT list({'k': u_.k}) FROM u_, r_ WHERE r_.rule = 'outcome'))
    WHERE collapse_rule IS DISTINCT FROM 'verdict';

-- Each judged run of `runs` (structs with a run's `cell` and its job's
-- `k`) by its health, as a comparison of arms counts it, by the rule
-- collapse_rule_of gives (`runs` the comparison's sides together): k, src
-- and collapsed (collapsed_of's rows), onset (the first second a trigger
-- held), unhealthy, collapses, flaps_per_min, unhealthy_dwell_p90_s,
-- onset_after_drop_s and recover_after_rise_s. By the verdict's rule each
-- is verdicts' column; by outcome alone, spell_health_of's, from the
-- run's seconds without the trees trigger (collapsed outcome_collapsed's
-- of them), and onset the earlier of the delivery's and the latency's
-- (verdicts.delivery, verdicts.latency: verdict.verdict's onset without
-- the trees').
-- needs: verdicts.onset verdicts.delivery verdicts.latency verdicts.unhealthy verdicts.collapses verdicts.flaps_per_min verdicts.unhealthy_dwell_p90_s verdicts.onset_after_drop_s verdicts.recover_after_rise_s
CREATE OR REPLACE MACRO health_of(runs, collapse_rule := '') AS TABLE
    WITH u_ AS MATERIALIZED (SELECT DISTINCT k FROM (SELECT unnest(list_transform(runs, lambda s: s.k)) AS k)),
    r_ AS MATERIALIZED (SELECT collapse_rule_of(runs, collapse_rule := collapse_rule) AS rule)
    SELECT v.k, v.src, v.collapsed, v.onset, v.unhealthy, v.collapses, v.flaps_per_min, v.unhealthy_dwell_p90_s,
           v.onset_after_drop_s, v.recover_after_rise_s
    FROM verdicts v SEMI JOIN u_ USING (k) WHERE (SELECT rule FROM r_) = 'verdict'
    UNION ALL
    -- As collapsed_of reads no run's seconds for another rule.
    SELECT v.k, v.src, outcome_collapsed(h.collapsed, v.collapsed), least(v.delivery, v.latency), h.unhealthy,
           h.collapses::DOUBLE, h.flaps_per_min, h.unhealthy_dwell_p90_s, h.onset_after_drop_s, h.recover_after_rise_s
    FROM verdicts v SEMI JOIN (SELECT u_.k FROM u_, r_ WHERE r_.rule = 'outcome') o USING (k)
    LEFT JOIN spell_health_of((SELECT list({'k': u_.k}) FROM u_, r_ WHERE r_.rule = 'outcome')) h
      ON h.k = v.k AND h.src = v.src
    WHERE collapse_rule IS DISTINCT FROM 'verdict' AND outcome_collapsed(h.collapsed, v.collapsed) IS NOT NULL;

-- Each cell of cell_list's collapsed runs (collapsed_of: the verdict's,
-- or by outcome alone where in some cell the sides ran different swarm
-- controllers, collapse_rule_of) over the seeds both sides ran and have a
-- verdict of: ka of A's, kb of B's, n seeds, p their two-sided Fisher
-- exact p, mark + (fewer, p < 0.05), - (more), ' ' (p >= 0.05) or NULL
-- where neither collapsed, and unjudged, the seeds both sides ran whose
-- run on either side has no verdict. Such a seed is missing from the
-- other four, never a run that didn't collapse: n falls short of the
-- pairs effects_of has by unjudged.
CREATE OR REPLACE MACRO collapse_test_of(cell_list, a_jobs, b_jobs, collapse_rule := '') AS TABLE
    WITH v AS MATERIALIZED (FROM collapsed_of(a_jobs || b_jobs, collapse_rule := collapse_rule)),
    c AS (
        SELECT sa.cell, count(*) FILTER (WHERE va.k IS NOT NULL AND vb.k IS NOT NULL) AS n,
               count(*) FILTER (WHERE va.collapsed AND vb.k IS NOT NULL) AS ka,
               count(*) FILTER (WHERE vb.collapsed AND va.k IS NOT NULL) AS kb,
               count(*) FILTER (WHERE va.k IS NULL OR vb.k IS NULL) AS unjudged
        FROM side_jobs(a_jobs) sa JOIN side_jobs(b_jobs) sb ON sb.cell = sa.cell AND sb.seed = sa.seed
        LEFT JOIN v va ON va.k = sa.k AND va.src = sa.src
        LEFT JOIN v vb ON vb.k = sb.k AND vb.src = sb.src
        WHERE list_contains(cell_list, sa.cell) GROUP BY sa.cell)
    SELECT cell, list_position(cell_list, cell) AS cell_ord, ka, kb, n, fisher_p(ka, n, kb, n) AS p,
           CASE WHEN ka = 0 AND kb = 0 THEN NULL WHEN fisher_p(ka, n, kb, n) >= 0.05 THEN ' '
                WHEN kb < ka THEN '+' ELSE '-' END AS mark, unjudged
    FROM c;

-- How many of each cell's runs both sides have, with a trace each, B ran
-- as A did (runs, same): the same trace, and the same reads where both
-- carry their digest (jobs.reads_hash). Every cell the sides share, not
-- only a cell list's; a_first is the cell's first place in A.
CREATE OR REPLACE MACRO traces_of(a_jobs, b_jobs) AS TABLE
    SELECT sa.cell, min(sa.i) AS a_first, count(*) AS runs,
           count(*) FILTER (WHERE ja.trace = jb.trace AND (coalesce(ja.reads_hash, '') = ''
                                                          OR coalesce(jb.reads_hash, '') = ''
                                                          OR ja.reads_hash = jb.reads_hash)) AS same
    FROM side_jobs(a_jobs) sa JOIN side_jobs(b_jobs) sb ON sb.cell = sa.cell AND sb.seed = sa.seed
    JOIN jobs ja ON ja.k = sa.k JOIN jobs jb ON jb.k = sb.k
    WHERE coalesce(ja.trace, '') <> '' AND coalesce(jb.trace, '') <> ''
    GROUP BY sa.cell;

-- An arm (B) against the base (A) cell by cell, as races and farm runs
-- rank arms: each cell of cell_list both ran, its collapses (ka, kb, n, p,
-- and unjudged: collapse_test_of's, by its collapse_rule), its lag p99
-- ratio (lag, lag_lo, lag_hi) and wire per useful byte ratio (wire:
-- effects_of's, by the same rule), and the guardrails it breaks there
-- (breaks, in order):
--   collapsed    more collapsed runs (kb > ka) with p < 0.05;
--   unjudged     seeds whose run on either side has no verdict (x of
--                them): their collapses are no count's, so the test
--                can't tell whether the arm collapsed more;
--   lag_ceiling  ranked for overhead (overhead true), the base's median
--                lag p99 (a, sketch_quantile's p50) under lag_ceiling and
--                the arm's (b) not;
--   worse        a metric_defs guard 'worse' metric (delivery) marked -;
--   guard        in a cell the base never collapsed, a guard 'lo' metric's
--                ratio interval lying past guard_ratio (past lag_budget
--                when ranked for overhead: infinite, none, by default);
--   below_one    a guard 'hi' metric's (defector_gain) ratio interval
--                lying under 1 (defecting pays more), but in a cell that
--                waives it (waivers).
-- A break: {cell, kind, metric, x (the effect; collapsed's p, unjudged's
-- seeds, lag_ceiling's ceiling), a, b, ka, kb, n}. A cell's waivers
-- (waivers, of the same shape) are the guards it holds no arm to, a kind
-- each:
--   defector_saturated  defector_gain, in a cell that has its effect,
--                       where on each side the median dishonest lag p99
--                       (hostile_lag_p99_ms: a and b, sketch_quantile's
--                       p50 over the seeds both sides have it) is at
--                       saturated_windows (simlab.suite's
--                       SATURATED_WINDOWS, which says why) times the
--                       side's live window (rows' live_window_ms, its
--                       greatest over those runs; x, the greater side's)
--                       or past it. A side with a run of them that lacks
--                       live_window_ms waives nothing. The dishonest hosts
--                       read only what leaves their senders' windows
--                       there, about two windows late, so the ratio moves
--                       with the honest p99 alone, which the waiver leaves
--                       to the other rules. Ranked by lag, lag_p99_ms's
--                       guard breaks on it where the base never collapsed
--                       (ka = 0); where the base collapsed none does, and
--                       it moves only the arm's p99, its rank. Ranked for
--                       overhead, lag_ceiling breaks where the base's
--                       median is under the ceiling and the arm's isn't,
--                       and lag_p99_ms's guard only past a lag_budget in
--                       a cell the base never collapsed: without a budget
--                       a rise under the ceiling, or from past it, breaks
--                       nothing.
CREATE OR REPLACE MACRO arm_cells_of(cell_list, a_jobs, b_jobs, overhead := false, lag_ceiling := @{lag_ceiling},
                                     lag_budget := 'inf'::DOUBLE, guard_ratio := @{guard_ratio},
                                     collapse_rule := '') AS TABLE
    WITH c AS (FROM collapse_test_of(cell_list, a_jobs, b_jobs, collapse_rule := collapse_rule)),
    e AS (
        SELECT e.*, m.guard, m.guard_ord FROM effects_of(cell_list, a_jobs, b_jobs, collapse_rule := collapse_rule) e
        JOIN metric_defs m ON m.name = e.metric
        WHERE m.guard IS NOT NULL OR e.metric IN ('lag_p99_ms', 'wire/useful')),
    mid AS (
        SELECT cell, sketch_quantile(a_value, 50) AS a_mid, sketch_quantile(b_value, 50) AS b_mid
        FROM pairs_of(a_jobs, b_jobs, collapse_rule := collapse_rule)
        WHERE metric = 'lag_p99_ms' AND list_contains(cell_list, cell) GROUP BY cell),
    win AS (
        SELECT r.k, max(@{r.live_window_ms})::DOUBLE AS w FROM rows r
        SEMI JOIN (SELECT unnest(list_transform(a_jobs || b_jobs, lambda s: s.k)) AS k) u ON u.k = r.k
        GROUP BY r.k),
    sat AS (
        SELECT p.cell, sketch_quantile(p.a_value, 50) AS a_mid, sketch_quantile(p.b_value, 50) AS b_mid,
               max(wa.w) AS a_win, max(wb.w) AS b_win, count(wa.w) = count(*) AND count(wb.w) = count(*) AS whole
        FROM pairs_of(a_jobs, b_jobs, collapse_rule := collapse_rule) p
        LEFT JOIN win wa ON wa.k = p.a_k LEFT JOIN win wb ON wb.k = p.b_k
        WHERE p.metric = 'hostile_lag_p99_ms' AND list_contains(cell_list, p.cell) GROUP BY p.cell),
    wv AS (
        SELECT e.cell, e.metric, {'cell': e.cell, 'kind': 'defector_saturated', 'metric': e.metric,
                                  'x': greatest(s.a_win, s.b_win), 'a': s.a_mid, 'b': s.b_mid, 'ka': NULL::BIGINT,
                                  'kb': NULL::BIGINT, 'n': NULL::BIGINT} AS w
        FROM e JOIN sat s ON s.cell = e.cell
        WHERE e.metric = 'defector_gain' AND e.effect IS NOT NULL AND s.whole
          AND s.a_mid >= @{saturated_windows} * s.a_win AND s.b_mid >= @{saturated_windows} * s.b_win),
    brk AS (
        SELECT cell, 0 AS o, 0 AS mo, {'cell': cell, 'kind': 'collapsed', 'metric': 'collapsed', 'x': p, 'a': NULL::DOUBLE,
               'b': NULL::DOUBLE, 'ka': ka, 'kb': kb, 'n': n} AS br
        FROM c WHERE kb > ka AND p < 0.05
        UNION ALL
        SELECT cell, 0, 1, {'cell': cell, 'kind': 'unjudged', 'metric': 'collapsed', 'x': unjudged::DOUBLE,
               'a': NULL::DOUBLE, 'b': NULL::DOUBLE, 'ka': ka, 'kb': kb, 'n': n}
        FROM c WHERE unjudged > 0
        UNION ALL
        SELECT cell, 1, 0, {'cell': cell, 'kind': 'lag_ceiling', 'metric': 'lag_p99_ms', 'x': lag_ceiling::DOUBLE, 'a': a_mid,
               'b': b_mid, 'ka': NULL::BIGINT, 'kb': NULL::BIGINT, 'n': NULL::BIGINT}
        FROM mid WHERE overhead AND a_mid < lag_ceiling AND lag_ceiling <= b_mid
        UNION ALL
        SELECT cell, 2, guard_ord, {'cell': cell, 'kind': 'worse', 'metric': metric, 'x': effect, 'a': NULL, 'b': NULL,
               'ka': NULL, 'kb': NULL, 'n': NULL}
        FROM e WHERE guard = 'worse' AND mark = '-'
        UNION ALL
        SELECT e.cell, 3, e.guard_ord, {'cell': e.cell, 'kind': 'guard', 'metric': e.metric, 'x': e.effect, 'a': NULL, 'b': NULL,
               'ka': NULL, 'kb': NULL, 'n': NULL}
        FROM e JOIN c USING (cell)
        WHERE e.guard = 'lo' AND c.ka = 0 AND e.effect IS NOT NULL
          AND e.lo > CASE WHEN overhead THEN lag_budget ELSE guard_ratio END
        UNION ALL
        SELECT cell, 4, guard_ord, {'cell': cell, 'kind': 'below_one', 'metric': metric, 'x': effect, 'a': NULL, 'b': NULL,
               'ka': NULL, 'kb': NULL, 'n': NULL}
        FROM e ANTI JOIN wv ON wv.cell = e.cell AND wv.metric = e.metric
        WHERE guard = 'hi' AND effect IS NOT NULL AND hi < 1),
    brks AS (SELECT cell, list(br ORDER BY o, mo) AS breaks FROM brk GROUP BY cell),
    wvs AS (SELECT cell, list(w ORDER BY metric) AS waivers FROM wv GROUP BY cell)
    SELECT c.cell, c.cell_ord, c.ka, c.kb, c.n, c.p, l.effect AS lag, l.lo AS lag_lo, l.hi AS lag_hi,
           w.effect AS wire, coalesce(b.breaks, []) AS breaks, coalesce(v.waivers, []) AS waivers, c.unjudged
    FROM c LEFT JOIN e l ON l.cell = c.cell AND l.metric = 'lag_p99_ms'
    LEFT JOIN e w ON w.cell = c.cell AND w.metric = 'wire/useful'
    LEFT JOIN brks b ON b.cell = c.cell
    LEFT JOIN wvs v ON v.cell = c.cell;

-- An arm's score from its cells, arm_cells_of's rows as a list of their
-- structs (ranked for overhead with `overhead`, as they were): its
-- collapsed runs and the base's, the geometric means over cells of its
-- lag p99 ratio (p99) and its wire per useful byte ratio (wire), every
-- break, every waiver, and rank_key, by which arms rank: broken ones
-- last, then fewer collapsed runs and seeds without a verdict (each
-- unjudged seed as if its run collapsed, so an arm broken by them ranks
-- among the broken ones by every collapse it may hold, never ahead on
-- those no count holds), then the lower p99 (wire when ranked for
-- overhead). Given the cells a caller shows, it sums those very rows:
-- two evaluations of arm_cells_of in one query are two reads of its
-- tables, which needn't agree, so simlab.scoring evaluates it once for
-- both.
CREATE OR REPLACE MACRO arm_score_from(cells, overhead := false) AS TABLE
    WITH c AS (SELECT unnest(cell) FROM (SELECT unnest(cells) AS cell)),
    t AS (
        SELECT coalesce(sum(kb), 0) AS collapsed, coalesce(sum(ka), 0) AS base_collapsed,
               coalesce(sum(unjudged), 0) AS unjudged,
               exp(compensated_sum(list(ln(lag) ORDER BY cell_ord) FILTER (WHERE lag IS NOT NULL)) / count(lag)) AS p99,
               exp(compensated_sum(list(ln(wire) ORDER BY cell_ord) FILTER (WHERE wire IS NOT NULL)) / count(wire))
                   AS wire,
               coalesce(flatten(list(breaks ORDER BY cell_ord)), []) AS breaks,
               coalesce(flatten(list(waivers ORDER BY cell_ord)), []) AS waivers
        FROM c)
    SELECT collapsed, base_collapsed, p99, wire, breaks, waivers, len(breaks) > 0 AS broken,
           overhead::BOOLEAN AS overhead,
           {'broken': len(breaks) > 0, 'collapsed': collapsed + unjudged,
            'by': coalesce(CASE WHEN overhead THEN wire ELSE p99 END, 'inf'::DOUBLE)} AS rank_key
    FROM t;

-- An arm's score against the base over the cells: arm_score_from of
-- arm_cells_of's rows.
CREATE OR REPLACE MACRO arm_score_of(cell_list, a_jobs, b_jobs, overhead := false, lag_ceiling := @{lag_ceiling},
                                     lag_budget := 'inf'::DOUBLE, guard_ratio := @{guard_ratio},
                                     collapse_rule := '') AS TABLE
    FROM arm_score_from((SELECT list(c ORDER BY cell_ord)
                         FROM arm_cells_of(cell_list, a_jobs, b_jobs, overhead := overhead, lag_ceiling := lag_ceiling,
                                           lag_budget := lag_budget, guard_ratio := guard_ratio,
                                           collapse_rule := collapse_rule) c),
                        overhead := overhead);

-- An experiment's arm as a side: its jobs (experiment_jobs), each run's
-- source its index line's flush, in its cells' order. An arm holding two
-- jobs at one cell and seed is an error.
CREATE OR REPLACE MACRO arm_side(exp_name, arm_name) AS (
    SELECT CASE WHEN count(DISTINCT {'cell': cell, 'seed': seed}) < count(*)
                THEN error('experiment ' || exp_name || '''s arm ' || arm_name || ' holds two jobs at one cell and seed')
                ELSE list({'cell': cell, 'seed': seed, 'k': k, 'src': flush} ORDER BY matrix, cell, seed) END
    FROM (SELECT DISTINCT cell, seed, k, flush, matrix FROM experiment_jobs
          WHERE exp_id = exp_name AND arm_label = arm_name));

-- The cells of exp_b that exp_a has too, in exp_b's order (its matrices').
CREATE OR REPLACE MACRO exp_cells(exp_a, exp_b) AS (
    SELECT coalesce(list(cell ORDER BY matrix, cell), []) FROM experiment_cells
    WHERE exp_id = exp_b AND cell IN (SELECT cell FROM experiment_cells WHERE exp_id = exp_a));

-- pairs_of over arm_b of exp_b against arm_a of exp_a, in exp_cells' cells.
CREATE OR REPLACE MACRO pairs(exp_a, arm_a, exp_b, arm_b, collapse_rule := '') AS TABLE
    FROM pairs_of(arm_side(exp_a, arm_a), arm_side(exp_b, arm_b), collapse_rule := collapse_rule)
    WHERE list_contains(exp_cells(exp_a, exp_b), cell);
-- effects_of over arm_b of exp_b against arm_a of exp_a, in exp_cells' cells: a scorecard's lines.
CREATE OR REPLACE MACRO effects(exp_a, arm_a, exp_b, arm_b, collapse_rule := '') AS TABLE
    FROM effects_of(exp_cells(exp_a, exp_b), arm_side(exp_a, arm_a), arm_side(exp_b, arm_b),
                    collapse_rule := collapse_rule);
-- collapse_test_of over arm_b of exp_b against arm_a of exp_a, in exp_cells' cells.
CREATE OR REPLACE MACRO collapse_test(exp_a, arm_a, exp_b, arm_b, collapse_rule := '') AS TABLE
    FROM collapse_test_of(exp_cells(exp_a, exp_b), arm_side(exp_a, arm_a), arm_side(exp_b, arm_b),
                          collapse_rule := collapse_rule);
-- traces_of over arm_b of exp_b against arm_a of exp_a, every cell they share.
CREATE OR REPLACE MACRO traces(exp_a, arm_a, exp_b, arm_b) AS TABLE
    FROM traces_of(arm_side(exp_a, arm_a), arm_side(exp_b, arm_b));
-- arm_cells_of over arm_b of exp_b against arm_a of exp_a, in exp_cells' cells.
CREATE OR REPLACE MACRO arm_cells(exp_a, arm_a, exp_b, arm_b, overhead := false, lag_ceiling := @{lag_ceiling},
                                  lag_budget := 'inf'::DOUBLE, guard_ratio := @{guard_ratio},
                                  collapse_rule := '') AS TABLE
    FROM arm_cells_of(exp_cells(exp_a, exp_b), arm_side(exp_a, arm_a), arm_side(exp_b, arm_b), overhead := overhead,
                      lag_ceiling := lag_ceiling, lag_budget := lag_budget, guard_ratio := guard_ratio,
                      collapse_rule := collapse_rule);
-- arm_score_of over arm_b of exp_b against arm_a of exp_a, in exp_cells' cells.
CREATE OR REPLACE MACRO arm_score(exp_a, arm_a, exp_b, arm_b, overhead := false, lag_ceiling := @{lag_ceiling},
                                  lag_budget := 'inf'::DOUBLE, guard_ratio := @{guard_ratio},
                                  collapse_rule := '') AS TABLE
    FROM arm_score_of(exp_cells(exp_a, exp_b), arm_side(exp_a, arm_a), arm_side(exp_b, arm_b), overhead := overhead,
                      lag_ceiling := lag_ceiling, lag_budget := lag_budget, guard_ratio := guard_ratio,
                      collapse_rule := collapse_rule);

-- The cells where every arm of experiment exp_name collapsed on every
-- seed it ran (collapsed_of over all its runs: the verdict's, or by
-- outcome alone where in some cell its arms ran different swarm
-- controllers): no arm can be told from another there. A run without a
-- verdict isn't known to have collapsed: its cell isn't structural.
CREATE OR REPLACE MACRO structural(exp_name, collapse_rule := '') AS TABLE
    WITH ej_ AS MATERIALIZED (SELECT cell, arm_label, k, src, matrix FROM experiment_jobs WHERE exp_id = exp_name)
    SELECT e.cell, count(DISTINCT e.arm_label) AS arms, count(*) AS runs
    FROM ej_ e
    LEFT JOIN collapsed_of((SELECT coalesce(list({'cell': cell, 'k': k}), []) FROM ej_),
                           collapse_rule := collapse_rule) v ON v.k = e.k AND v.src = e.src
    GROUP BY e.cell HAVING bool_and(v.collapsed IS TRUE)
    ORDER BY min(e.matrix), e.cell;

-- Each viewer's phases in the runs `runs`, a list of structs with a run's
-- `k` and `src` (its tables' source, experiment_jobs' or jobs'; other
-- fields left alone), as spans of its seconds start <= sec < stop: k,
-- src, viewer, phase, start, stop. A viewer's second, and a read or a
-- stall in it, is in the phase of the span holding it: over the
-- verdict's seconds, viewer_phases' (the verdict's phase rule, its own
-- joins' startups among it); from the verdict's last second on (the end
-- of verdict_seconds and of the viewers' spans; a run the verdict didn't
-- judge from its start), @{tail}, the run's tail, every viewer's
-- (viewers). A second of the verdict's that none of its viewer's spans
-- holds (the viewer wasn't there, by the verdict's timeline) is in no
-- phase. A query joins its rows to the spans, its counts and what it
-- divides them by alike.
-- needs: viewer_phases verdict_seconds viewers
CREATE OR REPLACE MACRO viewer_phases_of(runs) AS TABLE
    WITH j_ AS (SELECT DISTINCT k, src FROM (SELECT unnest(runs, recursive := true))),
    spans_ AS (SELECT x.k, x.src, x.viewer, x.phase, x.start, x.stop FROM viewer_phases x SEMI JOIN j_ USING (k, src)),
    end_ AS (
        SELECT j_.k, j_.src, coalesce(max(e.stop), 0) AS stop
        FROM j_ LEFT JOIN (SELECT k, src, stop FROM spans_ UNION ALL
                           SELECT k, src, sec + 1 FROM verdict_seconds SEMI JOIN j_ USING (k, src)) e USING (k, src)
        GROUP BY j_.k, j_.src)
    SELECT * FROM spans_
    UNION ALL
    SELECT w.k, w.src, w.viewer, @{tail}, end_.stop, 9223372036854775807::BIGINT
    FROM viewers w JOIN end_ USING (k, src);

-- Each viewer's stalls in the runs `runs`, a list of structs with a run's
-- `k` and `src` (its tables' source; other fields left alone), at a
-- playout delay of `delay_ms`, played from their reads as the sims'
-- `stalls` tables have them (strims-wan's `playout`): a unit read twice
-- counts at its first read, the units due at one time (t_ms - lag_ms)
-- play together, as late as the latest of them, and in due order each
-- plays at due + offset, the offset the most of `delay_ms` and the lags
-- so far. Every rise of the offset past the first unit's is a stall: it
-- starts at the unit's play time at the old offset (t_ms, the reads'
-- clock) and lasts the rise (stall_ms): k, src, viewer, delay_ms, t_ms,
-- stall_ms. macros.sql's playback(delay_ms) is it over every run of
-- simdb.py's views.
-- needs: reads
CREATE OR REPLACE MACRO playback_of(runs, delay_ms) AS TABLE
    WITH j_ AS (SELECT DISTINCT k, src FROM (SELECT unnest(runs, recursive := true))),
    firsts_ AS (
        SELECT r.k, r.src, r.viewer, r.t_ms - r.lag_ms AS due, r.lag_ms FROM reads r SEMI JOIN j_ USING (k, src)
        QUALIFY row_number() OVER (PARTITION BY r.k, r.src, r.viewer, r.seq ORDER BY r.t_ms, r.lag_ms) = 1),
    dues_ AS (SELECT k, src, viewer, due, max(lag_ms) AS lag_ms FROM firsts_ GROUP BY k, src, viewer, due),
    played_ AS (
        SELECT k, src, viewer, due,
               greatest(delay_ms, max(lag_ms) OVER (PARTITION BY k, src, viewer ORDER BY due
                                                    ROWS UNBOUNDED PRECEDING)) AS offset_ms
        FROM dues_),
    steps_ AS (SELECT *, lag(offset_ms) OVER (PARTITION BY k, src, viewer ORDER BY due) AS before_ms FROM played_)
    SELECT k, src, viewer, delay_ms::BIGINT AS delay_ms, due + before_ms AS t_ms, offset_ms - before_ms AS stall_ms
    FROM steps_ WHERE offset_ms > before_ms;

-- The honest viewers' playout stalls at a playout delay of `delay_ms` in
-- the runs `runs`, a list of structs with a run's `k` and `src` (other
-- fields left alone), by the phase of the viewer's second they fall in
-- (viewer_phases_of): the seconds the viewers were there and reading
-- (viewer_seconds with a lag, viewer_s), the stalls of the sims' `stalls`
-- tables that began in them (stalls) and how long each lasted (durations,
-- ms; stalled_ms their sum): k, src, phase, viewer_s, stalls, stalled_ms,
-- durations. A phase with stalls and none of the run's seconds holds
-- viewer_s 0. Dishonest viewers (viewers.hostile) are left out: the
-- experience metrics count honest viewers. Stalls per viewer-minute are
-- stalls over viewer_s / 60, the stalled share stalled_ms over
-- viewer_s * 1000.
-- needs: stalls viewer_seconds viewers viewer_phases verdict_seconds
CREATE OR REPLACE MACRO stall_rate_of(runs, delay_ms) AS TABLE
    WITH j_ AS (SELECT DISTINCT k, src FROM (SELECT unnest(runs, recursive := true))),
    at_ AS (SELECT delay_ms::BIGINT AS d),
    honest_ AS (SELECT w.k, w.src, w.viewer FROM viewers w SEMI JOIN j_ USING (k, src) WHERE NOT w.hostile),
    spans_ AS (SELECT p.k, p.src, p.viewer, p.phase, p.start, p.stop FROM viewer_phases_of(runs) p
               SEMI JOIN honest_ USING (k, src, viewer)),
    watched_ AS (
        SELECT p.k, p.src, p.phase, count(*) AS viewer_s
        FROM viewer_seconds v JOIN spans_ p ON p.k = v.k AND p.src = v.src AND p.viewer = v.viewer
                                           AND v.sec >= p.start AND v.sec < p.stop
        WHERE v.lag_ms >= 0
        GROUP BY ALL),
    stalled_ AS (
        SELECT p.k, p.src, p.phase, count(*) AS stalls, sum(s.stall_ms) AS stalled_ms,
               list(s.stall_ms ORDER BY s.stall_ms) AS durations
        FROM stalls s JOIN spans_ p ON p.k = s.k AND p.src = s.src AND p.viewer = s.viewer
                                    AND s.t_ms // 1000 >= p.start AND s.t_ms // 1000 < p.stop
        WHERE s.delay_ms = (SELECT d FROM at_)
        GROUP BY ALL)
    SELECT k, src, phase, coalesce(w.viewer_s, 0) AS viewer_s, coalesce(st.stalls, 0) AS stalls,
           coalesce(st.stalled_ms, 0) AS stalled_ms, coalesce(st.durations, []) AS durations
    FROM watched_ w FULL JOIN stalled_ st USING (k, src, phase);

-- The honest viewers' steady minutes in the runs `runs`, a list of
-- structs with a run's `k` and `src` (other fields left alone), and those
-- bad at a playout delay of `delay_ms`, a viewer's minute bad at most
-- once: k, src, minutes, stalled, missed, bad. A viewer's minute is its
-- seconds there (viewer_seconds) in its @{steady} phase
-- (viewer_phases_of) that fall in one of the run's minutes (sec // 60),
-- each a sixtieth. It is stalled where a stall of the sims' `stalls`
-- tables (t_ms for stall_ms) overlaps those seconds, missed where frames
-- written in them were never read (viewer_seconds.missed), which a
-- playout skips without a stall, and bad where either. missed and bad are
-- NULL for a run whose tables don't count missed frames. Dishonest
-- viewers (viewers.hostile) are left out.
-- needs: stalls viewer_seconds viewer_seconds.missed viewers viewer_phases verdict_seconds
CREATE OR REPLACE MACRO bad_minutes_of(runs, delay_ms) AS TABLE
    WITH j_ AS (SELECT DISTINCT k, src FROM (SELECT unnest(runs, recursive := true))),
    at_ AS (SELECT delay_ms::BIGINT AS d),
    honest_ AS (SELECT w.k, w.src, w.viewer FROM viewers w SEMI JOIN j_ USING (k, src) WHERE NOT w.hostile),
    spans_ AS (SELECT p.k, p.src, p.viewer, p.start, p.stop FROM viewer_phases_of(runs) p
               SEMI JOIN honest_ USING (k, src, viewer) WHERE p.phase = @{steady}),
    secs_ AS (
        SELECT v.k, v.src, v.viewer, v.sec // 60 AS minute, count(*) AS n, sum(v.missed) AS missed
        FROM viewer_seconds v JOIN spans_ p ON p.k = v.k AND p.src = v.src AND p.viewer = v.viewer
                                           AND v.sec >= p.start AND v.sec < p.stop
        GROUP BY ALL),
    overlaps_ AS (
        SELECT s.k, s.src, s.viewer, greatest(s.t_ms // 1000, p.start) AS lo,
               least((s.t_ms + greatest(s.stall_ms, 1) - 1) // 1000, p.stop - 1) AS hi
        FROM stalls s JOIN spans_ p ON p.k = s.k AND p.src = s.src AND p.viewer = s.viewer
        WHERE s.delay_ms = (SELECT d FROM at_)),
    stalled_ AS (
        SELECT DISTINCT k, src, viewer, unnest(range(lo // 60, hi // 60 + 1)) AS minute
        FROM overlaps_ WHERE lo <= hi),
    mins_ AS (
        SELECT x.k, x.src, x.n, x.missed, s.minute IS NOT NULL AS stalled
        FROM secs_ x LEFT JOIN stalled_ s USING (k, src, viewer, minute)),
    runs_ AS (
        SELECT k, src, sum(n) AS n, sum(n) FILTER (WHERE stalled) AS stalled,
               sum(n) FILTER (WHERE missed > 0) AS missed, sum(n) FILTER (WHERE stalled OR missed > 0) AS bad
        FROM mins_ GROUP BY k, src),
    counted_ AS (SELECT DISTINCT k, src FROM viewer_seconds SEMI JOIN j_ USING (k, src) WHERE missed IS NOT NULL)
    SELECT j_.k, j_.src, coalesce(r.n, 0) / 60 AS minutes, coalesce(r.stalled, 0) / 60 AS stalled,
           CASE WHEN c.k IS NOT NULL THEN coalesce(r.missed, 0) / 60 END AS missed,
           CASE WHEN c.k IS NOT NULL THEN coalesce(r.bad, 0) / 60 END AS bad
    FROM j_ LEFT JOIN runs_ r USING (k, src) LEFT JOIN counted_ c USING (k, src);

-- The honest viewers' lag each second of the runs `jobs`, a list of
-- structs with a job's `k` (its tables its own source's, jobs.src; other
-- fields left alone, so a side serves): k, src, viewer, sec, lag_ms,
-- frames and arrive_ms (NULL for a viewer there from the start). lag_ms is
-- viewer_seconds', carried from the viewer's last second with a read
-- +1000 ms a second without one, as verdict.py's lags() does: NULL before
-- its first read.
CREATE OR REPLACE MACRO viewer_lag_of(jobs) AS TABLE
    WITH j AS (
        SELECT DISTINCT b.k, b.src FROM (SELECT unnest(jobs, recursive := true)) u JOIN jobs b ON b.k = u.k),
    vs AS (
        SELECT s.k, s.src, s.viewer, s.sec, s.lag_ms, s.frames, w.arrive_ms
        FROM viewer_seconds s SEMI JOIN j USING (k, src)
        JOIN viewers w USING (k, src, viewer) WHERE NOT w.hostile)
    SELECT k, src, viewer, sec,
           coalesce(lag_ms, last_value(lag_ms IGNORE NULLS) OVER w
                    + 1000 * (sec - last_value(CASE WHEN lag_ms IS NOT NULL THEN sec END IGNORE NULLS) OVER w))
               AS lag_ms,
           frames, arrive_ms
    FROM vs WINDOW w AS (PARTITION BY k, src, viewer ORDER BY sec ROWS UNBOUNDED PRECEDING);

-- Each arm and cell of experiment exp_name, in the terms that tell a
-- startup tail from a steady spike:
--   runs, collapsed          its judged runs and the collapsed ones
--                            (collapsed_of over all the experiment's
--                            runs: the verdict's, or by outcome alone
--                            where in some cell its arms ran different
--                            swarm controllers, or the rule
--                            `collapse_rule` names);
--   lag_p99_<phase>_ms       the p99 of the honest viewers' lag over their
--                            seconds of startup and of steady, and of
--                            every after_* phase pooled (after: an uplink
--                            step, a departure, a disruption), over the
--                            runs: viewer_lag_of's carried lag. A
--                            second's phase is the viewer's
--                            (viewer_phases_of: the verdict's rule, its
--                            own joins' startups among it), over the
--                            verdict's seconds; dynamics_phases gives
--                            each phase's apart;
--   spike_s_<D>              per run, the verdict's seconds past startup,
--                            the run's and its own, in which an honest
--                            viewer lags past D ms: a player D behind
--                            would stall then;
--   stalls_per_min_<D>,      the honest viewers' playback at delay D, the
--   stalled_share_<D>,       rows' <name>_honest (the mean over runs; a
--   startup_ms_<D>           row from before the sim split its viewers'
--                            playback by population, which ran no
--                            dishonest viewers, its <name>, the same
--                            there; NULL in rows from before the sims
--                            played them);
--   unhealthy_max_s,         the longest unhealthy spell of any run, and
--   unhealthy_p50_s          the median of each run's longest, by the
--                            same rule (episodes; by outcome alone,
--                            episodes_of's);
-- for D in @{delay_target_ms} and @{delay_max_ms} (verdict.py's
-- DELIVERY_TARGET_MS and DELIVERY_MAX_MS).
-- needs: viewer_phases verdict_seconds viewers
CREATE OR REPLACE MACRO dynamics(exp_name, collapse_rule := '') AS TABLE
    WITH ej AS (
        SELECT DISTINCT cell, arm_label, k, src, matrix FROM experiment_jobs WHERE exp_id = exp_name),
    r_ AS MATERIALIZED (
        SELECT collapse_rule_of((SELECT coalesce(list({'cell': cell, 'k': k}), []) FROM experiment_jobs
                                 WHERE exp_id = exp_name), collapse_rule := collapse_rule) AS rule),
    judged AS (
        FROM collapsed_of((SELECT coalesce(list({'cell': cell, 'k': k}), []) FROM experiment_jobs
                           WHERE exp_id = exp_name), collapse_rule := collapse_rule)),
    lags AS (
        FROM viewer_lag_of((SELECT list({'k': k}) FROM experiment_jobs WHERE exp_id = exp_name))),
    phased AS (
        SELECT c.*, p.phase
        FROM lags c
        JOIN viewer_phases_of((SELECT list({'k': k, 'src': src}) FROM experiment_jobs WHERE exp_id = exp_name)) p
          ON p.k = c.k AND p.src = c.src AND p.viewer = c.viewer AND c.sec >= p.start AND c.sec < p.stop
        WHERE p.phase <> @{tail}),
    lagq AS (
        SELECT e.cell, e.arm_label,
               sketch_quantile(CASE WHEN p.phase = 'startup' THEN p.lag_ms END, 99) AS lag_p99_startup_ms,
               sketch_quantile(CASE WHEN p.phase = 'steady' THEN p.lag_ms END, 99) AS lag_p99_steady_ms,
               sketch_quantile(CASE WHEN starts_with(p.phase, 'after_') THEN p.lag_ms END, 99) AS lag_p99_after_ms
        FROM phased p JOIN ej e USING (k, src) GROUP BY ALL),
    spikes AS (
        SELECT k, src, count(DISTINCT sec) FILTER (WHERE lag_ms > @{delay_target_ms}) AS s1,
               count(DISTINCT sec) FILTER (WHERE lag_ms > @{delay_max_ms}) AS s2
        FROM phased WHERE phase <> 'startup' GROUP BY ALL),
    spells AS (
        SELECT k, src, max(len) AS longest FROM episodes
        WHERE kind = @{episode_unhealthy} AND (SELECT rule FROM r_) = 'verdict' GROUP BY ALL
        UNION ALL
        SELECT k, src, max(len)
        FROM episodes_of((SELECT list({'k': e.k}) FROM experiment_jobs e, r_
                          WHERE e.exp_id = exp_name AND r_.rule = 'outcome'))
        WHERE kind = @{episode_unhealthy} AND collapse_rule IS DISTINCT FROM 'verdict' GROUP BY ALL),
    runs AS (
        SELECT e.cell, e.arm_label, any_value(e.matrix) AS matrix, count(*) AS runs,
               count(*) FILTER (WHERE v.collapsed) AS collapsed,
               sum(coalesce(sp.s1, 0)) / count(*) AS spike_s_@{delay_target_ms},
               sum(coalesce(sp.s2, 0)) / count(*) AS spike_s_@{delay_max_ms},
               compensated_sum(list(pb.stalls_per_min_@{delay_target_ms} ORDER BY e.k, e.src)
                                   FILTER (WHERE pb.stalls_per_min_@{delay_target_ms} IS NOT NULL))
                   / count(pb.stalls_per_min_@{delay_target_ms}) AS stalls_per_min_@{delay_target_ms},
               compensated_sum(list(pb.stalls_per_min_@{delay_max_ms} ORDER BY e.k, e.src)
                                   FILTER (WHERE pb.stalls_per_min_@{delay_max_ms} IS NOT NULL))
                   / count(pb.stalls_per_min_@{delay_max_ms}) AS stalls_per_min_@{delay_max_ms},
               compensated_sum(list(pb.stalled_share_@{delay_target_ms} ORDER BY e.k, e.src)
                                   FILTER (WHERE pb.stalled_share_@{delay_target_ms} IS NOT NULL))
                   / count(pb.stalled_share_@{delay_target_ms}) AS stalled_share_@{delay_target_ms},
               compensated_sum(list(pb.stalled_share_@{delay_max_ms} ORDER BY e.k, e.src)
                                   FILTER (WHERE pb.stalled_share_@{delay_max_ms} IS NOT NULL))
                   / count(pb.stalled_share_@{delay_max_ms}) AS stalled_share_@{delay_max_ms},
               compensated_sum(list(pb.startup_ms_@{delay_target_ms} ORDER BY e.k, e.src)
                                   FILTER (WHERE pb.startup_ms_@{delay_target_ms} IS NOT NULL))
                   / count(pb.startup_ms_@{delay_target_ms}) AS startup_ms_@{delay_target_ms},
               compensated_sum(list(pb.startup_ms_@{delay_max_ms} ORDER BY e.k, e.src)
                                   FILTER (WHERE pb.startup_ms_@{delay_max_ms} IS NOT NULL))
                   / count(pb.startup_ms_@{delay_max_ms}) AS startup_ms_@{delay_max_ms},
               coalesce(max(u.longest), 0) AS unhealthy_max_s,
               sketch_quantile(coalesce(u.longest, 0), 50) AS unhealthy_p50_s
        FROM ej e JOIN judged v USING (k, src)
        JOIN (SELECT k, src,
                      coalesce(@{r.stalls_per_min_@{delay_target_ms}_honest}, @{r.stalls_per_min_@{delay_target_ms}})
                          AS stalls_per_min_@{delay_target_ms},
                      coalesce(@{r.stalls_per_min_@{delay_max_ms}_honest}, @{r.stalls_per_min_@{delay_max_ms}})
                          AS stalls_per_min_@{delay_max_ms},
                      coalesce(@{r.stalled_share_@{delay_target_ms}_honest}, @{r.stalled_share_@{delay_target_ms}})
                          AS stalled_share_@{delay_target_ms},
                      coalesce(@{r.stalled_share_@{delay_max_ms}_honest}, @{r.stalled_share_@{delay_max_ms}})
                          AS stalled_share_@{delay_max_ms},
                      coalesce(@{r.startup_ms_@{delay_target_ms}_honest}, @{r.startup_ms_@{delay_target_ms}})
                          AS startup_ms_@{delay_target_ms},
                      coalesce(@{r.startup_ms_@{delay_max_ms}_honest}, @{r.startup_ms_@{delay_max_ms}})
                          AS startup_ms_@{delay_max_ms}
              FROM rows r) pb USING (k, src)
        LEFT JOIN spikes sp USING (k, src) LEFT JOIN spells u USING (k, src)
        GROUP BY ALL)
    SELECT r.cell, r.arm_label, r.runs, r.collapsed, l.* EXCLUDE (cell, arm_label), r.* EXCLUDE (cell, arm_label,
           matrix, runs, collapsed)
    FROM runs r LEFT JOIN lagq l USING (cell, arm_label)
    ORDER BY r.matrix, r.cell, r.arm_label;

-- Each arm and cell of experiment exp_name by phase, long form: cell,
-- arm_label, phase (the vocabulary's, in its order), viewer_s (the honest
-- viewers' seconds of the phase with a lag, over the runs), share (of the
-- cell and arm's), and the lag's lag_p50_ms, lag_p90_ms, lag_p99_ms and
-- lag_max_ms over them: viewer_lag_of's carried lag over the verdict's
-- seconds, each in its viewer's phase (viewer_phases_of), as dynamics
-- reads them.
-- needs: viewer_phases verdict_seconds viewers
CREATE OR REPLACE MACRO dynamics_phases(exp_name) AS TABLE
    WITH ej AS (
        SELECT DISTINCT cell, arm_label, k, src, matrix FROM experiment_jobs WHERE exp_id = exp_name),
    lags AS (
        FROM viewer_lag_of((SELECT list({'k': k}) FROM experiment_jobs WHERE exp_id = exp_name))),
    phased AS (
        SELECT c.*, p.phase
        FROM lags c
        JOIN viewer_phases_of((SELECT list({'k': k, 'src': src}) FROM experiment_jobs WHERE exp_id = exp_name)) p
          ON p.k = c.k AND p.src = c.src AND p.viewer = c.viewer AND c.sec >= p.start AND c.sec < p.stop
        WHERE c.lag_ms IS NOT NULL AND p.phase <> @{tail}),
    q AS (
        SELECT e.cell, e.arm_label, any_value(e.matrix) AS matrix, p.phase, count(*) AS viewer_s,
               sketch_quantile(p.lag_ms, 50) AS lag_p50_ms, sketch_quantile(p.lag_ms, 90) AS lag_p90_ms,
               sketch_quantile(p.lag_ms, 99) AS lag_p99_ms, max(p.lag_ms) AS lag_max_ms
        FROM phased p JOIN ej e USING (k, src) GROUP BY e.cell, e.arm_label, p.phase)
    SELECT cell, arm_label, phase, viewer_s, viewer_s / sum(viewer_s) OVER (PARTITION BY cell, arm_label) AS share,
           lag_p50_ms, lag_p90_ms, lag_p99_ms, lag_max_ms
    FROM q
    ORDER BY matrix, cell, arm_label, list_position(@{phases}, phase), phase;

-- The honest viewers' lag (viewer_lag_of) against the seconds since each
-- phase window of experiment exp_name's runs (phase_windows: the
-- verdict's, the phase rule's) opened, and since each span's end, from
-- `before` seconds before to `after` after, by cell, arm, kind, phase
-- and since: cell, arm_label, kind, phase, since, rel_s, windows,
-- viewer_s and lag_p50_ms, lag_p90_ms, lag_p99_ms. kind is the window's
-- anchor's (`start` the stream's start), phase its phase (a level's by
-- its direction); since is 'anchor' for the seconds since its anchor,
-- 'end' for those since its span's end (a span with an end alone): the
-- curves its horizon_s is read from. A viewer's second sec is rel_s =
-- floor(sec + 0.5 - t) after t, as the verdict places a second in a
-- window. A window of the run's takes every honest viewer's seconds of
-- its run, a join's (phase_windows.viewer, the viewer's own) only its
-- viewer's. A run's windows of one kind and phase at one time (of one
-- viewer, for a join) are one, and a second within two windows of a kind
-- counts in each. windows is how many windows hold a viewer-second at
-- rel_s, and viewer_s how many viewer-seconds with a lag they hold there
-- (the quantiles').
-- needs: phase_windows
CREATE OR REPLACE MACRO lag_since(exp_name, before := 10, after := 120) AS TABLE
    WITH ej AS (
        SELECT DISTINCT cell, arm_label, k, src, matrix FROM experiment_jobs WHERE exp_id = exp_name),
    anchors AS (
        SELECT row_number() OVER () AS w, * FROM (
            SELECT DISTINCT p.k, p.src, p.kind, p.phase, a.since, p.viewer IS NOT NULL AS own,
                   CASE a.since WHEN 'anchor' THEN p.anchor_s ELSE p.end_s END AS t, p.viewer
            FROM phase_windows p SEMI JOIN ej USING (k, src)
            JOIN (VALUES ('anchor'), ('end')) a(since) ON a.since = 'anchor' OR p.end_s IS NOT NULL)),
    secs AS (
        SELECT w, k, src, kind, phase, since, own, viewer, t,
               unnest(range(ceil(t - before - 0.5)::BIGINT, ceil(t + after - 0.5)::BIGINT)) AS sec
        FROM anchors),
    lags AS (
        FROM viewer_lag_of((SELECT list({'k': k}) FROM experiment_jobs WHERE exp_id = exp_name))),
    hits AS (
        SELECT s.w, s.k, s.src, s.kind, s.phase, s.since, floor(s.sec + 0.5 - s.t)::BIGINT AS rel_s, l.lag_ms
        FROM secs s JOIN lags l USING (k, src, sec) WHERE NOT s.own
        UNION ALL
        SELECT s.w, s.k, s.src, s.kind, s.phase, s.since, floor(s.sec + 0.5 - s.t)::BIGINT AS rel_s, l.lag_ms
        FROM secs s JOIN lags l USING (k, src, viewer, sec) WHERE s.own)
    SELECT e.cell, e.arm_label, h.kind, h.phase, h.since, h.rel_s, count(DISTINCT h.w) AS windows,
           count(h.lag_ms) AS viewer_s, sketch_quantile(h.lag_ms, 50) AS lag_p50_ms,
           sketch_quantile(h.lag_ms, 90) AS lag_p90_ms, sketch_quantile(h.lag_ms, 99) AS lag_p99_ms
    FROM hits h JOIN ej e USING (k, src)
    GROUP BY e.cell, e.arm_label, h.kind, h.phase, h.since, h.rel_s
    ORDER BY min(e.matrix), e.cell, e.arm_label, h.kind, h.phase, h.since, h.rel_s;

-- Seed coverage (simlab.coverage, whose docs say what each definition
-- gives and why), over the runs `jobs`, a list of structs with a job's
-- `k` (its tables its own source's, jobs.src). Each `*_of(jobs)` macro is
-- its `*_in(runs)` body over coverage_runs_of's rows, which a caller that
-- holds them passes once (`runs`, a list of them) rather than deriving
-- them again for each. Their CTEs are named cv_*, so a caller's own CTE
-- isn't read in their place.
--
-- The facts of each run, a row a run: k, src, seed_node and seed_from
-- (the seed the sim recorded, series_meta's `seed`: `series_meta`; else
-- the node that published the most, arrivals' `own` rows: `arrivals`),
-- streams and streams_from (the stream count the sim recorded,
-- series_meta's `streams` or the row's `streams`:
-- `series_meta`, `row`; else inferred, one more than the greatest stream
-- its parents name, `parents`, else its asks', `asks`, else one, NULL;
-- a chunk's stream is its seq mod streams), interval_ms (the run's
-- publication interval: the median gap between a stream's consecutive
-- publications, a publication being the stream's chunks at one ms of the
-- seed's own rows, one or several), end_ms (the end of its last second in
-- `seconds`, or its last hold if that is later: strims-sim runs on past
-- its stream), arrivals_rows and parents_rows (the run's rows of each the
-- catalog holds: without arrivals a run has no chunks, without parents
-- its I1, I2 and its late chunks' classes and causes are NULL), and
-- seed_decisions_rows and seed_sends_rows (its seed log's rows,
-- coverage_seed_logs_of's, 0 where the catalog has none: a run with
-- neither has no seed log, and its I2, I3 and late chunks' causes are
-- NULL).
-- needs: arrivals parents
CREATE OR REPLACE MACRO coverage_runs_of(jobs) AS TABLE
    WITH cv_job_keys AS (
        SELECT DISTINCT b.k, b.src FROM (SELECT unnest(jobs, recursive := true)) u JOIN jobs b ON b.k = u.k),
    cv_meta AS (
        SELECT u.k, u.src, max(TRY_CAST(json_extract(u.meta, '$.seed') AS BIGINT)) AS seed,
               max(TRY_CAST(json_extract(u.meta, '$.streams') AS BIGINT)) AS streams
        FROM raw.runs u SEMI JOIN cv_job_keys USING (k, src) GROUP BY ALL),
    cv_own AS MATERIALIZED (
        SELECT x.k, x.src, x.node, x.seq, x.t_ms FROM arrivals x SEMI JOIN cv_job_keys USING (k, src)
        WHERE x.how = 'own'),
    cv_published AS (
        SELECT k, src, arg_max(node, (n, -node)) AS node
        FROM (SELECT k, src, node, count(*) AS n FROM cv_own GROUP BY ALL) GROUP BY ALL),
    cv_seed AS (
        SELECT j.k, j.src, coalesce(m.seed, p.node) AS node,
               CASE WHEN m.seed IS NOT NULL THEN 'series_meta' WHEN p.node IS NOT NULL THEN 'arrivals' END
                   AS seed_from
        FROM cv_job_keys j LEFT JOIN cv_meta m USING (k, src) LEFT JOIN cv_published p USING (k, src)),
    cv_row_streams AS (
        SELECT r.k, r.src, max(@{r.streams})::BIGINT AS n FROM rows r SEMI JOIN cv_job_keys USING (k, src)
        GROUP BY ALL HAVING max(@{r.streams}) IS NOT NULL),
    cv_parent_streams AS (
        SELECT k, src, max(stream) + 1 AS n, count(*) AS rows_n FROM parents SEMI JOIN cv_job_keys USING (k, src)
        GROUP BY ALL),
    -- Only a run whose count is neither recorded nor its push parents'
    -- reads its asks.
    cv_unknown AS (
        SELECT j.k FROM cv_job_keys j LEFT JOIN cv_meta m USING (k, src) LEFT JOIN cv_row_streams w USING (k, src)
        LEFT JOIN cv_parent_streams p USING (k, src) WHERE m.streams IS NULL AND w.n IS NULL AND p.n IS NULL),
    cv_ask_streams AS (
        FROM coverage_ask_streams_of((SELECT list({'k': k}) FROM cv_unknown))),
    cv_streams AS (
        SELECT j.k, j.src, coalesce(m.streams, w.n, p.n, a.n, 1) AS streams,
               CASE WHEN m.streams IS NOT NULL THEN 'series_meta' WHEN w.n IS NOT NULL THEN 'row'
                    WHEN p.n IS NOT NULL THEN 'parents' WHEN a.n IS NOT NULL THEN 'asks' END AS streams_from
        FROM cv_job_keys j LEFT JOIN cv_meta m USING (k, src) LEFT JOIN cv_row_streams w USING (k, src)
        LEFT JOIN cv_parent_streams p USING (k, src) LEFT JOIN cv_ask_streams a USING (k, src)),
    cv_pub AS (
        SELECT x.k, x.src, x.seq % t.streams AS stream, x.seq, min(x.t_ms) AS pub_ms
        FROM cv_own x JOIN cv_seed s ON s.k = x.k AND s.src = x.src AND s.node = x.node
        JOIN cv_streams t ON t.k = x.k AND t.src = x.src GROUP BY ALL),
    cv_gaps AS (
        SELECT k, src, sketch_quantile(gap, 50) AS interval_ms FROM (
            SELECT k, src, pub_ms - lag(pub_ms) OVER (PARTITION BY k, src, stream ORDER BY pub_ms) AS gap
            FROM (SELECT DISTINCT k, src, stream, pub_ms FROM cv_pub))
        WHERE gap IS NOT NULL GROUP BY ALL),
    cv_secs AS (
        SELECT k, src, (max(sec) + 1) * 1000 AS end_ms FROM seconds SEMI JOIN cv_job_keys USING (k, src)
        GROUP BY ALL),
    cv_holds AS (
        SELECT k, src, max(t_ms) AS end_ms, count(*) AS rows_n FROM arrivals SEMI JOIN cv_job_keys USING (k, src)
        GROUP BY ALL),
    cv_logs AS (
        FROM coverage_seed_logs_of(jobs))
    SELECT j.k, j.src, s.node AS seed_node, s.seed_from, t.streams, t.streams_from, g.interval_ms,
           greatest(e.end_ms, h.end_ms) AS end_ms, coalesce(h.rows_n, 0) AS arrivals_rows,
           coalesce(p.rows_n, 0) AS parents_rows, coalesce(l.decisions, 0) AS seed_decisions_rows,
           coalesce(l.sends, 0) AS seed_sends_rows
    FROM cv_job_keys j LEFT JOIN cv_seed s USING (k, src) LEFT JOIN cv_streams t USING (k, src)
    LEFT JOIN cv_gaps g USING (k, src) LEFT JOIN cv_secs e USING (k, src) LEFT JOIN cv_holds h USING (k, src)
    LEFT JOIN cv_parent_streams p USING (k, src) LEFT JOIN cv_logs l USING (k, src);

-- coverage_runs_of's last fallback for a run's stream count: one more
-- than the greatest stream the asks of the runs `jobs` name, a row a run
-- (k, src, n) that has asks. raw.asks, the rows the asks view gives of a
-- job without its truth (a join of every arrivals row). A catalog
-- without asks has no rows of it, rather than a macro that fails.
-- needs: asks
-- else none: k VARCHAR, src VARCHAR, n BIGINT
CREATE OR REPLACE MACRO coverage_ask_streams_of(jobs) AS TABLE
    SELECT a.k, a.src, max(a.stream) + 1 AS n FROM raw.asks a
    SEMI JOIN (SELECT DISTINCT b.k, b.src FROM (SELECT unnest(jobs, recursive := true)) u JOIN jobs b ON b.k = u.k)
        USING (k, src)
    GROUP BY ALL;

-- coverage_runs_of's count of each run's seed log, a row a run of the runs
-- `jobs` that has one: k, src, decisions and sends (its rows of
-- raw.seed_decisions and raw.seed_sends, the tables as the sim wrote
-- them; the seed_sends view adds a join of every arrivals row). A catalog
-- without the seed log's tables has no rows of it, rather than a macro
-- that fails.
-- needs: seed_decisions seed_sends
-- else none: k VARCHAR, src VARCHAR, decisions BIGINT, sends BIGINT
CREATE OR REPLACE MACRO coverage_seed_logs_of(jobs) AS TABLE
    WITH cv_job_keys AS (
        SELECT DISTINCT b.k, b.src FROM (SELECT unnest(jobs, recursive := true)) u JOIN jobs b ON b.k = u.k),
    cv_d AS (
        SELECT k, src, count(*) AS n FROM raw.seed_decisions SEMI JOIN cv_job_keys USING (k, src) GROUP BY ALL),
    cv_s AS (
        SELECT k, src, count(*) AS n FROM raw.seed_sends SEMI JOIN cv_job_keys USING (k, src) GROUP BY ALL)
    SELECT k, src, coalesce(d.n, 0) AS decisions, coalesce(s.n, 0) AS sends FROM cv_d d FULL JOIN cv_s s USING (k, src);

-- Every node's subscription to the seed in the runs `runs`
-- (coverage_runs_of's rows), from parents: k, src, node, stream, open_ms
-- (a row naming the seed the node's parent of the stream), close_ms (the
-- node's next row of the stream, else its run's end), end_reason (that
-- row's reason, NULL to the run's end) and dishonest (the node is a
-- dishonest viewer: the viewers row of its host, viewers.node, is
-- hostile; a node no viewers row names, the seed or a relay, is none). A
-- node's rows of a stream are in the node's order of its changes,
-- (t_ms, n): parents keeps whole ms of the sim's 250 µs step, so a ms can
-- hold several passes' rows, and parents.n, the node's own count of its
-- changes, gives their order on both sides (the sim's and a testbed
-- node's). Rows without n (n NULL), from older logs (before 44048b46,
-- which stand for no measuring cell), take reason, then parent: a defined
-- order, which can differ from the node's own. A subscription of no
-- length is none.
-- needs: parents
CREATE OR REPLACE MACRO seed_subscriptions_in(runs) AS TABLE
    WITH cv_r AS (SELECT unnest(runs, recursive := true)),
    cv_dishonest AS (
        SELECT DISTINCT v.k, v.src, v.node FROM viewers v SEMI JOIN cv_r USING (k, src) WHERE v.hostile),
    cv_spans AS (
        SELECT p.k, p.src, p.node, p.stream, p.parent, r.seed_node, p.t_ms AS open_ms,
               coalesce(lead(p.t_ms) OVER w, greatest(r.end_ms, p.t_ms)) AS close_ms,
               lead(p.reason) OVER w AS end_reason
        FROM parents p JOIN cv_r r USING (k, src)
        WINDOW w AS (PARTITION BY p.k, p.src, p.node, p.stream ORDER BY p.t_ms, p.n, p.reason, p.parent))
    SELECT s.k, s.src, s.node, s.stream, s.open_ms, s.close_ms, s.end_reason, d.node IS NOT NULL AS dishonest
    FROM cv_spans s LEFT JOIN cv_dishonest d ON d.k = s.k AND d.src = s.src AND d.node = s.node
    WHERE s.parent = s.seed_node AND s.close_ms > s.open_ms;

-- The seed's child subscriptions in the runs `runs` (coverage_runs_of's
-- rows): seed_subscriptions_in's of every node but the dishonest viewers
-- (the honest viewers, and a node no viewer, a relay): k, src, node,
-- stream, open_ms, close_ms and end_reason.
-- needs: parents
CREATE OR REPLACE MACRO seed_children_in(runs) AS TABLE
    SELECT k, src, node, stream, open_ms, close_ms, end_reason FROM seed_subscriptions_in(runs) WHERE NOT dishonest;

-- seed_children_in over the runs `jobs`.
-- needs: arrivals parents
CREATE OR REPLACE MACRO seed_children_of(jobs) AS TABLE
    FROM seed_children_in((SELECT list(cv_run) FROM coverage_runs_of(jobs) cv_run));

-- Each chunk the seed of a run of `runs` (coverage_runs_of's rows)
-- published, a row a chunk: k, src, seq, stream, pub_ms (the seed's own
-- arrivals row), phase (the run's, verdict_seconds', of its publication
-- second; @{tail} past the verdict's seconds), first_ms, first_node
-- and latency_ms (first_ms - pub_ms) of its earliest hold by a node but
-- the seed and the dishonest viewers (the hosts of the viewers rows that
-- are hostile, viewers.node and viewers.hostile; ties by node, any
-- incarnation), route (that hold's `push` or `answer`, else `other`, or
-- `never`: no such node held it), source (the hold's peer: `seed`;
-- `dishonest`, a dishonest viewer, which held it first; else `peer`, or
-- `unnamed` naming none, an anomaly; NULL for never), interval_ms (its
-- run's), judged (published at least @{delay_max_ms} ms, the latency
-- budget's most, before its run's end: every other chunk, held or not,
-- is censored), late (never held, or held more than its run's interval
-- (one publication interval of its stream) after its publication; NULL
-- for every chunk of a run whose interval is unknown, each stream
-- published at one ms: lateness is against the interval, so its chunks
-- are neither late nor on time, a never-held one `never` all the same)
-- and, for a judged late chunk of a run with parents rows (NULL for the
-- others, every chunk of a run of no interval among them), the seed's
-- children of its stream at its publication
-- (seed_children_in's, no dishonest viewer; a subscription from its
-- open_ms to before its close_ms, whole ms of the sim's 250 µs step as
-- pub_ms is, so one opened in the publication's ms counts, as one opened
-- in its step did at a 1 ms step): children (how many),
-- dishonest_children (how many dishonest viewers were subscribed to the
-- seed on its stream then, seed_subscriptions_in's),
-- class (the first that holds: no_seed_child; released, a child's hold
-- names a release to pull, arrivals' released_ms; pushed_late, a child
-- holds it by the seed's push; child_never, no child ever held it;
-- other) and after (for no_seed_child, how the stream's last seed child
-- before it ended, end_reason's, the least node's of those ending at one
-- ms; NULL for a stream that never had one).
-- needs: arrivals arrivals.released_ms parents
CREATE OR REPLACE MACRO coverage_chunks_in(runs) AS TABLE
    WITH cv_r AS (SELECT unnest(runs, recursive := true)),
    cv_dishonest AS (
        SELECT DISTINCT v.k, v.src, v.node FROM viewers v SEMI JOIN cv_r USING (k, src) WHERE v.hostile),
    cv_arr AS MATERIALIZED (
        SELECT x.k, x.src, x.node, x.seq, x.t_ms, x.how, x.peer, x.released_ms, x.node = r.seed_node AS seed,
               d.node IS NOT NULL AS dishonest
        FROM arrivals x JOIN cv_r r USING (k, src)
        LEFT JOIN cv_dishonest d ON d.k = x.k AND d.src = x.src AND d.node = x.node),
    cv_pub AS (
        SELECT x.k, x.src, x.seq, x.seq % r.streams AS stream, min(x.t_ms) AS pub_ms
        FROM cv_arr x JOIN cv_r r USING (k, src) WHERE x.seed AND x.how = 'own' GROUP BY ALL),
    cv_first AS (
        SELECT k, src, seq, arg_min({'t_ms': t_ms, 'how': how, 'peer': peer, 'node': node}, (t_ms, node)) AS h
        FROM cv_arr WHERE NOT seed AND NOT dishonest GROUP BY ALL),
    cv_chunks_of AS (
        SELECT p.k, p.src, p.seq, p.stream, p.pub_ms, coalesce(v.phase, @{tail}) AS phase,
               f.h.t_ms AS first_ms, f.h.node AS first_node, f.h.t_ms - p.pub_ms AS latency_ms,
               CASE WHEN f.h IS NULL THEN 'never' WHEN f.h.how IN ('push', 'answer') THEN f.h.how
                    ELSE 'other' END AS route,
               CASE WHEN f.h IS NULL THEN NULL WHEN f.h.peer = r.seed_node THEN 'seed'
                    WHEN dp.node IS NOT NULL THEN 'dishonest' WHEN f.h.peer >= 0 THEN 'peer' ELSE 'unnamed' END
                   AS source,
               r.interval_ms, p.pub_ms + @{delay_max_ms} <= r.end_ms AS judged,
               CASE WHEN r.interval_ms IS NULL THEN NULL WHEN f.h IS NULL THEN true
                    ELSE f.h.t_ms - p.pub_ms > r.interval_ms END AS late,
               r.parents_rows > 0 AS parented
        FROM cv_pub p JOIN cv_r r USING (k, src) LEFT JOIN cv_first f USING (k, src, seq)
        LEFT JOIN cv_dishonest dp ON dp.k = p.k AND dp.src = p.src AND dp.node = f.h.peer
        LEFT JOIN verdict_seconds v ON v.k = p.k AND v.src = p.src AND v.sec = p.pub_ms // 1000),
    cv_subs AS (FROM seed_children_in(runs)),
    cv_dishonest_subs AS (FROM seed_subscriptions_in(runs) WHERE dishonest),
    cv_kids AS (
        SELECT c.k, c.src, c.seq, s.node FROM cv_chunks_of c
        JOIN cv_subs s ON s.k = c.k AND s.src = c.src AND s.stream = c.stream AND s.open_ms <= c.pub_ms
                       AND c.pub_ms < s.close_ms
        WHERE c.judged AND c.late IS TRUE),
    cv_kid_holds AS (
        SELECT x.k, x.src, x.node, x.seq,
               arg_min({'how': x.how, 'peer': x.peer, 'released_ms': x.released_ms}, x.t_ms) AS h
        FROM cv_arr x JOIN cv_kids USING (k, src, node, seq) GROUP BY ALL),
    cv_kid AS (
        SELECT d.k, d.src, d.seq, count(*) AS children, bool_or(h.h.released_ms IS NOT NULL) AS released,
               bool_or(h.h.how = 'push' AND h.h.peer = r.seed_node) AS pushed, bool_and(h.h IS NULL) AS never
        FROM cv_kids d LEFT JOIN cv_kid_holds h USING (k, src, node, seq) JOIN cv_r r ON r.k = d.k AND r.src = d.src
        GROUP BY ALL),
    cv_dishonest_kids AS (
        SELECT c.k, c.src, c.seq, count(*) AS n FROM cv_chunks_of c
        JOIN cv_dishonest_subs s ON s.k = c.k AND s.src = c.src AND s.stream = c.stream AND s.open_ms <= c.pub_ms
                                 AND c.pub_ms < s.close_ms
        WHERE c.judged AND c.late IS TRUE GROUP BY ALL),
    -- A stream's seed children's ends at one ms: the least node's.
    cv_ended AS (
        SELECT k, src, stream, close_ms, arg_min(end_reason, node) AS end_reason FROM cv_subs
        WHERE end_reason IS NOT NULL GROUP BY ALL)
    SELECT c.* EXCLUDE (parented, classed),
           CASE WHEN c.classed THEN coalesce(d.children, 0) END AS children,
           CASE WHEN c.classed THEN coalesce(b.n, 0) END AS dishonest_children,
           CASE WHEN NOT c.classed THEN NULL WHEN d.children IS NULL THEN 'no_seed_child'
                WHEN d.released THEN 'released' WHEN d.pushed THEN 'pushed_late'
                WHEN d.never THEN 'child_never' ELSE 'other' END AS class,
           CASE WHEN c.classed AND d.children IS NULL THEN e.end_reason END AS after
    FROM (SELECT *, coalesce(judged AND late AND parented, false) AS classed FROM cv_chunks_of) c
    LEFT JOIN cv_kid d USING (k, src, seq)
    LEFT JOIN cv_dishonest_kids b ON b.k = c.k AND b.src = c.src AND b.seq = c.seq
    ASOF LEFT JOIN cv_ended e ON e.k = c.k AND e.src = c.src AND e.stream = c.stream AND c.pub_ms >= e.close_ms;

-- coverage_chunks_in over the runs `jobs`.
-- needs: arrivals arrivals.released_ms parents
CREATE OR REPLACE MACRO coverage_chunks_of(jobs) AS TABLE
    FROM coverage_chunks_in((SELECT list(cv_run) FROM coverage_runs_of(jobs) cv_run));

-- I1, the invariant that every stream a viewer watches has a seed child,
-- in the runs `runs` (coverage_runs_of's rows): each stream-second an
-- honest viewer watched (a viewer_phases second of one; every viewer
-- wants every stream) within the verdict's seconds: k, src, stream, sec,
-- phase (the run's), covered_ms (the time in it with a seed child,
-- seed_children_in's: no dishonest viewer, ms exact; 1000 less it is
-- uncovered) and child_ms (the seed's children's time in it, summed);
-- both NULL for a run with no parents rows (no push trees: no seed
-- children to count).
-- needs: parents viewer_phases
CREATE OR REPLACE MACRO seed_cover_in(runs) AS TABLE
    WITH cv_r AS (SELECT unnest(runs, recursive := true)),
    cv_subs AS (FROM seed_children_in(runs)),
    cv_ev AS (
        SELECT k, src, stream, open_ms AS t, 1 AS d FROM cv_subs
        UNION ALL SELECT k, src, stream, close_ms, -1 FROM cv_subs),
    cv_net AS (
        SELECT k, src, stream, t, sum(d) AS d FROM cv_ev GROUP BY ALL),
    -- The seed children of a stream: c from a to b.
    cv_seg AS (
        SELECT k, src, stream, t AS a, lead(t) OVER w AS b, sum(d) OVER (w ROWS UNBOUNDED PRECEDING) AS c
        FROM cv_net WINDOW w AS (PARTITION BY k, src, stream ORDER BY t)),
    cv_secs AS (
        SELECT k, src, stream, a, b, c, unnest(range(a // 1000, (b - 1) // 1000 + 1)) AS sec
        FROM cv_seg WHERE b > a AND c > 0),
    cv_covered AS (
        SELECT k, src, stream, sec, sum(least(b, (sec + 1) * 1000) - greatest(a, sec * 1000)) AS covered_ms,
               sum(c * (least(b, (sec + 1) * 1000) - greatest(a, sec * 1000))) AS child_ms
        FROM cv_secs GROUP BY ALL),
    cv_watch AS (
        SELECT DISTINCT k, src, sec FROM (
            SELECT p.k, p.src, unnest(range(p.start, p.stop)) AS sec
            FROM viewer_phases p SEMI JOIN cv_r USING (k, src)
            JOIN viewers v ON v.k = p.k AND v.src = p.src AND v.viewer = p.viewer
            WHERE NOT coalesce(v.hostile, false))),
    cv_watched AS (
        SELECT w.k, w.src, unnest(range(r.streams)) AS stream, w.sec, v.phase, r.parents_rows > 0 AS parented
        FROM cv_watch w JOIN cv_r r USING (k, src)
        JOIN verdict_seconds v ON v.k = w.k AND v.src = w.src AND v.sec = w.sec)
    SELECT s.k, s.src, s.stream, s.sec, s.phase,
           CASE WHEN s.parented THEN coalesce(c.covered_ms, 0) END AS covered_ms,
           CASE WHEN s.parented THEN coalesce(c.child_ms, 0) END AS child_ms
    FROM cv_watched s LEFT JOIN cv_covered c USING (k, src, stream, sec);

-- seed_cover_in over the runs `jobs`.
-- needs: arrivals parents viewer_phases
CREATE OR REPLACE MACRO seed_cover_of(jobs) AS TABLE
    FROM seed_cover_in((SELECT list(cv_run) FROM coverage_runs_of(jobs) cv_run));

-- I2, the invariant that the seed writes every chunk it publishes to a
-- holder of its stream unless that holder cancelled it, with the sends
-- behind a late chunk's cause (coverage_causes_in), in the runs `runs`
-- (coverage_runs_of's rows): each judged chunk (coverage_chunks_in's) of
-- a run with parents rows and a seed log, a row a chunk: k, src, seq,
-- stream, pub_ms, phase, first_ms, interval_ms, late and
-- dishonest_children (coverage_chunks_in's), children (the seed's
-- children of its stream at its publication, seed_children_in's: no
-- dishonest viewer; every judged chunk's) and, of the seed's sends of the
-- chunk to those children (seed_sends of node the run's seed, peer a
-- child, seq: pushes and answers, any incarnation; raw.seed_sends, the
-- sends as written, as the view's join of every arrivals row is slow
-- here), sends (how many), written (those of fate 'written'), cancelled
-- (those of fate 'cancelled': a push dropped at write time for the
-- child's CANCEL), fates (each distinct how and fate, as 'push stale',
-- sorted; empty where none was queued) and cancel_ms (the earliest
-- cancel_ms of a cancelled one); of the first written push (the earliest
-- written, ties in the seed log's order, seed_sends.n: (t_ms, n, node),
-- the node breaking a tie only where n is NULL, an older run's sends;
-- NULL without one), push_ms (its t_ms), push_wait_ms (its wait in the
-- seed's queue, t_ms - queued_ms) and push_held_ms (its child's hold, the
-- seed_sends view's held_ms: the child's earliest arrivals row of the
-- chunk in the push's peer_incarnation; NULL for none); unwritten (I2
-- broken: a chunk with children none of whose sends to them was written
-- or cancelled; NULL for a chunk with no child, I1's). A send is a push or
-- an answer here: a chunk whose push went stale or was cancelled and whose
-- child was answered keeps I2, where coverage_causes_in's not_written,
-- push-only, counts it.
-- needs: arrivals arrivals.released_ms arrivals.incarnation parents seed_decisions seed_sends
-- else none: k VARCHAR, src VARCHAR, seq BIGINT, stream BIGINT, pub_ms BIGINT, phase VARCHAR, first_ms BIGINT
-- else none: interval_ms DOUBLE, late BOOLEAN, dishonest_children BIGINT, children BIGINT, sends BIGINT
-- else none: written BIGINT, cancelled BIGINT, fates VARCHAR[], cancel_ms BIGINT, push_ms BIGINT
-- else none: push_wait_ms BIGINT, push_held_ms BIGINT, unwritten BOOLEAN
CREATE OR REPLACE MACRO seed_writes_in(runs) AS TABLE
    WITH cv_r AS (SELECT unnest(runs, recursive := true)),
    cv_c AS MATERIALIZED (
        SELECT c.k, c.src, c.seq, c.stream, c.pub_ms, c.phase, c.first_ms, c.interval_ms, c.late,
               c.dishonest_children
        FROM coverage_chunks_in(runs) c JOIN cv_r r USING (k, src)
        WHERE c.judged AND r.parents_rows > 0 AND r.seed_decisions_rows + r.seed_sends_rows > 0),
    cv_kids AS (
        SELECT c.k, c.src, c.seq, s.node FROM cv_c c
        JOIN seed_children_in(runs) s ON s.k = c.k AND s.src = c.src AND s.stream = c.stream
                                      AND s.open_ms <= c.pub_ms AND c.pub_ms < s.close_ms),
    cv_kid_n AS (
        SELECT k, src, seq, count(*) AS children FROM cv_kids GROUP BY ALL),
    cv_sent AS (
        SELECT d.k, d.src, d.seq, d.node, x.n, x.peer_incarnation, x.how, x.fate, x.t_ms, x.queued_ms, x.cancel_ms
        FROM cv_kids d JOIN cv_r r USING (k, src)
        JOIN raw.seed_sends x ON x.k = d.k AND x.src = d.src AND x.node = r.seed_node AND x.peer = d.node
                              AND x.seq = d.seq),
    cv_sent_n AS (
        SELECT k, src, seq, count(*) AS sends, count(*) FILTER (WHERE fate = 'written') AS written,
               count(*) FILTER (WHERE fate = 'cancelled') AS cancelled,
               list_sort(list(DISTINCT how || ' ' || fate)) AS fates,
               min(cancel_ms) FILTER (WHERE fate = 'cancelled') AS cancel_ms,
               arg_min({'t_ms': t_ms, 'wait_ms': t_ms - queued_ms, 'node': node, 'incarnation': peer_incarnation},
                       (t_ms, n, node)) FILTER (WHERE how = 'push' AND fate = 'written') AS p
        FROM cv_sent GROUP BY ALL),
    -- The first written push's delivery: its child's earliest hold of the
    -- chunk in its incarnation then, as the seed_sends view's held_ms.
    cv_push_held AS (
        SELECT s.k, s.src, s.seq, min(x.t_ms) AS held_ms FROM cv_sent_n s
        JOIN arrivals x ON x.k = s.k AND x.src = s.src AND x.node = s.p.node AND x.seq = s.seq
                        AND x.incarnation = s.p.incarnation
        GROUP BY ALL)
    SELECT c.*, coalesce(n.children, 0) AS children, coalesce(s.sends, 0) AS sends,
           coalesce(s.written, 0) AS written, coalesce(s.cancelled, 0) AS cancelled,
           coalesce(s.fates, []::VARCHAR[]) AS fates, s.cancel_ms, s.p.t_ms AS push_ms,
           s.p.wait_ms AS push_wait_ms, h.held_ms AS push_held_ms,
           CASE WHEN n.children > 0 THEN coalesce(s.written, 0) = 0 AND coalesce(s.cancelled, 0) = 0 END
               AS unwritten
    FROM cv_c c LEFT JOIN cv_kid_n n USING (k, src, seq) LEFT JOIN cv_sent_n s USING (k, src, seq)
    LEFT JOIN cv_push_held h USING (k, src, seq);

-- seed_writes_in over the runs `jobs`.
-- needs: arrivals arrivals.released_ms arrivals.incarnation parents seed_decisions seed_sends
CREATE OR REPLACE MACRO seed_writes_of(jobs) AS TABLE
    FROM seed_writes_in((SELECT list(cv_run) FROM coverage_runs_of(jobs) cv_run));

-- I3, the invariant that the seed never declines a request for a stream
-- that has no subscriber, in the runs `runs` (coverage_runs_of's rows):
-- each request the run's seed declined while the stream had none (its
-- seed_decisions of kind 'request', granted false, subscribers 0: the
-- stream's subscribers at the seed before its answer, the dishonest
-- viewers' among them), a row a decision: k, src, t_ms, peer, stream, why
-- (its rule), phase (the run's, verdict_seconds', of its second; @{tail}
-- past the verdict's seconds) and dishonest (the peer is a dishonest
-- viewer: the viewers row of its host, viewers.node, is hostile).
-- needs: seed_decisions
-- else none: k VARCHAR, src VARCHAR, t_ms BIGINT, peer BIGINT, stream BIGINT, why VARCHAR, phase VARCHAR
-- else none: dishonest BOOLEAN
CREATE OR REPLACE MACRO seed_declines_in(runs) AS TABLE
    WITH cv_r AS (SELECT unnest(runs, recursive := true)),
    cv_dishonest AS (
        SELECT DISTINCT v.k, v.src, v.node FROM viewers v SEMI JOIN cv_r USING (k, src) WHERE v.hostile)
    SELECT d.k, d.src, d.t_ms, d.peer, d.stream, d.why, coalesce(v.phase, @{tail}) AS phase,
           h.node IS NOT NULL AS dishonest
    FROM seed_decisions d JOIN cv_r r ON r.k = d.k AND r.src = d.src AND r.seed_node = d.node
    LEFT JOIN cv_dishonest h ON h.k = d.k AND h.src = d.src AND h.node = d.peer
    LEFT JOIN verdict_seconds v ON v.k = d.k AND v.src = d.src AND v.sec = d.t_ms // 1000
    WHERE d.kind = 'request' AND NOT d.granted AND d.subscribers = 0;

-- seed_declines_in over the runs `jobs`.
-- needs: arrivals parents seed_decisions
CREATE OR REPLACE MACRO seed_declines_of(jobs) AS TABLE
    FROM seed_declines_in((SELECT list(cv_run) FROM coverage_runs_of(jobs) cv_run));

-- Why each late chunk was late, in the runs `runs` (coverage_runs_of's
-- rows): each judged late chunk of a run with parents rows and a seed log
-- (seed_writes_in's; a run whose interval is unknown has none, its chunks'
-- late NULL), a row a chunk: k, src, seq, stream, pub_ms, phase,
-- children and dishonest_children (seed_writes_in's), matches (every cause
-- of the tree below that holds, in its order; ['other'] for none) and
-- cause (the first, matches[1]):
--   uncovered       no seed child of its stream at its publication, nor a
--                   dishonest viewer subscribed to the seed on it
--   defectors_only  no seed child, but a dishonest viewer subscribed
--   not_written     children, but no push of it to them written (its
--                   first written push NULL), whatever was answered:
--                   I2's unwritten (seed_writes_in's) reads every send,
--                   so a chunk answered to a child keeps I2 and counts
--                   here
--   written_late    the first written push to a child waited in the
--                   seed's queue (push_wait_ms) past the run's interval
--   delivered_late  that push was written within the interval, but its
--                   child held it (push_held_ms) later than the interval
--                   after the publication
--   departed        every child departed (an events row of kind
--                   @{kind_depart} or @{kind_crash} naming it, at or after
--                   its subscription opened) by the chunk's due time (its
--                   publication plus the run's interval, when it became
--                   late) and before its first hold of the chunk, or
--                   without one: a child there at the due time without
--                   the chunk wasn't kept from it by leaving
-- and of an uncovered chunk (NULL for the others): last_end (the reason
-- the stream's last subscription to the seed, of any node, a dishonest
-- viewer's too, ended at or before its publication,
-- seed_subscriptions_in's, the least node's of those ending at one ms;
-- NULL for a stream that had none), seed_end and seed_why (the seed log's
-- removal of that subscriber within that subscription, after its open and
-- by its end: the latest of its `closed` rows of the stream and its
-- `holder_left` and `barred` rows, of those at one ms closed, then
-- holder_left, then barred, its kind and why; NULL for none) and declined
-- (the seed declined a request for the stream since that end, or since
-- the run's start, by its publication: an I3 decline, seed_declines_in's,
-- of a peer no dishonest viewer);
-- fates (seed_writes_in's) and held_at_cancel (for a chunk with a
-- cancelled send to a child: a node but the seed and the dishonest
-- viewers held it by the earliest cancel_ms, its first_ms); and of its
-- first written push (NULL without one) push_ms, push_wait_ms,
-- delivery_ms (push_held_ms - push_ms) and, over the seed's sends
-- written in the second before push_ms (raw.seed_sends: the sends as
-- written, to every peer), answer_bytes and push_bytes (their bytes,
-- answers' and pushes') and pushes (the written pushes).
-- needs: arrivals arrivals.released_ms arrivals.incarnation parents seed_decisions seed_sends events
-- else none: k VARCHAR, src VARCHAR, seq BIGINT, stream BIGINT, pub_ms BIGINT, phase VARCHAR, children BIGINT
-- else none: dishonest_children BIGINT, matches VARCHAR[], cause VARCHAR, last_end VARCHAR, seed_end VARCHAR
-- else none: seed_why VARCHAR, declined BOOLEAN, fates VARCHAR[], held_at_cancel BOOLEAN, push_ms BIGINT
-- else none: push_wait_ms BIGINT, delivery_ms BIGINT, answer_bytes BIGINT, push_bytes BIGINT, pushes BIGINT
CREATE OR REPLACE MACRO coverage_causes_in(runs) AS TABLE
    WITH cv_r AS (SELECT unnest(runs, recursive := true)),
    cv_w AS MATERIALIZED (
        FROM seed_writes_in(runs) WHERE late),
    -- A stream's subscription ends at one ms: the least node's.
    cv_ends AS (
        SELECT k, src, stream, close_ms, arg_min({'node': node, 'open_ms': open_ms, 'reason': end_reason}, node) AS e
        FROM seed_subscriptions_in(runs) WHERE end_reason IS NOT NULL GROUP BY ALL),
    cv_bare AS (
        SELECT w.k, w.src, w.seq, w.stream, w.pub_ms, e.close_ms, e.e
        FROM (FROM cv_w WHERE children = 0 AND dishonest_children = 0) w
        ASOF LEFT JOIN cv_ends e ON e.k = w.k AND e.src = w.src AND e.stream = w.stream AND w.pub_ms >= e.close_ms),
    cv_removed AS (
        SELECT b.k, b.src, b.seq,
               arg_max({'kind': d.kind, 'why': d.why},
                       (d.t_ms, CASE d.kind WHEN 'closed' THEN 2 WHEN 'holder_left' THEN 1 ELSE 0 END,
                        coalesce(d.why, ''))) AS d
        FROM cv_bare b JOIN cv_r r USING (k, src)
        JOIN seed_decisions d ON d.k = b.k AND d.src = b.src AND d.node = r.seed_node AND d.peer = b.e.node
                              AND d.t_ms > b.e.open_ms AND d.t_ms <= b.close_ms
                              AND (d.kind = 'closed' AND d.stream = b.stream OR d.kind IN ('holder_left', 'barred'))
        GROUP BY ALL),
    cv_declined AS (
        SELECT DISTINCT b.k, b.src, b.seq FROM cv_bare b
        JOIN seed_declines_in(runs) d ON d.k = b.k AND d.src = b.src AND d.stream = b.stream AND NOT d.dishonest
                                      AND (b.close_ms IS NULL OR d.t_ms >= b.close_ms) AND d.t_ms <= b.pub_ms),
    cv_kids AS (
        SELECT w.k, w.src, w.seq, s.node, s.open_ms, w.pub_ms + w.interval_ms AS due_ms FROM cv_w w
        JOIN seed_children_in(runs) s ON s.k = w.k AND s.src = w.src AND s.stream = w.stream
                                      AND s.open_ms <= w.pub_ms AND w.pub_ms < s.close_ms),
    cv_kid_holds AS (
        SELECT x.k, x.src, x.node, x.seq, min(x.t_ms) AS t_ms FROM arrivals x JOIN cv_kids USING (k, src, node, seq)
        GROUP BY ALL),
    cv_left AS (
        SELECT d.k, d.src, d.seq, d.node, count(e.t_ms) > 0 AS gone
        FROM cv_kids d LEFT JOIN cv_kid_holds h USING (k, src, node, seq)
        LEFT JOIN events e ON e.k = d.k AND e.src = d.src AND e.node = d.node
                           AND e.kind IN (@{kind_depart}, @{kind_crash}) AND e.t_ms >= d.open_ms
                           AND e.t_ms <= d.due_ms AND (h.t_ms IS NULL OR e.t_ms < h.t_ms)
        GROUP BY ALL),
    cv_departed AS (
        SELECT k, src, seq, bool_and(gone) AS departed FROM cv_left GROUP BY ALL),
    cv_load AS (
        SELECT w.k, w.src, w.seq, sum(x.bytes) FILTER (WHERE x.how = 'answer')::BIGINT AS answer_bytes,
               sum(x.bytes) FILTER (WHERE x.how = 'push')::BIGINT AS push_bytes,
               count(*) FILTER (WHERE x.how = 'push') AS pushes
        FROM cv_w w JOIN cv_r r USING (k, src)
        JOIN raw.seed_sends x ON x.k = w.k AND x.src = w.src AND x.node = r.seed_node AND x.fate = 'written'
                              AND x.t_ms >= w.push_ms - 1000 AND x.t_ms < w.push_ms
        GROUP BY ALL),
    cv_m AS (
        SELECT w.k, w.src, w.seq, list_filter([
                   CASE WHEN w.children = 0 AND w.dishonest_children = 0 THEN 'uncovered' END,
                   CASE WHEN w.children = 0 AND w.dishonest_children > 0 THEN 'defectors_only' END,
                   CASE WHEN w.children > 0 AND w.push_ms IS NULL THEN 'not_written' END,
                   CASE WHEN w.children > 0 AND w.push_wait_ms > w.interval_ms THEN 'written_late' END,
                   CASE WHEN w.children > 0 AND w.push_wait_ms <= w.interval_ms
                             AND w.push_held_ms > w.pub_ms + w.interval_ms THEN 'delivered_late' END,
                   CASE WHEN w.children > 0 AND p.departed THEN 'departed' END], x -> x IS NOT NULL) AS m
        FROM cv_w w LEFT JOIN cv_departed p USING (k, src, seq))
    SELECT w.k, w.src, w.seq, w.stream, w.pub_ms, w.phase, w.children, w.dishonest_children,
           CASE WHEN len(m.m) > 0 THEN m.m ELSE ['other'] END AS matches,
           CASE WHEN len(m.m) > 0 THEN m.m[1] ELSE 'other' END AS cause,
           b.e.reason AS last_end, rm.d.kind AS seed_end, rm.d.why AS seed_why,
           CASE WHEN b.seq IS NOT NULL THEN dc.seq IS NOT NULL END AS declined, w.fates,
           CASE WHEN w.cancel_ms IS NOT NULL THEN coalesce(w.first_ms <= w.cancel_ms, false) END AS held_at_cancel,
           w.push_ms, w.push_wait_ms, w.push_held_ms - w.push_ms AS delivery_ms,
           CASE WHEN w.push_ms IS NOT NULL THEN coalesce(l.answer_bytes, 0) END AS answer_bytes,
           CASE WHEN w.push_ms IS NOT NULL THEN coalesce(l.push_bytes, 0) END AS push_bytes,
           CASE WHEN w.push_ms IS NOT NULL THEN coalesce(l.pushes, 0) END AS pushes
    FROM cv_w w JOIN cv_m m USING (k, src, seq) LEFT JOIN cv_bare b USING (k, src, seq)
    LEFT JOIN cv_removed rm USING (k, src, seq) LEFT JOIN cv_declined dc USING (k, src, seq)
    LEFT JOIN cv_load l USING (k, src, seq);

-- coverage_causes_in over the runs `jobs`.
-- needs: arrivals arrivals.released_ms arrivals.incarnation parents seed_decisions seed_sends events
CREATE OR REPLACE MACRO coverage_causes_of(jobs) AS TABLE
    FROM coverage_causes_in((SELECT list(cv_run) FROM coverage_runs_of(jobs) cv_run));

-- The bytes an access link (`spec`, run.sh's class: strims-sim's link.rs)
-- charges a packet past its IP bytes: tbf's and trace's an Ethernet header
-- (14), fiber's 18; none without a spec (a sim's uplink charging IP bytes
-- alone); NULL for cable (DOCSIS's 64-byte floor) and dsl (ATM's cells,
-- PTM's code), which charge no fixed overhead a packet.
-- `dflt` is the class a run without a spec has: run.sh's tbf for a testbed
-- run (twin_runs_of passes it), none for a sim's.
CREATE OR REPLACE MACRO link_overhead(spec, dflt := '') AS
    CASE split_part(coalesce(spec, dflt), ',', 1) WHEN '' THEN 0 WHEN 'tbf' THEN 14 WHEN 'trace' THEN 14
                                                  WHEN 'fiber' THEN 18 END;

-- The viewers' link_overhead of a run's knobs (`env`): their one class's
-- (STRIMS_SIM_CAL_VIEWER_LINK, else `dflt`), or STRIMS_SIM_CAL_LINKS'
-- where those give one overhead, else NULL.
CREATE OR REPLACE MACRO viewers_link_overhead(env, dflt := '') AS
    CASE WHEN env['STRIMS_SIM_CAL_LINKS'] IS NULL THEN link_overhead(env['STRIMS_SIM_CAL_VIEWER_LINK'], dflt := dflt)
         WHEN len(list_distinct(list_transform(string_split(trim(env['STRIMS_SIM_CAL_LINKS']), ' '),
                                               lambda x: link_overhead(split_part(x, ':', 2))))) = 1
         THEN link_overhead(split_part(string_split(trim(env['STRIMS_SIM_CAL_LINKS']), ' ')[1], ':', 2)) END;

-- twin_runs_of's count of the seed's meter samples of each run of the
-- runs `jobs` that record its runner's channel bytes (meter_samples'
-- channel_bytes, a testbed node's lines' field of that name), a row a run
-- with the seed's samples: k, src, samples, counted. A catalog whose meter
-- samples hold none (no run indexed records them) has no rows of it,
-- rather than a macro that fails: its runs count none.
-- needs: meter_samples.channel_bytes
-- else none: k VARCHAR, src VARCHAR, samples BIGINT, counted BIGINT
CREATE OR REPLACE MACRO channel_counted_of(jobs) AS TABLE
    SELECT m.k, m.src, count(*) AS samples, count(m.channel_bytes) AS counted FROM meter_samples m
    SEMI JOIN (SELECT DISTINCT b.k, b.src FROM (SELECT unnest(jobs, recursive := true)) u JOIN jobs b ON b.k = u.k)
        USING (k, src)
    WHERE m.role = 'seed'
    GROUP BY ALL;

-- twin_runs_of's window over each run of the runs `jobs`, in seconds of
-- stream: [lo_s, hi_s), its run's own stream's end where hi_s is below 0
-- (the default): the stream's length its job's knobs give
-- (STRIMS_SIM_CAL_SECS, calibration_star's 180 s where they lack it).
-- A run records seconds past its stream (a twin to its SECS + 10, a
-- testbed run to about SECS + 5), where its meter has nothing to measure
-- and its viewers' lag is carried 1000 ms a second, so a window to the
-- run's end scores its tail. k, src, lo, hi.
-- needs: jobs.env
CREATE OR REPLACE MACRO twin_window_of(jobs, lo_s := 10, hi_s := -1) AS TABLE
    SELECT b.k, b.src, lo_s::DOUBLE AS lo,
           CASE WHEN hi_s >= 0 THEN hi_s
                ELSE coalesce(TRY_CAST(any_value(b.env['STRIMS_SIM_CAL_SECS']) AS DOUBLE), 180) END::DOUBLE AS hi
    FROM (SELECT unnest(jobs, recursive := true)) u JOIN jobs b ON b.k = u.k
    GROUP BY b.k, b.src;

-- The jobs of a side (`side`: a list of structs that hold a job's `k`,
-- as testbed_side gives them; a literal [] too), their k, src and the
-- window twin_window_of gives them over [lo_s, hi_s) s of each stream;
-- a side of no runs fails, naming `who`, as does a NULL one (a subquery's
-- list of no rows: a src that names none).
-- needs: jobs.env
CREATE OR REPLACE MACRO side_window_of(side, who, lo_s := 10, hi_s := -1) AS TABLE
    FROM twin_window_of(CASE WHEN side IS NULL OR len(side) = 0 THEN error(who || ': a side of no runs')
                             ELSE from_json(to_json(side), '[{"k": "VARCHAR"}]') END,
                        lo_s := lo_s, hi_s := hi_s);

-- The testbed and its twin (simlab.testbed): each run of the jobs `jobs`
-- (a side: structs of a job's `k`, its `cell` and `seed`) over the stream's
-- seconds [lo_s, hi_s) (twin_window_of's: by default from 10 s, past the
-- startup's first seconds, to the end of each run's own stream, its
-- SECS), one row a measure, the same SQL over a testbed
-- run's tables and a sim run's: k, src, sim, cell, seed, measure, value,
-- basis (what a measure's definition took as given, NULL for nothing).
-- A starved run (no viewer read a frame: a testbed run, a collapsed twin)
-- is a result too, its lag measures carried across seconds without reads;
-- a measure a run's tables lack is left out. Bytes are in one of two
-- units, each side's from what it records: IP bytes (each packet's IP
-- length: a testbed capture's; a sim's link charge less its access link
-- class's overhead a packet, link_overhead) and link bytes (what the
-- access link charged: a sim's; a testbed capture's IP bytes and its
-- class's overhead a packet; a twin's acknowledgements, pure ACKs and
-- SACKs, are its link's charge too, as its data). Score a testbed run
-- against twins built from the tree that ingested it: these units are
-- the code's, and the lake can't tell a twin's binary's from its rows. A
-- run without a link spec has run.sh's tbf on the testbed and none in a
-- sim. A class whose charge isn't a fixed overhead a packet (cable's
-- floor, dsl's cells) leaves the side that would convert unmeasured. A
-- data channel's SACKs, which a testbed capture can't tell from its data
-- inside DTLS,
-- count in the uplink's bytes, packets and small packets on both sides.
-- The measures:
--   over_target_s       seconds in which an honest viewer lags past
--                       @{delay_target_ms} ms (viewer_lag_of's lag,
--                       carried across a second without reads)
--   lag_p99_ms          the p99 of the honest viewers' lag over their
--                       seconds (the same lag)
--   seed_upload         the seed's uplink IP bytes (bins' seed_up_bytes
--                       and its SACKs; TCP's pure ACKs apart) over its
--                       uplink's rate (its uplink_rate levels) times the
--                       window's bins that measure them (a testbed run's
--                       capture that stopped early leaves the rest
--                       unmeasured; each per-second rate below takes the
--                       bins that measure it alike)
--   seed_charged        its link bytes, its pure ACKs' too, over the same
--   seed_busy_permille  the seed meter's busy share (seconds' busy)
--   seed_copies         an adaptive seed's copies (seconds' copies)
--   seed_pushes_s, seed_answers_s
--                       the seed's chunks pushed, and sent otherwise, a
--                       second
--   viewer_hits_s, viewer_misses_s, viewer_pruned_s, viewer_switched_s,
--   viewer_shed_s       the honest viewers' pushes in time, deadlines
--                       released to pull, parents pruned, replaced and
--                       lost to a shed, a second (summed)
--   meter_p10, meter_p50, meter_p90
--                       the seed's meter samples' capacity over what it
--                       could upload then (meter_samples: avail_bps), as
--                       the row's meter_seed_p* takes them: the truth
--                       min(L x S_c, A x S_c x S_t) of the sim's
--                       report::upload_truth on both sides, a testbed
--                       run's from its capture and its nodes' channel
--                       bytes; one whose node lines don't record them
--                       (meter_samples' channel_bytes empty) takes S_c =
--                       1, and `basis` says so
--   truth_bps           that truth itself, in channel bytes a second: the
--                       mean over the seed's meter samples in the window
--                       that have one (avail_bps), an outage's 0 among
--                       them: as many as the seed took there, so a seed
--                       whose first viewer arrives past the window's start
--                       (a twin's trickle) averages fewer than its
--                       seconds; a testbed run's whose node lines don't
--                       record its channel bytes reads high by 1 / S_c,
--                       and `basis` says so
--   seed_drops_s        packets the seed's uplink queue dropped a second
--   seed_pps            packets the seed's uplink carried a second, pure
--                       ACKs in
--   seed_ack_share      of those, the pure ACKs' share
--   seed_small_share    of the others, the small ones' (<= 256 bytes)
--   viewer_up_bps       the viewers' uplink IP bytes a second (summed; a
--                       mix of viewer classes of two overheads leaves the
--                       sim's unmeasured)
--   competitor_share    over the seconds a competing upload ran (its
--                       competing_start to its competing_stop), the mean
--                       share of the seed's uplink rate it took (1 -
--                       seconds' avail over the rate): its IP bytes, which
--                       both sides count it in
--   competitor_charged  the same in link bytes: its class's overhead a
--                       packet more, at full packets (full_packet bytes)
--   seed_wire_per_written
--                       the seed's uplink IP bytes, pure ACKs and SACKs
--                       in, over the bytes its driver wrote (node_bins:
--                       data_bytes and ovh), over the bins its capture
--                       measured
-- and over the seed's meter samples (meter_samples, every one):
--   seed_rate_bps       its meter's rate, mean
--   seed_children, seed_budget, seed_copies_p50, seed_latest_floor_p50_ms
--                       its subscriptions served, an adaptive seed's budget,
--                       copies and the latest floor its budget check read,
--                       medians: each steps with joins and changes, and
--                       its median is the level most of the window holds,
--                       where a mean pools the ramp to it. The budget's
--                       median is over the samples with a measured
--                       budget: an unmeasured one is empty, or 0, which no
--                       measured budget is (it is a slot a stream at
--                       least). A seed takes meter samples from its first
--                       viewer's arrival on both sides (a twin's from the
--                       stats tick after it, a testbed node's from its
--                       line after it) and measures its budget about 3 s
--                       on, so a seed whose first viewer arrives past
--                       about 6 s has unmeasured samples in the window
--                       from 10 s; a twin's viewers arrive as its knobs
--                       draw them (a trickle by its seed), a testbed
--                       run's as its JOINS give them
--   seed_queue_delay_p50_ms, seed_queue_delay_p90_ms,
--   seed_busy_p50_permille, seed_busy_p90_permille
--                       its meter's queueing delay and busy share
--   seed_latest_under_10ms_share
--                       the share of samples whose links' latest round
--                       trips stand under 10 ms above their bases
--   seed_growth_share   the share of samples (with a rate) whose capacity
--                       reads growth_x (3.5) times its rate or more: of the
--                       busy time's meter's, whose growth bounds it (with
--                       STRIMS_SIM_EXP=uplink-meter the seed's is another's)
--   seed_stream_requests_s
--                       STREAM_REQUESTs it answered a second (its meter's
--                       requests_in: subscriptions asked, not chunks)
-- and from bins and peer_samples:
--   seed_up_queue_p50_ms, seed_up_queue_p90_ms
--                       its uplink queue's wait at the bins' edges (a
--                       testbed run's tbf backlog over its nominal rate)
--   seed_rtt_p50_ms, seed_cto_p50_ms, viewer_seed_rtt_p50_ms,
--   viewer_rtt_p50_ms, viewer_cto_p50_ms
--                       the request windows' round trips and timeouts: the
--                       seed's channels', the viewers' to the seed, and the
--                       viewers' among themselves, over the samples with a
--                       round trip (rtt_ms above 0, which also drops a mean
--                       round trip under a ms, as_millis() truncating it to
--                       0; no testbed cell has one, and peer_samples keeps
--                       no µs round trip)
--   viewer_requests_s   the viewers' REQUESTs out a second (summed)
--   seed_requests_in_s  the REQUESTs the seed's peers sent it a second
--                       (summed over its channels' requests_in)
-- needs: seconds bins bins.seed_up_queue_ms node_bins meter_samples peer_samples viewer_seconds viewers events
-- needs: meter_samples.rate_bps meter_samples.busy_permille meter_samples.queue_delay_ms
-- needs: meter_samples.path_latest_ms meter_samples.children meter_samples.requests_in meter_samples.budget
-- needs: meter_samples.copies meter_samples.latest_floor_ms
CREATE OR REPLACE MACRO twin_runs_of(jobs, lo_s := 10, hi_s := -1, full_packet := 1500,
                                     growth_x := 3.5) AS TABLE
    WITH w AS (FROM twin_window_of(jobs, lo_s := lo_s, hi_s := hi_s)),
    j AS (
        SELECT DISTINCT u.cell, u.seed::BIGINT AS seed, b.k, b.src, b.sim, b.bin_ms,
               link_overhead(b.env['STRIMS_SIM_CAL_SEED_LINK'], dflt := CASE WHEN b.sim = 'testbed' THEN 'tbf' ELSE '' END)
                   AS seed_ovh,
               viewers_link_overhead(b.env, dflt := CASE WHEN b.sim = 'testbed' THEN 'tbf' ELSE '' END) AS viewer_ovh
        FROM (SELECT unnest(jobs, recursive := true)) u JOIN jobs b ON b.k = u.k),
    lag AS (
        SELECT l.k, l.src, l.sec, max(l.lag_ms) AS lag_ms
        FROM viewer_lag_of(jobs) l JOIN w USING (k, src) WHERE l.sec >= w.lo AND l.sec < w.hi GROUP BY ALL),
    lags AS (
        SELECT k, src, count(*) FILTER (WHERE lag_ms > @{delay_target_ms}) AS over_target_s FROM lag GROUP BY ALL),
    p99 AS (
        SELECT l.k, l.src, sketch_quantile(l.lag_ms, 99) AS lag_p99_ms
        FROM viewer_lag_of(jobs) l JOIN w USING (k, src) WHERE l.sec >= w.lo AND l.sec < w.hi GROUP BY ALL),
    sec AS (
        SELECT s.k, s.src, count(*) AS n, avg(s.busy) AS seed_busy_permille, avg(s.copies) AS seed_copies,
               avg(s.pushed) AS seed_pushes_s, avg(s.sent - s.pushed) AS seed_answers_s,
               avg(s.hits) AS viewer_hits_s, avg(s.misses) AS viewer_misses_s, avg(s.pruned) AS viewer_pruned_s
        FROM seconds s JOIN w USING (k, src) WHERE s.sec >= w.lo AND s.sec < w.hi GROUP BY ALL),
    rate AS (
        SELECT e.k, e.src, e.t_us, e.value AS rate
        FROM events e SEMI JOIN j USING (k, src) WHERE e.kind = 'uplink_rate' AND e.node = 0),
    bin AS (
        SELECT b.k, b.src, r.rate, b.seed_up_bytes + coalesce(b.seed_up_sack_bytes, 0) AS seed_up_bytes,
               b.seed_up_packets + coalesce(b.seed_up_sack_packets, 0) AS seed_up_packets,
               b.seed_small_packets + coalesce(b.seed_up_sack_packets, 0) AS seed_small_packets,
               b.seed_up_ack_packets, b.seed_up_ack_bytes, b.seed_drops,
               b.viewer_up_bytes + coalesce(b.viewer_up_sack_bytes, 0) AS viewer_up_bytes,
               b.viewer_up_packets + coalesce(b.viewer_up_sack_packets, 0) AS viewer_up_packets, b.viewer_switched,
               b.viewer_shed, j.bin_ms, j.sim, j.seed_ovh, j.viewer_ovh
        FROM bins b JOIN j USING (k, src) JOIN w USING (k, src)
        ASOF LEFT JOIN rate r ON r.k = b.k AND r.src = b.src AND b.t_ms * 1000 >= r.t_us
        WHERE b.t_ms >= w.lo * 1000 AND b.t_ms < w.hi * 1000),
    -- Each side's bytes in IP bytes and link bytes (see the docs): a
    -- testbed's recorded IP, a sim's link (its acknowledgements' too).
    units AS (
        SELECT *,
               CASE WHEN sim = 'testbed' THEN seed_up_bytes ELSE seed_up_bytes - seed_ovh * seed_up_packets END
                   AS seed_ip,
               CASE WHEN sim = 'testbed'
                    THEN seed_up_bytes + seed_up_ack_bytes + seed_ovh * (seed_up_packets + seed_up_ack_packets)
                    ELSE seed_up_bytes + seed_up_ack_bytes END AS seed_link,
               CASE WHEN sim = 'testbed' THEN viewer_up_bytes ELSE viewer_up_bytes - viewer_ovh * viewer_up_packets END
                   AS viewer_ip
        FROM bin),
    -- Each rate is over the bins that measure what it counts: a testbed
    -- run's capture or tc sampler that stopped early leaves its bins past
    -- the stop unmeasured (NULL), which count in neither its bytes nor its
    -- time. The viewers' switched and shed are their nodes' own counters,
    -- which every bin measures.
    wire AS (
        SELECT k, src, count(*) * any_value(bin_ms) / 1000.0 AS secs,
               sum(seed_ip) / (sum(rate * bin_ms) FILTER (WHERE seed_ip IS NOT NULL) / 1000.0) AS seed_upload,
               sum(seed_link) / (sum(rate * bin_ms) FILTER (WHERE seed_link IS NOT NULL) / 1000.0) AS seed_charged,
               sum(seed_drops) / (count(seed_drops) * any_value(bin_ms) / 1000.0) AS seed_drops_s,
               sum(seed_up_packets + seed_up_ack_packets)
                   / (count(seed_up_packets + seed_up_ack_packets) * any_value(bin_ms) / 1000.0) AS seed_pps,
               sum(seed_up_ack_packets) / nullif(sum(seed_up_packets) + sum(seed_up_ack_packets), 0) AS seed_ack_share,
               sum(seed_small_packets) / nullif(sum(seed_up_packets), 0) AS seed_small_share,
               sum(viewer_ip) / (count(viewer_ip) * any_value(bin_ms) / 1000.0) AS viewer_up_bps,
               sum(viewer_switched) / (count(viewer_switched) * any_value(bin_ms) / 1000.0) AS viewer_switched_s,
               sum(viewer_shed) / (count(viewer_shed) * any_value(bin_ms) / 1000.0) AS viewer_shed_s
        FROM units GROUP BY ALL),
    -- The meter's truth, what the seed could upload at each sample: its
    -- meter_samples' avail_bps (Report::upload_cap_at's, on both sides),
    -- truth(t) = min(L x S_c, A x S_c x S_t) in channel bytes a second:
    -- A what its link carries for it over (t - 1 s, t] less its
    -- competitor's link charge, L its QoS limit, S_t its transports' share
    -- of its link over its near-saturated windows, S_c its runner's
    -- channel bytes over vnic's. A testbed run's A and S_t come from its
    -- tc rates, steps and capture (a data channel's S_t from its
    -- datagrams' lengths under its stack's fixed headers over their charge,
    -- SACKs alone and dropped datagrams apart), and its S_c from its nodes'
    -- lines
    -- (channel_bytes, bytes_written: strims-sim's testbed::gate). A run whose
    -- node lines don't record its channel bytes (channel_bytes empty)
    -- takes S_c as 1, so its truth reads high, by 1 / S_c, and its
    -- readings over it (capacity over truth) read low: `basis` says so.
    truth AS (
        SELECT m.k, m.src, m.t_ms, m.capacity_bps, m.avail_bps AS truth_bps
        FROM meter_samples m JOIN w USING (k, src)
        WHERE m.role = 'seed' AND m.t_ms >= w.lo * 1000 AND m.t_ms < w.hi * 1000),
    meter AS (
        SELECT k, src, sketch_quantiles(capacity_bps / truth_bps, [10, 50, 90]) AS q
        FROM truth WHERE capacity_bps > 0 AND truth_bps > 0 GROUP BY ALL),
    tr AS (SELECT k, src, avg(truth_bps) AS truth_bps FROM truth GROUP BY ALL),
    -- The runs whose seed's every sample records its channel bytes.
    counted AS (SELECT k, src, true AS all_counted FROM channel_counted_of(jobs) WHERE counted = samples),
    competing AS (
        SELECT e.k, e.src, e.t_us AS start_us,
               lead(e.t_us) OVER (PARTITION BY e.k, e.src ORDER BY e.t_us, e.kind) AS stop_us, e.kind
        FROM events e SEMI JOIN j USING (k, src)
        WHERE e.node = 0 AND e.kind IN ('competing_start', 'competing_stop')),
    comp AS (
        SELECT s.k, s.src, compensated_sum(list(1 - s.avail / r.rate ORDER BY s.sec, s.avail)) / count(*)
                   AS competitor_share,
               compensated_sum(list(1 - s.avail / r.rate ORDER BY s.sec, s.avail)) / count(*)
                   * (full_packet + any_value(j.seed_ovh)) / full_packet AS competitor_charged
        FROM seconds s JOIN j USING (k, src) JOIN w USING (k, src)
        JOIN competing c ON c.k = s.k AND c.src = s.src AND c.kind = 'competing_start'
         AND (s.sec + 0.5) * 1e6 >= c.start_us AND (s.sec + 0.5) * 1e6 < c.stop_us
        ASOF JOIN rate r ON r.k = s.k AND r.src = s.src AND (s.sec + 0.5) * 1e6 >= r.t_us
        WHERE s.sec >= w.lo AND s.sec < w.hi AND s.avail >= 0
        GROUP BY ALL),
    -- The seed's wire bytes over what its driver wrote, over the bins its
    -- capture measured (its driver's counters measure every bin).
    nb AS (
        SELECT k, src, sum(wire) / nullif(sum(written) FILTER (WHERE wire IS NOT NULL), 0) AS seed_wire_per_written
        FROM (SELECT n.k, n.src,
                     n.up_bytes + coalesce(n.up_sack_bytes, 0) + n.up_ack_bytes
                         - CASE WHEN j.sim = 'testbed' THEN 0
                                ELSE j.seed_ovh * (n.up_packets + coalesce(n.up_sack_packets, 0) + n.up_ack_packets)
                           END AS wire,
                     n.data_bytes + n.ovh AS written
              FROM node_bins n JOIN j USING (k, src) JOIN w USING (k, src)
              WHERE n.node = 0 AND n.t_ms >= w.lo * 1000 AND n.t_ms < w.hi * 1000)
        GROUP BY ALL),
    ms AS (
        SELECT m.k, m.src, avg(m.rate_bps) AS seed_rate_bps, sketch_quantile(m.children, 50) AS seed_children,
               sketch_quantile(nullif(m.budget, 0), 50) AS seed_budget, sketch_quantile(m.copies, 50) AS seed_copies_p50,
               sketch_quantile(m.queue_delay_ms, 50) AS seed_queue_delay_p50_ms,
               sketch_quantile(m.queue_delay_ms, 90) AS seed_queue_delay_p90_ms,
               sketch_quantile(m.busy_permille, 50) AS seed_busy_p50_permille,
               sketch_quantile(m.busy_permille, 90) AS seed_busy_p90_permille,
               sketch_quantile(m.latest_floor_ms, 50) AS seed_latest_floor_p50_ms,
               avg((m.path_latest_ms < 10)::INT) AS seed_latest_under_10ms_share,
               avg(CASE WHEN m.rate_bps > 0 THEN (m.capacity_bps >= growth_x * m.rate_bps)::INT END)
                   AS seed_growth_share,
               (max(m.requests_in) - min(m.requests_in)) / nullif((max(m.t_ms) - min(m.t_ms)) / 1000.0, 0)
                   AS seed_stream_requests_s
        FROM meter_samples m JOIN w USING (k, src)
        WHERE m.role = 'seed' AND m.t_ms >= w.lo * 1000 AND m.t_ms < w.hi * 1000 GROUP BY ALL),
    q AS (
        SELECT b.k, b.src, sketch_quantile(b.seed_up_queue_ms, 50) AS seed_up_queue_p50_ms,
               sketch_quantile(b.seed_up_queue_ms, 90) AS seed_up_queue_p90_ms
        FROM bins b JOIN w USING (k, src) WHERE b.t_ms >= w.lo * 1000 AND b.t_ms < w.hi * 1000 GROUP BY ALL),
    ps AS (
        SELECT p.k, p.src,
               sketch_quantile(CASE WHEN p.node = 0 THEN p.rtt_ms END, 50) AS seed_rtt_p50_ms,
               sketch_quantile(CASE WHEN p.node = 0 THEN p.cto_ms END, 50) AS seed_cto_p50_ms,
               sketch_quantile(CASE WHEN p.node <> 0 AND p.peer = 0 THEN p.rtt_ms END, 50) AS viewer_seed_rtt_p50_ms,
               sketch_quantile(CASE WHEN p.node <> 0 AND p.peer <> 0 THEN p.rtt_ms END, 50) AS viewer_rtt_p50_ms,
               sketch_quantile(CASE WHEN p.node <> 0 AND p.peer <> 0 THEN p.cto_ms END, 50) AS viewer_cto_p50_ms
        FROM peer_samples p JOIN w USING (k, src)
        WHERE p.t_ms >= w.lo * 1000 AND p.t_ms < w.hi * 1000 AND p.rtt_ms > 0 GROUP BY ALL),
    pr0 AS (
        SELECT p.k, p.src, p.node, p.peer, max(p.requests_out) - min(p.requests_out) AS n,
               max(p.requests_in) - min(p.requests_in) AS n_in
        FROM peer_samples p JOIN w USING (k, src)
        WHERE p.t_ms >= w.lo * 1000 AND p.t_ms < w.hi * 1000 GROUP BY ALL),
    pspan AS (
        SELECT p.k, p.src, (max(p.t_ms) - min(p.t_ms)) / 1000.0 AS span
        FROM peer_samples p JOIN w USING (k, src)
        WHERE p.t_ms >= w.lo * 1000 AND p.t_ms < w.hi * 1000 GROUP BY ALL),
    pr AS (
        SELECT k, src, sum(n) FILTER (WHERE node <> 0) / nullif(any_value(span), 0) AS viewer_requests_s,
               sum(n_in) FILTER (WHERE node = 0) / nullif(any_value(span), 0) AS seed_requests_in_s
        FROM pr0 JOIN pspan USING (k, src) GROUP BY ALL),
    wide AS (
        SELECT j.k, j.src, j.sim, j.cell, j.seed, lags.over_target_s::DOUBLE AS over_target_s,
               p99.lag_p99_ms::DOUBLE AS lag_p99_ms, sec.* EXCLUDE (k, src, n), wire.* EXCLUDE (k, src, secs),
               meter.q[1] AS meter_p10, meter.q[2] AS meter_p50, meter.q[3] AS meter_p90, tr.truth_bps,
               comp.competitor_share, comp.competitor_charged, nb.seed_wire_per_written,
               ms.* EXCLUDE (k, src), q.* EXCLUDE (k, src), ps.* EXCLUDE (k, src), pr.viewer_requests_s,
               pr.seed_requests_in_s, counted.all_counted IS NULL AS sc_one
        FROM j LEFT JOIN lags USING (k, src) LEFT JOIN p99 USING (k, src) LEFT JOIN sec USING (k, src)
        LEFT JOIN wire USING (k, src) LEFT JOIN meter USING (k, src) LEFT JOIN tr USING (k, src)
        LEFT JOIN comp USING (k, src)
        LEFT JOIN nb USING (k, src) LEFT JOIN ms USING (k, src) LEFT JOIN q USING (k, src)
        LEFT JOIN ps USING (k, src) LEFT JOIN pr USING (k, src) LEFT JOIN counted USING (k, src))
    SELECT k, src, sim, cell, seed, measure, value::DOUBLE AS value,
           CASE WHEN sim = 'testbed' AND (measure LIKE 'meter_p%' OR measure = 'truth_bps') AND sc_one
                THEN 'truth with S_c = 1 (no channel_bytes)' END AS basis
    FROM (UNPIVOT wide ON COLUMNS(* EXCLUDE (k, src, sim, cell, seed, sc_one)) INTO NAME measure VALUE value)
    WHERE value IS NOT NULL;

-- The testbed runs whose source matches the LIKE pattern src_like (a
-- farm run's farm/<run>/%, a local ingest's testbed/<name>), as a side:
-- {cell, seed, k, src}, a run's seed its repeat (a twin's seed pairs with
-- the run of its number). `kind` keeps 'native' or 'browsers' runs
-- (STRIMS_SIM_RTC set), and `arm` one arm's (jobs.stored_arm); 'one', each
-- one's default, takes the runs as they are but fails where they hold two
-- kinds or two arms, which a side mustn't pool; 'any' pools them: two
-- arms' runs at one cell and seed are both the side's, two runs of the
-- cell (each its own k: twin_fit_rows' medians and places take both).
-- Another kind, an arm with no run, and two runs at one cell, arm and seed
-- (which twin_runs_of would pool) fail, as does a src_like that names sim
-- runs and no testbed run (a twin's source: a twin's side is its jobs,
-- `(SELECT list({'cell': stored_cell, 'seed': seed, 'k': k, 'src': src})
-- FROM jobs WHERE src = 'testbed/NAME')`); one that names no run at all
-- gives [], which a macro taking a side refuses.
-- needs: jobs.sim jobs.env jobs.stored_arm
CREATE OR REPLACE MACRO testbed_side(src_like, kind := 'one', arm := 'one') AS (
    WITH r AS (
        SELECT stored_cell, seed, k, src, stored_arm, env['STRIMS_SIM_RTC'] IS NOT NULL AS browsers
        FROM jobs
        WHERE sim = 'testbed' AND src LIKE src_like
          AND (kind IN ('one', 'any') OR browsers = (kind = 'browsers'))
          AND (arm IN ('one', 'any') OR stored_arm = arm))
    SELECT CASE
        WHEN kind NOT IN ('one', 'any', 'native', 'browsers')
            THEN error('testbed_side: kind ' || kind || ' is none of one, any, native and browsers')
        WHEN testbed_runs = 0 AND sim_runs > 0
            THEN error('testbed_side: ' || src_like || ' names ' || sim_runs || ' sim runs and no testbed run; '
                       || 'a twin''s side is its jobs, (SELECT list({''cell'': stored_cell, ''seed'': seed, '
                       || '''k'': k, ''src'': src}) FROM jobs WHERE src LIKE ...)')
        WHEN arm NOT IN ('one', 'any') AND runs = 0
            THEN error('testbed_side: no testbed run of arm ' || arm || ' in ' || src_like)
        WHEN kind = 'one' AND kinds > 1
            THEN error('testbed_side: native and browser runs, name a kind (native, browsers or any)')
        WHEN arm = 'one' AND arms > 1
            THEN error('testbed_side: runs of ' || arms || ' arms, name an arm or any')
        WHEN keys < runs
            THEN error('testbed_side: ' || (runs - keys) || ' runs share a cell, arm and seed with another '
                       || '(two matrices of one knobs, or settings the keying leaves out): narrow src_like')
        ELSE side END
    FROM (SELECT count(DISTINCT browsers) AS kinds, count(DISTINCT stored_arm) AS arms, count(*) AS runs,
                 count(DISTINCT (stored_cell, stored_arm, seed)) AS keys,
                 coalesce(list({'cell': stored_cell, 'seed': seed, 'k': k, 'src': src} ORDER BY stored_cell, seed),
                          []) AS side
          FROM r),
         (SELECT count(*) FILTER (WHERE sim = 'testbed') AS testbed_runs,
                 count(*) FILTER (WHERE sim <> 'testbed') AS sim_runs
          FROM jobs WHERE src LIKE src_like));

-- The hosts whose packets each cell's runs of a side hold (`side`: structs
-- of a run's `cell`, `k` and `src`, as testbed_side gives them), a row a
-- cell whose runs hold any: cell and hosts (the packets table's nodes, in
-- order), whose packets a twin of the cell can log (simlab.testbed's
-- cells_in). A catalog without packets has no rows of it, rather than a
-- macro that fails.
-- needs: packets
-- else none: cell VARCHAR, hosts BIGINT[]
CREATE OR REPLACE MACRO packet_hosts_of(side) AS TABLE
    WITH s AS (SELECT unnest(side, recursive := true))
    SELECT s.cell, list_sort(list(DISTINCT p.node)) AS hosts
    FROM packets p JOIN s ON s.k = p.k AND s.src = p.src
    GROUP BY s.cell;

-- Twin rows against testbed rows (`a_rows` the twin's, `b_rows` the
-- testbed's: lists of {cell, measure, k, value, basis}, a run's measure
-- each, as twin_runs_of gives them): each cell and measure both sides have,
-- a_runs and b_runs, a_median and b_median (each side's median over its
-- runs, quantile_cont's: the mean of the middle two at an even count, as
-- a testbed's two repeats are; a sketch's p50 would take the lower),
-- ratio (b_median / a_median) and b_quantile, where the testbed's runs
-- stand among the twin's seeds: each run's mid-rank quantile among them
-- (the share of seeds below it, half of those it ties), their mean (0.5 a
-- twin centred on the testbed, 0 or 1 one wholly above or below it); and
-- over the cells, a row of cell NULL per measure: cells, corr (Pearson's,
-- of the cells' medians), rank_corr (Spearman's: of their ranks, ties
-- their mean rank), ratio (the geometric mean of the cells' ratios) and
-- b_quantile (the cells' mean). How well the twin follows the testbed
-- across cells is the fidelity a model change is judged by. Its means
-- (of the runs' places, the cells' ratios' logs and b_quantile) are
-- compensated_sum's and its correlations pearson's, of lists in run or
-- cell order, so a reading's bits are the same every time. `caveat`
-- flags a fit whose testbed runs took something as given (their rows'
-- `basis`, twin_runs_of's: a truth that takes its channel share as 1, the
-- truth's own, truth_bps, and a meter reading's over it, meter_p*), saying
-- how many of them did.
CREATE OR REPLACE MACRO twin_fit_rows(a_rows, b_rows) AS TABLE
    WITH a AS (SELECT unnest(a_rows, recursive := true)),
    b AS (SELECT unnest(b_rows, recursive := true)),
    am AS (SELECT cell, measure, count(*) AS runs, quantile_cont(value, 0.5) AS m FROM a GROUP BY ALL),
    bm AS (SELECT cell, measure, count(*) AS runs, quantile_cont(value, 0.5) AS m, count(basis) AS given,
                  string_agg(DISTINCT basis, '; ' ORDER BY basis) AS basis FROM b GROUP BY ALL),
    place AS (
        SELECT b.cell, b.measure, b.k,
               (count(*) FILTER (WHERE a.value < b.value) + 0.5 * count(*) FILTER (WHERE a.value = b.value))
                   / count(*) AS q
        FROM b JOIN a USING (cell, measure) GROUP BY b.cell, b.measure, b.k),
    pq AS (SELECT cell, measure, compensated_sum(list(q ORDER BY k)) / count(*) AS q FROM place GROUP BY ALL),
    c AS (
        SELECT cell, measure, am.runs AS a_runs, bm.runs AS b_runs, am.m AS a_median, bm.m AS b_median,
               CASE WHEN am.m <> 0 THEN bm.m / am.m END AS ratio, pq.q AS b_quantile, bm.given, bm.basis
        FROM am JOIN bm USING (cell, measure) JOIN pq USING (cell, measure)),
    ranked AS (
        SELECT *,
               rank() OVER (PARTITION BY measure ORDER BY a_median)
                   + (count(*) OVER (PARTITION BY measure, a_median) - 1) / 2.0 AS ra,
               rank() OVER (PARTITION BY measure ORDER BY b_median)
                   + (count(*) OVER (PARTITION BY measure, b_median) - 1) / 2.0 AS rb FROM c)
    SELECT * EXCLUDE (given, basis),
           CASE WHEN given > 0 THEN 'the testbed''s ' || basis || ' in ' || given || ' of its ' || b_runs || ' runs' END
               AS caveat
    FROM (
        SELECT cell, measure, a_runs, b_runs, a_median, b_median, ratio, b_quantile, NULL::BIGINT AS cells,
               NULL::DOUBLE AS corr, NULL::DOUBLE AS rank_corr, given, basis
        FROM c
        UNION ALL
        SELECT NULL, measure, sum(a_runs), sum(b_runs), NULL, NULL,
               exp(compensated_sum(list(ln(CASE WHEN ratio > 0 THEN ratio END) ORDER BY cell) FILTER (WHERE ratio > 0))
                   / count(CASE WHEN ratio > 0 THEN ratio END)),
               compensated_sum(list(b_quantile ORDER BY cell) FILTER (WHERE b_quantile IS NOT NULL)) / count(b_quantile),
               count(*),
               pearson(list(a_median ORDER BY cell) FILTER (WHERE a_median IS NOT NULL AND b_median IS NOT NULL),
                       list(b_median ORDER BY cell) FILTER (WHERE a_median IS NOT NULL AND b_median IS NOT NULL)),
               pearson(list(ra ORDER BY cell) FILTER (WHERE ra IS NOT NULL AND rb IS NOT NULL),
                       list(rb ORDER BY cell) FILTER (WHERE ra IS NOT NULL AND rb IS NOT NULL)),
               sum(given), string_agg(DISTINCT basis, '; ' ORDER BY basis)
        FROM ranked GROUP BY measure);

-- twin_fit_rows of a testbed side and its twin's (twin_runs_of over both,
-- `a_jobs` the twin's, `b_jobs` the testbed's), each run over its own
-- window (twin_window_of: by default its stream from 10 s).
-- needs: seconds bins bins.seed_up_queue_ms node_bins meter_samples peer_samples viewer_seconds viewers events
-- needs: meter_samples.rate_bps meter_samples.busy_permille meter_samples.queue_delay_ms
-- needs: meter_samples.path_latest_ms meter_samples.children meter_samples.requests_in meter_samples.budget
-- needs: meter_samples.copies meter_samples.latest_floor_ms
CREATE OR REPLACE MACRO twin_fit_of(a_jobs, b_jobs, lo_s := 10, hi_s := -1, full_packet := 1500,
                                    growth_x := 3.5) AS TABLE
    FROM twin_fit_rows(
        (SELECT coalesce(list({'cell': cell, 'measure': measure, 'k': k, 'value': value, 'basis': basis}),
                         []::STRUCT(cell VARCHAR, measure VARCHAR, k VARCHAR, value DOUBLE, basis VARCHAR)[])
         FROM twin_runs_of(a_jobs, lo_s := lo_s, hi_s := hi_s,
                           full_packet := full_packet, growth_x := growth_x)),
        (SELECT coalesce(list({'cell': cell, 'measure': measure, 'k': k, 'value': value, 'basis': basis}),
                         []::STRUCT(cell VARCHAR, measure VARCHAR, k VARCHAR, value DOUBLE, basis VARCHAR)[])
         FROM twin_runs_of(b_jobs, lo_s := lo_s, hi_s := hi_s,
                           full_packet := full_packet, growth_x := growth_x)));

-- One step of mix32: x (0 to 2^32 - 1) xor its shift right by s, times m,
-- modulo 2^32.
CREATE OR REPLACE MACRO mix32_step(x, s, m) AS xor(x::BIGINT, x::BIGINT >> s) * m % 4294967296;

-- A 32-bit mix of x (0 to 2^32 - 1), the same: a lowbias32-style mix
-- (0x7feb352d, 0x2c1b3c6d), its multipliers below 2^31 so that each
-- product fits a BIGINT. The lambda
-- binds x once: a step names its input twice, so a chain of mixes written
-- out would repeat the innermost 8 times a mix.
CREATE OR REPLACE MACRO mix32(x) AS
    list_transform([x::BIGINT], lambda mx_v: mix32_step(mix32_step(mix32_step(mx_v, 16, 2146121005), 15, 739982445),
                                                        16, 1))[1];

-- mix32 chained over a seed and three keys, each 0 to 2^32 - 1: the lab's
-- draw where a resample or a simulation must read the same every time and
-- on any engine, as DuckDB's hash() doesn't promise and random() can't.
CREATE OR REPLACE MACRO draw32(seed, a, b, c) AS mix32(xor(mix32(xor(mix32(xor(mix32(seed), a)), b)), c));

-- The meter search's resume criterion (crates/PLAN.md) of twin rows against
-- testbed rows, a run's measure each, as twin_runs_of gives them (`a_rows`
-- the twin's: lists of {cell, measure, k, value, pair}; `b_rows` the
-- testbed's: {cell, measure, k, seed, value, basis, arrivals}), with
-- truth_bps, seed_upload, seed_budget and seed_children among them. A
-- testbed run's twins are its cell's twin runs; with `paired`, in a cell
-- that has joins-paired twins (`pair` a testbed seed: twins of that run's
-- own joins), the run's own, and a run there without twins of its own
-- meets none: it is left out of the cell's statistics and counted in
-- tb_runs_unpaired (a fallback to the cell's twins would pool its pairs
-- with the other runs' and outweigh them). A cell's statistic over runs is
-- their median (quantile_cont's, as twin_fit_rows takes it), seed_budget's
-- their mean where budget_stat is 'mean' (the default; 'median' takes it as
-- the rest): a run's budget sits at its floor or near its children's share,
-- and a median falls between the two. A cell's row: grp ('arrivals' where
-- its testbed runs set STRIMS_SIM_ARRIVALS, else 'at once'), stat, tb_runs
-- and twin_runs (each side's runs that met the other's), tb_runs_unpaired,
-- tb_value (the statistic over its testbed runs), twin_value (the statistic
-- over the twin runs that met them, in either mode: unpaired the cell's
-- twins, paired the union of its runs' own), ratio (tb_value /
-- twin_value), in_band (1 for a ratio within 0.80-1.25, else 0) and
-- b_quantile (the runs' mean mid-rank place among their twins, as
-- twin_fit_rows'). A row of cell NULL a measure, for every grp of 'all',
-- 'arrivals' and 'at once' and measure of truth_bps, seed_upload and
-- seed_budget, reads the group's cells (none: cells 0, verdict fail): cells,
-- tb_runs, twin_runs and tb_runs_unpaired (summed), ratio (the geometric
-- mean of their ratios), in_band (the count in band), b_quantile (their
-- mean), corr and rank_corr (Pearson's and
-- Spearman's, of twin_value against tb_value, ties their mean rank; NULL
-- for a group of one cell or of one value, where DuckDB's corr is NaN), and
-- for seed_budget the floor-mode shares: the runs whose budget over their
-- children (at least 1) is below 1.6, floor_tb of floor_tb_runs testbed
-- runs against floor_twin of floor_twin_runs twin runs (summed over the
-- group's cells; on each side the runs whose budget is read, a run
-- without one in neither count), and floor_p, the exact p of the
-- testbed's floor runs stratified by cell (fisher_strata_p of each cell's
-- counts): a cell's floor share is its own, and the sides' runs per cell
-- differ (32 testbed runs in one cell, 8 in another, against 32 twin seeds
-- in each), so the pooled shares weight the cells apart and differ where
-- every cell's agree. It tests the testbed's total floor runs over the
-- group's cells, so cells shifted in opposite directions offset: the
-- arrivals and at-once groups gate apart, but a shift that cancels within
-- one goes unseen.
--
-- seed_budget is compared within each state as well, floor (a run at its
-- floor, as above) and upper (the rest), each run's state its own: viewers'
-- parent switching settles a run into one of the two, so a cell's mean
-- over 8 testbed runs moves by up to about 20 % with how many fell in
-- each, and a ratio of cell means tests that count rather than the budget
-- a state holds. The share of runs in each state is floor_p's to judge;
-- the budget within a state is these columns', for floor_* and upper_*,
-- over the runs whose budget is read (a testbed run without one, and in a
-- cell of joins-paired twins with `paired` its twins, left out): ratio,
-- the geometric mean over the group's cells holding the state on both
-- sides of (the testbed's mean budget in the state / the twin's), each
-- cell weighted by its testbed runs in the state; lo and hi, its 95 %
-- bootstrap interval (2000 resamples, each cell's testbed runs and its
-- twin runs drawn with replacement apart, but in a cell of joins-paired
-- twins with `paired` each drawn testbed run brings its own twins, which
-- are its own joins' and so not the cell's to mix; of the n resamples
-- that hold the state, sorted, the floor(n / 40) + 1st from each end, the
-- 51st and 1950th of 2000; each draw draw32's of a fixed seed, the
-- resample, the cell's md5 and the slot, so a rerun reads the same);
-- cells, tb_pooled and twin_pooled (the cells and each side's runs in the
-- state that ratio pools); share (the group's testbed runs in the state,
-- of those whose budget is read); gates (share at least 20 %: a state
-- that rare is too few runs to judge, and a testbed with it in so few
-- runs barely holds it); and verdict (pass for an interval within
-- 0.90-1.10, fail for one wholly outside, else underpowered; NULL where no
-- cell holds the state on both sides).
--
-- Its bars, NULL where the measure has none: ratio_pass (truth_bps and
-- seed_upload: ratio within 0.90-1.10; seed_budget's ratio is read, not a
-- bar, for the reason above), band_pass (truth_bps and seed_upload: at
-- least 80 % of the cells in band), rank_pass (seed_budget: rank_corr at
-- least 0.8) and floor_pass (seed_budget: floor_p at least 0.05). verdict:
-- for truth_bps and seed_upload pass where both bars pass, else fail; for
-- seed_budget fail where rank_pass or floor_pass fails (NULL fails: a group
-- of one cell has no rank correlation) or a state that gates fails, else
-- underpowered where a state that gates is underpowered or has no verdict
-- (no cell holds it on both sides, which more runs may mend), else pass;
-- pass is verdict = 'pass'. in_band and the bars compare a reading (ratio,
-- rank_corr, floor_p, an interval's bounds) rounded to 9 decimals, so one
-- on a bar passes it where floating point leaves it an ulp short (five
-- cells whose ranks differ by a Σd² of 4 have a Spearman of 0.8, which
-- DuckDB's corr reads 0.7999999999999998); the rows give the readings
-- unrounded.
--
-- place_bins, place_mean, place_ks_p and place_chi2_p, every measure's,
-- read where the group's testbed runs stand among their twins and gate
-- nothing: a ratio can sit in band while the runs bunch at one end of
-- their twins' spread. Each run's place is b_quantile's; place_bins
-- counts the runs in each quarter of 0-1 (1 in the last), place_mean is
-- their mean, and the p values (KS's distance to the null's distribution
-- function and the quarters' χ²) are the shares of 2000 draws of the
-- exchangeable null reading at least as far, one added to each side:
-- under the null the testbed runs that met one set of twins (a cell's
-- runs unpaired, a run alone with its own) stand at a uniformly drawn set
-- of places among them, so a run of n twins is on the grid 0, 1/n, ..., 1,
-- and each draw is draw32's, the same in every group and measure a block
-- of runs is in.
--
-- Its means (of the runs, the cells' ratios' logs, the states' weighted
-- logs and b_quantile) are compensated_sum's and its correlations
-- pearson's, of lists in run or cell order, so a reading's bits are the same
-- every time. caveat is twin_fit_rows'.
CREATE OR REPLACE MACRO twin_criterion_rows(a_rows, b_rows, paired := false, budget_stat := 'mean') AS TABLE
    WITH a AS (SELECT unnest(a_rows, recursive := true)),
    b AS (SELECT unnest(b_rows, recursive := true)),
    cg AS (SELECT cell, CASE WHEN bool_or(arrivals) THEN 'arrivals' ELSE 'at once' END AS cgrp FROM b GROUP BY cell),
    pc AS (SELECT DISTINCT cell FROM a WHERE pair IS NOT NULL),
    t AS (
        SELECT b.cell, b.measure, b.k, b.value, b.basis, a.k AS a_k, a.value AS a_value
        FROM b JOIN a ON a.cell = b.cell AND a.measure = b.measure
        WHERE CASE WHEN budget_stat NOT IN ('mean', 'median')
                       THEN error('twin_criterion_rows: budget_stat ' || budget_stat || ' is neither mean nor median')
                   WHEN paired AND b.cell IN (SELECT cell FROM pc) THEN a.pair = b.seed
                   ELSE true END),
    run AS (
        SELECT cell, measure, k, value, any_value(basis) AS basis,
               (count(*) FILTER (WHERE a_value < value) + 0.5 * count(*) FILTER (WHERE a_value = value))
                   / count(*) AS q,
               count(*) AS n, list(a_k ORDER BY a_k) AS tws
        FROM t GROUP BY cell, measure, k, value),
    tw AS (
        SELECT cell, measure, count(*) AS twin_runs,
               CASE WHEN measure = 'seed_budget' AND budget_stat = 'mean'
                        THEN compensated_sum(list(a_value ORDER BY a_k, a_value) FILTER (WHERE a_value IS NOT NULL))
                             / count(a_value)
                    ELSE quantile_cont(a_value, 0.5) END AS twin_value
        FROM (SELECT DISTINCT cell, measure, a_k, a_value FROM t) GROUP BY cell, measure),
    bn AS (SELECT cell, measure, count(DISTINCT k) AS runs FROM b GROUP BY cell, measure),
    c AS (
        SELECT cell, measure, cgrp, count(*) AS tb_runs,
               CASE WHEN measure = 'seed_budget' AND budget_stat = 'mean'
                        THEN compensated_sum(list(value ORDER BY k, value) FILTER (WHERE value IS NOT NULL))
                             / count(value)
                    ELSE quantile_cont(value, 0.5) END AS tb_value,
               compensated_sum(list(q ORDER BY k, value)) / count(*) AS b_quantile,
               count(basis) AS given, string_agg(DISTINCT basis, '; ' ORDER BY basis) AS basis
        FROM run JOIN cg USING (cell)
        WHERE measure IN ('truth_bps', 'seed_upload', 'seed_budget') GROUP BY cell, measure, cgrp),
    cells AS (
        SELECT c.*, tw.twin_runs, bn.runs - c.tb_runs AS tb_runs_unpaired, tw.twin_value,
               CASE WHEN twin_value <> 0 THEN tb_value / twin_value END AS ratio,
               coalesce((round(CASE WHEN twin_value <> 0 THEN tb_value / twin_value END, 9) BETWEEN 0.80 AND 1.25)
                            ::BIGINT, 0) AS in_band
        FROM c JOIN tw USING (cell, measure) JOIN bn USING (cell, measure)),
    g AS (SELECT unnest(['all', 'arrivals', 'at once']) AS grp),
    m AS (SELECT unnest(['truth_bps', 'seed_upload', 'seed_budget']) AS measure),
    ranked AS (
        SELECT g.grp, cells.*,
               rank() OVER (PARTITION BY g.grp, measure ORDER BY twin_value)
                   + (count(*) OVER (PARTITION BY g.grp, measure, twin_value) - 1) / 2.0 AS ra,
               rank() OVER (PARTITION BY g.grp, measure ORDER BY tb_value)
                   + (count(*) OVER (PARTITION BY g.grp, measure, tb_value) - 1) / 2.0 AS rb
        FROM cells JOIN g ON g.grp IN ('all', cells.cgrp)),
    bf AS (SELECT k, max(value) FILTER (WHERE measure = 'seed_budget')
                     / greatest(coalesce(max(value) FILTER (WHERE measure = 'seed_children'), 1), 1) < 1.6 AS floor
           FROM b GROUP BY k),
    af AS (SELECT k, max(value) FILTER (WHERE measure = 'seed_budget')
                     / greatest(coalesce(max(value) FILTER (WHERE measure = 'seed_children'), 1), 1) < 1.6 AS floor
           FROM a GROUP BY k),
    fl AS (
        SELECT cell, true AS testbed, floor FROM (SELECT DISTINCT cell, k FROM t WHERE measure = 'seed_budget')
        JOIN bf USING (k)
        UNION ALL
        SELECT cell, false, floor FROM (SELECT DISTINCT cell, a_k AS k FROM t WHERE measure = 'seed_budget')
        JOIN af USING (k)),
    fc AS (
        SELECT cell, count(*) FILTER (WHERE testbed AND floor IS NOT NULL) AS n1,
               count(*) FILTER (WHERE testbed AND floor) AS k1,
               count(*) FILTER (WHERE NOT testbed AND floor IS NOT NULL) AS n2,
               count(*) FILTER (WHERE NOT testbed AND floor) AS k2
        FROM fl GROUP BY cell),
    fg AS (
        SELECT g.grp, sum(n1)::BIGINT AS n1, sum(k1)::BIGINT AS k1, sum(n2)::BIGINT AS n2, sum(k2)::BIGINT AS k2,
               fisher_strata_p(list({'k': k1, 'n': n1, 'm': k2, 'n2': n2} ORDER BY cell)) AS p
        FROM fc JOIN cg USING (cell) JOIN g ON g.grp IN ('all', cg.cgrp) GROUP BY g.grp),
    sbt AS (
        SELECT r.cell, r.k, r.value, bf.floor FROM run r JOIN bf USING (k)
        WHERE r.measure = 'seed_budget' AND r.value IS NOT NULL AND bf.floor IS NOT NULL),
    sb AS (
        SELECT true AS testbed, cell, k, value, floor FROM sbt
        UNION ALL
        SELECT false, d.cell, d.a_k, d.a_value, af.floor
        FROM (SELECT DISTINCT cell, a_k, a_value FROM t
              WHERE measure = 'seed_budget' AND a_value IS NOT NULL
                AND (NOT paired OR cell NOT IN (SELECT cell FROM pc) OR k IN (SELECT k FROM sbt))) d
        JOIN af ON af.k = d.a_k WHERE af.floor IS NOT NULL),
    sbi AS (
        SELECT *, row_number() OVER (PARTITION BY cell, testbed ORDER BY k) - 1 AS i,
               count(*) OVER (PARTITION BY cell, testbed) AS n,
               (md5_number(cell) & 4294967295::UHUGEINT)::BIGINT AS ch,
               paired AND cell IN (SELECT cell FROM pc) AS own
        FROM sb),
    sbd AS (
        SELECT r.range AS rep, s.cell, s.testbed, s.own, s.i AS slot,
               draw32(7, 2 * r.range + s.testbed::BIGINT, s.ch, s.i) % s.n AS j
        FROM sbi s CROSS JOIN range(2000) r WHERE s.testbed OR NOT s.own),
    sbr AS (
        SELECT d.rep, d.cell, x.floor, d.testbed, d.slot, x.k, x.value
        FROM sbd d JOIN sbi x ON x.cell = d.cell AND x.testbed = d.testbed AND x.i = d.j
        UNION ALL
        SELECT d.rep, d.cell, y.floor, false, d.slot, y.k, y.value
        FROM sbd d JOIN sbi x ON x.cell = d.cell AND x.testbed AND x.i = d.j
        JOIN (SELECT DISTINCT k, a_k FROM t WHERE measure = 'seed_budget') p ON p.k = x.k
        JOIN sbi y ON y.cell = d.cell AND NOT y.testbed AND y.k = p.a_k
        WHERE d.testbed AND d.own),
    sbm AS (
        SELECT rep, cell, floor, testbed, count(*) AS n, compensated_sum(list(value ORDER BY slot, k)) / count(*) AS m
        FROM sbr GROUP BY rep, cell, floor, testbed
        UNION ALL
        SELECT -1, cell, floor, testbed, count(*), compensated_sum(list(value ORDER BY k)) / count(*)
        FROM sb GROUP BY cell, floor, testbed),
    sbp AS (
        SELECT g.grp, x.floor, x.rep, count(*) AS cells, sum(x.n) AS tb_n, sum(y.n) AS tw_n,
               exp(compensated_sum(list(x.n * ln(x.m / y.m) ORDER BY x.cell)) / sum(x.n)) AS ratio
        FROM sbm x JOIN sbm y ON y.rep = x.rep AND y.cell = x.cell AND y.floor = x.floor AND NOT y.testbed
        JOIN cg ON cg.cell = x.cell JOIN g ON g.grp IN ('all', cg.cgrp)
        WHERE x.testbed AND x.m > 0 AND y.m > 0 GROUP BY g.grp, x.floor, x.rep),
    sbv AS (
        SELECT grp, floor, any_value(ratio) FILTER (WHERE rep < 0) AS ratio,
               any_value(cells) FILTER (WHERE rep < 0) AS cells, any_value(tb_n) FILTER (WHERE rep < 0) AS tb_n,
               any_value(tw_n) FILTER (WHERE rep < 0) AS tw_n,
               list_sort(list(ratio) FILTER (WHERE rep >= 0)) AS boots
        FROM sbp GROUP BY grp, floor),
    sbs AS (
        SELECT fg.grp, any_value(f.ratio) AS floor_ratio,
               any_value(f.boots[floor(0.025 * len(f.boots))::BIGINT + 1]) AS floor_lo,
               any_value(f.boots[len(f.boots) - floor(0.025 * len(f.boots))::BIGINT]) AS floor_hi,
               any_value(f.cells) AS floor_cells, any_value(f.tb_n) AS floor_tb_pooled,
               any_value(f.tw_n) AS floor_twin_pooled, any_value(fg.k1 / fg.n1) AS floor_share,
               any_value(fg.n1 > 0 AND 5 * fg.k1 >= fg.n1) AS floor_gates,
               any_value(u.ratio) AS upper_ratio,
               any_value(u.boots[floor(0.025 * len(u.boots))::BIGINT + 1]) AS upper_lo,
               any_value(u.boots[len(u.boots) - floor(0.025 * len(u.boots))::BIGINT]) AS upper_hi,
               any_value(u.cells) AS upper_cells, any_value(u.tb_n) AS upper_tb_pooled,
               any_value(u.tw_n) AS upper_twin_pooled, any_value((fg.n1 - fg.k1) / fg.n1) AS upper_share,
               any_value(fg.n1 > 0 AND 5 * (fg.n1 - fg.k1) >= fg.n1) AS upper_gates
        FROM fg LEFT JOIN sbv f ON f.grp = fg.grp AND f.floor LEFT JOIN sbv u ON u.grp = fg.grp AND NOT u.floor
        GROUP BY fg.grp),
    pb AS (
        SELECT cell, measure, tws, count(*) AS m, any_value(n) AS n,
               (md5_number(cell || chr(0) || min(k)) & 4294967295::UHUGEINT)::BIGINT AS h
        FROM run WHERE measure IN ('truth_bps', 'seed_upload', 'seed_budget') GROUP BY cell, measure, tws),
    pgs AS (
        SELECT g.grp, pb.measure, list({'h': h, 'm': m, 'n': n} ORDER BY h, m, n) AS sig
        FROM pb JOIN cg USING (cell) JOIN g ON g.grp IN ('all', cg.cgrp) GROUP BY g.grp, pb.measure),
    ns AS (SELECT sig, row_number() OVER (ORDER BY sig::VARCHAR) AS sid FROM (SELECT DISTINCT sig FROM pgs)),
    nb AS (SELECT sid, unnest(sig, recursive := true) FROM ns),
    ni AS (
        SELECT h, m, n, i, s.range AS sim, draw32(1009, s.range, h, i) AS key
        FROM (SELECT h, m, n, unnest(range(m + n)) AS i FROM (SELECT DISTINCT h, m, n FROM nb))
        CROSS JOIN range(2000) s),
    nq AS (
        SELECT h, m, n, sim, (sum((i >= m)::BIGINT) OVER (PARTITION BY sim, h, m, n ORDER BY key, i
                                                          ROWS UNBOUNDED PRECEDING)) / n AS q
        FROM ni QUALIFY i < m),
    nf AS (
        SELECT sid, x, compensated_sum(list_transform(sig, lambda f_b: f_b.m * (floor(x * f_b.n + 1e-9) + 1)
                                                                  / (f_b.n + 1)))
                       / list_sum(list_transform(sig, lambda f_b: f_b.m)) AS f0
        FROM (SELECT unnest(list_distinct(flatten(list_transform(sig, lambda p_b: list_concat(
                  list_transform(range(p_b.n + 1), lambda p_j: p_j / p_b.n),
                  list_transform(range(p_b.n), lambda p_j: (p_j + 0.5) / p_b.n)))))) AS x, sig, sid FROM ns)),
    ne AS (
        SELECT sid, list_transform(range(4), lambda e_b: compensated_sum(list_transform(sig, lambda e_x:
                   e_x.m * len(list_filter(range(e_x.n + 1),
                                           lambda e_j: least(3, floor(4 * e_j / e_x.n + 1e-12)) = e_b))
                   / (e_x.n + 1)))) AS e
        FROM ns),
    obs AS (
        SELECT ns.sid, s.grp, s.measure, -1 AS sim, r.q
        FROM run r JOIN cg USING (cell) JOIN pgs s ON s.grp IN ('all', cg.cgrp) AND s.measure = r.measure
        JOIN ns USING (sig)),
    nul AS (SELECT b.sid, '' AS grp, '' AS measure, q.sim, q.q FROM nq q JOIN nb b USING (h, m, n)),
    pq AS (SELECT * FROM obs UNION ALL SELECT * FROM nul),
    pks AS (
        SELECT sid, grp, measure, sim, max(abs(c / tot - f0)) FILTER (WHERE pt) AS d
        FROM (SELECT *, sum(w) OVER (PARTITION BY sid, grp, measure, sim ORDER BY x, pt ROWS UNBOUNDED PRECEDING) AS c,
                     sum(w) OVER (PARTITION BY sid, grp, measure, sim) AS tot
              FROM (SELECT sid, grp, measure, sim, q AS x, false AS pt, 1 AS w, NULL::DOUBLE AS f0 FROM pq
                    UNION ALL
                    SELECT f.sid, k.grp, k.measure, k.sim, f.x, true, 0, f.f0
                    FROM nf f JOIN (SELECT DISTINCT sid, grp, measure, sim FROM pq) k USING (sid)))
        GROUP BY sid, grp, measure, sim),
    pbin AS (
        SELECT sid, grp, measure, sim,
               list_transform(range(4), lambda o_b: len(list_filter(list(q),
                                                                    lambda o_q: least(3, floor(4 * o_q + 1e-12)) = o_b)))
                   AS bins,
               compensated_sum(list(q ORDER BY q)) / count(*) AS mean
        FROM pq GROUP BY sid, grp, measure, sim),
    pst AS (
        SELECT k.*, b.bins, b.mean,
               compensated_sum(list_transform(range(4), lambda c_b: CASE WHEN e.e[c_b + 1] > 0
                                   THEN (b.bins[c_b + 1] - e.e[c_b + 1]) ** 2 / e.e[c_b + 1] ELSE 0 END)) AS chi2
        FROM pks k JOIN pbin b USING (sid, grp, measure, sim) JOIN ne e USING (sid)),
    places AS (
        SELECT o.grp, o.measure, o.bins AS place_bins, o.mean AS place_mean,
               (1 + count(*) FILTER (WHERE n.d >= o.d - 1e-12)) / (1 + count(n.sim)) AS place_ks_p,
               (1 + count(*) FILTER (WHERE n.chi2 >= o.chi2 - 1e-12)) / (1 + count(n.sim)) AS place_chi2_p
        FROM pst o LEFT JOIN pst n ON n.sid = o.sid AND n.sim >= 0
        WHERE o.sim < 0 GROUP BY o.grp, o.measure, o.bins, o.mean),
    summ AS (
        SELECT g.grp, m.measure, count(r.cell) AS cells, coalesce(sum(tb_runs), 0) AS tb_runs,
               coalesce(sum(twin_runs), 0) AS twin_runs, coalesce(sum(tb_runs_unpaired), 0) AS tb_runs_unpaired,
               exp(compensated_sum(list(ln(CASE WHEN ratio > 0 THEN ratio END) ORDER BY r.cell)
                                       FILTER (WHERE ratio > 0))
                   / count(CASE WHEN ratio > 0 THEN ratio END)) AS ratio,
               coalesce(sum(in_band), 0) AS in_band,
               compensated_sum(list(b_quantile ORDER BY r.cell) FILTER (WHERE b_quantile IS NOT NULL))
                   / count(b_quantile) AS b_quantile,
               pearson(list(twin_value ORDER BY r.cell) FILTER (WHERE twin_value IS NOT NULL AND tb_value IS NOT NULL),
                       list(tb_value ORDER BY r.cell) FILTER (WHERE twin_value IS NOT NULL AND tb_value IS NOT NULL))
                   AS corr,
               pearson(list(ra ORDER BY r.cell) FILTER (WHERE ra IS NOT NULL AND rb IS NOT NULL),
                       list(rb ORDER BY r.cell) FILTER (WHERE ra IS NOT NULL AND rb IS NOT NULL)) AS rank_corr,
               sum(given) AS given, string_agg(DISTINCT basis, '; ' ORDER BY basis) AS basis,
               any_value(CASE WHEN m.measure = 'seed_budget' THEN fg.k1 END) AS floor_tb,
               any_value(CASE WHEN m.measure = 'seed_budget' THEN fg.n1 END) AS floor_tb_runs,
               any_value(CASE WHEN m.measure = 'seed_budget' THEN fg.k2 END) AS floor_twin,
               any_value(CASE WHEN m.measure = 'seed_budget' THEN fg.n2 END) AS floor_twin_runs,
               any_value(CASE WHEN m.measure = 'seed_budget' THEN coalesce(fg.p, 1.0) END) AS floor_p
        FROM g CROSS JOIN m LEFT JOIN ranked r ON r.grp = g.grp AND r.measure = m.measure
        LEFT JOIN fg ON fg.grp = g.grp GROUP BY g.grp, m.measure),
    bars AS (
        SELECT *, CASE WHEN measure <> 'seed_budget' THEN round(ratio, 9) BETWEEN 0.90 AND 1.10 END AS ratio_pass,
               CASE WHEN measure <> 'seed_budget' THEN cells > 0 AND in_band >= 0.8 * cells END AS band_pass,
               CASE WHEN measure = 'seed_budget' THEN round(rank_corr, 9) >= 0.8 END AS rank_pass,
               CASE WHEN measure = 'seed_budget' THEN round(floor_p, 9) >= 0.05 END AS floor_pass
        FROM summ),
    states AS (
        SELECT bars.*, sbs.* EXCLUDE (grp), places.* EXCLUDE (grp, measure),
               CASE WHEN floor_ratio IS NULL THEN NULL
                       WHEN round(floor_lo, 9) >= 0.90 AND round(floor_hi, 9) <= 1.10 THEN 'pass'
                       WHEN round(floor_hi, 9) < 0.90 OR round(floor_lo, 9) > 1.10 THEN 'fail'
                       ELSE 'underpowered' END AS floor_verdict,
               CASE WHEN upper_ratio IS NULL THEN NULL
                    WHEN round(upper_lo, 9) >= 0.90 AND round(upper_hi, 9) <= 1.10 THEN 'pass'
                    WHEN round(upper_hi, 9) < 0.90 OR round(upper_lo, 9) > 1.10 THEN 'fail'
                    ELSE 'underpowered' END AS upper_verdict
        FROM bars LEFT JOIN sbs ON sbs.grp = bars.grp AND bars.measure = 'seed_budget'
        LEFT JOIN places ON places.grp = bars.grp AND places.measure = bars.measure),
    verdicts AS (
        SELECT *, CASE WHEN cells = 0 THEN 'fail'
                       WHEN measure <> 'seed_budget'
                           THEN CASE WHEN coalesce(ratio_pass AND band_pass, false) THEN 'pass' ELSE 'fail' END
                       WHEN NOT coalesce(rank_pass AND floor_pass, false)
                            OR (floor_gates AND floor_verdict = 'fail') OR (upper_gates AND upper_verdict = 'fail')
                           THEN 'fail'
                       WHEN (floor_gates AND coalesce(floor_verdict, 'underpowered') = 'underpowered')
                            OR (upper_gates AND coalesce(upper_verdict, 'underpowered') = 'underpowered')
                           THEN 'underpowered'
                       ELSE 'pass' END AS verdict
        FROM states)
    SELECT grp, measure, NULL::VARCHAR AS cell,
           CASE WHEN measure = 'seed_budget' AND budget_stat = 'mean' THEN 'mean' ELSE 'median' END AS stat,
           cells, tb_runs, twin_runs, tb_runs_unpaired, NULL::DOUBLE AS tb_value, NULL::DOUBLE AS twin_value, ratio,
           in_band,
           b_quantile, corr, rank_corr, floor_tb, floor_tb_runs, floor_twin, floor_twin_runs, floor_p, ratio_pass,
           band_pass, rank_pass, floor_pass,
           floor_ratio, floor_lo, floor_hi, floor_cells, floor_tb_pooled, floor_twin_pooled, floor_share, floor_gates,
           floor_verdict, upper_ratio, upper_lo, upper_hi, upper_cells, upper_tb_pooled, upper_twin_pooled,
           upper_share, upper_gates, upper_verdict, place_bins, place_mean, place_ks_p, place_chi2_p,
           verdict, verdict = 'pass' AS pass,
           CASE WHEN given > 0 THEN 'the testbed''s ' || basis || ' in ' || given || ' of its ' || tb_runs || ' runs'
                END AS caveat
    FROM verdicts
    UNION ALL
    SELECT cgrp, measure, cell,
           CASE WHEN measure = 'seed_budget' AND budget_stat = 'mean' THEN 'mean' ELSE 'median' END,
           NULL, tb_runs, twin_runs, tb_runs_unpaired, tb_value, twin_value, ratio, in_band, b_quantile, NULL, NULL,
           NULL, NULL, NULL,
           NULL, NULL, NULL, NULL, NULL, NULL, NULL,
           NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL,
           NULL, NULL, NULL, NULL, NULL,
           CASE WHEN given > 0 THEN 'the testbed''s ' || basis || ' in ' || given || ' of its ' || tb_runs || ' runs'
                END
    FROM cells;

-- twin_criterion_rows of a testbed side and its twin's (`a_side` the
-- twin's, `b_side` the testbed's, as twin_fit_of takes them), each run over
-- its own window (twin_window_of's), a testbed run's arrivals from its
-- knobs (STRIMS_SIM_ARRIVALS set) and a twin run's pair from its arm: a
-- twin of arm pair-r<n> (`simdb.py twin --arm pair-r<n>`, its knobs the
-- testbed run's own joins) stands for its cell's testbed run of seed n.
-- needs: seconds bins bins.seed_up_queue_ms node_bins meter_samples peer_samples viewer_seconds viewers events
-- needs: meter_samples.rate_bps meter_samples.busy_permille meter_samples.queue_delay_ms
-- needs: meter_samples.path_latest_ms meter_samples.children meter_samples.requests_in meter_samples.budget
-- needs: meter_samples.copies meter_samples.latest_floor_ms jobs.env jobs.stored_arm
CREATE OR REPLACE MACRO twin_criterion_of(a_side, b_side, paired := false, budget_stat := 'mean', lo_s := 10,
                                          hi_s := -1, full_packet := 1500, growth_x := 3.5) AS TABLE
    FROM twin_criterion_rows(
        (SELECT list({'cell': r.cell, 'measure': r.measure, 'k': r.k, 'value': r.value,
                      'pair': TRY_CAST(regexp_extract(j.stored_arm, '^pair-r(\d+)$', 1) AS BIGINT)})
         FROM twin_runs_of(a_side, lo_s := lo_s, hi_s := hi_s, full_packet := full_packet, growth_x := growth_x) r
         JOIN jobs j USING (k, src)
         WHERE r.measure IN ('truth_bps', 'seed_upload', 'seed_budget', 'seed_children')),
        (SELECT list({'cell': r.cell, 'measure': r.measure, 'k': r.k, 'seed': r.seed, 'value': r.value,
                      'basis': r.basis, 'arrivals': j.env['STRIMS_SIM_ARRIVALS'] IS NOT NULL})
         FROM twin_runs_of(b_side, lo_s := lo_s, hi_s := hi_s, full_packet := full_packet, growth_x := growth_x) r
         JOIN jobs j USING (k, src)
         WHERE r.measure IN ('truth_bps', 'seed_upload', 'seed_budget', 'seed_children')),
        paired := paired, budget_stat := budget_stat);

-- The links each viewer of the runs `jobs` (a side, as side_window_of
-- takes it: one of no runs fails) made at its join with the neighbours there
-- before it, in ms after the join: open_ms when its channel with the
-- neighbour opened (its haves' earliest channel_open_ms from 50 ms before
-- the join to 4 s after it),
-- first_have_ms when the neighbour's first HAVE reached it (its
-- handshake's), and peer_open_ms when the neighbour's channel with it
-- opened (the neighbour's haves of the viewer, in the same span). A join
-- is when its links start: its events' @{kind_join}, or the stream's start
-- (t 0) for one before it. A viewer there from the start (a testbed run's
-- with no JOINS time and JOIN_AT 0, and its twin's) joins as it boots with
-- the run, 5 s before the stream, and makes its links at the stream's
-- start, as run.sh's harness dials them; one that arrives (JOINS, a
-- JOIN_AT after the start, an arrivals profile's draw: TESTBED_JOINS keys
-- such a run but leaves its joins) links at its join. nb is 'seed' for
-- node 0 (a calibration run's seed), else 'viewer'; arrival the join's
-- rank in its run, viewers joining at once tied (1 the first); joiners
-- the viewers joined by its join, itself and those joining at once with
-- it (1 for a run's first joiner alone, whose one neighbour is the seed);
-- open_rank the link's rank among the viewer's `links` by open_ms. Of two
-- viewers joining at once, the higher-numbered takes their link as its
-- link to a neighbour there before it, so a link counts once, as between
-- two arrivals. A twin's runs number their nodes as its testbed runs do,
-- so the two sides' links compare node by node.
-- needs: events haves jobs.env
CREATE OR REPLACE MACRO link_opens_of(jobs) AS TABLE
    WITH j AS (SELECT DISTINCT k, src FROM side_window_of(jobs, 'link_opens_of')),
    joins AS (
        SELECT *, rank() OVER (PARTITION BY k, src ORDER BY t_join) AS arrival,
               count(*) OVER (PARTITION BY k, src ORDER BY t_join) AS joiners,
               row_number() OVER (PARTITION BY k, src ORDER BY t_join, node) AS seq
        FROM (SELECT DISTINCT e.k, e.src, e.node, greatest(e.t_ms, 0) AS t_join
              FROM events e SEMI JOIN j USING (k, src) WHERE e.kind = @{kind_join})),
    mine AS (
        SELECT h.k, h.src, h.node, h.peer, min(h.channel_open_ms) AS open_ms, min(h.t_ms) AS first_have_ms
        FROM haves h SEMI JOIN j USING (k, src) JOIN joins USING (k, src, node)
        LEFT JOIN joins p ON p.k = h.k AND p.src = h.src AND p.node = h.peer
        WHERE h.channel_open_ms BETWEEN joins.t_join - 50 AND joins.t_join + 4000
          AND (p.t_join IS NULL OR p.seq < joins.seq) GROUP BY ALL),
    theirs AS (
        SELECT h.k, h.src, h.peer AS node, h.node AS peer, min(h.channel_open_ms) AS peer_open_ms
        FROM haves h SEMI JOIN j USING (k, src)
        JOIN joins ON joins.k = h.k AND joins.src = h.src AND joins.node = h.peer
        WHERE h.channel_open_ms BETWEEN joins.t_join - 50 AND joins.t_join + 4000 GROUP BY ALL)
    SELECT m.k, m.src, m.node, m.peer, CASE WHEN m.peer = 0 THEN 'seed' ELSE 'viewer' END AS nb, joins.arrival,
           joins.joiners, m.open_ms - joins.t_join AS open_ms, m.first_have_ms - joins.t_join AS first_have_ms,
           t.peer_open_ms - joins.t_join AS peer_open_ms,
           rank() OVER (PARTITION BY m.k, m.src, m.node ORDER BY m.open_ms) AS open_rank,
           count(*) OVER (PARTITION BY m.k, m.src, m.node) AS links
    FROM mine m JOIN joins USING (k, src, node) LEFT JOIN theirs t USING (k, src, node, peer);

-- The link-setup bench's rule (component bench C6, the plan's general
-- rule): a model's runs (`a_side`, a twin's: its jobs, `(SELECT
-- list({'cell': stored_cell, 'seed': seed, 'k': k, 'src': src}) FROM jobs
-- WHERE src = 'testbed/NAME')`) against the testbed's (`b_side`,
-- testbed_side's), sides as side_window_of takes them (a side of no runs,
-- a src that names none, fails, naming the side), each run in its cell
-- (jobs.stored_cell), over link_opens_of's links but those of a run's
-- first joiner alone (joiners 1, the seed its one neighbour): viewers
-- joining at once each have others with them. Per cell, neighbour class
-- (nb) and measure (open_ms, the joiner's channel open after its join;
-- peer_open_ms, the neighbour's):
-- each side's runs, links and median (sketch_quantile's p50 over its
-- links); diff (b less a); spread, the testbed's repeat spread (its runs'
-- own medians, the largest less the smallest; 0 for one run); bound,
-- spread plus floor_ms; and pass, |diff| within the bound. A cell, class
-- or measure one side lacks fails. floor_ms, by default 4 ms, is the ms
-- the opens are stamped in and the sim's steps: each of the dozen
-- deliveries of a browser link's setup to its open (the offer and the
-- answer through the relay, two checks, DTLS 1.3's two flights, SCTP's
-- four chunks and vnic's PeerInit) lands on the first step at or past
-- its due time, and at strims-sim's 250 µs default (`Scenario::tick`)
-- those add about 2 ms to an open, so 4 with the stamp's ms. A twin made
-- at a 1 ms step (before c22e1da96, or at STRIMS_SIM_TICK_US=1000) takes
-- 10, about 7 ms of the step's with the stamp's: testbed/h7c8-twin, one
-- such, fails at 4 (the viewer class's open_ms -15 against a bound of
-- 13, its peer_open_ms -16 against 15) and passes at 10. A twin at
-- another step takes a floor_ms of its own. 4 is fit on browsers cells
-- alone; a native cell's floor_ms is unfit: a native link's setup over
-- TCP takes a handful of deliveries, but its work on the host's vCPUs
-- resumes on tokio's whole ms (setup_cost's `HostCpus`). A fold
-- made before testbed runs carried the NEIGHBOURS marker keys its runs
-- whose containers resolved their peers by ARP as static ones, pooling
-- both in one cell until it is folded again.
-- needs: events haves jobs.env jobs.stored_cell
CREATE OR REPLACE MACRO link_open_fit_of(a_side, b_side, floor_ms := 4) AS TABLE
    WITH sides AS (
        SELECT 'a' AS side, j.stored_cell AS cell, w.k
        FROM side_window_of(a_side, 'link_open_fit_of a_side') w JOIN jobs j ON j.k = w.k
        UNION ALL
        SELECT 'b' AS side, j.stored_cell AS cell, w.k
        FROM side_window_of(b_side, 'link_open_fit_of b_side') w JOIN jobs j ON j.k = w.k),
    l AS (
        SELECT s.side, s.cell, o.k, o.nb, m.measure, m.ms
        FROM link_opens_of((SELECT list({'k': k}) FROM sides)) o JOIN sides s USING (k)
        CROSS JOIN (VALUES ('open_ms'), ('peer_open_ms')) AS v(measure)
        CROSS JOIN LATERAL (SELECT v.measure,
                                   CASE v.measure WHEN 'open_ms' THEN o.open_ms ELSE o.peer_open_ms END AS ms) m
        WHERE o.joiners > 1 AND m.ms IS NOT NULL),
    run AS (SELECT side, cell, nb, measure, k, sketch_quantile(ms, 50) AS median FROM l GROUP BY ALL),
    agg AS (
        SELECT side, cell, nb, measure, count(DISTINCT k) AS runs, count(*) AS links,
               sketch_quantile(ms, 50) AS median
        FROM l GROUP BY ALL),
    sp AS (SELECT cell, nb, measure, max(median) - min(median) AS spread FROM run WHERE side = 'b' GROUP BY ALL),
    f AS (
        SELECT coalesce(a.cell, b.cell) AS cell, coalesce(a.nb, b.nb) AS nb,
               coalesce(a.measure, b.measure) AS measure, a.runs AS a_runs, b.runs AS b_runs,
               a.links AS a_links, b.links AS b_links, a.median AS a_median, b.median AS b_median,
               b.median - a.median AS diff
        FROM (FROM agg WHERE side = 'a') a
        FULL JOIN (FROM agg WHERE side = 'b') b ON a.cell = b.cell AND a.nb = b.nb AND a.measure = b.measure)
    SELECT f.*, coalesce(sp.spread, 0)::DOUBLE AS spread, (coalesce(sp.spread, 0) + floor_ms)::DOUBLE AS bound,
           coalesce(abs(f.diff) <= coalesce(sp.spread, 0) + floor_ms, false) AS pass
    FROM f LEFT JOIN sp ON sp.cell = f.cell AND sp.nb = f.nb AND sp.measure = f.measure
    ORDER BY f.cell, f.nb, f.measure;

-- Each viewer's first parent check at or after its join (link_opens_of's:
-- when its links start), of the runs `jobs`, a run's first joiner alone
-- left out (the seed its one neighbour): per
-- stream, the check's best lag, and the seed's (node 0) and the best other
-- neighbour's lags then, each that neighbour's forecast of the stream from
-- the join to the check as parent_checks' description reads one (its last
-- sample: mean_ms moved an eighth toward sample_ms, sample_ms at the
-- first); and per join, medians over its streams: k, src, node, arrival
-- (link_opens_of's), check_ms (the check's ms after the join), streams,
-- best_seed (the share of its streams whose best was the seed), seed_ms,
-- best_viewer_ms, seed_minus_best_ms (of each stream's seed lag less its
-- best viewer's) and best_lag_ms. A weak measure of the seed's lag: a
-- join's first check comes soon after its link to the seed opens, often
-- before the seed's first HAVEs, so seed_ms is NULL for many joins, how
-- many varying with the runs' link setup, and elsewhere the first HAVE
-- batch's backlog age. The link-setup bench scores link_open_fit_of.
-- `jobs` is a side as side_window_of takes it: one of no runs fails.
-- needs: events parent_checks forecast jobs.env
CREATE OR REPLACE MACRO first_checks_of(jobs) AS TABLE
    WITH j AS (SELECT DISTINCT k, src FROM side_window_of(jobs, 'first_checks_of')),
    joins AS (
        SELECT *, rank() OVER (PARTITION BY k, src ORDER BY t_join) AS arrival,
               count(*) OVER (PARTITION BY k, src ORDER BY t_join) AS joiners
        FROM (SELECT DISTINCT e.k, e.src, e.node, greatest(e.t_ms, 0) AS t_join
              FROM events e SEMI JOIN j USING (k, src) WHERE e.kind = @{kind_join})),
    first AS (
        SELECT c.k, c.src, c.node, min(c.t_us) AS t_us
        FROM parent_checks c SEMI JOIN j USING (k, src) JOIN joins USING (k, src, node)
        WHERE joins.joiners > 1 AND c.t_us >= joins.t_join * 1000 GROUP BY ALL),
    lags AS (
        SELECT f.k, f.src, f.node, f.peer, f.stream,
               arg_max(CASE WHEN f.mean_ms IS NULL THEN f.sample_ms
                            ELSE f.mean_ms + (f.sample_ms - f.mean_ms) / 8.0 END,
                       f.t_ms * 1000000 + f.samples) AS lag_ms
        FROM forecast f SEMI JOIN j USING (k, src) JOIN joins USING (k, src, node) JOIN first USING (k, src, node)
        WHERE f.t_ms BETWEEN joins.t_join AND first.t_us / 1000 GROUP BY ALL),
    streams AS (
        SELECT c.k, c.src, c.node, c.stream, any_value(c.best_peer) AS best,
               any_value(c.best_lag_us) / 1000.0 AS best_lag_ms,
               max(CASE WHEN l.peer = 0 THEN l.lag_ms END) AS seed_ms,
               min(CASE WHEN l.peer <> 0 THEN l.lag_ms END) AS best_viewer_ms
        FROM parent_checks c JOIN first USING (k, src, node, t_us)
        LEFT JOIN lags l USING (k, src, node, stream) GROUP BY ALL)
    SELECT s.k, s.src, s.node, joins.arrival, any_value(first.t_us) / 1000.0 - joins.t_join AS check_ms,
           count(*) AS streams, avg((s.best = 0)::INT) AS best_seed,
           sketch_quantile(s.seed_ms, 50) AS seed_ms, sketch_quantile(s.best_viewer_ms, 50) AS best_viewer_ms,
           sketch_quantile(s.seed_ms - s.best_viewer_ms, 50) AS seed_minus_best_ms,
           sketch_quantile(s.best_lag_ms, 50) AS best_lag_ms
    FROM streams s JOIN joins USING (k, src, node) JOIN first USING (k, src, node)
    GROUP BY s.k, s.src, s.node, joins.arrival, joins.t_join;

-- The shaper bench: replays of testbed runs' packets through each node's
-- link in the model (`a_jobs`, a side of shaper_replay jobs) against the
-- runs they replay (`b_jobs`, testbed_side's), each replay paired with its
-- source by its env's SOURCE_K and joined packet by packet on (node, n).
-- A source takes two replays, by their env's REPLAY_OFFERS: `offered`,
-- every packet the testbed's modem was offered, whose drops the drops'
-- rules read, and `carried`, those alone that the modem carried, through
-- a queue without a limit, whose departures the departures' rules read: a
-- packet the model and the tbf disagree on dropping moves every later
-- departure of its busy period by its frame, so the shaper's timing is
-- read where both queues hold the same packets. A source holding packets
-- with no replay of a kind (a_jobs a twin's, which replay nothing, or a
-- run left out of the replay: b_jobs names the replayed runs alone), or
-- one with two (two builds', say), fails the query; so does a replay holding
-- no packets of a node it replayed (its env's REPLAY_NODES) whose packets
-- its source holds, the carried replay of one the testbed carried a packet
-- of (a replay whose packets the cache lacks), rather than score a model
-- side that is missing as a fail. A row per cell, source run (k, seed), node (and with per :=
-- 'peer' its peer: a link's packets apart), and measure, with the node's
-- role and link spec, the measure's value, its bound and pass; and a row
-- of measure `pass` per group, every rule's.
--
-- The rules, by the node's link class (hosts.link_spec):
-- - every class: drops_diff, |the offered replay's queue drops - the
--   testbed's|, at most max(2 % of the testbed's, 3 packets);
-- - a link without slots (tbf, fiber, dsl, cable with slot=off):
--   within_100us, the share of the packets the testbed carried that the
--   carried replay sends within 100 µs of the testbed (its sent_us less
--   the testbed's; tbf wakes some 25 µs late for each frame it paces; one
--   it didn't send counts against), at least 0.99; drops_both, the share of the
--   testbed's drops the offered replay dropped too, at least 0.95 (no
--   bound without a testbed drop);
-- - a link with slots (cable's grants, slot=): delay_ks, the
--   Kolmogorov-Smirnov distance between the delays from offer to
--   departure (sent_us - t_us: the node's egress delay, hosts.delay_us,
--   and the wait in its uplink's queue) of the packets the testbed carried
--   and of those the carried replay sent, at most 0.1, as the slots'
--   draws differ.
-- No rule reads the backlog. The tbf's own counter at each tcsample
-- instant is what one would hold the model's to, and the lake has a tc
-- sample only as node_bins' up_queue_bytes, the latest at or before a
-- bin's end, not at its instant; tc-<i>.log stamps it to the ms, a full
-- frame's time at 12 Mbit/s. The packets' backlog_bytes on the
-- testbed's side is read from the captures the replays are fed, so it
-- can't disagree with the model's where their departures agree.
-- Beside the rules, unbounded: packets, carried (the testbed's),
-- carried_both (of those, what the carried replay sent),
-- residual_mean_us (signed), residual_p50_us and residual_p99_us (of the
-- carried replay's departures' |difference|, sketch_quantiles'),
-- drops_testbed, drops_model (the offered replay's) and drops_both_count.
-- needs: packets hosts jobs.env
CREATE OR REPLACE MACRO shaper_fit_of(a_jobs, b_jobs, per := 'node') AS TABLE
    WITH a AS (SELECT unnest(a_jobs, recursive := true)),
    b AS (SELECT unnest(b_jobs, recursive := true)),
    srcs AS (SELECT DISTINCT b.cell, b.seed, b.k, coalesce(b.src, jb.src) AS src FROM b JOIN jobs jb ON jb.k = b.k),
    -- Each job's packets, each read once: the sources' (b_jobs').
    tb AS MATERIALIZED (
        SELECT s.cell, s.seed, s.k, t.node, t.n, t.peer, t.t_us, t.sent_us, t.lost
        FROM packets t JOIN srcs s ON t.k = s.k AND t.src = s.src),
    reps AS (
        SELECT b.k, a.k AS m_k, coalesce(a.src, ja.src) AS m_src, ja.env['REPLAY_OFFERS'] AS offers,
               ja.env['REPLAY_NODES'] AS m_nodes
        FROM a JOIN jobs ja ON ja.k = a.k
        JOIN b ON b.k = ja.env['SOURCE_K']),
    -- Each source with its replays, one of each kind: every source a_jobs
    -- replays, and every one holding packets, so that one a_jobs replays
    -- nothing of (a twin's jobs, say) fails too.
    pairs AS (
        SELECT s.cell, s.seed, s.k, any_value(s.src) AS src,
               count(r.m_k) FILTER (WHERE r.offers = 'offered') AS n_offered,
               count(r.m_k) FILTER (WHERE r.offers = 'carried') AS n_carried,
               any_value(r.m_k) FILTER (WHERE r.offers = 'offered') AS o_k,
               any_value(r.m_src) FILTER (WHERE r.offers = 'offered') AS o_src,
               any_value(r.m_nodes) FILTER (WHERE r.offers = 'offered') AS o_nodes,
               any_value(r.m_k) FILTER (WHERE r.offers = 'carried') AS c_k,
               any_value(r.m_src) FILTER (WHERE r.offers = 'carried') AS c_src,
               any_value(r.m_nodes) FILTER (WHERE r.offers = 'carried') AS c_nodes
        FROM srcs s LEFT JOIN reps r ON r.k = s.k
        WHERE r.m_k IS NOT NULL OR s.k IN (SELECT k FROM tb)
        GROUP BY s.cell, s.seed, s.k),
    checked AS (
        SELECT * FROM pairs
        WHERE CASE WHEN n_offered = 1 AND n_carried = 1 THEN true
                   ELSE error('shaper_fit_of: source ' || k || ' has ' || n_offered || ' offered and '
                              || n_carried || ' carried replays in a_jobs: it takes one of each') END),
    -- The nodes each replay replayed (its env's REPLAY_NODES) whose packets
    -- its source holds: the offered replay owes each one's, and the carried
    -- replay each one's the testbed carried a packet of. A replay holding
    -- none of such a node has no model side of it (a replay whose packets
    -- the cache lacks), and fails the fit.
    owed AS (
        SELECT r.* FROM (
            SELECT p.k, 'offered' AS kind, p.o_k AS m_k, p.o_src AS m_src, TRY_CAST(trim(u.x) AS BIGINT) AS node
            FROM checked p, unnest(string_split(p.o_nodes, ',')) AS u(x)
            UNION ALL
            SELECT p.k, 'carried', p.c_k, p.c_src, TRY_CAST(trim(u.x) AS BIGINT)
            FROM checked p, unnest(string_split(p.c_nodes, ',')) AS u(x)) r
        SEMI JOIN tb ON tb.k = r.k AND tb.node = r.node AND (r.kind = 'offered' OR tb.sent_us IS NOT NULL)),
    held AS (SELECT DISTINCT m.k, m.src, m.node FROM packets m SEMI JOIN owed o ON o.m_k = m.k AND o.m_src = m.src),
    gaps AS (
        SELECT o.k, arg_min('the ' || o.kind || ' replay ' || o.m_k || ' of source ' || o.k
                            || ' holds no packets rows of node ' || o.node, [(o.kind <> 'offered')::INT, o.node]) AS what
        FROM owed o ANTI JOIN held h ON h.k = o.m_k AND h.src = o.m_src AND h.node = o.node
        GROUP BY o.k),
    ready AS (
        SELECT p.* FROM checked p LEFT JOIN gaps USING (k)
        WHERE CASE WHEN gaps.what IS NULL THEN true
                   ELSE error('shaper_fit_of: ' || gaps.what || ', which it replayed (REPLAY_NODES): '
                              || 'its model side is missing, not failed') END),
    link AS (
        SELECT p.k, x.node, x.role, x.link_spec,
               coalesce(x.link_spec LIKE '%slot=%' AND x.link_spec NOT LIKE '%slot=off%', false)
                   OR coalesce(x.link_spec LIKE 'cable%' AND x.link_spec NOT LIKE '%slot=%', false) AS slots
        FROM ready p JOIN hosts x ON x.k = p.k AND x.src = p.src),
    mo AS MATERIALIZED (
        SELECT p.k, m.node, m.n, m.lost
        FROM packets m JOIN ready p ON m.k = p.o_k AND m.src = p.o_src),
    mc AS MATERIALIZED (
        SELECT p.k, m.node, m.n, m.sent_us
        FROM packets m JOIN ready p ON m.k = p.c_k AND m.src = p.c_src),
    pk AS MATERIALIZED (
        SELECT t.cell, t.seed, t.k, t.node, CASE WHEN per = 'peer' THEN t.peer END AS peer,
               t.sent_us IS NOT NULL AS tb_sent, c.sent_us - t.sent_us AS residual_us,
               t.lost = 'queue' AS tb_drop, o.lost = 'queue' AS m_drop,
               t.sent_us - t.t_us AS tb_delay, c.sent_us - t.t_us AS m_delay
        FROM tb t JOIN mo o ON o.k = t.k AND o.node = t.node AND o.n = t.n
        LEFT JOIN mc c ON c.k = t.k AND c.node = t.node AND c.n = t.n),
    g AS (
        SELECT cell, seed, k, node, peer, count(*) AS n_packets, count(*) FILTER (WHERE tb_sent) AS n_carried,
               count(residual_us) AS n_carried_both,
               avg(coalesce(abs(residual_us) <= 100, false)::INT) FILTER (WHERE tb_sent) AS within_100us,
               avg(residual_us) AS residual_mean_us,
               sketch_quantiles(abs(residual_us), [50, 99]) AS rq,
               count(*) FILTER (WHERE tb_drop) AS drops_testbed, count(*) FILTER (WHERE m_drop) AS drops_model,
               count(*) FILTER (WHERE tb_drop AND m_drop) AS drops_both_count
        FROM pk GROUP BY ALL),
    -- On a link with slots, each side's delays from offer to departure and
    -- their distance: the largest gap between their empirical distributions.
    slotted AS (SELECT pk.* FROM pk JOIN link l ON l.k = pk.k AND l.node = pk.node WHERE l.slots),
    delays AS (
        SELECT cell, seed, k, node, peer, 'b' AS side, tb_delay AS d FROM slotted WHERE tb_delay IS NOT NULL
        UNION ALL
        SELECT cell, seed, k, node, peer, 'a', m_delay FROM slotted WHERE m_delay IS NOT NULL),
    steps AS (
        SELECT cell, seed, k, node, peer, d, count(*) FILTER (WHERE side = 'a') AS na,
               count(*) FILTER (WHERE side = 'b') AS nb
        FROM delays GROUP BY ALL),
    cum AS (
        SELECT *, sum(na) OVER w / sum(na) OVER (PARTITION BY cell, seed, k, node, peer) AS fa,
               sum(nb) OVER w / sum(nb) OVER (PARTITION BY cell, seed, k, node, peer) AS fb
        FROM steps
        WINDOW w AS (PARTITION BY cell, seed, k, node, peer ORDER BY d ROWS UNBOUNDED PRECEDING)),
    ks AS (SELECT cell, seed, k, node, peer, max(abs(fa - fb)) AS delay_ks FROM cum GROUP BY ALL),
    m AS (
        SELECT g.cell, g.seed, g.k, g.node, g.peer, l.role, l.link_spec,
               [{'measure': 'packets', 'value': g.n_packets::DOUBLE, 'bound': NULL::DOUBLE, 'dir': NULL::VARCHAR},
                {'measure': 'carried', 'value': g.n_carried, 'bound': NULL, 'dir': NULL},
                {'measure': 'carried_both', 'value': g.n_carried_both, 'bound': NULL, 'dir': NULL},
                {'measure': 'residual_mean_us', 'value': g.residual_mean_us, 'bound': NULL, 'dir': NULL},
                {'measure': 'residual_p50_us', 'value': g.rq[1], 'bound': NULL, 'dir': NULL},
                {'measure': 'residual_p99_us', 'value': g.rq[2], 'bound': NULL, 'dir': NULL},
                {'measure': 'drops_testbed', 'value': g.drops_testbed, 'bound': NULL, 'dir': NULL},
                {'measure': 'drops_model', 'value': g.drops_model, 'bound': NULL, 'dir': NULL},
                {'measure': 'drops_both_count', 'value': g.drops_both_count, 'bound': NULL, 'dir': NULL},
                {'measure': 'drops_diff', 'value': abs(g.drops_model - g.drops_testbed),
                 'bound': greatest(0.02 * g.drops_testbed, 3), 'dir': 'max'}]
               || CASE WHEN l.slots THEN
                      [{'measure': 'delay_ks', 'value': ks.delay_ks, 'bound': 0.1, 'dir': 'max'}]
                  ELSE
                      [{'measure': 'within_100us', 'value': g.within_100us, 'bound': 0.99, 'dir': 'min'},
                       {'measure': 'drops_both',
                        'value': CASE WHEN g.drops_testbed > 0 THEN g.drops_both_count / g.drops_testbed END,
                        'bound': CASE WHEN g.drops_testbed > 0 THEN 0.95 END, 'dir': 'min'}] END
                   AS ms
        FROM g LEFT JOIN link l ON l.k = g.k AND l.node = g.node
        LEFT JOIN ks ON ks.cell = g.cell AND ks.seed = g.seed AND ks.k = g.k AND ks.node = g.node
                     AND ks.peer IS NOT DISTINCT FROM g.peer),
    rs AS (
        SELECT cell, seed, k, node, peer, role, link_spec, x.measure, x.value, x.bound,
               CASE WHEN x.bound IS NULL OR x.dir IS NULL THEN NULL
                    WHEN x.dir = 'max' THEN x.value <= x.bound
                    ELSE x.value >= x.bound END AS pass
        FROM m, unnest(ms) AS u(x))
    SELECT * FROM rs
    UNION ALL
    SELECT cell, seed, k, node, peer, role, link_spec, 'pass', NULL, NULL, bool_and(pass)
    FROM rs WHERE pass IS NOT NULL GROUP BY ALL
    ORDER BY cell, seed, node, peer NULLS FIRST, measure;

-- Each run's timers of a side (`side`, as side_window_of takes it; the
-- timers table, TIMER_LOG) that fired in its window (side_window_of: by
-- default its stream from 10 s) and were armed for a delay of 0 or more
-- (one armed for a deadline already past says nothing of a timer's
-- lateness), by their node's kind (the hosts table's) and their source,
-- and with by_delay by the delay they were armed for in whole ms
-- (delay_ms; NULL without): the run's k and cell (jobs.stored_cell: its
-- repeats share it), nodes, timers (those with a lateness; missing,
-- those without, which count in nothing else), the shares of their
-- lateness in whole ms, 0, 1, 2 and 3 or more (ms0 .. ms3; a negative
-- lateness, a clock behind the deadline's, reads as 0), its mean and its
-- p99 in ms (mean_ms, p99_ms: sketch_quantile's, of the lateness as
-- measured, a negative one as 0). Beside the logged sources, a node's hold
-- starts (source `hold`, delay_ms NULL): for each of its frame writer's
-- writes (source `writer`) due in the window off the whole second (a
-- testbed node's line timer runs in the period of each second's ms 0, and
-- stalls its page), the earliest first poll of its host pacer (source
-- `pacer`) armed from the write's due ms to 20 ms past it: the arming past
-- that ms as its lateness, so its shares are the hold start's whole ms
-- past the period's. A poll's record says whether it is a re-poll
-- (`repoll`): a first poll is one whose `repoll` is false, armed by the
-- check its host refused. A poll recorded before polls said so (its
-- `repoll` NULL, as every poll of a catalog whose timers lack the column)
-- is told by time: a poll that fires re-arms at most one, its writer's
-- re-poll, within 20 µs (a model's at once), so of the polls a node's run
-- armed at one µs, as many as polls armed before it fired in the 20 µs to
-- it are re-polls and the rest first polls: a µs at which it armed more
-- holds a first poll, one that fires as it is armed too. That rule reads a
-- hold whose first poll is armed in the 20 µs to another's fire that freed
-- its writer (and re-armed none) as that poll's re-poll, and a re-poll
-- armed more than 20 µs past its poll's fire as a first poll.
-- needs: timers hosts jobs.env jobs.stored_cell
CREATE OR REPLACE MACRO timer_runs_of(side, lo_s := 10, hi_s := -1, by_delay := false) AS TABLE
    WITH w AS (FROM side_window_of(side, 'timer_runs_of', lo_s := lo_s, hi_s := hi_s)),
    lt AS (
        SELECT t.k, j.stored_cell AS cell, t.node, t.source, h.kind,
               CASE WHEN by_delay THEN t.requested_us // 1000 END AS delay_ms,
               CASE WHEN t.late_us IS NOT NULL THEN greatest(t.late_us, 0) END AS late_us
        FROM timers t JOIN w USING (k, src) JOIN hosts h USING (k, src, node) JOIN jobs j ON j.k = t.k
        WHERE t.requested_us >= 0 AND t.t_us >= w.lo * 1000000 AND t.t_us < w.hi * 1000000),
    -- The column NULL where the catalog's timers lack it.
    pp AS (SELECT t.k, t.src, t.node, t.n, t.t_us, t.armed_us, t.repoll
           FROM (FROM timers UNION ALL BY NAME SELECT NULL::BOOLEAN AS repoll WHERE false) t
           SEMI JOIN w USING (k, src)
           WHERE t.source = 'pacer'),
    po AS (FROM pp WHERE repoll IS NULL),
    ar AS (SELECT k, src, node, armed_us, count(*) AS arms FROM po GROUP BY ALL),
    fp AS (
        SELECT k, src, node, armed_us FROM pp WHERE NOT repoll
        UNION ALL
        SELECT ar.k, ar.src, ar.node, ar.armed_us
        FROM ar LEFT JOIN po y ON y.k = ar.k AND y.src = ar.src AND y.node = ar.node
                               AND y.t_us BETWEEN ar.armed_us - 20 AND ar.armed_us AND y.armed_us < ar.armed_us
        GROUP BY ar.k, ar.src, ar.node, ar.armed_us, ar.arms
        HAVING ar.arms > count(y.n)),
    wr AS (
        SELECT t.k, t.src, t.node, t.deadline_us // 1000 AS q FROM timers t JOIN w USING (k, src)
        WHERE t.source = 'writer' AND t.deadline_us % 1000000 <> 0 AND t.deadline_us >= w.lo * 1000000
          AND t.deadline_us < w.hi * 1000000),
    hd AS (
        SELECT wr.k, wr.src, wr.node, min(fp.armed_us) - wr.q * 1000 AS late_us
        FROM wr JOIN fp ON fp.k = wr.k AND fp.src = wr.src AND fp.node = wr.node AND fp.armed_us >= wr.q * 1000
                           AND fp.armed_us < wr.q * 1000 + 20000
        GROUP BY wr.k, wr.src, wr.node, wr.q),
    t AS (
        FROM lt
        UNION ALL
        SELECT hd.k, j.stored_cell, hd.node, 'hold', h.kind, NULL::BIGINT, greatest(hd.late_us, 0)
        FROM hd JOIN hosts h USING (k, src, node) JOIN jobs j ON j.k = hd.k)
    SELECT kind, source, delay_ms, k, any_value(cell) AS cell, count(DISTINCT node) AS nodes,
           count(late_us) AS timers, count(*) - count(late_us) AS missing,
           avg((late_us < 1000)::INT) AS ms0, avg((late_us >= 1000 AND late_us < 2000)::INT) AS ms1,
           avg((late_us >= 2000 AND late_us < 3000)::INT) AS ms2, avg((late_us >= 3000)::INT) AS ms3,
           avg(late_us) / 1000 AS mean_ms, sketch_quantile(late_us, 99) / 1000 AS p99_ms
    FROM t GROUP BY kind, source, delay_ms, k;

-- A side's timers by kind and source (and with by_delay, delay), from its
-- runs' (timer_runs_of): runs, nodes, timers, missing, the shares of 0, 1,
-- 2 and 3+ ms late (late_ms0 .. late_ms3), mean_ms and p99_ms, each the
-- mean over the runs (a run weighs as any other, however many timers it
-- fired, so a side of cells repeated alike weighs its cells alike), and
-- the side's repeat spread of the mean and the p99 (mean_spread_ms,
-- p99_spread_ms): each cell's range over its repeats (its runs' largest
-- less their smallest), the mean over the cells of two runs or more; NULL
-- with none. The hold starts' rows (source `hold`) take only the runs of
-- `min_holds` holds or more (10), in their spread too: a run's holds are
-- the periods its host held, which a load can leave a handful of, and a
-- run of n holds reads a share to within 0.5/√n (its binomial standard
-- error at a share of a half), 0.16 at 10 and 0.5 at one, so a run of a
-- few, weighed as one of hundreds, would carry its row. Weighing each hold
-- alike instead would weigh a side's cells by the holds their load leaves,
-- not alike. Each mean over the runs or the cells is compensated_sum's of
-- a list ordered by the run (k) or the cell, over its count, so a query
-- gives the same bits every time: DuckDB's avg adds in the order its
-- threads meet the rows, and timer_fit_spread_of's distance, bounds and
-- pass read these.
-- needs: timers hosts jobs.env jobs.stored_cell
CREATE OR REPLACE MACRO timer_shares_of(side, lo_s := 10, hi_s := -1, by_delay := false, min_holds := 10) AS TABLE
    WITH r AS (FROM timer_runs_of(side, lo_s := lo_s, hi_s := hi_s, by_delay := by_delay)
               WHERE source <> 'hold' OR timers >= min_holds),
    c AS (
        SELECT kind, source, delay_ms, cell, max(mean_ms) - min(mean_ms) AS mean_range,
               max(p99_ms) - min(p99_ms) AS p99_range
        FROM r WHERE timers > 0 GROUP BY ALL HAVING count(*) > 1),
    s AS (
        SELECT kind, source, delay_ms,
               compensated_sum(list(mean_range ORDER BY cell) FILTER (WHERE mean_range IS NOT NULL))
                   / count(mean_range) AS mean_spread_ms,
               compensated_sum(list(p99_range ORDER BY cell) FILTER (WHERE p99_range IS NOT NULL))
                   / count(p99_range) AS p99_spread_ms
        FROM c GROUP BY ALL),
    p AS (
        SELECT kind, source, delay_ms, count(*) FILTER (WHERE timers > 0) AS runs, sum(nodes)::BIGINT AS nodes,
               sum(timers)::BIGINT AS timers, sum(missing)::BIGINT AS missing,
               compensated_sum(list(ms0 ORDER BY k) FILTER (WHERE ms0 IS NOT NULL)) / count(ms0) AS late_ms0,
               compensated_sum(list(ms1 ORDER BY k) FILTER (WHERE ms1 IS NOT NULL)) / count(ms1) AS late_ms1,
               compensated_sum(list(ms2 ORDER BY k) FILTER (WHERE ms2 IS NOT NULL)) / count(ms2) AS late_ms2,
               compensated_sum(list(ms3 ORDER BY k) FILTER (WHERE ms3 IS NOT NULL)) / count(ms3) AS late_ms3,
               compensated_sum(list(mean_ms ORDER BY k) FILTER (WHERE mean_ms IS NOT NULL))
                   / count(mean_ms) AS mean_ms,
               compensated_sum(list(p99_ms ORDER BY k) FILTER (WHERE p99_ms IS NOT NULL))
                   / count(p99_ms) AS p99_ms
        FROM r GROUP BY ALL)
    SELECT p.*, s.mean_spread_ms, s.p99_spread_ms
    FROM p LEFT JOIN s ON p.kind = s.kind AND p.source = s.source AND p.delay_ms IS NOT DISTINCT FROM s.delay_ms;

-- A model's timer lateness against the testbed's (the timer bench): each
-- kind, source (timer_runs_of's: the hold start's among them, `hold`; and
-- with by_delay, delay) either side has, `a_side` the model's runs (a
-- twin's) and `b_side` the testbed's, over the same windows and holds
-- (timer_shares_of, its min_holds): each side's runs and timers, its
-- shares of 0, 1, 2 and 3+ ms late (a_ms0 .. a_ms3, b_ms0 .. b_ms3), its
-- mean and p99 lateness in ms; the shares' total-variation distance (tv:
-- half the sum of their differences) with its bound, the plan's 0.05; the
-- means' and p99s' differences (b less a) with theirs, by the plan's
-- general rule: the testbed's own repeat spread (timer_shares_of's
-- mean_spread_ms and p99_spread_ms of the runs of `spread_side`, its
-- repeats; none counts as 0) plus a floor, mean_floor 0.1 ms (a tenth of
-- the ms the deadlines' clocks count) and p99_floor 1 ms (one such ms);
-- and pass, all three within their bounds. A source the model keeps no
-- rows of (`unmodelled`, joined by commas: the testbed's record timer) has
-- the testbed's numbers alone, its checks and pass NULL; any other kind
-- and source one side lacks fails. A held-out score names as spread_side
-- the testbed runs whose repeats measure it, its b_side holding one repeat
-- of each cell; timer_fit_of takes b_side's own.
-- needs: timers hosts jobs.env jobs.stored_cell
CREATE OR REPLACE MACRO timer_fit_spread_of(a_side, b_side, spread_side, lo_s := 10, hi_s := -1,
                                            by_delay := false, bound := 0.05, mean_floor := 0.1,
                                            p99_floor := 1.0, unmodelled := 'record', min_holds := 10) AS TABLE
    WITH a AS (FROM timer_shares_of(a_side, lo_s := lo_s, hi_s := hi_s, by_delay := by_delay, min_holds := min_holds)),
    b AS (FROM timer_shares_of(b_side, lo_s := lo_s, hi_s := hi_s, by_delay := by_delay, min_holds := min_holds)),
    sp AS (FROM timer_shares_of(spread_side, lo_s := lo_s, hi_s := hi_s, by_delay := by_delay,
                                min_holds := min_holds)),
    f AS (
        SELECT coalesce(a.kind, b.kind) AS kind, coalesce(a.source, b.source) AS source,
               coalesce(a.delay_ms, b.delay_ms) AS delay_ms, a.runs AS a_runs, b.runs AS b_runs,
               a.timers AS a_timers, b.timers AS b_timers,
               a.late_ms0 AS a_ms0, a.late_ms1 AS a_ms1, a.late_ms2 AS a_ms2, a.late_ms3 AS a_ms3,
               b.late_ms0 AS b_ms0, b.late_ms1 AS b_ms1, b.late_ms2 AS b_ms2, b.late_ms3 AS b_ms3,
               a.mean_ms AS a_mean_ms, b.mean_ms AS b_mean_ms, a.p99_ms AS a_p99_ms, b.p99_ms AS b_p99_ms,
               (abs(a.late_ms0 - b.late_ms0) + abs(a.late_ms1 - b.late_ms1) + abs(a.late_ms2 - b.late_ms2)
                + abs(a.late_ms3 - b.late_ms3)) / 2 AS tv,
               b.mean_ms - a.mean_ms AS mean_diff_ms, b.p99_ms - a.p99_ms AS p99_diff_ms,
               coalesce(sp.mean_spread_ms, 0) + mean_floor AS mean_bound,
               coalesce(sp.p99_spread_ms, 0) + p99_floor AS p99_bound,
               a.kind IS NULL AND list_contains(string_split(unmodelled, ','), b.source) AS expected
        FROM a FULL JOIN b ON a.kind = b.kind AND a.source = b.source
                              AND a.delay_ms IS NOT DISTINCT FROM b.delay_ms
        LEFT JOIN sp ON sp.kind = coalesce(a.kind, b.kind) AND sp.source = coalesce(a.source, b.source)
                        AND sp.delay_ms IS NOT DISTINCT FROM coalesce(a.delay_ms, b.delay_ms))
    SELECT * EXCLUDE (expected, mean_bound, p99_bound), bound::DOUBLE AS bound, mean_bound::DOUBLE AS mean_bound,
           p99_bound::DOUBLE AS p99_bound,
           CASE WHEN expected THEN NULL
                ELSE coalesce(tv <= bound AND abs(mean_diff_ms) <= mean_bound AND abs(p99_diff_ms) <= p99_bound,
                              false) END AS pass
    FROM f ORDER BY kind, source, delay_ms;

-- timer_fit_spread_of with the testbed's repeat spread from b_side's own
-- runs, as the plan's rule has it.
-- needs: timers hosts jobs.env jobs.stored_cell
CREATE OR REPLACE MACRO timer_fit_of(a_side, b_side, lo_s := 10, hi_s := -1, by_delay := false,
                                     bound := 0.05, mean_floor := 0.1, p99_floor := 1.0,
                                     unmodelled := 'record', min_holds := 10) AS TABLE
    FROM timer_fit_spread_of(a_side, b_side, b_side, lo_s := lo_s, hi_s := hi_s, by_delay := by_delay,
                             bound := bound, mean_floor := mean_floor, p99_floor := p99_floor,
                             unmodelled := unmodelled, min_holds := min_holds);

-- The seed's allocation checks over a side's runs (`side`, as
-- side_window_of takes it; seed_decisions, SPEC): each check of a
-- window's phase check in the run's window, and its step from the
-- check before it of the seed's stream. A check is due a second after
-- the pass that ran the last one, and runs at the first pass then, so a
-- step of 1050 to 1150 ms (`slipped`) is one that waited out the next
-- 100-ms tick, the rest of those from 950 ms (`on_time`) one that
-- didn't. By the seed's kind (the hosts table's): runs, steps (on_time
-- and slipped, summed over the runs), others (steps outside both), and
-- slipped_share, the side's slipped over its steps.
-- needs: seed_decisions hosts jobs.env
CREATE OR REPLACE MACRO alloc_steps_of(side, lo_s := 10, hi_s := -1) AS TABLE
    WITH w AS (FROM side_window_of(side, 'alloc_steps_of', lo_s := lo_s, hi_s := hi_s)),
    c AS (
        SELECT d.k, d.node, h.kind, d.t_ms, w.lo, w.hi,
               d.t_ms - lag(d.t_ms) OVER (PARTITION BY d.k, d.node, d.stream ORDER BY d.n) AS step_ms
        FROM seed_decisions d JOIN w USING (k, src) JOIN hosts h USING (k, src, node)
        WHERE d.kind = 'window' AND d.why = 'check'),
    s AS (FROM c WHERE step_ms IS NOT NULL AND t_ms >= lo * 1000 AND t_ms < hi * 1000),
    r AS (
        SELECT kind, k, count(*) FILTER (WHERE step_ms >= 950 AND step_ms < 1050) AS on_time,
               count(*) FILTER (WHERE step_ms >= 1050 AND step_ms < 1150) AS slipped,
               count(*) FILTER (WHERE step_ms < 950 OR step_ms >= 1150) AS others
        FROM s GROUP BY ALL)
    SELECT kind, count(*) AS runs, sum(on_time)::BIGINT AS on_time, sum(slipped)::BIGINT AS slipped,
           sum(others)::BIGINT AS others, sum(slipped) / sum(on_time + slipped) AS slipped_share
    FROM r WHERE on_time + slipped > 0 GROUP BY ALL;

-- A model's allocation-check steps against the testbed's (the timer
-- bench's second rule): each seed kind either side has, `a_side` the
-- model's runs and `b_side` the testbed's (alloc_steps_of): each side's
-- runs, steps and slipped share; diff (b less a); se, the difference's
-- binomial standard error (sqrt(a(1 - a)/a_steps + b(1 - b)/b_steps));
-- lo and hi, diff less and plus 2 se; allowance, the larger of the bound
-- (the plan's 5 points) and 2 se, so two sides of one share fail at
-- most about one time in twenty however few their steps; and pass,
-- |diff| within it. A kind one side lacks fails.
-- needs: seed_decisions hosts jobs.env
CREATE OR REPLACE MACRO alloc_step_fit_of(a_side, b_side, lo_s := 10, hi_s := -1, bound := 0.05) AS TABLE
    WITH a AS (FROM alloc_steps_of(a_side, lo_s := lo_s, hi_s := hi_s)),
    b AS (FROM alloc_steps_of(b_side, lo_s := lo_s, hi_s := hi_s)),
    f AS (
        SELECT coalesce(a.kind, b.kind) AS kind, a.runs AS a_runs, b.runs AS b_runs,
               a.on_time + a.slipped AS a_steps, b.on_time + b.slipped AS b_steps,
               a.slipped_share AS a_share, b.slipped_share AS b_share, b.slipped_share - a.slipped_share AS diff,
               sqrt(a.slipped_share * (1 - a.slipped_share) / (a.on_time + a.slipped)
                    + b.slipped_share * (1 - b.slipped_share) / (b.on_time + b.slipped)) AS se
        FROM a FULL JOIN b ON a.kind = b.kind)
    SELECT kind, a_runs, b_runs, a_steps, b_steps, a_share, b_share, diff, se, diff - 2 * se AS lo,
           diff + 2 * se AS hi, bound::DOUBLE AS bound, greatest(bound, 2 * se) AS allowance,
           coalesce(abs(diff) <= greatest(bound, 2 * se), false) AS pass
    FROM f ORDER BY kind;

-- The bench's log tables (bench_logs') this catalog lacks, a row each
-- (tbl), none where it holds them all (catalog.needed's fallback, a row
-- naming each of the needs below the catalog lacks).
-- needs: packets seed_sends link_writes link_reads link_samples sctp_events
-- else lacking: tbl
CREATE OR REPLACE MACRO bench_lacking() AS TABLE SELECT NULL::VARCHAR AS tbl WHERE false;

-- The log tables the bench macros read (write_stages_of's, sctp_stages_of's
-- and their fits'), which a run holds only with its log on, a row each:
-- tbl, knob (the sim's setting that keeps it), setting (run.sh's, a testbed
-- run's), held (this catalog holds the table: bench_lacking doesn't name
-- it) and kept_by, a caveat's reasons a catalog may lack the table: the
-- two settings, or an index older than the lab's registration of it
-- (store_host.TABLES). A reading of a table the catalog lacks has no
-- run's log to read on any side, rather than a side holding none of it,
-- and its caveat says so: 'this catalog holds no ' and those of its
-- tables, each kept_by's joined by ' or ' and followed by it in brackets,
-- joined by ' or '.
CREATE OR REPLACE MACRO bench_logs() AS TABLE
    SELECT t.tbl, t.knob, t.setting, t.tbl NOT IN (SELECT tbl FROM bench_lacking()) AS held,
           'a testbed run''s ' || t.setting || ', a sim''s ' || t.knob
               || ', or an index older than the lab''s registration of it' AS kept_by
    FROM (VALUES ('packets', 'STRIMS_SIM_PACKET_LOG', 'PCAP=1'), ('seed_sends', 'STRIMS_SIM_SPEC', 'SPEC=1'),
                 ('link_writes', 'STRIMS_SIM_LINK_LOG', 'LINK_LOG'), ('link_reads', 'STRIMS_SIM_LINK_LOG', 'LINK_LOG'),
                 ('link_samples', 'STRIMS_SIM_LINK_LOG', 'LINK_LOG'),
                 ('sctp_events', 'STRIMS_SIM_TRACE_SCTP', 'TRACE_SCTP')) AS t(tbl, knob, setting);

-- The write path bench's stages (write_stages_of's) with the log tables
-- each reads (bench_logs'), a row per stage and table: write_stages_of's
-- caveats and write_fit_of's check of the model's runs take it.
CREATE OR REPLACE MACRO write_stage_tables() AS TABLE
    SELECT t.stage, u.tbl
    FROM (VALUES ('1 push: runner', ['seed_sends']), ('1 push: held', ['seed_sends']),
                 ('1 push: released 6-8 ms', ['seed_sends']), ('2 driver queue', ['link_writes']),
                 ('3 held: channel', ['link_writes']), ('4 held: host', ['link_writes']),
                 ('5 notsent', ['link_writes']), ('5 unheld', ['link_writes']),
                 ('6 low reading', ['link_samples']), ('7 done to read', ['link_writes', 'link_reads']),
                 ('7a empty: to first packet', ['link_writes', 'link_reads', 'packets']),
                 ('7b empty: packet to arrival', ['link_writes', 'link_reads', 'packets']),
                 ('7c empty: arrival to read', ['link_writes', 'link_reads', 'packets']),
                 ('8 read to take', ['link_writes', 'link_reads'])) AS t(stage, tbls),
         unnest(t.tbls) AS u(tbl);

-- The log table (bench_logs') that the SCTP bench's reading `reading`
-- (sctp_stages_of's) reads, by its number; NULL for the bins' queue
-- drops, which read none: sctp_stages_of's caveats and sctp_fit_of's
-- check of the model's runs take it.
CREATE OR REPLACE MACRO sctp_reading_table(reading) AS
    CASE WHEN split_part(reading, ' ', 1) IN ('1', '3', '4', '5', '12') THEN 'packets'
         WHEN split_part(reading, ' ', 1) = '2' THEN 'link_writes'
         WHEN split_part(reading, ' ', 1) IN ('7', '8', '9', '10', '11') THEN 'sctp_events' END;

-- The bench macros' packets: the table's rows, or in a catalog without it
-- none, of the columns they read (bench_logs).
-- needs: packets
-- else none: k VARCHAR, src VARCHAR, node BIGINT, n BIGINT, peer BIGINT, t_us BIGINT, arrived_us BIGINT
-- else none: lost VARCHAR, kind VARCHAR, ip_bytes BIGINT, sent_us BIGINT
CREATE OR REPLACE MACRO packets_or_none() AS TABLE FROM packets;

-- The testbed runs of `side` (structs with a `k`) whose node `at_node`'s
-- packets were folded with each t_us at its entry into the node's queue,
-- its egress delay (hosts.delay_us) after its offer, as testbed_tables
-- folded them before t_us was the offer: k, src and that delay, which the
-- bench macros take off those t_us. A fold of the offer has each packet
-- the node's link carried leave at least that delay after its t_us (the
-- delay is ahead of the queue); one of the entry has packets that left
-- sooner. A side of no runs fails, naming `who`.
-- needs: hosts jobs.sim
CREATE OR REPLACE MACRO entry_folds_of(side, at_node, who := 'entry_folds_of') AS TABLE
    SELECT x.k, x.src, any_value(h.delay_us) AS delay_us
    FROM packets_or_none() x
    JOIN (SELECT DISTINCT w.k, w.src FROM side_window_of(side, who) w JOIN jobs b USING (k, src)
          WHERE b.sim = 'testbed') j USING (k, src)
    JOIN hosts h ON h.k = x.k AND h.src = x.src AND h.node = x.node
    WHERE x.node = at_node AND x.sent_us IS NOT NULL AND h.delay_us > 0
    GROUP BY x.k, x.src HAVING min(x.sent_us - x.t_us) < any_value(h.delay_us);

-- The bench macros' seed_sends: the table's rows, or in a catalog without
-- it none, of the columns they read (bench_logs).
-- needs: seed_sends
-- else none: k VARCHAR, src VARCHAR, node BIGINT, how VARCHAR, fate VARCHAR, t_ms BIGINT, queued_ms BIGINT
CREATE OR REPLACE MACRO seed_sends_or_none() AS TABLE FROM seed_sends;

-- The bench macros' link_writes: the table's rows, or in a catalog without
-- it none, of the columns they read (bench_logs).
-- needs: link_writes
-- else none: k VARCHAR, src VARCHAR, node BIGINT, peer BIGINT, link BIGINT, off BIGINT, bytes BIGINT
-- else none: t_us BIGINT, queued_us BIGINT, done_us BIGINT, unsent_before BIGINT, wait VARCHAR, kind VARCHAR
CREATE OR REPLACE MACRO link_writes_or_none() AS TABLE FROM link_writes;

-- The bench macros' link_reads: the table's rows, or in a catalog without
-- it none, of the columns they read (bench_logs).
-- needs: link_reads
-- else none: k VARCHAR, src VARCHAR, node BIGINT, peer BIGINT, link BIGINT, off BIGINT, bytes BIGINT
-- else none: t_us BIGINT, taken_us BIGINT
CREATE OR REPLACE MACRO link_reads_or_none() AS TABLE FROM link_reads;

-- The bench macros' link_samples: the table's rows, or in a catalog
-- without it none, of the columns they read (bench_logs).
-- needs: link_samples
-- else none: k VARCHAR, src VARCHAR, node BIGINT, t_us BIGINT, cause VARCHAR, buffered_bytes BIGINT
CREATE OR REPLACE MACRO link_samples_or_none() AS TABLE FROM link_samples;

-- The bench macros' sctp_events: the table's rows, or in a catalog without
-- it none, of the columns they read (bench_logs).
-- needs: sctp_events
-- else none: k VARCHAR, src VARCHAR, node BIGINT, peer BIGINT, link BIGINT, n BIGINT, t_us BIGINT
-- else none: dir VARCHAR, what VARCHAR, chunks BIGINT, tsn_lo BIGINT, tsn_hi BIGINT, flight_bytes BIGINT
-- else none: cum_tsn BIGINT
CREATE OR REPLACE MACRO sctp_events_or_none() AS TABLE FROM sctp_events;

-- The write path bench's stages (C4) of a side's runs (`side`, as
-- side_window_of takes it: testbed_side's, or a twin's jobs) at node
-- `at_node` (the seed by default), each run over its window
-- (side_window_of's: [lo_s, hi_s) s of its stream, by default from 20 s to
-- its stream's end, its SECS): a row per run (k), with its source's sim,
-- and stage: the stage's values n, and their p50 and p90
-- (sketch_quantile's), in ms but stage 6's, in bytes. The stages:
-- - `1 push: runner`: each push the node wrote (seed_sends: how 'push',
--   fate 'written'), queued_ms to t_ms. A push's time in its link's writes
--   isn't read: the tables keep no push's place in its link's stream, and
--   the bytes the node's sends wrote can't stand for it (on the bench's
--   testbed runs a link's stream holds 9-12 bytes a send more than they
--   do, by link and run: some three of its writes by 20 s);
-- - `1 push: held`: of those, each written 2 ms or more after it was
--   queued (past its period's round-robin pass, a hold's release), queued
--   off the whole second (a testbed node's line timer runs in the period
--   of each second's ms 0, and stalls its page), queued_ms to t_ms; and
--   `1 push: released 6-8 ms`, the share of them written 6 to 8 ms after
--   they were queued (a hold's first poll a ms or more late or begun past
--   its period's ms), a value a run (n its held pushes, p50 and p90 the
--   share). seed_sends keeps whole ms of finer clocks on both sides (a
--   testbed node's, the sim's 250 µs step), so these cuts take a wait up
--   to a ms either side of them alike on both;
-- - each write of the node's links (link_writes): `2 driver queue`,
--   queued_us to t_us; `3 held: channel`, `4 held: host`, `5 notsent` (a
--   TCP socket's mark) and `5 unheld`, t_us to done_us, by its wait;
-- - `6 low reading`: the buffered amount each `bufferedamountlow` read
--   (link_samples, cause 'low');
-- - `7 done to read`: a write's done_us to the peer's read of its last
--   byte (link_reads by the link's byte offsets: the read whose off +
--   bytes first reaches the write's); and of a write into an empty data
--   channel (unsent_before 0, kind 'webrtc') the next data packet to the
--   peer the node's uplink was offered after the write was done, which
--   carries its first bytes (a datagram's packets keep no offset of its
--   channel's stream, so none is found by its bytes): the first at or
--   after the done, and of those offered at that µs (a message's packets
--   share theirs) the first its queue took, the least n: `7a empty: to
--   first packet`, `7b empty: packet to arrival`,
--   `7c empty: arrival to read`;
-- - `8 read to take`: the peer's read's t_us to its node task's take of
--   it (taken_us).
-- A stage of a table this catalog lacks (bench_logs': seed_sends, without
-- SPEC=1 runs or STRIMS_SIM_SPEC twins; link_*, LINK_LOG; packets for
-- 7a-c, PCAP=1) has a row a run of no values (n, p50 and p90 NULL) whose
-- `caveat` names the tables and their settings; the others' caveat is
-- NULL, and they score from the tables the catalog holds.
-- needs: hosts jobs.sim jobs.env
CREATE OR REPLACE MACRO write_stages_of(side, at_node := 0, lo_s := 20, hi_s := -1) AS TABLE
    WITH j AS (
        SELECT DISTINCT w.k, w.src, w.lo * 1000000 AS lo_us, w.hi * 1000000 AS hi_us, b.sim
        FROM side_window_of(side, 'write_stages_of', lo_s := lo_s, hi_s := hi_s) w JOIN jobs b USING (k, src)),
    w AS (
        SELECT x.* FROM link_writes_or_none() x JOIN j USING (k, src)
        WHERE x.node = at_node AND x.t_us >= j.lo_us AND x.t_us < j.hi_us),
    r AS (SELECT x.* FROM link_reads_or_none() x JOIN j USING (k, src) WHERE x.peer = at_node),
    arr AS (
        SELECT w.k, w.peer, w.link, w.off, w.done_us, w.unsent_before, w.kind, r.t_us AS read_us, r.taken_us
        FROM w ASOF JOIN r ON w.k = r.k AND r.node = w.peer AND r.link = w.link
            AND r.off + r.bytes >= w.off + w.bytes),
    p AS (
        SELECT x.k, (x.t_ms - x.queued_ms)::DOUBLE AS v, x.queued_ms
        FROM seed_sends_or_none() x JOIN j USING (k, src)
        WHERE x.node = at_node AND x.how = 'push' AND x.fate = 'written'
          AND x.t_ms * 1000 >= j.lo_us AND x.t_ms * 1000 < j.hi_us),
    hp AS (SELECT k, v FROM p WHERE v >= 2 AND queued_ms % 1000 <> 0),
    hs AS (SELECT k, count(*) AS n, avg((v BETWEEN 6 AND 8)::INT) AS share FROM hp GROUP BY k),
    lw AS (
        SELECT x.k, x.buffered_bytes FROM link_samples_or_none() x JOIN j USING (k, src)
        WHERE x.node = at_node AND x.cause = 'low' AND x.t_us >= j.lo_us AND x.t_us < j.hi_us),
    pk AS (
        SELECT x.k, x.peer, x.t_us - coalesce(e.delay_us, 0) AS t_us, x.arrived_us
        FROM packets_or_none() x JOIN j USING (k, src)
        LEFT JOIN entry_folds_of(side, at_node, who := 'write_stages_of') e ON e.k = x.k AND e.src = x.src
        WHERE x.node = at_node AND x.kind IN ('data', 'data_sack') AND x.lost IS NULL
        QUALIFY row_number() OVER (PARTITION BY x.k, x.peer, x.t_us ORDER BY x.n) = 1),
    fp AS (
        SELECT a.k, a.done_us, a.read_us, pk.t_us AS pkt_us, pk.arrived_us
        FROM (SELECT * FROM arr WHERE unsent_before = 0 AND kind = 'webrtc') a
        ASOF JOIN pk ON a.k = pk.k AND a.peer = pk.peer AND pk.t_us >= a.done_us),
    st AS (
        SELECT k, '1 push: runner' AS stage, v FROM p
        UNION ALL SELECT k, '1 push: held', v FROM hp
        UNION ALL SELECT k, '2 driver queue', (t_us - queued_us) / 1000.0 FROM w
        UNION ALL SELECT k, CASE wait WHEN 'channel' THEN '3 held: channel' WHEN 'host' THEN '4 held: host'
                                      WHEN 'notsent' THEN '5 notsent' ELSE '5 unheld' END,
                         (done_us - t_us) / 1000.0 FROM w
        UNION ALL SELECT k, '6 low reading', buffered_bytes::DOUBLE FROM lw
        UNION ALL SELECT k, '7 done to read', (read_us - done_us) / 1000.0 FROM arr
        UNION ALL SELECT k, '7a empty: to first packet', (pkt_us - done_us) / 1000.0 FROM fp
        UNION ALL SELECT k, '7b empty: packet to arrival', (arrived_us - pkt_us) / 1000.0 FROM fp
            WHERE arrived_us IS NOT NULL
        UNION ALL SELECT k, '7c empty: arrival to read', (read_us - arrived_us) / 1000.0 FROM fp
            WHERE arrived_us IS NOT NULL
        UNION ALL SELECT k, '8 read to take', (taken_us - read_us) / 1000.0 FROM arr WHERE taken_us IS NOT NULL),
    -- Each stage with the tables it reads, and the stages of a table the
    -- catalog lacks, with their caveats.
    sd AS (FROM write_stage_tables()),
    gone AS (
        SELECT stage, 'this catalog holds no ' || string_agg(tbls || ' (' || kept_by || ')', ' or ' ORDER BY tbls)
                   AS caveat
        FROM (SELECT sd.stage, l.kept_by, string_agg(l.tbl, ' or ' ORDER BY l.tbl) AS tbls
              FROM sd JOIN bench_logs() l USING (tbl) WHERE NOT l.held GROUP BY sd.stage, l.kept_by)
        GROUP BY stage),
    jk AS (SELECT DISTINCT k, sim FROM j)
    SELECT st.k, jk.sim, st.stage, count(*) AS n, sketch_quantile(v, 50) AS p50, sketch_quantile(v, 90) AS p90,
           NULL::VARCHAR AS caveat
    FROM st JOIN jk USING (k) GROUP BY st.k, jk.sim, st.stage
    UNION ALL
    SELECT hs.k, jk.sim, '1 push: released 6-8 ms', hs.n, hs.share, hs.share, NULL FROM hs JOIN jk USING (k)
    UNION ALL
    SELECT jk.k, jk.sim, gone.stage, NULL, NULL, NULL, gone.caveat FROM jk, gone;

-- The write path bench's pass (C4): a model's stages (`a_side`, a twin's
-- runs) against the testbed's (`b_side`), write_stages_of's over the same
-- window at the same node. A row per stage either side has: each side's
-- runs, the testbed's runs' p50s, p90s and counts in their order (b_p50s,
-- b_p90s, b_ns), the model's medians of them over its runs (a_p50, a_p90,
-- a_n: quantile_cont's), and passes, each the plan's rule (the testbed's
-- repeat range, widened by a floor): pass50 and pass90, the model's median
-- within the testbed's runs' range widened by `floor_ms` either side (a
-- byte stage's by floor_bytes, the share of `1 push: released 6-8 ms` by
-- floor_share: 0.05, the timer bench's distance bound, and about twice the
-- binomial standard error of a run's share at a few hundred held pushes:
-- twice it is 0.05 at 400, at a share of a half); for the holds and the
-- lows (stages 3, 4 and 6) pass_n, the model's median count a run within
-- the testbed's runs' range widened by counting noise at each end, twice a
-- Poisson count's standard deviation (2√n of the end's count), so a
-- stage's times pass only with about as many of them. `pass` is every one
-- of the stage's; a stage one side lacks fails. A stage the testbed's runs
-- have whose table none of the model's runs holds a row of at the node, in
-- its window or not (twins without its log: seed_sends, STRIMS_SIM_SPEC;
-- link_*, STRIMS_SIM_LINK_LOG; packets for 7a-c, STRIMS_SIM_PACKET_LOG),
-- fails the query, naming the table, the runs, the stages and the knob
-- (run.sh's setting where the runs are a testbed's), rather than score a
-- model side that is missing as a fail; a side of runs with the log and
-- without it reads the former's. A stage of a table this catalog lacks
-- altogether (write_stages_of's caveat: no run's log is there, on either
-- side) has a row of no values and no pass (pass NULL), its `caveat`
-- naming the tables and their settings; the others score from the tables
-- the catalog holds, their caveat NULL.
-- needs: hosts jobs.sim jobs.env
CREATE OR REPLACE MACRO write_fit_of(a_side, b_side, at_node := 0, lo_s := 20, hi_s := -1, floor_ms := 0.2,
                                     floor_bytes := 0, floor_share := 0.05) AS TABLE
    WITH sa AS MATERIALIZED (FROM write_stages_of(a_side, at_node := at_node, lo_s := lo_s, hi_s := hi_s)),
    a AS (
        SELECT stage, count(*) AS runs, quantile_cont(p50, 0.5) AS p50, quantile_cont(p90, 0.5) AS p90,
               quantile_cont(n, 0.5) AS n
        FROM sa WHERE caveat IS NULL GROUP BY stage),
    b AS (
        SELECT stage, count(*) AS runs, list(p50 ORDER BY k) AS p50s, list(p90 ORDER BY k) AS p90s,
               list(n ORDER BY k) AS ns, min(p50) AS lo50, max(p50) AS hi50, min(p90) AS lo90, max(p90) AS hi90,
               min(n) AS lo_n, max(n) AS hi_n
        FROM write_stages_of(b_side, at_node := at_node, lo_s := lo_s, hi_s := hi_s) WHERE caveat IS NULL
        GROUP BY stage),
    -- The stages of a table the catalog lacks, which neither side scores.
    cav AS (SELECT stage, any_value(caveat) AS caveat FROM sa WHERE caveat IS NOT NULL GROUP BY stage),
    f AS (
        SELECT coalesce(a.stage, b.stage) AS stage, a.runs AS a_runs, b.runs AS b_runs,
               b.p50s AS b_p50s, a.p50 AS a_p50, b.p90s AS b_p90s, a.p90 AS a_p90, b.ns AS b_ns, a.n AS a_n,
               CASE WHEN coalesce(a.stage, b.stage) LIKE '6 %' THEN floor_bytes
                    WHEN coalesce(a.stage, b.stage) LIKE '1 push: released%' THEN floor_share ELSE floor_ms END AS fl,
               b.lo50, b.hi50, b.lo90, b.hi90, b.lo_n, b.hi_n,
               coalesce(a.stage, b.stage)[1] IN ('3', '4', '6') AS counted
        FROM a FULL JOIN b USING (stage)),
    g AS (
        SELECT *, a_p50 BETWEEN lo50 - fl AND hi50 + fl AS pass50, a_p90 BETWEEN lo90 - fl AND hi90 + fl AS pass90,
               CASE WHEN counted THEN a_n BETWEEN lo_n - 2 * sqrt(lo_n) AND hi_n + 2 * sqrt(hi_n) END AS pass_n
        FROM f),
    -- The log tables the stages take that none of the model's runs holds
    -- a row of at the node, in their window or not (twins made without the
    -- log, testbed runs without its setting, runs whose log the cache
    -- lacks), each with the knob a sim's runs keep it by, or the setting a
    -- testbed's do.
    aw AS (
        SELECT DISTINCT w.k, w.src, j.sim
        FROM twin_window_of(from_json(to_json(a_side), '[{"k": "VARCHAR"}]')) w
        JOIN jobs j ON j.k = w.k AND j.src = w.src),
    held AS (
        SELECT 'seed_sends' AS tbl FROM seed_sends_or_none() x SEMI JOIN aw ON aw.k = x.k AND aw.src = x.src
        WHERE x.node = at_node
        UNION SELECT 'link_writes' FROM link_writes_or_none() x SEMI JOIN aw ON aw.k = x.k AND aw.src = x.src
        WHERE x.node = at_node
        UNION SELECT 'link_reads' FROM link_reads_or_none() x SEMI JOIN aw ON aw.k = x.k AND aw.src = x.src
        WHERE x.peer = at_node
        UNION SELECT 'link_samples' FROM link_samples_or_none() x SEMI JOIN aw ON aw.k = x.k AND aw.src = x.src
        WHERE x.node = at_node
        UNION SELECT 'packets' FROM packets_or_none() x SEMI JOIN aw ON aw.k = x.k AND aw.src = x.src
        WHERE x.node = at_node),
    lack AS (
        SELECT t.tbl, string_agg(aw.k, ', ' ORDER BY aw.k) AS runs,
               CASE WHEN bool_and(aw.sim <> 'testbed') THEN t.knob WHEN bool_and(aw.sim = 'testbed') THEN t.setting
                    ELSE t.knob || ' or ' || t.setting END AS how
        FROM aw CROSS JOIN bench_logs() t
        WHERE t.tbl NOT IN (SELECT tbl FROM held)
        GROUP BY t.tbl, t.knob, t.setting),
    -- Each such table with the stages of it the testbed's runs have: those
    -- have no model side.
    need AS (
        SELECT b.stage, t.tbl FROM b JOIN write_stage_tables() t USING (stage)),
    missing AS (
        SELECT string_agg(l.runs || ' hold no ' || l.tbl || ' rows at node ' || at_node || ' (' || l.how
                          || '), which ' || n.stages || ' read', ', and ' ORDER BY l.tbl) AS what
        FROM lack l JOIN (SELECT tbl, string_agg(stage, ', ' ORDER BY stage) AS stages FROM need GROUP BY tbl) n
            USING (tbl))
    SELECT stage, a_runs, b_runs, b_p50s, a_p50, pass50, b_p90s, a_p90, pass90, b_ns, a_n, pass_n,
           coalesce(pass50 AND pass90 AND (pass_n OR NOT counted), false) AS pass, NULL::VARCHAR AS caveat
    FROM g, missing
    WHERE CASE WHEN missing.what IS NULL THEN true
               ELSE error('write_fit_of: a_side''s runs ' || missing.what
                          || ': their model side is missing, not failed') END
    UNION ALL
    SELECT stage, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, caveat FROM cav
    ORDER BY stage;

-- The SCTP bench's readings (C3) of a side's runs (`side`, as
-- side_window_of takes it: testbed_side's, or a twin's jobs) at the seed
-- (node `at_node`, the first swarm's seed: the drops are bins' seed_drops)
-- and its peers, each run over its window (side_window_of's: by default
-- from 20 s to its stream's end): a row per run (k), with its source's sim,
-- reading and its source (`wire`, `writes` or `log`, the table it reads):
-- its values n, their p50 and p90 (sketch_quantile's), and for the counts
-- and the send gaps each value's share (dist: a list of {v, share}). A
-- per-run reading (6, 9) is one value a run, its p50 and p90 that value
-- and n its count. Each run of the side has its per-run readings, a run of
-- none of what they count reading 0. The readings, uncapped:
-- - from the wire (`packets`, PACKET_LOG; a testbed run's PCAP=1):
--   `1 one-way delay` (ms), each packet of DATA the seed offered a peer,
--   from its offer to reaching the peer (one lost has none): its t_us to
--   arrived_us; `3 packets a send opportunity,
--   <gap> µs`, at each gap, `short_gap_us` and `long_gap_us`, the seed's
--   trains of packets of DATA to a peer, each within the gap of the one
--   before and no other packet to the peer between; `4 drain` (ms) and `5 drain
--   rate` (bytes a ms), its busy spells to a peer, packets of DATA each
--   within `idle_us` of the last, from the first to the last and their IP
--   bytes over that time, spells of two packets or more; `12 send gaps`
--   (µs), from each packet of DATA the seed offered a peer to its next,
--   every gap, its dist in bins doubling from `gap_floor_us` (a bin's v
--   its lower edge, 0 for the gaps under it);
-- - from the bins: `6 queue drops`, the seed's uplink's drops a run;
-- - from the writes (`link_writes`, LINK_LOG): `2 buffered at write`
--   (bytes), the buffered amount each of the seed's writes to a data
--   channel read that nothing held;
-- - from the log (`sctp_events`, TRACE_SCTP): `7 packets a SACK`, at each
--   peer the packets of the seed's DATA it took since its last SACK, at
--   each SACK it sent (alone or on its DATA), a trailing run without one
--   left out; `8 SACK delay` (ms), from the last of those packets to its
--   SACK; `9 resends a drop`, the chunks the seed resent a run (a packet's
--   chunks less the new TSNs it took) over its drops (6), none without a
--   drop; `10 resend spacing`, the SACKs the seed took between two sends
--   of a resend packet's first TSN; `11 flight at sends` (bytes), the
--   seed's flight as each packet of DATA left it.
-- The bases: with the log off a testbed seed's back to back packets to a
-- peer enter its uplink 8-32 µs apart (what its host spends a packet; the
-- model's Chromium seed spends its host CPU's cost a packet,
-- STRIMS_SIM_CAL_PACKET_COST_US), its pauses between sends from 0.4 ms,
-- and few gaps fall between (the model's pauses keep off the valley at
-- its 250 µs step as at 1 ms, and its gaps are off the step's grid):
-- `short_gap_us` and `long_gap_us`, 100 and
-- 400 µs, are that valley's edges, both read as a train's count moves
-- with its gap (two gaps, not a list: a macro's list default breaks
-- DuckLake's attach of a catalog that serves it);
-- `gap_floor_us`, 50 µs, lies past the back to back gaps, which share
-- its first bin (no uplink tells them apart: a full packet takes 0.5 ms
-- at 20 Mbit/s), and puts a full packet's time at 20 Mbit/s and at 10
-- inside a bin (400-800 µs, 800-1600), not at an edge; `idle_us`, 20 ms,
-- a tenth of a burst's 250 ms period.
-- A reading of a table this catalog lacks (bench_logs': the wire's
-- packets, without PCAP=1 runs or STRIMS_SIM_PACKET_LOG twins; the writes'
-- link_writes, LINK_LOG; the log's sctp_events, TRACE_SCTP) has a row a
-- run of no values (n, p50, p90 and dist NULL) whose `caveat` names the
-- table and its settings; the others' caveat is NULL, and they score from
-- the tables the catalog holds.
-- needs: hosts bins jobs.sim jobs.env
CREATE OR REPLACE MACRO sctp_stages_of(side, at_node := 0, lo_s := 20, hi_s := -1, short_gap_us := 100,
                                       long_gap_us := 400, gap_floor_us := 50, idle_us := 20000) AS TABLE
    WITH j AS (
        SELECT DISTINCT w.k, w.src, w.lo * 1000000 AS lo_us, w.hi * 1000000 AS hi_us, b.sim
        FROM side_window_of(side, 'sctp_stages_of', lo_s := lo_s, hi_s := hi_s) w JOIN jobs b USING (k, src)),
    pk AS (
        SELECT x.k, x.peer, x.n, x.t_us - coalesce(e.delay_us, 0) AS t_us, x.arrived_us, x.lost, x.ip_bytes,
               x.kind IN ('data', 'data_sack') AS dat
        FROM packets_or_none() x JOIN j USING (k, src)
        LEFT JOIN entry_folds_of(side, at_node, who := 'sctp_stages_of') e ON e.k = x.k AND e.src = x.src
        WHERE x.node = at_node AND x.peer IS NOT NULL
          AND x.t_us - coalesce(e.delay_us, 0) >= j.lo_us AND x.t_us - coalesce(e.delay_us, 0) < j.hi_us),
    owd AS (
        SELECT k, (arrived_us - t_us) / 1000.0 AS v FROM pk WHERE dat AND lost IS NULL AND arrived_us IS NOT NULL),
    lg AS (
        SELECT k, peer, n, t_us, dat, lag(dat) OVER w AS pd, lag(t_us) OVER w AS pt
        FROM pk WINDOW w AS (PARTITION BY k, peer ORDER BY n)),
    gp AS (SELECT short_gap_us AS gap UNION SELECT long_gap_us),
    tr AS (
        SELECT lg.k, lg.peer, gp.gap, lg.dat,
               sum((lg.dat AND NOT (coalesce(lg.pd, false) AND lg.t_us - lg.pt <= gp.gap))::INT)
                   OVER (PARTITION BY lg.k, lg.peer, gp.gap ORDER BY lg.n) AS g
        FROM lg, gp),
    opp AS (SELECT k, gap, count(*)::DOUBLE AS v FROM tr WHERE dat GROUP BY k, peer, gap, g),
    dl AS (
        SELECT k, peer, n, t_us, ip_bytes, lag(t_us) OVER (PARTITION BY k, peer ORDER BY n) AS pt
        FROM pk WHERE dat),
    sp AS (
        SELECT k, peer, t_us, ip_bytes,
               sum((pt IS NULL OR t_us - pt > idle_us)::INT) OVER (PARTITION BY k, peer ORDER BY n) AS spell
        FROM dl),
    dr AS (
        SELECT k, (max(t_us) - min(t_us)) / 1000.0 AS ms, sum(ip_bytes) AS bytes
        FROM sp GROUP BY k, peer, spell HAVING count(*) >= 2),
    drops AS (
        SELECT j.k, coalesce(sum(b.seed_drops), 0)::DOUBLE AS v
        FROM j LEFT JOIN bins b ON b.k = j.k AND b.src = j.src AND b.t_ms * 1000 >= j.lo_us AND b.t_ms * 1000 < j.hi_us
        GROUP BY j.k),
    buf AS (
        SELECT w.k, w.unsent_before::DOUBLE AS v
        FROM link_writes_or_none() w JOIN j USING (k, src)
        WHERE w.node = at_node AND w.kind = 'webrtc' AND coalesce(w.wait, 'none') = 'none'
          AND w.unsent_before IS NOT NULL AND w.t_us >= j.lo_us AND w.t_us < j.hi_us),
    e AS (
        SELECT x.*, j.lo_us, j.hi_us FROM sctp_events_or_none() x JOIN j USING (k, src)
        WHERE x.node = at_node OR x.peer = at_node),
    theirs AS (
        SELECT k, node, link, n, t_us, dir = 'in' AND chunks > 0 AS got, dir = 'out' AND cum_tsn IS NOT NULL AS ack
        FROM e WHERE peer = at_node AND t_us >= lo_us AND t_us < hi_us),
    seg AS (
        SELECT *, coalesce(sum(ack::INT) OVER (PARTITION BY k, node, link ORDER BY n
                                               ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING), 0) AS s
        FROM theirs),
    per AS (
        SELECT k, count(*) FILTER (WHERE got) AS pkts, max(t_us) FILTER (WHERE got) AS last_us,
               max(t_us) FILTER (WHERE ack) AS ack_us
        FROM seg GROUP BY k, node, link, s HAVING bool_or(ack)),
    mine AS (
        SELECT k, peer, link, n, t_us, dir, what, chunks, tsn_lo, tsn_hi, flight_bytes, cum_tsn, lo_us, hi_us,
               max(tsn_hi) FILTER (WHERE dir = 'out' AND chunks > 0) OVER (PARTITION BY k, peer, link ORDER BY n
                   ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING) AS prev_hi,
               sum((dir = 'in' AND cum_tsn IS NOT NULL)::INT) OVER (PARTITION BY k, peer, link ORDER BY n) AS sacks
        FROM e WHERE node = at_node),
    inw AS (FROM mine WHERE t_us >= lo_us AND t_us < hi_us),
    rs AS (
        SELECT k, sum(chunks - least(chunks, greatest(0, tsn_hi - greatest(coalesce(prev_hi, tsn_lo - 1),
                                                                             tsn_lo - 1)))) AS n
        FROM inw WHERE dir = 'out' AND chunks > 0 GROUP BY k),
    rpd AS (
        SELECT d.k, coalesce(rs.n, 0) AS n, coalesce(rs.n, 0) / d.v AS v
        FROM drops d LEFT JOIN rs USING (k) WHERE d.v > 0),
    spc AS (
        SELECT k, (sacks - lag(sacks) OVER (PARTITION BY k, peer, link, tsn_lo ORDER BY n))::DOUBLE AS v
        FROM inw WHERE dir = 'out' AND what IN ('rtx', 'fast_rtx')),
    st AS (
        SELECT k, '1 one-way delay' AS reading, 'wire' AS source, v, NULL::BIGINT AS cnt FROM owd
        UNION ALL SELECT k, '2 buffered at write', 'writes', v, NULL FROM buf
        UNION ALL SELECT k, '3 packets a send opportunity, ' || gap::VARCHAR || ' µs', 'wire', v, NULL FROM opp
        UNION ALL SELECT k, '4 drain', 'wire', ms, NULL FROM dr
        UNION ALL SELECT k, '5 drain rate', 'wire', bytes / ms, NULL FROM dr WHERE ms > 0
        UNION ALL SELECT k, '6 queue drops', 'wire', v, v::BIGINT FROM drops
        UNION ALL SELECT k, '7 packets a SACK', 'log', pkts::DOUBLE, NULL FROM per WHERE pkts > 0
        UNION ALL SELECT k, '8 SACK delay', 'log', (ack_us - last_us) / 1000.0, NULL FROM per WHERE pkts > 0
        UNION ALL SELECT k, '9 resends a drop', 'log', v, n FROM rpd
            WHERE k IN (SELECT DISTINCT k FROM e)
        UNION ALL SELECT k, '10 resend spacing', 'log', v, NULL FROM spc WHERE v IS NOT NULL
        UNION ALL SELECT k, '11 flight at sends', 'log', flight_bytes::DOUBLE, NULL FROM inw
            WHERE dir = 'out' AND chunks > 0 AND flight_bytes IS NOT NULL
        UNION ALL SELECT k, '12 send gaps', 'wire', (t_us - pt)::DOUBLE, NULL FROM dl WHERE pt IS NOT NULL),
    q AS (
        SELECT k, reading, any_value(source) AS source,
               CASE WHEN reading IN ('6 queue drops', '9 resends a drop') THEN any_value(cnt) ELSE count(*) END AS n,
               CASE WHEN reading IN ('6 queue drops', '9 resends a drop') THEN any_value(v)
                    ELSE sketch_quantile(v, 50) END AS p50,
               CASE WHEN reading IN ('6 queue drops', '9 resends a drop') THEN any_value(v)
                    ELSE sketch_quantile(v, 90) END AS p90
        FROM st GROUP BY k, reading),
    h AS (
        SELECT k, reading,
               CASE WHEN reading <> '12 send gaps' THEN v WHEN v < gap_floor_us THEN 0
                    ELSE gap_floor_us * pow(2, floor(log2(v / gap_floor_us))) END AS v,
               count(*)::DOUBLE AS c
        FROM st
        WHERE reading LIKE '3 %' OR reading IN ('7 packets a SACK', '10 resend spacing', '12 send gaps')
        GROUP BY ALL),
    d AS (
        SELECT k, reading, list({'v': v, 'share': share} ORDER BY v) AS dist
        FROM (SELECT k, reading, v, c / sum(c) OVER (PARTITION BY k, reading) AS share FROM h)
        GROUP BY k, reading),
    -- Each reading of a log table (bench_logs'; the bins' drops read
    -- none), with its source and that table, and those whose table the
    -- catalog lacks, with their caveats.
    rd AS (
        SELECT reading, source, sctp_reading_table(reading) AS tbl FROM (
            SELECT * FROM (VALUES ('1 one-way delay', 'wire'), ('2 buffered at write', 'writes'), ('4 drain', 'wire'),
                                  ('5 drain rate', 'wire'), ('7 packets a SACK', 'log'), ('8 SACK delay', 'log'),
                                  ('9 resends a drop', 'log'), ('10 resend spacing', 'log'),
                                  ('11 flight at sends', 'log'), ('12 send gaps', 'wire')) AS t(reading, source)
            UNION ALL SELECT '3 packets a send opportunity, ' || gap::VARCHAR || ' µs', 'wire' FROM gp)),
    gone AS (
        SELECT rd.reading, rd.source, 'this catalog holds no ' || rd.tbl || ' (' || l.kept_by || ')' AS caveat
        FROM rd JOIN bench_logs() l USING (tbl) WHERE NOT l.held),
    jk AS (SELECT DISTINCT k, sim FROM j)
    SELECT q.k, jk.sim, q.reading, q.source, q.n, q.p50, q.p90, d.dist, NULL::VARCHAR AS caveat
    FROM q JOIN jk USING (k) LEFT JOIN d USING (k, reading)
    UNION ALL
    SELECT jk.k, jk.sim, gone.reading, gone.source, NULL, NULL, NULL, NULL, gone.caveat FROM jk, gone
    ORDER BY k, reading;

-- A side for sctp_fit_of (`side`, as side_window_of takes it) whose
-- testbed runs all have the SCTP log on (`logged`: jobs.env's
-- STRIMS_SIM_TRACE_SCTP, run.sh's TRACE_SCTP, set to other than what
-- HostSet::parse reads as off: empty, `off` or `0`, the whitespace at
-- either end trimmed as str::trim does, where DuckDB's trim takes spaces
-- alone) or all have it off: the side, or an error naming `who` and the
-- testbed runs of the other kind. A sim's runs stand on either side (a
-- stack's real code in the sim, as str0m's, is its own testbed).
-- needs: jobs.sim jobs.env
CREATE OR REPLACE MACRO sctp_logged_side(side, who, logged) AS (
    SELECT CASE WHEN count(*) > 0
                THEN error('sctp_fit_of: ' || who || ' holds testbed runs with the SCTP log '
                           || CASE WHEN logged THEN 'off' ELSE 'on' END || ' (TRACE_SCTP): '
                           || string_agg(k, ', ' ORDER BY k))
                ELSE side END
    FROM jobs
    WHERE sim = 'testbed'
      AND (coalesce(regexp_replace(env['STRIMS_SIM_TRACE_SCTP'], '^\s+|\s+$', '', 'g'), '') NOT IN ('', 'off', '0'))
          <> logged
      AND list_contains(list_transform(from_json(to_json(side), '[{"k": "VARCHAR"}]'), lambda x: x.k), k));

-- The SCTP bench's pass (C3): a model's readings (`a_side`, a twin's
-- runs) against the testbed's, sctp_stages_of's over the same window at
-- the same node, each reading against the testbed side its source allows.
-- The SCTP log (TRACE_SCTP) slows a Chromium node's sending, which moves
-- its run's timing and counts alike (its drops, its trains on the wire),
-- so the wire, the bins and the writes (readings 1-6 and 12) are judged
-- against `t_side`, the testbed's runs with the log off, and the log's
-- readings (7-11) against `b_side`, its runs with it on, which the log
-- moved too (`perturbed`). A testbed run of t_side with the log on, or of
-- b_side with it off, fails the fit (sctp_logged_side); a sim's runs may
-- stand on either, but a run of a_side on neither: a run of a_side that
-- b_side or t_side holds too fails the fit, naming the runs. A row per
-- reading either side has: its source, the testbed side it was judged
-- against (`against`: `log off` or `log on`), each side's runs, the
-- testbed's runs' p50s, p90s and counts in their order (b_p50s, b_p90s,
-- b_ns), the model's medians of them over its runs (a_p50, a_p90, a_n:
-- quantile_cont's); for the counts and the send gaps
-- (3, 7, 10, 12) tv, the total variation distance of the model's pooled
-- shares from the testbed's, and b_tv, the testbed's own (the largest
-- between two of its runs), and for the ruled ones tv_bound. The rules,
-- each reading's pass:
-- - the one-way delay and the buffered amount, by the plan's general rule
--   (the testbed's repeat spread widened by a floor) with its C3 floors:
--   the model's median p50 and its median p90 both within the testbed's
--   runs' range of each, widened by `floor_ms` (1 ms) and `floor_bytes`
--   (4 KiB);
-- - packets a send opportunity (at each gap), packets a SACK and the send
--   gaps: tv at most tv_bound, the larger of `max_tv` (0.1), the plan's
--   C3 bound, and b_tv, as alloc_step_fit_of takes the larger of its
--   bound and 2 se: a model as near the testbed as its own repeats are
--   to each other passes where those differ by more than the plan's
--   bound (b_tv none, one testbed run, counts as 0);
-- - resends a drop: the model's median within the union of the testbed's
--   runs' range and each run's band, its ratio r widened by twice its
--   counting noise, r·√(1/resends + 1/drops), as write_fit_of widens a
--   count by 2√n: from the least r − 2·noise of the runs to the greatest
--   r + 2·noise. Each run widens the range as far as its own band reaches,
--   at an end or not, so the band moves with each run's ratio and counts
--   and never jumps where one run's ratio passes another's (a run of no
--   resends, its noise none, adds its ratio alone). That treats resends and
--   drops as independent counts; resends follow drops, and given the drops
--   the ratio's noise is r·√(1/resends), which the bound's noise exceeds by
--   √(1 + r), about 2.6 times at r ≈ 6: the bound is conservative. The
--   plan's rule is resends within ±10 %, a count; a run's resends follow
--   its drops, which the log moves (431-479 a run with it on against
--   761-878 off at 20 Mbit/s) and which a model's run need not share, so
--   the bench judges resends a drop against the logged runs, the only runs
--   that count resends, the log having perhaps moved the ratio too (their
--   wire bytes put the log-off runs' lower).
-- The other readings (4, 5, 6, 8, 10, 11) carry no rule (pass NULL):
-- the plan rules none of them. A ruled reading either side lacks fails. A
-- reading the testbed's runs have whose table none of the model's runs
-- holds a row of at the node, in its window or not (twins without its
-- log: the wire's packets, STRIMS_SIM_PACKET_LOG; the writes' link_writes,
-- STRIMS_SIM_LINK_LOG; the log's sctp_events, STRIMS_SIM_TRACE_SCTP),
-- fails the query, naming the table, the runs, the readings and the knob
-- (run.sh's setting where the runs are a testbed's), rather than score a
-- model side that is missing as a fail. The model's side is the twin of
-- the testbed's logged cell (TRACE_SCTP, its twin's STRIMS_SIM_TRACE_SCTP)
-- alone: the sim's SCTP log moves nothing, so its wire and writes are the
-- log-off cell's twin's; a side of both twins (one source's, the SCTP
-- matrices' log axis twinned together) reads the log from the logged
-- twin's runs and weighs each wire reading twice. A reading of a table
-- this catalog lacks altogether (sctp_stages_of's caveat: no run's log is
-- there, on any side) has a row of no values and no pass (pass NULL), its
-- `caveat` naming the table and its settings: a testbed tier's catalog,
-- whose runs had PCAP=1 but neither TRACE_SCTP nor LINK_LOG, scores the
-- wire's readings and the drops alone. The others' caveat is NULL. A NULL
-- pass so means either of two things, a reading no rule judges (caveat
-- NULL) or one this catalog can't score (caveat set): a consumer tells
-- them apart by caveat, never by pass.
-- needs: hosts bins jobs.sim jobs.env
CREATE OR REPLACE MACRO sctp_fit_of(a_side, b_side, t_side, at_node := 0, lo_s := 20, hi_s := -1,
                                    short_gap_us := 100, long_gap_us := 400, gap_floor_us := 50, floor_ms := 1,
                                    floor_bytes := 4096, max_tv := 0.1) AS TABLE
    WITH shared AS (
        SELECT string_agg(DISTINCT k, ', ' ORDER BY k) AS ks
        FROM (SELECT unnest(list_transform(from_json(to_json(a_side), '[{"k": "VARCHAR"}]'), lambda x: x.k)) AS k)
        WHERE k IN (SELECT unnest(list_transform(list_concat(from_json(to_json(b_side), '[{"k": "VARCHAR"}]'),
                                                             from_json(to_json(t_side), '[{"k": "VARCHAR"}]')),
                                                 lambda x: x.k)))),
    sa AS MATERIALIZED (
        FROM sctp_stages_of((SELECT CASE WHEN ks IS NULL THEN a_side
                                         ELSE error('sctp_fit_of: a_side shares runs with the testbed''s sides: ' || ks)
                                         END FROM shared),
                            at_node := at_node, lo_s := lo_s, hi_s := hi_s, short_gap_us := short_gap_us,
                            long_gap_us := long_gap_us, gap_floor_us := gap_floor_us)),
    a AS (FROM sa WHERE caveat IS NULL),
    lb AS (FROM sctp_stages_of(sctp_logged_side(b_side, 'b_side', true), at_node := at_node, lo_s := lo_s,
                               hi_s := hi_s, short_gap_us := short_gap_us, long_gap_us := long_gap_us,
                               gap_floor_us := gap_floor_us)
           WHERE source = 'log' AND caveat IS NULL),
    tb AS (FROM sctp_stages_of(sctp_logged_side(t_side, 't_side', false), at_node := at_node, lo_s := lo_s,
                               hi_s := hi_s, short_gap_us := short_gap_us, long_gap_us := long_gap_us,
                               gap_floor_us := gap_floor_us)
           WHERE source <> 'log' AND caveat IS NULL),
    -- The readings of a table the catalog lacks, which no side scores.
    cav AS (
        SELECT reading, any_value(source) AS source, any_value(caveat) AS caveat
        FROM sa WHERE caveat IS NOT NULL GROUP BY reading),
    b AS (SELECT *, 'log on' AS against FROM lb UNION ALL SELECT *, 'log off' FROM tb),
    am AS (
        SELECT reading, any_value(source) AS source, count(*) AS runs, quantile_cont(p50, 0.5) AS p50,
               quantile_cont(p90, 0.5) AS p90, quantile_cont(n, 0.5) AS n
        FROM a GROUP BY reading),
    bm AS (
        SELECT reading, any_value(source) AS source, any_value(against) AS against, count(*) AS runs,
               list(p50 ORDER BY k) AS p50s, list(p90 ORDER BY k) AS p90s, list(n ORDER BY k) AS ns,
               min(p50) AS lo50, max(p50) AS hi50, min(p90) AS lo90, max(p90) AS hi90,
               least(min(p50), min(p50 - 2 * noise)) AS lo_band, greatest(max(p50), max(p50 + 2 * noise)) AS hi_band
        FROM (SELECT *, p50 * sqrt(1.0 / nullif(n, 0) + p50 / nullif(n, 0)) AS noise FROM b) GROUP BY reading),
    sh AS (
        SELECT 'a' AS side, k, reading, x.v, x.share * n AS c FROM a, unnest(dist) AS u(x) WHERE dist IS NOT NULL
        UNION ALL
        SELECT 'b', k, reading, x.v, x.share * n FROM b, unnest(dist) AS u(x) WHERE dist IS NOT NULL),
    -- Each side's counts at each value pooled over its runs, as shares of
    -- its reading's, and the testbed's runs' each alone. These sums of
    -- floats, and the distances' below, each add in an order of their own
    -- (the runs', the values': compensated_sum's of an ordered list), so a
    -- query gives the same bits every time: an aggregate's sum adds in the
    -- order its threads meet the rows, and a tv at its bound would pass in
    -- one query and fail in the next.
    pc AS (SELECT side, reading, v, compensated_sum(list(c ORDER BY k)) AS c FROM sh GROUP BY side, reading, v),
    pooled AS (
        SELECT pc.side, pc.reading, pc.v, pc.c / t.c AS share
        FROM pc JOIN (SELECT side, reading, compensated_sum(list(c ORDER BY v)) AS c FROM pc GROUP BY side, reading) t
            USING (side, reading)),
    tv AS (
        SELECT reading, 0.5 * compensated_sum(list(abs(coalesce(x.share, 0) - coalesce(y.share, 0)) ORDER BY v)) AS tv
        FROM (FROM pooled WHERE side = 'a') x FULL JOIN (FROM pooled WHERE side = 'b') y USING (reading, v)
        GROUP BY reading
        HAVING count(x.share) > 0 AND count(y.share) > 0),
    runs AS (
        SELECT sh.k, sh.reading, sh.v, sh.c / t.c AS share
        FROM sh JOIN (SELECT k, reading, compensated_sum(list(c ORDER BY v)) AS c FROM sh WHERE side = 'b'
                      GROUP BY k, reading) t USING (k, reading)
        WHERE sh.side = 'b'),
    pairs AS (
        SELECT x.k AS k1, y.k AS k2, reading
        FROM (SELECT DISTINCT k, reading FROM runs) x JOIN (SELECT DISTINCT k, reading FROM runs) y
            USING (reading) WHERE x.k < y.k),
    grid AS (SELECT p.reading, p.k1, p.k2, x.v FROM pairs p JOIN (SELECT DISTINCT reading, v FROM runs) x USING (reading)),
    spread AS (
        SELECT reading, max(d) AS tv
        FROM (SELECT g.reading, g.k1, g.k2,
                     0.5 * compensated_sum(list(abs(coalesce(r1.share, 0) - coalesce(r2.share, 0)) ORDER BY g.v)) AS d
              FROM grid g
              LEFT JOIN runs r1 ON r1.k = g.k1 AND r1.reading = g.reading AND r1.v = g.v
              LEFT JOIN runs r2 ON r2.k = g.k2 AND r2.reading = g.reading AND r2.v = g.v
              GROUP BY g.reading, g.k1, g.k2)
        GROUP BY reading),
    f AS (
        SELECT coalesce(am.reading, bm.reading) AS reading, coalesce(am.source, bm.source) AS source,
               coalesce(bm.against, CASE WHEN am.source = 'log' THEN 'log on' ELSE 'log off' END) AS against,
               am.runs AS a_runs, bm.runs AS b_runs, bm.p50s AS b_p50s, am.p50 AS a_p50, bm.p90s AS b_p90s,
               am.p90 AS a_p90, bm.ns AS b_ns, am.n AS a_n, tv.tv, spread.tv AS b_tv,
               bm.lo50, bm.hi50, bm.lo90, bm.hi90, bm.lo_band, bm.hi_band
        FROM am FULL JOIN bm USING (reading) LEFT JOIN tv USING (reading) LEFT JOIN spread USING (reading)),
    g AS (
        SELECT *, split_part(reading, ' ', 1) AS num,
               CASE split_part(reading, ' ', 1) WHEN '1' THEN floor_ms WHEN '2' THEN floor_bytes END AS fl,
               CASE WHEN split_part(reading, ' ', 1) IN ('3', '7', '12')
                    THEN greatest(max_tv::DOUBLE, coalesce(b_tv, 0)) END AS tv_bound,
               sctp_reading_table(reading) AS tbl
        FROM f),
    -- The log tables the readings take that none of the model's runs
    -- holds a row of at the node, in their window or not (twins made
    -- without the log, testbed runs without its setting, runs whose log
    -- the cache lacks), each with the knob a sim's runs keep it by, or the
    -- setting a testbed's do.
    aw AS (
        SELECT DISTINCT w.k, w.src, j.sim
        FROM twin_window_of(from_json(to_json(a_side), '[{"k": "VARCHAR"}]')) w
        JOIN jobs j ON j.k = w.k AND j.src = w.src),
    held AS (
        SELECT 'packets' AS tbl FROM packets_or_none() x SEMI JOIN aw ON aw.k = x.k AND aw.src = x.src
        WHERE x.node = at_node
        UNION SELECT 'link_writes' FROM link_writes_or_none() x SEMI JOIN aw ON aw.k = x.k AND aw.src = x.src
        WHERE x.node = at_node
        UNION SELECT 'sctp_events' FROM sctp_events_or_none() x SEMI JOIN aw ON aw.k = x.k AND aw.src = x.src
        WHERE x.node = at_node OR x.peer = at_node),
    lack AS (
        SELECT t.tbl, string_agg(aw.k, ', ' ORDER BY aw.k) AS runs,
               CASE WHEN bool_and(aw.sim <> 'testbed') THEN t.knob WHEN bool_and(aw.sim = 'testbed') THEN t.setting
                    ELSE t.knob || ' or ' || t.setting END AS how
        FROM aw CROSS JOIN bench_logs() t
        WHERE t.tbl NOT IN (SELECT tbl FROM held)
        GROUP BY t.tbl, t.knob, t.setting),
    -- Each such table with the readings of it the testbed's runs have:
    -- those have no model side.
    missing AS (
        SELECT string_agg(l.runs || ' hold no ' || l.tbl || ' rows at node ' || at_node || ' (' || l.how
                          || '), which ' || r.readings || ' read', ', and ' ORDER BY l.tbl) AS what
        FROM lack l
        JOIN (SELECT tbl, string_agg(reading, ', ' ORDER BY num::INT, reading) AS readings
              FROM g WHERE b_runs IS NOT NULL GROUP BY tbl) r USING (tbl))
    SELECT * FROM (
        SELECT reading, source, against, against = 'log on' AS perturbed, a_runs, b_runs, b_p50s, a_p50, b_p90s, a_p90,
               b_ns, a_n, tv, tv_bound, b_tv,
               CASE WHEN num IN ('1', '2')
                        THEN coalesce(a_p50 BETWEEN lo50 - fl AND hi50 + fl AND a_p90 BETWEEN lo90 - fl AND hi90 + fl,
                                      false)
                    WHEN num IN ('3', '7', '12') THEN coalesce(tv <= tv_bound, false)
                    WHEN num = '9' THEN coalesce(a_p50 BETWEEN lo_band AND hi_band, false)
               END AS pass, NULL::VARCHAR AS caveat
        FROM g, missing
        WHERE CASE WHEN missing.what IS NULL THEN true
                   ELSE error('sctp_fit_of: a_side''s runs ' || missing.what
                              || ': their model side is missing, not failed') END
        UNION ALL
        SELECT reading, source, CASE WHEN source = 'log' THEN 'log on' ELSE 'log off' END, source = 'log', NULL, NULL,
               NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, caveat
        FROM cav)
    ORDER BY split_part(reading, ' ', 1)::INT, reading;

-- ---- fleetsim's runs (infra/cmd/fleetsim; fields.toml's fleetsim names) ----

-- fleetsim's runs `runs` (a list of structs with a run's k and src), a row
-- each: its cell, arm and seed, its score, its cost by kind and in all (in
-- the base currency, currency), its bad viewer-minutes by cause and in all
-- and their share of its viewer-minutes, its fleet's changes (creates,
-- refused creates, deletes, failures), the most relays serving at once,
-- their hours and utilization, and its viewers' p95 lag and startup.
-- needs: rows.score rows.viewer_minutes rows.stranded_minutes
CREATE OR REPLACE MACRO fleet_runs_of(runs) AS TABLE
    WITH j_ AS (SELECT DISTINCT k, src FROM (SELECT unnest(runs, recursive := true))),
    r_ AS (
        SELECT r.*, j.stored_cell AS cell_, j.stored_arm AS arm_, j.seed AS seed_,
               r.shortfall_minutes + r.stall_minutes + r.startup_minutes + r.outage_minutes + r.churn_minutes
                   + r.stranded_minutes AS bad_
        FROM rows r JOIN jobs j USING (k, src) WHERE (r.k, r.src) IN (SELECT k, src FROM j_))
    SELECT k, src, cell_ AS cell, arm_ AS arm, seed_ AS seed, score, currency,
           compute_cost + setup_cost + ipv4_cost + traffic_cost AS cost, compute_cost, setup_cost, ipv4_cost,
           traffic_cost, price, viewer_minutes, bad_ AS bad_minutes, bad_ / nullif(viewer_minutes, 0) AS bad_share,
           shortfall_minutes, stall_minutes, startup_minutes, outage_minutes, churn_minutes, stranded_minutes,
           creates::BIGINT AS creates, create_errors::BIGINT AS create_errors, deletes::BIGINT AS deletes,
           failures::BIGINT AS failures, peak_relays::BIGINT AS peak_relays, relay_hours, utilization, lag_p95_s,
           startup_p95_s
    FROM r_;

-- The relays of fleetsim's runs `runs`, a row each: where (hub, location),
-- on what (plan, term, capacity_mbps), when it was created, served, failed
-- and was deleted (s from the run's start, NULL for what didn't happen),
-- its life (created to deleted, else to the run's last tick, `ended`
-- whether it was deleted), and its cost in the base currency.
-- needs: fleet_relays fleet_ticks
CREATE OR REPLACE MACRO fleet_relay_lives_of(runs) AS TABLE
    WITH j_ AS (SELECT DISTINCT k, src FROM (SELECT unnest(runs, recursive := true))),
    end_ AS (SELECT k, src, max(t_s) AS end_s FROM fleet_ticks SEMI JOIN j_ USING (k, src) GROUP BY k, src)
    SELECT r.k, r.src, r.account, r.node, r.hub, r.location, r.plan, r.term, r.capacity_mbps, r.created_s,
           r.serving_s, r.failed_s, r.deleted_s, coalesce(r.deleted_s, e.end_s) - r.created_s AS life_s,
           r.deleted_s IS NOT NULL AS ended, r.state, r.cost
    FROM fleet_relays r SEMI JOIN j_ USING (k, src) JOIN end_ e USING (k, src);

-- The churn of fleetsim's runs `runs`, a row each: the relays the
-- controller created (refusals aside) in all and a day, the most it created
-- in a minute and in an hour, the share of the run's minutes with a create,
-- the relays it deleted, and the lives of those it deleted (h: p10, p50 and
-- p90, and the share under an hour).
-- needs: fleet_actions fleet_relays fleet_ticks
CREATE OR REPLACE MACRO fleet_churn_of(runs) AS TABLE
    WITH j_ AS (SELECT DISTINCT k, src FROM (SELECT unnest(runs, recursive := true))),
    end_ AS (SELECT k, src, max(t_s) AS end_s FROM fleet_ticks SEMI JOIN j_ USING (k, src) GROUP BY k, src),
    creates_ AS (
        SELECT k, src, t_s FROM fleet_actions SEMI JOIN j_ USING (k, src) WHERE kind = 'create' AND error IS NULL),
    by_minute_ AS (SELECT k, src, floor(t_s / 60) AS minute, count(*) AS n FROM creates_ GROUP BY ALL),
    by_hour_ AS (SELECT k, src, floor(t_s / 3600) AS hour, count(*) AS n FROM creates_ GROUP BY ALL),
    made_ AS (
        SELECT k, src, sum(n) AS creates, max(n) AS most_a_minute, count(*) AS minutes_with_creates
        FROM by_minute_ GROUP BY k, src),
    hours_ AS (SELECT k, src, max(n) AS most_an_hour FROM by_hour_ GROUP BY k, src),
    lives_ AS (
        SELECT k, src, count(*) AS deletes, sketch_quantile(life_s / 3600, 10) AS life_p10_h,
               sketch_quantile(life_s / 3600, 50) AS life_p50_h, sketch_quantile(life_s / 3600, 90) AS life_p90_h,
               avg((life_s < 3600)::INT) AS under_an_hour_share
        FROM fleet_relay_lives_of(runs) WHERE ended GROUP BY k, src)
    SELECT e.k, e.src, coalesce(m.creates, 0)::BIGINT AS creates,
           coalesce(m.creates, 0) / nullif(e.end_s / 86400, 0) AS creates_a_day,
           coalesce(m.most_a_minute, 0)::BIGINT AS most_creates_a_minute,
           coalesce(h.most_an_hour, 0)::BIGINT AS most_creates_an_hour,
           coalesce(m.minutes_with_creates, 0) / nullif(e.end_s / 60, 0) AS minutes_with_creates_share,
           coalesce(l.deletes, 0)::BIGINT AS deletes, l.life_p10_h, l.life_p50_h, l.life_p90_h, l.under_an_hour_share
    FROM end_ e LEFT JOIN made_ m USING (k, src) LEFT JOIN hours_ h USING (k, src) LEFT JOIN lives_ l USING (k, src);

-- The relays fleetsim's runs `runs` deleted, by run: how many, and how many
-- of them a relay created in the same hub within `within_s` after its
-- deletion replaced (a rebuy: the bill saved nothing, the viewers relinked),
-- and their share.
-- needs: fleet_relays
CREATE OR REPLACE MACRO fleet_rebuys_of(runs, within_s) AS TABLE
    WITH j_ AS (SELECT DISTINCT k, src FROM (SELECT unnest(runs, recursive := true))),
    r_ AS (SELECT k, src, node, hub, created_s, deleted_s FROM fleet_relays SEMI JOIN j_ USING (k, src)),
    gone_ AS (
        SELECT d.k, d.src, d.node,
               EXISTS (SELECT 1 FROM r_ c WHERE c.k = d.k AND c.src = d.src AND c.hub = d.hub
                                             AND c.created_s > d.deleted_s AND c.created_s <= d.deleted_s + within_s)
                   AS rebought
        FROM r_ d WHERE d.deleted_s IS NOT NULL)
    SELECT k, src, count(*)::BIGINT AS deletes, count(*) FILTER (WHERE rebought)::BIGINT AS rebought,
           count(*) FILTER (WHERE rebought) / count(*) AS rebought_share
    FROM gone_ GROUP BY k, src;

-- The bad viewer-minutes of fleetsim's runs `runs` at each tick, the
-- fleet's (its swarms' summed), by cause and in all, beside the tick's
-- viewers, relays serving, demand and capacity.
-- needs: fleet_swarm_ticks fleet_ticks
CREATE OR REPLACE MACRO fleet_bad_of(runs) AS TABLE
    WITH j_ AS (SELECT DISTINCT k, src FROM (SELECT unnest(runs, recursive := true))),
    s_ AS (
        SELECT k, src, tick, sum(shortfall_minutes) AS shortfall_minutes, sum(stall_minutes) AS stall_minutes,
               sum(startup_minutes) AS startup_minutes, sum(outage_minutes) AS outage_minutes,
               sum(churn_minutes) AS churn_minutes, sum(stranded_minutes) AS stranded_minutes
        FROM fleet_swarm_ticks SEMI JOIN j_ USING (k, src) GROUP BY k, src, tick)
    SELECT t.k, t.src, t.tick, t.t_s, t.viewers, t.relays_serving, t.demand_mbps, t.capacity_mbps,
           coalesce(s.shortfall_minutes, 0) AS shortfall_minutes, coalesce(s.stall_minutes, 0) AS stall_minutes,
           coalesce(s.startup_minutes, 0) AS startup_minutes, coalesce(s.outage_minutes, 0) AS outage_minutes,
           coalesce(s.churn_minutes, 0) AS churn_minutes, coalesce(s.stranded_minutes, 0) AS stranded_minutes,
           coalesce(s.shortfall_minutes + s.stall_minutes + s.startup_minutes + s.outage_minutes + s.churn_minutes
                    + s.stranded_minutes, 0) AS bad_minutes
    FROM fleet_ticks t SEMI JOIN j_ USING (k, src) LEFT JOIN s_ s USING (k, src, tick);
