// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The upload's measurements, and what each meter answers of them.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use super::*;

fn t(ms: i64) -> Time {
    Time::from_unix_millis(1_700_000_000_000 + ms)
}

/// What the busy time's meter reads of a node that wrote `written_peak` at its
/// most.
fn wrote(written_peak: f64) -> CapacityReading {
    CapacityReading::Busy(BusyReading {
        written_peak,
        ..BusyReading::default()
    })
}

/// An uplink meter's reading, of units.
fn uplink(capacity: Option<f64>) -> CapacityReading {
    CapacityReading::Uplink(UplinkReading {
        capacity,
        queue: false,
        shown: capacity.is_some(),
    })
}

#[test]
fn a_told_capacity_is_the_answer_to_every_question_of_one() {
    // Far above what was written, far under it and 0, with the uplink idle
    // and saturated, a queue standing or not: where main takes the hint it
    // is bounded or bounds, here it is the figure.
    for hint in [5_000_000u64, 200, 0] {
        for busy in [0.0, 1.0] {
            for draining in [false, true] {
                let u = UploadInfo {
                    rate: 1000,
                    busy,
                    hint: Some(hint),
                    reading: CapacityReading::Busy(BusyReading {
                        drained: draining.then_some(400.0),
                        draining,
                        written_peak: 1000.0,
                        latest_floor: None,
                    }),
                    told: true,
                    ..Default::default()
                };
                let want = Some(hint as f64);
                assert_eq!(u.capacity(), want);
                assert_eq!(u.relay_capacity(), want);
                assert_eq!(u.seed_capacity(false), want);
                assert_eq!(u.seed_capacity(true), want);
                assert_eq!(u.for_budget().capacity(), want);
                // The rest of the reading is as without.
                assert_eq!(u.queue_stands(), draining);
                assert_eq!(u.shown(), busy >= SATURATED_BUSY);
            }
        }
    }
    let unknown = UploadInfo {
        rate: 1000,
        busy: 1.0,
        told: true,
        ..Default::default()
    };
    assert_eq!(unknown.capacity(), None);
    assert_eq!(unknown.relay_capacity(), None);
}

#[test]
fn capacity_is_the_rate_while_busy() {
    let u = UploadInfo {
        rate: 1000,
        busy: 0.5,
        ..Default::default()
    };
    assert_eq!(u.capacity(), Some(2000.0));
    let idle = UploadInfo {
        rate: 1000,
        busy: 0.0,
        ..Default::default()
    };
    assert_eq!(idle.capacity(), Some(1000.0 / MIN_BUSY));
    assert_eq!(UploadInfo::default().capacity(), None);
}

#[test]
fn a_relay_reads_at_most_a_few_times_what_it_wrote() {
    let idle = UploadInfo {
        rate: 50_000,
        busy: 0.0,
        reading: wrote(60_000.0),
        ..Default::default()
    };
    assert_eq!(idle.capacity(), Some(50_000.0 / MIN_BUSY));
    assert_eq!(idle.relay_capacity(), Some(RELAY_GROWTH * 60_000.0));
    assert_eq!(idle.seed_capacity(false), Some(RELAY_GROWTH * 60_000.0));
    assert_eq!(idle.seed_capacity(true), Some(SEED_GROWTH * 60_000.0));
    // Less once a queue forms, and what it wrote once one stands.
    let forming = UploadInfo {
        latest_delay: Some(QUEUE_FORMING),
        ..idle
    };
    assert_eq!(
        forming.relay_capacity(),
        Some(RELAY_GROWTH_FORMING * 60_000.0)
    );
    let formed = UploadInfo {
        latest_delay: Some(QUEUE_FORMED),
        ..idle
    };
    assert_eq!(formed.relay_capacity(), Some(60_000.0));
    // A relay that has carried nothing yet starts from the floor, which
    // bounds the reading without raising it.
    let new = UploadInfo {
        rate: 10_000,
        busy: 0.0,
        ..Default::default()
    };
    assert_eq!(new.relay_capacity(), Some(RELAY_GROWTH * RELAY_FLOOR));
    let quiet = UploadInfo { rate: 1000, ..new };
    assert_eq!(quiet.relay_capacity(), Some(1000.0 / MIN_BUSY));
    // A reading the busy time backs stands.
    let busy = UploadInfo { busy: 0.8, ..idle };
    assert_eq!(busy.relay_capacity(), Some(50_000.0 / 0.8));
}

