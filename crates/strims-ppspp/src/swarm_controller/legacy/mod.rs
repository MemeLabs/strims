// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The legacy controller: a [scheduler](crate::swarm_controller::legacy::scheduler_peer) per swarm
//! while it has channels, pull and the push/pull hybrid, and the node-wide
//! policy over them: the peers' write queues and their order across swarms,
//! the answer gate and its pace ([`crate::swarm_controller::legacy::answer_gate`]), the peers' upload
//! weights, the push the swarms commit together, and the logs that outlive
//! a scheduler.
//!
//! Its own surface ([`Runner::legacy`](crate::Runner::legacy)) reads its
//! state, takes its logs and sets what experiments vary.
//!
//! # Write queues
//!
//! Each peer has one queue of channels with control messages to write and
//! three data queues by `PeerPriority`, shared by every swarm on the
//! peer. A write cycle (`Wake`) writes the queued channels first, then
//! data by priority. `enqueue` defers the cycle to the next tick,
//! `enqueue_now` starts it at once, and `push_data` starts none.
//!
//! Bounds: the task queue holds each of the peer's channels at most once,
//! and each data queue at most [`DATA_QUEUE_CAP`](crate::DATA_QUEUE_CAP)
//! live entries, a channel's answers at most a window of them (the
//! scheduler's `handle_request`); refused entries are counted in
//! [`PeerStats::dropped`].
//!
//! # Upload weights
//!
//! Upload weights reward reciprocity: each peer's weight is its rate of
//! verified, new data sent to us ([`Cx::useful_rate`]), normalized to the
//! top peer's rate and clamped to the weight range, every
//! [`PEER_QOS_UPDATE_INTERVAL`]. With no useful data in the window every
//! peer gets the maximum. A newcomer gets the median of the current
//! weights. A hybrid seed under
//! [`SeedQos::ByAllocation`](crate::SeedQos::ByAllocation) gives each peer
//! at least its share of the streams pushed to it, and updates them in the
//! call that changed its subscribers.

pub mod answer_gate;
mod bin_queue;
mod bin_range;
pub mod controller;
pub mod ledbat;
pub(crate) mod peer_data_queue;
mod peer_writer_queue;
pub mod route;
pub(crate) mod scheduler;
pub mod scheduler_peer;
mod time_set;
mod windowed;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Deref, DerefMut};

use slotmap::SecondaryMap;
use strims_base::path::PathSample;
use strims_base::rng::fork;
use strims_base::stats::Sma;
use strims_base::time::{Duration, Time};
use strims_binmap::{Bin, Map};

use super::{
    ChannelReport, ControlError, Cx, DataClass, DataError, DataFate, DataWritten, Frame, Heard,
    Incoming, Payload, Queued, Received, StoreEvent, SwarmController, Uplink,
};
use crate::codec::Stream;
use crate::meter_log::SwarmFacts;
use crate::options::{PushMode, SchedulingMethod, SeedAllocation, SwarmOptions};
use crate::push_read::{FrameMark, PushReadOutcome, PushReadReport};
use crate::runner::{
    Core, MAX_PEER_QOS_WEIGHT, MIN_PEER_QOS_WEIGHT, PeerKey, RunnerError, SwarmKey,
};
use crate::store::RewindError;
use crate::swarm_controller::legacy::answer_gate::AnswerRate;
use crate::swarm_controller::legacy::peer_data_queue::PeerDataQueue;
use crate::swarm_controller::legacy::peer_writer_queue::PeerTaskRunnerQueue;
use crate::swarm_controller::legacy::scheduler::{PeerPriority, PeerTaskQueue};
use crate::swarm_controller::legacy::scheduler_peer::log::{HaveRecord, Held, RequestRecord};
use crate::swarm_controller::legacy::scheduler_peer::push::seed::SeedAllocationStats;
use crate::swarm_controller::legacy::scheduler_peer::push::{
    ParentChange, ParentLog, PushStats, UtilizationTargets,
};
use crate::swarm_controller::legacy::scheduler_peer::seed_log::{SeedLog, SeedLogTake};
use crate::swarm_controller::legacy::scheduler_peer::{
    ChannelSchedulerStats, DataOut, FORECAST_CAP, LagForecast, PeerSwarmScheduler,
    StreamOpenOutcome, SwarmCounters, SwarmSchedulerStats, WriteDataError,
};
use crate::tap::{TapEvent, TapKind, TapLevel};
use crate::upload_meter::{CapacityReading, UploadInfo};

/// How often the peers' upload weights are recomputed.
pub const PEER_QOS_UPDATE_INTERVAL: Duration = Duration::SECOND;

/// The bytes a second of hybrid answers a peer silent in every swarm we
/// share takes ([`SILENT`](crate::swarm_controller::legacy::scheduler_peer::push::SILENT)): a chunk
/// or two a neighbour, enough for a starving viewer's first chunks, after
/// which it announces them, and next to nothing of a stream for one that
/// gives nothing back.
pub const SILENT_ANSWERS: u64 = 8 * 1024;

/// When a peer writes next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    /// No write cycle pending.
    Idle,
    /// Start a write cycle at the next tick.
    AtTick,
    /// In a write cycle: the driver polls frames.
    Now,
    /// Start a write cycle then, for HAVEs held
    /// ([`crate::swarm_controller::legacy::scheduler_peer::HAVE_HOLD`]).
    At(Time),
}

/// A peer's write queues and wake state.
#[derive(Debug)]
pub(crate) struct QueuedPeer {
    /// Channels with messages to write. Bound: one entry per channel.
    pub(crate) rq: PeerTaskRunnerQueue<SwarmKey>,
    /// Data to send, by [`PeerPriority`].
    pub(crate) dq: [PeerDataQueue<SwarmKey>; 3],
    pub(crate) wake: Wake,
    pub(crate) dropped: u64,
    /// When a push was last queued for it; nil before the first.
    pub(crate) pushed: Time,
    /// Hybrid answers written to it, in bytes, over the last second.
    pub(crate) answered: Sma,
}

impl QueuedPeer {
    pub(crate) fn new(now: Time) -> QueuedPeer {
        QueuedPeer {
            rq: PeerTaskRunnerQueue::default(),
            dq: Default::default(),
            wake: Wake::Idle,
            dropped: 0,
            pushed: Time::NIL,
            answered: Sma::new(10, Duration::from_millis(100), now),
        }
    }

    /// The data queue for `pri`.
    pub(crate) fn queue(&self, pri: PeerPriority) -> &PeerDataQueue<SwarmKey> {
        let [high, low, scavenger] = &self.dq;
        match pri {
            PeerPriority::High => high,
            PeerPriority::Low => low,
            PeerPriority::Scavenger => scavenger,
        }
    }

    pub(crate) fn queue_mut(&mut self, pri: PeerPriority) -> &mut PeerDataQueue<SwarmKey> {
        let [high, low, scavenger] = &mut self.dq;
        match pri {
            PeerPriority::High => high,
            PeerPriority::Low => low,
            PeerPriority::Scavenger => scavenger,
        }
    }

    /// True if nothing is queued.
    pub(crate) fn is_idle(&self) -> bool {
        self.rq.is_empty() && self.dq.iter().all(|q| q.is_empty())
    }

    fn stats(&self) -> PeerStats {
        PeerStats {
            wants_transmit: self.wake == Wake::Now,
            queued_channels: !self.rq.is_empty(),
            queued_data: [self.dq[0].len(), self.dq[1].len() + self.dq[2].len()],
            queue_ring: [
                self.dq[0].ring_len(),
                self.dq[1].ring_len() + self.dq[2].ring_len(),
            ],
            dropped: self.dropped,
        }
    }
}

/// A peer's queue state, for diagnostics and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeerStats {
    pub wants_transmit: bool,
    /// Channels queued to write.
    pub queued_channels: bool,
    /// Live entries per priority (pushes, then answers).
    pub queued_data: [usize; 2],
    /// Ring entries per priority, live or dead.
    pub queue_ring: [usize; 2],
    /// Requests and pushes refused because a queue, or a channel's window
    /// of answers, was full.
    pub dropped: u64,
}

/// The peers as the schedulers see them. `transmit` collects peers that
/// started a write cycle, for [`Event::Transmit`](crate::Event::Transmit).
pub(crate) struct Queues<'a> {
    pub(crate) peers: &'a mut SecondaryMap<PeerKey, QueuedPeer>,
    pub(crate) transmit: &'a mut BTreeSet<PeerKey>,
}

