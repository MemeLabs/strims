// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `flow`, a greenfield closed-loop swarm controller paired with
//! [`LoopMeter`](crate::loop_meter::LoopMeter).
//!
//! Combines a unified node-wide uplink budget, minimum-tree packed stripe seed
//! allocation with per-link bottleneck spilling and fast dead-holder eviction,
//! event-driven loop-free push trees with two-speed liar/death pruning, Soft
//! Thicket reciprocal relays, rate/RTT-paced coalesced pull repair, and strict
//! backpressured egress prioritization.

mod budget;
mod pull;
mod push;
mod seed;
mod wire;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use strims_base::path::PathSample;
use strims_base::time::{Duration, Time};
use strims_binmap::{Bin, Map};

use super::{
    ChannelReport, ControlError, ControlWriter, Cx, DataClass, DataError, DataFate, Frame,
    FrameMark, Heard, Incoming, Queued, Received, StoreEvent, SwarmController, Uplink,
};
use crate::codec::{
    self, Announce, AnnounceEntry, AnnounceStream, Cancel, Have, HavePace, MAX_ANNOUNCE_ENTRIES,
    MAX_ANNOUNCE_STREAMS, Message, MessageWriter, Pong, Request, Stream, StreamCancel, StreamClose,
    StreamOpen, StreamRequest,
};
use crate::integrity::ProtectionMethod;
use crate::loop_meter::{CongestionLevel, LoopReading};
use crate::meter_log::{MeterLinkKind, SwarmFacts};
use crate::push_read::{MIN_STREAMS, PushReadReport, PushReads};
use crate::store::RewindError;
use crate::{
    PeerKey, SchedulingMethod, SeedAllocation, Swarm, SwarmKey, SwarmOptions, peer_bin_ok,
};

use budget::UplinkBudget;
use pull::{
    CHUNK_BACKOFF, HaveUnion, OpenReq, PullPeer, PullProbe, collect_missing_group, first_missing,
    shuffle_group,
};
use push::{
    CANDIDATE_FRESHNESS, CandStream, DEADLINE_INITIAL, DEADLINE_MAX, ExpectedChunk, MAX_EXPECTED,
    OPEN_TIMEOUT, PARENT_CHECK_INTERVAL, PUSH_STALE, ParentState, PendingSub, RELEASE_RECHECK,
    REPORT_INTERVAL, REPORT_LEASE, RelayPush, STALL_EVICT, StreamRate, StreamSub,
    ZERO_DELIVERY_DEADLINE_CAP, beats_parent, can_switch_from, record_better_streak,
};
use seed::SeedAllocator;
use wire::{
    DC_CONGESTED_HAVE_HOLD, EAGER_AFTER_OPEN, EAGER_AFTER_REQUEST, ECHO_HAVE_HOLD,
    INITIAL_RESTART_INTERVAL, LAZY_HAVE_HOLD, PROMPT_HAVE_HOLD, PeerReputation, PeerTier,
    RESTART_INTERVAL, SEED_HOLDER_HAVE_HOLD, announce_window, compute_qos_weight, first_position,
    set_data_parts, window_floor,
};

/// Maximum queued pushes per peer across all swarms.
const PUSH_QUEUE_CAP: usize = 512;
/// Maximum queued pull answers per channel.
const ANSWER_WINDOW: usize = 64;
/// Maximum `CANCEL`s queued per channel.
const CANCEL_CAP: usize = 128;
/// Maximum `first_seen` live-edge chunk timestamps tracked per swarm.
const MAX_FIRST_SEEN: usize = 4096;
/// Maximum recent chunks inspected per `HAVE` for live-edge lag tracking.
const MAX_LIVE_HAVE_WALK: usize = 64;
/// Minimum interval between QoS weight recalculations.
const QOS_UPDATE_INTERVAL: Duration = Duration::from_millis(500);
/// Minimum per-link transport unsent pipe cap (only backpressure genuinely backed-up links).
const MIN_PIPE_CAP_BYTES: u64 = 256 * 1024;
/// Maximum per-link transport unsent pipe cap.
const MAX_PIPE_CAP_BYTES: u64 = 512 * 1024;
/// Target below-runner pipe duration when computing per-link backpressure cap.
const PIPE_CAP_SECS: f64 = 0.40;
/// Minimum continuous hold before per-link backpressure pauses push writes.
const PIPE_BACKPRESSURE_HOLD: Duration = Duration::from_millis(400);
/// Share past its budget a relay's commitments may run before it sheds: its
/// stream cost follows a variable bitrate.
const RELAY_SHED_SLACK: f64 = 0.1;
/// Updates the hysteretic `keeps_children` latch for non-seed relays.
///
/// Engages once a relay commits to `>= RELAY_KEEP_COPIES` copies and stays
/// latched until commitments fall below half that threshold so small child
/// churn around the boundary never triggers a single-tick cliff shed.
pub(crate) fn update_relay_keeping(was_keeping: bool, seeds_any: bool, copies: f64) -> bool {
    if seeds_any {
        false
    } else if was_keeping {
        copies >= RELAY_KEEP_COPIES * 0.5
    } else {
        copies >= RELAY_KEEP_COPIES
    }
}

/// Full copies of its streams a relay commits to before it keeps its
/// children through strain: a shed there moves more than its neighbours can
/// take, while a smaller relay's moves to them or the seed.
const RELAY_KEEP_COPIES: f64 = 4.0;
/// Maximum age of a queued push that holds cross-peer pull answers back.
const FRESH_PUSH_PRIORITY: Duration = Duration::from_millis(400);
/// Maximum age of a queued pull answer before dropping it as stale (requester
/// has already timed out and repaired elsewhere).
const MAX_ANSWER_AGE: Duration = Duration::from_secs(2);
/// EWMA smoothing factor for per-swarm relay push fulfillment tracking.
const PUSH_FULFILL_ALPHA: f64 = 1.0 / 32.0;
/// Relay stale-drop fulfillment floor below which new non-displacing admissions pause.
const RELAY_ADMIT_FULFILL_MIN: f64 = 0.85;
/// Maximum wait on a low-latency joiner's initial read gap before skipping to live.
const FIRST_GAP_WAIT: Duration = Duration::from_secs(5);
/// Periodic HAVE keepalive horizon so peers we rarely announce new chunks to
/// still observe liveness.
const HAVE_KEEPALIVE_INTERVAL: Duration = Duration::from_millis(1500);
/// Unsolicited push cancel throttle interval.
const UNSOLICITED_CANCEL_INTERVAL: Duration = Duration::SECOND;
/// Periodic review interval during which all neighbours go prompt so lazy
/// peers can be re-timed.
const PACE_REVIEW_INTERVAL: Duration = Duration::from_secs(20);
const PACE_REVIEW_SPAN: Duration = Duration::SECOND;
/// Margin above parent lag within which a candidate stays prompt.
const PACE_CONTENDER_MARGIN_MS: f64 = 30.0;

/// Queued push chunk waiting to be written to a peer.
#[derive(Clone, Copy, Debug)]
struct QueuedPush {
    swarm: SwarmKey,
    chunk: Bin,
    queued_at: Time,
}

/// Queued pull answer chunk waiting to be written to a peer.
#[derive(Clone, Copy, Debug)]
struct QueuedAnswer {
    swarm: SwarmKey,
    chunk: Bin,
    seq: u64,
    queued_at: Time,
}

/// Node-wide state for one connected peer across all swarms.
#[derive(Debug)]
struct PeerState {
    swarms: BTreeSet<SwarmKey>,
    pushes: VecDeque<QueuedPush>,
    push_set: BTreeSet<(SwarmKey, Bin)>,
    answers: VecDeque<QueuedAnswer>,
    seq: u64,
    reputation: PeerReputation,
    tier: PeerTier,
    backpressured: bool,
    stalled: bool,
    is_dc: bool,
    last_push_at: Time,
    last_qos_update: Time,
}

impl PeerState {
    fn new(now: Time) -> PeerState {
        PeerState {
            swarms: BTreeSet::new(),
            pushes: VecDeque::new(),
            push_set: BTreeSet::new(),
            answers: VecDeque::new(),
            seq: 0,
            reputation: PeerReputation::new(now),
            tier: PeerTier::Newcomer,
            backpressured: false,
            stalled: false,
            is_dc: false,
            last_push_at: Time::NIL,
            last_qos_update: Time::NIL,
        }
    }

    fn enqueue_push(&mut self, swarm: SwarmKey, chunk: Bin, now: Time) -> bool {
        if self.push_set.contains(&(swarm, chunk)) {
            return false;
        }
        if self.pushes.len() >= PUSH_QUEUE_CAP
            && let Some(old) = self.pushes.pop_front()
        {
            self.push_set.remove(&(old.swarm, old.chunk));
        }
        self.push_set.insert((swarm, chunk));
        self.pushes.push_back(QueuedPush {
            swarm,
            chunk,
            queued_at: now,
        });
        self.last_push_at = now;
        true
    }

    fn pop_push(&mut self) -> Option<QueuedPush> {
        let p = self.pushes.pop_front()?;
        self.push_set.remove(&(p.swarm, p.chunk));
        Some(p)
    }

    fn clear_swarm_pushes(&mut self, swarm: SwarmKey) {
        self.pushes.retain(|p| p.swarm != swarm);
        self.push_set.retain(|&(s, _)| s != swarm);
    }

    fn clear_stream_pushes(&mut self, swarm: SwarmKey, stream: Stream, stream_count: usize) {
        let mask = (stream_count.max(1) as u64).saturating_sub(1);
        let want = u64::from(stream);
        self.pushes.retain(|p| {
            let drop = p.swarm == swarm && ((p.chunk.0 >> 1) & mask) == want;
            if drop {
                self.push_set.remove(&(p.swarm, p.chunk));
            }
            !drop
        });
    }

    fn cancel_push(&mut self, swarm: SwarmKey, bin: Bin) {
        self.pushes.retain(|p| {
            let drop = p.swarm == swarm && bin.contains(p.chunk);
            if drop {
                self.push_set.remove(&(p.swarm, p.chunk));
            }
            !drop
        });
    }
}

/// Per-channel state (one peer in one swarm).
#[derive(Debug)]
struct Chan {
    // Outbound control queues.
    send_handshake: bool,
    send_restart: bool,
    restart_at: Time,
    restart_count: u8,
    opened_at: Time,
    last_request_in: Time,
    haves: Map,
    have_since: Time,
    have_due_at: Time,
    last_have_sent: Time,
    cancels: VecDeque<Bin>,
    stream_reqs: BTreeMap<Stream, Bin>,
    stream_cancels: BTreeSet<Stream>,
    stream_opens: BTreeMap<Stream, Bin>,
    stream_closes: BTreeSet<Stream>,
    send_pace: Option<HavePace>,
    send_announce_ask: bool,
    send_announce_report: bool,
    ping: Option<(u64, u64)>,

    // Inbound protocol state.
    handshake: bool,
    window: u64,
    have: Map,
    known: Map,
    newest: Option<Bin>,
    choked: bool,
    peer_pace: HavePace,
    our_pace: HavePace,
    report_lease_until: Time,
    unsolicited_cancel_at: BTreeMap<Stream, Time>,

    // Subsystems.
    pull: PullPeer,
    cands: Vec<CandStream>,
    push_reads: PushReads,
    queued_answers: usize,
    queued_pushes: usize,
    /// Streams this peer subscribes to from us (used for fast `received`/`report`).
    subscribed_from_us: BTreeSet<Stream>,
    /// Whether we ever pushed data on this channel (for `PUSH_READ` acceptance).
    ever_pushed: bool,
}

impl Chan {
    fn new(now: Time, stream_count: usize, chunk_size: u64) -> Chan {
        Chan {
            send_handshake: true,
            send_restart: false,
            restart_at: now + INITIAL_RESTART_INTERVAL,
            restart_count: 0,
            opened_at: now,
            last_request_in: Time::NIL,
            haves: Map::new(),
            have_since: Time::NIL,
            have_due_at: Time::NIL,
            last_have_sent: Time::NIL,
            cancels: VecDeque::new(),
            stream_reqs: BTreeMap::new(),
            stream_cancels: BTreeSet::new(),
            stream_opens: BTreeMap::new(),
            stream_closes: BTreeSet::new(),
            send_pace: None,
            send_announce_ask: false,
            send_announce_report: false,
            ping: None,
            handshake: false,
            window: 0,
            have: Map::new(),
            known: Map::new(),
            newest: None,
            choked: false,
            peer_pace: HavePace::Prompt,
            our_pace: HavePace::Prompt,
            report_lease_until: Time::NIL,
            unsolicited_cancel_at: BTreeMap::new(),
            pull: PullPeer::new(chunk_size),
            cands: vec![CandStream::default(); stream_count.max(1)],
            push_reads: PushReads::default(),
            queued_answers: 0,
            queued_pushes: 0,
            subscribed_from_us: BTreeSet::new(),
            ever_pushed: false,
        }
    }

    fn reset(&mut self, now: Time, chunk_size: u64) {
        self.send_handshake = true;
        self.send_restart = false;
        self.restart_at = now + INITIAL_RESTART_INTERVAL;
        self.restart_count = 0;
        self.haves = Map::new();
        self.have_since = Time::NIL;
        self.have_due_at = Time::NIL;
        self.last_have_sent = Time::NIL;
        self.cancels.clear();
        self.stream_reqs.clear();
        self.stream_cancels.clear();
        self.stream_opens.clear();
        self.stream_closes.clear();
        self.handshake = false;
        self.have = Map::new();
        self.known = Map::new();
        self.newest = None;
        self.choked = false;
        self.pull.reset(chunk_size);
        for c in &mut self.cands {
            c.ahead_chunk = None;
            c.lag_ewma_ms = None;
            c.last_announced_at = Time::NIL;
        }
        self.push_reads = PushReads::default();
        self.queued_answers = 0;
        self.queued_pushes = 0;
        self.subscribed_from_us.clear();
    }

    fn askable(&self) -> bool {
        self.handshake && !self.choked
    }

    fn holds(&self, c: Bin) -> bool {
        self.handshake && self.have.filled_at(c)
    }

    fn queue_cancel(&mut self, bin: Bin) {
        if self.cancels.len() >= CANCEL_CAP {
            self.cancels.pop_front();
        }
        self.cancels.push_back(bin);
    }

    /// Takes a `HAVE` of `bin`, and counts it in `union` when the peer is
    /// askable.
    fn take_have(&mut self, bin: Bin, ours: u64, union: &mut HaveUnion) {
        let askable = self.askable();
        let top = bin.base_right();
        if self.newest.is_none_or(|n| top > n) {
            self.newest = Some(top);
        }
        let Some(n) = self.newest else {
            return;
        };
        let floor = window_floor(n, self.window.min(ours));
        let lo = bin.base_left().max(floor);
        if lo <= top {
            if askable {
                union.add_new_range(&self.have, lo, top);
            }
            if lo == bin.base_left() {
                self.have.set(bin);
                self.known.set(bin);
            } else {
                pull::set_bin_range(&mut self.have, lo.base_offset(), top.base_offset() + 1);
                pull::set_bin_range(&mut self.known, lo.base_offset(), top.base_offset() + 1);
            }
        }
        if filled_before(&self.have, floor) {
            if askable {
                union.remove_before(&self.have, floor);
            }
            self.have.reset_before(floor);
        }
        self.known.reset_before(floor);
    }

    /// Urgent control messages that should wake the peer immediately.
    fn wants_urgent_control(&self, push_read_on: bool) -> bool {
        self.send_handshake
            || self.send_restart
            || !self.cancels.is_empty()
            || !self.stream_reqs.is_empty()
            || !self.stream_cancels.is_empty()
            || !self.stream_opens.is_empty()
            || !self.stream_closes.is_empty()
            || !self.pull.unsent.is_empty()
            || self.pull.probe.is_some_and(|p| !p.sent)
            || self.send_pace.is_some()
            || self.send_announce_ask
            || self.send_announce_report
            || self.ping.is_some()
            || (push_read_on && self.push_reads.read.is_due())
    }

    fn wants_have_now(&self, now: Time) -> bool {
        !self.haves.is_empty() && !self.have_due_at.is_nil() && now >= self.have_due_at
    }

    fn schedule_have(&mut self, now: Time, immediate: bool, congested_dc: bool) {
        self.schedule_have_with_hold(now, immediate, false, congested_dc);
    }

    fn schedule_have_with_hold(
        &mut self,
        now: Time,
        immediate: bool,
        echo_hold: bool,
        congested_dc: bool,
    ) {
        if self.haves.is_empty() {
            self.have_since = Time::NIL;
            self.have_due_at = Time::NIL;
            return;
        }
        if self.have_since.is_nil() {
            self.have_since = now;
        }
        let hold = if immediate && !congested_dc {
            Duration::ZERO
        } else if congested_dc {
            DC_CONGESTED_HAVE_HOLD
        } else if echo_hold {
            ECHO_HAVE_HOLD
        } else if !self.opened_at.is_nil() && now - self.opened_at < EAGER_AFTER_OPEN {
            Duration::ZERO
        } else {
            let prompt_req =
                !self.last_request_in.is_nil() && now - self.last_request_in < EAGER_AFTER_REQUEST;
            if prompt_req || self.peer_pace == HavePace::Prompt {
                PROMPT_HAVE_HOLD
            } else {
                LAZY_HAVE_HOLD
            }
        };
        let due = self.have_since + hold;
        if self.have_due_at.is_nil() || due < self.have_due_at {
            self.have_due_at = due;
        }
    }

