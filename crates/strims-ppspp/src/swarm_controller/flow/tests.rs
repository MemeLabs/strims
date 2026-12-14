// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Unit tests for the `flow` swarm controller subsystems.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::collections::BTreeMap;

use slotmap::SlotMap;
use strims_base::time::{Duration, Time};
use strims_binmap::{Bin, Map};

use crate::codec::{Announce, AnnounceEntry, Delays};
use crate::loop_meter::{CongestionLevel, LoopReading, PeerLinkInfo};
use crate::runner::PeerKey;
use crate::swarm_controller::flow::budget::{INITIAL_BUDGET_BPS, UplinkBudget};
use crate::swarm_controller::flow::pull::{HaveUnion, PullPeer};
use crate::swarm_controller::flow::push::{
    CandStream, ParentState, RelayPush, STALL_EVICT, StreamRate,
};
use crate::swarm_controller::flow::seed::SeedAllocator;
use crate::swarm_controller::flow::wire::{PeerReputation, PeerTier};

fn t(ms: i64) -> Time {
    Time::from_unix_millis(1_700_000_000_000 + ms)
}

fn make_peers(n: usize) -> Vec<PeerKey> {
    let mut m: SlotMap<PeerKey, ()> = SlotMap::with_key();
    (0..n).map(|_| m.insert(())).collect()
}

/// Ticks `b` at `ms` with `committed` bytes/s pushed and demand `unmet`, on
/// a seed (`seeds`) or a relay.
fn tick_budget(
    b: &mut UplinkBudget,
    ms: i64,
    r: &LoopReading,
    committed: f64,
    unmet: bool,
    seeds: bool,
) {
    b.tick(
        t(ms),
        r,
        committed,
        unmet,
        16_000.0,
        4,
        1.0,
        seeds,
        !seeds,
        None,
        None,
    );
}

fn clear_reading() -> LoopReading {
    LoopReading {
        delivered_bps: 120_000.0,
        write_rate_bps: 120_000.0,
        shared_queue: Some(Duration::ZERO),
        congestion: CongestionLevel::Clear,
        active_links: 2,
        ..LoopReading::default()
    }
}

#[test]
fn seed_budget_probes_up_when_clear_and_cuts_fast_on_congestion() {
    let mut b = UplinkBudget::default();
    assert_eq!(b.push_budget_bps(), INITIAL_BUDGET_BPS);
    let clear = clear_reading();
    tick_budget(&mut b, 0, &clear, 260_000.0, true, true);
    let after_probe = b.push_budget_bps();
    assert!(after_probe > INITIAL_BUDGET_BPS);

    let congested = LoopReading {
        congestion: CongestionLevel::Congested,
        delivered_bps: 100_000.0,
        ..clear
    };
    tick_budget(&mut b, 600, &congested, after_probe, true, true);
    assert!(b.push_budget_bps() < 90_000.0);
}

#[test]
fn relay_stops_admitting_on_congestion_and_keeps_its_children() {
    let mut b = UplinkBudget::default();
    let clear = clear_reading();
    tick_budget(&mut b, 0, &clear, 260_000.0, true, false);
    let after_probe = b.push_budget_bps();
    assert!(after_probe > 150_000.0);

    // One Congested reading: no admission past what is committed, and every
    // child kept, though the delivered rate reads far lower.
    let congested = LoopReading {
        congestion: CongestionLevel::Congested,
        delivered_bps: 100_000.0,
        ..clear
    };
    tick_budget(&mut b, 600, &congested, 150_000.0, true, false);
    assert_eq!(b.push_budget_bps(), 150_000.0);
}

