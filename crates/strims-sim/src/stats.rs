// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The runner, link and network parts of `NodeMetrics`, folded over a run.
//!
//! The controller samples every node every `Scenario::stats_every`.
//!
//! - **Gauges** (data queue lengths, request deadlines, LEDBAT's window,
//!   flight size and CTO, the bytes vnic holds for a link, vpn's queued
//!   copies) keep their extremes over the samples ([`Peaks`]).
//! - **Request windows** (LEDBAT's window, flight, queuing delay and CTO,
//!   and the requests out, of every open channel) go into histograms per
//!   scenario swarm, over the samples while it streams ([`WindowSamples`]).
//! - **Counters** (data bytes and rejected input per channel, queue
//!   refusals per peer, push/pull counters and duplicates per swarm) are
//!   cumulative per channel, peer or swarm scheduler, and restart at zero
//!   when the runner recreates one (a peer relinks, a swarm loses its last
//!   channel, the host restarts). Each source is tracked on its own and
//!   folded into the host's totals when any of its counters goes down or
//!   the host crashes, whose node's last snapshot, as the crash drops it,
//!   is a sample too. What a source counted after its last sample is
//!   lost when it ends otherwise, so totals are lower bounds, short by at
//!   most one sample interval per source.
//!
//! Nothing here reads the wall clock or iterates a hash map: everything
//! is a function of the samples, which are a function of the seed.
//!
//! The measures derived from these (seed data share, duplicates, push hit
//! rate) are described in [`crate::report`].

use std::collections::BTreeMap;
use std::time::Duration;

use strims_base::stats::{ValueHistogram, WAIT_BUCKETS, WaitHistogram};
use strims_base::time::Time;
use strims_node::{HostId, NodeMetrics, SwarmKey};
use strims_ppspp::ChannelSchedulerStats;
pub use strims_testbed::record::{Gated, MeterSample, SeedSample};
pub use strims_testbed::transfer::{PeerTransfer, TransferSample};

use crate::spec::HostIx;

/// Extremes of the gauges over every sample of a host (all incarnations).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Peaks {
    /// The longest data queue toward one peer, per priority: pushes, then
    /// requests (ppspp `PeerStats::queued_data`); `None` without the legacy
    /// controller's queue stats in any sample.
    pub queued_data: Option<[usize; 2]>,
    /// The most request deadlines one channel tracked
    /// (`ChannelSchedulerStats::pending_requests`: requests sent within
    /// the last CTO, answered or not).
    pub pending_requests: usize,
    /// LEDBAT's smallest and largest window on any channel, in bytes.
    pub cwnd_min: Option<i64>,
    pub cwnd_max: i64,
    /// The largest flight size on any channel, in bytes.
    pub flight_max: i64,
    /// The longest congestion timeout (the request timeout) and mean RTT
    /// on any channel, in milliseconds.
    pub cto_max_ms: i64,
    pub rtt_max_ms: i64,
    /// The most bytes vnic held for one link's transport
    /// (`LinkInfo::transmit_pending`).
    pub link_pending: usize,
    /// Link samples whose transport took no more bytes
    /// (`LinkInfo::write_blocked`).
    pub write_blocked: u64,
    /// The most message copies queued on one network's links
    /// (`NetworkInfo::queued`).
    pub vpn_queued: usize,
}

impl Peaks {
    /// Keeps the extremes of both (sums the blocked samples).
    pub fn merge(&mut self, o: &Peaks) {
        if let Some(o) = o.queued_data {
            let q = self.queued_data.get_or_insert_default();
            for (a, b) in q.iter_mut().zip(o) {
                *a = (*a).max(b);
            }
        }
        self.pending_requests = self.pending_requests.max(o.pending_requests);
        self.cwnd_min = match (self.cwnd_min, o.cwnd_min) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self.cwnd_max = self.cwnd_max.max(o.cwnd_max);
        self.flight_max = self.flight_max.max(o.flight_max);
        self.cto_max_ms = self.cto_max_ms.max(o.cto_max_ms);
        self.rtt_max_ms = self.rtt_max_ms.max(o.rtt_max_ms);
        self.link_pending = self.link_pending.max(o.link_pending);
        self.write_blocked += o.write_blocked;
        self.vpn_queued = self.vpn_queued.max(o.vpn_queued);
    }
}

/// One host's open channels' request windows at its stats samples, the
/// channels whose peer's handshake came (`ChannelSchedulerStats`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowSamples {
    /// LEDBAT's window and flight, in bytes.
    pub cwnd: ValueHistogram,
    pub flight: ValueHistogram,
    /// Requests out (`ChannelSchedulerStats::requests_out`).
    pub requests_out: ValueHistogram,
    /// LEDBAT's queuing delay (channels that had a delay sample) and the
    /// request timeout, in microseconds.
    pub queuing_delay: ValueHistogram,
    pub cto: ValueHistogram,
}

