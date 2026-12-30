// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Node configuration.

use std::fmt;
use std::io;
use std::net::IpAddr;
use std::sync::Arc;

use strims_base::time::{Duration, Time};
use strims_ppspp::{SwarmControllerKind, UploadMeterKind};
use strims_proto::types::Key;
use strims_vnic::TcpOptions;
use strims_vnic::ws::WsOptions;
use strims_webrtc::EndpointConfig;

use crate::error::NodeError;

/// Everything a node needs to start.
#[derive(Clone, Debug)]
pub struct NodeConfig {
    /// The profile key: ed25519, with a 64-byte private key (seed then
    /// public key) and a 32-byte public key. TCP listeners route and
    /// encrypt by its public key, and the host certificate is signed with
    /// it.
    pub profile_key: Key,
    /// Seeds every rng in the node (vnic, vpn, the ppspp runner). Use
    /// OS entropy in production (`strims_node::random_seed`) and the
    /// simulation seed in tests.
    pub rng_seed: u64,
    /// Seeds vnic's rng, whose first draw is the host key. `None` derives it
    /// from `rng_seed`.
    pub host_key_seed: Option<[u8; 32]>,
    /// The host certificate's subject.
    pub label: String,
    /// TCP listen address (`host:port`; port 0 picks one).
    pub tcp_listen: Option<String>,
    /// WebSocket listen address. The link is served at `/<hex profile key>`.
    pub ws_listen: Option<String>,
    /// The address peers reach this node at, for the advertised TCP URI
    /// (and the WebSocket URI when `ws_public_hostname` is empty). Needed
    /// when listening on an unspecified address. Without it, such a
    /// listener advertises no URI.
    pub public_ip: Option<IpAddr>,
    /// The host in the advertised WebSocket URI; empty uses `public_ip`.
    pub ws_public_hostname: String,
    /// The port in the advertised WebSocket URI; 0 keeps the listen port.
    pub ws_public_port: u16,
    /// Allow dialing `ws://`.
    pub allow_insecure_ws: bool,
    /// The upload cap in bytes per second, applied to vnic's QoS
    /// (`strims_qos::Control::set_rate_limit`).
    ///
    /// Set it a little below the real uplink. QoS weights (vpn vs.
    /// transfer classes, and the ppspp runner's per-peer upload
    /// reciprocity) only shape traffic when QoS is the bottleneck; if the
    /// socket is, frames queue in the kernel and in the link buffers in
    /// arrival order. `None` keeps QoS's default (2^40 B/s, so
    /// effectively uncapped and unweighted). Change it at runtime with
    /// `Node::set_rate_limit`.
    pub rate_limit: Option<u64>,
    /// Pace vnic's egress at a rate from what its links' paths deliver,
    /// under `rate_limit` (`strims_vnic::pace`): for a node whose
    /// transports hide what they hold in flight, as a browser's data
    /// channels do.
    pub pace_egress: bool,
    /// The node's upload capacity in bytes per second, when it is known:
    /// ppspp's push admission and seed allocation take it over a
    /// measurement that reads more (see `Runner::set_upload_capacity`).
    /// `None` takes `rate_limit`, when one below QoS's default is set.
    pub upload_capacity: Option<u64>,
    /// Exchange PUSH_READs with the peers (`Runner::set_push_read`): the
    /// node tells its parents how it read the units they push it, and
    /// takes its children's reports. Off by default: it then sends none and
    /// drops what comes. On, its sends move others (`Runner::set_push_read`):
    /// a run that reads the reports is compared with one that has this alone
    /// on, not with one that has it off.
    pub push_read: bool,
    /// The meter of the node's upload capacity (`Runner::set_upload_meter`),
    /// which everything its push policy decides by one takes: `Main`, the busy
    /// time's, by default, or `Uplink`, which is experimental, the uplink meter
    /// while the node allocates the copies of its one hybrid swarm and the busy
    /// time's otherwise (`strims_ppspp::upload_meter`, "Which meter a node
    /// has"); where the driver doesn't read every link's unsent bytes
    /// (`NodeSetup::reads_unsent`), the busy time's too until a link's are read
    /// or a child reports. `Uplink` turns `push_read` on at every node, and has
    /// one of that role read what its transports hold unsent every 100 ms.
    /// `Carried`, which is experimental too, is the carried meter at every
    /// node whatever its role, which turns `push_read` on and reads what the
    /// transports hold unsent every 100 ms.
    pub upload_meter: UploadMeterKind,
    /// The ppspp swarm controller the node's runner holds
    /// (`Runner::with_controller`): one per node, deciding everything its
    /// swarms send. The flow one by default, and on every real node.
    pub swarm_controller: SwarmControllerKind,
    /// Scales ppspp's utilization targets, push admission's, shedding's and
    /// an adaptive seed's budget's, together (`Runner::set_utilization_margin`),
    /// for a simulation's study of how close to its capacity a swarm runs;
    /// 1 (the default, and every real node's) keeps them as they are.
    pub utilization_margin: f64,
    /// vnic's peer budget, which gates peer exchange. 0 is unlimited.
    /// Change it at runtime with `Node::set_max_peers`.
    pub max_peers: u32,
    /// Deadlines for TCP links, and keepalive and buffer sizes for the
    /// sockets under TCP and WebSocket links. The read timeout (25 s) must
    /// exceed vnic's keepalive interval
    /// ([`strims_vnic::DEFAULT_KEEPALIVE_INTERVAL`]), so a peer that sends
    /// keepalives is never silent for a whole read timeout. TCP keepalive
    /// (20 s) finds a dead peer on a link exempt from the read timeout.
    pub tcp: TcpOptions,
    /// Send-queue options for the TCP sockets under TCP and WebSocket
    /// links.
    pub tcp_socket: TcpSocketConfig,
    /// Deadlines and pings for WebSocket links. `ping_interval` (20 s) must
    /// be shorter than `read_timeout` (25 s): pongs renew an idle link's
    /// read deadline.
    pub ws: WsOptions,
    /// The WebRTC interface (off by default).
    pub webrtc: WebRtcConfig,
    pub vpn: strims_vpn::Config,
    /// Connect plus transport handshake (WebSocket upgrade) for dials, and
    /// the `TCPMuxInit` read on accepted connections.
    pub dial_timeout: Duration,
    pub buffers: BufferConfig,
    /// The RPC channel pair every peer gets (see [`crate::rpc`]).
    pub peer_rpc: PeerRpcConfig,
    /// Ports opened with `Node::open_vpn_port` (see [`crate::vpn_port`]).
    pub vpn_ports: VpnPortConfig,
    /// Node events waiting for the app; more are dropped and counted.
    pub event_queue: usize,
    /// Commands waiting for the node task.
    pub command_queue: usize,
    /// Transport inputs (reads, finished writes, new links) waiting for the
    /// node task. Link tasks wait when it is full.
    pub input_queue: usize,
    /// How long a query (`Node::metrics`, `Node::peers`) may wait for the
    /// node's next pass.
    ///
    /// Queries are answered right after a pass the node makes anyway, so
    /// sampling a node changes nothing it does: the same seed gives the
    /// same run with or without sampling. A wakeup made only to answer is
    /// not passive: an extra poll of the node task changes how the runtime
    /// orders the tasks after it, and under a backlogged upload cap that
    /// changes which frames go out when. A node whose next pass is further
    /// away than this (an idle node) is woken, and answers without running
    /// its timers or egress (counted in `DriverMetrics::query_wakes`). A
    /// node with peers passes at least every 100 ms (the ppspp tick). Zero
    /// wakes the node for every query.
    pub query_delay: Duration,
    /// Sent in `PeerInit`.
    pub node_platform: String,
    pub node_version: String,
    /// Captures the ppspp runner's frames and decisions; `None` (the
    /// default) captures nothing.
    pub ppspp_capture: Option<PpsppCapture>,
    /// Hands the ppspp frames the node reads and sends through an
    /// [`Adversary`](crate::adversary::Adversary), built at the node's
    /// start; `None` (the default, and every real node's) passes them as
    /// they are.
    pub adversary: Option<crate::adversary::AdversaryFactory>,
    /// How every link answers its peer's path probes
    /// (`strims_vnic::LinkConfig::echo_greed`), for adversarial
    /// simulations; the default (every real node's) answers them as the
    /// path measure needs.
    pub echo_greed: strims_vnic::EchoGreed,
    /// Reads the node's counters at every edge of bins `width` wide from
    /// `origin` (by the node's clock) and keeps them for the next
    /// `Node::metrics` (`NodeMetrics::bins`), for a simulation to see finer
    /// than it samples; `None` (the default, and every real node's) keeps
    /// none. They are read with getters only, before the first pass past
    /// an edge, so the node does the same with them or without.
    pub stats_bins: Option<StatsBins>,
    /// Keeps the ppspp legacy controller's forecast log
    /// (`Legacy::set_forecasts`) for the next `Node::metrics`
    /// (`NodeMetrics::forecasts`); off by default and on every real node.
    /// It changes no decision. The log is the legacy controller's alone: a
    /// runner that holds another keeps none, and the list stays empty.
    pub forecast_log: bool,
    /// Keeps the ppspp legacy controller's request log
    /// (`Legacy::set_request_log`: the HAVEs' chunks and the request
    /// round's requests, with the held log) for the next `Node::metrics`
    /// (`NodeMetrics::haves`, `NodeMetrics::requests`, `NodeMetrics::held`),
    /// and in each swarm the node seeds its seed log
    /// (`NodeMetrics::seed_decisions`, `NodeMetrics::seed_sends`), and its
    /// links' path probes (`strims_vnic::Host::set_probe_log`,
    /// `NodeMetrics::path_probes`); off by default and on every real node.
    /// It changes no decision. All but the path probes are the legacy
    /// controller's logs alone: a runner that holds another keeps none of
    /// them, and their lists stay empty.
    pub request_log: bool,
    /// Hands every change of a hybrid stream's open parent (the ppspp
    /// legacy controller's parent log, `Legacy::set_parent_log`) to the
    /// sink as it happens, and how many the log's caps left out: at the end
    /// of the node's pass that made it, before the pass forgets the peer it
    /// names; `None` (the default, and every real node's) keeps none. It
    /// changes no decision. The log is the legacy controller's alone: a
    /// runner that holds another hands the sink nothing.
    pub parent_log: Option<ParentSink>,
    /// Turns the ppspp runner's tap on (`Runner::set_tap` at
    /// `TapLevel::All`: its decisions, and its peers', swarms' and
    /// channels' comings and goings) and hands every event to the sink,
    /// its peer named by host (a parent check's runner-up and parent and a
    /// switch's replaced parent too: `DecisionInfo`), and how many the
    /// tap's buffers left out: at the end of the node's pass that made it,
    /// before the pass forgets the peer it names; `None` (the default, and
    /// every real node's) leaves the tap off. It changes no decision. A
    /// capture (`ppspp_capture`) takes the same tap, so a node given both
    /// doesn't start ([`NodeError::Config`]). The decisions are the legacy
    /// controller's: a runner that holds another hands the sink the
    /// comings and goings and whatever that controller's tap gives
    /// (`SwarmController::drain_tap`).
    pub decision_log: Option<DecisionSink>,
    /// Hands a last `Node::metrics` snapshot, taken at the node's last pass,
    /// to the sink when the node task goes: a node that stops, or one
    /// dropped with its runtime (a simulated crash), whose counters and
    /// logs since the last snapshot no later one can take; `None` (the
    /// default, and every real node's) takes none. It changes no decision.
    pub last_metrics: Option<MetricsSink>,
    /// Hands every timer of the node task's that fires, as it fires, to the
    /// sink ([`crate::TimerSource::NodeTask`]): when the loop armed it, its
    /// deadline, when the wake-up ran and the delay it was armed for, read
    /// by the driver's precise clock ([`crate::NodeIo::precise_now`]); a
    /// driver that has timers of its own hands them too (a browser's host
    /// pacer, [`crate::TimerSource::Pacer`]). `None` (the default, and every
    /// real node's) reads no clock for it. It changes no decision.
    pub timer_log: Option<TimerSink>,
    /// Hands what every link's I/O does, as it does it, to the sink
    /// ([`crate::LinkRecord`]): the node task's hand-offs to its writers
    /// and takes from its readers, the driver's writes and reads, and the
    /// transport's holds and readings under them, and every capture sample
    /// interval its links' transports and queues as a capture samples
    /// them. `None` (the default, and every real node's) records nothing.
    /// It changes no decision.
    pub link_log: Option<LinkSink>,
    /// Turns the runner's meter log on (`Runner::set_meter_log`) and hands
    /// its records ([`crate::MeterLogEntry`]) to the sink at the end of the
    /// node's pass that made them; `None` (the default, and every real
    /// node's) leaves it off. With it the node reads its links' transports
    /// and what they hold unsent, every 100 ms, whatever its meter. It
    /// changes no decision. A node that shuts down hands the sink its last
    /// records; one that is dropped without, as a crash drops it, leaves out
    /// those since its last pass, so its log is a prefix
    /// (`strims_ppspp::meter_log`, "Completeness").
    pub meter_log: Option<MeterSink>,
}

