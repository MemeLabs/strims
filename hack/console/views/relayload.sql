-- Copyright 2026 Strims contributors
-- SPDX-License-Identifier: AGPL-3.0-only
--
-- One relay load run (an experiment's cell, arm and seed: the relay's
-- host, the profile and the repeat) as tracks on one time axis, long form:
-- each row is one series' value in one `track` for the second from t_s
-- seconds after the ramp's start (relayload_seconds).
--
--   egress   written (the relay node's driver bytes_written, fleetd's
--            egress reading) and nic_tx (its host's NIC, headers
--            included), in Mbit/s
--   packets  nic_tx_kpps, the NIC's transmitted packets in thousands
--   cpu      relay (the relay process), relay_thread_max (its busiest
--            thread), host (the host's busy CPU), steal and loadgen (the
--            load generator process), in cores
--   viewers  viewers started, viewers_playing and stalled_viewers
--   lag      p50 and p99 of the unit records' lags read in the second, ms
--   health   step_health: 1 for a second of a step the ramp scored healthy, 0
--            for an unhealthy one (relayload_steps)
WITH job AS (
    SELECT k, src FROM experiment_jobs
    WHERE exp_id = $exp AND cell = $cell AND arm_label = $arm AND seed = $seed
    LIMIT 1
), s AS (
    SELECT s.t_s, s.written_bps * 8 / 1e6 AS written, s.nic_tx_bps * 8 / 1e6 AS nic_tx,
           s.nic_tx_pps / 1e3 AS nic_tx_kpps, s.relay_cpu AS relay, s.relay_thread_max_cpu AS relay_thread_max,
           s.host_cpu AS host, s.host_steal_cpu AS steal, s.loadgen_cpu AS loadgen, s.viewers::DOUBLE AS viewers,
           s.viewers_playing::DOUBLE AS viewers_playing, s.stalled_viewers::DOUBLE AS stalled_viewers,
           s.lag_p50_ms::DOUBLE AS p50, s.lag_p99_ms::DOUBLE AS p99, st.healthy::INT::DOUBLE AS step_health
    FROM job JOIN relayload_seconds s USING (k, src)
    LEFT JOIN relayload_steps st USING (k, src, step)
)
SELECT 'egress' AS track, t_s, series, value FROM s UNPIVOT (value FOR series IN (written, nic_tx))
UNION ALL
SELECT 'packets', t_s, series, value FROM s UNPIVOT (value FOR series IN (nic_tx_kpps))
UNION ALL
SELECT 'cpu', t_s, series, value FROM s UNPIVOT (value FOR series IN (relay, relay_thread_max, host, steal, loadgen))
UNION ALL
SELECT 'viewers', t_s, series, value FROM s UNPIVOT (value FOR series IN (viewers, viewers_playing, stalled_viewers))
UNION ALL
SELECT 'lag', t_s, series, value FROM s UNPIVOT (value FOR series IN (p50, p99))
UNION ALL
SELECT 'health', t_s, series, value FROM s UNPIVOT (value FOR series IN (step_health))
ORDER BY track, series, t_s;
