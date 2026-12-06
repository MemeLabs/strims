// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A node's swarm controller ([`SwarmController`]): one per [`Runner`], of
//! however many swarms and peers, deciding everything the node sends, to
//! whom and when. These docs, the [`codec`]'s message docs and the
//! [`Runner`]'s driver contract are all a controller's designer needs.
//!
//! # Who does what
//!
//! The runner is the mechanism; the controller is the policy.
//!
//! The runner keeps the peers and their channels (one per peer and swarm),
//! decodes every frame, checks each channel's handshake and the stream's
//! epoch, verifies data and stores it, counts every message both ways, and
//! measures the node's upload ([`Uplink`]). It writes nothing of its own: a
//! frame holds what the controller writes into it ([`Frame`]).
//!
//! The controller decides, in every swarm, what to ask of whom (REQUEST,
//! CANCEL, STREAM_REQUEST, STREAM_CANCEL), what to tell whom (HAVE and the
//! rest of the control messages), what data to send whom and in what order,
//! when each peer's next write cycle starts, each peer's share of the node's
//! uplink ([`Event::QosWeight`](crate::Event::QosWeight)), and where a
//! swarm's local readers start reading.
//!
//! # The calls
//!
//! Every call carries a context ([`Cx`]): the time, the node's one rng, read
//! views of the swarms and peers, the outputs, and the few operations a
//! controller may make on a swarm's store. The runner makes the calls in
//! this order within each of its own:
//!
//! - **Topology.** [`peer_added`](SwarmController::peer_added) and
//!   [`swarm_added`](SwarmController::swarm_added) as the driver adds them;
//!   [`channel_opened`](SwarmController::channel_opened) once the channel is
//!   in the runner's views. [`channel_closed`](SwarmController::channel_closed)
//!   after it left them, and before the peer or swarm goes:
//!   [`peer_removed`](SwarmController::peer_removed) and
//!   [`swarm_removed`](SwarmController::swarm_removed) come after each of
//!   their channels closed.
//! - **A frame from a peer.** [`uplink`](SwarmController::uplink) first; for
//!   each channel payload in it, [`payload_begins`](SwarmController::payload_begins)
//!   and then [`message`](SwarmController::message) for each of its
//!   messages, in order, with [`stored`](SwarmController::stored) between
//!   them as the store takes what a message brought; then
//!   [`frame_end`](SwarmController::frame_end), also when a message broke
//!   the protocol and the rest of the frame was dropped.
//! - **A local write.** [`stored`](SwarmController::stored) for each
//!   chunk the driver published, then
//!   [`publish_end`](SwarmController::publish_end).
//! - **Time.** [`timeout`](SwarmController::timeout) at every
//!   [`Runner::handle_timeout`]; when the runner's tick is due,
//!   [`uplink`](SwarmController::uplink) and then
//!   [`tick`](SwarmController::tick), every [`TICK_INTERVAL`] while a channel
//!   runs.
//! - **Output.** [`write`](SwarmController::write) for each frame the
//!   driver asks for while [`wants_write`](SwarmController::wants_write).
//! - **Local readers.** [`rewind`](SwarmController::rewind) and
//!   [`cancel_rewind`](SwarmController::cancel_rewind) as the driver asks.
//! - **Reports.** While any swarm pushes
//!   ([`pushes`](SwarmController::pushes)), for the upload meter: the
//!   runner reads [`queued`](SwarmController::queued) after each frame from
//!   a peer, each frame it writes, each local write and each
//!   [`Runner::handle_timeout`]; [`received`](SwarmController::received)
//!   for each chunk of a DATA in a swarm that pushes when the upload meter
//!   keeps it; and [`channel_report`](SwarmController::channel_report) and
//!   [`meter_facts`](SwarmController::meter_facts) at the upload meter's
//!   tick.
//!
//! # What the runner guarantees
//!
//! - **Checked input.** A message reaches
//!   [`message`](SwarmController::message) decoded, its bins below
//!   [`MAX_BIN`](crate::MAX_BIN) and within the codec's bounds, on a channel
//!   that exists. A HANDSHAKE's options passed
//!   [`validate_handshake`](crate::channel::validate_handshake), and any
//!   newer epoch it carried reset the store first. A DATA, INTEGRITY or
//!   SIGNED_INTEGRITY is the runner's: a DATA arrives handled, verified and
//!   stored or found stale or invalid ([`DataIn`]), and only after the
//!   channel's handshake.
//! - **Store events in order.** Every chunk the store takes, and every
//!   reset, reaches [`stored`](SwarmController::stored) once and in the
//!   store's order ([`Swarm::poll_event`]: a reset first, then chunks in
//!   ascending order), before anything that follows it. What a controller
//!   changes of a store through [`Cx`] reaches its readers, and `stored`,
//!   as its call returns.
//! - **Writes with room.** [`write`](SwarmController::write) is called only
//!   while [`wants_write`](SwarmController::wants_write) holds for the peer,
//!   with room in the frame for one chunk and its integrity messages.
//! - **Ticks.** Every [`TICK_INTERVAL`] while any channel runs, at the
//!   earliest of the tick and [`poll_timeout`](SwarmController::poll_timeout).
//! - **One rng.** [`Cx::rng`] is the runner's, seeded by the driver: fork a
//!   child from it ([`strims_base::rng::fork`]) at a point the inputs fix,
//!   such as a swarm's first channel.
//!
//! # What a controller keeps to
//!
//! - **Sans-IO.** No clock, I/O or threads: the time is [`Cx::now`].
//! - **Deterministic.** Randomness from [`Cx::rng`] alone; iteration in an
//!   order the inputs fix (`BTreeMap`, `IndexMap`, `slotmap` maps), never a
//!   hash map's; the same inputs give the same outputs on every target,
//!   `wasm32` included.
//! - **Bounded.** Memory and work per peer and per message are bounded
//!   whatever a peer sends, each bound documented where it is declared. No
//!   allocation per chunk on hot paths.
//! - **Peers lie.** A decision that ranks or trusts a peer rests on what
//!   this node measures ([`Cx::path`], [`Cx::useful_rate`]) or on an
//!   aggregate of others' observations, never on the peer's claim about
//!   itself. One peer's behaviour must not stall service to others.
//! - **Protocol duties.** A channel's first payload to the peer carries our
//!   HANDSHAKE ([`Swarm::handshake_options`]), and so does the first after
//!   a RESTART from it, followed by HAVEs of what the store holds. Each
//!   PING gets its PONG. Data goes through [`Frame::data`] alone. Every bin
//!   sent fits [`crate::peer_bin_ok`].
//! - **Readers.** A swarm's local readers read nothing until the controller
//!   sets the first read position ([`Cx::set_offset`]).
//!
//! # Keys and time
//!
//! A peer is its [`PeerKey`], a swarm its [`SwarmKey`]: opaque, ordered,
//! `Copy` keys, not reused while the runner lives. A channel is a
//! `(peer, swarm)` pair. [`Cx::now`] is the driver's clock, never earlier
//! than an earlier call's; the runner's [`TICK_INTERVAL`] is its own.
//!
//! # How a controller is judged
//!
//! A controller is closed-loop: what it sends changes what it hears. It is
//! judged on whole swarms by the controller bench (`hack/controller-bench`),
//! never by replaying another controller's inputs.
//!
//! # Choosing one
//!
//! A controller is a line in the [`registry`], under its name. A node's
//! runner holds the one its [`SwarmControllerKind`] names
//! ([`Runner::with_controller`]), [`Legacy`] by default: strims-node-core's
//! `NodeConfig::swarm_controller`, which strims-sim's
//! `STRIMS_SIM_CONTROLLER` and the testbed nodes' `--controller` set.
//!
//! [`Runner`]: crate::Runner
//! [`Runner::with_controller`]: crate::Runner::with_controller
//! [`Runner::handle_timeout`]: crate::Runner::handle_timeout
//! [`codec`]: crate::codec
//! [`Swarm::poll_event`]: crate::Swarm::poll_event
//! [`Swarm::handshake_options`]: crate::Swarm::handshake_options
//! [`TICK_INTERVAL`]: crate::TICK_INTERVAL