impl PeerTaskQueue for Queues<'_> {
    fn enqueue(&mut self, peer: PeerKey, swarm: SwarmKey) {
        if let Some(p) = self.peers.get_mut(peer)
            && p.rq.push(swarm)
            && p.wake == Wake::Idle
        {
            p.wake = Wake::AtTick;
        }
    }

    fn enqueue_now(&mut self, peer: PeerKey, swarm: SwarmKey) {
        if let Some(p) = self.peers.get_mut(peer) {
            p.rq.push(swarm);
            if p.wake != Wake::Now {
                p.wake = Wake::Now;
                self.transmit.insert(peer);
            }
        }
    }

    fn push_data(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        b: Bin,
        t: Time,
        pri: PeerPriority,
    ) -> bool {
        let Some(p) = self.peers.get_mut(peer) else {
            return true;
        };
        if pri == PeerPriority::High {
            p.pushed = t;
        }
        if let Some(q) = p.dq.get_mut(pri.index())
            && !q.push(swarm, b, t)
        {
            p.dropped = p.dropped.saturating_add(1);
            return false;
        }
        true
    }

    fn push_answer(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        b: Bin,
        t: Time,
        pri: PeerPriority,
        cap: usize,
    ) -> bool {
        let Some(p) = self.peers.get_mut(peer) else {
            return true;
        };
        if !p.queue_mut(pri).push_capped(swarm, b, t, cap) {
            p.dropped = p.dropped.saturating_add(1);
            return false;
        }
        true
    }

    fn covers_data(&self, peer: PeerKey, swarm: SwarmKey, b: Bin, pri: PeerPriority) -> bool {
        self.peers
            .get(peer)
            .is_some_and(|p| p.queue(pri).covers(swarm, b))
    }

    fn data_time(&self, peer: PeerKey, swarm: SwarmKey, b: Bin, pri: PeerPriority) -> Option<Time> {
        self.peers.get(peer)?.queue(pri).time_of(swarm, b)
    }

    fn remove_data_before(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        from: Bin,
        pri: PeerPriority,
        f: impl FnMut(Bin, u32, Time),
    ) {
        if let Some(p) = self.peers.get_mut(peer) {
            p.queue_mut(pri).remove_before(swarm, from, f);
        }
    }

    fn push_front_data(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        b: Bin,
        t: Time,
        pri: PeerPriority,
    ) {
        if let Some(q) = self
            .peers
            .get_mut(peer)
            .and_then(|p| p.dq.get_mut(pri.index()))
        {
            q.push_front(swarm, b, t);
        }
    }

    fn remove_data(&mut self, peer: PeerKey, swarm: SwarmKey, b: Bin, pri: PeerPriority) {
        if let Some(q) = self
            .peers
            .get_mut(peer)
            .and_then(|p| p.dq.get_mut(pri.index()))
        {
            q.remove(swarm, b);
        }
    }

    fn remove_runner(&mut self, peer: PeerKey, swarm: SwarmKey) {
        if let Some(p) = self.peers.get_mut(peer) {
            p.rq.remove(swarm);
            for q in &mut p.dq {
                q.remove_all(swarm);
            }
        }
    }
}

/// A forecast or request log ([`Legacy::set_forecasts`],
/// [`Legacy::set_request_log`]) kept for the driver once the scheduler that
/// recorded it went, or while the swarm has none: its samples, its stored
/// chunks, its HAVEs' chunks and its ended requests (the scheduler's open
/// ones end closed as it goes), and how many of each the caps left out.
/// Bound: [`FORECAST_CAP`] of each, past which they're counted lost.
#[derive(Debug, Default)]
struct ForecastLog {
    forecasts: Vec<LagForecast>,
    held: Vec<Held>,
    lost: u64,
    held_lost: u64,
    haves: Vec<HaveRecord>,
    haves_lost: u64,
    requests: Vec<RequestRecord>,
    requests_lost: u64,
    /// The seed log ([`Legacy::take_seed_log`]), bound by its own caps.
    seed: SeedLog,
}

impl ForecastLog {
    /// Moves the logs of `sched`, which goes at `now`, in behind what it
    /// holds.
    fn absorb(&mut self, sched: &mut PeerSwarmScheduler, now: Time) {
        let (forecasts, lost) = sched.take_forecasts();
        self.lost += lost;
        extend_capped(&mut self.forecasts, forecasts, &mut self.lost);
        self.held_lost += sched.take_held_lost();
        extend_capped(&mut self.held, sched.take_held(), &mut self.held_lost);
        let (haves, lost) = sched.take_haves();
        self.haves_lost += lost;
        extend_capped(&mut self.haves, haves, &mut self.haves_lost);
        let (requests, lost) = sched.take_requests(true, now);
        self.requests_lost += lost;
        extend_capped(&mut self.requests, requests, &mut self.requests_lost);
        self.seed.absorb(sched.take_seed_log(true, now));
    }

    /// Its samples, and how many samples and chunks the caps left out.
    fn take_forecasts(&mut self) -> (Vec<LagForecast>, u64) {
        (
            std::mem::take(&mut self.forecasts),
            std::mem::take(&mut self.lost),
        )
    }

    fn is_empty(&self) -> bool {
        self.forecasts.is_empty()
            && self.held.is_empty()
            && self.lost == 0
            && self.held_lost == 0
            && self.haves.is_empty()
            && self.haves_lost == 0
            && self.requests.is_empty()
            && self.requests_lost == 0
            && self.seed.is_empty()
    }

    /// Logs the chunks of `b`, stored at `now` while the swarm had no
    /// scheduler to log them (a seed's writes before its first channel).
    fn stored(&mut self, b: Bin, now: Time) {
        let (mut x, r) = b.base();
        while x <= r {
            if self.held.len() < FORECAST_CAP {
                self.held.push(Held {
                    bin: x,
                    at: now,
                    ..Held::default()
                });
            } else {
                self.held_lost += 1;
            }
            x += 2;
        }
    }
}

/// Appends `from` to `to` up to [`FORECAST_CAP`], counting the rest in
/// `lost`.
fn extend_capped<T>(to: &mut Vec<T>, from: Vec<T>, lost: &mut u64) {
    let room = FORECAST_CAP.saturating_sub(to.len());
    *lost += from.len().saturating_sub(room) as u64;
    to.extend(from.into_iter().take(room));
}

/// A swarm's legacy state.
#[derive(Debug, Default)]
struct LegacySwarm {
    /// Exists while the swarm has channels.
    scheduler: Option<PeerSwarmScheduler>,
    /// Its options push ([`PushMode::Hybrid`]).
    hybrid: bool,
    /// The node seeds it adaptively ([`seeds_adaptively`]).
    adaptive: bool,
    /// A hybrid seed's pinned allocation, given to each new scheduler.
    seed_pin: Option<Vec<Vec<PeerKey>>>,
    /// The push rate its subscriptions committed at the last tick.
    committed: f64,
    /// The forecast log of the swarm's schedulers that went with its last
    /// channel, and the chunks stored while it had none, until the driver
    /// takes it.
    forecast_log: ForecastLog,
}

/// The legacy controller (see the [module docs](self)).
#[derive(Debug)]
pub struct Legacy {
    swarms: SecondaryMap<SwarmKey, LegacySwarm>,
    peers: SecondaryMap<PeerKey, QueuedPeer>,
    /// The peers whose write cycles a frame started, until it ends.
    /// Bound: one per peer.
    transmit: BTreeSet<PeerKey>,
    /// Swarms in [`PushMode::Hybrid`].
    hybrid: usize,
    /// The runner's clock: the latest time a call passed it
    /// ([`Legacy::touch_clock`]).
    clock: Time,
    next_weight_update: Time,
    tap_level: TapLevel,
    /// The schedulers keep a forecast log ([`Legacy::set_forecasts`]).
    forecasts: bool,
    /// The schedulers keep a request log ([`Legacy::set_request_log`]).
    requests: bool,
    /// The schedulers keep a parent log ([`Legacy::set_parent_log`]).
    parents: bool,
    /// PUSH_READs are on ([`SwarmController::set_push_read`]).
    push_read: bool,
    /// The parent logs of the schedulers that went, until the driver takes
    /// them. Bound: [`crate::PARENT_LOG_CAP`].
    parent_log: ParentLog,
    /// The forecast logs of removed swarms, until the driver takes them.
    /// Bound: one per swarm removed with a log the driver hasn't taken.
    removed_logs: BTreeMap<SwarmKey, ForecastLog>,
    /// Peers whose hybrid answers the answer gate held back at their last
    /// poll ([`crate::swarm_controller::legacy::answer_gate`]). Bound: one per peer.
    held: BTreeSet<PeerKey>,
    /// The pace of hybrid answers while a queue stands below the runner.
    answer_rate: AnswerRate,
    /// Scratch for the pushing peers' oldest pushes' waits. Bound: one per
    /// peer.
    push_waits: Vec<Duration>,
    /// The rate and reading last tapped, so a tap marks a change.
    tapped_rate: Option<(u64, Option<Duration>)>,
    /// The earliest [`Wake::At`] of a peer whose HAVEs are held (`NIL`
    /// while none is).
    next_hold: Time,
    /// Every swarm's utilization targets ([`Legacy::set_utilization_margin`]).
    targets: UtilizationTargets,
    /// The push rate every swarm's subscriptions committed at the last tick.
    committed: f64,
    /// The upload as the runner last measured it ([`SwarmController::uplink`]).
    upload: Option<UploadInfo>,
    /// The swarms of the frame being handled, in the order they came.
    /// Bound: one per channel of the peer.
    touched: Vec<SwarmKey>,
}

