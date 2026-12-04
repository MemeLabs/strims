// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Deterministic turmoil scenarios for whole strims nodes.
//!
//! A [`Scenario`] describes hosts, links (TCP or WebSocket), networks with
//! their bindings, swarms with a seed and viewers, uplink caps, timed
//! [`Fault`]s, vpn probes and [`Invariants`]. [`run`](fn@run) executes it
//! on turmoil with real `strims-node` nodes on `TurmoilNet` and
//! `SimClock`, and returns a [`Report`]: per-viewer delivery and lag,
//! per-host upload, vpn delivery rates, memory, the simulated/wall time
//! ratio, and the SHA-256 of a canonical trace. [`sweep`](fn@sweep) runs a
//! scenario over many seeds at once, prints a replay command for a failing
//! seed, and checks that re-running a seed gives the same trace hash.
//!
//! # How a run composes
//!
//! - Every [`HostSpec`] is a turmoil host running one node. Its software
//!   is the node, an event policy that runs every swarm it shares with a
//!   new peer and binds [`Binding::Explicit`] networks, a supervisor that
//!   dials the [`LinkSpec`]s it is `from` while they are down (the only
//!   reconnect, so links heal after partitions and restarts), and the
//!   writer or readers of its swarms. A restart re-runs all of it from the
//!   spec. Every host exists from the run's start; one with
//!   [`HostSpec::arrive_at`] starts its software then, and no host dials
//!   one that departed ([`Fault::Depart`]).
//! - The controller is a turmoil client. It samples every node, checks the
//!   [`Invariants`], generates the [`VpnProbes`] and takes a final
//!   snapshot at [`Scenario::duration`].
//! - [`Fault`]s apply between turmoil steps, at the first step at or after
//!   their time. Outside WAN mode they are the only source of loss:
//!   turmoil's random `fail_rate` stays off.
//! - turmoil models no bandwidth; outside WAN mode [`HostSpec::uplink`] is
//!   a run's only rate limit.
//!
//! # WAN mode
//!
//! With [`Scenario::wan`] set, every host has a [`HostSpec::site`] (a city
//! and an access link from `strims-wan`), and messages between hosts take
//! real-world paths: they queue for the sender's uplink, cross half the
//! city pair's RTT plus both last miles and each end's jitter, and queue for
//! the receiver's downlink, at the access links' rates. A TCP segment that
//! loses a packet arrives a retransmission later, holding back the rest of
//! its connection; a datagram that loses its packet is gone.
//! [`Scenario::host_at`] caps a host's upload at 90 % of its uplink. An
//! uplink's rate may change during the run ([`HostSpec::up_steps`]), and
//! other software's bulk uploads may share it ([`HostSpec::competing`]).
//!
//! Turmoil times nothing itself: the run holds every link between hosts
//! and, between two steps, a scheduler releases each message once the path
//! model says it is through. Delivery times round up to the next step, so
//! each hop is exact to a step ([`Scenario::tick`], 250 µs by default).
//! [`Fault`]s keep their meaning: partitions and repairs cut and restore
//! paths, a hold keeps messages at their receivers until the release, and a
//! latency fault replaces the paths' base latency. The report's
//! [`Report::wan`] holds each access link's counters, and the trace logs
//! each host's site at the start and its access link's totals at the end.
//!
//! | module | role |
//! |---|---|
//! | [`bench`](mod@bench) | a bare TCP bench, on the testbed's real sockets and the WAN model's |
//! | [`spec`] | the scenario description and its builder helpers |
//! | [`arrivals`] | when the first swarm's viewers arrive and leave |
//! | [`topology`] | seeded link layouts |
//! | `world` | one run's shared state (keys, host registry, stats) |
//! | `host` | each host's software: node, event policy, redials, writer and readers |
//! | `control` | the controller client: samples, vpn probes, final metrics |
//! | `run` | the turmoil step loop and the faults |
//! | `wan` | WAN mode's link scheduler |
//! | [`stream`] | the self-checking stream format and per-viewer accounting |
//! | [`report`] | results and summaries |
//! | [`loops`] | how push loops form, from the nodes' parent and decision logs |
//! | [`seed_alloc`] | a seed's allocation over a run, and the reports' verdicts |
//! | [`seed_pin`] | the first swarm's seed's allocation set from outside |
//! | [`stats`] | the runner, link and network stats folded over a run |
//! | [`skew`] | per-node clock skew |
//! | [`sweep`](mod@sweep) | seed sweeps, replay and the determinism check |
//! | [`memory`] | per-run heap accounting through a tracking allocator |
//!
//! # Determinism
//!
//! Everything a run does derives from its `u64` seed, so a seed replays
//! exactly, in debug and release builds alike:
//!
//! - turmoil's rng (message latencies) is seeded with it, and so is
//!   str0m's thread-local rng, once per simulation;
//! - every key (profile, swarm, network, hash table) is a function of its
//!   kind, the seed and its index, so adding a host or a swarm changes no
//!   other key;
//! - each node's `rng_seed` is a function of the seed, the host and its
//!   incarnation, so a restarted host gets a new host key;
//! - the controller's probe choices come from an rng derived from the seed,
//!   and frame payloads are a function of (seed, swarm, sequence number);
//! - scenario builders take the seed and draw topologies and fault times
//!   from it;
//! - in WAN mode, the path model's rngs derive from the seed, and each
//!   end's jitter is a function of the time alone;
//! - with [`Scenario::clock_skew`], each host's clock offset comes from the
//!   rng of the controller's choices, drawn before any of them; without it
//!   nothing is drawn;
//! - with [`Scenario::arrivals`] or [`Scenario::departures`], the viewers'
//!   arrival order and times, then who leaves and when, come from the same
//!   rng after the clock offsets, before the controller's choices
//!   ([`arrivals::resolve`]); without them nothing is drawn;
//! - with [`Scenario::mix`], the dishonest mix's share, first kind and
//!   hosts come from the same rng after the departures, before the
//!   controller's choices; without it nothing is drawn;
//! - with [`Scenario::seed_pin`], a `random` or `whole` pin's viewers come
//!   from the same rng after the mix's, before the controller's choices
//!   ([`seed_pin::resolve`]); no other pin, and no pin, draws anything;
//! - with [`Scenario::timer_lateness`], each host's lateness (its node
//!   task's wake-ups, its frame writer's writes and with
//!   [`Scenario::pacer_lateness`] its host pacer's polls, [`late`]) comes
//!   from a stream forked per host from the same rng after the seed pin's,
//!   before the controller's choices, and with [`Scenario::timer_probe`]
//!   its probe's from one more forked per host after them; without it
//!   nothing is drawn;
//! - the run's epoch phase ([`Scenario::epoch_phase`]), where its hosts'
//!   clocks start in their second, comes from the same rng after
//!   the lateness streams, before the controller's choices; a scenario
//!   that sets it draws nothing, and at 0 its run is the one before the
//!   phase;
//! - with [`Scenario::link_setup_draws`] and a browser in the run, the
//!   browsers' metronome phases (one for all without clock skew) and a
//!   stream forked for each, which its links' setups draw from as its
//!   node's commands come, from the same rng after the epoch phase, before
//!   the controller's choices; without them nothing is drawn;
//! - with a testbed host's shared vCPUs ([`Scenario::setup_by_cpu`], a
//!   [`Scenario::testbed_cpu`] of a fit and a native seed or viewer), the
//!   key of their scheduler's orders and slices (`setup_cost`), one
//!   draw from the same rng after the link setups', before the
//!   controller's choices; without them nothing is drawn.
//!
//! The schedule stays fixed because every host, the controller and every
//! task run on the turmoil thread, shared state is `Rc<RefCell<…>>` over
//! `BTreeMap`s, and tasks spawn in a fixed order. Two inputs need care:
//!
//! - **Crashes.** A crash drops the host's sockets in an order that isn't
//!   reproducible, so [`Fault::Crash`] cuts the host off first.
//! - **Sampling.** `Node::metrics` and `Node::peers` are strims-node
//!   queries, answered after passes the node makes anyway. A query that
//!   finds no pass due (an idle node) wakes the node, which can shift when
//!   it answers later samples and so the stamps of their trace lines. The
//!   cadence ([`Scenario::sample_every`], [`Scenario::stats_every`]) is
//!   therefore part of the scenario.
//!
//! Randomness the seed doesn't reach (tungstenite's WebSocket masks,
//! WebRTC's DTLS and SCTP) changes bytes on the wire but not the bytes vnic
//! carries. The trace records vnic byte counts only, never datagram sizes,
//! no wall-clock figure, and no memory figure but a violated heap bound's
//! ([`memory`]). WAN mode times messages by their wire size, and the sizes
//! of STUN messages and DTLS handshake records depend on key material, so
//! they are charged a fixed size.

