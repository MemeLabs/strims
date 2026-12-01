// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The sans-IO multi-peer driver surface. The [`Runner`] owns the swarms,
//! the peers, a scheduler per swarm while it has channels, and a channel
//! (integrity verifier, message counters, transfer metrics) per peer and
//! swarm, all addressed by keys. It does no I/O and reads no clock: every
//! call that depends on time takes `now`.
//!
//! [`Runner`]'s docs give the contract a driver must honour.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::{Deref, DerefMut};

use slotmap::SlotMap;
use strims_base::hash::IndexMap;
use strims_base::path::{PathReading, PathSample};
use strims_base::rng::{DetRng, fork};
use strims_base::stats::Sma;
use strims_base::time::{Duration, Stamp, Time};
use strims_binmap::Bin;

use crate::answer_gate::{self, AnswerRate};
use crate::channel::{ChannelMetrics, HandshakeError, MeteredWriter, validate_handshake};
use crate::codec::{self, FrameReader, Message, Reader, ReaderConfig, Stream};
use crate::epoch::EpochError;
use crate::integrity::ChannelVerifier;
use crate::meter_obs::Class;
use crate::options::{PushMode, SchedulingMethod, SeedAllocation, SwarmOptions};
use crate::peer::{
    MetricsSnapshot, PeerMetricsSnapshot, PeerStats, Queues, RunnerPeer, TransferMetrics, Wake,
};
use crate::push_read::{FRAME_HEADER_LEN, FrameMark, PushReadOutcome, PushReadReport};
use crate::queue_delay;
use crate::scheduler::PeerPriority;
use crate::scheduler_peer::log::{HaveRecord, Held, RequestRecord};
use crate::scheduler_peer::push::seed::SeedAllocationStats;
use crate::scheduler_peer::push::{ParentChange, ParentLog, PushStats, UploadInfo};
use crate::scheduler_peer::seed_log::{SeedLog, SeedLogTake};
use crate::scheduler_peer::{
    ChannelSchedulerStats, FORECAST_CAP, LagForecast, PeerSwarmScheduler, SchedulerError,
    StreamOpenOutcome, SwarmCounters, SwarmSchedulerStats, WriteDataError,
};
use crate::store::{self, BufferReader, RewindError};
use crate::swarm::{Swarm, SwarmError, SwarmEvent};
use crate::tap::{Tap, TapEvent, TapKind, TapLevel};
use crate::uplink_meter::node::{NodeMeter, SeedLoad, UploadMeterKind};
use crate::writer::Writer;

slotmap::new_key_type! {
    /// A swarm in a [`Runner`].
    pub struct SwarmKey;
    /// A peer in a [`Runner`].
    pub struct PeerKey;
}

/// The runner's clock: scheduler runs and deferred writes happen on this
/// tick.
pub const TICK_INTERVAL: Duration = Duration::from_millis(100);
/// How often the peers' upload weights are recomputed.
pub const PEER_QOS_UPDATE_INTERVAL: Duration = Duration::SECOND;
/// The upload weight of a peer that sends us nothing useful.
pub const MIN_PEER_QOS_WEIGHT: u64 = 50;
/// The upload weight of the peer that sends us the most useful data.
pub const MAX_PEER_QOS_WEIGHT: u64 = 1000;

/// When the transport read a frame ([`Runner::handle_frame`]), by the
/// driver's stamps: none by default, of a driver that takes none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameRead {
    /// The read that brought the frame's first byte ...
    pub started: Option<Stamp>,
    /// ... and the one that completed it: the same for a frame that came
    /// in one read.
    pub read: Option<Stamp>,
    /// The frame's bytes on the link, its header's 4 and its body's.
    pub len: usize,
}

