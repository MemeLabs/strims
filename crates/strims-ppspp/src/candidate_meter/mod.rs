// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A candidate upload meter ([`CandidateMeter`]): one meter per node, of
//! whatever roles and however many swarms, fed the node's meter inputs
//! ([`MeterInput`]) in order and asked what its uplink carries. These docs
//! are all a candidate's designer needs of the inputs, with [`input`]'s of
//! their fields; DESIGNER.md beside them says what else the designer reads
//! and what not.
//!
//! # A candidate
//!
//! A [`CandidateMeter`] in a module of its own here, and its line in
//! [`registry`], which names it to a replay.
//!
//! # What is read
//!
//! The reading is the node's uplink in bytes per second as its protocol
//! runner could fill it: channel payload bytes the runner writes, the unit of
//! [`MeterInput::Taken`]'s `bytes`. Transport framing, resends,
//! acknowledgements and what other applications upload are not part of it.
//! It is asked right after each [`MeterInput::Tick`], every 100 ms while the
//! node has a swarm that pushes. `None` is no reading; a replay scores it as
//! 1 byte per second, so a meter can't abstain.
//!
//! # Rules a candidate keeps
//!
//! - **Causal.** A reading depends on the inputs taken before it alone.
//! - **Deterministic.** The same inputs give the same readings, bit for bit,
//!   on every target: no clock but the inputs' times, no randomness, no
//!   hash-ordered iteration, no `std` maths whose result varies by platform
//!   (`strims_base::math` has `exp2` and `log2`).
//! - **Bounded.** No allocation after construction, and memory and work a
//!   call bounded whatever a neighbour sends. It runs in a browser
//!   (`wasm32`).
//! - **Neighbours lie.** Reports ([`PushReadReport`]), round trips
//!   ([`PathReading`]) and what is received are claims or effects of peers.
//! - **One meter per node.** Roles and swarms come and go: a node may seed,
//!   relay and watch at once, in several swarms.
//!
//! # Times
//!
//! Every input comes with its time `at`, the node's monotonic clock. `at` is
//! [`Time::NIL`] before the runner's first time, and an input that the
//! runner gets no time for (a swarm's coming and going, a peer's removal)
//! carries the latest time of any input before it. Only differences of times
//! of one node mean anything. A [`FrameRead`]'s stamps are the driver's
//! monotonic stamps, comparable with each other and not with `at`.
//!
//! # Keys
//!
//! A peer is its [`PeerKey`], a swarm its [`SwarmKey`]: opaque, ordered,
//! cheap keys, not reused while the node lives.
//!
//! # Inputs
//!
//! In the order the node took them. "Data" is channel payload bytes.
//!
//! ## Peers and swarms
//!
//! - [`MeterInput::PeerAdded`]: a peer's link came.
//! - [`MeterInput::PeerRemoved`] `{peer, clock}`: it went. `clock` is the
//!   latest time the runner's clock moved to, which may be before `at`.
//! - [`MeterInput::Link`] `{peer, kind}`: what carries the link: `Tcp`,
//!   `WebSocket`, `DataChannel` (WebRTC) or `Other`.
//! - [`MeterInput::SwarmAdded`] `{swarm, hybrid}` and
//!   [`MeterInput::SwarmRemoved`]: a swarm came or went. Only hybrid swarms
//!   push.
//!
//! ## What the node writes
//!
//! A runner queues data per peer, and the driver asks it for one frame body
//! at a time as the link takes them.
//!
//! - [`MeterInput::Taken`] `{peer, class, bytes, swarm, unit}`: a frame the
//!   runner wrote for `peer` took `bytes` of `class`. [`Class::Push`]: data
//!   pushed to a child, of `swarm` and its `unit` (a signed bin of chunks; a
//!   number of its swarm's own, the same whoever pushes it).
//!   [`Class::Answer`]: data answering a request, of `swarm`, `unit` `None`.
//!   [`Class::Control`]: the channels' other messages (handshakes, HAVEs,
//!   requests, reports), of no one swarm. The frame's 4 header bytes are in
//!   its first data, or in its control if it has no data.
//! - [`MeterInput::Control`] `{peer, swarm, bytes}`: of the control bytes of
//!   the frame being written, those of `swarm`'s channel. They precede, and
//!   are counted again by, the frame's `Taken` of [`Class::Control`].
//! - [`MeterInput::Wrote`] `{peer, bytes}`: the runner handed its driver a
//!   frame body of `bytes` for `peer`. The transport hasn't taken it yet.
//! - [`MeterInput::LinkWritten`] `{peer, bytes}`: the transport under the
//!   link took `bytes` into its send buffer (a write finished, or a data
//!   channel accepted a message), `at` when the node heard. Everything the
//!   node sends on the link, with the link's own framing, not only the
//!   runner's frames; not wire bytes (no TLS, SCTP or TCP headers). Taken
//!   into a buffer is not sent.
//! - [`MeterInput::Queued`] `{backlog, budget, pushes}`: from now on,
//!   whether the runner has data queued that it would send (`backlog`),
//!   whether some of it is for a peer whose own link isn't what holds it
//!   back (`budget`), and whether any of it is pushes (`pushes`).
//! - [`MeterInput::Unsent`] `{peer, bytes}`: what the link's transport holds
//!   that it hasn't sent, as the driver reads it (a socket's unsent bytes, a
//!   data channel's buffered amount); `None` where it can't tell. A native
//!   node reads TCP and WebSocket links on Linux alone. Sampled, not at
//!   every change; a level holds until the next.
//!
//! ## What the node receives
//!
//! - [`MeterInput::Received`] `{peer, read}`: a frame came from `peer`:
//!   `read.len` bytes with the header, `read.started` the stamp of the read
//!   that brought its first byte and `read.read` of the one that completed
//!   it (`None` unstamped).
//! - [`MeterInput::Pushed`] `{peer, swarm, unit, stream, bytes, requested,
//!   parent}`: a chunk, in the frame just `Received`, of a DATA message in a
//!   hybrid swarm that may have been pushed: `requested` whether the node had
//!   a request open for it with `peer`, `parent` whether it takes, or asks
//!   to take, its stream from `peer`. Not `requested`: a push, or a late
//!   answer. Both: an answer, or a late push.
//!
//! ## The tick
//!
//! [`MeterInput::Tick`], every 100 ms while a swarm is hybrid
//! ([`MeterTick`]):
//!
//! - `links`: every peer's link in key order, with the driver's path measure
//!   of it as of its latest probe echo ([`PathReading`], `None` before one):
//!   `samples` echoes so far; `at` the latest echo's arrival (the node's
//!   clock); `rtt` its round trip; `base` the least of the last ten minutes;
//!   `recent_min` of the last 3 s; `in_flight` bytes written during that
//!   round trip; `rate` bytes per second the link delivered over the last
//!   second (`None` until two echoes); `queued` bytes in flight beyond
//!   `rate × base`; `written_since` bytes written since the echo. Link
//!   bytes, with framing. Probes go every 200 ms on a link that writes, else
//!   every second.
//! - `reports`: the PUSH_READs taken since the last tick
//!   ([`PushReadReport`]): `peer`, one of our children, says how it read the
//!   `units` (one or two, oldest first) of `swarm` that we pushed it: for
//!   each its `bin`, its number ([`ReadUnit::unit`], which matches
//!   `Taken`'s), the `bytes` of the frames that brought it (at most those we
//!   pushed), and the `span` by its clock from the read that brought the
//!   first byte to the one that completed the last (its claim, at most 4 s).
//!   `at` is when the message came. A child reports a unit only if two
//!   frames or more brought it, and only to a parent in two streams or more.
//!   Frames of one read have no time between them (span 0).
//! - `hint`: a capacity the node is configured with; none in a replay.
//! - `reads_unsent`: the driver reads every link's unsent bytes.
//! - `swarms`: every hybrid swarm with channels ([`SwarmFacts`]): `swarm`;
//!   `seed` we publish it; `allocation` how a seed grants its copies
//!   (`Adaptive` by measurement, `Admission` first come); `pinned` the
//!   allocation is fixed from outside; `streams` the substreams it is split
//!   into; `stream_rate` the bytes per second one subscriber of one stream
//!   costs, from the last two seconds' chunks (a whole copy of the swarm
//!   costs `stream_rate × streams`); `early_rate` the same since the first
//!   chunk; `elapsed` since the first chunk; `neighbours` its channels;
//!   `children` the subscribers of each stream (their sum the subscriptions
//!   served); `interior` the stream a node that doesn't seed forwards;
//!   `parents` the peer we take each stream from; `committed` the push rate
//!   the subscriptions commit, bytes per second.
//!   `budget` ([`BudgetFacts`], adaptive seeds): the seed's allocator state:
//!   `measured` it has a budget from measurements; `paid` the whole copies
//!   it pays for (before that, those in effect); `copies` those in effect;
//!   `window` a congestion window's; `cut` and `window_cut` the budget or
//!   window was lowered; `rate` the stream rate it was last set at; `binds`
//!   it pays for fewer copies than there are neighbours. `slots` is 0 in a
//!   replay. These follow the meter that drove the run.
//! - `channels`: those swarms' channels ([`ChannelFacts`]): `peer`,
//!   `swarm`, `takes` the streams the peer subscribes to from us, `gives`
//!   those we take from it, and `queued_push_bytes` and
//!   `queued_answer_bytes`, data queued for it in the runner (above the
//!   link).
//!
//! ## The rest
//!
//! [`MeterInput::Info`] (the schedulers asked the node's meter),
//! [`MeterInput::Meter`] (which meter drove changed) and
//! [`MeterInput::Hint`] (never a value in a replay) belong to the meter that
//! drove the run, not to the node: a candidate takes nothing from them. A
//! driver may read no unsent levels at all (`reads_unsent` false, `Unsent`
//! of `None` or none): every node is also replayed blind, as such a driver's
//! (no `Unsent` inputs, `reads_unsent` false), and scored apart. A log of a
//! node that crashed ends early.
//!
//! [`BudgetFacts`]: input::BudgetFacts
//! [`ChannelFacts`]: input::ChannelFacts
//! [`SwarmFacts`]: input::SwarmFacts
//! [`MeterTick`]: input::MeterTick
//! [`Class::Push`]: input::Class::Push
//! [`Class::Answer`]: input::Class::Answer
//! [`Class::Control`]: input::Class::Control
//! [`ReadUnit::unit`]: crate::ReadUnit::unit
//! [`PathReading`]: strims_base::path::PathReading
//! [`PushReadReport`]: crate::PushReadReport
//! [`FrameRead`]: crate::FrameRead
//! [`PeerKey`]: crate::PeerKey
//! [`SwarmKey`]: crate::SwarmKey
//! [`Time::NIL`]: strims_base::time::Time::NIL

pub mod input;
pub mod registry;

use strims_base::time::Time;

use input::MeterInput;

/// A candidate upload meter of one node (see the [module docs](self)). A
/// node's every life has its own, which starts with none of its inputs.
pub trait CandidateMeter {
    /// Takes the node's next input, at its time `at`.
    fn input(&mut self, at: Time, input: &MeterInput);

    /// The uplink in bytes per second, asked after the
    /// [`MeterInput::Tick`] just taken, at its time `at`.
    fn reading(&mut self, at: Time) -> Option<f64>;
}
