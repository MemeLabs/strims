// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Child push-tree management, relay Soft Thicket admission/shedding, and
//! source-clock stream rate estimation (`push.rs`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use strims_base::time::{Duration, Time};
use strims_binmap::Bin;

use crate::codec::{Delays, Stream};
use crate::loop_meter::PeerLinkInfo;
use crate::runner::PeerKey;
use crate::swarm_controller::flow::budget::PUSH_OVERHEAD;
use crate::swarm_controller::flow::wire::PeerTier;

/// How long a child's link stays stalled before a relay that keeps its
/// children evicts it.
pub const STALL_EVICT: Duration = Duration::from_secs(2);
/// Interval for periodic parent switch evaluation and open timeouts.
pub const PARENT_CHECK_INTERVAL: Duration = Duration::from_millis(500);
/// Timeout for an unanswered `STREAM_REQUEST`.
pub const OPEN_TIMEOUT: Duration = Duration::from_millis(800);
/// Backoff after a peer declines (`STREAM_CLOSE`) or times out an unparented request.
pub const DECLINE_BACKOFF: Duration = Duration::from_millis(600);
/// Maximum decline backoff cap when unparented (fast failover during flash crowds).
const MAX_UNPARENTED_DECLINE_BACKOFF: Duration = Duration::from_secs(4);
/// Backoff after a peer declines a make-before-break switch request while we
/// already hold a working parent.
const SWITCH_DECLINE_BACKOFF: Duration = Duration::from_secs(4);
/// Maximum decline backoff cap when already parented.
const MAX_DECLINE_BACKOFF: Duration = Duration::from_secs(16);
/// Initial backoff when pruning a parent that never delivered a push.
const PRUNE_BACKOFF_ZERO: Duration = Duration::from_secs(8);
/// Initial backoff when pruning a parent that previously delivered pushes.
const PRUNE_BACKOFF_PUSHED: Duration = Duration::from_secs(2);
/// Maximum prune backoff doublings.
const MAX_PRUNE_DOUBLINGS: u32 = 3;
/// Delivery span that resets a parent's consecutive prune streak.
const SERVED_SPAN: Duration = Duration::from_secs(10);
/// Maximum age of a candidate's last announcement on a stream.
pub const CANDIDATE_FRESHNESS: Duration = Duration::from_secs(3);
/// Post-open hold before switching away from a delivering parent.
const SWITCH_HOLD: Duration = Duration::from_secs(4);
/// Consecutive checks a challenger must beat the parent to trigger a switch.
const SWITCH_STREAK: u8 = 3;
/// Minimum absolute and relative lag improvement required to switch parents.
const SWITCH_MARGIN_MS: f64 = 50.0;
const SWITCH_RATIO: f64 = 0.75;
/// Push deadline bounds (capped below `PUSH_STALE` so overdue chunks start
/// pull repair before sender-side stale push drops).
pub const DEADLINE_MIN: Duration = Duration::from_millis(80);
pub const DEADLINE_MAX: Duration = Duration::from_millis(950);
pub const DEADLINE_INITIAL: Duration = Duration::from_millis(250);
/// Probation deadline cap for a parent that has not yet delivered any push.
pub const ZERO_DELIVERY_DEADLINE_CAP: Duration = Duration::from_millis(350);
const DEADLINE_MARGIN_MS: f64 = 65.0;
const PEAK_DECAY_SECS: f64 = 5.0;
/// Recheck cadence for an overdue push held because pull isn't faster.
pub const RELEASE_RECHECK: Duration = Duration::from_millis(80);
/// Two-speed prune thresholds.
const ZERO_DELIVERY_SILENCE: Duration = Duration::from_millis(550);
const ZERO_DELIVERY_MISSES: u64 = 2;
const ABRUPT_DEATH_SILENCE: Duration = Duration::from_millis(850);
const ABRUPT_DEATH_MISSES: u32 = 3;
const SUSTAINED_MISS_RATE: f64 = 0.30;
const SUSTAINED_MIN_EXPECTED: u64 = 48;
const SUSTAINED_MIN_AGE: Duration = Duration::from_secs(3);
const MISS_EWMA_ALPHA: f64 = 1.0 / 24.0;
/// Maximum age of a queued push before dropping as stale.
pub const PUSH_STALE: Duration = Duration::SECOND;
/// How long an interior stream stays sticky with zero subscribers.
const INTERIOR_IDLE: Duration = Duration::from_secs(5);
/// Interior fanout allowed before stream rate is measured.
const UNMEASURED_FANOUT: usize = 4;
/// Extra-stream utilization share of node budget (reserving room for interior).
const EXTRA_SHARE: f64 = 0.85;
/// Span over which source-clock stream rate is measured.
const RATE_SPAN: Duration = Duration::from_secs(2);
/// Maximum rate samples retained.
const MAX_RATE_SAMPLES: usize = 128;
/// Interval between emitting `ANNOUNCE` reports to requesters.
pub const REPORT_INTERVAL: Duration = Duration::SECOND;
/// Lease lifetime of a neighbour's `ANNOUNCE` report request.
pub const REPORT_LEASE: Duration = Duration::from_secs(8);
/// Penalty (ms) added to unproven candidates so proven peers win close ties.
const UNPROVEN_PENALTY_MS: f64 = 25.0;
/// Maximum expected-chunk entries tracked per swarm.
pub const MAX_EXPECTED: usize = 4096;