/// Where a node's meter log goes ([`NodeConfig::meter_log`]).
#[derive(Clone)]
pub struct MeterSink(pub Arc<dyn Fn(crate::event::MeterLogEntry) + Send + Sync>);

impl fmt::Debug for MeterSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MeterSink")
    }
}

/// Where a node's parent changes go ([`NodeConfig::parent_log`]), for a
/// simulation's tables.
#[derive(Clone)]
pub struct ParentSink(pub Arc<dyn Fn(crate::event::ParentLogEntry) + Send + Sync>);

impl fmt::Debug for ParentSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ParentSink")
    }
}

/// Where a node's tap events go ([`NodeConfig::decision_log`]), for a
/// simulation's analyses.
#[derive(Clone)]
pub struct DecisionSink(pub Arc<dyn Fn(crate::event::DecisionLogEntry) + Send + Sync>);

impl fmt::Debug for DecisionSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DecisionSink")
    }
}

/// Where a node's last snapshot goes ([`NodeConfig::last_metrics`]), for
/// a simulation's records.
#[derive(Clone)]
pub struct MetricsSink(pub Arc<dyn Fn(crate::NodeMetrics) + Send + Sync>);

impl fmt::Debug for MetricsSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MetricsSink")
    }
}

/// Where a node's timers go as they fire ([`NodeConfig::timer_log`]),
/// for a harness's or a simulation's tables. It is called from the node
/// task's pass, so it must not block, and it holds what it keeps in a
/// bound of its own.
#[derive(Clone)]
pub struct TimerSink(pub Arc<dyn Fn(crate::event::TimerRecord) + Send + Sync>);

