// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The sans-IO composition of vnic, vpn and the ppspp runner, plus the
//! driver's bookkeeping: links, dials, peer exchanges, swarm readers and
//! publishers.
//!
//! Every vnic peer gets a runner peer and a writer on
//! [`ports::TRANSFER_PORT`] in the transfer QoS class, an RPC channel pair
//! on [`ports::PEER_RPC_CLIENT_PORT`] and [`ports::PEER_RPC_SERVER_PORT`]
//! in the peer RPC class (see `rpc`), and is bound to every network with
//! an `auto_bind_port`. vnic frames and send opportunities reach their
//! owner by [`Tag`].
//!
//! [`State`] owns no sockets and spawns nothing. The driver feeds it link
//! bytes, commands and the time; it fills the link transmit buffers the
//! driver hands to the link tasks, and queues the dials the driver starts.
//!
//! The egress pipeline ([`State::pump`]) follows the core crates' driver
//! contract: drain events, `vpn.flush`, `vnic.poll_egress` with
//! fill callbacks routed by owner [`Tag`], then move link transmit bytes to
//! the link tasks' recycled write buffers, or into in-process WebRTC data
//! channels.
//!
//! The WebRTC interface (`rtc`, when enabled) is a fourth state machine
//! here: the node's [`RtcEndpoint`](crate::rtc::RtcEndpoint) with every
//! peer connection, fed driver input and timers, its output flushed and
//! its events drained with the others.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::task::Poll;

use rand_core::SeedableRng;
use sha2::{Digest, Sha256};
use slotmap::{SecondaryMap, SlotMap};
use strims_base::rng::{DetRng, det_rng, fork};
use strims_base::time::{Duration, Stamp, Time};
use strims_kademlia::ID;
use strims_ppspp::meter_log::MeterLinkKind;
use strims_ppspp::store::{self, BufferReader};
use strims_ppspp::{
    FrameRead, Rewind, RewindError, Runner, RunnerError, SwarmId, SwarmKey, SwarmOptions, TapKind,
    TapLevel, UplinkReadings, UploadMeterKind, WriterOptions,
};
use strims_proto::types::{Cache, Key};
use strims_qos::ClassId;
use strims_vnic::{
    CandidateError, CloseReason, DialTarget, FRAME_HEADER_LEN, Fill, HostConfig, InboundFrame,
    LinkCandidatePool, LinkDescription, LinkInterface, LinkKind, PeerInitError, PeerKey as LinkKey,
    WriterId, ports,
};
use strims_vpn::{
    Event as VpnEvent, ExchangeId, HashTableGetId, HashTableGetOptions, HashTablePublisherId,
    NetworkId, PeerIndexHost, PeerIndexPublisherId, PeerIndexSearchId,
};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot};

use crate::CaptureSample;
use crate::adversary::{self, AdversaryPeer};
use crate::config::{
    DecisionSink, LinkSink, MeterSink, MetricsSink, NetworkOptions, NodeConfig, ParentSink,
    PeerRpcConfig, PpsppCapture, VpnPortConfig,
};
use crate::driver::{IdleOk, Interfaces, LinkProbe, TaskGuard, link_id};
use crate::error::{NodeError, ReadError};
use crate::event::{
    ChannelInfo, DecisionInfo, DecisionLogEntry, DriverMetrics, ForecastInfo, HaveInfo, HeldInfo,
    IndexHolder, IndexHolders, LegacyBin, LinkEvent, LinkInfo, LinkState, LogInfo, MeterLogEntry,
    NetworkInfo, NodeBin, NodeEvent, NodeMetrics, ParentInfo, ParentLogEntry, PathProbeInfo,
    PeerInfo, RequestInfo, RunnerMetrics, RunnerPeerInfo, SeedAllocationInfo, SeedNeighbourInfo,
    StoreInfo, SwarmBin, SwarmInfo, WriterInfo,
};

/// Bin edges [`NodeConfig::stats_bins`] keeps between snapshots; past it the
/// oldest go.
const MAX_BINS: usize = 1 << 16;
use crate::exchange::{Candidate, CandidateState};
use crate::rpc::Outgoing;
use crate::rtc::{RtcConn, RtcFactory};
use crate::vpn_port::VpnFrame;

mod rpc;
mod rtc;
mod vpn_port;

pub(crate) use rpc::{RpcChannelId, RpcSide};

type PpsppPeer = strims_ppspp::PeerKey;
pub(crate) type VnicHost = strims_vnic::Host<Tag>;
pub(crate) type VpnHost = strims_vpn::Host<u16>;

/// Rounds of the egress pipeline per [`State::pump`] before the driver
/// yields. Each round either moves bytes to a link task or handles events;
/// everything else waits on I/O or a timer.
const PUMP_ROUNDS: usize = 8;

/// The fewest hosts a search looks for while the peer budget has room.
const SEARCH_LIMIT_MIN: usize = 6;

/// The weight of the transfer (ppspp) QoS class under vnic's root.
const TRANSFER_QOS_WEIGHT: u64 = 1;

/// The most a ppspp frame body holds, unless its swarms' chunks need more
/// ([`ppspp_frame`]): about one 4 KiB chunk with its integrity and the
/// channels' control messages.
///
/// vnic frames a writer's data while its link has an MTU free and keeps
/// what it framed in send order: under `TCP_NOTSENT_LOWAT` a link's buffer
/// is one MTU plus one write, so a 64 KiB frame would leave up to 80 KiB
/// per link below the runner. There a push can no longer be dropped when
/// its deadline passes or go behind a fresher one, and the runner's busy
/// time, which the upload meter reads, doesn't see it: when the uplink
/// falls, every link's backlog drains at the new rate before anything new
/// goes. A frame is also how long QoS keeps every other peer waiting:
/// 13 ms at 5 Mbit/s for this size, 100 ms for a full frame.
const PPSPP_FRAME: usize = 8 * 1024;

/// The most a ppspp frame body holds: [`PPSPP_FRAME`], or room for two of
/// the largest chunks the runner's swarms send, so a chunk always fits
/// with its integrity.
fn ppspp_frame(runner: &Runner) -> usize {
    let chunk = runner
        .swarms()
        .map(|(_, s)| s.options().chunk_size)
        .max()
        .unwrap_or(0);
    PPSPP_FRAME.max(chunk.saturating_mul(2))
}

slotmap::new_key_type! {
    /// A dial in progress.
    pub struct DialId;
    /// A swarm reader handle.
    pub(crate) struct ReaderId;
    /// A swarm publisher (ppspp `Writer`) handle.
    pub(crate) struct PublisherId;
}

/// vnic's routing tag: which owner a frame or a send opportunity is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tag {
    /// vpn frames for a network (the port pair bound for the peer).
    Vpn(NetworkId),
    /// ppspp frames on `TRANSFER_PORT`, for the runner's peer.
    Ppspp(PpsppPeer),
    /// A channel of the peer's RPC pair.
    Rpc(LinkKey, RpcSide),
}

/// The driver's half of a link: the channels to its I/O tasks and its
/// recycled write buffers.
#[derive(Debug)]
pub(crate) struct LinkIo {
    /// Filled write buffers to the writer task (at most `free_write`'s
    /// initial count in flight).
    pub(crate) write_tx: mpsc::Sender<Vec<u8>>,
    /// Write buffers back from the writer task.
    pub(crate) free_write: Vec<Vec<u8>>,
    /// The write buffers the link has.
    pub(crate) write_buffers: usize,
    /// The most bytes per write: the link MTU, so a message transport
    /// sends at most one MTU per message.
    pub(crate) max_write: usize,
    /// A data channel's: each write is a message its reader takes whole,
    /// so writes end where frames do ([`strims_vnic::Host::poll_link_message`]).
    pub(crate) messages: bool,
    /// Read buffers back to the reader task.
    pub(crate) read_free_tx: mpsc::Sender<Vec<u8>>,
    /// Aborted when the link goes; the writer ends when `write_tx` drops.
    pub(crate) reader: TaskGuard,
    /// Lets the reader outwait its read timeout while the peer is
    /// established and hasn't sent a keepalive (see [`IdleOk`]).
    pub(crate) idle_ok: Option<IdleOk>,
    /// Reads the transport for the capture.
    pub(crate) probe: Option<Box<dyn LinkProbe>>,
}

impl Drop for LinkIo {
    /// The reader is aborted before the writer's channel closes.
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// A link's transport, as the node task sees it.
#[derive(Debug)]
enum LinkTransport {
    /// TCP, WebSocket, or a data channel the driver owns: I/O tasks and
    /// recycled buffers.
    Stream(LinkIo),
    /// An in-process data channel of the endpoint in [`State`].
    DataChannel(rtc::DataChannel),
}

impl LinkTransport {
    fn stream(&self) -> Option<&LinkIo> {
        match self {
            LinkTransport::Stream(io) => Some(io),
            LinkTransport::DataChannel(_) => None,
        }
    }
}

#[derive(Debug)]
struct LinkSlot {
    io: LinkTransport,
    kind: LinkKind,
    /// The dial that made the link; `None` for accepted and WebRTC links.
    dial: Option<DialId>,
    /// This node made the link: it dialed, or offered the WebRTC session.
    dialed: bool,
    /// A WebRTC link's connection.
    rtc: Option<RtcConn>,
}

/// Why a dial failed. A failed vnic handshake stops a candidate pool
/// (`CandidateError::PeerInit`).
#[derive(Clone, Debug)]
enum DialError {
    Connect(String),
    PeerInit(String),
    /// The link reached this node.
    OwnHost,
}

impl DialError {
    fn message(&self) -> &str {
        match self {
            DialError::Connect(m) | DialError::PeerInit(m) => m,
            DialError::OwnHost => "the peer is this node",
        }
    }

    fn into_node_error(self) -> NodeError {
        match self {
            DialError::OwnHost => NodeError::OwnHost,
            e => NodeError::Dial(e.message().to_owned()),
        }
    }
}

#[derive(Debug)]
struct Dial {
    target: DialTarget,
    waiter: Option<oneshot::Sender<Result<ID, NodeError>>>,
    /// The exchange and candidate index this dial is for.
    exchange: Option<(ExchangeId, usize)>,
}

/// A swarm's channel ids with one peer: ours (on the peer's frames) and
/// the peer's (on ours).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChannelIds {
    pub(crate) channel: u64,
    pub(crate) peer_channel: u64,
}

/// When the link read a ppspp frame, and how much: what vnic framed,
/// whatever an adversary then makes of the body.
fn frame_read<T>(f: &InboundFrame<'_, T>) -> FrameRead {
    FrameRead {
        started: Some(f.started),
        read: Some(f.read),
        len: FRAME_HEADER_LEN + f.body.len(),
    }
}

/// How an [`Adversary`](crate::adversary::Adversary) sees the peer of a
/// ppspp frame: by its state, or for a link the node knows no peer of
/// (before its init, or as it goes down), by the zero id with no swarms,
/// so the adversary still sees every frame.
fn adversary_peer(ps: Option<&PeerState>) -> AdversaryPeer<'_> {
    static UNKNOWN: ID = ID([0; 4]);
    static NO_SWARMS: BTreeMap<SwarmKey, ChannelIds> = BTreeMap::new();
    match ps {
        Some(ps) => AdversaryPeer {
            host_id: &ps.host_id,
            swarms: &ps.swarms,
        },
        None => AdversaryPeer {
            host_id: &UNKNOWN,
            swarms: &NO_SWARMS,
        },
    }
}

#[derive(Debug)]
struct PeerState {
    host_id: ID,
    pp: PpsppPeer,
    /// The `TRANSFER_PORT` channel's writer.
    transfer: Option<WriterId>,
    /// Swarms with a channel to this peer (bound: one per swarm).
    swarms: BTreeMap<SwarmKey, ChannelIds>,
    /// The RPC channel pair; `None` when peer RPC is off, or once the pair
    /// has closed.
    rpc: Option<rpc::PeerRpcState>,
}

#[derive(Debug)]
struct Exchange {
    pool: LinkCandidatePool<Candidate>,
    /// vpn asked for our descriptions and hasn't had them yet (a WebRTC
    /// candidate may still be gathering).
    gathering: bool,
}

/// A finished read, back to a [`crate::SwarmReader`].
#[derive(Debug)]
pub(crate) struct ReadReply {
    pub(crate) buf: Vec<u8>,
    /// The stream offset of the first byte read, and the bytes read.
    pub(crate) result: Result<(u64, usize), ReadError>,
}

/// A finished rewind, back to a [`crate::SwarmReader`]: the offset its
/// next read starts at. Each rewind gets exactly one.
#[derive(Debug)]
pub(crate) struct RewindReply {
    pub(crate) result: Result<u64, ReadError>,
}

#[derive(Debug)]
struct ReaderSlot {
    swarm: SwarmKey,
    reader: BufferReader,
    /// A read waiting for data: the buffer and the most bytes to read.
    pending: Option<(Vec<u8>, usize)>,
    reply: mpsc::Sender<ReadReply>,
    /// A rewind waiting for its swarm's backlog: its offset.
    rewind: Option<u64>,
    rewind_reply: mpsc::Sender<RewindReply>,
}

/// What a [`crate::SwarmWriter`] asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WriteOp {
    /// Publish the buffer's first `n` bytes.
    Write(usize),
    Flush,
    Reset,
}