#[test]
fn relay_probes_stay_near_its_capacity_reading() {
    let mut b = UplinkBudget::default();
    let clear = LoopReading {
        capacity_bps: Some(1_000_000.0),
        delivered_bps: 1_000_000.0,
        write_rate_bps: 1_000_000.0,
        ..clear_reading()
    };
    for i in 0..50 {
        let committed = b.push_budget_bps();
        tick_budget(&mut b, i * 200, &clear, committed, true, false);
    }
    let budget = b.push_budget_bps();
    assert!(budget > 1_000_000.0, "{budget}");
    assert!(budget <= 1_000_000.0 * 1.25 + 16_000.0, "{budget}");
}

#[test]
fn small_relay_cuts_fast_on_congestion() {
    // A relay committed to under RELAY_KEEP_COPIES copies sheds as a seed
    // does: its children go to its neighbours or the seed.
    let mut b = UplinkBudget::default();
    let clear = clear_reading();
    tick_budget(&mut b, 0, &clear, 260_000.0, true, false);
    let congested = LoopReading {
        congestion: CongestionLevel::Congested,
        delivered_bps: 100_000.0,
        ..clear
    };
    b.tick(
        t(600),
        &congested,
        150_000.0,
        true,
        16_000.0,
        4,
        1.0,
        false,
        false,
        None,
        None,
    );
    assert!(b.push_budget_bps() < 90_000.0);
}

#[test]
fn defectors_are_gated_on_congestion_and_throttled_when_clear() {
    let mut b = UplinkBudget::default();
    let clear = LoopReading {
        congestion: CongestionLevel::Clear,
        ..LoopReading::default()
    };
    b.tick(
        t(0),
        &clear,
        0.0,
        false,
        16_000.0,
        2,
        1.0,
        false,
        false,
        None,
        None,
    );
    assert!(b.admits_answer(t(0), PeerTier::Contributor));
    assert!(b.admits_answer(t(0), PeerTier::Defector));
    b.spend_answer(t(0), PeerTier::Defector, 16_384);
    assert!(!b.admits_answer(t(10), PeerTier::Defector));
    assert!(b.admits_answer(t(10), PeerTier::Contributor));

    let cong = LoopReading {
        congestion: CongestionLevel::Congested,
        delivered_bps: 200_000.0,
        ..clear
    };
    b.tick(
        t(500),
        &cong,
        150_000.0,
        false,
        16_000.0,
        2,
        1.0,
        false,
        false,
        None,
        None,
    );
    assert!(!b.admits_answer(t(500), PeerTier::Defector));
}

#[test]
fn seed_allocator_evicts_dead_holder_quickly_and_covers_all_streams() {
    let peers = make_peers(3);
    let mut seed = SeedAllocator::new(4);
    for &p in &peers {
        seed.add_peer(p);
    }
    for s in 0..4u16 {
        let (ok, _) = seed.on_request(peers[0], s, Bin(0), t(0), PeerTier::Participant, None, 4);
        assert!(ok);
    }
    assert_eq!(seed.peer_stream_count(peers[0]), 4);

    // Peer 0 goes abruptly silent while the seed's own uplink has a 60 ms
    // standing queue (competing upload): must NOT self-evict healthy holders.
    let dead_link = PeerLinkInfo {
        echo_age: Duration::from_millis(700),
        stalled: true,
        ..PeerLinkInfo::default()
    };
    let a_q1 = seed.reconcile(
        t(100),
        4,
        16_000.0,
        CongestionLevel::Clear,
        Some(Duration::from_millis(60)),
        |_| PeerTier::Participant,
        |p| (p == peers[0]).then_some(dead_link),
        |_| true,
    );
    assert!(a_q1.close.is_empty());
    let a_q2 = seed.reconcile(
        t(900),
        4,
        16_000.0,
        CongestionLevel::Clear,
        Some(Duration::from_millis(60)),
        |_| PeerTier::Participant,
        |p| (p == peers[0]).then_some(dead_link),
        |_| true,
    );
    assert!(a_q2.close.is_empty());
    assert_eq!(seed.peer_stream_count(peers[0]), 4);

    // Once the seed's own uplink is clear, abrupt silence evicts within 600 ms.
    let a1 = seed.reconcile(
        t(1200),
        4,
        16_000.0,
        CongestionLevel::Clear,
        None,
        |_| PeerTier::Participant,
        |p| (p == peers[0]).then_some(dead_link),
        |_| true,
    );
    assert!(a1.close.is_empty());
    let a2 = seed.reconcile(
        t(1900),
        4,
        16_000.0,
        CongestionLevel::Clear,
        None,
        |_| PeerTier::Participant,
        |p| (p == peers[0]).then_some(dead_link),
        |_| true,
    );
    assert_eq!(a2.close.len(), 4);
    assert_eq!(seed.peer_stream_count(peers[0]), 0);
}

