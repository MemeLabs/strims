// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Closed-loop upload meter ([`LoopMeter`]) paired with the `flow` swarm
//! controller.
//!
//! Tracks causally verified delivery rates, corroborated shared-uplink
//! congestion, and per-link stall isolation from transport `Unsent`,
//! `LinkWritten`, `PathReading`, and `PushReadReport` inputs.

use std::collections::{BTreeMap, VecDeque};

use strims_base::path::PathReading;
use strims_base::stats::Sma;
use strims_base::time::{Duration, Time};

use crate::meter_log::{MeterInput, MeterLinkKind, MeterTick};
use crate::meter_obs::Class;
use crate::push_read::PushReadReport;
use crate::runner::{PeerKey, SwarmKey};

/// Maximum peers tracked individually (fixed memory bound).
const MAX_PEERS: usize = 256;
/// Per-peer tick history entries (12.8 s at 100 ms ticks).
const HISTORY: usize = 128;
/// Echo points retained per peer.
const ECHOES: usize = 8;
/// Pushed units retained per peer for `PushReadReport` matching.
const UNITS: usize = 8;
/// Minimum span for a `PushReadReport` to count, filtering short shaper
/// token-bucket bursts.
const MIN_PUSH_READ_SPAN: Duration = Duration::from_millis(250);
/// Measurement spans for causal carried-rate lower bounds.
const SPANS: [Duration; 4] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
];
/// Lifetime of aged peak evidence (two halves of 30 s).
const HOLD: Duration = Duration::from_secs(60);
/// Threshold for transport unsent backlog to count as holding a frame back.
const HELD_FRAME_BYTES: u64 = 4096;
/// Threshold for multi-link transport backlog corroboration.
const CORROBORATE_UNSENT_BYTES: u64 = 24_576;
/// Large unsent threshold that corroborates immediately regardless of hold time.
const CORROBORATE_LARGE_UNSENT_BYTES: u64 = 49_152;
/// Aggregate transport unsent threshold across active links for corroboration.
const CORROBORATE_TOTAL_UNSENT_BYTES: u64 = 24_576;
/// Minimum continuous hold for aggregate unsent backlog corroboration.
const CORROBORATE_TOTAL_UNSENT_HOLD: Duration = Duration::from_millis(150);
/// How long an isolated link must hold unsent bytes while another drains
/// cleanly before being classified as individually stalled.
const STALL_UNSENT_SPAN: Duration = Duration::from_millis(400);
/// Echo age past which a peer that was recently written to counts as silent.
const SILENT_ECHO_AGE: Duration = Duration::from_millis(1200);
/// Maximum age for an active link's path reading in shared-queue aggregation.
const ACTIVE_ECHO_AGE: Duration = Duration::from_millis(1200);
/// Maximum age for an active link's path reading when summing aggregate
/// delivery rate (kept tight so capacity drops reflect quickly).
const DELIVERED_ECHO_AGE: Duration = Duration::from_millis(1500);
/// Recent write horizon for a link to participate in shared-queue aggregation.
const ACTIVE_WRITE_AGE: Duration = Duration::from_secs(2);
/// Window over which the minimum shared excess defines a standing queue.
const STANDING_WINDOW: Duration = Duration::from_millis(500);
/// Minimum ticks in the standing window before declaring standing excess.
const STANDING_MIN_TICKS: usize = 3;
/// Standing excess base floors for congestion levels (scaled up mildly with
/// median active base RTT on high-RTT WAN paths to avoid false triggers on
/// normal WAN jitter).
const FORMING_EXCESS: Duration = Duration::from_millis(15);
const CONGESTED_EXCESS: Duration = Duration::from_millis(40);
const SEVERE_EXCESS: Duration = Duration::from_millis(120);
const MAX_FORMING_EXCESS: Duration = Duration::from_millis(55);
const MAX_CONGESTED_EXCESS: Duration = Duration::from_millis(110);
const MAX_SEVERE_EXCESS: Duration = Duration::from_millis(240);
/// Latest excess threshold for early `Forming` when transport unsent is active.
const LATEST_FORMING_EXCESS: Duration = Duration::from_millis(25);
/// Excess rise over the standing window that corroborates active queue growth.
const RISING_EXCESS_DELTA: Duration = Duration::from_millis(15);
/// Delay before a congestion ceiling starts relaxing upward while `Clear`.
const CEILING_RELAX_AFTER: Duration = Duration::from_secs(3);
/// Upward relaxation rate of the congestion ceiling per second while `Clear`.
const CEILING_RELAX_PER_SEC: f64 = 0.10;
/// Multiple of the verified peak past which the ceiling stops relaxing.
const CEILING_RELAX_MAX: f64 = 1.5;
/// Excess over its siblings' (their low quantile) at which a backed-up link
/// is individually slow.
const SLOW_EXCESS: Duration = Duration::from_millis(60);
/// Share of the best sibling's delivery window under which a link is slow.
const SLOW_WINDOW_SHARE: f64 = 0.4;
/// Largest share of active links isolated as stalled in one tick (at least
/// one): more trip together on a queue they share.
const STALL_MINORITY: f64 = 0.1;
/// Minimum write rate (bytes/s) before rate-deficit corroboration activates.
const MIN_DEFICIT_WRITE_BPS: f64 = 32_000.0;
/// Delivery-to-write ratio below which bytes are accumulating in flight.
const RATE_DEFICIT_RATIO: f64 = 0.85;
/// Minimum runner payload share floor when scaling link bytes to runner bytes.
const MIN_RUNNER_SHARE: f64 = 0.5;
/// Maximum age of a `PushReadReport` peer figure before expiry.
const PUSH_READ_HOLD: Duration = Duration::from_secs(60);

/// Node-wide shared uplink congestion state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum CongestionLevel {
    #[default]
    Clear,
    Forming,
    Congested,
    Severe,
}

/// Per-peer link telemetry exposed to the controller.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeerLinkInfo {
    /// Transport kind carrying the link.
    pub kind: MeterLinkKind,
    /// Bytes currently held unsent by the transport, when readable.
    pub unsent: Option<u64>,
    /// How long `unsent` has continuously been at least one frame.
    pub unsent_held_for: Duration,
    /// Link delivery rate from path probes (bytes/s), 0 if unmeasured.
    pub delivered_bps: f64,
    /// Latest probe round trip.
    pub rtt: Option<Duration>,
    /// Base (minimum) round trip.
    pub base_rtt: Option<Duration>,
    /// Latest probe RTT excess over base.
    pub excess: Duration,
    /// Age of the latest probe echo relative to the latest tick.
    pub echo_age: Duration,
    /// Whether this link is individually slow or silent while other active
    /// links drain cleanly.
    pub stalled: bool,
}

