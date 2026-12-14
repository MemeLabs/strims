// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! One run's shared state: keys derived from the seed, the host registry,
//! the trace and every statistic.
//!
//! Every host and the controller run on the turmoil thread, so the state is
//! an `Rc<World>` with a `RefCell` inside. Borrows never cross an `.await`.
//!
//! The state is the harness's record of the run, and it grows with the
//! run's length. Every change to it goes through [`World::record`], which
//! counts its allocations in a group of their own, so the run's memory
//! numbers stay those of its nodes and its network.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use strims_base::rng::{DetRng, det_rng};
use strims_base::time::Time;
use strims_crypto::key_from_seed;
use strims_node::config::{DecisionSink, MeterSink, MetricsSink, ParentSink};
use strims_node::event::{DecisionInfo, DecisionLogEntry, ParentInfo, ParentLogEntry};
use strims_node::{
    ExchangeOutcome, HostId, NetworkId, Node, NodeConfig, NodeMetrics, PpsppCapture, SwarmKey,
    WebRtcConfig,
};
use strims_proto::types::Key;
use strims_testbed::record::links::LinkLog;
use strims_testbed::record::{TimerContext, TimerLog};
use strims_wan::live::Au;

use crate::decisions::DecisionRecord;
use crate::memory::{GroupCounters, MemoryGroup};
use crate::meter_capture::MeterFiles;
use crate::net::SendBuffers;
use crate::report::{
    ArrivalHostRecord, ForecastRecord, HaveHostRecord, HostReport, LinkHostKey, LinkHostRows,
    MediaLog, NodeBinRecord, ParentCheckRecord, ParentLoss, ParentRecord, PathProbeHostRecord,
    RequestHostRecord, SeedDecisionHostRecord, SeedSendHostRecord, TimerHostRecord, VpnReport,
};
use crate::skew::OffsetCapture;
use crate::spec::{HostIx, Scenario, Transport, UploadIdeal};
use crate::stats::{Answer, HostStats, TransferSample};
use crate::stream::{FrameParser, JoinRewind, MediaParser, Parsed, SeqSet, ViewerStats};
use crate::wan::SharedWan;
use crate::{EPOCH_MS, TCP_PORT, UDP_PORT, WS_PORT};

/// The peer index key every host publishes under (with its name as salt).
pub(crate) const PEER_INDEX_KEY: &[u8] = b"strims-sim peer index";
pub(crate) const HASH_TABLE_SALT: &[u8] = b"strims-sim";

pub(crate) fn epoch() -> Time {
    Time::from_unix_millis(EPOCH_MS)
}

/// A browser host's draws for its links' setups
/// ([`Scenario::link_setup_draws`], strims-node's `SetupDraws`).
// The model's draws must be `Send + Sync`; everything runs on turmoil's
// thread, so the lock is never contended.
#[allow(clippy::disallowed_types)]
#[derive(Clone, Debug)]
pub(crate) struct HostSetupDraws {
    /// Its metronome ticks this far past each whole period of true time.
    pub phase: Duration,
    /// Its links' stream, forked from the run's rng.
    pub rng: Arc<std::sync::Mutex<DetRng>>,
}

/// Each host's link-setup draws, from `rng` after the epoch phase: with
/// [`Scenario::link_setup_draws`] and a browser in the run, the browsers'
/// metronome phases, uniform over the period, one for all when the clocks
/// are shared ([`ClockSkew::Off`](crate::skew::ClockSkew::Off)) and else
/// one each, then a stream forked for each browser, in host order (a
/// browser's own phase drawn before its stream). Nothing is drawn
/// otherwise. Shared clocks stand for hosts on one machine: only a
/// testbed's twins run without skew (testbed.rs), as its containers share
/// their host's monotonic clock, which Chromium's metronome ticks on;
/// browsers apart keep clocks, and so phases, of their own.
#[allow(clippy::disallowed_types)] // HostSetupDraws' lock
fn draw_setups(spec: &Scenario, rng: &mut DetRng) -> Vec<Option<HostSetupDraws>> {
    use rand_core::Rng;
    let n = spec.hosts.len();
    let browsers: Vec<bool> = (0..n)
        .map(|h| spec.link_setup_draws && spec.is_browser(h))
        .collect();
    if !browsers.contains(&true) {
        return vec![None; n];
    }
    let period = strims_node::LinkSetup::CHROMIUM.tick.map_or(1, |t| {
        u64::try_from(t.as_nanos()).unwrap_or(u64::MAX).max(1)
    });
    let phase = |rng: &mut DetRng| Duration::from_nanos(rng.next_u64() % period);
    let shared = spec.clock_skew.is_off().then(|| phase(rng));
    browsers
        .into_iter()
        .map(|b| {
            b.then(|| HostSetupDraws {
                phase: shared.unwrap_or_else(|| phase(rng)),
                rng: Arc::new(std::sync::Mutex::new(strims_base::rng::fork(rng))),
            })
        })
        .collect()
}

/// A run's epoch phase ([`Scenario::epoch_phase`]) drawn from `rng`: a
/// whole ms in `[0, 1000)`, uniformly.
pub(crate) fn draw_epoch_phase(rng: &mut DetRng) -> Duration {
    use rand_core::Rng;
    Duration::from_millis(rng.next_u64() % 1000)
}

/// The run's first stretch, over which a host's offers to link it count
/// apart ([`HostReport::offers_early`](crate::report::HostReport)): a
/// seed's first wave.
pub const EARLY_OFFERS: Duration = Duration::from_secs(30);

/// Simulated time since the start of the run, from inside a host.
pub(crate) fn sim_now() -> Duration {
    turmoil::sim_elapsed().unwrap_or_default()
}

pub(crate) fn sim_now_ms() -> u64 {
    ms_of(sim_now())
}

/// `d` in whole ms.
fn ms_of(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Key `i` of kind `tag` (`P`rofile, `S`warm, `N`etwork, `H`ash table):
/// a function of `(tag, seed, i)` alone, so no key depends on how many
/// others a scenario has.
fn derive_key(tag: u8, seed: u64, i: usize) -> Key {
    let mut s = [tag; 32];
    if let Some(d) = s.get_mut(..8) {
        d.copy_from_slice(&seed.to_le_bytes());
    }
    if let Some(d) = s.get_mut(8..16) {
        d.copy_from_slice(&(i as u64).to_le_bytes());
    }
    key_from_seed(&s)
}

/// A host's registry entry.
#[derive(Debug, Default)]
pub(crate) struct HostState {
    /// The running node, `None` while crashed.
    pub node: Option<Node>,
    pub host_id: Option<HostId>,
    pub incarnation: u32,
    pub nets: Vec<Option<NetworkId>>,
    /// Peers bound to each network of `nets`, by index.
    pub net_peers: BTreeMap<usize, u32>,
    /// Peer exchanges that ended, by the other host.
    pub exchanges: BTreeMap<HostIx, u32>,
    /// See [`HostReport::neighbours`].
    pub neighbours: Vec<(Duration, Vec<HostIx>)>,
    /// The node's key for each scenario swarm it takes part in.
    pub swarms: Vec<Option<SwarmKey>>,
    /// Each incarnation's keys of the scenario swarms, as it registered
    /// them ([`HostState::swarm_keys_of`]).
    pub incarnation_swarms: Vec<(u32, Vec<Option<SwarmKey>>)>,
    /// When each incarnation that stopped without closing its links (a
    /// crash, an abrupt departure) stopped.
    pub stopped: Vec<(u32, Duration)>,
    /// Links (indexes into `Scenario::links`) being dialed.
    pub dialing: BTreeSet<usize>,
    /// The last dial outcome per link, to log changes only.
    pub dial_ok: BTreeMap<usize, bool>,
    pub reading_paused: bool,
    /// When reading last resumed (ms).
    pub resumed_ms: u64,
    /// An upload cap for the host's control task to apply.
    pub uplink: Option<u64>,
    /// Peer exchanges for the host's control task to start: (to, network).
    pub connects: Vec<(HostIx, usize)>,
    /// Counters of finished incarnations.
    pub totals: HostReport,
    /// The current incarnation's last sample.
    pub last: Option<NodeMetrics>,
    /// Runner, link and network stats over every stats sample.
    pub stats: HostStats,
    /// Transfers per stats sample, every incarnation (see
    /// [`HostReport::transfers`]).
    pub transfers: Vec<(Duration, usize, TransferSample)>,
    /// See [`HostReport::seed_allocs`].
    pub seed_allocs: Vec<(Duration, usize, crate::seed_alloc::AllocSample)>,
    /// Runner invariants this host already broke (each is logged once).
    pub broken: BTreeSet<&'static str>,
    /// See [`HostReport::node_bins`] and [`HostReport::forecasts`].
    pub node_bins: Vec<NodeBinRecord>,
    pub forecasts: Vec<ForecastRecord>,
    pub forecasts_lost: u64,
    pub held: Vec<(u64, Duration)>,
    /// See [`HostReport::arrivals`], [`HostReport::haves`] and
    /// [`HostReport::requests`].
    pub arrivals: Vec<ArrivalHostRecord>,
    pub held_lost: u64,
    pub haves: Vec<HaveHostRecord>,
    pub haves_lost: u64,
    pub requests: Vec<RequestHostRecord>,
    pub requests_lost: u64,
    /// See [`HostReport::seed_decisions`].
    pub seed_decisions: Vec<SeedDecisionHostRecord>,
    pub seed_sends: Vec<SeedSendHostRecord>,
    pub seed_log_lost: u64,
    /// See [`HostReport::path_probes`].
    pub path_probes: Vec<PathProbeHostRecord>,
    /// See [`HostReport::parents_lost`].
    pub parents_lost: u64,
    /// See [`HostReport::parent_checks_lost`].
    pub parent_checks_lost: u64,
    /// See [`HostReport::decisions_lost`].
    pub decisions_lost: u64,
    /// See [`HostReport::timers`].
    pub timers: Vec<TimerHostRecord>,
    pub timer_context: Option<TimerContext>,
    pub timers_lost: u64,
    /// See [`HostReport::link_rows`], and each link the log named so far,
    /// by its name in the rows.
    pub link_rows: LinkHostRows,
    pub link_log_lost: u64,
    pub link_keys: BTreeMap<u64, LinkHostKey>,
    /// Its associations' events the WAN scheduler handed over so far, by
    /// peer and link ([`crate::report::WanHostReport::sctp`]), held in the
    /// records' memory.
    pub sctp: crate::report::SctpAssocs,
    /// When it left for good ([`crate::Fault::Depart`]), in ms.
    pub departed: Option<u64>,
    /// Crashed, and not restarted yet.
    pub down: bool,
    /// With [`Scenario::departures`], the hosts its first swarm's streams
    /// had as push parents at its last stats sample, one per stream.
    pub parents: Vec<HostIx>,
}

impl HostState {
    /// Incarnation `inc`'s keys of the scenario swarms, as it registered
    /// them; `None` before it did.
    pub fn swarm_keys_of(&self, inc: u32) -> Option<&[Option<SwarmKey>]> {
        self.incarnation_swarms
            .iter()
            .find(|&&(i, _)| i == inc)
            .map(|(_, keys)| keys.as_slice())
    }

    /// Incarnation `inc`'s key of the first scenario swarm, `None` before
    /// it registered one.
    pub fn first_swarm(&self, inc: u32) -> Option<SwarmKey> {
        self.swarm_keys_of(inc)?.first().copied().flatten()
    }

    /// Totals plus the current incarnation's last sample, but the link
    /// log's rows, which the run's report takes ([`HostState::link_rows`]).
    pub fn report(&self) -> HostReport {
        let mut r = self.totals.clone();
        if let Some(m) = &self.last {
            add_metrics(&mut r, m);
            r.links = m.links.len();
        }
        r.runner = self.stats.report();
        r.transfers = self.transfers.clone();
        r.seed_allocs = self.seed_allocs.clone();
        r.neighbours = self.neighbours.clone();
        r.node_bins = self.node_bins.clone();
        r.forecasts = self.forecasts.clone();
        r.forecasts_lost = self.forecasts_lost;
        r.held = self.held.clone();
        r.arrivals = self.arrivals.clone();
        r.held_lost = self.held_lost;
        r.haves = self.haves.clone();
        r.haves_lost = self.haves_lost;
        r.requests = self.requests.clone();
        r.requests_lost = self.requests_lost;
        r.seed_decisions = self.seed_decisions.clone();
        r.seed_sends = self.seed_sends.clone();
        r.seed_log_lost = self.seed_log_lost;
        r.path_probes = self.path_probes.clone();
        r.parents_lost = self.parents_lost;
        r.parent_checks_lost = self.parent_checks_lost;
        r.decisions_lost = self.decisions_lost;
        r.timer_context = self.timer_context;
        r.timers_lost = self.timers_lost;
        r.link_log_lost = self.link_log_lost;
        r
    }

    /// Whether an answer of incarnation `inc` to a stats sample, answered
    /// at `at`, comes after the incarnation's last snapshot
    /// ([`World::observe_stopped`]): the incarnation stopped (a crash or an
    /// abrupt departure folded its snapshot as it went, then retired it),
    /// or the host departed by `at` (its final snapshot, folded as the run
    /// ends, is stamped at the departure).
    fn sampled_out(&self, inc: u32, at: Duration) -> bool {
        self.stopped.iter().any(|&(i, _)| i == inc)
            || self
                .departed
                .is_some_and(|d| at >= Duration::from_millis(d))
    }

    /// The incarnation ended: fold its last sample into the totals.
    pub fn retire(&mut self) {
        if let Some(m) = self.last.take() {
            add_metrics(&mut self.totals, &m);
        }
        self.stats.retire();
        self.node = None;
        self.host_id = None;
        self.nets.clear();
        self.swarms.clear();
        self.dialing.clear();
    }
}

/// Whether host `x`'s incarnation `inc` runs: it is the host's current
/// one, up and not departed.
fn live_incarnation(st: &WorldState, x: HostIx, inc: u32) -> bool {
    st.hosts
        .get(x)
        .is_some_and(|hs| hs.incarnation == inc && hs.node.is_some() && hs.departed.is_none())
}

fn add_metrics(r: &mut HostReport, m: &NodeMetrics) {
    r.uploaded += m.driver.bytes_written;
    r.downloaded += m.driver.bytes_read;
    r.ppspp.merge(&m.runner.totals);
    r.frames_written += m.host.frame_write_count;
    r.frame_bytes += m.host.frame_write_bytes;
    r.control_bytes += m.host.keepalive_write_bytes;
    r.transfer_errors += m.driver.transfer_errors;
    r.vpn_frame_errors += m.driver.vpn_frame_errors;
    r.events_dropped += m.driver.events_dropped;
    r.accept_errors += m.driver.accept_errors;
    r.loop_iterations += m.driver.loop_iterations;
    r.vpn_messages_relayed += m.vpn.messages_relayed;
    r.vpn_link_queue_full += m.vpn.link_queue_full;
    r.vpn_records_pushed += m.vpn.records_pushed;
    r.vpn_bad_input +=
        m.vpn.malformed + m.vpn.trailer_mismatch + m.vpn.verify_failures + m.vpn.decrypt_failures;
}

/// A unicast probe.
#[derive(Debug)]
pub(crate) struct Probe {
    pub sent_ms: u64,
    pub src: HostIx,
    pub dst: HostIx,
    pub delivered: Option<usize>,
}

#[derive(Debug)]
pub(crate) struct WorldState {
    pub trace: Vec<String>,
    pub hosts: Vec<HostState>,
    /// Every host id any incarnation had.
    pub ids: BTreeMap<HostId, HostIx>,
    pub viewers: BTreeMap<(usize, HostIx), ViewerStats>,
    /// Frames each swarm's seed wrote.
    pub written: Vec<SeqSet>,
    /// What each media swarm's seed wrote.
    pub media: Vec<Option<MediaLog>>,
    /// Swarms whose seed should reset its writer.
    pub reset_writer: BTreeSet<usize>,
    pub vpn: VpnReport,
    pub probes: BTreeMap<u64, Probe>,
    /// Finished lookups: (start ms, a search (else a get), found).
    pub lookups: Vec<(u64, bool, bool)>,
    pub memory_samples: Vec<(u64, i64)>,
    /// `(ms, what)` for every invariant violation.
    pub violations: Vec<(u64, String)>,
    /// Frames per viewer at the previous sample, for the progress check.
    pub progress: BTreeMap<(usize, HostIx), u64>,
    /// The controller's choices (probe pairs).
    pub rng: DetRng,
    /// The uplink counters at each bin edge ([`crate::Report::wire_bins`]).
    pub wire_bins: Vec<Vec<[u64; crate::wan::UP_COUNTERS.len()]>>,
    /// See [`crate::Report::parent_losses`].
    pub parent_losses: Vec<ParentLoss>,
    /// See [`crate::Report::skipped_faults`].
    pub skipped_faults: Vec<usize>,
    /// With the tables, every node's parent changes as their sinks gave
    /// them ([`World::parent_changes`]): the host, its incarnation, the
    /// change.
    pub parents: Vec<(HostIx, u32, ParentInfo)>,
    /// With [`Scenario::parent_checks`], every node's parent checks as its
    /// decision log gave them ([`World::parent_checks`]): the host, its
    /// incarnation, the check.
    pub checks: Vec<(HostIx, u32, DecisionInfo)>,
    /// With [`Scenario::loops`], the loop analysis ([`crate::loops`]).
    pub loops: Option<crate::loops::Loops>,
}

/// What a node's parent and decision logs hand the loop analysis
/// ([`Scenario::loops`]).
// Entries go through a channel by value, one at a time, as the decision
// log hands them (node-core's `DecisionLogEntry`).
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug)]
enum LoopEntry {
    Parent(ParentInfo),
    Decision(DecisionInfo),
    Lost(u64),
}