#[test]
fn zero_delivery_parent_pruned_immediately_for_liar_isolation() {
    let peers = make_peers(1);
    let mut p = ParentState::new(peers[0], Bin(0), 100.0, t(0));
    p.on_miss(Bin(0));
    assert_eq!(p.should_prune(t(200)), None);
    p.on_miss(Bin(2));
    assert_eq!(p.should_prune(t(250)), Some(true));
}

#[test]
fn relay_sheds_defectors_and_extra_streams_before_interior() {
    let peers = make_peers(3);
    let mut r = RelayPush::default();
    let tier_fn = |p| {
        if p == peers[0] {
            PeerTier::Contributor
        } else {
            PeerTier::Participant
        }
    };
    assert!(
        r.on_request(
            peers[0],
            0,
            Bin(0),
            t(0),
            PeerTier::Contributor,
            false,
            true,
            0.0,
            100_000.0,
            30_000.0,
            tier_fn,
        )
        .0
    );
    assert_eq!(r.interior, Some(0));
    assert!(
        r.on_request(
            peers[1],
            0,
            Bin(0),
            t(50),
            PeerTier::Participant,
            false,
            true,
            30_000.0,
            100_000.0,
            30_000.0,
            tier_fn,
        )
        .0
    );
    assert!(
        r.on_request(
            peers[2],
            1,
            Bin(0),
            t(100),
            PeerTier::Participant,
            false,
            true,
            60_000.0,
            100_000.0,
            30_000.0,
            tier_fn,
        )
        .0
    );
    // Shed 30 KB/s excess -> redundant subscriber on stream 0 (`peers[1]`) sheds
    // BEFORE the sole subscriber on stream 1 (`peers[2]`), keeping both streams covered.
    let closed = r.shed(t(200), 30_000.0, 30_000.0, Duration::ZERO, tier_fn, |_| {
        None
    });
    assert_eq!(closed, vec![(peers[1], 0)]);
    assert_eq!(r.stream_subs(0), 1);
    assert_eq!(r.stream_subs(1), 1);
    // Shed another 30 KB/s -> now all streams have cov == 1, so extra stream 1 sheds before interior 0.
    let closed2 = r.shed(t(300), 30_000.0, 30_000.0, Duration::ZERO, tier_fn, |_| {
        None
    });
    assert_eq!(closed2, vec![(peers[2], 1)]);
    assert_eq!(r.total_subs(), 1);
}