impl Default for PeerLinkInfo {
    fn default() -> Self {
        PeerLinkInfo {
            kind: MeterLinkKind::Other,
            unsent: None,
            unsent_held_for: Duration::ZERO,
            delivered_bps: 0.0,
            rtt: None,
            base_rtt: None,
            excess: Duration::ZERO,
            echo_age: Duration::ZERO,
            stalled: false,
        }
    }
}

/// Node-wide uplink observability snapshot for the controller.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LoopReading {
    /// Estimated sustainable runner payload capacity (bytes/s), bounded by
    /// `hint` (or equal to `hint` when `is_told`).
    pub capacity_bps: Option<f64>,
    /// Congestion-revealed capacity ceiling (bytes/s), if shared congestion
    /// has been observed.
    pub ceiling_bps: Option<f64>,
    /// Causally verified carried rate lower bound (bytes/s).
    pub verified_carried_bps: f64,
    /// Live 1 s causally verified carried rate (bytes/s, un-aged).
    pub recent_carried_bps: f64,
    /// Current aggregate delivery rate across active links (bytes/s).
    pub delivered_bps: f64,
    /// Current 1 s runner data+control write rate (bytes/s).
    pub write_rate_bps: f64,
    /// Standing low-quantile queueing excess across non-stalled active links.
    pub shared_queue: Option<Duration>,
    /// Corroborated shared uplink congestion level.
    pub congestion: CongestionLevel,
    /// Share of tracked peers running over WebRTC data channels (`0.0..=1.0`).
    pub datachannel_share: f64,
    /// Count of active non-stalled links observed at the latest tick.
    pub active_links: usize,
    /// Whether `UploadMeterKind::Told` is active (hint is exact capacity).
    pub is_told: bool,
    /// Driver-configured upload capacity hint, if any.
    pub hint_bps: Option<u64>,
}

/// Aged maximum over [`HOLD`], kept in two halves.
#[derive(Clone, Copy, Debug, Default)]
struct AgingMax {
    since: Time,
    now: f64,
    before: f64,
}

impl AgingMax {
    fn age(&mut self, at: Time) {
        if self.since.is_nil() {
            self.since = at;
            return;
        }
        let elapsed = at - self.since;
        if elapsed >= HOLD {
            self.before = 0.0;
            self.now = 0.0;
            self.since = at;
        } else if elapsed >= HOLD / 2 {
            self.before = self.now;
            self.now = 0.0;
            self.since = at;
        }
    }

    fn observe(&mut self, at: Time, v: f64) {
        self.age(at);
        if v > self.now {
            self.now = v;
        }
    }

    fn clamp(&mut self, max: f64) {
        if self.now > max {
            self.now = max;
        }
        if self.before > max {
            self.before = max;
        }
    }

    fn value(&mut self, at: Time) -> f64 {
        self.age(at);
        self.now.max(self.before)
    }
}

#[derive(Clone, Copy, Debug)]
struct TickSnap {
    at: Time,
    link_written: u64,
    passed_on: u64,
}

#[derive(Clone, Copy, Debug)]
struct EchoPoint {
    at: Time,
    proven_written: u64,
}

#[derive(Clone, Copy, Debug)]
struct PushedUnit {
    swarm: SwarmKey,
    unit: u32,
    first_at: Time,
    last_at: Time,
    bytes: u64,
    first_bytes: u64,
}

#[derive(Debug)]
struct PeerSlot {
    kind: MeterLinkKind,
    link_written: u64,
    runner_written: u64,
    unsent: Option<u64>,
    unsent_held_since: Time,
    passed_on: u64,
    reads_unsent: bool,
    last_write_at: Time,
    last_path: Option<PathReading>,
    last_echo_samples: u64,
    history: VecDeque<TickSnap>,
    echoes: VecDeque<EchoPoint>,
    units: VecDeque<PushedUnit>,
    best_push_read: Option<(f64, Time)>,
    queued_push_bytes: u64,
    stalled: bool,
}

impl PeerSlot {
    fn new() -> PeerSlot {
        PeerSlot {
            kind: MeterLinkKind::Other,
            link_written: 0,
            runner_written: 0,
            unsent: None,
            unsent_held_since: Time::NIL,
            passed_on: 0,
            reads_unsent: false,
            last_write_at: Time::NIL,
            last_path: None,
            last_echo_samples: 0,
            history: VecDeque::with_capacity(HISTORY),
            echoes: VecDeque::with_capacity(ECHOES),
            units: VecDeque::with_capacity(UNITS),
            best_push_read: None,
            queued_push_bytes: 0,
            stalled: false,
        }
    }

    fn record_unit(&mut self, swarm: SwarmKey, unit: u32, bytes: u64, now: Time) {
        if let Some(u) = self
            .units
            .iter_mut()
            .rev()
            .find(|u| u.swarm == swarm && u.unit == unit)
        {
            u.last_at = now;
            u.bytes = u.bytes.saturating_add(bytes);
            return;
        }
        if self.units.len() >= UNITS {
            self.units.pop_front();
        }
        self.units.push_back(PushedUnit {
            swarm,
            unit,
            first_at: now,
            last_at: now,
            bytes,
            first_bytes: bytes,
        });
    }

    fn take_push_read(&mut self, report: &PushReadReport, now: Time) {
        if self.kind != MeterLinkKind::DataChannel {
            return;
        }
        for u in report.units.iter().flatten() {
            if u.span < MIN_PUSH_READ_SPAN {
                continue;
            }
            let uid = u.unit();
            let Some(sent) = self
                .units
                .iter()
                .find(|s| s.swarm == report.swarm && s.unit == uid)
            else {
                continue;
            };
            let write_span = sent.last_at - sent.first_at;
            if write_span > u.span {
                continue;
            }
            let after_first = sent.bytes.saturating_sub(sent.first_bytes);
            if after_first == 0 {
                continue;
            }
            let secs = u.span.as_secs_f64();
            if secs <= 0.0 {
                continue;
            }
            let rate = after_first as f64 / secs;
            let keep = !matches!(
                self.best_push_read,
                Some((prev, at)) if now - at <= PUSH_READ_HOLD && prev >= rate
            );
            if keep {
                self.best_push_read = Some((rate, now));
            }
        }
    }

    /// Whether the link was written to within [`ACTIVE_WRITE_AGE`].
    fn active_write(&self, now: Time) -> bool {
        !self.last_write_at.is_nil() && now - self.last_write_at <= ACTIVE_WRITE_AGE
    }

    /// How long `unsent` has held at least a frame.
    fn unsent_held(&self, now: Time) -> Duration {
        if !self.unsent_held_since.is_nil() && now > self.unsent_held_since {
            now - self.unsent_held_since
        } else {
            Duration::ZERO
        }
    }

