// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Rate-and-RTT paced pull repair and rewind/backlog scheduler (`pull.rs`).
//!
//! Avoids LEDBAT's 4-minute stale base delay and timeout silence while keeping
//! unproven/lying peers restricted to a single probe request and coalescing
//! contiguous chunk requests into power-of-2 bin ranges.

use std::collections::{BTreeMap, VecDeque};

use strims_base::rng::DetRng;
use strims_base::time::{Duration, Time};
use strims_binmap::{Bin, Map};

use crate::runner::PeerKey;

/// Maximum open request bytes per peer channel.
const MAX_IN_FLIGHT_BYTES: u64 = 256 * 1024;
/// Maximum open request chunks per peer channel.
pub const MAX_IN_FLIGHT_CHUNKS: u64 = 24;
/// Rolling base-RTT window so route latency shifts expire within 30 s.
const MIN_RTT_WINDOW: Duration = Duration::from_secs(30);
/// Base floor for answer RTT excess below which pull `cwnd` grows (scaled up
/// proportionally on high-RTT WAN/browser paths).
const PULL_TARGET_EXCESS: Duration = Duration::from_millis(40);
/// Base floor for answer RTT excess past which pull `cwnd` trims gently before
/// hard timeouts occur (scaled up proportionally on high-RTT WAN/browser paths).
const PULL_HIGH_EXCESS: Duration = Duration::from_millis(80);
/// Upper cap on RTT-scaled high-excess threshold.
const MAX_PULL_HIGH_EXCESS: Duration = Duration::from_millis(250);
/// Minimum request timeout floor and ceiling.
const MIN_REQUEST_TIMEOUT: Duration = Duration::from_millis(600);
const MAX_REQUEST_TIMEOUT: Duration = Duration::from_millis(2500);
/// Default answer RTT before any answer is measured.
const INITIAL_SRTT: Duration = Duration::from_millis(120);
/// Cooldown before asking the same peer again for a chunk it timed out on.
pub const CHUNK_BACKOFF: Duration = Duration::from_secs(2);
/// Brief peer cooldown after a timeout when other holders exist.
const PEER_TIMEOUT_HOLD: Duration = Duration::from_millis(250);
/// Size of randomized request groups to spread concurrent viewers across chunks.
const REQUEST_GROUP_CHUNKS: usize = 6;
/// Maximum contiguous chunks coalesced into one power-of-2 `REQUEST` bin.
const MAX_COALESCE_CHUNKS: u64 = 4;
/// Maximum pending per-chunk backoff entries remembered per peer.
const MAX_BACKOFFS: usize = 256;

/// An open pull request for one base chunk.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OpenReq {
    pub(crate) peer: PeerKey,
    pub(crate) made_at: Time,
    pub(crate) sent: bool,
    pub(crate) timeout: Duration,
}

/// Single probe request open with an unproven peer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PullProbe {
    pub(crate) chunk: Bin,
    pub(crate) made_at: Time,
    pub(crate) sent: bool,
}

/// Per-peer pull pacing and RTT estimator.
#[derive(Debug)]
pub(crate) struct PullPeer {
    /// Smoothed answer RTT.
    pub(crate) srtt: Duration,
    /// Mean deviation of answer RTT.
    pub(crate) rtt_dev: Duration,
    /// Two-half rolling minimum answer RTT (avoids inflating BDP floor under queueing).
    min_rtt_cur: Option<Duration>,
    min_rtt_prev: Option<Duration>,
    min_rtt_since: Time,
    /// Last time delay-based cwnd trimming ran (limits trims to once per RTT).
    last_trim_at: Time,
    /// EWMA delivery rate on answered pulls (bytes/s).
    pub(crate) answer_rate_bps: f64,
    /// Dynamic in-flight byte cap.
    pub(crate) cwnd_bytes: u64,
    /// Currently open requested bytes to this peer.
    pub(crate) in_flight_bytes: u64,
    /// Whether this peer has proven it answers requests with valid data.
    pub(crate) good: bool,
    /// Consecutive request timeouts without a valid answer.
    pub(crate) consecutive_timeouts: u32,
    /// Brief hold after a timeout so alternate peers get first pick.
    pub(crate) cooldown_until: Time,
    /// Single probe while `!good`.
    pub(crate) probe: Option<PullProbe>,
    /// Unsent request chunks queued to be written (coalesced at write time).
    pub(crate) unsent: VecDeque<Bin>,
    /// Per-chunk backoff deadlines (`chunk -> until`), bounded by [`MAX_BACKOFFS`].
    chunk_backoff: BTreeMap<Bin, Time>,
}

