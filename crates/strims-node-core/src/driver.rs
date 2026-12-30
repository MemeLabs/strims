// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The node task and the interface its drivers implement.
//!
//! The node task ([`NodeTask`]) owns the composed state machines (`State`)
//! and runs the event loop. A driver owns sockets, timers and tasks, and
//! the loop reaches them only through [`NodeIo`]: the time, one timer,
//! yielding, and spawning the driver's tasks. [`start`] builds a node from
//! what the driver set up ([`NodeSetup`]); the driver then runs
//! [`NodeTask::run`] on its executor.
//!
//! ```text
//! loop {
//!     wait (biased): transport input | command | peer rpc write | timer at State::poll_timeout
//!     drain a bounded batch of ready inputs and commands
//!     State::handle_timeouts(now)
//!     State::pump(now)     // events, vpn.flush, vnic.poll_egress, link writes
//!     start queued dials
//! }
//! ```
//!
//! Transport tasks report to the node task with [`Input`]s over one
//! bounded channel ([`Inputs`]), and link tasks trade recycled buffers with
//! it ([`LinkChannels`]).
//!
//! **Queries** (`Node::metrics`, `Node::peers`) wait in a mailbox that the
//! loop drains after every pass, before it waits again, so they are
//! answered in a poll the node task makes anyway. Every poll of a task
//! shifts how a single-threaded executor orders the tasks after it, and
//! under a backlogged upload cap a different order is a different
//! schedule, so a poll made only to answer a query would let sampling
//! change the run. The loop publishes whether its next pass is due within
//! `NodeConfig::query_delay`. When it isn't (an idle node), the caller
//! sends `Command::Wake`, and the node answers without running timers,
//! egress or dials.
//!
//! **Order.** The loop's `select!` is `biased`, and it asks the driver to
//! spawn in a fixed order: [`NodeIo::start`] once, before the first wait;
//! a link's tasks when the link is attached ([`NodeIo::spawn_link`]); the
//! queued dials after each pass ([`NodeIo::dial`]). See
//! [Determinism](crate#determinism) for the rest of what keeps runs
//! reproducible.
//!
//! **The timer log.** With [`NodeConfig::timer_log`], the loop reads the
//! driver's precise clock ([`NodeIo::precise_now`]) when it arms its timer
//! for a new deadline and when the timer's arm of the wait wins, and hands
//! the sink each timer that fired. A pass that input woke fired no timer:
//! its deadline's lateness is never seen. Off, the loop reads no clock for
//! it.

use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering, fence};

use strims_base::time::{Duration, Stamp, Time};
use strims_vnic::{DialTarget, LinkConfig, LinkDescription, LinkInterface, PeerKey as LinkKey};
use tokio::sync::{mpsc, oneshot};

use crate::config::{BufferConfig, LinkSink, NodeConfig, TimerSink};
use crate::error::NodeError;
use crate::event::{LinkEvent, TimerRecord, TimerSource};
use crate::handle::{Node, NodeEvents, NodeInfo};
use crate::rpc::Outgoing;
use crate::rtc::{OldLinks, RtcConn, RtcFactory, RtcInput, UdpIo, WebRtcSocket};
use crate::state::{DialId, LinkIo, PublisherId, ReaderId, State, WriteOp};

/// Inputs and commands handled per wakeup before timers and egress run.
const BATCH: usize = 64;

/// The smallest write a link is cut to when its socket bounds the kernel's
/// unsent bytes.
const MIN_WRITE: usize = 4 * 1024;

/// A closure run on the node task's state.
pub(crate) type Call = Box<dyn FnOnce(&mut State, Time) + Send>;

/// Calls into the node task. Replies go back over oneshots (or, for reads
/// and writes, the handle's own reply channel, so the hot path doesn't
/// allocate).
pub(crate) enum Command {
    /// Runs on the state with the current time.
    Call(Call),
    /// Answer the queued queries now, without a pass (see the module docs).
    Wake,
    Read {
        reader: ReaderId,
        buf: Vec<u8>,
        max: usize,
    },
    Write {
        publisher: PublisherId,
        op: WriteOp,
        buf: Vec<u8>,
    },
    /// Move the reader back to the offset; answered on its rewind channel.
    Rewind {
        reader: ReaderId,
        offset: u64,
    },
    /// Give up the reader's waiting rewind (its future was dropped).
    CancelRewind(ReaderId),
    CloseReader(ReaderId),
    ClosePublisher(PublisherId),
    ListenWebRtc(ListenChange),
    Shutdown(oneshot::Sender<()>),
}

/// A change of the WebRTC interface's listen addresses
/// (`Node::set_webrtc_listen`).
pub(crate) struct ListenChange {
    pub(crate) listen: Vec<SocketAddr>,
    pub(crate) old: OldLinks,
    pub(crate) done: oneshot::Sender<Result<Vec<WebRtcSocket>, NodeError>>,
}

impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Command")
    }
}

/// Everything the node task hears from the driver's tasks. `T` is the
/// driver's transport ([`NodeIo::Transport`]).
pub enum Input<T> {
    /// `buf[..len]` was read from the link, at `read`.
    Read {
        link: LinkKey,
        buf: Vec<u8>,
        len: usize,
        /// The driver's stamp of the bytes' delivery; the last's, for a read
        /// of bytes delivered apart. A browser takes it as a message's
        /// callback runs, and a native node as it reads a WebSocket message,
        /// before the message's bytes wait for a buffer or for the node
        /// task. A native TCP link or UDP socket is read only into a free
        /// buffer (`BufferConfig::read_buffers`,
        /// `WebRtcConfig::udp_read_buffers`), and a WebSocket's next message
        /// only once this one's bytes have theirs: what comes while a busy
        /// node holds them all waits in the kernel, and is stamped late, when
        /// one is back. No read's is before its link's last.
        read: Stamp,
    },
    /// The writer task wrote `buf` and returns it.
    WriteDone {
        link: LinkKey,
        buf: Vec<u8>,
    },
    /// The transport failed or the peer closed it.
    LinkDown {
        link: LinkKey,
        error: String,
    },
    /// A transport is ready for vnic: a dial (`dial`) or an accepted
    /// connection finished its transport handshake (TCP mux init,
    /// WebSocket upgrade), or the data channel of WebRTC connection `rtc`
    /// opened.
    ///
    /// A data channel becomes a link of `config` (`LinkConfig::webrtc`)
    /// while its connection is live and has none; otherwise the transport
    /// is dropped.
    Connected {
        dial: Option<DialId>,
        transport: T,
        config: LinkConfig,
        leftover: Leftover,
        /// The socket's `TCP_NOTSENT_LOWAT`, when set: the link's writes
        /// are cut to it.
        notsent_lowat: Option<u32>,
        rtc: Option<RtcConn>,
        /// The data channel stands for an in-process one (a simulated
        /// native node's: `strims_node`'s model_rtc). The node task writes
        /// an in-process channel's pending messages in one go, link after
        /// link, out of a vnic buffer of two MTUs (`State::rtc_open`),
        /// where a channel the driver writes takes its two write buffers'
        /// messages a pass. One that stands for an in-process channel gets
        /// as many write buffers as fill an MTU, so a pass hands it an MTU
        /// of messages at once and its vnic and write buffers hold about
        /// the in-process link's two MTUs. `false` for every real
        /// transport.
        in_process: bool,
    },
    DialFailed {
        dial: DialId,
        error: String,
    },
    /// An accepted connection was dropped before vnic.
    AcceptFailed {
        error: String,
    },
    /// `buf[..len]` arrived from `from` on WebRTC UDP socket `socket`, read
    /// at `read` as [`Input::Read`]'s are
    /// ([`RtcEndpoint::handle_datagram`](crate::rtc::RtcEndpoint::handle_datagram)).
    Datagram {
        socket: usize,
        buf: Vec<u8>,
        len: usize,
        from: SocketAddr,
        read: Stamp,
    },
    /// [`NodeIo::bind_udp`]'s sockets, all of them or why not.
    UdpBound(Result<Vec<UdpIo>, NodeError>),
    /// The WebRTC interface's STUN servers, (re)resolved.
    StunServers(Vec<SocketAddr>),
    /// A signal about a WebRTC connection outside the node task.
    Signal(RtcInput),
}

/// What a transport's handshake read past its end: the first of its link's
/// bytes, and the stamp of the read that brought them ([`Input::Read`]'s).
/// The default is none.
#[derive(Debug, Default)]
pub struct Leftover {
    pub bytes: Vec<u8>,
    pub read: Stamp,
}

/// Where the driver's tasks send [`Input`]s. Bounded
/// (`NodeConfig::input_queue`): a task waits when the node is behind.
pub type Inputs<T> = mpsc::Sender<Input<T>>;

/// A link's channels to the node task, for its I/O tasks.
///
/// ```text
///   reader --Input::Read{buf}--> node --read_free--> reader
///   node --writes{buf}--> writer --Input::WriteDone{buf}--> node
/// ```
///
/// A link holds at most `BufferConfig::read_buffers` read buffers and
/// `BufferConfig::write_buffers` write buffers, so its memory is fixed.
#[derive(Debug)]
pub struct LinkChannels<T> {
    /// Empty read buffers. The reader fills one and sends it as
    /// [`Input::Read`].
    pub read_free: mpsc::Receiver<Vec<u8>>,
    /// Filled write buffers, each at most one link MTU. The writer writes
    /// each and returns it with [`Input::WriteDone`]; when the channel
    /// ends (the link went), it ends the transport.
    pub writes: mpsc::Receiver<Vec<u8>>,
    pub inputs: Inputs<T>,
    /// The node captures its ppspp traffic, logs its links or meters its
    /// uplink by them ([`NodeConfig::upload_meter`]): the driver returns a
    /// [`LinkProbe`] if it can read the transport.
    pub probe: bool,
    /// The node's link log ([`NodeConfig::link_log`]): the link's reader
    /// and writer, and the transport under them where it can tell, hand it
    /// what they do, as [`State`] does, under [`link_id`]. `None` keeps
    /// none.
    pub log: Option<LinkSink>,
}

/// Link `link`'s name in the link log ([`crate::LinkRecord::link`]).
pub fn link_id(link: LinkKey) -> u64 {
    use slotmap::Key;
    link.data().as_ffi()
}

/// A link's tasks' handle on the link log ([`LinkChannels::log`]), under
/// the link's name ([`link_id`]): what its writer, reader and transport
/// record. Off (no sink), it records nothing.
#[derive(Clone, Debug, Default)]
pub struct LinkTap(Option<(u64, LinkSink)>);

impl LinkTap {
    pub fn new(link: LinkKey, sink: Option<LinkSink>) -> LinkTap {
        LinkTap(sink.map(|s| (link_id(link), s)))
    }

    pub fn on(&self) -> bool {
        self.0.is_some()
    }

    pub fn record(&self, event: LinkEvent) {
        if let Some((link, sink)) = &self.0 {
            sink.record(*link, event);
        }
    }

    /// The sink and the link's name, for a transport that logs itself.
    pub fn parts(&self) -> Option<(u64, LinkSink)> {
        self.0.clone()
    }

