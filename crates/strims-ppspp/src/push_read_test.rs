// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What a child records and sends of its parents' pushes, and what a parent
//! takes of a report.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use super::*;

fn t(ms: i64) -> Time {
    Time::from_unix_millis(1_700_000_000_000 + ms)
}

/// The signed bin of unit `n`: 8 chunks a unit.
fn unit(n: u64) -> Bin {
    Bin::new(3, n)
}

fn stamp(us: i64) -> Stamp {
    Stamp::from_nanos(1_000 * us)
}

/// A frame of `body` bytes whose first byte a read brought at `started` and
/// whose last one did at `read`.
fn frame(seq: u64, body: usize, started: Option<Stamp>, read: Option<Stamp>) -> FrameMark {
    let len = 4 + body;
    FrameMark::new(seq, FrameRead { started, read, len })
}

/// A chunk of unit `n` in frame `seq`, which one read brought at `ms`, handed
/// over then.
fn push(log: &mut ReadLog, n: u64, seq: u64, body: usize, ms: i64) {
    let at = Some(stamp(1_000 * ms));
    log.on_push(unit(n), frame(seq, body, at, at), t(ms));
}

fn read(bin: Bin, bytes: u64, span: u64) -> PushReadUnit {
    PushReadUnit { bin, bytes, span }
}

/// A log of one unit, `frames` frames of it read `gap` ms apart from
/// `start`, each in a frame of its own.
fn read_unit(log: &mut ReadLog, n: u64, frames: u64, gap: i64, start: i64) {
    for i in 0..frames {
        push(log, n, 100 * n + i, 4000, start + gap * i as i64);
    }
}

// --- the child ---------------------------------------------------------------

#[test]
fn a_unit_spans_its_first_frame_to_its_last_and_counts_their_bytes() {
    let mut log = ReadLog::default();
    // Two chunks of the unit a frame: the frame counts once.
    for (seq, ms) in [(1, 10), (1, 10), (2, 14), (3, 19), (3, 19)] {
        push(&mut log, 0, seq, 4096, ms);
    }
    assert!(!log.is_waiting());
    assert_eq!(log.message(true), None);
    // The next unit closes it. A frame that carries both counts in both.
    push(&mut log, 1, 3, 4096, 19);
    let m = log.message(true).unwrap();
    assert_eq!(m.older, None);
    assert_eq!(m.newest, read(unit(0), 3 * 4100, 9_000));
    push(&mut log, 1, 4, 100, 40);
    push(&mut log, 2, 5, 100, 50);
    let m = log.message(true).unwrap();
    assert_eq!(m.older, Some(read(unit(0), 3 * 4100, 9_000)));
    assert_eq!(m.newest, read(unit(1), 4100 + 104, 21_000));
}

#[test]
fn a_unit_in_one_frame_is_not_reported() {
    let mut log = ReadLog::default();
    // Two chunks of unit 0 in a frame, and one of unit 1: they close as
    // later units come, and at a tick.
    push(&mut log, 0, 1, 4096, 10);
    push(&mut log, 0, 1, 4096, 10);
    push(&mut log, 1, 2, 4096, 11);
    assert_eq!(log.message(true), None);
    assert!(!log.tick(t(300)));
    log.make_due();
    assert!(!log.is_waiting() && !log.is_due());
    assert_eq!(log.message(false), None);
    // A frame of a dropped one, and of an earlier one, count nowhere.
    for n in [0, 1] {
        push(&mut log, n, 3, 4096, 301);
        assert_eq!(log.open, None);
    }
    // One that carries the last of one unit and the first of the next
    // gives the first its second frame, and the next one of its own.
    push(&mut log, 2, 4, 4096, 310);
    push(&mut log, 2, 5, 4096, 318);
    push(&mut log, 3, 5, 4096, 318);
    push(&mut log, 4, 6, 4096, 330);
    let m = log.message(true).unwrap();
    assert_eq!((m.older, m.newest), (None, read(unit(2), 2 * 4100, 8_000)));
}

#[test]
fn a_dropped_unit_keeps_the_ones_waiting_to_be_reported() {
    let mut log = ReadLog::default();
    read_unit(&mut log, 0, 2, 3, 0);
    read_unit(&mut log, 1, 1, 0, 10);
    read_unit(&mut log, 2, 2, 3, 20);
    read_unit(&mut log, 3, 1, 0, 30);
    let m = log.message(true).unwrap();
    assert_eq!(
        m.units().map(|u| u.bin).collect::<Vec<_>>(),
        [unit(0), unit(2)]
    );
}