mod cx;
pub mod legacy;
pub mod registry;

use strims_base::path::PathSample;
use strims_base::time::Time;
use strims_binmap::Bin;

use crate::codec::{Announce, HavePace, PushRead, Stream};
use crate::meter_log::SwarmFacts;
use crate::runner::{PeerKey, SwarmKey};
use crate::store::RewindError;
use crate::tap::{TapEvent, TapLevel};

pub use crate::channel::MeteredWriter;
pub use crate::push_read::FrameMark;
pub use cx::{Cx, Frame, Uplink};
pub use legacy::Legacy;

/// A node's swarm controller (see the [module docs](self)).
pub trait SwarmController {
    // --- topology ---------------------------------------------------------

    /// A peer came. The runner has set no upload weight for it: set one
    /// ([`Cx::set_weight`]) before the driver's writer carries its data.
    fn peer_added(&mut self, cx: &mut Cx<'_>, peer: PeerKey);

    /// A peer went, after each of its channels closed.
    fn peer_removed(&mut self, cx: &mut Cx<'_>, peer: PeerKey);

    /// A swarm came, with no channels.
    fn swarm_added(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey);

    /// Whether the controller pushes in `swarm`: sends data unasked to the
    /// peers subscribed to its streams. Asked once, as the swarm comes
    /// (after [`swarm_added`](Self::swarm_added)), and fixed for its life.
    /// While any swarm pushes the runner runs its upload meter, gives
    /// [`uplink`](Self::uplink) its readings and asks
    /// [`queued`](Self::queued); in a swarm that pushes it asks
    /// [`received`](Self::received) of each DATA and
    /// [`channel_report`](Self::channel_report) of each channel.
    fn pushes(&self, swarm: SwarmKey) -> bool;

    /// A swarm went, after each of its channels closed. [`Cx::swarm`] no
    /// longer has it.
    fn swarm_removed(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey);

    /// The channel of `peer` and `swarm` opened: the peer's handshake is
    /// still to come, and ours to go.
    fn channel_opened(&mut self, cx: &mut Cx<'_>, peer: PeerKey, swarm: SwarmKey);

    /// The channel closed: nothing more goes to it or comes from it. Where
    /// it was the swarm's last, nothing is left to fetch the swarm's
    /// backlog, which the runner closes.
    fn channel_closed(&mut self, cx: &mut Cx<'_>, peer: PeerKey, swarm: SwarmKey);

    // --- what peers send --------------------------------------------------

    /// The node's upload as the runner measures it, before each frame from a
    /// peer and before each tick; `None` while no swarm pushes
    /// ([`pushes`](Self::pushes)), when the runner runs no upload meter.
    fn uplink(&mut self, cx: &mut Cx<'_>, up: Option<&Uplink>);

    /// A channel payload from `peer` for `swarm` begins: its messages follow.
    /// `frame` marks the frame it came in, while PUSH_READs are on
    /// ([`set_push_read`](Self::set_push_read)).
    fn payload_begins(
        &mut self,
        cx: &mut Cx<'_>,
        peer: PeerKey,
        swarm: SwarmKey,
        frame: Option<FrameMark>,
    );

    /// A message from `peer` on its channel for `swarm`. An error breaks
    /// the frame: the runner drops the rest of it and the driver stops the
    /// peer's channels.
    fn message(
        &mut self,
        cx: &mut Cx<'_>,
        peer: PeerKey,
        swarm: SwarmKey,
        msg: Incoming<'_>,
    ) -> Result<Heard, ControlError>;

    /// The frame from `peer` was handled: `whole` unless a message broke the
    /// protocol and the rest of the frame was dropped.
    fn frame_end(&mut self, cx: &mut Cx<'_>, peer: PeerKey, whole: bool);

    // --- the store --------------------------------------------------------

    /// The swarm's store took chunks, or reset ([`StoreEvent`]).
    fn stored(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey, ev: StoreEvent);

    /// A local write into the swarm (the driver's
    /// [`Runner::write`](crate::Runner::write) or
    /// [`Runner::swarm_mut`](crate::Runner::swarm_mut)) ended: every chunk it
    /// stored has reached [`stored`](Self::stored).
    fn publish_end(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey);

    // --- measurements -----------------------------------------------------

    /// A round trip of the link to `peer` ([`Runner::on_path_sample`]).
    ///
    /// [`Runner::on_path_sample`]: crate::Runner::on_path_sample
    fn path_sample(&mut self, cx: &mut Cx<'_>, peer: PeerKey, sample: &PathSample);

    // --- local readers ----------------------------------------------------

    /// A local reader of `swarm` wants the chunks from `chunk` on, which are
    /// before the store's window or in a part of it the store no longer
    /// holds. Fetch them: open (or extend) the store's backlog with
    /// [`Cx::open_backlog`], from `chunk` or from an earlier chunk, and
    /// request its chunks from peers that hold them. Return
    /// [`RewindError::Unavailable`] when no peer can be asked for them. A
    /// backlog already open from `chunk` or earlier needs nothing.
    ///
    /// The runner tells the reader [`Rewind::Pending`](crate::Rewind::Pending)
    /// while a backlog is open, and moves it once none is.
    fn rewind(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey, chunk: Bin) -> Result<(), RewindError>;

    /// Stops fetching the swarm's backlog ([`Cx::close_backlog`]).
    fn cancel_rewind(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey);

    // --- time -------------------------------------------------------------

    /// Every [`Runner::handle_timeout`](crate::Runner::handle_timeout), the
    /// tick's or not, before the tick.
    fn timeout(&mut self, cx: &mut Cx<'_>);

    /// The runner's tick, every [`TICK_INTERVAL`](crate::TICK_INTERVAL)
    /// while a channel runs, after [`uplink`](Self::uplink). Each swarm's
    /// local readers hear of what the tick changed in its store
    /// ([`Cx::set_offset`], [`Cx::skip_to`]) as it returns.
    fn tick(&mut self, cx: &mut Cx<'_>);

    /// When the controller wants [`timeout`](Self::timeout) next, if before
    /// the next tick.
    fn poll_timeout(&self) -> Option<Time>;

    // --- output -----------------------------------------------------------

    /// Whether `peer` is in a write cycle: the driver asks for frames
    /// ([`write`](Self::write)) while it is. A cycle starts with
    /// [`Cx::transmit`].
    fn wants_write(&self, peer: PeerKey) -> bool;

    /// Fills one frame for the frame's peer ([`Frame::peer`]). A frame left
    /// empty tells the driver to wait for the next [`Cx::transmit`]: end the
    /// write cycle ([`wants_write`](Self::wants_write) false), or start
    /// another later.
    fn write(&mut self, frame: &mut Frame<'_, '_>);

    // --- reports ----------------------------------------------------------

    /// Data decided for each peer and not yet written, as of `now`: one
    /// call to `report` for each of the runner's peers ([`Cx::peers`]), in
    /// key order. The upload meter reads it as whether the node holds data
    /// back: one that has none to send leaves its uplink idle.
    fn queued(&mut self, now: Time, report: &mut dyn FnMut(PeerKey, Queued));

    /// What the controller knew of `chunk`, of a DATA `peer` sent in
    /// `swarm`, as it arrived ([`Received`]), for the upload meter's
    /// [`MeterInput::Pushed`](crate::meter_log::MeterInput::Pushed). Asked
    /// only in swarms that push, before the DATA reaches
    /// [`message`](Self::message).
    fn received(&self, peer: PeerKey, swarm: SwarmKey, chunk: Bin) -> Received;

    /// What the channel carries, for the upload meter's tick
    /// ([`ChannelReport`]). Asked of each channel of a swarm that pushes.
    fn channel_report(&self, peer: PeerKey, swarm: SwarmKey) -> ChannelReport;

    /// The swarm's facts for the upload meter's tick, `streams_too` with its
    /// per-stream lists ([`SwarmFacts`]). Asked in key order of the swarms
    /// with channels, and not of those after the first whose facts the meter
    /// needs, where it reads only one. `None`: none.
    fn meter_facts(
        &mut self,
        _now: Time,
        _swarm: SwarmKey,
        _streams_too: bool,
    ) -> Option<SwarmFacts> {
        None
    }

    // --- settings ---------------------------------------------------------

    /// PUSH_READs on or off (off at first;
    /// [`Runner::set_push_read`](crate::Runner::set_push_read)): with them
    /// on, the node tells the peers that push to it how it read their pushes
    /// ([`codec::PushRead`]) and keeps what its own pushes' receivers report
    /// ([`Cx::push_read`]); off, it sends none and keeps none.
    fn set_push_read(&mut self, _on: bool) {}

    /// What the controller's tap reports (off at first): see [`TapEvent`].
    fn set_tap(&mut self, _level: TapLevel) {}

    /// Hands the controller's tap events to `f`, in order, and returns how
    /// many its bounds dropped since the last call.
    fn drain_tap(&mut self, _f: &mut dyn FnMut(TapEvent)) -> u64 {
        0
    }
}

/// A message from a peer, as [`SwarmController::message`] takes it. Each
/// variant is the [`codec`] message of its name.
#[derive(Clone, Debug)]
pub enum Incoming<'m> {
    /// The peer's HANDSHAKE, with its live window in chunks (0 where it gave
    /// none). Data may flow from now on.
    Handshake {
        live_window: u32,
    },
    Restart,
    Data(DataIn),
    Have(Bin),
    Request(Bin),
    Cancel(Bin),
    Choke,
    Unchoke,
    Ping(u64),
    Pong(u64),
    StreamRequest {
        stream: Stream,
        bin: Bin,
    },
    StreamCancel(Stream),
    StreamOpen {
        stream: Stream,
        bin: Bin,
    },
    StreamClose(Stream),
    Announce(Announce<'m>),
    HavePace(HavePace),
    PushRead(PushRead),
}

/// A DATA from a peer, after the runner handled it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataIn {
    pub bin: Bin,
    /// The time the sender stamped it with, by its clock.
    pub sent_at: Time,
    /// The first chunk the store stored before it arrived: its window's
    /// start, or its backlog's while one is open.
    pub store_from: Bin,
    pub fate: DataFate,
}

/// What became of a DATA.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataFate {
    /// Behind the store's window or the verifier's ring: dropped unstored.
    Stale,
    /// It failed verification: dropped.
    Invalid,
    /// Verified and stored: `new` where it brought chunks the store lacked,
    /// `signed` the time its integrity unit was signed, where known. The
    /// store's events for it came first ([`SwarmController::stored`]).
    Stored { new: bool, signed: Option<Time> },
}

/// What a controller made of a message: the runner counts what it refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    Taken,
    /// Refused as out of bounds or out of place
    /// ([`ChannelMetrics::rejected`](crate::ChannelMetrics::rejected)).
    Refused,
    /// A STREAM_OPEN from a position already passed
    /// ([`ChannelMetrics::stale_stream_open`](crate::ChannelMetrics::stale_stream_open)).
    Stale,
}

/// An error a message raises: the frame breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ControlError {
    #[error("stream {0} out of range")]
    InvalidStream(Stream),
}

/// What a swarm's store did ([`SwarmController::stored`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreEvent {
    /// A newer epoch: the store, the verifier and every channel's
    /// handshake start over. Chunks follow from the new stream's start.
    Reset,
    /// The store took the chunks of the bin: verified data from a peer, a
    /// local write, or data-less chunks an integrity unit's signature
    /// declared.
    Stored(Bin),
}

/// Data decided for a peer and not yet written
/// ([`SwarmController::queued`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Queued {
    /// Some is queued.
    pub any: bool,
    /// Some would be written now, were the link to take it: none of the
    /// controller's own pacing holds it.
    pub sendable: bool,
    /// Some is pushed: data that goes unasked to a peer subscribed to its
    /// stream.
    pub pushes: bool,
}

/// What the controller knew of a chunk a peer sent as it arrived
/// ([`SwarmController::received`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Received {
    /// The node had a REQUEST for it open with the peer.
    pub requested: bool,
    /// The node takes, or asked to take, the chunk's stream from the peer
    /// (a STREAM_REQUEST to it, or a STREAM_OPEN from it) from this chunk
    /// or an earlier one.
    pub subscribed: bool,
}

/// What a channel carries ([`SwarmController::channel_report`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChannelReport {
    /// The streams the peer subscribes to from us ...
    pub takes: usize,
    /// ... and those we take from it.
    pub gives: usize,
    /// Chunks decided for it and not yet written: pushes ...
    pub queued_push: u64,
    /// ... and answers to its requests.
    pub queued_answer: u64,
}

/// How a DATA goes ([`Frame::data`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataClass {
    /// Unasked, to a peer subscribed to its stream.
    Push,
    /// Answering a request.
    Answer,
}