/// Runner errors. An error from [`Runner::handle_frame`] means the peer
/// broke the protocol; see the [driver contract](Runner#driver-contract).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RunnerError {
    #[error("unknown peer")]
    UnknownPeer,
    #[error("unknown swarm")]
    UnknownSwarm,
    /// The peer already runs a channel for this swarm.
    #[error("channel for swarm/peer pair already running")]
    ChannelRunning,
    /// The peer already uses this channel id for another swarm.
    #[error("channel id in use")]
    ChannelInUse,
    /// The peer's handshake hasn't arrived on the channel, so it can't
    /// request streams yet (`ChannelSchedulerStats::handshake_received`).
    #[error("peer handshake pending")]
    HandshakePending,
    /// A decode error in a frame.
    #[error(transparent)]
    Codec(#[from] codec::Error),
    #[error(transparent)]
    Handshake(#[from] HandshakeError),
    /// An epoch whose signature doesn't verify.
    #[error(transparent)]
    Epoch(#[from] EpochError),
    /// A stream index out of range.
    #[error(transparent)]
    Scheduler(#[from] SchedulerError),
    #[error(transparent)]
    Swarm(#[from] SwarmError),
}

/// What [`Runner::rewind`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rewind {
    /// The reader moved: its next read starts at this stream offset, the
    /// start of the chunk holding the offset asked for.
    Done(u64),
    /// The swarm fetches the chunks from the offset's on, or waits for its
    /// first read position: call again at the swarm's next
    /// [`Event::Readable`].
    Pending,
}

/// Notifications for the driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The swarm's local readers may have data, an error or a new offset.
    Readable(SwarmKey),
    /// The peer started a write cycle: poll its frames (set the vnic
    /// writer's backlog).
    Transmit(PeerKey),
    /// The peer's upload weight changed: set its writer's weight.
    QosWeight { peer: PeerKey, weight: u64 },
}

/// The channel layer for one peer and swarm.
#[derive(Debug)]
struct Channel {
    /// Our channel id: the peer's frames for this swarm carry it.
    id: u64,
    /// The peer's channel id: our frames carry it.
    peer_channel: u64,
    reader_config: ReaderConfig,
    verifier: ChannelVerifier,
    metrics_in: ChannelMetrics,
    metrics_out: ChannelMetrics,
    read: TransferMetrics,
    write: TransferMetrics,
}

/// A swarm and the state that exists while it has channels.
#[derive(Debug)]
struct RunnerSwarm {
    swarm: Swarm,
    /// Exists while the swarm has channels.
    scheduler: Option<PeerSwarmScheduler>,
    channels: IndexMap<PeerKey, Channel>,
    /// A hybrid seed's pinned allocation, given to each new scheduler.
    seed_pin: Option<Vec<Vec<PeerKey>>>,
    /// The push rate its subscriptions committed at the last tick.
    committed: f64,
    /// The forecast log of the swarm's schedulers that went with its last
    /// channel, and the chunks stored while it had none, until the driver
    /// takes it.
    forecast_log: ForecastLog,
}

/// A forecast or request log ([`Runner::set_forecasts`],
/// [`Runner::set_request_log`]) the runner keeps for the driver once the
/// scheduler that recorded it went, or while the swarm has none: its
/// samples, its stored chunks, its HAVEs' chunks and its ended requests
/// (the scheduler's open ones end closed as it goes), and how many of each
/// the caps left out. Bound: [`FORECAST_CAP`] of each, past which they're
/// counted lost.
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
    /// The seed log ([`Runner::take_seed_log`]), bound by its own caps.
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

#[derive(Debug, Default)]
struct Events {
    /// Bound: one per swarm.
    readable: BTreeSet<SwarmKey>,
    /// Bound: one per peer.
    transmit: BTreeSet<PeerKey>,
    /// Bound: one per peer.
    weights: BTreeMap<PeerKey, u64>,
}

/// The node's upload, for push admission control (runs while any swarm is
/// in [`PushMode::Hybrid`]): bytes written, and the time during which data
/// was queued to send. Bytes over busy time is the capacity, provided the
/// driver drains queued data as fast as the link allows. A driver that
/// queues data further on (a rate limit's burst, kernel socket buffers)
/// hides that time, and the reading runs high; one that holds a peer's data
/// back for that peer alone makes it read low. The driver's hint, when it
/// has one, bounds it. The queueing delay below the runner, from the
/// driver's measure of the peers' links ([`queue_delay`](crate::queue_delay)),
/// shows the time those further queues hold data.
///
/// An adaptive seed's budget reads a second busy time, without the time
/// data was queued only for peers whose links hold it back
/// ([`holds_back`]): one child on a narrow downlink, or one that reads
/// slowly, would read as a full uplink and cut every holder's copy. The
/// rest of the scheduler reads the whole busy time.
///
/// The driver can have the [uplink meter](crate::uplink_meter) run beside it,
/// and a seed's budget read that one in its place ([`UploadMeterKind`]).
#[derive(Debug)]
struct UploadMeter {
    busy_since: Option<Time>,
    /// Busy nanoseconds; 2 s in 100 ms intervals ...
    busy: Sma,
    /// ... and the last 300 ms, and the last 300 ms during which pushes were
    /// queued.
    busy_recent: Sma,
    push_busy_recent: Sma,
    /// Since when pushes were queued, as `busy_since` for any data.
    push_since: Option<Time>,
    /// Busy nanoseconds with data queued for a peer whose link doesn't
    /// hold it back; the same window, and since when, as `busy_since`.
    budget_busy: Sma,
    budget_since: Option<Time>,
    /// Bytes written; the same window.
    bytes: Sma,
    /// The capacity the driver knows ([`Runner::set_upload_capacity`]).
    hint: Option<u64>,
    /// The queueing delay at the last tick, and the links' latest excess
    /// then (their latest round trips, not their recent least).
    queue_delay: Option<Duration>,
    latest_delay: Option<Duration>,
    /// Scratch for the peers' excesses. Bound: one per peer.
    excesses: Vec<Duration>,
    /// `latest_delay` at each tick of the last [`LATEST_FLOOR_SPAN`].
    /// Bound: the ticks of that span.
    latest_history: VecDeque<(Time, Duration)>,
    /// The delivery rates of the links that `latest_delay` reads, summed.
    delivered: f64,
    /// The links' delivery rates summed, at the last tick a queue stood
    /// below the runner (one of the node's own, or a sample that raises
    /// it: [`APP_LIMITED_QUEUED`]), and when ...
    drained: Option<(f64, Time)>,
    /// ... and whether one stood at the last tick.
    standing: bool,
    /// The largest write rate since it was set, and when: a newer one, or
    /// any once it is [`PEAK_SPAN`] old, replaces it.
    written_peak: Option<(f64, Time)>,
}

/// While a queue stands below the runner the uplink delivers all it can:
/// the links' delivery rates, which the driver measures from their probes'
/// echoes, sum to its capacity. A queue reads as standing at this delay.
const DRAIN_QUEUE: Duration = Duration::from_millis(50);
/// Without a standing queue since, the delivered rate is a floor: the
/// reading grows by this share of it per [`DRAIN_PROBE_PERIOD`], as BBR
/// probes for more bandwidth, until a queue stands again.
const DRAIN_PROBE: f64 = 0.25;
const DRAIN_PROBE_PERIOD: Duration = Duration::from_secs(10);
/// A queue that stands below the runner while nothing waited in it lately
/// and the node's links hold less than this of its own data (bytes in
/// flight beyond what their paths hold at their bases) isn't the node's:
/// a competing flow on its uplink, or its peers' queues on the echoes'
/// way back. Its links then delivered what the node had to send, not what
/// the uplink holds, so such a sample never lowers the reading, as BBR
/// takes an application-limited sample only when it raises its estimate.
/// A node that read its demand as its capacity paced its answers to it,
/// and its requesters timed out on it.
const APP_LIMITED_QUEUED: u64 = 16 * 1024;
/// Whether a delivered rate measured under a standing queue becomes the
/// meter's drained reading: while the node's own data waited (in the
/// runner lately, or [`APP_LIMITED_QUEUED`] below it), and otherwise only
/// when it raises the reading.
fn takes_drained(drained: Option<f64>, delivered: f64, waited: bool, own_queued: u64) -> bool {
    delivered > 0.0
        && (waited || own_queued >= APP_LIMITED_QUEUED || drained.is_some_and(|d| delivered >= d))
}

/// Whether `link` holds back the data queued for its peer, `queued_for`
/// without a break, rather than the uplink: it carries under
/// [`HELD_SHARE`] of the largest window (delivery rate times base round
/// trip) of the node's other links, `best` the two largest across all its
/// links, while a queue stands on it, its latest or recent round trip
/// [`HELD_QUEUE`] over its base. TCP shares a bottleneck by window, so
/// links of every round trip that wait on a full uplink carry windows of
/// about one size; one that carries much less waits on its own path: a
/// narrow downlink, or a peer that reads slowly. A peer that reads slowly
/// or delays its echoes leaves out only its own data. One that reads fast
/// raises the best window, which leaves out at most the data of links that
/// carry under half of it under a standing queue, and only from the seed's
/// budget: the window and shedding read the whole busy time.
fn holds_back(link: Option<PathReading>, queued_for: Duration, best: [f64; 2]) -> bool {
    let Some(r) = link else {
        return false;
    };
    let w = window(Some(r));
    let other = if w >= best[0] { best[1] } else { best[0] };
    queued_for >= HELD_SPAN
        && w < HELD_SHARE * other
        && r.base.is_some()
        && (r.latest_excess() >= HELD_QUEUE || r.excess().is_some_and(|e| e >= HELD_QUEUE))
}

/// A link's window: its delivery rate times its base round trip, in bytes.
fn window(link: Option<PathReading>) -> f64 {
    link.map_or(0.0, |r| {
        r.rate.unwrap_or(0) as f64 * r.base.map_or(0.0, |b| b.as_secs_f64())
    })
}

/// See [`holds_back`].
const HELD_SHARE: f64 = 0.5;
const HELD_QUEUE: Duration = Duration::from_millis(50);
/// A link holds back only data queued this long without a break: a burst
/// queues data for every peer it goes to, and they drain one by one; a
/// light link's few answers wait less.
const HELD_SPAN: Duration = Duration::from_millis(500);

/// How long the least of the links' latest excesses counts
/// ([`UploadInfo::latest_floor`]).
const LATEST_FLOOR_SPAN: Duration = Duration::SECOND;

/// The bytes a second of hybrid answers a peer silent in every swarm we
/// share takes ([`SILENT`](crate::scheduler_peer::push::SILENT)): a chunk
/// or two a neighbour, enough for a starving viewer's first chunks, after
/// which it announces them, and next to nothing of a stream for one that
/// gives nothing back.
pub const SILENT_ANSWERS: u64 = 8 * 1024;

/// How long the meter holds its largest write rate
/// ([`UploadInfo::written_peak`]).
const PEAK_SPAN: Duration = Duration::from_secs(10);

impl UploadMeter {
    fn new() -> UploadMeter {
        UploadMeter {
            busy_since: None,
            busy: Sma::new(20, Duration::from_millis(100), Time::EPOCH),
            busy_recent: Sma::new(3, Duration::from_millis(100), Time::EPOCH),
            push_busy_recent: Sma::new(3, Duration::from_millis(100), Time::EPOCH),
            push_since: None,
            budget_busy: Sma::new(20, Duration::from_millis(100), Time::EPOCH),
            budget_since: None,
            bytes: Sma::new(20, Duration::from_millis(100), Time::EPOCH),
            hint: None,
            queue_delay: None,
            latest_delay: None,
            excesses: Vec::new(),
            latest_history: VecDeque::new(),
            delivered: 0.0,
            drained: None,
            standing: false,
            written_peak: None,
        }
    }

    /// Takes the node's queueing delay from the peers' links.
    fn update_queue_delay(&mut self, peers: &SlotMap<PeerKey, RunnerPeer>, now: Time) {
        self.excesses.clear();
        self.excesses
            .extend(peers.values().filter_map(|p| p.link_path?.excess()));
        self.queue_delay = queue_delay::aggregate(&mut self.excesses);
        self.latest_delay = strims_base::path::latest_excess(
            peers.values().filter_map(|p| p.link_path),
            now,
            &mut self.excesses,
        );
        if let Some(d) = self.latest_delay {
            self.latest_history.push_back((now, d));
        }
        while self
            .latest_history
            .front()
            .is_some_and(|&(t, _)| now - t > LATEST_FLOOR_SPAN)
        {
            self.latest_history.pop_front();
        }
        self.delivered = peers
            .values()
            .filter_map(|p| p.link_path)
            .filter(|r| r.age(now) <= strims_base::path::LATEST_MAX_AGE)
            .filter_map(|r| r.rate)
            .sum::<u64>() as f64;
        self.standing = self.queue_delay.is_some_and(|d| d >= DRAIN_QUEUE);
        if self.standing {
            let delivered: u64 = peers.values().filter_map(|p| p.link_path?.rate).sum();
            let own: u64 = peers.values().filter_map(|p| p.link_path?.queued).sum();
            let waited = self.busy.rate(Duration::SECOND, now) > 0;
            let drained = self.drained.map(|(d, _)| d);
            if takes_drained(drained, delivered as f64, waited, own) {
                self.drained = Some((delivered as f64, now));
            }
        }
    }

    /// Accounts the time since the last call as busy if data was queued
    /// then, and records whether data is queued now (`budget`: for a peer
    /// whose link doesn't hold it back).
    fn observe(&mut self, now: Time, backlog: bool, budget: bool, pushes: bool) {
        if let Some(t) = self.busy_since {
            let d = (now - t).as_nanos();
            if d > 0 {
                self.busy.add(d as u64, now);
                self.busy_recent.add(d as u64, now);
            }
        }
        if let Some(t) = self.budget_since {
            let d = (now - t).as_nanos();
            if d > 0 {
                self.budget_busy.add(d as u64, now);
            }
        }
        self.budget_since = budget.then_some(now);
        if let Some(t) = self.push_since {
            let d = (now - t).as_nanos();
            if d > 0 {
                self.push_busy_recent.add(d as u64, now);
            }
        }
        self.busy_since = backlog.then_some(now);
        self.push_since = pushes.then_some(now);
    }

    fn info(&mut self, now: Time) -> UploadInfo {
        let busy = self.busy.rate(Duration::SECOND, now) as f64 / 1e9;
        let budget_busy = self.budget_busy.rate(Duration::SECOND, now) as f64 / 1e9;
        let busy_recent = self.busy_recent.rate(Duration::SECOND, now) as f64 / 1e9;
        let push_busy_recent = self.push_busy_recent.rate(Duration::SECOND, now) as f64 / 1e9;
        let rate = self.bytes.rate(Duration::SECOND, now);
        match self.written_peak {
            Some((peak, at)) if now - at <= PEAK_SPAN && peak > rate as f64 => {}
            _ => self.written_peak = Some((rate as f64, now)),
        }
        UploadInfo {
            written_peak: self.written_peak.map_or(0.0, |(peak, _)| peak),
            rate,
            busy: busy.clamp(0.0, 1.0),
            budget_busy: Some(budget_busy.clamp(0.0, 1.0)),
            busy_recent: busy_recent.clamp(0.0, 1.0),
            push_busy_recent: push_busy_recent.clamp(0.0, 1.0),
            hint: self.hint,
            others: 0.0,
            queue_delay: self.queue_delay,
            latest_delay: self.latest_delay,
            latest_floor: self.latest_history.iter().map(|&(_, d)| d).min(),
            delivered: self.delivered,
            drained: self.drained.map(|(c, at)| {
                c * (1.0
                    + DRAIN_PROBE * (now - at).as_secs_f64() / DRAIN_PROBE_PERIOD.as_secs_f64())
            }),
            draining: self.standing && self.drained.is_some_and(|(_, at)| at == now),
            metered: None,
        }
    }
}

/// Channel state, for diagnostics and tests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelStats {
    pub scheduler: ChannelSchedulerStats,
    pub inbound: ChannelMetrics,
    pub outbound: ChannelMetrics,
}

/// Every channel's message counters summed, closed channels' included
/// ([`Runner::channel_totals`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChannelTotals {
    pub inbound: ChannelMetrics,
    pub outbound: ChannelMetrics,
}

impl ChannelTotals {
    /// Adds `o`'s counters to these.
    pub fn merge(&mut self, o: &ChannelTotals) {
        self.inbound.merge(&o.inbound);
        self.outbound.merge(&o.outbound);
    }
}

