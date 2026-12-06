// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Seed sweeps, replay commands and the determinism check.
//!
//! - `STRIMS_SIM_SEEDS=<n>` runs seeds `1..=n` (default [`DEFAULT_SEEDS`],
//!   or [`DEFAULT_SEEDS_DEBUG`] in a debug build, so the plain
//!   `cargo test` stays short), and with `STRIMS_SIM_SEED_FROM=<k>` the
//!   `n` seeds from `k` (a [`sweep_from`] sweep starts at its own seed
//!   unless that's set).
//! - `STRIMS_SIM_SEED=<s>` runs only seed `s` (the replay of a failure).
//! - `STRIMS_SIM_TRACE=1` prints every run's trace.
//! - `STRIMS_SIM_CAPTURE=<dir>` captures every node's ppspp traffic
//!   ([`Scenario::capture`]) into `<dir>/<test>/seed-<s>/`, and the replay's
//!   into `seed-<s>-replay/`.
//! - `STRIMS_SIM_METER_CAPTURE=<dir>` records every node's meter log
//!   ([`Scenario::meter_capture`]) into `<dir>/<test>/seed-<s>/`, and the
//!   replay's into `seed-<s>-replay/`, for [`crate::meter_capture`]'s replay;
//!   each must be empty, and its manifest says whether the row's check passed.
//!   It fails with a node told its uplink (an upload cap, as `host_at` sets,
//!   `STRIMS_SIM_KNOWN_UPLINK`), a pinned `STRIMS_SIM_SEED_PIN`,
//!   `STRIMS_SIM_CAPTURE`, `STRIMS_SIM_LOOPS`, `STRIMS_SIM_PARENT_CHECKS` or
//!   `STRIMS_SIM_DECISIONS`, and if a node's log lost a record.
//! - `STRIMS_SIM_SEND_BUFFER=<ms>` gives every WAN scenario send buffers
//!   ([`Scenario::send_buffer`]) with an uplink queue of `ms` milliseconds,
//!   replacing the scenario's own, for comparisons.
//! - `STRIMS_SIM_TCP=1` gives the send buffers congestion windows and
//!   bounded access queues ([`SendBuffer::window`]).
//! - `STRIMS_SIM_TCP_SEGMENT=<bytes>` splits TCP writes into segments of at
//!   most that many bytes ([`Scenario::tcp_segment`]) in place of the
//!   window model's two packets
//!   ([`WINDOW_SEGMENT`](crate::spec::WINDOW_SEGMENT)).
//! - `STRIMS_SIM_VIEWER_UP_MBIT=<m>[,<m>...]` gives the hosts that seed no
//!   swarm these uplinks round, in host order ([`Scenario::viewer_uplinks`]),
//!   ahead of the buckets and framing the knobs below size from them.
//! - `STRIMS_SIM_UP_SCALE=<hosts>@<s>:<factor> ...[;<hosts>@...]` steps
//!   those hosts' uplinks to `factor` times their sites' rates `s` seconds
//!   after the first swarm's start ([`Scenario::scale_uplinks`]), and
//!   `STRIMS_SIM_COMPETE=<hosts>@<s>:<d> ...[;<hosts>@...]` runs another
//!   app's bulk upload at each from `s` for `d` seconds
//!   ([`Scenario::compete_at`], to a sink [`COMPETE_RTT`] away; under
//!   `STRIMS_SIM_TCP=1`). `<hosts>` as [`HostSet::parse`] reads it
//!   (`viewers`, `seed`, `all`, `hosts:1,3`); `off` changes nothing. A
//!   setting that would change nothing or not what it says fails the test:
//!   these knobs' refusals are [`Scenario`]'s methods'.
//! - `STRIMS_SIM_UPLINK_BURST=<bucket>` gives every WAN host's uplink a
//!   shaper's token bucket ([`Bucket`]; the network's model of one is in
//!   `strims_wan::network`): `<bytes>`, at least a full frame
//!   ([`MIN_BURST`], and at least what the host's framing charges a full
//!   packet: with `STRIMS_SIM_FRAMING`, a bucket under a DOCSIS or ADSL
//!   frame fails the run), a bucket that size whose bytes leave at once, as
//!   `hack/testbed/run.sh`'s tbf has; `profiles`, each host its access
//!   kind's ([`Access::bucket`](strims_wan::Access::bucket)); `off`, none,
//!   the scenario's own included. Unset or blank, each scenario keeps its
//!   own: none, but `calibration_star`'s given `STRIMS_SIM_CAL_SEED_BURST`
//!   or `STRIMS_SIM_CAL_VIEWER_BURST`.
//! - `STRIMS_SIM_FRAMING=<framing>` charges every WAN host's uplink
//!   packets their link's framing past their IP bytes
//!   (`strims_wan::framing`): `ethernet`, Ethernet's 14 bytes (what the
//!   testbed's tbf counts); `profiles`, each host its access kind's
//!   ([`Access::framing`](strims_wan::Access::framing): DOCSIS's 18, ADSL's
//!   cells, ...); `off`, IP bytes alone, the scenario's own included.
//!   Unset or blank, each scenario keeps its own (IP bytes alone, but a
//!   testbed link's, `STRIMS_SIM_CAL_SEED_LINK`).
//! - `STRIMS_SIM_UPLINK_SLOTS=<slots>` hands every WAN host's uplink its
//!   messages in slots after its shaper (`strims_wan::slots`):
//!   `<min>-<max>` ms; `profiles`, each host its access kind's
//!   ([`Access::slots`](strims_wan::Access::slots): cable's grants); `off`,
//!   none, the scenario's own included. Unset or blank, each scenario's.
//! - `STRIMS_SIM_KNOWN_UPLINK=1` tells every WAN host the meter's truth
//!   as it boots and ahead of each of its stats samples, which reads it
//!   ([`HostSpec::upload_capacity_live`](crate::HostSpec::upload_capacity_live):
//!   [`Report::upload_cap_at`](crate::Report::upload_cap_at) for the second
//!   before, from the inputs the report takes it from), the oracle the
//!   upload meter is measured against: the node takes what it is told at
//!   once, so where the truth is above 0 its meter reads it at its sample,
//!   or less where its link was busy for at least half the meter's window,
//!   and where the truth is 0 it knows no capacity and measures. `=seed`
//!   tells only the hosts that seed a swarm, `=viewers` only the others. With
//!   `-static` (`=1-static`, `=seed-static`, `=viewers-static`) each is
//!   told once, before it sends, what its uplink carries (its rate, or its
//!   capacity schedule's mean) in channel bytes at a full message's share
//!   ([`full_share`](crate::report::full_share)), within its rate limit
//!   ([`HostSpec::upload_capacity`](crate::HostSpec::upload_capacity)).
//!   `=full` and `=half` tell every WAN host live, as `=1` does, an ideal
//!   figure in place of the truth
//!   ([`HostSpec::upload_ideal`](crate::HostSpec::upload_ideal)): the truth
//!   of its link with no competing upload on it, which `=half` divides by 1
//!   and the competing uploads sending on the host. Where `=1`'s figure
//!   bounds the node's own meter, these are the whole of it
//!   ([`UploadIdeal`](crate::UploadIdeal)). They take no `-static`.
//! - `STRIMS_SIM_MINUTES=<m>` sets the stream length of the scenarios that
//!   take one ([`stream_minutes`]).
//! - `STRIMS_SIM_CHUNK=<bytes>` and `STRIMS_SIM_MUNRO=<bytes>` give every
//!   swarm chunks and signatures of those sizes
//!   ([`with_chunks`](crate::SwarmSpec::with_chunks)): a media swarm's 4096
//!   and 32768 against the scenarios' 1 KiB frames. Either alone keeps the
//!   other's bytes.
//! - `STRIMS_SIM_MEDIA=<encoder>` and `STRIMS_SIM_SIGN=<policy>` make
//!   every swarm a live encoder's stream signed early
//!   ([`with_media`](crate::SwarmSpec::with_media); the forms of
//!   `strims_wan::live::Encoder::parse` and `Sign::parse`, `1500v` and
//!   `u8,t200`), in chunks of `STRIMS_SIM_CHUNK` bytes ([`MEDIA_CHUNK`]
//!   without it), the policy setting the chunks per signature.
//!   `STRIMS_SIM_SIGN=off`, or either alone, changes nothing.
//! - `STRIMS_SIM_PUSH_MODE=<mode>` runs every swarm in that push mode
//!   ([`with_push_mode`](crate::SwarmSpec::with_push_mode)): `pull` (pull
//!   alone, HAVEs and the requests they bring at the tick), `eager-have`
//!   (pull, HAVEs and requests as soon as they can go) or `hybrid` (push
//!   subscriptions over eager HAVEs).
//! - `STRIMS_SIM_STREAMS=<n>` gives every swarm `n` streams, at least 1
//!   ([`with_stream_count`](crate::SwarmSpec::with_stream_count)): chunk
//!   `i` is pushed in stream `i % n`.
//! - `STRIMS_SIM_STREAM_SECS=<s>` streams every swarm for `s` seconds from
//!   its start, the run ending 10 s after the last stops: the WAN cases'
//!   minute, longer. A scenario's faults, steps and competing uploads keep
//!   their times.
//! - `STRIMS_SIM_RTC=<stack>,...` links every host as a browser does
//!   ([`Scenario::over_webrtc`]): over WebRTC, through a signalling relay,
//!   host `i` on the `i`-th stack of the list, round: `chromium`,
//!   `firefox` or `str0m` (the window model's data channels, under
//!   `STRIMS_SIM_TCP=1`), or `udp` (str0m over UDP). `off` changes
//!   nothing.
//! - `STRIMS_SIM_DISCOVERY=1` lets the hosts make their swarms' links
//!   ([`Scenario::organic`]): each keeps only its link to the signalling
//!   relay and finds the others through transfer discovery.
//! - `STRIMS_SIM_HOSTILE=<kind>:<share>[,<kind>:<share>...]` makes each
//!   share of the first swarm's viewers hostile hosts of its kind
//!   ([`Scenario::hostile`]; the kinds are `hostile.rs`'s: `free-rider`,
//!   `liar`, `whitewasher`, `hog`, `grabber`, `withholder`, `colluder`,
//!   `free-rider+echo`, `liar+echo`), the kinds interleaved; `mix` takes
//!   the dishonest mix ([`Scenario::mix`]), which the run draws: 10-20 %
//!   of the viewers, free riders and liars in turn; `off` none.
//! - `STRIMS_SIM_CHURN=<viewers/min>:<away s>` makes the first swarm's
//!   viewers leave and rejoin in turn ([`Scenario::churn`]); `off` none.
//! - `STRIMS_SIM_ARRIVALS=<profile>` sets when the first swarm's viewers
//!   arrive ([`Scenario::arrivals`], [`crate::arrivals`]), times in
//!   seconds from the stream's start:
//!   `t0` (the default) with the run; `trickle` within the stream's first
//!   third, in random order, or `trickle:<per s>` as a Poisson stream at
//!   that rate; `event:<warm %>:<at s>:<window s>` that percentage of them
//!   over the stream's first `at`, the rest within `window` from `at`.
//! - `STRIMS_SIM_DEPART=<share %>:<at s>:<window s>[:abrupt]` makes that
//!   percentage of them, among those there by `at`, leave for good within
//!   `window` from `at` ([`Scenario::departures`]): gracefully, closing
//!   their links, or with `abrupt` going silent; `off` none.
//! - `STRIMS_SIM_SEED_PIN=<case>[-qos][:<slots>]` sets the first swarm's
//!   seed's allocation ([`Scenario::seed_pin`], [`crate::seed_pin`]): a
//!   pin of `random`, `whole`, `nearest`, `oracle` or `dc-only` viewers,
//!   the slots the seed's upload pays for unless `<slots>` names them; or
//!   with `admission` or `adaptive` the policy alone; `-qos` gives the
//!   seed's uplink shares by allocation; `off` the scenario's own.
//! - `STRIMS_SIM_SEED_LINKS=all` links the first swarm's seed to every
//!   viewer it has no link with ([`Scenario::link_seed_to_viewers`]), the
//!   topology a pin's bounds take: a pin names viewers the seed links to;
//!   `off` keeps the scenario's links.
//! - `STRIMS_SIM_LOOPS=1` feeds every node's parent and decision logs to
//!   the loop analysis ([`Scenario::loops`]), which the row's `loops*`,
//!   `grafts*` and `switches*` report; it takes the tap a capture would,
//!   so it fails with `STRIMS_SIM_CAPTURE`, and the logs are the legacy
//!   controller's, so it fails with another `STRIMS_SIM_CONTROLLER`.
//!   Changes no trace.
//! - `STRIMS_SIM_EXP=<flag>,...` sets experiment flags
//!   ([`Scenario::exp`]); `off` sets none.
//! - `STRIMS_SIM_MARGIN=<factor>` scales every node's ppspp utilization
//!   targets together ([`Scenario::margin`]): push admission's for the
//!   interior stream and for another, the busy fraction that sheds, and an
//!   adaptive seed's budget share, each at most 1
//!   ([`UtilizationTargets::scaled`](strims_ppspp::swarm_controller::legacy::scheduler_peer::push::UtilizationTargets::scaled)).
//!   A positive number; `off` or unset keeps them (1), as every real node
//!   does.
//! - `STRIMS_SIM_CONTROLLER=<name>` gives every node the swarm controller
//!   of that name in ppspp's registry ([`Scenario::controller`],
//!   `strims_ppspp::swarm_controller::registry`); unset or `off`, the
//!   legacy one, every real node's. A name the registry lacks fails the
//!   test. Leave it unset for the legacy controller: a run's knobs key its
//!   rows as set, so `legacy` keys them apart from the unset knob's. Under
//!   another controller the legacy one's logs and stats are absent (see
//!   [`Scenario::controller`]), and the knobs that read them fail the
//!   test: `STRIMS_SIM_LOOPS=1`, and the pool's `STRIMS_SIM_EXP` flags
//!   (`pool-*`).
//! - `STRIMS_SIM_CLOCK_SKEW=<skew>` puts every host's clock off true time
//!   ([`Scenario::clock_skew`]): `real` draws each host's offset from web
//!   telemetry's distribution ([`SkewClass`](crate::skew::SkewClass)), and
//!   `<ms>` puts every host that many milliseconds ahead or behind, up to
//!   [`MAX_SKEW`](crate::skew::MAX_SKEW) (more fails the test); `0` draws
//!   the signs alone; `off` skews and draws nothing. Unset, a scenario
//!   keeps its own, `real` unless it says otherwise.
//! - `STRIMS_SIM_TIMER_LATENESS=on` makes every node task's wake-ups and
//!   the frame writers' writes as late as a real node's of the host's
//!   kind are ([`Scenario::timer_lateness`]; [`crate::late`] says which
//!   timers that covers, and how late); `off` keeps them at their
//!   deadlines. Unset, a scenario keeps its own, on unless it says
//!   otherwise.
//! - `STRIMS_SIM_PACER_LATENESS=on` makes a browser host's held channel
//!   writers poll its pacer as late as its kind's host pacer polls are,
//!   each on a timer of its own ([`Scenario::pacer_lateness`],
//!   `crate::net`); `off` on time. `STRIMS_SIM_PACER_TURNS=on` makes the
//!   writers whose polls come at one instant read the host's load in turn
//!   ([`Scenario::pacer_turns`]); `off` as their tasks run.
//!   `STRIMS_SIM_PACER_HOLD=on` starts the holds a browser seed's frame
//!   writer's pass meets as late as the page's work does
//!   ([`Scenario::pacer_hold_start`]); `off` at the pass. Unset, a
//!   scenario keeps its own, on unless it says otherwise.
//!   `STRIMS_SIM_PACER_PASS=on`, with it, starts every write such a pass
//!   hands a data channel as late, not only the held ones
//!   ([`Scenario::pacer_pass_start`]); `off`, or unset, the held ones
//!   alone. `STRIMS_SIM_WRITER_CPU=on`, or unset, draws a probe-off
//!   Chromium frame writer's lateness on its testbed host's CPU (a twin's
//!   `STRIMS_SIM_CAL_CPU`), its whole-second writes apart
//!   ([`Scenario::writer_by_cpu`]); `off` the write path bench's for every
//!   write. `STRIMS_SIM_SETUP_CPU=on`, or unset, has a native seed or
//!   viewer on a testbed host (a twin's `STRIMS_SIM_CAL_CPU`) spend its
//!   CPU's time on each link dial and link-setup message, on the vCPUs they
//!   share, before it handles the message
//!   ([`Scenario::setup_by_cpu`]); `off` none. `STRIMS_SIM_PAGE_WRITES=off` sends a browser page's messages at
//!   its step's instant; `on`, or unset, each past it by the worker's work
//!   for the sends before it ([`Scenario::page_writes`]).
//!   `STRIMS_SIM_PAGE_ANSWERS=off` resumes a Chromium writer its stack's
//!   answer freed at the next step's instant; `on`, or unset, past the
//!   answer within the step ([`Scenario::page_answers`]).
//! - `STRIMS_SIM_TICK_US=<µs>` sets turmoil's step
//!   ([`Scenario::tick`]), which needn't be whole milliseconds but must
//!   divide one, so that every wire bin's edge falls on a step's end
//!   ([`crate::spec::tick_divides_ms`]): each step advances every host's
//!   clock by it, its timers still firing on tokio's whole milliseconds;
//!   the testbed and meter benches take it too.
//!   Unset, a scenario keeps its own, 250 µs unless it says otherwise,
//!   which takes a big cell about 1.3 times the wall of a 1 ms step and
//!   a small window-model cell 1.7 to 2.4 times.
//! - `STRIMS_SIM_LINK_SETUP_DRAWS=on` has each browser draw its links'
//!   setups as its stack's do, its metronome's phase among them
//!   ([`Scenario::link_setup_draws`]); `off` sets every link up on its
//!   stack's fixed parts. Unset, a scenario keeps its own, on unless it
//!   says otherwise.
//! - `STRIMS_SIM_SERIES=1` samples every node's transfers
//!   ([`Scenario::transfer_samples`]), which the run second by second
//!   (`Report::series_data`) and the tables' `seconds` take.
//! - `STRIMS_SIM_OUT=<dir>` writes each run's tables ([`crate::tables`],
//!   [`Report::write_tables`]) into `<dir>`, or into `<dir>/seed-<s>/`
//!   when the sweep runs more than one seed; it samples transfers as
//!   `STRIMS_SIM_SERIES=1` does. `STRIMS_SIM_BIN_MS=<ms>` (default 100)
//!   sets the width of the `bins` table's bins ([`Scenario::wire_bins`]),
//!   `STRIMS_SIM_BIN_NODES=1` adds each node's bins (`node_bins`) and
//!   channels with each peer (`peer_samples`), and
//!   `STRIMS_SIM_FORECAST=1` the nodes' forecast logs (`forecast`, large:
//!   [`Scenario::forecast_log`]), `STRIMS_SIM_SPEC=1` their request logs
//!   (`arrivals`, `haves`, `asks`, large: [`Scenario::request_logs`]), the
//!   seed's log (`seed_decisions`, `seed_sends`) and their links' path
//!   probes (`path_probes`),
//!   `STRIMS_SIM_PACKET_LOG=<hosts>` every packet those hosts offered their
//!   uplinks (`packets`, large and held to the run's end:
//!   [`Scenario::packet_log`]), `STRIMS_SIM_PARENT_CHECKS=1` their
//!   parent checks (`parent_checks`: [`Scenario::parent_checks`]) and
//!   `STRIMS_SIM_DECISIONS=1` their swarm controllers' decisions
//!   (`decisions`, written as the run goes: [`Scenario::decisions`]),
//!   which take the tap a capture would, so each fails with
//!   `STRIMS_SIM_CAPTURE` (and with
//!   `STRIMS_SIM_METER_CAPTURE`) but reads it beside the other,
//!   and `STRIMS_SIM_TIMER_LOG=<hosts>` those hosts' timers as they fire
//!   (`timers`: [`Scenario::timer_log`]), with
//!   `STRIMS_SIM_TIMER_PROBE=1` their timer probe's too
//!   ([`Scenario::timer_probe`]), and `STRIMS_SIM_LINK_LOG=<hosts>`
//!   those hosts' links' I/O as it happens (`link_writes`, `link_reads`,
//!   `link_samples`: [`Scenario::link_log`]), and
//!   `STRIMS_SIM_TRACE_SCTP=<hosts>` each packet and timer of those hosts'
//!   data channels' associations (`sctp_events`: [`Scenario::sctp_log`]).
//!   Each log takes its hosts as [`HostSet::parse`] reads them (`all` or
//!   `1`, `seed`, `viewers`, `off`, or `hosts:` and host indices,
//!   `hosts:0,3`; any other bare number, `0` too, is refused), and its run
//!   refuses one naming a host the run lacks ([`Scenario::check_logs`]).
//!   The logs change no trace. The probe
//!   runs a task of its own on each host; with lateness off it changes no
//!   decision, and with it on its lateness streams fork the run's rng
//!   ([`crate::late`]), so a run whose controller draws after them can
//!   decide otherwise.
//! - `STRIMS_SIM_ROWS=1` prints each run's measures as one line,
//!   `ROW {json}`, on stdout ([`Report::row`]).
//! - `STRIMS_SIM_JOB=1` runs the sweep as one sim farm job
//!   (`hack/sim-farm`): the one seed `STRIMS_SIM_SEED` names, once, and its
//!   row. The farm checks that runs reproduce, so the seed isn't replayed
//!   here. A failed check goes into the row (`passed`, `failure`) and to
//!   stderr, and doesn't fail the test: a trial counts it.
//!
//! Outside a farm job, the first seed runs a second time and must give the
//! same trace hash.
//!
//! A sweep starts every run at once, the second run of the first seed
//! included, each on a thread of its own. Runs on separate threads are
//! independent: turmoil keeps a simulation's world in thread-local state
//! and runs all of its hosts on the thread that steps it, and [`run`] seeds
//! str0m's thread-local rng and counts the heap of that thread only. Once
//! every run has ended, the reports are printed and checked in seed order,
//! so a failing sweep reports its lowest failing seed.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::thread;
use std::time::Duration;

