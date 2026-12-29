// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Runs with the nodes' meter logs on ([`Scenario::meter_log`]): the trace a
//! run without them gives, and a replay of each node's log that reads what its
//! meter read, to the bit, at a seed, a relay, a leaf and a node of two hybrid
//! swarms, over TCP, as browsers and over str0m, while a viewer of the seed
//! leaves; and the same logs on disk ([`Scenario::meter_capture`]), of a node
//! that crashes and comes back too.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use sha2::{Digest, Sha256};
use strims_base::time::Time;
use strims_node::event::MeterLogEntry;
use strims_ppspp::candidate_meter::input::Delivered;
use strims_ppspp::candidate_meter::{CandidateMeter, registry};
use strims_ppspp::meter_log::{
    CapacityParts, MeterInput, MeterLinkKind, MeterReading, MeterRecord, MeterReplay, MeterTick,
    PickedMeter,
};
use strims_ppspp::upload_meter::CARRIED;
use strims_ppspp::{PushMode, SeedPolicy};
use strims_ppspp_capture::{Clock, Header, Reader, Record, Writer, meter};
use strims_sim::bench::meter::inputs;
use strims_sim::calibration::striped;
use strims_sim::meter_capture::{self, EXTRACT_GRID, EXTRACT_ORIGIN, MANIFEST, Rebase, UNJUDGED};
use strims_sim::seed_pin::{self, SeedPin};
use strims_sim::{
    Departure, Fault, HostIx, MeterLogs, Report, Scenario, SctpProfile, SendBuffer, SwarmSpec,
    Transport, UploadIdeal, run,
};
use strims_wan::{Access, City, Site};

#[global_allocator]
static ALLOC: strims_sim::memory::Allocator<std::alloc::System> =
    strims_sim::memory::Allocator::system();

const SEED: HostIx = 0;
const RELAY: HostIx = 1;
const LEAF: HostIx = 2;
const BOTH: HostIx = 3;
const OTHER_SEED: HostIx = 4;
const LEAVES: HostIx = 5;

const SIM_SEED: u64 = 5301;

/// What the nodes link over.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Links {
    Tcp,
    /// The browsers' data channels, which their drivers write.
    Browsers,
    /// str0m's, in-process ones, which the node writes itself.
    Str0m,
}

impl Links {
    /// The WebRTC stacks, the hosts' in turn.
    fn stacks(self) -> Option<&'static [Option<SctpProfile>]> {
        match self {
            Links::Tcp => None,
            Links::Browsers => Some(&[Some(SctpProfile::CHROMIUM), Some(SctpProfile::FIREFOX)]),
            Links::Str0m => Some(&[None]),
        }
    }
}