/// Decaying-peak delay estimator for munro-burst push arrivals.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PeakDelay {
    mean_ms: f64,
    dev_ms: f64,
    peak_ms: f64,
    last_at: Time,
    samples: u64,
}

impl PeakDelay {
    pub(crate) fn new(initial_ms: f64, now: Time) -> PeakDelay {
        let init = initial_ms.clamp(100.0, 500.0);
        PeakDelay {
            mean_ms: init,
            dev_ms: init * 0.25,
            peak_ms: init,
            last_at: now,
            samples: 0,
        }
    }

    pub(crate) fn observe(&mut self, delay: Duration, now: Time) {
        let ms = (delay.as_secs_f64() * 1000.0).clamp(0.0, 2000.0);
        if self.samples == 0 {
            self.mean_ms = ms;
            self.dev_ms = (ms * 0.25).max(10.0);
            self.peak_ms = ms;
            self.last_at = now;
            self.samples = 1;
            return;
        }
        let dt = if now > self.last_at {
            (now - self.last_at).as_secs_f64()
        } else {
            0.0
        };
        let decay = (-dt / PEAK_DECAY_SECS).exp();
        self.peak_ms = (self.mean_ms + (self.peak_ms - self.mean_ms) * decay).max(ms);
        let diff = (ms - self.mean_ms).abs();
        self.mean_ms = self.mean_ms * 0.8 + ms * 0.2;
        self.dev_ms = self.dev_ms * 0.8 + diff * 0.2;
        self.last_at = now;
        self.samples = self.samples.saturating_add(1);
    }

    pub(crate) fn deadline(&self) -> Duration {
        let stat = self.mean_ms + 4.0 * self.dev_ms;
        let peak = self.peak_ms * 1.25;
        let ms = stat.max(peak) + DEADLINE_MARGIN_MS;
        let d = Duration::from_secs_f64((ms / 1000.0).max(0.0));
        d.clamp(DEADLINE_MIN, DEADLINE_MAX)
    }

    pub(crate) fn deadline_with_rtt(&self, peer_rtt: Duration) -> Duration {
        let floor = (peer_rtt + Duration::from_millis(50)).clamp(DEADLINE_MIN, DEADLINE_MAX);
        self.deadline().max(floor).min(DEADLINE_MAX)
    }

    pub(crate) fn mean_ms(&self) -> f64 {
        self.mean_ms
    }
}

/// Active open parent for one stream.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ParentState {
    pub(crate) peer: PeerKey,
    pub(crate) open_at: Time,
    pub(crate) from_bin: Bin,
    pub(crate) delivered: u64,
    pub(crate) hits: u64,
    pub(crate) late: u64,
    pub(crate) misses: u64,
    pub(crate) silent_misses: u32,
    pub(crate) expected_count: u64,
    pub(crate) miss_ewma: f64,
    pub(crate) last_push_at: Time,
    pub(crate) delay: PeakDelay,
    pub(crate) oldest_miss: Bin,
    pub(crate) hit_delays: Delays,
    pub(crate) repair_delays: Delays,
}