impl WindowSamples {
    /// Counts one channel's sample.
    pub fn add(&mut self, s: &ChannelSchedulerStats) {
        if !s.handshake_received {
            return;
        }
        let us = |d: strims_base::time::Duration| d.as_micros().max(0) as u64;
        self.cwnd.add(s.cwnd.max(0) as u64);
        self.flight.add(s.flight_size.max(0) as u64);
        self.requests_out.add(s.requests_out as u64);
        if let Some(d) = s.queuing_delay {
            self.queuing_delay.add(us(d));
        }
        self.cto.add(us(s.cto));
    }

    /// Adds `o`'s samples.
    pub fn merge(&mut self, o: &WindowSamples) {
        self.cwnd.merge(&o.cwnd);
        self.flight.merge(&o.flight);
        self.requests_out.merge(&o.requests_out);
        self.queuing_delay.merge(&o.queuing_delay);
        self.cto.merge(&o.cto);
    }
}

/// One host's counters for one swarm (the scenario's swarm index).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SwarmCounters {
    /// Data bytes sent to and received from peers on the swarm's channels
    /// (`ChannelInfo::metrics`).
    pub data_sent: u64,
    pub data_received: u64,
    /// Inbound data or chunks that failed verification
    /// (`ChannelMetrics::invalid_data` + `invalid_chunk`).
    pub invalid: u64,
    /// Inbound messages ppspp ignored as invalid
    /// (`ChannelMetrics::rejected`), which honest peers never send.
    pub rejected: u64,
    /// REQUEST and HAVE messages sent.
    pub requests: u64,
    pub haves: u64,
    /// Chunks received that the node already had
    /// (`SwarmSchedulerStats::wasted_chunks`).
    pub wasted_chunks: u64,
    /// `PushStats` counters: chunks expected from a parent, and pushes
    /// that arrived in time (`hits`), didn't (`misses`, released to pull),
    /// arrived after their release (`late`), or came from a peer that
    /// isn't the parent (`unsolicited`).
    pub expected: u64,
    pub hits: u64,
    pub misses: u64,
    pub late: u64,
    pub unsolicited: u64,
    /// Parents replaced (`switched`), cancelled for misses (`pruned`) or
    /// lost because the parent closed the subscription (`shed`).
    pub switched: u64,
    pub pruned: u64,
    pub shed: u64,
    /// Subscriptions this node accepted as a parent, and closed because
    /// its uplink saturated.
    pub accepted: u64,
    pub sheds_sent: u64,
    /// STREAM_REQUESTs this node rejected as a parent
    /// (`PushStats::rejected`).
    pub requests_rejected: u64,
    /// Pushes dropped as stale, and not sent because the child had the
    /// chunk.
    pub stale_drops: u64,
    pub suppressed: u64,
    /// Chunks sent to peers (pushes and request answers), the pushes among
    /// them, and the chunks sent to anyone at least once
    /// (`SwarmSchedulerStats::chunks_sent`, `pushed_chunks`,
    /// `distinct_chunks_sent`).
    pub chunks_sent: u64,
    pub pushed_chunks: u64,
    pub distinct_chunks_sent: u64,
    /// Requests that timed out unanswered
    /// (`SwarmSchedulerStats::requests_timed_out`).
    pub timeouts: u64,
    /// Requests queued to answer, those a full queue refused, and answers
    /// dropped at write time (`SwarmSchedulerStats::answers_queued`,
    /// `answers_refused`, `answers_dropped`).
    pub answers_queued: u64,
    pub answers_refused: u64,
    pub answers_dropped: u64,
}

impl SwarmCounters {
    /// Adds `o` to `self`.
    pub fn add(&mut self, o: &SwarmCounters) {
        let mut a = self.to_array();
        for (x, y) in a.iter_mut().zip(o.to_array()) {
            *x += y;
        }
        *self = SwarmCounters::from_array(a);
    }

    /// Pushes that arrived in time over pushes expected and resolved.
    pub fn hit_rate(&self) -> Option<f64> {
        let n = self.hits + self.misses;
        (n > 0).then(|| self.hits as f64 / n as f64)
    }

    fn to_array(self) -> [u64; SWARM_COUNTERS] {
        [
            self.data_sent,
            self.data_received,
            self.invalid,
            self.rejected,
            self.requests,
            self.haves,
            self.wasted_chunks,
            self.expected,
            self.hits,
            self.misses,
            self.late,
            self.unsolicited,
            self.switched,
            self.pruned,
            self.shed,
            self.accepted,
            self.sheds_sent,
            self.requests_rejected,
            self.stale_drops,
            self.suppressed,
            self.chunks_sent,
            self.pushed_chunks,
            self.distinct_chunks_sent,
            self.timeouts,
            self.answers_queued,
            self.answers_refused,
            self.answers_dropped,
        ]
    }