/// A seed with a relay behind which a leaf has no other neighbour, a viewer of
/// that swarm and of another seed's, and one that leaves half way.
fn roles(links: Links, exp: &[&'static str]) -> Scenario {
    let mut s = Scenario::new("meter_log");
    let site = Site::new(City::Chicago, Access::Cable);
    let hosts: Vec<_> = ["seed", "relay", "leaf", "both", "seed2", "leaves"]
        .iter()
        .map(|name| s.host_at(name, site))
        .collect();
    assert_eq!(hosts, [SEED, RELAY, LEAF, BOTH, OTHER_SEED, LEAVES]);
    // No node is told its uplink, as a meter capture takes it.
    for h in &mut s.hosts {
        h.uplink = None;
    }
    for (a, b) in [
        (RELAY, SEED),
        (LEAF, RELAY),
        (BOTH, SEED),
        (BOTH, OTHER_SEED),
        (LEAVES, SEED),
    ] {
        s.link(a, b, Transport::Tcp);
    }
    s.wan = Some(strims_wan::Options {
        jitter: false,
        loss: false,
    });
    s.send_buffer = Some(SendBuffer {
        uplink_queue: Duration::from_millis(50),
        window: true,
    });
    for (source, viewers) in [
        (SEED, vec![RELAY, LEAF, BOTH, LEAVES]),
        (OTHER_SEED, vec![BOTH]),
    ] {
        s.swarm(
            SwarmSpec::live(
                source,
                viewers,
                128 * 1024,
                Duration::from_secs(2),
                Duration::from_secs(8),
            )
            .with_push_mode(PushMode::Hybrid),
        );
    }
    let mut s = striped(s, 4, SeedPolicy::ADAPTIVE);
    s.duration = Duration::from_secs(15);
    s.at(
        Duration::from_secs(8),
        Fault::Depart(LEAVES, Departure::Graceful),
    );
    if let Some(stacks) = links.stacks() {
        s.over_webrtc(stacks);
    }
    s.exp.extend(exp);
    s
}

type Logs = BTreeMap<HostIx, Vec<MeterRecord>>;

/// `spec` run with every node's meter log kept: its report and the logs.
fn logged(mut spec: Scenario) -> (Report, Logs) {
    let (tx, rx) = mpsc::channel();
    spec.meter_log = Some(MeterLogs(Arc::new(move |h, incarnation, entry| {
        assert_eq!(incarnation, 1);
        match entry {
            MeterLogEntry::Record(r) => tx.send((h, r)).unwrap(),
            MeterLogEntry::Lost(n) => panic!("host {h} lost {n} records"),
        }
    })));
    let report = run(spec, SIM_SEED).unwrap();
    let mut logs = Logs::new();
    for (h, r) in rx.try_iter() {
        logs.entry(h).or_default().push(r);
    }
    (report, logs)
}

/// What a node's log held.
#[derive(Debug, Default)]
struct Seen {
    /// Readings asked, the uplink meter's, and those of them with a capacity.
    infos: usize,
    uplink: usize,
    uplink_read: usize,
    /// The carried meter's, and those of them with a capacity.
    carried: usize,
    carried_read: usize,
    /// The most hybrid swarms of a tick, and the most children and open
    /// parents of one.
    swarms: usize,
    children: usize,
    parents: usize,
    /// The most swarms of a tick that the node seeds, and that it relays
    /// (with an open parent and a child).
    seeds: usize,
    relays: usize,
    reports: usize,
    levels: usize,
    pushed: usize,
    /// Peers gone, and those of them that went while the uplink meter ran.
    removed: usize,
    removed_under_uplink: usize,
    /// Links over TCP and over data channels.
    tcp: usize,
    channels: usize,
    /// Bytes the transports took, of the links the scenario makes.
    written: u64,
}

/// Replays a node's log, every reading checked: the carried meter's by a
/// candidate of its name too, handed the records as a candidate is.
fn replay(h: HostIx, links: Links, records: &[MeterRecord]) -> Seen {
    let mut live = MeterReplay::live();
    let mut busy = MeterReplay::busy();
    let mut candidate = registry::candidate(CARRIED).unwrap();
    let mut by_name = None;
    let mut seen = Seen::default();
    // The scenario's links: all of them, but a browser's to its signalling
    // relay.
    let mut ours = BTreeSet::new();
    let mut at = Time::NIL;
    let mut uplink_runs = false;
    for (i, r) in records.iter().enumerate() {
        assert!(
            at.is_nil() || r.at >= at,
            "host {h} record {i} steps back: {r:?}"
        );
        at = r.at;
        let (read, by_busy) = (live.apply(r), busy.apply(r));
        if let Some(input) = Delivered::new(r.input.clone()) {
            candidate.input(r.at, &input);
            if matches!(r.input, MeterInput::Tick(_)) {
                by_name = candidate.reading(r.at);
            }
        }
        match &r.input {
            MeterInput::Info => {
                let (was, read) = (r.read.unwrap(), read.unwrap());
                assert!(
                    read.same_bits(&was),
                    "host {h} record {i}: {read:?} {was:?}"
                );
                assert_eq!(MeterReading::from_parts(was.parts()), was);
                seen.infos += 1;
                if was.by_uplink() {
                    seen.uplink += 1;
                    seen.uplink_read += usize::from(was.capacity().is_some());
                } else if let CapacityParts::Carried { capacity, .. } = was.parts().capacity {
                    let bits = |x: Option<f64>| x.map(f64::to_bits);
                    assert_eq!(bits(capacity), bits(by_name), "host {h} record {i}");
                    seen.carried += 1;
                    seen.carried_read += usize::from(capacity.is_some());
                } else if seen.uplink + seen.carried == 0 {
                    // The busy time's meter throughout, so far.
                    assert!(by_busy.unwrap().same_bits(&was), "host {h} record {i}");
                }
                assert!(!by_busy.unwrap().by_uplink());
            }
            MeterInput::Tick(t) => {
                seen.swarms = seen.swarms.max(t.swarms.len());
                for s in &t.swarms {
                    seen.children = seen.children.max(s.children.iter().sum());
                    seen.parents = seen.parents.max(s.parents.iter().flatten().count());
                }
                let relays = |s: &&strims_ppspp::meter_log::SwarmFacts| {
                    s.children.iter().any(|&c| c > 0) && s.parents.iter().flatten().count() > 0
                };
                seen.seeds = seen.seeds.max(t.swarms.iter().filter(|s| s.seed).count());
                seen.relays = seen.relays.max(t.swarms.iter().filter(relays).count());
                seen.reports += t.reports.len();
            }
            MeterInput::Unsent { bytes, .. } => seen.levels += usize::from(bytes.is_some()),
            MeterInput::Pushed { .. } => seen.pushed += 1,
            MeterInput::Meter(pick) => uplink_runs = pick.meter == PickedMeter::Uplink,
            MeterInput::PeerRemoved { .. } => {
                seen.removed += 1;
                seen.removed_under_uplink += usize::from(uplink_runs);
            }
            MeterInput::Link { peer, kind } => {
                match kind {
                    MeterLinkKind::Tcp => seen.tcp += 1,
                    MeterLinkKind::DataChannel => seen.channels += 1,
                    _ => panic!("host {h}: a {kind:?} link"),
                }
                if (*kind == MeterLinkKind::DataChannel) == (links != Links::Tcp) {
                    ours.insert(*peer);
                }
            }
            MeterInput::LinkWritten { peer, bytes } if ours.contains(peer) => {
                seen.written += bytes;
            }
            _ => {}
        }
    }
    seen
}

fn check(on: Links) {
    for exp in [
        &[][..],
        &["push-read"],
        &["uplink-meter"],
        &["carried-meter"],
    ] {
        let plain = run(roles(on, exp), SIM_SEED).unwrap();
        let (logged, logs) = logged(roles(on, exp));
        assert_eq!(plain.trace_hash, logged.trace_hash, "{exp:?}");
        let seen: BTreeMap<HostIx, Seen> =
            logs.iter().map(|(&h, r)| (h, replay(h, on, r))).collect();
        let at = |h: HostIx| &seen[&h];
        for h in [SEED, RELAY, LEAF, BOTH, OTHER_SEED] {
            assert!(at(h).infos > 100, "{exp:?} {h}: {:?}", at(h));
            assert!(at(h).levels > 0, "{exp:?} {h}: {:?}", at(h));
            assert!(at(h).written > 0, "{exp:?} {h}: {:?}", at(h));
            // Over WebRTC the one TCP link is the signalling relay's.
            let links = (at(h).tcp, at(h).channels);
            let want = if on != Links::Tcp {
                links.0 == 1 && links.1 > 0
            } else {
                links.0 > 0 && links.1 == 0
            };
            assert!(want, "{exp:?} {h}: {:?}", at(h));
        }
        // The roles are what the topology is for.
        assert!(
            at(SEED).children > 0 && at(SEED).parents == 0,
            "{:?}",
            at(SEED)
        );
        assert!(
            at(RELAY).children > 0 && at(RELAY).parents > 0,
            "{:?}",
            at(RELAY)
        );
        assert!(
            at(LEAF).children == 0 && at(LEAF).parents > 0,
            "{:?}",
            at(LEAF)
        );
        assert_eq!(at(BOTH).swarms, 2, "{:?}", at(BOTH));
        assert!(at(LEAF).pushed > 0 && at(BOTH).pushed > 0);
        if exp.is_empty() {
            assert_eq!(at(SEED).reports, 0);
        } else {
            assert!(at(SEED).reports > 0, "{:?}", at(SEED));
        }
        let uplink = exp == ["uplink-meter"];
        assert!(at(SEED).removed > 0, "{exp:?}: {:?}", at(SEED));
        // The viewer leaves at 8 s, whatever its link had yet to send.
        let late = Duration::from_millis(8_500);
        for (t, peers) in &logged.hosts[SEED].neighbours {
            assert!(*t < late || !peers.contains(&LEAVES), "{exp:?}: {t:?}");
        }
        assert_eq!(
            at(SEED).removed_under_uplink > 0,
            uplink,
            "{exp:?}: {:?}",
            at(SEED)
        );
        for h in [SEED, OTHER_SEED] {
            assert_eq!(at(h).uplink_read > 0, uplink, "{exp:?} {h}: {:?}", at(h));
        }
        for h in [RELAY, LEAF, BOTH] {
            assert_eq!(at(h).uplink, 0, "{exp:?} {h}");
        }
        // The carried meter is every node's, and reads.
        let carried = exp == ["carried-meter"];
        for h in [SEED, RELAY, LEAF, BOTH, OTHER_SEED] {
            let at = at(h);
            assert_eq!(at.carried == at.infos, carried, "{exp:?} {h}: {at:?}");
            assert_eq!(at.carried_read > 0, carried, "{exp:?} {h}: {at:?}");
        }
    }
}

#[test]
fn a_meter_log_keeps_the_trace_and_replays_over_tcp() {
    check(Links::Tcp);
}

#[test]
fn a_meter_log_keeps_the_trace_and_replays_as_browsers() {
    check(Links::Browsers);
}

#[test]
fn a_meter_log_keeps_the_trace_and_replays_over_str0m() {
    check(Links::Str0m);
}

/// The hosts of [`every_role`]: a seed of two swarms, one that seeds a swarm and
/// relays another, a seed of one, a relay of one swarm and one of two, and a
/// leaf behind the relay of one; the rest are leaves the roles need.
const SEEDS: HostIx = 0;
const SEED_RELAY: HostIx = 1;
const ONE_SEED: HostIx = 2;
const ONE_RELAY: HostIx = 3;
const TWO_RELAY: HostIx = 4;
const ONE_LEAF: HostIx = 5;

/// A node of every role [`every_role`] has, and what it is.
const ROLES: [(HostIx, &str); 6] = [
    (SEEDS, "seed of two swarms"),
    (SEED_RELAY, "seed and relay"),
    (ONE_SEED, "seed"),
    (ONE_RELAY, "relay"),
    (TWO_RELAY, "relay of two swarms"),
    (ONE_LEAF, "leaf"),
];

/// Four swarms over a tree in which each of [`ROLES`] is what it says: a
/// swarm's viewers that link to one neighbour alone take it through that one.
fn every_role(exp: &[&'static str]) -> Scenario {
    let mut s = Scenario::new("meter_log every role");
    let site = Site::new(City::Chicago, Access::Cable);
    let names = [
        "seeds",
        "seed-relay",
        "seed",
        "relay",
        "relay2",
        "leaf",
        "leaf-relay2",
        "leaf-seed-relay",
        "leaf-seeds",
        "leaf-seed",
    ];
    let hosts: Vec<_> = names.iter().map(|name| s.host_at(name, site)).collect();
    let [
        _,
        _,
        _,
        _,
        _,
        _,
        under_two,
        under_seed_relay,
        under_seeds,
        under_seed,
    ] = hosts[..]
    else {
        unreachable!()
    };
    for h in &mut s.hosts {
        h.uplink = None;
    }
    for (a, b) in [
        (SEED_RELAY, SEEDS),
        (ONE_RELAY, SEEDS),
        (TWO_RELAY, SEEDS),
        (TWO_RELAY, SEED_RELAY),
        (ONE_LEAF, ONE_RELAY),
        (under_two, TWO_RELAY),
        (under_seed_relay, SEED_RELAY),
        (under_seeds, SEEDS),
        (under_seed, ONE_SEED),
    ] {
        s.link(a, b, Transport::Tcp);
    }
    s.wan = Some(strims_wan::Options {
        jitter: false,
        loss: false,
    });
    s.send_buffer = Some(SendBuffer {
        uplink_queue: Duration::from_millis(50),
        window: true,
    });
    for (source, viewers) in [
        (
            SEEDS,
            vec![
                SEED_RELAY,
                ONE_RELAY,
                TWO_RELAY,
                ONE_LEAF,
                under_two,
                under_seed_relay,
            ],
        ),
        (SEEDS, vec![under_seeds]),
        (SEED_RELAY, vec![TWO_RELAY, under_two]),
        (ONE_SEED, vec![under_seed]),
    ] {
        s.swarm(
            SwarmSpec::live(
                source,
                viewers,
                128 * 1024,
                Duration::from_secs(2),
                Duration::from_secs(8),
            )
            .with_push_mode(PushMode::Hybrid),
        );
    }
    let mut s = striped(s, 4, SeedPolicy::ADAPTIVE);
    s.duration = Duration::from_secs(12);
    s.exp.extend(exp);
    s
}

/// The carried meter is every node's, whatever its roles: a node of each reads
/// live what a replay of its log reads, by the runner's meter and by a
/// candidate of its name, to the bit, and the log changes nothing it does or
/// reads.
#[test]
fn the_carried_meter_reads_live_what_a_replay_reads_at_every_role() {
    let exp = &["carried-meter"][..];
    let plain = run(every_role(exp), SIM_SEED).unwrap();
    let (logged, logs) = logged(every_role(exp));
    assert_eq!(plain.trace_hash, logged.trace_hash);
    let seen: BTreeMap<HostIx, Seen> = logs
        .iter()
        .map(|(&h, r)| (h, replay(h, Links::Tcp, r)))
        .collect();
    for (h, role) in ROLES {
        let at = &seen[&h];
        let is = (at.swarms, at.seeds, at.relays);
        let want = match h {
            SEEDS => is == (2, 2, 0),
            SEED_RELAY => is == (2, 1, 1),
            ONE_SEED => is == (1, 1, 0),
            ONE_RELAY => is == (1, 0, 1),
            TWO_RELAY => is == (2, 0, 2),
            _ => is == (1, 0, 0) && at.parents > 0 && at.children == 0,
        };
        assert!(want, "{role}: {at:?}");
        // The driver sets the kind before the log, which keeps the pick first:
        // the carried meter a replay makes there takes what the node's took
        // since, the hint that follows among them.
        let first = &logs[&h][0].input;
        assert!(
            matches!(first, MeterInput::Meter(p) if p.meter == PickedMeter::Carried),
            "{role}: {first:?}"
        );
        assert!(at.infos > 100 && at.levels > 0, "{role}: {at:?}");
        assert_eq!(at.carried, at.infos, "{role}: {at:?}");
        assert!(at.carried_read > 0, "{role}: {at:?}");
        // What the node said of its capacity, which is the meter's reading,
        // with the log off as on.
        let meter = &plain.hosts[h].runner.meter;
        assert_eq!(meter, &logged.hosts[h].runner.meter, "{role}");
        assert!(meter.iter().any(|m| m.capacity > 0), "{role}");
        if at.children > 0 {
            assert!(at.reports > 0, "{role}: {at:?}");
        }
    }
}

/// A fresh directory for a run's captures.
fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// The files of the judged run in `dir`: host, incarnation, `t0_ns`, whether it
/// crashed, and path.
fn listed(dir: &Path) -> Vec<(HostIx, u32, i64, bool, PathBuf)> {
    meter_capture::manifest(dir)
        .unwrap()
        .files
        .into_iter()
        .map(|f| {
            let path = dir.join(&f.file);
            (f.host, f.incarnation, f.t0_ns, f.crashed, path)
        })
        .collect()
}

/// The relay crashes and comes back, so it has two files, the first a prefix.
fn crashing(exp: &[&'static str]) -> Scenario {
    let mut s = roles(Links::Tcp, exp);
    s.at(Duration::from_secs(5), Fault::Crash(RELAY));
    s.at(Duration::from_secs(7), Fault::Restart(RELAY));
    s
}

#[test]
fn a_meter_capture_keeps_the_trace_and_holds_the_log_which_replays() {
    for exp in [&["push-read"][..], &["uplink-meter"], &["carried-meter"]] {
        let (uplink, carried) = (exp == ["uplink-meter"], exp == ["carried-meter"]);
        let plain = run(crashing(exp), SIM_SEED).unwrap();
        let dir = dir(&format!("meter-{}", exp[0]));
        let mut spec = crashing(exp);
        spec.meter_capture = Some(dir.clone());
        let (tx, rx) = mpsc::channel();
        spec.meter_log = Some(MeterLogs(Arc::new(move |h, incarnation, entry| {
            let MeterLogEntry::Record(r) = entry else {
                panic!("host {h} lost records");
            };
            tx.send(((h, incarnation), r)).unwrap();
        })));
        let r = run(spec, SIM_SEED).unwrap();
        assert_eq!(plain.trace_hash, r.trace_hash, "{exp:?}");
        assert!(!dir.join(MANIFEST).exists());
        meter_capture::judge(&dir, None).unwrap();
        assert!(!dir.join(UNJUDGED).exists());
        let mut logs: BTreeMap<(HostIx, u32), Vec<MeterRecord>> = BTreeMap::new();
        for (node, r) in rx.try_iter() {
            logs.entry(node).or_default().push(r);
        }
        let files = listed(&dir);
        let nodes: Vec<_> = files.iter().map(|&(h, i, ..)| (h, i)).collect();
        assert_eq!(nodes, logs.keys().copied().collect::<Vec<_>>(), "{exp:?}");
        assert!(nodes.contains(&(RELAY, 1)) && nodes.contains(&(RELAY, 2)));
        for f in meter_capture::replay_run(&dir).unwrap() {
            assert_eq!(f.problem, None, "{exp:?} {}", f.listed.host);
        }
        for (h, incarnation, t0, crashed, path) in files {
            assert_eq!(crashed, (h, incarnation) == (RELAY, 1), "{h} {incarnation}");
            let mut records = Vec::new();
            let truncated = meter_capture::read(&path, |r| {
                records.push(r);
                Ok(())
            })
            .unwrap();
            assert!(!truncated);
            let log = &logs[&(h, incarnation)];
            assert_eq!(records.len(), log.len(), "{exp:?} {h}");
            for (a, b) in records.iter().zip(log) {
                assert_eq!(format!("{a:?}"), format!("{b:?}"));
            }
            // The records are on the node's clock, which reads `t0_ns` at the
            // swarm's start.
            let start = crashing(exp).swarms[0].start.as_nanos() as i64;
            let at: Vec<i64> = records
                .iter()
                .filter(|r| !r.at.is_nil())
                .map(|r| r.at.unix_nanos() - t0 + start)
                .collect();
            let (first, last) = (at[0], *at.last().unwrap());
            let end = (r.sim_secs * 1e9) as i64;
            assert!((0..=end).contains(&first) && (0..=end).contains(&last));
            match (h, incarnation) {
                (RELAY, 1) => assert!((4_000_000_000..=5_100_000_000).contains(&last), "{last}"),
                (RELAY, 2) => assert!((7_000_000_000..8_000_000_000).contains(&first), "{first}"),
                _ => assert!(first < 1_000_000_000, "{h}: {first}"),
            }
            let replayed = meter_capture::replay(&path).unwrap();
            assert_eq!(
                (replayed.records, replayed.mismatches),
                (log.len() as u64, 0),
                "{exp:?} {h}: {replayed:?}"
            );
            assert!(replayed.readings() > 0);
            assert_eq!(
                replayed.carried == replayed.readings(),
                carried,
                "{replayed:?}"
            );
            referenced(
                &path,
                &records,
                uplink && (h == SEED || h == OTHER_SEED),
                carried,
            );
            if h == SEED || h == OTHER_SEED {
                assert_eq!(replayed.role(), "seed", "{replayed:?}");
                assert_eq!(replayed.uplink > 0, uplink, "{replayed:?}");
            } else {
                assert_eq!(replayed.uplink, 0, "{replayed:?}");
            }
            // A file names no one: no host of the scenario's, no node's id and
            // no swarm's.
            let bytes = std::fs::read(&path).unwrap();
            let holds = |x: &[u8]| bytes.windows(x.len()).any(|w| w == x);
            for host in ["relay", "seed2", "leaves"] {
                assert!(!holds(host.as_bytes()));
            }
            let mut reader = Reader::new(&bytes[..]).unwrap();
            assert!(reader.header().node.is_empty() && reader.header().label.is_empty());
            while let Some(e) = reader.next_record() {
                match e.unwrap().record {
                    Record::Peer { name, .. } => assert!(name.is_empty()),
                    Record::Swarm { id, .. } => assert!(id.is_empty()),
                    Record::ChannelOpen {
                        channel,
                        peer_channel,
                        ..
                    } => assert_eq!((channel, peer_channel), (0, 0)),
                    _ => {}
                }
            }
        }
    }
}

/// [`inputs`]' references of a node's capture at `path`, whose log was
/// `records`, hold what its meter read; and a replay by name writes a line a
/// tick, of a capture cut short the start of the whole's. A node whose meter was
/// the carried meter (`carried`) read at each tick what a replay of the
/// candidate of its name reads.
fn referenced(path: &Path, records: &[MeterRecord], uplink: bool, carried: bool) {
    let mut bytes = std::fs::read(path).unwrap();
    if path.extension().is_some_and(|x| x == "zst") {
        bytes = zstd::stream::decode_all(&bytes[..]).unwrap();
    }
    let replayed = |name: Option<&str>, bytes: &[u8], blind: bool| {
        let mut out = Vec::new();
        match name {
            None => inputs::reference(bytes, blind, &mut out).unwrap(),
            Some(name) => {
                let mut meter = inputs::candidate(name).unwrap();
                inputs::replay(bytes, blind, &mut meter, &mut out).unwrap();
            }
        }
        String::from_utf8(out).unwrap()
    };
    let lines = |name: Option<&str>, bytes: &[u8]| replayed(name, bytes, false);
    blind(records, &bytes, &replayed);
    let text = |x: Option<f64>| x.map_or_else(|| "null".to_owned(), |x| x.to_string());
    let reference = lines(None, &bytes);
    let offsets: Vec<usize> = reference
        .lines()
        .filter(|l| l.starts_with("T "))
        .map(|l| l.rsplit(' ').next().unwrap().parse().unwrap())
        .collect();
    let mut reference = reference.lines().map(|l| l.split(' ').collect::<Vec<_>>());
    let (mut live, mut busy) = (MeterReplay::live(), MeterReplay::busy());
    let (mut main_at_tick, mut uplink_at_tick) = (Vec::new(), Vec::new());
    let mut carried_at_tick = Vec::new();
    let mut main = "null".to_owned();
    let mut told = None;
    let mut by_uplink = false;
    for r in records {
        let read = live.apply(r);
        if !matches!(r.input, MeterInput::Info) {
            busy.apply(r);
        }
        match &r.input {
            MeterInput::Info => {
                let read = read.unwrap();
                assert_eq!(read.by_carried(), carried);
                by_uplink |= read.by_uplink() || read.by_carried();
                // A line where the busy time's answer changes.
                let answer = text(busy.apply(r).unwrap().relay_capacity());
                if told.as_ref() != Some(&answer) {
                    let line = reference.next().unwrap();
                    assert_eq!(line[..3], ["I", &r.at.unix_nanos().to_string(), &answer]);
                    told = Some(answer.clone());
                }
                main = answer;
                if !by_uplink {
                    assert_eq!(main, text(read.relay_capacity()));
                }
            }
            MeterInput::Tick(t) => {
                let line = reference.next().unwrap();
                assert_eq!(line[..2], ["T", &r.at.unix_nanos().to_string()]);
                assert_eq!(line[2], t.swarms.len().to_string());
                assert_eq!(line[3] == "1", t.swarms.iter().any(|s| s.seed));
                main_at_tick.push(main.clone());
                uplink_at_tick.push(line[5].to_owned());
                carried_at_tick.push(text(live.carried_capacity()));
                if uplink && by_uplink {
                    assert_eq!(line[5], text(live.uplink_capacity()), "{}", r.at);
                }
            }
            _ => {}
        }
    }
    assert!(reference.next().is_none());
    // The uplink meter's program reads at a seed whichever meter it had, and
    // nowhere else.
    let seeds = records
        .iter()
        .any(|r| matches!(&r.input, MeterInput::Tick(t) if t.swarms.iter().any(|s| s.seed)));
    assert_eq!(seeds, uplink_at_tick.iter().any(|x| x != "null"));
    assert_eq!(carried_at_tick.iter().any(|x| x != "null"), carried);
    let mut names = vec![("main", &main_at_tick), ("uplink", &uplink_at_tick)];
    if carried {
        names.push((CARRIED, &carried_at_tick));
    }
    for (name, wanted) in names {
        let whole = lines(Some(name), &bytes);
        assert_eq!(&whole.lines().collect::<Vec<_>>(), wanted, "{name}");
        // Cut before a tick, the ticks before it; cut inside a record, as far
        // as it goes.
        for k in [offsets.len() / 3, offsets.len() * 3 / 4] {
            for cut in [offsets[k], offsets[k] + 1] {
                let part = lines(Some(name), &bytes[..cut]);
                assert_eq!(part.lines().count(), k, "{name}");
                assert!(whole.starts_with(&part), "{name}");
            }
        }
    }
}

/// What `referenced` replays a capture by: a candidate's name or the
/// references, the capture, and whether blind.
type Replayed = dyn Fn(Option<&str>, &[u8], bool) -> String;

/// A blind replay of a capture is the replay of its log without the unsent
/// levels, its ticks' driver reading none.
fn blind(records: &[MeterRecord], bytes: &[u8], replayed: &Replayed) {
    let (mut main, mut uplink) = (MeterReplay::busy(), MeterReplay::uplink());
    let mut capacity = None;
    let (mut main_at_tick, mut uplink_at_tick) = (Vec::new(), Vec::new());
    let text = |x: Option<f64>| x.map_or_else(|| "null".to_owned(), |x| x.to_string());
    for r in records {
        let mut r = r.clone();
        match &mut r.input {
            MeterInput::Unsent { .. } => continue,
            MeterInput::Tick(t) => t.reads_unsent = false,
            _ => {}
        }
        if let Some(read) = main.apply(&r) {
            capacity = read.relay_capacity();
        }
        uplink.apply(&r);
        if matches!(r.input, MeterInput::Tick(_)) {
            main_at_tick.push(text(capacity));
            uplink_at_tick.push(text(uplink.uplink_capacity()));
        }
    }
    for (name, wanted) in [("main", &main_at_tick), ("uplink", &uplink_at_tick)] {
        let got = replayed(Some(name), bytes, true);
        assert_eq!(&got.lines().collect::<Vec<_>>(), wanted, "blind {name}");
    }
    let reference = replayed(None, bytes, true);
    let ticks: Vec<&str> = reference.lines().filter(|l| l.starts_with("T ")).collect();
    assert_eq!(ticks.len(), uplink_at_tick.len());
    for (line, wanted) in ticks.iter().zip(&uplink_at_tick) {
        assert_eq!(line.split(' ').nth(5), Some(wanted.as_str()));
    }
}

/// A run of [`roles`] captured into a directory of its own, `name`d.
fn captured(name: &str) -> (PathBuf, Scenario) {
    let at = dir(name);
    let mut s = roles(Links::Tcp, &[]);
    s.meter_capture = Some(at.clone());
    (at, s)
}

#[test]
fn a_meter_capture_refuses_a_run_that_would_tell_the_truth() {
    type Tell = fn(&mut Scenario);
    let tells: [(&str, Tell); 9] = [
        ("told", |s| s.hosts[RELAY].upload_capacity = Some(1_000_000)),
        ("live", |s| s.hosts[RELAY].upload_capacity_live = true),
        ("full", |s| {
            s.hosts[RELAY].upload_capacity_live = true;
            s.hosts[RELAY].upload_ideal = Some(UploadIdeal::Full);
        }),
        ("half", |s| {
            s.hosts[RELAY].upload_capacity_live = true;
            s.hosts[RELAY].upload_ideal = Some(UploadIdeal::Half);
        }),
        // As `host_at` caps a node, at 90 % of its site's uplink.
        ("capped", |s| s.hosts[SEED].uplink = Some(1_000_000)),
        ("fault", |s| {
            s.at(Duration::from_secs(3), Fault::Uplink(RELAY, 1 << 41));
        }),
        ("pinned", |s| {
            seed_pin::apply(s, SeedPin::parse("random:2").unwrap().unwrap());
        }),
        ("loops", |s| s.loops = true),
        // The meter holds at the margin's share, which the log doesn't
        // carry: a replay would read at margin 1's.
        ("margin", |s| s.margin = Some(1.3)),
    ];
    for (name, tell) in tells {
        let (at, mut s) = captured(&format!("meter-refused-{name}"));
        tell(&mut s);
        let e = run(s, SIM_SEED).unwrap_err();
        assert!(e.contains("meter capture"), "{name}: {e}");
        assert!(!at.exists(), "{name}");
    }
    // A pin of the policy alone pins no one.
    let (at, mut admission) = captured("meter-admission");
    seed_pin::apply(
        &mut admission,
        SeedPin::parse("admission").unwrap().unwrap(),
    );
    run(admission, SIM_SEED).unwrap();
    assert!(at.join(UNJUDGED).exists());
    // Nor does margin 1's.
    let (at, mut one) = captured("meter-margin-one");
    one.margin = Some(1.0);
    run(one, SIM_SEED).unwrap();
    assert!(at.join(UNJUDGED).exists());
}

/// A meter capture's file of `inputs`.
fn written(name: &str, inputs: &[MeterInput]) -> PathBuf {
    let path = dir(name).with_extension("ppcap");
    let at = Time::from_unix_millis(1_700_000_000_000);
    let header = Header {
        clock: Clock::Node,
        origin: at,
        file: 0,
        node: b"",
        label: "",
    };
    let mut w = Writer::new(std::fs::File::create(&path).unwrap(), &header).unwrap();
    let mut body = Vec::new();
    meter::encode_version(&mut body);
    w.write(at, &Record::Meter(&body)).unwrap();
    for input in inputs {
        body.clear();
        let record = MeterRecord {
            at,
            input: input.clone(),
            read: None,
        };
        meter::encode(&record, at, &mut body);
        w.write(at, &Record::Meter(&body)).unwrap();
    }
    path
}

#[test]
fn a_capacity_the_node_was_told_doesnt_read() {
    let read =
        |name, inputs: &[MeterInput]| meter_capture::read(&written(name, inputs), |_| Ok(()));
    assert_eq!(read("meter-untold", &[MeterInput::Hint(None)]), Ok(false));
    let tick = MeterTick {
        links: Vec::new(),
        reports: Vec::new(),
        hint: Some(1),
        reads_unsent: false,
        swarms: Vec::new(),
        channels: Vec::new(),
    };
    for (name, input) in [
        ("meter-hint", MeterInput::Hint(Some(1))),
        ("meter-tick-hint", MeterInput::Tick(Box::new(tick))),
    ] {
        let e = read(name, &[input]).unwrap_err();
        assert!(e.contains("told a capacity"), "{e}");
    }
}

/// The run's files fail the gate: a reason of `replay_run`'s, or of a file's.
fn refused(dir: &Path) -> String {
    match meter_capture::replay_run(dir) {
        Err(e) => e,
        Ok(files) => files
            .into_iter()
            .find_map(|f| f.problem)
            .expect("the run passes"),
    }
}

#[test]
fn a_meter_run_passes_only_whole_judged_and_in_a_directory_of_its_own() {
    let (at, s) = captured("meter-gate");
    run(s.clone(), SIM_SEED).unwrap();
    assert!(refused(&at).contains(MANIFEST));
    // Its directory is taken, whatever of the run is left in it.
    let e = run(s.clone(), SIM_SEED).unwrap_err();
    assert!(e.contains("isn't empty"), "{e}");

    meter_capture::judge(&at, Some("a check")).unwrap();
    assert!(refused(&at).contains("the run failed: a check"));
    let manifest = std::fs::read_to_string(at.join(MANIFEST)).unwrap();
    let passed = manifest.replacen("\"a check\"", "null", 1);
    std::fs::write(at.join(MANIFEST), &passed).unwrap();
    let files = meter_capture::replay_run(&at).unwrap();
    assert!(files.iter().all(|f| f.problem.is_none()), "{files:?}");
    assert_eq!(files.len(), 6);

    // The same run elsewhere names its files the same; another run doesn't.
    let (again, mut other) = captured("meter-gate-again");
    run(other.clone(), SIM_SEED).unwrap();
    meter_capture::judge(&again, None).unwrap();
    assert_eq!(
        std::fs::read_to_string(again.join(MANIFEST)).unwrap(),
        passed
    );
    let (elsewhere, spec) = captured("meter-gate-other");
    other = spec;
    other.duration = Duration::from_secs(14);
    run(other, SIM_SEED).unwrap();
    meter_capture::judge(&elsewhere, None).unwrap();
    let names = |d: &Path| -> BTreeSet<String> {
        let m = meter_capture::manifest(d).unwrap();
        m.files.into_iter().map(|f| f.file).collect()
    };
    assert!(names(&at).is_disjoint(&names(&elsewhere)));

    let path = at.join(&files[0].listed.file);
    let whole = std::fs::read(&path).unwrap();
    // The records' ends.
    let mut ends = Vec::new();
    let mut reader = Reader::new(&whole[..]).unwrap();
    while let Some(e) = reader.next_record() {
        ends.push(e.unwrap().offset as usize);
    }
    let half = ends[ends.len() / 2];
    let (last, before) = (ends[ends.len() - 1], ends[ends.len() - 2]);
    let mut flipped = whole.clone();
    flipped[whole.len() - 1] ^= 1;
    // A record's kind, which a reader would skip.
    let mut unknown = whole.clone();
    let mut kind = before;
    while unknown[kind] & 0x80 != 0 {
        kind += 1;
    }
    unknown[kind + 1] = 99;
    let mut dropped = whole.clone();
    dropped.drain(before..last);
    for (what, bytes) in [
        ("cut at a record's end", whole[..half].to_vec()),
        ("cut inside a record", whole[..half + 1].to_vec()),
        ("a flipped byte", flipped),
        ("an unknown kind", unknown),
        ("a record gone", dropped),
    ] {
        std::fs::write(&path, bytes).unwrap();
        println!("{what}: {}", refused(&at));
    }
    std::fs::remove_file(&path).unwrap();
    assert!(refused(&at).contains("missing"));
    std::fs::write(&path, &whole).unwrap();
    std::fs::write(at.join("more.ppcap"), &whole).unwrap();
    assert!(refused(&at).contains("not listed"));
    std::fs::remove_file(at.join("more.ppcap")).unwrap();
    assert!(meter_capture::replay_run(&at).is_ok());
    std::fs::remove_file(at.join(MANIFEST)).unwrap();
    assert!(refused(&at).contains(MANIFEST));
    let mut found = Vec::new();
    meter_capture::runs(&at, &mut found).unwrap();
    assert_eq!(found, [at]);
}

#[test]
fn a_meter_capture_takes_no_signalling_relay() {
    let at = dir("meter-signalled");
    let mut s = roles(Links::Str0m, &[]);
    s.meter_capture = Some(at.clone());
    run(s, SIM_SEED).unwrap();
    meter_capture::judge(&at, None).unwrap();
    let hosts: Vec<HostIx> = listed(&at).iter().map(|f| f.0).collect();
    assert_eq!(hosts, [SEED, RELAY, LEAF, BOTH, OTHER_SEED, LEAVES]);
    for f in meter_capture::replay_run(&at).unwrap() {
        assert_eq!(f.problem, None, "{}", f.listed.host);
    }
}

/// The judged, passed run in `dir`, replayed: each file's host, incarnation,
/// whether it crashed, and its readings. Every file passes.
fn passing(dir: &Path) -> Vec<(HostIx, u32, bool, u64)> {
    meter_capture::judge(dir, None).unwrap();
    meter_capture::replay_run(dir)
        .unwrap()
        .into_iter()
        .map(|f| {
            let l = f.listed;
            assert_eq!(f.problem, None, "{} {}", l.host, l.incarnation);
            (l.host, l.incarnation, l.crashed, l.readings)
        })
        .collect()
}

#[test]
fn a_meter_run_passes_with_a_node_that_went_or_came_before_its_meter_was_asked() {
    type Case = fn(&mut Scenario);
    let end = Duration::from_secs(15);
    let cases: [(&str, Case, (HostIx, u32, bool)); 3] = [
        (
            "crashes",
            |s| {
                s.at(
                    Duration::from_millis(1),
                    Fault::Depart(RELAY, Departure::Abrupt),
                );
            },
            (RELAY, 1, true),
        ),
        (
            "arrives",
            |s| s.hosts[RELAY].arrive_at = Some(s.duration - Duration::from_millis(1)),
            (RELAY, 1, false),
        ),
        (
            "restarts",
            |s| {
                s.at(Duration::from_secs(5), Fault::Crash(RELAY));
                s.at(s.duration - Duration::from_millis(1), Fault::Restart(RELAY));
            },
            (RELAY, 2, false),
        ),
    ];
    for (name, case, (host, incarnation, crashed)) in cases {
        let (at, mut s) = captured(&format!("meter-unasked-{name}"));
        assert_eq!(s.duration, end);
        case(&mut s);
        run(s, SIM_SEED).unwrap();
        let files = passing(&at);
        let unasked = (host, incarnation, crashed, 0);
        assert!(files.contains(&unasked), "{name}: {files:?}");
    }
}

/// Takes every question out of the capture of `file` in the run at `dir`, and
/// lists what is left, as a writer that left the questions out would.
fn unask(dir: &Path, file: &str) {
    let path = dir.join(file);
    let whole = std::fs::read(&path).unwrap();
    let mut reader = Reader::new(&whole[..]).unwrap();
    // Each record's start, and whether it is a question.
    let mut records = Vec::new();
    while let Some(e) = reader.next_record() {
        let e = e.unwrap();
        let question = match e.record {
            Record::Meter(body) => matches!(
                meter::decode(e.time, body).unwrap(),
                meter::MeterEntry::Record(MeterRecord {
                    input: MeterInput::Info,
                    ..
                })
            ),
            _ => false,
        };
        records.push((e.offset as usize, question));
    }
    let mut kept = whole[..records[0].0].to_vec();
    let ends = records.iter().skip(1).map(|r| r.0).chain([whole.len()]);
    for (&(from, question), to) in records.iter().zip(ends) {
        if !question {
            kept.extend_from_slice(&whole[from..to]);
        }
    }
    std::fs::write(&path, &kept).unwrap();
    let asked = records.iter().filter(|r| r.1).count() as u64;
    let manifest = std::fs::read_to_string(dir.join(MANIFEST)).unwrap();
    let lines: Vec<String> = manifest
        .lines()
        .map(|line| {
            let mut v: serde_json::Value = serde_json::from_str(line).unwrap();
            if v["file"] == file {
                v["records"] = (v["records"].as_u64().unwrap() - asked).into();
                v["readings"] = 0.into();
                v["bytes"] = kept.len().into();
                v["sha256"] = hex::encode(Sha256::digest(&kept)).into();
            }
            v.to_string()
        })
        .collect();
    std::fs::write(dir.join(MANIFEST), lines.join("\n")).unwrap();
}

#[test]
fn a_meter_run_without_the_readings_it_should_have_doesnt_pass() {
    let (at, s) = captured("meter-vacuous");
    run(s, SIM_SEED).unwrap();
    let files = passing(&at);
    assert!(files.iter().all(|f| f.3 > 0), "{files:?}");
    let names: Vec<String> = meter_capture::manifest(&at)
        .unwrap()
        .files
        .into_iter()
        .map(|f| f.file)
        .collect();
    // One node's log without its questions: it ticked its meter and stayed.
    unask(&at, &names[RELAY]);
    let replayed = meter_capture::replay_run(&at).unwrap();
    for (i, f) in replayed.iter().enumerate() {
        let problem = f.problem.as_deref().unwrap_or_default();
        assert_eq!(problem.contains("no reading"), i == RELAY, "{i}: {problem}");
    }
    // Every node's, and as of nodes that crashed: no file is at fault, and
    // the run holds no reading.
    for name in &names {
        unask(&at, name);
    }
    let manifest = std::fs::read_to_string(at.join(MANIFEST)).unwrap();
    let crashed = manifest.replace("\"crashed\":false", "\"crashed\":true");
    std::fs::write(at.join(MANIFEST), crashed).unwrap();
    let e = meter_capture::replay_run(&at).unwrap_err();
    assert!(e.contains("no reading to check in any file"), "{e}");
}

/// The records of the meter capture at `path`.
fn records(path: &Path) -> Vec<MeterRecord> {
    let mut out = Vec::new();
    let truncated = meter_capture::read(path, |r| {
        out.push(r);
        Ok(())
    })
    .unwrap();
    assert!(!truncated);
    out
}

/// The budgets' measured slots of a run's records.
fn measured_slots(records: &[MeterRecord]) -> usize {
    records
        .iter()
        .filter_map(|r| match &r.input {
            MeterInput::Tick(t) => Some(t),
            _ => None,
        })
        .flat_map(|t| t.swarms.iter().filter_map(|s| s.budget.as_ref()))
        .map(|b| b.slots)
        .sum()
}

#[test]
fn an_extraction_holds_the_inputs_alone_which_give_the_readings() {
    let at = dir("meter-extract");
    let mut s = roles(Links::Tcp, &["uplink-meter"]);
    s.meter_capture = Some(at.clone());
    run(s, SIM_SEED).unwrap();
    meter_capture::judge(&at, None).unwrap();
    let out = dir("meter-extracted");
    std::fs::create_dir_all(&out).unwrap();
    let (mut slots, mut readings) = (0, 0);
    let origin = EXTRACT_ORIGIN.unix_nanos();
    for (host, incarnation, _, _, path) in listed(&at) {
        let dst = out.join(format!("{host}-{incarnation}.ppcap.zst"));
        let x = meter_capture::extract(&path, &dst).unwrap();
        let (was, got) = (records(&path), records(&dst));
        assert_eq!(x.records, was.len() as u64);
        assert!(x.readings > 0 && !x.truncated);
        assert_eq!(measured_slots(&got), 0);
        slots += measured_slots(&was);
        let times: Vec<i64> = was
            .iter()
            .filter(|r| !r.at.is_nil())
            .map(|r| r.at.unix_nanos())
            .collect();
        let moved = |t: &i64| t - x.shift_ns.unwrap();
        assert_eq!(
            (x.first_ns, x.last_ns),
            (times.first().map(moved), times.last().map(moved))
        );
        // Everything but what `strip` takes out and `Rebase` moves is as it
        // was, and the live meter's answers come of it again.
        let grid = EXTRACT_GRID.as_nanos();
        assert_eq!(
            x.shift_ns,
            Some((times[0] - origin).div_euclid(grid) * grid)
        );
        let mut rebase = Rebase::default();
        assert_eq!(was.len(), got.len());
        let mut replay = MeterReplay::live();
        for (a, b) in was.into_iter().zip(&got) {
            assert!(b.read.is_none());
            let answer = replay.apply(b);
            if let Some(read) = a.read {
                readings += 1;
                assert!(answer.is_some_and(|got| read.same_bits(&got)), "{host}");
            }
            let mut stripped = a;
            meter_capture::strip(&mut stripped);
            rebase.apply(&mut stripped).unwrap();
            assert_eq!(format!("{stripped:?}"), format!("{b:?}"));
        }
        // The file is a header that names nothing and the log.
        let packed = std::fs::read(&dst).unwrap();
        let bytes = zstd::stream::decode_all(&packed[..]).unwrap();
        let mut reader = Reader::new(&bytes[..]).unwrap();
        assert!(reader.header().node.is_empty() && reader.header().label.is_empty());
        while let Some(e) = reader.next_record() {
            assert!(matches!(e.unwrap().record, Record::Meter(_)));
        }
        // A file is written once.
        assert!(meter_capture::extract(&path, &dst).is_err());
    }
    // The run had both to take out.
    assert!(slots > 0 && readings > 0);
}

/// A candidate that keeps what it is handed.
#[derive(Clone, Default)]
struct Probe(Rc<RefCell<Vec<(Time, MeterInput)>>>);

impl CandidateMeter for Probe {
    fn input(&mut self, at: Time, input: &Delivered) {
        self.0.borrow_mut().push((at, input.get().clone()));
    }

    fn reading(&mut self, _: Time) -> Option<f64> {
        None
    }
}

/// Neither a replay nor a study of a node's inputs hands a candidate a seed's
/// budget or which meter drove, and everything else it is handed is as logged.
/// The references take the records whole.
#[test]
fn a_candidate_is_handed_nothing_of_the_driving_meter() {
    let at = dir("meter-delivered");
    let mut s = roles(Links::Tcp, &["push-read", "uplink-meter"]);
    s.meter_capture = Some(at.clone());
    run(s, SIM_SEED).unwrap();
    meter_capture::judge(&at, None).unwrap();
    let (_, _, _, _, path) = listed(&at).into_iter().find(|f| f.0 == SEED).unwrap();
    let logged = records(&path);
    let budgets = |input: &MeterInput| match input {
        MeterInput::Tick(t) => t.swarms.iter().filter(|s| s.budget.is_some()).count(),
        _ => 0,
    };
    assert!(logged.iter().map(|r| budgets(&r.input)).sum::<usize>() > 0);
    let pick = |input: &MeterInput| matches!(input, MeterInput::Meter(_));
    assert!(logged.iter().any(|r| pick(&r.input)));
    let wanted: Vec<(Time, MeterInput)> = logged
        .into_iter()
        .filter(|r| !pick(&r.input))
        .map(|mut r| {
            if let MeterInput::Tick(t) = &mut r.input {
                t.swarms.iter_mut().for_each(|s| s.budget = None);
            }
            (r.at, r.input)
        })
        .collect();

    let probe = Probe::default();
    let boxed: Box<dyn CandidateMeter> = Box::new(probe.clone());
    let bytes = std::fs::read(&path).unwrap();
    let mut out = Vec::new();
    inputs::replay(&bytes[..], false, &mut boxed.into(), &mut out).unwrap();
    assert_eq!(*probe.0.borrow(), wanted);

    let mut studied = Vec::new();
    meter_capture::study(&path, |at, input| {
        studied.push((at, input.get().clone()));
        Ok(())
    })
    .unwrap();
    assert_eq!(studied, wanted);

    // The uplink meter's reference reads the node's budget: its readings are
    // those of a replay of the whole records.
    let mut whole = MeterReplay::uplink();
    let mut expected = String::new();
    for r in records(&path) {
        whole.apply(&r);
        if matches!(r.input, MeterInput::Tick(_)) {
            let read = whole.uplink_capacity().filter(|x| x.is_finite());
            expected += &read.map_or_else(|| "null".to_owned(), |x| x.to_string());
            expected.push('\n');
        }
    }
    let mut uplink = inputs::candidate("uplink").unwrap();
    let mut out = Vec::new();
    inputs::replay(&bytes[..], false, &mut uplink, &mut out).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), expected);
}

/// Every time a record holds, and every stamp (ns).
fn times_of(r: &MeterRecord) -> (Vec<Time>, Vec<i64>) {
    let (mut times, mut stamps) = (vec![r.at], Vec::new());
    match &r.input {
        MeterInput::PeerRemoved { clock, .. } => times.push(*clock),
        MeterInput::Tick(t) => {
            times.extend(t.links.iter().filter_map(|(_, p)| Some(p.as_ref()?.at)));
            times.extend(t.reports.iter().map(|r| r.at));
        }
        MeterInput::Received { read, .. } => {
            stamps.extend(
                [read.started, read.read]
                    .into_iter()
                    .flatten()
                    .map(|s| s.as_nanos()),
            );
        }
        _ => {}
    }
    times.retain(|t| !t.is_nil());
    (times, stamps)
}

/// A run's hosts' clocks are off true time, each by its own skew and all by
/// the run's phase, and their stamps count from their starts: nothing of
/// either is left in what is extracted but the phase, with the skews cut to
/// the extraction's grid.
#[test]
fn an_extraction_tells_no_host_by_its_clock() {
    let grid = EXTRACT_GRID.as_nanos();
    let (mut firsts, mut paths, mut reports) = (BTreeSet::new(), 0, 0);
    for (name, seed, phase) in [
        ("meter-clocks-a", SIM_SEED, 37),
        ("meter-clocks-b", SIM_SEED + 1, 81),
    ] {
        let at = dir(name);
        let mut s = roles(Links::Tcp, &["push-read", "uplink-meter"]);
        s.meter_capture = Some(at.clone());
        s.clock_grid = Some(EXTRACT_GRID);
        s.epoch_phase = Some(Duration::from_millis(phase));
        let run_ns = s.duration.as_nanos() as i64 + 1_000_000_000;
        run(s, seed).unwrap();
        meter_capture::judge(&at, None).unwrap();
        let out = dir(&format!("{name}-extracted"));
        std::fs::create_dir_all(&out).unwrap();
        let listed = listed(&at);
        // Every host's clock reads the same place in the grid at one instant.
        let places: BTreeSet<i64> = meter_capture::manifest(&at)
            .unwrap()
            .files
            .iter()
            .map(|f| f.t0_ns.rem_euclid(grid))
            .collect();
        assert_eq!(places.len(), 1, "{places:?}");
        for (host, incarnation, _, _, path) in listed {
            let dst = out.join(format!("{host}-{incarnation}.ppcap.zst"));
            meter_capture::extract(&path, &dst).unwrap();
            let was = records(&path).into_iter().find(|r| !r.at.is_nil()).unwrap();
            firsts.insert(was.at.unix_nanos());
            let bytes = zstd::stream::decode_all(&std::fs::read(&dst).unwrap()[..]).unwrap();
            assert_eq!(
                Reader::new(&bytes[..]).unwrap().header().origin,
                EXTRACT_ORIGIN
            );
            let got = records(&dst);
            let first = got.iter().find(|r| !r.at.is_nil()).unwrap();
            let left = (first.at - EXTRACT_ORIGIN).as_nanos();
            assert!((0..grid).contains(&left), "{host}: {left}");
            let mut stamped = None;
            for r in &got {
                let (times, stamps) = times_of(r);
                if let MeterInput::Tick(t) = &r.input {
                    paths += usize::from(t.links.iter().any(|(_, p)| p.is_some()));
                    reports += usize::from(!t.reports.is_empty());
                }
                for t in times {
                    let since = (t - EXTRACT_ORIGIN).as_nanos();
                    assert!((0..=run_ns).contains(&since), "{host}: {since}");
                }
                for s in stamps {
                    stamped.get_or_insert((s, (r.at - EXTRACT_ORIGIN).as_nanos()));
                    assert!((-1_000_000_000..=run_ns).contains(&s), "{host}: {s}");
                }
            }
            let (stamp, at) = stamped.unwrap();
            assert_eq!(stamp, at, "{host}");
        }
    }
    // The nodes' own times differed, and there was something of each to move.
    assert!(firsts.len() > 2 && paths > 0 && reports > 0);
}

#[test]
fn an_extraction_refuses_what_a_replay_cant_check() {
    let out = dir("meter-extract-refused");
    std::fs::create_dir_all(&out).unwrap();
    let unanswered = written("meter-unanswered", &[MeterInput::Info]);
    let e = meter_capture::extract(&unanswered, &out.join("a.zst")).unwrap_err();
    assert!(e.contains("without the live answer"), "{e}");
    let hinted = written("meter-extract-told", &[MeterInput::Hint(Some(1))]);
    let e = meter_capture::extract(&hinted, &out.join("b.zst")).unwrap_err();
    assert!(e.contains("told a capacity"), "{e}");
}