#[test]
fn a_clock_that_goes_back_makes_no_span() {
    let mut log = ReadLog::default();
    push(&mut log, 1, 3, 4096, 11);
    push(&mut log, 1, 4, 4096, 5);
    push(&mut log, 2, 5, 4096, 6);
    assert_eq!(log.message(true).unwrap().newest, read(unit(1), 8200, 0));
    // As far back as a clock goes, and as far ahead.
    let ends = [i64::MIN, i64::MAX].map(|n| Some(Stamp::from_nanos(n)));
    for ([first, last], span) in [
        ([ends[1], ends[0]], 0),
        (ends, i64::MAX.unsigned_abs() / 1_000),
    ] {
        let mut log = ReadLog::default();
        log.on_push(unit(0), frame(1, 100, first, first), t(1));
        log.on_push(unit(0), frame(2, 100, last, last), t(2));
        log.on_push(unit(1), frame(3, 100, last, last), t(3));
        assert_eq!(log.message(true).unwrap().newest, read(unit(0), 208, span));
    }
}

/// A unit's three frames come in five reads: the first holds the first bytes
/// of its first frame, the second that frame's rest, the third the second
/// frame and the first bytes of the third, the fourth more of it and the
/// fifth its end, with all of the next unit.
#[test]
fn a_unit_spans_its_first_frames_first_byte_to_its_last_frames_last() {
    let [r1, r2, r3, _, r5] = [2_013, 20_400, 21_250, 22_000, 23_500].map(|us| Some(stamp(us)));
    let mut log = ReadLog::default();
    // The node is handed the first two together, and the third later.
    log.on_push(unit(0), frame(1, 4096, r1, r2), t(22));
    log.on_push(unit(0), frame(2, 4096, r3, r3), t(22));
    log.on_push(unit(0), frame(3, 4096, r3, r5), t(40));
    log.on_push(unit(1), frame(4, 4096, r5, r5), t(40));
    log.on_push(unit(1), frame(5, 4096, r5, r5), t(41));
    log.on_push(unit(2), frame(6, 4096, r5, r5), t(42));
    let m = log.message(true).unwrap();
    assert_eq!(m.older, Some(read(unit(0), 3 * 4100, 23_500 - 2_013)));
    // Unit 1 came in one read, whenever its frames were handed over.
    assert_eq!(m.newest, read(unit(1), 2 * 4100, 0));
}

#[test]
fn frames_each_of_one_read_span_the_first_read_to_the_last() {
    let mut log = ReadLog::default();
    // Handed over in one pass, or a pass each: the reads' times stand, in
    // whole µs.
    for (n, handed) in [(0, [30, 30, 30]), (1, [40, 60, 90])] {
        let first = 5_000_700 * n as i64;
        for (i, ms) in handed.into_iter().enumerate() {
            let at = Some(Stamp::from_nanos(first + 1_300_999 * i as i64));
            log.on_push(unit(n), frame(10 * n + i as u64, 100, at, at), t(ms));
        }
    }
    push(&mut log, 2, 99, 100, 100);
    let m = log.message(true).unwrap();
    assert_eq!(m.older, Some(read(unit(0), 312, 2_601)));
    assert_eq!(m.newest, read(unit(1), 312, 2_601));
}

/// A unit without its first frame's start or its last's read isn't timed, so
/// it goes nowhere; one without a frame's between them is.
#[test]
fn a_unit_without_its_ends_stamps_is_dropped() {
    let mut log = ReadLog::default();
    read_unit(&mut log, 0, 2, 3, 0);
    let (no, at) = (None, |ms: i64| Some(stamp(1_000 * ms)));
    let units = [
        // No stamps, as `FrameRead::default()`'s.
        [(no, no), (no, no), (no, no)],
        // Not the first's start, then not the last's read.
        [(no, at(20)), (at(21), at(22)), (at(23), at(24))],
        [(at(30), at(31)), (at(32), at(33)), (at(34), no)],
        // Others' alone.
        [(at(40), no), (no, no), (no, at(46))],
    ];
    for (n, frames) in (1..).zip(units) {
        for (i, (started, read)) in (0..).zip(frames) {
            let f = frame(10 * n + i, 100, started, read);
            log.on_push(unit(n), f, t(10 * n as i64 + i as i64));
        }
    }
    push(&mut log, 5, 99, 100, 90);
    // The unit that waited stays, and the dropped ones are done with.
    let m = log.message(true).unwrap();
    assert_eq!(m.older, Some(read(unit(0), 2 * 4004, 3_000)));
    assert_eq!(m.newest, read(unit(4), 312, 6_000));
    let mut log = ReadLog::default();
    log.on_push(unit(3), frame(1, 100, no, no), t(0));
    log.on_push(unit(3), frame(2, 100, no, no), t(1));
    assert!(!log.tick(t(200)));
    push(&mut log, 3, 3, 100, 201);
    assert_eq!(log.open, None);
}

