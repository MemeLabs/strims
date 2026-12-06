// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Sans-IO PPSPP (RFC 7574) for live streams: the v2 wire format, content
//! integrity, the live chunk store, and a multi-peer runner with pull and
//! push/pull scheduling under a per-channel request window.
//!
//! The crate does no I/O, spawns nothing and reads no clock. A driver feeds
//! it frames and time and drains frames and events, so the same code runs
//! natively, in wasm and under deterministic simulation.
//!
//! # Modules
//!
//! - [`codec`]: the wire format. Decoding yields borrowed
//!   [`codec::Message`] views; encoders write into caller buffers.
//! - [`merkle`]: the hash tree.
//! - [`integrity`]: Merkle, sign-all and no content integrity, with ed25519
//!   or no live signatures.
//! - [`store`]: the preallocated live-window chunk buffer and its
//!   non-blocking readers.
//! - [`Swarm`] owns a stream's store, verifier and [`Epoch`]; a [`Writer`]
//!   publishes into it; [`SwarmId`], [`Uri`] and [`SwarmOptions`] name and
//!   configure it.
//! - [`Runner`]: swarms, peers and their channels behind keys; the driver
//!   surface.
//! - [`swarm_controller`]: what a node sends, to whom and when, behind
//!   [`SwarmController`]; [`swarm_controller::registry`] names the
//!   controllers, and [`Legacy`] is the default.
//! - [`channel`]: handshake validation and per-message counters.
//! - [`scheduler_peer`]: [`Legacy`]'s per-swarm pull scheduler, and in
//!   [`scheduler_peer::push`] the push/pull hybrid selected by [`PushMode`].
//! - [`controller`]: the per-channel request window, [`ledbat`] (RFC 6817).
//! - [`answer_gate`]: a hybrid node's answers to requests from the uplink
//!   its pushes leave.
//! - [`route`]: a hybrid node's requests to whoever is expected to deliver
//!   first.
//! - [`upload_meter`]: a hybrid node's upload, and the one meter of its
//!   capacity that its role and its driver's kind pick ([`UploadMeterKind`]).
//! - [`meter_obs`]: what an upload meter observes of a node's links,
//!   [`looped_meter`]: a meter that reads them through a looped transformer
//!   of hand-written weights, and [`uplink_meter`]: one that computes the
//!   second of those nets' program as plain arithmetic over what it keeps of
//!   the links.
//! - [`meter_log`]: what a node's upload meter takes, logged and replayed,
//!   and [`candidate_meter`]: what a meter proposed for every node is to do
//!   with it.
//! - [`push_read`]: how a child read the units pushed to it, which a hybrid
//!   node tells its parents when the driver turns it on.
//!
//! # Driving the runner
//!
//! A [`Runner`] serves one node. The driver adds peers and runs swarm
//! channels on them, passes each frame body from a peer to
//! [`Runner::handle_frame`], fills outgoing frames with
//! [`Runner::poll_transmit`] while [`Runner::wants_transmit`], calls
//! [`Runner::handle_timeout`] at [`Runner::poll_timeout`], and drains
//! [`Runner::poll_event`] after every call: transmit backlogs and upload
//! weights go to its transport, readable swarms wake their readers. Local
//! chunks are published through [`Runner::write`] and reach the controller
//! before it returns. A reader moves back within the live window through
//! [`Runner::rewind`], which fetches chunks before the store's window for
//! it. [`Runner`]'s docs give the full contract.
//!
//! # Hostile peers
//!
//! Peer input is untrusted. Decoding never panics, and malformed input
//! fails decoding or verification. Every bin from the wire passes [`peer_bin_ok`] (below
//! [`MAX_BIN`], at most a window of chunks) or a narrower check before it
//! reaches a buffer index or a binmap walk. Every per-message path costs at
//! most O(live window), usually O(new bins), and every collection a peer
//! can grow is bounded: HAVE history to two windows, outstanding requests
//! and pending signatures to one window, a channel's queued answers to one
//! window of what it can still be sent, data queues to [`DATA_QUEUE_CAP`]
//! entries per priority, extra messages to a fixed set per stream. A peer
//! that announces chunks and withholds them, or sends invalid data, only
//! delays them: they go to the other channels while the failing one backs
//! off. [`scheduler_peer`] lists the scheduler's bounds;
//! `tests/codec_fuzz.rs` and `tests/runner_fuzz.rs` check them.
//!
//! # Compatibility
//!
//! The wire format, signed messages, Merkle digests, swarm ids and URIs
//! are protocol v2's plus ANNOUNCE (message type 21, the reports an
//! adaptive seed asks for), with live signatures that bind each integrity
//! unit's bin and its count of chunks with data, which `SIGNED_INTEGRITY`
//! carries ([`integrity`], Signatures); `tests/golden.rs` pins them
//! byte for byte.
//! Local options ([`PushMode`], the delivery and scheduling methods) never
//! reach the wire, so nodes with different local options interoperate.
//!
//! [`scheduler_peer`]: crate::swarm_controller::legacy::scheduler_peer
//! [`scheduler_peer::push`]: crate::swarm_controller::legacy::scheduler_peer::push
//! [`controller`]: crate::swarm_controller::legacy::controller
//! [`ledbat`]: crate::swarm_controller::legacy::ledbat
//! [`answer_gate`]: crate::swarm_controller::legacy::answer_gate
//! [`route`]: crate::swarm_controller::legacy::route