use strims_ppspp::{PushMode, SwarmControllerKind};
use strims_wan::access::{Bucket, Site};
use strims_wan::live::{Encoder, Sign};

use crate::report::Report;
use crate::run::run;
use crate::skew::ClockSkew;
use crate::spec::{Arrivals, Departures, HostIx, HostSet, Scenario, SendBuffer, UploadIdeal};
use crate::wan::SctpProfile;

/// A media swarm's chunk size without `STRIMS_SIM_CHUNK`: a video swarm's.
pub const MEDIA_CHUNK: usize = 4096;

/// The least bucket `STRIMS_SIM_UPLINK_BURST` takes: a full Ethernet
/// frame, which tbf needs to send one at all (`hack/testbed/run.sh`'s
/// `SEED_BURST` floor).
pub const MIN_BURST: u64 = 1514;

/// What is wrong with `site`'s bucket, if it holds less than its link's
/// largest frame (a full packet's charge, `Framing::packet(1500)`): a
/// shaper drops a packet its bucket can't cover whole, so the testbed
/// refuses such a bucket ([`strims_wan::testbed::Spec::check_bucket`]), and the
/// model would pass what the testbed drops.
fn small_bucket(site: &Site) -> Option<String> {
    let b = site.profile.bucket?;
    let frame = site.profile.framing.packet(1500) as u64;
    (b.bytes < frame).then(|| {
        format!(
            "a bucket of {} bytes is less than its link's largest frame, {frame} bytes",
            b.bytes
        )
    })
}