/// What [`Frame::data`] wrote.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DataWritten {
    /// The frame bytes it took: its channel payload, and the frame's header
    /// where it is the frame's first data.
    pub bytes: u64,
    /// Of those, its channel payload's: the channel header, the integrity
    /// messages and the DATA.
    pub payload: usize,
    /// Of those, the integrity messages' and the DATA's.
    pub messages: usize,
}

/// Why [`Frame::data`] wrote nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataError {
    /// The frame has no room for it: a smaller bin may fit, or the next
    /// frame.
    Full,
    /// The store can't send it: no channel, a chunk it no longer holds, or
    /// one without data (an integrity unit's data-less chunks are never
    /// sent).
    Unwritable,
}

/// What [`Frame::payload`] wrote.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Payload {
    /// The payload's bytes, its channel header included; 0 when nothing
    /// was written.
    pub bytes: usize,
    /// The frame has no room left: write nothing more into it.
    pub full: bool,
}

/// Which controller a node's runner holds: a name in the [`registry`],
/// [`LEGACY`](Self::LEGACY) by default. Its text form is the name, which
/// [`FromStr`](std::str::FromStr) reads back, refusing a name the registry
/// lacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwarmControllerKind(&'static str);

impl SwarmControllerKind {
    /// The legacy controller ([`Legacy`]), the default.
    pub const LEGACY: SwarmControllerKind = SwarmControllerKind(registry::LEGACY);

