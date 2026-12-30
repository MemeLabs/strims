// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Unified node-level closed-loop uplink budget and answer pacing.

use std::collections::VecDeque;

use strims_base::time::{Duration, Time};

use crate::loop_meter::{CongestionLevel, LoopReading};
use crate::swarm_controller::flow::wire::PeerTier;

/// Default target utilization of estimated capacity on TCP/WebSocket links.
pub const TCP_UTILIZATION: f64 = 0.72;
/// Target utilization on WebRTC DataChannel stacks (reserving room for SCTP
/// framing and reverse-path SACKs).
pub const DC_UTILIZATION: f64 = 0.66;
/// Estimated control and SACK overhead reserved per active DataChannel peer
/// (bytes/s).
const DC_PER_PEER_TAX_BPS: f64 = 3_500.0;
/// Push overhead multiplier over raw chunk bytes (headers + integrity).
pub const PUSH_OVERHEAD: f64 = 1.06;
/// Initial floor budget before any capacity is measured (bytes/s): enough for
/// an idle relay to accept initial interior fanout and start probing.
pub const INITIAL_BUDGET_BPS: f64 = 200_000.0;
/// Minimum push budget floor (bytes/s).
const MIN_BUDGET_BPS: f64 = 32_000.0;
/// Maximum push budget cap (bytes/s).
const MAX_BUDGET_BPS: f64 = 256.0 * 1024.0 * 1024.0;
/// Slow-start probe cadence when `Clear` and demand is unmet (faster on pure
/// relays so flash-crowd holders scale up without overshooting constrained seeds).
const SLOW_START_STEP_INTERVAL: Duration = Duration::from_millis(350);
const RELAY_SLOW_START_STEP_INTERVAL: Duration = Duration::from_millis(200);
/// Slow-start multiplicative step per interval.
const SEED_SLOW_START_FACTOR: f64 = 1.45;
const RELAY_SLOW_START_FACTOR: f64 = 1.6;
/// Steady additive probe cadence after the first congestion event.
const STEADY_PROBE_INTERVAL: Duration = Duration::from_secs(2);
/// Maximum exponentially backed-off steady probe interval on a seed after
/// repeated probe overloads at a copy boundary.
const MAX_STEADY_PROBE_INTERVAL: Duration = Duration::from_secs(16);
/// Steady probe fractional step.
const STEADY_PROBE_FRACTION: f64 = 0.12;
/// Cooldown after a congestion backoff before probing upward again.
const BACKOFF_COOLDOWN: Duration = Duration::from_secs(2);
/// Multiplicative cut applied on `Congested`.
const CONGESTED_CUT: f64 = 0.78;
/// Multiplicative cut applied on `Severe`.
const SEVERE_CUT: f64 = 0.62;
/// Minimum interval between consecutive multiplicative cuts so one standing
/// queue episode does not collapse budget to zero.
const MIN_CUT_INTERVAL: Duration = Duration::from_millis(400);
/// Sustained ticks (at 100 ms) of committed-push delivery shortfall behind a
/// standing queue before a relay cuts its budget to match delivered rate.
const SHORTFALL_TICKS: u8 = 5;
/// Delivery-to-committed ratio below which a relay is failing to carry its own
/// committed push subscriptions.
const SHORTFALL_RATIO: f64 = 0.75;
/// Standing shared queue threshold accompanying a committed-push shortfall.
const SHORTFALL_QUEUE: Duration = Duration::from_millis(40);
/// Minimum committed push rate (bytes/s) before shortfall shedding applies.
const MIN_SHORTFALL_COMMITTED_BPS: f64 = 48_000.0;
/// A relay that keeps its children probes within this multiple of its
/// capacity reading (plus one stream).
const RELAY_PROBE_HEADROOM: f64 = 1.25;
/// Strain a relay holds before its budget steps below what it committed,
/// shedding children.
const SHED_HOLD: Duration = Duration::from_secs(3);
/// Gap between strained ticks that ends a relay's strain.
const STRAIN_GAP: Duration = Duration::SECOND;
/// Share of the committed rate a relay's budget steps down a step.
const SHED_STEP: f64 = 0.05;
/// Interval between a relay's budget steps.
const SHED_INTERVAL: Duration = Duration::SECOND;
/// Sustained ticks (at 100 ms) of multi-target push queue wait before cutting
/// the push budget directly (catches startup overload and abrupt capacity drops
/// even when link drop-tail queues cap RTT excess).
const PUSH_WAIT_CUT_TICKS: u8 = 2;
const PUSH_WAIT_CONGESTED: Duration = Duration::from_millis(200);
const PUSH_WAIT_SEVERE: Duration = Duration::from_millis(400);
/// Target queueing delay below which pull answers grow cleanly.
const ANSWER_TARGET_DELAY: Duration = Duration::from_millis(40);
/// Deep standing delay threshold that engages answer pacing within a quarter span.
const ANSWER_DEEP_MULT: i64 = 4;
/// Standing queue observation horizon for engaging/disengaging answer pacing.
const ANSWER_STANDING_SPAN: Duration = Duration::SECOND;
/// Minimum cadence between AIMD rate updates on the answer pacer.
const ANSWER_MOVE_INTERVAL: Duration = Duration::from_millis(200);
/// Minimum share of recent written bytes from answers for delay-driven pacing.
const ANSWER_ENGAGE_SHARE: f64 = 0.25;
/// Minimum answer repair rate floor during congestion (bytes/s).
pub const ANSWER_FLOOR_BPS: f64 = 32_000.0;
/// Answer rate floor on a severely congested seed (bytes/s).
const SEED_SEVERE_ANSWER_BPS: f64 = 16_000.0;
/// Answer bucket span (seconds) and minimum burst bytes.
const ANSWER_BUCKET_SPAN: f64 = 0.03;
const ANSWER_BUCKET_MIN: f64 = 8_192.0;
/// Residual answer rate cap for defectors while uplink is `Clear` (bytes/s).
const DEFECTOR_ANSWER_BPS: f64 = 16_000.0;
/// Defector token bucket ceiling.
const DEFECTOR_BUCKET_MAX: f64 = 8_192.0;