    fn from_array(a: [u64; SWARM_COUNTERS]) -> SwarmCounters {
        let [
            data_sent,
            data_received,
            invalid,
            rejected,
            requests,
            haves,
            wasted_chunks,
            expected,
            hits,
            misses,
            late,
            unsolicited,
            switched,
            pruned,
            shed,
            accepted,
            sheds_sent,
            requests_rejected,
            stale_drops,
            suppressed,
            chunks_sent,
            pushed_chunks,
            distinct_chunks_sent,
            timeouts,
            answers_queued,
            answers_refused,
            answers_dropped,
        ] = a;
        SwarmCounters {
            data_sent,
            data_received,
            invalid,
            rejected,
            requests,
            haves,
            wasted_chunks,
            expected,
            hits,
            misses,
            late,
            unsolicited,
            switched,
            pruned,
            shed,
            accepted,
            sheds_sent,
            requests_rejected,
            stale_drops,
            suppressed,
            chunks_sent,
            pushed_chunks,
            distinct_chunks_sent,
            timeouts,
            answers_queued,
            answers_refused,
            answers_dropped,
        }
    }
}

/// What the runner, link and network stats showed for one host over the
/// run (all incarnations).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunnerReport {
    pub peaks: Peaks,
    /// Per scenario swarm.
    pub swarms: Vec<SwarmCounters>,
    /// Requests and pushes refused because a peer's data queue was full
    /// (`PeerStats::dropped`); `None` without the legacy controller's queue
    /// stats of any peer.
    pub queue_drops: Option<u64>,
    /// The upload meter at each sample while a swarm took its readings
    /// (`SwarmInfo::uplink`: one its controller pushes in, with channels),
    /// every incarnation.
    pub meter: Vec<MeterSample>,
    /// Per scenario swarm, an adaptive seed's state at its last sample.
    pub seeds: BTreeMap<usize, SeedSample>,
    /// An adaptive seed's state each time it changed: (time since the
    /// start, scenario swarm, state).
    pub seed_changes: Vec<(Duration, usize, SeedSample)>,
    pub path_overhead: PathOverhead,
    /// Per scenario swarm, how long pushes and answers waited in the
    /// runner's queues (`SwarmSchedulerStats::push_wait`, `answer_wait`).
    pub waits: BTreeMap<usize, [WaitHistogram; 2]>,
    /// Per scenario swarm, its channels' request windows while it streamed.
    pub windows: BTreeMap<usize, WindowSamples>,
}

/// What a host wrote to measure its paths, and its links' time to share it
/// over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PathOverhead {
    /// Bytes of vnic's frames on the keepalive port: keepalives, probes and
    /// echoes (`HostMetrics`).
    pub control_bytes: u64,
    /// ppspp PING and PONG messages written, each 9 and 17 bytes before
    /// their channel payload's header (`ChannelMetrics::ping`, `pong`).
    pub pings: u64,
    pub pongs: u64,
    /// Established links times the time they were up, in ms, summed over
    /// samples.
    pub link_ms: u64,
}

impl PathOverhead {
    fn add(&mut self, o: &PathOverhead) {
        self.control_bytes += o.control_bytes;
        self.pings += o.pings;
        self.pongs += o.pongs;
        self.link_ms += o.link_ms;
    }
}

impl RunnerReport {
    pub fn swarm(&self, s: usize) -> SwarmCounters {
        self.swarms.get(s).copied().unwrap_or_default()
    }

    fn add(&mut self, o: &RunnerReport) {
        self.peaks.merge(&o.peaks);
        if self.swarms.len() < o.swarms.len() {
            self.swarms.resize(o.swarms.len(), SwarmCounters::default());
        }
        for (a, b) in self.swarms.iter_mut().zip(&o.swarms) {
            a.add(b);
        }
        if let Some(o) = o.queue_drops {
            *self.queue_drops.get_or_insert(0) += o;
        }
        self.meter.extend(o.meter.iter().cloned());
        self.seeds.extend(o.seeds.iter().map(|(&s, &x)| (s, x)));
        self.seed_changes.extend(o.seed_changes.iter().copied());
        self.path_overhead.add(&o.path_overhead);
        for (&s, w) in &o.waits {
            let e = self.waits.entry(s).or_default();
            for (a, b) in e.iter_mut().zip(w) {
                a.merge(b);
            }
        }
        for (&s, w) in &o.windows {
            self.windows.entry(s).or_default().merge(w);
        }
    }
}

/// Cumulative counters of one source that restart at zero when the
/// source is recreated.
#[derive(Clone, Copy, Debug)]
struct Tracked<const N: usize> {
    folded: [u64; N],
    last: [u64; N],
}

