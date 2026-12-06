// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The meter in a node: its links' ids, its units' and what it is fed.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::collections::BTreeSet;

use slotmap::SlotMap;
use strims_binmap::Bin;

use super::*;
use crate::push_read::ReadUnit;
use crate::swarm_controller::legacy::scheduler_peer::push::seed::ALLOC_UTILIZATION;
use crate::uplink_meter::program::Inputs;

fn at(ms: i64) -> Time {
    Time::from_unix_millis(1_700_000_000_000 + ms)
}

fn peers(n: usize) -> (SlotMap<PeerKey, ()>, Vec<PeerKey>) {
    let mut map = SlotMap::with_key();
    let keys = (0..n).map(|_| map.insert(())).collect();
    (map, keys)
}

fn swarms() -> [SwarmKey; 2] {
    let mut map: SlotMap<SwarmKey, ()> = SlotMap::with_key();
    [map.insert(()), map.insert(())]
}

fn load() -> SeedLoad {
    SeedLoad {
        copies: 2,
        copy_rate: 250_000.0,
        lowered: false,
        elapsed: Duration::SECOND,
    }
}

/// What a reading at `now` would read.
fn inputs(m: &mut NodeMeter, now: Time) -> Inputs {
    m.inputs(now, &load())
}

/// A report by `peer` of units of `swarm`, each by its number and bytes.
fn report(peer: PeerKey, swarm: SwarmKey, units: &[(u64, u32)]) -> PushReadReport {
    let mut out = [None; 2];
    for (slot, &(n, bytes)) in out.iter_mut().zip(units) {
        *slot = Some(ReadUnit {
            bin: Bin::new(3, n),
            bytes,
            span: Duration::from_millis(10),
        });
    }
    PushReadReport {
        peer,
        swarm,
        at: at(0),
        units: out,
    }
}

/// The units a reading takes of its first link, by their bytes.
fn units(i: &Inputs) -> Vec<u32> {
    let units = i.links[0].units.iter();
    units
        .filter(|u| u.bytes > 0.0)
        .map(|u| u.bytes as u32)
        .collect()
}

#[test]
fn a_unit_has_one_id_for_as_long_as_the_meter_keeps_it() {
    let [a, b] = swarms();
    let mut u = Units::default();
    // Two swarms' units of one number are two.
    let first = u.pushed(a, 7, 0);
    let other = u.pushed(b, 7, 0);
    assert_ne!(first, other);
    assert_eq!((u.id(a, 7), u.id(b, 7)), (Some(first), Some(other)));
    assert_eq!((u.id(a, 8), u.id(b, 8)), (None, None));
    // Its later frames, up to a second after the last, are its own.
    for step in [1, 50, 150, 250] {
        assert_eq!(u.pushed(a, 7, step), first, "{step}");
    }
    // The other's last take is over a second old: it goes with the next unit,
    // and comes back as another.
    u.pushed(a, 8, 251);
    assert_eq!(u.id(b, 7), None);
    let again = u.pushed(b, 7, 252);
    assert!(again != other && again != first);
    // So is one pushed again after a second.
    assert_ne!(u.pushed(a, 7, 251 + SHARE), first);
}

#[test]
fn a_links_ids_are_bounded_and_count_up() {
    let [a, b] = swarms();
    let mut u = Units::default();
    let mut ids = BTreeSet::new();
    for n in 0..10_000u32 {
        let swarm = if n % 2 == 0 { a } else { b };
        assert!(ids.insert(u.pushed(swarm, n / 2, i64::from(n / 1_000))));
        assert!(u.units.len() <= PUSHED);
    }
    assert!(u.units.capacity() <= 2 * PUSHED);
    // Those kept are the latest, and each has its own id.
    let kept = (10_000 - PUSHED as u32..10_000).map(|n| {
        let swarm = if n % 2 == 0 { a } else { b };
        u.id(swarm, n / 2).unwrap()
    });
    assert_eq!(kept.collect::<Vec<_>>().len(), PUSHED);
    assert_eq!(u.id(a, 0), None);
}