    /// Whether the link's probes went silent while it was written to.
    fn silent(&self, now: Time) -> bool {
        let echo_age = match self.last_path {
            Some(r) if now > r.at => now - r.at,
            Some(_) => Duration::ZERO,
            None if !self.last_write_at.is_nil() && now > self.last_write_at => {
                now - self.last_write_at
            }
            None => Duration::ZERO,
        };
        self.active_write(now) && echo_age >= SILENT_ECHO_AGE
    }

    /// Whether the link backs up on its own: it holds a frame unsent past
    /// [`STALL_UNSENT_SPAN`], or while active holds a backlog with a fresh
    /// delivery window under [`SLOW_WINDOW_SHARE`] of the best other link's at
    /// an excess [`SLOW_EXCESS`] past `sibling`, its siblings' low quantile.
    fn backs_up(&self, now: Time, best_win: [f64; 2], sibling: Option<Duration>) -> bool {
        let backlog = !self.reads_unsent || self.unsent.is_some_and(|u| u >= HELD_FRAME_BYTES);
        let slow = self.active_write(now)
            && backlog
            && self.last_path.is_some_and(|r| {
                r.age(now) <= ACTIVE_ECHO_AGE && {
                    let w = link_window(r);
                    let other = if w >= best_win[0] {
                        best_win[1]
                    } else {
                        best_win[0]
                    };
                    other > 0.0
                        && w < SLOW_WINDOW_SHARE * other
                        && r.latest_excess() >= sibling.unwrap_or_default() + SLOW_EXCESS
                }
            });
        slow || self.unsent_held(now) >= STALL_UNSENT_SPAN
    }

    fn info(&self, now: Time) -> PeerLinkInfo {
        let unsent_held_for = self.unsent_held(now);
        let (delivered_bps, rtt, base_rtt, excess, echo_age) = match self.last_path {
            Some(r) => (
                r.rate.unwrap_or(0) as f64,
                Some(r.rtt),
                r.base,
                r.latest_excess(),
                if now > r.at {
                    now - r.at
                } else {
                    Duration::ZERO
                },
            ),
            None => {
                let age = if !self.last_write_at.is_nil() && now > self.last_write_at {
                    now - self.last_write_at
                } else {
                    Duration::ZERO
                };
                (0.0, None, None, Duration::ZERO, age)
            }
        };
        PeerLinkInfo {
            kind: self.kind,
            unsent: self.unsent,
            unsent_held_for,
            delivered_bps,
            rtt,
            base_rtt,
            excess,
            echo_age,
            stalled: self.stalled,
        }
    }

    /// Bytes written to the link at or just before `target`.
    fn snap_at(&self, target: Time) -> Option<TickSnap> {
        let mut best = None;
        for &s in &self.history {
            if s.at <= target {
                best = Some(s);
            } else {
                break;
            }
        }
        best
    }

    /// Highest proven link bytes as of `at` (echo-proven or unsent-passed).
    fn proven_at(&self, at: Time) -> u64 {
        let mut best = 0u64;
        for &e in self.echoes.iter().rev() {
            if e.at <= at {
                best = e.proven_written;
                break;
            }
        }
        if self.reads_unsent
            && let Some(s) = self.snap_at(at)
        {
            best = best.max(s.passed_on);
        }
        best
    }
}

/// Closed-loop upload meter.
#[derive(Debug)]
pub struct LoopMeter {
    peers: BTreeMap<PeerKey, PeerSlot>,
    hint: Option<u64>,
    told: bool,
    /// Runner bytes written over the last 1 s.
    write_sma: Sma,
    /// Fraction of time pushes were queued in the runner over the last 500 ms.
    push_busy_sma: Sma,
    push_busy_since: Option<Time>,
    /// Cumulative link vs runner bytes for payload-share scaling.
    total_link_written: u64,
    total_runner_written: u64,
    /// Aged verified carried rate (bytes/s).
    verified_peak: AgingMax,
    /// Latest congestion-revealed ceiling (bytes/s) and when congestion last
    /// refreshed it.
    ceiling: Option<f64>,
    last_congested_at: Time,
    last_tick: Time,
    /// Sliding window of shared low-quantile excess readings.
    shared_excess_hist: VecDeque<(Time, Duration)>,
    /// Continuous time aggregate active unsent has been >= CORROBORATE_TOTAL_UNSENT_BYTES.
    total_unsent_since: Time,
    /// Cached reading from the latest tick.
    reading: LoopReading,
}

impl Default for LoopMeter {
    fn default() -> Self {
        LoopMeter::new()
    }
}

impl LoopMeter {
    /// Creates an empty loop meter.
    pub fn new() -> LoopMeter {
        LoopMeter {
            peers: BTreeMap::new(),
            hint: None,
            told: false,
            write_sma: Sma::new(10, Duration::from_millis(100), Time::EPOCH),
            push_busy_sma: Sma::new(5, Duration::from_millis(100), Time::EPOCH),
            push_busy_since: None,
            total_link_written: 0,
            total_runner_written: 0,
            verified_peak: AgingMax::default(),
            ceiling: None,
            last_congested_at: Time::NIL,
            last_tick: Time::NIL,
            shared_excess_hist: VecDeque::with_capacity(16),
            total_unsent_since: Time::NIL,
            reading: LoopReading::default(),
        }
    }

    /// Sets whether `Hint` is treated as exact capacity (`UploadMeterKind::Told`).
    pub fn set_told(&mut self, told: bool) {
        self.told = told;
        self.reading.is_told = told;
        if told {
            self.reading.capacity_bps = self.hint.map(|h| h as f64);
        }
    }

    /// Latest node-wide reading.
    pub fn reading(&self) -> LoopReading {
        self.reading
    }

    /// Current per-peer telemetry snapshot.
    pub fn peer_info(&self, peer: PeerKey, now: Time) -> Option<PeerLinkInfo> {
        let at = if now.is_nil() { self.last_tick } else { now };
        self.peers.get(&peer).map(|slot| slot.info(at))
    }

    /// Copies all tracked per-peer telemetry into `dst`.
    pub fn write_peer_infos(&self, now: Time, dst: &mut BTreeMap<PeerKey, PeerLinkInfo>) {
        let at = if now.is_nil() { self.last_tick } else { now };
        dst.clear();
        for (&k, slot) in &self.peers {
            dst.insert(k, slot.info(at));
        }
    }