impl<const N: usize> Default for Tracked<N> {
    fn default() -> Self {
        Tracked {
            folded: [0; N],
            last: [0; N],
        }
    }
}

impl<const N: usize> Tracked<N> {
    fn observe(&mut self, now: [u64; N]) {
        if now.iter().zip(&self.last).any(|(n, l)| n < l) {
            self.fold();
        }
        self.last = now;
    }

    fn fold(&mut self) {
        for (f, l) in self.folded.iter_mut().zip(&mut self.last) {
            *f += std::mem::take(l);
        }
    }

    fn total(&self) -> [u64; N] {
        let mut t = self.folded;
        for (a, b) in t.iter_mut().zip(self.last) {
            *a += b;
        }
        t
    }
}

/// Swarm counters, in [`SwarmCounters`]' field order.
const SWARM_COUNTERS: usize = 27;

/// Wait histogram counters: pushes' buckets, then answers'.
const WAIT_COUNTERS: usize = 2 * WAIT_BUCKETS;

/// Channel counters: data sent, data received, invalid, rejected,
/// requests, haves.
const CHANNEL_COUNTERS: usize = 6;

/// One host's view across samples.
#[derive(Clone, Debug, Default)]
pub(crate) struct HostStats {
    /// Totals of finished incarnations.
    totals: RunnerReport,
    /// The current incarnation: peaks, and its sources.
    peaks: Peaks,
    /// By peer and scenario swarm.
    channels: BTreeMap<(HostId, usize), Tracked<CHANNEL_COUNTERS>>,
    /// Queue refusals by peer.
    peers: BTreeMap<HostId, Tracked<1>>,
    /// Scheduler and push counters by scenario swarm.
    swarms: BTreeMap<usize, Tracked<SWARM_COUNTERS>>,
    /// Push and answer wait histograms by scenario swarm.
    waits: BTreeMap<usize, Tracked<WAIT_COUNTERS>>,
    /// Request windows by scenario swarm.
    windows: BTreeMap<usize, WindowSamples>,
    /// The upload meter, one entry per sample (a run takes tens to
    /// hundreds).
    meter: Vec<MeterSample>,
    /// The channel payload bytes the runners of finished incarnations
    /// wrote, and the current one's so far ([`MeterSample::channel_bytes`]).
    channel_done: u64,
    channel_now: u64,
    /// The same of vnic's bytes ([`MeterSample::vnic_bytes`]).
    vnic_done: u64,
    vnic_now: u64,
    /// What the live oracle told the node ahead of the next sample.
    told: Option<u64>,
    /// Adaptive seeds by scenario swarm.
    seeds: BTreeMap<usize, SeedSample>,
    /// Their changes (see [`RunnerReport::seed_changes`]).
    seed_changes: Vec<(Duration, usize, SeedSample)>,
    /// PING and PONG messages written, by peer and scenario swarm.
    pings: BTreeMap<(HostId, usize), Tracked<2>>,
    /// vnic's control bytes.
    control: Tracked<1>,
    /// Link time so far, and the time of the last sample.
    link_ms: u64,
    last_t: Option<Duration>,
    /// Message counters by peer and scenario swarm ([`PeerMessages`]),
    /// and those of finished incarnations.
    messages: BTreeMap<(HostId, usize), Tracked<MESSAGE_COUNTERS>>,
    messages_done: BTreeMap<(HostId, usize), PeerMessages>,
    /// vnic's echo counters (`HostMetrics`), over every incarnation: a
    /// restart starts them again at zero.
    echoes: Tracked<5>,
}

/// [`PeerMessages`]' counters, in its field order.
const MESSAGE_COUNTERS: usize = 17;

/// The messages of one channel, a peer's on a scenario swarm, over a
/// host's samples (`ChannelStats::inbound`, `outbound`), as its runner
/// read and wrote them: a hostile host's own outbound counts are what its
/// runner wrote, not what its adversary sent, so read what a hostile peer
/// sent from the honest receiver's inbound counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeerMessages {
    /// What the peer sent: REQUESTs, CANCELs, STREAM_CANCELs, DATA
    /// messages and the chunks they span, HAVEs, STREAM_OPENs and
    /// STREAM_CLOSEs, and ANNOUNCEs and their bytes.
    pub requests_in: u64,
    pub cancels_in: u64,
    pub stream_cancels_in: u64,
    pub data_in: u64,
    pub chunks_in: u64,
    pub haves_in: u64,
    pub stream_opens_in: u64,
    pub stream_closes_in: u64,
    pub announces_in: u64,
    pub announce_bytes_in: u64,
    /// Messages of the peer's that the host's runner rejected as invalid
    /// (`ChannelMetrics::rejected`).
    pub rejected_in: u64,
    /// What the host sent the peer: REQUESTs, DATA, ANNOUNCEs,
    /// STREAM_REQUESTs, STREAM_OPENs and STREAM_CLOSEs.
    pub requests_out: u64,
    pub data_out: u64,
    pub announces_out: u64,
    pub stream_requests_out: u64,
    pub stream_opens_out: u64,
    pub stream_closes_out: u64,
}