impl PullPeer {
    pub(crate) fn new(chunk_size: u64) -> PullPeer {
        let init_cwnd = chunk_size.saturating_mul(4).max(8192);
        PullPeer {
            srtt: INITIAL_SRTT,
            rtt_dev: Duration::from_millis(40),
            min_rtt_cur: None,
            min_rtt_prev: None,
            min_rtt_since: Time::NIL,
            last_trim_at: Time::NIL,
            answer_rate_bps: 0.0,
            cwnd_bytes: init_cwnd,
            in_flight_bytes: 0,
            good: false,
            consecutive_timeouts: 0,
            cooldown_until: Time::NIL,
            probe: None,
            unsent: VecDeque::new(),
            chunk_backoff: BTreeMap::new(),
        }
    }

    fn base_rtt(&self) -> Duration {
        match (self.min_rtt_cur, self.min_rtt_prev) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => self.srtt,
        }
    }

    fn observe_min_rtt(&mut self, sample: Duration, now: Time) {
        if self.min_rtt_since.is_nil() {
            self.min_rtt_since = now;
            self.min_rtt_cur = Some(sample);
            return;
        }
        let elapsed = now - self.min_rtt_since;
        if elapsed >= MIN_RTT_WINDOW {
            self.min_rtt_prev = None;
            self.min_rtt_cur = Some(sample);
            self.min_rtt_since = now;
        } else if elapsed >= MIN_RTT_WINDOW / 2 {
            self.min_rtt_prev = self.min_rtt_cur;
            self.min_rtt_cur = Some(sample);
            self.min_rtt_since = now;
        } else {
            self.min_rtt_cur = Some(self.min_rtt_cur.map_or(sample, |cur| cur.min(sample)));
        }
    }

    pub(crate) fn reset(&mut self, chunk_size: u64) {
        self.in_flight_bytes = 0;
        self.probe = None;
        self.unsent.clear();
        self.chunk_backoff.clear();
        self.cwnd_bytes = self.cwnd_bytes.max(chunk_size.saturating_mul(4));
    }

    /// Expected completion time for a new request sent to this peer now.
    pub(crate) fn expected_answer_delay(&self, chunk_size: u64) -> Duration {
        let rate = self.answer_rate_bps.max(32_000.0);
        let queue_bytes = self.in_flight_bytes.saturating_add(chunk_size);
        let queue_secs = (queue_bytes as f64 / rate).min(1.5);
        self.srtt + Duration::from_secs_f64(queue_secs)
    }

    /// Timeout for a newly issued request to this peer, accounting for queued
    /// in-flight bytes already ahead of this request.
    pub(crate) fn request_timeout(&self, chunk_size: u64) -> Duration {
        let raw =
            self.expected_answer_delay(chunk_size) + self.rtt_dev * 4 + Duration::from_millis(300);
        raw.clamp(MIN_REQUEST_TIMEOUT, MAX_REQUEST_TIMEOUT)
    }

    /// Updates `srtt` from link probe RTT before any pull answers arrive.
    pub(crate) fn seed_rtt(&mut self, rtt: Duration) {
        if self.answer_rate_bps == 0.0 && rtt > Duration::ZERO {
            self.srtt = rtt.clamp(Duration::from_millis(10), Duration::SECOND);
        }
    }

    fn max_cwnd(chunk_size: u64) -> u64 {
        MAX_IN_FLIGHT_BYTES.min(chunk_size.max(1).saturating_mul(MAX_IN_FLIGHT_CHUNKS))
    }

    fn delay_thresholds(&self) -> (Duration, Duration) {
        let base = self.base_rtt();
        let target = PULL_TARGET_EXCESS
            .max(base / 2)
            .min(MAX_PULL_HIGH_EXCESS / 2);
        let high = PULL_HIGH_EXCESS.max(base).min(MAX_PULL_HIGH_EXCESS);
        (target, high)
    }

    /// Refreshes the in-flight floor from stream rate and base (un-queued) RTT
    /// so rising answer queueing delay never inflates the request window.
    pub(crate) fn refresh_floor(&mut self, stream_rate_bps: f64, chunk_size: u64) {
        if !self.good {
            return;
        }
        let base = self.base_rtt();
        let (target_excess, _) = self.delay_thresholds();
        let excess = if self.srtt > base {
            self.srtt - base
        } else {
            Duration::ZERO
        };
        if excess > target_excess {
            return;
        }
        let bdp = (stream_rate_bps * base.as_secs_f64() * 1.5) as u64;
        let rate_bdp = (self.answer_rate_bps * base.as_secs_f64() * 1.25) as u64;
        let floor = bdp
            .max(rate_bdp)
            .max(chunk_size.saturating_mul(2))
            .min(Self::max_cwnd(chunk_size));
        if self.consecutive_timeouts == 0 && self.cwnd_bytes < floor {
            self.cwnd_bytes = floor;
        }
    }

    pub(crate) fn on_answered(&mut self, bytes: u64, rtt: Duration, chunk_size: u64, now: Time) {
        self.good = true;
        self.consecutive_timeouts = 0;
        self.cooldown_until = Time::NIL;
        self.in_flight_bytes = self.in_flight_bytes.saturating_sub(bytes);
        let sample = rtt.clamp(Duration::from_millis(5), Duration::from_secs(2));
        self.observe_min_rtt(sample, now);
        let diff = if sample > self.srtt {
            sample - self.srtt
        } else {
            self.srtt - sample
        };
        // EWMA: alpha = 1/4, beta = 1/4
        self.srtt = Duration::from_nanos((self.srtt.as_nanos() * 3 + sample.as_nanos()) / 4);
        self.rtt_dev = Duration::from_nanos((self.rtt_dev.as_nanos() * 3 + diff.as_nanos()) / 4);
        let secs = sample.as_secs_f64().max(0.005);
        let inst_rate = bytes as f64 / secs;
        self.answer_rate_bps = if self.answer_rate_bps == 0.0 {
            inst_rate
        } else {
            self.answer_rate_bps * 0.75 + inst_rate * 0.25
        };
        // Delay-paced cwnd adjustment: use RTT-scaled thresholds and smoothed
        // RTT with a per-RTT trim pace so WAN/SCTP jitter or a single munro
        // burst does not collapse cwnd on high-RTT links, while congested LAN
        // and mesh queues still back off before hard timeouts occur.
        let base = self.base_rtt();
        let (target_excess, high_excess) = self.delay_thresholds();
        let smoothed_excess = if self.srtt > base {
            self.srtt - base
        } else {
            Duration::ZERO
        };
        let min_cwnd = chunk_size.saturating_mul(3).max(4096);
        if smoothed_excess <= target_excess {
            let inc = (chunk_size / 2).max(1024);
            self.cwnd_bytes = self
                .cwnd_bytes
                .saturating_add(inc)
                .min(Self::max_cwnd(chunk_size));
        } else if smoothed_excess >= high_excess {
            let pace = base.max(Duration::from_millis(50));
            if self.last_trim_at.is_nil() || now - self.last_trim_at >= pace {
                self.cwnd_bytes = (self.cwnd_bytes.saturating_mul(7) / 8).max(min_cwnd);
                self.last_trim_at = now;
            }
        }
    }

    pub(crate) fn on_settled(&mut self, bytes: u64) {
        self.in_flight_bytes = self.in_flight_bytes.saturating_sub(bytes);
    }

    pub(crate) fn on_timeout(&mut self, bytes: u64, chunk: Bin, now: Time, chunk_size: u64) {
        self.in_flight_bytes = self.in_flight_bytes.saturating_sub(bytes);
        self.consecutive_timeouts = self.consecutive_timeouts.saturating_add(1);
        self.backoff_chunk(chunk, now + CHUNK_BACKOFF);
        self.cooldown_until = now + PEER_TIMEOUT_HOLD;
        // Cut cwnd by 50%, keeping at least 1 chunk until 2 consecutive timeouts
        // demote the peer to single-probe mode.
        self.cwnd_bytes = (self.cwnd_bytes / 2).max(chunk_size.max(1024));
        if self.consecutive_timeouts >= 2 {
            self.good = false;
        }
    }

    pub(crate) fn demote(&mut self, now: Time, chunk_size: u64) {
        self.good = false;
        self.in_flight_bytes = 0;
        self.unsent.clear();
        self.probe = None;
        self.cwnd_bytes = chunk_size.max(1024);
        self.cooldown_until = now + PEER_TIMEOUT_HOLD;
    }

    pub(crate) fn backoff_chunk(&mut self, chunk: Bin, until: Time) {
        if self.chunk_backoff.len() >= MAX_BACKOFFS {
            self.chunk_backoff.pop_first();
        }
        self.chunk_backoff.insert(chunk, until);
    }

    pub(crate) fn is_chunk_backed_off(&self, chunk: Bin, now: Time) -> bool {
        self.chunk_backoff.get(&chunk).is_some_and(|&u| now < u)
    }

    pub(crate) fn gc_backoffs(&mut self, now: Time) {
        self.chunk_backoff.retain(|_, &mut u| now < u);
    }

    pub(crate) fn has_room(&self, chunk_size: u64, now: Time, ignore_cooldown: bool) -> bool {
        self.good
            && self.in_flight_bytes.saturating_add(chunk_size) <= self.cwnd_bytes
            && (ignore_cooldown || self.cooldown_until.is_nil() || now >= self.cooldown_until)
    }

    /// Pops the next coalesced power-of-2 bin range from `unsent`, up to
    /// [`MAX_COALESCE_CHUNKS`] consecutive base chunks.
    pub(crate) fn pop_coalesced_request(&mut self) -> Option<(Bin, Vec<Bin>)> {
        let first = self.unsent.pop_front()?;
        let mut taken = vec![first];
        // Greedily pull consecutive base chunks up to MAX_COALESCE_CHUNKS.
        while (taken.len() as u64) < MAX_COALESCE_CHUNKS {
            let Some(&next) = self.unsent.front() else {
                break;
            };
            let Some(&last) = taken.last() else {
                break;
            };
            if next.0 == last.0.saturating_add(2) {
                taken.push(next);
                self.unsent.pop_front();
            } else {
                break;
            }
        }
        // Find the largest power-of-2 bin starting at `first` that fits within `taken`.
        let mut best_bin = first;
        let mut best_len = 1usize;
        let mut b = first;
        while b.is_left() {
            let parent = b.parent();
            let len = parent.base_length() as usize;
            if len <= taken.len() {
                best_bin = parent;
                best_len = len;
                b = parent;
            } else {
                break;
            }
        }
        // Push back any tail chunks that didn't fit the power-of-2 boundary.
        for extra in taken.drain(best_len..).rev() {
            self.unsent.push_front(extra);
        }
        Some((best_bin, taken))
    }
}