/// Whatever is pushed and reported when, a reading takes the units a model of
/// the link's last second has, each as it was last reported.
#[test]
fn a_reading_takes_the_units_of_the_last_second_by_swarm_and_number() {
    let (_, p) = peers(1);
    let [a, b] = swarms();
    let mut m = NodeMeter::new(p.iter().copied());
    let mut state = 1u64;
    let mut draw = |n: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) % n
    };
    let mut now = at(0);
    // Each unit's last take, and the bytes its last report says, 0 of none.
    let mut model: BTreeMap<(SwarmKey, u32), (i64, u32)> = BTreeMap::new();
    let mut most = 0;
    for k in 0..4_000u32 {
        now += Duration::from_millis(1 + draw(40) as i64);
        let step = step_of(now);
        let mut unit = || {
            let swarm = if draw(2) == 0 { a } else { b };
            (swarm, k / 8 + draw(3) as u32)
        };
        let pushed = unit();
        m.pushed(now, p[0], pushed, 4_000);
        let u = model.entry(pushed).or_default();
        if step - u.0 > SHARE {
            u.1 = 0;
        }
        u.0 = step;
        let reported = unit();
        let bytes = 10_000 + k;
        let r = report(p[0], reported.0, &[(u64::from(reported.1), bytes)]);
        m.report(now, &r);
        if let Some(u) = model.get_mut(&reported) {
            u.1 = bytes;
        }
        if k % 16 == 0 {
            let second = step - SHARE..step;
            let read = model.values().filter(|u| u.1 > 0 && second.contains(&u.0));
            let want: BTreeSet<u32> = read.map(|u| u.1).collect();
            most = most.max(want.len());
            let got: BTreeSet<u32> = units(&inputs(&mut m, now)).into_iter().collect();
            assert_eq!(got, want, "{k}");
        }
    }
    assert!((8..=32).contains(&most), "{most}");
}

#[test]
fn a_report_counts_only_of_units_pushed_on_the_reporters_link() {
    let (_, p) = peers(2);
    let [a, b] = swarms();
    let mut m = NodeMeter::new(p.iter().copied());
    m.pushed(at(0), p[0], (a, 5), 4_000);
    m.pushed(at(5), p[0], (b, 5), 4_000);
    m.pushed(at(10), p[0], (a, 6), 4_000);
    // Of another unit, another swarm's and another link's nothing.
    for r in [
        report(p[0], a, &[(4, 1), (7, 2)]),
        report(p[0], b, &[(6, 3)]),
        report(p[1], a, &[(5, 4)]),
    ] {
        m.report(at(200), &r);
    }
    assert_eq!(units(&inputs(&mut m, at(300))), [0u32; 0]);
    // Of one swarm's and the other's 5 each its own, newest take first.
    m.report(at(310), &report(p[0], a, &[(5, 20_000), (6, 30_000)]));
    m.report(at(310), &report(p[0], b, &[(5, 10_000)]));
    let i = inputs(&mut m, at(400));
    assert_eq!(units(&i), [30_000, 10_000, 20_000]);
    assert_eq!(i.links[0].push_1s, 12_000.0);
}

#[test]
fn links_come_and_go_under_ids_of_their_own() {
    let (mut map, p) = peers(2);
    let [a, _] = swarms();
    let mut m = NodeMeter::new(p.iter().copied());
    let mut seen = BTreeSet::from([m.links[&p[0]].id, m.links[&p[1]].id]);
    assert_eq!(seen.len(), 2);
    let mut live = p.clone();
    for k in 0..500i64 {
        let now = at(k * 20);
        let old = live.remove(k as usize % 2);
        m.pushed(now, old, (a, 1), 1_000);
        m.unsent(now, old, Some(500));
        map.remove(old);
        m.remove(now, old);
        // What still comes of it is nothing's.
        m.report(now, &report(old, a, &[(1, 9_000)]));
        m.took(now, old, Class::Control, 100);
        m.unsent(now, old, Some(900));
        m.path(old, None);
        // A peer may take its slot: its key is another, and its link too.
        let new = map.insert(());
        m.add(new);
        live.push(new);
        assert!(seen.insert(m.links[&new].id), "{k}");
        assert_eq!(m.links.len(), 2);
        let i = inputs(&mut m, now + Duration::from_millis(10));
        // The links there are present, and the one gone left its bytes in the
        // node's sums and none of its unsent level.
        assert_eq!(i.present, 2.0);
        assert_eq!(i.links.len(), 2);
        assert_eq!(i.unsent_newest, 0.0);
        assert!(i.push_1s >= 1_000.0);
    }
}

#[test]
fn a_link_without_a_level_sends_none_and_one_that_loses_it_a_last_0() {
    let (_, p) = peers(2);
    let mut m = NodeMeter::new(p.iter().copied());
    let level = |m: &mut NodeMeter, ms| {
        let i = inputs(m, at(ms));
        (i.unsent_newest, i.unsent_links[0])
    };
    m.unsent(at(0), p[0], None);
    assert_eq!(level(&mut m, 10), (0.0, 0.0));
    m.unsent(at(20), p[0], Some(7_000));
    m.unsent(at(20), p[1], Some(0));
    assert_eq!(level(&mut m, 40), (7_000.0, 1.0));
    m.unsent(at(50), p[1], Some(1_000));
    assert_eq!(level(&mut m, 70), (8_000.0, 2.0));
    m.unsent(at(80), p[0], None);
    assert_eq!(level(&mut m, 100), (1_000.0, 1.0));
    m.unsent(at(110), p[0], None);
    assert_eq!(level(&mut m, 130), (1_000.0, 1.0));
}