impl PeerMessages {
    fn from_array(a: [u64; MESSAGE_COUNTERS]) -> PeerMessages {
        let [
            requests_in,
            cancels_in,
            stream_cancels_in,
            data_in,
            chunks_in,
            haves_in,
            stream_opens_in,
            stream_closes_in,
            announces_in,
            announce_bytes_in,
            rejected_in,
            requests_out,
            data_out,
            announces_out,
            stream_requests_out,
            stream_opens_out,
            stream_closes_out,
        ] = a;
        PeerMessages {
            requests_in,
            cancels_in,
            stream_cancels_in,
            data_in,
            chunks_in,
            haves_in,
            stream_opens_in,
            stream_closes_in,
            announces_in,
            announce_bytes_in,
            rejected_in,
            requests_out,
            data_out,
            announces_out,
            stream_requests_out,
            stream_opens_out,
            stream_closes_out,
        }
    }

    fn add(&mut self, o: &PeerMessages) {
        self.requests_in += o.requests_in;
        self.cancels_in += o.cancels_in;
        self.stream_cancels_in += o.stream_cancels_in;
        self.data_in += o.data_in;
        self.chunks_in += o.chunks_in;
        self.haves_in += o.haves_in;
        self.stream_opens_in += o.stream_opens_in;
        self.stream_closes_in += o.stream_closes_in;
        self.announces_in += o.announces_in;
        self.announce_bytes_in += o.announce_bytes_in;
        self.rejected_in += o.rejected_in;
        self.requests_out += o.requests_out;
        self.data_out += o.data_out;
        self.announces_out += o.announces_out;
        self.stream_requests_out += o.stream_requests_out;
        self.stream_opens_out += o.stream_opens_out;
        self.stream_closes_out += o.stream_closes_out;
    }
}

/// A host's answers to its peers' path probes, and what it made of
/// theirs (vnic's `HostMetrics`), over every incarnation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Echoes {
    /// Echoes it wrote, and their summed hold since the probe's read.
    pub written: u64,
    pub hold_ms: u64,
    /// Of those, the held echoes of a probe read later than the one that
    /// opened the hold (`strims_vnic::EchoGreed::hold`), and their summed
    /// hold (`HostMetrics::echo_ride_count`, `echo_ride_hold_ms`).
    pub rides: u64,
    pub ride_hold_ms: u64,
    /// Echoes it read of probes it never sent.
    pub unknown: u64,
}

/// Meter sample `k`'s near-saturated windows ([`Gated`]): those of
/// `prev`, the sample before it, and the window between them if the
/// host's link charged it at least [`crate::report::NEAR_SATURATED`] of
/// what `available` says its link could carry for it from `prev`'s ask to
/// `k`'s, its bytes there summed in.
pub(crate) fn gated(
    prev: &MeterSample,
    k: &MeterSample,
    available: impl FnOnce(Duration, Duration) -> u64,
) -> Gated {
    let mut g = prev.gated;
    let charged = k.link_bytes.saturating_sub(prev.link_bytes);
    g.window = prev.asked < k.asked
        && charged > 0
        && charged as f64 >= crate::report::NEAR_SATURATED * available(prev.asked, k.asked) as f64;
    if g.window {
        g.app += k.app_bytes.saturating_sub(prev.app_bytes);
        g.link += charged.saturating_sub(k.resent_bytes.saturating_sub(prev.resent_bytes));
        g.data += k
            .channel_bytes
            .unwrap_or(0)
            .saturating_sub(prev.channel_bytes.unwrap_or(0));
        g.vnic += k.vnic_bytes.saturating_sub(prev.vnic_bytes);
    }
    g
}

/// What one sample showed that the invariants check.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SampleGauges {
    /// The longest data queue toward one peer and the refusals on a full
    /// one, of the peers with the legacy controller's queue stats; `None`
    /// without any.
    pub queued_data: Option<usize>,
    pub pending_requests: usize,
    pub queue_drops: Option<u64>,
    pub invalid: u64,
    pub rejected: u64,
    pub vpn_bad_input: u64,
}

/// A host's answer to a stats sample's ask, as it came: when, and the
/// run's own counters of the host's uplink then, which its meter sample
/// sets beside the node's readings of that moment
/// ([`MeterSample::link_bytes`], `app_bytes`, `resent_bytes`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Answer {
    /// Time since the start.
    pub at: Duration,
    pub link_bytes: u64,
    pub app_bytes: u64,
    pub resent_bytes: u64,
}