/// One run.
#[derive(Debug)]
pub(crate) struct World {
    pub seed: u64,
    pub spec: Scenario,
    pub profile_keys: Vec<Key>,
    pub swarm_keys: Vec<Key>,
    pub network_keys: Vec<Key>,
    /// The run's heap counters: its nodes and network, without the
    /// harness's records.
    pub memory: Option<GroupCounters>,
    /// The allocation group of the harness's records.
    records: RefCell<Option<MemoryGroup>>,
    /// WAN mode's TCP send buffers ([`Scenario::send_buffer`]).
    pub send_buffers: Option<SendBuffers>,
    /// The WAN schedule, once the run made it.
    pub wan: SharedWan,
    /// Each media swarm's access units, by arrival from its stream's
    /// start.
    pub media_traces: Vec<Option<Vec<Au>>>,
    /// How far each host's clock reads ahead of true time by its skew
    /// ([`Scenario::clock_skew`]), apart from the run's epoch phase
    /// ([`World::clock_lead`] adds it); empty without skew.
    pub clock_offsets: Vec<strims_base::time::Duration>,
    /// How far every host's clock reads ahead of true time besides its
    /// skew: the run's epoch phase ([`Scenario::epoch_phase`]).
    pub epoch_phase: strims_base::time::Duration,
    /// Each browser's draws for its links' setups
    /// ([`Scenario::link_setup_draws`]); `None` for another host, and for
    /// every host without them.
    pub(crate) setup_draws: Vec<Option<HostSetupDraws>>,
    /// Each host's timers' and stream writer's lateness
    /// ([`Scenario::timer_lateness`]), its incarnations' in turn; empty
    /// without it.
    pub lateness: Vec<crate::late::Lateness>,
    /// Each host's timer log ([`Scenario::timer_log`]), its incarnations'
    /// in turn; `None` for a host without one. They are made with the
    /// world, outside the nodes' and the records' memory, and taken in the
    /// records' at each stats sample ([`World::observe_bins`]).
    timer_logs: Vec<Option<TimerLog>>,
    /// Each host's link log ([`Scenario::link_log`]), as `timer_logs`, its
    /// records timed in true time.
    link_logs: Vec<Option<LinkLog>>,
    /// With [`Scenario::timer_probe`] and [`Scenario::timer_lateness`],
    /// each host's probe's lateness ([`crate::late`]), forked after the
    /// hosts' own streams, so the probe moves none of their draws; empty
    /// otherwise.
    pub probe_lateness: Vec<crate::late::Lateness>,
    /// The testbed host's vCPUs, which every native seed's and viewer's
    /// link setups take their time on ([`crate::setup_cost::charged`]),
    /// where it has one, [`Scenario::setup_by_cpu`] and its
    /// [`Scenario::testbed_cpu`] has a fit ([`crate::setup_cost`]).
    pub(crate) setup_cpus: Option<Arc<crate::setup_cost::HostCpus>>,
    /// Each host's frame writes and the hold starts drawn at them
    /// ([`Scenario::pacer_hold_start`]), its incarnations' in turn.
    pub(crate) hold_starts: Vec<crate::net::HoldStarts>,
    /// Each browser host's page clock within the step
    /// ([`Scenario::page_writes`]), its incarnations' in turn; `None` for
    /// the others, and for every host with it off.
    pub(crate) page_clocks: Vec<Option<crate::net::PageClock>>,
    /// With the tables, the nodes' parent sinks' channel
    /// ([`NodeConfig::parent_log`]): they send from inside the nodes'
    /// passes, and the records take what came at each stats sample, so it
    /// holds a sample's at most.
    parent_tx: mpsc::Sender<(HostIx, u32, ParentLogEntry)>,
    parent_rx: mpsc::Receiver<(HostIx, u32, ParentLogEntry)>,
    /// The nodes' last snapshots' channel ([`NodeConfig::last_metrics`]):
    /// a node task sends its own as it goes, which
    /// [`World::observe_stopped`] takes. Every run takes them, with tables
    /// or without: a row holds the counters a node's crash or departure
    /// carried past its last sample, and [`World::observe_stats`] drops an
    /// answer that came after that snapshot, its counters there.
    stopped_tx: mpsc::Sender<(HostIx, NodeMetrics)>,
    stopped_rx: mpsc::Receiver<(HostIx, NodeMetrics)>,
    /// With [`Scenario::parent_checks`], the nodes' decision logs' channel,
    /// their parent checks and lost counts alone: the records take what
    /// came at each stats sample, as the parent sinks'.
    checks_tx: mpsc::Sender<(HostIx, u32, DecisionLogEntry)>,
    checks_rx: mpsc::Receiver<(HostIx, u32, DecisionLogEntry)>,
    /// With [`Scenario::decisions`], the nodes' decision logs' channel,
    /// their decisions ([`crate::decisions::kind_name`]) and lost counts
    /// alone: the table takes what came at each stats sample
    /// ([`World::take_decisions`]).
    decisions_tx: mpsc::Sender<(HostIx, u32, DecisionLogEntry)>,
    decisions_rx: mpsc::Receiver<(HostIx, u32, DecisionLogEntry)>,
    /// With [`Scenario::decisions`] and the tables, the `decisions` table
    /// as the run writes it, or why it couldn't be made; taken when the
    /// run ends ([`World::finish_decisions`]).
    decisions: RefCell<Option<Result<crate::decisions::Writer, String>>>,
    /// With [`Scenario::loops`], the nodes' parent and decision logs'
    /// channel, in the order the nodes made the entries: the analysis
    /// takes what came at each stats sample ([`World::take_loops`]).
    loops_tx: mpsc::Sender<(HostIx, u32, LoopEntry)>,
    loops_rx: mpsc::Receiver<(HostIx, u32, LoopEntry)>,
    /// The nodes' meter captures ([`Scenario::meter_capture`]).
    pub(crate) meter_files: Option<MeterFiles>,
    pub st: RefCell<WorldState>,
    /// The run's colluders ([`hostile::Group`](crate::hostile::Group)).
    colluders: crate::hostile::Group,
}