#[test]
fn relay_evicts_a_stalled_child_once_it_stays_stalled() {
    let peers = make_peers(3);
    let mut r = RelayPush::default();
    for (i, &p) in peers.iter().enumerate() {
        assert!(
            r.on_request(
                p,
                0,
                Bin(0),
                t(0),
                PeerTier::Participant,
                false,
                true,
                i as f64 * 30_000.0,
                1_000_000.0,
                30_000.0,
                |_| PeerTier::Participant,
            )
            .0
        );
    }
    let stalled = PeerLinkInfo {
        stalled: true,
        ..PeerLinkInfo::default()
    };
    let d = peers[2];
    let tier = move |p| {
        if p == d {
            PeerTier::Defector
        } else {
            PeerTier::Participant
        }
    };
    // peers[0] stalls on and on, peers[1] for a moment; the defector goes at once.
    let (a, b) = (peers[0], peers[1]);
    let link = move |at: i64| move |p: PeerKey| (p == a || (p == b && at < 500)).then_some(stalled);
    assert_eq!(
        r.shed(t(100), 0.0, 30_000.0, STALL_EVICT, tier, link(100)),
        vec![(peers[2], 0)]
    );
    for at in (200..2_100).step_by(100) {
        assert!(
            r.shed(t(at), 0.0, 30_000.0, STALL_EVICT, tier, link(at))
                .is_empty(),
            "at {at}"
        );
    }
    assert_eq!(
        r.shed(t(2_100), 0.0, 30_000.0, STALL_EVICT, tier, link(2_100)),
        vec![(peers[0], 0)]
    );
    assert_eq!(r.total_subs(), 1);
}

#[test]
fn stream_rate_ignores_the_order_chunks_arrive_in() {
    // 128 chunks of 4 KiB a second, signed every 10 ms; every tenth arrives
    // half a second late, behind newer ones.
    let mut r = StreamRate::default();
    let mut late = Vec::new();
    let mut peak = 0.0f64;
    for i in 0..1_000i64 {
        let signed = t(i * 10);
        if i % 10 == 3 {
            late.push((i + 50, signed));
        } else {
            r.observe(1, 4096, Some(signed), signed);
        }
        while late.first().is_some_and(|&(due, _)| due <= i) {
            let (_, s) = late.remove(0);
            r.observe(1, 4096, Some(s), t(i * 10));
        }
        if i >= 300 {
            peak = peak.max(r.swarm_rate_bps());
        }
    }
    let rate = 4096.0 * 100.0;
    assert!(peak < rate * 1.1, "{peak} against {rate}");
}

#[test]
fn pull_coalesces_power_of_two_aligned_ranges() {
    let mut pp = PullPeer::new(4096);
    for i in 0..4u64 {
        pp.unsent.push_back(Bin(i * 2));
    }
    let (req_bin, chunks) = pp.pop_coalesced_request().unwrap();
    assert_eq!(req_bin.base_length(), 4);
    assert_eq!(chunks.len(), 4);
    assert!(pp.unsent.is_empty());
}

#[test]
fn pull_cwnd_trims_under_queue_excess_and_floor_ignores_srtt_inflation() {
    let mut pp = PullPeer::new(4096);
    // Establish a 30 ms base RTT and grow cwnd while clear.
    for i in 0..8 {
        pp.on_answered(4096, Duration::from_millis(30), 4096, t(i * 50));
    }
    let peak_cwnd = pp.cwnd_bytes;
    assert!(peak_cwnd > 4096 * 4);

    // Queueing drives answer RTT up to 300 ms: cwnd must trim, and
    // `refresh_floor` must NOT inflate cwnd using the queued `srtt`.
    for i in 0..8 {
        pp.on_answered(4096, Duration::from_millis(300), 4096, t(500 + i * 50));
    }
    let trimmed = pp.cwnd_bytes;
    assert!(trimmed < peak_cwnd);
    pp.refresh_floor(400_000.0, 4096);
    assert_eq!(pp.cwnd_bytes, trimmed);
}

#[test]
fn reputation_classifies_silent_peers_as_defectors_after_grace() {
    let mut rep = PeerReputation::new(t(0));
    assert_eq!(rep.tier(t(1000), 0), PeerTier::Newcomer);
    assert_eq!(rep.tier(t(4000), 0), PeerTier::Defector);
    rep.note_have(t(4100));
    assert_eq!(rep.tier(t(4200), 0), PeerTier::Participant);
    rep.note_valid_data(t(4300), true, false);
    assert_eq!(rep.tier(t(4400), 10_000), PeerTier::Contributor);
    rep.add_liar_strike(t(4500));
    assert_eq!(rep.tier(t(4600), 10_000), PeerTier::Defector);
}