/// `STRIMS_SIM_UPLINK_BURST=profiles`' bucket for `site`: its access
/// kind's ([`Access::bucket`](strims_wan::Access::bucket)), at least its
/// kind's largest frame (a cable link's 125 ms of a rate under about
/// 0.1 Mbit/s is less than a DOCSIS frame).
pub(crate) fn profile_bucket(site: &Site) -> Option<Bucket> {
    site.access.bucket(site.profile.up).map(|b| Bucket {
        bytes: b.bytes.max(site.access.framing().packet(1500) as u64),
        ..b
    })
}

/// Fails on a WAN host of `spec` whose bucket is smaller than its link's
/// largest frame ([`small_bucket`]); a host with a capacity schedule
/// sends in its opportunities, its bucket unused, and passes.
#[allow(clippy::panic)] // a knob's bucket the testbed refuses fails its test
fn check_buckets(spec: &Scenario) {
    for h in spec.hosts.iter().filter(|h| h.up_capacity.is_none()) {
        if let Some(e) = h.site.and_then(|s| small_bucket(&s)) {
            panic!(
                "{}: {e} (STRIMS_SIM_UPLINK_BURST, STRIMS_SIM_FRAMING)",
                h.name
            );
        }
    }
}

/// How far `STRIMS_SIM_COMPETE`'s sink is.
pub const COMPETE_RTT: Duration = Duration::from_millis(30);

/// `STRIMS_SIM_VIEWER_UP_MBIT`'s uplinks in bytes per second; `None`
/// blank or `off`.
fn parse_up_mbit(v: &str) -> Result<Option<Vec<u64>>, String> {
    let v = v.trim();
    if v.is_empty() || v == "off" {
        return Ok(None);
    }
    v.split(',')
        .map(|m| {
            m.trim()
                .parse::<f64>()
                .ok()
                .filter(|m| m.is_finite() && *m > 0.0)
                .map(|m| (m * 125_000.0) as u64)
                .filter(|&b| b > 0)
                .ok_or_else(|| format!("{m:?} is no rate in Mbit/s of at least a byte per second"))
        })
        .collect::<Result<_, _>>()
        .map(Some)
}

/// A group of hosts and its `<s>:<x>` pairs, `s` seconds after the first
/// swarm's start.
type HostSchedule = (HostSet, Vec<(Duration, f64)>);

/// `s` seconds, at least 0, as a [`Duration`].
fn seconds(s: f64) -> Result<Duration, String> {
    Duration::try_from_secs_f64(s).map_err(|e| format!("{s} s: {e}"))
}

/// `<hosts>@<s>:<x> ...[;<hosts>@...]`, `s` and `x` finite and at least 0;
/// empty for blank or `off`.
fn parse_host_schedules(v: &str) -> Result<Vec<HostSchedule>, String> {
    let v = v.trim();
    if v.is_empty() || v == "off" {
        return Ok(Vec::new());
    }
    let number = |x: &str| {
        x.parse::<f64>()
            .ok()
            .filter(|x| x.is_finite() && *x >= 0.0)
            .ok_or_else(|| format!("{x:?} is no number at least 0"))
    };
    v.split(';')
        .map(|group| {
            let (hosts, pairs) = group
                .split_once('@')
                .ok_or_else(|| format!("{group:?} is no <hosts>@<s>:<x> ..."))?;
            let hosts =
                HostSet::parse(hosts)?.ok_or_else(|| format!("{group:?} names no hosts"))?;
            let pairs = pairs
                .split_whitespace()
                .map(|p| {
                    let (at, x) = p
                        .split_once(':')
                        .ok_or_else(|| format!("{p:?} is no <s>:<x>"))?;
                    Ok((seconds(number(at)?)?, number(x)?))
                })
                .collect::<Result<Vec<_>, String>>()?;
            if pairs.is_empty() {
                return Err(format!("{group:?} has no <s>:<x>"));
            }
            Ok((hosts, pairs))
        })
        .collect()
}

/// Knob `k`'s value as `parse` reads it, `None` unset.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn parsed_knob<T>(k: &str, parse: impl Fn(&str) -> Result<T, String>) -> Option<T> {
    env(k).map(|v| parse(&v).unwrap_or_else(|e| panic!("{k}={v}: {e}")))
}

/// Applies the uplink knobs' settings to `spec`.
fn shape_uplinks(
    spec: &mut Scenario,
    ups: Option<&[u64]>,
    steps: &[HostSchedule],
    competing: &[HostSchedule],
) -> Result<(), String> {
    if let Some(ups) = ups {
        spec.viewer_uplinks(ups)
            .map_err(|e| format!("STRIMS_SIM_VIEWER_UP_MBIT: {e}"))?;
    }
    for (hosts, pairs) in steps {
        spec.scale_uplinks(hosts, pairs)
            .map_err(|e| format!("STRIMS_SIM_UP_SCALE: {e}"))?;
    }
    for (hosts, pairs) in competing {
        pairs
            .iter()
            .map(|&(at, secs)| Ok((at, seconds(secs)?)))
            .collect::<Result<Vec<_>, String>>()
            .and_then(|uploads| spec.compete_at(hosts, &uploads, COMPETE_RTT))
            .map_err(|e| format!("STRIMS_SIM_COMPETE: {e}"))?;
    }
    Ok(())
}

/// Seeds per sweep when `STRIMS_SIM_SEEDS` isn't set.
pub const DEFAULT_SEEDS: u64 = 8;
/// The same in a debug build.
pub const DEFAULT_SEEDS_DEBUG: u64 = 2;

/// Reads a run setting from the environment. Only the test run's
/// configuration comes from here, never the simulated nodes'.
#[allow(clippy::disallowed_methods)]
fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The seeds a sweep runs (see the module docs).
pub fn seeds() -> Vec<u64> {
    seeds_from(1)
}

/// [`seeds`], from `from` when `STRIMS_SIM_SEED_FROM` isn't set.
fn seeds_from(from: u64) -> Vec<u64> {
    let n = if cfg!(debug_assertions) {
        DEFAULT_SEEDS_DEBUG
    } else {
        DEFAULT_SEEDS
    };
    seeds_or(n, from)
}

/// [`seeds`], with `n` seeds from `from` when `STRIMS_SIM_SEEDS` and
/// `STRIMS_SIM_SEED_FROM` aren't set.
fn seeds_or(n: u64, from: u64) -> Vec<u64> {
    if let Some(s) = env("STRIMS_SIM_SEED").and_then(|s| s.trim().parse().ok()) {
        return vec![s];
    }
    let n = env("STRIMS_SIM_SEEDS")
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(n)
        .max(1);
    let from: u64 = env("STRIMS_SIM_SEED_FROM")
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(from);
    (from..from.saturating_add(n)).collect()
}

fn replay(test: &str, seed: u64) -> String {
    format!(
        "replay: STRIMS_SIM_SEED={seed} cargo test -p strims-sim --release --test scenarios {test} -- --exact --nocapture --include-ignored"
    )
}

/// `STRIMS_SIM_KNOWN_UPLINK=<which>` (the module docs) on `spec`. A value
/// it doesn't know tells no host.
fn tell_uplinks(spec: &mut Scenario, which: &str) -> Result<(), String> {
    let seeds: Vec<HostIx> = spec.swarms.iter().map(|s| s.seed).collect();
    let (which, live) = match which.strip_suffix("-static") {
        Some(w) => (w, false),
        None => (which, true),
    };
    let ideal = match which {
        "full" => Some(UploadIdeal::Full),
        "half" => Some(UploadIdeal::Half),
        _ => None,
    };
    if ideal.is_some() && !live {
        return Err("the ideal figures are told live: no -static".to_owned());
    }
    for (i, h) in spec.hosts.iter_mut().enumerate() {
        let seed = seeds.contains(&i);
        let told = match which {
            "1" => true,
            "seed" => seed,
            "viewers" => !seed,
            _ => ideal.is_some(),
        };
        if told && let Some(site) = h.site {
            if live {
                h.upload_capacity_live = true;
                h.upload_ideal = ideal;
            } else {
                // Told before it sends: what the link carries in channel
                // bytes, at a full message's share, within its rate limit,
                // as the truth before any of its windows is near
                // saturation.
                let link = h
                    .up_capacity
                    .as_ref()
                    .map_or(site.profile.up, |c| c.mean_rate());
                let full = (link as f64 * crate::report::full_share(h)) as u64;
                h.upload_capacity = Some(h.uplink.map_or(full, |l| l.min(full)));
            }
        }
    }
    Ok(())
}

#[allow(clippy::panic)] // a failed sweep fails its test
fn fail(test: &str, seed: u64, msg: &str, trace: &[String]) -> ! {
    let tail = trace.len().saturating_sub(60);
    for l in trace.get(tail..).unwrap_or_default() {
        eprintln!("  | {l}");
    }
    panic!(
        "{test} failed with seed {seed}: {msg}\n{}",
        replay(test, seed)
    );
}

/// How a run ended: its report, turmoil's error, or its panic.
type Outcome = thread::Result<Result<Report, String>>;

/// The report of a run that ended well. A run that failed fails the sweep
/// with its seed; a panic resumes on the calling thread.
fn report_of(test: &str, seed: u64, outcome: Outcome) -> Report {
    match outcome {
        Ok(Ok(r)) => {
            if env("STRIMS_SIM_TRACE").is_some_and(|v| v != "0") {
                for l in &r.trace {
                    eprintln!("  | {l}");
                }
            }
            r
        }
        Ok(Err(e)) => fail(test, seed, &format!("simulation failed: {e}"), &[]),
        Err(p) => {
            eprintln!("{test} panicked with seed {seed}\n{}", replay(test, seed));
            resume_unwind(p)
        }
    }
}

/// A run on a thread of its own, or one whose thread couldn't start, which
/// then runs on the calling thread when joined.
enum Run<'scope> {
    Started(thread::ScopedJoinHandle<'scope, Result<Report, String>>),
    Unstarted(u64),
}

impl Run<'_> {
    /// The run's outcome once it has ended. Every run is joined, so a run's
    /// panic reaches its outcome and never fails the scope.
    fn join(self, build: &impl Fn(u64) -> Scenario) -> Outcome {
        match self {
            Run::Started(handle) => handle.join(),
            Run::Unstarted(seed) => catch_unwind(AssertUnwindSafe(|| run(build(seed), seed))),
        }
    }
}