impl World {
    pub fn new(
        mut spec: Scenario,
        seed: u64,
        memory: Option<GroupCounters>,
        records: Option<MemoryGroup>,
    ) -> World {
        if let Err(e) = spec.check_logs() {
            #[allow(clippy::panic)] // a log of no host fails its run
            {
                panic!("{e}");
            }
        }
        let profile_keys = (0..spec.hosts.len())
            .map(|i| derive_key(b'P', seed, i))
            .collect();
        let swarm_keys = (0..spec.swarms.len())
            .map(|i| derive_key(b'S', seed, i))
            .collect();
        let network_keys = (0..spec.networks.len())
            .map(|i| derive_key(b'N', seed, i))
            .collect();
        // The run's rng draws the media traces first, before any choice.
        let mut rng = det_rng(seed ^ 0xc0_47_01);
        let media_traces: Vec<Option<Vec<Au>>> = spec
            .swarms
            .iter()
            .map(|s| {
                let span = s.stop.saturating_sub(s.start).as_millis();
                let span =
                    strims_base::time::Duration::from_millis(i64::try_from(span).unwrap_or(0));
                s.media.map(|m| m.encoder.trace(&mut rng, span))
            })
            .collect();
        let timer_logs = (0..spec.hosts.len())
            .map(|h| {
                spec.timer_log
                    .as_ref()
                    .filter(|set| spec.wire_bins.is_some() && set.contains(&spec, h))
                    .map(|_| TimerLog::new(TimerContext::Task))
            })
            .collect();
        let link_logs = (0..spec.hosts.len())
            .map(|h| {
                spec.link_log
                    .as_ref()
                    .filter(|set| spec.wire_bins.is_some() && set.contains(&spec, h))
                    .map(|_| {
                        // A record made in the WAN scheduler, outside every
                        // host, carries its own time.
                        LinkLog::new(Arc::new(|| {
                            crate::wan::sim_time(turmoil::sim_elapsed().unwrap_or_default())
                        }))
                    })
            })
            .collect();
        let mut clock_offsets = crate::skew::offsets(spec.clock_skew, spec.hosts.len(), &mut rng);
        if let Some(grid) = spec.clock_grid {
            for o in &mut clock_offsets {
                *o = o.truncate(grid);
            }
        }
        crate::arrivals::resolve(&mut spec, &mut rng);
        crate::hostile::draw_mix(&mut spec, &mut rng);
        crate::seed_pin::resolve(&mut spec, &mut rng);
        // Each host's lateness stream forked from the run's rng, then with
        // the probe one more a host for its probe's. A host with a timer
        // log runs the probe (`spawn_tasks`), which picks its models.
        let (lateness, probe_lateness) = if spec.timer_lateness {
            let streams = |rng: &mut DetRng| -> Vec<crate::late::Lateness> {
                (0..spec.hosts.len())
                    .map(|h| {
                        let probe = spec.timer_probe
                            && spec.wire_bins.is_some()
                            && spec
                                .timer_log
                                .as_ref()
                                .is_some_and(|s| s.contains(&spec, h));
                        crate::late::Lateness::new(
                            strims_base::rng::fork(rng),
                            crate::late::HostKind::of_host(&spec, h),
                            probe,
                        )
                        .on_cpu(spec.testbed_cpu.as_deref().filter(|_| spec.writer_by_cpu))
                    })
                    .collect()
            };
            let hosts = streams(&mut rng);
            let probes = if spec.timer_probe {
                streams(&mut rng)
            } else {
                Vec::new()
            };
            (hosts, probes)
        } else {
            (Vec::new(), Vec::new())
        };
        // Before the link setups' draws and the controller's: the
        // epoch's phase, unless the scenario sets it (a whole ms under a
        // second).
        if let Some(p) = spec.epoch_phase {
            assert!(
                p < Duration::from_secs(1) && p.subsec_nanos() % 1_000_000 == 0,
                "Scenario::epoch_phase {p:?}: a whole ms under a second"
            );
        }
        // A run that reads wire bins steps by a divisor of a ms, so that
        // every bin edge falls on a step's end (`tick_divides_ms`).
        if spec.wan.is_some() && spec.wire_bins.is_some() {
            assert!(
                crate::spec::tick_divides_ms(spec.tick),
                "Scenario::tick {:?} doesn't divide 1 ms: the wire bins' edges, whole ms apart, \
                 would fall inside steps",
                spec.tick
            );
        }
        // A page timing's list holds one entry for every host of its kind,
        // or one a host.
        for (what, xs, kind) in spec.page_timing.lists() {
            let hosts = (0..spec.hosts.len())
                .filter(|&h| crate::late::HostKind::of_host(&spec, h) == kind)
                .count();
            assert!(
                xs.len() <= 1 || xs.len() == hosts,
                "Scenario::page_timing's {what}: {} entries for {hosts} {} hosts",
                xs.len(),
                kind.name()
            );
        }
        let epoch_phase = spec
            .epoch_phase
            .unwrap_or_else(|| draw_epoch_phase(&mut rng))
            .into();
        let setup_draws = draw_setups(&spec, &mut rng);
        let natives = (0..spec.hosts.len())
            .filter(|&h| crate::setup_cost::charged(&spec, h))
            .count();
        let setup_cpus = spec
            .testbed_cpu
            .as_deref()
            .filter(|_| spec.setup_by_cpu && natives > 0)
            .and_then(|cpu| {
                crate::setup_cost::HostCpus::new(
                    cpu,
                    natives,
                    spec.hosts.len(),
                    spec.tick.into(),
                    &mut rng,
                )
            })
            .map(Arc::new);
        let st = WorldState {
            trace: Vec::new(),
            hosts: (0..spec.hosts.len())
                .map(|_| HostState::default())
                .collect(),
            ids: BTreeMap::new(),
            viewers: BTreeMap::new(),
            written: vec![SeqSet::default(); spec.swarms.len()],
            media: spec
                .swarms
                .iter()
                .map(|s| s.media.map(|_| MediaLog::default()))
                .collect(),
            reset_writer: BTreeSet::new(),
            vpn: VpnReport::default(),
            probes: BTreeMap::new(),
            lookups: Vec::new(),
            memory_samples: Vec::new(),
            violations: Vec::new(),
            progress: BTreeMap::new(),
            rng,
            wire_bins: Vec::new(),
            parent_losses: Vec::new(),
            skipped_faults: Vec::new(),
            parents: Vec::new(),
            checks: Vec::new(),
            loops: spec.loops.then(crate::loops::Loops::default),
        };
        let send_buffers = spec.wan.and(spec.send_buffer).map(SendBuffers::new);
        let hold_starts = (0..spec.hosts.len())
            .map(|_| crate::net::HoldStarts::default())
            .collect();
        let page_clocks = (0..spec.hosts.len())
            .map(|h| {
                (spec.page_writes
                    && crate::late::HostKind::of_host(&spec, h) != crate::late::HostKind::Native)
                    .then(|| crate::net::PageClock::new(spec.page_answers, spec.tick.into()))
            })
            .collect();
        let (parent_tx, parent_rx) = mpsc::channel();
        let (stopped_tx, stopped_rx) = mpsc::channel();
        let (checks_tx, checks_rx) = mpsc::channel();
        let (decisions_tx, decisions_rx) = mpsc::channel();
        let (loops_tx, loops_rx) = mpsc::channel();
        let meter_files = spec
            .meter_capture
            .as_deref()
            .map(|dir| MeterFiles::new(dir, &spec, seed));
        let decisions = spec
            .decisions
            .as_deref()
            .zip(spec.wire_bins.and(spec.swarms.first()))
            .map(|(dir, first)| {
                crate::decisions::Writer::new(dir, first.start, spec.hosts.len())
                    .map_err(|e| format!("decisions in {}: {e}", dir.display()))
            });
        World {
            seed,
            meter_files,
            spec,
            profile_keys,
            swarm_keys,
            network_keys,
            memory,
            records: RefCell::new(records),
            send_buffers,
            wan: SharedWan::default(),
            media_traces,
            clock_offsets,
            epoch_phase,
            setup_draws,
            lateness,
            timer_logs,
            link_logs,
            probe_lateness,
            setup_cpus,
            hold_starts,
            page_clocks,
            parent_tx,
            parent_rx,
            stopped_tx,
            stopped_rx,
            checks_tx,
            checks_rx,
            decisions_tx,
            decisions_rx,
            decisions: RefCell::new(decisions),
            loops_tx,
            loops_rx,
            st: RefCell::new(st),
            colluders: crate::hostile::Group::default(),
        }
    }

    /// Runs `f` on the run's records with the records' allocation group
    /// entered. An allocation counts in the group current when it's made,
    /// a reallocation included, so a record grows only in here.
    fn record<R>(&self, f: impl FnOnce(&mut WorldState) -> R) -> R {
        let mut group = self.records.borrow_mut();
        let _counted = group.as_mut().map(MemoryGroup::enter);
        f(&mut self.st.borrow_mut())
    }

    /// Records the uplink counters at a bin edge
    /// ([`crate::Report::wire_bins`]), in the records' group.
    pub(crate) fn record_wire_bin(&self, counters: Vec<[u64; crate::wan::UP_COUNTERS.len()]>) {
        self.record(|st| st.wire_bins.push(counters));
    }

    /// Takes the associations' events the WAN scheduler logged since its
    /// last take ([`crate::wan::Scheduler::take_sctp`]), by host, into the
    /// records' group, so the log weighs on no node's heap.
    pub(crate) fn record_sctp(&self, taken: Vec<crate::report::SctpAssocs>) {
        if taken.iter().all(BTreeMap::is_empty) {
            return;
        }
        self.record(|st| {
            for (hs, events) in st.hosts.iter_mut().zip(taken) {
                for (k, mut v) in events {
                    hs.sctp.entry(k).or_default().append(&mut v);
                }
            }
        });
    }

    pub fn name(&self, h: HostIx) -> &str {
        self.spec.name_of(h)
    }

    /// A peer's name, or `?` for an unknown host id.
    pub fn label(&self, h: Option<HostIx>) -> &str {
        h.map_or("?", |h| self.name(h))
    }

    // --- clocks -----------------------------------------------------------

    /// How far host `h`'s clock reads ahead of true time.
    pub fn clock_offset(&self, h: HostIx) -> strims_base::time::Duration {
        self.clock_offsets.get(h).copied().unwrap_or_default()
    }

    /// How far host `h`'s clock reads ahead of true time: the run's epoch
    /// phase plus its offset.
    pub fn clock_lead(&self, h: HostIx) -> strims_base::time::Duration {
        self.epoch_phase + self.clock_offset(h)
    }

    /// The time host `h`'s clock reads at the run's start: the run's epoch
    /// plus its lead.
    pub fn clock_epoch(&self, h: HostIx) -> Time {
        epoch() + self.clock_lead(h)
    }

    /// The time host `h`'s clock reads `t` into the run.
    pub fn clock_at(&self, h: HostIx, t: Duration) -> Time {
        self.clock_epoch(h) + strims_base::time::Duration::from(t)
    }

    // --- trace ----------------------------------------------------------

    /// Appends a trace line stamped with the current simulated time.
    pub fn log(&self, who: &str, line: impl AsRef<str>) {
        self.log_at(sim_now_ms(), who, line);
    }

    pub fn log_at(&self, ms: u64, who: &str, line: impl AsRef<str>) {
        self.record(|st| st.trace.push(format!("{ms} {who} {}", line.as_ref())));
    }

    // --- keys and addresses ----------------------------------------------

    pub fn profile_key(&self, h: HostIx) -> Option<&Key> {
        self.profile_keys.get(h)
    }

    /// The key a host publishes its hash table record under.
    pub fn hash_table_key(&self, h: HostIx) -> Key {
        derive_key(b'H', self.seed, h)
    }

    pub fn hash_table_value(&self, h: HostIx) -> Vec<u8> {
        format!("record of {}", self.name(h)).into_bytes()
    }

    pub fn peer_index_salt(&self, h: HostIx) -> Vec<u8> {
        self.name(h).as_bytes().to_vec()
    }

    pub fn uri(&self, h: HostIx, t: Transport) -> Option<String> {
        let ip = turmoil::lookup(self.name(h));
        let key = hex::encode(&self.profile_key(h)?.public);
        Some(match t {
            Transport::Tcp => format!("tcp://{ip}:{TCP_PORT}/{key}"),
            Transport::Ws => format!("ws://{ip}:{WS_PORT}/{key}"),
            Transport::WebRtc(_) => return None,
        })
    }

    /// The node configuration of host `h`'s `incarnation`. The profile key
    /// (and so the listener URIs) is the same in every incarnation; the rng
    /// seed, and with it the host key, is distinct per host and
    /// incarnation, so peers see a restarted host as a new host.
    pub fn node_config(&self, h: HostIx, incarnation: u32) -> Option<NodeConfig> {
        let spec = self.spec.hosts.get(h)?;
        let rng_seed = self
            .seed
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .wrapping_add((h as u64) << 20)
            .wrapping_add(u64::from(incarnation));
        let mut c = NodeConfig::new(self.profile_key(h)?.clone(), rng_seed);
        c.label = spec.name.clone();
        if spec.listen {
            c.tcp_listen = Some(format!("0.0.0.0:{TCP_PORT}"));
            c.ws_listen = Some(format!("0.0.0.0:{WS_PORT}"));
        }
        if spec.webrtc {
            // turmoil binds only the wildcard; host candidates advertise
            // `public_ip`.
            c.webrtc = WebRtcConfig::local([format!("0.0.0.0:{UDP_PORT}")]);
        }
        c.public_ip = Some(turmoil::lookup(spec.name.as_str()));
        c.allow_insecure_ws = true;
        c.max_peers = spec.max_peers;
        c.rate_limit = spec.uplink;
        // A browser's channels hide their flight from its pacers.
        let browser = self.spec.is_browser(h);
        c.pace_egress = browser;
        if browser && let Some(cap) = self.spec.exp_browser_cap() {
            c.max_peers = c.max_peers.min(cap);
        }
        if let crate::HostClass::Hostile(kind) = spec.class
            && let Some(s) = self.spec.swarms.first()
        {
            c.adversary = crate::hostile::adversary(kind, &s.options, &self.colluders);
            c.echo_greed = crate::hostile::echo_greed(kind);
        }
        if self.spec.exp.contains("index-sample") {
            c.vpn.peer_index_answers = strims_vpn::IndexAnswers::Sample;
        }
        c.push_read = self.spec.exp.contains("push-read");
        // An ideal figure is the node's whole meter, whatever the flags.
        c.upload_meter = if spec.upload_ideal.is_some() {
            strims_ppspp::UploadMeterKind::Told
        } else {
            self.spec.exp_upload_meter()
        };
        c.utilization_margin = self.spec.margin.unwrap_or(1.0);
        c.swarm_controller = self.spec.controller;
        c.upload_capacity = if spec.upload_capacity_live {
            self.told_upload(h)
        } else {
            spec.upload_capacity
        };
        c.vpn.routing = spec.routing.unwrap_or(self.spec.routing);
        if let (Some(width), Some(s)) = (self.spec.wire_bins, self.spec.swarms.first()) {
            c.stats_bins = Some(strims_node::config::StatsBins {
                origin: self.clock_at(h, s.start),
                width: width.max(Duration::from_millis(1)).into(),
            });
            c.forecast_log = self.spec.forecast_log;
            c.request_log = self.spec.request_logs;
            c.timer_log = self.timer_log(h).map(TimerLog::sink);
            c.link_log = self.link_log(h).map(|l| match self.page_clocks.get(h) {
                Some(Some(page)) => page.sink(l.sink()),
                _ => l.sink(),
            });
        }
        let tx = self.stopped_tx.clone();
        c.last_metrics = Some(MetricsSink(Arc::new(move |m| {
            let _ = tx.send((h, m));
        })));
        let tables = self.spec.wire_bins.is_some() && !self.spec.swarms.is_empty();
        if tables || self.spec.loops {
            let records = tables.then(|| self.parent_tx.clone());
            let loops = self.spec.loops.then(|| self.loops_tx.clone());
            c.parent_log = Some(ParentSink(Arc::new(move |p| {
                if let Some(tx) = &records {
                    let _ = tx.send((h, incarnation, p));
                }
                if let (Some(tx), ParentLogEntry::Change(p)) = (&loops, p) {
                    let _ = tx.send((h, incarnation, LoopEntry::Parent(p)));
                }
            })));
        }
        let checks = (tables && self.spec.parent_checks).then(|| self.checks_tx.clone());
        let decisions =
            (tables && self.spec.decisions.is_some()).then(|| self.decisions_tx.clone());
        if self.spec.loops || checks.is_some() || decisions.is_some() {
            let loops = self.spec.loops.then(|| self.loops_tx.clone());
            c.decision_log = Some(DecisionSink(Arc::new(move |e| {
                if let Some(tx) = &decisions {
                    let kept = match e {
                        DecisionLogEntry::Decision(d) => {
                            crate::decisions::kind_name(&d.kind).is_some()
                        }
                        DecisionLogEntry::Lost(_) => true,
                    };
                    if kept {
                        let _ = tx.send((h, incarnation, e));
                    }
                }
                if let Some(tx) = &checks {
                    let check = match e {
                        DecisionLogEntry::Decision(d) => {
                            matches!(d.kind, strims_ppspp::TapKind::ParentChoice { .. })
                        }
                        DecisionLogEntry::Lost(_) => true,
                    };
                    if check {
                        let _ = tx.send((h, incarnation, e));
                    }
                }
                let Some(tx) = &loops else {
                    return;
                };
                let entry = match e {
                    DecisionLogEntry::Decision(d) if crate::loops::Decision::kept(&d.kind) => {
                        LoopEntry::Decision(d)
                    }
                    DecisionLogEntry::Lost(n) => LoopEntry::Lost(n),
                    DecisionLogEntry::Decision(_) => return,
                };
                let _ = tx.send((h, incarnation, entry));
            })));
        }
        if let Some(logs) = self.spec.meter_log.clone() {
            c.meter_log = Some(MeterSink(Arc::new(move |e| (logs.0)(h, incarnation, e))));
        }
        if let Some(files) = &self.meter_files
            && spec.class != crate::HostClass::Infra
        {
            c.ppspp_capture = Some(files.capture(h, incarnation));
        }
        if let Some(dir) = &self.spec.capture {
            let path = dir.join(format!("{}-{incarnation}.ppcap", spec.name));
            let offset = self.clock_lead(h);
            c.ppspp_capture = Some(PpsppCapture {
                open: Arc::new(move |_, _| {
                    std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
                    let f = std::io::BufWriter::new(std::fs::File::create(&path)?);
                    if offset == strims_base::time::Duration::ZERO {
                        return Ok(Box::new(f));
                    }
                    Ok(Box::new(OffsetCapture::new(f, offset)))
                }),
                max_file_bytes: 0,
                tap: true,
                meter: false,
            });
        }
        Some(c)
    }