/// Node-wide uplink budget and closed-loop answer token bucket.
#[derive(Debug)]
pub(crate) struct UplinkBudget {
    /// Current target push budget in runner payload bytes/s.
    push_budget_bps: f64,
    /// Whether the node has observed at least one shared congestion event.
    seen_congestion: bool,
    /// Last time the budget probed upward.
    last_probe_at: Time,
    /// Last time the budget cut on congestion.
    last_cut_at: Time,
    /// Exponential backoff exponent when upward probes repeatedly trigger congestion.
    probe_backoff_exp: u32,
    /// Consecutive ticks where delivered rate fell well short of committed push
    /// rate behind a standing shared queue.
    shortfall_ticks: u8,
    /// Consecutive ticks where multi-target push queue wait exceeded threshold.
    push_wait_ticks: u8,
    /// Start of a relay's current strain (congestion or shortfall).
    strain_since: Time,
    /// Last strained tick of a relay.
    strained_at: Time,
    /// Last time a relay's budget stepped down under strain.
    stepped_at: Time,
    /// Last congestion level observed.
    congestion: CongestionLevel,
    /// Last known DataChannel share (`0.0..=1.0`).
    dc_share: f64,
    /// Whether `Told` oracle capacity is active.
    is_told: bool,
    /// Closed-loop queue-delay answer pacer state.
    answer_engaged: bool,
    answer_aimd_bps: f64,
    answer_tokens: f64,
    answer_rate_bps: f64,
    answer_paced: bool,
    answer_refilled: Time,
    answer_moved: Time,
    answer_waited: bool,
    answer_limited: bool,
    answer_last_limited: Time,
    answer_sent_tick: u64,
    total_written_tick: u64,
    /// Sliding 1 s history: `(at, queue_signal, answer_bytes, total_bytes)`.
    answer_hist: VecDeque<(Time, Option<Duration>, u64, u64)>,
    /// Answer token bucket for defector peers.
    defector_tokens: f64,
    defector_refilled: Time,
}

impl Default for UplinkBudget {
    fn default() -> Self {
        UplinkBudget {
            push_budget_bps: INITIAL_BUDGET_BPS,
            seen_congestion: false,
            last_probe_at: Time::NIL,
            last_cut_at: Time::NIL,
            probe_backoff_exp: 0,
            shortfall_ticks: 0,
            push_wait_ticks: 0,
            strain_since: Time::NIL,
            strained_at: Time::NIL,
            stepped_at: Time::NIL,
            congestion: CongestionLevel::Clear,
            dc_share: 0.0,
            is_told: false,
            answer_engaged: false,
            answer_aimd_bps: 128_000.0,
            answer_tokens: ANSWER_BUCKET_MIN,
            answer_rate_bps: INITIAL_BUDGET_BPS,
            answer_paced: false,
            answer_refilled: Time::NIL,
            answer_moved: Time::NIL,
            answer_waited: false,
            answer_limited: false,
            answer_last_limited: Time::NIL,
            answer_sent_tick: 0,
            total_written_tick: 0,
            answer_hist: VecDeque::with_capacity(16),
            defector_tokens: ANSWER_BUCKET_MIN,
            defector_refilled: Time::NIL,
        }
    }
}

