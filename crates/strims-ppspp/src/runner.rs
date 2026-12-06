// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The sans-IO multi-peer driver surface. The [`Runner`] owns the swarms,
//! the peers, a channel (integrity verifier, message counters, transfer
//! metrics) per peer and swarm, the node's upload meter, and one swarm
//! controller ([`SwarmController`]) that decides what the node sends, all
//! addressed by keys. It does no I/O and reads no clock: every call that
//! depends on time takes `now`.
//!
//! [`Runner`]'s docs give the contract a driver must honour.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Deref, DerefMut};

use slotmap::SlotMap;
use strims_base::hash::IndexMap;
use strims_base::path::{PathReading, PathSample};
use strims_base::rng::DetRng;
use strims_base::time::{Duration, Stamp, Time};
use strims_binmap::Bin;

use crate::channel::{ChannelMetrics, HandshakeError, validate_handshake};
use crate::codec::Stream;
use crate::codec::{self, FrameReader, Message, Reader, ReaderConfig};
use crate::epoch::EpochError;
use crate::integrity::ChannelVerifier;
use crate::integrity::ProtectionMethod;
use crate::meter_log::{ChannelFacts, MeterInput, MeterLinkKind, MeterRecord, MeterTick};
use crate::meter_obs::Class;
use crate::options::SwarmOptions;
use crate::peer::{MetricsSnapshot, PeerMetricsSnapshot, RunnerPeer, TransferMetrics};
use crate::push_read::{FRAME_HEADER_LEN, FrameMark, PushReadReport, ReadUnit};
use crate::store::{self, BufferReader, RewindError};
use crate::swarm::{Swarm, SwarmError, SwarmEvent};
use crate::swarm_controller::legacy::scheduler_peer::push::UtilizationTargets;
use crate::swarm_controller::legacy::{Legacy, LegacyMut};
use crate::swarm_controller::{
    Control, ControlError, Cx, DataFate, DataIn, Frame, Heard, Incoming, StoreEvent,
    SwarmController, SwarmControllerKind, Uplink, registry,
};
use crate::tap::{Tap, TapEvent, TapKind, TapLevel};
use crate::upload_meter::{SENSED_FOR, UploadInfo, UploadMeter, UploadMeterKind};
use crate::writer::Writer;

slotmap::new_key_type! {
    /// A swarm in a [`Runner`].
    pub struct SwarmKey;
    /// A peer in a [`Runner`].
    pub struct PeerKey;
}