#[test]
fn frames_of_a_closed_or_earlier_unit_count_nowhere() {
    let mut log = ReadLog::default();
    push(&mut log, 5, 1, 100, 0);
    // Before the open one, whatever the channel closed.
    push(&mut log, 4, 2, 100, 1);
    push(&mut log, 5, 3, 100, 2);
    push(&mut log, 6, 4, 100, 3);
    let m = log.message(true).unwrap();
    assert_eq!((m.older, m.newest), (None, read(unit(5), 208, 2_000)));
    push(&mut log, 6, 5, 100, 4);
    // At the tick unit 6 closes; no frame of it or of an earlier one opens
    // a unit again, the next one does.
    assert!(log.tick(t(200)));
    for n in [4, 5, 6] {
        push(&mut log, n, 6, 100, 201);
    }
    push(&mut log, 7, 7, 100, 202);
    push(&mut log, 7, 8, 100, 203);
    push(&mut log, 8, 9, 100, 204);
    let m = log.message(true).unwrap();
    assert_eq!((m.older.unwrap().bin, m.newest.bin), (unit(6), unit(7)));
    assert_eq!(m.newest.bytes, 208);
}

#[test]
fn a_unit_closes_once_a_tick_passes_without_a_frame_of_it() {
    let mut log = ReadLog::default();
    read_unit(&mut log, 0, 3, 30, 0);
    // The last frame came 90 ms before: not yet.
    assert!(!log.tick(t(150)));
    assert_eq!(log.message(true), None);
    assert!(log.tick(t(160)));
    log.make_due();
    let m = log.message(false).unwrap();
    assert_eq!(m.newest, read(unit(0), 3 * 4004, 60_000));
}

#[test]
fn only_the_newest_two_units_are_reported() {
    let mut log = ReadLog::default();
    for n in 0..5 {
        read_unit(&mut log, n, 2, 2, 10 * n as i64);
    }
    // Four closed, and the fifth is open.
    let m = log.message(true).unwrap();
    assert_eq!(
        m.units().map(|u| u.bin).collect::<Vec<_>>(),
        [unit(2), unit(3)]
    );
}

#[test]
fn one_message_goes_a_tick_riding_or_on_its_own_at_the_tick() {
    let mut log = ReadLog::default();
    read_unit(&mut log, 0, 2, 2, 0);
    read_unit(&mut log, 1, 2, 2, 10);
    // It waits for a frame to ride until the tick.
    assert_eq!(log.message(false), None);
    let m = log.message(true).unwrap();
    assert_eq!(m.newest.bin, unit(0));
    log.wrote();
    assert!(!log.is_waiting());
    assert_eq!(log.message(true), None);

    // A unit closed after it waits for the next tick.
    read_unit(&mut log, 2, 2, 2, 20);
    assert!(!log.is_waiting());
    assert_eq!(log.message(true), None);
    assert!(!log.is_due());
    assert!(log.tick(t(100)));
    log.make_due();
    assert!(log.is_due());
    assert_eq!(log.message(false).unwrap().newest.bin, unit(1));
    log.wrote();
    assert!(!log.is_due());
    read_unit(&mut log, 3, 2, 2, 110);
    assert_eq!(log.message(true), None);
}

#[test]
fn closed_units_no_one_is_told_of_are_forgotten() {
    let mut log = ReadLog::default();
    read_unit(&mut log, 0, 2, 2, 0);
    read_unit(&mut log, 1, 2, 2, 10);
    assert!(log.tick(t(100)));
    log.forget();
    assert_eq!(log.message(true), None);
    assert!(!log.is_waiting());
    // Nothing is left to report until another unit closes.
    read_unit(&mut log, 2, 2, 2, 110);
    assert!(log.tick(t(400)));
    assert_eq!(log.message(true).unwrap().newest.bin, unit(2));
}

// --- the parent ---------------------------------------------------------------

/// What we pushed: unit `n` of `bytes`, last at `ms`.
fn pushed(p: &mut PushedUnits, n: u64, bytes: u64, ms: i64) {
    p.pushed(unit(n), bytes, t(ms));
}