#[test]
fn a_relay_keeps_the_hint_and_the_drained_rate() {
    let idle = UploadInfo {
        rate: 50_000,
        busy: 0.0,
        reading: wrote(50_000.0),
        ..Default::default()
    };
    let hinted = UploadInfo {
        hint: Some(5_000_000),
        ..idle
    };
    assert_eq!(hinted.relay_capacity(), Some(5_000_000.0));
    assert!(!idle.queue_stands());
    let draining = UploadInfo {
        reading: CapacityReading::Busy(BusyReading {
            drained: Some(400_000.0),
            draining: true,
            written_peak: 50_000.0,
            latest_floor: None,
        }),
        latest_delay: Some(QUEUE_FORMED),
        ..idle
    };
    assert_eq!(draining.relay_capacity(), Some(400_000.0));
    assert!(draining.queue_stands());
}

#[test]
fn a_saturated_link_takes_the_smaller_of_hint_and_measurement() {
    let busy = UploadInfo {
        rate: 1000,
        busy: 0.5,
        ..Default::default()
    };
    let hinted = |hint| UploadInfo {
        hint: Some(hint),
        ..busy
    };
    assert_eq!(hinted(1500).capacity(), Some(1500.0));
    assert_eq!(hinted(5000).capacity(), Some(2000.0));
    // A link that isn't saturated shows only a lower bound.
    let idle = UploadInfo {
        busy: 0.1,
        hint: Some(5000),
        ..busy
    };
    assert_eq!(idle.capacity(), Some(5000.0));
    // Before anything was sent, the hint alone.
    let unsent = UploadInfo {
        hint: Some(1500),
        ..UploadInfo::default()
    };
    assert_eq!(unsent.capacity(), Some(1500.0));
}

#[test]
fn a_queue_not_of_the_nodes_own_never_lowers_the_drained_reading() {
    // The node's own data waited: the delivered rate is the uplink's.
    assert!(takes_drained(Some(500_000.0), 300_000.0, true, 0));
    assert!(takes_drained(
        Some(500_000.0),
        300_000.0,
        false,
        APP_LIMITED_QUEUED
    ));
    // A queue it didn't build: only a rate above the reading counts.
    assert!(!takes_drained(Some(500_000.0), 2_000.0, false, 100));
    assert!(!takes_drained(None, 2_000.0, false, 100));
    assert!(takes_drained(Some(500_000.0), 600_000.0, false, 100));
    assert!(!takes_drained(None, 0.0, true, APP_LIMITED_QUEUED));
}

/// The uplink meter answers every question alike, whatever the runner
/// measured beside it: no growth, busy time or written rate bounds it. A first
/// wave has it where it shows the uplink, and else the rate while busy, as of a
/// busy time's meter that has seen no queue.
#[test]
fn the_uplink_meters_reading_is_one_for_every_question() {
    let ms = Duration::from_millis;
    for capacity in [1_000.0, 9_000_000.0] {
        for (busy, latest_delay) in [
            (0.0, None),
            (0.4, Some(ms(12))),
            (1.0, Some(QUEUE_FORMED)),
            (1.0, Some(ms(400))),
        ] {
            for shown in [false, true] {
                let u = UploadInfo {
                    rate: 60_000,
                    busy,
                    budget_busy: Some(busy / 2.0),
                    latest_delay,
                    delivered: 50_000.0,
                    reading: CapacityReading::Uplink(UplinkReading {
                        capacity: Some(capacity),
                        queue: false,
                        shown,
                    }),
                    ..Default::default()
                };
                for u in [u, u.for_budget()] {
                    let while_busy = 60_000.0 / u.busy.max(MIN_BUSY);
                    let wave = if shown { capacity } else { while_busy };
                    assert_eq!(u.capacity(), Some(wave));
                    assert_eq!(u.relay_capacity(), Some(capacity));
                    assert_eq!(u.seed_capacity(false), Some(capacity));
                    assert_eq!(u.seed_capacity(true), Some(capacity));
                    assert_eq!((u.latest_floor(), u.queue_stands()), (None, false));
                }
            }
        }
    }
    let queue = UploadInfo {
        reading: CapacityReading::Uplink(UplinkReading {
            capacity: Some(1.0),
            queue: true,
            shown: true,
        }),
        ..Default::default()
    };
    assert!(queue.queue_stands());
}