#[test]
fn reputation_protects_verified_peers_from_timeout_strikes_and_debounces() {
    // An unverified peer failing probes/pushes is struck immediately and debounced
    // within its active strike window so simultaneous multi-stream prunes do not
    // jump straight to a 60 s ban.
    let mut liar = PeerReputation::new(t(0));
    liar.note_have(t(100));
    liar.add_timeout_liar_strike(t(600));
    liar.add_timeout_liar_strike(t(600));
    assert_eq!(liar.liar_strikes, 1);
    assert_eq!(liar.tier(t(700), 0), PeerTier::Defector);

    // An honest peer that has delivered verified data is protected from false
    // timeout/prune strikes during transient congestion bursts.
    let mut relay = PeerReputation::new(t(0));
    relay.note_valid_data(t(500), true, true);
    relay.add_timeout_liar_strike(t(5000));
    assert_eq!(relay.liar_strikes, 0);
    assert_eq!(relay.tier(t(5100), 10_000), PeerTier::Contributor);
}

#[test]
fn cand_stream_enforces_causal_ahead_invariant() {
    let mut c = CandStream::default();
    c.observe_have(Bin(10), Duration::from_millis(20), false, t(100));
    assert!(c.is_ahead_of(Some(Bin(10))));
    assert!(!c.is_ahead_of(Some(Bin(12))));
    // Observing a chunk we ALREADY hold does not advance `ahead_chunk`.
    c.observe_have(Bin(14), Duration::from_millis(20), true, t(200));
    assert!(!c.is_ahead_of(Some(Bin(12))));
}

#[test]
fn seed_allocator_stripes_streams_and_sheds_worst_ranked_first() {
    let peers = make_peers(4);
    let mut seed = SeedAllocator::new(16);
    for &p in &peers {
        seed.add_peer(p);
    }
    seed.note_rtt(peers[0], Duration::from_millis(20));
    seed.note_rtt(peers[1], Duration::from_millis(25));
    seed.note_rtt(peers[2], Duration::from_millis(90));
    seed.note_rtt(peers[3], Duration::from_millis(95));
    // Peer 0 joins first and temporarily covers all 16 streams (1 copy = 16 slots).
    for s in 0..16u16 {
        let (ok, disp) =
            seed.on_request(peers[0], s, Bin(0), t(0), PeerTier::Participant, None, 16);
        assert!(ok && disp.is_none());
    }
    assert_eq!(seed.peer_stream_count(peers[0]), 16);

    // Peers 1..3 join and request all 16 streams -> rebalance to <= 8 streams each.
    for &p in &peers[1..] {
        for s in 0..16u16 {
            let _ = seed.on_request(p, s, Bin(0), t(10), PeerTier::Participant, None, 16);
        }
    }
    assert_eq!(seed.total_slots(), 16);
    for &p in &peers {
        assert!(seed.peer_stream_count(p) <= 8);
    }

    // Budget rises to 2 copies (32 slots) then halves back to 1 copy (16 slots):
    // shedding drops higher-RTT holders before low-RTT holders.
    for &p in &peers {
        for s in 0..16u16 {
            let _ = seed.on_request(p, s, Bin(0), t(100), PeerTier::Participant, None, 32);
        }
    }
    assert_eq!(seed.total_slots(), 32);
    let a = seed.reconcile(
        t(400),
        16,
        16_000.0,
        CongestionLevel::Clear,
        None,
        |_| PeerTier::Participant,
        |_| None,
        |_| true,
    );
    assert_eq!(a.close.len(), 16);
    assert_eq!(seed.total_slots(), 16);
    assert!(seed.peer_stream_count(peers[0]) + seed.peer_stream_count(peers[1]) >= 8);
}