impl ParentState {
    pub(crate) fn new(peer: PeerKey, from_bin: Bin, init_lag_ms: f64, now: Time) -> ParentState {
        ParentState {
            peer,
            open_at: now,
            from_bin,
            delivered: 0,
            hits: 0,
            late: 0,
            misses: 0,
            silent_misses: 0,
            expected_count: 0,
            miss_ewma: 0.0,
            last_push_at: now,
            delay: PeakDelay::new(init_lag_ms, now),
            oldest_miss: Bin::NONE,
            hit_delays: Delays::default(),
            repair_delays: Delays::default(),
        }
    }

    pub(crate) fn on_hit(&mut self, push_delay: Duration, one_way_ms: Option<i64>, now: Time) {
        self.delivered = self.delivered.saturating_add(1);
        self.hits = self.hits.saturating_add(1);
        self.expected_count = self.expected_count.saturating_add(1);
        self.silent_misses = 0;
        self.last_push_at = now;
        self.miss_ewma *= 1.0 - MISS_EWMA_ALPHA;
        self.delay.observe(push_delay, now);
        if let Some(ms) = one_way_ms {
            self.hit_delays.sample(ms);
        }
    }

    pub(crate) fn on_late(&mut self, push_delay: Duration, now: Time) {
        self.delivered = self.delivered.saturating_add(1);
        self.late = self.late.saturating_add(1);
        self.silent_misses = 0;
        self.last_push_at = now;
        // Feed late push delays into PeakDelay so deadlines adapt upward
        // instead of remaining survivorship-biased below true delivery latency.
        self.delay.observe(push_delay, now);
    }

    pub(crate) fn on_miss(&mut self, chunk: Bin) {
        self.misses = self.misses.saturating_add(1);
        self.silent_misses = self.silent_misses.saturating_add(1);
        self.expected_count = self.expected_count.saturating_add(1);
        self.miss_ewma = self.miss_ewma * (1.0 - MISS_EWMA_ALPHA) + MISS_EWMA_ALPHA;
        if self.oldest_miss.is_none() || chunk < self.oldest_miss {
            self.oldest_miss = chunk;
        }
    }

    pub(crate) fn on_repair_delay(&mut self, one_way_ms: i64) {
        self.repair_delays.sample(one_way_ms);
    }

    /// Evaluates two-speed pruning rules. Returns `Some(zero_delivery)` if the
    /// parent should be pruned now.
    pub(crate) fn should_prune(&self, now: Time) -> Option<bool> {
        // Speed 1: Instant zero-delivery probation (liars / withholders).
        if self.delivered == 0 {
            if self.misses >= ZERO_DELIVERY_MISSES
                || (self.misses >= 1 && now - self.open_at >= ZERO_DELIVERY_SILENCE)
            {
                return Some(true);
            }
            return None;
        }
        // Speed 2: Abrupt-death fast failover.
        if self.silent_misses >= ABRUPT_DEATH_MISSES
            && now - self.last_push_at >= ABRUPT_DEATH_SILENCE
        {
            return Some(false);
        }
        // Speed 3: Sustained high miss rate on an active parent.
        if self.expected_count >= SUSTAINED_MIN_EXPECTED
            && now - self.open_at >= SUSTAINED_MIN_AGE
            && self.miss_ewma > SUSTAINED_MISS_RATE
        {
            return Some(false);
        }
        None
    }

    pub(crate) fn take_report(&mut self) -> Option<ParentReport> {
        let tot = self
            .hits
            .saturating_add(self.late)
            .saturating_add(self.misses);
        if tot == 0 {
            return None;
        }
        let rep = ParentReport {
            peer: self.peer,
            hits: self.hits,
            late: self.late,
            misses: self.misses,
            oldest_miss: self.oldest_miss,
            hit_delays: self.hit_delays,
            repair_delays: self.repair_delays,
        };
        self.hits = 0;
        self.late = 0;
        self.misses = 0;
        self.oldest_miss = Bin::NONE;
        self.hit_delays = Delays::default();
        self.repair_delays = Delays::default();
        Some(rep)
    }
}

