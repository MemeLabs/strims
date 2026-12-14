// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The swarm controller ([`SwarmController`]) a [`Runner`] drives: one per
//! node, over all its swarms and peers, chosen by name from the [`registry`]
//! ([`SwarmControllerKind`]).
//!
//! [`Runner`]: crate::Runner

mod cx;
pub mod flow;
pub mod legacy;
pub mod pull;
pub mod registry;

use strims_base::path::PathSample;
use strims_base::time::Time;
use strims_binmap::Bin;

use crate::codec::{Announce, HavePace, PushRead, Stream};
use crate::meter_log::SwarmFacts;
use crate::runner::{PeerKey, SwarmKey};
use crate::store::RewindError;
use crate::tap::{TapEvent, TapLevel};

pub use crate::push_read::FrameMark;
pub use cx::{ControlWriter, Cx, Frame, Uplink};
pub use legacy::Legacy;

/// Decides what a node sends in each of its swarms, to whom and when.
pub trait SwarmController {
    // --- topology ---------------------------------------------------------

    /// A peer was added, with no channels and no upload weight
    /// ([`Cx::set_weight`]).
    fn peer_added(&mut self, cx: &mut Cx<'_>, peer: PeerKey);

    /// A peer was removed, after each of its channels closed.
    fn peer_removed(&mut self, cx: &mut Cx<'_>, peer: PeerKey);

    /// A swarm was added; its store may already hold chunks and a read
    /// position.
    fn swarm_added(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey);

    /// Whether the controller pushes in `swarm`, asked once as the swarm is
    /// added. While any swarm pushes, the runner runs its upload meter.
    fn pushes(&self, swarm: SwarmKey) -> bool;

    /// Whether the controller uses the coupled [`LoopMeter`](crate::loop_meter::LoopMeter),
    /// per-link unsent levels, and `PUSH_READ` reports by default.
    fn wants_loop_meter(&self) -> bool {
        false
    }

    /// A swarm was removed, after each of its channels closed.
    fn swarm_removed(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey);

    /// The channel of `peer` and `swarm` opened, before either handshake.
    fn channel_opened(&mut self, cx: &mut Cx<'_>, peer: PeerKey, swarm: SwarmKey);

    /// The channel closed. The runner closes the swarm's backlog where it was
    /// the swarm's last.
    fn channel_closed(&mut self, cx: &mut Cx<'_>, peer: PeerKey, swarm: SwarmKey);

    // --- what peers send --------------------------------------------------

    /// The node's upload as the runner measures it, before each frame from a
    /// peer and each tick; `None` while no swarm pushes.
    fn uplink(&mut self, cx: &mut Cx<'_>, up: Option<&Uplink>);

    /// A channel payload from `peer` for `swarm` begins; `frame` is `Some`
    /// while PUSH_READs are on.
    fn payload_begins(
        &mut self,
        cx: &mut Cx<'_>,
        peer: PeerKey,
        swarm: SwarmKey,
        frame: Option<FrameMark>,
    );

    /// A message from `peer` on its channel for `swarm`; an error breaks the
    /// frame.
    fn message(
        &mut self,
        cx: &mut Cx<'_>,
        peer: PeerKey,
        swarm: SwarmKey,
        msg: Incoming<'_>,
    ) -> Result<Heard, ControlError>;

    /// The frame from `peer` was handled: `whole` unless a message broke it
    /// and the rest was dropped.
    fn frame_end(&mut self, cx: &mut Cx<'_>, peer: PeerKey, whole: bool);

    // --- the store --------------------------------------------------------

    /// The swarm's store took chunks or reset, each event once, in the
    /// store's order.
    fn stored(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey, ev: StoreEvent);

    /// A local write into the swarm ended; its chunks have reached
    /// [`stored`](Self::stored).
    fn publish_end(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey);

    // --- measurements -----------------------------------------------------

    /// A round trip of the link to `peer`, one per probe echo the driver
    /// measures.
    fn path_sample(&mut self, cx: &mut Cx<'_>, peer: PeerKey, sample: &PathSample);

    // --- local readers ----------------------------------------------------

    /// A local reader of `swarm` wants the chunks from `chunk` on, which the
    /// store lacks: open a backlog ([`Cx::open_backlog`]) and fetch them.
    fn rewind(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey, chunk: Bin) -> Result<(), RewindError>;

    /// Stops fetching the swarm's backlog and closes it ([`Cx::close_backlog`]).
    fn cancel_rewind(&mut self, cx: &mut Cx<'_>, swarm: SwarmKey);

    // --- time -------------------------------------------------------------

    /// Every [`Runner::handle_timeout`](crate::Runner::handle_timeout), before
    /// the tick.
    fn timeout(&mut self, cx: &mut Cx<'_>);

    /// The runner's tick, every [`TICK_INTERVAL`](crate::TICK_INTERVAL) while a
    /// channel runs, after [`uplink`](Self::uplink).
    fn tick(&mut self, cx: &mut Cx<'_>);

    /// When the controller wants [`timeout`](Self::timeout) next, if before the
    /// next tick.
    fn poll_timeout(&self) -> Option<Time>;

    // --- output -----------------------------------------------------------

    /// Whether `peer` is in a write cycle: the driver asks for frames while it
    /// is.
    fn wants_write(&self, peer: PeerKey) -> bool;

    /// Fills one frame for [`Frame::peer`]; a frame left empty ends the write
    /// cycle until the next [`Cx::transmit`].
    fn write(&mut self, frame: &mut Frame<'_, '_>);

    // --- reports ----------------------------------------------------------

    /// Data decided for each of the runner's peers and not yet written, in key
    /// order. Asked only while some swarm pushes.
    fn queued(&mut self, now: Time, report: &mut dyn FnMut(PeerKey, Queued));

    /// What the controller knew of `chunk`, of a DATA `peer` sent in `swarm`,
    /// as it arrived, for the upload meter.
    fn received(&self, peer: PeerKey, swarm: SwarmKey, chunk: Bin) -> Received;

    /// What the channel carries, for the upload meter's tick.
    fn channel_report(&self, peer: PeerKey, swarm: SwarmKey) -> ChannelReport;

    /// The swarm's facts for the upload meter's tick, with its per-stream lists
    /// where `streams_too`.
    fn meter_facts(
        &mut self,
        _now: Time,
        _swarm: SwarmKey,
        _streams_too: bool,
    ) -> Option<SwarmFacts> {
        None
    }

    /// The swarm's stream rate as the controller measures it: bytes a second
    /// of every stream's chunks, by the source's clock, without push
    /// overhead; `None` until measured, and while the controller keeps no
    /// state of the swarm.
    fn stream_rate(&self, _swarm: SwarmKey) -> Option<f64> {
        None
    }

    // --- settings ---------------------------------------------------------

    /// Turns PUSH_READs on or off (off at first).
    fn set_push_read(&mut self, _on: bool) {}

    /// What the controller's tap reports (off at first).
    fn set_tap(&mut self, _level: TapLevel) {}

    /// Hands the tap events to `f` in order; returns how many were dropped
    /// since the last call.
    fn drain_tap(&mut self, _f: &mut dyn FnMut(TapEvent)) -> u64 {
        0
    }
}

/// A message from a peer; each variant is the [`codec`](crate::codec) message
/// of its name.
#[derive(Clone, Debug)]
pub enum Incoming<'m> {
    /// The peer's HANDSHAKE, with its live window in chunks (never 0).
    Handshake { live_window: u32 },
    /// The peer lacks our HANDSHAKE.
    Restart,
    /// A DATA, which the runner verified and stored, or dropped.
    Data(DataIn),
    /// The peer stores every chunk of the bin.
    Have(Bin),
    /// The peer asks for the chunks of the bin.
    Request(Bin),
    /// The peer withdraws its want of the chunks of the bin: a request, or
    /// a push it expected.
    Cancel(Bin),
    /// The peer answers no new request until it unchokes.
    Choke,
    /// The peer answers requests again.
    Unchoke,
    /// The peer asks for a PONG of the nonce.
    Ping(u64),
    /// The peer's PONG, of the nonce it echoes.
    Pong(u64),
    /// The peer asks us to push `stream` from chunk `bin` on.
    StreamRequest { stream: Stream, bin: Bin },
    /// The peer ends its subscription to the stream, or its request for one.
    StreamCancel(Stream),
    /// The peer pushes us `stream` from chunk `bin` on.
    StreamOpen { stream: Stream, bin: Bin },
    /// The peer doesn't push us the stream.
    StreamClose(Stream),
    /// The peer's report, or (empty) its ask for ours.
    Announce(Announce<'m>),
    /// The pace the peer asks of our HAVEs to it.
    HavePace(HavePace),
    /// How the peer read the units we pushed to it.
    PushRead(PushRead),
}

/// A DATA from a peer, after the runner handled it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataIn {
    /// The chunks it held; a stale or invalid one's bin is as the peer sent
    /// it ([`peer_bin_ok`](crate::peer_bin_ok)).
    pub bin: Bin,
    /// The time the sender stamped it with, by its clock.
    pub sent_at: Time,
    /// The first chunk the store stored before it arrived: its window's
    /// start, or its backlog's while one is open.
    pub store_from: Bin,
    /// What became of it.
    pub fate: DataFate,
}

/// What became of a DATA.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataFate {
    /// Behind the store's window (and backlog) or the verifier's ring: dropped.
    Stale,
    /// It failed verification: dropped.
    Invalid,
    /// Verified and stored: `new` where it brought chunks the store lacked,
    /// `signed` the time its integrity unit was signed, where known.
    Stored { new: bool, signed: Option<Time> },
}

/// What a controller made of a message: the runner counts what it refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    /// Taken, or ignored as the protocol allows.
    Taken,
    /// Refused as out of bounds or out of place
    /// ([`ChannelMetrics::rejected`](crate::ChannelMetrics::rejected)).
    Refused,
    /// A STREAM_OPEN the controller takes no push from: it crossed our
    /// STREAM_CANCEL, or its position has passed.
    Stale,
}

/// An error a message raises, which breaks the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ControlError {
    /// A stream at or past the swarm's `stream_count`.
    #[error("stream {0} out of range")]
    InvalidStream(Stream),
}

/// What a swarm's store did ([`SwarmController::stored`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreEvent {
    /// A newer epoch: the store, the verifier and every channel's handshake
    /// start over.
    Reset,
    /// The store took the chunks of the bin, with data or data-less
    /// ([`Buffer::has_dataless`](crate::store::Buffer::has_dataless)).
    Stored(Bin),
}
/// Data decided for a peer and not yet written
/// ([`SwarmController::queued`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Queued {
    /// Some is queued.
    pub any: bool,
    /// Some would be written now, were the link to take it.
    pub sendable: bool,
    /// Some is pushed ([`DataClass::Push`]).
    pub pushes: bool,
}

/// What the controller knew of a chunk a peer sent as it arrived
/// ([`SwarmController::received`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Received {
    /// The node had a REQUEST for it open with the peer.
    pub requested: bool,
    /// The node takes, or asked to take, the chunk's stream from the peer,
    /// from this chunk or an earlier one.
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
    /// The frame has no room for it; on an empty frame only a narrower bin
    /// fits.
    Full,
    /// It can't be sent: no channel, a chunk not held with data in the
    /// window, or a bin across munros under Merkle trees.
    Unwritable,
}

/// What [`Frame::payload`] wrote.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Payload {
    /// The payload's bytes, its channel header included; 0 when nothing
    /// was written.
    pub bytes: usize,
    /// The writer returned [`NotEnoughSpace`](crate::codec::Error::NotEnoughSpace):
    /// write nothing more into this frame.
    pub full: bool,
}

/// Which registered controller a node's runner holds; its text form is its
/// name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwarmControllerKind(&'static str);

impl SwarmControllerKind {
    /// The legacy controller ([`Legacy`]), the default.
    pub const LEGACY: SwarmControllerKind = SwarmControllerKind(registry::LEGACY);

    /// The closed-loop controller (`flow`), every real node's
    /// (`NodeConfig::new`).
    pub const FLOW: SwarmControllerKind = SwarmControllerKind(registry::FLOW);

    /// The kind of the registered controller `name`, if there is one.
    pub fn from_name(name: &str) -> Option<SwarmControllerKind> {
        registry::name(name).map(SwarmControllerKind)
    }

    /// Its name in the [`registry`].
    pub fn name(&self) -> &'static str {
        self.0
    }

    /// A kind the registry needn't have, for tests; no runner holds one.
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

/// The runner's controller, legacy apart for
/// [`Runner::legacy`](crate::Runner::legacy).
pub(crate) enum Control {
    Legacy(Box<Legacy>),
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

    /// Every registered name parses to its kind and reaches a runner; other
    /// names are refused.
    #[test]
    fn a_controllers_name_reaches_the_runner() {
        use super::{SwarmControllerKind, registry};
        assert_eq!(SwarmControllerKind::default(), SwarmControllerKind::LEGACY);
        assert_eq!(SwarmControllerKind::LEGACY.name(), "legacy");
        assert_eq!(SwarmControllerKind::FLOW.name(), "flow");
        assert_eq!(
            SwarmControllerKind::from_name("flow"),
            Some(SwarmControllerKind::FLOW)
        );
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