    /// Consumes one meter input.
    pub fn input(&mut self, now: Time, ev: &MeterInput) {
        match ev {
            MeterInput::Hint(h) => {
                self.hint = *h;
                self.reading.hint_bps = *h;
                if self.told {
                    self.reading.capacity_bps = h.map(|v| v as f64);
                } else if let (Some(cap), Some(hint)) = (self.reading.capacity_bps, *h) {
                    self.reading.capacity_bps = Some(cap.min(hint as f64));
                }
            }
            MeterInput::PeerAdded(peer) => {
                if self.peers.len() < MAX_PEERS {
                    self.peers.entry(*peer).or_insert_with(PeerSlot::new);
                }
            }
            MeterInput::PeerRemoved { peer, .. } => {
                self.peers.remove(peer);
            }
            MeterInput::Link { peer, kind } => {
                if let Some(slot) = self.peers.get_mut(peer) {
                    slot.kind = *kind;
                }
            }
            MeterInput::Taken {
                peer,
                class,
                bytes,
                swarm,
                unit,
            } => {
                if *class == Class::Push
                    && let (Some(sk), Some(u)) = (*swarm, *unit)
                    && let Some(slot) = self.peers.get_mut(peer)
                {
                    slot.record_unit(sk, u, *bytes, now);
                }
            }
            MeterInput::Wrote { peer, bytes } => {
                if !now.is_nil() {
                    self.write_sma.add(*bytes, now);
                }
                self.total_runner_written = self.total_runner_written.saturating_add(*bytes);
                if let Some(slot) = self.peers.get_mut(peer) {
                    slot.runner_written = slot.runner_written.saturating_add(*bytes);
                    if !now.is_nil() {
                        slot.last_write_at = now;
                    }
                }
            }
            MeterInput::LinkWritten { peer, bytes } => {
                self.total_link_written = self.total_link_written.saturating_add(*bytes);
                if let Some(slot) = self.peers.get_mut(peer) {
                    slot.link_written = slot.link_written.saturating_add(*bytes);
                    if !now.is_nil() {
                        slot.last_write_at = now;
                    }
                }
            }
            MeterInput::Unsent { peer, bytes } => {
                if let Some(slot) = self.peers.get_mut(peer) {
                    slot.unsent = *bytes;
                    if let Some(u) = *bytes {
                        slot.reads_unsent = true;
                        let passed = slot.link_written.saturating_sub(u);
                        if passed > slot.passed_on {
                            slot.passed_on = passed;
                        }
                        if u >= HELD_FRAME_BYTES {
                            if slot.unsent_held_since.is_nil() && !now.is_nil() {
                                slot.unsent_held_since = now;
                            }
                        } else {
                            slot.unsent_held_since = Time::NIL;
                        }
                    } else {
                        slot.unsent_held_since = Time::NIL;
                    }
                }
            }
            MeterInput::Queued { pushes, .. } => {
                if !now.is_nil() {
                    if let Some(since) = self.push_busy_since {
                        let d = (now - since).as_nanos();
                        if d > 0 {
                            self.push_busy_sma.add(d as u64, now);
                        }
                    }
                    self.push_busy_since = pushes.then_some(now);
                }
            }
            MeterInput::Tick(tick) => {
                if !now.is_nil() {
                    self.on_tick(now, tick);
                }
            }
            MeterInput::Meter(_)
            | MeterInput::SwarmAdded { .. }
            | MeterInput::SwarmRemoved(_)
            | MeterInput::Control { .. }
            | MeterInput::Info
            | MeterInput::Received { .. }
            | MeterInput::Pushed { .. } => {}
        }
    }