impl fmt::Debug for TimerSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TimerSink")
    }
}

/// Where a node's link I/O goes as it happens ([`NodeConfig::link_log`]),
/// for a harness's or a simulation's tables. It is called from the node
/// task, the link tasks and the transports under them, so it must not
/// block; it stamps each record with the time it is called and holds what
/// it keeps in a bound of its own.
#[derive(Clone)]
pub struct LinkSink(pub Arc<dyn Fn(crate::event::LinkRecord) + Send + Sync>);

impl LinkSink {
    /// Hands `event` of link `link` over, as it happens.
    pub fn record(&self, link: u64, event: crate::event::LinkEvent) {
        (self.0)(crate::event::LinkRecord {
            link,
            at: None,
            event,
        });
    }

    /// Hands `event` of link `link` over, which happened `at` by the
    /// sink's clock.
    pub fn record_at(&self, link: u64, at: Time, event: crate::event::LinkEvent) {
        (self.0)(crate::event::LinkRecord {
            link,
            at: Some(at),
            event,
        });
    }
}

impl fmt::Debug for LinkSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LinkSink")
    }
}

/// The bins of [`NodeConfig::stats_bins`]: edges every `width` from
/// `origin`, by the node's clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatsBins {
    pub origin: Time,
    pub width: Duration,
}