    // --- registry ---------------------------------------------------------

    /// A new incarnation of `h` starts; returns its number (1 for the
    /// first).
    pub fn begin_incarnation(&self, h: HostIx) -> u32 {
        self.record(|st| {
            let Some(hs) = st.hosts.get_mut(h) else {
                return 0;
            };
            hs.incarnation += 1;
            hs.incarnation
        })
    }

    /// Registers `h`'s new incarnation: its node, networks and, unless it
    /// joins them later ([`World::register_swarms`]), its swarms.
    pub fn register(
        &self,
        h: HostIx,
        node: &Node,
        nets: Vec<Option<NetworkId>>,
        swarms: Option<&[Option<SwarmKey>]>,
    ) {
        let id = node.host_id();
        let inc = self.record(|st| {
            st.ids.insert(id, h);
            let hs = st.hosts.get_mut(h)?;
            hs.node = Some(node.clone());
            hs.host_id = Some(id);
            hs.nets = nets;
            hs.net_peers.clear();
            if let Some(swarms) = swarms {
                hs.incarnation_swarms
                    .push((hs.incarnation, swarms.to_vec()));
                hs.swarms = swarms.to_vec();
            }
            Some(hs.incarnation)
        });
        if let Some(inc) = inc {
            self.log(self.name(h), format!("up incarnation {inc}"));
        }
    }

    /// Registers the swarms `h`'s incarnation joined after its node
    /// ([`HostSpec::links_at`](crate::HostSpec::links_at)'s early boot).
    pub fn register_swarms(&self, h: HostIx, swarms: &[Option<SwarmKey>]) {
        self.record(|st| {
            if let Some(hs) = st.hosts.get_mut(h) {
                hs.incarnation_swarms
                    .push((hs.incarnation, swarms.to_vec()));
                hs.swarms = swarms.to_vec();
            }
        });
    }

    /// Registers a host id as soon as the node exists.
    pub fn register_id(&self, h: HostIx, id: HostId) {
        self.record(|st| st.ids.insert(id, h));
    }

    pub fn ix_of(&self, id: &HostId) -> Option<HostIx> {
        self.st.borrow().ids.get(id).copied()
    }

    /// `h`'s current incarnation (0 before its first).
    pub fn incarnation(&self, h: HostIx) -> u32 {
        self.st.borrow().hosts.get(h).map_or(0, |s| s.incarnation)
    }

    pub fn node(&self, h: HostIx) -> Option<Node> {
        self.st.borrow().hosts.get(h).and_then(|s| s.node.clone())
    }

    pub fn host_id(&self, h: HostIx) -> Option<HostId> {
        self.st.borrow().hosts.get(h).and_then(|s| s.host_id)
    }

    /// A peer of `h` was bound to network `n`, or unbound.
    pub fn network_peer(&self, h: HostIx, n: usize, added: bool) {
        self.record(|st| {
            if let Some(hs) = st.hosts.get_mut(h) {
                let c = hs.net_peers.entry(n).or_default();
                *c = if added {
                    c.saturating_add(1)
                } else {
                    c.saturating_sub(1)
                };
            }
        });
    }

    /// Whether `h` has a peer bound to network `n`, and so a route to the
    /// rest of it.
    pub fn on_network(&self, h: HostIx, n: usize) -> bool {
        self.st
            .borrow()
            .hosts
            .get(h)
            .is_some_and(|s| s.net_peers.get(&n).is_some_and(|&c| c > 0))
    }

    pub fn net(&self, h: HostIx, n: usize) -> Option<NetworkId> {
        self.st
            .borrow()
            .hosts
            .get(h)
            .and_then(|s| s.nets.get(n).copied().flatten())
    }

    // --- dials ------------------------------------------------------------

    /// Marks link `l` of `h` as being dialed; false if it already is.
    pub fn start_dial(&self, h: HostIx, l: usize) -> bool {
        self.record(|st| st.hosts.get_mut(h).is_some_and(|s| s.dialing.insert(l)))
    }

    /// A dial finished; logs it when the link's outcome changed.
    pub fn end_dial(&self, h: HostIx, l: usize, result: Result<(), String>) {
        let ok = result.is_ok();
        let changed = self.record(|st| {
            st.hosts.get_mut(h).is_some_and(|s| {
                s.dialing.remove(&l);
                s.dial_ok.insert(l, ok) != Some(ok)
            })
        });
        if changed {
            let to = self.spec.links.get(l).map_or("?", |l| self.name(l.to));
            match result {
                Ok(()) => self.log(self.name(h), format!("dial {to} ok")),
                Err(e) => self.log(self.name(h), format!("dial {to} failed: {e}")),
            }
        }
    }

    // --- faults -------------------------------------------------------------

    /// The run skipped fault `i` of its time-ordered faults
    /// ([`crate::Report::skipped_faults`]).
    pub fn fault_skipped(&self, i: usize) {
        self.record(|st| st.skipped_faults.push(i));
    }

    /// `h` crashed at `ms`.
    pub fn crashed(&self, h: HostIx, ms: u64) {
        self.record(|st| {
            if let Some(s) = st.hosts.get_mut(h) {
                s.stopped.push((s.incarnation, Duration::from_millis(ms)));
                s.retire();
                s.totals.restarts += 1;
                s.down = true;
            }
        });
    }

    /// Whether `h`'s `incarnation` stopped without closing its links: a
    /// crash, an abrupt departure.
    pub fn stopped(&self, h: HostIx, incarnation: u32) -> bool {
        self.st
            .borrow()
            .hosts
            .get(h)
            .is_some_and(|s| s.stopped.iter().any(|&(i, _)| i == incarnation))
    }

    /// `h` restarted.
    pub fn restarted(&self, h: HostIx) {
        self.record(|st| {
            if let Some(s) = st.hosts.get_mut(h) {
                s.down = false;
            }
        });
    }

    /// Whether `h` isn't there at `now`: before its
    /// [`HostSpec::arrive_at`](crate::HostSpec::arrive_at), or after it
    /// departed.
    pub fn is_absent(&self, h: HostIx, now: Duration) -> bool {
        let early = self
            .spec
            .hosts
            .get(h)
            .and_then(|s| s.arrive_at)
            .is_some_and(|at| now < at);
        early || self.departed(h)
    }

    /// Whether `h` is down from a crash it hasn't restarted from.
    pub fn is_down(&self, h: HostIx) -> bool {
        self.st.borrow().hosts.get(h).is_some_and(|s| s.down)
    }

    /// Whether `h` is a hostile host ([`crate::HostClass::Hostile`]).
    pub fn is_hostile(&self, h: HostIx) -> bool {
        self.spec
            .hosts
            .get(h)
            .is_some_and(|s| matches!(s.class, crate::HostClass::Hostile(_)))
    }

    /// When `h` left for good ([`crate::Fault::Depart`]), if it did.
    fn departed_at(&self, h: HostIx) -> Option<Duration> {
        let st = self.st.borrow();
        st.hosts.get(h)?.departed.map(Duration::from_millis)
    }

    /// Whether `h` left for good ([`crate::Fault::Depart`]).
    pub fn departed(&self, h: HostIx) -> bool {
        self.st
            .borrow()
            .hosts
            .get(h)
            .is_some_and(|s| s.departed.is_some())
    }

    /// `h` leaves for good at `ms`; `stopped` when it stops with it (an
    /// abrupt departure), which retires its incarnation without counting
    /// a restart. Every viewer whose last stats sample had `h` as a push
    /// parent loses it ([`World::parent_gone`]).
    pub fn depart(&self, h: HostIx, ms: u64, stopped: bool) {
        self.record(|st| {
            match st.hosts.get_mut(h) {
                Some(s) if s.departed.is_none() => {
                    s.departed = Some(ms);
                    if stopped {
                        s.stopped.push((s.incarnation, Duration::from_millis(ms)));
                        s.retire();
                    }
                }
                _ => return,
            }
            let lost: Vec<ParentLoss> = st
                .hosts
                .iter()
                .enumerate()
                .filter(|&(v, x)| v != h && x.departed.is_none())
                .filter_map(|(v, x)| {
                    let streams = x.parents.iter().filter(|&&p| p == h).count();
                    (streams > 0).then_some(ParentLoss {
                        viewer: v,
                        parent: h,
                        departed_ms: ms,
                        noticed_ms: None,
                        streams,
                    })
                })
                .collect();
            st.parent_losses.extend(lost);
        });
    }

    /// `h` stopped counting on push parent `parent` at `now`: its link to
    /// it closed, or a stats sample named no stream of it. Notes the loss
    /// of a parent that departed, once, and logs it. A `now` before the
    /// departure is a sample answered before it and folded after it, which
    /// already named no stream of the parent: the viewer had let go of it
    /// as it left, and notices it there.
    fn parent_gone(&self, h: HostIx, parent: HostIx, now: u64) {
        let pending = self
            .st
            .borrow()
            .parent_losses
            .iter()
            .any(|l| l.viewer == h && l.parent == parent && l.noticed_ms.is_none());
        if !pending {
            return;
        }
        let after = self.record(|st| {
            let l = st
                .parent_losses
                .iter_mut()
                .find(|l| l.viewer == h && l.parent == parent && l.noticed_ms.is_none())?;
            let noticed = now.max(l.departed_ms);
            l.noticed_ms = Some(noticed);
            Some(noticed - l.departed_ms)
        });
        if let Some(after) = after {
            self.log(
                self.name(h),
                format!("parent lost {} after {after} ms", self.name(parent)),
            );
        }
    }

    /// `h`'s link to `peer` went ([`NodeEvent::PeerRemoved`]).
    ///
    /// [`NodeEvent::PeerRemoved`]: strims_node::NodeEvent::PeerRemoved
    pub fn peer_removed(&self, h: HostIx, peer: Option<HostIx>) {
        if let Some(p) = peer {
            self.parent_gone(h, p, sim_now_ms());
        }
    }

    pub fn set_reading_paused(&self, h: HostIx, paused: bool, now_ms: u64) {
        self.record(|st| {
            if let Some(s) = st.hosts.get_mut(h) {
                s.reading_paused = paused;
                if !paused {
                    s.resumed_ms = now_ms;
                }
            }
        });
    }

    pub fn reading_paused(&self, h: HostIx) -> bool {
        self.st
            .borrow()
            .hosts
            .get(h)
            .is_some_and(|s| s.reading_paused)
    }

    pub fn set_uplink(&self, h: HostIx, rate: u64) {
        self.record(|st| {
            if let Some(s) = st.hosts.get_mut(h) {
                s.uplink = Some(rate);
            }
        });
    }

    pub fn take_uplink(&self, h: HostIx) -> Option<u64> {
        self.record(|st| st.hosts.get_mut(h).and_then(|s| s.uplink.take()))
    }

    pub fn request_connect(&self, from: HostIx, to: HostIx, network: usize) {
        self.record(|st| {
            if let Some(s) = st.hosts.get_mut(from) {
                s.connects.push((to, network));
            }
        });
    }

    pub fn take_connects(&self, h: HostIx) -> Vec<(HostIx, usize)> {
        self.record(|st| {
            st.hosts
                .get_mut(h)
                .map(|s| std::mem::take(&mut s.connects))
                .unwrap_or_default()
        })
    }

    pub fn request_writer_reset(&self, swarm: usize) {
        self.record(|st| st.reset_writer.insert(swarm));
    }

    pub fn take_writer_reset(&self, swarm: usize) -> bool {
        self.record(|st| st.reset_writer.remove(&swarm))
    }

    // --- streams --------------------------------------------------------

    pub fn mark_written(&self, swarm: usize, seqs: std::ops::Range<u64>) {
        self.record(|st| {
            if let Some(w) = st.written.get_mut(swarm) {
                for s in seqs {
                    w.insert(s);
                }
            }
        });
    }

    /// A media chunk of `swarm` opened at `time_ms`: its sequence number,
    /// next after every incarnation's.
    pub fn media_chunk(&self, swarm: usize, time_ms: u64) -> u64 {
        self.record(|st| {
            let Some(Some(log)) = st.media.get_mut(swarm) else {
                return 0;
            };
            let seq = log.times.len() as u64;
            log.times.push(time_ms);
            log.signed.push(None);
            if let Some(w) = st.written.get_mut(swarm) {
                w.insert(seq);
            }
            seq
        })
    }

    /// The start of media swarm `swarm`'s latest GOP at or before stream
    /// offset `offset`, as its writer wrote it.
    pub fn gop_start(&self, swarm: usize, offset: u64) -> Option<u64> {
        let st = self.st.borrow();
        let log = st.media.get(swarm)?.as_ref()?;
        log.gops.iter().rev().find(|&&g| g <= offset).copied()
    }

    /// Notes how viewer `h`'s join rewind of `swarm` went.
    pub fn viewer_rewound(&self, swarm: usize, h: HostIx, r: JoinRewind) {
        self.record(|st| st.viewers.entry((swarm, h)).or_default().rewound(r));
    }

    /// Updates media swarm `swarm`'s log.
    pub fn media_log(&self, swarm: usize, f: impl FnOnce(&mut MediaLog)) {
        self.record(|st| {
            if let Some(Some(log)) = st.media.get_mut(swarm) {
                f(log);
            }
        });
    }