    fn on_tick(&mut self, now: Time, tick: &MeterTick) {
        let dt_secs = if !self.last_tick.is_nil() && now > self.last_tick {
            (now - self.last_tick).as_secs_f64()
        } else {
            0.1
        };
        self.last_tick = now;

        // 1. Update queued push bytes per peer from channel facts.
        for slot in self.peers.values_mut() {
            slot.queued_push_bytes = 0;
        }
        for ch in &tick.channels {
            if let Some(slot) = self.peers.get_mut(&ch.peer) {
                slot.queued_push_bytes =
                    slot.queued_push_bytes.saturating_add(ch.queued_push_bytes);
            }
        }

        // 2. Absorb path readings and new probe echoes, record tick snapshots.
        for &(peer, path) in &tick.links {
            let Some(slot) = self.peers.get_mut(&peer) else {
                continue;
            };
            slot.last_path = path;
            if let Some(r) = path
                && r.samples > slot.last_echo_samples
            {
                slot.last_echo_samples = r.samples;
                let not_yet = r.in_flight.saturating_add(r.written_since);
                let proven = slot.link_written.saturating_sub(not_yet);
                if slot.echoes.len() >= ECHOES {
                    slot.echoes.pop_front();
                }
                slot.echoes.push_back(EchoPoint {
                    at: r.at,
                    proven_written: proven,
                });
            }
            if slot.history.len() >= HISTORY {
                slot.history.pop_front();
            }
            slot.history.push_back(TickSnap {
                at: now,
                link_written: slot.link_written,
                passed_on: slot.passed_on,
            });
        }

        // 3. Process DataChannel PUSH_READ reports.
        for rep in &tick.reports {
            if let Some(slot) = self.peers.get_mut(&rep.peer) {
                slot.take_push_read(rep, now);
            }
        }

        // 4. Isolate individually slow or dead links: a link backs up on its
        //    own (`backs_up`) while another drains cleanly, and only a
        //    minority of links does so at once.
        let mut best_win = [0.0f64; 2];
        let mut sibling_excesses: Vec<Duration> = Vec::new();
        let mut clean_drainers = 0usize;
        for slot in self.peers.values() {
            if !slot.active_write(now) {
                continue;
            }
            if let Some(r) = slot.last_path
                && r.age(now) <= ACTIVE_ECHO_AGE
            {
                sibling_excesses.push(r.latest_excess());
                let w = link_window(r);
                if w > best_win[0] {
                    best_win = [w, best_win[0]];
                } else if w > best_win[1] {
                    best_win[1] = w;
                }
                let unsent_clear = slot.unsent.is_none_or(|u| u < HELD_FRAME_BYTES);
                if unsent_clear && r.latest_excess() < Duration::from_millis(25) {
                    clean_drainers += 1;
                }
            }
        }
        let siblings = sibling_excesses.len();
        let sibling_excess = low_quantile(&mut sibling_excesses);
        let backed_up = self
            .peers
            .values()
            .filter(|s| {
                s.active_write(now) && !s.silent(now) && s.backs_up(now, best_win, sibling_excess)
            })
            .count();
        let isolate =
            clean_drainers > 0 && backed_up <= ((siblings as f64 * STALL_MINORITY) as usize).max(1);

        let mut active_non_stalled = 0usize;
        let mut shared_excesses: Vec<Duration> = Vec::new();
        let mut active_base_rtts: Vec<Duration> = Vec::new();
        let mut unsent_corrob_links = 0usize;
        let mut unsent_held_300_links = 0usize;
        let mut unsent_held_500_links = 0usize;
        let mut total_active_unsent = 0u64;
        let mut delivered_bps = 0.0f64;
        let mut dc_count = 0usize;

        for slot in self.peers.values_mut() {
            if slot.kind == MeterLinkKind::DataChannel {
                dc_count += 1;
            }
            let active_write = slot.active_write(now);
            let unsent_held = slot.unsent_held(now);
            // A link whose probes went silent (an abrupt departure) is
            // stalled whatever its siblings do.
            slot.stalled =
                slot.silent(now) || (isolate && slot.backs_up(now, best_win, sibling_excess));

            if let Some(r) = slot.last_path
                && r.age(now) <= DELIVERED_ECHO_AGE
            {
                delivered_bps += r.rate.unwrap_or(0) as f64;
            }

            if !active_write || slot.stalled {
                continue;
            }
            if let Some(r) = slot.last_path
                && r.age(now) <= ACTIVE_ECHO_AGE
            {
                active_non_stalled += 1;
                shared_excesses.push(r.latest_excess());
                if let Some(b) = r.base {
                    active_base_rtts.push(b);
                }
                total_active_unsent = total_active_unsent.saturating_add(slot.unsent.unwrap_or(0));
                let backed = slot.unsent.is_some_and(|u| {
                    u >= CORROBORATE_LARGE_UNSENT_BYTES
                        || (u >= CORROBORATE_UNSENT_BYTES
                            && unsent_held >= CORROBORATE_TOTAL_UNSENT_HOLD)
                });
                if backed {
                    unsent_corrob_links += 1;
                }
                if unsent_held >= Duration::from_millis(300) {
                    unsent_held_300_links += 1;
                }
                if unsent_held >= Duration::from_millis(500) {
                    unsent_held_500_links += 1;
                }
            }
        }

        // 5. Compute causal carried lower bound across SPANS.
        let runner_share = self.runner_share();
        let carried_1s = self.carried_over(now, Duration::SECOND) * runner_share;
        let mut best_carried = carried_1s;
        for &span in SPANS.iter().skip(1) {
            let r = self.carried_over(now, span) * runner_share;
            if r > best_carried {
                best_carried = r;
            }
        }
        if best_carried > 0.0 {
            self.verified_peak.observe(now, best_carried);
        }

        // Also evaluate DataChannel PUSH_READ lower median (>= 2 children).
        let push_read_bps = self.push_read_median(now);

        // 6. Compute corroborated shared congestion level.
        let latest_shared = low_quantile(&mut shared_excesses);
        if let Some(ex) = latest_shared {
            self.shared_excess_hist.push_back((now, ex));
        }
        while self
            .shared_excess_hist
            .front()
            .is_some_and(|&(t, _)| now - t > STANDING_WINDOW)
        {
            self.shared_excess_hist.pop_front();
        }
        let standing_excess = if self.shared_excess_hist.len() >= STANDING_MIN_TICKS {
            let mut vals: Vec<Duration> = self.shared_excess_hist.iter().map(|&(_, d)| d).collect();
            vals.sort_unstable();
            // Lower third over the 500 ms window filters single-tick inter-munro
            // troughs while ignoring isolated single-tick spikes.
            let idx = vals.len() / 3;
            vals.get(idx).copied()
        } else {
            None
        };
        if total_active_unsent >= CORROBORATE_TOTAL_UNSENT_BYTES {
            if self.total_unsent_since.is_nil() {
                self.total_unsent_since = now;
            }
        } else {
            self.total_unsent_since = Time::NIL;
        }
        let agg_unsent = !self.total_unsent_since.is_nil()
            && now - self.total_unsent_since >= CORROBORATE_TOTAL_UNSENT_HOLD;
        let rising_excess = match (
            self.shared_excess_hist.front(),
            self.shared_excess_hist.back(),
        ) {
            (Some(&(_, first)), Some(&(_, last))) => last >= first + RISING_EXCESS_DELTA,
            _ => false,
        };

        let write_rate_bps = self.write_sma.rate(Duration::SECOND, now) as f64;
        let push_busy =
            (self.push_busy_sma.rate(Duration::SECOND, now) as f64 / 1e9).clamp(0.0, 1.0);
        let rate_deficit = write_rate_bps >= MIN_DEFICIT_WRITE_BPS
            && delivered_bps < write_rate_bps * RATE_DEFICIT_RATIO;
        let need_links = if active_non_stalled >= 2 { 2 } else { 1 };
        let multi_unsent = unsent_corrob_links >= need_links || agg_unsent;
        let multi_held_300 = unsent_held_300_links >= need_links;
        let multi_held_500 = unsent_held_500_links >= need_links;
        let corroborated = multi_unsent || rate_deficit || rising_excess || push_busy >= 0.45;

        let median_base = if active_base_rtts.is_empty() {
            Duration::ZERO
        } else {
            active_base_rtts.sort_unstable();
            active_base_rtts
                .get(active_base_rtts.len() / 2)
                .copied()
                .unwrap_or(Duration::ZERO)
        };
        let forming_th = FORMING_EXCESS.max(median_base / 4).min(MAX_FORMING_EXCESS);
        let congested_th = CONGESTED_EXCESS
            .max(median_base / 2)
            .min(MAX_CONGESTED_EXCESS);
        let severe_th = SEVERE_EXCESS.max(median_base).min(MAX_SEVERE_EXCESS);
        let latest_forming_th = LATEST_FORMING_EXCESS
            .max(median_base / 3)
            .min(MAX_CONGESTED_EXCESS);

        let congestion = if (standing_excess.is_some_and(|d| d >= severe_th) && corroborated)
            || (multi_held_500 && rate_deficit)
            || (multi_held_500 && standing_excess.is_some_and(|d| d >= congested_th))
        {
            CongestionLevel::Severe
        } else if (standing_excess.is_some_and(|d| d >= congested_th) && corroborated)
            || (multi_held_300 && standing_excess.is_some_and(|d| d >= Duration::from_millis(20)))
            || (push_busy >= 0.85
                && standing_excess.is_some_and(|d| d >= Duration::from_millis(25)))
        {
            CongestionLevel::Congested
        } else if (standing_excess.is_some_and(|d| d >= forming_th) && corroborated)
            || (latest_shared.is_some_and(|d| d >= latest_forming_th) && multi_unsent)
        {
            CongestionLevel::Forming
        } else {
            CongestionLevel::Clear
        };

        // 7. Update congestion ceiling and aged peak.
        let verified_peak = self.verified_peak.value(now);
        let mut verified = verified_peak;
        if let Some(pr) = push_read_bps {
            // Only let child PUSH_READ lift verified rate while we haven't seen a lower ceiling.
            let capped_pr = self.ceiling.map_or(pr, |c| pr.min(c));
            if capped_pr > verified {
                verified = capped_pr;
            }
        }

        if matches!(
            congestion,
            CongestionLevel::Congested | CongestionLevel::Severe
        ) {
            self.last_congested_at = now;
            let live_delivered = delivered_bps * runner_share;
            let observed_cap = match (live_delivered > 0.0, carried_1s > 0.0) {
                (true, true) => live_delivered.min(carried_1s * 1.25),
                (true, false) => live_delivered,
                (false, true) => carried_1s,
                (false, false) => 0.0,
            };
            let multi_corroborated = active_non_stalled >= 2 || (multi_held_500 && rate_deficit);
            if multi_corroborated
                && observed_cap > 0.0
                && (write_rate_bps >= MIN_DEFICIT_WRITE_BPS || multi_unsent)
            {
                let next_ceil = match self.ceiling {
                    Some(prev) if observed_cap < prev && congestion == CongestionLevel::Severe => {
                        prev * 0.25 + observed_cap * 0.75
                    }
                    Some(prev) if observed_cap < prev => prev * 0.40 + observed_cap * 0.60,
                    Some(prev) => prev * 0.8 + observed_cap * 0.2,
                    None => observed_cap,
                };
                self.ceiling = Some(next_ceil);
                self.verified_peak.clamp(next_ceil);
                verified = verified.min(next_ceil);
            }
        } else if congestion == CongestionLevel::Clear
            && standing_excess.is_none_or(|d| d < congested_th)
            && let Some(c) = self.ceiling
            && !self.last_congested_at.is_nil()
        {
            let clear_for = now - self.last_congested_at;
            if clear_for >= Duration::from_secs(2) && carried_1s > c {
                // Causally carrying above a stale ceiling strictly after congestion
                // cleared proves available capacity rose.
                self.ceiling = Some(carried_1s);
            } else if clear_for >= CEILING_RELAX_AFTER {
                let grown = c * (1.0 + CEILING_RELAX_PER_SEC * dt_secs);
                self.ceiling = Some(grown.min(c.max(verified_peak * CEILING_RELAX_MAX)));
            }
        }

        let raw_cap = if self.told {
            self.hint.map(|h| h as f64)
        } else {
            let est = match (verified > 0.0, self.ceiling) {
                (true, Some(c)) => Some(verified.min(c)),
                (true, None) => Some(verified),
                (false, Some(c)) => Some(c),
                (false, None) => self.hint.map(|h| h as f64),
            };
            match (est, self.hint) {
                (Some(e), Some(h)) => Some(e.min(h as f64)),
                (e, _) => e,
            }
        };

        let datachannel_share = if self.peers.is_empty() {
            0.0
        } else {
            dc_count as f64 / self.peers.len() as f64
        };

        self.reading = LoopReading {
            capacity_bps: raw_cap,
            ceiling_bps: self.ceiling,
            verified_carried_bps: verified,
            recent_carried_bps: carried_1s,
            delivered_bps: delivered_bps * runner_share,
            write_rate_bps,
            shared_queue: standing_excess.or(latest_shared),
            congestion,
            datachannel_share,
            active_links: active_non_stalled,
            is_told: self.told,
            hint_bps: self.hint,
        };
    }

