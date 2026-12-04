// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A candidate upload meter ([`CandidateMeter`]): one meter per node, of
//! whatever roles and however many swarms, fed the node's meter inputs
//! ([`MeterInput`], each as [`Delivered`]) in order and asked what its uplink
//! carries. These docs
//! are all a candidate's designer needs of the inputs and of the types they
//! carry, with [`input`]'s of their fields; DESIGNER.md beside them says what
//! the designer reads and what not, and how a candidate is judged.
//!
//! # A candidate
//!
//! A [`CandidateMeter`] in a module of its own here, and its line in
//! [`registry`], which names it to a replay.
//!
//! # What is read
//!
//! The reading is the capacity of the node's uplink in bytes per second as
//! its protocol runner could fill it: channel payload bytes the runner
//! writes, the unit of [`MeterInput::Taken`]'s `bytes`, so transport framing,
//! resends and acknowledgements are not part of it. Other applications'
//! uploads on the link take nothing off it.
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
//! cheap keys (`slotmap` keys: `Copy`, `Eq`, `Ord`, `Hash`), not reused while
//! the node lives.
//!
//! # Types from outside this directory
//!
//! All that is needed of them is here and under Inputs; their files need not
//! be read.
//!
//! - `strims_ppspp::{PeerKey, SwarmKey}`: the keys.
//! - `strims_ppspp::codec::Stream`: `u16`, a substream's index.
//! - `strims_ppspp::SeedAllocation`: [`SwarmFacts`] have `Admission` or
//!   `Adaptive`.
//! - `strims_ppspp::FrameRead`: `started: Option<Stamp>`,
//!   `read: Option<Stamp>`, `len: usize` ([`MeterInput::Received`]).
//! - `strims_base::time::{Time, Duration, Stamp}`: `time.rs`.
//! - `strims_ppspp::PushReadReport`: `peer: PeerKey`, `swarm: SwarmKey`,
//!   `at: Time`, `units: [Option<ReadUnit>; 2]`.
//! - `strims_ppspp::ReadUnit`: `bin: strims_binmap::Bin`, `bytes: u32`,
//!   `span: Duration`, and `unit() -> u32`.
//! - `strims_base::path::PathReading`: `samples: u64`, `at: Time`,
//!   `rtt: Duration`, `base: Option<Duration>`,
//!   `recent_min: Option<Duration>`, `in_flight: u64`, `rate: Option<u64>`,
//!   `queued: Option<u64>`, `written_since: u64`; `excess()` is `recent_min`
//!   less `base`, `latest_excess()` `rtt` less `base`, `queued_delay()`
//!   `queued` over `rate`, `queued_bound()` `queued` (`in_flight` without it)
//!   plus `written_since`, `age(now)` since `at`.
//! - `strims_base::math::{exp, exp2, log2}`: each `fn(f64) -> f64`.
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
//!   round trip; `rate` bytes per second the link delivered between the
//!   probes echoed in the last second, over the longer of the time between
//!   their sends and between their echoes (`None` until two echoes);
//!   `queued` bytes in flight beyond `rate × base`; `written_since` bytes
//!   written since the echo. Link bytes, with framing. A probe goes into the
//!   link's byte stream 200 ms or more after the last once 1 KiB was written
//!   since, and a second or more after it once anything was; none while 16
//!   are unanswered. The round trip includes however long the peer held its
//!   echo. A peer can't echo a probe it hasn't read, so by delaying it makes
//!   its link read farther, fuller and slower, never nearer or emptier.
//! - `reports`: the PUSH_READs taken since the last tick
//!   ([`PushReadReport`]): `peer`, one of our children, says how it read the
//!   `units` (one or two, oldest first) of `swarm` that we pushed it: for
//!   each its `bin`, its number ([`ReadUnit::unit`], which matches
//!   `Taken`'s), the `bytes` of the frames that brought it (at most those we
//!   pushed), and the `span` by its clock from the read that brought the
//!   first byte to the one that completed the last (its claim, at most 4 s).
//!   `at` is when the message came. A child counts in a unit the frames from
//!   a stream's parent that brought a pushed chunk of it, each whole. A unit
//!   closes when a frame brings a later one, or at a tick 100 ms or more
//!   after its latest; the child reports the newest two closed since its
//!   last message, only units that two frames or more brought, only to a
//!   parent in two streams or more, and at most one message a tick. Two
//!   things about a span:
//!   - `bytes` over `span` isn't the rate the unit arrived at: `bytes`
//!     counts all of the first frame, and the span starts at the read that
//!     brought its first byte, by when all that this read brought had
//!     arrived. A WebSocket message is read whole (up to 16 KiB of a native
//!     sender's, 64 KiB of a browser's), a data channel's message holds one
//!     chunk's frame.
//!   - The stamps are of the child's reads, taken as its transport delivers
//!     the bytes. All that one read brought has one stamp (a unit all of one
//!     read spans 0), a busy child reads late, which can shorten a span as
//!     well as lengthen it, and clocks step by anything from nanoseconds to
//!     a millisecond.
//! - `hint`: a capacity the node is configured with; none in a replay.
//! - `reads_unsent`: the driver reads every link's unsent bytes.
//! - `swarms`: every hybrid swarm with channels ([`SwarmFacts`]): `swarm`;
//!   `seed` we publish it; `allocation` how a seed grants its copies
//!   (`Adaptive` by measurement, `Admission` first come); `pinned` the
//!   allocation is fixed from outside; `streams` the substreams it is split
//!   into; `stream_rate` the bytes per second one subscriber of one stream
//!   is pushed, from the last two seconds' chunks (a whole copy of the swarm
//!   is `stream_rate × streams`); `early_rate` the same since the first
//!   chunk; `elapsed` since the first chunk; `neighbours` its channels;
//!   `children` the subscribers of each stream (their sum the subscriptions
//!   served); `interior` the stream a node that doesn't seed forwards;
//!   `parents` the peer we take each stream from; `committed` the push rate
//!   the subscriptions commit, bytes per second, each at the stream's rate
//!   by the source's clock over the newest whole munros written over two
//!   seconds.
//!   `budget` is `None`: no candidate is handed a seed's budget
//!   ([`Delivered`]), which is made of what the meter that drove the node
//!   read.
//! - `channels`: those swarms' channels ([`ChannelFacts`]): `peer`,
//!   `swarm`, `takes` the streams the peer subscribes to from us, `gives`
//!   those we take from it, and `queued_push_bytes` and
//!   `queued_answer_bytes`, data queued for it in the runner (above the
//!   link).
//!
//! ## The rest
//!
//! [`MeterInput::Info`] (the schedulers asked the node's meter) and
//! [`MeterInput::Hint`] (never a value in a replay) belong to the meter that
//! drove the run, not to the node: a candidate takes nothing from them.
//! [`MeterInput::Meter`] (which meter drove changed) is never handed to it
//! ([`Delivered`]). A
//! driver may read no unsent levels at all (`reads_unsent` false, `Unsent`
//! of `None` or none): every node is also replayed blind, as such a driver's
//! (no `Unsent` inputs, `reads_unsent` false), and scored apart. A log of a
//! node that crashed ends early.
//!
//! [`Delivered`]: input::Delivered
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
pub mod upmeter;

use strims_base::time::Time;

use input::Delivered;
#[cfg(doc)]
use input::MeterInput;

/// A candidate upload meter of one node (see the [module docs](self)). A
/// node's every life has its own, which starts with none of its inputs.
pub trait CandidateMeter {
    /// Takes the node's next input, at its time `at`.
    fn input(&mut self, at: Time, input: &Delivered);

    /// The uplink in bytes per second, asked after the
    /// [`MeterInput::Tick`] just taken, at its time `at`.
    fn reading(&mut self, at: Time) -> Option<f64>;
}