/// Visits the minimal sequence of aligned bins covering base chunk indices
/// `[lo, hi)`.
fn for_each_aligned_bin(mut lo: u64, hi: u64, mut f: impl FnMut(Bin)) {
    while lo < hi {
        let max_len = hi - lo;
        let align_layer = if lo == 0 {
            62
        } else {
            lo.trailing_zeros().min(62)
        };
        let len_layer = 63 - max_len.leading_zeros();
        let layer = u64::from(align_layer.min(len_layer));
        f(Bin::new(layer, lo >> layer));
        lo += 1u64 << layer;
    }
}

/// Sets base chunk indices `[lo, hi)` in `map` via aligned bins.
pub(crate) fn set_bin_range(map: &mut Map, lo: u64, hi: u64) {
    for_each_aligned_bin(lo, hi, |b| map.set(b));
}

/// Resets base chunk indices `[lo, hi)` in `map` via aligned bins.
fn reset_bin_range(map: &mut Map, lo: u64, hi: u64) {
    for_each_aligned_bin(lo, hi, |b| map.reset(b));
}

/// The union of a swarm's askable peers' `have` maps, kept as a coalesced
/// piecewise-constant holder count over base chunk indices.
///
/// Invariant: for any chunk index `x`, the holder count is the value at the
/// greatest key `k <= x` in `runs` (or `0` if none), no two adjacent keys
/// share a value, and the first key's value is non-zero. Each peer's contiguous
/// window contributes at most two boundary entries.
#[derive(Debug, Default)]
pub(crate) struct HaveUnion {
    map: Map,
    runs: BTreeMap<u64, u32>,
}