/// The busy time's reading shows the uplink once that was busy, the uplink
/// meter's where the program says so, busy or not.
#[test]
fn a_reading_shows_the_uplink_by_its_own_meters_word() {
    for busy in [0.0, 0.49, 0.5, 1.0] {
        for budget_busy in [0.0, 0.49, 0.5, 1.0] {
            let u = UploadInfo {
                rate: 60_000,
                busy,
                budget_busy: Some(budget_busy),
                ..Default::default()
            };
            assert_eq!(u.shown(), busy >= 0.5);
            assert_eq!(u.for_budget().shown(), budget_busy >= 0.5);
            assert!(!u.by_uplink());
            for shown in [false, true] {
                let u = UploadInfo {
                    reading: CapacityReading::Uplink(UplinkReading {
                        capacity: Some(1e6),
                        queue: false,
                        shown,
                    }),
                    ..u
                };
                assert_eq!((u.shown(), u.for_budget().shown()), (shown, shown));
                assert!(u.by_uplink());
                let busy_times = UploadInfo {
                    reading: CapacityReading::default(),
                    ..u
                };
                for (u, busy) in [(u, busy_times), (u.for_budget(), busy_times.for_budget())] {
                    let want = if shown { Some(1e6) } else { busy.capacity() };
                    assert!(u.capacity() == want && want.is_some());
                }
                let unsent = UploadInfo { rate: 0, ..u };
                assert_eq!(unsent.capacity(), shown.then_some(1e6));
            }
        }
    }
}

/// The capacity the driver knows bounds the uplink meter's reading, busy or
/// not, and is the capacity where it has none; without either there is none. A
/// first wave takes it whole until the reading shows the uplink.
#[test]
fn the_hint_bounds_the_uplink_meters_reading() {
    for busy in [0.0, 1.0] {
        let read = |capacity, hint, shown| {
            let u = UploadInfo {
                rate: 0,
                busy,
                hint,
                reading: CapacityReading::Uplink(UplinkReading {
                    capacity,
                    queue: false,
                    shown,
                }),
                ..Default::default()
            };
            let c = u.relay_capacity();
            assert_eq!((u.seed_capacity(false), u.seed_capacity(true)), (c, c));
            (c, u.capacity())
        };
        let both = |c| (c, c);
        for shown in [false, true] {
            let wave = |c: f64, hint: f64| Some(if shown { c.min(hint) } else { hint });
            let (two, one, three) = (Some(2e6), Some(1_000_000), Some(3_000_000));
            assert_eq!(read(two, one, shown), (Some(1e6), wave(2e6, 1e6)));
            assert_eq!(read(two, three, shown), (Some(2e6), wave(2e6, 3e6)));
            assert_eq!(read(two, None, shown), (two, two.filter(|_| shown)));
        }
        assert_eq!(read(None, Some(3_000_000), false), both(Some(3e6)));
        assert_eq!(read(None, None, false), both(None));
    }
}