/// The units of a report of `units`, oldest first, taken at `ms`.
fn take(p: &mut PushedUnits, units: &[PushReadUnit], ms: i64) -> Option<Vec<ReadUnit>> {
    let m = match *units {
        [newest] => PushRead {
            older: None,
            newest,
        },
        [older, newest] => PushRead {
            older: Some(older),
            newest,
        },
        _ => panic!("{units:?}"),
    };
    p.take(&m, t(ms)).map(|u| u.into_iter().flatten().collect())
}

#[test]
fn a_report_of_what_we_pushed_is_taken() {
    let mut p = PushedUnits::default();
    // The unit's pushes add up; the bytes we pushed bound the claim's.
    for ms in 0..3 {
        pushed(&mut p, 0, 4_000, ms);
    }
    pushed(&mut p, 1, 12_000, 5);
    let got = take(
        &mut p,
        &[read(unit(0), 12_100, 9_000), read(unit(1), 11_000, 4_000)],
        50,
    );
    let want = [
        ReadUnit {
            bin: unit(0),
            bytes: 12_000,
            span: Duration::from_millis(9),
        },
        ReadUnit {
            bin: unit(1),
            bytes: 11_000,
            span: Duration::from_millis(4),
        },
    ];
    assert_eq!(got, Some(want.to_vec()));
    let report = PushReadReport {
        peer: PeerKey::default(),
        swarm: SwarmKey::default(),
        at: t(50),
        units: [Some(want[0]), Some(want[1])],
    }
    .report();
    assert_eq!((report.bytes, report.from_us, report.to_us), (0, 0, 0));
    let u = &report.units;
    assert_eq!(
        u.iter()
            .map(|u| (u.unit, u.bytes, u.last_us - u.first_us))
            .collect::<Vec<_>>(),
        [(0, 12_000, 9_000), (1, 11_000, 4_000)]
    );
    assert!(u.iter().all(|u| u.frames.is_empty()));
}

#[test]
fn a_unit_is_taken_once_and_no_earlier_one_after() {
    let mut p = PushedUnits::default();
    for n in 0..4 {
        pushed(&mut p, n, 10_000, n as i64);
    }
    let u = |n| read(unit(n), 10_000, 5_000);
    assert_eq!(take(&mut p, &[u(1)], 10).unwrap().len(), 1);
    // A duplicate, and one before it.
    assert_eq!(take(&mut p, &[u(1)], 20), None);
    assert_eq!(take(&mut p, &[u(0), u(1)], 30), None);
    // The older half of a message may be a repeat.
    let got = take(&mut p, &[u(1), u(2)], 40).unwrap();
    assert_eq!(got.iter().map(|u| u.bin).collect::<Vec<_>>(), [unit(2)]);
    // Out of order in one message: the first of them alone.
    let got = take(&mut p, &[u(3), u(2)], 50).unwrap();
    assert_eq!(got.iter().map(|u| u.bin).collect::<Vec<_>>(), [unit(3)]);
}

#[test]
fn units_we_didnt_push_lately_are_not_taken() {
    let mut p = PushedUnits::default();
    pushed(&mut p, 0, 10_000, 0);
    let u = |bin| read(bin, 10_000, 5_000);
    for bin in [
        unit(1),
        Bin(0),
        Bin(1),
        Bin(5),
        Bin::NONE,
        Bin::ALL,
        Bin(u64::MAX - 1),
    ] {
        assert_eq!(take(&mut p, &[u(bin)], 10), None, "{bin:?}");
    }
    let old = UNIT_MAX_AGE.as_millis();
    assert_eq!(take(&mut p, &[u(unit(0))], old), None);
    // A channel we pushed nothing on.
    let mut none = PushedUnits::default();
    assert_eq!(take(&mut none, &[u(unit(0))], 0), None);
    let mut p = PushedUnits::default();
    pushed(&mut p, 0, 10_000, 0);
    assert!(take(&mut p, &[u(unit(0))], old - 1).is_some());
}