#[derive(Debug)]
pub(crate) struct WriteReply {
    pub(crate) buf: Vec<u8>,
    /// A flush's next unit offset; 0 for a write or reset.
    pub(crate) result: Result<u64, NodeError>,
}

#[derive(Debug)]
struct PublisherSlot {
    swarm: SwarmKey,
    writer: strims_ppspp::Writer,
    reply: mpsc::Sender<WriteReply>,
}

/// The upload capacity ppspp takes as known: `capacity` when set, else a
/// rate limit below QoS's default (which means none).
fn upload_hint(capacity: Option<u64>, rate_limit: Option<u64>) -> Option<u64> {
    capacity.or(rate_limit.filter(|&l| l < strims_qos::DEFAULT_RATE_LIMIT))
}

/// vnic, vpn and the ppspp runner, composed.
#[derive(Debug)]
pub(crate) struct State {
    pub(crate) vnic: VnicHost,
    pub(crate) vpn: VpnHost,
    pub(crate) runner: Runner,
    transfer_class: ClassId,
    rpc_class: ClassId,
    /// The QoS class of the peers' broker channels.
    broker_class: ClassId,
    peer_rpc: PeerRpcConfig,
    /// Cloned into every RPC writer and vpn port.
    rpc_tx: mpsc::UnboundedSender<Outgoing>,
    /// RPC pairs to close after vnic's dispatch, and whether they
    /// overflowed. At most one entry per peer.
    rpc_closed: Vec<(LinkKey, RpcSide, bool)>,
    /// Listener URIs advertised to peer exchange.
    local_tcp: Option<LinkDescription>,
    local_ws: Option<LinkDescription>,
    /// The link interfaces the driver has.
    interfaces: Interfaces,
    allow_insecure_ws: bool,
    /// `NodeConfig::upload_capacity`.
    upload_capacity: Option<u64>,
    /// Bounded by the transports the driver attaches.
    links: SecondaryMap<LinkKey, LinkSlot>,
    /// Established peers (one per link).
    peers: SecondaryMap<LinkKey, PeerState>,
    ppspp_peers: SecondaryMap<PpsppPeer, LinkKey>,
    networks: SecondaryMap<NetworkId, NetworkOptions>,
    /// Ports opened with `open_vpn_port` (bound: the app's calls).
    vpn_ports: BTreeMap<(NetworkId, u16), vpn_port::PortState>,
    vpn_ports_config: VpnPortConfig,
    next_port_serial: u64,
    /// Messages from vpn port writers for the next pump. Bounded by the
    /// writers' credit.
    vpn_sends: VecDeque<VpnFrame>,
    /// Open hash table gets and peer index searches, by the app's calls.
    gets: BTreeMap<HashTableGetId, mpsc::Sender<Vec<u8>>>,
    searches: BTreeMap<PeerIndexSearchId, mpsc::Sender<PeerIndexHost>>,
    /// One per vpn exchange in progress (bounded by vpn).
    exchanges: BTreeMap<ExchangeId, Exchange>,
    /// Dials in progress: the app's and the exchanges'.
    dials: SlotMap<DialId, Dial>,
    /// Dials for the driver to start, in order.
    dial_queue: VecDeque<DialId>,
    /// Every swarm in the runner (bound: the app's calls).
    swarms: BTreeSet<SwarmKey>,
    readers: SlotMap<ReaderId, ReaderSlot>,
    publishers: SlotMap<PublisherId, PublisherSlot>,
    events: mpsc::Sender<NodeEvent>,
    pub(crate) metrics: DriverMetrics,
    /// With [`NodeConfig::stats_bins`]: the bins, the next edge, and the
    /// counters at the edges passed since the last snapshot. Bound:
    /// [`MAX_BINS`], past which the oldest go.
    bins: Option<(crate::config::StatsBins, Time, VecDeque<NodeBin>)>,
    /// With [`NodeConfig::forecast_log`], the legacy controller's log since
    /// the last snapshot. Bound: its cap per swarm and snapshot.
    forecast_log: bool,
    /// With [`NodeConfig::request_log`], the legacy controller's request
    /// log since the last snapshot. Bound: as the forecast log.
    request_log: bool,
    /// With either log, the swarms removed since the last snapshot,
    /// whose logs the runner keeps for it. Bound: the app's calls.
    removed_swarms: Vec<SwarmKey>,
    /// With either log, the hosts of the peers removed since the last
    /// snapshot, so that what the runner logged of a peer before it went
    /// still names its host there ([`State::take_forecasts`]). Bound:
    /// the peers' removals between two snapshots.
    gone_peers: Vec<(PpsppPeer, ID)>,
    /// See [`NodeConfig::parent_log`].
    parent_sink: Option<ParentSink>,
    /// See [`NodeConfig::decision_log`].
    decision_sink: Option<DecisionSink>,
    /// See [`NodeConfig::last_metrics`]: the node task's drop hands it
    /// the last snapshot.
    pub(crate) last_metrics: Option<MetricsSink>,
    /// See [`NodeConfig::link_log`].
    pub(crate) link_sink: Option<LinkSink>,
    /// See [`NodeConfig::meter_log`].
    meter_sink: Option<MeterSink>,
    /// Reused by `drain_transmit`.
    scratch_links: Vec<LinkKey>,
    /// ppspp frame errors seen inside vnic's dispatch, handled after it.
    frame_errors: Vec<(PpsppPeer, RunnerError)>,
    /// The WebRTC interface, when enabled.
    rtc: Option<rtc::Rtc>,
    /// Set while the endpoint's events are drained, so handlers that drain
    /// events themselves (a data-channel read) don't recurse into it.
    rtc_draining: bool,
    /// The stamps of the reads handled, in turn.
    #[cfg(test)]
    pub(crate) reads: Vec<Stamp>,
    /// The runner's capture, if the config asks for one.
    capture: Option<RunnerCapture>,
    /// See [`NodeConfig::adversary`].
    adversary: Option<adversary::Kept>,
    /// With an adversary: the copy of an inbound ppspp frame it rewrites
    /// (bound: one frame), and the peers it wants to send to after a read
    /// (bound: the read's frames).
    adversary_frame: Vec<u8>,
    adversary_wants: Vec<LinkKey>,
    /// See [`NodeConfig::echo_greed`]: every link's.
    pub(crate) echo_greed: strims_vnic::EchoGreed,
    /// When the capture last flushed, and last sampled the links.
    capture_flushed: Time,
    capture_sampled: Time,
    /// [`NodeConfig::upload_meter`] may read the links (the uplink meter or
    /// the carried meter), and when the links' unsent bytes were last read
    /// for it.
    meter_reads_links: bool,
    unsent_sampled: Time,
    /// When they were last read for the meter log alone.
    unsent_logged: Time,
}

type RunnerCapture = strims_ppspp_capture::Capture<
    Box<dyn FnMut(u64) -> io::Result<Box<dyn io::Write + Send>> + Send>,
>;

/// How often a capture flushes its buffered records.
const CAPTURE_FLUSH_INTERVAL: strims_base::time::Duration = strims_base::time::Duration::SECOND;
/// How often a capture samples the links' queues and transports: the
/// runner's tick, which wakes the node at least this often while it has
/// channels.
const CAPTURE_SAMPLE_INTERVAL: strims_base::time::Duration = strims_ppspp::TICK_INTERVAL;

/// Starts capturing `runner` for the node named `node`, or logs why not.
fn start_capture(
    c: &PpsppCapture,
    node: &[u8],
    label: &str,
    now: Time,
    runner: &mut Runner,
) -> Option<RunnerCapture> {
    let open = c.open.clone();
    let name = node.to_vec();
    let sink: Box<dyn FnMut(u64) -> io::Result<Box<dyn io::Write + Send>> + Send> =
        Box::new(move |i| open(&name, i));
    let opts = strims_ppspp_capture::Options {
        clock: strims_ppspp_capture::Clock::Node,
        node,
        label,
        max_file_bytes: c.max_file_bytes,
        tap: c.tap,
        meter: c.meter,
    };
    match strims_ppspp_capture::Capture::new(sink, opts, now, runner) {
        Ok(c) => Some(c),
        Err(e) => {
            tracing::warn!(error = %e, "ppspp capture didn't start");
            None
        }
    }
}