    /// Runs the link writer's write `f`, of `bytes`, logging it as it
    /// begins and ends, and the first time `f` waits as a hold for `wait`,
    /// where the writer can't tell why its transport held it otherwise.
    /// Polls `f` as `f.await` does.
    pub async fn write<F: Future>(
        &self,
        bytes: usize,
        wait: Option<crate::event::WriteWait>,
        f: F,
    ) -> F::Output {
        if !self.on() {
            return f.await;
        }
        self.record(LinkEvent::Began(bytes));
        let mut f = pin!(f);
        let mut held = false;
        let out = std::future::poll_fn(|cx| {
            let r = f.as_mut().poll(cx);
            if r.is_pending()
                && !held
                && let Some(w) = wait
            {
                held = true;
                self.record(LinkEvent::Held(w));
            }
            r
        })
        .await;
        self.record(LinkEvent::Done);
        out
    }
}

/// What [`NodeIo::spawn_link`] started.
#[derive(Debug)]
pub struct LinkTasks {
    /// Aborts the reader. The node drops it first when the link goes; the
    /// writer ends when its channel does.
    pub reader: TaskGuard,
    /// Set when the reader honours [`IdleOk`].
    pub idle_ok: Option<IdleOk>,
    /// Reads the transport, when [`LinkChannels::probe`] asked and the
    /// driver can.
    pub probe: Option<Box<dyn LinkProbe>>,
}

/// Reads the state under a link, for a ppspp capture, the link log, the uplink
/// meter and the carried meter: the socket's or the channel's, or in a
/// simulation, its model's. The node samples it at passes it already makes; it
/// must not block.
pub trait LinkProbe: Send + fmt::Debug {
    /// The state now, if the transport can tell.
    fn sample(&mut self, now: Time) -> Option<strims_ppspp_capture::Sample>;

    /// What the transport holds that it hasn't sent, now, if it can tell: a
    /// socket's unsent bytes, or a data channel's buffered amount, which on
    /// a stack that counts its flight holds that too. By default what
    /// [`Self::sample`] says of it.
    fn unsent(&mut self, now: Time) -> Option<u64> {
        use strims_ppspp_capture::Sample as S;
        match self.sample(now)? {
            S::Tcp { unsent, .. } | S::SimConn { unsent, .. } => Some(unsent),
            S::WebRtc { buffered } | S::WebSocket { buffered } => Some(buffered),
            S::Queues { .. } | S::SimUplink { .. } | S::Path { .. } => None,
        }
    }
}

/// Aborts a task when dropped (or at [`TaskGuard::abort`]).
pub struct TaskGuard(Option<Box<dyn FnOnce() + Send>>);

impl TaskGuard {
    /// A guard that runs `abort` once, when it is dropped or aborted.
    pub fn new(abort: impl FnOnce() + Send + 'static) -> TaskGuard {
        TaskGuard(Some(Box::new(abort)))
    }

    /// Aborts the task now.
    pub fn abort(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

impl From<futures_util::future::AbortHandle> for TaskGuard {
    fn from(h: futures_util::future::AbortHandle) -> TaskGuard {
        TaskGuard::new(move || h.abort())
    }
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        self.abort();
    }
}

impl fmt::Debug for TaskGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TaskGuard")
            .field(&self.0.as_ref().map(|_| "armed"))
            .finish()
    }
}

// TODO: remove once protocol v3 makes keepalives mandatory.
/// Whether a link may stay silent past its read timeout, shared by the node
/// task (which sets it) and the link's reader (which reads it when a read
/// times out). Set for an established peer that hasn't sent a vnic
/// keepalive yet. A peer that sends keepalives writes at least every
/// keepalive interval (10 s), so for it the read timeout applies again.
#[derive(Clone, Debug, Default)]
pub struct IdleOk(Arc<AtomicBool>);

impl IdleOk {
    pub fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub fn set(&self, v: bool) {
        self.0.store(v, Ordering::Relaxed);
    }
}

/// The link interfaces a driver has. Natively `{ tcp: true, wss: true }`;
/// in a browser `{ tcp: false, wss: true }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interfaces {
    /// TCP links: dialing `tcp://`, and a TCP candidate in peer exchanges.
    /// Without it a `tcp://` dial is `NodeError::Unsupported`.
    pub tcp: bool,
    /// Dialing `wss://`.
    pub wss: bool,
}

/// What a driver set up before the node starts.
pub struct NodeSetup {
    pub interfaces: Interfaces,
    /// The listeners, as bound.
    pub tcp_addr: Option<SocketAddr>,
    pub ws_addr: Option<SocketAddr>,
    /// The URIs advertised to peer exchange and in [`NodeInfo`].
    pub tcp_uri: Option<String>,
    pub ws_uri: Option<String>,
    /// Builds the WebRTC endpoint when the interface is enabled.
    pub rtc: Option<RtcFactory>,
    /// The driver reads what the transport of every link it makes holds
    /// unsent ([`LinkProbe::unsent`], or the endpoint's
    /// [`buffered_amount`](crate::rtc::RtcEndpoint::buffered_amount)), which
    /// says which meter a seed's uplink has
    /// (`Runner::set_reads_unsent`). `false` where it reads none of a kind.
    pub reads_unsent: bool,
}

impl fmt::Debug for NodeSetup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeSetup")
            .field("interfaces", &self.interfaces)
            .field("tcp_addr", &self.tcp_addr)
            .field("ws_addr", &self.ws_addr)
            .field("tcp_uri", &self.tcp_uri)
            .field("ws_uri", &self.ws_uri)
            .field("rtc", &self.rtc.is_some())
            .field("reads_unsent", &self.reads_unsent)
            .finish()
    }
}

/// A driver: time, a timer, and the tasks that own its sockets.
///
/// Every method returns at once; the work runs in the driver's tasks,
/// which report back with [`Input`]s.
pub trait NodeIo: 'static {
    /// A connected transport, from [`Input::Connected`].
    type Transport;
    /// The node's one timer.
    type Sleep: Future<Output = ()>;

    /// The current time, at `Time::PRECISION`.
    fn now(&self) -> Time;

    /// The current time at the driver's finest precision, for the timer
    /// log ([`NodeConfig::timer_log`]), which alone reads it: nothing the
    /// node decides does. The one decision that needs less than a
    /// millisecond, an upload meter's, reads the stamps its frames came
    /// with ([`Input::Read`]). By default [`NodeIo::now`].
    fn precise_now(&self) -> Time {
        self.now()
    }

    /// A timer, not yet armed for any deadline the node cares about.
    fn new_sleep(&self) -> Self::Sleep;

    /// Re-arms the timer to fire at or after `t`.
    fn reset_sleep(&self, sleep: Pin<&mut Self::Sleep>, t: Time);

    /// Lets the driver's other tasks run, then resumes.
    fn yield_now(&self) -> impl Future<Output = ()>;

    /// Spawns the driver's own tasks (listeners, sockets, resolvers). Runs
    /// once, before the loop first waits.
    fn start(&mut self, inputs: &Inputs<Self::Transport>);

    /// Spawns a dial of `target`, which reports [`Input::Connected`] with
    /// `dial: Some(dial)` or [`Input::DialFailed`].
    fn dial(&mut self, dial: DialId, target: DialTarget, inputs: &Inputs<Self::Transport>);

    /// Spawns a task that binds a UDP socket on each of `addrs` for the
    /// WebRTC endpoint and reports [`Input::UdpBound`] before any datagram
    /// of theirs. It binds all or none. The node asks for one such task at a
    /// time, and only for addresses its endpoint wants
    /// ([`RtcEndpoint::begin_listen`](crate::rtc::RtcEndpoint::begin_listen)).
    fn bind_udp(
        &mut self,
        addrs: Vec<SocketAddr>,
        inputs: &Inputs<Self::Transport>,
    ) -> Result<(), NodeError> {
        let _ = (addrs, inputs);
        Err(NodeError::Unsupported("udp sockets"))
    }

    /// Resolves the WebRTC endpoint's STUN servers again now
    /// ([`Input::StunServers`]): the listen addresses changed, and maybe the
    /// network with them. The default resolves none.
    fn refresh_stun(&mut self) {}

    /// Spawns the link's reader, then its writer.
    fn spawn_link(
        &mut self,
        link: LinkKey,
        transport: Self::Transport,
        channels: LinkChannels<Self::Transport>,
    ) -> LinkTasks;

    /// Aborts the tasks [`NodeIo::start`] spawned. Runs once, before the
    /// node closes its links.
    fn stop(&mut self);

    /// The node thread's time for one link-setup message a pass handles
    /// ([`SetupStep`]): a model's, where the driver runs one. The pass
    /// spends each message's before it handles it ([`NodeIo::busy`]), so
    /// its clock runs on through its messages and its writes go after the
    /// last; a pass that spent any handles only the inputs that came before
    /// it began, and those that arrive meanwhile wait for the next, as on a
    /// node whose one thread runs the link tasks and the node task in turn.
    /// Peer RPC writes and commands that arrive meanwhile are not held back:
    /// the same pass drains them, as it always does after its inputs. The
    /// default: none, and nothing waits.
    fn setup_cost(&self, step: SetupStep) -> Duration {
        let _ = step;
        Duration::ZERO
    }

    /// Resumes `d` later: a link-setup message's time at work
    /// ([`NodeIo::setup_cost`]).
    /// Asked only for a positive `d`. The default resumes at once.
    fn busy(&self, d: Duration) -> impl Future<Output = ()> {
        let _ = d;
        std::future::ready(())
    }
}

/// A link-setup message a pass handled ([`NodeIo::setup_cost`]), on a byte
/// stream link (TCP or WebSocket, not a data channel): its connection's
/// hand-over (a dialed link's connect, an accepted one's first bytes with
/// it), or a read before its peer is up (the AES link and `PeerInit`
/// handshakes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupStep {
    /// The connection came: `dialed` this node dialed it.
    Connect { dialed: bool },
    /// A read on the link before its peer is up.
    Read { dialed: bool },
}

/// The node task: run it with [`NodeTask::run`] on the driver's executor.
pub struct NodeTask<I: NodeIo> {
    state: State,
    io: I,
    buffers: BufferConfig,
    input_tx: Inputs<I::Transport>,
    input_rx: mpsc::Receiver<Input<I::Transport>>,
    cmd_rx: mpsc::Receiver<Command>,
    /// Calls from peer RPC writers and messages from vpn port writers.
    /// Unbounded, but each writer's credit bounds what it has queued (see
    /// [`crate::rpc`]), and each port closes once.
    rpc_rx: mpsc::UnboundedReceiver<Outgoing>,
    /// Read-only calls, answered after passes (see the module docs).
    query_rx: mpsc::Receiver<Call>,
    /// Whether the next pass is due within `query_delay`.
    answers_soon: Arc<AtomicBool>,
    query_delay: Duration,
    shutdown: Option<oneshot::Sender<()>>,
    /// The change of listen addresses that waits for its sockets.
    listen_change: Option<ListenChange>,
    /// When the node's last pass ran: the time of the snapshot its drop
    /// hands over ([`NodeConfig::last_metrics`]).
    passed: Time,
    timer_log: Option<TimerSink>,
}

/// A node task that goes (it stopped, or a simulated crash dropped it
/// with its runtime) hands its last snapshot to the sink
/// ([`NodeConfig::last_metrics`]): nothing can ask it for one after.
impl<I: NodeIo> Drop for NodeTask<I> {
    fn drop(&mut self) {
        if let Some(sink) = self.state.last_metrics.take() {
            (sink.0)(self.state.metrics(self.passed));
        }
    }
}

impl<I: NodeIo> fmt::Debug for NodeTask<I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeTask")
            .field("host_id", &self.state.vnic.id())
            .finish_non_exhaustive()
    }
}