    /// Feeds bytes read at `offset` to a media viewer's parser and stats,
    /// logging as [`World::viewer_data`] does.
    pub fn viewer_media(
        &self,
        swarm: usize,
        h: HostIx,
        parser: &mut MediaParser,
        offset: u64,
        data: &[u8],
    ) {
        let now = sim_now_ms();
        let Some(spec) = self.spec.swarms.get(swarm) else {
            return;
        };
        let chunk = spec.options.chunk_size;
        let every = (spec.rate() as u64 * 10 / chunk.max(1) as u64).max(1);
        let mut lines = Vec::new();
        self.record(|st| {
            let v = st.viewers.entry((swarm, h)).or_default();
            parser.push(self.seed, swarm as u32, chunk, offset, data, |p| {
                let first = v.record(p, now);
                match p {
                    Parsed::Frame(f) if first || f.seq % every == 0 => {
                        let lag = now.saturating_sub(f.time_ms);
                        let what = if first { "first chunk" } else { "chunk" };
                        lines.push(format!("swarm {swarm} {what} {} lag {lag}", f.seq));
                    }
                    Parsed::Bad => lines.push(format!("swarm {swarm} bad chunk")),
                    Parsed::Frame(_) => {}
                }
            });
        });
        for l in lines {
            self.log(self.name(h), l);
        }
    }

    /// The viewer read `n` bytes at stream offset `offset`
    /// ([`ViewerStats::read`]).
    pub fn viewer_read(&self, swarm: usize, h: HostIx, offset: u64, n: usize) {
        let chunk = self
            .spec
            .swarms
            .get(swarm)
            .map_or(1, |s| s.options.chunk_size);
        self.record(|st| {
            st.viewers
                .entry((swarm, h))
                .or_default()
                .read(offset, n, chunk)
        });
    }

    pub fn viewer_start(&self, swarm: usize, h: HostIx) {
        self.record(|st| {
            st.viewers
                .entry((swarm, h))
                .or_default()
                .start(sim_now_ms())
        });
    }

    /// Feeds read bytes to the viewer's parser and stats; logs the first
    /// frame of an incarnation and a progress line every 10 s of stream.
    pub fn viewer_data(&self, swarm: usize, h: HostIx, parser: &mut FrameParser, data: &[u8]) {
        let now = sim_now_ms();
        let every = self.spec.swarms.get(swarm).map_or(1, |s| {
            let per_sec = 1000 / s.write_interval.as_millis().max(1) as u64;
            (per_sec * 10 * s.frames_per_write as u64).max(1)
        });
        let mut lines = Vec::new();
        self.record(|st| {
            let v = st.viewers.entry((swarm, h)).or_default();
            parser.push(self.seed, swarm as u32, data, |p| {
                let first = v.record(p, now);
                match p {
                    Parsed::Frame(f) if first || f.seq % every == 0 => {
                        let lag = now.saturating_sub(f.time_ms);
                        let what = if first { "first frame" } else { "frame" };
                        lines.push(format!("swarm {swarm} {what} {} lag {lag}", f.seq));
                    }
                    Parsed::Bad => lines.push(format!("swarm {swarm} bad frame")),
                    Parsed::Frame(_) => {}
                }
            });
        });
        for l in lines {
            self.log(self.name(h), l);
        }
    }

    pub fn viewer_underrun(&self, swarm: usize, h: HostIx, skipped: u64) {
        self.record(|st| {
            if let Some(v) = st.viewers.get_mut(&(swarm, h)) {
                v.underruns += 1;
                v.skipped_bytes += skipped;
            }
        });
        self.log(
            self.name(h),
            format!("swarm {swarm} underrun skipped {skipped}"),
        );
    }

    pub fn viewer_reset(&self, swarm: usize, h: HostIx) {
        self.record(|st| {
            if let Some(v) = st.viewers.get_mut(&(swarm, h)) {
                v.resets += 1;
                v.reset();
            }
        });
        self.log(self.name(h), format!("swarm {swarm} reset"));
    }

    // --- vpn ----------------------------------------------------------------

    pub fn probe_sent(&self, id: u64, src: HostIx, dst: HostIx) {
        let p = Probe {
            sent_ms: sim_now_ms(),
            src,
            dst,
            delivered: None,
        };
        self.record(|st| st.probes.insert(id, p));
    }

    /// A probe arrived; records it once.
    pub fn probe_delivered(&self, id: u64, hops: usize) -> bool {
        self.record(|st| match st.probes.get_mut(&id) {
            Some(p) if p.delivered.is_none() => {
                p.delivered = Some(hops);
                true
            }
            _ => false,
        })
    }

    /// A peer exchange of `h` with `with` ended.
    pub fn exchange_closed(&self, h: HostIx, with: Option<HostIx>, outcome: &ExchangeOutcome) {
        let name = format!("{outcome:?}");
        let name = name.split('(').next().unwrap_or_default();
        self.record(|st| {
            *st.vpn.exchange_outcomes.entry(name.to_owned()).or_default() += 1;
            let Some(hs) = st.hosts.get_mut(h) else {
                return;
            };
            *hs.totals
                .exchange_outcomes
                .entry(name.to_owned())
                .or_default() += 1;
            if let Some(x) = with {
                let c = hs.exchanges.entry(x).or_default();
                *c = c.wrapping_add(1);
            }
            let early = u64::from(sim_now() < EARLY_OFFERS);
            if name == "Answered" {
                hs.totals.offers_early += early;
            }
            if name == "Rejected"
                && let Some(t) = with.and_then(|x| st.hosts.get_mut(x))
            {
                t.totals.offers_refused += 1;
                t.totals.offers_early += early;
            }
        });
    }

    /// `h`'s pool resolved a swarm's source (`pool-find`).
    pub fn source_resolved(&self, h: HostIx) {
        let now = sim_now_ms();
        self.record(|st| {
            if let Some(hs) = st.hosts.get_mut(h) {
                hs.totals.source_resolved_ms.get_or_insert(now);
            }
        });
    }

    /// A probe of `h`'s pool ended its trial, its link staying (`won`) or
    /// going.
    pub fn pool_trial(&self, h: HostIx, won: bool) {
        self.record(|st| {
            if let Some(hs) = st.hosts.get_mut(h) {
                hs.totals.pool_trials += 1;
                hs.totals.pool_trial_wins += u64::from(won);
            }
        });
    }

    /// `h` made a link (`added`) or lost one.
    pub fn peer_changed(&self, h: HostIx, added: bool) {
        self.record(|st| {
            if let Some(hs) = st.hosts.get_mut(h) {
                let c = if added {
                    &mut hs.totals.peers_added
                } else {
                    &mut hs.totals.peers_removed
                };
                *c += 1;
            }
        });
    }

    /// How many of `h`'s peer exchanges with `with` have ended.
    pub fn exchanges_with(&self, h: HostIx, with: HostIx) -> u32 {
        self.st
            .borrow()
            .hosts
            .get(h)
            .and_then(|s| s.exchanges.get(&with).copied())
            .unwrap_or(0)
    }

    /// A hash table get or peer index search started at `start_ms` ended.
    pub fn lookup_done(&self, start_ms: u64, search: bool, ok: bool) {
        self.record(|st| {
            if search {
                st.vpn.searches += 1;
                st.vpn.searches_ok += u64::from(ok);
            } else {
                st.vpn.gets += 1;
                st.vpn.gets_ok += u64::from(ok);
            }
            st.lookups.push((start_ms, search, ok));
        });
    }

    pub fn with_vpn(&self, f: impl FnOnce(&mut VpnReport)) {
        self.record(|st| f(&mut st.vpn));
    }

    pub fn with_rng<T>(&self, f: impl FnOnce(&mut DetRng) -> T) -> T {
        self.record(|st| f(&mut st.rng))
    }

    // --- samples --------------------------------------------------------

    /// Keeps a snapshot's stats bins and forecast log for the tables
    /// ([`HostReport::node_bins`], [`HostReport::forecasts`]): each snapshot
    /// hands them over once, so every caller of `Node::metrics` passes its
    /// snapshot here.
    pub fn observe_bins(&self, h: HostIx, m: &NodeMetrics) {
        self.observe_logs(h, m, None);
    }

    /// [`World::observe_bins`] of a snapshot of incarnation `inc`, its
    /// first swarm's key the one it registered, or of the current one.
    fn observe_logs(&self, h: HostIx, m: &NodeMetrics, inc: Option<u32>) {
        self.observe_timers(h);
        self.observe_links(h);
        let (Some(width), Some(swarm)) = (self.spec.wire_bins, self.spec.swarms.first()) else {
            return;
        };
        if m.bins.is_empty()
            && m.forecasts.is_empty()
            && m.held.is_empty()
            && m.forecasts_lost == 0
            && m.held_lost == 0
            && m.haves.is_empty()
            && m.haves_lost == 0
            && m.requests.is_empty()
            && m.requests_lost == 0
            && m.seed_decisions.is_empty()
            && m.seed_sends.is_empty()
            && m.seed_log_lost == 0
            && m.path_probes.is_empty()
        {
            return;
        }
        let origin = self.clock_at(h, swarm.start);
        let width = width.max(Duration::from_millis(1)).as_millis() as i64;
        let epoch = self.clock_epoch(h);
        self.record(|st| {
            let ids = &st.ids;
            let Some(hs) = st.hosts.get_mut(h) else {
                return;
            };
            let (key, incarnation) = match inc {
                None => (hs.swarms.first().copied().flatten(), hs.incarnation),
                Some(i) => (hs.first_swarm(i), i),
            };
            for b in &m.bins {
                let Some(sw) = b.swarms.iter().find(|s| Some(s.swarm) == key) else {
                    continue;
                };
                let since = (b.at - origin).as_millis();
                if since < 0 {
                    continue;
                }
                hs.node_bins.push(NodeBinRecord {
                    bin: (since / width) as u64,
                    incarnation,
                    counters: strims_testbed::record::bin_counters(b, sw),
                    waits: strims_testbed::record::bin_waits(sw),
                });
            }
            let host = |id: Option<HostId>| id.and_then(|id| ids.get(&id).copied());
            for f in m.forecasts.iter().filter(|f| Some(f.swarm) == key) {
                hs.forecasts
                    .push(ForecastRecord::of(f.forecast, host(f.peer), epoch));
            }
            for c in m.held.iter().filter(|c| Some(c.swarm) == key) {
                let a = ArrivalHostRecord::of(
                    c.held,
                    host(c.peer),
                    host(c.parent),
                    host(c.asked),
                    epoch,
                );
                hs.held.push((c.bin.base_offset(), a.at));
                hs.arrivals.push(a);
            }
            for x in m.haves.iter().filter(|x| Some(x.swarm) == key) {
                hs.haves
                    .push(HaveHostRecord::of(x.have, host(x.peer), epoch));
            }
            for x in m.requests.iter().filter(|x| Some(x.swarm) == key) {
                hs.requests.push(RequestHostRecord {
                    epoch,
                    peer: host(x.peer),
                    rivals: x.rivals.iter().map(|&w| host(w)).collect(),
                    record: x.record.clone(),
                });
            }
            for x in m.seed_decisions.iter().filter(|x| Some(x.swarm) == key) {
                hs.seed_decisions
                    .push(SeedDecisionHostRecord::of(x.record, host(x.peer), epoch));
            }
            for x in m.seed_sends.iter().filter(|x| Some(x.swarm) == key) {
                hs.seed_sends
                    .push(SeedSendHostRecord::of(x.record, host(x.peer), epoch));
            }
            hs.forecasts_lost += m.forecasts_lost;
            hs.held_lost += m.held_lost;
            hs.haves_lost += m.haves_lost;
            hs.requests_lost += m.requests_lost;
            hs.seed_log_lost += m.seed_log_lost;
            for x in &m.path_probes {
                hs.path_probes
                    .push(PathProbeHostRecord::of(x.record, host(Some(x.peer)), epoch));
            }
        });
    }

    /// Host `h`'s link log ([`Scenario::link_log`]), if it keeps one.
    pub(crate) fn link_log(&self, h: HostIx) -> Option<&LinkLog> {
        self.link_logs.get(h).and_then(Option::as_ref)
    }

    /// Takes what host `h`'s link log made since the last take into its
    /// records ([`HostReport::link_rows`]), each link by the host at its
    /// other end.
    fn observe_links(&self, h: HostIx) {
        let Some(log) = self.link_log(h) else {
            return;
        };
        let rows = log.take();
        // A link with an infrastructure host (the signalling relay) at
        // either end is none of the testbed's nodes' links to each other:
        // its rows go, the relay's own with them.
        let node = |x: HostIx| {
            self.spec
                .hosts
                .get(x)
                .is_some_and(|s| s.class != crate::HostClass::Infra)
        };
        if !node(h) {
            return;
        }
        self.record(|st| {
            let ids = &st.ids;
            let Some(hs) = st.hosts.get_mut(h) else {
                return;
            };
            for l in &rows.links {
                if let Some(&peer) = ids.get(&l.peer)
                    && node(peer)
                {
                    hs.link_keys.insert(
                        l.link,
                        LinkHostKey {
                            peer,
                            link: l.ordinal,
                            kind: l.kind,
                        },
                    );
                }
            }
            let keys = &hs.link_keys;
            hs.link_rows.extend(
                &rows.writes,
                &rows.reads,
                &rows.samples,
                |l| keys.get(&l).copied(),
                crate::wan::sim_time(std::time::Duration::ZERO),
            );
            hs.link_log_lost += rows.lost;
        });
    }

    /// Host `h`'s timer log ([`Scenario::timer_log`]), if it keeps one.
    pub(crate) fn timer_log(&self, h: HostIx) -> Option<&TimerLog> {
        self.timer_logs.get(h).and_then(Option::as_ref)
    }