    fn schedule_seed_holder_have(&mut self, now: Time, congested_dc: bool) {
        if self.haves.is_empty() {
            self.have_since = Time::NIL;
            self.have_due_at = Time::NIL;
            return;
        }
        if self.have_since.is_nil() {
            self.have_since = now;
        }
        let hold = if congested_dc {
            DC_CONGESTED_HAVE_HOLD
        } else {
            SEED_HOLDER_HAVE_HOLD
        };
        let due = self.have_since + hold;
        if self.have_due_at.is_nil() || due < self.have_due_at {
            self.have_due_at = due;
        }
    }
}

/// Per-swarm state inside [`Controller`].
#[derive(Debug)]
struct SwarmState {
    is_seed: bool,
    had_epoch: bool,
    stream_count: usize,
    chunk_size: u64,
    held: Map,
    newest: Option<Bin>,
    backlog: Option<(Bin, Bin)>,
    channels: BTreeMap<PeerKey, Chan>,
    /// Open pull requests by base chunk.
    requests: BTreeMap<Bin, OpenReq>,
    /// Map of open pull requests (for fast skip during candidate scan).
    asked: Map,
    /// Exact union of askable peers' `have` maps.
    union: HaveUnion,
    /// Chunks expected via push from an open parent.
    expected: BTreeMap<Bin, ExpectedChunk>,
    /// Unreleased expected chunks ordered by `(recheck_at, chunk)` for O(1) timeout lookup.
    expected_by_time: BTreeSet<(Time, Bin)>,
    /// Map of expected (unreleased) push chunks.
    expected_map: Map,
    /// Initial low-latency read gap guard `(gap_bin, since)`.
    first_gap: Option<(Bin, Time)>,
    /// Live-edge first-announcement timestamps (`chunk -> first_seen_at`).
    first_seen: BTreeMap<Bin, Time>,
    /// Child-side push subscription state per stream.
    subs: Vec<StreamSub>,
    /// Seed allocator (used when `is_seed`).
    seed: SeedAllocator,
    /// Relay Soft Thicket state (used when `!is_seed`).
    relay: RelayPush,
    /// Source-clock stream rate estimator.
    rate: StreamRate,
    /// Periodic timers.
    last_parent_check: Time,
    last_report_at: Time,
    pace_review_until: Time,
    next_pace_review: Time,
    /// Whether any eligible peer was declined recently (signals unmet push demand).
    unmet_demand_until: Time,
    /// Relay push fulfillment EWMA (`1.0` = every committed push written on time;
    /// `0.0` = dropped stale).
    push_fulfill_ewma: f64,
    /// Snapshotted 1-second `ANNOUNCE` report batch shared across all requesters
    /// (both seed and hub relays) so multiple requesters do not drain each other.
    report_entries: Vec<(Stream, push::ParentReport)>,
    report_streams: Vec<AnnounceStream>,
    /// Rotating cursor for asking hub-relay peers for `ANNOUNCE` reports.
    report_ask_cursor: Option<PeerKey>,
    /// Scratch buffer for pull group selection.
    pull_scratch: Vec<Bin>,
}

impl SwarmState {
    fn new(
        is_seed: bool,
        had_epoch: bool,
        stream_count: usize,
        chunk_size: u64,
        now: Time,
    ) -> SwarmState {
        let sc = stream_count.max(1);
        SwarmState {
            is_seed,
            had_epoch,
            stream_count: sc,
            chunk_size: chunk_size.max(1),
            held: Map::new(),
            newest: None,
            backlog: None,
            channels: BTreeMap::new(),
            requests: BTreeMap::new(),
            asked: Map::new(),
            union: HaveUnion::default(),
            expected: BTreeMap::new(),
            expected_by_time: BTreeSet::new(),
            expected_map: Map::new(),
            first_gap: None,
            first_seen: BTreeMap::new(),
            subs: vec![StreamSub::default(); sc],
            seed: SeedAllocator::new(sc),
            relay: RelayPush::default(),
            rate: StreamRate::default(),
            last_parent_check: Time::NIL,
            last_report_at: now,
            pace_review_until: now + PACE_REVIEW_SPAN,
            next_pace_review: now + PACE_REVIEW_INTERVAL,
            unmet_demand_until: Time::NIL,
            push_fulfill_ewma: 1.0,
            report_entries: Vec::new(),
            report_streams: Vec::new(),
            report_ask_cursor: None,
            pull_scratch: Vec::with_capacity(8),
        }
    }

    fn snapshot_reports(&mut self) {
        self.report_entries.clear();
        self.report_streams.clear();
        for (s_idx, sub) in self.subs.iter_mut().enumerate() {
            let s = s_idx as Stream;
            let own = sub.take_own_delays();
            if own.n > 0 && self.report_streams.len() < MAX_ANNOUNCE_STREAMS {
                self.report_streams.push(AnnounceStream {
                    stream: s,
                    first: own,
                });
            }
            for rep in sub.banked_reports.drain(..) {
                self.report_entries.push((s, rep));
            }
            if let Some(p) = &mut sub.parent
                && let Some(rep) = p.take_report()
            {
                self.report_entries.push((s, rep));
            }
        }
    }

    fn note_push_outcome(&mut self, delivered: bool) {
        let sample = if delivered { 1.0 } else { 0.0 };
        self.push_fulfill_ewma =
            self.push_fulfill_ewma * (1.0 - PUSH_FULFILL_ALPHA) + sample * PUSH_FULFILL_ALPHA;
    }

    fn reset(&mut self, now: Time) {
        self.held = Map::new();
        self.newest = None;
        self.backlog = None;
        self.requests.clear();
        self.asked = Map::new();
        self.union = HaveUnion::default();
        self.expected.clear();
        self.expected_by_time.clear();
        self.expected_map = Map::new();
        self.first_gap = None;
        self.first_seen.clear();
        for s in &mut self.subs {
            *s = StreamSub::default();
        }
        self.seed.reset();
        self.relay.reset();
        self.rate.reset();
        self.push_fulfill_ewma = 1.0;
        self.report_entries.clear();
        self.report_streams.clear();
        self.report_ask_cursor = None;
        for ch in self.channels.values_mut() {
            ch.reset(now, self.chunk_size);
        }
    }

    fn stream_of(&self, chunk: Bin) -> Stream {
        let mask = (self.stream_count as u64).saturating_sub(1);
        ((chunk.0 >> 1) & mask) as Stream
    }

    fn insert_expected(&mut self, chunk: Bin, exp: ExpectedChunk) {
        if self.expected.len() >= MAX_EXPECTED
            && !self.expected.contains_key(&chunk)
            && let Some((&oldest, _)) = self.expected.first_key_value()
        {
            self.remove_expected(oldest);
        }
        if let Some(old) = self.expected.insert(chunk, exp)
            && !old.released
        {
            self.expected_by_time.remove(&(old.recheck_at, chunk));
        }
        if !exp.released {
            self.expected_by_time.insert((exp.recheck_at, chunk));
            self.expected_map.set(chunk);
        }
    }

    fn remove_expected(&mut self, chunk: Bin) -> Option<ExpectedChunk> {
        let exp = self.expected.remove(&chunk)?;
        if !exp.released {
            self.expected_by_time.remove(&(exp.recheck_at, chunk));
        }
        self.expected_map.reset(chunk);
        Some(exp)
    }

    fn release_expected(&mut self, chunk: Bin) {
        if let Some(exp) = self.expected.get_mut(&chunk)
            && !exp.released
        {
            self.expected_by_time.remove(&(exp.recheck_at, chunk));
            exp.released = true;
            self.expected_map.reset(chunk);
        }
    }

    fn reschedule_expected(&mut self, chunk: Bin, new_at: Time) {
        if let Some(exp) = self.expected.get_mut(&chunk)
            && !exp.released
        {
            self.expected_by_time.remove(&(exp.recheck_at, chunk));
            exp.recheck_at = new_at;
            self.expected_by_time.insert((new_at, chunk));
        }
    }

    fn prune_expected_before(&mut self, floor: Bin) {
        while let Some((&c, _)) = self.expected.first_key_value()
            && c < floor
        {
            self.remove_expected(c);
        }
    }

    /// Computes the live-edge start bin for a new `STREAM_REQUEST`, using the
    /// highest sane peer announcement so a behind viewer does not pull and push
    /// the same historical chunks simultaneously.
    fn push_start_bin(&self, floor: Bin, window: u64) -> Bin {
        let mut top = self.newest;
        let bound = self
            .newest
            .map(|cur| Bin(cur.0.saturating_add(window.min(1024).saturating_mul(2))));
        for ch in self.channels.values().filter(|c| c.handshake) {
            if let Some(n) = ch.newest
                && bound.is_none_or(|b| n <= b)
                && top.is_none_or(|t| n > t)
            {
                top = Some(n);
            }
        }
        top.map_or(floor, |n| n + 2).max(floor)
    }

    fn committed_push_bps(&self) -> f64 {
        let cost = self
            .rate
            .stream_cost_bps(self.stream_count, self.chunk_size);
        if cost <= 0.0 {
            return 0.0;
        }
        let subs = if self.is_seed {
            self.seed.total_slots()
        } else {
            self.relay.total_subs()
        };
        subs as f64 * cost
    }

    fn withdraw_req(&mut self, chunk: Bin, cancel: bool, wake: &mut BTreeSet<PeerKey>) {
        let Some(req) = self.requests.remove(&chunk) else {
            return;
        };
        self.asked.reset(chunk);
        if let Some(ch) = self.channels.get_mut(&req.peer) {
            ch.pull.on_settled(self.chunk_size);
            if req.sent && cancel {
                ch.queue_cancel(chunk);
                wake.insert(req.peer);
            } else if !req.sent {
                ch.pull.unsent.retain(|&b| b != chunk);
            }
        }
    }

    fn withdraw_peer_reqs(&mut self, peer: PeerKey, cancel: bool, wake: &mut BTreeSet<PeerKey>) {
        let chunks: Vec<Bin> = self
            .requests
            .iter()
            .filter(|(_, r)| r.peer == peer)
            .map(|(&c, _)| c)
            .collect();
        for c in chunks {
            self.withdraw_req(c, cancel, wake);
        }
    }

    fn release_stream_expected(
        &mut self,
        stream: Stream,
        parent: PeerKey,
        now: Time,
        cancel_at_parent: bool,
        wake: &mut BTreeSet<PeerKey>,
    ) {
        let chunks: Vec<Bin> = self
            .expected
            .iter()
            .filter(|(_, e)| e.stream == stream && e.parent == parent)
            .map(|(&c, _)| c)
            .collect();
        for c in chunks {
            self.remove_expected(c);
            if let Some(ch) = self.channels.get_mut(&parent) {
                ch.pull.backoff_chunk(c, now + CHUNK_BACKOFF);
                if cancel_at_parent {
                    ch.queue_cancel(c);
                    wake.insert(parent);
                }
            }
        }
    }

    fn note_first_seen(&mut self, chunk: Bin, now: Time) -> Time {
        if let Some(&at) = self.first_seen.get(&chunk) {
            return at;
        }
        if self.first_seen.len() >= MAX_FIRST_SEEN {
            self.first_seen.pop_first();
        }
        self.first_seen.insert(chunk, now);
        now
    }

    /// Picks the best eligible loop-free candidate for `stream` (excluding `avoid`).
    fn pick_candidate(
        &self,
        stream: Stream,
        now: Time,
        avoid: Option<PeerKey>,
    ) -> Option<(PeerKey, f64)> {
        let idx = usize::from(stream);
        let newest_held = self.subs.get(idx).and_then(|s| s.newest_held);
        let mut best: Option<(PeerKey, f64)> = None;
        for (&peer, ch) in &self.channels {
            if Some(peer) == avoid || !ch.askable() {
                continue;
            }
            if ch.subscribed_from_us.contains(&stream) {
                continue;
            }
            let Some(cand) = ch.cands.get(idx) else {
                continue;
            };
            if cand.is_backed_off(now) {
                continue;
            }
            if cand.last_announced_at.is_nil() || now - cand.last_announced_at > CANDIDATE_FRESHNESS
            {
                continue;
            }
            if !cand.is_ahead_of(newest_held) {
                continue;
            }
            let score = cand.score_ms(ch.pull.good);
            if best.is_none_or(|(_, b)| score < b) {
                best = Some((peer, score));
            }
        }
        best
    }

    /// Earliest predicted pull answer delay from any askable peer (other than
    /// `exclude`) that holds `chunk`.
    fn fastest_pull_delay(&self, chunk: Bin, exclude: PeerKey, now: Time) -> Option<Duration> {
        let mut best: Option<Duration> = None;
        for (&peer, ch) in &self.channels {
            if peer == exclude || !ch.askable() || !ch.holds(chunk) {
                continue;
            }
            if ch.pull.is_chunk_backed_off(chunk, now) {
                continue;
            }
            let d = ch.pull.expected_answer_delay(self.chunk_size);
            if best.is_none_or(|b| d < b) {
                best = Some(d);
            }
        }
        best
    }

    /// Number of streams we currently take from `peer` as open parent.
    fn parent_streams_of(&self, peer: PeerKey) -> usize {
        self.subs
            .iter()
            .filter(|s| s.parent.is_some_and(|p| p.peer == peer))
            .count()
    }
}

/// Snapshot of a swarm's store bounds for a scheduling pass.
#[derive(Clone, Copy, Debug)]
struct StoreView {
    ready: bool,
    next: Bin,
    window_start: Bin,
    window: u64,
    backlog: Option<(Bin, Bin)>,
}

impl StoreView {
    fn of(swarm: &Swarm) -> StoreView {
        let store = swarm.store();
        StoreView {
            ready: store.is_ready(),
            next: store.next(),
            window_start: store.window_start(),
            window: store.window(),
            backlog: store.backlog(),
        }
    }

    fn store_from(&self) -> Bin {
        match self.backlog {
            Some((f, _)) => f.min(self.window_start),
            None => self.window_start,
        }
    }
}

/// The `flow` closed-loop swarm controller.
#[derive(Debug, Default)]
pub struct Controller {
    peers: BTreeMap<PeerKey, PeerState>,
    swarms: BTreeMap<SwarmKey, SwarmState>,
    budget: UplinkBudget,
    relay_keeping: bool,
    last_uplink: Option<LoopReading>,
    dirty: BTreeSet<SwarmKey>,
    wake: BTreeSet<PeerKey>,
    sender: Option<PeerKey>,
    current_frame: Option<FrameMark>,
    push_read_on: bool,
    now: Time,
}

impl Controller {
    /// Creates an empty `flow` controller.
    pub fn new() -> Controller {
        Controller::default()
    }

    fn flush_wake(&mut self, cx: &mut Cx<'_>) {
        while let Some(peer) = self.wake.pop_first() {
            cx.transmit(peer);
        }
    }

    /// Whether any healthy (non-backpressured, non-stalled) peer has a fresh
    /// push waiting in the runner that takes strict priority over pull answers.
    fn fresh_push_waiting(&self, now: Time) -> bool {
        self.peers.values().any(|ps| {
            !ps.backpressured
                && !ps.stalled
                && ps
                    .pushes
                    .front()
                    .is_some_and(|q| now - q.queued_at < FRESH_PUSH_PRIORITY)
        })
    }

    /// Earliest time an active fresh push crosses [`FRESH_PUSH_PRIORITY`] and
    /// stops holding back pull answers.
    fn earliest_fresh_push_expiry(&self, now: Time) -> Option<Time> {
        let mut earliest: Option<Time> = None;
        for ps in self.peers.values() {
            if ps.backpressured || ps.stalled {
                continue;
            }
            if let Some(q) = ps.pushes.front() {
                let exp = q.queued_at + FRESH_PUSH_PRIORITY;
                if exp > now && earliest.is_none_or(|e| exp < e) {
                    earliest = Some(exp);
                }
            }
        }
        earliest
    }

    /// Wakes answer-waiting peers once fresh pushes have drained and the answer
    /// gate admits them.
    fn reopen_answers(&mut self, cx: &mut Cx<'_>, now: Time) {
        if self.fresh_push_waiting(now) {
            return;
        }
        for (&peer, ps) in &self.peers {
            if !ps.answers.is_empty() && !ps.backpressured && self.budget.can_admit_answer(ps.tier)
            {
                cx.transmit(peer);
            }
        }
    }