impl Default for Legacy {
    fn default() -> Self {
        Legacy {
            swarms: SecondaryMap::new(),
            peers: SecondaryMap::new(),
            transmit: BTreeSet::new(),
            hybrid: 0,
            clock: Time::NIL,
            next_weight_update: Time::NIL,
            tap_level: TapLevel::Off,
            forecasts: false,
            requests: false,
            parents: false,
            push_read: false,
            parent_log: ParentLog::default(),
            removed_logs: BTreeMap::new(),
            held: BTreeSet::new(),
            answer_rate: AnswerRate::new(),
            push_waits: Vec::new(),
            tapped_rate: None,
            next_hold: Time::NIL,
            targets: UtilizationTargets::default(),
            committed: 0.0,
            upload: None,
            touched: Vec::new(),
        }
    }
}

/// The schedulers' queues: the peers', and the runner's transmit events.
macro_rules! queues {
    ($peers:expr, $transmit:expr) => {
        Queues {
            peers: &mut $peers,
            transmit: &mut $transmit,
        }
    };
}

impl SwarmController for Legacy {
    fn peer_added(&mut self, cx: &mut Cx<'_>, peer: PeerKey) {
        let weight = initial_weight(cx);
        self.peers.insert(peer, QueuedPeer::new(cx.now()));
        cx.set_weight(peer, weight);
    }

    fn peer_removed(&mut self, _cx: &mut Cx<'_>, peer: PeerKey) {
        self.peers.remove(peer);
        self.held.remove(&peer);
        self.transmit.remove(&peer);
    }

    fn swarm_added(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey) {
        let options = cx.swarm(swarm).map(|s| s.options());
        let hybrid = options.is_some_and(|o| o.push_mode == PushMode::Hybrid);
        let adaptive = options.is_some_and(seeds_adaptively);
        if hybrid {
            self.hybrid += 1;
        }
        self.swarms.insert(
            swarm,
            LegacySwarm {
                hybrid,
                adaptive,
                ..LegacySwarm::default()
            },
        );
    }

    fn pushes(&self, swarm: SwarmKey) -> bool {
        self.swarms.get(swarm).is_some_and(|ls| ls.hybrid)
    }

    fn swarm_removed(&mut self, _cx: &mut Cx<'_>, swarm: SwarmKey) {
        let Some(ls) = self.swarms.remove(swarm) else {
            return;
        };
        if !ls.forecast_log.is_empty() {
            self.removed_logs.insert(swarm, ls.forecast_log);
        }
        if ls.hybrid {
            self.hybrid = self.hybrid.saturating_sub(1);
        }
    }

    fn channel_opened(&mut self, cx: &mut Cx<'_>, peer: PeerKey, swarm: SwarmKey) {
        let now = cx.now();
        let Some(ls) = self.swarms.get_mut(swarm) else {
            return;
        };
        let Core {
            swarms,
            peers,
            rng,
            events,
            ..
        } = cx.legacy_core();
        let Some(rs) = swarms.get(swarm) else {
            return;
        };
        let new = ls.scheduler.is_none();
        let sched = ls
            .scheduler
            .get_or_insert_with(|| PeerSwarmScheduler::new(&rs.swarm, swarm, &mut fork(rng), now));
        sched.tap_mut().set(self.tap_level == TapLevel::All);
        sched.set_forecasts(self.forecasts);
        sched.set_request_log(self.requests);
        sched.set_parent_log(self.parents);
        sched.set_push_read(self.push_read);
        sched.set_utilization_targets(self.targets);
        let mut q = queues!(self.peers, events.transmit);
        if new && ls.seed_pin.is_some() {
            sched.pin_allocation(ls.seed_pin.clone(), now, &mut q);
        }
        let p = peers.get(peer);
        sched.add_channel(peer, p.map_or(&[][..], |p| &p.id), now, &mut q);
        // The link's latest round trip, for an adaptive seed's holder
        // ranking: the probe at the link's start was echoed before any
        // swarm ran.
        if let Some(r) = p.and_then(|p| p.link_path) {
            sched.handle_path_sample(peer, r.rtt, r.rate, now);
        }
    }

    fn channel_closed(&mut self, cx: &mut Cx<'_>, peer: PeerKey, swarm: SwarmKey) {
        let now = cx.now();
        let Some(ls) = self.swarms.get_mut(swarm) else {
            return;
        };
        let Core {
            swarms,
            events,
            tap,
            ..
        } = cx.legacy_core();
        let Some(rs) = swarms.get(swarm) else {
            return;
        };
        if let Some(sched) = ls.scheduler.as_mut() {
            let mut q = queues!(self.peers, events.transmit);
            sched.close_requests(peer, now);
            sched.close_channel(peer, &rs.swarm, now, &mut q);
        }
        if rs.channels.is_empty()
            && let Some(mut sched) = ls.scheduler.take()
        {
            tap.absorb(sched.tap_mut());
            ls.forecast_log.absorb(&mut sched, now);
            self.parent_log.absorb(sched.take_parent_log());
        }
    }

    fn uplink(&mut self, _cx: &mut Cx<'_>, up: Option<&Uplink>) {
        self.upload = up.map(|u| *u.legacy_info());
    }

    fn payload_begins(
        &mut self,
        _cx: &mut Cx<'_>,
        _peer: PeerKey,
        swarm: SwarmKey,
        frame: Option<FrameMark>,
    ) {
        if !self.touched.contains(&swarm) {
            self.touched.push(swarm);
        }
        let Some(ls) = self.swarms.get_mut(swarm) else {
            return;
        };
        let Some(sched) = ls.scheduler.as_mut() else {
            return;
        };
        if let Some(info) = self.upload {
            sched.set_upload(UploadInfo {
                others: self.committed - ls.committed,
                ..info
            });
        }
        if let Some(frame) = frame {
            sched.begin_frame(frame);
        }
    }