/// A scenario setting from the run's environment, if set and not blank.
/// A value that doesn't parse fails the test, so a mistyped setting can't
/// run the default instead.
#[allow(clippy::panic)] // a mistyped setting fails its test
pub fn knob<T: std::str::FromStr>(name: &str) -> Option<T> {
    let v = env(name)?;
    let v = v.trim();
    if v.is_empty() {
        return None;
    }
    match v.parse() {
        Ok(x) => Some(x),
        Err(_) => panic!("{name}={v} doesn't parse"),
    }
}

/// `STRIMS_SIM_MEDIA` and `STRIMS_SIM_SIGN`, when both are set and the
/// policy isn't `off`.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn media_knobs() -> Option<(Encoder, Sign)> {
    let encoder = env("STRIMS_SIM_MEDIA")
        .map(|s| Encoder::parse(s.trim()).unwrap_or_else(|e| panic!("STRIMS_SIM_MEDIA={e}")));
    let sign = env("STRIMS_SIM_SIGN")
        .and_then(|s| Sign::parse(s.trim()).unwrap_or_else(|e| panic!("STRIMS_SIM_SIGN={e}")));
    encoder.zip(sign)
}

/// `STRIMS_SIM_PUSH_MODE`'s modes: `pull`, `eager-have` or `hybrid`.
fn parse_push_mode(v: &str) -> Result<PushMode, String> {
    match v.trim() {
        "pull" => Ok(PushMode::Off),
        "eager-have" => Ok(PushMode::EagerHave),
        "hybrid" => Ok(PushMode::Hybrid),
        other => Err(format!("{other} is no mode: pull, eager-have or hybrid")),
    }
}

/// `STRIMS_SIM_PUSH_MODE` ([`parse_push_mode`]), if set and not blank.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn push_mode_knob() -> Option<PushMode> {
    let v = env("STRIMS_SIM_PUSH_MODE").filter(|v| !v.trim().is_empty())?;
    Some(parse_push_mode(&v).unwrap_or_else(|e| panic!("STRIMS_SIM_PUSH_MODE={e}")))
}

/// `STRIMS_SIM_CONTROLLER`'s names: those of ppspp's controller registry
/// (`strims_ppspp::swarm_controller::registry`); `off` or blank, none (the
/// scenario's own, the legacy one).
pub(crate) fn parse_controller(v: &str) -> Result<Option<SwarmControllerKind>, String> {
    match v.trim() {
        "off" | "" => Ok(None),
        v => v.parse().map(Some),
    }
}

/// Refuses the knobs that read the legacy controller's logs and stats
/// under another controller `kind`: `STRIMS_SIM_LOOPS=1` (`loops`) and
/// the pool's `STRIMS_SIM_EXP` flags among `exp`.
fn controller_takes(kind: SwarmControllerKind, exp: &[&str], loops: bool) -> Result<(), String> {
    if kind == SwarmControllerKind::LEGACY {
        return Ok(());
    }
    if loops {
        return Err(format!(
            "STRIMS_SIM_LOOPS=1 reads the legacy controller's parent and decision logs: not with STRIMS_SIM_CONTROLLER={kind}"
        ));
    }
    if let Some(f) = exp.iter().find(|f| f.starts_with("pool-")) {
        return Err(format!(
            "STRIMS_SIM_EXP={f}: the pool reads the legacy controller's stats: not with STRIMS_SIM_CONTROLLER={kind}"
        ));
    }
    Ok(())
}

/// `STRIMS_SIM_CONTROLLER` ([`parse_controller`]), if set and not `off`;
/// it fails with the knobs [`controller_takes`] refuses, the experiment
/// flags `exp` and `STRIMS_SIM_LOOPS` (`loops`).
#[allow(clippy::panic)] // a mistyped setting fails its test
fn controller_knob(exp: &[&str], loops: bool) -> Option<SwarmControllerKind> {
    let v = env("STRIMS_SIM_CONTROLLER")?;
    let kind = parse_controller(&v).unwrap_or_else(|e| panic!("STRIMS_SIM_CONTROLLER={e}"))?;
    controller_takes(kind, exp, loops).unwrap_or_else(|e| panic!("{e}"));
    Some(kind)
}

/// `STRIMS_SIM_STREAMS`, if set and not blank: at least 1.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn streams_knob() -> Option<usize> {
    let n: usize = knob("STRIMS_SIM_STREAMS")?;
    if n == 0 {
        panic!("STRIMS_SIM_STREAMS=0: at least 1");
    }
    Some(n)
}

/// `STRIMS_SIM_EXP`'s flags, comma-separated; `off` is none.
#[allow(clippy::panic)] // a mistyped flag fails its test
fn exp_knob() -> Vec<&'static str> {
    let Some(v) = env("STRIMS_SIM_EXP").filter(|v| v.trim() != "off") else {
        return Vec::new();
    };
    let flags: Vec<&'static str> = v
        .split(',')
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(|f| {
            crate::spec::EXP_FLAGS
                .iter()
                .copied()
                .find(|&k| k == f)
                .unwrap_or_else(|| panic!("STRIMS_SIM_EXP: {f} is no flag"))
        })
        .collect();
    if flags.contains(&"uplink-meter") && flags.contains(&"carried-meter") {
        panic!("STRIMS_SIM_EXP: uplink-meter and carried-meter each give every node its meter");
    }
    flags
}

/// `STRIMS_SIM_MARGIN`'s factor: a positive number; `off` or blank, none.
fn parse_margin(v: &str) -> Result<Option<f64>, String> {
    match v.trim() {
        "off" | "" => Ok(None),
        v => match v.parse::<f64>() {
            Ok(m) if m.is_finite() && m > 0.0 => Ok(Some(m)),
            _ => Err(format!("{v} is no positive factor")),
        },
    }
}

/// `STRIMS_SIM_MARGIN` ([`parse_margin`]), if set.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn margin_knob() -> Option<f64> {
    let v = env("STRIMS_SIM_MARGIN")?;
    parse_margin(&v).unwrap_or_else(|e| panic!("STRIMS_SIM_MARGIN={e}"))
}

/// What `STRIMS_SIM_HOSTILE` makes of the first swarm's viewers.
#[derive(Clone, Debug, PartialEq)]
enum Hostile {
    /// Each kind's share ([`Scenario::hostile`]).
    Shares(Vec<(&'static str, f64)>),
    /// The dishonest mix ([`Scenario::mix`]).
    Mix,
}

/// `STRIMS_SIM_HOSTILE`'s forms: `<kind>:<share>[,<kind>:<share>...]`,
/// each kind once with a share from 0 to 1, or `mix`; `off` or blank,
/// none.
fn parse_hostile(v: &str) -> Result<Option<Hostile>, String> {
    let v = v.trim();
    match v {
        "off" | "" => return Ok(None),
        "mix" => return Ok(Some(Hostile::Mix)),
        _ => {}
    }
    let mut shares: Vec<(&'static str, f64)> = Vec::new();
    for part in v.split(',') {
        let (kind, share) = part
            .split_once(':')
            .ok_or_else(|| format!("{part} is no <kind>:<share>"))?;
        let kind = crate::hostile::KINDS
            .iter()
            .copied()
            .find(|&k| k == kind.trim())
            .ok_or_else(|| format!("{kind} is no kind"))?;
        if shares.iter().any(|&(k, _)| k == kind) {
            return Err(format!("{kind} is named twice"));
        }
        let share = share
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|x| (0.0..=1.0).contains(x))
            .ok_or_else(|| format!("{share} is no share from 0 to 1"))?;
        shares.push((kind, share));
    }
    Ok(Some(Hostile::Shares(shares)))
}

/// `STRIMS_SIM_HOSTILE` ([`parse_hostile`]), if set.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn hostile_knob() -> Option<Hostile> {
    let v = env("STRIMS_SIM_HOSTILE")?;
    parse_hostile(&v).unwrap_or_else(|e| panic!("STRIMS_SIM_HOSTILE={v}: {e}"))
}

/// `STRIMS_SIM_CHURN=<viewers/min>:<away s>` ([`Scenario::churn`]); `off`
/// none.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn churn_knob() -> Option<(f64, Duration)> {
    let v = env("STRIMS_SIM_CHURN").filter(|v| v.trim() != "off")?;
    let parse = |x: &str| {
        x.trim()
            .parse::<f64>()
            .unwrap_or_else(|_| panic!("STRIMS_SIM_CHURN: {v} is no <viewers/min>:<away s>"))
    };
    let (rate, away) = v
        .split_once(':')
        .unwrap_or_else(|| panic!("STRIMS_SIM_CHURN: {v} is no <viewers/min>:<away s>"));
    Some((parse(rate), Duration::from_secs_f64(parse(away))))
}

/// `STRIMS_SIM_DEPART=<share>:<at>:<window>[:abrupt]`
/// ([`Scenario::departures`]); `off` none.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn depart_knob() -> Option<Departures> {
    let v = env("STRIMS_SIM_DEPART").filter(|v| !matches!(v.trim(), "off" | ""))?;
    Some(
        v.parse()
            .unwrap_or_else(|e| panic!("STRIMS_SIM_DEPART={v}: {e}")),
    )
}

/// `STRIMS_SIM_CLOCK_SKEW` ([`Scenario::clock_skew`]), if set and not
/// blank.
#[allow(clippy::panic)] // a mistyped setting, or one past the cap, fails its test
fn clock_skew_knob() -> Option<ClockSkew> {
    let v = env("STRIMS_SIM_CLOCK_SKEW").filter(|v| !v.trim().is_empty())?;
    Some(
        v.parse()
            .unwrap_or_else(|e| panic!("STRIMS_SIM_CLOCK_SKEW={v}: {e}")),
    )
}

/// `STRIMS_SIM_TIMER_LATENESS` ([`Scenario::timer_lateness`]): `on` or
/// `off`, if set and not blank.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn timer_lateness_knob() -> Option<bool> {
    let v = env("STRIMS_SIM_TIMER_LATENESS").filter(|v| !v.trim().is_empty())?;
    match v.trim() {
        "on" => Some(true),
        "off" => Some(false),
        other => panic!("STRIMS_SIM_TIMER_LATENESS={other}: on or off"),
    }
}

/// The switch `name` (`STRIMS_SIM_PACER_LATENESS`,
/// [`Scenario::pacer_lateness`]; `STRIMS_SIM_PACER_TURNS`,
/// [`Scenario::pacer_turns`]; `STRIMS_SIM_PACER_HOLD`,
/// [`Scenario::pacer_hold_start`]; `STRIMS_SIM_PACER_PASS`,
/// [`Scenario::pacer_pass_start`]; `STRIMS_SIM_WRITER_CPU`,
/// [`Scenario::writer_by_cpu`]; `STRIMS_SIM_SETUP_CPU`,
/// [`Scenario::setup_by_cpu`]; `STRIMS_SIM_PAGE_WRITES`,
/// [`Scenario::page_writes`]; `STRIMS_SIM_PAGE_ANSWERS`,
/// [`Scenario::page_answers`]; `STRIMS_SIM_LINK_SETUP_DRAWS`,
/// [`Scenario::link_setup_draws`]): `on` or `off`, if set and not blank.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn on_off_knob(name: &str) -> Option<bool> {
    let v = env(name).filter(|v| !v.trim().is_empty())?;
    match v.trim() {
        "on" => Some(true),
        "off" => Some(false),
        other => panic!("{name}={other}: on or off"),
    }
}