impl State {
    /// Builds the hosts. Rngs are forked from `config.rng_seed` in a fixed
    /// order (vnic, vpn, runner), so a seed fixes every key and nonce.
    /// The WebRTC endpoint's rng is forked next and the adversary's last,
    /// so enabling either changes no other key.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        config: &NodeConfig,
        local_tcp: Option<LinkDescription>,
        local_ws: Option<LinkDescription>,
        interfaces: Interfaces,
        webrtc: Option<RtcFactory>,
        reads_unsent: bool,
        now: Time,
        events: mpsc::Sender<NodeEvent>,
        rpc_tx: mpsc::UnboundedSender<Outgoing>,
    ) -> Result<State, NodeError> {
        let mut rng = det_rng(config.rng_seed);
        let vnic_rng = fork(&mut rng);
        let vnic_rng = config.host_key_seed.map_or(vnic_rng, DetRng::from_seed);
        let mut vnic = VnicHost::new(
            config.profile_key.clone(),
            HostConfig {
                label: config.label.clone(),
                rate_limit: config.rate_limit,
                pace: config.pace_egress,
                node_platform: config.node_platform.clone(),
                node_version: config.node_version.clone(),
            },
            vnic_rng,
        )?;
        vnic.set_max_peers(config.max_peers);
        if config.request_log {
            vnic.set_probe_log();
        }
        let vpn = VpnHost::new(&mut vnic, config.vpn.clone(), fork(&mut rng))?;
        let transfer_class = vnic.add_qos_class(vnic.qos_root(), TRANSFER_QOS_WEIGHT)?;
        let rpc_class = vnic.add_qos_class(vnic.qos_root(), rpc::PEER_RPC_QOS_WEIGHT)?;
        let broker_class = vnic.add_qos_class(vnic.qos_root(), rpc::BROKER_QOS_WEIGHT)?;
        let mut runner = Runner::with_controller(fork(&mut rng), config.swarm_controller);
        let meter_reads_links = matches!(
            config.upload_meter,
            UploadMeterKind::Uplink | UploadMeterKind::Carried | UploadMeterKind::Loop
        ) || runner.wants_link_readings();
        runner.set_push_read(config.push_read || meter_reads_links);
        runner.set_reads_unsent(reads_unsent);
        runner.set_upload_meter(config.upload_meter);
        runner.set_utilization_margin(config.utilization_margin);
        // After the kind, which says whether a 0 stands.
        runner.set_upload_capacity(upload_hint(config.upload_capacity, config.rate_limit));
        let meter_capture = config.ppspp_capture.as_ref().is_some_and(|c| c.meter);
        runner.set_meter_log(config.meter_log.is_some() || meter_capture);
        if let Some(mut legacy) = runner.legacy_mut() {
            legacy.set_forecasts(config.forecast_log);
            legacy.set_request_log(config.request_log);
            legacy.set_parent_log(config.parent_log.is_some());
        }
        if config.decision_log.is_some() {
            if config.ppspp_capture.is_some() {
                return Err(NodeError::Config(
                    "a decision log and a ppspp capture both take the runner's tap".to_owned(),
                ));
            }
            runner.set_tap(TapLevel::All);
        }
        let capture = config
            .ppspp_capture
            .as_ref()
            .and_then(|c| start_capture(c, &vnic.id().to_bytes(), &config.label, now, &mut runner));
        let rtc = webrtc.map(|factory| {
            rtc::Rtc::new(
                factory(now, fork(&mut rng)),
                config.webrtc.max_buffered_amount.max(1),
                config.webrtc.max_message.max(1),
            )
        });
        let adversary = config
            .adversary
            .as_ref()
            .map(|f| adversary::Kept((f.0)(fork(&mut rng), vnic.id())));
        Ok(State {
            vnic,
            vpn,
            runner,
            transfer_class,
            rpc_class,
            broker_class,
            peer_rpc: config.peer_rpc,
            rpc_tx,
            rpc_closed: Vec::new(),
            local_tcp,
            local_ws,
            interfaces,
            allow_insecure_ws: config.allow_insecure_ws,
            upload_capacity: config.upload_capacity,
            links: SecondaryMap::new(),
            peers: SecondaryMap::new(),
            ppspp_peers: SecondaryMap::new(),
            networks: SecondaryMap::new(),
            vpn_ports: BTreeMap::new(),
            vpn_ports_config: config.vpn_ports,
            next_port_serial: 0,
            vpn_sends: VecDeque::new(),
            gets: BTreeMap::new(),
            searches: BTreeMap::new(),
            exchanges: BTreeMap::new(),
            dials: SlotMap::with_key(),
            dial_queue: VecDeque::new(),
            swarms: BTreeSet::new(),
            readers: SlotMap::with_key(),
            publishers: SlotMap::with_key(),
            events,
            metrics: DriverMetrics::default(),
            bins: config.stats_bins.map(|b| (b, b.origin, VecDeque::new())),
            forecast_log: config.forecast_log,
            request_log: config.request_log,
            removed_swarms: Vec::new(),
            gone_peers: Vec::new(),
            parent_sink: config.parent_log.clone(),
            decision_sink: config.decision_log.clone(),
            last_metrics: config.last_metrics.clone(),
            link_sink: config.link_log.clone(),
            meter_sink: config.meter_log.clone(),
            scratch_links: Vec::new(),
            frame_errors: Vec::new(),
            rtc,
            rtc_draining: false,
            #[cfg(test)]
            reads: Vec::new(),
            capture,
            adversary,
            adversary_frame: Vec::new(),
            adversary_wants: Vec::new(),
            echo_greed: config.echo_greed,
            capture_flushed: now,
            capture_sampled: Time::EPOCH,
            meter_reads_links,
            unsent_sampled: Time::EPOCH,
            unsent_logged: Time::EPOCH,
        })
    }

    /// Applies the upload cap to vnic's QoS, and to ppspp's known upload
    /// capacity unless the config set that.
    pub(crate) fn set_rate_limit(&mut self, bytes_per_sec: u64) {
        self.vnic.set_rate_limit(bytes_per_sec);
        self.runner
            .set_upload_capacity(upload_hint(self.upload_capacity, Some(bytes_per_sec)));
    }

    /// Replaces [`NodeConfig::upload_capacity`]: ppspp's known upload
    /// capacity, or with `None` the upload cap's, as at startup.
    pub(crate) fn set_upload_capacity(&mut self, bytes_per_sec: Option<u64>) {
        self.upload_capacity = bytes_per_sec;
        let limit = self.vnic.qos().rate_limit();
        self.runner
            .set_upload_capacity(upload_hint(self.upload_capacity, Some(limit)));
    }

    fn emit(&mut self, e: NodeEvent) {
        if self.events.try_send(e).is_err() {
            self.metrics.events_dropped += 1;
        }
    }

    // --- timers -----------------------------------------------------------

    /// The earliest deadline of the state machines.
    pub(crate) fn poll_timeout(&self) -> Option<Time> {
        [
            self.vnic.poll_timeout(),
            self.vpn.poll_timeout(),
            self.runner.poll_timeout(),
            self.rtc.as_ref().and_then(|r| r.ep.poll_timeout()),
            self.adversary.as_ref().and_then(|a| a.0.poll_timeout()),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Runs the timers that are due. vnic's deadline (the QoS rate limit) is
    /// handled by the next [`State::pump`].
    pub(crate) fn handle_timeouts(&mut self, now: Time) {
        if self.vpn.poll_timeout().is_some_and(|t| t <= now) {
            self.vpn.handle_timeout(now);
        }
        if self.runner.poll_timeout().is_some_and(|t| t <= now) {
            self.refresh_paths(now);
            self.runner.handle_timeout(now);
            self.drain_parents(now);
            self.drain_decisions(now, None);
        }
        if let Some(c) = &mut self.capture
            && now - self.capture_flushed >= CAPTURE_FLUSH_INTERVAL
        {
            self.capture_flushed = now;
            c.drain(now, &mut self.runner);
            if let Err(e) = c.flush() {
                tracing::warn!(error = %e, "ppspp capture flush");
            }
        }
        self.drain_capture(now);
        self.drain_meter_log();
        self.sample_links(now);
        self.sample_unsent(now);
        if let Some(rtc) = &mut self.rtc
            && rtc.ep.poll_timeout().is_some_and(|t| t <= now)
        {
            rtc.ep.handle_timeout(now);
        }
        if let Some(a) = &mut self.adversary
            && a.0.poll_timeout().is_some_and(|t| t <= now)
        {
            a.0.handle_timeout(now);
            let a = &a.0;
            self.adversary_wants.extend(
                self.peers
                    .iter()
                    .filter(|(_, ps)| a.wants_transmit(&ps.host_id, now))
                    .map(|(link, _)| link),
            );
            self.adversary_transmit();
        }
    }

    /// Offers frames to the peers the adversary wants to send to.
    fn adversary_transmit(&mut self) {
        let State {
            adversary_wants,
            peers,
            vnic,
            ..
        } = self;
        for link in adversary_wants.drain(..) {
            if let Some(w) = peers.get(link).and_then(|ps| ps.transfer) {
                let _ = vnic.set_backlog(w);
            }
        }
    }

    // --- links --------------------------------------------------------------

    /// Whether this node dialed `link`, a byte stream link (no data
    /// channel) whose peer isn't up yet: its reads are link-setup messages
    /// ([`crate::driver::SetupStep::Read`]). `None` otherwise.
    pub(crate) fn link_in_setup(&self, link: LinkKey) -> Option<bool> {
        let slot = self.links.get(link)?;
        (slot.rtc.is_none() && self.vnic.peer(link).is_none()).then_some(slot.dialed)
    }

    /// Registers the I/O of a link the driver just added to vnic: one it
    /// dialed or accepted, or the data channel of WebRTC connection `rtc`.
    pub(crate) fn insert_link(
        &mut self,
        link: LinkKey,
        kind: LinkKind,
        io: LinkIo,
        dial: Option<DialId>,
        rtc: Option<RtcConn>,
    ) {
        let dialed = match rtc {
            Some(conn) => self.rtc_stream_linked(conn, link),
            None => {
                if dial.is_none() {
                    self.metrics.accepted += 1;
                }
                dial.is_some()
            }
        };
        self.links.insert(
            link,
            LinkSlot {
                io: LinkTransport::Stream(io),
                kind,
                dial,
                dialed,
                rtc,
            },
        );
    }

    /// Feeds bytes read from a link at `read` to vnic, which dispatches
    /// frames to vpn and the runner. Events are handled after every vnic
    /// call, so owners register their handlers on `PeerAdded` before the
    /// frames that follow the handshake in the same read.
    pub(crate) fn handle_read(&mut self, link: LinkKey, now: Time, read: Stamp, data: &mut [u8]) {
        if !self.links.contains_key(link) {
            return;
        }
        #[cfg(test)]
        self.reads.push(read);
        self.metrics.bytes_read += data.len() as u64;
        let mut off = 0;
        while off < data.len() {
            let Some(rest) = data.get_mut(off..) else {
                break;
            };
            let State {
                vnic,
                vpn,
                runner,
                frame_errors,
                metrics,
                peers,
                rpc_closed,
                peer_rpc,
                capture,
                adversary,
                adversary_frame,
                adversary_wants,
                ..
            } = self;
            let res = vnic.handle_link_input(link, now, read, rest, &mut |f| match f.handler {
                Tag::Vpn(net) => {
                    if let Err(e) = vpn.handle_frame(now, net, f.peer, f.body) {
                        metrics.vpn_frame_errors += 1;
                        tracing::trace!(error = %e, "vpn frame");
                    }
                }
                Tag::Ppspp(pp) => {
                    let read = frame_read(&f);
                    let mut body = f.body;
                    if let Some(a) = adversary.as_mut() {
                        let ps = peers.get(f.peer);
                        let peer = adversary_peer(ps);
                        adversary_frame.clear();
                        adversary_frame.extend_from_slice(f.body);
                        let n = a.0.ingress(peer, now, adversary_frame, f.body.len());
                        body = adversary_frame.get(..n).unwrap_or_default();
                        if ps.is_some_and(|ps| a.0.wants_transmit(&ps.host_id, now)) {
                            adversary_wants.push(f.peer);
                        }
                    }
                    let res = match capture.as_mut() {
                        Some(c) => c.handle_frame(runner, pp, now, read, body),
                        None => runner.handle_frame(pp, now, read, body),
                    };
                    if let Err(e) = res
                        && !frame_errors.iter().any(|(p, _)| *p == pp)
                    {
                        frame_errors.push((pp, e));
                    }
                }
                Tag::Rpc(peer, side) => rpc::dispatch(
                    peers,
                    rpc_closed,
                    if side == RpcSide::Broker {
                        &mut metrics.broker_bytes_read
                    } else {
                        &mut metrics.rpc_bytes_read
                    },
                    peer_rpc.inbound_buffer,
                    peer,
                    side,
                    f.body,
                ),
            });
            let n = match res {
                Ok(n) => n,
                Err(e) => {
                    // vnic closed the link and queued `LinkClosed`.
                    tracing::debug!(error = %e, "link handshake failed");
                    0
                }
            };
            self.handle_frame_errors();
            self.handle_rpc_closed();
            self.adversary_transmit();
            self.process_events(now);
            if n == 0 {
                break;
            }
            off += n;
        }
        // A peer that sends keepalives gets the read timeout back.
        if let Some(flag) = self
            .links
            .get(link)
            .and_then(|s| s.io.stream())
            .and_then(|io| io.idle_ok.as_ref())
            && flag.get()
            && self.vnic.peer(link).is_some_and(|p| p.sends_keepalives())
        {
            flag.set(false);
        }
    }

    pub(crate) fn return_read_buf(&mut self, link: LinkKey, buf: Vec<u8>) {
        if let Some(io) = self.links.get(link).and_then(|s| s.io.stream()) {
            // At most `read_buffers` exist, so the channel has room.
            let _ = io.read_free_tx.try_send(buf);
        }
    }

    /// Tells the link log that the node dropped `link`.
    pub(crate) fn log_closed(&self, link: LinkKey) {
        if let Some(log) = &self.link_sink {
            log.record(link_id(link), LinkEvent::Closed);
        }
    }

    /// The writer wrote `buf`, whole, and returns it.
    pub(crate) fn return_write_buf(&mut self, link: LinkKey, buf: Vec<u8>, now: Time) {
        if let Some(ps) = self.peers.get(link) {
            self.runner.note_link_written(ps.pp, buf.len() as u64, now);
        }
        if let Some(LinkSlot {
            io: LinkTransport::Stream(io),
            ..
        }) = self.links.get_mut(link)
        {
            io.free_write.push(buf);
        }
    }

    /// The transport failed or closed on its own.
    pub(crate) fn link_down(&mut self, link: LinkKey, error: String, now: Time) {
        if !self.links.contains_key(link) {
            return;
        }
        tracing::debug!(%error, "link down");
        self.metrics.transport_failures += 1;
        self.vnic.remove_link(link);
        if let Some(slot) = self.links.remove(link) {
            self.log_closed(link);
            if let Some(conn) = slot.rtc {
                self.rtc_link_closed(conn, DialError::Connect(error), now);
            } else if let Some(d) = slot.dial {
                self.dial_done(d, Err(DialError::Connect(error)), now);
            }
        }
        self.process_events(now);
    }

    /// vnic closed a link: drop its transport (a WebRTC link closes its
    /// peer connection).
    fn link_closed(&mut self, link: LinkKey, reason: CloseReason, now: Time) {
        self.metrics.links_closed += 1;
        let Some(slot) = self.links.remove(link) else {
            return;
        };
        self.log_closed(link);
        let e = match reason {
            CloseReason::Failed(strims_vnic::Error::PeerInit(PeerInitError::OwnHost)) => {
                DialError::OwnHost
            }
            CloseReason::Failed(e) => DialError::PeerInit(e.to_string()),
            CloseReason::Replaced => DialError::Connect("replaced".to_owned()),
            CloseReason::Closed => DialError::Connect("closed".to_owned()),
        };
        if let Some(conn) = slot.rtc {
            self.rtc_link_closed(conn, e, now);
        } else if let Some(d) = slot.dial {
            self.dial_done(d, Err(e), now);
        }
    }

    // --- egress -------------------------------------------------------------

    /// The egress pipeline: events, `vpn.flush`, `vnic.poll_egress` (fill
    /// routed by owner tag), and link transmit bytes to the link tasks,
    /// until nothing moves. Returns true if it stopped with work left
    /// (the driver runs it again without waiting).
    pub(crate) fn pump(&mut self, now: Time) -> bool {
        self.send_vpn_frames(now);
        for _ in 0..PUMP_ROUNDS {
            self.process_events(now);
            self.vpn.flush(&mut self.vnic, now);
            self.process_events(now);
            self.refresh_paths(now);
            let State {
                vnic,
                vpn,
                runner,
                peers,
                metrics,
                capture,
                adversary,
                ..
            } = self;
            vnic.poll_egress(now, &mut |f| match f.tag {
                Tag::Vpn(net) => vpn.fill_egress(net, f.peer, f.body),
                Tag::Ppspp(pp) => {
                    let room = ppspp_frame(runner).min(f.body.len());
                    let (body, _) = f.body.split_at_mut(room);
                    let mut len = match capture.as_mut() {
                        Some(c) => c.poll_transmit(runner, pp, now, body),
                        None => runner.poll_transmit(pp, now, body),
                    };
                    let mut more = runner.wants_transmit(pp);
                    if let Some(a) = adversary.as_mut() {
                        let ps = peers.get(f.peer);
                        len =
                            a.0.egress(adversary_peer(ps), now, f.body, len)
                                .min(f.body.len());
                        more |= ps.is_some_and(|ps| a.0.wants_transmit(&ps.host_id, now));
                    }
                    Fill { len, more }
                }
                Tag::Rpc(peer, side) => {
                    let written = if side == RpcSide::Broker {
                        &mut metrics.broker_bytes_written
                    } else {
                        &mut metrics.rpc_bytes_written
                    };
                    rpc::fill(peers, written, peer, side, f.body)
                }
            });
            let moved = self.drain_transmit(now);
            let evented = self.process_events(now);
            self.drain_capture(now);
            self.drain_decisions(now, None);
            self.drain_meter_log();
            if !moved && !evented && !self.vpn.needs_flush() {
                return false;
            }
        }
        true
    }

    /// Hands the runner each peer's path measure as vnic reads it now.
    fn refresh_paths(&mut self, now: Time) {
        let State {
            peers,
            vnic,
            runner,
            ..
        } = self;
        for (link, ps) in peers.iter() {
            let reading = vnic.link_path(link, now).and_then(|p| p.reading);
            runner.set_peer_path(ps.pp, reading);
        }
    }

    /// Whether something reads the transports under the links: a capture,
    /// the link log, the meter log, the uplink meter or the carried meter.
    pub(crate) fn probes_links(&self) -> bool {
        self.capture.is_some()
            || self.link_sink.is_some()
            || self.meter_sink.is_some()
            || self.meter_reads_links
    }

    /// Samples for the capture and the link log, at most every
    /// [`CAPTURE_SAMPLE_INTERVAL`], what is queued for each ppspp peer
    /// below the runner's scheduler, and the transport under its link.
    fn sample_links(&mut self, now: Time) {
        let State {
            capture,
            capture_sampled,
            peers,
            links,
            vnic,
            runner,
            rtc,
            link_sink,
            ..
        } = self;
        // A meter capture takes no samples.
        let mut c = capture.as_mut().filter(|c| !c.meter_only());
        if c.is_none() && link_sink.is_none() {
            return;
        }
        if now - *capture_sampled < CAPTURE_SAMPLE_INTERVAL {
            return;
        }
        *capture_sampled = now;
        let qos = vnic.qos();
        for (link, ps) in peers.iter() {
            let queued = runner
                .legacy()
                .and_then(|l| l.peer_stats(ps.pp))
                .map(|s| s.queued_data.map(|n| n as u64));
            let session = ps.transfer.and_then(|w| vnic.writer_session(w));
            let slot = links.get_mut(link);
            let (held, max_write, transport) = match slot.map(|s| (&mut s.io, s.rtc)) {
                Some((LinkTransport::Stream(io), _)) => (
                    io.write_buffers.saturating_sub(io.free_write.len()),
                    io.max_write,
                    io.probe.as_mut().and_then(|p| p.sample(now)),
                ),
                Some((LinkTransport::DataChannel(_), Some(conn))) => (
                    0,
                    0,
                    rtc.as_mut().map(|r| CaptureSample::WebRtc {
                        buffered: r.ep.buffered_amount(conn) as u64,
                    }),
                ),
                _ => (0, 0, None),
            };
            let queues = CaptureSample::Queues {
                runner_pushes: queued.map(|[pushes, _]| pushes),
                runner_answers: queued.map(|[_, answers]| answers),
                qos_backlog: session.and_then(|s| qos.backlog_of(s).ok().flatten()),
                qos_blocked: session.is_some_and(|s| qos.is_blocked(s).unwrap_or(false)),
                qos_parked: session.is_some_and(|s| qos.is_parked(s).unwrap_or(false)),
                qos_weight: session.and_then(|s| qos.weight_of(s).ok()).unwrap_or(0),
                link_pending: vnic.poll_link_transmit(link).map_or(0, <[u8]>::len) as u64,
                link_capacity: vnic.link_send_buffer(link).unwrap_or(0) as u64,
                link_blocked: vnic.link_blocked(link).unwrap_or(false),
                write_held: held as u64,
                write_max: max_write as u64,
            };
            if let Some(log) = link_sink {
                for sample in std::iter::once(&queues).chain(transport.as_ref()) {
                    if let Some((source, state)) = LinkState::of(sample) {
                        log.record(link_id(link), LinkEvent::Sample { source, state });
                    }
                }
            }
            let Some(c) = c.as_deref_mut() else {
                continue;
            };
            c.sample(now, Some(ps.pp), &queues);
            if let Some(t) = transport {
                c.sample(now, Some(ps.pp), &t);
            }
            if let Some(p) = vnic.link_path(link, now) {
                let sample = CaptureSample::path(
                    now,
                    p.reading.as_ref(),
                    p.last_hold,
                    p.unanswered as u64,
                    p.unknown_echoes,
                );
                c.sample(now, Some(ps.pp), &sample);
            }
        }
    }

    /// Tells the runner, while its meter is the uplink meter or may be by a
    /// link's word, or is the carried meter ([`Runner::wants_unsent`]), what
    /// each ppspp peer's transport
    /// holds unsent, at most every runner's tick. A link without a reading has
    /// none to tell. The meter log asks too, on a period of its own while the
    /// meter doesn't.
    fn sample_unsent(&mut self, now: Time) {
        let State {
            peers,
            links,
            runner,
            rtc,
            unsent_sampled,
            unsent_logged,
            ..
        } = self;
        if !runner.wants_unsent() {
            return;
        }
        let last = if runner.meter_wants_unsent() {
            unsent_sampled
        } else {
            unsent_logged
        };
        if now - *last < strims_ppspp::TICK_INTERVAL {
            return;
        }
        *last = now;
        for (link, ps) in peers.iter() {
            let unsent = match links.get_mut(link).map(|s| (&mut s.io, s.rtc)) {
                Some((LinkTransport::Stream(io), _)) => {
                    io.probe.as_mut().and_then(|p| p.unsent(now))
                }
                Some((LinkTransport::DataChannel(_), Some(conn))) => {
                    rtc.as_mut().map(|r| r.ep.buffered_amount(conn) as u64)
                }
                _ => None,
            };
            runner.set_peer_unsent(ps.pp, unsent, now);
        }
    }

    /// Writes the runner's tap events to the capture. A capture whose
    /// writes failed stops here, a meter capture's log with it.
    fn drain_capture(&mut self, now: Time) {
        let Some(c) = &mut self.capture else {
            return;
        };
        c.drain(now, &mut self.runner);
        if let Some(e) = c.error() {
            tracing::warn!(error = %e, "ppspp capture stopped");
            let _ = c.stop(&mut self.runner);
            if c.meter_only() && self.meter_sink.is_none() {
                self.runner.set_meter_log(false);
            }
            self.capture = None;
        }
    }

    /// Copies pending link bytes into free write buffers and hands them to
    /// the writer tasks. A link with no free buffer keeps its bytes in
    /// vnic, whose full send buffer then blocks the link's QoS sessions:
    /// that is the backpressure from a slow socket to the owners.
    ///
    /// In-process WebRTC links write straight into their data channel
    /// until it is full, or its pacer or the host's holds it
    /// (`rtc::write_channel`); they wait for the endpoint's `Writable` (the
    /// same backpressure, from SCTP's send buffer).
    fn drain_transmit(&mut self, now: Time) -> bool {
        let State {
            vnic,
            links,
            scratch_links,
            metrics,
            rtc,
            link_sink,
            peers,
            runner,
            ..
        } = self;
        scratch_links.clear();
        scratch_links.extend(vnic.links_with_transmit());
        let mut host = match rtc {
            Some(rtc) => rtc::host_sum(
                rtc,
                links
                    .values()
                    .filter_map(|slot| match (&slot.io, slot.rtc) {
                        (LinkTransport::DataChannel(dc), Some(conn)) => Some((dc, conn)),
                        _ => None,
                    }),
                now,
            ),
            None => crate::rtc::pace::HostSum::default(),
        };
        let mut moved = false;
        for &link in scratch_links.iter() {
            let Some(slot) = links.get_mut(link) else {
                continue;
            };
            let io = match &mut slot.io {
                LinkTransport::Stream(io) => io,
                LinkTransport::DataChannel(dc) => {
                    if let Some(rtc) = rtc
                        && let Some(conn) = slot.rtc
                    {
                        let n = rtc::write_channel(rtc, conn, dc, &mut host, vnic, link, now);
                        metrics.bytes_written += n as u64;
                        moved |= n > 0;
                        if n > 0
                            && let Some(ps) = peers.get(link)
                        {
                            runner.note_link_written(ps.pp, n as u64, now);
                        }
                    }
                    continue;
                }
            };
            while let Some(mut buf) = io.free_write.pop() {
                let chunk = if io.messages {
                    vnic.poll_link_message(link, io.max_write)
                } else {
                    vnic.poll_link_transmit(link)
                        .map(|p| p.get(..p.len().min(io.max_write)).unwrap_or_default())
                };
                let chunk = chunk.unwrap_or_default();
                if chunk.is_empty() {
                    io.free_write.push(buf);
                    break;
                }
                let n = chunk.len();
                buf.clear();
                buf.extend_from_slice(chunk);
                // Before the hand-off: a writer on another thread may begin
                // the write at once.
                if let Some(log) = link_sink {
                    log.record(link_id(link), LinkEvent::Queued(n));
                }
                match io.write_tx.try_send(buf) {
                    Ok(()) => {
                        let _ = vnic.advance_link_transmit(link, n);
                        metrics.bytes_written += n as u64;
                        moved = true;
                    }
                    Err(e) => {
                        // The writer is gone; its reader reports the link.
                        io.free_write.push(e.into_inner());
                        break;
                    }
                }
            }
        }
        moved
    }

    // --- events -------------------------------------------------------------

    /// Drains vnic, vpn, runner and WebRTC events (and the endpoint's
    /// datagrams) until all are quiet. Returns whether there were any.
    fn process_events(&mut self, now: Time) -> bool {
        let mut any = false;
        loop {
            let mut progress = false;
            while let Some(e) = self.vnic.poll_event() {
                progress = true;
                self.on_vnic_event(e, now);
            }
            while let Some(e) = self.vpn.poll_event() {
                progress = true;
                self.on_vpn_event(e, now);
            }
            while let Some(e) = self.runner.poll_event() {
                progress = true;
                self.on_runner_event(e, now);
            }
            progress |= self.drain_rtc(now);
            if !progress {
                self.drain_parents(now);
                self.drain_decisions(now, None);
                return any;
            }
            any = true;
        }
    }

    fn on_vnic_event(&mut self, e: strims_vnic::Event, now: Time) {
        match e {
            strims_vnic::Event::PeerAdded { peer, host_id } => self.peer_added(peer, host_id, now),
            strims_vnic::Event::PeerRemoved { peer, host_id } => {
                self.vpn.handle_peer_removed(peer);
                // The changes and decisions so far may name the peer.
                self.drain_parents(now);
                self.drain_decisions(now, None);
                if let Some(ps) = self.peers.remove(peer) {
                    if self.forecast_log || self.request_log {
                        self.gone_peers.push((ps.pp, ps.host_id));
                    }
                    self.runner.remove_peer(ps.pp);
                    // Its removal's events name it too.
                    self.drain_decisions(now, Some((ps.pp, ps.host_id)));
                    self.ppspp_peers.remove(ps.pp);
                    if let Some(a) = &mut self.adversary {
                        a.0.forget_peer(&ps.host_id);
                    }
                }
                self.emit(NodeEvent::PeerRemoved { host_id });
            }
            strims_vnic::Event::LinkClosed { link, reason } => self.link_closed(link, reason, now),
            strims_vnic::Event::PathSample { peer, sample } => {
                if let Some(ps) = self.peers.get(peer) {
                    self.runner.on_path_sample(ps.pp, sample);
                }
            }
        }
    }

    /// A peer finished its handshake: add it to the runner with a
    /// transfer writer, open its RPC pair, bind it to the auto-bound
    /// networks, and complete its dial.
    fn peer_added(&mut self, peer: LinkKey, host_id: ID, now: Time) {
        if let Some(log) = &self.link_sink {
            log.record(link_id(peer), LinkEvent::Peer(host_id));
        }
        let pp = self.runner.add_peer(&host_id.to_bytes(), now);
        if self.meter_sink.is_some()
            || self.capture.as_ref().is_some_and(|c| c.meter_only())
            || self.runner.runs_carried_meter()
        {
            let kind = match self.vnic.link_kind(peer) {
                Some(LinkKind::Tcp) => MeterLinkKind::Tcp,
                Some(LinkKind::Ws) => MeterLinkKind::WebSocket,
                Some(LinkKind::WebRtc) => MeterLinkKind::DataChannel,
                Some(LinkKind::Other) | None => MeterLinkKind::Other,
            };
            self.runner.set_peer_link(pp, kind, now);
        }
        let transfer = match self.vnic.channel(
            peer,
            ports::TRANSFER_PORT,
            self.transfer_class,
            Tag::Ppspp(pp),
        ) {
            Ok(w) => Some(w),
            Err(e) => {
                tracing::warn!(error = %e, "opening the transfer channel");
                None
            }
        };
        let rpc = self.open_peer_rpc(peer, host_id);
        self.ppspp_peers.insert(pp, peer);
        self.peers.insert(
            peer,
            PeerState {
                host_id,
                pp,
                transfer,
                swarms: BTreeMap::new(),
                rpc,
            },
        );
        let State {
            vnic,
            vpn,
            networks,
            ..
        } = self;
        let mut bound = Vec::new();
        for (net, o) in networks.iter() {
            if let Some(port) = o.auto_bind_port {
                match vpn.add_peer(vnic, net, peer, port, port, Tag::Vpn(net)) {
                    Ok(()) => bound.push(net),
                    Err(e) => tracing::warn!(error = %e, "binding a peer to a network"),
                }
            }
        }
        // Until the peer sends a keepalive, its idle link may be silent:
        // the read timeout must not close it.
        if let Some(flag) = self
            .links
            .get(peer)
            .and_then(|l| l.io.stream())
            .and_then(|io| io.idle_ok.as_ref())
        {
            flag.set(!self.vnic.peer(peer).is_some_and(|p| p.sends_keepalives()));
        }
        if let Some(d) = self.links.get(peer).and_then(|l| l.dial) {
            self.dial_done(d, Ok(host_id), now);
        }
        if let Some(conn) = self.links.get(peer).and_then(|l| l.rtc) {
            self.rtc_peer_added(conn, now);
        }
        if let Some(info) = self.peer_info(peer) {
            self.emit(NodeEvent::PeerAdded(info));
        }
        for network in bound {
            self.emit(NodeEvent::NetworkPeerAdded { network, host_id });
        }
    }

    fn on_vpn_event(&mut self, e: VpnEvent<u16>, now: Time) {
        match e {
            VpnEvent::Message(d) => {
                if let Some(d) = self.deliver_to_port(d) {
                    self.emit(NodeEvent::Message(d));
                }
            }
            VpnEvent::HashTableValue { get, value, .. } => {
                let closed = match self.gets.get(&get).map(|tx| tx.try_send(value)) {
                    Some(Err(TrySendError::Full(_))) => {
                        self.metrics.results_dropped += 1;
                        false
                    }
                    Some(Err(TrySendError::Closed(_))) => true,
                    _ => false,
                };
                if closed {
                    self.gets.remove(&get);
                    self.vpn.hash_table_cancel_get(get);
                }
            }
            VpnEvent::HashTableGetClosed { get, .. } => {
                self.gets.remove(&get);
            }
            VpnEvent::PeerIndexHost { search, host, .. } => {
                let closed = match self.searches.get(&search).map(|tx| tx.try_send(host)) {
                    Some(Err(TrySendError::Full(_))) => {
                        self.metrics.results_dropped += 1;
                        false
                    }
                    Some(Err(TrySendError::Closed(_))) => true,
                    _ => false,
                };
                if closed {
                    self.searches.remove(&search);
                    self.vpn.peer_index_cancel_search(search);
                }
            }
            VpnEvent::PeerIndexSearchClosed { search, .. } => {
                self.searches.remove(&search);
            }
            VpnEvent::GatherLocalDescriptions { exchange, .. } => {
                // TCP and WebSocket candidates answer at once. A WebRTC
                // candidate is pending until ICE gathering completes; the
                // endpoint's `LocalDescription` event gathers again.
                self.exchange(exchange, now).gathering = true;
                self.gather(exchange, now);
            }
            VpnEvent::DialRemoteDescriptions {
                exchange,
                descriptions,
                ..
            } => {
                self.exchange(exchange, now)
                    .pool
                    .set_remote_descriptions(descriptions);
                self.poll_exchange(exchange, now);
            }
            VpnEvent::ExchangeClosed {
                network,
                exchange,
                host_id,
                outcome,
            } => {
                // A dial the exchange started goes on; its link outlives
                // the exchange. A WebRTC connection that never opened is
                // closed.
                if let Some(ex) = self.exchanges.remove(&exchange) {
                    self.rtc_exchange_closed(&ex.pool, now);
                }
                for (_, d) in self.dials.iter_mut() {
                    if d.exchange.is_some_and(|(x, _)| x == exchange) {
                        d.exchange = None;
                    }
                }
                self.emit(NodeEvent::ExchangeClosed {
                    network,
                    host_id,
                    outcome,
                });
            }
        }
    }

    fn on_runner_event(&mut self, e: strims_ppspp::Event, now: Time) {
        match e {
            strims_ppspp::Event::Transmit(pp) => {
                if let Some(w) = self.transfer_writer(pp) {
                    let _ = self.vnic.set_backlog(w);
                }
            }
            strims_ppspp::Event::QosWeight { peer, weight } => {
                if let Some(w) = self.transfer_writer(peer) {
                    let _ = self.vnic.set_writer_weight(w, weight);
                }
            }
            strims_ppspp::Event::Readable(swarm) => self.wake_readers(swarm, now),
        }
    }

    fn transfer_writer(&self, pp: PpsppPeer) -> Option<WriterId> {
        let peer = *self.ppspp_peers.get(pp)?;
        self.peers.get(peer)?.transfer
    }

    /// A peer's failed ppspp frame stops its swarm channels and keeps the
    /// vnic peer.
    fn handle_frame_errors(&mut self) {
        while let Some((pp, e)) = self.frame_errors.pop() {
            let Some(&peer) = self.ppspp_peers.get(pp) else {
                continue;
            };
            let State { peers, runner, .. } = self;
            let Some(ps) = peers.get_mut(peer) else {
                continue;
            };
            for &s in ps.swarms.keys() {
                runner.stop_swarm(pp, s);
            }
            ps.swarms.clear();
            let host_id = ps.host_id;
            self.metrics.transfer_errors += 1;
            tracing::debug!(error = %e, "ppspp frame");
            self.emit(NodeEvent::TransferError {
                host_id,
                error: e.to_string(),
            });
        }
    }

    // --- dials --------------------------------------------------------------

    /// Queues a dial of a `tcp://` or `ws[s]://` URI. `waiter` gets the
    /// peer's host id once the vnic handshake completes. A driver without
    /// TCP refuses `tcp://`.
    pub(crate) fn start_dial(
        &mut self,
        uri: &str,
        waiter: Option<oneshot::Sender<Result<ID, NodeError>>>,
    ) -> Result<(), NodeError> {
        let target = DialTarget::parse(uri, self.allow_insecure_ws)
            .map_err(|e| NodeError::InvalidUri(e.to_string()))?;
        if matches!(target, DialTarget::Tcp(_)) && !self.interfaces.tcp {
            return Err(NodeError::Unsupported("tcp links"));
        }
        let d = self.dials.insert(Dial {
            target,
            waiter,
            exchange: None,
        });
        self.dial_queue.push_back(d);
        Ok(())
    }

    /// The next dial for the driver to start.
    pub(crate) fn next_dial(&mut self) -> Option<(DialId, DialTarget)> {
        while let Some(d) = self.dial_queue.pop_front() {
            let Some(dial) = self.dials.get(d) else {
                continue;
            };
            match dial.target {
                DialTarget::Tcp(_) => self.metrics.tcp_dials += 1,
                DialTarget::Ws(_) => self.metrics.ws_dials += 1,
            }
            return Some((d, dial.target.clone()));
        }
        None
    }

    /// The driver couldn't connect (or upgrade) the dial's transport.
    pub(crate) fn dial_failed(&mut self, d: DialId, error: String, now: Time) {
        self.dial_done(d, Err(DialError::Connect(error)), now);
    }

    fn dial_done(&mut self, d: DialId, result: Result<ID, DialError>, now: Time) {
        let Some(dial) = self.dials.remove(d) else {
            return;
        };
        if result.is_err() {
            match dial.target {
                DialTarget::Tcp(_) => self.metrics.tcp_dial_errors += 1,
                DialTarget::Ws(_) => self.metrics.ws_dial_errors += 1,
            }
        }
        if let Some(w) = dial.waiter {
            let _ = w.send(result.clone().map_err(DialError::into_node_error));
        }
        if let Some((x, i)) = dial.exchange {
            if let Some(c) = self
                .exchanges
                .get_mut(&x)
                .and_then(|ex| ex.pool.candidates_mut().get_mut(i))
            {
                c.state = match result {
                    Ok(_) => CandidateState::Linked,
                    Err(DialError::PeerInit(m)) => {
                        CandidateState::Failed(CandidateError::PeerInit(m))
                    }
                    Err(e @ DialError::OwnHost) => {
                        CandidateState::Failed(CandidateError::PeerInit(e.message().to_owned()))
                    }
                    Err(DialError::Connect(m)) => CandidateState::Failed(CandidateError::Failed(m)),
                };
            }
            self.poll_exchange(x, now);
        }
    }

    // --- peer exchange ------------------------------------------------------

    /// The exchange's candidate pool, created on first use: one candidate
    /// per interface, in the order TCP (when the driver has it), WebSocket,
    /// WebRTC. The WebRTC candidate gets a new peer connection; if the
    /// endpoint can't make one, the pool goes without it.
    fn exchange(&mut self, x: ExchangeId, now: Time) -> &mut Exchange {
        let fresh = (!self.exchanges.contains_key(&x)).then(|| {
            let insecure = self.allow_insecure_ws;
            let mut candidates = Vec::with_capacity(3);
            if self.interfaces.tcp {
                candidates.push(Candidate::new(
                    LinkInterface::Tcp,
                    self.local_tcp.clone(),
                    insecure,
                ));
            }
            candidates.push(Candidate::new(
                LinkInterface::Ws,
                self.local_ws.clone(),
                insecure,
            ));
            if let Some(c) = self.rtc_candidate(x, candidates.len(), now) {
                candidates.push(c);
            }
            candidates
        });
        self.exchanges.entry(x).or_insert_with(move || Exchange {
            pool: LinkCandidatePool::new(fresh.unwrap_or_default()),
            gathering: false,
        })
    }

    /// Gives vpn the exchange's local descriptions once every candidate
    /// has one (WebRTC: ICE gathering finished).
    fn gather(&mut self, x: ExchangeId, now: Time) {
        let State {
            exchanges,
            rtc,
            vpn,
            ..
        } = self;
        let Some(ex) = exchanges.get_mut(&x) else {
            return;
        };
        if !ex.gathering {
            return;
        }
        if let Some(rtc) = rtc {
            rtc::poll_local_descriptions(rtc, ex.pool.candidates_mut(), now);
        }
        if let Poll::Ready(r) = ex.pool.poll_local_descriptions() {
            ex.gathering = false;
            let r = r.map_err(|e| e.to_string());
            if let Err(e) = vpn.set_local_descriptions(now, x, r) {
                tracing::debug!(error = %e, "peer exchange: local descriptions");
            }
        }
    }

    /// Advances the exchange's remote descriptions: reports the result to
    /// vpn, or starts the dials its candidates asked for. A WebRTC
    /// candidate's description is applied here at once, and the pool may
    /// then move on (an answerer reports `false`), so this polls again
    /// until the pool waits on I/O.
    fn poll_exchange(&mut self, x: ExchangeId, now: Time) {
        // Each round settles a candidate; a pool has at most three.
        for _ in 0..8 {
            let Some(ex) = self.exchanges.get_mut(&x) else {
                return;
            };
            match ex.pool.poll_remote_descriptions() {
                Poll::Ready(r) => {
                    let r = r.map_err(|e| e.to_string());
                    if let Err(e) = self.vpn.set_remote_descriptions_result(now, x, r) {
                        tracing::debug!(error = %e, "peer exchange: remote result");
                    }
                    return;
                }
                Poll::Pending => {
                    let State {
                        exchanges,
                        dials,
                        dial_queue,
                        rtc,
                        ..
                    } = self;
                    let Some(ex) = exchanges.get_mut(&x) else {
                        return;
                    };
                    let mut applied = false;
                    for (i, c) in ex.pool.candidates_mut().iter_mut().enumerate() {
                        match &c.state {
                            CandidateState::Requested(target) => {
                                let d = dials.insert(Dial {
                                    target: target.clone(),
                                    waiter: None,
                                    exchange: Some((x, i)),
                                });
                                dial_queue.push_back(d);
                                c.state = CandidateState::Dialing(d);
                            }
                            CandidateState::Describe(_) => {
                                rtc::apply_remote_description(rtc.as_mut(), c, now);
                                applied = true;
                            }
                            _ => {}
                        }
                    }
                    if !applied {
                        return;
                    }
                }
            }
        }
    }

    // --- peers --------------------------------------------------------------

    fn peer_info(&self, peer: LinkKey) -> Option<PeerInfo> {
        let p = self.vnic.peer(peer)?;
        Some(PeerInfo {
            host_id: p.host_id(),
            profile_key: p.certificate().key.clone(),
            kind: self.vnic.link_kind(peer).unwrap_or(LinkKind::Other),
            dialed: self.links.get(peer).is_some_and(|l| l.dialed),
            node_platform: p.node_platform().to_owned(),
            node_version: p.node_version().to_owned(),
        })
    }

    pub(crate) fn peers(&self) -> Vec<PeerInfo> {
        self.peers
            .keys()
            .filter_map(|k| self.peer_info(k))
            .collect()
    }

    fn peer_key(&self, host_id: &ID) -> Result<LinkKey, NodeError> {
        self.vnic.get_peer(host_id).ok_or(NodeError::UnknownPeer)
    }

    /// Closes the peer's link. Returns whether it was connected.
    pub(crate) fn close_peer(&mut self, host_id: &ID) -> bool {
        self.vnic
            .get_peer(host_id)
            .is_some_and(|p| self.vnic.close_peer(p))
    }

    /// Closes every link and WebRTC connection.
    pub(crate) fn close(&mut self, now: Time) {
        self.vnic.close();
        self.process_events(now);
        self.rtc_close_all(now);
        self.process_events(now);
        self.links.clear();
        self.drain_meter_log();
    }

    /// Every counter, in a fixed order (see [`NodeMetrics`]). `&mut` and
    /// `now` because the runner's rates advance their windows to `now`.
    pub(crate) fn metrics(&mut self, now: Time) -> NodeMetrics {
        let logs = self.take_forecasts();
        NodeMetrics {
            host: self.vnic.metrics(),
            vpn: self.vpn.metrics(),
            driver: self.metrics,
            links: self.link_metrics(now),
            runner: self.runner_metrics(now),
            networks: self.network_metrics(),
            bins: self
                .bins
                .as_mut()
                .map_or(Vec::new(), |(_, _, b)| b.drain(..).collect()),
            forecasts: logs.forecasts,
            forecasts_lost: logs.forecasts_lost,
            held: logs.held,
            held_lost: logs.held_lost,
            haves: logs.haves,
            haves_lost: logs.haves_lost,
            requests: logs.requests,
            requests_lost: logs.requests_lost,
            seed_decisions: logs.seed_decisions,
            seed_sends: logs.seed_sends,
            seed_log_lost: logs.seed_log_lost,
            path_probes: logs.path_probes,
        }
    }

    /// What a meter sample reads of [`State::metrics`]
    /// ([`crate::Node::meter_metrics`]): the driver's counters, the links,
    /// each swarm's uplink readings, push stats and store, and the
    /// channels' totals. The swarms' scheduler state, parents and seed
    /// allocations, the peers, vnic's, vpn's and the networks' counters are
    /// left out, and no bin or log is taken: those walk every channel.
    /// `&mut` and `now` as for [`State::metrics`].
    pub(crate) fn meter_metrics(&mut self, now: Time) -> NodeMetrics {
        let swarms = self
            .swarms
            .iter()
            .filter_map(|&key| {
                Some(SwarmInfo {
                    push: self.runner.legacy().and_then(|l| l.push_stats(key)),
                    ..self.swarm_basics(key)?
                })
            })
            .collect();
        NodeMetrics {
            driver: self.metrics,
            links: self.link_metrics(now),
            runner: RunnerMetrics {
                controller: self.runner.controller(),
                swarms,
                peers: Vec::new(),
                totals: self.runner.channel_totals(),
            },
            ..NodeMetrics::default()
        }
    }

    /// Swarm `key`'s info but the legacy controller's: its id, label,
    /// channels, store, the upload meter's readings, local handles, upload
    /// and stream rate, the rest empty.
    fn swarm_basics(&self, key: SwarmKey) -> Option<SwarmInfo> {
        let swarm = self.runner.swarm(key)?;
        let store = swarm.store();
        let readers = self.readers.values().filter(|r| r.swarm == key);
        Some(SwarmInfo {
            swarm: key,
            id: swarm.id().clone(),
            label: swarm.options().label.clone(),
            channels: self
                .peers
                .values()
                .filter(|p| p.swarms.contains_key(&key))
                .count(),
            store: StoreInfo {
                ready: store.is_ready(),
                tail: store.tail(),
                next: store.next(),
                window: store.window(),
                readable_seq: store.readable_seq(),
            },
            uplink: self.runner.uplink_readings(key),
            scheduler: None,
            push: None,
            parent_hosts: Vec::new(),
            seed_allocation: None,
            readers: readers.clone().count(),
            readers_waiting: readers.filter(|r| r.pending.is_some()).count(),
            publishers: self.publishers.values().filter(|p| p.swarm == key).count(),
            upload_bytes: self.runner.swarm_upload(key).unwrap_or(0),
            stream_rate: self.runner.stream_rate(key).unwrap_or(0),
        })
    }

    /// With [`NodeConfig::stats_bins`], reads the counters if `now` is past
    /// the next edge, for every edge passed: before the pass at `now`
    /// changes them, they stand as they did at each edge since the last
    /// pass. Getters only.
    pub(crate) fn sample_bins(&mut self, now: Time) {
        let Some((bins, next, _)) = self.bins.as_ref() else {
            return;
        };
        if now < *next {
            return;
        }
        let (width, mut next) = (bins.width.max(Duration::MILLISECOND), *next);
        // A swarm without the meter's readings reads 0 under the legacy
        // controller (`SwarmBin::upload_capacity`).
        let legacy_runner = self.runner.legacy().is_some();
        let swarms: Vec<SwarmBin> = self
            .swarms
            .iter()
            .filter_map(|&key| {
                let legacy = self.runner.legacy().and_then(|l| {
                    let push = l.push_stats(key)?;
                    Some(LegacyBin {
                        hits: push.hits,
                        misses: push.misses,
                        pruned: push.pruned,
                        switched: push.switched,
                        shed: push.shed,
                        sheds_sent: push.sheds_sent,
                        parents: push.parents.iter().filter(|p| p.is_some()).count() as u64,
                        seed_copies: push.seed_copies as u64,
                        seed_budget_capacity: push.seed_budget_capacity,
                        counters: l.swarm_counters(key).unwrap_or_default(),
                    })
                });
                // A swarm's readings and its legacy counters are there
                // while it has channels.
                let channels = || self.runner.channels().any(|(_, s, _, _)| s == key);
                if legacy.is_none() && !channels() {
                    return None;
                }
                let uplink = self.runner.uplink_readings(key);
                let read = |f: fn(&UplinkReadings) -> u64| {
                    uplink.as_ref().map(f).or(legacy_runner.then_some(0))
                };
                Some(SwarmBin {
                    swarm: key,
                    upload_capacity: read(|u| u.capacity),
                    upload_busy_permille: read(|u| u64::from(u.busy_permille)),
                    legacy,
                })
            })
            .collect();
        let outbound = self.runner.channel_totals().outbound;
        let bytes_written = self.metrics.bytes_written;
        let Some((_, at, kept)) = self.bins.as_mut() else {
            return;
        };
        while now >= next {
            if kept.len() >= MAX_BINS {
                kept.pop_front();
            }
            kept.push_back(NodeBin {
                at: next,
                swarms: swarms.clone(),
                outbound,
                bytes_written,
            });
            next += width;
        }
        *at = next;
    }

    /// Hands the legacy controller's parent changes since the last call to
    /// the sink (`NodeConfig::parent_log`), each at `now` and its parent
    /// named by host, and how many its caps left out.
    fn drain_parents(&mut self, now: Time) {
        let Some(sink) = &self.parent_sink else {
            return;
        };
        let (changes, lost) = self
            .runner
            .legacy_mut()
            .map(|mut l| l.take_parent_changes())
            .unwrap_or_default();
        if lost > 0 {
            (sink.0)(ParentLogEntry::Lost(lost));
        }
        for c in changes {
            let parent = c.parent.and_then(|pp| {
                let link = self.ppspp_peers.get(pp)?;
                Some(self.peers.get(*link)?.host_id)
            });
            (sink.0)(ParentLogEntry::Change(ParentInfo {
                at: now,
                swarm: c.swarm,
                stream: c.stream,
                parent,
                why: c.why,
            }));
        }
    }

    /// Hands the runner's meter log since the last call to its sink
    /// (`NodeConfig::meter_log`) and to a meter capture.
    fn drain_meter_log(&mut self) {
        let sink = self.meter_sink.as_ref();
        let mut capture = self.capture.as_mut().filter(|c| c.meter_only());
        if sink.is_none() && capture.is_none() {
            return;
        }
        let lost = self.runner.drain_meter_log(|r| {
            if let Some(c) = &mut capture {
                c.meter(&r);
            }
            if let Some(sink) = sink {
                (sink.0)(MeterLogEntry::Record(r));
            }
        });
        if lost > 0 {
            if let Some(c) = capture {
                c.meter_lost(lost);
            }
            if let Some(sink) = sink {
                (sink.0)(MeterLogEntry::Lost(lost));
            }
        }
    }

    /// Hands the runner's tap events since the last call to the sink
    /// (`NodeConfig::decision_log`), each at `now` and its peer named by
    /// host (`gone`: a peer just removed, which the node no longer
    /// names), and how many its buffers left out.
    fn drain_decisions(&mut self, now: Time, gone: Option<(PpsppPeer, ID)>) {
        let State {
            decision_sink: Some(sink),
            runner,
            ppspp_peers,
            peers,
            ..
        } = self
        else {
            return;
        };
        runner.drain_tap(|e| {
            let host = |p: Option<PpsppPeer>| {
                p.and_then(|pp| match gone {
                    Some((g, host)) if g == pp => Some(host),
                    _ => Some(peers.get(*ppspp_peers.get(pp)?)?.host_id),
                })
            };
            let entry = match e.kind {
                TapKind::Lost { count } => DecisionLogEntry::Lost(count),
                kind => {
                    let (runner_up, parent) = match kind {
                        TapKind::ParentChoice { choice, .. } => {
                            (host(choice.runner_up.map(|r| r.0)), host(choice.parent))
                        }
                        TapKind::Switched { from, .. } => (None, host(Some(from))),
                        _ => (None, None),
                    };
                    DecisionLogEntry::Decision(DecisionInfo {
                        at: now,
                        swarm: e.swarm,
                        peer: host(e.peer),
                        runner_up,
                        parent,
                        kind,
                    })
                }
            };
            (sink.0)(entry);
        });
    }

    /// The legacy controller's forecast and request logs since the last
    /// call, peers named by host (a peer removed since the last call too, by
    /// `gone_peers`), with how many records their caps left out.
    fn take_forecasts(&mut self) -> TakenLogs {
        let mut out = TakenLogs::default();
        if !self.forecast_log && !self.request_log {
            return out;
        }
        let hosts: BTreeMap<PpsppPeer, ID> = std::mem::take(&mut self.gone_peers)
            .into_iter()
            .chain(self.peers.values().map(|ps| (ps.pp, ps.host_id)))
            .collect();
        let host = |p: Option<PpsppPeer>| p.and_then(|p| hosts.get(&p).copied());
        let removed = std::mem::take(&mut self.removed_swarms);
        for &key in self.swarms.iter().chain(&removed) {
            let (log, n) = self
                .runner
                .legacy_mut()
                .map(|mut l| l.take_forecasts(key))
                .unwrap_or_default();
            out.forecasts_lost += n;
            out.forecasts
                .extend(log.into_iter().map(|forecast| ForecastInfo {
                    swarm: key,
                    peer: host(Some(forecast.peer)),
                    forecast,
                }));
            out.held.extend(
                self.runner
                    .legacy_mut()
                    .map(|mut l| l.take_held(key))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|h| HeldInfo {
                        swarm: key,
                        bin: h.bin,
                        at: h.at,
                        peer: host(h.peer),
                        parent: host(h.parent),
                        asked: host(h.last_ask.map(|(p, _)| p)),
                        held: h,
                    }),
            );
            out.held_lost += self
                .runner
                .legacy_mut()
                .map(|mut l| l.take_held_lost(key))
                .unwrap_or_default();
            if self.request_log {
                let (haves, n) = self
                    .runner
                    .legacy_mut()
                    .map(|mut l| l.take_haves(key))
                    .unwrap_or_default();
                out.haves_lost += n;
                out.haves.extend(haves.into_iter().map(|have| HaveInfo {
                    swarm: key,
                    peer: host(Some(have.peer)),
                    have,
                }));
                let (requests, n) = self
                    .runner
                    .legacy_mut()
                    .map(|mut l| l.take_requests(key))
                    .unwrap_or_default();
                out.requests_lost += n;
                out.requests
                    .extend(requests.into_iter().map(|record| RequestInfo {
                        swarm: key,
                        peer: host(Some(record.asked.peer)),
                        rivals: record.rivals.iter().map(|w| host(Some(w.peer))).collect(),
                        record,
                    }));
                let seed = self
                    .runner
                    .legacy_mut()
                    .map(|mut l| l.take_seed_log(key))
                    .unwrap_or_default();
                out.seed_log_lost += seed.lost;
                out.seed_decisions
                    .extend(seed.decisions.into_iter().map(|record| LogInfo {
                        swarm: key,
                        peer: host(record.peer),
                        record,
                    }));
                out.seed_sends
                    .extend(seed.sends.into_iter().map(|record| LogInfo {
                        swarm: key,
                        peer: host(Some(record.peer)),
                        record,
                    }));
            }
        }
        if self.request_log {
            out.path_probes = self
                .vnic
                .take_probes()
                .into_iter()
                .map(|(peer, record)| PathProbeInfo { peer, record })
                .collect();
        }
        out
    }

    fn link_metrics(&mut self, now: Time) -> Vec<LinkInfo> {
        let State {
            vnic, links, rtc, ..
        } = self;
        links
            .iter()
            .filter_map(|(k, slot)| {
                let (write_blocked, buffered_amount) = match &slot.io {
                    LinkTransport::Stream(io) => (io.free_write.is_empty(), 0),
                    LinkTransport::DataChannel(dc) => (
                        dc.blocked(),
                        match (rtc.as_mut(), slot.rtc) {
                            (Some(r), Some(conn)) => r.ep.buffered_amount(conn),
                            _ => 0,
                        },
                    ),
                };
                Some(LinkInfo {
                    host_id: vnic.peer(k).map(|p| p.host_id()),
                    kind: slot.kind,
                    metrics: vnic.link_metrics(k)?,
                    dialed: slot.dialed,
                    mtu: vnic.link_mtu(k).unwrap_or(0),
                    transmit_pending: vnic.poll_link_transmit(k).map_or(0, <[u8]>::len),
                    input_buffered: vnic.link_input_buffered(k).unwrap_or(0),
                    write_blocked,
                    buffered_amount,
                    path: vnic.link_path(k, now),
                })
            })
            .collect()
    }

    fn runner_metrics(&mut self, now: Time) -> RunnerMetrics {
        let hosts: BTreeMap<PpsppPeer, ID> =
            self.peers.values().map(|ps| (ps.pp, ps.host_id)).collect();
        let swarms = self
            .swarms
            .iter()
            .filter_map(|&key| {
                let basics = self.swarm_basics(key)?;
                Some(SwarmInfo {
                    scheduler: self.runner.legacy().and_then(|l| l.swarm_stats(key)),
                    push: self.runner.legacy().and_then(|l| l.push_stats(key)),
                    parent_hosts: self.runner.legacy().and_then(|l| l.push_stats(key)).map_or(
                        Vec::new(),
                        |p| {
                            p.parents
                                .iter()
                                .map(|k| k.and_then(|k| hosts.get(&k).copied()))
                                .collect()
                        },
                    ),
                    seed_allocation: self
                        .runner
                        .legacy()
                        .and_then(|l| l.seed_allocation(key, now))
                        .map(|a| SeedAllocationInfo {
                            neighbours: a
                                .neighbours
                                .into_iter()
                                .filter_map(|n| {
                                    Some(SeedNeighbourInfo {
                                        host_id: *hosts.get(&n.peer)?,
                                        streams: n.streams,
                                        lags: n.lags,
                                        rtt: n.rtt,
                                        min_rtt: n.min_rtt,
                                        holder: n.holder,
                                        barred: n.barred,
                                        reporters: n.reporters,
                                        served: n.served,
                                        report_delay: n.report_delay,
                                        kept_up: n.kept_up,
                                        reports: n.reports,
                                    })
                                })
                                .collect(),
                            budget: a.budget,
                            window: a.window,
                            copies: a.copies,
                            counters: a.counters,
                        }),
                    ..basics
                })
            })
            .collect();
        let State {
            vnic,
            runner,
            peers,
            ..
        } = self;
        let peers = peers
            .values()
            .map(|ps| {
                let snapshot = runner.peer_metrics(ps.pp, now).unwrap_or_default();
                let writer = ps.transfer.and_then(|w| {
                    let session = vnic.writer_session(w)?;
                    let qos = vnic.qos();
                    Some(WriterInfo {
                        weight: qos.weight_of(session).ok()?,
                        backlogged: qos.is_backlogged(session).ok()?,
                        blocked: qos.is_blocked(session).ok()?,
                    })
                });
                let channels = ps
                    .swarms
                    .iter()
                    .map(|(&swarm, ids)| ChannelInfo {
                        swarm,
                        channel: ids.channel,
                        peer_channel: ids.peer_channel,
                        metrics: snapshot
                            .swarms
                            .iter()
                            .find(|(k, _)| *k == swarm)
                            .map(|(_, m)| *m)
                            .unwrap_or_default(),
                        stats: runner.channel_stats(ps.pp, swarm),
                        scheduler: runner.legacy().and_then(|l| l.channel_stats(ps.pp, swarm)),
                    })
                    .collect();
                RunnerPeerInfo {
                    host_id: ps.host_id,
                    qos_weight: runner.peer_qos_weight(ps.pp),
                    queues: runner.legacy().and_then(|l| l.peer_stats(ps.pp)),
                    metrics: snapshot.metrics,
                    useful: runner.peer_useful(ps.pp).unwrap_or(0),
                    writer,
                    channels,
                }
            })
            .collect();
        RunnerMetrics {
            controller: self.runner.controller(),
            swarms,
            peers,
            totals: self.runner.channel_totals(),
        }
    }

    fn network_metrics(&self) -> Vec<NetworkInfo> {
        self.networks
            .keys()
            .map(|net| {
                let (mut links, mut routed_links, mut queued) = (0, 0, 0);
                for (peer, _, routed) in self.vpn.links(net) {
                    links += 1;
                    routed_links += usize::from(routed);
                    queued += self.vpn.queued(net, peer);
                }
                NetworkInfo {
                    network: net,
                    links,
                    routed_links,
                    queued,
                    topology: self.vpn.topology_len(net),
                    index: self.index_holders(net),
                }
            })
            .collect()
    }

    /// [`NetworkInfo::index`]: a profile's own devices (a fleet's fellow
    /// relays) publish records for what they seed, and aren't its viewers.
    fn index_holders(&self, net: NetworkId) -> Vec<IndexHolders> {
        let own = &self.vnic.profile_key().public;
        let mut index: Vec<IndexHolders> = Vec::new();
        for h in self.vpn.peer_index_holders(net) {
            let ours = self
                .vnic
                .get_peer(&h.host_id)
                .and_then(|k| self.vnic.peer(k))
                .is_some_and(|p| p.certificate().key == *own);
            if ours {
                continue;
            }
            let digest: [u8; 32] = Sha256::digest(h.host_id.to_bytes()).into();
            let [a, b, c, d, ..] = digest;
            let holder = IndexHolder {
                host: [a, b, c, d],
                prefix: h.prefix,
            };
            match index.last_mut() {
                Some(e) if e.hash == h.hash => e.holders.push(holder),
                _ => index.push(IndexHolders {
                    hash: h.hash,
                    holders: vec![holder],
                }),
            }
        }
        for e in &mut index {
            e.holders.sort_unstable();
        }
        index
    }

    // --- networks -----------------------------------------------------------

    /// Joins a network and binds the connected peers when it has an
    /// `auto_bind_port`.
    pub(crate) fn add_network(
        &mut self,
        key: &[u8],
        options: NetworkOptions,
    ) -> Result<NetworkId, NodeError> {
        let net = self.vpn.add_network(&mut self.vnic, key)?;
        if let Some(port) = options.auto_bind_port {
            let peers: Vec<LinkKey> = self.peers.keys().collect();
            for peer in peers {
                if let Err(e) = self.bind_network_peer(net, peer, port, port) {
                    tracing::warn!(error = %e, "binding a peer to a network");
                }
            }
        }
        self.networks.insert(net, options);
        Ok(net)
    }

    pub(crate) fn remove_network(&mut self, net: NetworkId) -> Result<(), NodeError> {
        let bound: Vec<ID> = self.vpn.links(net).map(|(_, host_id, _)| host_id).collect();
        self.vpn.remove_network(&mut self.vnic, net)?;
        self.networks.remove(net);
        self.close_network_ports(net);
        for host_id in bound {
            self.emit(NodeEvent::NetworkPeerRemoved {
                network: net,
                host_id,
            });
        }
        Ok(())
    }

    /// Binds a peer to a network: frames on `local_port` are the
    /// network's, and it sends to `peer_port`. A new binding is reported
    /// as `NetworkPeerAdded`.
    fn bind_network_peer(
        &mut self,
        net: NetworkId,
        peer: LinkKey,
        local_port: u16,
        peer_port: u16,
    ) -> Result<(), strims_vpn::Error> {
        let bound = self.vpn.links(net).any(|(k, _, _)| k == peer);
        self.vpn.add_peer(
            &mut self.vnic,
            net,
            peer,
            local_port,
            peer_port,
            Tag::Vpn(net),
        )?;
        if !bound && let Some(host_id) = self.peers.get(peer).map(|p| p.host_id) {
            self.emit(NodeEvent::NetworkPeerAdded {
                network: net,
                host_id,
            });
        }
        Ok(())
    }

    /// Frames on `local_port` go to the network, and the network sends to
    /// `peer_port`.
    pub(crate) fn bind_peer_network(
        &mut self,
        host_id: &ID,
        net: NetworkId,
        local_port: u16,
        peer_port: u16,
    ) -> Result<(), NodeError> {
        let peer = self.peer_key(host_id)?;
        self.bind_network_peer(net, peer, local_port, peer_port)?;
        Ok(())
    }

    /// Unbinds the peer from the network. Returns whether it was bound.
    pub(crate) fn unbind_peer_network(&mut self, host_id: &ID, net: NetworkId) -> bool {
        let unbound = self.vpn.remove_peer(&mut self.vnic, net, host_id);
        if unbound {
            self.emit(NodeEvent::NetworkPeerRemoved {
                network: net,
                host_id: *host_id,
            });
        }
        unbound
    }

    /// A vnic port on the peer for a network binding.
    pub(crate) fn reserve_peer_port(&mut self, host_id: &ID) -> Result<u16, NodeError> {
        let peer = self.peer_key(host_id)?;
        Ok(self.vnic.reserve_port(peer)?)
    }

    /// Releases a port from [`State::reserve_peer_port`].
    pub(crate) fn release_peer_port(&mut self, host_id: &ID, port: u16) -> Result<(), NodeError> {
        let peer = self.peer_key(host_id)?;
        self.vnic.release_port(peer, port);
        Ok(())
    }

    // --- vpn services -------------------------------------------------------

    pub(crate) fn hash_table_get(
        &mut self,
        now: Time,
        net: NetworkId,
        key: &[u8],
        salt: &[u8],
        options: HashTableGetOptions,
        tx: mpsc::Sender<Vec<u8>>,
    ) -> Result<(), NodeError> {
        let get = self.vpn.hash_table_get(now, net, key, salt, options)?;
        // Inserted before the events (a cached value, a close) are drained.
        self.gets.insert(get, tx);
        Ok(())
    }

    pub(crate) fn hash_table_set(
        &mut self,
        now: Time,
        net: NetworkId,
        key: &Key,
        salt: &[u8],
        value: &[u8],
    ) -> Result<HashTablePublisherId, NodeError> {
        Ok(self.vpn.hash_table_set(now, net, key, salt, value)?)
    }

    pub(crate) fn peer_index_search(
        &mut self,
        now: Time,
        net: NetworkId,
        key: &[u8],
        salt: &[u8],
        limit: Option<usize>,
        tx: mpsc::Sender<PeerIndexHost>,
    ) -> Result<(), NodeError> {
        // Twice the room, as hosts found may be full or gone, and for the
        // same reason not too few.
        let limit = limit.unwrap_or_else(|| match self.vpn.peer_slots(&self.vnic) {
            0 => 0,
            slots => slots.saturating_mul(2).max(SEARCH_LIMIT_MIN),
        });
        let search = self.vpn.peer_index_search(now, net, key, salt, limit)?;
        self.searches.insert(search, tx);
        Ok(())
    }

    pub(crate) fn peer_index_publish(
        &mut self,
        now: Time,
        net: NetworkId,
        key: &[u8],
        salt: &[u8],
        port: u16,
    ) -> Result<PeerIndexPublisherId, NodeError> {
        Ok(self.vpn.peer_index_publish(now, net, key, salt, port)?)
    }

    /// Starts a peer exchange. False when `host_id` is this host, a peer
    /// already, or an exchange is in progress.
    pub(crate) fn connect_peer(
        &mut self,
        now: Time,
        net: NetworkId,
        host_id: ID,
    ) -> Result<bool, NodeError> {
        Ok(self.vpn.connect(&self.vnic, now, net, host_id)?.is_some())
    }

    // --- swarms -------------------------------------------------------------

    /// A swarm this node publishes, with its writer.
    pub(crate) fn create_swarm(
        &mut self,
        options: WriterOptions,
        now: Time,
        reply: mpsc::Sender<WriteReply>,
    ) -> Result<(SwarmKey, SwarmId, PublisherId), NodeError> {
        let (writer, swarm) = strims_ppspp::Writer::new(options, now)?;
        let id = swarm.id().clone();
        let key = self.runner.add_swarm(swarm);
        self.swarms.insert(key);
        let p = self.publishers.insert(PublisherSlot {
            swarm: key,
            writer,
            reply,
        });
        Ok((key, id, p))
    }

    /// A swarm this node downloads (and relays).
    pub(crate) fn add_swarm(
        &mut self,
        id: SwarmId,
        options: SwarmOptions,
    ) -> Result<SwarmKey, NodeError> {
        let swarm = strims_ppspp::Swarm::new(id, options)?;
        let key = self.runner.add_swarm(swarm);
        self.swarms.insert(key);
        Ok(key)
    }

    /// A swarm this node downloads (and relays), starting from `cache`, and
    /// whether it took the cache. A refused cache leaves the swarm empty.
    ///
    /// The cache goes in before the runner takes the swarm, since the
    /// runner's scheduler starts from the store's chunks. A failed import
    /// can leave part of the cache behind (the epoch, some signatures), so
    /// the swarm it failed on is dropped.
    pub(crate) fn add_cached_swarm(
        &mut self,
        id: SwarmId,
        options: SwarmOptions,
        cache: &Cache,
    ) -> Result<(SwarmKey, bool), NodeError> {
        let mut swarm = strims_ppspp::Swarm::new(id.clone(), options.clone())?;
        let imported = match swarm.import_cache(cache) {
            Ok(()) => true,
            Err(e) => {
                tracing::debug!(swarm = %id, error = %e, "refused a swarm cache");
                swarm = strims_ppspp::Swarm::new(id, options)?;
                false
            }
        };
        let key = self.runner.add_swarm(swarm);
        self.swarms.insert(key);
        Ok((key, imported))
    }

    /// The swarm's stream as a cache; `None` for an unknown swarm, one
    /// that holds nothing, or one whose window moved past offset 0.
    pub(crate) fn export_cache(&self, swarm: SwarmKey) -> Option<Cache> {
        self.runner.swarm(swarm)?.export_cache().ok()
    }

    /// Stops the swarm's channels, closes its publishers and readers.
    pub(crate) fn remove_swarm(&mut self, swarm: SwarmKey) -> Result<(), NodeError> {
        self.runner
            .remove_swarm(swarm)
            .ok_or(NodeError::UnknownSwarm)?;
        self.swarms.remove(&swarm);
        if self.forecast_log || self.request_log {
            self.removed_swarms.push(swarm);
        }
        self.publishers.retain(|_, p| p.swarm != swarm);
        for (_, r) in self.readers.iter_mut() {
            if r.swarm != swarm {
                continue;
            }
            if let Some((buf, _)) = r.pending.take() {
                let _ = r.reply.try_send(ReadReply {
                    buf,
                    result: Err(ReadError::Closed),
                });
            }
            if r.rewind.take().is_some() {
                let _ = r.rewind_reply.try_send(RewindReply {
                    result: Err(ReadError::Closed),
                });
            }
        }
        for (_, ps) in self.peers.iter_mut() {
            ps.swarms.remove(&swarm);
        }
        Ok(())
    }

    /// Runs the swarm with the peer on these channel ids.
    pub(crate) fn run_swarm(
        &mut self,
        host_id: &ID,
        swarm: SwarmKey,
        channel: u64,
        peer_channel: u64,
        now: Time,
    ) -> Result<(), NodeError> {
        let peer = self.peer_key(host_id)?;
        let ps = self.peers.get_mut(peer).ok_or(NodeError::UnknownPeer)?;
        self.runner
            .run_swarm(ps.pp, swarm, channel, peer_channel, now)?;
        ps.swarms.insert(
            swarm,
            ChannelIds {
                channel,
                peer_channel,
            },
        );
        Ok(())
    }

    /// See [`crate::Node::pin_seed_allocation`].
    pub(crate) fn pin_seed_allocation(
        &mut self,
        swarm: SwarmKey,
        pin: Option<Vec<Vec<ID>>>,
    ) -> Result<(), NodeError> {
        let pin = pin.map(|streams| {
            streams
                .iter()
                .map(|hosts| {
                    hosts
                        .iter()
                        .filter_map(|h| {
                            let link = self.vnic.get_peer(h)?;
                            Some(self.peers.get(link)?.pp)
                        })
                        .collect()
                })
                .collect()
        });
        self.runner
            .legacy_mut()
            .ok_or(NodeError::Unsupported(
                "a seed pin needs the legacy controller",
            ))?
            .pin_seed_allocation(swarm, pin)?;
        Ok(())
    }

    pub(crate) fn stop_swarm(&mut self, host_id: &ID, swarm: SwarmKey) -> Result<(), NodeError> {
        let peer = self.peer_key(host_id)?;
        let ps = self.peers.get_mut(peer).ok_or(NodeError::UnknownPeer)?;
        self.runner.stop_swarm(ps.pp, swarm);
        ps.swarms.remove(&swarm);
        Ok(())
    }

    pub(crate) fn open_reader(
        &mut self,
        swarm: SwarmKey,
        reply: mpsc::Sender<ReadReply>,
        rewind_reply: mpsc::Sender<RewindReply>,
    ) -> Result<ReaderId, NodeError> {
        let reader = self
            .runner
            .swarm(swarm)
            .ok_or(NodeError::UnknownSwarm)?
            .reader();
        Ok(self.readers.insert(ReaderSlot {
            swarm,
            reader,
            pending: None,
            reply,
            rewind: None,
            rewind_reply,
        }))
    }

    pub(crate) fn close_reader(&mut self, id: ReaderId, now: Time) {
        if let Some(slot) = self.readers.remove(id)
            && slot.rewind.is_some()
        {
            self.drop_backlog(slot.swarm, now);
        }
    }

    /// Moves the reader back to `offset` ([`strims_ppspp::Runner::rewind`]),
    /// or parks the rewind until the swarm's backlog is stored.
    pub(crate) fn rewind(&mut self, id: ReaderId, offset: u64, now: Time) {
        let State {
            readers, runner, ..
        } = self;
        let Some(slot) = readers.get_mut(id) else {
            return;
        };
        slot.rewind = Some(offset);
        rewind_slot(runner, slot, now);
    }

    /// Gives up the reader's parked rewind, answering it as refused, and
    /// the swarm's backlog once no other reader waits for it.
    pub(crate) fn cancel_rewind(&mut self, id: ReaderId, now: Time) {
        let Some(slot) = self.readers.get_mut(id) else {
            return;
        };
        if slot.rewind.take().is_none() {
            return;
        }
        let _ = slot.rewind_reply.try_send(RewindReply {
            result: Err(ReadError::Refused(RewindError::Unavailable)),
        });
        let swarm = slot.swarm;
        self.drop_backlog(swarm, now);
    }

    /// Stops the swarm's backlog unless a reader still waits for it.
    fn drop_backlog(&mut self, swarm: SwarmKey, now: Time) {
        let waiting = self
            .readers
            .values()
            .any(|r| r.swarm == swarm && r.rewind.is_some());
        if !waiting {
            self.runner.cancel_rewind(swarm, now);
        }
    }

    /// Reads into `buf[..max]`, or parks the buffer until the swarm is
    /// readable.
    pub(crate) fn read(&mut self, id: ReaderId, mut buf: Vec<u8>, max: usize, now: Time) {
        let State {
            readers, runner, ..
        } = self;
        let Some(slot) = readers.get_mut(id) else {
            return;
        };
        match read_swarm(runner, slot, &mut buf, max, now) {
            None => slot.pending = Some((buf, max)),
            Some(result) => {
                let _ = slot.reply.try_send(ReadReply { buf, result });
            }
        }
    }

    fn wake_readers(&mut self, swarm: SwarmKey, now: Time) {
        let State {
            readers, runner, ..
        } = self;
        for (_, slot) in readers.iter_mut() {
            if slot.swarm != swarm {
                continue;
            }
            rewind_slot(runner, slot, now);
            let Some((mut buf, max)) = slot.pending.take() else {
                continue;
            };
            match read_swarm(runner, slot, &mut buf, max, now) {
                None => slot.pending = Some((buf, max)),
                Some(result) => {
                    let _ = slot.reply.try_send(ReadReply { buf, result });
                }
            }
        }
    }

    pub(crate) fn write(&mut self, id: PublisherId, op: WriteOp, buf: Vec<u8>, now: Time) {
        let State {
            publishers, runner, ..
        } = self;
        let Some(p) = publishers.get_mut(id) else {
            return;
        };
        let result = match op {
            WriteOp::Write(len) => runner
                .write(
                    p.swarm,
                    &mut p.writer,
                    now,
                    buf.get(..len).unwrap_or_default(),
                )
                .map(|_| 0),
            WriteOp::Flush => runner.flush_writer(p.swarm, &mut p.writer, now),
            WriteOp::Reset => runner.reset_writer(p.swarm, &mut p.writer, now).map(|()| 0),
        }
        .map_err(NodeError::from);
        let _ = p.reply.try_send(WriteReply { buf, result });
    }

    pub(crate) fn close_publisher(&mut self, id: PublisherId) {
        self.publishers.remove(id);
    }
}