/// Reports to `seed` from each of `reporters` that the holder it knows as
/// `id` served them `stream` well.
fn vouch(
    seed: &mut SeedAllocator,
    reporters: &[PeerKey],
    id: &[u8],
    stream: u16,
    ids: &BTreeMap<Vec<u8>, PeerKey>,
    now: Time,
) {
    let entry = [AnnounceEntry {
        stream,
        hits: 10,
        late: 0,
        misses: 0,
        oldest_miss: None,
        hit_delays: Delays::default(),
        repairs: Delays::default(),
        parent: id,
    }];
    let report = Announce::new(&entry).unwrap();
    for &r in reporters {
        seed.on_announce(r, &report, now, PeerTier::Participant, ids);
    }
}

#[test]
fn seed_keeps_the_streams_of_a_holder_most_reporters_vouch_for() {
    // h holds all 16 streams and v a second copy of one. All five
    // reporters vouch for h and two for v: v is proven, h a hub.
    let peers = make_peers(7);
    let (h, v, reporters) = (peers[0], peers[1], &peers[2..]);
    let ids: BTreeMap<Vec<u8>, PeerKey> = [(b"h".to_vec(), h), (b"v".to_vec(), v)]
        .into_iter()
        .collect();
    let mut seed = SeedAllocator::new(16);
    for &p in &peers {
        seed.add_peer(p);
    }
    for s in 0..16u16 {
        assert!(
            seed.on_request(h, s, Bin(0), t(0), PeerTier::Participant, None, 32)
                .0
        );
    }
    assert!(
        seed.on_request(v, 0, Bin(0), t(0), PeerTier::Participant, None, 32)
            .0
    );
    vouch(&mut seed, reporters, b"h", 1, &ids, t(100));
    vouch(&mut seed, &reporters[..2], b"v", 0, &ids, t(100));
    let reconcile = |seed: &mut SeedAllocator, ms, slots| {
        seed.reconcile(
            t(ms),
            slots,
            16_000.0,
            CongestionLevel::Clear,
            None,
            |_| PeerTier::Participant,
            |_| None,
            |_| true,
        )
    };
    assert!(reconcile(&mut seed, 200, 32).close.is_empty());

    // At budget, v takes none of h's streams, though h holds more than
    // its share.
    let (ok, displaced) = seed.on_request(v, 5, Bin(0), t(300), PeerTier::Participant, None, 17);
    assert!(!ok && displaced.is_none());

    // A shed to one copy closes v's second copy, not h's.
    assert_eq!(reconcile(&mut seed, 400, 16).close, vec![(v, 0)]);
    assert_eq!(seed.peer_stream_count(h), 16);
}

#[test]
fn relay_sheds_on_a_held_shortfall_but_not_a_latency_step() {
    let mut b = UplinkBudget::default();
    // Flat latency step (80 ms queue reading) while keeping up (delivered == committed):
    // must NOT cut push budget.
    let latency_step = LoopReading {
        delivered_bps: 200_000.0,
        write_rate_bps: 200_000.0,
        shared_queue: Some(Duration::from_millis(80)),
        congestion: CongestionLevel::Clear,
        active_links: 3,
        ..LoopReading::default()
    };
    for i in 0..8 {
        tick_budget(&mut b, i * 100, &latency_step, 200_000.0, false, false);
    }
    assert_eq!(b.push_budget_bps(), INITIAL_BUDGET_BPS);

    // Competing upload throttles the relay to 50 KB/s while 200 KB/s is committed
    // behind a 70 ms standing queue: it admits nothing more, keeps its children
    // until the strain has held SHED_HOLD, then sheds 5 % of the committed rate a
    // second, down to 0.85 of the delivered rate.
    let throttled = LoopReading {
        delivered_bps: 50_000.0,
        write_rate_bps: 50_000.0,
        shared_queue: Some(Duration::from_millis(70)),
        congestion: CongestionLevel::Clear,
        active_links: 3,
        ..LoopReading::default()
    };
    for i in 8..42 {
        tick_budget(&mut b, i * 100, &throttled, 200_000.0, false, false);
        assert_eq!(b.push_budget_bps(), 200_000.0, "at {i}");
    }
    tick_budget(&mut b, 4_200, &throttled, 200_000.0, false, false);
    assert_eq!(b.push_budget_bps(), 190_000.0);
    for i in 43..52 {
        tick_budget(&mut b, i * 100, &throttled, 200_000.0, false, false);
    }
    assert_eq!(b.push_budget_bps(), 190_000.0);
    tick_budget(&mut b, 5_200, &throttled, 200_000.0, false, false);
    assert_eq!(b.push_budget_bps(), 180_000.0);
    for i in 53..500 {
        tick_budget(&mut b, i * 100, &throttled, 200_000.0, false, false);
    }
    assert_eq!(b.push_budget_bps(), 42_500.0);
}