    fn message(
        &mut self,
        cx: &mut Cx<'_>,
        peer: PeerKey,
        swarm: SwarmKey,
        msg: Incoming<'_>,
    ) -> Result<Heard, ControlError> {
        let now = cx.now();
        let Some(sched) = self
            .swarms
            .get_mut(swarm)
            .and_then(|ls| ls.scheduler.as_mut())
        else {
            return Ok(Heard::Taken);
        };
        let window_start = |cx: &Cx<'_>| cx.swarm(swarm).map(|s| s.store().window_start());
        let taken = |ok: bool| if ok { Heard::Taken } else { Heard::Refused };
        Ok(match msg {
            Incoming::Handshake { live_window } => {
                sched.handle_handshake(peer, live_window);
                Heard::Taken
            }
            Incoming::Restart => {
                sched.handle_restart(peer);
                Heard::Taken
            }
            Incoming::Data(d) => {
                let mut q = queues!(self.peers, cx.legacy_core().events.transmit);
                match d.fate {
                    DataFate::Stale => sched.handle_stale_data(peer, d.bin, d.sent_at, now),
                    DataFate::Invalid => sched.handle_data(
                        peer,
                        d.bin,
                        d.sent_at,
                        None,
                        false,
                        false,
                        now,
                        d.store_from,
                        &mut q,
                    ),
                    DataFate::Stored { new, signed } => sched.handle_data(
                        peer,
                        d.bin,
                        d.sent_at,
                        signed,
                        true,
                        new,
                        now,
                        d.store_from,
                        &mut q,
                    ),
                }
                Heard::Taken
            }
            Incoming::Have(b) => taken(sched.handle_have(peer, b, now)),
            Incoming::Request(b) => {
                let Some(window_start) = window_start(cx) else {
                    return Ok(Heard::Taken);
                };
                let mut q = queues!(self.peers, cx.legacy_core().events.transmit);
                taken(sched.handle_request(peer, b, window_start, now, &mut q))
            }
            Incoming::Cancel(b) => {
                let Some(window_start) = window_start(cx) else {
                    return Ok(Heard::Taken);
                };
                let mut q = queues!(self.peers, cx.legacy_core().events.transmit);
                sched.handle_cancel(peer, b, window_start, now, &mut q);
                Heard::Taken
            }
            Incoming::Choke => {
                sched.handle_choke(peer, true);
                Heard::Taken
            }
            Incoming::Unchoke => {
                sched.handle_choke(peer, false);
                Heard::Taken
            }
            Incoming::Ping(nonce) => {
                sched.handle_ping(peer, nonce);
                Heard::Taken
            }
            Incoming::Pong(nonce) => {
                sched.handle_pong(peer, nonce, now);
                Heard::Taken
            }
            Incoming::StreamRequest { stream, bin } => {
                let Some(tail) = cx.swarm(swarm).map(|s| s.store().tail()) else {
                    return Ok(Heard::Taken);
                };
                let mut q = queues!(self.peers, cx.legacy_core().events.transmit);
                taken(sched.handle_stream_request(peer, stream, bin, tail, now, &mut q)?)
            }
            Incoming::StreamCancel(stream) => {
                sched.handle_stream_cancel(peer, stream, now)?;
                Heard::Taken
            }
            Incoming::StreamOpen { stream, bin } => {
                let mut q = queues!(self.peers, cx.legacy_core().events.transmit);
                match sched.handle_stream_open(peer, stream, bin, now, &mut q)? {
                    StreamOpenOutcome::Accepted | StreamOpenOutcome::BeforeHandshake => {
                        Heard::Taken
                    }
                    StreamOpenOutcome::Stale => Heard::Stale,
                    StreamOpenOutcome::Rejected => Heard::Refused,
                }
            }
            Incoming::StreamClose(stream) => {
                let Some(window_start) = window_start(cx) else {
                    return Ok(Heard::Taken);
                };
                let mut q = queues!(self.peers, cx.legacy_core().events.transmit);
                sched.handle_stream_close(peer, stream, window_start, now, &mut q)?;
                Heard::Taken
            }
            Incoming::Announce(a) => taken(sched.handle_announce(peer, a, now)),
            Incoming::HavePace(pace) => {
                sched.handle_have_pace(peer, pace);
                Heard::Taken
            }
            Incoming::PushRead(r) => match sched.handle_push_read(peer, &r, now) {
                PushReadOutcome::Taken(units) => {
                    cx.push_read(PushReadReport {
                        peer,
                        swarm,
                        at: now,
                        units,
                    });
                    Heard::Taken
                }
                PushReadOutcome::Ignored => Heard::Taken,
                PushReadOutcome::Refused => Heard::Refused,
            },
        })
    }

    fn frame_end(&mut self, cx: &mut Cx<'_>, peer: PeerKey, whole: bool) {
        let now = cx.now();
        if whole {
            let mut q = queues!(self.peers, cx.legacy_core().events.transmit);
            for &key in &self.touched {
                if let Some(sched) = self
                    .swarms
                    .get_mut(key)
                    .and_then(|ls| ls.scheduler.as_mut())
                {
                    sched.handle_message_end(peer, now, &mut q);
                }
            }
        }
        self.touched.clear();
        self.refresh_seed_weights(cx);
    }

    fn stored(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey, ev: StoreEvent) {
        let now = cx.now();
        let Some(ls) = self.swarms.get_mut(swarm) else {
            return;
        };
        match ls.scheduler.as_mut() {
            Some(sched) => on_store(sched, &mut self.peers, cx, swarm, ev),
            None => {
                if let StoreEvent::Stored(b) = ev
                    && (self.forecasts || self.requests)
                {
                    ls.forecast_log.stored(b, now);
                }
            }
        }
    }

    fn publish_end(&mut self, cx: &mut Cx<'_>, _swarm: SwarmKey) {
        self.refresh_seed_weights(cx);
    }

    fn path_sample(&mut self, cx: &mut Cx<'_>, peer: PeerKey, sample: &PathSample) {
        let rate = cx.path(peer).and_then(|r| r.rate);
        for key in cx.peer_swarms(peer) {
            if let Some(sched) = self
                .swarms
                .get_mut(key)
                .and_then(|ls| ls.scheduler.as_mut())
            {
                sched.handle_path_sample(peer, sample.rtt, rate, sample.at);
            }
        }
    }

    fn rewind(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey, chunk: Bin) -> Result<(), RewindError> {
        let now = cx.now();
        let Some(ls) = self.swarms.get_mut(swarm) else {
            return Err(RewindError::Unavailable);
        };
        let Some(sw) = cx.swarm(swarm) else {
            return Err(RewindError::Unavailable);
        };
        // a chunk past its munro's signed count comes from no peer, and
        // only the munro's chunks of data show which it is: a chunk nobody
        // holds takes its munro
        let from = match ls.scheduler.as_ref() {
            Some(sched) if !sched.held_or_announced(chunk) => sw.unit_start(chunk),
            _ => chunk,
        };
        let (backlog, tail) = (sw.store().backlog(), sw.store().tail());
        if backlog.is_some_and(|(f, _)| f <= from) {
            return Ok(());
        }
        let to = backlog.map_or(tail, |(_, to)| to);
        sw.backlog_fits(from)?;
        let Some(sched) = ls.scheduler.as_mut() else {
            return Err(RewindError::Unavailable);
        };
        if !sched.backlog_servable(from, to, now) {
            return Err(RewindError::Unavailable);
        }
        cx.open_backlog(swarm, from)?;
        let pending = cx
            .swarm(swarm)
            .is_some_and(|s| s.store().backlog().is_some());
        if pending {
            let mut q = queues!(self.peers, cx.legacy_core().events.transmit);
            sched.open_backlog(from, to, &mut q);
        }
        Ok(())
    }

    fn cancel_rewind(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey) {
        let Some(ls) = self.swarms.get_mut(swarm) else {
            return;
        };
        match ls.scheduler.as_mut() {
            Some(sched) => {
                if let Some(sw) = cx.legacy_swarm_mut(swarm) {
                    sched.close_backlog(sw);
                }
            }
            None => cx.close_backlog(swarm),
        }
    }

    fn timeout(&mut self, cx: &mut Cx<'_>) {
        let now = cx.now();
        if self.hybrid > 0 {
            self.expire_push(cx);
        }
        self.reopen(cx, now);
        self.release_held_haves(cx, now, false);
    }

    fn tick(&mut self, cx: &mut Cx<'_>) {
        let now = cx.now();
        self.pace_answers(cx);
        let upload = self.upload;
        if upload.is_some() {
            self.committed = 0.0;
            for ls in self.swarms.values_mut() {
                ls.committed = ls.scheduler.as_ref().map_or(0.0, |s| s.committed_push());
                self.committed += ls.committed;
            }
        }
        for (key, ls) in self.swarms.iter_mut() {
            let Some(sched) = ls.scheduler.as_mut() else {
                continue;
            };
            if let Some(info) = upload {
                sched.set_upload(UploadInfo {
                    others: self.committed - ls.committed,
                    ..info
                });
                sched.tap_upload(ls.committed);
            }
            let Core { swarms, events, .. } = cx.legacy_core();
            let Some(rs) = swarms.get_mut(key) else {
                continue;
            };
            let mut q = queues!(self.peers, events.transmit);
            sched.run(now, &mut rs.swarm, &mut q);
            // The run's store events reach the scheduler before the next
            // swarm's run.
            while let Some(ev) = cx.legacy_poll_store(key) {
                on_store(sched, &mut self.peers, cx, key, ev);
            }
        }
        for (key, p) in self.peers.iter_mut() {
            if p.wake == Wake::AtTick {
                p.wake = Wake::Now;
                cx.legacy_core().events.transmit.insert(key);
            }
        }
        self.release_held_haves(cx, now, true);

        if now >= self.next_weight_update {
            let behind = (now - self.next_weight_update).as_nanos()
                / PEER_QOS_UPDATE_INTERVAL.as_nanos()
                + 1;
            self.next_weight_update += PEER_QOS_UPDATE_INTERVAL * behind;
            self.update_peer_weights(cx);
        }
        self.refresh_seed_weights(cx);
    }