/// The ppspp runner: one per node, driven by frames in and out, a clock
/// and events.
///
/// # Driver contract
///
/// The driver owns the transport (one writer per peer, with a backlog flag
/// and a weight for its share of the uplink) and must:
///
/// - **Peers.** Call [`Runner::add_peer`] when a transport peer appears
///   and [`Runner::remove_peer`] when it goes. `add_peer` queues the peer's
///   initial [`Event::QosWeight`]; drain events before the peer's writer
///   carries data, or it runs at the transport's default weight until the
///   next update.
/// - **Channels.** Call [`Runner::run_swarm`] with the channel ids agreed
///   with the peer out of band (the peer's frames carry `channel`, ours
///   carry `peer_channel`) and [`Runner::stop_swarm`] when it closes. A
///   peer runs at most one channel per swarm, and a channel id names one
///   swarm per peer.
/// - **Ingress.** Pass every frame body from the peer to
///   [`Runner::handle_frame`], with when the transport read the frame
///   ([`FrameRead`]). Payloads for unknown channels are skipped.
///   An error means the peer broke the protocol: the messages before it
///   were handled and the rest of the frame was dropped. Stop that peer's
///   channels (each of [`Runner::peer_swarms`]) or remove it; the runner
///   keeps them running otherwise.
/// - **Egress.** On [`Event::Transmit`], mark the peer's writer as having
///   a backlog. For each frame the transport can send, call
///   [`Runner::poll_transmit`] with the frame's body buffer and keep the
///   backlog while [`Runner::wants_transmit`]. A return of 0 means nothing
///   to send; the next `Transmit` sets the backlog again. The body must fit
///   one chunk plus its integrity messages (about 1.5 KiB for 1 KiB
///   chunks): a chunk that can't fit an empty frame is dropped and must be
///   fetched elsewhere.
/// - **Timers.** Call [`Runner::handle_timeout`] at
///   [`Runner::poll_timeout`]. The runner ticks every [`TICK_INTERVAL`]
///   while any channel runs (request timeouts, restarts, garbage
///   collection, the first read offset, deferred write cycles) and
///   updates upload weights every
///   [`PEER_QOS_UPDATE_INTERVAL`]. In [`PushMode::Hybrid`] it can also
///   return an earlier push deadline. `None` means no channel runs.
///   A hybrid seed under [`SeedQos::ByAllocation`](crate::SeedQos::ByAllocation)
///   also updates them in the call that changed its subscribers (or the
///   next one, after a pin).
/// - **Events.** Drain [`Runner::poll_event`] after every call that takes
///   input or time (`add_peer`, `run_swarm`, `handle_frame`,
///   `handle_timeout`, `write` and the [`SwarmMut`] guard,
///   `request_stream`, `cancel_stream`, `rewind`, `cancel_rewind`):
///   [`Event::Transmit`] sets the
///   peer's backlog, [`Event::QosWeight`] sets its writer's weight
///   ([`MIN_PEER_QOS_WEIGHT`]..=[`MAX_PEER_QOS_WEIGHT`]), and
///   [`Event::Readable`] wakes the swarm's local readers.
/// - **Publishing.** Write through [`Runner::write`] (or
///   [`Runner::swarm_mut`]); new chunks reach the scheduler before the call
///   returns, and their HAVEs go out at the next tick (at once in the eager
///   push modes).
/// - **Reading.** On [`Event::Readable`], read through [`Runner::swarm`]
///   until [`store::Error::WouldBlock`](crate::store::Error::WouldBlock);
///   recover an underrun reader through [`Runner::swarm_mut`]. A reader's
///   offset is unknown until the scheduler sets the first read position.
///   Move a reader back with [`Runner::rewind`], again at each
///   `Readable` while it is [`Rewind::Pending`].
/// - **Paths.** Measure each peer's link as [`strims_base::path`] does
///   (vnic's probes), pass every round trip to [`Runner::on_path_sample`]
///   as it comes, and the reading to [`Runner::set_peer_path`] every pass.
///   With the uplink meter on ([`Runner::set_upload_meter`]), pass what each
///   transport holds unsent to [`Runner::set_peer_unsent`] too, every
///   [`TICK_INTERVAL`] or so while [`Runner::runs_uplink_meter`].
/// - **Clock.** Pass wall-clock time with millisecond precision or better.
///   Peers' clocks may differ: the congestion controllers use only
///   differences of one-way delays.
///
/// Upload weights reward reciprocity: each peer's weight is its rate of
/// verified, new data sent to us, normalized to the top peer's rate and
/// clamped to the weight range. With no useful data in the window every
/// peer gets the maximum.
#[derive(Debug)]
pub struct Runner {
    swarms: SlotMap<SwarmKey, RunnerSwarm>,
    peers: SlotMap<PeerKey, RunnerPeer>,
    rng: DetRng,
    next_tick: Time,
    next_weight_update: Time,
    events: Events,
    /// Scratch for `handle_frame`. Bound: one per channel of the peer.
    touched: Vec<SwarmKey>,
    /// The latest time a call passed (for calls that take none).
    last_now: Time,
    /// Swarms in [`PushMode::Hybrid`]; the upload meter runs while any.
    hybrid_swarms: usize,
    /// The two largest windows of the peers' links ([`window`]); `None`
    /// once a reading or a peer changed since.
    best_windows: Option<[f64; 2]>,
    upload: UploadMeter,
    /// The push rate every swarm's subscriptions committed at the last tick.
    committed: f64,
    /// Lifecycle events; the schedulers keep their own.
    tap: Tap,
    tap_level: TapLevel,
    /// The schedulers keep a forecast log ([`Runner::set_forecasts`]).
    forecasts: bool,
    /// The schedulers keep a request log ([`Runner::set_request_log`]).
    requests: bool,
    /// The schedulers keep a parent log ([`Runner::set_parent_log`]).
    parents: bool,
    /// The parent logs of the schedulers that went, until the driver takes
    /// them. Bound: [`crate::PARENT_LOG_CAP`].
    parent_log: ParentLog,
    /// The forecast logs of removed swarms, until the driver takes them.
    /// Bound: one per swarm removed with a log the driver hasn't taken.
    removed_logs: BTreeMap<SwarmKey, ForecastLog>,
    /// Peers whose hybrid answers the answer gate held back at their last
    /// poll ([`crate::answer_gate`]). Bound: one per peer.
    held: BTreeSet<PeerKey>,
    /// The pace of hybrid answers while a queue stands below the runner.
    answer_rate: AnswerRate,
    /// Scratch for the pushing peers' oldest pushes' waits. Bound: one per
    /// peer.
    push_waits: Vec<Duration>,
    /// The rate and reading last tapped, so a tap marks a change.
    tapped_rate: Option<(u64, Option<Duration>)>,
    /// The closed channels' counters.
    closed: ChannelTotals,
    /// The earliest [`Wake::At`] of a peer whose HAVEs are held (`NIL`
    /// while none is).
    next_hold: Time,
    /// PUSH_READs are on ([`Runner::set_push_read`]), and the frames
    /// handled with them on, which numbers them.
    push_read: bool,
    frames_read: u64,
    /// The uplink meter's kind ([`Runner::set_upload_meter`]), and the meter
    /// while it runs.
    upload_meter: UploadMeterKind,
    uplink: Option<Box<NodeMeter>>,
}

/// Hands a swarm's queued events to its scheduler and the driver. Called
/// after every call that can publish or reset. Without a scheduler, `held`
/// (the runner's forecast log, while it is on) logs the chunks stored.
fn drain_swarm(
    swarm: &mut Swarm,
    mut scheduler: Option<&mut PeerSwarmScheduler>,
    mut held: Option<&mut ForecastLog>,
    key: SwarmKey,
    now: Time,
    q: &mut Queues<'_>,
    readable: &mut BTreeSet<SwarmKey>,
) {
    while let Some(e) = swarm.poll_event() {
        match e {
            SwarmEvent::Reset => {
                if let Some(s) = scheduler.as_deref_mut() {
                    s.reset(now, q);
                }
            }
            SwarmEvent::Published(b) => match scheduler.as_deref_mut() {
                Some(s) => s.consume(b, now, swarm, q),
                None => {
                    if let Some(log) = held.as_deref_mut() {
                        log.stored(b, now);
                    }
                }
            },
            SwarmEvent::Readable => {
                readable.insert(key);
            }
        }
    }
}

/// Handles one channel payload from `peer` behind a `header`-byte header,
/// message by message, stopping at the first error.
#[allow(clippy::too_many_arguments)]
fn handle_payload(
    rs: &mut RunnerSwarm,
    key: SwarmKey,
    peer: PeerKey,
    now: Time,
    header: usize,
    payload: &[u8],
    q: &mut Queues<'_>,
    readable: &mut BTreeSet<SwarmKey>,
) -> Result<(), RunnerError> {
    let RunnerSwarm {
        swarm,
        scheduler,
        channels,
        ..
    } = rs;
    let (Some(ch), Some(sched)) = (channels.get_mut(&peer), scheduler.as_mut()) else {
        return Ok(());
    };

    ch.metrics_in.payload(header);
    // This payload's messages alone, to tell one of HAVEs alone.
    let mut kinds = ChannelMetrics::default();
    for m in Reader::new(ch.reader_config, payload) {
        let m = m?;
        ch.metrics_in.count(&m);
        kinds.count(&m);
        match m {
            Message::Handshake(h) => {
                let o = validate_handshake(swarm, &h.options)?;
                let Some(e) = o.epoch else {
                    continue;
                };
                match swarm.sync_epoch(e.timestamp, e.signature) {
                    Ok(true) => {
                        // A newer epoch: the stream restarted. The store,
                        // verifier and scheduler start over.
                        swarm.reset();
                        drain_swarm(swarm, Some(sched), None, key, now, q, readable);
                    }
                    Ok(false) => {}
                    Err(EpochError::OutOfDate) => continue,
                    Err(e) => return Err(e.into()),
                }
                sched.handle_handshake(peer, o.live_window.unwrap_or(0));
            }
            Message::Restart => sched.handle_restart(peer),
            Message::Data(d) => {
                let n = d.data.len() as u64;
                ch.read.add(n, now);
                if let Some(p) = q.peers.get_mut(peer) {
                    p.read.add(n, now);
                }
                if !sched.expect_data(peer, d.bin) {
                    continue;
                }
                let window_start = swarm.store().store_from();
                // Behind the window (and the backlog) the chunk can't be
                // stored, and behind the verifier's ring its munro's
                // signature won't come again.
                if d.bin.base_right() < window_start.max(swarm.verifier().verifiable_from()) {
                    let m = &mut ch.metrics_in;
                    m.stale_data = m.stale_data.saturating_add(1);
                    m.stale_bytes = m.stale_bytes.saturating_add(n);
                    sched.handle_stale_data(peer, d.bin, d.timestamp, now);
                    continue;
                }
                match swarm.handle_data(&mut ch.verifier, d.bin, d.data, d.zeros) {
                    Ok(published) => {
                        if published.new {
                            let m = &mut ch.metrics_in;
                            m.new_bytes = m.new_bytes.saturating_add(n);
                            if let Some(p) = q.peers.get_mut(peer) {
                                p.useful.add(n, now);
                            }
                        }
                        let signed = swarm.verifier().signed_at(d.bin);
                        drain_swarm(swarm, Some(sched), None, key, now, q, readable);
                        sched.handle_data(
                            peer,
                            d.bin,
                            d.timestamp,
                            signed,
                            true,
                            published.new,
                            now,
                            window_start,
                            q,
                        );
                    }
                    Err(_) => {
                        let m = &mut ch.metrics_in;
                        m.invalid_data = m.invalid_data.saturating_add(1);
                        m.invalid_chunk = m.invalid_chunk.saturating_add(d.bin.base_length());
                        m.invalid_bytes = m.invalid_bytes.saturating_add(n);
                        sched.handle_data(
                            peer,
                            d.bin,
                            d.timestamp,
                            None,
                            false,
                            false,
                            now,
                            window_start,
                            q,
                        );
                    }
                }
            }
            Message::Integrity(i) => swarm.handle_integrity(&mut ch.verifier, i.bin, i.hash),
            Message::SignedIntegrity(i) => swarm.handle_signed_integrity(
                &mut ch.verifier,
                i.bin,
                i.timestamp,
                i.dataless,
                i.signature,
            ),
            // Ignored: a request counts as answered when its data arrives.
            Message::Ack(_) => {}
            Message::Have(h) => {
                if !sched.handle_have(peer, h.bin, now) {
                    ch.metrics_in.rejected = ch.metrics_in.rejected.saturating_add(1);
                }
            }
            Message::Request(r) => {
                let window_start = swarm.store().window_start();
                if !sched.handle_request(peer, r.bin, window_start, now, q) {
                    ch.metrics_in.rejected = ch.metrics_in.rejected.saturating_add(1);
                }
            }
            Message::Cancel(c) => {
                sched.handle_cancel(peer, c.bin, swarm.store().window_start(), now, q)
            }
            Message::Choke => sched.handle_choke(peer, true),
            Message::Unchoke => sched.handle_choke(peer, false),
            Message::Ping(p) => sched.handle_ping(peer, p.nonce),
            Message::Pong(p) => sched.handle_pong(peer, p.nonce, now),
            Message::StreamRequest(s) => {
                let tail = swarm.store().tail();
                if !sched.handle_stream_request(peer, s.stream, s.bin, tail, now, q)? {
                    ch.metrics_in.rejected = ch.metrics_in.rejected.saturating_add(1);
                }
            }
            Message::StreamCancel(s) => sched.handle_stream_cancel(peer, s.stream, now)?,
            Message::StreamOpen(s) => {
                match sched.handle_stream_open(peer, s.stream, s.bin, now, q)? {
                    StreamOpenOutcome::Accepted | StreamOpenOutcome::BeforeHandshake => {}
                    StreamOpenOutcome::Stale => {
                        let m = &mut ch.metrics_in;
                        m.stale_stream_open = m.stale_stream_open.saturating_add(1);
                    }
                    StreamOpenOutcome::Rejected => {
                        ch.metrics_in.rejected = ch.metrics_in.rejected.saturating_add(1);
                    }
                }
            }
            Message::StreamClose(s) => {
                let window_start = swarm.store().window_start();
                sched.handle_stream_close(peer, s.stream, window_start, now, q)?
            }
            Message::Announce(a) => {
                if !sched.handle_announce(peer, a, now) {
                    ch.metrics_in.rejected = ch.metrics_in.rejected.saturating_add(1);
                }
            }
            Message::HavePace(p) => sched.handle_have_pace(peer, p),
            Message::PushRead(r) => match sched.handle_push_read(peer, &r, now) {
                PushReadOutcome::Taken(units) => {
                    if let Some(p) = q.peers.get_mut(peer) {
                        p.keep_push_read(PushReadReport {
                            peer,
                            swarm: key,
                            at: now,
                            units,
                        });
                    }
                }
                PushReadOutcome::Ignored => {}
                PushReadOutcome::Refused => {
                    ch.metrics_in.rejected = ch.metrics_in.rejected.saturating_add(1);
                }
            },
            // The reader stops at End.
            Message::End => {}
        }
    }
    if kinds.only_haves() {
        ch.metrics_in.have_only_payloads += 1;
    }
    Ok(())
}