/// The carried meter's one reading answers every question of a capacity, a
/// first wave's too, whatever the uplink's busy time, queue or the node's
/// writes, at most the hint; without one the hint, and without either nothing,
/// as before anything was read. Its queue is its own, and no growth bounds it.
#[test]
fn the_carried_meters_reading_is_one_for_every_question() {
    let ms = Duration::from_millis;
    for capacity in [None, Some(1_000.0), Some(9_000_000.0)] {
        for hint in [None, Some(5_000), Some(70_000_000)] {
            for (busy, latest_delay) in [
                (0.0, None),
                (0.4, Some(ms(12))),
                (1.0, Some(QUEUE_FORMED)),
                (1.0, Some(ms(400))),
            ] {
                for queue in [false, true] {
                    let u = UploadInfo {
                        rate: 60_000,
                        busy,
                        budget_busy: Some(busy / 2.0),
                        latest_delay,
                        delivered: 50_000.0,
                        hint,
                        reading: CapacityReading::Carried(CarriedReading { capacity, queue }),
                        ..Default::default()
                    };
                    let want = match (capacity, hint.map(|h| h as f64)) {
                        (Some(c), Some(h)) => Some(c.min(h)),
                        (c, h) => c.or(h),
                    };
                    for u in [u, u.for_budget()] {
                        assert_eq!(u.capacity(), want);
                        assert_eq!(u.relay_capacity(), want);
                        assert_eq!(u.seed_capacity(false), want);
                        assert_eq!(u.seed_capacity(true), want);
                        assert_eq!(u.shown(), capacity.is_some());
                        assert_eq!((u.queue_stands(), u.latest_floor()), (queue, None));
                        assert!(!u.by_uplink() && u.starts_blank());
                    }
                }
            }
        }
    }
}

/// A first wave takes the capacity the driver knows whole while the uplink
/// meter shows nothing, whatever the node wrote or how busy it was, where the
/// busy time's takes the least of the two once that was busy.
#[test]
fn an_uplink_meter_that_shows_nothing_takes_the_hint_over_the_busy_time() {
    for busy in [0.0, 0.4, 0.8, 1.0] {
        let while_busy = 60_000.0 / f64::max(busy, MIN_BUSY);
        for hint in [10_000, 70_000, 9_000_000] {
            let busy_times = UploadInfo {
                rate: 60_000,
                busy,
                hint: Some(hint),
                ..Default::default()
            };
            let h = hint as f64;
            let least = if busy >= SATURATED_BUSY {
                while_busy.min(h)
            } else {
                h
            };
            assert_eq!(busy_times.capacity(), Some(least));
            for capacity in [None, Some(1e3), Some(1e8)] {
                let u = UploadInfo {
                    reading: CapacityReading::Uplink(UplinkReading {
                        capacity,
                        queue: false,
                        shown: false,
                    }),
                    ..busy_times
                };
                assert_eq!(u.capacity(), Some(h), "{busy} {capacity:?}");
                let unknown = UploadInfo { hint: None, ..u };
                assert_eq!(unknown.capacity(), Some(while_busy));
            }
        }
    }
}

/// A link whose recent round trips stood `excess` ms over its base.
fn link(excess: i64) -> PathReading {
    let ms = Duration::from_millis;
    PathReading {
        samples: 5,
        at: t(1000),
        rtt: ms(50 + excess),
        base: Some(ms(50)),
        recent_min: Some(ms(50 + excess)),
        in_flight: 0,
        rate: Some(100_000),
        queued: None,
        written_since: 0,
    }
}

/// The links' measurements are the runner's, whichever meter it has: of three
/// links' excesses the second least, and their rates summed.
#[test]
fn the_links_are_measured_whichever_meter_runs() {
    let links = [10, 40, 90].map(link);
    let of = |kind, allocates| {
        let mut m = UploadMeter::new();
        m.set_kind(kind);
        m.pick(allocates, true, true, std::iter::empty(), t(0));
        m.tick(links.iter().copied(), t(1000));
        let i = m.info(t(1000));
        assert_eq!(i.by_uplink(), m.runs_uplink());
        (
            m.runs_uplink(),
            (i.queue_delay, i.latest_delay, i.delivered),
        )
    };
    let (_, main) = of(UploadMeterKind::Main, true);
    assert_eq!(main.0, Some(Duration::from_millis(40)));
    assert_eq!(main.2, 300_000.0);
    assert_eq!(of(UploadMeterKind::Uplink, true), (true, main));
    assert_eq!(of(UploadMeterKind::Uplink, false), (false, main));
}