    /// Takes what host `h`'s timer log kept since the last take into its
    /// records ([`HostReport::timers`]).
    fn observe_timers(&self, h: HostIx) {
        let Some(log) = self.timer_log(h) else {
            return;
        };
        let epoch = self.clock_epoch(h);
        self.record(|st| {
            let (rows, lost) = log.take();
            if let Some(hs) = st.hosts.get_mut(h) {
                hs.timers
                    .extend(rows.into_iter().map(|r| TimerHostRecord::of(r, epoch)));
                hs.timer_context = Some(log.context());
                hs.timers_lost += lost;
            }
        });
    }

    /// Keeps the last snapshots of the nodes whose task went since the
    /// last call ([`NodeConfig::last_metrics`]) as a stats sample at `at`:
    /// the logs ([`World::observe_bins`]; not the bins: a departed host's
    /// end at its last sample), the counters ([`HostStats`]) and the
    /// metrics its incarnation's totals take. A crash's, taken as it drops
    /// the node, before the host's incarnation retires, at `at`; and once
    /// the run `ended` (the simulation dropped every node), those of the
    /// hosts that departed, which no sample asked since they left, each at
    /// its departure. A departed host's snapshot, its swarms left and its
    /// links closed as it went ([`crate::Fault::Depart`]), takes no meter
    /// sample and adds no link time: it adds the counters its departure
    /// carried past its last sample, closing its links among them. The
    /// others' ran to the final sample, and what came past it is left out.
    /// `wan` is the run's scheduler, which the caller may hold locked.
    pub(crate) fn observe_stopped(
        &self,
        at: Duration,
        ended: bool,
        wan: Option<&crate::wan::Scheduler>,
    ) {
        let stopped: Vec<(HostIx, NodeMetrics)> = self.stopped_rx.try_iter().collect();
        for (h, mut m) in stopped {
            let at = match (ended, self.departed_at(h)) {
                (false, _) => at,
                (true, Some(d)) => d,
                (true, None) => continue,
            };
            m.bins.clear();
            self.observe_bins(h, &m);
            let answer = Answer::of(wan, h, at);
            let log = wan.map_or(&[][..], |s| s.competing_log(h));
            let live: Vec<bool> = self
                .spec
                .swarms
                .iter()
                .map(|s| at >= s.start && at <= s.stop)
                .collect();
            self.record(|st| {
                let ids = &st.ids;
                let Some(hs) = st.hosts.get_mut(h) else {
                    return;
                };
                let swarms = std::mem::take(&mut hs.swarms);
                let hostile = |id: &HostId| ids.get(id).is_some_and(|&p| self.is_hostile(p));
                hs.stats
                    .observe(&m, &swarms, &live, self.clock_at(h, at), answer, hostile);
                if let Some(spec) = self.spec.hosts.get(h) {
                    hs.stats
                        .gate(at, |from, to| crate::report::available(spec, log, from, to));
                }
                hs.swarms = swarms;
            });
            self.store_metrics(h, m);
        }
    }

    /// The meter's truth for host `h` now ([`crate::report::upload_truth`]),
    /// from its meter samples so far and its competing uploads' log: what
    /// the live oracle tells it.
    pub fn upload_truth(&self, h: HostIx) -> Option<u64> {
        let spec = self.spec.hosts.get(h)?;
        let wan = self.wan.lock();
        let log = wan.as_ref().map_or(&[][..], |s| s.competing_log(h));
        let st = self.st.borrow();
        let last = st.hosts.get(h).and_then(|hs| hs.stats.last_meter());
        crate::report::upload_truth(spec, last, log, sim_now())
    }

    /// What the live oracle tells host `h` now: the meter's truth
    /// ([`upload_truth`](World::upload_truth)), or its host's ideal figure
    /// ([`HostSpec::upload_ideal`](crate::HostSpec::upload_ideal)).
    fn told_upload(&self, h: HostIx) -> Option<u64> {
        let spec = self.spec.hosts.get(h)?;
        let Some(ideal) = spec.upload_ideal else {
            return self.upload_truth(h);
        };
        let now = sim_now();
        let sharers = match ideal {
            UploadIdeal::Full => 1,
            UploadIdeal::Half => {
                let wan = self.wan.lock();
                1 + wan.as_ref().map_or(0, |s| s.competing_sending(h, now))
            }
        };
        let st = self.st.borrow();
        let last = st.hosts.get(h).and_then(|hs| hs.stats.last_meter());
        crate::report::ideal_upload(spec, last, sharers as u64, now)
    }

    /// The live oracle as a stats sample of host `h` is asked for: what it
    /// tells the node now, ahead of the sample, which records it
    /// (its own truth is read at its answer); `None` for a host it doesn't
    /// tell.
    pub fn oracle(&self, h: HostIx) -> Option<u64> {
        if !self.spec.hosts.get(h)?.upload_capacity_live {
            return None;
        }
        let told = self.told_upload(h)?;
        self.record(|st| {
            if let Some(hs) = st.hosts.get_mut(h) {
                hs.stats.told(told);
            }
        });
        Some(told)
    }

    pub fn store_metrics(&self, h: HostIx, m: NodeMetrics) {
        self.record(|st| {
            if let Some(s) = st.hosts.get_mut(h) {
                s.last = Some(m);
            }
        });
    }

    /// The node's key for each scenario swarm.
    /// Where `h` is the first swarm's seed and the scenario pins its
    /// allocation ([`Scenario::seed_pin`]): the swarm's key, and per stream
    /// the host ids of the pinned viewers' current incarnations, those
    /// that have one.
    pub fn seed_pin(&self, h: HostIx) -> Option<(SwarmKey, Vec<Vec<HostId>>)> {
        let pin = self.spec.seed_pin.as_ref().filter(|p| p.case.is_some())?;
        if self.spec.swarms.first()?.seed != h {
            return None;
        }
        let key = self.swarm_keys(h).first().copied().flatten()?;
        let ids = pin
            .hosts
            .iter()
            .map(|vs| vs.iter().filter_map(|&v| self.host_id(v)).collect())
            .collect();
        Some((key, ids))
    }

    pub fn swarm_keys(&self, h: HostIx) -> Vec<Option<SwarmKey>> {
        self.st
            .borrow()
            .hosts
            .get(h)
            .map(|s| s.swarms.clone())
            .unwrap_or_default()
    }

    /// Host `h`'s answer to a stats sample's ask, as it comes now
    /// (`control::sample`).
    pub(crate) fn answer(&self, h: HostIx) -> Answer {
        Answer::of(self.wan.lock().as_ref(), h, sim_now())
    }