impl Runner {
    /// A runner without swarms or peers. `rng` seeds the schedulers'
    /// request orders and timer phases.
    pub fn new(rng: DetRng) -> Runner {
        Runner {
            swarms: SlotMap::with_key(),
            peers: SlotMap::with_key(),
            rng,
            next_tick: Time::NIL,
            next_weight_update: Time::NIL,
            events: Events::default(),
            touched: Vec::new(),
            last_now: Time::NIL,
            hybrid_swarms: 0,
            best_windows: None,
            upload: UploadMeter::new(),
            committed: 0.0,
            tap: Tap::default(),
            tap_level: TapLevel::Off,
            forecasts: false,
            requests: false,
            parents: false,
            parent_log: ParentLog::default(),
            removed_logs: BTreeMap::new(),
            held: BTreeSet::new(),
            answer_rate: AnswerRate::new(),
            push_waits: Vec::new(),
            tapped_rate: None,
            closed: ChannelTotals::default(),
            next_hold: Time::NIL,
            push_read: false,
            frames_read: 0,
            upload_meter: UploadMeterKind::Main,
            uplink: None,
        }
    }

    // --- the upload meter -------------------------------------------------

    /// Which upload meter a seed's measured budget follows
    /// ([`UploadMeterKind::Main`] at first), and whether the uplink meter
    /// runs beside the runner's: [`crate::uplink_meter::node`]'s docs say
    /// when it runs, what feeds it and what reads it. It reads the children's
    /// PUSH_READs, and has none without [`Self::set_push_read`]; while it
    /// runs it takes them all, at each tick ([`Self::take_push_reads`]).
    pub fn set_upload_meter(&mut self, kind: UploadMeterKind) {
        self.upload_meter = kind;
        self.run_uplink_meter();
    }

    /// Whether the uplink meter runs: the driver asked for it, and the node
    /// seeds a swarm it would read for.
    pub fn runs_uplink_meter(&self) -> bool {
        self.uplink.is_some()
    }

    /// The uplink meter's latest reading, bytes per second; `None` before its
    /// first and while it doesn't run.
    pub fn uplink_reading(&self) -> Option<f64> {
        self.uplink.as_ref().and_then(|m| m.reading())
    }

    /// What `peer`'s transport holds that it hasn't sent, as of now: a
    /// socket's unsent bytes or a data channel's buffered amount; `None`
    /// where the driver can't tell. The uplink meter alone reads it.
    pub fn set_peer_unsent(&mut self, peer: PeerKey, bytes: Option<u64>, now: Time) {
        if let Some(m) = self.uplink.as_mut() {
            m.unsent(now, peer, bytes);
        }
    }

    /// Starts or stops the uplink meter, as the kind and the swarms say.
    fn run_uplink_meter(&mut self) {
        let runs = self.upload_meter.runs_uplink()
            && self
                .swarms
                .values()
                .any(|rs| seeds_adaptively(rs.swarm.options()));
        if !runs {
            self.uplink = None;
        } else if self.uplink.is_none() {
            self.uplink = Some(Box::new(NodeMeter::new(self.peers.keys())));
        }
    }

    /// The tick of the uplink meter: its children's reports, its links' paths,
    /// and a reading for what the seeded swarms' budgets pay for now.
    fn read_uplink(&mut self, now: Time) {
        let Some(mut m) = self.uplink.take() else {
            return;
        };
        for r in self.take_push_reads() {
            m.report(now, &r);
        }
        for (key, p) in &self.peers {
            m.path(key, p.link_path);
        }
        let load = self
            .swarms
            .values_mut()
            .filter_map(|rs| rs.scheduler.as_mut()?.seed_load(now))
            .reduce(SeedLoad::and);
        if let Some(load) = load {
            m.read(now, &load);
        }
        self.uplink = Some(m);
    }

    /// The upload as the schedulers take it: the runner's measurement, with
    /// the uplink meter's reading where a budget follows it: while it isn't
    /// blind, at a node whose seeded swarm is its one hybrid swarm.
    fn upload_info(&mut self, now: Time) -> UploadInfo {
        let drives = self.upload_meter.drives() && self.hybrid_swarms == 1;
        let meter = self.uplink.as_ref().filter(|_| drives);
        UploadInfo {
            metered: meter.and_then(|m| m.sighted()),
            ..self.upload.info(now)
        }
    }

    /// The node's upload capacity in bytes per second, when its driver
    /// knows it (an upload limit it was configured with); `None`, or 0,
    /// leaves the measurement alone. Push admission, shedding and seed
    /// allocation take it as the capacity, or the measurement where that
    /// shows a saturated link below it, from this call on: every swarm's
    /// reading takes it at once, the rest of the reading as of the last
    /// tick. It comes from the node's own configuration, never from a
    /// peer.
    pub fn set_upload_capacity(&mut self, bytes_per_sec: Option<u64>) {
        let hint = bytes_per_sec.filter(|&b| b > 0);
        self.upload.hint = hint;
        for sched in self
            .swarms
            .values_mut()
            .filter_map(|rs| rs.scheduler.as_mut())
        {
            sched.set_upload_hint(hint);
        }
    }

    // --- the link's path --------------------------------------------------

    /// The driver's measure of the link to `peer` as of its latest echo
    /// ([`strims_base::path`]: vnic's probes, or a simulation's model of
    /// them), or `None` before one. The driver sets it every pass, so it is
    /// never older than the pass. The upload meter's queueing delay reads
    /// it.
    pub fn set_peer_path(&mut self, peer: PeerKey, reading: Option<PathReading>) {
        if let Some(p) = self.peers.get_mut(peer) {
            p.link_path = reading;
            self.best_windows = None;
        }
    }

    /// A round trip of the link to `peer`, from the driver's path measure:
    /// one call per echo. Every channel to `peer` takes it, with the link's
    /// delivery rate as of the latest reading ([`Runner::set_peer_path`]),
    /// for an adaptive seed's holder ranking and spilling.
    pub fn on_path_sample(&mut self, peer: PeerKey, sample: PathSample) {
        let Some(p) = self.peers.get(peer) else {
            return;
        };
        let rate = p.link_path.and_then(|r| r.rate);
        for &key in p.channels.values() {
            if let Some(sched) = self
                .swarms
                .get_mut(key)
                .and_then(|rs| rs.scheduler.as_mut())
            {
                sched.handle_path_sample(peer, sample.rtt, rate, sample.at);
            }
        }
    }

    // --- tap ------------------------------------------------------------

    /// Sets what the tap reports (it starts off); see [`TapEvent`]. A
    /// decision the tap doesn't report costs a flag check, and a tap that
    /// reports nothing holds no memory.
    pub fn set_tap(&mut self, level: TapLevel) {
        self.tap_level = level;
        self.tap.set(level != TapLevel::Off);
        for rs in self.swarms.values_mut() {
            if let Some(s) = rs.scheduler.as_mut() {
                s.tap_mut().set(level == TapLevel::All);
            }
        }
    }

    /// Hands the tap's events to `f`: the runner's, then each swarm's, then
    /// a [`TapKind::Lost`] if any were dropped. Drain after every call
    /// whose events must stay apart from the next call's: each buffer holds
    /// [`TAP_CAP`](crate::TAP_CAP) events.
    pub fn drain_tap(&mut self, mut f: impl FnMut(TapEvent)) {
        let mut lost = self.tap.drain(&mut f);
        for rs in self.swarms.values_mut() {
            if let Some(s) = rs.scheduler.as_mut() {
                lost = lost.saturating_add(s.tap_mut().drain(&mut f));
            }
        }
        if lost > 0 {
            f(TapEvent {
                swarm: None,
                peer: None,
                kind: TapKind::Lost { count: lost },
            });
        }
    }