    /// Writes `peer`'s queued answers while the gate admits them: with
    /// `overdue_only`, those that have waited [`FRESH_PUSH_PRIORITY`], whatever
    /// pushes wait; else any, once no fresh push waits. False once the frame
    /// is full.
    fn write_answers(
        &mut self,
        frame: &mut Frame<'_, '_>,
        peer: PeerKey,
        now: Time,
        overdue_only: bool,
    ) -> bool {
        let tier = self.peers.get(&peer).map_or(PeerTier::Newcomer, |p| p.tier);
        while let Some(a) = self
            .peers
            .get(&peer)
            .and_then(|ps| ps.answers.front().copied())
        {
            if now - a.queued_at > MAX_ANSWER_AGE {
                if let Some(ch) = self
                    .swarms
                    .get_mut(&a.swarm)
                    .and_then(|sw| sw.channels.get_mut(&peer))
                {
                    ch.queued_answers = ch.queued_answers.saturating_sub(1);
                }
                if let Some(ps) = self.peers.get_mut(&peer) {
                    ps.answers.pop_front();
                }
                continue;
            }
            let overdue = now - a.queued_at >= FRESH_PUSH_PRIORITY;
            if (overdue_only && !overdue)
                || (!overdue_only && self.fresh_push_waiting(now))
                || !self.budget.admits_answer(now, tier)
            {
                return true;
            }
            let win_start = frame.cx().swarm(a.swarm).map(|s| s.store().window_start());
            let write_res = if let Some(ch) = self
                .swarms
                .get(&a.swarm)
                .and_then(|sw| sw.channels.get(&peer))
            {
                frame.data(a.swarm, a.chunk, &ch.known, DataClass::Answer)
            } else {
                Err(DataError::Unwritable)
            };
            match write_res {
                Ok(written) => {
                    self.budget.record_written(written.bytes, true);
                    self.budget.spend_answer(now, tier, written.bytes);
                    if let Some(ch) = self
                        .swarms
                        .get_mut(&a.swarm)
                        .and_then(|sw| sw.channels.get_mut(&peer))
                    {
                        ch.known.set(a.chunk);
                        if let Some(ws) = win_start {
                            ch.known.reset_before(ws);
                        }
                        ch.queued_answers = ch.queued_answers.saturating_sub(1);
                    }
                    if let Some(ps) = self.peers.get_mut(&peer) {
                        ps.answers.pop_front();
                        ps.reputation.note_sent_data(now);
                    }
                }
                Err(DataError::Full) if !frame.is_empty() => return false,
                Err(_) => {
                    if let Some(ch) = self
                        .swarms
                        .get_mut(&a.swarm)
                        .and_then(|sw| sw.channels.get_mut(&peer))
                    {
                        ch.queued_answers = ch.queued_answers.saturating_sub(1);
                    }
                    if let Some(ps) = self.peers.get_mut(&peer) {
                        ps.answers.pop_front();
                    }
                }
            }
        }
        true
    }

    /// Computes this swarm's allocated share of the node's push budget (reserving
    /// 1 copy per seeded swarm first, then splitting leftover proportionally).
    fn swarm_push_budget(&self, target: SwarmKey) -> f64 {
        let total_budget = self.budget.push_budget_bps();
        let mut seed_min_total = 0.0f64;
        let mut total_weight = 0.0f64;
        let mut target_info: Option<(bool, f64)> = None;
        for (&sk, sw) in &self.swarms {
            let copy_bps = sw.rate.swarm_rate_bps() * push::push_overhead_for_chunk(sw.chunk_size);
            if sw.is_seed {
                seed_min_total += copy_bps;
            }
            total_weight += copy_bps.max(16_000.0);
            if sk == target {
                target_info = Some((sw.is_seed, copy_bps));
            }
        }
        let Some((is_seed, copy_bps)) = target_info else {
            return total_budget;
        };
        let leftover = (total_budget - seed_min_total).max(0.0);
        let share = copy_bps.max(16_000.0) / total_weight.max(1.0);
        if is_seed {
            copy_bps + leftover * share
        } else {
            leftover * share
        }
    }

    /// Low-quantile oldest queued push wait across peers pushed to within 1 s,
    /// returning `(push_only_wait, combined_push_or_answer_wait)`.
    fn push_wait_quantiles(&self, now: Time) -> (Option<Duration>, Option<Duration>) {
        let mut waits: Vec<Duration> = Vec::new();
        let mut ans_waits: Vec<Duration> = Vec::new();
        for ps in self.peers.values() {
            if !ps.stalled && !ps.last_push_at.is_nil() && now - ps.last_push_at < Duration::SECOND
            {
                let w = ps
                    .pushes
                    .front()
                    .map_or(Duration::ZERO, |q| (now - q.queued_at).max(Duration::ZERO));
                waits.push(w);
            }
            if ps.tier != PeerTier::Defector
                && !ps.stalled
                && let Some(a) = ps.answers.front()
            {
                ans_waits.push((now - a.queued_at).max(Duration::ZERO));
            }
        }
        let push_q = if waits.is_empty() {
            None
        } else {
            waits.sort_unstable();
            let idx = if waits.len() >= 3 { waits.len() / 3 } else { 0 };
            waits.get(idx).copied()
        };
        let ans_q = if !self.budget.is_answer_paced() && ans_waits.len() >= 2 {
            ans_waits.sort_unstable();
            let idx = ans_waits.len() / 3;
            ans_waits.get(idx).copied()
        } else {
            None
        };
        let combined = match (push_q, ans_q) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        (push_q, combined)
    }

    fn update_peer_backpressure(&mut self, cx: &Cx<'_>) {
        for (&peer, ps) in &mut self.peers {
            let link = cx.peer_link(peer);
            ps.stalled = link.is_some_and(|l| l.stalled);
            ps.is_dc = link.is_some_and(|l| l.kind == MeterLinkKind::DataChannel);
            let was_bp = ps.backpressured;
            ps.backpressured = link
                .and_then(|l| {
                    let unsent = l.unsent?;
                    if l.unsent_held_for < PIPE_BACKPRESSURE_HOLD {
                        return Some(false);
                    }
                    let dynamic = (l.delivered_bps * PIPE_CAP_SECS) as u64;
                    let cap = dynamic.clamp(MIN_PIPE_CAP_BYTES, MAX_PIPE_CAP_BYTES);
                    Some(unsent > cap)
                })
                .unwrap_or(false);
            if was_bp && !ps.backpressured && !ps.pushes.is_empty() {
                self.wake.insert(peer);
            }
        }
    }

    fn refresh_peer_tiers(&mut self, cx: &mut Cx<'_>) {
        let now = cx.now();
        let keys: Vec<PeerKey> = self.peers.keys().copied().collect();
        for peer in keys {
            let useful = cx.useful_rate(peer);
            let barred_by_seed = self
                .swarms
                .values()
                .any(|sw| sw.is_seed && sw.seed.is_barred(peer, now));
            if let Some(ps) = self.peers.get_mut(&peer) {
                ps.tier = if barred_by_seed {
                    PeerTier::Defector
                } else {
                    ps.reputation.tier(now, useful)
                };
            }
        }
    }

    fn refresh_qos_weights(&mut self, cx: &mut Cx<'_>) {
        let now = cx.now();
        let seeds_any = self.swarms.values().any(|s| s.is_seed);
        let total_seed_streams: usize = self
            .swarms
            .values()
            .filter(|s| s.is_seed)
            .map(|s| s.stream_count)
            .sum();

        let keys: Vec<PeerKey> = self.peers.keys().copied().collect();
        let mut useful_map: BTreeMap<PeerKey, u64> = BTreeMap::new();
        let mut max_useful = 0u64;
        for &p in &keys {
            let u = cx.useful_rate(p);
            if u > max_useful {
                max_useful = u;
            }
            useful_map.insert(p, u);
        }

        for peer in keys {
            let Some(ps) = self.peers.get_mut(&peer) else {
                continue;
            };
            if !ps.last_qos_update.is_nil() && now - ps.last_qos_update < QOS_UPDATE_INTERVAL {
                continue;
            }
            ps.last_qos_update = now;
            let tier = ps.tier;
            let pushed: usize = self
                .swarms
                .values()
                .map(|sw| {
                    if sw.is_seed {
                        sw.seed.peer_stream_count(peer)
                    } else {
                        sw.relay.peer_stream_count(peer)
                    }
                })
                .sum();
            let parent_streams: usize = self
                .swarms
                .values()
                .map(|sw| sw.parent_streams_of(peer))
                .sum();
            let useful = useful_map.get(&peer).copied().unwrap_or(0);
            let w = compute_qos_weight(
                seeds_any,
                pushed,
                total_seed_streams,
                parent_streams,
                useful,
                max_useful,
                tier,
            );
            cx.set_weight(peer, w);
        }
    }

    /// Immediately attempts to graft any unparented stream in `sk`.
    fn graft_unparented(&mut self, sk: SwarmKey, now: Time, start_from: Bin) {
        let Some(sw) = self.swarms.get_mut(&sk) else {
            return;
        };
        if sw.is_seed {
            return;
        }
        let sc = sw.stream_count;
        for s_idx in 0..sc {
            let needs = sw
                .subs
                .get(s_idx)
                .is_some_and(|s| s.parent.is_none() && s.pending.is_none());
            if !needs {
                continue;
            }
            let stream = s_idx as Stream;
            if let Some((cand_peer, _)) = sw.pick_candidate(stream, now, None) {
                let from_bin = start_from;
                if let Some(sub) = sw.subs.get_mut(s_idx) {
                    sub.pending = Some(PendingSub {
                        peer: cand_peer,
                        sent_at: now,
                        from_bin,
                    });
                }
                if let Some(ch) = sw.channels.get_mut(&cand_peer) {
                    ch.stream_reqs.insert(stream, from_bin);
                    self.wake.insert(cand_peer);
                }
            }
        }
    }

    /// Settles a swarm: updates first read position, runs event-driven grafting,
    /// and schedules pull repairs / backlog fetches.
    fn settle(&mut self, cx: &mut Cx<'_>, sk: SwarmKey) {
        let now = cx.now();
        let Some(swarm) = cx.swarm(sk) else {
            return;
        };
        let mut v = StoreView::of(swarm);
        let delivery_mode = swarm.options().delivery_mode;

        if let Some(sw) = self.swarms.get_mut(&sk) {
            if let Some((f, _)) = sw.backlog
                && v.backlog.is_none()
                && v.window_start <= f
            {
                let store = swarm.store();
                let is_seed = sw.is_seed;
                let cong_dc = self.budget.congestion() != CongestionLevel::Clear
                    && self.last_uplink.is_some_and(|r| r.datachannel_share > 0.5);
                for (&peer, ch) in sw.channels.iter_mut().filter(|(_, ch)| ch.handshake) {
                    announce_window(&sw.held, &mut ch.haves, store);
                    ch.schedule_have(now, is_seed && !ch.subscribed_from_us.is_empty(), cong_dc);
                    if ch.wants_have_now(now) {
                        self.wake.insert(peer);
                    }
                }
            }
            sw.backlog = v.backlog;
            let floor = v.store_from();
            sw.held.reset_before(floor);
            while let Some(e) = sw.first_seen.first_entry()
                && *e.key() < floor
            {
                e.remove();
            }
            sw.prune_expected_before(floor);

            while let Some((&c, _)) = sw.requests.first_key_value()
                && c < floor
            {
                sw.withdraw_req(c, true, &mut self.wake);
            }
        }

        // Initialize first read position once our first chunk arrives.
        let init_offset = self.swarms.get(&sk).and_then(|sw| {
            (!v.ready)
                .then_some(sw.newest)
                .flatten()
                .map(|n| first_position(delivery_mode, n, v.window))
        });
        if let Some(b) = init_offset {
            cx.set_offset(sk, b);
            if let Some(swarm) = cx.swarm(sk) {
                v = StoreView::of(swarm);
            }
            if delivery_mode == crate::DeliveryMode::LOW_LATENCY
                && let Some(sw) = self.swarms.get_mut(&sk)
                && !v.next.is_none()
            {
                sw.first_gap = Some((v.next, now));
            }
        }

        // Low-latency initial gap safety valve: if the initial read position
        // stays stuck on a pre-join gap while newer chunks are stored, advance.
        let skip_target = self.swarms.get_mut(&sk).and_then(|sw| {
            let (gap, since) = sw.first_gap?;
            if v.next != gap || v.next.is_none() {
                sw.first_gap = None;
                return None;
            }
            if now - since >= FIRST_GAP_WAIT
                && let Some(n) = sw.newest
                && n > gap
            {
                sw.first_gap = None;
                return Some(n);
            }
            None
        });
        if let Some(target) = skip_target {
            cx.skip_to(sk, target);
            if let Some(swarm) = cx.swarm(sk) {
                v = StoreView::of(swarm);
            }
        }

        if let Some(sw) = self.swarms.get(&sk)
            && !sw.is_seed
            && v.ready
        {
            let start = sw.push_start_bin(v.next.max(v.window_start), v.window);
            self.graft_unparented(sk, now, start);
        }

        // Pull scheduling pass (live missing chunks + backlog).
        self.pull_pass(cx, sk, &v);
        self.flush_wake(cx);
    }

    fn pull_pass(&mut self, cx: &mut Cx<'_>, sk: SwarmKey, v: &StoreView) {
        let now = cx.now();
        let Some(sw) = self.swarms.get_mut(&sk) else {
            return;
        };
        if sw.is_seed {
            return;
        }
        let stream_rate = sw.rate.swarm_rate_bps();
        let chunk_size = sw.chunk_size;
        for ch in sw.channels.values_mut() {
            ch.pull.refresh_floor(stream_rate, chunk_size);
        }

        // Before store is ready, pull the newest announced chunk to establish the live edge.
        if !v.ready {
            let mut newest: Option<Bin> = None;
            for ch in sw.channels.values().filter(|c| c.askable()) {
                if let Some(n) = ch.newest
                    && !sw.held.filled_at(n)
                    && !sw.asked.filled_at(n)
                    && newest.is_none_or(|cur| n > cur)
                {
                    newest = Some(n);
                }
            }
            if let Some(target) = newest {
                self.assign_chunk(sk, target, now, false);
            }
            self.probe_unproven(sk, None, now);
            return;
        }

        if v.next.is_none() {
            return;
        }
        // Fast-exit if no proven peer has room and no unproven peer needs a probe.
        let any_proven_room = sw
            .channels
            .values()
            .any(|c| c.askable() && c.pull.has_room(chunk_size, now, true));
        let any_unproven_idle = sw.channels.values().any(|c| {
            c.askable()
                && !c.pull.good
                && c.pull.probe.is_none()
                && (c.pull.cooldown_until.is_nil() || now >= c.pull.cooldown_until)
        });
        if !any_proven_room && !any_unproven_idle {
            return;
        }

        let live_from = v.next.max(v.window_start);

        if any_proven_room {
            // Live repair pass: request oldest missing chunks in small randomized groups.
            let mut cursor = live_from;
            let mut rounds = 0usize;
            while rounds < 16 {
                rounds += 1;
                let Some(sw) = self.swarms.get_mut(&sk) else {
                    return;
                };
                collect_missing_group(
                    sw.union.map(),
                    &sw.held,
                    &sw.asked,
                    &sw.expected_map,
                    cursor,
                    None,
                    &mut sw.pull_scratch,
                );
                if sw.pull_scratch.is_empty() {
                    break;
                }
                let last_bin = sw.pull_scratch.last().copied().unwrap_or(Bin::NONE);
                let mut group = std::mem::take(&mut sw.pull_scratch);
                shuffle_group(cx.rng(), &mut group);
                let mut placed_any = false;
                for &chunk in &group {
                    if self.assign_chunk(sk, chunk, now, false) {
                        placed_any = true;
                    }
                }
                if let Some(sw) = self.swarms.get_mut(&sk) {
                    sw.pull_scratch = group;
                }
                if !placed_any {
                    break;
                }
                cursor = last_bin + 2;
            }

            // Rewind backlog pass (after live chunks).
            if let Some((bf, bt)) = v.backlog {
                let mut bcur = bf;
                let mut b_rounds = 0usize;
                while b_rounds < 8 && bcur < bt {
                    b_rounds += 1;
                    let Some(sw) = self.swarms.get_mut(&sk) else {
                        return;
                    };
                    collect_missing_group(
                        sw.union.map(),
                        &sw.held,
                        &sw.asked,
                        &sw.expected_map,
                        bcur,
                        Some(bt),
                        &mut sw.pull_scratch,
                    );
                    if sw.pull_scratch.is_empty() {
                        break;
                    }
                    let last_bin = sw.pull_scratch.last().copied().unwrap_or(Bin::NONE);
                    let group = std::mem::take(&mut sw.pull_scratch);
                    let mut placed_any = false;
                    for &chunk in &group {
                        if self.assign_chunk(sk, chunk, now, false) {
                            placed_any = true;
                        }
                    }
                    if let Some(sw) = self.swarms.get_mut(&sk) {
                        sw.pull_scratch = group;
                    }
                    if !placed_any {
                        break;
                    }
                    bcur = last_bin + 2;
                }
            }
        }

        if any_unproven_idle {
            let probe_from = v.backlog.map_or(live_from, |(f, _)| f.min(live_from));
            self.probe_unproven(sk, Some(probe_from), now);
        }
    }

