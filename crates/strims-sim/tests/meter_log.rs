// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Runs with the nodes' meter logs on ([`Scenario::meter_log`]): the trace a
//! run without them gives, and a replay of each node's log that reads what its
//! meter read, to the bit, at a seed, a relay, a leaf and a node of two hybrid
//! swarms, over TCP, as browsers and over str0m, while a viewer of the seed
//! leaves.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use strims_base::time::Time;
use strims_node::event::MeterLogEntry;
use strims_ppspp::meter_log::{MeterInput, MeterLinkKind, MeterReading, MeterRecord, MeterReplay};
use strims_ppspp::{PushMode, SeedPolicy};
use strims_sim::calibration::striped;
use strims_sim::{
    Departure, Fault, HostIx, MeterLogs, Scenario, SctpProfile, SendBuffer, SwarmSpec, Transport,
    run,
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

/// `spec` run with every node's meter log kept: its trace and the logs.
fn logged(mut spec: Scenario) -> (String, Logs) {
    let (tx, rx) = mpsc::channel();
    spec.meter_log = Some(MeterLogs(Arc::new(move |h, incarnation, entry| {
        assert_eq!(incarnation, 1);
        match entry {
            MeterLogEntry::Record(r) => tx.send((h, r)).unwrap(),
            MeterLogEntry::Lost(n) => panic!("host {h} lost {n} records"),
        }
    })));
    let trace = run(spec, SIM_SEED).unwrap().trace_hash;
    let mut logs = Logs::new();
    for (h, r) in rx.try_iter() {
        logs.entry(h).or_default().push(r);
    }
    (trace, logs)
}

/// What a node's log held.
#[derive(Debug, Default)]
struct Seen {
    /// Readings asked, the uplink meter's, and those of them with a capacity.
    infos: usize,
    uplink: usize,
    uplink_read: usize,
    /// The most hybrid swarms of a tick, and the most children and open
    /// parents of one.
    swarms: usize,
    children: usize,
    parents: usize,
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

/// Replays a node's log, every reading checked.
fn replay(h: HostIx, links: Links, records: &[MeterRecord]) -> Seen {
    let mut live = MeterReplay::live();
    let mut busy = MeterReplay::busy();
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
                } else if seen.uplink == 0 {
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
                seen.reports += t.reports.len();
            }
            MeterInput::Unsent { bytes, .. } => seen.levels += usize::from(bytes.is_some()),
            MeterInput::Pushed { .. } => seen.pushed += 1,
            MeterInput::Meter { uplink, .. } => uplink_runs = *uplink,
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
    for exp in [&[][..], &["push-read"], &["uplink-meter"]] {
        let plain = run(roles(on, exp), SIM_SEED).unwrap();
        let (trace, logs) = logged(roles(on, exp));
        assert_eq!(plain.trace_hash, trace, "{exp:?}");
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