    fn poll_timeout(&self) -> Option<Time> {
        let mut t: Option<Time> = None;
        let mut at = |d: Time| t = Some(t.map_or(d, |t| t.min(d)));
        if self.hybrid > 0 {
            for sched in self.swarms.values().filter_map(|ls| ls.scheduler.as_ref()) {
                if let Some(d) = sched.next_push_deadline() {
                    at(d);
                }
            }
        }
        // Answers held for want of tokens go when the bucket refills.
        if !self.held.is_empty() && self.answer_rate.exhausted() {
            at(self.answer_rate.open_at());
        }
        if !self.next_hold.is_nil() {
            at(self.next_hold);
        }
        t
    }

    fn wants_write(&self, peer: PeerKey) -> bool {
        self.peers.get(peer).is_some_and(|p| p.wake == Wake::Now)
    }

    /// The channels queued to write (handshakes, HAVEs, CANCELs, requests)
    /// first, then queued data by priority, each channel payload as large as
    /// fits. Hybrid swarms' answers go only while the answer gate admits
    /// them ([`crate::swarm_controller::legacy::answer_gate`]).
    fn write(&mut self, frame: &mut Frame<'_, '_>) {
        let (peer, now) = (frame.peer(), frame.now());
        let mut detached = match self.peers.get_mut(peer) {
            Some(p) if p.wake == Wake::Now => p.rq.detach(),
            _ => return,
        };

        // Channels whose HAVEs wait held, and when the first goes.
        let mut held_haves: Vec<SwarmKey> = Vec::new();
        let mut hold_until = Time::NIL;
        while let Some(key) = detached.pop() {
            let ride = !frame.is_empty()
                || self
                    .peers
                    .get(peer)
                    .is_some_and(|p| p.dq.iter().any(|q| !q.is_empty()));
            let sched = self
                .swarms
                .get_mut(key)
                .and_then(|ls| ls.scheduler.as_mut());
            let written = match sched {
                Some(sched) => {
                    frame.payload(key, |swarm, cw| sched.write(peer, now, swarm, cw, ride))
                }
                None => Payload::default(),
            };
            if written.full {
                if let Some(p) = self.peers.get_mut(peer) {
                    p.rq.push(key);
                    p.rq.reattach(detached);
                }
                break;
            }
            if let Some(t) = self
                .swarms
                .get(key)
                .and_then(|ls| ls.scheduler.as_ref())
                .and_then(|s| s.haves_held(peer, now))
            {
                held_haves.push(key);
                if hold_until.is_nil() || t < hold_until {
                    hold_until = t;
                }
            }
        }

        'priorities: for pri in PeerPriority::ALL {
            let gated = pri == PeerPriority::Scavenger;
            loop {
                if gated && !answer_gate::admits(&mut self.peers, &mut self.answer_rate, now) {
                    if self
                        .peers
                        .get(peer)
                        .is_some_and(|p| !p.queue(pri).is_empty())
                    {
                        self.held.insert(peer);
                    }
                    continue 'priorities;
                }
                // A peer silent in every swarm we share takes its allowance
                // of answers at most.
                if gated
                    && self
                        .peers
                        .get_mut(peer)
                        .is_some_and(|p| p.answered.rate(Duration::SECOND, now) >= SILENT_ANSWERS)
                    && !self
                        .swarms
                        .values()
                        .any(|ls| ls.scheduler.as_ref().is_some_and(|sc| sc.heard(peer, now)))
                {
                    continue 'priorities;
                }
                let Some((key, b, t)) = self
                    .peers
                    .get_mut(peer)
                    .and_then(|p| p.dq.get_mut(pri.index()))
                    .and_then(|q| q.pop())
                else {
                    continue 'priorities;
                };
                let frame_empty = frame.is_empty();
                match self.write_channel_data(frame, key, (b, t, pri), frame_empty) {
                    Ok(w) => {
                        if gated {
                            self.answer_rate.spend(w.payload);
                            if let Some(p) = self.peers.get_mut(peer) {
                                p.answered.add(w.payload as u64, now);
                            }
                        }
                    }
                    Err(WriteDataError::NotEnoughSpace) => continue 'priorities,
                    Err(WriteDataError::Dropped) => {}
                }
            }
        }

        let off = frame.len();
        if let Some(p) = self.peers.get_mut(peer) {
            for key in held_haves {
                p.rq.push(key);
            }
            if p.is_idle() {
                p.wake = Wake::Idle;
            } else if off == 0 && !hold_until.is_nil() {
                p.wake = Wake::At(hold_until);
                if self.next_hold.is_nil() || hold_until < self.next_hold {
                    self.next_hold = hold_until;
                }
            } else if off == 0 {
                // Nothing fit, or the answer gate holds what's left: wait
                // for the next tick (or the gate) so the driver doesn't
                // spin on empty frames.
                p.wake = Wake::AtTick;
            }
        }
        self.reopen_into(now);
        if self.hybrid > 0 {
            self.answer_rate.wrote(off);
        }
        frame
            .cx_mut()
            .legacy_core()
            .events
            .transmit
            .append(&mut self.transmit);
    }

    fn queued(&mut self, now: Time, report: &mut dyn FnMut(PeerKey, Queued)) {
        let paced = self.answer_rate.open(now);
        for (key, p) in self.peers.iter() {
            if p.dq.iter().all(|q| q.is_empty()) {
                report(key, Queued::default());
                continue;
            }
            // Answers held for a peer silent everywhere wait on its
            // allowance, not on the uplink.
            let allowed = || {
                self.swarms
                    .values()
                    .any(|ls| ls.scheduler.as_ref().is_some_and(|sc| sc.heard(key, now)))
            };
            let sendable = p.dq.iter().zip(PeerPriority::ALL).any(|(q, pri)| {
                !q.is_empty() && (pri != PeerPriority::Scavenger || (paced && allowed()))
            });
            report(
                key,
                Queued {
                    any: true,
                    sendable,
                    pushes: !p.queue(PeerPriority::High).is_empty(),
                },
            );
        }
    }

    fn received(&self, peer: PeerKey, swarm: SwarmKey, chunk: Bin) -> Received {
        let Some(sched) = self.scheduler(swarm) else {
            return Received::default();
        };
        let (requested, subscribed) = sched.received(peer, chunk);
        Received {
            requested,
            subscribed,
        }
    }

    fn channel_report(&self, peer: PeerKey, swarm: SwarmKey) -> ChannelReport {
        let (takes, gives) = self
            .scheduler(swarm)
            .map_or((0, 0), |s| s.channel_streams(peer));
        let (queued_push, queued_answer) = self.peers.get(peer).map_or((0, 0), |p| {
            let [pushes, answers, scavenged] = &p.dq;
            (
                pushes.channel_chunks(swarm),
                answers
                    .channel_chunks(swarm)
                    .saturating_add(scavenged.channel_chunks(swarm)),
            )
        });
        ChannelReport {
            takes,
            gives,
            queued_push,
            queued_answer,
        }
    }

    fn meter_facts(&mut self, now: Time, swarm: SwarmKey, streams_too: bool) -> Option<SwarmFacts> {
        self.swarms
            .get_mut(swarm)?
            .scheduler
            .as_mut()?
            .meter_facts(now, streams_too)
    }

    fn set_push_read(&mut self, on: bool) {
        self.push_read = on;
        for sched in self.schedulers_mut() {
            sched.set_push_read(on);
        }
    }

    fn set_tap(&mut self, level: TapLevel) {
        self.tap_level = level;
        for sched in self.schedulers_mut() {
            sched.tap_mut().set(level == TapLevel::All);
        }
    }

    fn drain_tap(&mut self, mut f: &mut dyn FnMut(TapEvent)) -> u64 {
        let mut lost = 0u64;
        for sched in self.schedulers_mut() {
            lost = lost.saturating_add(sched.tap_mut().drain(&mut f));
        }
        lost
    }
}

/// Whether a node of these options seeds the swarm and allocates its copies
/// by its own measurements, unless it is pinned.
fn seeds_adaptively(o: &SwarmOptions) -> bool {
    o.scheduling_method == SchedulingMethod::SEED
        && o.push_mode == PushMode::Hybrid
        && o.seed.allocation != SeedAllocation::Admission
}

/// Hands a store event of `swarm` to its scheduler.
fn on_store(
    sched: &mut PeerSwarmScheduler,
    peers: &mut SecondaryMap<PeerKey, QueuedPeer>,
    cx: &mut Cx<'_>,
    swarm: SwarmKey,
    ev: StoreEvent,
) {
    let now = cx.now();
    let Core { swarms, events, .. } = cx.legacy_core();
    let mut q = queues!(*peers, events.transmit);
    match ev {
        StoreEvent::Reset => sched.reset(now, &mut q),
        StoreEvent::Stored(b) => {
            if let Some(rs) = swarms.get(swarm) {
                sched.consume(b, now, &rs.swarm, &mut q);
            }
        }
    }
}