    /// The kind of the registered controller `name`, if there is one.
    pub fn from_name(name: &str) -> Option<SwarmControllerKind> {
        registry::name(name).map(SwarmControllerKind)
    }

    /// Its name in the [`registry`].
    pub fn name(&self) -> &'static str {
        self.0
    }

    /// A kind named `name` that the registry needn't have, which no runner
    /// holds ([`Runner::with_controller`] panics on it): what the tests of
    /// a node's metrics' readers take for another controller than the
    /// legacy one.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn unregistered(name: &'static str) -> SwarmControllerKind {
        SwarmControllerKind(name)
    }
}

impl Default for SwarmControllerKind {
    fn default() -> Self {
        SwarmControllerKind::LEGACY
    }
}

impl std::fmt::Display for SwarmControllerKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::str::FromStr for SwarmControllerKind {
    type Err = String;

    /// The kind of the registered controller `name`, or an error naming
    /// the registered ones.
    fn from_str(name: &str) -> Result<SwarmControllerKind, String> {
        SwarmControllerKind::from_name(name).ok_or_else(|| {
            let names: Vec<&str> = registry::names().collect();
            format!(
                "{name:?} names no swarm controller (the registry's: {})",
                names.join(", ")
            )
        })
    }
}

/// The runner's one controller: legacy apart, so the runner can hand out
/// its own surface ([`Runner::legacy`](crate::Runner::legacy)).
pub(crate) enum Control {
    Legacy(Box<Legacy>),
    #[expect(dead_code, reason = "the registry holds no other controller yet")]
    Other(Box<dyn SwarmController + Send>),
}