/// Opens file `index` (from 0) of the capture of the node named `node`
/// (its host id). Files the driver deletes as it opens later ones bound
/// what a capture keeps.
pub type CaptureOpen =
    Arc<dyn Fn(&[u8], u64) -> io::Result<Box<dyn io::Write + Send>> + Send + Sync>;

/// A capture of the ppspp runner (`strims_ppspp_capture`) into files the
/// driver opens. A capture that fails to write stops, and the node goes on
/// without it.
#[derive(Clone)]
pub struct PpsppCapture {
    pub open: CaptureOpen,
    /// A file past this size is followed by the next; 0 keeps one file.
    pub max_file_bytes: u64,
    /// Capture the runner's decisions, not only its frames.
    pub tap: bool,
    /// A meter capture (`strims_ppspp_capture::Options::meter`): the runner's
    /// meter log, turned on as [`NodeConfig::meter_log`] turns it on, and the
    /// lifecycle, without frames, decisions or samples. Its file names no
    /// one. A node that shuts down writes its last records; one that is
    /// dropped without leaves a prefix, as the log's sink gets one.
    pub meter: bool,
}

impl fmt::Debug for PpsppCapture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PpsppCapture")
            .field("max_file_bytes", &self.max_file_bytes)
            .field("tap", &self.tap)
            .field("meter", &self.meter)
            .finish_non_exhaustive()
    }
}