/// A meter is blind until a link of its has a level or reports a unit it was
/// pushed, and again once those links are gone; what one claims of others is no
/// report.
#[test]
fn a_meter_without_a_level_or_a_report_that_counted_is_blind() {
    let (_, p) = peers(3);
    let [a, b] = swarms();
    let mut m = NodeMeter::new(p.iter().copied());
    m.read(at(0), &load(), ALLOC_UTILIZATION);
    let reading = m.last();
    assert!(reading.is_some());
    let sighted = |m: &mut NodeMeter| {
        let r = m.reading();
        assert!(!r.queue);
        r.capacity
    };
    m.pushed(at(10), p[0], (a, 1), 4_000);
    m.unsent(at(10), p[0], None);
    for r in [
        report(p[0], b, &[(1, 8_000)]),
        report(p[1], a, &[(1, 8_000)]),
    ] {
        m.report(at(20), &r);
    }
    assert_eq!((sighted(&mut m), m.last()), (None, reading));
    m.report(at(20), &report(p[0], a, &[(1, 8_000)]));
    assert_eq!(sighted(&mut m), reading);
    m.remove(at(30), p[0]);
    assert_eq!((sighted(&mut m), m.last()), (None, reading));
    m.unsent(at(30), p[1], Some(0));
    assert_eq!(sighted(&mut m), reading);
    // It has had one.
    m.unsent(at(40), p[1], None);
    assert_eq!(sighted(&mut m), reading);
    m.remove(at(50), p[1]);
    assert_eq!(sighted(&mut m), None);
}

/// What comes at an earlier time than what came before counts at the later
/// one's: a unit keeps its id, with the meter's record of it.
#[test]
fn a_step_back_of_the_clock_counts_at_the_latest_step() {
    let (_, p) = peers(1);
    let [a, _] = swarms();
    let mut m = NodeMeter::new(p.iter().copied());
    m.pushed(at(60_000), p[0], (a, 0), 4_000);
    for (ms, unit) in [(0, 1), (5, 2), (59_000, 1), (300, 2)] {
        m.pushed(at(ms), p[0], (a, unit), 1_000);
    }
    m.unsent(at(10), p[0], Some(7_000));
    let r = report(p[0], a, &[(0, 10_000), (1, 20_000)]);
    m.report(at(20), &r);
    m.report(at(59_500), &report(p[0], a, &[(2, 30_000)]));
    let reported = |i: &Inputs| (units(i), i.links[0].push_1s);
    // Nor does a reading at the earlier time hold them.
    let i = inputs(&mut m, at(500));
    assert_eq!(reported(&i), (vec![], 0.0));
    let i = inputs(&mut m, at(60_020));
    assert_eq!(reported(&i), (vec![30_000, 20_000, 10_000], 8_000.0));
    assert_eq!((i.taken_2s, i.unsent_newest), (8_000.0, 7_000.0));
    m.pushed(at(60_900), p[0], (a, 2), 1_000);
    let i = inputs(&mut m, at(61_100));
    assert_eq!(reported(&i), (vec![30_000], 1_000.0));
}

#[test]
fn bytes_count_by_their_class() {
    let (_, p) = peers(1);
    let [a, _] = swarms();
    let mut m = NodeMeter::new(p.iter().copied());
    m.pushed(at(0), p[0], (a, 0), 4_000);
    m.took(at(1), p[0], Class::Answer, 300);
    m.took(at(2), p[0], Class::Control, 20);
    let i = inputs(&mut m, at(100));
    assert_eq!((i.push_1s, i.taken_2s), (4_000.0, 4_320.0));
}

/// The program goes by what the budget says of itself, a seed's, and by the
/// share of a reading it spends.
#[test]
fn a_seeds_load_is_the_programs_context() {
    let l = load();
    let cut = SeedLoad { lowered: true, ..l };
    for (l, is) in [(l, false), (cut, true)] {
        let c = l.ctx(0.91);
        assert_eq!((c.role, c.cut), (Role::Seed, is));
        assert_eq!((c.copies, c.copy_rate, c.alloc), (2, 250_000.0, 0.91));
        assert_eq!(c.elapsed, Duration::SECOND);
    }
}