/// A runner's meter is one, by its kind and the node's role: the other is
/// neither there nor used, and each is made anew when the pick falls on it.
#[test]
fn one_meter_is_made_and_used() {
    use UploadMeterKind::{Main, Uplink};
    let used = |m: &mut UploadMeter| {
        m.tick([link(10)].into_iter(), t(1000));
        m.info(t(1000));
        m.uses()
    };
    let mut at = 0;
    let mut pick = |m: &mut UploadMeter, allocates| {
        // One pick to see it able, and one that it is due back by.
        at += 1;
        let able = m.pick(allocates, true, true, std::iter::empty(), t(60_000 * at));
        let due = t(60_000 * at) + RETURN_AFTER;
        m.pick(allocates, true, true, std::iter::empty(), due) || able
    };
    let mut m = UploadMeter::new();
    // Of the kind `Main` whatever the role.
    for allocates in [true, false, true] {
        assert!(!pick(&mut m, allocates));
        assert!(m.uplink().is_none() && !m.runs_uplink());
    }
    assert_eq!(used(&mut m), ((1, 0), 2));
    // Of the other while the node allocates, from the pick on.
    m.set_kind(Uplink);
    assert_eq!(used(&mut m), ((1, 0), 4));
    assert!(!pick(&mut m, false));
    assert_eq!(used(&mut m), ((1, 0), 6));
    assert!(pick(&mut m, true));
    assert!(m.runs_uplink());
    assert_eq!(m.info(t(1000)).reading, m.blank());
    assert_eq!(m.blank(), uplink(None));
    assert_eq!(used(&mut m), ((1, 1), 2));
    // It is the same one while the node does.
    assert!(!pick(&mut m, true));
    m.set_kind(Uplink);
    assert_eq!(used(&mut m), ((1, 1), 3));
    // And another the next time, as the busy time's is.
    assert!(pick(&mut m, false));
    assert!(m.uplink().is_none() && !m.runs_uplink());
    assert_eq!(m.blank(), CapacityReading::default());
    assert_eq!(used(&mut m), ((2, 1), 2));
    assert!(pick(&mut m, true));
    assert_eq!(used(&mut m), ((2, 2), 1));
    m.set_kind(Main);
    assert!(pick(&mut m, true));
    assert_eq!(used(&mut m), ((3, 2), 2));
    // The carried meter whatever the role and the links, from the pick on, and
    // the same one throughout.
    m.set_kind(UploadMeterKind::Carried);
    assert!(pick(&mut m, false));
    assert!(m.runs_carried() && !m.runs_uplink() && m.uplink().is_none());
    assert_eq!(
        m.blank(),
        CapacityReading::Carried(CarriedReading::default())
    );
    assert_eq!(m.info(t(1000)).reading, m.blank());
    for allocates in [true, false] {
        assert!(!pick(&mut m, allocates));
    }
    m.set_reads_unsent(false);
    assert!(!pick(&mut m, true));
    assert_eq!((m.uses().0, m.carried_made()), ((3, 2), 1));
    m.set_kind(Main);
    assert!(pick(&mut m, true));
    assert!(!m.runs_carried());
    assert_eq!((m.uses().0, m.carried_made()), ((4, 2), 1));
}

/// A node whose kind and role are the uplink meter's has it where the driver
/// reads every link or a link told it something lately; whatever the two say,
/// another has the busy time's. It is made anew as either ends and comes back.
#[test]
fn a_node_that_is_told_nothing_has_the_busy_times_meter() {
    use UploadMeterKind::{Main, Uplink};
    for kind in [Main, Uplink] {
        for allocates in [true, false] {
            let wants = kind == Uplink && allocates;
            let mut m = UploadMeter::new();
            m.set_kind(kind);
            let mut made = (1, 0);
            for (reads, sensed) in [
                (false, false),
                (false, true),
                (false, false),
                (true, false),
                (true, true),
                (true, false),
                (false, false),
                (true, false),
                (false, true),
            ] {
                m.set_reads_unsent(reads);
                let uplink = wants && (reads || sensed);
                let was = m.runs_uplink();
                // A driver's word counts at once, as the kind's does.
                let picked = m.pick(allocates, true, sensed, std::iter::empty(), t(0));
                assert_eq!(picked, uplink != was);
                if picked {
                    made = (made.0 + u64::from(!uplink), made.1 + u64::from(uplink));
                }
                assert_eq!((m.runs_uplink(), m.uses().0), (uplink, made));
                assert_eq!(m.info(t(1000)).by_uplink(), uplink);
                assert_eq!(m.wants_levels(), wants);
                assert_eq!(m.pends(), wants && !reads);
            }
            assert_eq!(made, if wants { (3, 3) } else { (1, 0) });
        }
    }
}

