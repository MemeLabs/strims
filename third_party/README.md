# Vendored crates

Crates the workspace builds from this directory instead of crates.io, through
`[patch.crates-io]` in the root `Cargo.toml`. They aren't workspace members:
the workspace's lints, formatting and tests don't run over them.

## turmoil

[turmoil](https://github.com/tokio-rs/turmoil) 0.7.2 as published on
crates.io (upstream commit `4709a564ed8908b2dec57bbe993757ec0d25fa6f`),
under its MIT licence (`turmoil/LICENSE`). strims-sim runs on it.

turmoil registers a link between every pair of hosts, and stepped every one
of them for every host each step. The patch makes a step's cost follow the
messages in flight instead (`src/top.rs`), delivering in the same order:

- The topology keeps the positions of the links with messages in flight,
  and per host those of its links with messages ready for it, in link
  order. A tick visits the first, a delivery to a host the second.
- Links share the topology's time rather than each keeping a copy.
- `Sim::busy_links` iterates the links with messages in flight, in the
  order `Sim::links` yields links, `LinkIter::index` gives a link's
  position in that order, and a `LinkIter` knows its length.
- `src/net/tcp/stream.rs` calls `AtomicUsize::try_update` where it called
  `fetch_update`, its deprecated name.

turmoil hashed its maps with `RandomState`, whose keys the OS draws for
each thread. A map's keys decide which of its removals leave a tombstone,
and so at which insert its table grows, and a simulation's allocations are
its caller's to count: strims-sim's live heap (`World::check_invariants`)
differed from one process to the next by a stream's reorder buffer
(`StreamSocket::buf` in `src/host.rs`), and with it the trace of a run
whose heap bound it crossed. The patch hashes every map with std's
`DefaultHasher` at fixed keys (`src/hash.rs`), whose algorithm can change
with the toolchain; the `fs` module, behind the `unstable-fs` feature the
workspace doesn't enable, keeps its own.

turmoil stepped each host's runtime with a tokio `sleep` of the step.
Tokio's timers are whole milliseconds, and a paused runtime's clock
auto-advances by whole milliseconds, so a step finer than a millisecond
moved the host's clock a whole one while `sim_elapsed` moved the step. The
patch (`src/rt.rs`) keeps the `sleep` for a step of whole milliseconds and
runs any other step as `fine_tick`: the host runs until nothing is ready
at its time, then its clock advances by at most a millisecond with
`tokio::time::advance`, whose yield parks the driver for no time and so
fires the timers whose millisecond the clock reached.

`SentRef::reset` (`src/top.rs`) delivers a TCP reset in a message's place,
which strims-sim's data channels close with when they drop what they had yet
to send.

The patch depends on tokio 1.54's paused clock: a yield parks the
current-thread scheduler's driver for no time (`park_yield`), firing the
timers due, and the clock auto-advances only when no timer woke a task
(the time driver's `did_wake`). A tokio upgrade that changes either
breaks `fine_tick`: re-run `steps_off_the_millisecond_advance_host_clocks_by_the_step`
and strims-sim's `below_a_1_ms_tick_work_that_waits_goes_on_at_a_whole_ms`.

Its tests (`cargo test` in a copy outside this workspace, with the
crate's `.cargo/config.toml`, which sets `--cfg tokio_unstable`) pass, and
`src/sim.rs` adds `busy_links_are_the_links_with_messages_in_flight` and
`steps_off_the_millisecond_advance_host_clocks_by_the_step`.

## sctp-proto

[sctp-proto](https://github.com/algesten/sctp-proto) 0.10.8 as published on
crates.io (upstream commit `da1ac299d949c17680bc8070f334010ab91d5b1c`),
under its MIT or Apache-2.0 licence (`sctp-proto/LICENSE-MIT`,
`sctp-proto/LICENSE-APACHE`). str0m's data channels run on it.

Every time the crate reads is its caller's but one: `Endpoint::connect`
gave a new client association `Instant::now()`, and its T1-init timer
started from it. strims-webrtc maps a node's clock to instants from one
anchor (`crates/strims-webrtc/src/clock.rs`), so under a simulated clock
that timer, and the wake-up it asks for, fell wherever the wall clock had
got to: a strims-sim run with WebRTC replayed differently from one process
to the next. The patch gives `connect` no time (`src/endpoint/mod.rs`): a
client association it makes starts its T1-init timer at the first time it
is given, by `handle_timeout`, `poll_transmit` or an inbound packet
(`Association::arm_t1_init` in `src/association/mod.rs`), and closing it
drops a timer it never started. str0m gives it that time as it inits SCTP
at the SDP negotiation: its connection's last input or timeout, in the
poll that follows. strims-webrtc brings the connection to the
negotiation's time first (`sync_rtc` in
`crates/strims-webrtc/src/endpoint.rs`), so the timer runs from the
answer however long the offer waited. `Association::new` takes the time
as an `Option`, and the tests' calls give it one.

sctp-proto drew its initial TSNs, association ids (and with them the
verification tags) and state cookies from rand's thread rng, and kept a
payload queue's chunks (those in flight, and those received out of order)
in a std `HashMap` keyed by TSN, hashed with `RandomState`. A map's hashes
decide which of its removals leave a tombstone, and so at which insert its
table grows, so a strims-sim run over WebRTC read a different heap from one
thread or process to the next, by a queue's table. The patch adds
`seed_thread_rng` (`src/util.rs`), which only a simulation calls, through
strims-webrtc's `seed_str0m_thread_rng`. A thread it seeds draws those
values from a thread-local `StdRng`, and a payload queue made on it hashes
its chunk map with std's `DefaultHasher` at fixed keys
(`ChunkHasher::Fixed` in `src/queue/payload_queue.rs`). A thread that never
seeds draws and hashes as upstream does: rand's thread rng, and
`RandomState`, the same SipHash-1-3 at keys std draws, since a peer chooses
the TSNs. The switch is made at run time, not by a cargo feature, because
cargo unifies features across the packages of one build, and a binary
built beside strims-sim would then hash a peer's TSNs at fixed keys. rand
documents `StdRng` as not reproducible across rand releases, so a rand
bump can change the seeded draws, and with them a simulation's heap
readings only: otherwise the values reach encrypted contents alone.

Its tests (`cargo test` in a copy outside this workspace) pass.