/// Snapshot of a parent's tallies for an `ANNOUNCE` report.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ParentReport {
    pub(crate) peer: PeerKey,
    pub(crate) hits: u64,
    pub(crate) late: u64,
    pub(crate) misses: u64,
    pub(crate) oldest_miss: Bin,
    pub(crate) hit_delays: Delays,
    pub(crate) repair_delays: Delays,
}

/// Pending `STREAM_REQUEST` awaiting `STREAM_OPEN` or `STREAM_CLOSE`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PendingSub {
    pub(crate) peer: PeerKey,
    pub(crate) sent_at: Time,
    pub(crate) from_bin: Bin,
}

/// Per-stream child push subscription state.
#[derive(Clone, Debug, Default)]
pub(crate) struct StreamSub {
    pub(crate) parent: Option<ParentState>,
    pub(crate) pending: Option<PendingSub>,
    pub(crate) better_streak: Option<(PeerKey, u8)>,
    /// Newest chunk of this stream held locally (for causal `ahead` loop check).
    pub(crate) newest_held: Option<Bin>,
    /// First-copy one-way delays from signing time for `ANNOUNCE` reports.
    pub(crate) own_delays: Delays,
    /// Reports saved from parents pruned/switched before the next report tick.
    pub(crate) banked_reports: Vec<ParentReport>,
}

impl StreamSub {
    pub(crate) fn record_own_delay(&mut self, one_way_ms: i64) {
        self.own_delays.sample(one_way_ms);
    }

    pub(crate) fn take_own_delays(&mut self) -> Delays {
        let d = self.own_delays;
        self.own_delays = Delays::default();
        d
    }

    pub(crate) fn bank_parent_report(&mut self) {
        if let Some(p) = &mut self.parent
            && let Some(rep) = p.take_report()
            && self.banked_reports.len() < 4
        {
            self.banked_reports.push(rep);
        }
    }
}

/// Per-peer, per-stream candidate tracking.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CandStream {
    pub(crate) lag_ewma_ms: Option<f64>,
    pub(crate) last_announced_at: Time,
    /// Highest chunk of this stream announced by this peer BEFORE we held it.
    pub(crate) ahead_chunk: Option<Bin>,
    pub(crate) backoff_until: Time,
    pub(crate) prune_streak: u32,
    pub(crate) decline_streak: u32,
}

impl Default for CandStream {
    fn default() -> Self {
        CandStream {
            lag_ewma_ms: None,
            last_announced_at: Time::NIL,
            ahead_chunk: None,
            backoff_until: Time::NIL,
            prune_streak: 0,
            decline_streak: 0,
        }
    }
}

impl CandStream {
    pub(crate) fn observe_have(
        &mut self,
        chunk: Bin,
        lag: Duration,
        already_held: bool,
        now: Time,
    ) {
        self.last_announced_at = now;
        if !already_held && self.ahead_chunk.is_none_or(|a| chunk > a) {
            self.ahead_chunk = Some(chunk);
        }
        let ms = (lag.as_secs_f64() * 1000.0).clamp(0.0, 5000.0);
        self.lag_ewma_ms = Some(match self.lag_ewma_ms {
            Some(prev) => prev * 0.75 + ms * 0.25,
            None => ms,
        });
    }

    pub(crate) fn is_ahead_of(&self, newest_held: Option<Bin>) -> bool {
        match (self.ahead_chunk, newest_held) {
            (Some(a), Some(h)) => a >= h,
            (Some(_), None) => true,
            (None, _) => false,
        }
    }

    pub(crate) fn is_backed_off(&self, now: Time) -> bool {
        !self.backoff_until.is_nil() && now < self.backoff_until
    }