/// A node whose adaptive seeding ended forgets that it lost an uplink meter: a
/// swarm it seeds adaptively after none was left takes the uplink meter at once.
#[test]
fn a_new_seed_after_none_takes_the_uplink_meter_at_once() {
    let mut m = UploadMeter::new();
    m.set_kind(UploadMeterKind::Uplink);
    m.set_reads_unsent(true);
    let none = std::iter::empty();
    assert!(m.pick(true, true, true, none, t(0)));
    // A second swarm: lost, and a seed that outlives it waits to have it back.
    assert!(m.pick(false, true, true, std::iter::empty(), t(1000)));
    assert!(!m.pick(true, true, true, std::iter::empty(), t(2000)));
    assert!(!m.runs_uplink());
    // No adaptive seed is left; the next one has it at once.
    assert!(!m.pick(false, false, true, std::iter::empty(), t(3000)));
    assert!(m.pick(true, true, true, std::iter::empty(), t(4000)));
    assert!(m.runs_uplink());
}

/// An uplink meter that a node lost, by its role or its links, is back once it
/// has had both for [`RETURN_AFTER`] without a break. The first is there at once,
/// and the kind's and the driver's word start over.
#[test]
fn a_lost_uplink_meter_is_back_after_a_while() {
    let pick = |m: &mut UploadMeter, allocates, sensed, at: Duration| {
        m.pick(allocates, true, sensed, std::iter::empty(), t(0) + at);
        (m.runs_uplink(), m.pends(), m.wants_levels())
    };
    let (s, ms) = (Duration::SECOND, Duration::MILLISECOND);
    for reads in [false, true] {
        for by_role in [false, true] {
            if reads && !by_role {
                continue;
            }
            let mut m = UploadMeter::new();
            m.set_reads_unsent(reads);
            m.set_kind(UploadMeterKind::Uplink);
            let able = (true, !reads, true);
            let mut now = s;
            let lose = |m: &mut UploadMeter, at| {
                let (allocates, sensed) = (!by_role, by_role);
                let picked = pick(m, allocates, sensed, at);
                assert_eq!(picked, (false, !by_role, !by_role));
            };
            assert_eq!(pick(&mut m, true, true, now), able);
            lose(&mut m, now);
            // Each break starts the wait over.
            for wait in [ms, s, RETURN_AFTER - ms] {
                assert_eq!(pick(&mut m, true, true, now), (false, true, !reads));
                assert_eq!(pick(&mut m, true, true, now + wait), (false, true, !reads));
                now += RETURN_AFTER * 2;
                lose(&mut m, now);
            }
            assert_eq!(pick(&mut m, true, true, now), (false, true, !reads));
            assert_eq!(pick(&mut m, true, true, now + RETURN_AFTER), able);
            // It isn't waited for twice.
            assert_eq!(pick(&mut m, true, true, now + RETURN_AFTER), able);
            assert_eq!(m.uses().0, (2, 2));
            for word in [true, false] {
                lose(&mut m, now);
                if word {
                    m.set_kind(UploadMeterKind::Main);
                    m.set_kind(UploadMeterKind::Uplink);
                } else {
                    m.set_reads_unsent(!reads);
                    m.set_reads_unsent(reads);
                }
                assert_eq!(pick(&mut m, true, true, now), able);
            }
        }
    }
}

/// What a busy time's meter saw is gone with it: the queue's delivered rate,
/// the links' latest excesses and the most it wrote. What both measure stays.
#[test]
fn a_busy_times_meter_starts_blank() {
    let mut m = UploadMeter::new();
    m.set_kind(UploadMeterKind::Uplink);
    let mut now = t(1000);
    for k in 0..40 {
        now = t(1000 + 100 * k);
        let links = [60, 70, 90].map(|e| PathReading { at: now, ..link(e) });
        m.observe(now, true, true, true);
        m.wrote(if k < 10 { 60_000 } else { 10_000 }, now);
        m.tick(links.into_iter(), now);
        m.info(now);
    }
    let before = m.info(now);
    let CapacityReading::Busy(b) = before.reading else {
        panic!("{before:?}");
    };
    assert!(b.drained.is_some() && b.latest_floor.is_some());
    assert!(b.written_peak > before.rate as f64);
    for allocates in [true, false] {
        assert!(m.pick(allocates, true, true, std::iter::empty(), now));
    }
    let after = m.info(now);
    let blank = CapacityReading::Busy(BusyReading {
        written_peak: before.rate as f64,
        ..BusyReading::default()
    });
    assert_eq!(after.reading, blank);
    let reading = before.reading;
    assert_eq!(UploadInfo { reading, ..after }, before);
}