/// A cut budget that nothing is read of holds the copies it pays for at the
/// share it spends, whatever that is: the reading pays for them at that
/// share, and for no more.
#[test]
fn a_reading_holds_the_copies_at_the_budgets_share() {
    let (_, p) = peers(1);
    let cut = SeedLoad {
        lowered: true,
        ..load()
    };
    for alloc in [ALLOC_UTILIZATION, 0.42, 0.91] {
        let mut m = NodeMeter::new(p.iter().copied());
        m.read(at(0), &cut, alloc);
        let reading = m.last().unwrap();
        assert_eq!(
            (alloc * reading / cut.copy_rate) as usize,
            cut.copies,
            "{alloc}"
        );
    }
}

#[test]
fn a_reading_comes_at_every_second_tick() {
    let (_, p) = peers(1);
    let [a, _] = swarms();
    let mut m = NodeMeter::new(p.iter().copied());
    assert_eq!(m.last(), None);
    let mut seen = Vec::new();
    for tick in 0..20 {
        let now = at(100 * tick);
        for k in 0..8 {
            let t = now - Duration::from_millis(90 - 10 * k);
            m.pushed(t, p[0], (a, tick as u32), 4_000);
        }
        // A copy so slow that the reading follows what is carried.
        let slow = SeedLoad {
            copy_rate: 1_000.0,
            ..load()
        };
        m.read(now, &slow, ALLOC_UTILIZATION);
        let r = m.last().unwrap();
        assert!(r.is_finite() && r > 0.0);
        seen.push(r);
    }
    assert!(seen.chunks(2).all(|w| w[0] == w[1]), "{seen:?}");
    assert_ne!(seen[0], seen[2]);
}

/// The program's queue is the node's: standing at the latest reading, and the
/// reading then what it delivers, which shows the uplink, as it doesn't where
/// nothing counts and no queue stands.
#[test]
fn a_queue_the_program_reads_is_the_nodes() {
    let (_, p) = peers(1);
    let [a, _] = swarms();
    let mut m = NodeMeter::new(p.iter().copied());
    let mut queued = Vec::new();
    for tick in 0..30 {
        let now = at(100 * tick);
        m.pushed(now, p[0], (a, tick as u32), 20_000);
        let held = if (5..20).contains(&tick) { 60_000 } else { 0 };
        m.unsent(now, p[0], Some(held));
        m.read(now + Duration::from_millis(50), &load(), ALLOC_UTILIZATION);
        let r = m.reading();
        let t = *m.meter.trace().unwrap();
        assert_eq!((r.queue, r.shown), (t.queue, t.queue));
        assert!(r.capacity.is_some());
        if r.queue {
            let dl = strims_base::math::exp2(t.dl);
            assert_eq!(r.capacity, Some(dl));
        }
        queued.push(r.queue);
    }
    // From a second of it on, and not once it is gone.
    assert!(!queued[..14].iter().any(|&q| q), "{queued:?}");
    assert!(queued[16..20].iter().all(|&q| q), "{queued:?}");
    assert!(!queued[24..].iter().any(|&q| q), "{queued:?}");
}

/// A reading shows the uplink while a unit counts that it is then of: not
/// before the first report, nor a second after the last unit that was reported
/// in time, nor while the units read past what is believed of them.
#[test]
fn a_reading_shows_the_uplink_while_it_is_of_units() {
    let (_, p) = peers(1);
    let [a, _] = swarms();
    // A unit of 32 KiB past its first frame every 100 ms, 0.36 MB/s, read in
    // so many ms: the cap is of 1.5 MB/s.
    for (ms, believed) in [(60, true), (30, true), (2, false)] {
        let mut m = NodeMeter::new(p.iter().copied());
        let mut shown = Vec::new();
        for tick in 0..60 {
            let now = at(100 * tick);
            m.pushed(now, p[0], (a, tick as u32), 36_864);
            m.unsent(now, p[0], Some(0));
            if (20..40).contains(&tick) {
                let mut r = report(p[0], a, &[(tick as u64, 36_864)]);
                r.units[0].as_mut().unwrap().span = Duration::from_millis(ms);
                m.report(now + Duration::from_millis(40), &r);
            }
            m.read(now + Duration::from_millis(50), &load(), ALLOC_UTILIZATION);
            let r = m.reading();
            let t = m.meter.trace().unwrap();
            assert_eq!(r.shown, t.shown);
            assert!(!t.queue && r.capacity.is_some());
            if r.shown {
                assert!(t.level.unwrap() <= t.cap, "{t:?}");
            }
            shown.push(r.shown);
        }
        assert!(!shown[..20].iter().any(|&s| s), "{shown:?}");
        assert!(shown[22..40].iter().all(|&s| s == believed), "{shown:?}");
        assert!(!shown[52..].iter().any(|&s| s), "{shown:?}");
    }
}