impl Answer {
    /// Host `h`'s answer at `at`, its counters `wan`'s (none outside WAN
    /// mode).
    pub(crate) fn of(wan: Option<&crate::wan::Scheduler>, h: HostIx, at: Duration) -> Answer {
        let (link_bytes, app_bytes, resent_bytes) = wan.map_or((0, 0, 0), |s| {
            (s.own_up_bytes(h), s.own_app_bytes(h), s.own_resent_bytes(h))
        });
        Answer {
            at,
            link_bytes,
            app_bytes,
            resent_bytes,
        }
    }
}

impl HostStats {
    /// Folds one sample of the current incarnation, taken at its
    /// `answer`, when the node's clock read `clock` (its own readings'
    /// times are by it); its meter sample's truth is read there too
    /// (`MeterSample::asked`). `swarms` maps the node's swarm keys to
    /// scenario swarm indexes, and `live` says which scenario swarms stream
    /// then. The gauges' invalid and rejected input leave out what peers
    /// `hostile` names sent
    /// ([`Invariants::clean_input`](crate::Invariants::clean_input)).
    pub fn observe(
        &mut self,
        m: &NodeMetrics,
        swarms: &[Option<SwarmKey>],
        live: &[bool],
        clock: Time,
        answer: Answer,
        hostile: impl Fn(&HostId) -> bool,
    ) -> SampleGauges {
        let Answer {
            at: t,
            link_bytes,
            app_bytes,
            resent_bytes,
        } = answer;
        let index = |k: SwarmKey| swarms.iter().position(|s| *s == Some(k));
        let v = &m.host;
        self.echoes.observe([
            v.echo_write_count,
            v.echo_hold_ms,
            v.echo_ride_count,
            v.echo_ride_hold_ms,
            v.echo_unknown_count,
        ]);
        let mut g = SampleGauges::default();
        let p = &mut self.peaks;
        for peer in &m.runner.peers {
            if let Some(q) = peer.queues {
                let peak = p.queued_data.get_or_insert_default();
                for (a, b) in peak.iter_mut().zip(q.queued_data) {
                    *a = (*a).max(b);
                }
                let longest = q.queued_data.iter().copied().max().unwrap_or(0);
                g.queued_data = Some(g.queued_data.unwrap_or(0).max(longest));
                g.queue_drops = Some(g.queue_drops.unwrap_or(0) + q.dropped);
                self.peers
                    .entry(peer.host_id)
                    .or_default()
                    .observe([q.dropped]);
            }
            for ch in &peer.channels {
                let Some(s) = index(ch.swarm) else {
                    continue;
                };
                let tracked = self.channels.entry((peer.host_id, s)).or_default();
                // Without the channel's counters (a channel the runner doesn't
                // run now), the message counters keep their last values, so
                // the gap doesn't read as a restart.
                let [_, _, invalid, rejected, requests, haves] = tracked.last;
                let mut c = [
                    ch.metrics.write.count,
                    ch.metrics.read.count,
                    invalid,
                    rejected,
                    requests,
                    haves,
                ];
                if let Some(st) = &ch.stats {
                    self.pings
                        .entry((peer.host_id, s))
                        .or_default()
                        .observe([st.outbound.ping, st.outbound.pong]);
                }
                if let Some(sc) = &ch.scheduler {
                    if sc.handshake_received {
                        p.cwnd_min = Some(p.cwnd_min.map_or(sc.cwnd, |x| x.min(sc.cwnd)));
                    }
                    p.cwnd_max = p.cwnd_max.max(sc.cwnd);
                    p.flight_max = p.flight_max.max(sc.flight_size);
                    p.cto_max_ms = p.cto_max_ms.max(sc.cto.as_millis());
                    p.rtt_max_ms = p.rtt_max_ms.max(sc.rtt_mean.as_millis());
                    p.pending_requests = p.pending_requests.max(sc.pending_requests);
                    g.pending_requests = g.pending_requests.max(sc.pending_requests);
                    if live.get(s).copied().unwrap_or(false) {
                        self.windows.entry(s).or_default().add(sc);
                    }
                }
                if let Some(st) = &ch.stats {
                    let (i, o) = (&st.inbound, &st.outbound);
                    self.messages
                        .entry((peer.host_id, s))
                        .or_default()
                        .observe([
                            i.request,
                            i.cancel,
                            i.stream_cancel,
                            i.data,
                            i.chunk,
                            i.have,
                            i.stream_open,
                            i.stream_close,
                            i.announce,
                            i.announce_bytes,
                            i.rejected,
                            o.request,
                            o.data,
                            o.announce,
                            o.stream_request,
                            o.stream_open,
                            o.stream_close,
                        ]);
                    let invalid = st.inbound.invalid_data + st.inbound.invalid_chunk;
                    if !hostile(&peer.host_id) {
                        g.invalid += invalid;
                        g.rejected += st.inbound.rejected;
                    }
                    c = [
                        ch.metrics.write.count,
                        ch.metrics.read.count,
                        invalid,
                        st.inbound.rejected,
                        st.outbound.request,
                        st.outbound.have,
                    ];
                }
                tracked.observe(c);
            }
        }
        let told = self.told.take();
        self.channel_now = m.runner.totals.outbound.wire_bytes();
        let channel_bytes = self.channel_done + self.channel_now;
        self.vnic_now = m.driver.bytes_written;
        let vnic_bytes = self.vnic_done + self.vnic_now;
        // Its truth is read at `t`, the answer (`MeterSample::asked`).
        let (mut meter, seeds) = strims_testbed::record::meter_sample(m, index, t, clock);
        // What the meter's truth takes its share from: the channel and vnic
        // bytes of every incarnation (the node's records hold its own
        // incarnation's), and what the sim's own counters give.
        if let Some(ms) = meter.as_mut() {
            ms.channel_bytes = Some(channel_bytes);
            ms.link_bytes = link_bytes;
            ms.told = told;
            ms.app_bytes = app_bytes;
            ms.resent_bytes = resent_bytes;
            ms.vnic_bytes = vnic_bytes;
        }
        for (s, seed) in seeds {
            if self.seeds.insert(s, seed) != Some(seed) {
                self.seed_changes.push((t, s, seed));
            }
        }
        for sw in &m.runner.swarms {
            let (Some(s), Some(sched), Some(push)) = (index(sw.swarm), sw.scheduler, &sw.push)
            else {
                continue;
            };
            let c = SwarmCounters {
                wasted_chunks: sched.wasted_chunks,
                expected: push.expected,
                hits: push.hits,
                misses: push.misses,
                late: push.late,
                unsolicited: push.unsolicited,
                switched: push.switched,
                pruned: push.pruned,
                shed: push.shed,
                accepted: push.accepted,
                sheds_sent: push.sheds_sent,
                requests_rejected: push.rejected,
                stale_drops: push.stale_drops,
                suppressed: push.suppressed,
                chunks_sent: sched.chunks_sent,
                pushed_chunks: sched.pushed_chunks,
                distinct_chunks_sent: sched.distinct_chunks_sent,
                timeouts: sched.requests_timed_out,
                answers_queued: sched.answers_queued,
                answers_refused: sched.answers_refused,
                answers_dropped: sched.answers_dropped,
                ..SwarmCounters::default()
            };
            self.swarms.entry(s).or_default().observe(c.to_array());
            let mut w = [0; WAIT_COUNTERS];
            let (push, answer) = w.split_at_mut(WAIT_BUCKETS);
            push.copy_from_slice(&sched.push_wait.buckets);
            answer.copy_from_slice(&sched.answer_wait.buckets);
            self.waits.entry(s).or_default().observe(w);
        }
        self.meter.extend(meter);
        let h = &m.host;
        self.control.observe([h.keepalive_write_bytes]);
        let up = m.links.iter().filter(|l| l.host_id.is_some()).count() as u64;
        if let Some(last) = self.last_t {
            let dt = u64::try_from(t.saturating_sub(last).as_millis()).unwrap_or(u64::MAX);
            self.link_ms += up * dt;
        }
        self.last_t = Some(t);
        for l in &m.links {
            p.link_pending = p.link_pending.max(l.transmit_pending);
            p.write_blocked += u64::from(l.write_blocked);
        }
        for n in &m.networks {
            p.vpn_queued = p.vpn_queued.max(n.queued);
        }
        g.vpn_bad_input = m.vpn.malformed
            + m.vpn.trailer_mismatch
            + m.vpn.verify_failures
            + m.vpn.decrypt_failures;
        g
    }