impl HaveUnion {
    pub(crate) fn map(&self) -> &Map {
        &self.map
    }

    fn value_at(&self, x: u64) -> u32 {
        self.runs.range(..=x).next_back().map_or(0, |(_, &v)| v)
    }

    fn coalesce_at(&mut self, x: u64) {
        let Some(&val) = self.runs.get(&x) else {
            return;
        };
        let prev_val = self.runs.range(..x).next_back().map_or(0, |(_, &v)| v);
        if prev_val == val {
            self.runs.remove(&x);
        }
    }

    /// Increments the holder count across base chunk indices `[lo, hi)`.
    fn inc_range(&mut self, lo: u64, hi: u64) {
        if lo >= hi {
            return;
        }
        let after_val = self.value_at(hi);
        self.runs.entry(hi).or_insert(after_val);
        let start_val = self.value_at(lo);
        self.runs.entry(lo).or_insert(start_val);

        let mut prev: Option<(u64, bool)> = None;
        for (&k, v) in self.runs.range_mut(lo..=hi) {
            if let Some((seg_start, became_nonzero)) = prev
                && became_nonzero
            {
                set_bin_range(&mut self.map, seg_start, k);
            }
            if k < hi {
                let became_nonzero = *v == 0;
                *v = v.saturating_add(1);
                prev = Some((k, became_nonzero));
            }
        }
        self.coalesce_at(lo);
        self.coalesce_at(hi);
    }