pub mod arrivals;
pub mod bench;
pub mod calibration;
mod control;
pub mod decisions;
mod fast_map;
mod fields;
mod host;
mod hostile;
pub mod late;
pub mod link;
pub mod loops;
pub mod measures;
pub mod memory;
pub mod meter_capture;
mod net;
mod pool;
pub mod report;
mod run;
pub mod seed_alloc;
pub mod seed_pin;
mod setup_cost;
pub mod skew;
pub mod spec;
pub mod stats;
pub mod stream;
pub mod sweep;
pub mod tables;
pub mod testbed;
pub mod topology;
mod wan;
mod world;

pub use report::{
    ACK_WHYS, AckWaits, HostReport, LinkHostKey, LinkHostRows, LinkSampleHostRecord, LookupPhase,
    MediaLog, ParentLoss, Percentiles, Report, SeedDecisionHostRecord, SeedSendHostRecord,
    TimerHostRecord, ViewerReport, VpnReport, WanHostReport, WanReport,
};
pub use run::run;
pub use skew::ClockSkew;
pub use spec::{
    Arrivals, Binding, Competing, Departure, Departures, Fault, HostClass, HostIx, HostSet,
    HostSpec, Invariants, LinkSpec, MediaSpec, MeterLogs, NetworkSpec, PageTiming, Scenario,
    SendBuffer, SwarmSpec, Transport, UploadIdeal, VpnProbes,
};
pub use stats::{
    Echoes, Peaks, PeerMessages, PeerTransfer, RunnerReport, SwarmCounters, TransferSample,
};
pub use sweep::{knob, seeds, stream_minutes, sweep, sweep_at, sweep_from, sweep_n};
pub use wan::{POST_WAKE, SctpProfile};

/// The TCP listener port of every host.
pub const TCP_PORT: u16 = 7000;
/// The WebSocket listener port of every host.
pub const WS_PORT: u16 = 7001;
/// The WebRTC UDP port of hosts with `HostSpec::webrtc`.
pub const UDP_PORT: u16 = 7002;
/// The vpn port vpn probes and their handlers use.
pub const APP_PORT: u16 = 20_000;
/// The simulation's epoch (Unix milliseconds): true time at a run's start,
/// which its hosts' clocks read plus its epoch phase
/// ([`Scenario::epoch_phase`]).
pub const EPOCH_MS: i64 = 1_700_000_000_000;