/// Peer exchange steps vpn drives, for tests without a network.
#[cfg(test)]
impl State {
    /// Exchange `x`'s pool, created as vpn's first event for it does.
    pub(crate) fn test_pool(&mut self, x: ExchangeId, now: Time) -> &mut [Candidate] {
        self.exchange(x, now).pool.candidates_mut()
    }

    /// Applies `desc` to exchange `x`'s WebRTC candidate, as trying the
    /// remote descriptions does.
    pub(crate) fn test_describe(
        &mut self,
        x: ExchangeId,
        desc: strims_vnic::webrtc::SessionDescription,
        now: Time,
    ) {
        let State { exchanges, rtc, .. } = self;
        let Some(c) = exchanges.get_mut(&x).and_then(|ex| {
            ex.pool
                .candidates_mut()
                .iter_mut()
                .find(|c| c.conn.is_some())
        }) else {
            return;
        };
        c.state = CandidateState::Describe(desc);
        rtc::apply_remote_description(rtc.as_mut(), c, now);
    }

    pub(crate) fn test_link_count(&self) -> usize {
        self.links.len()
    }

    /// The most bytes a write of each stream link takes.
    pub(crate) fn test_max_writes(&self) -> Vec<usize> {
        self.links
            .values()
            .filter_map(|l| match &l.io {
                LinkTransport::Stream(io) => Some(io.max_write),
                LinkTransport::DataChannel(_) => None,
            })
            .collect()
    }