    /// Folds a stats sample of `h` into its [`HostStats`] and checks the
    /// runner invariants (see [`crate::Invariants`]). Each broken invariant
    /// is logged once per host. What it records of the sample is stamped
    /// with its `answer`'s time, its meter sample's truth read there
    /// ([`HostStats::gate`]), however much later the controller folds it.
    /// `inc` is the incarnation the sample asked; an answer that comes
    /// after that incarnation's last snapshot keeps only its logs, and the
    /// call says it folded no sample: the incarnation stopped before the
    /// fold, or the host departed by the answer's time (its final
    /// snapshot, folded as the run ends, is stamped at the departure). The
    /// snapshot's counters, cumulative, hold the answer's, and a sample
    /// stamped before the snapshot's would follow it, into the host's next
    /// incarnation if it had one.
    pub fn observe_stats(&self, h: HostIx, m: &NodeMetrics, answer: Answer, inc: u32) -> bool {
        let now = answer.at;
        self.take_checks();
        self.take_decisions();
        let late = (self.st.borrow().hosts.get(h)).is_some_and(|hs| hs.sampled_out(inc, now));
        if late {
            self.observe_logs(h, m, Some(inc));
            self.take_parents();
            return false;
        }
        self.observe_bins(h, m);
        self.take_parents();
        if self.spec.departures.is_some() {
            self.observe_parents(h, m, ms_of(now));
        }
        let inv = &self.spec.invariants;
        let mut found = Vec::new();
        let wan = self.wan.lock();
        let log = wan.as_ref().map_or(&[][..], |s| s.competing_log(h));
        self.record(|st| {
            let ids = &st.ids;
            let Some(hs) = st.hosts.get_mut(h) else {
                return;
            };
            let swarms = std::mem::take(&mut hs.swarms);
            let live: Vec<bool> = self
                .spec
                .swarms
                .iter()
                .map(|s| now >= s.start && now <= s.stop)
                .collect();
            let hostile = |id: &HostId| ids.get(id).is_some_and(|&p| self.is_hostile(p));
            let g = hs
                .stats
                .observe(m, &swarms, &live, self.clock_at(h, now), answer, hostile);
            if let Some(spec) = self.spec.hosts.get(h) {
                hs.stats.gate(now, |from, to| {
                    crate::report::available(spec, log, from, to)
                });
            }
            let linked = m.links.iter().filter_map(|l| l.host_id);
            let mut ns: Vec<HostIx> = linked.filter_map(|id| st.ids.get(&id).copied()).collect();
            ns.sort_unstable();
            ns.dedup();
            hs.neighbours.push((now, ns));
            if self.spec.transfer_samples {
                for (s, key) in swarms.iter().enumerate() {
                    let index = |id: &HostId| st.ids.get(id).copied();
                    if let Some(key) = key
                        && let Some(t) = TransferSample::of(m, *key, index)
                    {
                        hs.transfers.push((now, s, t));
                    }
                }
            }
            for (s, key) in swarms.iter().enumerate() {
                let Some(info) = m
                    .runner
                    .swarms
                    .iter()
                    .find(|sw| Some(sw.swarm) == *key)
                    .and_then(|sw| sw.seed_allocation.clone())
                else {
                    continue;
                };
                let hosts = info
                    .neighbours
                    .iter()
                    .map(|n| st.ids.get(&n.host_id).copied())
                    .collect();
                hs.seed_allocs
                    .push((now, s, crate::seed_alloc::AllocSample { info, hosts }));
            }
            hs.swarms = swarms;
            let mut check = |kind: &'static str, broken: bool, what: String| {
                if broken && hs.broken.insert(kind) {
                    found.push(what);
                }
            };
            // The queue stats are the legacy controller's: another keeps
            // none to check.
            if let (Some(max), Some(queued), Some(drops)) =
                (inv.max_data_queue, g.queued_data, g.queue_drops)
            {
                check(
                    "data queue",
                    queued > max,
                    format!("a data queue holds {queued} chunks, above {max}"),
                );
                check(
                    "queue drops",
                    drops > 0,
                    format!("{drops} requests or pushes refused on a full queue"),
                );
            }
            if let Some(max) = inv.max_pending_requests {
                check(
                    "request deadlines",
                    g.pending_requests > max,
                    format!(
                        "a channel tracks {} request deadlines, above {max}",
                        g.pending_requests
                    ),
                );
            }
            if inv.clean_input {
                check(
                    "invalid data",
                    g.invalid > 0,
                    format!("{} data or chunks failed verification", g.invalid),
                );
                check(
                    "rejected input",
                    g.rejected > 0,
                    format!("{} ppspp messages rejected as invalid", g.rejected),
                );
                check(
                    "vpn bad input",
                    g.vpn_bad_input > 0,
                    format!("{} bad vpn frames", g.vpn_bad_input),
                );
            }
        });
        let at = ms_of(now);
        for f in found {
            let f = format!("{} {f}", self.name(h));
            self.log("invariant", &f);
            self.record(|st| st.violations.push((at, f)));
        }
        true
    }

    /// Hands what the nodes' parent and decision logs sent to the loop
    /// analysis ([`Scenario::loops`], [`crate::loops`]), in the order they
    /// sent it: each entry of the incarnation's first swarm, its hosts
    /// named by index and its times as run time; a host's entries count
    /// as its current ones while its incarnation runs.
    pub(crate) fn take_loops(&self) {
        if !self.spec.loops {
            return;
        }
        let entries: Vec<(HostIx, u32, LoopEntry)> = self.loops_rx.try_iter().collect();
        let viewers = self.spec.swarms.first().map_or(&[][..], |s| &s.viewers);
        self.record(|st| {
            let Some(mut l) = st.loops.take() else {
                return;
            };
            {
                let st = &*st;
                let live = |x: HostIx, inc: u32| live_incarnation(st, x, inc);
                for (h, inc, e) in entries {
                    let key = st.hosts.get(h).and_then(|hs| hs.first_swarm(inc));
                    let named = |id: Option<HostId>| id.and_then(|id| st.ids.get(&id).copied());
                    match e {
                        LoopEntry::Parent(p) if key == Some(p.swarm) => {
                            l.parent(h, inc, p.stream, named(p.parent));
                        }
                        LoopEntry::Decision(d) if key.is_some() && d.swarm == key => {
                            let t = (d.at - self.clock_epoch(h)).to_std().unwrap_or_default();
                            let honest = viewers.contains(&h) && !self.is_hostile(h);
                            match crate::loops::Decision::of(&d.kind, named(d.peer)) {
                                Some((stream, Some(dec))) => {
                                    l.decision(h, stream, dec, t, honest, &live);
                                }
                                Some((_, None)) => l.unnamed(
                                    honest,
                                    matches!(
                                        d.kind,
                                        strims_ppspp::TapKind::ParentChoice { choice, .. }
                                            if choice.action == strims_ppspp::ParentAction::Graft
                                    ),
                                ),
                                None => {}
                            }
                        }
                        LoopEntry::Lost(n) => l.lost(n),
                        _ => {}
                    }
                }
            }
            st.loops = Some(l);
        });
    }

    /// With [`Scenario::loops`], one stats round of the loop analysis
    /// ([`crate::loops::Loops::round`]): from
    /// [`LOOP_WARM`](crate::loops::LOOP_WARM) after the first swarm's
    /// start, the loops its honest viewers' chains run into now.
    pub(crate) fn loops_round(&self) {
        if !self.spec.loops {
            return;
        }
        self.take_loops();
        let Some(sw) = self.spec.swarms.first() else {
            return;
        };
        let now = sim_now();
        if now < sw.start + crate::loops::LOOP_WARM {
            return;
        }
        let streams = u16::try_from(sw.options.stream_count.max(1)).unwrap_or(u16::MAX);
        let viewers: Vec<HostIx> = sw
            .viewers
            .iter()
            .copied()
            .filter(|&v| !self.is_hostile(v))
            .collect();
        self.record(|st| {
            let Some(mut l) = st.loops.take() else {
                return;
            };
            {
                let st = &*st;
                l.round(now, &viewers, streams, &|x, inc| {
                    live_incarnation(st, x, inc)
                });
            }
            st.loops = Some(l);
        });
    }

    /// Moves what the nodes' parent sinks sent into the records: the
    /// changes, and each host's count of those its logs' caps left out
    /// ([`HostState::parents_lost`]).
    pub(crate) fn take_parents(&self) {
        self.record(|st| {
            for (h, inc, e) in self.parent_rx.try_iter() {
                match e {
                    ParentLogEntry::Change(p) => st.parents.push((h, inc, p)),
                    ParentLogEntry::Lost(n) => {
                        if let Some(hs) = st.hosts.get_mut(h) {
                            hs.parents_lost += n;
                        }
                    }
                }
            }
        });
    }

    /// Moves what the nodes' decision logs sent into the records: the
    /// parent checks, and each host's count of the tap events its buffers
    /// left out ([`HostState::parent_checks_lost`]).
    pub(crate) fn take_checks(&self) {
        self.record(|st| {
            for (h, inc, e) in self.checks_rx.try_iter() {
                match e {
                    DecisionLogEntry::Decision(d) => st.checks.push((h, inc, d)),
                    DecisionLogEntry::Lost(n) => {
                        if let Some(hs) = st.hosts.get_mut(h) {
                            hs.parent_checks_lost += n;
                        }
                    }
                }
            }
        });
    }

    /// Writes what the nodes' decision logs sent into the `decisions` table
    /// ([`crate::decisions::Writer`]): each decision in run time, its hosts
    /// named by index and its swarm by the scenario's; and counts each
    /// host's tap events its buffers left out
    /// ([`HostState::decisions_lost`]).
    pub(crate) fn take_decisions(&self) {
        let mut table = self.decisions.borrow_mut();
        let Some(table) = table.as_mut() else {
            return;
        };
        let Ok(table) = table else {
            // A table that couldn't be made fails the run at its end
            // ([`World::finish_decisions`]).
            self.decisions_rx.try_iter().for_each(drop);
            return;
        };
        self.record(|st| {
            for (h, inc, e) in self.decisions_rx.try_iter() {
                let d = match e {
                    DecisionLogEntry::Decision(d) => d,
                    DecisionLogEntry::Lost(n) => {
                        if let Some(hs) = st.hosts.get_mut(h) {
                            hs.decisions_lost += n;
                        }
                        continue;
                    }
                };
                let named = |id: Option<HostId>| id.and_then(|id| st.ids.get(&id).copied());
                let swarm = st.hosts.get(h).and_then(|hs| {
                    let keys = hs.swarm_keys_of(inc)?;
                    keys.iter().position(|&k| k.is_some() && k == d.swarm)
                });
                let streams = swarm
                    .and_then(|i| self.spec.swarms.get(i))
                    .map_or(1, |s| s.options.stream_count.max(1));
                let epoch = self.clock_epoch(h);
                let r = DecisionRecord {
                    at: (d.at - epoch).to_std().unwrap_or_default(),
                    node: h,
                    swarm,
                    streams,
                    peer: named(d.peer),
                    runner_up: named(d.runner_up),
                    parent: named(d.parent),
                    epoch,
                    kind: d.kind,
                };
                table.write(&r);
            }
        });
    }

    /// Writes the `decisions` table's last rows and its schema, once the
    /// last decisions are taken: the first failure to make or write it.
    pub(crate) fn finish_decisions(&self) -> Result<(), String> {
        match self.decisions.borrow_mut().take() {
            Some(table) => table?.finish(),
            None => Ok(()),
        }
    }

    /// Every node's parent checks of the first scenario swarm
    /// ([`crate::Report::parent_checks`]), in run time, its peers named by
    /// index.
    pub fn parent_checks(&self) -> Vec<ParentCheckRecord> {
        self.take_checks();
        let st = self.st.borrow();
        let named = |id: Option<HostId>| id.and_then(|id| st.ids.get(&id).copied());
        let mut out: Vec<ParentCheckRecord> = st
            .checks
            .iter()
            .filter_map(|&(h, inc, d)| {
                let hs = st.hosts.get(h)?;
                let key = hs.first_swarm(inc)?;
                if Some(key) != d.swarm {
                    return None;
                }
                let strims_ppspp::TapKind::ParentChoice { stream, choice } = d.kind else {
                    return None;
                };
                let at = (d.at - self.clock_epoch(h)).to_std().unwrap_or_default();
                let hosts = [named(d.peer), named(d.runner_up), named(d.parent)];
                Some(ParentCheckRecord::of(at, h, stream, &choice, hosts))
            })
            .collect();
        out.sort_by_key(|r| (r.at, r.node, r.stream));
        out
    }

    /// Every node's parent changes of the first scenario swarm
    /// ([`crate::Report::parent_changes`]), in run time: those its parent
    /// log gave, and at each stop of an incarnation that didn't close its
    /// links, the loss of the parents it had then.
    pub fn parent_changes(&self) -> Vec<ParentRecord> {
        self.take_parents();
        let st = self.st.borrow();
        let mut by_host: BTreeMap<HostIx, Vec<(u32, ParentInfo)>> = BTreeMap::new();
        for &(h, inc, p) in &st.parents {
            by_host.entry(h).or_default().push((inc, p));
        }
        let mut out = Vec::new();
        for (h, hs) in st.hosts.iter().enumerate() {
            let epoch = self.clock_epoch(h);
            let mut open: BTreeMap<u16, HostIx> = BTreeMap::new();
            let (mut inc, mut last) = (0, Duration::ZERO);
            // An incarnation's parents are lost where it stopped (in the
            // fault's ms, not before its own last change).
            let stop = |inc: u32, last: Duration, open: &mut BTreeMap<u16, HostIx>| {
                let open = std::mem::take(open);
                let at = hs.stopped.iter().find(|&&(i, _)| i == inc);
                let Some(at) = at.map(|&(_, at)| at.max(last)) else {
                    return Vec::new();
                };
                open.into_keys()
                    .map(|stream| ParentRecord {
                        at,
                        node: h,
                        stream,
                        parent: None,
                        why: strims_ppspp::ParentWhy::Lost,
                    })
                    .collect()
            };
            for &(i, p) in by_host.get(&h).into_iter().flatten() {
                if hs.first_swarm(i) != Some(p.swarm) {
                    continue;
                }
                if i != inc {
                    out.extend(stop(inc, last, &mut open));
                    inc = i;
                }
                let parent = p.parent.and_then(|id| st.ids.get(&id).copied());
                match parent {
                    Some(x) => open.insert(p.stream, x),
                    None => open.remove(&p.stream),
                };
                last = (p.at - epoch).to_std().unwrap_or_default();
                out.push(ParentRecord {
                    at: last,
                    node: h,
                    stream: p.stream,
                    parent,
                    why: p.why,
                });
            }
            out.extend(stop(inc, last, &mut open));
        }
        out.sort_by_key(|r| r.at);
        out
    }

    /// Keeps the push parents of `h`'s first scenario swarm from a stats
    /// sample answered at `now` (ms of run time) ([`HostState::parents`]),
    /// and notes the departed ones it no longer has ([`World::parent_gone`]).
    fn observe_parents(&self, h: HostIx, m: &NodeMetrics, now: u64) {
        let gone = self.record(|st| {
            let ids = &st.ids;
            let hs = st.hosts.get_mut(h)?;
            let key = hs.swarms.first().copied().flatten()?;
            let parents: Vec<HostIx> = m
                .runner
                .swarms
                .iter()
                .find(|s| s.swarm == key)
                .map(|s| {
                    s.parent_hosts
                        .iter()
                        .filter_map(|p| p.as_ref().and_then(|id| ids.get(id).copied()))
                        .collect()
                })
                .unwrap_or_default();
            let gone: Vec<HostIx> = hs
                .parents
                .iter()
                .copied()
                .filter(|p| !parents.contains(p))
                .collect();
            hs.parents = parents;
            Some(gone)
        });
        for p in gone.unwrap_or_default() {
            self.parent_gone(h, p, now);
        }
    }

    /// Samples the heap and checks the invariants (see
    /// [`crate::Invariants`]).
    pub fn check_invariants(&self) {
        let now = sim_now_ms();
        let inv = &self.spec.invariants;
        let mut found = Vec::new();
        if let Some(c) = self.memory {
            let live = c.live();
            self.record(|st| st.memory_samples.push((now, live)));
            if let Some(max) = inv.max_heap
                && c.peak() > 0
                && live > max
            {
                found.push(format!("live heap {live} above {max}"));
            }
        }
        let in_window = inv.progress.iter().any(|&(a, b)| {
            let (a, b) = (a.as_millis() as u64, b.as_millis() as u64);
            (a..b).contains(&now)
        });
        self.record(|st| {
            for (&(swarm, h), v) in &st.viewers {
                let before = st.progress.insert((swarm, h), v.frames);
                let Some(hs) = st.hosts.get(h) else {
                    continue;
                };
                let settled = v
                    .joins
                    .last()
                    .is_some_and(|j| now.saturating_sub(j.start_ms) > 10_000)
                    && now.saturating_sub(hs.resumed_ms) > 10_000;
                if in_window
                    && !self.is_hostile(h)
                    && hs.node.is_some()
                    && hs.departed.is_none()
                    && !hs.reading_paused
                    && settled
                    && before.is_some_and(|b| b >= v.frames)
                {
                    found.push(format!(
                        "{} read nothing new from swarm {swarm}",
                        self.name(h)
                    ));
                }
            }
        });
        for f in found {
            self.log("invariant", &f);
            self.record(|st| st.violations.push((now, f)));
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)]

    use rand_core::Rng;

    use super::*;
    use crate::skew::ClockSkew;
    use crate::spec::{HostSet, SwarmSpec, Transport};
    use crate::wan::SctpProfile;

    /// A seed and a viewer of a hybrid swarm live from 1 s to 60 s, the
    /// viewer's first incarnation registered with it.
    fn viewer_world() -> (World, SwarmKey) {
        let mut s = Scenario::new("fold");
        let seed = s.host("seed", None);
        let vs = s.hosts("v", 1, None);
        s.link(vs[0], seed, Transport::Tcp);
        s.swarm(SwarmSpec::live(
            seed,
            vs,
            1024,
            Duration::from_secs(1),
            Duration::from_secs(60),
        ));
        let w = World::new(s, 1, None, None);
        let key = SwarmKey::default();
        w.begin_incarnation(1);
        w.register_swarms(1, &[Some(key)]);
        (w, key)
    }

    /// A node's snapshot with `written` bytes written, in a hybrid swarm
    /// `key`, so its sample takes a meter sample.
    fn snapshot(key: SwarmKey, written: u64) -> NodeMetrics {
        let mut m = NodeMetrics::default();
        m.driver.bytes_written = written;
        m.runner.swarms.push(strims_node::SwarmInfo {
            swarm: key,
            id: strims_node::SwarmId::new(&[1]),
            label: String::new(),
            channels: 0,
            store: strims_node::StoreInfo {
                ready: true,
                tail: strims_binmap::Bin(0),
                next: strims_binmap::Bin(0),
                window: 0,
                readable_seq: 0,
            },
            uplink: Some(strims_ppspp::UplinkReadings::default()),
            scheduler: None,
            push: Some(strims_ppspp::PushStats {
                mode: strims_ppspp::PushMode::Hybrid,
                ..Default::default()
            }),
            parent_hosts: Vec::new(),
            seed_allocation: None,
            readers: 0,
            readers_waiting: 0,
            publishers: 0,
            upload_bytes: 0,
            stream_rate: 0,
        });
        m
    }

    fn answer(at: Duration) -> Answer {
        Answer {
            at,
            ..Answer::default()
        }
    }

    fn meter_times(w: &World, h: HostIx) -> Vec<Duration> {
        let r = w.st.borrow().hosts[h].report();
        r.runner.meter.iter().map(|m| m.t).collect()
    }

    /// A crash that lands between a host's answer and its fold (a host
    /// before it in host order answering later), alone and with a restart
    /// before the fold: the crash's snapshot is its incarnation's last
    /// sample, and the answer, folded after it, is no sample, of the dead
    /// incarnation or of the next, nor its metrics the host's last.
    #[test]
    fn an_answer_folded_after_its_hosts_crash_is_no_sample() {
        let ms = Duration::from_millis;
        for restart in [false, true] {
            let (w, key) = viewer_world();
            crate::control::fold(&w, 1, 1, snapshot(key, 100), answer(ms(2000)), true, false);
            let late = snapshot(key, 200);
            let _ = w.stopped_tx.send((1, snapshot(key, 300)));
            w.observe_stopped(ms(3004), false, None);
            w.crashed(1, 3004);
            if restart {
                w.restarted(1);
                w.begin_incarnation(1);
                w.register_swarms(1, &[Some(key)]);
            }
            crate::control::fold(&w, 1, 1, late, answer(ms(3000)), true, false);
            assert_eq!(
                meter_times(&w, 1),
                [ms(2000), ms(3004)],
                "restart {restart}"
            );
            let st = w.st.borrow();
            assert!(st.hosts[1].last.is_none(), "restart {restart}");
            assert_eq!(st.hosts[1].report().uploaded, 300, "restart {restart}");
        }
    }

    /// A host that departed gracefully, its node dropped as the run ends:
    /// its last snapshot is a sample at its departure, and an answer that
    /// came after it left is none. A snapshot still in its hybrid swarm
    /// takes a meter sample there; one that left it, as a departure does,
    /// takes none, and its counters all the same.
    #[test]
    fn a_departed_hosts_last_sample_is_at_its_departure() {
        let ms = Duration::from_millis;
        for held in [true, false] {
            let (w, key) = viewer_world();
            crate::control::fold(&w, 1, 1, snapshot(key, 100), answer(ms(2000)), true, false);
            w.depart(1, 2500, false);
            crate::control::fold(&w, 1, 1, snapshot(key, 150), answer(ms(2600)), true, false);
            let mut last = snapshot(key, 200);
            if !held {
                last.runner.swarms.clear();
            }
            let _ = w.stopped_tx.send((1, last));
            w.observe_stopped(ms(9000), true, None);
            let meter: &[Duration] = if held {
                &[ms(2000), ms(2500)]
            } else {
                &[ms(2000)]
            };
            assert_eq!(meter_times(&w, 1), meter, "held {held}");
            assert_eq!(w.st.borrow().hosts[1].report().uploaded, 200, "held {held}");
        }
    }

    /// Every node's config names the scenario's swarm controller
    /// (`STRIMS_SIM_CONTROLLER`), the legacy one by default.
    #[test]
    fn every_node_runs_the_scenarios_controller() {
        use strims_ppspp::SwarmControllerKind;
        let (w, _) = viewer_world();
        assert_eq!(w.spec.controller, SwarmControllerKind::LEGACY);
        for name in strims_ppspp::swarm_controller::registry::names() {
            let kind = SwarmControllerKind::from_name(name);
            assert!(kind.is_some(), "{name}");
            let (mut w, _) = viewer_world();
            w.spec.controller = kind.unwrap_or_default();
            // The node's config reads its address from the simulation.
            let w = std::rc::Rc::new(w);
            let got = std::rc::Rc::new(RefCell::new(Vec::new()));
            let mut sim = turmoil::Builder::new().build();
            for h in 0..w.spec.hosts.len() {
                let (wc, out) = (w.clone(), got.clone());
                sim.client(w.name(h).to_owned(), async move {
                    let c = wc.node_config(h, 1).map(|c| c.swarm_controller);
                    out.borrow_mut().push(c);
                    Ok(())
                });
            }
            let _ = sim.run();
            assert_eq!(*got.borrow(), vec![kind; w.spec.hosts.len()], "{name}");
        }
    }

    /// A run without tables still takes each node's last snapshot: a host
    /// that departed gracefully, an answer folded after it left dropped,
    /// keeps the counters its departure snapshot holds.
    #[test]
    fn a_rows_only_run_keeps_a_departed_hosts_last_counters() {
        let ms = Duration::from_millis;
        let (w, key) = viewer_world();
        assert!(w.spec.wire_bins.is_none());
        // The node's config reads its address from the simulation.
        let w = std::rc::Rc::new(w);
        let got = std::rc::Rc::new(RefCell::new(None));
        let mut sim = turmoil::Builder::new().build();
        let (wc, out) = (w.clone(), got.clone());
        sim.client(w.name(1).to_owned(), async move {
            *out.borrow_mut() = wc.node_config(1, 1).and_then(|c| c.last_metrics);
            Ok(())
        });
        let _ = sim.run();
        drop(sim);
        let sink = got.borrow_mut().take();
        assert!(sink.is_some(), "a rows-only node's last snapshot sink");
        crate::control::fold(&w, 1, 1, snapshot(key, 100), answer(ms(2000)), true, false);
        w.depart(1, 2500, false);
        crate::control::fold(&w, 1, 1, snapshot(key, 150), answer(ms(2600)), true, false);
        let mut last = snapshot(key, 200);
        last.runner.swarms.clear();
        if let Some(sink) = sink {
            (sink.0)(last);
        }
        w.observe_stopped(ms(9000), true, None);
        assert_eq!(w.st.borrow().hosts[1].report().uploaded, 200);
    }

    /// A viewer's sample answered before its parent departed and folded
    /// after it, already without the parent: the loss is noticed at the
    /// departure, never before it.
    #[test]
    fn a_parent_loss_is_never_noticed_before_its_departure() {
        let (w, _) = viewer_world();
        w.record(|st| {
            st.parent_losses.push(ParentLoss {
                viewer: 1,
                parent: 0,
                departed_ms: 3004,
                noticed_ms: None,
                streams: 1,
            });
        });
        w.parent_gone(1, 0, 3000);
        assert_eq!(w.st.borrow().parent_losses[0].noticed_ms, Some(3004));
    }

    fn world(phase: Option<Duration>, seed: u64) -> World {
        let mut s = Scenario::new("epoch");
        let host = s.host("seed", None);
        let vs = s.hosts("v", 3, None);
        for &v in &vs {
            s.link(v, host, Transport::Tcp);
        }
        s.swarm(SwarmSpec::live(
            host,
            vs,
            1024,
            Duration::from_secs(5),
            Duration::from_secs(10),
        ));
        s.epoch_phase = phase;
        World::new(s, seed, None, None)
    }

    /// A timer log naming a host the run lacks (`STRIMS_SIM_TIMER_LOG=
    /// hosts:99` on a 4-host run) fails the run, where it would keep no
    /// log and write its table empty.
    #[test]
    #[should_panic(
        expected = "Scenario::timer_log hosts:99: no host 99, the run's hosts being 0 to 3"
    )]
    fn the_world_refuses_a_log_of_a_host_it_lacks() {
        let mut s = crate::calibration::calibration_star(
            &crate::calibration::Calibration::from_knobs(|_| None),
        );
        assert_eq!(s.hosts.len(), 4);
        s.wire_bins = Some(Duration::from_millis(100));
        s.timer_log = HostSet::parse("hosts:99").ok().flatten();
        World::new(s, 1, None, None);
    }

    fn browsers(skew: ClockSkew, stack: Option<SctpProfile>, draws: bool, seed: u64) -> World {
        let mut c = crate::calibration::Calibration::from_knobs(|_| None);
        c.window = true;
        let mut s = crate::calibration::calibration_star(&c);
        s.over_webrtc(&[stack]);
        s.clock_skew = skew;
        s.link_setup_draws = draws;
        World::new(s, seed, None, None)
    }

    /// Browsers draw their link setups after the epoch phase: one
    /// metronome phase for all when the clocks are shared, one each when
    /// they are skewed, every one within the period, and a stream each; a
    /// seed repeats them and seeds differ. The relay (native), a run of
    /// str0m hosts (over UDP and over str0m's SCTP) and a run with the
    /// draws off draw nothing: the
    /// controller's rng goes on as without them.
    #[test]
    fn browsers_draw_their_link_setups_after_the_epoch_phase() {
        let chromium = Some(SctpProfile::CHROMIUM);
        let next = |w: &World| w.with_rng(|r| r.next_u64());
        let phases = |w: &World| -> Vec<Duration> {
            w.setup_draws.iter().flatten().map(|d| d.phase).collect()
        };
        let period = strims_node::LinkSetup::CHROMIUM.tick.unwrap_or_default();
        let shared = browsers(ClockSkew::Off, chromium, true, 7);
        let hosts = shared.spec.hosts.len();
        let p = phases(&shared);
        assert_eq!(p.len(), hosts - 1, "every host but the relay");
        assert!(shared.setup_draws.last().is_some_and(Option::is_none));
        assert!(
            p.iter().all(|&x| p.first() == Some(&x) && x < period),
            "{p:?}"
        );
        let own = browsers(ClockSkew::Real, chromium, true, 7);
        let q = phases(&own);
        assert_eq!(q.iter().collect::<BTreeSet<_>>().len(), q.len(), "{q:?}");
        assert!(q.iter().all(|&x| x < period), "{q:?}");
        let firsts = |w: &World| -> Vec<u64> {
            w.setup_draws
                .iter()
                .flatten()
                .map(|d| d.rng.lock().map(|mut r| r.next_u64()).unwrap_or_default())
                .collect()
        };
        let f = firsts(&shared);
        assert_eq!(
            f.iter().collect::<BTreeSet<_>>().len(),
            f.len(),
            "a stream each"
        );
        assert_eq!(firsts(&browsers(ClockSkew::Off, chromium, true, 7)), f);
        let seen: BTreeSet<Duration> = (1..=8)
            .filter_map(|seed| {
                phases(&browsers(ClockSkew::Off, chromium, true, seed))
                    .first()
                    .copied()
            })
            .collect();
        assert!(seen.len() > 4, "{seen:?}");
        let off = browsers(ClockSkew::Off, chromium, false, 7);
        assert!(off.setup_draws.iter().all(Option::is_none));
        assert_eq!(off.epoch_phase, shared.epoch_phase, "drawn after the phase");
        assert_ne!(next(&off), next(&shared));
        for (skew, stack) in [ClockSkew::Off, ClockSkew::Real]
            .into_iter()
            .flat_map(|k| [(k, None), (k, Some(SctpProfile::STR0M))])
        {
            let on = browsers(skew, stack, true, 7);
            let without = browsers(skew, stack, false, 7);
            assert!(
                on.setup_draws.iter().all(Option::is_none),
                "str0m ({stack:?}) draws nothing"
            );
            assert_eq!(next(&on), next(&without));
        }
    }

    /// A WAN run that reads wire bins takes a step that divides a ms and
    /// refuses any other, whose steps a bin's edge would fall inside; a
    /// run without bins takes any step.
    #[test]
    fn a_run_with_wire_bins_refuses_a_step_that_does_not_divide_a_ms() {
        let star = |us: u64, bins: bool| {
            let mut s = crate::calibration::calibration_star(
                &crate::calibration::Calibration::from_knobs(|_| None),
            );
            assert!(s.wan.is_some());
            s.tick = Duration::from_micros(us);
            s.wire_bins = bins.then_some(Duration::from_millis(100));
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                drop(World::new(s, 1, None, None));
            }))
            .is_ok()
        };
        for us in [100, 250, 500, 1000] {
            assert!(star(us, true), "{us} µs");
        }
        for us in [300, 1500, 2000] {
            assert!(!star(us, true), "{us} µs");
            assert!(star(us, false), "{us} µs without bins");
        }
    }

    /// A run's epoch phase is its seed's, a whole ms under a second, or
    /// the scenario's, which draws nothing: the controller's rng goes on
    /// from where it would at any set phase, so a phase of 0 is the run
    /// before the phase, its clocks at the epoch plus their skew. A set
    /// phase that isn't a whole ms under a second is refused. Every host's
    /// clock leads true time by the phase.
    #[test]
    fn the_epoch_phase_is_drawn_from_the_seed_unless_the_scenario_sets_it() {
        let ms = |n: i64| strims_base::time::Duration::from_millis(n);
        let mut seen = BTreeSet::new();
        for seed in 1..=64 {
            let p = world(None, seed).epoch_phase;
            assert_eq!(world(None, seed).epoch_phase, p, "seed {seed}");
            assert!(p >= ms(0) && p < ms(1000), "seed {seed}: {p:?}");
            assert_eq!(p.truncate(ms(1)), p, "seed {seed}: {p:?}");
            seen.insert(p.as_millis());
        }
        assert!(seen.len() > 48, "{seen:?}");
        let next = |w: &World| w.with_rng(|r| r.next_u64());
        let zero = world(Some(Duration::ZERO), 7);
        let set = world(Some(Duration::from_millis(902)), 7);
        let drawn = world(None, 7);
        let (z, s, d) = (next(&zero), next(&set), next(&drawn));
        assert_eq!(z, s, "a set phase draws nothing");
        assert_ne!(z, d);
        assert_eq!(next(&zero), d, "a drawn phase takes one value");
        assert_eq!(zero.clock_offsets, set.clock_offsets);
        for bad in [Duration::from_secs(1), Duration::from_micros(902_500)] {
            let refused = std::panic::catch_unwind(|| world(Some(bad), 7)).is_err();
            assert!(refused, "{bad:?}");
        }
        for h in 0..4 {
            assert_eq!(zero.clock_epoch(h), epoch() + zero.clock_offset(h));
            assert_eq!(set.clock_lead(h), ms(902) + set.clock_offset(h));
            assert_eq!(set.clock_epoch(h), epoch() + set.clock_lead(h));
            assert_eq!(
                drawn.clock_lead(h),
                drawn.epoch_phase + drawn.clock_offset(h)
            );
        }
    }

    /// A native star's twin with a testbed CPU of a fit shares its host's
    /// vCPUs (`World::setup_cpus`, `crate::setup_cost`); a browsers cell's
    /// (whose native host is its signalling relay alone), one without a
    /// CPU and one with [`Scenario::setup_by_cpu`] off share none, and off
    /// runs as without a CPU, where on moves the run of 15 viewers, whose
    /// setups take their vCPUs past a tick (a few viewers' end within it).
    #[test]
    fn a_native_twin_with_a_cpu_shares_its_hosts_vcpus() -> Result<(), String> {
        let star = |cpu: bool, on: bool, browsers: bool| {
            let mut c = crate::calibration::Calibration::from_knobs(|k| match k {
                "STRIMS_SIM_CAL_CPU" if cpu => Some("AMD EPYC 9R14".to_owned()),
                "STRIMS_SIM_CAL_SECS" => Some("3".to_owned()),
                "STRIMS_SIM_CAL_VIEWERS" => Some("15".to_owned()),
                _ => None,
            });
            c.window = browsers;
            let mut s = crate::calibration::calibration_star(&c);
            if browsers {
                s.over_webrtc(&[Some(SctpProfile::CHROMIUM)]);
            }
            s.setup_by_cpu = on;
            s
        };
        let shares = |s: Scenario| World::new(s, 1, None, None).setup_cpus.is_some();
        assert!(shares(star(true, true, false)), "a native twin with a CPU");
        assert!(!shares(star(true, true, true)), "a browsers cell");
        assert!(!shares(star(false, true, false)), "no CPU");
        assert!(!shares(star(true, false, false)), "off");
        let trace = |s: Scenario| crate::run::run(s, 1).map(|r| r.trace_hash);
        let none = trace(star(false, true, false))?;
        assert_eq!(trace(star(true, false, false))?, none, "off");
        assert_ne!(trace(star(true, true, false))?, none, "on");
        Ok(())
    }
}