/// The default `TCP_NOTSENT_LOWAT`: 16 KiB.
///
/// The kernel wakes a blocked writer once fewer than half the mark's bytes
/// wait to be sent, so about 8 KiB stay queued while the writer task
/// refills: 0.8 ms of data at 10 MB/s, much longer than a refill takes.
/// Above that, every byte the kernel holds unsent is a byte QoS can no
/// longer reorder; with this mark it holds at most about 32 KiB (the mark
/// plus one write), a few milliseconds at stream rates.
pub const DEFAULT_NOTSENT_LOWAT: u32 = 16 * 1024;

/// Kernel options for the TCP sockets under TCP and WebSocket links, set
/// on every dialed and accepted socket.
///
/// Data waiting in vnic's QoS is sent freshest first and by class weight;
/// data in the kernel's send buffer leaves in the order it was written.
/// These options keep the kernel's share small when a link is slower than
/// the node's upload. Socket options exist only on real sockets; simulated
/// ones and drivers without TCP ignore them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TcpSocketConfig {
    /// `TCP_NOTSENT_LOWAT`: the most bytes the kernel queues that it hasn't
    /// sent yet. Bytes in flight are bounded separately, by the congestion
    /// window. A link whose socket has the mark also cuts its writes to
    /// that size (at least 4 KiB) and keeps at most one MTU plus one write
    /// in vnic, so the bytes between QoS and the wire stay a few writes.
    /// `None` leaves the kernel's default (unbounded up to the send
    /// buffer). Set on Linux and Android; a no-op elsewhere.
    pub notsent_lowat: Option<u32>,
    /// `TCP_CONGESTION`, the kernel's congestion controller for the
    /// socket (for example `"bbr"`). Best effort: a controller the kernel
    /// lacks or doesn't allow is logged at debug level and the socket
    /// keeps the system default. Linux only; a no-op elsewhere.
    pub congestion: Option<String>,
}

impl Default for TcpSocketConfig {
    fn default() -> TcpSocketConfig {
        TcpSocketConfig {
            notsent_lowat: Some(DEFAULT_NOTSENT_LOWAT),
            congestion: None,
        }
    }
}

/// Per-link transport buffers. A link holds `read_buffers` buffers of
/// `read_buffer_size` bytes and `write_buffers` buffers of up to one link
/// MTU, allocated when the link is added and reused for its lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferConfig {
    pub read_buffers: usize,
    pub read_buffer_size: usize,
    pub write_buffers: usize,
}

impl Default for BufferConfig {
    fn default() -> BufferConfig {
        BufferConfig {
            read_buffers: 2,
            read_buffer_size: 64 * 1024,
            write_buffers: 2,
        }
    }
}