    /// Decrements the holder count across base chunk indices `[lo, hi)`.
    fn dec_range(&mut self, lo: u64, hi: u64) {
        if lo >= hi {
            return;
        }
        let after_val = self.value_at(hi);
        self.runs.entry(hi).or_insert(after_val);
        let start_val = self.value_at(lo);
        self.runs.entry(lo).or_insert(start_val);

        let mut prev: Option<(u64, bool)> = None;
        for (&k, v) in self.runs.range_mut(lo..=hi) {
            if let Some((seg_start, became_zero)) = prev
                && became_zero
            {
                reset_bin_range(&mut self.map, seg_start, k);
            }
            if k < hi {
                debug_assert!(*v > 0);
                let became_zero = *v == 1;
                *v = v.saturating_sub(1);
                prev = Some((k, became_zero));
            }
        }
        self.coalesce_at(lo);
        self.coalesce_at(hi);
    }

    /// Counts one more holder of each base chunk in `[lo_bin, hi_bin]`
    /// (inclusive base bins) that `have` lacks.
    pub(crate) fn add_new_range(&mut self, have: &Map, lo_bin: Bin, hi_bin: Bin) {
        if lo_bin.is_none() || hi_bin.is_none() || lo_bin > hi_bin {
            return;
        }
        let mut c = lo_bin;
        while !c.is_none() && c <= hi_bin {
            let gap_start = have.find_empty_after(c);
            if gap_start.is_none() || gap_start > hi_bin {
                break;
            }
            let next_filled = have.find_filled_after(gap_start);
            let gap_end_excl = if next_filled.is_none() || next_filled > hi_bin {
                hi_bin.base_offset() + 1
            } else {
                next_filled.base_offset()
            };
            self.inc_range(gap_start.base_offset(), gap_end_excl);
            if next_filled.is_none() || next_filled >= hi_bin {
                break;
            }
            c = next_filled + 2;
        }
    }