pub mod candidate_meter;
pub mod channel;
pub mod codec;
mod constants;
mod epoch;
pub mod integrity;
pub mod looped_meter;
pub mod merkle;
pub mod meter_log;
pub mod meter_obs;
mod options;
mod peer;
pub mod push_read;
mod queue_delay;
mod runner;
mod step_ring;
pub mod store;
mod swarm;
pub mod swarm_controller;
mod swarm_id;
mod tap;
pub mod uplink_meter;
pub mod upload_meter;
mod uri;
mod writer;

pub use constants::{MINIMUM_PROTOCOL_VERSION, PROTOCOL_VERSION};
pub use epoch::{Epoch, EpochError};
pub use options::{
    DeliveryMode, PushMode, SchedulingMethod, SeedAllocation, SeedPolicy, SeedQos, SwarmOptions,
};
pub use swarm::{Published, Swarm, SwarmError, SwarmEvent, SwarmHandshake};
pub use swarm_id::{SwarmId, SwarmIdError};
pub use upload_meter::UploadMeterKind;
pub use uri::{Uri, UriError, UriOptions};
pub use writer::{Writer, WriterOptions};

pub use channel::{ChannelMetrics, HandshakeError};
pub use peer::{MetricsSnapshot, PeerMetricsSnapshot, TransferMetricsSnapshot};
pub use push_read::{PushReadReport, ReadUnit};
pub use runner::{
    ChannelStats, ChannelTotals, Event, FrameRead, MAX_PEER_QOS_WEIGHT, MIN_PEER_QOS_WEIGHT,
    PeerKey, Rewind, Runner, RunnerError, SwarmKey, SwarmMut, TICK_INTERVAL, UplinkReadings,
};
pub use store::RewindError;
pub use swarm_controller::legacy::peer_data_queue::DATA_QUEUE_CAP;
pub use swarm_controller::legacy::scheduler_peer::log::{
    HaveRecord, Held, HeldHow, RequestChannel, RequestEnd, RequestRecord,
};
pub use swarm_controller::legacy::scheduler_peer::push::seed::{
    AllocCounters, ReportCounters, SeedAllocationStats, SeedNeighbour,
};
pub use swarm_controller::legacy::scheduler_peer::push::{
    PARENT_LOG_CAP, ParentChange, ParentWhy, PushStats,
};
pub use swarm_controller::legacy::scheduler_peer::seed_log::{
    CancelOpen, SEED_LOG_CAP, SeedBar, SeedCheck, SeedClose, SeedDecision, SeedDecisionKind,
    SeedLogTake, SeedRequest, SeedSend, SeedWindow, SendFate, SendHow, WindowPhase,
    admit_rule_name, holder_left_name,
};
pub use swarm_controller::legacy::scheduler_peer::{
    ChannelSchedulerStats, FORECAST_CAP, LagForecast, LagSnapshot, SwarmCounters,
    SwarmSchedulerStats,
};
pub use swarm_controller::legacy::{
    Legacy, LegacyMut, PEER_QOS_UPDATE_INTERVAL, PeerStats, SILENT_ANSWERS,
};
pub use swarm_controller::{SwarmController, SwarmControllerKind};
pub use tap::{
    Admission, AdmitRule, BudgetCause, HolderLeft, LagEstimate, ParentAction, ParentChoice, Prune,
    RequestRound, Shed, TAP_CAP, TapEvent, TapKind, TapLevel, Upload,
};

/// The first bin a peer may name. Bins at or past it start at chunk 2^61,
/// which no stream reaches; refusing them keeps every binmap's root below
/// [`Bin::ALL`](strims_binmap::Bin::ALL), where `strims-binmap` documents
/// the quirks of a full bin space.
pub const MAX_BIN: strims_binmap::Bin = strims_binmap::Bin(1 << 62);

/// A bin from a peer is usable if it is below [`MAX_BIN`] and spans at
/// most `max_chunks` chunks. Checked before any bin from the wire reaches a
/// buffer index or a binmap walk.
pub fn peer_bin_ok(b: strims_binmap::Bin, max_chunks: u64) -> bool {
    b < MAX_BIN && b.base_length() <= max_chunks
}