impl std::fmt::Debug for Control {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Control::Legacy(l) => f.debug_tuple("Legacy").field(l).finish(),
            Control::Other(_) => f.write_str("Other"),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::path::{Path, PathBuf};

    /// Every `.rs` file under `dir` but the legacy controller's
    /// (`legacy.rs`, and anything under a `legacy` directory).
    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if name != "legacy" {
                    sources(&path, out);
                }
            } else if name.ends_with(".rs") && name != "legacy.rs" {
                out.push(path);
            }
        }
    }

    /// The `legacy_` methods of [`super::Cx`] and [`super::Uplink`] reach
    /// the runner's state past the interface: only the legacy controller
    /// calls them.
    #[test]
    fn only_the_legacy_controller_reaches_past_the_interface() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/swarm_controller");
        let mut files = Vec::new();
        sources(&dir, &mut files);
        assert!(files.iter().any(|f| f.ends_with("cx.rs")), "{files:?}");
        let call = [".", "legacy_"].concat();
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            for (i, line) in text.lines().enumerate() {
                assert!(
                    !line.contains(&call),
                    "{}:{} calls a legacy_ method: {line}",
                    f.display(),
                    i + 1
                );
            }
        }
    }

    /// Every registered name reads back as its kind, and a runner made
    /// with it holds it; a name the registry lacks is refused, the error
    /// naming the registered ones.
    #[test]
    fn a_controllers_name_reaches_the_runner() {
        use super::{SwarmControllerKind, registry};
        assert_eq!(SwarmControllerKind::default(), SwarmControllerKind::LEGACY);
        assert_eq!(SwarmControllerKind::LEGACY.name(), "legacy");
        let mut seen = 0;
        for name in registry::names() {
            let kind: SwarmControllerKind = name.parse().unwrap();
            assert_eq!(kind.name(), name);
            assert_eq!(kind.to_string(), name);
            let runner = crate::Runner::with_controller(strims_base::rng::det_rng(1), kind);
            assert_eq!(runner.controller(), kind);
            assert_eq!(
                runner.legacy().is_some(),
                kind == SwarmControllerKind::LEGACY
            );
            seen += 1;
        }
        assert!(seen >= 1);
        for bad in ["bogus", "", "Legacy", " legacy"] {
            let e = bad.parse::<SwarmControllerKind>().unwrap_err();
            assert!(e.contains("legacy"), "{bad:?}: {e}");
            assert_eq!(SwarmControllerKind::from_name(bad), None, "{bad:?}");
        }
    }
}