/// The busy time an uplink busy throughout reads at `read`: busy since `from`,
/// 3 s or more before, its busy time accounted every `every` from then, and
/// at the read's instant before it reads.
fn saturated_busy(from: Time, every: Duration, read: Time) -> f64 {
    let mut m = UploadMeter::new();
    let mut at = from;
    while at < read {
        m.observe(at, true, true, true);
        at += every;
    }
    m.observe(read, true, true, true);
    m.info(read).busy
}

/// [`SATURATED_READING`] is the least busy time an uplink busy throughout
/// reads at any phase of the read against the window's intervals, of the
/// real window: accounted through the read, at least that at every phase,
/// that just past an interval's start, and all of the window at an
/// interval's end. Accounted at the runner's ticks alone, each read before
/// it accounts its own, it reads exactly that at every phase.
#[test]
fn an_uplink_busy_throughout_reads_at_least_the_saturated_reading() {
    // t(0) starts an interval (the window's are of the epoch's).
    let base = t(10_000);
    let ns = Duration::from_nanos;
    let ms = Duration::from_millis;
    let mut phases = vec![ns(1), ns(2), ns(12_345_679), BUSY_INTERVAL - ns(1)];
    phases.extend((1..=100).map(ms));
    // Accounted every ms, from an interval's start or from an odd offset.
    let aligned = base - Duration::from_secs(3);
    for from in [aligned, aligned + ns(370_001)] {
        for &phase in &phases {
            let busy = saturated_busy(from, ms(1), base + phase);
            assert!(busy >= SATURATED_READING, "{phase:?}: {busy}");
            if phase == BUSY_INTERVAL {
                assert_eq!(busy, 1.0);
            }
        }
    }
    // What the window holds just past an interval's start, accounted to
    // its start: the intervals before it, whole.
    assert_eq!(
        saturated_busy(aligned, ms(1), base + ns(1)),
        SATURATED_READING
    );

    // The runner's ticks, once an interval, each reading before it
    // accounts: the window's newest interval holds none of the time since
    // the last.
    assert_eq!(crate::runner::TICK_INTERVAL, BUSY_INTERVAL);
    for &phase in &phases {
        let mut m = UploadMeter::new();
        let mut tick = base + phase - Duration::from_secs(4);
        while tick < base + phase {
            m.info(tick);
            m.observe(tick, true, true, true);
            tick += crate::runner::TICK_INTERVAL;
        }
        assert_eq!(m.info(tick).busy, SATURATED_READING, "{phase:?}");
    }
    assert_eq!(SATURATED_READING, 0.95);
}

/// The uplink meter holds the copies a seed's budget pays for at the share
/// of the capacity the runner gives the budget.
#[test]
fn the_uplink_meter_holds_the_copies_at_the_budgets_share() {
    let pick = MeterInput::Meter(MeterPick {
        meter: PickedMeter::Uplink,
        peers: Vec::new(),
    });
    let load = SeedLoad {
        copies: 3,
        copy_rate: 200_000.0,
        lowered: true,
        elapsed: Duration::SECOND,
    };
    for alloc in [None, Some(0.42), Some(0.91)] {
        let mut m = UploadMeter::new();
        m.apply(Time::NIL, &pick);
        if let Some(a) = alloc {
            m.set_alloc(a);
        }
        m.take_tick(t(0), std::iter::empty(), &[], Some(load));
        let reading = m.uplink().unwrap().last().unwrap();
        let alloc = alloc.unwrap_or(ALLOC_UTILIZATION);
        assert_eq!(
            (alloc * reading / load.copy_rate) as usize,
            load.copies,
            "{alloc}"
        );
        assert_eq!(m.alloc(), alloc);
    }
}