impl UplinkBudget {
    /// Target utilization factor for the current transport mix and margin.
    pub(crate) fn utilization(&self, margin: f64) -> f64 {
        let base = TCP_UTILIZATION * (1.0 - self.dc_share) + DC_UTILIZATION * self.dc_share;
        (base * margin).clamp(0.25, 0.92)
    }

    /// Current push budget in bytes/s.
    pub(crate) fn push_budget_bps(&self) -> f64 {
        self.push_budget_bps
    }

    /// Latest congestion level.
    pub(crate) fn congestion(&self) -> CongestionLevel {
        self.congestion
    }

    /// Whether congestion-driven AIMD answer pacing is currently engaged.
    pub(crate) fn is_answer_paced(&self) -> bool {
        self.answer_engaged
    }

    /// Records bytes written to the wire (pushes or answers) for answer-share
    /// tracking.
    pub(crate) fn record_written(&mut self, bytes: u64, is_answer: bool) {
        self.total_written_tick = self.total_written_tick.saturating_add(bytes);
        if is_answer {
            self.answer_sent_tick = self.answer_sent_tick.saturating_add(bytes);
        }
    }

    /// Updates the node budget on a tick from the latest [`LoopReading`] and
    /// low-quantile push queue wait.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn tick(
        &mut self,
        now: Time,
        reading: &LoopReading,
        committed_push_bps: f64,
        unmet_demand: bool,
        min_step_bps: f64,
        peer_count: usize,
        margin: f64,
        seeds_any: bool,
        keeps_children: bool,
        push_only_wait: Option<Duration>,
        answer_queue_wait: Option<Duration>,
    ) {
        self.congestion = reading.congestion;
        self.dc_share = reading.datachannel_share;
        self.is_told = reading.is_told;

        let eta = self.utilization(margin);
        let dc_tax = self.dc_share * (peer_count as f64) * DC_PER_PEER_TAX_BPS;

        // Exact oracle mode (`UploadMeterKind::Told`): track hint directly.
        if reading.is_told {
            if let Some(cap) = reading.capacity_bps {
                let net = (cap * eta - dc_tax).max(MIN_BUDGET_BPS);
                self.push_budget_bps = net.clamp(MIN_BUDGET_BPS, MAX_BUDGET_BPS);
            }
            self.update_answer_pace(
                now,
                reading,
                committed_push_bps,
                min_step_bps,
                eta,
                dc_tax,
                seeds_any,
                answer_queue_wait,
            );
            return;
        }

        // Track sustained multi-target push queue backlog on seeds (lower
        // quantile across active push targets, immune to a single slow peer).
        if seeds_any && push_only_wait.is_some_and(|w| w >= PUSH_WAIT_CONGESTED) {
            self.push_wait_ticks = self.push_wait_ticks.saturating_add(1);
        } else {
            self.push_wait_ticks = 0;
        }
        let push_queue_overload = self.push_wait_ticks >= PUSH_WAIT_CUT_TICKS;
        let push_queue_severe =
            push_queue_overload && push_only_wait.is_some_and(|w| w >= PUSH_WAIT_SEVERE);

        // Detect sustained delivery shortfall on an overcommitted relay behind
        // a shared standing queue (e.g. competing TCP upload that throttled the
        // relay's link while TCP cwnd keeps transport unsent near zero).
        let relay_standing_queue = !seeds_any
            && reading.active_links >= 2
            && reading.shared_queue.is_some_and(|q| q >= SHORTFALL_QUEUE);
        let shortfall_now = relay_standing_queue
            && committed_push_bps >= MIN_SHORTFALL_COMMITTED_BPS
            && reading.delivered_bps > 0.0
            && reading.delivered_bps < committed_push_bps * SHORTFALL_RATIO;
        if shortfall_now {
            self.shortfall_ticks = self.shortfall_ticks.saturating_add(1);
        } else {
            self.shortfall_ticks = 0;
        }
        let relay_shortfall = self.shortfall_ticks >= SHORTFALL_TICKS;

        // Fast multiplicative backoff on shared congestion, sustained multi-target
        // push queue overload, or sustained relay shortfall.
        if matches!(
            reading.congestion,
            CongestionLevel::Congested | CongestionLevel::Severe
        ) || push_queue_overload
            || relay_shortfall
        {
            self.seen_congestion = true;
            let can_cut = self.last_cut_at.is_nil() || now - self.last_cut_at >= MIN_CUT_INTERVAL;
            if can_cut {
                if seeds_any
                    && !self.last_probe_at.is_nil()
                    && now - self.last_probe_at <= Duration::from_secs(6)
                {
                    self.probe_backoff_exp = self.probe_backoff_exp.saturating_add(1).min(3);
                }
                let cut = if reading.congestion == CongestionLevel::Severe || push_queue_severe {
                    SEVERE_CUT
                } else {
                    CONGESTED_CUT
                };
                let live_rate = match (
                    reading.delivered_bps > 0.0,
                    reading.recent_carried_bps > 0.0,
                ) {
                    (true, true) => reading.delivered_bps.min(reading.recent_carried_bps * 1.25),
                    (true, false) => reading.delivered_bps,
                    (false, true) => reading.recent_carried_bps,
                    (false, false) => 0.0,
                };
                let delivered_target = if live_rate > 0.0 {
                    let util = if relay_shortfall && reading.congestion < CongestionLevel::Congested
                    {
                        0.85
                    } else {
                        eta
                    };
                    (live_rate * util - dc_tax).max(MIN_BUDGET_BPS)
                } else {
                    self.push_budget_bps * cut
                };
                let answer_share = self.recent_answer_share(now);
                let stepped = if keeps_children {
                    self.relay_cut(now, committed_push_bps, delivered_target)
                } else if !seeds_any && live_rate > 0.0 {
                    if answer_share >= 0.45 && committed_push_bps <= delivered_target {
                        // Congestion is dominated by pull answers while committed
                        // pushes already fit inside `delivered_target`: do not
                        // shed push children (which would amplify the pull flood).
                        self.push_budget_bps
                            .min(delivered_target.max(committed_push_bps))
                    } else {
                        // Never decay a relay's push budget below half of what
                        // its uplink is actively delivering so sustained pull
                        // congestion cannot crush push budget below one stripe.
                        let floor = (delivered_target * 0.5).max(MIN_BUDGET_BPS);
                        (self.push_budget_bps * cut)
                            .min(delivered_target)
                            .max(floor)
                    }
                } else {
                    (self.push_budget_bps * cut).min(delivered_target)
                };
                self.push_budget_bps = stepped.clamp(MIN_BUDGET_BPS, MAX_BUDGET_BPS);
                self.last_cut_at = now;
                self.last_probe_at = now;
                self.shortfall_ticks = 0;
                self.push_wait_ticks = 0;
            }
        } else {
            let cooldown_over =
                self.last_cut_at.is_nil() || now - self.last_cut_at >= BACKOFF_COOLDOWN;
            // Before any congestion on a non-seed relay, keep initial budget
            // high enough for at least 4 stripes (scales cleanly to 8+ Mibit/s
            // streams without forcing startup refusals).
            if !seeds_any && !self.seen_congestion && reading.congestion == CongestionLevel::Clear {
                let start_floor = INITIAL_BUDGET_BPS.max(min_step_bps * 4.0);
                if self.push_budget_bps < start_floor {
                    self.push_budget_bps = start_floor;
                }
            }
            // Pull up to verified capacity floor only when Clear and past backoff
            // cooldown; on seeds after congestion use live 1 s carried rate so an
            // aged pre-drop peak never snaps the budget back into overload.
            if reading.congestion == CongestionLevel::Clear && cooldown_over {
                let lift_src = if seeds_any && self.seen_congestion {
                    (reading.recent_carried_bps > 0.0).then_some(reading.recent_carried_bps)
                } else {
                    reading.capacity_bps
                };
                if let Some(cap) = lift_src {
                    let cap_target = (cap * eta - dc_tax).max(MIN_BUDGET_BPS);
                    if cap_target > self.push_budget_bps {
                        self.push_budget_bps = cap_target;
                    }
                }
            }

            // Closed-loop probing when Clear and push demand is unmet.
            let ceiling_cap = reading
                .ceiling_bps
                .map(|c| (c * eta - dc_tax).max(MIN_BUDGET_BPS));
            let queue_low = reading
                .shared_queue
                .is_none_or(|q| q < Duration::from_millis(20));
            // Before first congestion on an uncongested high-bitrate or
            // high-rate relay, proactively grow headroom as commitments
            // approach budget so capable relays (e.g. fiber viewers on 4-8+
            // Mibit/s streams) scale up without first refusing children onto
            // weaker peers, while thin low-bitrate relays probe only on unmet
            // demand.
            let proactive_relay = !seeds_any
                && !self.seen_congestion
                && queue_low
                && (min_step_bps * 16.0 >= 500_000.0 || committed_push_bps >= 500_000.0)
                && (committed_push_bps <= 0.0
                    || reading.delivered_bps >= committed_push_bps * 0.80)
                && (committed_push_bps >= self.push_budget_bps * 0.60
                    || committed_push_bps + min_step_bps * 2.0 > self.push_budget_bps);
            if reading.congestion == CongestionLevel::Clear
                && (unmet_demand || proactive_relay)
                && cooldown_over
            {
                let near_budget = committed_push_bps >= self.push_budget_bps * 0.70
                    || committed_push_bps + min_step_bps > self.push_budget_bps
                    || proactive_relay;
                if near_budget && (!seeds_any || self.seen_congestion || queue_low) {
                    let interval = if self.seen_congestion {
                        if seeds_any {
                            let mult = 1i64 << self.probe_backoff_exp;
                            (STEADY_PROBE_INTERVAL * mult).min(MAX_STEADY_PROBE_INTERVAL)
                        } else {
                            STEADY_PROBE_INTERVAL
                        }
                    } else if seeds_any {
                        SLOW_START_STEP_INTERVAL
                    } else {
                        RELAY_SLOW_START_STEP_INTERVAL
                    };
                    if self.last_probe_at.is_nil() || now - self.last_probe_at >= interval {
                        let next = if self.seen_congestion {
                            let step = if seeds_any {
                                (self.push_budget_bps * STEADY_PROBE_FRACTION).max(16_000.0)
                            } else {
                                (self.push_budget_bps * STEADY_PROBE_FRACTION)
                                    .max(min_step_bps.max(16_000.0))
                            };
                            self.push_budget_bps + step
                        } else {
                            let factor = if seeds_any {
                                SEED_SLOW_START_FACTOR
                            } else {
                                RELAY_SLOW_START_FACTOR
                            };
                            (self.push_budget_bps * factor).max(self.push_budget_bps + 32_000.0)
                        };
                        let mut bounded = match ceiling_cap {
                            Some(cap) if seeds_any => next.min(cap),
                            Some(cap) => next.min(cap + min_step_bps * 0.5),
                            None => next,
                        };
                        if keeps_children {
                            // It sheds only a step at a time, so it admits
                            // only within its capacity reading's headroom; a
                            // probe only raises its budget.
                            if let Some(cap) = reading.capacity_bps {
                                bounded = bounded.min(cap * RELAY_PROBE_HEADROOM + min_step_bps);
                            }
                            bounded = bounded.max(self.push_budget_bps);
                        }
                        self.push_budget_bps = bounded.clamp(MIN_BUDGET_BPS, MAX_BUDGET_BPS);
                        self.last_probe_at = now;
                        if self.seen_congestion
                            && self.probe_backoff_exp > 0
                            && !self.last_cut_at.is_nil()
                            && now - self.last_cut_at >= Duration::from_secs(12)
                        {
                            self.probe_backoff_exp = self.probe_backoff_exp.saturating_sub(1);
                        }
                    }
                }
            }
        }

        // Never exceed configured driver hint (rate limit).
        if let Some(hint) = reading.hint_bps {
            let max_from_hint = (hint as f64 * eta - dc_tax).max(MIN_BUDGET_BPS);
            if self.push_budget_bps > max_from_hint {
                self.push_budget_bps = max_from_hint;
            }
        }

        self.update_answer_pace(
            now,
            reading,
            committed_push_bps,
            min_step_bps,
            eta,
            dc_tax,
            seeds_any,
            answer_queue_wait,
        );
    }

    /// Share of bytes written over the last quarter standing span (including
    /// the current tick) that came from pull answers.
    fn recent_answer_share(&self, now: Time) -> f64 {
        let quarter_idx = self
            .answer_hist
            .iter()
            .rposition(|&(t, ..)| now - t >= ANSWER_STANDING_SPAN / 4)
            .map_or(0, |i| i + 1);
        let (hist_sent, hist_written) = self
            .answer_hist
            .range(quarter_idx..)
            .fold((0u64, 0u64), |(s, w), &(.., b, all)| (s + b, w + all));
        let sent = hist_sent.saturating_add(self.answer_sent_tick);
        let written = hist_written.saturating_add(self.total_written_tick);
        if written == 0 {
            0.0
        } else {
            (sent as f64 / written as f64).min(1.0)
        }
    }

    /// A relay's budget on a strained tick, to cut to `target`: it stops
    /// admitting past what it committed at once, and once the strain has
    /// held [`SHED_HOLD`] it steps down [`SHED_STEP`] of the committed rate
    /// each [`SHED_INTERVAL`], to no less than `target`, shedding children
    /// a step at a time.
    fn relay_cut(&mut self, now: Time, committed_bps: f64, target: f64) -> f64 {
        if self.strained_at.is_nil() || now - self.strained_at > STRAIN_GAP {
            self.strain_since = now;
        }
        self.strained_at = now;
        let kept = self.push_budget_bps.min(committed_bps.max(target));
        let step_due = self.stepped_at.is_nil() || now - self.stepped_at >= SHED_INTERVAL;
        if now - self.strain_since >= SHED_HOLD && step_due {
            self.stepped_at = now;
            (kept.min(committed_bps) - committed_bps * SHED_STEP).max(target)
        } else {
            kept
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn update_answer_pace(
        &mut self,
        now: Time,
        reading: &LoopReading,
        committed_push_bps: f64,
        min_step_bps: f64,
        eta: f64,
        dc_tax: f64,
        seeds_any: bool,
        push_wait: Option<Duration>,
    ) {
        self.refill(now);
        let q_signal = match (reading.shared_queue, push_wait) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let sent = std::mem::take(&mut self.answer_sent_tick);
        let written = std::mem::take(&mut self.total_written_tick);
        if std::mem::take(&mut self.answer_waited) {
            self.answer_last_limited = now;
        }

        self.answer_hist.push_back((now, q_signal, sent, written));
        while self
            .answer_hist
            .get(1)
            .is_some_and(|&(t, ..)| now - t >= ANSWER_STANDING_SPAN)
        {
            self.answer_hist.pop_front();
        }

        let least = |span: Duration| {
            let from = self
                .answer_hist
                .iter()
                .rposition(|&(t, ..)| now - t >= span)?;
            self.answer_hist
                .range(from..)
                .map(|&(_, d, ..)| d)
                .min()
                .flatten()
        };
        let quarter_idx = self
            .answer_hist
            .iter()
            .rposition(|&(t, ..)| now - t >= ANSWER_STANDING_SPAN / 4)
            .map_or(0, |i| i + 1);
        let (q_sent, q_written) = self
            .answer_hist
            .range(quarter_idx..)
            .fold((0u64, 0u64), |(s, w), &(.., b, all)| (s + b, w + all));
        let share = if q_written == 0 {
            1.0
        } else {
            (q_sent as f64 / q_written as f64).min(1.0)
        };

        let standing = least(ANSWER_STANDING_SPAN);
        let settled = least(ANSWER_STANDING_SPAN / 4);
        let floor = if seeds_any && reading.congestion == CongestionLevel::Severe {
            SEED_SEVERE_ANSWER_BPS
        } else {
            ANSWER_FLOOR_BPS
        };

        let high_rate_seed =
            seeds_any && min_step_bps * 16.0 >= 750_000.0 && committed_push_bps >= 750_000.0;
        let target_delay = if high_rate_seed {
            ANSWER_TARGET_DELAY / 2
        } else {
            ANSWER_TARGET_DELAY
        };

        if !self.answer_engaged {
            let deep = settled.filter(|&d| d > target_delay * ANSWER_DEEP_MULT);
            let stood = standing.filter(|&d| d > target_delay);
            let congested_trig = matches!(
                reading.congestion,
                CongestionLevel::Congested | CongestionLevel::Severe
            ) && share >= 0.15;
            let trigger_d = deep.or(stood);
            if (trigger_d.is_some() && share >= ANSWER_ENGAGE_SHARE) || congested_trig {
                let d_secs = trigger_d.or(q_signal).unwrap_or(target_delay).as_secs_f64();
                let target_secs = target_delay.as_secs_f64();
                let full = (1.0 - 0.5 * (d_secs - target_secs).max(0.0) / target_secs).max(0.5);
                let cut = 1.0 - share * (1.0 - full);
                let recent_sent: u64 = self.answer_hist.iter().skip(1).map(|&(.., b, _)| b).sum();
                let span_secs = self
                    .answer_hist
                    .front()
                    .map_or(1.0, |&(t, ..)| (now - t).as_secs_f64().max(0.25));
                let measured_rate = recent_sent as f64 / span_secs;
                let init_floor = if deep.is_some() || congested_trig {
                    floor
                } else {
                    floor.max(64_000.0)
                };
                let mut init = (measured_rate * cut).clamp(init_floor, MAX_BUDGET_BPS);
                // When shared congestion triggers pacing, cap initial answer rate
                // by current delivered spare headroom so pull lock-in stops on tick 1.
                if congested_trig && reading.delivered_bps > 0.0 && committed_push_bps > 0.0 {
                    let spare = (reading.delivered_bps * 0.85 - committed_push_bps).max(floor);
                    init = init.min(spare);
                }
                self.answer_aimd_bps = init;
                self.answer_engaged = true;
                self.answer_moved = now;
                self.answer_limited = false;
            }
        } else {
            let bound_lately = !self.answer_last_limited.is_nil()
                && now - self.answer_last_limited < ANSWER_STANDING_SPAN;
            let covered = self
                .answer_hist
                .front()
                .is_some_and(|&(t, ..)| now - t >= ANSWER_STANDING_SPAN);
            let flowed = covered && self.answer_hist.iter().skip(1).any(|&(.., b, _)| b > 0);
            if flowed
                && !bound_lately
                && reading.congestion == CongestionLevel::Clear
                && standing.is_none_or(|d| d < target_delay / 2)
            {
                self.answer_engaged = false;
                self.answer_limited = false;
            } else if self.answer_moved.is_nil() || now - self.answer_moved >= ANSWER_MOVE_INTERVAL
            {
                let d_opt = settled.or_else(|| {
                    (reading.congestion == CongestionLevel::Clear).then_some(Duration::ZERO)
                });
                if let Some(d) = d_opt {
                    self.answer_moved = now;
                    let limited = std::mem::take(&mut self.answer_limited);
                    let d_secs = d.as_secs_f64();
                    let target_secs = target_delay.as_secs_f64();
                    if share < ANSWER_ENGAGE_SHARE {
                        if limited {
                            self.answer_aimd_bps *= 2.0;
                        }
                    } else if d_secs < target_secs {
                        if limited && d_secs < target_secs * 0.5 {
                            self.answer_aimd_bps *= 2.0;
                        } else if limited {
                            let add = (self.answer_aimd_bps * 0.15).max(12_000.0)
                                * (1.0 - d_secs / target_secs);
                            self.answer_aimd_bps += add;
                        }
                    } else {
                        let full = (1.0 - 0.5 * (d_secs - target_secs) / target_secs).max(0.5);
                        self.answer_aimd_bps *= 1.0 - share * (1.0 - full);
                    }
                    self.answer_aimd_bps = self.answer_aimd_bps.clamp(floor, MAX_BUDGET_BPS);
                }
            }
        }

        // Bound total pull-answer rate to measured spare uplink headroom above
        // committed pushes:
        // - on a high-bitrate seed (>= 6 Mbit/s stream with >= 750 KB/s
        //   committed pushes), so pull storms cannot overflow shallow home
        //   uplink buffers;
        // - on any relay that has already observed congestion (so
        //   `capacity_bps` reflects a real uplink ceiling, never throttling
        //   uncongested fiber viewers) while serving pushes or actively
        //   congested/paced, so unpaced pull bursts cannot overflow its uplink
        //   and starve its push tree.
        let spare_cap = if high_rate_seed {
            let cap_est = reading
                .capacity_bps
                .map(|c| (c * eta - dc_tax).max(MIN_BUDGET_BPS))
                .unwrap_or(self.push_budget_bps);
            let avail = cap_est.min(self.push_budget_bps);
            let min_spare = if reading.congestion == CongestionLevel::Clear {
                floor.max(128_000.0)
            } else {
                floor
            };
            Some((avail - committed_push_bps).max(min_spare))
        } else if !seeds_any
            && self.seen_congestion
            && (committed_push_bps > 0.0
                || self.answer_engaged
                || reading.congestion != CongestionLevel::Clear)
            && let Some(cap) = reading.capacity_bps
        {
            let avail = (cap * 0.90 - dc_tax).max(MIN_BUDGET_BPS);
            let min_spare = if reading.congestion == CongestionLevel::Clear {
                (cap * 0.08).max(floor)
            } else {
                floor
            };
            Some((avail - committed_push_bps).max(min_spare))
        } else {
            None
        };

        if self.answer_engaged {
            let was_paced = self.answer_paced;
            self.answer_paced = true;
            let rate = self.answer_aimd_bps.max(floor);
            if let Some(cap) = spare_cap {
                self.answer_aimd_bps = self.answer_aimd_bps.min(cap.max(floor));
                self.answer_rate_bps = rate.min(cap);
            } else {
                self.answer_rate_bps = rate;
            }
            if !was_paced {
                self.answer_tokens = self.answer_bucket_cap();
                self.answer_refilled = now;
            } else {
                self.answer_tokens = self.answer_tokens.min(self.answer_bucket_cap());
            }
        } else if let Some(cap) = spare_cap {
            let was_paced = self.answer_paced;
            self.answer_paced = true;
            self.answer_rate_bps = cap;
            if !was_paced {
                self.answer_tokens = self.answer_bucket_cap();
                self.answer_refilled = now;
            } else {
                self.answer_tokens = self.answer_tokens.min(self.answer_bucket_cap());
            }
        } else {
            self.answer_paced = false;
            self.answer_rate_bps = MAX_BUDGET_BPS;
        }
    }

    fn refill(&mut self, now: Time) {
        if self.answer_refilled.is_nil() {
            self.answer_refilled = now;
            self.answer_tokens = self.answer_bucket_cap();
        } else if now > self.answer_refilled {
            let dt = (now - self.answer_refilled).as_secs_f64();
            self.answer_tokens =
                (self.answer_tokens + self.answer_rate_bps * dt).min(self.answer_bucket_cap());
            self.answer_refilled = now;
        }

        if self.defector_refilled.is_nil() {
            self.defector_refilled = now;
            self.defector_tokens = DEFECTOR_BUCKET_MAX;
        } else if now > self.defector_refilled {
            let dt = (now - self.defector_refilled).as_secs_f64();
            self.defector_tokens =
                (self.defector_tokens + DEFECTOR_ANSWER_BPS * dt).min(DEFECTOR_BUCKET_MAX);
            self.defector_refilled = now;
        }
    }

    fn answer_bucket_cap(&self) -> f64 {
        (self.answer_rate_bps * ANSWER_BUCKET_SPAN).max(ANSWER_BUCKET_MIN)
    }

    /// Whether an answer to a peer of `tier` is admitted by the answer gate.
    pub(crate) fn admits_answer(&mut self, now: Time, tier: PeerTier) -> bool {
        self.refill(now);
        match tier {
            PeerTier::Defector => {
                self.congestion == CongestionLevel::Clear && self.defector_tokens > 0.0
            }
            PeerTier::Contributor | PeerTier::Participant | PeerTier::Newcomer => {
                if !self.answer_paced || self.answer_tokens > 0.0 {
                    true
                } else {
                    if self.answer_engaged {
                        self.answer_waited = true;
                        self.answer_limited = true;
                    }
                    false
                }
            }
        }
    }

    /// Charges `bytes` for an answer sent to a peer of `tier`.
    pub(crate) fn spend_answer(&mut self, now: Time, tier: PeerTier, bytes: u64) {
        self.refill(now);
        let b = bytes as f64;
        if tier == PeerTier::Defector {
            self.defector_tokens -= b;
        }
        if self.answer_paced {
            self.answer_tokens -= b;
        }
    }

    /// Non-mutating check matching [`Self::admits_answer`] for `wants_write`.
    pub(crate) fn can_admit_answer(&self, tier: PeerTier) -> bool {
        match tier {
            PeerTier::Defector => {
                self.congestion == CongestionLevel::Clear && self.defector_tokens > 0.0
            }
            PeerTier::Contributor | PeerTier::Participant | PeerTier::Newcomer => {
                !self.answer_paced || self.answer_tokens > 0.0
            }
        }
    }

    /// Next time an exhausted answer bucket refills, if pacing is active.
    pub(crate) fn next_answer_wake(&self, now: Time) -> Option<Time> {
        if self.answer_paced && self.answer_tokens <= 0.0 && !self.answer_refilled.is_nil() {
            let need = (-self.answer_tokens).max(1.0);
            let secs = (need / self.answer_rate_bps.max(1.0)).clamp(0.005, 0.2);
            let at = self.answer_refilled + Duration::from_secs_f64(secs);
            if at > now {
                return Some(at);
            }
        }
        None
    }
}