    /// The last meter sample, every incarnation's: what the meter's truth
    /// takes its share from (`crate::report::upload_truth`).
    pub fn last_meter(&self) -> Option<&MeterSample> {
        self.meter.last().or_else(|| self.totals.meter.last())
    }

    /// Marks the meter sample whose truth is read at `t` (its answer's
    /// time, `MeterSample::asked`), if one is, as [`gated`] takes it after
    /// its sample before.
    pub fn gate(&mut self, t: Duration, available: impl FnOnce(Duration, Duration) -> u64) {
        let n = self.meter.len();
        let prev = n
            .checked_sub(2)
            .and_then(|i| self.meter.get(i))
            .or_else(|| {
                if n == 1 {
                    self.totals.meter.last()
                } else {
                    None
                }
            });
        let (Some(prev), Some(k)) = (prev, self.meter.last().filter(|m| m.asked == t)) else {
            return;
        };
        let g = gated(prev, k, available);
        if let Some(k) = self.meter.last_mut() {
            k.gated = g;
        }
    }

    /// Records that the live oracle told the node `told` ahead of its
    /// next sample, which takes it ([`MeterSample::told`]).
    pub fn told(&mut self, told: u64) {
        self.told = Some(told);
    }

    /// The current incarnation ended.
    pub fn retire(&mut self) {
        let r = self.current();
        self.totals.add(&r);
        self.channel_done += std::mem::take(&mut self.channel_now);
        self.vnic_done += std::mem::take(&mut self.vnic_now);
        for (&k, t) in &self.messages {
            self.messages_done
                .entry(k)
                .or_default()
                .add(&PeerMessages::from_array(t.total()));
        }
        self.messages.clear();
        self.peaks = Peaks::default();
        self.channels.clear();
        self.peers.clear();
        self.swarms.clear();
        self.waits.clear();
        self.windows.clear();
        self.meter.clear();
        self.seeds.clear();
        self.seed_changes.clear();
        self.pings.clear();
        self.control = Tracked::default();
        self.link_ms = 0;
        self.last_t = None;
    }