#[test]
fn claims_past_what_a_unit_can_be_are_cut_or_left_out() {
    let mut p = PushedUnits::default();
    for n in 0..6 {
        pushed(&mut p, n, 20_000, 0);
    }
    let max = SPAN_MAX.as_micros().unsigned_abs();
    // The bytes are cut to what we pushed, a claim of 0 stands ...
    let got = take(&mut p, &[read(unit(0), u64::MAX, 0)], 10).unwrap();
    assert_eq!((got[0].bytes, got[0].span), (20_000, Duration::ZERO));
    let got = take(&mut p, &[read(unit(1), 0, max)], 20).unwrap();
    assert_eq!((got[0].bytes, got[0].span), (0, SPAN_MAX));
    // ... and a span past the longest, huge ones too, leaves the unit out.
    for span in [max + 1, u64::from(u32::MAX), i64::MAX as u64, u64::MAX] {
        assert_eq!(take(&mut p, &[read(unit(2), 9_000, span)], 30), None);
    }
    // One good unit stands beside a bad one.
    let got = take(
        &mut p,
        &[read(unit(3), 9_000, max + 1), read(unit(4), 9_000, 10)],
        40,
    )
    .unwrap();
    assert_eq!(got.iter().map(|u| u.bin).collect::<Vec<_>>(), [unit(4)]);
}

#[test]
fn a_flood_is_taken_at_the_ticks_rate_after_a_burst() {
    let mut p = PushedUnits::default();
    for u in 0..60 {
        pushed(&mut p, u, 10_000, 0);
    }
    let mut next = 0;
    // Messages, each of the next unit, all at once: those taken.
    let mut run = |p: &mut PushedUnits, ms: i64, count: usize| {
        let mut taken = 0;
        for _ in 0..count {
            if take(p, &[read(unit(next), 10_000, 5_000)], ms).is_some() {
                next += 1;
                taken += 1;
            }
        }
        taken
    };
    assert_eq!(run(&mut p, 0, 30), BURST);
    // One a tick after.
    for i in 1..=10 {
        assert_eq!(run(&mut p, 100 * i, 3), 1, "{i}");
    }
    // A quiet spell fills the burst, and no more.
    assert_eq!(run(&mut p, 9_000, 30), BURST);
    // A clock that goes back doesn't lock the channel out.
    assert!(run(&mut p, 1_000, 10) > 0);
}

#[test]
fn a_parent_remembers_the_latest_units_only() {
    let mut p = PushedUnits::default();
    let n = UNIT_HISTORY as u64 + 20;
    for u in 0..n {
        pushed(&mut p, u, 10_000, u as i64);
        // Late pushes of a unit it remembers add up.
        if u >= 2 {
            pushed(&mut p, u - 2, 1, u as i64);
        }
    }
    assert_eq!(p.units.len(), UNIT_HISTORY);
    let m = |b| read(unit(b), 20_000, 5_000);
    assert_eq!(take(&mut p, &[m(5)], n as i64), None);
    let got = take(&mut p, &[m(n - UNIT_HISTORY as u64)], n as i64);
    assert_eq!(got.unwrap()[0].bytes, 10_001);
    assert_eq!(
        take(&mut p, &[m(n - 1)], n as i64).unwrap()[0].bytes,
        10_000
    );
}

/// A link that carries two swarms has a unit of a number in each, and the
/// reports of them differ by the swarm alone.
#[test]
fn a_report_keeps_the_swarm_that_numbers_its_units() {
    let mut keys = slotmap::SlotMap::<SwarmKey, ()>::with_key();
    let (a, b) = (keys.insert(()), keys.insert(()));
    let read = |swarm| PushReadReport {
        peer: PeerKey::default(),
        swarm,
        at: t(50),
        units: [
            Some(ReadUnit {
                bin: unit(7),
                bytes: 12_000,
                span: Duration::from_millis(9),
            }),
            None,
        ],
    };
    let reports = [a, b].map(read);
    let numbers = reports.each_ref().map(|r| r.report().units[0].unit);
    assert_eq!(numbers, [7, 7]);
    assert_eq!(reports.each_ref().map(|r| r.swarm), [a, b]);
    // A table of units by link and number takes both apart by the swarm,
    // which the record carries.
    let table: std::collections::BTreeMap<(SwarmKey, u32), u32> = reports
        .iter()
        .flat_map(|r| {
            r.report()
                .units
                .into_iter()
                .map(move |u| ((r.swarm, u.unit), u.bytes))
        })
        .collect();
    assert_eq!(table.len(), 2);
}

#[test]
fn a_units_number_is_its_index_in_its_layer_saturated() {
    let u = |bin| {
        ReadUnit {
            bin,
            bytes: 0,
            span: Duration::ZERO,
        }
        .unit()
    };
    assert_eq!((u(Bin::new(3, 0)), u(Bin::new(3, 7)), u(Bin(8))), (0, 7, 4));
    assert_eq!(u(Bin::new(0, 1 << 33)), u32::MAX);
}