    fn runner_share(&self) -> f64 {
        if self.total_link_written == 0 || self.total_runner_written == 0 {
            return 1.0;
        }
        (self.total_runner_written as f64 / self.total_link_written as f64)
            .clamp(MIN_RUNNER_SHARE, 1.0)
    }

    /// Aggregate link bytes causally proven carried over `[now - span, now]`.
    fn carried_over(&self, now: Time, span: Duration) -> f64 {
        let start = now - span;
        let mut total = 0u64;
        for slot in self.peers.values() {
            let proven_now = slot.proven_at(now);
            let at_start = slot.snap_at(start).map_or(0, |s| s.link_written);
            if proven_now > at_start {
                total = total.saturating_add(proven_now - at_start);
            }
        }
        let secs = span.as_secs_f64().max(1.0);
        total as f64 / secs
    }

    /// Lower median of active children's DataChannel `PushReadReport` rates,
    /// requiring at least two distinct children.
    fn push_read_median(&self, now: Time) -> Option<f64> {
        let mut vals: Vec<f64> = self
            .peers
            .values()
            .filter_map(|s| s.best_push_read)
            .filter(|&(_, at)| now - at <= PUSH_READ_HOLD)
            .map(|(r, _)| r)
            .collect();
        if vals.len() < 2 {
            return None;
        }
        vals.sort_by(|a, b| a.total_cmp(b));
        let idx = (vals.len() - 1) / 2;
        vals.get(idx).copied()
    }
}

/// A link's delivery window: its rate times its base RTT.
fn link_window(r: PathReading) -> f64 {
    r.rate.unwrap_or(0) as f64 * r.base.map_or(0.0, |b| b.as_secs_f64())
}