    /// Assigns `chunk` to the askable proven peer with earliest predicted
    /// answer completion time.
    fn assign_chunk(&mut self, sk: SwarmKey, chunk: Bin, now: Time, ignore_cooldown: bool) -> bool {
        let Some(sw) = self.swarms.get_mut(&sk) else {
            return false;
        };
        let chunk_size = sw.chunk_size;
        let pick = sw
            .channels
            .iter()
            .filter(|(_, ch)| {
                ch.askable()
                    && ch.pull.has_room(chunk_size, now, ignore_cooldown)
                    && !ch.pull.is_chunk_backed_off(chunk, now)
                    && ch.holds(chunk)
            })
            .min_by_key(|&(&peer, ch)| (ch.pull.expected_answer_delay(chunk_size), peer))
            .map(|(&peer, _)| peer);

        // If nobody was available due to peer cooldown, allow fallback to a cooled-down peer
        // so the sole holder of a chunk never starves.
        let pick = pick.or_else(|| {
            if ignore_cooldown {
                None
            } else {
                sw.channels
                    .iter()
                    .filter(|(_, ch)| {
                        ch.askable()
                            && ch.pull.has_room(chunk_size, now, true)
                            && !ch.pull.is_chunk_backed_off(chunk, now)
                            && ch.holds(chunk)
                    })
                    .min_by_key(|&(&peer, ch)| (ch.pull.expected_answer_delay(chunk_size), peer))
                    .map(|(&peer, _)| peer)
            }
        });

        let Some(peer) = pick else {
            return false;
        };
        let Some(ch) = sw.channels.get_mut(&peer) else {
            return false;
        };
        let timeout = ch.pull.request_timeout(chunk_size);
        ch.pull.in_flight_bytes = ch.pull.in_flight_bytes.saturating_add(chunk_size);
        ch.pull.unsent.push_back(chunk);
        sw.requests.insert(
            chunk,
            OpenReq {
                peer,
                made_at: now,
                sent: false,
                timeout,
            },
        );
        sw.asked.set(chunk);
        self.wake.insert(peer);
        true
    }

    /// Probes each unproven askable peer with at most 1 chunk at a time.
    fn probe_unproven(&mut self, sk: SwarmKey, from: Option<Bin>, now: Time) {
        let Some(sw) = self.swarms.get_mut(&sk) else {
            return;
        };
        let empty = Map::new();
        for (&peer, ch) in &mut sw.channels {
            if ch.pull.good || !ch.askable() || ch.pull.probe.is_some() {
                continue;
            }
            if !ch.pull.cooldown_until.is_nil() && now < ch.pull.cooldown_until {
                continue;
            }
            let c = match from {
                Some(f) => {
                    let cand =
                        first_missing(&ch.have, &sw.held, &sw.asked, &sw.expected_map, f, None);
                    if !cand.is_none() {
                        cand
                    } else {
                        first_missing(&ch.have, &sw.held, &empty, &empty, f, None)
                    }
                }
                None => ch
                    .newest
                    .filter(|&n| !sw.held.filled_at(n))
                    .unwrap_or(Bin::NONE),
            };
            if c.is_none() || ch.pull.is_chunk_backed_off(c, now) {
                continue;
            }
            ch.pull.probe = Some(PullProbe {
                chunk: c,
                made_at: now,
                sent: false,
            });
            self.wake.insert(peer);
        }
    }

    /// Processes overdue expected push chunks (releases to pull when pull is
    /// faster or `DEADLINE_MAX` expires) and applies two-speed parent pruning.
    fn check_deadlines(&mut self, sk: SwarmKey, now: Time) {
        let Some(sw) = self.swarms.get_mut(&sk) else {
            return;
        };
        if sw.is_seed {
            return;
        }
        let mut due: Vec<Bin> = Vec::new();
        while let Some(&(t, chunk)) = sw.expected_by_time.first() {
            if t > now {
                break;
            }
            sw.expected_by_time.pop_first();
            due.push(chunk);
        }

        let mut pruned_streams: Vec<(Stream, PeerKey, bool)> = Vec::new();
        for chunk in due {
            let Some(&exp) = sw.expected.get(&chunk) else {
                continue;
            };
            if exp.released {
                continue;
            }
            let hard_deadline = exp.announced_at + DEADLINE_MAX;
            let force_release = now >= hard_deadline;
            let pull_faster = !force_release
                && sw
                    .fastest_pull_delay(chunk, exp.parent, now)
                    .is_some_and(|d| now + d < hard_deadline);
            let parent_already_missing = sw
                .subs
                .get(usize::from(exp.stream))
                .and_then(|s| s.parent)
                .is_some_and(|p| p.peer == exp.parent && p.silent_misses > 0);

            if !force_release && !pull_faster && !parent_already_missing {
                let next_at = (now + RELEASE_RECHECK).min(hard_deadline);
                sw.reschedule_expected(chunk, next_at);
                continue;
            }

            // Release chunk to pull and charge miss to parent.
            sw.release_expected(chunk);
            if let Some(ch) = sw.channels.get_mut(&exp.parent) {
                ch.queue_cancel(chunk);
                ch.pull.backoff_chunk(chunk, now + CHUNK_BACKOFF);
                self.wake.insert(exp.parent);
            }
            if let Some(sub) = sw.subs.get_mut(usize::from(exp.stream))
                && let Some(p) = &mut sub.parent
                && p.peer == exp.parent
            {
                p.on_miss(chunk);
                if let Some(zero_del) = p.should_prune(now) {
                    pruned_streams.push((exp.stream, exp.parent, zero_del));
                }
            }
            self.dirty.insert(sk);
        }

        // Also check silence pruning for parents that had 0 chunks arrive recently.
        for (s_idx, sub) in sw.subs.iter().enumerate() {
            if let Some(p) = sub.parent
                && let Some(zero_del) = p.should_prune(now)
                && !pruned_streams
                    .iter()
                    .any(|&(s, peer, _)| s == s_idx as Stream && peer == p.peer)
            {
                pruned_streams.push((s_idx as Stream, p.peer, zero_del));
            }
        }

        for (stream, parent_peer, zero_del) in pruned_streams {
            self.prune_parent(sk, stream, parent_peer, zero_del, now);
        }
    }

    fn prune_parent(
        &mut self,
        sk: SwarmKey,
        stream: Stream,
        parent_peer: PeerKey,
        zero_delivery: bool,
        now: Time,
    ) {
        let has_delivering_stream = self.swarms.get(&sk).is_some_and(|sw| {
            sw.subs.iter().any(|s| {
                s.parent
                    .is_some_and(|p| p.peer == parent_peer && p.delivered > 0)
            })
        });
        if zero_delivery
            && !has_delivering_stream
            && let Some(ps) = self.peers.get_mut(&parent_peer)
        {
            ps.reputation.add_timeout_liar_strike(now);
        }
        let Some(sw) = self.swarms.get_mut(&sk) else {
            return;
        };
        let idx = usize::from(stream);
        if let Some(sub) = sw.subs.get_mut(idx) {
            if sub.parent.is_none_or(|p| p.peer != parent_peer) {
                return;
            }
            sub.bank_parent_report();
            if let Some(p) = sub.parent.take()
                && let Some(ch) = sw.channels.get_mut(&parent_peer)
                && let Some(cand) = ch.cands.get_mut(idx)
            {
                if !zero_delivery {
                    cand.note_served_well(now - p.open_at);
                }
                cand.backoff_prune(now, zero_delivery);
            }
            sub.better_streak = None;
        }
        if let Some(ch) = sw.channels.get_mut(&parent_peer) {
            ch.stream_cancels.insert(stream);
            self.wake.insert(parent_peer);
        }
        sw.release_stream_expected(stream, parent_peer, now, true, &mut self.wake);
        // Trigger brief prompt pace review so we pick the best replacement cleanly.
        sw.pace_review_until = now + PACE_REVIEW_SPAN;
        self.dirty.insert(sk);
    }

    /// Periodic parent check: open timeouts, make-before-break switches, and
    /// `HAVE_PACE` optimization.
    fn parent_check(&mut self, sk: SwarmKey, now: Time, start_from: Bin) {
        let Some(sw) = self.swarms.get_mut(&sk) else {
            return;
        };
        if !sw.last_parent_check.is_nil() && now - sw.last_parent_check < PARENT_CHECK_INTERVAL {
            return;
        }
        sw.last_parent_check = now;

        // Seed pace policy: prompt from holders we push to (keeps TCP ACKs prompt),
        // lazy from everyone else.
        if sw.is_seed {
            for (&peer, ch) in &mut sw.channels {
                if !ch.handshake {
                    continue;
                }
                let want = if !ch.subscribed_from_us.is_empty() {
                    HavePace::Prompt
                } else {
                    HavePace::Lazy
                };
                if want != ch.our_pace {
                    ch.our_pace = want;
                    ch.send_pace = Some(want);
                    self.wake.insert(peer);
                }
            }
            return;
        }

        let sc = sw.stream_count;
        // 1. Time out unanswered STREAM_REQUESTs.
        let mut timed_out: Vec<(Stream, PeerKey, bool)> = Vec::new();
        for (s_idx, sub) in sw.subs.iter_mut().enumerate() {
            if let Some(pend) = sub.pending
                && now - pend.sent_at >= OPEN_TIMEOUT
            {
                timed_out.push((s_idx as Stream, pend.peer, sub.parent.is_some()));
                sub.pending = None;
            }
        }
        for (stream, peer, has_parent) in timed_out {
            if let Some(ch) = sw.channels.get_mut(&peer) {
                ch.stream_cancels.insert(stream);
                if let Some(c) = ch.cands.get_mut(usize::from(stream)) {
                    c.backoff_decline(now, has_parent);
                }
                self.wake.insert(peer);
            }
            self.dirty.insert(sk);
        }

        // 2. Make-before-break parent switching evaluation.
        let mut switches: Vec<(Stream, PeerKey)> = Vec::new();
        for s_idx in 0..sc {
            let Some(sub) = sw.subs.get(s_idx) else {
                continue;
            };
            if sub.pending.is_some() {
                continue;
            }
            let Some(parent) = sub.parent else {
                continue;
            };
            if !can_switch_from(&parent, now) {
                continue;
            }
            let stream = s_idx as Stream;
            let parent_lag = sw
                .channels
                .get(&parent.peer)
                .and_then(|c| c.cands.get(s_idx))
                .and_then(|c| c.lag_ewma_ms)
                .unwrap_or_else(|| parent.delay.mean_ms())
                .min(parent.delay.mean_ms());
            let cost = sw.rate.stream_cost_bps(sc, sw.chunk_size);
            let switch_margin = if sw.relay.total_subs() >= push::hub_relay_min_subs(sc)
                || (cost * sc as f64 >= 500_000.0 && sw.relay.total_subs() >= 8)
            {
                push::HUB_SWITCH_MARGIN_MS
            } else {
                push::LEAF_SWITCH_MARGIN_MS
            };
            if let Some((cand_peer, cand_score)) = sw.pick_candidate(stream, now, Some(parent.peer))
                && beats_parent(cand_score, parent_lag, switch_margin)
            {
                switches.push((stream, cand_peer));
            } else if let Some(sub_mut) = sw.subs.get_mut(s_idx) {
                sub_mut.better_streak = None;
            }
        }
        for (stream, cand_peer) in switches {
            let idx = usize::from(stream);
            let trigger = sw
                .subs
                .get_mut(idx)
                .is_some_and(|s| record_better_streak(&mut s.better_streak, cand_peer));
            if trigger {
                if let Some(sub) = sw.subs.get_mut(idx) {
                    sub.pending = Some(PendingSub {
                        peer: cand_peer,
                        sent_at: now,
                        from_bin: start_from,
                    });
                    sub.better_streak = None;
                }
                if let Some(ch) = sw.channels.get_mut(&cand_peer) {
                    ch.stream_reqs.insert(stream, start_from);
                    self.wake.insert(cand_peer);
                }
            }
        }

        // 3. HAVE_PACE control: Prompt for unparented discovery, pace review,
        //    active parents, pushed children, and near-parent contenders; Lazy else.
        if now >= sw.next_pace_review {
            sw.pace_review_until = now + PACE_REVIEW_SPAN;
            sw.next_pace_review = now + PACE_REVIEW_INTERVAL;
        }
        let any_unparented = sw.subs.iter().any(|s| s.parent.is_none());
        let all_prompt = any_unparented || now < sw.pace_review_until;

        let mut prompt_peers: BTreeSet<PeerKey> = BTreeSet::new();
        if !all_prompt {
            for (s_idx, sub) in sw.subs.iter().enumerate() {
                if let Some(p) = sub.parent {
                    prompt_peers.insert(p.peer);
                    let ref_lag = p.delay.mean_ms() + PACE_CONTENDER_MARGIN_MS;
                    for (&peer, ch) in &sw.channels {
                        if ch
                            .cands
                            .get(s_idx)
                            .and_then(|c| c.lag_ewma_ms)
                            .is_some_and(|l| l <= ref_lag)
                        {
                            prompt_peers.insert(peer);
                        }
                    }
                }
                if let Some(pend) = sub.pending {
                    prompt_peers.insert(pend.peer);
                }
            }
        }
        for (&peer, ch) in &mut sw.channels {
            if !ch.handshake {
                continue;
            }
            let want = if all_prompt || prompt_peers.contains(&peer) {
                HavePace::Prompt
            } else {
                HavePace::Lazy
            };
            if want != ch.our_pace {
                ch.our_pace = want;
                ch.send_pace = Some(want);
                self.wake.insert(peer);
            }
        }
    }