/// A new peer's weight: the median of the current weights, so a
/// newcomer, which can't have reciprocated yet, gets a middle share
/// until the next update; the maximum without other peers.
fn initial_weight(cx: &Cx<'_>) -> u64 {
    let mut w: Vec<u64> = cx.peers().filter_map(|p| cx.weight(p)).collect();
    if w.is_empty() {
        return MAX_PEER_QOS_WEIGHT;
    }
    w.sort_unstable();
    w.get((w.len() - 1) / 2)
        .copied()
        .unwrap_or(MAX_PEER_QOS_WEIGHT)
}

/// A swarm's channel to a frame's peer as a scheduler writes data into it.
struct FrameOut<'f, 'c, 'a> {
    frame: &'f mut Frame<'c, 'a>,
    swarm: SwarmKey,
    /// What the last bin written took.
    written: Option<DataWritten>,
}

impl DataOut for FrameOut<'_, '_, '_> {
    fn has_dataless(&self, b: Bin) -> bool {
        self.frame
            .cx()
            .swarm(self.swarm)
            .is_some_and(|s| s.store().has_dataless(b))
    }

    fn is_dataless(&self, b: Bin) -> bool {
        self.frame
            .cx()
            .swarm(self.swarm)
            .is_some_and(|s| s.store().is_dataless(b))
    }

    fn room(&mut self) -> usize {
        self.frame.room(self.swarm)
    }

    fn bin(
        &mut self,
        b: Bin,
        known: &Map,
        _now: Time,
        push: bool,
    ) -> Result<usize, WriteDataError> {
        let class = if push {
            DataClass::Push
        } else {
            DataClass::Answer
        };
        match self.frame.data(self.swarm, b, known, class) {
            Ok(w) => {
                self.written = Some(w);
                Ok(w.messages)
            }
            Err(DataError::Full) => Err(WriteDataError::NotEnoughSpace),
            Err(DataError::Unwritable) => Err(WriteDataError::Dropped),
        }
    }
}