    pub(crate) fn backoff_decline(&mut self, now: Time, has_parent: bool) {
        let (base, cap) = if has_parent {
            (SWITCH_DECLINE_BACKOFF, MAX_DECLINE_BACKOFF)
        } else {
            (DECLINE_BACKOFF, MAX_UNPARENTED_DECLINE_BACKOFF)
        };
        let shift = self.decline_streak.min(3);
        self.decline_streak = self.decline_streak.saturating_add(1).min(3);
        let dur = (base * (1i64 << shift)).min(cap);
        self.backoff_until = now + dur;
    }

    pub(crate) fn note_opened(&mut self) {
        self.decline_streak = 0;
    }

    pub(crate) fn backoff_prune(&mut self, now: Time, zero_delivery: bool) {
        let base = if zero_delivery {
            PRUNE_BACKOFF_ZERO
        } else {
            PRUNE_BACKOFF_PUSHED
        };
        let shift = self.prune_streak.min(MAX_PRUNE_DOUBLINGS);
        self.prune_streak = self.prune_streak.saturating_add(1).min(MAX_PRUNE_DOUBLINGS);
        let dur = base * (1i64 << shift);
        self.backoff_until = now + dur;
    }

    pub(crate) fn note_served_well(&mut self, open_for: Duration) {
        if open_for >= SERVED_SPAN {
            self.prune_streak = 0;
        }
    }

    /// Effective lag score (ms) for ranking candidates.
    pub(crate) fn score_ms(&self, proven: bool) -> f64 {
        let base = self.lag_ewma_ms.unwrap_or(200.0);
        if proven {
            base
        } else {
            base + UNPROVEN_PENALTY_MS
        }
    }
}

/// Chunk expected to arrive via push from a stream's parent.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ExpectedChunk {
    pub(crate) stream: Stream,
    pub(crate) parent: PeerKey,
    pub(crate) announced_at: Time,
    pub(crate) recheck_at: Time,
    pub(crate) released: bool,
}

/// Checks whether a candidate `cand_score_ms` clearly beats `parent_score_ms`.
pub(crate) fn beats_parent(cand_score_ms: f64, parent_score_ms: f64) -> bool {
    parent_score_ms - cand_score_ms >= SWITCH_MARGIN_MS
        && cand_score_ms <= parent_score_ms * SWITCH_RATIO
}

/// Checks whether a parent is eligible for switching evaluation.
pub(crate) fn can_switch_from(parent: &ParentState, now: Time) -> bool {
    now - parent.open_at >= SWITCH_HOLD
}

/// Increments or resets the switch streak for `challenger`.
pub(crate) fn record_better_streak(
    streak: &mut Option<(PeerKey, u8)>,
    challenger: PeerKey,
) -> bool {
    match *streak {
        Some((p, n)) if p == challenger => {
            let next = n.saturating_add(1);
            *streak = Some((challenger, next));
            next >= SWITCH_STREAK
        }
        _ => {
            *streak = Some((challenger, 1));
            false
        }
    }
}

/// One subscriber held by a relay.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RelaySub {
    pub(crate) admitted_at: Time,
    pub(crate) from_bin: Bin,
}

/// Relay Soft Thicket admission and priority shedding state for one swarm.
#[derive(Debug, Default)]
pub(crate) struct RelayPush {
    pub(crate) interior: Option<Stream>,
    pub(crate) interior_idle_since: Time,
    pub(crate) subs: BTreeMap<(PeerKey, Stream), RelaySub>,
    /// When each child's link last turned stalled, while it stays so.
    stalled_since: BTreeMap<PeerKey, Time>,
}

impl RelayPush {
    pub(crate) fn reset(&mut self) {
        self.interior = None;
        self.interior_idle_since = Time::NIL;
        self.subs.clear();
        self.stalled_since.clear();
    }

    pub(crate) fn remove_peer(&mut self, peer: PeerKey, now: Time) {
        self.subs.retain(|&(p, _), _| p != peer);
        self.stalled_since.remove(&peer);
        self.check_interior_idle(now);
    }

    pub(crate) fn remove_sub(&mut self, peer: PeerKey, stream: Stream, now: Time) {
        self.subs.remove(&(peer, stream));
        self.check_interior_idle(now);
    }