#[test]
fn have_union_stays_bounded_and_matches_reference() {
    let mut union = HaveUnion::default();
    let mut p1 = Map::new();
    let mut p2 = Map::new();

    // Two disjoint full-window bins (32768 chunks each): O(1) runs, not O(window).
    let b1 = Bin::new(15, 10);
    let b2 = Bin::new(15, 20);
    union.add_new_range(&p1, b1.base_left(), b1.base_right());
    p1.set(b1);
    union.add_new_range(&p2, b2.base_left(), b2.base_right());
    p2.set(b2);
    assert!(union.run_count() <= 4);
    assert!(union.map().filled_at(b1));
    assert!(union.map().filled_at(b2));

    // Partial trim of p1's first half leaves p1's second half and all of p2.
    let mid = Bin::new(0, b1.base_offset() + (1 << 14));
    union.remove_before(&p1, mid);
    p1.reset_before(mid);
    assert!(!union.map().filled_at(b1.base_left()));
    assert!(union.map().filled_at(mid));
    assert!(union.map().filled_at(b2));
    assert!(union.run_count() <= 4);

    // Removing both empties the map and collapses all runs.
    union.remove_map(&p1);
    union.remove_map(&p2);
    assert!(union.map().is_empty());
    assert_eq!(union.run_count(), 0);

    // Exhaustive equivalence against a per-chunk reference over small chunks.
    let mut maps = vec![Map::new(); 4];
    let mut counts = [0u32; 128];
    let mut state = 0x1234_5678_9abc_def0u64;
    let mut next_u64 = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        state
    };
    for _ in 0..400 {
        let p = (next_u64() as usize) % maps.len();
        match next_u64() % 4 {
            0 | 1 => {
                let layer = next_u64() % 4;
                let max_off = 128u64 >> layer;
                let off = next_u64() % max_off;
                let bin = Bin::new(layer, off);
                let (l, r) = bin.base();
                union.add_new_range(&maps[p], l, r);
                for idx in bin.base_offset()..(bin.base_offset() + bin.base_length()) {
                    if !maps[p].filled_at(Bin::new(0, idx)) {
                        counts[idx as usize] += 1;
                    }
                }
                maps[p].set(bin);
            }
            2 => {
                let cut_idx = next_u64() % 128;
                let cut = Bin::new(0, cut_idx);
                union.remove_before(&maps[p], cut);
                for idx in 0..cut_idx {
                    if maps[p].filled_at(Bin::new(0, idx)) {
                        counts[idx as usize] -= 1;
                    }
                }
                maps[p].reset_before(cut);
            }
            _ => {
                union.remove_map(&maps[p]);
                for idx in 0..128u64 {
                    if maps[p].filled_at(Bin::new(0, idx)) {
                        counts[idx as usize] -= 1;
                    }
                }
                maps[p] = Map::new();
            }
        }
        for (idx, &cnt) in counts.iter().enumerate() {
            assert_eq!(
                union.map().filled_at(Bin::new(0, idx as u64)),
                cnt > 0,
                "mismatch at chunk {idx}"
            );
        }
    }
}