impl NodeConfig {
    /// A node with no listeners and the defaults.
    pub fn new(profile_key: Key, rng_seed: u64) -> NodeConfig {
        NodeConfig {
            profile_key,
            rng_seed,
            host_key_seed: None,
            label: String::new(),
            tcp_listen: None,
            ws_listen: None,
            public_ip: None,
            ws_public_hostname: String::new(),
            ws_public_port: 0,
            allow_insecure_ws: false,
            rate_limit: None,
            pace_egress: false,
            upload_capacity: None,
            push_read: false,
            upload_meter: UploadMeterKind::Main,
            swarm_controller: SwarmControllerKind::FLOW,
            utilization_margin: 1.0,
            max_peers: 0,
            tcp: TcpOptions::default(),
            tcp_socket: TcpSocketConfig::default(),
            ws: WsOptions::default(),
            webrtc: WebRtcConfig::default(),
            vpn: strims_vpn::Config::default(),
            dial_timeout: Duration::from_secs(20),
            buffers: BufferConfig::default(),
            peer_rpc: PeerRpcConfig::default(),
            vpn_ports: VpnPortConfig::default(),
            event_queue: 1024,
            command_queue: 256,
            input_queue: 256,
            query_delay: Duration::from_millis(200),
            stats_bins: None,
            forecast_log: false,
            request_log: false,
            parent_log: None,
            decision_log: None,
            last_metrics: None,
            timer_log: None,
            link_log: None,
            meter_log: None,
            node_platform: String::new(),
            node_version: "dev".to_owned(),
            ppspp_capture: None,
            adversary: None,
            echo_greed: strims_vnic::EchoGreed::default(),
        }
    }

    /// The profile's ed25519 public key, which TCP listeners route by and
    /// WebSocket listeners serve at.
    pub fn profile_public_key(&self) -> Result<[u8; 32], NodeError> {
        self.profile_key
            .public
            .as_slice()
            .try_into()
            .map_err(|_| NodeError::Config("the profile key must be ed25519".to_owned()))
    }
}

/// The WebRTC interface: data-channel links made by vpn peer exchange.
/// Natively they run on `strims-webrtc` (str0m) over UDP mux sockets; the
/// sockets and the STUN refresh (`listen`, `stun_refresh` and the `udp_*`
/// fields) are that driver's.
///
/// WebRTC links are never dialed: they come up when `Node::connect_peer`
/// (or a remote offer) trades session descriptions over the network, so a
/// node without listeners (a browser, a node behind NAT) can still link
/// directly to another node it reaches only through the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebRtcConfig {
    /// Offer a WebRTC candidate in peer exchanges. Off by default; the
    /// native driver needs at least one `listen` address to enable it.
    pub enabled: bool,
    /// One UDP mux socket per address (`ip:port`; port 0 picks one). Every
    /// connection gets a host candidate on each socket. str0m matches a
    /// datagram's destination against the host candidates, so bind
    /// concrete IPs: an unspecified address (`0.0.0.0`) needs
    /// `endpoint.host_ip` or [`NodeConfig::public_ip`] of the same family,
    /// which host candidates then advertise.
    pub listen: Vec<String>,
    /// The str0m endpoint: `ice_servers` (`None` is
    /// [`strims_webrtc::DEFAULT_ICE_SERVERS`], `Some(vec![])` none; only
    /// `stun:` URLs are used), `host_ip` (NAT 1:1 host candidates; `None`
    /// uses [`NodeConfig::public_ip`]), and the connect, ICE failure, send
    /// buffer and connection limits.
    pub endpoint: EndpointConfig,
    /// How often STUN server names are resolved again; zero is never. They
    /// are first resolved in the background at start, and a connection
    /// created before that answer gathers host candidates only. A failure is
    /// retried within seconds, and a change of the listen addresses resolves
    /// them at once.
    pub stun_refresh: Duration,
    /// Receive buffers per UDP socket, recycled between the socket task and
    /// the node task.
    pub udp_read_buffers: usize,
    /// The largest datagram read (larger ones are truncated by the OS).
    /// WebRTC datagrams fit a path MTU of about 1200 bytes.
    pub udp_read_buffer_size: usize,
    /// Datagrams queued per socket for sending; more are dropped and
    /// counted (`DriverMetrics::udp_send_dropped`), and SCTP retransmits.
    pub udp_send_queue: usize,
    /// The most bytes a WebRTC link keeps in its data channel's buffered
    /// amount. Under it the link's pacer (`rtc::pace::ChannelPacer`) holds
    /// the amount to the flight it estimates and 16 KiB, as
    /// `TCP_NOTSENT_LOWAT` holds a TCP link's unsent bytes; bytes held back
    /// wait in vnic's QoS, which serves fresh data and the class weights
    /// first, where the channel sends in FIFO order.
    ///
    /// The buffered amount counts bytes sent and not yet acknowledged as
    /// well as bytes not yet sent, so this also bounds a link's throughput
    /// to this much per round trip: the default, 256 KiB, allows 2.6 MB/s
    /// at a 100 ms round trip, above stream rates. The endpoint's own
    /// `send_buffer` (larger) is the hard limit behind it.
    pub max_buffered_amount: usize,
    /// The most bytes of frames a WebRTC link puts together in one data
    /// channel message. A channel hands its reader whole messages, so every
    /// frame of a message waits for its last byte: a 64 KiB message (the
    /// link MTU) holds its first frame 175 ms at 3 Mbit/s. A link's
    /// messages end where its frames do
    /// (`strims_vnic::Host::poll_link_message`), so no frame waits on the
    /// next message, and the default, 4.5 KiB, holds one ppspp frame of a
    /// 4 KiB chunk (about 4.2 KiB with its integrity and headers) and the
    /// control frames vnic puts ahead of it, so none waits on another's
    /// bytes either. A longer frame (a larger chunk's) goes whole in a
    /// message of its own.
    pub max_message: usize,
}