    /// Each stream link's write buffers.
    pub(crate) fn test_write_buffers(&self) -> Vec<usize> {
        self.links
            .values()
            .filter_map(|l| match &l.io {
                LinkTransport::Stream(io) => Some(io.write_buffers),
                LinkTransport::DataChannel(_) => None,
            })
            .collect()
    }

    /// Hands the runner's events to the readers, as a pass does.
    pub(crate) fn test_process_events(&mut self, now: Time) {
        self.process_events(now);
    }
}

/// Tries the slot's parked rewind, and answers it unless it still waits.
fn rewind_slot(runner: &mut Runner, slot: &mut ReaderSlot, now: Time) {
    let Some(offset) = slot.rewind else {
        return;
    };
    let result = match runner.rewind(slot.swarm, &mut slot.reader, offset, now) {
        Ok(Rewind::Pending) => return,
        Ok(Rewind::Done(at)) => Ok(at),
        Err(RewindError::Read(store::Error::Closed)) => Err(ReadError::Closed),
        Err(e) => Err(ReadError::Refused(e)),
    };
    slot.rewind = None;
    let _ = slot.rewind_reply.try_send(RewindReply { result });
}

/// One non-blocking read. `None`: nothing to read yet.
fn read_swarm(
    runner: &mut Runner,
    slot: &mut ReaderSlot,
    buf: &mut [u8],
    max: usize,
    now: Time,
) -> Option<Result<(u64, usize), ReadError>> {
    let n = max.min(buf.len());
    let res = match runner.swarm(slot.swarm) {
        Some(s) => s.read(&mut slot.reader, buf.get_mut(..n).unwrap_or_default()),
        None => return Some(Err(ReadError::Closed)),
    };
    Some(match res {
        // The read may resync the reader first, so its start is known only
        // after it.
        Ok(n) => Ok((slot.reader.position().wrapping_sub(n as u64), n)),
        Err(store::Error::WouldBlock) => return None,
        Err(store::Error::BufferUnderrun) => match runner.swarm_mut(slot.swarm, now) {
            Some(mut s) => match s.recover_reader(&mut slot.reader) {
                Ok(skipped) => Err(ReadError::Underrun { skipped }),
                Err(e) => Err(ReadError::Store(e.to_string())),
            },
            None => Err(ReadError::Closed),
        },
        Err(store::Error::StreamReset) => match runner.swarm(slot.swarm) {
            Some(s) => {
                slot.reader = s.reader();
                Err(ReadError::Reset)
            }
            None => Err(ReadError::Closed),
        },
        Err(store::Error::Closed) => Err(ReadError::Closed),
        Err(e) => Err(ReadError::Store(e.to_string())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_limit_is_a_known_upload_capacity_unless_it_is_the_default() {
        assert_eq!(upload_hint(None, None), None);
        assert_eq!(upload_hint(None, Some(1000)), Some(1000));
        assert_eq!(
            upload_hint(None, Some(strims_qos::DEFAULT_RATE_LIMIT)),
            None
        );
        assert_eq!(upload_hint(Some(500), Some(1000)), Some(500));
        assert_eq!(upload_hint(Some(500), None), Some(500));
    }

    /// The runner is told vnic's stamps of a frame and all its bytes, its
    /// header's too.
    #[test]
    fn a_frames_read_is_its_stamps_and_its_bytes_on_the_link() {
        let (started, read) = (Stamp::from_nanos(7), Stamp::from_nanos(1_200_007));
        let f = InboundFrame {
            peer: LinkKey::default(),
            host_id: ID::default(),
            port: 9,
            handler: (),
            body: &[0; 100],
            started,
            read,
        };
        let want = FrameRead {
            started: Some(started),
            read: Some(read),
            len: 104,
        };
        assert_eq!(frame_read(&f), want);
    }
}

/// The legacy controller's logs and vnic's path probes a snapshot takes
/// ([`NodeMetrics`]'s fields of the same names).
#[derive(Default)]
struct TakenLogs {
    forecasts: Vec<ForecastInfo>,
    forecasts_lost: u64,
    held: Vec<HeldInfo>,
    held_lost: u64,
    haves: Vec<HaveInfo>,
    haves_lost: u64,
    requests: Vec<RequestInfo>,
    requests_lost: u64,
    seed_decisions: Vec<LogInfo<strims_ppspp::SeedDecision>>,
    seed_sends: Vec<LogInfo<strims_ppspp::SeedSend>>,
    seed_log_lost: u64,
    path_probes: Vec<PathProbeInfo>,
}