/// `STRIMS_SIM_TICK_US` ([`Scenario::tick`]): a step that divides a ms
/// ([`tick_of_us`]).
#[allow(clippy::panic)] // a mistyped setting fails its test
pub(crate) fn tick_knob() -> Option<Duration> {
    let us = knob::<u64>("STRIMS_SIM_TICK_US")?;
    Some(tick_of_us(us).unwrap_or_else(|e| panic!("STRIMS_SIM_TICK_US={us}: {e}")))
}

/// A step of `us` µs, refused unless it divides a ms
/// ([`crate::spec::tick_divides_ms`]): every run the knob sets keeps wire
/// bins, whose whole-ms edges would otherwise fall inside steps.
fn tick_of_us(us: u64) -> Result<Duration, String> {
    let tick = Duration::from_micros(us);
    if crate::spec::tick_divides_ms(tick) {
        Ok(tick)
    } else {
        Err(format!(
            "a step of {us} µs doesn't divide 1 ms: the wire bins' edges, whole ms apart, \
             would fall inside steps (take a divisor of 1000 µs, as 100, 250, 500 or 1000)"
        ))
    }
}

/// A log's hosts ([`HostSet::parse`]): `STRIMS_SIM_TIMER_LOG`
/// ([`Scenario::timer_log`]), `STRIMS_SIM_LINK_LOG`
/// ([`Scenario::link_log`]), `STRIMS_SIM_TRACE_SCTP`
/// ([`Scenario::sctp_log`]) or `STRIMS_SIM_PACKET_LOG`
/// ([`Scenario::packet_log`]).
#[allow(clippy::panic)] // a mistyped setting fails its test
fn log_knob(k: &str) -> Option<HostSet> {
    let v = env(k)?;
    log_of(k, &v).unwrap_or_else(|e| panic!("{e}"))
}

/// Log knob `k`'s hosts, from its value `v` ([`log_knob`]).
pub(crate) fn log_of(k: &str, v: &str) -> Result<Option<HostSet>, String> {
    HostSet::parse(v).map_err(|e| format!("{k}={v}: {e}"))
}

/// `STRIMS_SIM_SEED_PIN` ([`crate::seed_pin::SeedPin::parse`]), if set
/// and not `off`.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn seed_pin_knob() -> Option<crate::seed_pin::SeedPin> {
    let v = env("STRIMS_SIM_SEED_PIN")?;
    crate::seed_pin::SeedPin::parse(&v).unwrap_or_else(|e| panic!("STRIMS_SIM_SEED_PIN={v}: {e}"))
}

/// Whether `STRIMS_SIM_SEED_LINKS` is `all`; unset, blank or `off` is
/// not.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn seed_links_knob() -> bool {
    match env("STRIMS_SIM_SEED_LINKS").as_deref().map(str::trim) {
        None | Some("" | "off") => false,
        Some("all") => true,
        Some(v) => panic!("STRIMS_SIM_SEED_LINKS={v}: all or off"),
    }
}

/// What `STRIMS_SIM_UPLINK_BURST` gives every WAN host's uplink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UplinkBurst {
    /// No bucket, the scenario's own included.
    Off,
    /// A bucket of that many bytes, leaving at once.
    Bytes(u64),
    /// Each host its access kind's bucket ([`strims_wan::Access::bucket`]).
    Profiles,
}

/// `STRIMS_SIM_UPLINK_BURST`'s forms: `off`, `profiles` or a byte count
/// of at least [`MIN_BURST`]; blank, none.
fn parse_uplink_burst(v: &str) -> Result<Option<UplinkBurst>, String> {
    match v.trim() {
        "" => Ok(None),
        "off" => Ok(Some(UplinkBurst::Off)),
        "profiles" => Ok(Some(UplinkBurst::Profiles)),
        bytes => match bytes.parse::<u64>() {
            Ok(b) if b >= MIN_BURST => Ok(Some(UplinkBurst::Bytes(b))),
            _ => Err(format!(
                "{bytes} is no bucket: off, profiles or at least {MIN_BURST} bytes"
            )),
        },
    }
}

/// What `STRIMS_SIM_FRAMING` gives every WAN host's uplink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FramingKnob {
    Off,
    Ethernet,
    Profiles,
}

/// `STRIMS_SIM_FRAMING`, if set.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn framing_knob() -> Option<FramingKnob> {
    match env("STRIMS_SIM_FRAMING").as_deref().map(str::trim) {
        None | Some("") => None,
        Some("off") => Some(FramingKnob::Off),
        Some("ethernet") => Some(FramingKnob::Ethernet),
        Some("profiles") => Some(FramingKnob::Profiles),
        Some(v) => panic!("STRIMS_SIM_FRAMING={v}: off, ethernet or profiles"),
    }
}

/// What `STRIMS_SIM_UPLINK_SLOTS` gives every WAN host's uplink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlotsKnob {
    Off,
    Profiles,
    Fixed(strims_wan::slots::Slots),
}

/// `STRIMS_SIM_UPLINK_SLOTS`'s forms: `off`, `profiles` or
/// `<min>-<max>` ms; blank, none.
fn parse_uplink_slots(v: &str) -> Result<Option<SlotsKnob>, String> {
    let ms = |x: &str| {
        x.trim()
            .parse::<f64>()
            .ok()
            .filter(|m| m.is_finite() && *m >= 0.0)
            .map(|m| strims_base::time::Duration::from_nanos((m * 1e6) as i64))
    };
    match v.trim() {
        "" => Ok(None),
        "off" => Ok(Some(SlotsKnob::Off)),
        "profiles" => Ok(Some(SlotsKnob::Profiles)),
        r => match r.split_once('-').and_then(|(a, b)| Some((ms(a)?, ms(b)?))) {
            Some((min, max)) if min <= max => {
                Ok(Some(SlotsKnob::Fixed(strims_wan::slots::Slots {
                    min,
                    max,
                })))
            }
            _ => Err(format!("{r}: off, profiles or <min>-<max> ms")),
        },
    }
}

/// `STRIMS_SIM_UPLINK_SLOTS` ([`parse_uplink_slots`]), if set.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn uplink_slots_knob() -> Option<SlotsKnob> {
    let v = env("STRIMS_SIM_UPLINK_SLOTS")?;
    parse_uplink_slots(&v).unwrap_or_else(|e| panic!("STRIMS_SIM_UPLINK_SLOTS={v}: {e}"))
}

/// `STRIMS_SIM_UPLINK_BURST` ([`parse_uplink_burst`]), if set.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn uplink_burst_knob() -> Option<UplinkBurst> {
    let v = env("STRIMS_SIM_UPLINK_BURST")?;
    parse_uplink_burst(&v).unwrap_or_else(|e| panic!("STRIMS_SIM_UPLINK_BURST={v}: {e}"))
}

/// `STRIMS_SIM_RTC`'s stacks; `off` is none.
#[allow(clippy::panic)] // a mistyped setting fails its test
fn rtc_knob() -> Option<Vec<Option<SctpProfile>>> {
    let v = env("STRIMS_SIM_RTC").filter(|v| v.trim() != "off")?;
    let stacks = v
        .split(',')
        .map(|s| match s.trim() {
            "chromium" => Some(SctpProfile::CHROMIUM),
            "firefox" => Some(SctpProfile::FIREFOX),
            "str0m" => Some(SctpProfile::STR0M),
            "udp" => None,
            other => panic!("STRIMS_SIM_RTC: {other} is no stack"),
        })
        .collect();
    Some(stacks)
}

/// The stream length of a scenario that takes it from the run's settings:
/// `STRIMS_SIM_MINUTES=<m>`, else `default` minutes.
pub fn stream_minutes(default: u64) -> u64 {
    env("STRIMS_SIM_MINUTES")
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(default)
        .max(1)
}

/// Runs scenario `build(seed)` for every seed of [`seeds`] and the first
/// seed a second time, all at once, then checks each report with `check`
/// and compares the first seed's trace hashes. A failure panics with the
/// seed and a one-line replay command. `test` is the test function's name
/// (for the replay command and the runs' thread names).
pub fn sweep(
    test: &str,
    build: impl Fn(u64) -> Scenario + Sync,
    check: impl Fn(&Report) -> Result<(), String>,
) -> Vec<Report> {
    sweep_seeds(test, seeds(), build, check)
}

/// [`sweep`] over `n` seeds unless `STRIMS_SIM_SEEDS` says otherwise, for
/// scenarios too long for the default count.
pub fn sweep_n(
    test: &str,
    n: u64,
    build: impl Fn(u64) -> Scenario + Sync,
    check: impl Fn(&Report) -> Result<(), String>,
) -> Vec<Report> {
    sweep_seeds(test, seeds_or(n, 1), build, check)
}

/// [`sweep`] over the seeds from `from`: for a check that thresholds a
/// few samples per seed, where a seed's draw can fail it while the rate
/// it checks holds.
pub fn sweep_from(
    test: &str,
    from: u64,
    build: impl Fn(u64) -> Scenario + Sync,
    check: impl Fn(&Report) -> Result<(), String>,
) -> Vec<Report> {
    sweep_seeds(test, seeds_from(from), build, check)
}

/// [`sweep`] at `seed` alone unless `STRIMS_SIM_SEED` names another: a
/// case that reproduces a mode, at a seed it shows on.
pub fn sweep_at(
    test: &str,
    seed: u64,
    build: impl Fn(u64) -> Scenario + Sync,
    check: impl Fn(&Report) -> Result<(), String>,
) -> Vec<Report> {
    let seed = env("STRIMS_SIM_SEED")
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(seed);
    sweep_seeds(test, vec![seed], build, check)
}