    /// Reconciles node-wide uplink budget across all swarms (seed slot caps +
    /// relay priority shedding).
    fn reconcile_budget(&mut self, cx: &Cx<'_>) {
        let now = cx.now();
        let Some(reading) = self.last_uplink else {
            return;
        };

        let mut total_committed = 0.0f64;
        let mut copies = 0.0f64;
        let mut unmet = false;
        let mut min_step = f64::INFINITY;
        for sw in self.swarms.values() {
            let committed = sw.committed_push_bps();
            total_committed += committed;
            let copy_cost = sw.rate.stream_cost_bps(1, sw.chunk_size);
            if copy_cost > 0.0 {
                copies += committed / copy_cost;
            }
            if !sw.unmet_demand_until.is_nil() && now < sw.unmet_demand_until {
                unmet = true;
            }
            let cost = sw.rate.stream_cost_bps(sw.stream_count, sw.chunk_size);
            if cost > 0.0 && cost < min_step {
                min_step = cost;
            }
        }
        if !min_step.is_finite() {
            min_step = 16_000.0;
        }

        let seeds_any = self.swarms.values().any(|s| s.is_seed);
        self.relay_keeping = update_relay_keeping(self.relay_keeping, seeds_any, copies);
        let keeps_children = self.relay_keeping;
        let (push_only_wait, mut combined_wait) = self.push_wait_quantiles(now);
        // On a high-rate seed with many control-only HAVE neighbours,
        // `shared_queue` is diluted by idle neighbours even while the seed's
        // actual push holder(s) build deep queues under pull floods. Feed the
        // push holders' own low-quantile path excess into seed answer pacing.
        if seeds_any && total_committed >= 750_000.0 {
            let mut holder_excesses: Vec<Duration> = Vec::new();
            for sw in self
                .swarms
                .values()
                .filter(|s| s.is_seed && s.channels.len() >= 16)
            {
                let cost = sw.rate.stream_cost_bps(sw.stream_count, sw.chunk_size);
                for (&p, ch) in &sw.channels {
                    if !ch.subscribed_from_us.is_empty()
                        && let Some(link) = cx.peer_link(p)
                        && link.echo_age <= Duration::from_millis(1200)
                    {
                        let assigned = ch.subscribed_from_us.len() as f64 * cost;
                        // Ignore individually stalled slow downlinks so one
                        // slow viewer's downlink queue never poisons the
                        // seed's uplink-queue signal for healthy viewers.
                        if !link.stalled
                            || (assigned > 0.0 && link.delivered_bps >= assigned * 0.65)
                        {
                            holder_excesses.push(link.excess);
                        }
                    }
                }
            }
            if !holder_excesses.is_empty() {
                holder_excesses.sort_unstable();
                if let Some(&hq) = holder_excesses.get(holder_excesses.len() / 3) {
                    combined_wait = Some(combined_wait.map_or(hq, |w| w.max(hq)));
                }
            }
        }
        self.budget.tick(
            now,
            &reading,
            total_committed,
            unmet,
            min_step,
            self.peers.len(),
            cx.utilization_margin(),
            seeds_any,
            keeps_children,
            push_only_wait,
            combined_wait,
        );

        let total_budget = self.budget.push_budget_bps();
        let cong = self.budget.congestion();

        // Allocate node budget across swarms: seeded swarms reserve 1 copy first,
        // then remaining budget splits proportionally across active swarms.
        let swarm_keys: Vec<SwarmKey> = self.swarms.keys().copied().collect();
        let mut seed_min_total = 0.0f64;
        let mut total_weight = 0.0f64;
        for &sk in &swarm_keys {
            if let Some(sw) = self.swarms.get(&sk) {
                let copy_bps =
                    sw.rate.swarm_rate_bps() * push::push_overhead_for_chunk(sw.chunk_size);
                if sw.is_seed {
                    seed_min_total += copy_bps;
                }
                total_weight += copy_bps.max(16_000.0);
            }
        }
        let leftover = (total_budget - seed_min_total).max(0.0);

        for sk in swarm_keys {
            let (is_seed, sc, cost, copy_bps) = match self.swarms.get(&sk) {
                Some(sw) => (
                    sw.is_seed,
                    sw.stream_count,
                    sw.rate.stream_cost_bps(sw.stream_count, sw.chunk_size),
                    sw.rate.swarm_rate_bps() * push::push_overhead_for_chunk(sw.chunk_size),
                ),
                None => continue,
            };
            let share = copy_bps.max(16_000.0) / total_weight.max(1.0);
            let swarm_budget = if is_seed {
                copy_bps + leftover * share
            } else {
                leftover * share
            };

            if is_seed {
                let slots = if copy_bps > 0.0 {
                    let whole_copies = (swarm_budget / copy_bps).floor().max(1.0) as usize;
                    whole_copies.saturating_mul(sc)
                } else {
                    sc
                };
                let peers_ref = &self.peers;
                let Some(sw) = self.swarms.get_mut(&sk) else {
                    continue;
                };
                let hs_map: BTreeSet<PeerKey> = sw
                    .channels
                    .iter()
                    .filter(|(_, c)| c.handshake)
                    .map(|(&p, _)| p)
                    .collect();
                let actions = sw.seed.reconcile(
                    now,
                    slots,
                    cost,
                    cong,
                    reading.shared_queue,
                    |p| peers_ref.get(&p).map_or(PeerTier::Newcomer, |ps| ps.tier),
                    |p| cx.peer_link(p),
                    |p| hs_map.contains(&p),
                );
                for (peer, stream) in actions.close {
                    if let Some(ch) = sw.channels.get_mut(&peer) {
                        ch.subscribed_from_us.remove(&stream);
                        ch.stream_closes.insert(stream);
                        self.wake.insert(peer);
                    }
                    if let Some(ps) = self.peers.get_mut(&peer) {
                        ps.clear_stream_pushes(sk, stream, sc);
                    }
                }
                for peer in actions.ask_reports {
                    if let Some(ch) = sw.channels.get_mut(&peer) {
                        ch.send_announce_ask = true;
                        self.wake.insert(peer);
                    }
                }
            } else {
                // Relay reconciliation & priority shedding.
                let peers_ref = &self.peers;
                let Some(sw) = self.swarms.get_mut(&sk) else {
                    continue;
                };
                sw.relay.tick(now);
                let committed = sw.committed_push_bps();
                let (line, stall_hold) = if keeps_children {
                    (swarm_budget * (1.0 + RELAY_SHED_SLACK), STALL_EVICT)
                } else {
                    (swarm_budget, Duration::ZERO)
                };
                let excess = (committed - line).max(0.0);
                // Multi-copy hub relays periodically ask their peers for ANNOUNCE
                // reports so they can prioritize proven high-fanout forwarders.
                if sw.relay.should_ask_reports(now, sc) {
                    const MAX_RELAY_ASK: usize = 256;
                    let keys: Vec<PeerKey> = sw
                        .channels
                        .iter()
                        .filter(|(_, ch)| ch.handshake)
                        .map(|(&p, _)| p)
                        .collect();
                    let n = keys.len();
                    if n > 0 {
                        let start = sw
                            .report_ask_cursor
                            .and_then(|cur| keys.iter().position(|&p| p > cur))
                            .unwrap_or(0);
                        let take = n.min(MAX_RELAY_ASK);
                        let mut last_asked = None;
                        for offset in 0..take {
                            let Some(&p) = keys.get((start + offset) % n) else {
                                continue;
                            };
                            if let Some(ch) = sw.channels.get_mut(&p) {
                                ch.send_announce_ask = true;
                                self.wake.insert(p);
                                last_asked = Some(p);
                            }
                        }
                        sw.report_ask_cursor = last_asked;
                    }
                }
                let closed = sw.relay.shed(
                    now,
                    excess,
                    cost,
                    stall_hold,
                    |p| peers_ref.get(&p).map_or(PeerTier::Newcomer, |ps| ps.tier),
                    |p| cx.peer_link(p),
                );
                for (peer, stream) in closed {
                    if let Some(ch) = sw.channels.get_mut(&peer) {
                        ch.subscribed_from_us.remove(&stream);
                        ch.stream_closes.insert(stream);
                        self.wake.insert(peer);
                    }
                    if let Some(ps) = self.peers.get_mut(&peer) {
                        ps.clear_stream_pushes(sk, stream, sc);
                    }
                }
            }
        }
    }

    /// Writes control payload for `(peer, sk)` into `w`.
    #[allow(clippy::too_many_arguments)]
    fn write_channel_control(
        peer: PeerKey,
        sk: SwarmKey,
        sw: &mut SwarmState,
        ps: &PeerState,
        pong: Option<u64>,
        swarm: &Swarm,
        w: &mut ControlWriter<'_>,
        cx_ids: &BTreeMap<PeerKey, Vec<u8>>,
        push_read_on: bool,
        now: Time,
    ) -> Result<(), codec::Error> {
        let Some(ch) = sw.channels.get_mut(&peer) else {
            return Ok(());
        };
        if ch.send_handshake {
            let h = swarm.handshake_options();
            w.write(&Message::Handshake(h.handshake()))?;
            ch.send_handshake = false;
        }
        if ch.send_restart {
            w.write(&Message::Restart)?;
            ch.send_restart = false;
        }
        while let Some(&stream) = ch.stream_opens.keys().next() {
            let bin = ch.stream_opens.get(&stream).copied().unwrap_or(Bin::NONE);
            w.write(&Message::StreamOpen(StreamOpen { stream, bin }))?;
            ch.stream_opens.remove(&stream);
        }
        while let Some(&stream) = ch.stream_closes.first() {
            w.write(&Message::StreamClose(StreamClose { stream }))?;
            ch.stream_closes.remove(&stream);
        }
        while let Some(&stream) = ch.stream_reqs.keys().next() {
            let bin = ch.stream_reqs.get(&stream).copied().unwrap_or(Bin::NONE);
            w.write(&Message::StreamRequest(StreamRequest { stream, bin }))?;
            ch.stream_reqs.remove(&stream);
        }
        while let Some(&stream) = ch.stream_cancels.first() {
            w.write(&Message::StreamCancel(StreamCancel { stream }))?;
            ch.stream_cancels.remove(&stream);
        }
        while let Some(&bin) = ch.cancels.front() {
            w.write(&Message::Cancel(Cancel { bin }))?;
            ch.cancels.pop_front();
        }
        if let Some(pace) = ch.send_pace {
            w.write(&Message::HavePace(pace))?;
            ch.send_pace = None;
        }
        if push_read_on
            && ps.is_dc
            && let Some(pr) = ch.push_reads.read.message(true)
        {
            w.write(&Message::PushRead(pr))?;
            ch.push_reads.read.wrote();
        }
        if ch.send_announce_ask {
            w.write(&Message::Announce(Announce::ASK))?;
            ch.send_announce_ask = false;
        }
        if ch.send_announce_report {
            // Emit the snapshotted 1 s report batch (filtering out `peer` itself)
            // so multiple requesters (seed + relays) all receive complete reports.
            let mut entries_buf: Vec<AnnounceEntry<'_>> = Vec::new();
            for &(stream, rep) in &sw.report_entries {
                if rep.peer == peer {
                    continue;
                }
                if entries_buf.len() >= MAX_ANNOUNCE_ENTRIES {
                    break;
                }
                if let Some(id) = cx_ids.get(&rep.peer) {
                    let om =
                        (rep.misses > 0 && !rep.oldest_miss.is_none() && rep.oldest_miss.is_base())
                            .then_some(rep.oldest_miss);
                    let entry = AnnounceEntry {
                        stream,
                        hits: rep.hits,
                        late: rep.late,
                        misses: if om.is_some() { rep.misses } else { 0 },
                        oldest_miss: om,
                        hit_delays: rep.hit_delays,
                        repairs: rep.repair_delays,
                        parent: id.as_slice(),
                    };
                    if entry.is_valid() {
                        entries_buf.push(entry);
                    }
                }
            }
            if (!entries_buf.is_empty() || !sw.report_streams.is_empty())
                && let Some(msg) = Announce::with_streams(&entries_buf, &sw.report_streams)
            {
                w.write(&Message::Announce(msg))?;
            }
            if let Some(ch) = sw.channels.get_mut(&peer) {
                ch.send_announce_report = false;
            }
        }
        let Some(ch) = sw.channels.get_mut(&peer) else {
            return Ok(());
        };
        // Coalesced pull REQUESTs.
        while let Some((req_bin, chunks)) = ch.pull.pop_coalesced_request() {
            if let Err(e) = w.write(&Message::Request(Request {
                bin: req_bin,
                timestamp: now,
            })) {
                for c in chunks.into_iter().rev() {
                    ch.pull.unsent.push_front(c);
                }
                return Err(e);
            }
            for c in chunks {
                if let Some(r) = sw.requests.get_mut(&c)
                    && r.peer == peer
                {
                    r.sent = true;
                }
            }
        }
        if let Some(p) = &mut ch.pull.probe
            && !p.sent
        {
            w.write(&Message::Request(Request {
                bin: p.chunk,
                timestamp: now,
            }))?;
            p.sent = true;
        }
        // Piggyback pending HAVEs onto this frame.
        let win_start = swarm.store().window_start();
        ch.haves.reset_before(win_start);
        let mut wrote_have = false;
        loop {
            let bin = ch.haves.find_filled();
            if bin.is_none() {
                break;
            }
            w.write(&Message::Have(Have { bin }))?;
            ch.haves.reset(bin);
            wrote_have = true;
        }
        if wrote_have {
            ch.last_have_sent = now;
        }
        if ch.haves.is_empty() {
            ch.have_since = Time::NIL;
            ch.have_due_at = Time::NIL;
        }
        if let Some(nonce) = pong {
            w.write(&Message::Pong(Pong { nonce, delay: 0 }))?;
            ch.ping = None;
        }
        let _ = (sk, ps);
        Ok(())
    }
}

impl SwarmController for Controller {
    fn peer_added(&mut self, cx: &mut Cx<'_>, peer: PeerKey) {
        let now = cx.now();
        self.now = now;
        self.peers.insert(peer, PeerState::new(now));
    }

    fn peer_removed(&mut self, _cx: &mut Cx<'_>, peer: PeerKey) {
        self.peers.remove(&peer);
        self.wake.remove(&peer);
    }

    fn swarm_added(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey) {
        let now = cx.now();
        self.now = now;
        let (is_seed, had_epoch, stream_count, chunk_size, initial_held, newest) =
            match cx.swarm(swarm) {
                Some(s) => {
                    let o = s.options();
                    let store = s.store();
                    let mut held = Map::new();
                    let mut newest = None;
                    if store.is_ready() && !store.is_empty() {
                        held = store.bins();
                        held.reset_before(store.window_start());
                        let last = held.find_last_filled();
                        if !last.is_none() {
                            newest = Some(last);
                        }
                    }
                    (
                        o.scheduling_method == SchedulingMethod::SEED,
                        swarm_has_epoch(s),
                        o.stream_count.max(1),
                        o.chunk_size.max(1) as u64,
                        held,
                        newest,
                    )
                }
                None => (false, false, 1, 1024, Map::new(), None),
            };
        let mut sw = SwarmState::new(is_seed, had_epoch, stream_count, chunk_size, now);
        sw.held = initial_held;
        sw.newest = newest;
        self.swarms.insert(swarm, sw);
    }

    fn pushes(&self, _swarm: SwarmKey) -> bool {
        true
    }

    fn wants_loop_meter(&self) -> bool {
        true
    }

    fn swarm_removed(&mut self, _cx: &mut Cx<'_>, swarm: SwarmKey) {
        self.swarms.remove(&swarm);
        self.dirty.remove(&swarm);
        for ps in self.peers.values_mut() {
            ps.swarms.remove(&swarm);
            ps.clear_swarm_pushes(swarm);
            ps.answers.retain(|a| a.swarm != swarm);
        }
    }

    fn channel_opened(&mut self, cx: &mut Cx<'_>, peer: PeerKey, swarm: SwarmKey) {
        let now = cx.now();
        self.now = now;
        let has_epoch = cx.swarm(swarm).is_some_and(swarm_has_epoch);
        if let Some(sw) = self.swarms.get_mut(&swarm) {
            if has_epoch {
                sw.had_epoch = true;
            }
            let mut ch = Chan::new(now, sw.stream_count, sw.chunk_size);
            if !sw.held.is_empty()
                && let Some(s) = cx.swarm(swarm)
            {
                announce_window(&sw.held, &mut ch.haves, s.store());
                ch.schedule_have(now, true, false);
            }
            if let Some(old) = sw.channels.insert(peer, ch)
                && old.askable()
            {
                sw.union.remove_map(&old.have);
            }
            if sw.is_seed {
                sw.seed.add_peer(peer);
            }
        }
        if let Some(p) = self.peers.get_mut(&peer) {
            p.swarms.insert(swarm);
        }
        cx.transmit(peer);
    }

    fn channel_closed(&mut self, cx: &mut Cx<'_>, peer: PeerKey, swarm: SwarmKey) {
        let now = cx.now();
        self.now = now;
        if let Some(sw) = self.swarms.get_mut(&swarm) {
            sw.withdraw_peer_reqs(peer, false, &mut self.wake);
            if sw.is_seed {
                sw.seed.remove_peer(peer);
            } else {
                sw.relay.remove_peer(peer, now);
                let mut lost_streams: Vec<Stream> = Vec::new();
                for (s_idx, sub) in sw.subs.iter_mut().enumerate() {
                    if sub.parent.is_some_and(|p| p.peer == peer) {
                        sub.bank_parent_report();
                        sub.parent = None;
                        sub.better_streak = None;
                        lost_streams.push(s_idx as Stream);
                    }
                    if sub.pending.is_some_and(|p| p.peer == peer) {
                        sub.pending = None;
                    }
                }
                for stream in lost_streams {
                    let chunks: Vec<Bin> = sw
                        .expected
                        .iter()
                        .filter(|(_, e)| e.stream == stream && e.parent == peer)
                        .map(|(&c, _)| c)
                        .collect();
                    for c in chunks {
                        sw.remove_expected(c);
                    }
                }
            }
            if let Some(ch) = sw.channels.remove(&peer)
                && ch.askable()
            {
                sw.union.remove_map(&ch.have);
            }
        }
        if let Some(p) = self.peers.get_mut(&peer) {
            p.swarms.remove(&swarm);
            p.clear_swarm_pushes(swarm);
            p.answers.retain(|a| a.swarm != swarm);
        }
        self.wake.remove(&peer);
        self.settle(cx, swarm);
    }

    fn uplink(&mut self, cx: &mut Cx<'_>, up: Option<&Uplink>) {
        self.now = cx.now();
        if let Some(u) = up {
            self.last_uplink = u.loop_reading();
        }
        self.update_peer_backpressure(cx);
        self.reopen_answers(cx, self.now);
        self.flush_wake(cx);
    }

    fn payload_begins(
        &mut self,
        _cx: &mut Cx<'_>,
        peer: PeerKey,
        _swarm: SwarmKey,
        frame: Option<FrameMark>,
    ) {
        self.sender = Some(peer);
        self.current_frame = frame;
    }