    /// The swarms.
    pub fn swarms(&self) -> impl Iterator<Item = (SwarmKey, &Swarm)> + '_ {
        self.swarms.iter().map(|(k, rs)| (k, &rs.swarm))
    }

    /// The peers and their ids.
    pub fn peers(&self) -> impl Iterator<Item = (PeerKey, &[u8])> + '_ {
        self.peers.iter().map(|(k, p)| (k, p.id.as_slice()))
    }

    /// The running channels: peer, swarm, our channel id and the peer's.
    pub fn channels(&self) -> impl Iterator<Item = (PeerKey, SwarmKey, u64, u64)> + '_ {
        self.swarms.iter().flat_map(|(key, rs)| {
            rs.channels
                .iter()
                .map(move |(&peer, ch)| (peer, key, ch.id, ch.peer_channel))
        })
    }

    /// Starts the clock on the first call that knows the time.
    fn touch_clock(&mut self, now: Time) {
        self.last_now = now;
        if self.next_tick.is_nil() {
            self.next_tick = now + TICK_INTERVAL;
            self.next_weight_update = now + PEER_QOS_UPDATE_INTERVAL;
        }
    }

    /// Feeds the upload meter whether any data is queued that the node
    /// would send now (hybrid only), and whether any is for a peer whose
    /// link doesn't hold it back ([`holds_back`]). Answers the push rule
    /// holds count: it holds them only while pushes are queued. Answers the
    /// pace holds count only while it has tokens, so answers held back
    /// don't read as a busy uplink.
    fn observe_upload(&mut self, now: Time) {
        if self.hybrid_swarms == 0 {
            return;
        }
        let paced = self.answer_rate.open(now);
        let best = *self.best_windows.get_or_insert_with(|| {
            let mut best = [0.0; 2];
            for p in self.peers.values() {
                let w = window(p.link_path);
                if w > best[0] {
                    best = [w, best[0]];
                } else if w > best[1] {
                    best[1] = w;
                }
            }
            best
        });
        let (mut backlog, mut budget) = (false, false);
        let swarms = &self.swarms;
        for (key, p) in self.peers.iter_mut() {
            if p.dq.iter().all(|q| q.is_empty()) {
                p.queued_since = Time::NIL;
                continue;
            }
            if p.queued_since.is_nil() {
                p.queued_since = now;
            }
            // Answers held for a peer silent everywhere wait on its
            // allowance, not on the uplink.
            let allowed = || {
                swarms
                    .values()
                    .any(|rs| rs.scheduler.as_ref().is_some_and(|sc| sc.heard(key, now)))
            };
            let queued = p.dq.iter().zip(PeerPriority::ALL).any(|(q, pri)| {
                !q.is_empty() && (pri != PeerPriority::Scavenger || (paced && allowed()))
            });
            if queued {
                backlog = true;
                budget |= !holds_back(p.link_path, now - p.queued_since, best);
            }
        }
        let pushes = self
            .peers
            .values()
            .any(|p| !p.queue(PeerPriority::High).is_empty());
        self.upload.observe(now, backlog, budget, pushes);
    }

    // --- swarms ---------------------------------------------------------

    /// Adds a swarm, e.g. one returned by [`Writer::new`]. Its scheduler
    /// starts with its first channel.
    pub fn add_swarm(&mut self, swarm: Swarm) -> SwarmKey {
        if swarm.options().push_mode == PushMode::Hybrid {
            self.hybrid_swarms += 1;
        }
        let key = self.swarms.insert(RunnerSwarm {
            swarm,
            scheduler: None,
            channels: IndexMap::default(),
            seed_pin: None,
            committed: 0.0,
            forecast_log: ForecastLog::default(),
        });
        self.run_uplink_meter();
        self.tap.push(TapEvent {
            swarm: Some(key),
            peer: None,
            kind: TapKind::SwarmAdded,
        });
        key
    }

    /// Stops the swarm's channels and returns it. Its forecast log stays
    /// for [`Self::take_forecasts`] and [`Self::take_held`].
    pub fn remove_swarm(&mut self, key: SwarmKey) -> Option<Swarm> {
        let peers: Vec<PeerKey> = self.swarms.get(key)?.channels.keys().copied().collect();
        for peer in peers {
            self.stop_channel(key, peer);
        }
        self.events.readable.remove(&key);
        let rs = self.swarms.remove(key)?;
        if !rs.forecast_log.is_empty() {
            self.removed_logs.insert(key, rs.forecast_log);
        }
        let swarm = rs.swarm;
        self.tap.push(TapEvent {
            swarm: Some(key),
            peer: None,
            kind: TapKind::SwarmRemoved,
        });
        if swarm.options().push_mode == PushMode::Hybrid {
            self.hybrid_swarms = self.hybrid_swarms.saturating_sub(1);
        }
        self.run_uplink_meter();
        Some(swarm)
    }

    /// The swarm, for reading.
    pub fn swarm(&self, key: SwarmKey) -> Option<&Swarm> {
        self.swarms.get(key).map(|rs| &rs.swarm)
    }

    /// The swarm, for publishing, resetting or recovering readers. Chunks
    /// published through the guard reach the scheduler when it drops.
    pub fn swarm_mut(&mut self, key: SwarmKey, now: Time) -> Option<SwarmMut<'_>> {
        if !self.swarms.contains_key(key) {
            return None;
        }
        Some(SwarmMut {
            runner: self,
            key,
            now,
        })
    }

    /// Hands the swarm's queued events to its scheduler.
    fn drain(&mut self, key: SwarmKey, now: Time) {
        let Runner {
            swarms,
            peers,
            events,
            forecasts,
            requests,
            ..
        } = self;
        let Some(rs) = swarms.get_mut(key) else {
            return;
        };
        let mut q = Queues {
            peers,
            transmit: &mut events.transmit,
        };
        drain_swarm(
            &mut rs.swarm,
            rs.scheduler.as_mut(),
            (*forecasts || *requests).then_some(&mut rs.forecast_log),
            key,
            now,
            &mut q,
            &mut events.readable,
        );
        self.observe_upload(now);
        self.refresh_seed_weights(now);
    }

    /// Publishes `data` through `writer` into the swarm; new chunks reach
    /// the scheduler before it returns.
    pub fn write(
        &mut self,
        key: SwarmKey,
        writer: &mut Writer,
        now: Time,
        data: &[u8],
    ) -> Result<usize, RunnerError> {
        let mut s = self.swarm_mut(key, now).ok_or(RunnerError::UnknownSwarm)?;
        Ok(writer.write(&mut s, now, data)?)
    }

    /// [`Writer::flush`] through the runner: signs the staged partial unit
    /// early and returns the stream offset of the next unit. Its chunks
    /// reach the scheduler before it returns.
    pub fn flush_writer(
        &mut self,
        key: SwarmKey,
        writer: &mut Writer,
        now: Time,
    ) -> Result<u64, RunnerError> {
        let mut s = self.swarm_mut(key, now).ok_or(RunnerError::UnknownSwarm)?;
        Ok(writer.flush(&mut s, now)?)
    }

    /// [`Writer::reset`] through the runner.
    pub fn reset_writer(
        &mut self,
        key: SwarmKey,
        writer: &mut Writer,
        now: Time,
    ) -> Result<(), RunnerError> {
        let mut s = self.swarm_mut(key, now).ok_or(RunnerError::UnknownSwarm)?;
        Ok(writer.reset(&mut s, now)?)
    }

    /// Moves `reader`, a reader of the swarm's store, back to the chunk
    /// holding stream offset `offset`, at or before its next byte: its
    /// next read starts at that chunk's offset, and the bytes from there
    /// come in stream order, those it read before included. No other reader
    /// moves.
    ///
    /// [`Rewind::Done`] once every chunk from there to the reader's
    /// position is stored. While chunks before the store's tail that it
    /// lacks must come from peers, [`Rewind::Pending`]: the swarm fetches
    /// them as a backlog, after its live chunks, from the channels that
    /// announced them (from the start of its munro for a chunk none
    /// announced), and stores them for local readers alone (they are never
    /// announced, pushed or counted in the store rate). Call again at the
    /// swarm's next [`Event::Readable`]. So too before the swarm's first
    /// read position. Readers asking for chunks one backlog holds share it;
    /// an earlier chunk extends it.
    ///
    /// An error leaves the reader where it was:
    /// - [`RewindError::Ahead`]: `offset` is past the reader's next byte;
    /// - [`RewindError::OutsideWindow`]: the chunk's ring slot holds a
    ///   newer chunk, or its munro is behind the verifier's ring;
    /// - [`RewindError::Unavailable`]: a chunk from there on that the swarm
    ///   lacks can't be requested from any channel (none announced it, it
    ///   is below every channel's request floor, or there are no channels);
    ///   a pending backlog ends so too, or once it stops fitting the ring,
    ///   and the next call says why;
    /// - [`RewindError::Read`]: the reader's next read returns that error
    ///   first ([`store::Error::Closed`] for an unknown swarm).
    ///
    /// A backlog's work and memory are bounded by the window: its chunks
    /// fit the ring's free slots, and a check costs O(channels × announced
    /// runs) per tick. A backlog whose only holders never answer stays
    /// pending until it leaves their windows, so callers bound a rewind
    /// with a deadline of their own and [`Runner::cancel_rewind`].
    pub fn rewind(
        &mut self,
        key: SwarmKey,
        reader: &mut BufferReader,
        offset: u64,
        now: Time,
    ) -> Result<Rewind, RewindError> {
        self.touch_clock(now);
        let Runner {
            swarms,
            peers,
            events,
            ..
        } = self;
        let Some(rs) = swarms.get_mut(key) else {
            return Err(RewindError::Read(store::Error::Closed));
        };
        match rs.swarm.rewind_reader(reader, offset) {
            Ok(at) => return Ok(Rewind::Done(at)),
            Err(RewindError::Read(store::Error::WouldBlock)) => return Ok(Rewind::Pending),
            Err(RewindError::OutsideWindow) => {}
            Err(e) => return Err(e),
        }
        let RunnerSwarm {
            swarm, scheduler, ..
        } = rs;
        let cs = swarm.store().chunk_size().max(1) as u64;
        let chunk = Bin((offset / cs).saturating_mul(2));
        // a chunk past its munro's signed count comes from no peer, and
        // only the munro's chunks of data show which it is: a chunk nobody
        // holds takes its munro
        let from = match scheduler.as_ref() {
            Some(sched) if !sched.held_or_announced(chunk) => swarm.unit_start(chunk),
            _ => chunk,
        };
        let (backlog, tail) = (swarm.store().backlog(), swarm.store().tail());
        if backlog.is_some_and(|(f, _)| f <= from) {
            return Ok(Rewind::Pending);
        }
        let to = backlog.map_or(tail, |(_, to)| to);
        swarm.backlog_fits(from)?;
        let Some(sched) = scheduler.as_mut() else {
            return Err(RewindError::Unavailable);
        };
        if !sched.backlog_servable(from, to, now) {
            return Err(RewindError::Unavailable);
        }
        swarm.open_backlog(from)?;
        let mut q = Queues {
            peers,
            transmit: &mut events.transmit,
        };
        let pending = swarm.store().backlog().is_some();
        if pending {
            sched.open_backlog(from, to, &mut q);
        }
        drain_swarm(
            swarm,
            Some(sched),
            None,
            key,
            now,
            &mut q,
            &mut events.readable,
        );
        if pending {
            return Ok(Rewind::Pending);
        }
        // the window holds every chunk of it
        swarm.rewind_reader(reader, offset).map(Rewind::Done)
    }

    /// Stops fetching the swarm's backlog ([`Runner::rewind`]). A reader
    /// still waiting for it finds it gone at its next call, which may open
    /// it again.
    pub fn cancel_rewind(&mut self, key: SwarmKey, now: Time) {
        self.touch_clock(now);
        let Runner {
            swarms,
            peers,
            events,
            forecasts,
            requests,
            ..
        } = self;
        let Some(rs) = swarms.get_mut(key) else {
            return;
        };
        let RunnerSwarm {
            swarm,
            scheduler,
            forecast_log,
            ..
        } = rs;
        match scheduler.as_mut() {
            Some(sched) => sched.close_backlog(swarm),
            None => swarm.close_backlog(),
        }
        let mut q = Queues {
            peers,
            transmit: &mut events.transmit,
        };
        drain_swarm(
            swarm,
            scheduler.as_mut(),
            (*forecasts || *requests).then_some(forecast_log),
            key,
            now,
            &mut q,
            &mut events.readable,
        );
    }

    // --- peers ----------------------------------------------------------

    /// Adds a peer; `id` names it in the reports a swarm's seed asks for,
    /// so it must name the same peer at every node, in at most
    /// [`MAX_PEER_ID`](crate::codec::MAX_PEER_ID) bytes. The peer gets an
    /// upload weight at once (an [`Event::QosWeight`]): the median of the
    /// current peers' weights, or the maximum if it is the only peer, so
    /// it never waits for the first update at the transport's default.
    pub fn add_peer(&mut self, id: &[u8], now: Time) -> PeerKey {
        self.touch_clock(now);
        let weight = self.initial_weight();
        let mut p = RunnerPeer::new(id, now);
        p.qos_weight = Some(weight);
        let key = self.peers.insert(p);
        if let Some(m) = self.uplink.as_mut() {
            m.add(key);
        }
        self.events.weights.insert(key, weight);
        self.tap.push(TapEvent {
            swarm: None,
            peer: Some(key),
            kind: TapKind::PeerAdded,
        });
        key
    }

    /// A new peer's weight: the median of the current weights, so a
    /// newcomer, which can't have reciprocated yet, gets a middle share
    /// until the next update; the maximum without other peers.
    fn initial_weight(&self) -> u64 {
        let mut w: Vec<u64> = self.peers.values().filter_map(|p| p.qos_weight).collect();
        if w.is_empty() {
            return MAX_PEER_QOS_WEIGHT;
        }
        w.sort_unstable();
        w.get((w.len() - 1) / 2)
            .copied()
            .unwrap_or(MAX_PEER_QOS_WEIGHT)
    }

    /// Stops the peer's channels and forgets it.
    pub fn remove_peer(&mut self, peer: PeerKey) {
        let Some(p) = self.peers.get(peer) else {
            return;
        };
        let swarms: Vec<SwarmKey> = p.channels.values().copied().collect();
        for key in swarms {
            self.stop_channel(key, peer);
        }
        self.peers.remove(peer);
        if let Some(m) = self.uplink.as_mut() {
            m.remove(self.last_now, peer);
        }
        self.best_windows = None;
        self.held.remove(&peer);
        self.events.transmit.remove(&peer);
        self.events.weights.remove(&peer);
        self.tap.push(TapEvent {
            swarm: None,
            peer: Some(peer),
            kind: TapKind::PeerRemoved,
        });
    }

    /// The id given to [`Runner::add_peer`].
    pub fn peer_id(&self, peer: PeerKey) -> Option<&[u8]> {
        self.peers.get(peer).map(|p| p.id.as_slice())
    }

    /// The swarms running a channel with `peer`, in the order of our
    /// channel ids (empty for an unknown peer).
    pub fn peer_swarms(&self, peer: PeerKey) -> impl Iterator<Item = SwarmKey> + '_ {
        self.peers
            .get(peer)
            .into_iter()
            .flat_map(|p| p.channels.values().copied())
    }

    /// Runs `swarm` with `peer`: frames from the peer carry `channel`, ours
    /// carry `peer_channel`.
    pub fn run_swarm(
        &mut self,
        peer: PeerKey,
        swarm: SwarmKey,
        channel: u64,
        peer_channel: u64,
        now: Time,
    ) -> Result<(), RunnerError> {
        self.touch_clock(now);
        let Runner {
            swarms,
            peers,
            rng,
            events,
            next_tick,
            tap,
            tap_level,
            forecasts,
            requests,
            parents,
            push_read,
            ..
        } = self;
        let p = peers.get_mut(peer).ok_or(RunnerError::UnknownPeer)?;
        let rs = swarms.get_mut(swarm).ok_or(RunnerError::UnknownSwarm)?;
        if rs.channels.contains_key(&peer) {
            return Err(RunnerError::ChannelRunning);
        }
        if p.channels.contains_key(&channel) {
            return Err(RunnerError::ChannelInUse);
        }
        p.channels.insert(channel, swarm);
        let id = p.id.clone();
        // The clock doesn't tick while no channel runs; the first tick after
        // an idle spell is a full interval away, not in the past.
        if *next_tick < now {
            *next_tick = now + TICK_INTERVAL;
        }

        let sched = rs
            .scheduler
            .get_or_insert_with(|| PeerSwarmScheduler::new(&rs.swarm, swarm, &mut fork(rng), now));
        sched.tap_mut().set(*tap_level == TapLevel::All);
        sched.set_forecasts(*forecasts);
        sched.set_request_log(*requests);
        sched.set_parent_log(*parents);
        sched.set_push_read(*push_read);
        tap.push(TapEvent {
            swarm: Some(swarm),
            peer: Some(peer),
            kind: TapKind::ChannelOpened {
                channel,
                peer_channel,
            },
        });
        rs.channels.insert(
            peer,
            Channel {
                id: channel,
                peer_channel,
                reader_config: rs.swarm.reader_config(),
                verifier: rs.swarm.channel_verifier(),
                metrics_in: ChannelMetrics::default(),
                metrics_out: ChannelMetrics::default(),
                read: TransferMetrics::new(now),
                write: TransferMetrics::new(now),
            },
        );
        let mut q = Queues {
            peers,
            transmit: &mut events.transmit,
        };
        if rs.channels.len() == 1 && rs.seed_pin.is_some() {
            sched.pin_allocation(rs.seed_pin.clone(), now, &mut q);
        }
        sched.add_channel(peer, &id, now, &mut q);
        // The link's latest round trip, for an adaptive seed's holder
        // ranking: the probe at the link's start was echoed before any
        // swarm ran.
        if let Some(r) = q.peers.get(peer).and_then(|p| p.link_path) {
            sched.handle_path_sample(peer, r.rtt, r.rate, now);
        }
        Ok(())
    }

    /// Stops `swarm` with `peer`.
    pub fn stop_swarm(&mut self, peer: PeerKey, swarm: SwarmKey) {
        self.stop_channel(swarm, peer);
    }

    /// Stops a channel; the scheduler goes with the swarm's last channel.
    fn stop_channel(&mut self, key: SwarmKey, peer: PeerKey) {
        let Runner {
            swarms,
            peers,
            events,
            tap,
            closed,
            parent_log,
            last_now,
            ..
        } = self;
        let Some(rs) = swarms.get_mut(key) else {
            return;
        };
        let Some(ch) = rs.channels.shift_remove(&peer) else {
            return;
        };
        closed.inbound.merge(&ch.metrics_in);
        closed.outbound.merge(&ch.metrics_out);
        tap.push(TapEvent {
            swarm: Some(key),
            peer: Some(peer),
            kind: TapKind::ChannelClosed,
        });
        if let Some(p) = peers.get_mut(peer) {
            p.channels.remove(&ch.id);
        }
        let mut q = Queues {
            peers,
            transmit: &mut events.transmit,
        };
        if let Some(sched) = rs.scheduler.as_mut() {
            sched.close_requests(peer, *last_now);
            sched.close_channel(peer, &rs.swarm, *last_now, &mut q);
        }
        if rs.channels.is_empty()
            && let Some(mut sched) = rs.scheduler.take()
        {
            tap.absorb(sched.tap_mut());
            rs.forecast_log.absorb(&mut sched, *last_now);
            parent_log.absorb(sched.take_parent_log());
            // nothing fetches the backlog without channels
            if rs.swarm.store().backlog().is_some() {
                rs.swarm.close_backlog();
                events.readable.insert(key);
            }
        }
    }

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
        let Runner {
            swarms,
            peers,
            events,
            ..
        } = self;
        let rs = swarms.get_mut(swarm).ok_or(RunnerError::UnknownSwarm)?;
        let sched = rs.scheduler.as_mut().ok_or(RunnerError::UnknownSwarm)?;
        if rs.channels.contains_key(&peer) && !sched.handshake_received(peer) {
            return Err(RunnerError::HandshakePending);
        }
        if !sched.do_stream_sub(peer, stream, start) {
            return Err(SchedulerError::InvalidStream(stream).into());
        }
        // Hybrid: the request is written at once.
        let mut q = Queues {
            peers,
            transmit: &mut events.transmit,
        };
        if sched.push_stats().mode == PushMode::Hybrid {
            crate::scheduler::PeerTaskQueue::enqueue_now(&mut q, peer, swarm);
        } else {
            crate::scheduler::PeerTaskQueue::enqueue(&mut q, peer, swarm);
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
        let Runner {
            swarms,
            peers,
            events,
            last_now,
            ..
        } = self;
        let rs = swarms.get_mut(swarm).ok_or(RunnerError::UnknownSwarm)?;
        let sched = rs.scheduler.as_mut().ok_or(RunnerError::UnknownSwarm)?;
        let mut q = Queues {
            peers,
            transmit: &mut events.transmit,
        };
        if !sched.cancel_stream_sub(peer, stream, &rs.swarm, *last_now, &mut q) {
            return Err(SchedulerError::InvalidStream(stream).into());
        }
        crate::scheduler::PeerTaskQueue::enqueue(&mut q, peer, swarm);
        Ok(())
    }

    // --- input ----------------------------------------------------------

    /// Handles a frame body from `peer`: any number of channel payloads,
    /// each dispatched to its swarm's channel (unknown channels are
    /// skipped). On an error, the messages before it have been handled and
    /// the rest of the frame is dropped.
    ///
    /// `read` says when the transport read the frame, and how many bytes it
    /// is, for what PUSH_READs tell of a pushed unit's frames
    /// ([`crate::push_read`]), which come in a few milliseconds. Nothing else
    /// reads it, and every time the runner decides by is `now`.
    pub fn handle_frame(
        &mut self,
        peer: PeerKey,
        now: Time,
        read: FrameRead,
        body: &[u8],
    ) -> Result<(), RunnerError> {
        self.touch_clock(now);
        let upload = (self.hybrid_swarms > 0).then(|| self.upload_info(now));
        let r = self.handle_frame_inner(peer, now, read, body, upload);
        self.observe_upload(now);
        self.refresh_seed_weights(now);
        r
    }

    fn handle_frame_inner(
        &mut self,
        peer: PeerKey,
        now: Time,
        read: FrameRead,
        body: &[u8],
        upload: Option<UploadInfo>,
    ) -> Result<(), RunnerError> {
        let Runner {
            swarms,
            peers,
            events,
            touched,
            committed,
            push_read,
            frames_read,
            ..
        } = self;
        if !peers.contains_key(peer) {
            return Err(RunnerError::UnknownPeer);
        }
        let frame = push_read.then(|| {
            *frames_read = frames_read.wrapping_add(1);
            FrameMark::new(*frames_read, read)
        });
        touched.clear();
        for item in FrameReader::new(body) {
            let (h, payload) = item?;
            let Some(&key) = peers.get(peer).and_then(|p| p.channels.get(&h.channel)) else {
                continue;
            };
            if !touched.contains(&key) {
                touched.push(key);
            }
            let Some(rs) = swarms.get_mut(key) else {
                continue;
            };
            if let (Some(info), Some(sched)) = (upload, rs.scheduler.as_mut()) {
                sched.set_upload(UploadInfo {
                    others: *committed - rs.committed,
                    ..info
                });
            }
            if let (Some(frame), Some(sched)) = (frame, rs.scheduler.as_mut()) {
                sched.begin_frame(frame);
            }
            let mut q = Queues {
                peers,
                transmit: &mut events.transmit,
            };
            handle_payload(
                rs,
                key,
                peer,
                now,
                h.byte_len(),
                payload,
                &mut q,
                &mut events.readable,
            )?;
        }

        let mut q = Queues {
            peers,
            transmit: &mut events.transmit,
        };
        for &key in touched.iter() {
            if let Some(sched) = swarms.get_mut(key).and_then(|rs| rs.scheduler.as_mut()) {
                sched.handle_message_end(peer, now, &mut q);
            }
        }
        Ok(())
    }

    // --- output ---------------------------------------------------------

    /// True while `peer` has a write cycle in progress: call
    /// [`Runner::poll_transmit`] until it's false.
    pub fn wants_transmit(&self, peer: PeerKey) -> bool {
        self.peers.get(peer).is_some_and(|p| p.wake == Wake::Now)
    }

    /// Fills `buf` with one frame body for `peer` and returns its length:
    /// the channels queued to write (handshakes, HAVEs, CANCELs, requests)
    /// first, then queued data by priority, each channel payload as large as
    /// fits. Hybrid swarms' answers go only while the answer gate admits
    /// them ([`crate::answer_gate`]). Returns 0 when there is nothing to
    /// send.
    pub fn poll_transmit(&mut self, peer: PeerKey, now: Time, buf: &mut [u8]) -> usize {
        let Runner {
            swarms,
            peers,
            events,
            held,
            answer_rate,
            uplink,
            ..
        } = self;
        let mut detached = match peers.get_mut(peer) {
            Some(p) if p.wake == Wake::Now => p.rq.detach(),
            _ => return 0,
        };

        let mut off = 0;
        // The frame's header goes to the first data in it.
        let mut header = FRAME_HEADER_LEN;
        let mut control = 0;
        // Channels whose HAVEs wait held, and when the first goes.
        let mut held_haves: Vec<SwarmKey> = Vec::new();
        let mut hold_until = Time::NIL;
        while let Some(key) = detached.pop() {
            let ride = off > 0
                || peers
                    .get(peer)
                    .is_some_and(|p| p.dq.iter().any(|q| !q.is_empty()));
            let rest = buf.get_mut(off..).unwrap_or_default();
            let (n, full) = write_channel(swarms, peer, key, now, rest, ride);
            off += n;
            control += n as u64;
            if full {
                if let Some(p) = peers.get_mut(peer) {
                    p.rq.push(key);
                    p.rq.reattach(detached);
                }
                break;
            }
            if let Some(t) = swarms
                .get(key)
                .and_then(|rs| rs.scheduler.as_ref())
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
                if gated && !answer_gate::admits(peers, answer_rate, now) {
                    if peers.get(peer).is_some_and(|p| !p.queue(pri).is_empty()) {
                        held.insert(peer);
                    }
                    continue 'priorities;
                }
                // A peer silent in every swarm we share takes its allowance
                // of answers at most.
                if gated
                    && peers
                        .get_mut(peer)
                        .is_some_and(|p| p.answered.rate(Duration::SECOND, now) >= SILENT_ANSWERS)
                    && !swarms
                        .values()
                        .any(|rs| rs.scheduler.as_ref().is_some_and(|sc| sc.heard(peer, now)))
                {
                    continue 'priorities;
                }
                let Some((key, b, t)) = peers
                    .get_mut(peer)
                    .and_then(|p| p.dq.get_mut(pri.index()))
                    .and_then(|q| q.pop())
                else {
                    continue 'priorities;
                };
                let rest = buf.get_mut(off..).unwrap_or_default();
                let frame_empty = off == 0;
                match write_channel_data(
                    swarms,
                    peers,
                    events,
                    peer,
                    key,
                    (b, t, pri),
                    now,
                    rest,
                    frame_empty,
                    header,
                ) {
                    Ok((n, unit)) => {
                        off += n;
                        if let Some(m) = uplink.as_mut() {
                            let bytes = header.saturating_add(n as u64);
                            match unit {
                                Some(unit) => m.pushed(now, peer, (key, unit), bytes),
                                None => m.took(now, peer, Class::Answer, bytes),
                            }
                        }
                        header = 0;
                        if gated {
                            answer_rate.spend(n);
                            if let Some(p) = peers.get_mut(peer) {
                                p.answered.add(n as u64, now);
                            }
                        }
                    }
                    Err(WriteDataError::NotEnoughSpace) => continue 'priorities,
                    Err(WriteDataError::Dropped) => {}
                }
            }
        }

        if let Some(m) = uplink.as_mut()
            && control > 0
        {
            // Without data the header is the control's.
            m.took(now, peer, Class::Control, control.saturating_add(header));
        }
        if let Some(p) = peers.get_mut(peer) {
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
        self.reopen(now);
        if self.hybrid_swarms > 0 {
            self.upload.bytes.add(off as u64, now);
            self.answer_rate.wrote(off);
            self.observe_upload(now);
        }
        off
    }

    /// Starts the write cycles of the peers whose held HAVEs are due (all of
    /// them at the tick, which makes every HAVE due), and keeps the earliest
    /// of the rest.
    fn release_held_haves(&mut self, now: Time, tick: bool) {
        if self.next_hold.is_nil() || (!tick && now < self.next_hold) {
            return;
        }
        self.next_hold = Time::NIL;
        for (key, p) in self.peers.iter_mut() {
            let Wake::At(t) = p.wake else { continue };
            if tick || t <= now {
                p.wake = Wake::Now;
                self.events.transmit.insert(key);
            } else if self.next_hold.is_nil() || t < self.next_hold {
                self.next_hold = t;
            }
        }
    }

    /// Wakes the peers whose answers the answer gate held back, once it
    /// admits answers again.
    fn reopen(&mut self, now: Time) {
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
                self.events.transmit.insert(peer);
            }
        }
    }

    // --- timers ---------------------------------------------------------

    /// The next tick while any channel runs, or an earlier push deadline
    /// ([`PushMode::Hybrid`] only). `None` while no channel runs: peers
    /// without channels have nothing to tick, which keeps idle runners
    /// free.
    pub fn poll_timeout(&self) -> Option<Time> {
        let idle = self.swarms.values().all(|rs| rs.scheduler.is_none());
        if self.next_tick.is_nil() || idle {
            return None;
        }
        let mut t = self.next_tick;
        if self.hybrid_swarms > 0 {
            for rs in self.swarms.values() {
                if let Some(d) = rs.scheduler.as_ref().and_then(|s| s.next_push_deadline()) {
                    t = t.min(d);
                }
            }
        }
        // Answers held for want of tokens go when the bucket refills.
        if !self.held.is_empty() && self.answer_rate.exhausted() {
            t = t.min(self.answer_rate.open_at());
        }
        if !self.next_hold.is_nil() {
            t = t.min(self.next_hold);
        }
        Some(t)
    }

    /// Runs the tick if it is due: every scheduler's run (request
    /// timeouts, restarts, garbage collection, the first read offset),
    /// deferred write cycles, and every
    /// [`PEER_QOS_UPDATE_INTERVAL`] the peers' upload weights. In
    /// [`PushMode::Hybrid`] every call also releases push-expected chunks
    /// whose deadline passed to pull. Every call wakes the peers whose
    /// answers the answer gate held, once it admits them.
    pub fn handle_timeout(&mut self, now: Time) {
        self.touch_clock(now);
        if self.hybrid_swarms > 0 {
            self.expire_push(now);
        }
        self.reopen(now);
        self.release_held_haves(now, false);
        if now < self.next_tick {
            self.observe_upload(now);
            return;
        }
        let behind = (now - self.next_tick).as_nanos() / TICK_INTERVAL.as_nanos() + 1;
        self.next_tick += TICK_INTERVAL * behind;

        if self.hybrid_swarms > 0 {
            self.upload.update_queue_delay(&self.peers, now);
        }
        self.pace_answers(now);
        self.read_uplink(now);
        let upload = (self.hybrid_swarms > 0).then(|| self.upload_info(now));
        let Runner {
            swarms,
            peers,
            events,
            committed,
            ..
        } = self;
        if upload.is_some() {
            *committed = 0.0;
            for rs in swarms.values_mut() {
                rs.committed = rs.scheduler.as_mut().map_or(0.0, |s| s.committed_push(now));
                *committed += rs.committed;
            }
        }
        for (key, rs) in swarms.iter_mut() {
            let RunnerSwarm {
                swarm,
                scheduler,
                committed: own,
                ..
            } = rs;
            let Some(sched) = scheduler.as_mut() else {
                continue;
            };
            if let Some(info) = upload {
                sched.set_upload(UploadInfo {
                    others: *committed - *own,
                    ..info
                });
                sched.tap_upload(*own);
            }
            let mut q = Queues {
                peers,
                transmit: &mut events.transmit,
            };
            sched.run(now, swarm, &mut q);
            drain_swarm(
                swarm,
                Some(sched),
                None,
                key,
                now,
                &mut q,
                &mut events.readable,
            );
        }
        for (key, p) in peers.iter_mut() {
            if p.wake == Wake::AtTick {
                p.wake = Wake::Now;
                events.transmit.insert(key);
            }
        }
        self.release_held_haves(now, true);

        if now >= self.next_weight_update {
            let behind = (now - self.next_weight_update).as_nanos()
                / PEER_QOS_UPDATE_INTERVAL.as_nanos()
                + 1;
            self.next_weight_update += PEER_QOS_UPDATE_INTERVAL * behind;
            self.update_peer_weights(now);
        }
        self.refresh_seed_weights(now);
        self.observe_upload(now);
    }

    /// The tick of the answers' pace ([`crate::answer_gate`]): reads the
    /// links' queueing excess and how long the oldest push queued for each
    /// peer pushed to within a span has waited, and taps the rate and
    /// reading when they change.
    fn pace_answers(&mut self, now: Time) {
        let mut waits = core::mem::take(&mut self.push_waits);
        waits.clear();
        for p in self.peers.values_mut() {
            if !p.pushed.is_nil() && now - p.pushed < answer_gate::STANDING_SPAN {
                let oldest = p.queue_mut(PeerPriority::High).front_time();
                waits.push(oldest.map_or(Duration::ZERO, |t| (now - t).max(Duration::ZERO)));
            }
        }
        self.answer_rate.update(
            now,
            self.peers.values().filter_map(|p| p.link_path),
            &mut waits,
        );
        self.push_waits = waits;
        if self.requests {
            let (rate, reading) = (self.answer_rate.rate(), self.answer_rate.reading());
            let engaged = self.answer_rate.engaged();
            for rs in self.swarms.values_mut() {
                if let Some(s) = rs.scheduler.as_mut() {
                    s.seed_answer_rate(rate, reading, engaged, now);
                }
            }
        }
        let tapped = (self.answer_rate.rate(), self.answer_rate.reading());
        if self.tap_level == TapLevel::All && self.tapped_rate != Some(tapped) {
            self.tapped_rate = Some(tapped);
            self.tap.push(TapEvent {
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
    fn expire_push(&mut self, now: Time) {
        let Runner {
            swarms,
            peers,
            events,
            ..
        } = self;
        for rs in swarms.values_mut() {
            let Some(sched) = rs.scheduler.as_mut() else {
                continue;
            };
            if sched.next_push_deadline().is_some_and(|d| d <= now) {
                let mut q = Queues {
                    peers,
                    transmit: &mut events.transmit,
                };
                sched.expire_push(now, &mut q);
            }
        }
    }

    /// Recomputes the weights at once when a hybrid seed under
    /// [`SeedQos::ByAllocation`](crate::SeedQos::ByAllocation) changed its
    /// subscribers, so its uplink shares follow its pushes.
    fn refresh_seed_weights(&mut self, now: Time) {
        let mut changed = false;
        for rs in self.swarms.values_mut() {
            if let Some(sched) = rs.scheduler.as_mut() {
                changed |= sched.take_seed_weights_changed();
            }
        }
        if changed {
            self.update_peer_weights(now);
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
    fn update_peer_weights(&mut self, now: Time) {
        let mut seed_weights = BTreeMap::new();
        let mut seeding = false;
        for rs in self.swarms.values() {
            if let Some(sched) = rs.scheduler.as_ref() {
                seeding |= sched.seed_weights(&mut seed_weights);
            }
        }
        let top = self
            .peers
            .values_mut()
            .map(|p| p.useful.rate(now))
            .max()
            .unwrap_or(0);
        for (key, p) in self.peers.iter_mut() {
            let weight = if top == 0 {
                if seeding {
                    MIN_PEER_QOS_WEIGHT
                } else {
                    MAX_PEER_QOS_WEIGHT
                }
            } else {
                let rate = u128::from(p.useful.rate(now));
                (rate * u128::from(MAX_PEER_QOS_WEIGHT) / u128::from(top)) as u64
            };
            let weight = weight
                .max(seed_weights.get(&key).copied().unwrap_or(0))
                .clamp(MIN_PEER_QOS_WEIGHT, MAX_PEER_QOS_WEIGHT);
            if p.qos_weight != Some(weight) {
                p.qos_weight = Some(weight);
                self.events.weights.insert(key, weight);
            }
        }
    }

    /// The peer's upload weight (set when it was added, then every
    /// [`PEER_QOS_UPDATE_INTERVAL`], and when a seed's push subscribers
    /// change).
    pub fn peer_qos_weight(&self, peer: PeerKey) -> Option<u64> {
        self.peers.get(peer).and_then(|p| p.qos_weight)
    }

    /// The bytes of data the peer sent that verified and were new to us,
    /// in all.
    pub fn peer_useful(&self, peer: PeerKey) -> Option<u64> {
        self.peers.get(peer).map(|p| p.useful.count())
    }

    /// The next notification: readable swarms, peers to poll, then weight
    /// changes.
    pub fn poll_event(&mut self) -> Option<Event> {
        if let Some(key) = self.events.readable.pop_first() {
            return Some(Event::Readable(key));
        }
        while let Some(peer) = self.events.transmit.pop_first() {
            if self.wants_transmit(peer) {
                return Some(Event::Transmit(peer));
            }
        }
        if let Some((peer, weight)) = self.events.weights.pop_first() {
            return Some(Event::QosWeight { peer, weight });
        }
        None
    }

    // --- metrics --------------------------------------------------------

    /// The peer's data transfer totals and rates, overall and per swarm.
    pub fn peer_metrics(&mut self, peer: PeerKey, now: Time) -> Option<PeerMetricsSnapshot> {
        let p = self.peers.get_mut(peer)?;
        let metrics = MetricsSnapshot {
            read: p.read.snapshot(now),
            write: p.write.snapshot(now),
        };
        let swarms = p
            .channels
            .values()
            .copied()
            .filter_map(|key| {
                let ch = self.swarms.get_mut(key)?.channels.get_mut(&peer)?;
                Some((
                    key,
                    MetricsSnapshot {
                        read: ch.read.snapshot(now),
                        write: ch.write.snapshot(now),
                    },
                ))
            })
            .collect();
        Some(PeerMetricsSnapshot { metrics, swarms })
    }

    /// The channel's message counters and scheduler state.
    pub fn channel_stats(&self, peer: PeerKey, swarm: SwarmKey) -> Option<ChannelStats> {
        let rs = self.swarms.get(swarm)?;
        let ch = rs.channels.get(&peer)?;
        let sched = rs.scheduler.as_ref()?;
        Some(ChannelStats {
            scheduler: ChannelSchedulerStats {
                silent: sched.silent(peer, self.last_now),
                subscribed: sched.subscribed(peer),
                ..sched.channel_stats(peer)?
            },
            inbound: ch.metrics_in,
            outbound: ch.metrics_out,
        })
    }

    /// Every channel's message counters since the runner started, closed
    /// channels' included.
    pub fn channel_totals(&self) -> ChannelTotals {
        let mut t = self.closed;
        for ch in self.swarms.values().flat_map(|rs| rs.channels.values()) {
            t.inbound.merge(&ch.metrics_in);
            t.outbound.merge(&ch.metrics_out);
        }
        t
    }

    /// The swarm scheduler's state, while it has channels.
    pub fn swarm_stats(&self, swarm: SwarmKey) -> Option<SwarmSchedulerStats> {
        Some(self.swarms.get(swarm)?.scheduler.as_ref()?.stats())
    }

    /// [`Self::swarm_stats`]' counters alone, while the swarm has
    /// channels: cheap enough to read often.
    pub fn swarm_counters(&self, swarm: SwarmKey) -> Option<SwarmCounters> {
        Some(self.swarms.get(swarm)?.scheduler.as_ref()?.counters())
    }

    /// Turns every swarm's forecast log on or off (it starts off): each
    /// sample of a neighbour's announcement lag, with the estimate it
    /// updates as it stood ([`LagForecast`]), kept until
    /// [`Self::take_forecasts`]. It changes no decision.
    pub fn set_forecasts(&mut self, on: bool) {
        self.forecasts = on;
        for rs in self.swarms.values_mut() {
            if let Some(s) = rs.scheduler.as_mut() {
                s.set_forecasts(on);
            }
        }
    }

    /// Turns every swarm's request log on or off (it starts off): when
    /// each HAVE first announced each chunk on each channel
    /// ([`HaveRecord`], [`Self::take_haves`]), and each request the request
    /// round makes, with what it knew of the chunk, the rivals it weighed
    /// and how it ended ([`RequestRecord`], [`Self::take_requests`]); the
    /// held log too ([`Self::take_held`]); and in a swarm the node seeds,
    /// the seed log ([`crate::scheduler_peer::seed_log`]): its decisions
    /// about its neighbours and what became of each chunk it sent, kept
    /// until [`Self::take_seed_log`]. It changes no decision.
    pub fn set_request_log(&mut self, on: bool) {
        self.requests = on;
        for rs in self.swarms.values_mut() {
            if let Some(s) = rs.scheduler.as_mut() {
                s.set_request_log(on);
            }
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
        let now = self.last_now;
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
        let now = self.last_now;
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
        for rs in self.swarms.values_mut() {
            if let Some(s) = rs.scheduler.as_mut() {
                s.set_parent_log(on);
            }
        }
    }

    /// Turns the PUSH_READs on or off (off at first), in every swarm: with
    /// them on, the node reports to its parents how it read what they push
    /// it ([`codec::PushRead`]) and takes its children's reports
    /// ([`Self::take_push_reads`]), as [`crate::push_read`]'s docs say. Off,
    /// it sends none, drops what comes and keeps nothing of either. No
    /// decision reads a report, but sending them moves the swarm: a message
    /// goes with any frame to its peer, and otherwise in one of its own at
    /// the tick, which queues the peer for a write, its requests and held
    /// HAVEs included. The control of an experiment whose meter reads the
    /// reports is one with this alone on, not one with it off. Turn it on
    /// before the runner's first channel, so that every push counts.
    pub fn set_push_read(&mut self, on: bool) {
        self.push_read = on;
        for rs in self.swarms.values_mut() {
            if let Some(s) = rs.scheduler.as_mut() {
                s.set_push_read(on);
            }
        }
        if !on {
            for p in self.peers.values_mut() {
                p.push_reads.clear();
            }
        }
    }

    /// The reports children sent that were taken since the last call
    /// ([`PushReadReport`]), of the peers still added: the latest 16 of a
    /// peer, whatever their swarms. They are sorted by when they were handed
    /// over ([`PushReadReport::at`], the driver's clock, whole ms): a peer's
    /// own in the order they came, unless its clock went back, and those of
    /// one time by peer, in the peers' order, whichever came first. While the
    /// uplink meter runs ([`Self::runs_uplink_meter`]) it takes them first.
    pub fn take_push_reads(&mut self) -> Vec<PushReadReport> {
        let mut out: Vec<PushReadReport> = Vec::new();
        for p in self.peers.values_mut() {
            out.extend(p.push_reads.drain(..));
        }
        out.sort_by_key(|r| r.at);
        out
    }

    /// Every swarm's parent changes since the last call, in order within a
    /// swarm, and how many the caps ([`crate::PARENT_LOG_CAP`]) left out.
    /// The log outlives the swarms' schedulers, which go with their last
    /// channels, and the swarms.
    pub fn take_parent_changes(&mut self) -> (Vec<ParentChange>, u64) {
        let mut out = (Vec::new(), 0);
        self.parent_log.take_into(&mut out);
        for rs in self.swarms.values_mut() {
            if let Some(s) = rs.scheduler.as_mut() {
                s.take_parent_log().take_into(&mut out);
            }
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

    /// The forecast log the runner keeps for `swarm`, a removed one's
    /// included, and its scheduler.
    fn forecast_logs(
        &mut self,
        swarm: SwarmKey,
    ) -> (Option<&mut ForecastLog>, Option<&mut PeerSwarmScheduler>) {
        match self.swarms.get_mut(swarm) {
            Some(rs) => (Some(&mut rs.forecast_log), rs.scheduler.as_mut()),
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

    /// The swarm's push/pull state and counters, while it has channels.
    /// See [`scheduler_peer::push`](crate::scheduler_peer::push).
    pub fn push_stats(&self, swarm: SwarmKey) -> Option<PushStats> {
        let mut stats = self.swarms.get(swarm)?.scheduler.as_ref()?.push_stats();
        stats.upload_metered = self.uplink_reading().map(|r| r as u64);
        Some(stats)
    }

    /// A hybrid seed's view of its neighbours, while it has channels.
    pub fn seed_allocation(&self, swarm: SwarmKey, now: Time) -> Option<SeedAllocationStats> {
        self.swarms
            .get(swarm)?
            .scheduler
            .as_ref()?
            .seed_allocation(now)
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
        let Runner {
            swarms,
            peers,
            events,
            last_now,
            ..
        } = self;
        let rs = swarms.get_mut(swarm).ok_or(RunnerError::UnknownSwarm)?;
        rs.seed_pin = pin.clone();
        if let Some(sched) = rs.scheduler.as_mut() {
            let mut q = Queues {
                peers,
                transmit: &mut events.transmit,
            };
            sched.pin_allocation(pin, *last_now, &mut q);
        }
        Ok(())
    }

    /// The peer's queue state.
    pub fn peer_stats(&self, peer: PeerKey) -> Option<PeerStats> {
        self.peers.get(peer).map(|p| p.stats())
    }
}

/// Writes the channel's queued control messages (handshake, HAVEs,
/// requests, ...) as one payload into the frame: returns the bytes used and
/// whether the frame filled up. `ride`: the frame carries something else
/// to the peer.
fn write_channel(
    swarms: &mut SlotMap<SwarmKey, RunnerSwarm>,
    peer: PeerKey,
    key: SwarmKey,
    now: Time,
    buf: &mut [u8],
    ride: bool,
) -> (usize, bool) {
    let Some(rs) = swarms.get_mut(key) else {
        return (0, false);
    };
    let RunnerSwarm {
        swarm,
        scheduler,
        channels,
        ..
    } = rs;
    let (Some(sched), Some(ch)) = (scheduler.as_mut(), channels.get_mut(&peer)) else {
        return (0, false);
    };
    let mut cw = MeteredWriter::new(buf, ch.peer_channel);
    let r = sched.write(peer, now, swarm, &mut cw, ride);
    let (n, _) = cw.finish(&mut ch.metrics_out);
    (n, r == Err(codec::Error::NotEnoughSpace))
}

/// Whether a node of these options seeds the swarm and allocates its copies
/// by its own measurements, unless it is pinned.
fn seeds_adaptively(o: &SwarmOptions) -> bool {
    o.scheduling_method == SchedulingMethod::SEED
        && o.push_mode == PushMode::Hybrid
        && o.seed.allocation != SeedAllocation::Admission
}

/// Writes one queued data entry (integrity and data) as one payload into
/// the frame, and returns its bytes and, of a push, its unit's number.
#[allow(clippy::too_many_arguments)]
fn write_channel_data(
    swarms: &mut SlotMap<SwarmKey, RunnerSwarm>,
    peers: &mut SlotMap<PeerKey, RunnerPeer>,
    events: &mut Events,
    peer: PeerKey,
    key: SwarmKey,
    (b, t, pri): (Bin, Time, PeerPriority),
    now: Time,
    buf: &mut [u8],
    frame_empty: bool,
    frame_header: u64,
) -> Result<(usize, Option<u32>), WriteDataError> {
    let Some(rs) = swarms.get_mut(key) else {
        return Err(WriteDataError::Dropped);
    };
    let RunnerSwarm {
        swarm,
        scheduler,
        channels,
        ..
    } = rs;
    let (Some(sched), Some(ch)) = (scheduler.as_mut(), channels.get_mut(&peer)) else {
        return Err(WriteDataError::Dropped);
    };
    let mut cw = MeteredWriter::new(buf, ch.peer_channel);
    let mut q = Queues {
        peers,
        transmit: &mut events.transmit,
    };
    let b = sched.write_data(peer, b, t, pri, now, swarm, &mut cw, frame_empty, &mut q)?;
    let (n, data) = cw.finish(&mut ch.metrics_out);
    let mut unit = None;
    if pri == PeerPriority::High {
        sched.note_pushed_bytes(peer, b, frame_header.saturating_add(n as u64), now);
        unit = Some(sched.push_unit(b));
    }
    ch.write.add(data, now);
    if let Some(p) = peers.get_mut(peer) {
        p.write.add(data, now);
    }
    Ok((n, unit))
}

/// A swarm borrowed from the [`Runner`] for publishing. When it drops, the
/// swarm's events reach the scheduler, so the scheduler has seen every
/// published chunk before the runner handles anything else.
pub struct SwarmMut<'a> {
    runner: &'a mut Runner,
    key: SwarmKey,
    now: Time,
}

impl Deref for SwarmMut<'_> {
    type Target = Swarm;

    fn deref(&self) -> &Swarm {
        // invariant: the key was checked when the guard was made, and the
        // guard holds the runner exclusively, so the swarm can't go away.
        #[allow(clippy::indexing_slicing)]
        &self.runner.swarms[self.key].swarm
    }
}

impl DerefMut for SwarmMut<'_> {
    fn deref_mut(&mut self) -> &mut Swarm {
        // invariant: as in `deref`.
        #[allow(clippy::indexing_slicing)]
        &mut self.runner.swarms[self.key].swarm
    }
}

impl Drop for SwarmMut<'_> {
    fn drop(&mut self) {
        self.runner.drain(self.key, self.now);
    }
}

#[cfg(test)]
#[path = "runner_test.rs"]
mod tests;