fn sweep_seeds(
    test: &str,
    seeds: Vec<u64>,
    build: impl Fn(u64) -> Scenario + Sync,
    check: impl Fn(&Report) -> Result<(), String>,
) -> Vec<Report> {
    let capture = env("STRIMS_SIM_CAPTURE");
    let meter_capture = env("STRIMS_SIM_METER_CAPTURE")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let send_buffer = env("STRIMS_SIM_SEND_BUFFER").and_then(|s| s.trim().parse::<u64>().ok());
    let known_uplink = env("STRIMS_SIM_KNOWN_UPLINK").map(|s| s.trim().to_owned());
    let viewer_ups = parsed_knob("STRIMS_SIM_VIEWER_UP_MBIT", parse_up_mbit).flatten();
    let up_scale = parsed_knob("STRIMS_SIM_UP_SCALE", parse_host_schedules).unwrap_or_default();
    let compete = parsed_knob("STRIMS_SIM_COMPETE", parse_host_schedules).unwrap_or_default();
    let uplink_burst = uplink_burst_knob();
    let framing = framing_knob();
    let uplink_slots = uplink_slots_knob();
    let rows = env("STRIMS_SIM_ROWS").is_some_and(|s| s.trim() == "1");
    let job = env("STRIMS_SIM_JOB").is_some_and(|s| s.trim() == "1");
    assert!(
        !job || seeds.len() == 1,
        "STRIMS_SIM_JOB runs one seed: set STRIMS_SIM_SEED"
    );
    let window = env("STRIMS_SIM_TCP").is_some_and(|s| s.trim() == "1");
    let series = env("STRIMS_SIM_SERIES").is_some_and(|s| s.trim() == "1");
    let out = env("STRIMS_SIM_OUT")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from);
    let bin = Duration::from_millis(
        knob::<u64>("STRIMS_SIM_BIN_MS")
            .unwrap_or(strims_testbed::record::BIN_MS.unsigned_abs())
            .max(1),
    );
    let bin_nodes = knob::<u32>("STRIMS_SIM_BIN_NODES") == Some(1);
    let forecast = knob::<u32>("STRIMS_SIM_FORECAST") == Some(1);
    let request_logs = knob::<u32>("STRIMS_SIM_SPEC") == Some(1);
    let packet_log = log_knob("STRIMS_SIM_PACKET_LOG");
    let parent_checks = knob::<u32>("STRIMS_SIM_PARENT_CHECKS") == Some(1);
    let decisions = knob::<u32>("STRIMS_SIM_DECISIONS") == Some(1);
    let chunk: Option<usize> = knob("STRIMS_SIM_CHUNK");
    let munro: Option<usize> = knob("STRIMS_SIM_MUNRO");
    let stream_secs: Option<u64> = knob("STRIMS_SIM_STREAM_SECS");
    let segment: Option<usize> = knob("STRIMS_SIM_TCP_SEGMENT");
    let media = media_knobs();
    let push_mode = push_mode_knob();
    let streams = streams_knob();
    let rtc = rtc_knob();
    let organic = env("STRIMS_SIM_DISCOVERY").is_some_and(|s| s.trim() == "1");
    let exp = exp_knob();
    let margin = margin_knob();
    let hostile = hostile_knob();
    let churn = churn_knob();
    let arrivals: Option<Arrivals> = knob("STRIMS_SIM_ARRIVALS");
    let departures = depart_knob();
    let clock_skew = clock_skew_knob();
    let timer_lateness = timer_lateness_knob();
    let pacer_lateness = on_off_knob("STRIMS_SIM_PACER_LATENESS");
    let pacer_turns = on_off_knob("STRIMS_SIM_PACER_TURNS");
    let setup_draws = on_off_knob("STRIMS_SIM_LINK_SETUP_DRAWS");
    let pacer_hold = on_off_knob("STRIMS_SIM_PACER_HOLD");
    let pacer_pass = on_off_knob("STRIMS_SIM_PACER_PASS");
    let writer_cpu = on_off_knob("STRIMS_SIM_WRITER_CPU");
    let setup_cpu = on_off_knob("STRIMS_SIM_SETUP_CPU");
    let tick = tick_knob();
    let page_writes = on_off_knob("STRIMS_SIM_PAGE_WRITES");
    let page_answers = on_off_knob("STRIMS_SIM_PAGE_ANSWERS");
    let timer_log = log_knob("STRIMS_SIM_TIMER_LOG");
    let timer_probe = knob::<u32>("STRIMS_SIM_TIMER_PROBE") == Some(1);
    let link_log = log_knob("STRIMS_SIM_LINK_LOG");
    let sctp_log = log_knob("STRIMS_SIM_TRACE_SCTP");
    let seed_pin = seed_pin_knob();
    let seed_links = seed_links_knob();
    let loops = knob::<u32>("STRIMS_SIM_LOOPS") == Some(1);
    let controller = controller_knob(&exp, loops);
    // A run's tables' directory: the one named, or its seed's within it.
    let seed_dir = |dir: &std::path::Path, seed: u64| match seeds.len() {
        1 => dir.to_owned(),
        _ => dir.join(format!("seed-{seed}")),
    };
    let with_capture = |seed: u64, replay: &str| {
        let mut spec = build(seed);
        if let Some(ms) = send_buffer
            && spec.wan.is_some()
        {
            spec.send_buffer = Some(SendBuffer {
                uplink_queue: Duration::from_millis(ms),
                window: false,
            });
        }
        if window && let Some(b) = &mut spec.send_buffer {
            b.window = true;
        }
        if series || out.is_some() {
            spec.transfer_samples = true;
        }
        if out.is_some() {
            spec.wire_bins = Some(bin);
            spec.forecast_log = forecast;
            spec.request_logs = request_logs;
            spec.node_bins = bin_nodes;
            spec.parent_checks = parent_checks;
            spec.timer_log.clone_from(&timer_log);
            spec.timer_probe = timer_probe;
            spec.link_log.clone_from(&link_log);
            spec.sctp_log.clone_from(&sctp_log);
            spec.packet_log.clone_from(&packet_log);
        }
        if segment.is_some() {
            spec.tcp_segment = segment;
        }
        if let Some(secs) = stream_secs {
            for s in &mut spec.swarms {
                s.stop = s.start + Duration::from_secs(secs);
            }
            if let Some(stop) = spec.swarms.iter().map(|s| s.stop).max() {
                spec.duration = stop + Duration::from_secs(10);
            }
        }
        if let Some((encoder, sign)) = media {
            let c = chunk.unwrap_or(MEDIA_CHUNK);
            spec.swarms = std::mem::take(&mut spec.swarms)
                .into_iter()
                .map(|s| s.with_chunk_size(c).with_media(encoder, sign))
                .collect();
        } else if chunk.is_some() || munro.is_some() {
            spec.swarms = std::mem::take(&mut spec.swarms)
                .into_iter()
                .map(|s| {
                    let c = chunk.unwrap_or(s.options.chunk_size);
                    let m = munro.unwrap_or(s.options.chunk_size * s.options.chunks_per_signature);
                    s.with_chunks(c, m)
                        .unwrap_or_else(|e| fail(test, seed, &e, &[]))
                })
                .collect();
        }
        for s in &mut spec.swarms {
            if let Some(mode) = push_mode {
                s.options.push_mode = mode;
            }
            if let Some(n) = streams {
                s.options.stream_count = n;
            }
        }
        if let Err(e) = shape_uplinks(&mut spec, viewer_ups.as_deref(), &up_scale, &compete) {
            fail(test, seed, &e, &[]);
        }
        if let Some(burst) = uplink_burst {
            for site in spec.hosts.iter_mut().filter_map(|h| h.site.as_mut()) {
                let bucket = match burst {
                    UplinkBurst::Off => None,
                    UplinkBurst::Bytes(b) => Some(Bucket::of(b)),
                    UplinkBurst::Profiles => profile_bucket(site),
                };
                *site = site.with_bucket(bucket);
            }
        }
        if let Some(framing) = framing {
            for site in spec.hosts.iter_mut().filter_map(|h| h.site.as_mut()) {
                *site = site.with_framing(match framing {
                    FramingKnob::Off => strims_wan::framing::Framing::NONE,
                    FramingKnob::Ethernet => strims_wan::framing::Framing::ETHERNET,
                    FramingKnob::Profiles => site.access.framing(),
                });
            }
        }
        if uplink_burst.is_some() || framing.is_some() {
            check_buckets(&spec);
        }
        if let Some(slots) = uplink_slots {
            for site in spec.hosts.iter_mut().filter_map(|h| h.site.as_mut()) {
                *site = site.with_slots(match slots {
                    SlotsKnob::Off => None,
                    SlotsKnob::Profiles => site.access.slots(),
                    SlotsKnob::Fixed(s) => Some(s),
                });
            }
        }
        if let Some(which) = known_uplink.as_deref()
            && let Err(e) = tell_uplinks(&mut spec, which)
        {
            fail(
                test,
                seed,
                &format!("STRIMS_SIM_KNOWN_UPLINK={which}: {e}"),
                &[],
            );
        }
        if seed_links {
            spec.link_seed_to_viewers();
        }
        if spec.parent_checks && capture.is_some() {
            fail(
                test,
                seed,
                "STRIMS_SIM_PARENT_CHECKS takes the tap STRIMS_SIM_CAPTURE would",
                &[],
            );
        }
        if decisions && out.is_some() && capture.is_some() {
            fail(
                test,
                seed,
                "STRIMS_SIM_DECISIONS takes the tap STRIMS_SIM_CAPTURE would",
                &[],
            );
        }
        if loops {
            if capture.is_some() {
                fail(
                    test,
                    seed,
                    "STRIMS_SIM_LOOPS takes the tap STRIMS_SIM_CAPTURE would",
                    &[],
                );
            }
            spec.loops = true;
        }
        if let Some(stacks) = &rtc {
            spec.over_webrtc(stacks);
        }
        if organic {
            spec.organic();
        }
        spec.exp.extend(exp.iter().copied());
        if margin.is_some() {
            spec.margin = margin;
        }
        if let Some(c) = controller {
            spec.controller = c;
        }
        match &hostile {
            Some(Hostile::Shares(kinds)) => spec.hostile(kinds),
            Some(Hostile::Mix) => spec.mix = true,
            None => {}
        }
        if let Some((per_min, away)) = churn {
            spec.churn(per_min, away);
        }
        if let Some(a) = arrivals {
            spec.arrivals = a;
        }
        if departures.is_some() {
            spec.departures = departures;
        }
        if let Some(skew) = clock_skew {
            spec.clock_skew = skew;
        }
        if let Some(late) = timer_lateness {
            spec.timer_lateness = late;
        }
        if let Some(late) = pacer_lateness {
            spec.pacer_lateness = late;
        }
        if let Some(turns) = pacer_turns {
            spec.pacer_turns = turns;
        }
        if let Some(hold) = pacer_hold {
            spec.pacer_hold_start = hold;
        }
        if let Some(pass) = pacer_pass {
            spec.pacer_pass_start = pass;
        }
        if let Some(cpu) = writer_cpu {
            spec.writer_by_cpu = cpu;
        }
        if let Some(cpu) = setup_cpu {
            spec.setup_by_cpu = cpu;
        }
        if let Some(tick) = tick {
            spec.tick = tick;
        }
        if let Some(page) = page_writes {
            spec.page_writes = page;
        }
        if let Some(answers) = page_answers {
            spec.page_answers = answers;
        }
        if let Some(draws) = setup_draws {
            spec.link_setup_draws = draws;
        }
        if let Some(pin) = &seed_pin {
            if let Err(e) = pin.check(&spec) {
                fail(test, seed, &format!("STRIMS_SIM_SEED_PIN={pin}: {e}"), &[]);
            }
            crate::seed_pin::apply(&mut spec, pin.clone());
        }
        if let Some(dir) = &capture {
            let run = format!("seed-{seed}{replay}");
            spec.capture = Some(std::path::Path::new(dir).join(test).join(run));
        }
        // Into the tables' directory, which the replay doesn't write.
        if decisions
            && replay.is_empty()
            && let Some(dir) = &out
        {
            spec.decisions = Some(seed_dir(dir, seed));
        }
        if let Some(dir) = &meter_capture {
            if known_uplink.as_deref().is_some_and(|k| !k.is_empty()) {
                fail(
                    test,
                    seed,
                    "STRIMS_SIM_METER_CAPTURE records no run with STRIMS_SIM_KNOWN_UPLINK",
                    &[],
                );
            }
            let run = format!("seed-{seed}{replay}");
            spec.meter_capture = Some(std::path::Path::new(dir).join(test).join(run));
        }
        spec
    };
    let first = |seed: u64| with_capture(seed, "");
    let replay = |seed: u64| with_capture(seed, "-replay");
    let (first, replay) = (&first, &replay);
    let (outcomes, again) = thread::scope(|s| {
        let start = |seed: u64, name: String, again: bool| match thread::Builder::new()
            .name(name)
            .spawn_scoped(s, move || {
                let spec = if again { replay(seed) } else { first(seed) };
                run(spec, seed)
            }) {
            Ok(handle) => Run::Started(handle),
            Err(_) => Run::Unstarted(seed),
        };
        let runs: Vec<Run<'_>> = seeds
            .iter()
            .map(|&seed| start(seed, format!("{test} seed {seed}"), false))
            .collect();
        let again = seeds
            .first()
            .filter(|_| !job)
            .map(|&seed| start(seed, format!("{test} replay"), true));
        let outcomes: Vec<Outcome> = runs.into_iter().map(|r| r.join(first)).collect();
        (outcomes, again.map(|r| r.join(replay)))
    });

    let mut reports = Vec::new();
    let mut verdicts = Vec::new();
    for (&seed, outcome) in seeds.iter().zip(outcomes) {
        let r = report_of(test, seed, outcome);
        eprintln!("{}", r.summary());
        let verdict = check(&r);
        if rows || job {
            println!(
                "ROW {}",
                r.row(test, verdict.as_ref().err().map(String::as_str))
            );
        }
        if let Some(dir) = &out {
            let dir = seed_dir(dir, seed);
            if let Err(e) = r.write_tables(&dir, bin, bin_nodes) {
                fail(
                    test,
                    seed,
                    &format!("STRIMS_SIM_OUT: writing {}: {e}", dir.display()),
                    &[],
                );
            }
        }
        reports.push(r);
        verdicts.push(verdict);
    }
    let again = reports
        .first()
        .zip(again)
        .map(|(first, again)| report_of(test, first.seed, again));
    if let Some(dir) = &meter_capture {
        let dir = std::path::Path::new(dir).join(test);
        let judge = |run: String, failure: Option<&str>, seed: u64| {
            if let Err(e) = crate::meter_capture::judge(&dir.join(run), failure) {
                fail(test, seed, &e, &[]);
            }
        };
        for (i, (r, verdict)) in reports.iter().zip(&verdicts).enumerate() {
            // A run whose replay differs from it failed too.
            let again = again.as_ref().filter(|_| i == 0);
            let differs = again
                .filter(|a| a.trace_hash != r.trace_hash)
                .map(|_| "not deterministic");
            let failure = verdict.as_ref().err().map(String::as_str).or(differs);
            judge(format!("seed-{}", r.seed), failure, r.seed);
            if again.is_some() {
                judge(format!("seed-{}-replay", r.seed), failure, r.seed);
            }
        }
    }
    for (r, verdict) in reports.iter().zip(verdicts) {
        if let Err(e) = verdict {
            if job {
                eprintln!(
                    "{test} failed with seed {}: {e}\n{}",
                    r.seed,
                    self::replay(test, r.seed)
                );
            } else {
                fail(test, r.seed, &e, &r.trace);
            }
        }
    }
    if let (Some(first), Some(again)) = (reports.first(), again) {
        if again.trace_hash != first.trace_hash {
            let at = first
                .trace
                .iter()
                .zip(&again.trace)
                .position(|(a, b)| a != b)
                .unwrap_or(first.trace.len().min(again.trace.len()));
            let msg = format!(
                "not deterministic: trace hashes {} and {} differ at line {at}: {:?} vs {:?}",
                first.trace_hash,
                again.trace_hash,
                first.trace.get(at),
                again.trace.get(at)
            );
            fail(test, first.seed, &msg, &[]);
        }
        eprintln!(
            "{test}: seed {} replayed: same trace hash {} ({} lines)",
            first.seed,
            first.trace_hash,
            first.trace.len()
        );
    }
    reports
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    #[allow(clippy::indexing_slicing)]
    fn known_uplink_tells_the_hosts_it_names_the_truth_or_an_ideal() {
        let site = Site::new(strims_wan::City::Chicago, strims_wan::Access::Cable);
        let told = |which: &str| {
            let mut s = Scenario::new("told");
            for name in ["seed", "viewer"] {
                let h = s.host(name, None);
                s.hosts[h].site = Some(site);
            }
            s.host("offline", None);
            s.swarm(crate::spec::SwarmSpec::live(
                0,
                vec![1],
                100_000,
                Duration::from_secs(1),
                Duration::from_secs(9),
            ));
            tell_uplinks(&mut s, which).map(|()| {
                s.hosts
                    .iter()
                    .map(|h| {
                        let once = h.upload_capacity.is_some();
                        (h.upload_capacity_live, h.upload_ideal, once)
                    })
                    .collect::<Vec<_>>()
            })
        };
        let (no, live, once) = (
            (false, None, false),
            (true, None, false),
            (false, None, true),
        );
        assert_eq!(told("1").unwrap(), [live, live, no]);
        assert_eq!(told("seed").unwrap(), [live, no, no]);
        assert_eq!(told("viewers").unwrap(), [no, live, no]);
        assert_eq!(told("1-static").unwrap(), [once, once, no]);
        for (which, ideal) in [("full", UploadIdeal::Full), ("half", UploadIdeal::Half)] {
            let x = (true, Some(ideal), false);
            assert_eq!(told(which).unwrap(), [x, x, no]);
            assert!(told(&format!("{which}-static")).is_err());
        }
        assert_eq!(told("off").unwrap(), [no, no, no]);
        assert_eq!(told("0").unwrap(), [no, no, no]);
    }

    /// A log knob's value reads as [`HostSet::parse`] reads it, and a
    /// refusal names the knob and its value once.
    #[test]
    fn a_log_knob_reads_a_host_set_and_names_itself_refusing() {
        let k = "STRIMS_SIM_PACKET_LOG";
        let only = |hs: &[HostIx]| Ok(Some(HostSet::Only(hs.iter().copied().collect())));
        assert_eq!(log_of(k, "all"), Ok(Some(HostSet::All)));
        assert_eq!(log_of(k, "1"), Ok(Some(HostSet::All)));
        assert_eq!(log_of(k, "seed"), Ok(Some(HostSet::Seeds)));
        assert_eq!(log_of(k, "viewers"), Ok(Some(HostSet::Viewers)));
        assert_eq!(log_of(k, "hosts:3,0"), only(&[0, 3]));
        for off in ["off", ""] {
            assert_eq!(log_of(k, off), Ok(None), "{off:?}");
        }
        for (bad, e) in [
            ("0", "off, or hosts:0 for host 0"),
            ("0,3", "write hosts:0,3"),
            ("2", "write hosts:2"),
            (
                "seeds",
                "all, seed, viewers, off, or hosts: and host indices",
            ),
            ("hosts:0,x", "\"x\" is no host index"),
        ] {
            assert_eq!(log_of(k, bad), Err(format!("{k}={bad}: {e}")));
        }
    }

    /// A step that divides a ms is taken, any other refused, as a wire
    /// bin's edge would fall inside one of its steps.
    #[test]
    fn tick_knob_takes_a_step_that_divides_a_ms() {
        for us in [100, 250, 500, 1000] {
            assert_eq!(tick_of_us(us), Ok(Duration::from_micros(us)), "{us}");
        }
        for us in [0, 300, 1500, 2000] {
            let e = tick_of_us(us).unwrap_err();
            assert!(e.contains("doesn't divide 1 ms"), "{us}: {e}");
        }
    }

    #[test]
    fn margin_knob_takes_a_positive_factor() {
        assert_eq!(parse_margin("0.6"), Ok(Some(0.6)));
        assert_eq!(parse_margin(" 1.3 "), Ok(Some(1.3)));
        assert_eq!(parse_margin("off"), Ok(None));
        assert_eq!(parse_margin(""), Ok(None));
        for bad in ["0", "-1", "inf", "NaN", "x"] {
            assert!(parse_margin(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn push_mode_knob_takes_the_three_modes() {
        assert_eq!(parse_push_mode("pull"), Ok(PushMode::Off));
        assert_eq!(parse_push_mode(" eager-have "), Ok(PushMode::EagerHave));
        assert_eq!(parse_push_mode("hybrid"), Ok(PushMode::Hybrid));
        for bad in ["off", "Hybrid", "eager", "push", "default"] {
            assert!(parse_push_mode(bad).is_err(), "{bad}");
        }
    }

    /// The knob takes every name in ppspp's controller registry, and `off`
    /// or blank for none, and refuses any other, naming the registered
    /// ones.
    #[test]
    fn controller_knob_takes_the_registrys_names() {
        assert_eq!(
            parse_controller(" legacy "),
            Ok(Some(SwarmControllerKind::LEGACY))
        );
        assert_eq!(parse_controller("off"), Ok(None));
        assert_eq!(parse_controller(" "), Ok(None));
        for name in strims_ppspp::swarm_controller::registry::names() {
            assert_eq!(
                parse_controller(name).map(|k| k.map(|k| k.name())),
                Ok(Some(name))
            );
        }
        for bad in ["bogus", "Off", "Legacy", "default"] {
            let e = parse_controller(bad).unwrap_err();
            assert!(e.contains("legacy"), "{bad}: {e}");
        }
    }

    /// Under another controller than the legacy one, the knobs that read
    /// its logs and stats are refused, each by name: the loop analysis and
    /// the pool's flags; the legacy one takes them.
    #[test]
    fn another_controller_refuses_the_knobs_of_the_legacy_ones_stats() {
        let other = SwarmControllerKind::unregistered("other");
        let legacy = SwarmControllerKind::LEGACY;
        assert_eq!(controller_takes(legacy, &["pool-evict"], true), Ok(()));
        assert_eq!(
            controller_takes(other, &["push-read", "cap8"], false),
            Ok(())
        );
        let e = controller_takes(other, &[], true).unwrap_err();
        assert!(e.contains("STRIMS_SIM_LOOPS") && e.contains("other"), "{e}");
        let e = controller_takes(other, &["push-read", "pool-busy"], false).unwrap_err();
        assert!(e.contains("pool-busy") && e.contains("other"), "{e}");
    }

    #[test]
    fn hostile_knob_takes_kinds_shares_and_the_mix() {
        assert_eq!(parse_hostile("off"), Ok(None));
        assert_eq!(parse_hostile(" "), Ok(None));
        assert_eq!(parse_hostile("mix"), Ok(Some(Hostile::Mix)));
        assert_eq!(
            parse_hostile("liar:0.2"),
            Ok(Some(Hostile::Shares(vec![("liar", 0.2)])))
        );
        assert_eq!(
            parse_hostile("free-rider:0.1, liar : 0.05,hog:0"),
            Ok(Some(Hostile::Shares(vec![
                ("free-rider", 0.1),
                ("liar", 0.05),
                ("hog", 0.0)
            ])))
        );
        for bad in [
            "liar",
            "liar:",
            "liar:x",
            "liar:1.5",
            "liar:-0.1",
            "liar:NaN",
            "honest:0.1",
            "liar:0.1,liar:0.1",
            "liar:0.1,",
            "mix,liar:0.1",
        ] {
            assert!(parse_hostile(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn uplink_knobs_take_rates_and_host_schedules() {
        assert_eq!(parse_up_mbit(" off "), Ok(None));
        assert_eq!(
            parse_up_mbit("3, 0.5,20"),
            Ok(Some(vec![375_000, 62_500, 2_500_000]))
        );
        for bad in ["0", "-1", "3,", "x"] {
            assert!(parse_up_mbit(bad).is_err(), "{bad}");
        }
        let secs = Duration::from_secs;
        assert_eq!(parse_host_schedules(""), Ok(Vec::new()));
        assert_eq!(
            parse_host_schedules("viewers@20:0.5 40:1;hosts:2@30:0"),
            Ok(vec![
                (HostSet::Viewers, vec![(secs(20), 0.5), (secs(40), 1.0)]),
                (HostSet::Only([2].into()), vec![(secs(30), 0.0)]),
            ])
        );
        for bad in [
            "20:0.5",
            "viewers@",
            "off@20:1",
            "viewers@20",
            "viewers@-1:1",
            "viewers@1:x",
        ] {
            assert!(parse_host_schedules(bad).is_err(), "{bad}");
        }
    }

    /// A setting that would change nothing, or not what it says, is
    /// refused, naming its knob.
    #[test]
    #[allow(clippy::indexing_slicing)]
    fn uplink_knobs_refuse_what_they_cannot_do() {
        let secs = Duration::from_secs;
        let site = Site::new(strims_wan::City::Chicago, strims_wan::Access::Cable);
        let scenario = || {
            let mut s = Scenario::new("uplinks");
            let hosts: Vec<HostIx> = (0..3).map(|i| s.host_at(&format!("h{i}"), site)).collect();
            s.swarm(crate::spec::SwarmSpec::live(
                hosts[0],
                hosts[1..].to_vec(),
                256 * 1024,
                secs(5),
                secs(65),
            ));
            s.duration = secs(75);
            s
        };
        let refused = |s: &mut Scenario,
                       ups: Option<&[u64]>,
                       steps: &str,
                       compete: &str,
                       knob: &str,
                       why: &str| {
            let steps = parse_host_schedules(steps).unwrap();
            let compete = parse_host_schedules(compete).unwrap();
            let e = shape_uplinks(s, ups, &steps, &compete).unwrap_err();
            assert!(e.starts_with(knob) && e.contains(why), "{e}");
        };
        let (up, scale, compete) = (
            "STRIMS_SIM_VIEWER_UP_MBIT",
            "STRIMS_SIM_UP_SCALE",
            "STRIMS_SIM_COMPETE",
        );

        // Not on the WAN: hosts without sites, or no WAN model.
        let mut lan = Scenario::new("lan");
        lan.hosts("h", 2, None);
        lan.duration = secs(75);
        refused(&mut lan, None, "", "all@5:5", compete, "WAN site");
        refused(&mut lan, None, "all@5:0.5", "", scale, "WAN site");
        let mut s = scenario();
        s.wan = None;
        refused(&mut s, None, "", "all@5:5", compete, "WAN site");

        // An uplink that runs by a schedule, not its site's rate.
        let mut s = scenario();
        let cap = strims_wan::capacity::Capacity::mahimahi(
            "1
", 1514, 1.0,
        )
        .unwrap();
        s.hosts[1].up_capacity = Some(std::sync::Arc::new(cap));
        refused(&mut s, Some(&[125_000]), "", "", up, "capacity");
        let mut s = scenario();
        s.hosts[1].up_steps = vec![(secs(10), 125_000)];
        refused(&mut s, Some(&[125_000]), "", "", up, "steps");

        // A bucket's peak at or under a raised rate.
        let peaked = site.with_bucket(Some(Bucket {
            bytes: 3028,
            peak: Some(site.profile.up * 2),
        }));
        let mut s = scenario();
        s.hosts[1].site = Some(peaked);
        refused(&mut s, Some(&[peaked.profile.up * 2]), "", "", up, "peak");
        refused(&mut s, None, "hosts:1@5:2", "", scale, "peak");
        let ups = [peaked.profile.up * 3 / 2];
        assert_eq!(shape_uplinks(&mut s, Some(&ups), &[], &[]), Ok(()));

        // Steps and uploads the run never reaches (it ends 70 s after the
        // stream's start), and ones that are nothing.
        let mut s = scenario();
        refused(
            &mut s,
            None,
            "viewers@70:1",
            "",
            scale,
            "past the run's end",
        );
        refused(
            &mut s,
            None,
            "viewers@1e19:1",
            "",
            scale,
            "past the run's end",
        );
        refused(
            &mut s,
            None,
            "",
            "viewers@70:5",
            compete,
            "past the run's end",
        );
        refused(&mut s, None, "", "viewers@5:0", compete, "no length");
        refused(&mut s, None, "", "viewers@5:1e20", compete, "Duration");
        refused(&mut s, None, "viewers@5:1e-9", "", scale, "no whole byte");
        assert!(parse_host_schedules("viewers@1e20:1").is_err());
        assert!(parse_up_mbit("1e-9").is_err());

        // Sets that name nobody.
        let mut s = Scenario::new("seed only");
        let seed = s.host_at("seed", site);
        s.swarm(crate::spec::SwarmSpec::live(
            seed,
            Vec::new(),
            256 * 1024,
            secs(5),
            secs(65),
        ));
        s.duration = secs(75);
        refused(&mut s, Some(&[125_000]), "", "", up, "no host");
        refused(&mut s, None, "viewers@5:1", "", scale, "no host");
        refused(&mut s, None, "", "viewers@5:5", compete, "no host");

        // An upload past the end is one to the end.
        let mut s = scenario();
        let long = parse_host_schedules("viewers@69:1e9").unwrap();
        shape_uplinks(&mut s, None, &[], &long).unwrap();
        assert!(
            s.hosts
                .iter()
                .skip(1)
                .all(|h| h.competing[0].stop == s.duration)
        );
    }

    /// The uplinks go round the hosts that seed nothing, and steps and
    /// uploads fall at their seconds of the first swarm's stream.
    #[test]
    #[allow(clippy::indexing_slicing)]
    fn uplink_knobs_shape_the_named_hosts() {
        let mut s = Scenario::new("uplinks");
        let site = Site::new(strims_wan::City::Chicago, strims_wan::Access::Cable);
        let hosts: Vec<HostIx> = (0..4).map(|i| s.host_at(&format!("h{i}"), site)).collect();
        let secs = Duration::from_secs;
        s.swarm(crate::spec::SwarmSpec::live(
            hosts[0],
            hosts[1..].to_vec(),
            256 * 1024,
            secs(5),
            secs(65),
        ));
        s.duration = secs(75);
        let steps = vec![(HostSet::Only([2].into()), vec![(secs(10), 0.5)])];
        let compete = vec![(HostSet::Only([3].into()), vec![(secs(20), 30.0)])];
        shape_uplinks(&mut s, Some(&[1_000_000, 4_000_000]), &steps, &compete).unwrap();
        let ups: Vec<u64> = s.hosts.iter().map(|h| h.site.unwrap().profile.up).collect();
        assert_eq!(ups, [2_500_000, 1_000_000, 4_000_000, 1_000_000]);
        // `host_at`'s rate limit keeps its nine tenths.
        assert_eq!(s.hosts[1].uplink, Some(900_000));
        assert_eq!(s.hosts[0].uplink, Some(2_250_000));
        assert_eq!(s.hosts[2].up_steps, [(secs(15), 2_000_000)]);
        assert_eq!(
            s.hosts[3].competing,
            [crate::spec::Competing {
                start: secs(25),
                stop: secs(55),
                rtt: COMPETE_RTT,
            }]
        );
        assert!(shape_uplinks(&mut s, None, &steps, &[]).is_err());
        let past = vec![(HostSet::Only([4].into()), vec![(secs(1), 1.0)])];
        assert!(shape_uplinks(&mut s, None, &past, &[]).is_err());
    }

    #[test]
    fn uplink_burst_knob_takes_off_profiles_and_a_frame_or_more() {
        assert_eq!(parse_uplink_burst(" "), Ok(None));
        assert_eq!(parse_uplink_burst("off"), Ok(Some(UplinkBurst::Off)));
        assert_eq!(
            parse_uplink_burst("profiles"),
            Ok(Some(UplinkBurst::Profiles))
        );
        assert_eq!(
            parse_uplink_burst(" 3028 "),
            Ok(Some(UplinkBurst::Bytes(3028)))
        );
        assert_eq!(
            parse_uplink_burst("1514"),
            Ok(Some(UplinkBurst::Bytes(MIN_BURST)))
        );
        for bad in ["0", "1513", "-3028", "3k", "on", "profile"] {
            assert!(parse_uplink_burst(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_bucket_holds_its_links_largest_frame() {
        use strims_wan::framing::Framing;
        let site = |bytes: u64, f: Framing| {
            Site::new(strims_wan::City::Chicago, strims_wan::Access::Dsl)
                .with_bucket(Some(Bucket::of(bytes)))
                .with_framing(f)
        };
        assert_eq!(small_bucket(&site(MIN_BURST, Framing::ETHERNET)), None);
        assert!(small_bucket(&site(1517, Framing::DOCSIS)).is_some());
        assert_eq!(small_bucket(&site(1518, Framing::DOCSIS)), None);
        assert!(small_bucket(&site(MIN_BURST, Framing::ADSL_PPPOE)).is_some());
        assert_eq!(small_bucket(&site(1749, Framing::ADSL_PPPOE)), None);
        // A host that sends in a capacity schedule's opportunities has no
        // use for its bucket.
        let mut spec = Scenario::new("buckets");
        let h = spec.host_at("a", site(MIN_BURST, Framing::ADSL_PPPOE));
        let cap = strims_wan::capacity::Capacity::mahimahi("1\n", 1514, 1.0).unwrap();
        if let Some(host) = spec.hosts.get_mut(h) {
            host.up_capacity = Some(std::sync::Arc::new(cap));
        }
        check_buckets(&spec);
        // The profiles' cable bucket holds a DOCSIS frame at any rate.
        let cable = Site::new(strims_wan::City::Chicago, strims_wan::Access::Cable).with_up(6_250);
        assert_eq!(profile_bucket(&cable).map(|b| b.bytes), Some(1518));
        let fast = cable.with_up(1_250_000);
        assert_eq!(profile_bucket(&fast).map(|b| b.bytes), Some(156_250));
    }

    #[test]
    #[should_panic(expected = "less than its link's largest frame")]
    fn a_bucket_under_a_frame_fails_the_run() {
        let mut spec = Scenario::new("buckets");
        spec.host_at(
            "a",
            Site::new(strims_wan::City::Chicago, strims_wan::Access::Dsl)
                .with_bucket(Some(Bucket::of(MIN_BURST)))
                .with_framing(strims_wan::framing::Framing::DOCSIS),
        );
        check_buckets(&spec);
    }

    #[test]
    fn uplink_slots_knob_takes_off_profiles_and_a_range() {
        use strims_base::time::Duration;
        assert_eq!(parse_uplink_slots(""), Ok(None));
        assert_eq!(parse_uplink_slots("off"), Ok(Some(SlotsKnob::Off)));
        assert_eq!(
            parse_uplink_slots("profiles"),
            Ok(Some(SlotsKnob::Profiles))
        );
        assert_eq!(
            parse_uplink_slots("2-8"),
            Ok(Some(SlotsKnob::Fixed(strims_wan::slots::Slots {
                min: Duration::from_millis(2),
                max: Duration::from_millis(8),
            })))
        );
        for bad in ["8-2", "2", "a-b", "-1-2"] {
            assert!(parse_uplink_slots(bad).is_err(), "{bad}");
        }
    }
}