impl Legacy {
    fn schedulers_mut(&mut self) -> impl Iterator<Item = &mut PeerSwarmScheduler> + '_ {
        self.swarms
            .values_mut()
            .filter_map(|ls| ls.scheduler.as_mut())
    }

    fn scheduler(&self, swarm: SwarmKey) -> Option<&PeerSwarmScheduler> {
        self.swarms.get(swarm)?.scheduler.as_ref()
    }

    /// The upload capacity the driver knows changed
    /// ([`Runner::set_upload_capacity`](crate::Runner::set_upload_capacity)):
    /// every scheduler takes it into its reading of the upload at once.
    pub(crate) fn upload_hint(&mut self, hint: Option<u64>) {
        for sched in self.schedulers_mut() {
            sched.set_upload_hint(hint);
        }
    }

    /// The runner's upload meter was replaced at `now`: its readings start
    /// over, `blank` what it reads before it has read anything.
    pub(crate) fn meter_started(&mut self, now: Time, blank: CapacityReading) {
        for sched in self.schedulers_mut() {
            sched.start_meter(blank, now);
        }
    }

    /// Whether the node seeds a swarm and allocates its copies by its own
    /// measurements, unless it is pinned: the runner's upload meter is
    /// picked by it.
    pub(crate) fn seeds_adaptively(&self) -> bool {
        self.swarms.values().any(|ls| ls.adaptive)
    }

    /// The runner's clock moved to `now`: the time of the calls that take
    /// none, and of the first weight update.
    pub(crate) fn touch_clock(&mut self, now: Time) {
        self.clock = now;
        if self.next_weight_update.is_nil() {
            self.next_weight_update = now + PEER_QOS_UPDATE_INTERVAL;
        }
    }

    /// Writes one queued data entry (integrity and data) as one payload into
    /// the frame, and returns what it took.
    fn write_channel_data(
        &mut self,
        frame: &mut Frame<'_, '_>,
        key: SwarmKey,
        (b, t, pri): (Bin, Time, PeerPriority),
        frame_empty: bool,
    ) -> Result<DataWritten, WriteDataError> {
        let (peer, now) = (frame.peer(), frame.now());
        let Some(sched) = self
            .swarms
            .get_mut(key)
            .and_then(|ls| ls.scheduler.as_mut())
        else {
            return Err(WriteDataError::Dropped);
        };
        if !frame.cx().has_channel(peer, key) {
            return Err(WriteDataError::Dropped);
        }
        let mut q = queues!(self.peers, self.transmit);
        let mut out = FrameOut {
            frame,
            swarm: key,
            written: None,
        };
        let b = sched.write_data_to(peer, b, t, pri, now, &mut out, frame_empty, &mut q)?;
        let w = out.written.unwrap_or_default();
        if pri == PeerPriority::High {
            sched.note_pushed_bytes(peer, b, w.bytes, now);
        }
        Ok(w)
    }

    /// Starts the write cycles of the peers whose held HAVEs are due (all of
    /// them at the tick, which makes every HAVE due), and keeps the earliest
    /// of the rest.
    fn release_held_haves(&mut self, cx: &mut Cx<'_>, now: Time, tick: bool) {
        if self.next_hold.is_nil() || (!tick && now < self.next_hold) {
            return;
        }
        self.next_hold = Time::NIL;
        for (key, p) in self.peers.iter_mut() {
            let Wake::At(t) = p.wake else { continue };
            if tick || t <= now {
                p.wake = Wake::Now;
                cx.legacy_core().events.transmit.insert(key);
            } else if self.next_hold.is_nil() || t < self.next_hold {
                self.next_hold = t;
            }
        }
    }

    /// Wakes the peers whose answers the answer gate held back, once it
    /// admits answers again.
    fn reopen(&mut self, cx: &mut Cx<'_>, now: Time) {
        self.reopen_into(now);
        cx.legacy_core().events.transmit.append(&mut self.transmit);
    }

    /// [`Self::reopen`] into the frame's transmits.
    fn reopen_into(&mut self, now: Time) {
        if self.held.is_empty() || !answer_gate::admits(&mut self.peers, &mut self.answer_rate, now)
        {
            return;
        }
        for peer in core::mem::take(&mut self.held) {
            if let Some(p) = self.peers.get_mut(peer)
                && !p.queue(PeerPriority::Scavenger).is_empty()
                && p.wake != Wake::Now
            {
                p.wake = Wake::Now;
                self.transmit.insert(peer);
            }
        }
    }

    /// The tick of the answers' pace ([`crate::swarm_controller::legacy::answer_gate`]): reads the
    /// links' queueing excess and how long the oldest push queued for each
    /// peer pushed to within a span has waited, and taps the rate and
    /// reading when they change.
    fn pace_answers(&mut self, cx: &mut Cx<'_>) {
        let now = cx.now();
        let mut waits = core::mem::take(&mut self.push_waits);
        waits.clear();
        for p in self.peers.values_mut() {
            if !p.pushed.is_nil() && now - p.pushed < answer_gate::STANDING_SPAN {
                let oldest = p.queue_mut(PeerPriority::High).front_time();
                waits.push(oldest.map_or(Duration::ZERO, |t| (now - t).max(Duration::ZERO)));
            }
        }
        self.answer_rate.update(now, cx.paths(), &mut waits);
        self.push_waits = waits;
        if self.requests {
            let (rate, reading) = (self.answer_rate.rate(), self.answer_rate.reading());
            let engaged = self.answer_rate.engaged();
            for sched in self.schedulers_mut() {
                sched.seed_answer_rate(rate, reading, engaged, now);
            }
        }
        let tapped = (self.answer_rate.rate(), self.answer_rate.reading());
        if self.tap_level == TapLevel::All && self.tapped_rate != Some(tapped) {
            self.tapped_rate = Some(tapped);
            cx.tap(TapEvent {
                swarm: None,
                peer: None,
                kind: TapKind::AnswerRate {
                    rate: tapped.0,
                    reading: tapped.1,
                },
            });
        }
    }

    /// Releases push-expected chunks whose deadline passed to pull.
    fn expire_push(&mut self, cx: &mut Cx<'_>) {
        let now = cx.now();
        for ls in self.swarms.values_mut() {
            let Some(sched) = ls.scheduler.as_mut() else {
                continue;
            };
            if sched.next_push_deadline().is_some_and(|d| d <= now) {
                let mut q = queues!(self.peers, cx.legacy_core().events.transmit);
                sched.expire_push(now, &mut q);
            }
        }
    }

    /// Recomputes the weights at once when a hybrid seed under
    /// [`SeedQos::ByAllocation`](crate::SeedQos::ByAllocation) changed its
    /// subscribers, so its uplink shares follow its pushes.
    fn refresh_seed_weights(&mut self, cx: &mut Cx<'_>) {
        let mut changed = false;
        for sched in self.schedulers_mut() {
            changed |= sched.take_seed_weights_changed();
        }
        if changed {
            self.update_peer_weights(cx);
        }
    }

    /// Upload weight in proportion to the useful data the peer sends us,
    /// between [`MIN_PEER_QOS_WEIGHT`] and [`MAX_PEER_QOS_WEIGHT`]. Only
    /// data that verified and was new counts, so junk earns nothing.
    ///
    /// Rates are normalized to the top peer's (it gets the maximum), so
    /// weights keep their spread however many peers contribute. When nobody
    /// sent anything useful in the window (a seed, a pause) every peer gets
    /// the maximum, an equal share. A hybrid seed under
    /// [`SeedQos::ByAllocation`](crate::SeedQos::ByAllocation) gives each
    /// peer at least its share of the streams pushed to it, and the minimum
    /// instead of the maximum when nobody sent anything.
    fn update_peer_weights(&mut self, cx: &mut Cx<'_>) {
        let mut seed_weights = BTreeMap::new();
        let mut seeding = false;
        for ls in self.swarms.values() {
            if let Some(sched) = ls.scheduler.as_ref() {
                seeding |= sched.seed_weights(&mut seed_weights);
            }
        }
        let top = self
            .peers
            .keys()
            .map(|k| cx.useful_rate(k))
            .max()
            .unwrap_or(0);
        for key in self.peers.keys() {
            let weight = if top == 0 {
                if seeding {
                    MIN_PEER_QOS_WEIGHT
                } else {
                    MAX_PEER_QOS_WEIGHT
                }
            } else {
                let rate = u128::from(cx.useful_rate(key));
                (rate * u128::from(MAX_PEER_QOS_WEIGHT) / u128::from(top)) as u64
            };
            let weight = weight
                .max(seed_weights.get(&key).copied().unwrap_or(0))
                .clamp(MIN_PEER_QOS_WEIGHT, MAX_PEER_QOS_WEIGHT);
            cx.set_weight(key, weight);
        }
    }

    /// The forecast log kept for `swarm`, a removed one's included, and its
    /// scheduler.
    fn forecast_logs(
        &mut self,
        swarm: SwarmKey,
    ) -> (Option<&mut ForecastLog>, Option<&mut PeerSwarmScheduler>) {
        match self.swarms.get_mut(swarm) {
            Some(ls) => (Some(&mut ls.forecast_log), ls.scheduler.as_mut()),
            None => (self.removed_logs.get_mut(&swarm), None),
        }
    }

    /// Drops a removed swarm's forecast log once the driver took it all.
    fn forget_removed(&mut self, swarm: SwarmKey) {
        if self
            .removed_logs
            .get(&swarm)
            .is_some_and(ForecastLog::is_empty)
        {
            self.removed_logs.remove(&swarm);
        }
    }

    // --- stats ------------------------------------------------------------

    /// The swarm scheduler's state, while it has channels.
    pub fn swarm_stats(&self, swarm: SwarmKey) -> Option<SwarmSchedulerStats> {
        Some(self.scheduler(swarm)?.stats())
    }

    /// [`Self::swarm_stats`]' counters alone, while the swarm has
    /// channels: cheap enough to read often.
    pub fn swarm_counters(&self, swarm: SwarmKey) -> Option<SwarmCounters> {
        Some(self.scheduler(swarm)?.counters())
    }

    /// The swarm's push/pull state and counters, while it has channels.
    /// See [`scheduler_peer::push`].
    pub fn push_stats(&self, swarm: SwarmKey) -> Option<PushStats> {
        Some(self.scheduler(swarm)?.push_stats())
    }

    /// A hybrid seed's view of its neighbours, while it has channels.
    pub fn seed_allocation(&self, swarm: SwarmKey, now: Time) -> Option<SeedAllocationStats> {
        self.scheduler(swarm)?.seed_allocation(now)
    }

    /// The channel's scheduler state, while it runs.
    pub fn channel_stats(&self, peer: PeerKey, swarm: SwarmKey) -> Option<ChannelSchedulerStats> {
        let sched = self.scheduler(swarm)?;
        Some(ChannelSchedulerStats {
            silent: sched.silent(peer, self.clock),
            subscribed: sched.subscribed(peer),
            ..sched.channel_stats(peer)?
        })
    }

    /// The peer's queue state.
    pub fn peer_stats(&self, peer: PeerKey) -> Option<PeerStats> {
        self.peers.get(peer).map(QueuedPeer::stats)
    }

    // --- logs -------------------------------------------------------------

    /// Turns every swarm's forecast log on or off (it starts off): each
    /// sample of a neighbour's announcement lag, with the estimate it
    /// updates as it stood ([`LagForecast`]), kept until
    /// [`Self::take_forecasts`]. It changes no decision.
    pub fn set_forecasts(&mut self, on: bool) {
        self.forecasts = on;
        for sched in self.schedulers_mut() {
            sched.set_forecasts(on);
        }
    }

    /// Turns every swarm's request log on or off (it starts off): when
    /// each HAVE first announced each chunk on each channel
    /// ([`HaveRecord`], [`Self::take_haves`]), and each request the request
    /// round makes, with what it knew of the chunk, the rivals it weighed
    /// and how it ended ([`RequestRecord`], [`Self::take_requests`]); the
    /// held log too ([`Self::take_held`]); and in a swarm the node seeds,
    /// the seed log ([`crate::swarm_controller::legacy::scheduler_peer::seed_log`]): its decisions
    /// about its neighbours and what became of each chunk it sent, kept
    /// until [`Self::take_seed_log`]. It changes no decision.
    pub fn set_request_log(&mut self, on: bool) {
        self.requests = on;
        for sched in self.schedulers_mut() {
            sched.set_request_log(on);
        }
    }

    /// Turns every swarm's parent log on or off (it starts off): each
    /// change of a hybrid stream's open parent ([`ParentChange`]), kept
    /// until [`Self::take_parent_changes`]. A change carries no time: the
    /// driver stamps it with the time of the call it came in, so it takes
    /// them after each call (or batch of calls at one time) that may change
    /// a parent, and before it removes a peer it names. It changes no
    /// decision.
    pub fn set_parent_log(&mut self, on: bool) {
        self.parents = on;
        if !on {
            self.parent_log = ParentLog::default();
        }
        for sched in self.schedulers_mut() {
            sched.set_parent_log(on);
        }
    }

    /// With the request log on, the swarm's chunks HAVEs announced since
    /// the last call, and how many its cap ([`crate::FORECAST_CAP`]) left
    /// out. The log outlives the swarm's schedulers and the swarm.
    pub fn take_haves(&mut self, swarm: SwarmKey) -> (Vec<HaveRecord>, u64) {
        let (kept, sched) = self.forecast_logs(swarm);
        let mut out = kept
            .map(|l| {
                (
                    std::mem::take(&mut l.haves),
                    std::mem::take(&mut l.haves_lost),
                )
            })
            .unwrap_or_default();
        if let Some(s) = sched {
            let (log, lost) = s.take_haves();
            out.0.extend(log);
            out.1 += lost;
        }
        self.forget_removed(swarm);
        out
    }

    /// With the request log on, the swarm's requests that ended since the
    /// last call, and how many its cap ([`crate::FORECAST_CAP`] rows, a
    /// request's and its rivals') left out. The log outlives the swarm's
    /// schedulers, whose open requests end closed as they go, and the
    /// swarm.
    pub fn take_requests(&mut self, swarm: SwarmKey) -> (Vec<RequestRecord>, u64) {
        let now = self.clock;
        let (kept, sched) = self.forecast_logs(swarm);
        let mut out = kept
            .map(|l| {
                (
                    std::mem::take(&mut l.requests),
                    std::mem::take(&mut l.requests_lost),
                )
            })
            .unwrap_or_default();
        if let Some(s) = sched {
            let (log, lost) = s.take_requests(false, now);
            out.0.extend(log);
            out.1 += lost;
        }
        self.forget_removed(swarm);
        out
    }

    /// With the request log on, the seed log of a swarm this node seeds
    /// since the last call ([`SeedLogTake`]): its decisions about its
    /// neighbours and what became of each chunk it pushed or answered, and
    /// how many records its caps left out. The log outlives the swarm's
    /// schedulers, whose pushes still queued end closed as they go, and the
    /// swarm.
    pub fn take_seed_log(&mut self, swarm: SwarmKey) -> SeedLogTake {
        let now = self.clock;
        let (kept, sched) = self.forecast_logs(swarm);
        let mut out = kept.map(|l| l.seed.take()).unwrap_or_default();
        if let Some(s) = sched {
            out.extend(s.take_seed_log(false, now));
        }
        self.forget_removed(swarm);
        out
    }

    /// The stored chunks the held log's bound left out since the last call
    /// ([`Self::take_held`]).
    pub fn take_held_lost(&mut self, swarm: SwarmKey) -> u64 {
        let (kept, sched) = self.forecast_logs(swarm);
        let mut n = kept.map_or(0, |l| std::mem::take(&mut l.held_lost));
        if let Some(s) = sched {
            n += s.take_held_lost();
        }
        self.forget_removed(swarm);
        n
    }

    /// Every swarm's parent changes since the last call, in order within a
    /// swarm, and how many the caps ([`crate::PARENT_LOG_CAP`]) left out.
    /// The log outlives the swarms' schedulers, which go with their last
    /// channels, and the swarms.
    pub fn take_parent_changes(&mut self) -> (Vec<ParentChange>, u64) {
        let mut out = (Vec::new(), 0);
        self.parent_log.take_into(&mut out);
        for sched in self.schedulers_mut() {
            sched.take_parent_log().take_into(&mut out);
        }
        out
    }

    /// With the forecast or the request log on, the swarm's chunks stored
    /// since the last call, each with the time it was: when this node
    /// first held it, the truth its neighbours' forecasts aim at, a seed's
    /// own writes included (those before its first channel too), with its
    /// timeline here ([`Held`]). It changes no decision. The log outlives
    /// the swarm's schedulers, which go with its last channel, and the
    /// swarm.
    pub fn take_held(&mut self, swarm: SwarmKey) -> Vec<Held> {
        let (kept, sched) = self.forecast_logs(swarm);
        let mut out = kept
            .map(|l| std::mem::take(&mut l.held))
            .unwrap_or_default();
        if let Some(s) = sched {
            out.extend(s.take_held());
        }
        self.forget_removed(swarm);
        out
    }

    /// The swarm's forecast log since the last call, and how many samples
    /// its cap ([`crate::FORECAST_CAP`]) left out (stored chunks' are
    /// [`Self::take_held_lost`]'s). The log outlives the swarm's schedulers and
    /// the swarm.
    pub fn take_forecasts(&mut self, swarm: SwarmKey) -> (Vec<LagForecast>, u64) {
        let (kept, sched) = self.forecast_logs(swarm);
        let mut out = kept.map(ForecastLog::take_forecasts).unwrap_or_default();
        if let Some(s) = sched {
            let (log, lost) = s.take_forecasts();
            out.0.extend(log);
            out.1 += lost;
        }
        self.forget_removed(swarm);
        out
    }

    // --- settings ---------------------------------------------------------

    /// Scales every swarm's utilization targets, admission's, shedding's and
    /// an adaptive seed's budget's, by `margin` (1 at first), each capped
    /// ([`UtilizationTargets::scaled`]). [`Runner::set_utilization_margin`]
    /// sets it with the uplink meter's share of the budget.
    ///
    /// [`Runner::set_utilization_margin`]: crate::Runner::set_utilization_margin
    pub fn set_utilization_margin(&mut self, margin: f64) {
        self.targets = UtilizationTargets::scaled(margin);
        let targets = self.targets;
        for sched in self.schedulers_mut() {
            sched.set_utilization_targets(targets);
        }
    }

    /// The utilization targets every swarm goes by.
    pub fn utilization_targets(&self) -> UtilizationTargets {
        self.targets
    }

    #[cfg(test)]
    pub(crate) fn scheduler_of(&self, swarm: SwarmKey) -> Option<&PeerSwarmScheduler> {
        self.scheduler(swarm)
    }

    #[cfg(test)]
    pub(crate) fn kept_removed_logs(&self) -> usize {
        self.removed_logs.len()
    }

    #[cfg(test)]
    pub(crate) fn queued_peer_mut(&mut self, peer: PeerKey) -> Option<&mut QueuedPeer> {
        self.peers.get_mut(peer)
    }

    #[cfg(test)]
    pub(crate) fn held_len(&self) -> usize {
        self.held.len()
    }
}