/// Low quantile (`floor(k / 3)`-th smallest) across active link excesses so a
/// minority of echo-delaying peers cannot trigger false congestion.
fn low_quantile(vals: &mut [Duration]) -> Option<Duration> {
    if vals.is_empty() {
        return None;
    }
    vals.sort_unstable();
    let idx = vals.len() / 3;
    vals.get(idx).copied()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use slotmap::SlotMap;

    use super::*;

    fn t(ms: i64) -> Time {
        Time::from_unix_millis(1_700_000_000_000 + ms)
    }

    fn make_peers(n: usize) -> Vec<PeerKey> {
        let mut m: SlotMap<PeerKey, ()> = SlotMap::with_key();
        (0..n).map(|_| m.insert(())).collect()
    }

    fn path(at: Time, rtt_ms: i64, base_ms: i64, rate: u64, samples: u64) -> PathReading {
        PathReading {
            samples,
            at,
            rtt: Duration::from_millis(rtt_ms),
            base: Some(Duration::from_millis(base_ms)),
            recent_min: Some(Duration::from_millis(rtt_ms)),
            in_flight: 0,
            rate: Some(rate),
            queued: Some(0),
            written_since: 0,
        }
    }

    fn empty_tick(links: Vec<(PeerKey, Option<PathReading>)>) -> MeterInput {
        MeterInput::Tick(Box::new(MeterTick {
            links,
            reports: Vec::new(),
            hint: None,
            reads_unsent: true,
            swarms: Vec::new(),
            channels: Vec::new(),
        }))
    }

    #[test]
    fn latency_step_does_not_trigger_congestion() {
        let peers = make_peers(3);
        let mut m = LoopMeter::new();
        for &p in &peers {
            m.input(t(0), &MeterInput::PeerAdded(p));
            m.input(
                t(0),
                &MeterInput::Link {
                    peer: p,
                    kind: MeterLinkKind::Tcp,
                },
            );
        }
        // Steady 100 KB/s per peer, zero unsent, RTT steps +80 ms (latency step).
        for step in 1..=20 {
            let now = t(step * 100);
            let mut links = Vec::new();
            for &p in &peers {
                m.input(
                    now,
                    &MeterInput::Wrote {
                        peer: p,
                        bytes: 10_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::LinkWritten {
                        peer: p,
                        bytes: 10_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::Unsent {
                        peer: p,
                        bytes: Some(0),
                    },
                );
                let rtt = if step < 8 { 30 } else { 110 };
                links.push((p, Some(path(now, rtt, 30, 100_000, step as u64))));
            }
            m.input(now, &empty_tick(links));
        }
        // After the step settles (constant excess, zero unsent, delivered == write rate),
        // congestion returns to Clear.
        assert_eq!(m.reading().congestion, CongestionLevel::Clear);
    }

    #[test]
    fn slow_single_peer_isolated_from_shared_congestion() {
        let peers = make_peers(3);
        let mut m = LoopMeter::new();
        for &p in &peers {
            m.input(t(0), &MeterInput::PeerAdded(p));
        }
        for step in 1..=12 {
            let now = t(step * 100);
            let mut links = Vec::new();
            for (i, &p) in peers.iter().enumerate() {
                m.input(
                    now,
                    &MeterInput::Wrote {
                        peer: p,
                        bytes: 10_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::LinkWritten {
                        peer: p,
                        bytes: 10_000,
                    },
                );
                let unsent = if i == 0 { 64_000 } else { 0 };
                m.input(
                    now,
                    &MeterInput::Unsent {
                        peer: p,
                        bytes: Some(unsent),
                    },
                );
                let (rtt, rate) = if i == 0 { (250, 10_000) } else { (30, 100_000) };
                links.push((p, Some(path(now, rtt, 30, rate, step as u64))));
            }
            m.input(now, &empty_tick(links));
        }
        assert_eq!(m.reading().congestion, CongestionLevel::Clear);
        assert!(m.peer_info(peers[0], t(1200)).unwrap().stalled);
        assert!(!m.peer_info(peers[1], t(1200)).unwrap().stalled);
        assert!(!m.peer_info(peers[2], t(1200)).unwrap().stalled);
    }

    /// Feeds `m` one tick at `step` (100 ms each) in which each link `(peer,
    /// rtt_ms, base_ms, unsent)` writes 10 KB, delivering 100 KB/s.
    fn tick_links(m: &mut LoopMeter, step: i64, links: &[(PeerKey, i64, i64, u64)]) {
        let now = t(step * 100);
        let mut paths = Vec::new();
        for &(p, rtt, base, unsent) in links {
            m.input(
                now,
                &MeterInput::Wrote {
                    peer: p,
                    bytes: 10_000,
                },
            );
            m.input(
                now,
                &MeterInput::LinkWritten {
                    peer: p,
                    bytes: 10_000,
                },
            );
            m.input(
                now,
                &MeterInput::Unsent {
                    peer: p,
                    bytes: Some(unsent),
                },
            );
            paths.push((p, Some(path(now, rtt, base, 100_000, step as u64))));
        }
        m.input(now, &empty_tick(paths));
    }

    #[test]
    fn links_backed_up_together_share_a_queue_and_none_stalls() {
        // A relay's own queue spikes: 21 of 100 links, all near (7 ms base),
        // back up 90-180 ms over base while the far ones drain cleanly.
        let peers = make_peers(100);
        let mut m = LoopMeter::new();
        for &p in &peers {
            m.input(t(0), &MeterInput::PeerAdded(p));
        }
        let links: Vec<(PeerKey, i64, i64, u64)> = peers
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                if i < 21 {
                    (p, 7 + 90 + i as i64 * 4, 7, 8_000)
                } else {
                    let base = 20 + (i as i64 % 41);
                    (p, base, base, 0)
                }
            })
            .collect();
        for step in 1..=12 {
            tick_links(&mut m, step, &links);
        }
        for &p in &peers {
            assert!(!m.peer_info(p, t(1200)).unwrap().stalled);
        }
    }

    #[test]
    fn a_near_link_in_a_shared_queue_is_not_slow() {
        // Every link but one clean drainer queues 70 ms behind the same
        // uplink; the 7 ms link's window is a tenth of the 60 ms links'.
        let peers = make_peers(10);
        let mut m = LoopMeter::new();
        for &p in &peers {
            m.input(t(0), &MeterInput::PeerAdded(p));
        }
        for step in 1..=12 {
            // Backlogs come and go, so none holds past STALL_UNSENT_SPAN.
            let unsent = if step % 2 == 0 { 8_000 } else { 0 };
            let links: Vec<(PeerKey, i64, i64, u64)> = peers
                .iter()
                .enumerate()
                .map(|(i, &p)| match i {
                    0 => (p, 77, 7, unsent),
                    9 => (p, 60, 60, 0),
                    _ => (p, 130, 60, unsent),
                })
                .collect();
            tick_links(&mut m, step, &links);
        }
        for &p in &peers {
            assert!(!m.peer_info(p, t(1200)).unwrap().stalled);
        }
    }

    #[test]
    fn a_silent_link_stalls_whatever_its_siblings_do() {
        let peers = make_peers(3);
        let mut m = LoopMeter::new();
        for &p in &peers {
            m.input(t(0), &MeterInput::PeerAdded(p));
        }
        let old = path(t(100), 30, 30, 100_000, 1);
        for step in 1..=16 {
            let now = t(step * 100);
            let mut paths = Vec::new();
            for (i, &p) in peers.iter().enumerate() {
                m.input(
                    now,
                    &MeterInput::Wrote {
                        peer: p,
                        bytes: 10_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::LinkWritten {
                        peer: p,
                        bytes: 10_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::Unsent {
                        peer: p,
                        bytes: Some(0),
                    },
                );
                // Peer 0's echoes stop after the first tick.
                let r = if i == 0 {
                    old
                } else {
                    path(now, 30, 30, 100_000, step as u64)
                };
                paths.push((p, Some(r)));
            }
            m.input(now, &empty_tick(paths));
        }
        assert!(m.peer_info(peers[0], t(1600)).unwrap().stalled);
        assert!(!m.peer_info(peers[1], t(1600)).unwrap().stalled);
    }

    #[test]
    fn shared_congestion_snaps_ceiling_down() {
        let peers = make_peers(3);
        let mut m = LoopMeter::new();
        for &p in &peers {
            m.input(t(0), &MeterInput::PeerAdded(p));
        }
        // First 2 s: carry 600 KB/s cleanly.
        for step in 1..=20 {
            let now = t(step * 100);
            let mut links = Vec::new();
            for &p in &peers {
                m.input(
                    now,
                    &MeterInput::Wrote {
                        peer: p,
                        bytes: 20_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::LinkWritten {
                        peer: p,
                        bytes: 20_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::Unsent {
                        peer: p,
                        bytes: Some(0),
                    },
                );
                links.push((p, Some(path(now, 30, 30, 200_000, step as u64))));
            }
            m.input(now, &empty_tick(links));
        }
        assert!(m.reading().capacity_bps.unwrap() > 500_000.0);

        // Next 1 s: uplink halves to 240 KB/s total, queues build on all 3 links.
        for step in 21..=30 {
            let now = t(step * 100);
            let unsent = (step - 20) as u64 * 12_000;
            let mut links = Vec::new();
            for &p in &peers {
                m.input(
                    now,
                    &MeterInput::Wrote {
                        peer: p,
                        bytes: 20_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::LinkWritten {
                        peer: p,
                        bytes: 20_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::Unsent {
                        peer: p,
                        bytes: Some(unsent),
                    },
                );
                links.push((p, Some(path(now, 100, 30, 80_000, step as u64))));
            }
            m.input(now, &empty_tick(links));
        }
        assert!(m.reading().congestion >= CongestionLevel::Congested);
        assert!(m.reading().capacity_bps.unwrap() < 320_000.0);
    }

    #[test]
    fn told_mode_returns_exact_hint() {
        let mut m = LoopMeter::new();
        m.set_told(true);
        m.input(t(0), &MeterInput::Hint(Some(500_000)));
        assert_eq!(m.reading().capacity_bps, Some(500_000.0));
        assert!(m.reading().is_told);
    }

    #[test]
    fn single_jittery_link_does_not_pin_ceiling() {
        let peers = make_peers(1);
        let mut m = LoopMeter::new();
        m.input(t(0), &MeterInput::PeerAdded(peers[0]));
        for step in 1..=10 {
            let now = t(step * 100);
            m.input(
                now,
                &MeterInput::Wrote {
                    peer: peers[0],
                    bytes: 4_000,
                },
            );
            m.input(
                now,
                &MeterInput::LinkWritten {
                    peer: peers[0],
                    bytes: 4_000,
                },
            );
            m.input(
                now,
                &MeterInput::Unsent {
                    peer: peers[0],
                    bytes: Some(0),
                },
            );
            m.input(
                now,
                &empty_tick(vec![(
                    peers[0],
                    Some(path(now, 150, 30, 10_000, step as u64)),
                )]),
            );
        }
        assert_eq!(m.reading().ceiling_bps, None);
    }

    #[test]
    fn verified_carry_clears_stale_low_ceiling() {
        let peers = make_peers(2);
        let mut m = LoopMeter::new();
        for &p in &peers {
            m.input(t(0), &MeterInput::PeerAdded(p));
        }
        // Trigger a low ceiling under congestion (~80 KB/s total).
        for step in 1..=10 {
            let now = t(step * 100);
            let mut links = Vec::new();
            for &p in &peers {
                m.input(
                    now,
                    &MeterInput::Wrote {
                        peer: p,
                        bytes: 10_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::LinkWritten {
                        peer: p,
                        bytes: 10_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::Unsent {
                        peer: p,
                        bytes: Some(40_000),
                    },
                );
                links.push((p, Some(path(now, 120, 30, 40_000, step as u64))));
            }
            m.input(now, &empty_tick(links));
        }
        assert!(m.reading().ceiling_bps.is_some());
        // Now carry 400 KB/s cleanly with zero queue for 2.5 s strictly after congestion.
        for step in 11..=35 {
            let now = t(step * 100);
            let mut links = Vec::new();
            for &p in &peers {
                m.input(
                    now,
                    &MeterInput::Wrote {
                        peer: p,
                        bytes: 20_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::LinkWritten {
                        peer: p,
                        bytes: 20_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::Unsent {
                        peer: p,
                        bytes: Some(0),
                    },
                );
                links.push((p, Some(path(now, 30, 30, 200_000, step as u64))));
            }
            m.input(now, &empty_tick(links));
        }
        assert_eq!(m.reading().congestion, CongestionLevel::Clear);
        assert!(m.reading().capacity_bps.unwrap() > 300_000.0);
    }

    #[test]
    fn quiescent_peer_does_not_disable_slow_link_isolation() {
        // 4 peers: peers[3] goes quiescent after a stale high-excess sample;
        // peers[0] is genuinely slow while peers[1..=2] drain cleanly. The
        // quiescent peer must not count in `backed_up` and disable isolation.
        let peers = make_peers(4);
        let mut m = LoopMeter::new();
        for &p in &peers {
            m.input(t(0), &MeterInput::PeerAdded(p));
        }
        // Step 1: peers[3] gets one slow path sample with no further writes.
        m.input(
            t(100),
            &MeterInput::Wrote {
                peer: peers[3],
                bytes: 4_000,
            },
        );
        m.input(
            t(100),
            &empty_tick(vec![(peers[3], Some(path(t(100), 250, 30, 10_000, 1)))]),
        );
        // Advance past ACTIVE_WRITE_AGE (2s) with peers[0] slow and peers[1..=2] clean.
        for step in 30..=42 {
            let now = t(step * 100);
            let mut links = Vec::new();
            for (i, &p) in peers[..3].iter().enumerate() {
                m.input(
                    now,
                    &MeterInput::Wrote {
                        peer: p,
                        bytes: 10_000,
                    },
                );
                m.input(
                    now,
                    &MeterInput::LinkWritten {
                        peer: p,
                        bytes: 10_000,
                    },
                );
                let unsent = if i == 0 { 64_000 } else { 0 };
                m.input(
                    now,
                    &MeterInput::Unsent {
                        peer: p,
                        bytes: Some(unsent),
                    },
                );
                let (rtt, rate) = if i == 0 { (250, 10_000) } else { (30, 100_000) };
                links.push((p, Some(path(now, rtt, 30, rate, step as u64))));
            }
            m.input(now, &empty_tick(links));
        }
        assert_eq!(m.reading().congestion, CongestionLevel::Clear);
        assert!(m.peer_info(peers[0], t(4200)).unwrap().stalled);
        assert!(!m.peer_info(peers[1], t(4200)).unwrap().stalled);
        assert!(!m.peer_info(peers[2], t(4200)).unwrap().stalled);
        assert!(!m.peer_info(peers[3], t(4200)).unwrap().stalled);
    }
}