    /// Counts `have`'s base chunks as held by one more peer.
    pub(crate) fn add_map(&mut self, have: &Map) {
        let mut run: Option<(u64, u64)> = None;
        for b in have.iterate_filled() {
            let lo = b.base_offset();
            let hi = lo.saturating_add(b.base_length());
            match run {
                Some((r_lo, r_hi)) if r_hi == lo => run = Some((r_lo, hi)),
                Some((r_lo, r_hi)) => {
                    self.inc_range(r_lo, r_hi);
                    run = Some((lo, hi));
                }
                None => run = Some((lo, hi)),
            }
        }
        if let Some((r_lo, r_hi)) = run {
            self.inc_range(r_lo, r_hi);
        }
    }

    /// Counts `have`'s base chunks before `until`'s first as held by one
    /// peer fewer.
    pub(crate) fn remove_before(&mut self, have: &Map, until: Bin) {
        let until_idx = if until.is_none() {
            u64::MAX
        } else {
            until.base_left().base_offset()
        };
        let mut run: Option<(u64, u64)> = None;
        for b in have.iterate_filled() {
            let lo = b.base_offset();
            if lo >= until_idx {
                break;
            }
            let hi = lo.saturating_add(b.base_length()).min(until_idx);
            match run {
                Some((r_lo, r_hi)) if r_hi == lo => run = Some((r_lo, hi)),
                Some((r_lo, r_hi)) => {
                    self.dec_range(r_lo, r_hi);
                    run = Some((lo, hi));
                }
                None => run = Some((lo, hi)),
            }
            if hi == until_idx {
                break;
            }
        }
        if let Some((r_lo, r_hi)) = run {
            self.dec_range(r_lo, r_hi);
        }
    }

    /// Counts `have`'s base chunks as held by one peer fewer.
    pub(crate) fn remove_map(&mut self, have: &Map) {
        self.remove_before(have, Bin::NONE);
    }

    #[cfg(test)]
    pub(crate) fn run_count(&self) -> usize {
        self.runs.len()
    }
}

/// Returns the first base chunk in `[from, until]` that `have` holds and
/// none of `held`, `asked`, or `expected` covers.
pub(crate) fn first_missing(
    have: &Map,
    held: &Map,
    asked: &Map,
    expected: &Map,
    from: Bin,
    until: Option<Bin>,
) -> Bin {
    let mut c = from;
    loop {
        if until.is_some_and(|u| c > u) {
            return Bin::NONE;
        }
        c = have.find_filled_after(c);
        if c.is_none() || until.is_some_and(|u| c > u) {
            return Bin::NONE;
        }
        if !held.filled_at(c) && !asked.filled_at(c) && !expected.filled_at(c) {
            return c;
        }
        let next = held
            .find_empty_after(c)
            .max(asked.find_empty_after(c))
            .max(expected.find_empty_after(c));
        if next.is_none() {
            return Bin::NONE;
        }
        c = next;
    }
}

/// Shuffles a small slice deterministically using `rng`.
pub(crate) fn shuffle_group(rng: &mut DetRng, items: &mut [Bin]) {
    let n = items.len();
    if n <= 1 {
        return;
    }
    let mut i = n - 1;
    while i > 0 {
        let j = (rand_core::Rng::next_u64(rng) as usize) % (i + 1);
        items.swap(i, j);
        i -= 1;
    }
}

/// Collects up to `REQUEST_GROUP_CHUNKS` oldest missing chunks in `[from, until]`
/// that are not in `held`, `asked`, or `expected`.
pub(crate) fn collect_missing_group(
    any_have: &Map,
    held: &Map,
    asked: &Map,
    expected: &Map,
    from: Bin,
    until: Option<Bin>,
    out: &mut Vec<Bin>,
) {
    out.clear();
    let mut c = from;
    while out.len() < REQUEST_GROUP_CHUNKS {
        let found = first_missing(any_have, held, asked, expected, c, until);
        if found.is_none() {
            break;
        }
        out.push(found);
        c = found + 2;
    }
}