    pub(crate) fn peer_stream_count(&self, peer: PeerKey) -> usize {
        self.subs.keys().filter(|&&(p, _)| p == peer).count()
    }

    pub(crate) fn total_subs(&self) -> usize {
        self.subs.len()
    }

    pub(crate) fn stream_subs(&self, stream: Stream) -> usize {
        self.subs.keys().filter(|&&(_, s)| s == stream).count()
    }

    pub(crate) fn interior_subs(&self) -> usize {
        let Some(int) = self.interior else {
            return 0;
        };
        self.stream_subs(int)
    }

    fn check_interior_idle(&mut self, now: Time) {
        if self.interior.is_some() && self.interior_subs() == 0 {
            if self.interior_idle_since.is_nil() {
                self.interior_idle_since = now;
            }
        } else {
            self.interior_idle_since = Time::NIL;
        }
    }

    pub(crate) fn tick(&mut self, now: Time) {
        if self.interior.is_some()
            && self.interior_subs() == 0
            && !self.interior_idle_since.is_nil()
            && now - self.interior_idle_since >= INTERIOR_IDLE
        {
            self.interior = None;
            self.interior_idle_since = Time::NIL;
        }
    }

    /// Decides whether to admit `(peer, stream)` on this relay.
    ///
    /// Returns `(admitted, optional_displaced)` where a first subscriber for an
    /// unserved held stream may displace a redundant (`cov >= 2`) subscriber on
    /// another stream so a constrained seed holder forwards every stream it holds
    /// before duplicating any single stream.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn on_request(
        &mut self,
        peer: PeerKey,
        stream: Stream,
        bin: Bin,
        now: Time,
        tier: PeerTier,
        link_stalled: bool,
        we_have_healthy_parent: bool,
        node_committed_bps: f64,
        node_budget_bps: f64,
        stream_cost_bps: f64,
        peer_tier: impl Fn(PeerKey) -> PeerTier,
    ) -> (bool, Option<(PeerKey, Stream)>) {
        if tier == PeerTier::Defector || link_stalled {
            return (false, None);
        }
        // Repeat request from an existing subscriber stays accepted.
        if let Some(sub) = self.subs.get_mut(&(peer, stream)) {
            if bin > sub.from_bin {
                sub.from_bin = bin;
            }
            return (true, None);
        }

        // Choose interior stream if none set (prefer streams where we have a
        // healthy parent, or accept the first stream requested).
        let is_interior = match self.interior {
            Some(int) => int == stream,
            None => {
                if we_have_healthy_parent || self.subs.is_empty() {
                    self.interior = Some(stream);
                    self.interior_idle_since = Time::NIL;
                    true
                } else {
                    false
                }
            }
        };

        let cur_stream_subs = self.stream_subs(stream);
        let mut displaced: Option<(PeerKey, Stream)> = None;

        let admitted = if stream_cost_bps <= 0.0 {
            // Rate not yet measured: allow bounded interior fanout plus 1 child
            // per distinct stream we actively hold so seed holders forward all
            // their streams immediately.
            (is_interior && self.interior_subs() < UNMEASURED_FANOUT)
                || (cur_stream_subs == 0 && we_have_healthy_parent && self.subs.len() < 16)
        } else {
            let projected = node_committed_bps + stream_cost_bps;
            let limit = if is_interior || (cur_stream_subs == 0 && we_have_healthy_parent) {
                node_budget_bps
            } else {
                node_budget_bps * EXTRA_SHARE
            };
            if projected <= limit {
                true
            } else if cur_stream_subs == 0 && we_have_healthy_parent {
                // Unserved stream we hold: displace one redundant (cov >= 2)
                // subscriber so every held stream keeps at least 1 child.
                let mut cov: BTreeMap<Stream, usize> = BTreeMap::new();
                for &(_, s) in self.subs.keys() {
                    *cov.entry(s).or_insert(0) += 1;
                }
                let int = self.interior;
                let victim = self
                    .subs
                    .iter()
                    .filter(|&(&(_, s), _)| cov.get(&s).copied().unwrap_or(0) >= 2)
                    .max_by_key(|&(&(p, s), sub)| {
                        let extra_flag = u8::from(int != Some(s));
                        (extra_flag, peer_tier(p), sub.admitted_at, p, s)
                    })
                    .map(|(&(p, s), _)| (p, s));
                if let Some((vp, vs)) = victim {
                    self.subs.remove(&(vp, vs));
                    displaced = Some((vp, vs));
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };

        if admitted {
            self.subs.insert(
                (peer, stream),
                RelaySub {
                    admitted_at: now,
                    from_bin: bin,
                },
            );
            if is_interior {
                self.interior_idle_since = Time::NIL;
            }
        }
        (admitted, displaced)
    }

    /// Sheds subscribers in priority order (defectors, children whose link
    /// has stayed stalled for `stall_hold`, then redundant streams with
    /// `cov > 1` before sole subscribers `cov == 1`, extra before interior,
    /// lower reciprocity tier first, newest first) until `excess_bps` is
    /// shed or no subscribers remain.
    pub(crate) fn shed(
        &mut self,
        now: Time,
        mut excess_bps: f64,
        stream_cost_bps: f64,
        stall_hold: Duration,
        peer_tier: impl Fn(PeerKey) -> PeerTier,
        peer_link: impl Fn(PeerKey) -> Option<PeerLinkInfo>,
    ) -> Vec<(PeerKey, Stream)> {
        let mut closed = Vec::new();
        // Evict defectors at once, and children whose link has stayed stalled
        // (slow or silent on its own) for `stall_hold`: a flag that clears
        // sooner was the link's moment, not its failure.
        let children: BTreeSet<PeerKey> = self.subs.keys().map(|&(p, _)| p).collect();
        self.stalled_since.retain(|p, _| children.contains(p));
        let mut evict = BTreeSet::new();
        for p in children {
            if peer_tier(p) == PeerTier::Defector {
                evict.insert(p);
            } else if peer_link(p).is_some_and(|l| l.stalled) {
                let since = *self.stalled_since.entry(p).or_insert(now);
                if now - since >= stall_hold {
                    evict.insert(p);
                }
            } else {
                self.stalled_since.remove(&p);
            }
        }
        let bad: Vec<(PeerKey, Stream)> = self
            .subs
            .keys()
            .copied()
            .filter(|(p, _)| evict.contains(p))
            .collect();
        for (p, s) in bad {
            self.stalled_since.remove(&p);
            self.subs.remove(&(p, s));
            closed.push((p, s));
            excess_bps -= stream_cost_bps;
        }

        if excess_bps <= 0.0 || stream_cost_bps <= 0.0 || self.subs.is_empty() {
            self.check_interior_idle(now);
            return closed;
        }

        let int = self.interior;
        let mut cov: BTreeMap<Stream, usize> = BTreeMap::new();
        for &(_, s) in self.subs.keys() {
            *cov.entry(s).or_insert(0) += 1;
        }
        while excess_bps > 0.0 && !self.subs.is_empty() {
            let victim = self
                .subs
                .iter()
                .max_by_key(|&(&(p, s), sub)| {
                    let redundant = u8::from(cov.get(&s).copied().unwrap_or(0) > 1);
                    let extra_flag = u8::from(int != Some(s));
                    (redundant, extra_flag, peer_tier(p), sub.admitted_at, p, s)
                })
                .map(|(&(p, s), _)| (p, s));
            let Some((p, s)) = victim else {
                break;
            };
            self.subs.remove(&(p, s));
            if let Some(c) = cov.get_mut(&s) {
                *c = c.saturating_sub(1);
            }
            closed.push((p, s));
            excess_bps -= stream_cost_bps;
        }
        self.check_interior_idle(now);
        closed
    }
}

/// Source-clock stream rate estimator (counts data-less chunks too so VBR
/// early-signed quiet scenes do not under-price subscriptions).
#[derive(Debug, Default)]
pub(crate) struct StreamRate {
    /// Recent `(clock_time, bytes)` samples.
    samples: VecDeque<(Time, u64)>,
    first_at: Time,
    total_bytes: u64,
    last_rate_bps: f64,
}

impl StreamRate {
    pub(crate) fn reset(&mut self) {
        self.samples.clear();
        self.first_at = Time::NIL;
        self.total_bytes = 0;
        self.last_rate_bps = 0.0;
    }

    /// Records `chunks` stored (including data-less chunks) of `chunk_size`
    /// bytes at source signing time `signed` (falling back to local `now`).
    pub(crate) fn observe(
        &mut self,
        chunks: u64,
        chunk_size: u64,
        signed: Option<Time>,
        now: Time,
    ) {
        let t = signed.filter(|s| !s.is_nil()).unwrap_or(now);
        if t.is_nil() || chunks == 0 {
            return;
        }
        let bytes = chunks.saturating_mul(chunk_size);
        if self.first_at.is_nil() || t < self.first_at {
            self.first_at = t;
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        // Samples stay in signing order: a chunk that arrives behind newer
        // ones must not shorten the window's span.
        match self.samples.binary_search_by(|&(st, _)| st.cmp(&t)) {
            Ok(i) => {
                if let Some(s) = self.samples.get_mut(i) {
                    s.1 = s.1.saturating_add(bytes);
                }
            }
            Err(0) if self.samples.len() >= MAX_RATE_SAMPLES => {}
            Err(i) => {
                let i = if self.samples.len() >= MAX_RATE_SAMPLES {
                    self.samples.pop_front();
                    i - 1
                } else {
                    i
                };
                self.samples.insert(i, (t, bytes));
            }
        }
        while let (Some(&(front_t, _)), Some(&(back_t, _))) =
            (self.samples.front(), self.samples.back())
        {
            if back_t - front_t > RATE_SPAN && self.samples.len() > 2 {
                self.samples.pop_front();
            } else {
                break;
            }
        }
        if let (Some(&(front_t, front_b)), Some(&(back_t, _))) =
            (self.samples.front(), self.samples.back())
        {
            let span = (back_t - front_t).as_secs_f64();
            if span >= 0.25 {
                let sum: u64 = self.samples.iter().map(|&(_, b)| b).sum();
                let window_bytes = sum.saturating_sub(front_b);
                if window_bytes > 0 {
                    let raw = window_bytes as f64 / span;
                    self.last_rate_bps = if self.last_rate_bps == 0.0 {
                        raw
                    } else {
                        self.last_rate_bps * 0.6 + raw * 0.4
                    };
                }
            }
        }
    }

    /// Total swarm bitrate (bytes/s) across all streams, 0 if unmeasured.
    pub(crate) fn swarm_rate_bps(&self) -> f64 {
        self.last_rate_bps
    }

    /// Per-stream push cost (bytes/s), including chunk-size-aware protocol/integrity overhead.
    pub(crate) fn stream_cost_bps(&self, stream_count: usize, chunk_size: u64) -> f64 {
        if self.last_rate_bps <= 0.0 {
            return 0.0;
        }
        let ovh = push_overhead_for_chunk(chunk_size);
        (self.last_rate_bps / stream_count.max(1) as f64) * ovh
    }

    /// Early average rate since first chunk, for `MeterTick::swarms`.
    pub(crate) fn early_stream_cost(
        &self,
        now: Time,
        stream_count: usize,
        chunk_size: u64,
    ) -> Option<f64> {
        if self.first_at.is_nil() || self.total_bytes == 0 {
            return None;
        }
        let span = (now - self.first_at).as_secs_f64();
        if span <= 0.1 {
            return None;
        }
        let ovh = push_overhead_for_chunk(chunk_size);
        Some((self.total_bytes as f64 / span) / stream_count.max(1) as f64 * ovh)
    }

    pub(crate) fn elapsed(&self, now: Time) -> Duration {
        if self.first_at.is_nil() || now <= self.first_at {
            Duration::ZERO
        } else {
            now - self.first_at
        }
    }
}

/// Chunk-size-aware runner payload overhead multiplier (PPSPP headers + Merkle integrity).
pub(crate) fn push_overhead_for_chunk(chunk_size: u64) -> f64 {
    let cs = chunk_size.max(512) as f64;
    (1.0 + 200.0 / cs).max(PUSH_OVERHEAD)
}