impl Default for WebRtcConfig {
    fn default() -> WebRtcConfig {
        WebRtcConfig {
            enabled: false,
            listen: Vec::new(),
            endpoint: EndpointConfig::default(),
            stun_refresh: Duration::from_secs(300),
            udp_read_buffers: 32,
            udp_read_buffer_size: 4096,
            udp_send_queue: 1024,
            max_buffered_amount: 256 * 1024,
            max_message: 4 * 1024 + 512,
        }
    }
}

impl WebRtcConfig {
    /// Enabled, on these UDP addresses, with no ICE servers (host
    /// candidates only: LANs, tests, simulations).
    pub fn local(listen: impl IntoIterator<Item = String>) -> WebRtcConfig {
        WebRtcConfig {
            enabled: true,
            listen: listen.into_iter().collect(),
            endpoint: EndpointConfig {
                ice_servers: Some(Vec::new()),
                ..EndpointConfig::default()
            },
            ..WebRtcConfig::default()
        }
    }
}

/// Peer RPC channels (see [`crate::rpc`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerRpcConfig {
    /// Open an RPC channel pair for every peer. Off, frames on the pair's
    /// ports are dropped by vnic.
    pub enabled: bool,
    /// Received bytes a channel holds that the app hasn't read, including
    /// before it takes the pair. A frame past this closes the pair. At
    /// least the largest Call plus a link MTU, so one Call can arrive while
    /// the app is busy.
    pub inbound_buffer: usize,
    /// Bytes a channel's writer may have queued in the node: the writer
    /// isn't ready while the node holds this much (plus at most one Call).
    pub outbound_buffer: usize,
}

impl Default for PeerRpcConfig {
    fn default() -> PeerRpcConfig {
        PeerRpcConfig {
            enabled: true,
            inbound_buffer: 1024 * 1024,
            outbound_buffer: 1024 * 1024,
        }
    }
}

/// vpn ports for the app's RPC (see [`crate::vpn_port`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VpnPortConfig {
    /// Received body bytes a port holds that the app hasn't read. Messages
    /// past this are dropped. At least the largest message, so one can
    /// arrive while the app is busy.
    pub inbound_buffer: usize,
    /// Bytes a port's writer may have queued in the node: the writer isn't
    /// ready while the node holds this much (plus at most one message).
    pub outbound_buffer: usize,
}

impl Default for VpnPortConfig {
    fn default() -> VpnPortConfig {
        VpnPortConfig {
            inbound_buffer: 1024 * 1024,
            outbound_buffer: 1024 * 1024,
        }
    }
}

/// Options for a network joined with `Node::add_network`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkOptions {
    /// Bind every vnic peer to the network on this port pair as it
    /// connects (and the peers already connected), so nodes that agree on
    /// a port join a network without calling `Node::bind_peer_network` per
    /// peer.
    pub auto_bind_port: Option<u16>,
}