/// The legacy controller with the runner around it
/// ([`Runner::legacy_mut`](crate::Runner::legacy_mut)): its surface, and the
/// calls that change what it queues.
pub struct LegacyMut<'a> {
    pub(crate) legacy: &'a mut Legacy,
    pub(crate) core: &'a mut Core,
    /// The runner's clock.
    pub(crate) now: Time,
}

impl Deref for LegacyMut<'_> {
    type Target = Legacy;

    fn deref(&self) -> &Legacy {
        self.legacy
    }
}

impl DerefMut for LegacyMut<'_> {
    fn deref_mut(&mut self) -> &mut Legacy {
        self.legacy
    }
}

impl LegacyMut<'_> {
    /// Subscribes to `stream` from `peer` from `start` (a STREAM_REQUEST).
    /// Outside [`PushMode::Hybrid`] the peer becomes the stream's source at
    /// once, and the bins of the stream it announced are left to it. In
    /// `Hybrid` this is a manual graft: the request goes out at once, and
    /// the peer becomes the stream's parent when it opens the stream.
    /// [`RunnerError::HandshakePending`] until the peer's handshake arrived
    /// on the channel.
    pub fn request_stream(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        stream: Stream,
        start: Bin,
    ) -> Result<(), RunnerError> {
        let Legacy { swarms, peers, .. } = &mut *self.legacy;
        let ls = swarms.get_mut(swarm).ok_or(RunnerError::UnknownSwarm)?;
        let sched = ls.scheduler.as_mut().ok_or(RunnerError::UnknownSwarm)?;
        if sched.channels.contains_key(&peer) && !sched.handshake_received(peer) {
            return Err(RunnerError::HandshakePending);
        }
        if !sched.do_stream_sub(peer, stream, start) {
            return Err(ControlError::InvalidStream(stream).into());
        }
        // Hybrid: the request is written at once.
        let mut q = queues!(*peers, self.core.events.transmit);
        if sched.push_stats().mode == PushMode::Hybrid {
            q.enqueue_now(peer, swarm);
        } else {
            q.enqueue(peer, swarm);
        }
        Ok(())
    }

    /// Cancels a stream subscription (a STREAM_CANCEL); in
    /// [`PushMode::Hybrid`] a manual prune.
    pub fn cancel_stream(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        stream: Stream,
    ) -> Result<(), RunnerError> {
        let now = self.now;
        let Legacy { swarms, peers, .. } = &mut *self.legacy;
        let ls = swarms.get_mut(swarm).ok_or(RunnerError::UnknownSwarm)?;
        let sched = ls.scheduler.as_mut().ok_or(RunnerError::UnknownSwarm)?;
        let rs = self
            .core
            .swarms
            .get(swarm)
            .ok_or(RunnerError::UnknownSwarm)?;
        let mut q = queues!(*peers, self.core.events.transmit);
        if !sched.cancel_stream_sub(peer, stream, &rs.swarm, now, &mut q) {
            return Err(ControlError::InvalidStream(stream).into());
        }
        q.enqueue(peer, swarm);
        Ok(())
    }

    /// Fixes the peers a hybrid seed pushes each stream to, one list per
    /// stream; `None` lifts the pin. While pinned, the seed accepts a
    /// stream's STREAM_REQUESTs from its listed peers only, closes its
    /// other subscribers and sheds none: an experiment's fixed allocation.
    /// The pin outlives the swarm's channels.
    pub fn pin_seed_allocation(
        &mut self,
        swarm: SwarmKey,
        pin: Option<Vec<Vec<PeerKey>>>,
    ) -> Result<(), RunnerError> {
        let now = self.now;
        let Legacy { swarms, peers, .. } = &mut *self.legacy;
        let ls = swarms.get_mut(swarm).ok_or(RunnerError::UnknownSwarm)?;
        ls.seed_pin = pin.clone();
        if let Some(sched) = ls.scheduler.as_mut() {
            let mut q = queues!(*peers, self.core.events.transmit);
            sched.pin_allocation(pin, now, &mut q);
        }
        Ok(())
    }
}