    fn message(
        &mut self,
        cx: &mut Cx<'_>,
        peer: PeerKey,
        sk: SwarmKey,
        msg: Incoming<'_>,
    ) -> Result<Heard, ControlError> {
        let now = cx.now();
        self.now = now;
        let Some(swarm) = cx.swarm(sk) else {
            return Ok(Heard::Taken);
        };
        let store = swarm.store();
        let window = store.window();
        let win_start = store.window_start();
        let streams = swarm.options().stream_count.max(1);
        let opts = swarm.options().clone();
        let stream_ok = |s: Stream| {
            if usize::from(s) < streams {
                Ok(())
            } else {
                Err(ControlError::InvalidStream(s))
            }
        };

        let link_info = cx.peer_link(peer);
        let peer_tier = self.peers.get(&peer).map_or(PeerTier::Newcomer, |p| p.tier);
        let node_committed: f64 = self
            .swarms
            .values()
            .map(SwarmState::committed_push_bps)
            .sum();
        let node_budget = self.budget.push_budget_bps();
        let seed_swarm_budget = self.swarm_push_budget(sk);
        let cong_dc = self.budget.congestion() != CongestionLevel::Clear
            && self.last_uplink.is_some_and(|r| r.datachannel_share > 0.5);

        // Pre-build peer_id -> PeerKey map for non-empty ANNOUNCE reports at seeds
        // and multi-copy hub relays.
        let id_to_peer: Option<BTreeMap<Vec<u8>, PeerKey>> = match &msg {
            Incoming::Announce(a)
                if !a.is_empty()
                    && self.swarms.get(&sk).is_some_and(|s| {
                        s.is_seed
                            || s.relay.total_subs() >= push::hub_relay_min_subs(s.stream_count)
                    }) =>
            {
                let mut m = BTreeMap::new();
                for p in cx.peers() {
                    if let Some(id) = cx.peer_id(p) {
                        m.insert(id.to_vec(), p);
                    }
                }
                Some(m)
            }
            _ => None,
        };

        let Some(sw) = self.swarms.get_mut(&sk) else {
            return Ok(Heard::Taken);
        };
        if !sw.channels.contains_key(&peer) {
            return Ok(Heard::Taken);
        }

        let heard = match msg {
            Incoming::Handshake { live_window } => {
                // If this handshake carried our first signed epoch, immediately
                // resend our handshake (now carrying the epoch) to every channel
                // so peers that ignored our pre-epoch handshake do not wait for RESTART.
                let now_has_epoch = swarm_has_epoch(swarm);
                if !sw.had_epoch && now_has_epoch {
                    sw.had_epoch = true;
                    for (&p, ch) in &mut sw.channels {
                        ch.send_handshake = true;
                        self.wake.insert(p);
                    }
                }
                if let Some(ch) = sw.channels.get_mut(&peer) {
                    if !ch.askable() && !ch.choked {
                        sw.union.add_map(&ch.have);
                    }
                    ch.handshake = true;
                    ch.window = u64::from(live_window);
                    announce_window(&sw.held, &mut ch.haves, store);
                    ch.schedule_have(now, true, false);
                    self.wake.insert(peer);
                }
                self.dirty.insert(sk);
                Heard::Taken
            }
            Incoming::Restart => {
                if let Some(ch) = sw.channels.get_mut(&peer) {
                    ch.send_handshake = true;
                    ch.known = ch.have.clone();
                    if ch.handshake {
                        announce_window(&sw.held, &mut ch.haves, store);
                        ch.schedule_have(now, true, false);
                    }
                    if let Some(p) = &mut ch.pull.probe {
                        p.sent = false;
                    }
                    self.wake.insert(peer);
                }
                sw.withdraw_peer_reqs(peer, false, &mut self.wake);
                self.dirty.insert(sk);
                Heard::Taken
            }
            Incoming::Data(d) => match d.fate {
                DataFate::Stored { new, signed } => {
                    let mut any_valid_push = false;
                    let chunk_size = sw.chunk_size;
                    let (mut c, r) = d.bin.base();
                    while c <= r {
                        let stream = sw.stream_of(c);
                        let s_idx = usize::from(stream);
                        let one_way_ms = signed
                            .filter(|s| !s.is_nil())
                            .map(|s| (now - s).as_millis());
                        if new
                            && let Some(ms) = one_way_ms
                            && let Some(sub) = sw.subs.get_mut(s_idx)
                        {
                            sub.record_own_delay(ms);
                        }
                        // Check if this answers a pull request or probe.
                        let mut was_requested = false;
                        if let Some(req) = sw.requests.get(&c).copied()
                            && req.peer == peer
                        {
                            was_requested = true;
                            sw.requests.remove(&c);
                            sw.asked.reset(c);
                            if let Some(ch) = sw.channels.get_mut(&peer) {
                                ch.pull
                                    .on_answered(chunk_size, now - req.made_at, chunk_size, now);
                            }
                        } else if let Some(ch) = sw.channels.get_mut(&peer)
                            && ch.pull.probe.is_some_and(|p| p.chunk == c)
                        {
                            was_requested = true;
                            let p = ch.pull.probe.take();
                            if let Some(pr) = p {
                                ch.pull
                                    .on_answered(chunk_size, now - pr.made_at, chunk_size, now);
                            }
                        }

                        // Check if this is an expected push hit, late push, or repair.
                        if let Some(exp) = sw.remove_expected(c) {
                            if exp.parent == peer && !was_requested {
                                if let Some(sub) = sw.subs.get_mut(s_idx)
                                    && let Some(p) = &mut sub.parent
                                    && p.peer == peer
                                {
                                    any_valid_push = true;
                                    if exp.released {
                                        p.on_late(now - exp.announced_at, now);
                                    } else {
                                        p.on_hit(now - exp.announced_at, one_way_ms, now);
                                    }
                                }
                            } else if exp.released
                                && let Some(ms) = one_way_ms
                                && let Some(sub) = sw.subs.get_mut(s_idx)
                                && let Some(p) = &mut sub.parent
                                && p.peer == exp.parent
                            {
                                p.on_repair_delay(ms);
                            }
                        } else if !was_requested && !sw.is_seed {
                            // Unrequested DATA from a peer: check whether it is our parent.
                            let is_parent = sw
                                .subs
                                .get(s_idx)
                                .is_some_and(|s| s.parent.is_some_and(|p| p.peer == peer));
                            if is_parent {
                                any_valid_push = true;
                                if let Some(sub) = sw.subs.get_mut(s_idx)
                                    && let Some(p) = &mut sub.parent
                                {
                                    let ann = sw.first_seen.get(&c).copied().unwrap_or(now);
                                    p.on_hit(now - ann, one_way_ms, now);
                                }
                            } else if let Some(ch) = sw.channels.get_mut(&peer) {
                                let throttle = ch
                                    .unsolicited_cancel_at
                                    .get(&stream)
                                    .is_some_and(|&t| now - t < UNSOLICITED_CANCEL_INTERVAL);
                                if !throttle {
                                    ch.unsolicited_cancel_at.insert(stream, now);
                                    ch.stream_cancels.insert(stream);
                                    self.wake.insert(peer);
                                }
                            }
                        }

                        // Record PUSH_READ frame timing when enabled on DataChannel links
                        // and from open parent.
                        let peer_is_dc = self.peers.get(&peer).is_some_and(|p| p.is_dc);
                        if self.push_read_on
                            && peer_is_dc
                            && !was_requested
                            && let Some(fm) = self.current_frame
                            && sw
                                .subs
                                .get(s_idx)
                                .is_some_and(|s| s.parent.is_some_and(|p| p.peer == peer))
                            && let Some(ch) = sw.channels.get_mut(&peer)
                        {
                            let ub = unit_bin(&opts, c);
                            ch.push_reads.read.on_push(ub, fm, now);
                        }

                        // Also mark peer as knowing this chunk and promote peer's pull status
                        // when it sends us valid pushed data.
                        if let Some(ch) = sw.channels.get_mut(&peer) {
                            ch.known.set(c);
                            if new {
                                ch.pull.good = true;
                            }
                        }

                        c += 2;
                    }
                    if let Some(ps) = self.peers.get_mut(&peer) {
                        ps.reputation.note_valid_data(now, new, any_valid_push);
                    }
                    self.dirty.insert(sk);
                    Heard::Taken
                }
                _ if !peer_bin_ok(d.bin, window) => Heard::Refused,
                DataFate::Stale => {
                    let (mut c, r) = d.bin.base();
                    while c <= r {
                        if let Some(req) = sw.requests.get(&c).copied()
                            && req.peer == peer
                        {
                            sw.requests.remove(&c);
                            sw.asked.reset(c);
                            if let Some(ch) = sw.channels.get_mut(&peer) {
                                ch.pull.on_settled(sw.chunk_size);
                            }
                        }
                        if let Some(ch) = sw.channels.get_mut(&peer)
                            && ch.pull.probe.is_some_and(|p| p.chunk == c)
                        {
                            ch.pull.probe = None;
                        }
                        c += 2;
                    }
                    self.dirty.insert(sk);
                    Heard::Taken
                }
                DataFate::Invalid => {
                    if let Some(ps) = self.peers.get_mut(&peer) {
                        ps.reputation.note_invalid_data(now);
                    }
                    let cs = sw.chunk_size;
                    if let Some(ch) = sw.channels.get_mut(&peer) {
                        ch.pull.demote(now, cs);
                    }
                    sw.withdraw_peer_reqs(peer, true, &mut self.wake);
                    // Release any expected chunks from this peer immediately.
                    let streams_to_prune: Vec<Stream> = sw
                        .subs
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| s.parent.is_some_and(|p| p.peer == peer))
                        .map(|(i, _)| i as Stream)
                        .collect();
                    for s in streams_to_prune {
                        self.prune_parent(sk, s, peer, true, now);
                    }
                    self.dirty.insert(sk);
                    Heard::Taken
                }
            },
            Incoming::Have(bin) => {
                if !peer_bin_ok(bin, window) {
                    Heard::Refused
                } else {
                    if let Some(ps) = self.peers.get_mut(&peer) {
                        ps.reputation.note_have(now);
                        // Drop any queued push or pull answer for chunks the peer already holds.
                        ps.cancel_push(sk, bin);
                        let before = ps.answers.len();
                        ps.answers
                            .retain(|a| a.swarm != sk || !bin.contains(a.chunk));
                        let gone = before - ps.answers.len();
                        if gone > 0
                            && let Some(ch) = sw.channels.get_mut(&peer)
                        {
                            ch.queued_answers = ch.queued_answers.saturating_sub(gone);
                        }
                    }
                    if sw.is_seed {
                        sw.seed.note_peer_have(peer, bin);
                    }
                    let has_hs = sw.channels.get(&peer).is_some_and(|c| c.handshake);
                    if has_hs {
                        if let Some(ch) = sw.channels.get_mut(&peer) {
                            ch.take_have(bin, window, &mut sw.union);
                        }
                        // Bound live-edge HAVE walk against huge jumps / malicious far-future HAVEs.
                        let (l, r) = bin.base();
                        let sane_top = sw
                            .newest
                            .map_or(r, |n| Bin(n.0.saturating_add(window.saturating_mul(2))));
                        if r <= sane_top {
                            let floor = r.0.saturating_sub((MAX_LIVE_HAVE_WALK as u64 - 1) * 2);
                            let mut c = l.max(Bin(floor)).max(win_start);
                            while c <= r {
                                let first_at = sw.note_first_seen(c, now);
                                let lag = now - first_at;
                                let already_held = sw.held.filled_at(c);
                                let s = sw.stream_of(c);
                                let s_idx = usize::from(s);
                                if let Some(ch) = sw.channels.get_mut(&peer)
                                    && let Some(cand) = ch.cands.get_mut(s_idx)
                                {
                                    cand.observe_have(c, lag, already_held, now);
                                }
                                // Mark expected if chunk is unheld, unrequested, and its
                                // stream has an open parent covering `c`.
                                if !sw.is_seed
                                    && !already_held
                                    && !sw.asked.filled_at(c)
                                    && !sw.expected.contains_key(&c)
                                    && let Some(sub) = sw.subs.get(s_idx)
                                    && let Some(parent) = sub.parent
                                    && c >= parent.from_bin
                                {
                                    let parent_rtt = sw
                                        .channels
                                        .get(&parent.peer)
                                        .map_or(Duration::from_millis(80), |ch| ch.pull.srtt);
                                    let raw_dl = parent.delay.deadline_with_rtt(parent_rtt);
                                    let eff_dl = if parent.delivered == 0 {
                                        raw_dl.min(
                                            ZERO_DELIVERY_DEADLINE_CAP
                                                .max(parent_rtt + Duration::from_millis(80)),
                                        )
                                    } else {
                                        raw_dl
                                    };
                                    let dl = first_at + eff_dl;
                                    sw.insert_expected(
                                        c,
                                        ExpectedChunk {
                                            stream: s,
                                            parent: parent.peer,
                                            announced_at: first_at,
                                            recheck_at: dl,
                                            released: false,
                                        },
                                    );
                                }
                                c += 2;
                            }
                        }
                        self.dirty.insert(sk);
                    }
                    Heard::Taken
                }
            }
            Incoming::Request(bin) => {
                if !peer_bin_ok(bin, window) {
                    Heard::Refused
                } else {
                    let congested = self.budget.congestion() >= CongestionLevel::Congested;
                    let paced = self.budget.is_answer_paced();
                    if let Some(ch) = sw.channels.get_mut(&peer) {
                        if (!sw.is_seed || !ch.subscribed_from_us.is_empty())
                            && self
                                .peers
                                .get(&peer)
                                .is_some_and(|p| p.tier != PeerTier::Defector)
                        {
                            ch.last_request_in = now;
                        }
                        let is_sub = !ch.subscribed_from_us.is_empty();
                        let win_cap = if sw.is_seed && congested && !is_sub {
                            4
                        } else if sw.is_seed && paced && !is_sub {
                            8
                        } else {
                            ANSWER_WINDOW
                        };
                        if ch.handshake
                            && let Some(ps) = self.peers.get_mut(&peer)
                        {
                            let (mut c, r) = bin.base();
                            let mut any_data = false;
                            while c <= r && ch.queued_answers < win_cap {
                                if store.contains(c) && !store.has_dataless(c) {
                                    any_data = true;
                                    let already_queued =
                                        ps.answers.iter().any(|a| a.swarm == sk && a.chunk == c);
                                    if !already_queued {
                                        ps.answers.push_back(QueuedAnswer {
                                            swarm: sk,
                                            chunk: c,
                                            seq: ps.seq,
                                            queued_at: now,
                                        });
                                        ps.seq += 1;
                                        ch.queued_answers += 1;
                                        self.wake.insert(peer);
                                    }
                                }
                                c += 2;
                            }
                            if !any_data && store.has_dataless(bin) {
                                return Ok(Heard::Refused);
                            }
                        }
                    }
                    Heard::Taken
                }
            }
            Incoming::Cancel(bin) => {
                if !peer_bin_ok(bin, window) {
                    Heard::Refused
                } else {
                    if let Some(ps) = self.peers.get_mut(&peer) {
                        let before = ps.answers.len();
                        ps.answers
                            .retain(|a| a.swarm != sk || !bin.contains(a.chunk));
                        let gone = before - ps.answers.len();
                        if let Some(ch) = sw.channels.get_mut(&peer) {
                            ch.queued_answers = ch.queued_answers.saturating_sub(gone);
                        }
                        ps.cancel_push(sk, bin);
                    }
                    Heard::Taken
                }
            }
            Incoming::Choke => {
                if let Some(ch) = sw.channels.get_mut(&peer) {
                    if ch.askable() {
                        sw.union.remove_map(&ch.have);
                    }
                    ch.choked = true;
                }
                sw.withdraw_peer_reqs(peer, false, &mut self.wake);
                self.dirty.insert(sk);
                Heard::Taken
            }
            Incoming::Unchoke => {
                if let Some(ch) = sw.channels.get_mut(&peer) {
                    if ch.handshake && ch.choked {
                        sw.union.add_map(&ch.have);
                    }
                    ch.choked = false;
                }
                self.dirty.insert(sk);
                Heard::Taken
            }
            Incoming::Ping(nonce) => {
                let seq = self.peers.get(&peer).map_or(0, |p| p.seq);
                if let Some(ch) = sw.channels.get_mut(&peer) {
                    ch.ping = Some((nonce, seq));
                    self.wake.insert(peer);
                }
                Heard::Taken
            }
            Incoming::Pong(_) => Heard::Taken,
            Incoming::StreamRequest { stream, bin } => {
                stream_ok(stream)?;
                if !peer_bin_ok(bin, window) {
                    Heard::Refused
                } else {
                    let has_hs = sw.channels.get(&peer).is_some_and(|c| c.handshake);
                    if !has_hs {
                        if let Some(ch) = sw.channels.get_mut(&peer) {
                            ch.stream_closes.insert(stream);
                            self.wake.insert(peer);
                        }
                    } else {
                        let cost = sw.rate.stream_cost_bps(sw.stream_count, sw.chunk_size);
                        let (accepted, displaced) = if sw.is_seed {
                            let copy_bps = sw.rate.swarm_rate_bps()
                                * push::push_overhead_for_chunk(sw.chunk_size);
                            let slots = if copy_bps > 0.0 {
                                let whole_copies =
                                    (seed_swarm_budget / copy_bps).floor().max(1.0) as usize;
                                whole_copies.saturating_mul(sw.stream_count)
                            } else {
                                sw.stream_count
                            };
                            let (ok, old_peer) = sw.seed.on_request(
                                peer, stream, bin, now, peer_tier, link_info, cost, slots,
                            );
                            (ok, old_peer.map(|p| (p, stream)))
                        } else {
                            let is_upstream = sw.subs.get(usize::from(stream)).is_some_and(|s| {
                                s.parent.is_some_and(|p| p.peer == peer)
                                    || s.pending.is_some_and(|p| p.peer == peer)
                            });
                            if is_upstream {
                                (false, None)
                            } else {
                                let sub_ref = sw.subs.get(usize::from(stream));
                                let has_healthy_parent = sub_ref
                                    .and_then(|s| s.parent)
                                    .is_some_and(|p| p.delivered > 0 && p.silent_misses == 0);
                                let has_stream_data = sub_ref
                                    .is_some_and(|s| s.parent.is_some() || s.newest_held.is_some());
                                let fulfill_ok = sw.push_fulfill_ewma >= RELAY_ADMIT_FULFILL_MIN;
                                let projected_bps =
                                    (sw.relay.peer_stream_count(peer) + 1) as f64 * cost;
                                let live_high_rate = link_info.is_some_and(|l| {
                                    l.echo_age < Duration::from_millis(1200)
                                        && projected_bps > 0.0
                                        && l.delivered_bps >= projected_bps * 0.65
                                        && l.delivered_bps >= 500_000.0
                                });
                                let peer_stalled =
                                    link_info.is_some_and(|l| l.stalled) && !live_high_rate;
                                let peers_ref = &self.peers;
                                sw.relay.on_request(
                                    peer,
                                    stream,
                                    bin,
                                    now,
                                    peer_tier,
                                    peer_stalled,
                                    has_healthy_parent,
                                    has_stream_data,
                                    fulfill_ok,
                                    sw.stream_count,
                                    node_committed,
                                    node_budget,
                                    cost,
                                    |p| peers_ref.get(&p).map_or(PeerTier::Newcomer, |ps| ps.tier),
                                )
                            }
                        };

                        if accepted {
                            // Start pushing from strictly future chunks past `sw.newest`
                            // so a new parent never overlaps with historical pull catch-up.
                            let open_bin = match sw.newest {
                                Some(newest) => bin.max(win_start).max(newest + 2),
                                None => bin.max(win_start),
                            };
                            if let Some(ch) = sw.channels.get_mut(&peer) {
                                ch.subscribed_from_us.insert(stream);
                                ch.stream_opens.insert(stream, open_bin);
                                ch.stream_closes.remove(&stream);
                                self.wake.insert(peer);
                            }
                            if let Some((old_peer, old_stream)) = displaced {
                                if let Some(och) = sw.channels.get_mut(&old_peer) {
                                    och.subscribed_from_us.remove(&old_stream);
                                    och.stream_opens.remove(&old_stream);
                                    och.stream_closes.insert(old_stream);
                                    self.wake.insert(old_peer);
                                }
                                if let Some(ops) = self.peers.get_mut(&old_peer) {
                                    ops.clear_stream_pushes(sk, old_stream, sw.stream_count);
                                }
                            }
                        } else {
                            if peer_tier != PeerTier::Defector {
                                sw.unmet_demand_until = now + Duration::from_secs(6);
                            }
                            if let Some(ch) = sw.channels.get_mut(&peer) {
                                ch.stream_closes.insert(stream);
                                self.wake.insert(peer);
                            }
                        }
                    }
                    Heard::Taken
                }
            }
            Incoming::StreamCancel(stream) => {
                stream_ok(stream)?;
                if sw.is_seed {
                    sw.seed.note_stream_cancel(peer, stream);
                } else {
                    sw.relay.remove_sub(peer, stream, now);
                }
                if let Some(ch) = sw.channels.get_mut(&peer) {
                    ch.subscribed_from_us.remove(&stream);
                    ch.stream_opens.remove(&stream);
                }
                if let Some(ps) = self.peers.get_mut(&peer) {
                    ps.clear_stream_pushes(sk, stream, sw.stream_count);
                }
                Heard::Taken
            }
            Incoming::StreamOpen { stream, bin } => {
                stream_ok(stream)?;
                if !peer_bin_ok(bin, window) {
                    Heard::Refused
                } else {
                    let s_idx = usize::from(stream);
                    let valid = sw
                        .subs
                        .get(s_idx)
                        .and_then(|s| s.pending)
                        .filter(|p| p.peer == peer)
                        .is_some_and(|p| {
                            bin.0 <= p.from_bin.0.saturating_add(window.saturating_mul(2))
                        });
                    if !valid {
                        if let Some(ch) = sw.channels.get_mut(&peer) {
                            ch.stream_cancels.insert(stream);
                            self.wake.insert(peer);
                        }
                        Heard::Stale
                    } else {
                        let peer_rtt_ms = sw
                            .channels
                            .get(&peer)
                            .map_or(80.0, |c| c.pull.srtt.as_secs_f64() * 1000.0);
                        let cand_lag = sw
                            .channels
                            .get(&peer)
                            .and_then(|c| c.cands.get(s_idx))
                            .and_then(|c| c.lag_ewma_ms)
                            .unwrap_or(0.0);
                        let init_lag = (cand_lag + peer_rtt_ms + 50.0)
                            .max(DEADLINE_INITIAL.as_secs_f64() * 1000.0);
                        let old_parent = sw.subs.get_mut(s_idx).and_then(|sub| {
                            sub.pending = None;
                            sub.better_streak = None;
                            sub.bank_parent_report();
                            let prev = sub.parent.take();
                            sub.parent = Some(ParentState::new(peer, bin, init_lag, now));
                            prev
                        });
                        if let Some(ch) = sw.channels.get_mut(&peer) {
                            if let Some(c) = ch.cands.get_mut(s_idx) {
                                c.note_opened();
                            }
                            // Break simultaneous cross-request 2-cycles immediately: if
                            // we had also admitted `peer` as a downstream child on this
                            // stream, close that reverse edge now.
                            if ch.subscribed_from_us.remove(&stream) {
                                sw.relay.remove_sub(peer, stream, now);
                                ch.stream_opens.remove(&stream);
                                ch.stream_closes.insert(stream);
                                self.wake.insert(peer);
                                if let Some(ps) = self.peers.get_mut(&peer) {
                                    ps.clear_stream_pushes(sk, stream, sw.stream_count);
                                }
                            }
                        }
                        if let Some(old) = old_parent
                            && old.peer != peer
                            && let Some(och) = sw.channels.get_mut(&old.peer)
                        {
                            och.stream_cancels.insert(stream);
                            self.wake.insert(old.peer);
                        }
                        self.dirty.insert(sk);
                        Heard::Taken
                    }
                }
            }
            Incoming::StreamClose(stream) => {
                stream_ok(stream)?;
                let s_idx = usize::from(stream);
                let mut lost_or_declined = false;
                let mut still_has_parent = false;
                if let Some(sub) = sw.subs.get_mut(s_idx) {
                    if sub.pending.is_some_and(|p| p.peer == peer) {
                        sub.pending = None;
                        lost_or_declined = true;
                    }
                    if sub.parent.is_some_and(|p| p.peer == peer) {
                        sub.bank_parent_report();
                        sub.parent = None;
                        sub.better_streak = None;
                        lost_or_declined = true;
                    }
                    still_has_parent = sub.parent.is_some();
                }
                if lost_or_declined {
                    if let Some(ch) = sw.channels.get_mut(&peer)
                        && let Some(c) = ch.cands.get_mut(s_idx)
                    {
                        c.backoff_decline(now, still_has_parent);
                    }
                    sw.release_stream_expected(stream, peer, now, false, &mut self.wake);
                    // Immediate failover to the next-best candidate on the same frame.
                    let start = sw.push_start_bin(win_start, window);
                    self.graft_unparented(sk, now, start);
                    self.dirty.insert(sk);
                }
                Heard::Taken
            }
            Incoming::Announce(a) => {
                if a.is_ask() {
                    if let Some(ch) = sw.channels.get_mut(&peer) {
                        ch.report_lease_until = now + REPORT_LEASE;
                    }
                } else if let Some(map) = id_to_peer.as_ref() {
                    if sw.is_seed {
                        sw.seed.on_announce(peer, &a, now, peer_tier, map);
                    } else {
                        sw.relay.on_announce(peer, &a, now, peer_tier, map);
                    }
                }
                Heard::Taken
            }
            Incoming::HavePace(pace) => {
                if let Some(ch) = sw.channels.get_mut(&peer) {
                    ch.peer_pace = pace;
                    let immediate = sw.is_seed && !ch.subscribed_from_us.is_empty();
                    ch.schedule_have(now, immediate, cong_dc);
                }
                Heard::Taken
            }
            Incoming::PushRead(pr) => {
                let Some(ch) = sw.channels.get_mut(&peer) else {
                    return Ok(Heard::Refused);
                };
                if !ch.ever_pushed && ch.subscribed_from_us.is_empty() {
                    Heard::Refused
                } else {
                    if self.push_read_on
                        && let Some(units) = ch.push_reads.pushed.take(&pr, now)
                    {
                        cx.push_read(PushReadReport {
                            peer,
                            swarm: sk,
                            at: now,
                            units,
                        });
                    }
                    Heard::Taken
                }
            }
        };
        let _ = opts;
        self.flush_wake(cx);
        Ok(heard)
    }

    fn frame_end(&mut self, cx: &mut Cx<'_>, _peer: PeerKey, _whole: bool) {
        self.sender = None;
        self.current_frame = None;
        while let Some(sk) = self.dirty.pop_first() {
            self.settle(cx, sk);
        }
    }

    fn stored(&mut self, cx: &mut Cx<'_>, sk: SwarmKey, ev: StoreEvent) {
        let now = cx.now();
        self.now = now;
        let Some(sw) = self.swarms.get_mut(&sk) else {
            return;
        };
        match ev {
            StoreEvent::Reset => {
                sw.reset(now);
                for &peer in sw.channels.keys() {
                    self.wake.insert(peer);
                    if let Some(ps) = self.peers.get_mut(&peer) {
                        ps.clear_swarm_pushes(sk);
                        ps.answers.retain(|a| a.swarm != sk);
                    }
                }
            }
            StoreEvent::Stored(bin) => {
                let Some(swarm) = cx.swarm(sk) else {
                    return;
                };
                let v = StoreView::of(swarm);
                let store = swarm.store();
                let signed = swarm.verifier().signed_at(bin);
                let held: u64 = sw
                    .held
                    .iterate_filled_at(bin)
                    .map(|b| b.base_length())
                    .sum();
                sw.held.set(bin);
                sw.held.reset_before(v.store_from());
                let top = bin.base_right();
                if sw.newest.is_none_or(|n| top > n) {
                    sw.newest = Some(top);
                }
                // Count stored chunks (data-less included) in source-clock rate
                // only when within the live window (not backlog rewinds), and
                // a duplicate's not again.
                if top >= v.window_start {
                    let fresh = bin.base_length().saturating_sub(held);
                    sw.rate.observe(fresh, sw.chunk_size, signed, now);
                }

                // Update per-stream newest_held and push new live chunks to subscribers.
                let (mut c, r) = bin.base();
                while c <= r {
                    let s = sw.stream_of(c);
                    let s_idx = usize::from(s);
                    if c >= v.window_start {
                        if let Some(sub) = sw.subs.get_mut(s_idx)
                            && sub.newest_held.is_none_or(|n| c > n)
                        {
                            sub.newest_held = Some(c);
                        }
                        // Enqueue push to every peer subscribed to `s` that doesn't hold `c`.
                        if !store.has_dataless(c) {
                            for (&sub_peer, ch) in &sw.channels {
                                if ch.handshake
                                    && ch.subscribed_from_us.contains(&s)
                                    && !ch.have.filled_at(c)
                                    && !ch.known.filled_at(c)
                                    && let Some(ps) = self.peers.get_mut(&sub_peer)
                                    && ps.enqueue_push(sk, c, now)
                                    && !ps.backpressured
                                {
                                    self.wake.insert(sub_peer);
                                }
                            }
                        }
                    }
                    // Withdraw open pull requests belonging to OTHER peers (leave
                    // `self.sender`'s request and `expected` entry for `Incoming::Data`
                    // so it records `on_answered` / `on_hit` without sending a bogus CANCEL).
                    let from_sender = |p: PeerKey| self.sender == Some(p);
                    if sw.requests.get(&c).is_some_and(|r| !from_sender(r.peer)) {
                        sw.withdraw_req(c, true, &mut self.wake);
                    }
                    if sw.expected.get(&c).is_some_and(|e| !from_sender(e.parent)) {
                        sw.remove_expected(c);
                    }
                    c += 2;
                }

                // Schedule HAVEs for live chunks, skipping peers that already announced
                // `bin` unless they are an open parent or due for a liveness HAVE.
                if top >= v.window_start {
                    let is_seed = sw.is_seed;
                    let cong_dc = self.budget.congestion() != CongestionLevel::Clear
                        && self.last_uplink.is_some_and(|r| r.datachannel_share > 0.5);
                    let open_parents: Vec<PeerKey> = if is_seed {
                        Vec::new()
                    } else {
                        sw.subs
                            .iter()
                            .filter_map(|s| s.parent.map(|p| p.peer))
                            .collect()
                    };
                    for (&peer, ch) in sw.channels.iter_mut().filter(|(_, ch)| ch.handshake) {
                        let peer_already_has = ch.have.filled_at(bin);
                        let keepalive_due = ch.last_have_sent.is_nil()
                            || now - ch.last_have_sent >= HAVE_KEEPALIVE_INTERVAL;
                        let is_sender = self.sender == Some(peer);
                        let is_open_parent = open_parents.contains(&peer);
                        if peer_already_has && !keepalive_due && !is_sender && !is_open_parent {
                            continue;
                        }
                        set_data_parts(&mut ch.haves, store, bin);
                        ch.haves.reset_before(v.window_start);
                        if is_seed && !ch.subscribed_from_us.is_empty() {
                            ch.schedule_seed_holder_have(now, cong_dc);
                        } else if peer_already_has && (is_sender || is_open_parent) {
                            // Coalesce echoed HAVEs back to parents/senders across
                            // a short hold while keeping parent ACKs and link echoes fresh.
                            ch.schedule_have_with_hold(now, false, true, cong_dc);
                        } else {
                            ch.schedule_have(now, false, cong_dc);
                        }
                        if ch.wants_have_now(now) {
                            self.wake.insert(peer);
                        }
                    }
                }
                self.dirty.insert(sk);
            }
        }
        self.flush_wake(cx);
    }

    fn publish_end(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey) {
        self.dirty.remove(&swarm);
        self.settle(cx, swarm);
    }

    fn path_sample(&mut self, _cx: &mut Cx<'_>, peer: PeerKey, sample: &PathSample) {
        for sw in self.swarms.values_mut() {
            if sw.is_seed {
                sw.seed.note_rtt(peer, sample.rtt);
            }
            if let Some(ch) = sw.channels.get_mut(&peer) {
                ch.pull.seed_rtt(sample.rtt);
            }
        }
    }

    fn rewind(&mut self, cx: &mut Cx<'_>, sk: SwarmKey, chunk: Bin) -> Result<(), RewindError> {
        let swarm = cx.swarm(sk).ok_or(RewindError::Unavailable)?;
        let sw = self.swarms.get(&sk).ok_or(RewindError::Unavailable)?;
        let from = if sw.held.filled_at(chunk) || sw.channels.values().any(|ch| ch.holds(chunk)) {
            chunk
        } else {
            swarm.unit_start(chunk)
        };
        let store = swarm.store();
        if store.backlog().is_some_and(|(f, _)| f <= from) {
            return Ok(());
        }
        let tail = store.tail();
        let mut c = from;
        loop {
            c = sw.held.find_empty_after(c);
            if c.is_none() || tail.is_none() || c >= tail {
                break;
            }
            let us = swarm.unit_start(c);
            if !sw
                .channels
                .values()
                .any(|ch| ch.holds(c) || (us <= c && ch.holds(us)))
            {
                return Err(RewindError::Unavailable);
            }
            c += 2;
        }
        cx.open_backlog(sk, from)?;
        self.settle(cx, sk);
        Ok(())
    }

    fn cancel_rewind(&mut self, cx: &mut Cx<'_>, sk: SwarmKey) {
        cx.close_backlog(sk);
        self.settle(cx, sk);
    }

    fn timeout(&mut self, cx: &mut Cx<'_>) {
        let now = cx.now();
        self.now = now;
        let keys: Vec<SwarmKey> = self.swarms.keys().copied().collect();
        for sk in keys {
            self.check_deadlines(sk, now);
            if let Some(sw) = self.swarms.get_mut(&sk) {
                for (&peer, ch) in &mut sw.channels {
                    if !ch.handshake && now >= ch.restart_at {
                        ch.send_restart = true;
                        ch.restart_count = ch.restart_count.saturating_add(1);
                        let step = match ch.restart_count {
                            1 => Duration::from_millis(200),
                            _ => RESTART_INTERVAL,
                        };
                        ch.restart_at = now + step;
                        self.wake.insert(peer);
                    }
                    if ch.wants_have_now(now) {
                        self.wake.insert(peer);
                    }
                }
            }
        }
        // Wake answer-waiting peers if fresh pushes expired or token bucket refilled.
        if !self.fresh_push_waiting(now) {
            for (&peer, ps) in &self.peers {
                if !ps.answers.is_empty()
                    && !ps.backpressured
                    && self.budget.admits_answer(now, ps.tier)
                {
                    self.wake.insert(peer);
                }
            }
        }
        while let Some(sk) = self.dirty.pop_first() {
            self.settle(cx, sk);
        }
        self.flush_wake(cx);
    }

    fn tick(&mut self, cx: &mut Cx<'_>) {
        let now = cx.now();
        self.now = now;
        self.refresh_peer_tiers(cx);
        self.update_peer_backpressure(cx);
        self.reconcile_budget(cx);
        self.refresh_qos_weights(cx);

        let keys: Vec<SwarmKey> = self.swarms.keys().copied().collect();
        for sk in keys {
            let (backlog, start_from) = match cx.swarm(sk) {
                Some(s) => {
                    let st = s.store();
                    let next = st.next().max(st.window_start());
                    let start = self
                        .swarms
                        .get(&sk)
                        .map_or(next, |sw| sw.push_start_bin(next, st.window()));
                    (st.backlog(), start)
                }
                None => continue,
            };

            // 1. Check push deadlines & two-speed pruning.
            self.check_deadlines(sk, now);

            // 2. RESTARTs, pull request/probe timeouts, PUSH_READ ticks, ANNOUNCE reports.
            let mut close_bl = false;
            if let Some(sw) = self.swarms.get_mut(&sk) {
                let cs = sw.chunk_size;
                let mut timed_out_reqs: Vec<(Bin, PeerKey)> = Vec::new();
                for (&c, req) in &sw.requests {
                    if now - req.made_at >= req.timeout {
                        timed_out_reqs.push((c, req.peer));
                    }
                }
                for (c, peer) in timed_out_reqs {
                    if let Some(req) = sw.requests.remove(&c) {
                        sw.asked.reset(c);
                        if let Some(ch) = sw.channels.get_mut(&peer) {
                            if req.sent {
                                ch.queue_cancel(c);
                                self.wake.insert(peer);
                            } else {
                                ch.pull.unsent.retain(|&b| b != c);
                            }
                            ch.pull.on_timeout(cs, c, now, cs);
                        }
                    }
                }

                let send_reports = !sw.is_seed && now - sw.last_report_at >= REPORT_INTERVAL;
                if send_reports {
                    sw.last_report_at = now;
                    let any_lease = sw
                        .channels
                        .values()
                        .any(|ch| !ch.report_lease_until.is_nil() && now < ch.report_lease_until);
                    if any_lease {
                        sw.snapshot_reports();
                    }
                }
                let parent_counts: BTreeMap<PeerKey, usize> = sw
                    .channels
                    .keys()
                    .map(|&p| (p, sw.parent_streams_of(p)))
                    .collect();

                for (&peer, ch) in &mut sw.channels {
                    ch.pull.gc_backoffs(now);
                    if !ch.handshake && now >= ch.restart_at {
                        ch.send_restart = true;
                        ch.restart_count = ch.restart_count.saturating_add(1);
                        let step = match ch.restart_count {
                            1 => Duration::from_millis(300),
                            _ => RESTART_INTERVAL,
                        };
                        ch.restart_at = now + step;
                        self.wake.insert(peer);
                    }
                    if let Some(p) = ch.pull.probe
                        && now - p.made_at >= ch.pull.request_timeout(cs)
                    {
                        if p.sent {
                            ch.queue_cancel(p.chunk);
                            self.wake.insert(peer);
                        }
                        ch.pull.backoff_chunk(p.chunk, now + CHUNK_BACKOFF);
                        ch.pull.probe = None;
                        if let Some(ps) = self.peers.get_mut(&peer) {
                            ps.reputation.add_timeout_liar_strike(now);
                        }
                    }
                    let peer_is_dc = self.peers.get(&peer).is_some_and(|p| p.is_dc);
                    if self.push_read_on && peer_is_dc && ch.push_reads.read.tick(now) {
                        if parent_counts.get(&peer).copied().unwrap_or(0) >= MIN_STREAMS {
                            ch.push_reads.read.make_due();
                            self.wake.insert(peer);
                        } else {
                            ch.push_reads.read.forget();
                        }
                    }
                    if send_reports
                        && !ch.report_lease_until.is_nil()
                        && now < ch.report_lease_until
                    {
                        ch.send_announce_report = true;
                        self.wake.insert(peer);
                    }
                    if ch.wants_have_now(now) {
                        self.wake.insert(peer);
                    }
                }

                if let Some((f, t)) = backlog {
                    let m = sw.held.find_empty_after(f);
                    if !m.is_none()
                        && m < t
                        && !sw.requests.contains_key(&m)
                        && let Some(swarm) = cx.swarm(sk)
                    {
                        let us = swarm.unit_start(m);
                        if !sw
                            .channels
                            .values()
                            .any(|ch| ch.holds(m) || (us <= m && ch.holds(us)))
                        {
                            close_bl = true;
                        }
                    }
                }
            }
            if close_bl {
                cx.close_backlog(sk);
            }

            // 3. Periodic parent switch evaluation and HAVE_PACE update.
            self.parent_check(sk, now, start_from);
            self.dirty.remove(&sk);
            self.settle(cx, sk);
        }

        // Wake answer-waiting peers whose answer budget admits them.
        if !self.fresh_push_waiting(now) {
            for (&peer, ps) in &self.peers {
                if !ps.answers.is_empty()
                    && !ps.backpressured
                    && self.budget.admits_answer(now, ps.tier)
                {
                    self.wake.insert(peer);
                }
            }
        }
        self.flush_wake(cx);
    }

    fn poll_timeout(&self) -> Option<Time> {
        let now = self.now;
        let mut earliest: Option<Time> = self.budget.next_answer_wake(now);
        let mut consider = |t: Time| {
            if !t.is_nil() && (now.is_nil() || t > now) && earliest.is_none_or(|e| t < e) {
                earliest = Some(t);
            }
        };
        let any_answers = self.peers.values().any(|ps| !ps.answers.is_empty());
        if any_answers && let Some(exp) = self.earliest_fresh_push_expiry(now) {
            consider(exp);
        }
        for sw in self.swarms.values() {
            if let Some(&(t, _)) = sw.expected_by_time.first() {
                consider(t);
            }
            for ch in sw.channels.values() {
                if !ch.handshake && !ch.restart_at.is_nil() {
                    consider(ch.restart_at);
                }
                if !ch.haves.is_empty() && !ch.have_due_at.is_nil() {
                    consider(ch.have_due_at);
                }
            }
        }
        earliest
    }

    fn wants_write(&self, peer: PeerKey) -> bool {
        let Some(ps) = self.peers.get(&peer) else {
            return false;
        };
        let pr_on = self.push_read_on && ps.is_dc;
        let has_control = ps.swarms.iter().any(|sk| {
            self.swarms
                .get(sk)
                .and_then(|sw| sw.channels.get(&peer))
                .is_some_and(|ch| ch.wants_urgent_control(pr_on) || ch.wants_have_now(self.now))
        });
        if has_control {
            return true;
        }
        if !ps.pushes.is_empty() && !ps.backpressured {
            return true;
        }
        if !ps.answers.is_empty() && !ps.backpressured && !self.fresh_push_waiting(self.now) {
            return self.budget.can_admit_answer(ps.tier);
        }
        false
    }

    fn write(&mut self, frame: &mut Frame<'_, '_>) {
        let peer = frame.peer();
        let now = frame.now();
        self.now = now;

        // Snapshot peer IDs only if this peer is about to send an ANNOUNCE report.
        let needs_ids = self.peers.get(&peer).is_some_and(|ps| {
            ps.swarms.iter().any(|sk| {
                self.swarms
                    .get(sk)
                    .and_then(|sw| sw.channels.get(&peer))
                    .is_some_and(|ch| ch.send_announce_report)
            })
        });
        let cx_ids: BTreeMap<PeerKey, Vec<u8>> = if needs_ids {
            frame
                .cx()
                .peers()
                .filter_map(|p| frame.cx().peer_id(p).map(|id| (p, id.to_vec())))
                .collect()
        } else {
            BTreeMap::new()
        };

        // 1. Write control payloads across all swarms on this peer.
        let swarm_list: Vec<SwarmKey> = self
            .peers
            .get(&peer)
            .map(|ps| ps.swarms.iter().copied().collect())
            .unwrap_or_default();
        for sk in swarm_list {
            let Some(ps) = self.peers.get(&peer) else {
                return;
            };
            let Some(sw) = self.swarms.get_mut(&sk) else {
                continue;
            };
            let pr_on = self.push_read_on && ps.is_dc;
            let wants = sw.channels.get(&peer).is_some_and(|ch| {
                ch.wants_urgent_control(pr_on)
                    || ch.wants_have_now(now)
                    || (!ch.haves.is_empty() && (!ps.pushes.is_empty() || !ps.answers.is_empty()))
            });
            if !wants {
                continue;
            }
            let pong = sw
                .channels
                .get(&peer)
                .and_then(|ch| ch.ping)
                .filter(|&(_, seq)| ps.answers.front().is_none_or(|a| a.seq >= seq))
                .map(|(nonce, _)| nonce);
            let push_read_on = self.push_read_on;
            let p = frame.payload(sk, |swarm, w| {
                Controller::write_channel_control(
                    peer,
                    sk,
                    sw,
                    ps,
                    pong,
                    swarm,
                    w,
                    &cx_ids,
                    push_read_on,
                    now,
                )
            });
            if p.full {
                return;
            }
        }

        // 2. Write live pushes (strict priority over answers, respecting per-link
        //    transport backpressure and dropping stale/already-held pushes).
        let backpressured = self.peers.get(&peer).is_some_and(|p| p.backpressured);
        // At a relay, an overdue answer goes ahead of this link's pushes: they
        // are of later chunks, which its reader may not reach without it.
        if !backpressured
            && !self.swarms.values().any(|s| s.is_seed)
            && !self.write_answers(frame, peer, now, true)
        {
            return;
        }
        let mut touched_pushes = false;
        if !backpressured {
            loop {
                let next_push = self
                    .peers
                    .get(&peer)
                    .and_then(|ps| ps.pushes.front().copied());
                let Some(qp) = next_push else {
                    break;
                };
                // Drop stale push before touching the wire.
                if now - qp.queued_at > PUSH_STALE {
                    if let Some(ps) = self.peers.get_mut(&peer) {
                        ps.pop_push();
                        touched_pushes = true;
                    }
                    if let Some(sw) = self.swarms.get_mut(&qp.swarm) {
                        if sw.is_seed {
                            sw.seed.note_stale_drop(peer);
                        } else {
                            sw.note_push_outcome(false);
                        }
                    }
                    continue;
                }
                // Drop if peer already announced or received it.
                let already_has = self
                    .swarms
                    .get(&qp.swarm)
                    .and_then(|sw| sw.channels.get(&peer))
                    .is_some_and(|ch| ch.have.filled_at(qp.chunk) || ch.known.filled_at(qp.chunk));
                if already_has {
                    if let Some(ps) = self.peers.get_mut(&peer) {
                        ps.pop_push();
                        touched_pushes = true;
                    }
                    continue;
                }
                let (win_start, ub) = match frame.cx().swarm(qp.swarm) {
                    Some(s) => (
                        Some(s.store().window_start()),
                        Some(unit_bin(s.options(), qp.chunk)),
                    ),
                    None => (None, None),
                };
                let write_res = if let Some(ch) = self
                    .swarms
                    .get(&qp.swarm)
                    .and_then(|sw| sw.channels.get(&peer))
                {
                    frame.data(qp.swarm, qp.chunk, &ch.known, DataClass::Push)
                } else {
                    Err(DataError::Unwritable)
                };
                match write_res {
                    Ok(written) => {
                        self.budget.record_written(written.bytes, false);
                        if let Some(ps) = self.peers.get_mut(&peer) {
                            ps.pop_push();
                            ps.last_push_at = now;
                            ps.reputation.note_sent_data(now);
                            touched_pushes = true;
                        }
                        if let Some(sw) = self.swarms.get_mut(&qp.swarm) {
                            if sw.is_seed {
                                sw.seed.note_push_written(peer, qp.chunk, now);
                            } else {
                                sw.note_push_outcome(true);
                            }
                            if let Some(ch) = sw.channels.get_mut(&peer) {
                                ch.known.set(qp.chunk);
                                if let Some(ws) = win_start {
                                    ch.known.reset_before(ws);
                                }
                                ch.ever_pushed = true;
                                if let Some(u) = ub {
                                    ch.push_reads.pushed.pushed(u, written.bytes, now);
                                }
                            }
                        }
                    }
                    Err(DataError::Full) if !frame.is_empty() => {
                        if touched_pushes {
                            self.reopen_answers(frame.cx_mut(), now);
                        }
                        return;
                    }
                    Err(_) => {
                        if let Some(ps) = self.peers.get_mut(&peer) {
                            ps.pop_push();
                            touched_pushes = true;
                        }
                    }
                }
            }
        }
        if touched_pushes {
            self.reopen_answers(frame.cx_mut(), now);
        }

        // 3. Write pull answers (strictly after all healthy fresh pushes across
        //    peers, respecting per-link backpressure and the closed-loop answer gate).
        if !backpressured {
            self.write_answers(frame, peer, now, false);
        }
    }

    fn queued(&mut self, now: Time, report: &mut dyn FnMut(PeerKey, Queued)) {
        let fresh_push = self.fresh_push_waiting(now);
        for (&peer, ps) in &self.peers {
            let pushes = !ps.pushes.is_empty();
            let answers = !ps.answers.is_empty();
            let any = pushes || answers;
            let sendable = (pushes && !ps.backpressured)
                || (answers
                    && !ps.backpressured
                    && !fresh_push
                    && self.budget.can_admit_answer(ps.tier));
            report(
                peer,
                Queued {
                    any,
                    sendable,
                    pushes,
                },
            );
        }
    }

    fn received(&self, peer: PeerKey, swarm: SwarmKey, chunk: Bin) -> Received {
        let Some(sw) = self.swarms.get(&swarm) else {
            return Received::default();
        };
        let requested = sw.requests.get(&chunk).is_some_and(|r| r.peer == peer)
            || sw
                .channels
                .get(&peer)
                .and_then(|ch| ch.pull.probe)
                .is_some_and(|p| p.chunk == chunk);
        let s_idx = usize::from(sw.stream_of(chunk));
        let subscribed = sw.subs.get(s_idx).is_some_and(|s| {
            s.parent
                .is_some_and(|p| p.peer == peer && chunk >= p.from_bin)
                || s.pending
                    .is_some_and(|p| p.peer == peer && chunk >= p.from_bin)
        });
        Received {
            requested,
            subscribed,
        }
    }

    fn channel_report(&self, peer: PeerKey, swarm: SwarmKey) -> ChannelReport {
        let Some(sw) = self.swarms.get(&swarm) else {
            return ChannelReport::default();
        };
        let takes = sw
            .channels
            .get(&peer)
            .map_or(0, |ch| ch.subscribed_from_us.len());
        let gives = sw.parent_streams_of(peer);
        let queued_answer = sw
            .channels
            .get(&peer)
            .map_or(0, |ch| ch.queued_answers as u64);
        let queued_push = self.peers.get(&peer).map_or(0, |ps| {
            ps.pushes.iter().filter(|p| p.swarm == swarm).count() as u64
        });
        ChannelReport {
            takes,
            gives,
            queued_push,
            queued_answer,
        }
    }

    fn meter_facts(&mut self, now: Time, swarm: SwarmKey, streams_too: bool) -> Option<SwarmFacts> {
        let sw = self.swarms.get(&swarm)?;
        let neighbours = sw.channels.values().filter(|c| c.handshake).count();
        let (children, parents) = if streams_too {
            let mut ch_counts = vec![0usize; sw.stream_count];
            for ch in sw.channels.values() {
                for &s in &ch.subscribed_from_us {
                    if let Some(slot) = ch_counts.get_mut(usize::from(s)) {
                        *slot += 1;
                    }
                }
            }
            let par = sw.subs.iter().map(|s| s.parent.map(|p| p.peer)).collect();
            (ch_counts, par)
        } else {
            (Vec::new(), Vec::new())
        };
        Some(SwarmFacts {
            swarm,
            seed: sw.is_seed,
            allocation: SeedAllocation::Adaptive,
            pinned: false,
            streams: u16::try_from(sw.stream_count).unwrap_or(u16::MAX),
            stream_rate: sw.rate.stream_cost_bps(sw.stream_count, sw.chunk_size),
            early_rate: sw
                .rate
                .early_stream_cost(now, sw.stream_count, sw.chunk_size),
            elapsed: sw.rate.elapsed(now),
            neighbours,
            budget: None,
            children,
            interior: sw.relay.interior,
            parents,
            committed: sw.committed_push_bps(),
        })
    }

    fn stream_rate(&self, swarm: SwarmKey) -> Option<f64> {
        let rate = self.swarms.get(&swarm)?.rate.swarm_rate_bps();
        (rate > 0.0).then_some(rate)
    }

    fn set_push_read(&mut self, on: bool) {
        self.push_read_on = on;
    }
}

fn swarm_has_epoch(s: &Swarm) -> bool {
    s.handshake_options()
        .options()
        .iter()
        .any(|o| matches!(o, codec::ProtocolOption::Epoch(_)))
}

/// Whether `m` holds a base bin before `b`'s first.
fn filled_before(m: &Map, b: Bin) -> bool {
    let first = m.find_filled();
    !first.is_none() && first.base_left() < b.base_left()
}

fn unit_bin(o: &SwarmOptions, b: Bin) -> Bin {
    let layer = if o.integrity.protection_method == ProtectionMethod::MERKLE_TREE {
        u64::from(o.chunks_per_signature.trailing_zeros())
    } else {
        0
    };
    if b.layer() < layer {
        b.layer_shift(layer)
    } else {
        b
    }
}