/// The runner's clock: the controller's tick and the upload meter's run on
/// it.
pub const TICK_INTERVAL: Duration = Duration::from_millis(100);
/// The least upload weight a peer has ([`Event::QosWeight`]).
pub const MIN_PEER_QOS_WEIGHT: u64 = 50;
/// The most upload weight a peer has.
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
    /// A message the controller refused as breaking the protocol.
    #[error(transparent)]
    Control(#[from] ControlError),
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
pub(crate) struct Channel {
    /// Our channel id: the peer's frames for this swarm carry it.
    pub(crate) id: u64,
    /// The peer's channel id: our frames carry it.
    pub(crate) peer_channel: u64,
    reader_config: ReaderConfig,
    verifier: ChannelVerifier,
    metrics_in: ChannelMetrics,
    pub(crate) metrics_out: ChannelMetrics,
    read: TransferMetrics,
    pub(crate) write: TransferMetrics,
    /// The peer's handshake arrived, since the channel opened or the
    /// swarm's store last reset: data from it is taken.
    pub(crate) handshake: bool,
}

/// A swarm and its channels.
#[derive(Debug)]
pub(crate) struct RunnerSwarm {
    pub(crate) swarm: Swarm,
    pub(crate) channels: IndexMap<PeerKey, Channel>,
    /// The controller pushes in it ([`SwarmController::pushes`]).
    pushes: bool,
    /// The upload meter's readings as the swarm last took them
    /// ([`Runner::uplink_readings`]).
    uplink: UploadInfo,
}

#[derive(Debug, Default)]
pub(crate) struct Events {
    /// Bound: one per swarm.
    pub(crate) readable: BTreeSet<SwarmKey>,
    /// Bound: one per peer.
    pub(crate) transmit: BTreeSet<PeerKey>,
    /// Bound: one per peer.
    pub(crate) weights: BTreeMap<PeerKey, u64>,
}

/// What a controller's calls reach through their context ([`Cx`]).
#[derive(Debug)]
pub(crate) struct Core {
    pub(crate) swarms: SlotMap<SwarmKey, RunnerSwarm>,
    pub(crate) peers: SlotMap<PeerKey, RunnerPeer>,
    pub(crate) rng: DetRng,
    pub(crate) events: Events,
    /// Lifecycle events and the controller's node-wide ones.
    pub(crate) tap: Tap,
    /// The swarms whose stores a controller changed through [`Cx`] whose
    /// events it hasn't been handed. Bound: one per swarm.
    pub(crate) changed: BTreeSet<SwarmKey>,
}

impl Core {
    /// The swarm's next store event for the controller, its readers told of
    /// what they may read on the way. A reset starts the channels'
    /// handshakes, and the swarm's reading of the upload, over.
    pub(crate) fn poll_store(&mut self, swarm: SwarmKey) -> Option<StoreEvent> {
        let rs = self.swarms.get_mut(swarm)?;
        loop {
            match rs.swarm.poll_event()? {
                SwarmEvent::Reset => {
                    for ch in rs.channels.values_mut() {
                        ch.handshake = false;
                    }
                    rs.uplink = UploadInfo::default();
                    return Some(StoreEvent::Reset);
                }
                SwarmEvent::Published(b) => return Some(StoreEvent::Stored(b)),
                SwarmEvent::Readable => {
                    self.events.readable.insert(swarm);
                }
            }
        }
    }
}

/// Calls the controller (static dispatch for the legacy one).
macro_rules! dispatch {
    ($control:expr, $c:ident => $e:expr) => {
        match $control {
            Control::Legacy($c) => $e,
            Control::Other($c) => $e,
        }
    };
}

/// Calls the controller with a context at `now`, then hands over the
/// store events of the swarms it changed ([`settle`]).
macro_rules! call {
    ($core:expr, $control:expr, $now:expr, |$c:ident, $cx:ident| $e:expr) => {{
        let core: &mut Core = &mut *$core;
        let control: &mut Control = &mut *$control;
        let now: Time = $now;
        let r = {
            let $cx = &mut Cx::new(core, now);
            dispatch!(&mut *control, $c => $e)
        };
        settle(core, control, now);
        r
    }};
}

/// Hands the queued events of the changed swarms' stores to the controller
/// ([`SwarmController::stored`]) and their readers, in key order.
fn settle(core: &mut Core, control: &mut Control, now: Time) {
    while let Some(key) = core.changed.pop_first() {
        while let Some(ev) = core.poll_store(key) {
            let mut cx = Cx::new(core, now);
            dispatch!(&mut *control, c => c.stored(&mut cx, key, ev));
        }
    }
}

/// Hands the swarm's queued store events to the controller and its
/// readers. Called after every call that can publish or reset.
fn drain_swarm(core: &mut Core, control: &mut Control, key: SwarmKey, now: Time) {
    core.changed.insert(key);
    settle(core, control, now);
}

/// The swarm and the channel of `key` and `peer`.
fn channel_mut(
    swarms: &mut SlotMap<SwarmKey, RunnerSwarm>,
    key: SwarmKey,
    peer: PeerKey,
) -> Option<(&mut Swarm, &mut Channel)> {
    let rs = swarms.get_mut(key)?;
    Some((&mut rs.swarm, rs.channels.get_mut(&peer)?))
}

/// Counts what the controller made of a message on the channel.
fn count_heard(m: &mut ChannelMetrics, heard: Option<Heard>) {
    match heard {
        None | Some(Heard::Taken) => {}
        Some(Heard::Refused) => m.rejected = m.rejected.saturating_add(1),
        Some(Heard::Stale) => m.stale_stream_open = m.stale_stream_open.saturating_add(1),
    }
}

/// The upload meter's readings as a swarm took them
/// ([`Runner::uplink_readings`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UplinkReadings {
    /// Data bytes the node wrote per second over the meter's window.
    pub rate: u64,
    /// The share of the meter's window the uplink was busy, in
    /// thousandths.
    pub busy_permille: u32,
    /// The capacity in bytes per second the meter reads, at most a few
    /// times what the node has carried while no queue stands below the
    /// runner and at most what it carries once one does; 0 before a
    /// reading.
    pub capacity: u64,
    /// The queueing delay below the runner, from the links' probes; `None`
    /// with too few peers.
    pub queue_delay: Option<Duration>,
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

/// A channel's message counters, for diagnostics and tests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelStats {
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
///   while any channel runs, and the controller may ask for an earlier
///   call ([`SwarmController::poll_timeout`]). `None` means no channel
///   runs. The controller updates upload weights in the calls it chooses.
/// - **Events.** Drain [`Runner::poll_event`] after every call that takes
///   input or time (`add_peer`, `run_swarm`, `handle_frame`,
///   `handle_timeout`, `write` and the [`SwarmMut`] guard, `rewind`,
///   `cancel_rewind`, and the calls through [`Runner::legacy_mut`]):
///   [`Event::Transmit`] sets the
///   peer's backlog, [`Event::QosWeight`] sets its writer's weight
///   ([`MIN_PEER_QOS_WEIGHT`]..=[`MAX_PEER_QOS_WEIGHT`]), and
///   [`Event::Readable`] wakes the swarm's local readers.
/// - **Publishing.** Write through [`Runner::write`] (or
///   [`Runner::swarm_mut`]); new chunks reach the controller before the call
///   returns.
/// - **Reading.** On [`Event::Readable`], read through [`Runner::swarm`]
///   until [`store::Error::WouldBlock`](crate::store::Error::WouldBlock);
///   recover an underrun reader through [`Runner::swarm_mut`]. A reader's
///   offset is unknown until the controller sets the first read position.
///   Move a reader back with [`Runner::rewind`], again at each
///   `Readable` while it is [`Rewind::Pending`].
/// - **Paths.** Measure each peer's link as [`strims_base::path`] does
///   (vnic's probes), pass every round trip to [`Runner::on_path_sample`]
///   as it comes, and the reading to [`Runner::set_peer_path`] every pass.
///   While [`Runner::wants_unsent`], pass what each transport holds unsent to
///   [`Runner::set_peer_unsent`] too, every [`TICK_INTERVAL`] or so.
/// - **Clock.** Pass wall-clock time with millisecond precision or better.
///   Peers' clocks may differ: the congestion controllers use only
///   differences of one-way delays.
///
/// What the node sends, to whom and when, and each peer's upload weight,
/// are its controller's ([`SwarmController`]; [`Runner::with_controller`]).
#[derive(Debug)]
pub struct Runner {
    core: Core,
    control: Control,
    kind: SwarmControllerKind,
    next_tick: Time,
    /// The latest time a call passed (for calls that take none).
    last_now: Time,
    /// Swarms the controller pushes in ([`SwarmController::pushes`]); the
    /// upload meter runs while any.
    pushing: usize,
    /// The upload as the runner last gave it to the controller
    /// ([`SwarmController::uplink`]).
    uplink: Option<UploadInfo>,
    /// The two largest windows of the peers' links ([`window`]); `None`
    /// once a reading or a peer changed since.
    best_windows: Option<[f64; 2]>,
    upload: UploadMeter,
    /// The closed channels' counters.
    closed: ChannelTotals,
    /// PUSH_READs are on ([`Runner::set_push_read`]), and the frames
    /// handled with them on, which numbers them.
    push_read: bool,
    frames_read: u64,
}

/// Handles one channel payload from `peer` behind a `header`-byte header,
/// message by message, stopping at the first error.
#[allow(clippy::too_many_arguments)]
fn handle_payload(
    core: &mut Core,
    control: &mut Control,
    mut meter: Option<&mut UploadMeter>,
    key: SwarmKey,
    peer: PeerKey,
    now: Time,
    header: usize,
    payload: &[u8],
) -> Result<(), RunnerError> {
    let Some(rs) = core.swarms.get_mut(key) else {
        return Ok(());
    };
    let pushes = rs.pushes;
    let Some(ch) = rs.channels.get_mut(&peer) else {
        return Ok(());
    };
    ch.metrics_in.payload(header);
    let reader_config = ch.reader_config;
    // This payload's messages alone, to tell one of HAVEs alone.
    let mut kinds = ChannelMetrics::default();
    // What the controller made of the last message, counted at the next
    // lookup of the channel.
    let mut heard = None;
    for m in Reader::new(reader_config, payload) {
        let Some((swarm, ch)) = channel_mut(&mut core.swarms, key, peer) else {
            return Ok(());
        };
        count_heard(&mut ch.metrics_in, heard.take());
        let m = m?;
        ch.metrics_in.count(&m);
        kinds.count(&m);
        let msg = match m {
            Message::Handshake(h) => {
                let o = validate_handshake(swarm, &h.options)?;
                let Some(e) = o.epoch else {
                    continue;
                };
                match swarm.sync_epoch(e.timestamp, e.signature) {
                    Ok(true) => {
                        // A newer epoch: the stream restarted. The store,
                        // verifier and every channel's handshake start over.
                        swarm.reset();
                        drain_swarm(core, control, key, now);
                    }
                    Ok(false) => {}
                    Err(EpochError::OutOfDate) => continue,
                    Err(e) => return Err(e.into()),
                }
                if let Some((_, ch)) = channel_mut(&mut core.swarms, key, peer) {
                    ch.handshake = true;
                }
                Incoming::Handshake {
                    live_window: o.live_window.unwrap_or(0),
                }
            }
            Message::Restart => Incoming::Restart,
            Message::Data(d) => {
                let n = d.data.len() as u64;
                ch.read.add(n, now);
                if let Some(p) = core.peers.get_mut(peer) {
                    p.read.add(n, now);
                }
                let o = swarm.options();
                if let Some(meter) = meter.as_deref_mut()
                    && pushes
                {
                    let received = |x| {
                        let r = dispatch!(&*control, c => c.received(peer, key, x));
                        (r.requested, r.subscribed)
                    };
                    let chunks = pushed_chunks(
                        d.bin,
                        d.data.len(),
                        o.chunk_size,
                        |x| unit_number(o, x),
                        |x| o.stream_of(x),
                        received,
                    );
                    for c in chunks {
                        let pushed = MeterInput::Pushed {
                            peer,
                            swarm: key,
                            unit: c.unit,
                            stream: c.stream,
                            bytes: c.bytes,
                            requested: c.requested,
                            parent: c.parent,
                        };
                        meter.feed(now, pushed);
                    }
                }
                if !ch.handshake {
                    continue;
                }
                let store_from = swarm.store().store_from();
                let data = |fate| DataIn {
                    bin: d.bin,
                    sent_at: d.timestamp,
                    store_from,
                    fate,
                };
                // Behind the window (and the backlog) the chunk can't be
                // stored, and behind the verifier's ring its munro's
                // signature won't come again.
                if d.bin.base_right() < store_from.max(swarm.verifier().verifiable_from()) {
                    let m = &mut ch.metrics_in;
                    m.stale_data = m.stale_data.saturating_add(1);
                    m.stale_bytes = m.stale_bytes.saturating_add(n);
                    Incoming::Data(data(DataFate::Stale))
                } else {
                    match swarm.handle_data(&mut ch.verifier, d.bin, d.data, d.zeros) {
                        Ok(published) => {
                            if published.new {
                                let m = &mut ch.metrics_in;
                                m.new_bytes = m.new_bytes.saturating_add(n);
                                if let Some(p) = core.peers.get_mut(peer) {
                                    p.useful.add(n, now);
                                }
                            }
                            let signed = swarm.verifier().signed_at(d.bin);
                            drain_swarm(core, control, key, now);
                            Incoming::Data(data(DataFate::Stored {
                                new: published.new,
                                signed,
                            }))
                        }
                        Err(_) => {
                            let m = &mut ch.metrics_in;
                            m.invalid_data = m.invalid_data.saturating_add(1);
                            m.invalid_chunk = m.invalid_chunk.saturating_add(d.bin.base_length());
                            m.invalid_bytes = m.invalid_bytes.saturating_add(n);
                            Incoming::Data(data(DataFate::Invalid))
                        }
                    }
                }
            }
            Message::Integrity(i) => {
                swarm.handle_integrity(&mut ch.verifier, i.bin, i.hash);
                continue;
            }
            Message::SignedIntegrity(i) => {
                swarm.handle_signed_integrity(
                    &mut ch.verifier,
                    i.bin,
                    i.timestamp,
                    i.dataless,
                    i.signature,
                );
                continue;
            }
            // Ignored: a request counts as answered when its data arrives.
            Message::Ack(_) => continue,
            Message::Have(h) => Incoming::Have(h.bin),
            Message::Request(r) => Incoming::Request(r.bin),
            Message::Cancel(c) => Incoming::Cancel(c.bin),
            Message::Choke => Incoming::Choke,
            Message::Unchoke => Incoming::Unchoke,
            Message::Ping(p) => Incoming::Ping(p.nonce),
            Message::Pong(p) => Incoming::Pong(p.nonce),
            Message::StreamRequest(s) => Incoming::StreamRequest {
                stream: s.stream,
                bin: s.bin,
            },
            Message::StreamCancel(s) => Incoming::StreamCancel(s.stream),
            Message::StreamOpen(s) => Incoming::StreamOpen {
                stream: s.stream,
                bin: s.bin,
            },
            Message::StreamClose(s) => Incoming::StreamClose(s.stream),
            Message::Announce(a) => Incoming::Announce(a),
            Message::HavePace(p) => Incoming::HavePace(p),
            Message::PushRead(r) => Incoming::PushRead(r),
            // The reader stops at End.
            Message::End => continue,
        };
        heard = Some(call!(core, control, now, |c, cx| c.message(cx, peer, key, msg))?);
    }
    if let Some((_, ch)) = channel_mut(&mut core.swarms, key, peer) {
        count_heard(&mut ch.metrics_in, heard);
        if kinds.only_haves() {
            ch.metrics_in.have_only_payloads += 1;
        }
    }
    Ok(())
}

impl Runner {
    /// A runner without swarms or peers, with the default controller
    /// ([`SwarmControllerKind::default`]). `rng` is the node's one rng
    /// ([`Cx::rng`]).
    pub fn new(rng: DetRng) -> Runner {
        Runner::with_controller(rng, SwarmControllerKind::default())
    }

    /// A runner without swarms or peers, with the controller `kind`.
    pub fn with_controller(rng: DetRng, kind: SwarmControllerKind) -> Runner {
        // invariant: a kind is made of a registered name alone
        // (`SwarmControllerKind::from_name`, its default); a build with
        // test-support has `SwarmControllerKind::unregistered` too, whose
        // kinds go to the tests of metrics' readers, never to a runner.
        #[allow(clippy::expect_used)]
        let control = registry::make(kind.name()).expect("a kind names a registered controller");
        Runner {
            core: Core {
                swarms: SlotMap::with_key(),
                peers: SlotMap::with_key(),
                rng,
                events: Events::default(),
                tap: Tap::default(),
                changed: BTreeSet::new(),
            },
            control,
            kind,
            next_tick: Time::NIL,
            last_now: Time::NIL,
            pushing: 0,
            uplink: None,
            best_windows: None,
            upload: UploadMeter::new(),
            closed: ChannelTotals::default(),
            push_read: false,
            frames_read: 0,
        }
    }

    /// Which controller the runner holds.
    pub fn controller(&self) -> SwarmControllerKind {
        self.kind
    }

    /// The legacy controller, when the runner holds it: its stats and logs.
    pub fn legacy(&self) -> Option<&Legacy> {
        match &self.control {
            Control::Legacy(l) => Some(l),
            Control::Other(_) => None,
        }
    }

    /// The legacy controller, when the runner holds it, with the calls that
    /// change what it queues.
    pub fn legacy_mut(&mut self) -> Option<LegacyMut<'_>> {
        match &mut self.control {
            Control::Legacy(l) => Some(LegacyMut {
                legacy: l,
                core: &mut self.core,
                now: self.last_now,
            }),
            Control::Other(_) => None,
        }
    }

    // --- the upload meter -------------------------------------------------

    /// Which meter reads the node's upload capacity, by its role
    /// ([`UploadMeterKind::Main`] at first), for everything its push policy
    /// decides by one ([`crate::upload_meter`]). Where that is another than it
    /// had, the meter is a new one, which has read nothing; so it is as a swarm
    /// that comes or goes changes the role. The uplink meter and the carried
    /// meter read the children's PUSH_READs, and have none without
    /// [`Self::set_push_read`]; while the node has either
    /// ([`Self::runs_uplink_meter`], [`Self::runs_carried_meter`]) it takes
    /// them all, at each tick ([`Self::take_push_reads`]).
    pub fn set_upload_meter(&mut self, kind: UploadMeterKind) {
        self.upload.set_kind(kind);
        self.pick_upload_meter();
    }

    /// Whether the driver reads what the transport of every link it makes holds
    /// unsent (`false` at first). Where it doesn't, a node whose kind and role
    /// are the uplink meter's has it only while a link there has told it
    /// something in the last [`SENSED_FOR`]: the driver read that link's level
    /// ([`Self::set_peer_unsent`]), or a PUSH_READ was taken from it. Else it has
    /// the busy time's ([`crate::upload_meter`], "A node that can be blind").
    /// The pick is made again at each tick.
    pub fn set_reads_unsent(&mut self, reads: bool) {
        self.upload.set_reads_unsent(reads);
        self.pick_upload_meter();
    }

    /// Whether the node's meter is the uplink meter, which reads what its
    /// transports hold unsent ([`Self::set_peer_unsent`]).
    pub fn runs_uplink_meter(&self) -> bool {
        self.upload.runs_uplink()
    }

    /// Whether the node's meter is the carried meter
    /// ([`UploadMeterKind::Carried`]), which takes what the meter log keeps,
    /// log or not: each link's kind ([`Self::set_peer_link`]), what its
    /// transport took ([`Self::note_link_written`]) and what it holds unsent
    /// ([`Self::set_peer_unsent`]).
    pub fn runs_carried_meter(&self) -> bool {
        self.upload.runs_carried()
    }

    /// Whether the driver is to pass what its transports hold unsent
    /// ([`Self::set_peer_unsent`]): the node's meter wants them
    /// ([`Self::meter_wants_unsent`]), or the meter log is on.
    pub fn wants_unsent(&self) -> bool {
        self.upload.wants_levels() || self.upload.logging()
    }

    /// Whether the node's meter wants the unsent levels: it is the uplink
    /// meter, or would be if the driver read one, or the carried meter. A
    /// driver that samples them on
    /// a period of its own keeps this one's apart from the log's, so that the
    /// log doesn't move when the meter's samples fall.
    pub fn meter_wants_unsent(&self) -> bool {
        self.upload.wants_levels()
    }

    /// Turns the meter log ([`crate::meter_log`]) on or off (off at first):
    /// what the node's meter takes, and the node's facts, kept until
    /// [`Self::drain_meter_log`]. Turn it on before the runner's first peer
    /// and swarm: a log that missed what came before counts a record lost.
    /// It changes nothing the node does.
    pub fn set_meter_log(&mut self, on: bool) {
        let late = !self.last_now.is_nil() || !self.core.swarms.is_empty();
        let peers = self.core.peers.keys();
        self.upload.set_log(on, late, self.last_now, peers);
    }

    /// Hands the meter log's records since the last call to `f`, in order, and
    /// returns how many its cap ([`crate::meter_log::METER_LOG_CAP`]) left
    /// out: drain often enough that it is 0.
    pub fn drain_meter_log(&mut self, f: impl FnMut(MeterRecord)) -> u64 {
        self.upload.drain_log(f)
    }

    /// What carries `peer`'s link, for the meter log
    /// ([`Self::set_meter_log`]) and the carried meter, which alone take it.
    pub fn set_peer_link(&mut self, peer: PeerKey, kind: MeterLinkKind, now: Time) {
        if self.upload.takes_all() && self.core.peers.contains_key(peer) {
            self.upload.feed(now, MeterInput::Link { peer, kind });
        }
    }

    /// The transport under `peer`'s link took `bytes` into its send buffer
    /// ([`MeterInput::LinkWritten`]), for the meter log
    /// ([`Self::set_meter_log`]) and the carried meter, which alone take it.
    pub fn note_link_written(&mut self, peer: PeerKey, bytes: u64, now: Time) {
        if self.upload.takes_all() && self.core.peers.contains_key(peer) {
            self.upload
                .feed(now, MeterInput::LinkWritten { peer, bytes });
        }
    }

    /// What `peer`'s transport holds that it hasn't sent, as of now: a
    /// socket's unsent bytes or a data channel's buffered amount; `None`
    /// where the driver can't tell. The uplink meter and the carried meter alone
    /// read it; the meter log ([`Self::set_meter_log`]) keeps it, and levels
    /// asked for it alone are no word of the link to the pick. A peer the
    /// runner doesn't have has none.
    pub fn set_peer_unsent(&mut self, peer: PeerKey, bytes: Option<u64>, now: Time) {
        let Some(p) = self.core.peers.get_mut(peer) else {
            return;
        };
        if bytes.is_some() && (!self.upload.logging() || self.upload.wants_levels()) {
            p.sensed = now;
        }
        self.upload.feed(now, MeterInput::Unsent { peer, bytes });
    }

    /// Makes the node's meter the one its kind, its swarms' options and, where
    /// the driver doesn't read every link, the links pick
    /// ([`crate::upload_meter`], "Which meter a node has").
    fn pick_upload_meter(&mut self) {
        let now = self.last_now;
        let seeds = match &self.control {
            Control::Legacy(l) => l.seeds_adaptively(),
            Control::Other(_) => false,
        };
        let allocates = self.pushing == 1 && seeds;
        let sensed = self
            .core
            .peers
            .values()
            .any(|p| !p.sensed.is_nil() && now - p.sensed < SENSED_FOR);
        if self
            .upload
            .pick(allocates, seeds, sensed, self.core.peers.keys(), now)
        {
            self.upload.log_pick(self.core.peers.keys());
            let blank = self.upload.blank();
            if let Control::Legacy(l) = &mut self.control {
                l.meter_started(now, blank);
            }
            for rs in self.core.swarms.values_mut() {
                rs.uplink.reading = blank;
            }
        }
    }

    /// The meter's tick, while any swarm pushes: the links' paths and, for
    /// the uplink meter, the carried meter or the log, the children's reports
    /// and the swarms' facts; for the carried meter or the log the whole tick
    /// the log keeps. With neither it allocates nothing but the reports it
    /// takes.
    fn tick_meter(&mut self, now: Time) {
        if self.pushing == 0 {
            return;
        }
        let whole = self.upload.takes_all();
        let facts = whole || self.upload.runs_uplink();
        let reports = if facts {
            self.take_push_reads()
        } else {
            Vec::new()
        };
        let Runner {
            core,
            control,
            upload,
            ..
        } = self;
        let mut swarms = core
            .swarms
            .iter()
            .filter(|_| facts)
            .filter(|(_, rs)| !rs.channels.is_empty())
            .filter_map(|(key, _)| dispatch!(&mut *control, c => c.meter_facts(now, key, whole)));
        let links = core.peers.iter().map(|(k, p)| (k, p.link_path));
        if !whole {
            let load = swarms.find_map(|s| s.seed_load());
            upload.take_tick(now, links, &reports, load);
            return;
        }
        let links = links.collect();
        let swarms = swarms.collect();
        let tick = MeterTick {
            links,
            reports,
            hint: upload.hint(),
            reads_unsent: upload.reads_unsent(),
            swarms,
            channels: channel_facts(core, control),
        };
        upload.feed(now, MeterInput::Tick(Box::new(tick)));
    }

    /// The node's upload capacity in bytes per second, when its driver
    /// knows it (an upload limit it was configured with); `None`, or 0,
    /// leaves the measurement alone. The meter reads it as the capacity,
    /// or the measurement where that shows a saturated link below it (the
    /// uplink meter's: where that is less): the controller's next
    /// [`Uplink`] carries it ([`Uplink::hint`]), and every swarm's readings
    /// ([`Self::uplink_readings`]) take it at once. It comes from the node's
    /// own configuration, never from a peer. A test's meter
    /// ([`UploadMeterKind::Told`]) takes it as the capacity whatever it
    /// measures, 0 too.
    pub fn set_upload_capacity(&mut self, bytes_per_sec: Option<u64>) {
        let told = self.upload.told();
        let hint = bytes_per_sec.filter(|&b| b > 0 || told);
        self.upload.feed_untimed(MeterInput::Hint(hint));
        if let Control::Legacy(l) = &mut self.control {
            l.upload_hint(hint);
        }
        for rs in self.core.swarms.values_mut() {
            rs.uplink.hint = hint;
        }
    }

    // --- the link's path --------------------------------------------------

    /// The driver's measure of the link to `peer` as of its latest echo
    /// ([`strims_base::path`]: vnic's probes, or a simulation's model of
    /// them), or `None` before one. The driver sets it every pass, so it is
    /// never older than the pass. The upload meter's queueing delay reads
    /// it.
    pub fn set_peer_path(&mut self, peer: PeerKey, reading: Option<PathReading>) {
        if let Some(p) = self.core.peers.get_mut(peer) {
            p.link_path = reading;
            self.best_windows = None;
        }
    }

    /// A round trip of the link to `peer`, from the driver's path measure:
    /// one call per echo, for the controller
    /// ([`SwarmController::path_sample`]).
    pub fn on_path_sample(&mut self, peer: PeerKey, sample: PathSample) {
        if !self.core.peers.contains_key(peer) {
            return;
        }
        let now = self.last_now;
        call!(&mut self.core, &mut self.control, now, |c, cx| c
            .path_sample(cx, peer, &sample));
    }

    // --- tap ------------------------------------------------------------

    /// Sets what the tap reports (it starts off); see [`TapEvent`]. A
    /// decision the tap doesn't report costs a flag check, and a tap that
    /// reports nothing holds no memory.
    pub fn set_tap(&mut self, level: TapLevel) {
        self.core.tap.set(level != TapLevel::Off);
        dispatch!(&mut self.control, c => c.set_tap(level));
    }

    /// Hands the tap's events to `f`: the runner's, then the controller's,
    /// then a [`TapKind::Lost`] if any were dropped. Drain after every call
    /// whose events must stay apart from the next call's: each buffer holds
    /// [`TAP_CAP`](crate::TAP_CAP) events.
    pub fn drain_tap(&mut self, mut f: impl FnMut(TapEvent)) {
        let mut lost = self.core.tap.drain(&mut f);
        lost = lost.saturating_add(dispatch!(&mut self.control, c => c.drain_tap(&mut f)));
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
        self.core.swarms.iter().map(|(k, rs)| (k, &rs.swarm))
    }

    /// The peers and their ids.
    pub fn peers(&self) -> impl Iterator<Item = (PeerKey, &[u8])> + '_ {
        self.core.peers.iter().map(|(k, p)| (k, p.id.as_slice()))
    }

    /// The running channels: peer, swarm, our channel id and the peer's.
    pub fn channels(&self) -> impl Iterator<Item = (PeerKey, SwarmKey, u64, u64)> + '_ {
        self.core.swarms.iter().flat_map(|(key, rs)| {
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
        }
        if let Control::Legacy(l) = &mut self.control {
            l.touch_clock(now);
        }
    }

    /// Feeds the upload meter whether any data is queued that the node
    /// would send now (while a swarm pushes), and whether any is for a peer
    /// whose link doesn't hold it back ([`holds_back`]), by the
    /// controller's [`queued`](SwarmController::queued).
    fn observe_upload(&mut self, now: Time) {
        if self.pushing == 0 {
            return;
        }
        let Runner {
            core,
            control,
            best_windows,
            upload,
            ..
        } = self;
        let best = *best_windows.get_or_insert_with(|| {
            let mut best = [0.0; 2];
            for p in core.peers.values() {
                let w = window(p.link_path);
                if w > best[0] {
                    best = [w, best[0]];
                } else if w > best[1] {
                    best[1] = w;
                }
            }
            best
        });
        let (mut backlog, mut budget, mut pushes) = (false, false, false);
        let peers = &mut core.peers;
        dispatch!(&mut *control, c => c.queued(now, &mut |key, b| {
            let Some(p) = peers.get_mut(key) else {
                return;
            };
            if !b.any {
                p.queued_since = Time::NIL;
                return;
            }
            if p.queued_since.is_nil() {
                p.queued_since = now;
            }
            if b.sendable {
                backlog = true;
                budget |= !holds_back(p.link_path, now - p.queued_since, best);
            }
            pushes |= b.pushes;
        }));
        let queued = MeterInput::Queued {
            backlog,
            budget,
            pushes,
        };
        upload.feed(now, queued);
    }

    // --- swarms ---------------------------------------------------------

    /// Adds a swarm, e.g. one returned by [`Writer::new`].
    pub fn add_swarm(&mut self, swarm: Swarm) -> SwarmKey {
        let key = self.core.swarms.insert(RunnerSwarm {
            swarm,
            channels: IndexMap::default(),
            pushes: false,
            uplink: UploadInfo::default(),
        });
        let now = self.last_now;
        call!(&mut self.core, &mut self.control, now, |c, cx| c
            .swarm_added(cx, key));
        let pushes = dispatch!(&self.control, c => c.pushes(key));
        if let Some(rs) = self.core.swarms.get_mut(key) {
            rs.pushes = pushes;
        }
        if pushes {
            self.pushing += 1;
        }
        let added = MeterInput::SwarmAdded {
            swarm: key,
            hybrid: pushes,
        };
        self.upload.feed_untimed(added);
        self.pick_upload_meter();
        self.core.tap.push(TapEvent {
            swarm: Some(key),
            peer: None,
            kind: TapKind::SwarmAdded,
        });
        key
    }

    /// Stops the swarm's channels and returns it. The controller keeps
    /// what it logged of it ([`Legacy::take_forecasts`]).
    pub fn remove_swarm(&mut self, key: SwarmKey) -> Option<Swarm> {
        let peers: Vec<PeerKey> = self
            .core
            .swarms
            .get(key)?
            .channels
            .keys()
            .copied()
            .collect();
        for peer in peers {
            self.stop_channel(key, peer);
        }
        self.core.events.readable.remove(&key);
        let rs = self.core.swarms.remove(key)?;
        let now = self.last_now;
        call!(&mut self.core, &mut self.control, now, |c, cx| c
            .swarm_removed(cx, key));
        self.core.tap.push(TapEvent {
            swarm: Some(key),
            peer: None,
            kind: TapKind::SwarmRemoved,
        });
        if rs.pushes {
            self.pushing = self.pushing.saturating_sub(1);
        }
        let swarm = rs.swarm;
        let removed = MeterInput::SwarmRemoved(key);
        self.upload.feed_untimed(removed);
        self.pick_upload_meter();
        Some(swarm)
    }

    /// The swarm, for reading.
    pub fn swarm(&self, key: SwarmKey) -> Option<&Swarm> {
        self.core.swarms.get(key).map(|rs| &rs.swarm)
    }

    /// The swarm, for publishing, resetting or recovering readers. Chunks
    /// published through the guard reach the controller when it drops.
    pub fn swarm_mut(&mut self, key: SwarmKey, now: Time) -> Option<SwarmMut<'_>> {
        if !self.core.swarms.contains_key(key) {
            return None;
        }
        Some(SwarmMut {
            runner: self,
            key,
            now,
        })
    }

    /// Hands the swarm's queued events to the controller, as a local write
    /// ends.
    fn drain(&mut self, key: SwarmKey, now: Time) {
        if !self.core.swarms.contains_key(key) {
            return;
        }
        drain_swarm(&mut self.core, &mut self.control, key, now);
        self.observe_upload(now);
        call!(&mut self.core, &mut self.control, now, |c, cx| c
            .publish_end(cx, key));
    }

    /// Publishes `data` through `writer` into the swarm; new chunks reach
    /// the controller before it returns.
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
    /// reach the controller before it returns.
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
    /// lacks must come from peers, [`Rewind::Pending`]: the controller
    /// fetches them as the store's backlog ([`SwarmController::rewind`]),
    /// which stores them for local readers alone (they are never announced,
    /// pushed or counted in the store rate). Call again at the swarm's next
    /// [`Event::Readable`]. So too before the swarm's first read position.
    /// Readers asking for chunks one backlog holds share it; an earlier
    /// chunk extends it.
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
    /// fit the ring's free slots. A backlog whose only holders never answer
    /// stays pending until it leaves their windows, so callers bound a
    /// rewind with a deadline of their own and [`Runner::cancel_rewind`].
    pub fn rewind(
        &mut self,
        key: SwarmKey,
        reader: &mut BufferReader,
        offset: u64,
        now: Time,
    ) -> Result<Rewind, RewindError> {
        self.touch_clock(now);
        let Some(rs) = self.core.swarms.get_mut(key) else {
            return Err(RewindError::Read(store::Error::Closed));
        };
        match rs.swarm.rewind_reader(reader, offset) {
            Ok(at) => return Ok(Rewind::Done(at)),
            Err(RewindError::Read(store::Error::WouldBlock)) => return Ok(Rewind::Pending),
            Err(RewindError::OutsideWindow) => {}
            Err(e) => return Err(e),
        }
        let cs = rs.swarm.store().chunk_size().max(1) as u64;
        let chunk = Bin((offset / cs).saturating_mul(2));
        call!(&mut self.core, &mut self.control, now, |c, cx| c
            .rewind(cx, key, chunk))?;
        let Some(rs) = self.core.swarms.get_mut(key) else {
            return Err(RewindError::Read(store::Error::Closed));
        };
        if rs.swarm.store().backlog().is_some() {
            return Ok(Rewind::Pending);
        }
        // the window holds every chunk of it
        rs.swarm.rewind_reader(reader, offset).map(Rewind::Done)
    }

    /// Stops fetching the swarm's backlog ([`Runner::rewind`]). A reader
    /// still waiting for it finds it gone at its next call, which may open
    /// it again.
    pub fn cancel_rewind(&mut self, key: SwarmKey, now: Time) {
        self.touch_clock(now);
        if !self.core.swarms.contains_key(key) {
            return;
        }
        call!(&mut self.core, &mut self.control, now, |c, cx| c
            .cancel_rewind(cx, key));
    }

    // --- peers ----------------------------------------------------------

    /// Adds a peer; `id` names it in the reports a swarm's seed asks for,
    /// so it must name the same peer at every node, in at most
    /// [`MAX_PEER_ID`](crate::codec::MAX_PEER_ID) bytes. The controller
    /// gives it an upload weight at once ([`SwarmController::peer_added`]),
    /// queued as an [`Event::QosWeight`].
    pub fn add_peer(&mut self, id: &[u8], now: Time) -> PeerKey {
        self.touch_clock(now);
        let key = self.core.peers.insert(RunnerPeer::new(id, now));
        self.upload.feed(now, MeterInput::PeerAdded(key));
        call!(&mut self.core, &mut self.control, now, |c, cx| c
            .peer_added(cx, key));
        self.core.tap.push(TapEvent {
            swarm: None,
            peer: Some(key),
            kind: TapKind::PeerAdded,
        });
        key
    }

    /// Stops the peer's channels and forgets it.
    pub fn remove_peer(&mut self, peer: PeerKey) {
        let Some(p) = self.core.peers.get(peer) else {
            return;
        };
        let swarms: Vec<SwarmKey> = p.channels.values().copied().collect();
        for key in swarms {
            self.stop_channel(key, peer);
        }
        self.core.peers.remove(peer);
        let now = self.last_now;
        call!(&mut self.core, &mut self.control, now, |c, cx| c
            .peer_removed(cx, peer));
        let removed = MeterInput::PeerRemoved {
            peer,
            clock: self.last_now,
        };
        self.upload.feed_untimed(removed);
        self.best_windows = None;
        self.core.events.transmit.remove(&peer);
        self.core.events.weights.remove(&peer);
        self.core.tap.push(TapEvent {
            swarm: None,
            peer: Some(peer),
            kind: TapKind::PeerRemoved,
        });
    }

    /// The id given to [`Runner::add_peer`].
    pub fn peer_id(&self, peer: PeerKey) -> Option<&[u8]> {
        self.core.peers.get(peer).map(|p| p.id.as_slice())
    }

    /// The swarms running a channel with `peer`, in the order of our
    /// channel ids (empty for an unknown peer).
    pub fn peer_swarms(&self, peer: PeerKey) -> impl Iterator<Item = SwarmKey> + '_ {
        self.core
            .peers
            .get(peer)
            .into_iter()
            .flat_map(|p| p.channels.values().copied())
    }

    /// The driver's measure of the link to `peer` ([`Runner::set_peer_path`]).
    pub fn peer_path(&self, peer: PeerKey) -> Option<PathReading> {
        self.core.peers.get(peer).and_then(|p| p.link_path)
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
            core,
            control,
            next_tick,
            ..
        } = self;
        let p = core.peers.get_mut(peer).ok_or(RunnerError::UnknownPeer)?;
        let rs = core
            .swarms
            .get_mut(swarm)
            .ok_or(RunnerError::UnknownSwarm)?;
        if rs.channels.contains_key(&peer) {
            return Err(RunnerError::ChannelRunning);
        }
        if p.channels.contains_key(&channel) {
            return Err(RunnerError::ChannelInUse);
        }
        p.channels.insert(channel, swarm);
        if rs.channels.is_empty() {
            rs.uplink = UploadInfo::default();
        }
        // The clock doesn't tick while no channel runs; the first tick after
        // an idle spell is a full interval away, not in the past.
        if *next_tick < now {
            *next_tick = now + TICK_INTERVAL;
        }
        core.tap.push(TapEvent {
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
                handshake: false,
            },
        );
        call!(core, control, now, |c, cx| c
            .channel_opened(cx, peer, swarm));
        Ok(())
    }

    /// Stops `swarm` with `peer`.
    pub fn stop_swarm(&mut self, peer: PeerKey, swarm: SwarmKey) {
        self.stop_channel(swarm, peer);
    }

    /// Stops a channel; with the swarm's last channel its backlog closes.
    fn stop_channel(&mut self, key: SwarmKey, peer: PeerKey) {
        let Runner {
            core,
            control,
            closed,
            last_now,
            ..
        } = self;
        let Some(rs) = core.swarms.get_mut(key) else {
            return;
        };
        let Some(ch) = rs.channels.shift_remove(&peer) else {
            return;
        };
        closed.inbound.merge(&ch.metrics_in);
        closed.outbound.merge(&ch.metrics_out);
        core.tap.push(TapEvent {
            swarm: Some(key),
            peer: Some(peer),
            kind: TapKind::ChannelClosed,
        });
        if let Some(p) = core.peers.get_mut(peer) {
            p.channels.remove(&ch.id);
        }
        call!(core, control, *last_now, |c, cx| c
            .channel_closed(cx, peer, key));
        // nothing fetches the backlog without channels
        if let Some(rs) = core.swarms.get_mut(key)
            && rs.channels.is_empty()
            && rs.swarm.store().backlog().is_some()
        {
            rs.swarm.close_backlog();
            core.events.readable.insert(key);
        }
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
        if self.upload.takes_all() && self.core.peers.contains_key(peer) {
            self.upload.feed(now, MeterInput::Received { peer, read });
        }
        self.uplink = self.upload_info(now);
        let up = self.uplink.map(Uplink::new);
        call!(&mut self.core, &mut self.control, now, |c, cx| c
            .uplink(cx, up.as_ref()));
        let r = self.handle_frame_inner(peer, now, read, body);
        call!(&mut self.core, &mut self.control, now, |c, cx| c.frame_end(
            cx,
            peer,
            r.is_ok()
        ));
        self.observe_upload(now);
        r
    }

    fn handle_frame_inner(
        &mut self,
        peer: PeerKey,
        now: Time,
        read: FrameRead,
        body: &[u8],
    ) -> Result<(), RunnerError> {
        let Runner {
            core,
            control,
            push_read,
            frames_read,
            upload: meter,
            uplink,
            ..
        } = self;
        let mut meter = Some(meter).filter(|m| m.takes_all());
        if !core.peers.contains_key(peer) {
            return Err(RunnerError::UnknownPeer);
        }
        let frame = push_read.then(|| {
            *frames_read = frames_read.wrapping_add(1);
            FrameMark::new(*frames_read, read)
        });
        for item in FrameReader::new(body) {
            let (h, payload) = item?;
            let Some(&key) = core
                .peers
                .get(peer)
                .and_then(|p| p.channels.get(&h.channel))
            else {
                continue;
            };
            if let Some(rs) = core.swarms.get_mut(key)
                && rs.pushes
                && let Some(info) = *uplink
            {
                rs.uplink = info;
            }
            call!(core, control, now, |c, cx| c
                .payload_begins(cx, peer, key, frame));
            handle_payload(
                core,
                control,
                meter.as_deref_mut(),
                key,
                peer,
                now,
                h.byte_len(),
                payload,
            )?;
        }
        Ok(())
    }

    /// What the controller takes of the upload now, while any swarm
    /// pushes.
    fn upload_info(&mut self, now: Time) -> Option<UploadInfo> {
        if self.pushing == 0 {
            return None;
        }
        self.upload.feed(now, MeterInput::Info)
    }

    // --- output ---------------------------------------------------------

    /// True while `peer` has a write cycle in progress: call
    /// [`Runner::poll_transmit`] until it's false.
    pub fn wants_transmit(&self, peer: PeerKey) -> bool {
        dispatch!(&self.control, c => c.wants_write(peer))
    }

    /// Fills `buf` with one frame body for `peer` and returns its length:
    /// what the controller writes ([`SwarmController::write`]). Returns 0
    /// when there is nothing to send.
    pub fn poll_transmit(&mut self, peer: PeerKey, now: Time, buf: &mut [u8]) -> usize {
        if !self.wants_transmit(peer) {
            return 0;
        }
        let Runner {
            core,
            control,
            upload,
            ..
        } = self;
        let (off, control_bytes, header) = {
            let mut cx = Cx::new(core, now);
            let mut frame = Frame::new(&mut cx, upload, buf, peer, FRAME_HEADER_LEN);
            dispatch!(&mut *control, c => c.write(&mut frame));
            frame.finish()
        };
        settle(core, control, now);
        if control_bytes > 0 {
            // Without data the header is the control's.
            let taken = MeterInput::Taken {
                peer,
                class: Class::Control,
                bytes: control_bytes.saturating_add(header),
                swarm: None,
                unit: None,
            };
            upload.feed(now, taken);
        }
        if self.pushing > 0 {
            if off > 0 {
                let wrote = MeterInput::Wrote {
                    peer,
                    bytes: off as u64,
                };
                self.upload.feed(now, wrote);
            }
            self.observe_upload(now);
        }
        off
    }

    // --- timers ---------------------------------------------------------

    /// The next tick while any channel runs, or an earlier call the
    /// controller asks for ([`SwarmController::poll_timeout`]). `None`
    /// while no channel runs: peers without channels have nothing to tick,
    /// which keeps idle runners free.
    pub fn poll_timeout(&self) -> Option<Time> {
        let idle = self.core.swarms.values().all(|rs| rs.channels.is_empty());
        if self.next_tick.is_nil() || idle {
            return None;
        }
        let t = self.next_tick;
        let asked = dispatch!(&self.control, c => c.poll_timeout());
        Some(asked.map_or(t, |a| t.min(a)))
    }

    /// The controller's [`timeout`](SwarmController::timeout), and the tick
    /// if it is due: the upload meter's, then the controller's
    /// ([`SwarmController::tick`]).
    pub fn handle_timeout(&mut self, now: Time) {
        self.touch_clock(now);
        call!(&mut self.core, &mut self.control, now, |c, cx| c
            .timeout(cx));
        if now < self.next_tick {
            self.observe_upload(now);
            return;
        }
        let behind = (now - self.next_tick).as_nanos() / TICK_INTERVAL.as_nanos() + 1;
        self.next_tick += TICK_INTERVAL * behind;

        if self.upload.pends() {
            self.pick_upload_meter();
        }
        self.tick_meter(now);
        self.uplink = self.upload_info(now);
        let up = self.uplink.map(Uplink::new);
        call!(&mut self.core, &mut self.control, now, |c, cx| c
            .uplink(cx, up.as_ref()));
        if let Some(info) = self.uplink {
            for rs in self.core.swarms.values_mut() {
                if rs.pushes && !rs.channels.is_empty() {
                    rs.uplink = info;
                }
            }
        }
        call!(&mut self.core, &mut self.control, now, |c, cx| c.tick(cx));
        self.observe_upload(now);
    }

    /// The peer's upload weight, as the controller last set it.
    pub fn peer_qos_weight(&self, peer: PeerKey) -> Option<u64> {
        self.core.peers.get(peer).and_then(|p| p.qos_weight)
    }

    /// The bytes of data the peer sent that verified and were new to us,
    /// in all.
    pub fn peer_useful(&self, peer: PeerKey) -> Option<u64> {
        self.core.peers.get(peer).map(|p| p.useful.count())
    }

    /// The upload meter's readings as `swarm` last took them, while the
    /// controller pushes in it ([`SwarmController::pushes`]) and it has
    /// channels: those the runner gave the controller
    /// ([`SwarmController::uplink`]) with the swarm's latest payload from a
    /// peer or the latest tick, with the driver's latest hint
    /// ([`Self::set_upload_capacity`]) and a new meter's first reading
    /// taken at once; blank from its first channel on and from each reset
    /// of its store. Every swarm reads the node's one meter.
    pub fn uplink_readings(&self, swarm: SwarmKey) -> Option<UplinkReadings> {
        let rs = self.core.swarms.get(swarm)?;
        if !rs.pushes || rs.channels.is_empty() {
            return None;
        }
        let u = &rs.uplink;
        Some(UplinkReadings {
            rate: u.rate,
            busy_permille: (u.busy * 1000.0) as u32,
            capacity: u.relay_capacity().map_or(0, |c| c as u64),
            queue_delay: u.queue_delay,
        })
    }

    /// The next notification: readable swarms, peers to poll, then weight
    /// changes.
    pub fn poll_event(&mut self) -> Option<Event> {
        if let Some(key) = self.core.events.readable.pop_first() {
            return Some(Event::Readable(key));
        }
        while let Some(peer) = self.core.events.transmit.pop_first() {
            if self.wants_transmit(peer) {
                return Some(Event::Transmit(peer));
            }
        }
        if let Some((peer, weight)) = self.core.events.weights.pop_first() {
            return Some(Event::QosWeight { peer, weight });
        }
        None
    }

    // --- metrics --------------------------------------------------------

    /// The peer's data transfer totals and rates, overall and per swarm.
    pub fn peer_metrics(&mut self, peer: PeerKey, now: Time) -> Option<PeerMetricsSnapshot> {
        let Core { swarms, peers, .. } = &mut self.core;
        let p = peers.get_mut(peer)?;
        let metrics = MetricsSnapshot {
            read: p.read.snapshot(now),
            write: p.write.snapshot(now),
        };
        let swarms = p
            .channels
            .values()
            .copied()
            .filter_map(|key| {
                let ch = swarms.get_mut(key)?.channels.get_mut(&peer)?;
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

    /// The channel's message counters.
    pub fn channel_stats(&self, peer: PeerKey, swarm: SwarmKey) -> Option<ChannelStats> {
        let ch = self.core.swarms.get(swarm)?.channels.get(&peer)?;
        Some(ChannelStats {
            inbound: ch.metrics_in,
            outbound: ch.metrics_out,
        })
    }

    /// Every channel's message counters since the runner started, closed
    /// channels' included.
    pub fn channel_totals(&self) -> ChannelTotals {
        let mut t = self.closed;
        for ch in self
            .core
            .swarms
            .values()
            .flat_map(|rs| rs.channels.values())
        {
            t.inbound.merge(&ch.metrics_in);
            t.outbound.merge(&ch.metrics_out);
        }
        t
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
        dispatch!(&mut self.control, c => c.set_push_read(on));
        if !on {
            for p in self.core.peers.values_mut() {
                p.push_reads.clear();
            }
        }
    }

    /// Scales the utilization targets by `margin` (1 at first), each capped
    /// ([`UtilizationTargets::scaled`]): for a sim's study of how close to
    /// its capacity a swarm can run. The uplink meter holds the copies a
    /// budget pays for at the budget's share, and the legacy controller
    /// scales admission's, shedding's and an adaptive seed's budget's
    /// ([`Legacy::set_utilization_margin`]). Every real node keeps 1. Set it
    /// before the runner's first channel. A meter log doesn't carry it: a
    /// replay of one of another margin reads as at 1.
    pub fn set_utilization_margin(&mut self, margin: f64) {
        let targets = UtilizationTargets::scaled(margin);
        self.upload.set_alloc(targets.alloc);
        if let Control::Legacy(l) = &mut self.control {
            l.set_utilization_margin(margin);
        }
    }

    /// The reports children sent that were taken since the last call
    /// ([`PushReadReport`]), of the peers still added: the latest 16 of a
    /// peer, whatever their swarms. They are sorted by when they were handed
    /// over ([`PushReadReport::at`], the driver's clock, whole ms): a peer's
    /// own in the order they came, unless its clock went back, and those of
    /// one time by peer, in the peers' order, whichever came first. Where the
    /// node's upload meter is one that reads them ([`Self::runs_uplink_meter`],
    /// [`Self::runs_carried_meter`]), or its meter log is on
    /// ([`Self::set_meter_log`]), the tick takes them first.
    pub fn take_push_reads(&mut self) -> Vec<PushReadReport> {
        let mut out: Vec<PushReadReport> = Vec::new();
        for p in self.core.peers.values_mut() {
            out.extend(p.push_reads.drain(..));
        }
        out.sort_by_key(|r| r.at);
        out
    }
}

/// The channels of every swarm that pushes, for the meter log.
fn channel_facts(core: &Core, control: &Control) -> Vec<ChannelFacts> {
    let mut out = Vec::new();
    for (swarm, rs) in &core.swarms {
        if !rs.pushes {
            continue;
        }
        let chunk = rs.swarm.options().chunk_size as u64;
        for &peer in rs.channels.keys() {
            if !core.peers.contains_key(peer) {
                continue;
            }
            let r = dispatch!(control, c => c.channel_report(peer, swarm));
            out.push(ChannelFacts {
                peer,
                swarm,
                takes: r.takes,
                gives: r.gives,
                queued_push_bytes: r.queued_push.saturating_mul(chunk),
                queued_answer_bytes: r.queued_answer.saturating_mul(chunk),
            });
        }
    }
    out
}

/// The number of the integrity unit holding `b` in a swarm of these
/// options, as a PUSH_READ names it ([`ReadUnit::unit`]): a munro's under
/// Merkle trees, `b`'s own otherwise.
pub(crate) fn unit_number(o: &SwarmOptions, b: Bin) -> u32 {
    let layer = if o.integrity.protection_method == ProtectionMethod::MERKLE_TREE {
        u64::from(o.chunks_per_signature.trailing_zeros())
    } else {
        0
    };
    let bin = if b.layer() < layer {
        b.layer_shift(layer)
    } else {
        b
    };
    ReadUnit {
        bin,
        bytes: 0,
        span: Duration::ZERO,
    }
    .unit()
}

/// A chunk of a DATA that may have been pushed ([`MeterInput::Pushed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PushedChunk {
    pub(crate) unit: u32,
    pub(crate) stream: Stream,
    pub(crate) bytes: u32,
    pub(crate) requested: bool,
    pub(crate) parent: bool,
}

/// Of the data of a DATA at `b`, `len` bytes, in a swarm of `chunk_size`
/// byte chunks, the chunks that may have been pushed: those `received`
/// (requested, subscribed) says the node had no request open for with the
/// sender, and those of a stream it takes or asks to take from it. `unit`
/// and `stream` number a chunk's integrity unit and stream. The decoder
/// bounds `b` to a frame's payload.
pub(crate) fn pushed_chunks<'a>(
    b: Bin,
    len: usize,
    chunk_size: usize,
    unit: impl Fn(Bin) -> u32 + 'a,
    stream: impl Fn(Bin) -> Stream + 'a,
    received: impl Fn(Bin) -> (bool, bool) + 'a,
) -> impl Iterator<Item = PushedChunk> + 'a {
    let chunk_size = chunk_size.max(1);
    (0..b.base_length()).filter_map(move |i| {
        let bin = Bin(b.base_left().0 + 2 * i);
        let (requested, parent) = received(bin);
        if requested && !parent {
            return None;
        }
        let before = usize::try_from(i).unwrap_or(usize::MAX);
        let bytes = len
            .saturating_sub(before.saturating_mul(chunk_size))
            .min(chunk_size);
        Some(PushedChunk {
            unit: unit(bin),
            stream: stream(bin),
            bytes: u32::try_from(bytes).unwrap_or(u32::MAX),
            requested,
            parent,
        })
    })
}

/// A swarm borrowed from the [`Runner`] for publishing. When it drops, the
/// swarm's events reach the controller, so the controller has seen every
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
        &self.runner.core.swarms[self.key].swarm
    }
}

impl DerefMut for SwarmMut<'_> {
    fn deref_mut(&mut self) -> &mut Swarm {
        // invariant: as in `deref`.
        #[allow(clippy::indexing_slicing)]
        &mut self.runner.core.swarms[self.key].swarm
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