    fn current(&self) -> RunnerReport {
        let mut r = RunnerReport {
            peaks: self.peaks,
            ..RunnerReport::default()
        };
        let n = self
            .channels
            .keys()
            .map(|&(_, s)| s + 1)
            .chain(self.swarms.keys().map(|&s| s + 1))
            .max()
            .unwrap_or(0);
        r.swarms = vec![SwarmCounters::default(); n];
        for (&(_, s), t) in &self.channels {
            let [sent, received, invalid, rejected, requests, haves] = t.total();
            if let Some(c) = r.swarms.get_mut(s) {
                c.add(&SwarmCounters {
                    data_sent: sent,
                    data_received: received,
                    invalid,
                    rejected,
                    requests,
                    haves,
                    ..SwarmCounters::default()
                });
            }
        }
        for (&s, t) in &self.swarms {
            if let Some(c) = r.swarms.get_mut(s) {
                c.add(&SwarmCounters::from_array(t.total()));
            }
        }
        for (&s, t) in &self.waits {
            let total = t.total();
            let mut w = [WaitHistogram::default(); 2];
            for (h, b) in w.iter_mut().zip(total.as_chunks::<WAIT_BUCKETS>().0) {
                h.buckets = *b;
            }
            r.waits.insert(s, w);
        }
        r.windows = self.windows.clone();
        r.queue_drops =
            (!self.peers.is_empty()).then(|| self.peers.values().map(|t| t.total()[0]).sum());
        r.meter = self.meter.clone();
        r.seeds = self.seeds.clone();
        r.seed_changes = self.seed_changes.clone();
        let [pings, pongs] = self
            .pings
            .values()
            .map(Tracked::total)
            .fold([0, 0], |[a, b], [x, y]| [a + x, b + y]);
        r.path_overhead = PathOverhead {
            control_bytes: self.control.total()[0],
            pings,
            pongs,
            link_ms: self.link_ms,
        };
        r
    }

    /// Totals plus the current incarnation.
    pub fn report(&self) -> RunnerReport {
        let mut r = self.totals.clone();
        r.add(&self.current());
        r
    }

    /// Every incarnation's messages by peer and scenario swarm.
    pub fn messages(&self) -> BTreeMap<(HostId, usize), PeerMessages> {
        let mut m = self.messages_done.clone();
        for (&k, t) in &self.messages {
            m.entry(k)
                .or_default()
                .add(&PeerMessages::from_array(t.total()));
        }
        m
    }

    /// Every incarnation's echo counters.
    pub fn echoes(&self) -> Echoes {
        let [written, hold_ms, rides, ride_hold_ms, unknown] = self.echoes.total();
        Echoes {
            written,
            hold_ms,
            rides,
            ride_hold_ms,
            unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_counters_survive_restarts() {
        let mut t = Tracked::<2>::default();
        t.observe([5, 1]);
        t.observe([9, 1]);
        // The source was recreated: one counter went down.
        t.observe([2, 1]);
        assert_eq!(t.total(), [11, 2]);
        t.fold();
        assert_eq!(t.total(), [11, 2]);
        t.observe([1, 0]);
        assert_eq!(t.total(), [12, 2]);
    }

    #[test]
    fn swarm_counters_round_trip() {
        let c = SwarmCounters {
            data_sent: 1,
            hits: 7,
            suppressed: 3,
            requests_rejected: 5,
            ..SwarmCounters::default()
        };
        assert_eq!(SwarmCounters::from_array(c.to_array()), c);
        let mut d = c;
        d.add(&c);
        assert_eq!((d.data_sent, d.hits, d.suppressed), (2, 14, 6));
        assert_eq!(d.hit_rate(), Some(1.0));
    }
}
