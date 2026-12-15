-- Copyright 2026 Strims contributors
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- One relay load run's profile streams (an experiment's cell, arm and
-- seed) on one time axis, long form: each row is one stream's value of
-- one `metric` for the second from t_s seconds after the ramp's start
-- (relayload_stream_seconds). `stream` labels the stream by its place in
-- the profile and its nominal rate.
--
--   viewers      the stream's viewers started by the second's end
--   upload       the relay's DATA and INTEGRITY bytes in the stream's
--                swarm, Mbit/s
--   lag p99      the 99th percentile of the lags its viewers read, ms
--   stalled      its viewers whose playout stalled in the second
WITH job AS (
    SELECT k, src FROM experiment_jobs
    WHERE exp_id = $exp AND cell = $cell AND arm_label = $arm AND seed = $seed
    LIMIT 1
), s AS (
    SELECT s.t_s, s.stream || ' (' || round(s.stream_bps * 8 / 1e6, 2) || ' Mbit/s)' AS stream,
           s.viewers::DOUBLE AS viewers, s.upload_bps * 8 / 1e6 AS upload, s.lag_p99_ms::DOUBLE AS lag_p99,
           s.stalled_viewers::DOUBLE AS stalled
    FROM job JOIN relayload_stream_seconds s USING (k, src)
)
SELECT stream, t_s, metric, value
FROM s UNPIVOT (value FOR metric IN (viewers AS 'viewers', upload AS 'upload', lag_p99 AS 'lag p99',
                                     stalled AS 'stalled'))
ORDER BY metric, stream, t_s;