/// Builds a node's state machines on a driver. Returns the API handle, its
/// event stream, and the node task for the driver to run.
pub fn start<I: NodeIo>(
    config: &NodeConfig,
    setup: NodeSetup,
    io: I,
) -> Result<(Node, NodeEvents, NodeTask<I>), NodeError> {
    config.profile_public_key()?;
    let describe = |iface: LinkInterface, uri: &Option<String>| {
        uri.as_ref().map(|u| LinkDescription {
            interface: iface.name().to_owned(),
            description: u.clone(),
        })
    };
    let (events_tx, events) = mpsc::channel(config.event_queue.max(1));
    let (rpc_tx, rpc_rx) = mpsc::unbounded_channel();
    let state = State::new(
        config,
        describe(LinkInterface::Tcp, &setup.tcp_uri),
        describe(LinkInterface::Ws, &setup.ws_uri),
        setup.interfaces,
        setup.rtc,
        setup.reads_unsent,
        io.now(),
        events_tx,
        rpc_tx,
    )?;
    let info = Arc::new(NodeInfo {
        host_id: state.vnic.id(),
        profile_key: config.profile_key.public.clone(),
        tcp_addr: setup.tcp_addr,
        ws_addr: setup.ws_addr,
        tcp_uri: setup.tcp_uri,
        ws_uri: setup.ws_uri,
    });
    let (commands, cmd_rx) = mpsc::channel(config.command_queue.max(1));
    let (queries, query_rx) = mpsc::channel(config.command_queue.max(1));
    let answers_soon = Arc::new(AtomicBool::new(false));
    let (input_tx, input_rx) = mpsc::channel(config.input_queue.max(1));
    let node = Node::new(
        commands,
        queries,
        answers_soon.clone(),
        info,
        setup.interfaces,
    );
    let passed = io.now();
    let task = NodeTask {
        state,
        io,
        buffers: config.buffers,
        input_tx,
        input_rx,
        cmd_rx,
        rpc_rx,
        query_rx,
        answers_soon,
        query_delay: config.query_delay,
        shutdown: None,
        listen_change: None,
        passed,
        timer_log: config.timer_log.clone(),
    };
    Ok((node, NodeEvents::new(events), task))
}