#[test]
fn seed_reset_clears_hub_votes() {
    let peers = make_peers(10);
    let (h, v, reporters) = (peers[0], peers[1], &peers[2..]);
    let ids: BTreeMap<Vec<u8>, PeerKey> = [(b"h".to_vec(), h)].into_iter().collect();
    let mut seed = SeedAllocator::new(16);
    for &p in &peers {
        seed.add_peer(p);
    }
    for s in 0..16u16 {
        assert!(
            seed.on_request(h, s, Bin(0), t(0), PeerTier::Participant, None, 32)
                .0
        );
    }
    vouch(&mut seed, reporters, b"h", 1, &ids, t(100));
    seed.reconcile(
        t(200),
        32,
        16_000.0,
        CongestionLevel::Clear,
        None,
        |_| PeerTier::Participant,
        |_| None,
        |_| true,
    );
    // Epoch reset clears hub votes so h is no longer protected as a hub.
    seed.reset();
    for s in 0..16u16 {
        assert!(
            seed.on_request(h, s, Bin(0), t(300), PeerTier::Participant, None, 16)
                .0
        );
    }
    let (ok, displaced) = seed.on_request(v, 5, Bin(0), t(400), PeerTier::Participant, None, 16);
    assert!(ok && displaced == Some(h));
}

#[test]
fn seed_displaces_non_hub_behind_hub_on_same_stream() {
    let peers = make_peers(12);
    let (h, v, req, reporters) = (peers[0], peers[1], peers[2], &peers[3..]);
    let ids: BTreeMap<Vec<u8>, PeerKey> = [
        (b"h".to_vec(), h),
        (b"v".to_vec(), v),
        (b"req".to_vec(), req),
    ]
    .into_iter()
    .collect();
    let mut seed = SeedAllocator::new(16);
    for &p in &peers {
        seed.add_peer(p);
    }
    // Give h worse RTT (200 ms) than v (120 ms), and req best RTT (10 ms).
    let link = |rtt_ms| PeerLinkInfo {
        base_rtt: Some(Duration::from_millis(rtt_ms)),
        ..PeerLinkInfo::default()
    };
    assert!(
        seed.on_request(
            h,
            0,
            Bin(0),
            t(0),
            PeerTier::Participant,
            Some(link(200)),
            32
        )
        .0
    );
    assert!(
        seed.on_request(
            v,
            0,
            Bin(0),
            t(0),
            PeerTier::Participant,
            Some(link(120)),
            32
        )
        .0
    );
    assert!(
        seed.on_request(
            req,
            1,
            Bin(0),
            t(0),
            PeerTier::Participant,
            Some(link(10)),
            32
        )
        .0
    );
    // All 3 are proven relayers (proven_tier = 0), so h has the worst rank_key
    // on stream 0 (200 ms > 120 ms), while only h reaches hub_votes.
    vouch(&mut seed, reporters, b"h", 0, &ids, t(100));
    vouch(&mut seed, &reporters[..2], b"v", 0, &ids, t(100));
    vouch(&mut seed, &reporters[..2], b"req", 1, &ids, t(100));
    seed.reconcile(
        t(200),
        32,
        16_000.0,
        CongestionLevel::Clear,
        None,
        |_| PeerTier::Participant,
        |p| {
            if p == h {
                Some(link(200))
            } else if p == v {
                Some(link(120))
            } else if p == req {
                Some(link(10))
            } else {
                None
            }
        },
        |_| true,
    );
    // At budget after v's tenure elapses, req must skip the worse-ranked
    // protected hub h and displace the non-hub v.
    let (ok, displaced) = seed.on_request(
        req,
        0,
        Bin(0),
        t(15_000),
        PeerTier::Participant,
        Some(link(10)),
        2,
    );
    assert_eq!((ok, displaced), (true, Some(v)));
}