impl<I: NodeIo> NodeTask<I> {
    /// The event loop. Ends on `Node::shutdown` or when every handle is
    /// dropped.
    pub async fn run(mut self) {
        self.io.start(&self.input_tx);
        let mut sleep = pin!(self.io.new_sleep());
        // The deadline the timer is armed for. A wakeup that moves no
        // deadline (a query) leaves the timer untouched.
        let mut armed: Option<Time> = None;
        // With the timer log, when the timer was armed for `armed` (the
        // driver's precise clock) and the delay that was, by the node's.
        let mut armed_at: Option<(Time, Duration)> = None;
        let mut again = false;
        let mut last = self.io.now();
        loop {
            // Once the pass spends link-setup time, the inputs it has left
            // to handle ([`NodeTask::setup_time`]).
            let mut backlog = None;
            // A deadline at or before the last pass would spin; the state
            // machines handled everything due at `last`.
            let deadline = self
                .state
                .poll_timeout()
                .map(|t| t.max(last + Duration::MILLISECOND));
            self.answer_queries(again, deadline);
            if again {
                // The pump stopped with work left: let the link tasks run,
                // then continue without waiting.
                self.io.yield_now().await;
                self.state.sample_bins(self.io.now());
            } else {
                if let Some(t) = deadline
                    && armed != Some(t)
                {
                    self.io.reset_sleep(sleep.as_mut(), t);
                    armed = Some(t);
                    if self.timer_log.is_some() {
                        armed_at = Some((self.io.precise_now(), t - self.io.now()));
                    }
                }
                // Each arm reads the stats bins before it changes anything
                // (`NodeConfig::stats_bins`).
                tokio::select! {
                    biased;
                    Some(input) = self.input_rx.recv() => {
                        self.state.sample_bins(self.io.now());
                        if let Some(cost) = self.setup_time(&input, &mut backlog) {
                            self.io.busy(cost).await;
                        }
                        self.handle_input(input);
                    }
                    cmd = self.cmd_rx.recv() => match cmd {
                        // No pass, and `last` stays, so the wait resumes
                        // with the same deadline. A timer that came due
                        // meanwhile fires on the next select.
                        Some(c @ Command::Wake) => {
                            self.state.sample_bins(self.io.now());
                            self.handle_command(c);
                            continue;
                        }
                        Some(c) => {
                            self.state.sample_bins(self.io.now());
                            if self.handle_command(c) {
                                break;
                            }
                        }
                        None => break,
                    },
                    Some(o) = self.rpc_rx.recv() => {
                        self.state.sample_bins(self.io.now());
                        self.state.outgoing(o);
                    }
                    () = &mut sleep, if deadline.is_some() => {
                        self.log_timer(deadline, armed_at);
                        self.state.sample_bins(self.io.now());
                    }
                }
            }
            for _ in 0..BATCH {
                if backlog == Some(0) {
                    break;
                }
                match self.input_rx.try_recv() {
                    Ok(input) => {
                        if let Some(n) = &mut backlog {
                            *n = n.saturating_sub(1);
                        }
                        if let Some(cost) = self.setup_time(&input, &mut backlog) {
                            self.io.busy(cost).await;
                        }
                        self.handle_input(input);
                    }
                    Err(_) => break,
                }
            }
            for _ in 0..BATCH {
                match self.rpc_rx.try_recv() {
                    Ok(o) => self.state.outgoing(o),
                    Err(_) => break,
                }
            }
            let mut stop = false;
            for _ in 0..BATCH {
                match self.cmd_rx.try_recv() {
                    Ok(c) => {
                        if self.handle_command(c) {
                            stop = true;
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            if stop {
                break;
            }
            let now = self.io.now();
            self.state.handle_timeouts(now);
            again = self.state.pump(now);
            self.start_dials();
            self.state.metrics.loop_iterations += 1;
            last = now;
            self.passed = now;
        }
        self.stop();
    }

    fn stop(&mut self) {
        self.io.stop();
        let now = self.io.now();
        // Closing drops every link's I/O: writers shut their transports
        // down.
        self.state.close(now);
        if let Some(done) = self.shutdown.take() {
            let _ = done.send(());
        }
    }

    /// Hands the timer that fired for `deadline`, armed at `armed_at`, to
    /// the timer log, if the node keeps one.
    fn log_timer(&self, deadline: Option<Time>, armed_at: Option<(Time, Duration)>) {
        let (Some(log), Some(deadline), Some((armed, requested))) =
            (&self.timer_log, deadline, armed_at)
        else {
            return;
        };
        (log.0)(TimerRecord {
            source: TimerSource::NodeTask,
            armed,
            deadline,
            fired: self.io.precise_now(),
            requested,
            repoll: None,
        });
    }

    fn start_dials(&mut self) {
        while let Some((id, target)) = self.state.next_dial() {
            self.io.dial(id, target, &self.input_tx);
        }
    }

    /// Publishes whether the next pass is due within `query_delay`, then
    /// answers the queued queries. In that order: a caller queues first and
    /// reads the flag second, so a query this drain misses sees the new
    /// flag and wakes the node if it must.
    fn answer_queries(&mut self, again: bool, deadline: Option<Time>) {
        let now = self.io.now();
        let soon = again || deadline.is_some_and(|t| t <= now + self.query_delay);
        self.answers_soon.store(soon, Ordering::SeqCst);
        fence(Ordering::SeqCst);
        for _ in 0..BATCH {
            let Ok(f) = self.query_rx.try_recv() else {
                break;
            };
            self.state.metrics.queries += 1;
            f(&mut self.state, now);
        }
    }

    /// Returns true to stop the loop.
    fn handle_command(&mut self, c: Command) -> bool {
        if !matches!(c, Command::Wake) {
            self.state.metrics.commands += 1;
        }
        let now = self.io.now();
        match c {
            // `answer_queries` answers them at the top of the loop.
            Command::Wake => self.state.metrics.query_wakes += 1,
            Command::Call(f) => f(&mut self.state, now),
            Command::Read { reader, buf, max } => self.state.read(reader, buf, max, now),
            Command::Write { publisher, op, buf } => self.state.write(publisher, op, buf, now),
            Command::Rewind { reader, offset } => self.state.rewind(reader, offset, now),
            Command::CancelRewind(r) => self.state.cancel_rewind(r, now),
            Command::CloseReader(r) => self.state.close_reader(r, now),
            Command::ClosePublisher(p) => self.state.close_publisher(p),
            Command::ListenWebRtc(change) => self.begin_listen(change, now),
            Command::Shutdown(done) => {
                self.shutdown = Some(done);
                return true;
            }
        }
        false
    }

    /// Starts `change`: it ends at once if its addresses all have sockets,
    /// else when the driver has bound the others.
    fn begin_listen(&mut self, change: ListenChange, now: Time) {
        if self.listen_change.is_some() {
            let _ = change
                .done
                .send(Err(NodeError::Busy("changing the webrtc listen addresses")));
            return;
        }
        let missing = match self.state.begin_webrtc_listen(&change.listen) {
            Ok(m) => m,
            Err(e) => {
                let _ = change.done.send(Err(e));
                return;
            }
        };
        self.listen_change = Some(change);
        if missing.is_empty() {
            self.end_listen(Ok(Vec::new()), now);
        } else if let Err(e) = self.io.bind_udp(missing, &self.input_tx) {
            self.end_listen(Err(e), now);
        }
    }

    fn end_listen(&mut self, bound: Result<Vec<UdpIo>, NodeError>, now: Time) {
        let Some(c) = self.listen_change.take() else {
            return;
        };
        let result = match bound {
            Ok(bound) => {
                self.io.refresh_stun();
                Ok(self.state.webrtc_listen(now, &c.listen, bound, c.old))
            }
            Err(e) => {
                self.state.cancel_webrtc_listen(now);
                Err(e)
            }
        };
        let _ = c.done.send(result);
    }

    /// The node thread's time for input `input`, if it is a link-setup
    /// message that takes any ([`NodeIo::setup_cost`]), which the pass
    /// spends before handling it. The pass's first such input sets
    /// `backlog` to the inputs queued behind it, which came before the pass
    /// began: the pass handles no more inputs, though it drains the RPC
    /// writes and commands that came meanwhile. An input of no time leaves it, so a
    /// driver that models none passes as if it had no such step.
    fn setup_time(
        &self,
        input: &Input<I::Transport>,
        backlog: &mut Option<usize>,
    ) -> Option<Duration> {
        let step = match input {
            Input::Read { link, .. } => SetupStep::Read {
                dialed: self.state.link_in_setup(*link)?,
            },
            Input::Connected {
                dial,
                rtc: None,
                in_process: false,
                ..
            } => SetupStep::Connect {
                dialed: dial.is_some(),
            },
            _ => return None,
        };
        let cost = self.io.setup_cost(step);
        (cost > Duration::ZERO).then(|| {
            backlog.get_or_insert_with(|| self.input_rx.len());
            cost
        })
    }

    fn handle_input(&mut self, input: Input<I::Transport>) {
        let now = self.io.now();
        match input {
            Input::Read {
                link,
                mut buf,
                len,
                read,
            } => {
                if let Some(log) = &self.state.link_sink {
                    log.record(link_id(link), LinkEvent::Taken(len));
                }
                if let Some(data) = buf.get_mut(..len) {
                    self.state.handle_read(link, now, read, data);
                }
                self.state.return_read_buf(link, buf);
            }
            Input::WriteDone { link, buf } => self.state.return_write_buf(link, buf, now),
            Input::LinkDown { link, error } => self.state.link_down(link, error, now),
            Input::Connected {
                dial,
                transport,
                config,
                leftover,
                notsent_lowat,
                rtc,
                in_process,
            } => {
                self.attach(
                    dial,
                    rtc,
                    transport,
                    config,
                    notsent_lowat,
                    in_process,
                    leftover,
                    now,
                );
            }
            Input::DialFailed { dial, error } => self.state.dial_failed(dial, error, now),
            Input::AcceptFailed { error } => {
                tracing::debug!(%error, "accept");
                self.state.metrics.accept_errors += 1;
            }
            Input::Datagram {
                socket,
                buf,
                len,
                from,
                read,
            } => {
                if let Some(data) = buf.get(..len) {
                    self.state.handle_datagram(socket, from, data, now, read);
                }
                self.state.return_udp_buf(socket, buf);
            }
            Input::UdpBound(bound) => self.end_listen(bound, now),
            Input::StunServers(addrs) => self.state.set_stun_servers(addrs),
            Input::Signal(s) => self.state.handle_rtc_signal(s, now),
        }
    }

    /// Adds a connected transport to vnic and starts its I/O tasks.
    ///
    /// Bytes in the link's write buffers and in vnic's link buffer are past
    /// QoS. A socket with a bound on its unsent bytes therefore gets writes
    /// of that size, and vnic keeps at most one MTU plus one write for it.
    /// A channel `in_process` (see [`Input::Connected`]) gets as many write
    /// buffers as fill an MTU.
    #[allow(clippy::too_many_arguments)]
    fn attach(
        &mut self,
        dial: Option<DialId>,
        rtc: Option<RtcConn>,
        transport: I::Transport,
        mut config: LinkConfig,
        notsent_lowat: Option<u32>,
        in_process: bool,
        mut leftover: Leftover,
        now: Time,
    ) {
        if let Some(conn) = rtc
            && !self.state.rtc_accepts_stream(conn)
        {
            tracing::debug!(?conn, "a data channel without a connection to carry");
            return;
        }
        let kind = config.kind;
        let mut max_write = notsent_lowat.map_or(config.mtu, |l| {
            usize::try_from(l)
                .unwrap_or(usize::MAX)
                .clamp(MIN_WRITE.min(config.mtu), config.mtu)
        });
        // A data channel's writes are its messages.
        if rtc.is_some()
            && let Some(m) = self.state.rtc_max_message()
        {
            max_write = max_write.min(m);
        }
        if max_write < config.mtu {
            config.send_buffer = config.mtu.saturating_add(max_write);
        }
        let write_buffers = if in_process && rtc.is_some() {
            self.buffers
                .write_buffers
                .max(config.mtu / max_write.max(1))
        } else {
            self.buffers.write_buffers
        };
        config.echo_greed = self.state.echo_greed;
        let link = match self.state.vnic.add_link(now, config) {
            Ok(l) => l,
            Err(e) => {
                if let Some(d) = dial {
                    self.state.dial_failed(d, e.to_string(), now);
                }
                if let Some(conn) = rtc {
                    self.state.rtc_link_failed(conn, e.to_string(), now);
                }
                return;
            }
        };
        if let Some(log) = &self.state.link_sink {
            log.record(link_id(link), LinkEvent::Opened(kind));
        }
        let io = self.spawn_link_io(link, transport, max_write, write_buffers, rtc.is_some());
        self.state.insert_link(link, kind, io, dial, rtc);
        let bytes = &mut leftover.bytes;
        if !bytes.is_empty() {
            if let Some(log) = &self.state.link_sink {
                log.record(link_id(link), LinkEvent::Read(bytes.len()));
                log.record(link_id(link), LinkEvent::Taken(bytes.len()));
            }
            self.state.handle_read(link, now, leftover.read, bytes);
        }
    }

    /// Sets up the link's buffers, `write_buffers` of `max_write` bytes for
    /// its writes, and has the driver spawn its reader, then its writer.
    fn spawn_link_io(
        &mut self,
        link: LinkKey,
        transport: I::Transport,
        max_write: usize,
        write_buffers: usize,
        messages: bool,
    ) -> LinkIo {
        let b = self.buffers;
        let (nr, nw) = (b.read_buffers.max(1), write_buffers.max(1));
        let (write_tx, write_rx) = mpsc::channel(nw);
        let (read_free_tx, read_free_rx) = mpsc::channel(nr);
        for _ in 0..nr {
            let _ = read_free_tx.try_send(vec![0; b.read_buffer_size.max(1)]);
        }
        let free_write = (0..nw).map(|_| Vec::with_capacity(max_write)).collect();
        let tasks = self.io.spawn_link(
            link,
            transport,
            LinkChannels {
                read_free: read_free_rx,
                writes: write_rx,
                inputs: self.input_tx.clone(),
                probe: self.state.probes_links(),
                log: self.state.link_sink.clone(),
            },
        );
        LinkIo {
            write_tx,
            free_write,
            write_buffers: nw,
            max_write,
            messages,
            read_free_tx,
            reader: tasks.reader,
            idle_ok: tasks.idle_ok,
            probe: tasks.probe,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )]

    use std::collections::VecDeque;
    use std::task::Poll;

    use slotmap::KeyData;
    use strims_crypto::key_from_seed;
    use strims_vnic::webrtc::{RemoteDescriptionAction, SdpType, SessionDescription};
    use strims_vnic::{CandidateError, LinkCandidate, LinkKind};
    use strims_vpn::ExchangeId;

    use super::*;
    use crate::error::ReadError;
    use crate::event::{DriverMetrics, NodeEvent, PeerInfo};
    use crate::exchange::CandidateState;
    use crate::rtc::{RtcCloseReason, RtcEndpoint, RtcEvent};

    fn epoch() -> Time {
        Time::from_unix_millis(1_700_000_000_000)
    }

    /// A driver whose links are channels the test pumps by hand.
    #[derive(Default)]
    struct FakeIo {
        links: Vec<(LinkKey, LinkChannels<()>)>,
        /// Each link-setup message's time ([`NodeIo::setup_cost`]).
        setup: Duration,
        /// What the node asked of it, in turn: `busy` and `link` (a link's
        /// tasks spawned).
        log: std::rc::Rc<std::cell::RefCell<Vec<&'static str>>>,
        /// An input its first `busy` sends, as one arriving mid-pass.
        mid_pass: std::cell::Cell<Option<Input<()>>>,
        inputs: Option<Inputs<()>>,
        /// How often its probes were asked what their links hold unsent, and
        /// that they can't tell (else 1000 bytes).
        asked: Arc<std::sync::atomic::AtomicU64>,
        /// Where each of those times goes.
        asked_at: Option<std::sync::mpsc::Sender<Time>>,
        mute: bool,
    }

    #[derive(Debug)]
    struct FakeProbe {
        asked: Arc<std::sync::atomic::AtomicU64>,
        asked_at: Option<std::sync::mpsc::Sender<Time>>,
        mute: bool,
    }

    impl LinkProbe for FakeProbe {
        fn sample(&mut self, now: Time) -> Option<strims_ppspp_capture::Sample> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if let Some(tx) = &self.asked_at {
                tx.send(now).unwrap();
            }
            let sample = strims_ppspp_capture::Sample::WebRtc { buffered: 1_000 };
            (!self.mute).then_some(sample)
        }
    }

    impl NodeIo for FakeIo {
        type Transport = ();
        type Sleep = std::future::Pending<()>;

        fn now(&self) -> Time {
            epoch()
        }

        fn new_sleep(&self) -> Self::Sleep {
            std::future::pending()
        }

        fn reset_sleep(&self, _: Pin<&mut Self::Sleep>, _: Time) {}

        fn yield_now(&self) -> impl Future<Output = ()> {
            std::future::ready(())
        }

        fn start(&mut self, inputs: &Inputs<()>) {
            self.inputs = Some(inputs.clone());
        }

        fn dial(&mut self, _: DialId, _: DialTarget, _: &Inputs<()>) {}

        fn spawn_link(&mut self, link: LinkKey, (): (), channels: LinkChannels<()>) -> LinkTasks {
            self.log.borrow_mut().push("link");
            let probe = channels.probe.then(|| FakeProbe {
                asked: self.asked.clone(),
                asked_at: self.asked_at.clone(),
                mute: self.mute,
            });
            self.links.push((link, channels));
            LinkTasks {
                reader: TaskGuard::new(|| {}),
                idle_ok: None,
                probe: probe.map(|p| Box::new(p) as Box<dyn LinkProbe>),
            }
        }

        fn stop(&mut self) {}

        fn setup_cost(&self, _: SetupStep) -> Duration {
            self.setup
        }

        fn busy(&self, _: Duration) -> impl Future<Output = ()> {
            self.log.borrow_mut().push("busy");
            if let (Some(input), Some(tx)) = (self.mid_pass.take(), &self.inputs) {
                tx.try_send(input).unwrap();
            }
            std::future::ready(())
        }
    }

    /// An accepted byte stream's connection: a link-setup message.
    fn accepted() -> Input<()> {
        Input::Connected {
            dial: None,
            transport: (),
            config: LinkConfig::tcp_accept(),
            leftover: Leftover::default(),
            notsent_lowat: None,
            rtc: None,
            in_process: false,
        }
    }

    /// What an accepted connection's handshake read of its link's bytes is
    /// read at that read's stamp.
    #[test]
    fn a_leftover_is_read_at_its_own_stamp() {
        let read = Stamp::from_nanos(1_200_007);
        let mut a = browser(1);
        a.task.handle_input(Input::Connected {
            dial: None,
            transport: (),
            config: LinkConfig::tcp_accept(),
            leftover: Leftover {
                bytes: vec![0; 8],
                read,
            },
            notsent_lowat: None,
            rtc: None,
            in_process: false,
        });
        assert_eq!(a.task.state.reads, [read]);
    }

    /// Runs a node's loop on `io` over `n` accepted connections queued
    /// before it starts, until it waits: what it asked of the driver, and
    /// its passes.
    fn run_over(io: FakeIo, n: usize) -> (Vec<&'static str>, u64) {
        let log = io.log.clone();
        let passes = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut config = NodeConfig::new(key_from_seed(&[1; 32]), 1);
        let sink = passes.clone();
        config.last_metrics = Some(crate::config::MetricsSink(Arc::new(move |m| {
            sink.store(m.driver.loop_iterations, Ordering::SeqCst);
        })));
        let setup = NodeSetup {
            interfaces: Interfaces {
                tcp: true,
                wss: false,
            },
            tcp_addr: None,
            ws_addr: None,
            tcp_uri: None,
            ws_uri: None,
            rtc: None,
            reads_unsent: false,
        };
        let (_node, _events, task) = start(&config, setup, io).unwrap();
        for _ in 0..n {
            task.input_tx.try_send(accepted()).unwrap();
        }
        let mut run = Box::pin(task.run());
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(run.as_mut().poll(&mut cx).is_pending());
        drop(run);
        let log = log.borrow().clone();
        (log, passes.load(Ordering::SeqCst))
    }

    /// A pass spends each link-setup message's time before it handles the
    /// message, and handles no input that came meanwhile: that waits for
    /// the next pass.
    #[test]
    fn a_pass_spends_each_setup_message_s_time_before_handling_it() {
        let io = FakeIo {
            setup: Duration::MILLISECOND,
            mid_pass: std::cell::Cell::new(Some(accepted())),
            ..FakeIo::default()
        };
        let (log, passes) = run_over(io, 3);
        assert_eq!(log, ["busy", "link"].repeat(4));
        assert_eq!(passes, 2, "the input sent mid-pass takes a pass of its own");
    }

    /// A driver whose setups take no time (every real one) is never asked
    /// to wait, and its pass handles every input queued.
    #[test]
    fn setups_of_no_time_wait_for_nothing() {
        let (log, passes) = run_over(FakeIo::default(), 3);
        assert_eq!(log, ["link"; 3]);
        assert_eq!(passes, 1);
    }

    /// An endpoint whose connections live outside the node task: it
    /// answers descriptions by their type and records closes.
    #[derive(Debug)]
    struct ProxyLike {
        next: u64,
        events: VecDeque<RtcEvent>,
        closed: mpsc::UnboundedSender<RtcConn>,
        /// With it, channels are in-process: one opens once its remote
        /// description is applied, and what is written into it goes here,
        /// whole.
        in_process: Option<std::sync::mpsc::Sender<Vec<u8>>>,
    }

    impl RtcEndpoint for ProxyLike {
        fn create_connection(&mut self, _: Time) -> Result<RtcConn, String> {
            self.next += 1;
            Ok(RtcConn(self.next))
        }

        fn poll_local_description(
            &mut self,
            _: Time,
            _: RtcConn,
        ) -> Poll<Result<SessionDescription, String>> {
            Poll::Pending
        }

        fn set_remote_description(
            &mut self,
            _: Time,
            conn: RtcConn,
            desc: &SessionDescription,
        ) -> Result<RemoteDescriptionAction, String> {
            if self.in_process.is_some() {
                let mtu = LinkConfig::webrtc().mtu;
                self.events.push_back(RtcEvent::Open { conn, mtu });
            }
            Ok(match desc.sdp_type {
                SdpType::Answer => RemoteDescriptionAction::AwaitLink,
                _ => RemoteDescriptionAction::AwaitInBackground,
            })
        }

        fn close(&mut self, _: Time, conn: RtcConn) {
            let _ = self.closed.send(conn);
            self.events.push_back(RtcEvent::Closed {
                conn,
                reason: RtcCloseReason::Local,
            });
        }

        fn close_all(&mut self, _: Time) {}

        fn poll_event(&mut self) -> Option<RtcEvent> {
            self.events.pop_front()
        }

        fn poll_timeout(&self) -> Option<Time> {
            None
        }

        fn handle_timeout(&mut self, _: Time) {}

        fn flush(&mut self, _: &mut DriverMetrics) -> bool {
            false
        }

        fn write(&mut self, _: RtcConn, data: &[u8]) -> Result<usize, String> {
            let to = self.in_process.as_ref().ok_or("no in-process channels")?;
            to.send(data.to_vec()).map_err(|e| e.to_string())?;
            Ok(data.len())
        }

        /// A datagram is the next bytes of the newest connection's channel.
        fn handle_datagram(
            &mut self,
            _: Time,
            _: usize,
            _: SocketAddr,
            read: Stamp,
            data: &[u8],
            _: &mut DriverMetrics,
        ) -> bool {
            self.events.push_back(RtcEvent::Data {
                conn: RtcConn(self.next),
                data: data.to_vec(),
                read,
            });
            true
        }
    }

    /// What lies between a [`Side`]'s reads.
    const READ_GAP: Duration = Duration::from_micros(1_130);

    struct Side {
        _node: Node,
        events: NodeEvents,
        task: NodeTask<FakeIo>,
        closed: mpsc::UnboundedReceiver<RtcConn>,
        /// Whether it reads datagrams, not its link.
        datagrams: bool,
        /// How often it read.
        reads: i64,
        /// The bytes of the writes its driver has finished.
        written: u64,
    }

    impl Side {
        /// Reads `data`, a [`READ_GAP`] after the read before.
        fn read(&mut self, data: &[u8]) {
            self.reads += 1;
            let read = Stamp::from_nanos(self.reads * READ_GAP.as_nanos());
            let (link, ch) = self.task.io.links.last_mut().unwrap();
            let link = *link;
            let len = data.len();
            let input = if self.datagrams {
                Input::Datagram {
                    socket: 0,
                    buf: data.to_vec(),
                    len,
                    from: SocketAddr::from(([10, 0, 0, 1], 1)),
                    read,
                }
            } else {
                let mut buf = ch.read_free.try_recv().unwrap();
                buf[..len].copy_from_slice(data);
                Input::Read {
                    link,
                    buf,
                    len,
                    read,
                }
            };
            self.task.handle_input(input);
        }
    }

    /// A node without TCP, as a browser runs one.
    fn browser(i: u8) -> Side {
        browser_with(NodeConfig::new(key_from_seed(&[i; 32]), u64::from(i)))
    }

    /// [`browser`]'s config under the legacy swarm controller, for what only
    /// it has: push streams, the upload meters and its decisions.
    fn legacy_config(i: u8) -> NodeConfig {
        let mut config = NodeConfig::new(key_from_seed(&[i; 32]), u64::from(i));
        config.swarm_controller = strims_ppspp::SwarmControllerKind::LEGACY;
        config
    }

    /// [`browser`] with `config`, whose driver reads what its links hold.
    fn browser_with(config: NodeConfig) -> Side {
        browser_of(config, true, FakeIo::default())
    }

    /// [`browser`] with `config` and the driver `io`, which says that it
    /// `reads_unsent` or doesn't.
    fn browser_of(config: NodeConfig, reads_unsent: bool, io: FakeIo) -> Side {
        browser_on(config, reads_unsent, io, None)
    }

    /// [`browser_of`], whose channels are in-process, writing into
    /// `in_process`, if any.
    fn browser_on(
        config: NodeConfig,
        reads_unsent: bool,
        io: FakeIo,
        in_process: Option<std::sync::mpsc::Sender<Vec<u8>>>,
    ) -> Side {
        let (closed_tx, closed) = mpsc::unbounded_channel();
        let setup = NodeSetup {
            interfaces: Interfaces {
                tcp: false,
                wss: true,
            },
            tcp_addr: None,
            ws_addr: None,
            tcp_uri: None,
            ws_uri: None,
            rtc: Some(Box::new(move |_, _| {
                Box::new(ProxyLike {
                    next: 0,
                    events: VecDeque::new(),
                    closed: closed_tx,
                    in_process,
                })
            })),
            reads_unsent,
        };
        let (node, events, task) = start(&config, setup, io).unwrap();
        Side {
            _node: node,
            events,
            task,
            closed,
            datagrams: false,
            reads: 0,
            written: 0,
        }
    }

    fn sdp(sdp_type: SdpType) -> SessionDescription {
        SessionDescription {
            sdp_type,
            sdp: "v=0\r\n".to_owned(),
        }
    }

    /// Exchange `x`'s WebRTC connection, with a remote description of
    /// type `remote` applied.
    fn exchange(s: &mut Side, x: ExchangeId, remote: SdpType) -> RtcConn {
        let pool = s.task.state.test_pool(x, epoch());
        let ifaces: Vec<_> = pool.iter().map(|c| c.interface().to_owned()).collect();
        assert_eq!(ifaces, ["ws", "webrtc"], "no tcp candidate without tcp");
        let conn = pool[1].conn.unwrap();
        s.task.state.test_describe(x, sdp(remote), epoch());
        conn
    }

    fn candidate_state(s: &mut Side, x: ExchangeId) -> CandidateState {
        s.task.state.test_pool(x, epoch())[1].state.clone()
    }

    /// The driver's data channel for `conn` opened.
    fn connected(s: &mut Side, conn: RtcConn) {
        connected_as(s, conn, false);
    }

    /// [`connected`], the channel standing for an in-process one or not.
    fn connected_as(s: &mut Side, conn: RtcConn, in_process: bool) {
        s.task.handle_input(Input::Connected {
            dial: None,
            transport: (),
            config: LinkConfig::webrtc(),
            leftover: Leftover::default(),
            notsent_lowat: None,
            rtc: Some(conn),
            in_process,
        });
    }

    /// vnic keeps one MTU and one message for a data channel the driver
    /// writes, which takes two write buffers of a message; one that stands
    /// for an in-process channel takes an MTU of messages, so its buffers
    /// together hold about an in-process link's two MTUs.
    #[test]
    fn a_channel_standing_for_an_in_process_one_takes_an_mtu_a_pass() {
        let m = crate::config::WebRtcConfig::default().max_message;
        let mtu = LinkConfig::webrtc().mtu;
        let driver = BufferConfig::default().write_buffers;
        for (in_process, buffers) in [(false, driver), (true, mtu / m)] {
            let x = ExchangeId::from(KeyData::from_ffi(1));
            let mut a = browser(1);
            let conn = exchange(&mut a, x, SdpType::Answer);
            connected_as(&mut a, conn, in_process);
            let link = a.task.io.links[0].0;
            let ctx = format!("in_process {in_process}");
            assert_eq!(
                a.task.state.vnic.link_send_buffer(link),
                Some(mtu + m),
                "{ctx}"
            );
            assert_eq!(a.task.state.test_max_writes(), [m], "{ctx}");
            assert_eq!(a.task.state.test_write_buffers(), [buffers], "{ctx}");
        }
        let held = mtu + m + mtu / m * m;
        let in_process = LinkConfig::webrtc().send_buffer;
        assert!(
            held.abs_diff(in_process) <= m,
            "{held} against {in_process}"
        );
    }

    /// Moves link bytes both ways, then runs both nodes' timers at `now`
    /// and moves again, until neither moves.
    fn settle(a: &mut Side, b: &mut Side, now: Time) {
        for _ in 0..64 {
            a.task.state.handle_timeouts(now);
            b.task.state.handle_timeouts(now);
            let ab = carry_at(a, b, now);
            let ba = carry_at(b, a, now);
            if !ab && !ba {
                return;
            }
        }
    }

    /// Links `a` and `b` by a data channel, `a`'s `in_process` or the
    /// driver's, and has `b` read two 64 KiB munros of 4 KiB chunks of a
    /// swarm `a` seeds, and take its `streams` push streams. Returns the
    /// swarm's publisher, `b`'s reader and the time.
    fn pushing(
        a: &mut Side,
        b: &mut Side,
        in_process: bool,
        streams: usize,
    ) -> (PublisherId, TestReader, Time) {
        let x = ExchangeId::from(KeyData::from_ffi(1));
        let ca = exchange(a, x, SdpType::Answer);
        let cb = exchange(b, x, SdpType::Offer);
        connected_as(a, ca, in_process);
        connected(b, cb);
        let mut now = epoch();
        settle(a, b, now);
        let pa = peer_added(a).expect("a's peer");
        let pb = peer_added(b).expect("b's peer");
        let options = strims_ppspp::SwarmOptions {
            chunk_size: 4096,
            chunks_per_signature: 16,
            stream_count: streams,
            live_window: 1024,
            ..Default::default()
        };
        let (reply, _replies) = mpsc::channel(4);
        let (sa, id, publisher) = a
            .task
            .state
            .create_swarm(
                strims_ppspp::WriterOptions {
                    swarm_options: options.clone(),
                    key: key_from_seed(&[9; 32]),
                },
                now,
                reply,
            )
            .unwrap();
        let sb = b.task.state.add_swarm(id, options).unwrap();
        let reader = open(&mut b.task.state, sb);
        a.task.state.run_swarm(&pa.host_id, sa, 1, 2, now).unwrap();
        b.task.state.run_swarm(&pb.host_id, sb, 2, 1, now).unwrap();
        let data = vec![0x5a; 128 * 1024];
        a.task
            .state
            .write(publisher, WriteOp::Write(data.len()), data, now);
        for _ in 0..40 {
            now += Duration::from_millis(50);
            settle(a, b, now);
        }
        (publisher, reader, now)
    }

    /// A pass hands a channel a message for each free write buffer (the
    /// rounds of a pass refill vnic as the channel takes its messages): a
    /// driver channel takes two, and one standing for an in-process channel
    /// as many as an MTU holds, as the native node's `write_channel` writes
    /// a link's pending messages in one go. A seeds a swarm of 4 KiB chunks
    /// in 64 KiB munros that B takes a push stream of, then writes 256 KiB,
    /// and one pass's messages are counted before any write buffer comes
    /// back: each a pushed chunk's frame.
    #[test]
    fn a_pass_hands_an_in_process_channel_an_mtu_of_messages() {
        let m = crate::config::WebRtcConfig::default().max_message;
        let mtu = LinkConfig::webrtc().mtu;
        let driver = BufferConfig::default().write_buffers;
        for in_process in [false, true] {
            let mut a = browser_with(legacy_config(1));
            let mut b = browser_with(legacy_config(2));
            let (publisher, _reader, now) = pushing(&mut a, &mut b, in_process, 1);
            let data = vec![0x5a; 256 * 1024];
            a.task
                .state
                .write(publisher, WriteOp::Write(data.len()), data, now);
            a.task.state.pump(now);
            let ch = &mut a.task.io.links[0].1;
            let mut sizes = Vec::new();
            while let Ok(buf) = ch.writes.try_recv() {
                sizes.push(buf.len());
            }
            let sent: usize = sizes.iter().sum();
            let ctx = format!("in_process {in_process}: {sizes:?}");
            assert!(sizes.iter().all(|&n| n > 4096 && n <= m), "{ctx}");
            let buffers = if in_process { mtu / m } else { driver };
            assert_eq!(sizes.len(), buffers, "{ctx}");
            assert!(sent <= mtu, "{ctx}: {sent} bytes");
        }
    }

    /// The stamps a driver takes of its reads are those B tells of: pushed a
    /// unit's chunks each in a message of its own and reading each message in
    /// two, it tells A a span from the first message's first half to the
    /// last's second, whether it reads its link or datagrams.
    #[test]
    fn a_push_read_tells_of_the_driver_s_stamps() {
        for datagrams in [false, true] {
            let config = |i: u8| {
                let mut c = legacy_config(i);
                c.push_read = true;
                c
            };
            let mut a = browser_with(config(1));
            let mut b = browser_with(config(2));
            b.datagrams = datagrams;
            let (publisher, _reader, mut now) = pushing(&mut a, &mut b, true, 2);
            for _ in 0..5 {
                let data = vec![0x5a; 64 * 1024];
                a.task
                    .state
                    .write(publisher, WriteOp::Write(data.len()), data, now);
                now += Duration::from_millis(200);
                settle(&mut a, &mut b, now);
            }
            let reports = a.task.state.runner.take_push_reads();
            let units: Vec<_> = reports.iter().flat_map(|r| r.units).flatten().collect();
            let ctx = format!("datagrams {datagrams}: {units:?}");
            assert!(units.len() >= 3, "{ctx}");
            for u in &units {
                // 16 messages, a chunk each, read in 32.
                assert_eq!(u.bytes / 4096, 16, "{ctx}");
                assert_eq!(u.span, READ_GAP * 31, "{ctx}");
            }
        }
    }

    /// Moves `from`'s link bytes into `to`'s link. Returns whether any
    /// moved.
    fn carry(from: &mut Side, to: &mut Side) -> bool {
        carry_at(from, to, epoch())
    }

    /// [`carry`] with `from`'s pass at `now`. `to` reads each message in two.
    fn carry_at(from: &mut Side, to: &mut Side, now: Time) -> bool {
        from.task.state.pump(now);
        let mut moved = false;
        loop {
            let (from_link, ch) = from.task.io.links.last_mut().unwrap();
            let Ok(buf) = ch.writes.try_recv() else {
                return moved;
            };
            let from_link = *from_link;
            let (head, tail) = buf.split_at(buf.len() / 2);
            to.read(head);
            to.read(tail);
            from.written += buf.len() as u64;
            from.task.handle_input(Input::WriteDone {
                link: from_link,
                buf,
            });
            moved = true;
        }
    }

    fn peer_added(s: &mut Side) -> Option<PeerInfo> {
        while let Some(e) = s.events.try_recv() {
            if let NodeEvent::PeerAdded(info) = e {
                return Some(info);
            }
        }
        None
    }

    /// A data channel the driver owns becomes a WebRTC stream link of its
    /// connection: the offerer's link is the dialed one, and its candidate
    /// is linked once the peer is up.
    #[test]
    fn a_driver_data_channel_links_like_an_in_process_one() {
        let x = ExchangeId::from(KeyData::from_ffi(1));
        let mut a = browser(1);
        let mut b = browser(2);
        let ca = exchange(&mut a, x, SdpType::Answer);
        let cb = exchange(&mut b, x, SdpType::Offer);
        assert_eq!(candidate_state(&mut a, x), CandidateState::AwaitLink);
        assert_eq!(candidate_state(&mut b, x), CandidateState::Background);

        connected(&mut a, ca);
        connected(&mut b, cb);
        assert_eq!(a.task.state.metrics.webrtc_opened, 1);
        assert_eq!(a.task.state.metrics.accepted, 0);
        for _ in 0..16 {
            let ab = carry(&mut a, &mut b);
            let ba = carry(&mut b, &mut a);
            if !ab && !ba {
                break;
            }
        }
        let pa = peer_added(&mut a).expect("a's peer");
        let pb = peer_added(&mut b).expect("b's peer");
        assert_eq!((pa.kind, pa.dialed), (LinkKind::WebRtc, true));
        assert_eq!((pb.kind, pb.dialed), (LinkKind::WebRtc, false));
        assert_eq!(candidate_state(&mut a, x), CandidateState::Linked);
        let m = crate::config::WebRtcConfig::default().max_message;
        assert_eq!(
            a.task.state.test_max_writes(),
            [m],
            "messages of max_message"
        );
    }

    /// The driver's channel failing closes its connection and fails the
    /// candidate waiting for it; a channel for a connection that is gone
    /// becomes no link.
    #[test]
    fn a_failed_driver_data_channel_fails_its_candidate() {
        let x = ExchangeId::from(KeyData::from_ffi(1));
        let mut a = browser(1);
        let conn = exchange(&mut a, x, SdpType::Answer);
        connected(&mut a, conn);
        let link = a.task.io.links[0].0;
        assert_eq!(a.task.state.test_link_count(), 1);
        a.task.handle_input(Input::LinkDown {
            link,
            error: "channel closed".to_owned(),
        });
        assert_eq!(a.closed.try_recv(), Ok(conn));
        assert_eq!(
            candidate_state(&mut a, x),
            CandidateState::Failed(CandidateError::Failed("channel closed".to_owned()))
        );
        assert_eq!(a.task.state.test_link_count(), 0);
        assert_eq!(a.task.state.metrics.webrtc_closed, 1);

        connected(&mut a, conn);
        assert_eq!(a.task.io.links.len(), 1, "no tasks for a closed connection");
        assert_eq!(a.task.state.test_link_count(), 0);
    }

    /// Without TCP, `tcp://` dials are refused before any task starts.
    #[test]
    fn tcp_dials_need_the_tcp_interface() {
        let mut a = browser(1);
        let key = "00".repeat(32);
        assert!(matches!(
            a.task
                .state
                .start_dial(&format!("tcp://127.0.0.1:1/{key}"), None),
            Err(NodeError::Unsupported(_))
        ));
        assert!(
            a.task
                .state
                .start_dial("wss://a.example:443/x", None)
                .is_ok()
        );
    }

    /// A remote seed's runner, wired by hand to a node's: the node runs the
    /// swarm with it as a peer.
    struct Remote {
        runner: strims_ppspp::Runner,
        swarm: strims_ppspp::SwarmKey,
        peer: strims_ppspp::PeerKey,
        writer: strims_ppspp::Writer,
        node_peer: strims_ppspp::PeerKey,
        node_swarm: strims_ppspp::SwarmKey,
        now: Time,
        written: u64,
    }

    fn stream_byte(o: u64) -> u8 {
        (o.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 56) as u8
    }

    impl Remote {
        fn new(s: &mut State) -> Remote {
            let now = epoch();
            let key = key_from_seed(&[9; 32]);
            let options = strims_ppspp::SwarmOptions {
                live_window: 1024,
                ..Default::default()
            };
            let (writer, swarm) = strims_ppspp::Writer::new(
                strims_ppspp::WriterOptions {
                    swarm_options: options.clone(),
                    key: key.clone(),
                },
                now,
            )
            .unwrap();
            let mut runner = strims_ppspp::Runner::new(strims_base::rng::det_rng(7));
            let ss = runner.add_swarm(swarm);
            let peer = runner.add_peer(b"node", now);
            runner.run_swarm(peer, ss, 2, 1, now).unwrap();
            let node_swarm = s
                .add_swarm(strims_ppspp::SwarmId::new(&key.public), options)
                .unwrap();
            let node_peer = s.runner.add_peer(b"seed", now);
            s.runner
                .run_swarm(node_peer, node_swarm, 1, 2, now)
                .unwrap();
            Remote {
                runner,
                swarm: ss,
                peer,
                writer,
                node_peer,
                node_swarm,
                now,
                written: 0,
            }
        }

        /// Writes `munros` 64 KiB munros.
        fn write(&mut self, munros: u64) {
            for _ in 0..munros {
                let data: Vec<u8> = (self.written..self.written + 65536)
                    .map(stream_byte)
                    .collect();
                self.runner
                    .write(self.swarm, &mut self.writer, self.now, &data)
                    .unwrap();
                self.written += 65536;
            }
        }

        /// Moves frames both ways until both are quiet, then ticks `ms`.
        fn tick(&mut self, s: &mut State, ms: i64) {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                let mut moved = false;
                while self.runner.wants_transmit(self.peer) {
                    let n = self.runner.poll_transmit(self.peer, self.now, &mut buf);
                    if n == 0 {
                        break;
                    }
                    moved = true;
                    s.runner
                        .handle_frame(
                            self.node_peer,
                            self.now,
                            strims_ppspp::FrameRead::default(),
                            &buf[..n],
                        )
                        .unwrap();
                }
                while s.runner.wants_transmit(self.node_peer) {
                    let n = s.runner.poll_transmit(self.node_peer, self.now, &mut buf);
                    if n == 0 {
                        break;
                    }
                    moved = true;
                    self.runner
                        .handle_frame(
                            self.peer,
                            self.now,
                            strims_ppspp::FrameRead::default(),
                            &buf[..n],
                        )
                        .unwrap();
                }
                s.test_process_events(self.now);
                while self.runner.poll_event().is_some() {}
                if !moved {
                    break;
                }
            }
            self.now += Duration::from_millis(ms);
            self.runner.handle_timeout(self.now);
            s.runner.handle_timeout(self.now);
            s.test_process_events(self.now);
        }
    }

    struct TestReader {
        id: ReaderId,
        reads: mpsc::Receiver<crate::state::ReadReply>,
        rewinds: mpsc::Receiver<crate::state::RewindReply>,
    }

    fn open(s: &mut State, swarm: strims_ppspp::SwarmKey) -> TestReader {
        let (tx, reads) = mpsc::channel(1);
        let (rtx, rewinds) = mpsc::channel(1);
        TestReader {
            id: s.open_reader(swarm, tx, rtx).unwrap(),
            reads,
            rewinds,
        }
    }

    /// Reads what is there: the offset of the first byte and the bytes. The
    /// last read waits in the node for data; a wake answers it, and the
    /// next call takes that answer first.
    fn read_all(s: &mut State, r: &mut TestReader, now: Time) -> (Option<u64>, Vec<u8>) {
        let (mut first, mut out) = (None, vec![]);
        loop {
            let reply = match r.reads.try_recv() {
                Ok(reply) => reply,
                Err(_) => {
                    s.read(r.id, vec![0; 64 * 1024], 64 * 1024, now);
                    match r.reads.try_recv() {
                        Ok(reply) => reply,
                        Err(_) => return (first, out),
                    }
                }
            };
            let (off, n) = reply.result.unwrap();
            assert!(first.is_none() || off == first.unwrap() + out.len() as u64);
            first.get_or_insert(off);
            out.extend_from_slice(&reply.buf[..n]);
        }
    }

    /// A node's runner holds the swarm controller its config names, the
    /// flow one by default.
    #[test]
    fn a_node_runs_the_controller_its_config_names() {
        use strims_ppspp::SwarmControllerKind;
        assert_eq!(
            browser(1).task.state.runner.controller(),
            SwarmControllerKind::FLOW
        );
        for name in strims_ppspp::swarm_controller::registry::names() {
            let kind: SwarmControllerKind = name.parse().unwrap();
            let mut config = NodeConfig::new(key_from_seed(&[2; 32]), 2);
            config.swarm_controller = kind;
            let s = browser_with(config);
            assert_eq!(s.task.state.runner.controller(), kind, "{name}");
        }
    }

    /// With the kind `Uplink` a node has its links probed, and while its role is
    /// the uplink meter's, as a seed's of one hybrid swarm is, reads what each
    /// holds unsent once a tick; a viewer, a seed of two and a node of the kind
    /// `Main` read none. The seed has that meter where its driver says it reads
    /// them, or once it read one.
    #[test]
    fn an_uplink_meter_reads_what_its_links_hold_unsent() {
        use strims_ppspp::UploadMeterKind::{Main, Uplink};
        for (kind, reads, mute) in [
            (Main, true, false),
            (Uplink, true, false),
            (Uplink, true, true),
            (Uplink, false, false),
            (Uplink, false, true),
        ] {
            let case = format!("{kind:?} {reads} {mute}");
            let side = |i: u8| {
                let mut config = legacy_config(i);
                config.upload_meter = kind;
                let io = FakeIo {
                    mute,
                    ..FakeIo::default()
                };
                browser_of(config, reads, io)
            };
            let x = ExchangeId::from(KeyData::from_ffi(1));
            let (mut a, mut b) = (side(1), side(2));
            let ca = exchange(&mut a, x, SdpType::Answer);
            let cb = exchange(&mut b, x, SdpType::Offer);
            connected(&mut a, ca);
            connected(&mut b, cb);
            let mut now = epoch();
            settle(&mut a, &mut b, now);
            let pa = peer_added(&mut a).expect("a's peer");
            let pb = peer_added(&mut b).expect("b's peer");
            for s in [&a, &b] {
                assert_eq!(s.task.io.links[0].1.probe, kind != Main, "{case}");
            }
            let options = strims_ppspp::SwarmOptions {
                live_window: 1024,
                ..Default::default()
            };
            let asked = |s: &Side| s.task.io.asked.load(Ordering::SeqCst);
            // No one has a swarm yet.
            for _ in 0..5 {
                now += Duration::from_millis(100);
                settle(&mut a, &mut b, now);
            }
            assert_eq!((asked(&a), asked(&b)), (0, 0));
            let (reply, _replies) = mpsc::channel(4);
            let (sa, id, _) = a
                .task
                .state
                .create_swarm(
                    strims_ppspp::WriterOptions {
                        swarm_options: options.clone(),
                        key: key_from_seed(&[9; 32]),
                    },
                    now,
                    reply,
                )
                .unwrap();
            let sb = b.task.state.add_swarm(id, options.clone()).unwrap();
            a.task.state.run_swarm(&pa.host_id, sa, 1, 2, now).unwrap();
            b.task.state.run_swarm(&pb.host_id, sb, 2, 1, now).unwrap();
            for _ in 0..10 {
                now += Duration::from_millis(50);
                settle(&mut a, &mut b, now);
            }
            let want = if kind == Main { 0 } else { 5 };
            assert_eq!((asked(&a), asked(&b)), (want, 0), "{case}");
            let runs = |s: &Side| s.task.state.runner.runs_uplink_meter();
            let uplink = kind == Uplink && (reads || !mute);
            assert_eq!((runs(&a), runs(&b)), (uplink, false), "{case}");
            // The reading a tick makes shows in what the node says of itself:
            // none of a meter that is told nothing.
            let push = |s: &Side, k| {
                let legacy = s.task.state.runner.legacy().unwrap();
                legacy.push_stats(k).unwrap()
            };
            let blind = uplink && mute;
            assert_eq!(push(&a, sa).upload_capacity == 0, blind, "{case}");
            // With a second swarm that pushes it reads none more. Once that
            // goes the uplink meter is back after a while, meanwhile read only
            // where the driver doesn't read every link.
            let key = key_from_seed(&[7; 32]);
            let second = strims_ppspp::SwarmId::new(&key.public);
            let second = a.task.state.add_swarm(second, options).unwrap();
            for _ in 0..10 {
                now += Duration::from_millis(50);
                settle(&mut a, &mut b, now);
            }
            assert_eq!((asked(&a), asked(&b)), (want, 0), "{case}");
            assert_eq!((runs(&a), runs(&b)), (false, false), "{case}");
            a.task.state.remove_swarm(second).unwrap();
            let back = now + strims_ppspp::upload_meter::RETURN_AFTER;
            while now < back {
                now += Duration::from_millis(100);
                settle(&mut a, &mut b, now);
                assert!(!runs(&a) || now >= back, "{case}");
            }
            let waits = kind == Uplink && !reads;
            assert_eq!(asked(&a) > want + 90, waits, "{case}");
            for _ in 0..5 {
                now += Duration::from_millis(100);
                settle(&mut a, &mut b, now);
            }
            assert_eq!((runs(&a), runs(&b)), (uplink, false), "{case}");
            assert_eq!(asked(&b), 0);
        }
    }

    /// With the kind `Carried` every node has its links probed and the carried
    /// meter, whatever its role, a seed's viewer and a node of no swarm among
    /// them, and reads what each link holds unsent once a tick, whether or not
    /// its driver says it reads them all.
    #[test]
    fn a_carried_meter_reads_every_nodes_links() {
        for reads in [true, false] {
            let side = |i: u8| {
                let mut config = NodeConfig::new(key_from_seed(&[i; 32]), u64::from(i));
                config.upload_meter = strims_ppspp::UploadMeterKind::Carried;
                browser_of(config, reads, FakeIo::default())
            };
            let x = ExchangeId::from(KeyData::from_ffi(1));
            let (mut a, mut b) = (side(1), side(2));
            let ca = exchange(&mut a, x, SdpType::Answer);
            let cb = exchange(&mut b, x, SdpType::Offer);
            connected(&mut a, ca);
            connected(&mut b, cb);
            let mut now = epoch();
            settle(&mut a, &mut b, now);
            let pa = peer_added(&mut a).expect("a's peer");
            let pb = peer_added(&mut b).expect("b's peer");
            let asked = |s: &Side| s.task.io.asked.load(Ordering::SeqCst);
            for s in [&a, &b] {
                assert!(s.task.io.links[0].1.probe, "{reads}");
                assert!(s.task.state.runner.runs_carried_meter(), "{reads}");
                assert!(!s.task.state.runner.runs_uplink_meter(), "{reads}");
            }
            for _ in 0..5 {
                now += Duration::from_millis(100);
                settle(&mut a, &mut b, now);
            }
            let before = (asked(&a), asked(&b));
            assert!(before.0 >= 4 && before.1 >= 4, "{reads} {before:?}");
            let options = strims_ppspp::SwarmOptions {
                live_window: 1024,
                ..Default::default()
            };
            let (reply, _replies) = mpsc::channel(4);
            let (sa, id, _) = a
                .task
                .state
                .create_swarm(
                    strims_ppspp::WriterOptions {
                        swarm_options: options.clone(),
                        key: key_from_seed(&[9; 32]),
                    },
                    now,
                    reply,
                )
                .unwrap();
            let sb = b.task.state.add_swarm(id, options).unwrap();
            a.task.state.run_swarm(&pa.host_id, sa, 1, 2, now).unwrap();
            b.task.state.run_swarm(&pb.host_id, sb, 2, 1, now).unwrap();
            for _ in 0..10 {
                now += Duration::from_millis(50);
                settle(&mut a, &mut b, now);
            }
            let after = (asked(&a) - before.0, asked(&b) - before.1);
            assert_eq!(after, (5, 5), "{reads}");
            for s in [&a, &b] {
                assert!(s.task.state.runner.runs_carried_meter(), "{reads}");
            }
        }
    }

    /// With the meter log on a seed whose driver reads its links has its
    /// levels read from the start, and once the uplink meter wants them, as it
    /// does from the node's seeding on, when it would have without the log: the
    /// two go by periods of their own. The log has each link's kind and what its
    /// transport took, and a node that shuts down hands over its last records.
    #[test]
    fn the_meter_log_leaves_the_meters_samples_where_they_fall() {
        use strims_ppspp::meter_log::{MeterInput, MeterLinkKind};
        let run = |log: bool| {
            let (tx, entries) = std::sync::mpsc::channel();
            let mut config = legacy_config(1);
            config.upload_meter = strims_ppspp::UploadMeterKind::Uplink;
            config.meter_log = log.then(|| {
                crate::config::MeterSink(Arc::new(move |e| {
                    let _ = tx.send(e);
                }))
            });
            let (asked, asked_at) = std::sync::mpsc::channel();
            let io = FakeIo {
                asked_at: Some(asked),
                ..FakeIo::default()
            };
            let mut a = browser_of(config, true, io);
            let mut b = browser_with(legacy_config(2));
            let x = ExchangeId::from(KeyData::from_ffi(1));
            let ca = exchange(&mut a, x, SdpType::Answer);
            let cb = exchange(&mut b, x, SdpType::Offer);
            connected(&mut a, ca);
            connected(&mut b, cb);
            let mut now = epoch();
            settle(&mut a, &mut b, now);
            let pa = peer_added(&mut a).expect("a's peer");
            let pb = peer_added(&mut b).expect("b's peer");
            for _ in 0..5 {
                now += Duration::from_millis(100);
                settle(&mut a, &mut b, now);
            }
            let options = strims_ppspp::SwarmOptions {
                live_window: 1024,
                ..Default::default()
            };
            let (reply, _replies) = mpsc::channel(4);
            let writer = strims_ppspp::WriterOptions {
                swarm_options: options.clone(),
                key: key_from_seed(&[9; 32]),
            };
            let (sa, id, _) = a.task.state.create_swarm(writer, now, reply).unwrap();
            let sb = b.task.state.add_swarm(id, options).unwrap();
            a.task.state.run_swarm(&pa.host_id, sa, 1, 2, now).unwrap();
            b.task.state.run_swarm(&pb.host_id, sb, 2, 1, now).unwrap();
            for _ in 0..10 {
                now += Duration::from_millis(50);
                settle(&mut a, &mut b, now);
            }
            let asked_at: Vec<Time> = asked_at.try_iter().collect();
            let before: Vec<_> = entries.try_iter().collect();
            a.task.state.close(now);
            let after: Vec<_> = entries.try_iter().collect();
            (asked_at, before, after)
        };
        let (off, none, _) = run(false);
        assert!(none.is_empty());
        let (on, before, after) = run(true);
        assert_eq!(off.len(), 5);
        assert!(on.len() > off.len(), "{off:?} {on:?}");
        assert!(off.iter().all(|t| on.contains(t)), "{off:?} {on:?}");
        let inputs = |entries: &[crate::event::MeterLogEntry]| -> Vec<MeterInput> {
            entries
                .iter()
                .map(|e| match e {
                    crate::event::MeterLogEntry::Record(r) => r.input.clone(),
                    crate::event::MeterLogEntry::Lost(n) => panic!("{n} lost"),
                })
                .collect()
        };
        let (before, after) = (inputs(&before), inputs(&after));
        assert!(before.iter().any(|i| matches!(
            i,
            MeterInput::Link {
                kind: MeterLinkKind::DataChannel,
                ..
            }
        )));
        assert!(
            before
                .iter()
                .any(|i| matches!(i, MeterInput::LinkWritten { bytes, .. } if *bytes > 0))
        );
        assert!(
            after
                .iter()
                .any(|i| matches!(i, MeterInput::PeerRemoved { .. })),
            "{after:?}"
        );
    }

    /// The meter log's `LinkWritten` add up to what the transport under the
    /// link took: the writes a driver finished, or what an in-process channel
    /// accepted.
    #[test]
    fn the_meter_log_has_every_byte_the_transport_took() {
        use strims_ppspp::meter_log::MeterInput;
        for in_process in [false, true] {
            let (tx, entries) = std::sync::mpsc::channel();
            let mut config = NodeConfig::new(key_from_seed(&[1; 32]), 1);
            config.meter_log = Some(crate::config::MeterSink(Arc::new(move |e| {
                let _ = tx.send(e);
            })));
            let (to_b, from_a) = std::sync::mpsc::channel();
            let (to_a, from_b) = std::sync::mpsc::channel();
            let mut a = browser_on(config, true, FakeIo::default(), in_process.then_some(to_b));
            let b_config = NodeConfig::new(key_from_seed(&[2; 32]), 2);
            let mut b = browser_on(
                b_config,
                true,
                FakeIo::default(),
                in_process.then_some(to_a),
            );
            let x = ExchangeId::from(KeyData::from_ffi(1));
            let ca = exchange(&mut a, x, SdpType::Answer);
            let cb = exchange(&mut b, x, SdpType::Offer);
            if !in_process {
                connected(&mut a, ca);
                connected(&mut b, cb);
            }
            // Runs both until neither writes, and returns the bytes `a`'s
            // transport took.
            let run = |a: &mut Side, b: &mut Side, now: Time| -> u64 {
                let before = a.written;
                if !in_process {
                    settle(a, b, now);
                    return a.written - before;
                }
                let mut took = 0;
                for _ in 0..64 {
                    let mut moved = false;
                    for side in [&mut *a, &mut *b] {
                        side.task.state.handle_timeouts(now);
                        side.task.state.pump(now);
                    }
                    for (wrote, to, of_a) in [(&from_a, &mut *b, true), (&from_b, &mut *a, false)] {
                        while let Ok(data) = wrote.try_recv() {
                            moved = true;
                            took += if of_a { data.len() as u64 } else { 0 };
                            to.task.handle_input(Input::Datagram {
                                socket: 0,
                                len: data.len(),
                                buf: data,
                                from: SocketAddr::from(([10, 0, 0, 1], 1)),
                                read: Stamp::from_nanos(0),
                            });
                        }
                    }
                    if !moved {
                        break;
                    }
                }
                took
            };
            let mut now = epoch();
            run(&mut a, &mut b, now);
            let pa = peer_added(&mut a).expect("a's peer");
            let pb = peer_added(&mut b).expect("b's peer");
            for _ in 0..5 {
                now += Duration::from_millis(100);
                run(&mut a, &mut b, now);
            }
            // What went before the node had the peer is not the log's.
            entries.try_iter().for_each(drop);
            let options = strims_ppspp::SwarmOptions {
                live_window: 1024,
                ..Default::default()
            };
            let (reply, _replies) = mpsc::channel(4);
            let writer = strims_ppspp::WriterOptions {
                swarm_options: options.clone(),
                key: key_from_seed(&[9; 32]),
            };
            let (sa, id, _) = a.task.state.create_swarm(writer, now, reply).unwrap();
            let sb = b.task.state.add_swarm(id, options).unwrap();
            a.task.state.run_swarm(&pa.host_id, sa, 1, 2, now).unwrap();
            b.task.state.run_swarm(&pb.host_id, sb, 2, 1, now).unwrap();
            let mut took = 0;
            for _ in 0..10 {
                now += Duration::from_millis(50);
                took += run(&mut a, &mut b, now);
            }
            let logged: u64 = entries
                .try_iter()
                .filter_map(|e| match e {
                    crate::event::MeterLogEntry::Record(r) => match r.input {
                        MeterInput::LinkWritten { bytes, .. } => Some(bytes),
                        _ => None,
                    },
                    crate::event::MeterLogEntry::Lost(n) => panic!("{n} lost"),
                })
                .sum();
            assert!(took > 0, "in_process {in_process}");
            assert_eq!(logged, took, "in_process {in_process}");
        }
    }

    /// A decision log and a capture both take the runner's tap, so a node
    /// given both doesn't start. Given the log alone, the node hands it
    /// the tap's events as its passes drain them, at the pass's time: a
    /// swarm's channel opening, then the data the seed pushes, each of the
    /// swarm and none naming a host for a peer the node has no link to.
    #[test]
    fn a_decision_log_gets_the_tap_a_capture_would() {
        let (tx, entries) = std::sync::mpsc::channel();
        let log = crate::config::DecisionSink(Arc::new(move |e| {
            let _ = tx.send(e);
        }));
        let mut config = legacy_config(1);
        config.decision_log = Some(log);
        config.ppspp_capture = Some(crate::config::PpsppCapture {
            open: Arc::new(|_, _| Ok(Box::new(std::io::sink()))),
            max_file_bytes: 0,
            tap: false,
            meter: false,
        });
        let setup = NodeSetup {
            interfaces: Interfaces {
                tcp: false,
                wss: true,
            },
            tcp_addr: None,
            ws_addr: None,
            tcp_uri: None,
            ws_uri: None,
            rtc: None,
            reads_unsent: false,
        };
        assert!(matches!(
            start(&config, setup, FakeIo::default()),
            Err(NodeError::Config(_))
        ));

        config.ppspp_capture = None;
        let mut a = browser_with(config);
        let s = &mut a.task.state;
        let mut seed = Remote::new(s);
        let swarm = seed.node_swarm;
        seed.write(2);
        let start = seed.now;
        for _ in 0..4 {
            seed.tick(s, 50);
        }
        let decisions: Vec<_> = entries
            .try_iter()
            .filter_map(|e| match e {
                crate::event::DecisionLogEntry::Decision(d) => Some(d),
                crate::event::DecisionLogEntry::Lost(_) => None,
            })
            .collect();
        assert!(
            decisions
                .iter()
                .any(|d| matches!(d.kind, strims_ppspp::TapKind::ChannelOpened { .. })),
            "{decisions:?}"
        );
        assert!(
            decisions.iter().any(|d| matches!(
                d.kind,
                strims_ppspp::TapKind::PushHit { .. } | strims_ppspp::TapKind::RequestRound(_)
            )),
            "{decisions:?}"
        );
        assert!(decisions.iter().all(|d| d.peer.is_none()));
        assert!(decisions.iter().all(|d| d.swarm.is_none_or(|k| k == swarm)));
        assert!(decisions.iter().all(|d| d.at >= start && d.at <= seed.now));
    }

    /// A reader moves back two munros behind where it joined, waiting for
    /// the chunks from the seed, and reads on from there; the other reader
    /// stays. A refusal and a cancel answer at once; a removed swarm
    /// closes a waiting rewind.
    #[test]
    fn a_reader_rewinds_alone_and_waits_for_the_chunks() {
        let mut a = browser(1);
        let s = &mut a.task.state;
        let mut seed = Remote::new(s);
        let swarm = seed.node_swarm;
        let mut r1 = open(s, swarm);
        let mut r2 = open(s, swarm);
        seed.write(6);
        for _ in 0..4 {
            seed.tick(s, 50);
        }
        let (start, got) = read_all(s, &mut r1, seed.now);
        let start = start.unwrap();
        let pos = start + got.len() as u64;
        assert!(start >= 4 * 65536, "{start}");
        let (start2, got2) = read_all(s, &mut r2, seed.now);
        let pos2 = start2.unwrap() + got2.len() as u64;

        s.rewind(r1.id, pos + 1, seed.now);
        assert!(matches!(
            r1.rewinds.try_recv().unwrap().result,
            Err(ReadError::Refused(strims_ppspp::RewindError::Ahead))
        ));
        let k = start - 2 * 65536 + 300;
        s.rewind(r1.id, k, seed.now);
        assert!(r1.rewinds.try_recv().is_err(), "waits for the chunks");
        for _ in 0..40 {
            seed.tick(s, 50);
            if let Ok(r) = r1.rewinds.try_recv() {
                assert_eq!(r.result.unwrap(), k - 300);
                break;
            }
        }
        seed.write(1);
        for _ in 0..4 {
            seed.tick(s, 50);
        }
        let (first, got) = read_all(s, &mut r1, seed.now);
        assert_eq!(first, Some(k - 300));
        assert_eq!(k - 300 + got.len() as u64, seed.written);
        assert!(
            got.iter()
                .enumerate()
                .all(|(i, &b)| b == stream_byte(k - 300 + i as u64))
        );
        let (first2, _) = read_all(s, &mut r2, seed.now);
        assert_eq!(first2, Some(pos2), "the other reader stays");

        // a cancelled rewind is answered, and its backlog goes
        let k = k - 300 - 65536;
        s.rewind(r1.id, k, seed.now);
        assert!(r1.rewinds.try_recv().is_err());
        assert!(s.runner.swarm(swarm).unwrap().store().backlog().is_some());
        s.cancel_rewind(r1.id, seed.now);
        assert!(r1.rewinds.try_recv().unwrap().result.is_err());
        assert!(s.runner.swarm(swarm).unwrap().store().backlog().is_none());

        // a removed swarm closes a waiting one
        s.rewind(r1.id, k, seed.now);
        assert!(r1.rewinds.try_recv().is_err());
        s.remove_swarm(swarm).unwrap();
        assert!(matches!(
            r1.rewinds.try_recv().unwrap().result,
            Err(ReadError::Closed)
        ));
    }
}
