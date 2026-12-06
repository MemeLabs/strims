// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The uplink meter: its program reads the vectors of
//! hack/looped-meter/tests/test_uplink_vectors.py as their reference does,
//! and the meter reads streams of observations.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::Once;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use serde_json::Value;
use strims_base::time::{Duration, Time};
use strims_looped::Tokens;
use strims_ppspp::looped_meter::{BINS, CATEGORICAL_FIELDS, NUMERIC_FIELDS, lg, numeric_field};
use strims_ppspp::meter_obs::{Class, Ctx, Obs, Report, Role, UnitReport};
use strims_ppspp::swarm_controller::legacy::scheduler_peer::push::seed::ALLOC_UTILIZATION;
use strims_ppspp::uplink_meter::UplinkMeter;
use strims_ppspp::uplink_meter::program::{Inputs, Link, Trace, UnitRule, read, trace};
use tracking_allocator::{
    AllocationGroupId, AllocationGroupToken, AllocationRegistry, AllocationTracker, Allocator,
};

// ---- The vectors ----

const VECTORS: &str = include_str!("uplink_vectors.json");

/// The numeric fields of a token whose every field a reading doesn't name is
/// NaN, so a program that read another field would read NaN.
fn token(numeric: &mut Vec<f64>, fields: impl IntoIterator<Item = (String, f64)>) {
    let at = numeric.len();
    numeric.resize(at + NUMERIC_FIELDS, f64::NAN);
    for (name, v) in fields {
        let i = at + numeric_field(&name).unwrap();
        numeric[i] = v;
        numeric[i + 1] = lg(v);
    }
}

/// The names `fields` of a vector's array.
fn named(fields: &Value, kind: &str, values: &Value) -> Vec<(String, f64)> {
    fields[kind]
        .as_array()
        .unwrap()
        .iter()
        .zip(values.as_array().unwrap())
        .map(|(name, v)| (name.as_str().unwrap().to_owned(), v.as_f64().unwrap()))
        .collect()
}

/// A vector row's inputs, through the tokens it is of: the query, the links,
/// then the bins.
fn inputs(fields: &Value, row: &Value) -> Inputs {
    let cut = row[1].as_bool().unwrap();
    let mut numeric = Vec::new();
    let mut categorical = vec![0, 0, u32::from(cut)];
    token(&mut numeric, named(fields, "query", &row[2]));
    for l in row[3].as_array().unwrap() {
        token(&mut numeric, named(fields, "link", l));
        categorical.extend([1, 0, 0]);
    }
    let (unsent_links, unsent, taken) = (&row[4], &row[5], &row[6]);
    for k in 0..BINS {
        let mut bin = Vec::new();
        if let Some(v) = unsent_links.as_array().unwrap().get(k) {
            bin.push(("b_unsent_links".to_owned(), v.as_f64().unwrap()));
        }
        if k == 0 {
            bin.push(("b_unsent_sum".to_owned(), unsent[0].as_f64().unwrap()));
        }
        if k + 1 == BINS {
            bin.push(("b_unsent_sum".to_owned(), unsent[1].as_f64().unwrap()));
            bin.extend(named(fields, "taken", taken));
        }
        token(&mut numeric, bin);
        categorical.extend([2, 0, 0]);
    }
    let mut out = Inputs::default();
    out.set(&Tokens {
        n: categorical.len() / CATEGORICAL_FIELDS,
        numeric: &numeric,
        categorical: &categorical,
    });
    out
}

#[test]
fn the_program_reads_the_vectors_as_their_reference() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let (fields, rows) = (&vectors["fields"], vectors["readings"].as_array().unwrap());
    assert!(rows.len() > 2_000, "{} readings", rows.len());
    let mut worst = 0.0f64;
    for row in rows {
        let (name, want) = (row[0].as_str().unwrap(), row[7].as_f64().unwrap());
        let got = read(&inputs(fields, row));
        let off = (got - want).abs();
        assert!(off <= 1e-6, "{name}: {got} against {want}");
        worst = worst.max(off);
    }
    println!("{} readings, the worst {worst:e} octaves off", rows.len());
}

/// Whether a link's unit came over half a millisecond sooner than 2^24 B/s
/// allow it.
fn has_released(l: &Link) -> bool {
    l.units.iter().any(|u| {
        (u.bytes - 4_312.0) / 16_777_216.0 - u.read_span.clamp(-1.0, 4.0) >= 5e-4 + 1e-4 / 2.0
    })
}

#[test]
fn only_vectors_of_a_released_unit_or_an_unread_backlog_read_otherwise_by_the_other_rule() {
    // But for the hold, which the reference's is of the present links' copies.
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let mut changed = Vec::new();
    let (mut of, mut released, mut held) = (0, 0, 0);
    for row in vectors["readings"].as_array().unwrap() {
        let mut i = inputs(&vectors["fields"], row);
        assert_eq!(i.rule, UnitRule::Latest);
        let latest = read(&i);
        i.rule = UnitRule::Window;
        i.copies = i.copies.min(i.present);
        let t = trace(&i);
        let off = t.reading - latest;
        let any = i.links.iter().any(|l| l.push_1s > 0.0 && has_released(l));
        // No link counts while uncut, and the transports are backlogged.
        let backlogged = i.unsent_links.iter().all(|&links| links >= 1.0);
        let unread = t.level.is_none() && !i.cut && !t.queue && backlogged;
        if unread {
            assert_eq!(t.reading, t.dl.max(t.hold), "{}", row[0]);
        }
        if !any {
            let want = if unread {
                t.dl.max(t.hold).max(t.cap)
            } else {
                t.reading
            };
            assert_eq!(latest, want, "{}", row[0]);
        }
        (of, released) = (of + 1, released + usize::from(any));
        held += usize::from(unread && !any && off != 0.0);
        if off != 0.0 {
            changed.push((off, row[0].as_str().unwrap()));
        }
    }
    changed.sort_by(|a, b| a.0.abs().total_cmp(&b.0.abs()));
    let named: Vec<_> = changed
        .iter()
        .filter(|c| !c.1.starts_with("random"))
        .collect();
    println!(
        "{of} vectors, {released} with a released unit, {} read otherwise, {held} of them by a \
         backlog alone, the median by {:.2} octaves, the most {:.2} (the fixed ones: {named:?})",
        changed.len(),
        changed[changed.len() / 2].0.abs(),
        changed[changed.len() - 1].0,
    );
    assert!(changed.len() - held > 20 && held > 0, "{held}");
}

// ---- Streams ----

/// A unit of eight frames as a link's neighbour reports it, and the bursts a
/// link takes of two of them.
const UNIT: u64 = 33_083;
const BURST_MS: i64 = 250;
const PROBE_MS: i64 = 200;
/// The span a unit of three links' interleaved bursts is read in, at 10
/// Mbit/s: 28771 B in 69.1 ms is a third of it.
const SPAN_US: i64 = 69_100;

/// What a link of a stream does.
#[derive(Clone)]
struct Plan {
    pushes: bool,
    /// When its presence, which it starts with, changes to the other.
    changes: Vec<i64>,
    /// Its units' read spans, and when it reports them.
    span_us: i64,
    reports: fn(i64) -> bool,
    /// When it probes, and its round trip then, ms.
    probes: fn(i64) -> bool,
    rtt: fn(i64) -> i64,
    /// The unsent bytes its sample at 0 s says.
    unsent: u64,
}

/// A link of a 10 Mbit/s uplink that carries three of them.
fn link() -> Plan {
    Plan {
        pushes: true,
        changes: Vec::new(),
        span_us: SPAN_US,
        reports: |_| true,
        probes: |_| true,
        rtt: |_| 30,
        unsent: 0,
    }
}

enum Event {
    Obs(Obs<'static>),
    Report(usize, Report),
    Read,
}

/// A time on the 10 ms grid, `ms` past an origin.
fn t(ms: i64) -> Time {
    Time::from_unix_millis(1_700_000_000_000 + ms)
}

/// The observations of a stream of `links` over `until` ms, its readings
/// every 100 ms among them, in time order.
fn stream(links: &[Plan], until: i64) -> Vec<(Time, Event)> {
    let mut out = Vec::new();
    let mut present = vec![true; links.len()];
    // Echoes on their way: link, when due, nonce.
    let mut echoes: Vec<(usize, i64, u32)> = Vec::new();
    for ms in (0..until).step_by(10) {
        if ms % 100 == 0 {
            out.push((t(ms), Event::Read));
        }
        for (l, p) in links.iter().enumerate() {
            let now = t(ms) + Duration::from_micros(100 * (l as i64 + 1));
            let mut push = |e| out.push((now, e));
            if p.changes.contains(&ms) {
                present[l] = !present[l];
                push(Event::Obs(Obs::Present {
                    link: l,
                    present: present[l],
                }));
            }
            if let Some(i) = echoes.iter().position(|e| e.0 == l && e.1 == ms) {
                let (_, _, nonce) = echoes.remove(i);
                push(Event::Obs(Obs::Echo { link: l, nonce }));
            }
            if !present[l] {
                continue;
            }
            if ms == 0 && p.unsent > 0 {
                push(Event::Obs(Obs::Unsent {
                    link: l,
                    bytes: p.unsent,
                }));
            }
            if ms % PROBE_MS == 0 && (p.probes)(ms) {
                let nonce = ms as u32;
                push(Event::Obs(Obs::Probe { link: l, nonce }));
                echoes.push((l, ms + (p.rtt)(ms), nonce));
            }
            let burst = ms / BURST_MS;
            if p.pushes && ms % BURST_MS == 0 {
                for u in 0..2 {
                    push(Event::Obs(Obs::Taken {
                        link: l,
                        bytes: UNIT,
                        class: Class::Push,
                        unit: Some((2 * burst + u) as u32),
                    }));
                }
            }
            if p.pushes && ms % BURST_MS == BURST_MS - 50 && (p.reports)(ms) {
                let units = (0..2)
                    .map(|u| UnitReport {
                        unit: (2 * burst + u) as u32,
                        first_us: 0,
                        last_us: p.span_us,
                        bytes: UNIT as u32,
                        frames: vec![(0, UNIT as u32 / 8); 8],
                    })
                    .collect();
                push(Event::Report(
                    l,
                    Report {
                        units,
                        bytes: 2 * UNIT,
                        from_us: 0,
                        to_us: 250_000,
                    },
                ));
            }
        }
    }
    out
}

fn ctx() -> Ctx {
    Ctx {
        role: Role::Seed,
        cut: true,
        copies: 1,
        copy_rate: 327_680.0,
        alloc: ALLOC_UTILIZATION,
        elapsed: Duration::from_secs(12),
    }
}

/// Feeds an event to a meter; its reading, at one of the stream's.
fn feed(m: &mut UplinkMeter, now: Time, event: &Event) -> Option<Option<f64>> {
    match event {
        Event::Obs(o) => m.observe(now, o),
        Event::Report(link, report) => m.observe(
            now,
            &Obs::Report {
                link: *link,
                report,
            },
        ),
        Event::Read => return Some(m.reading(now, &ctx())),
    }
    None
}

/// The meter's readings of a stream at each of its readings, and what they
/// made of it.
fn readings(links: &[Plan], until: i64) -> Vec<(Option<f64>, Trace)> {
    let mut m = UplinkMeter::new(&vec![true; links.len()]);
    let mut out = Vec::new();
    for (now, event) in &stream(links, until) {
        if let Some(c) = feed(&mut m, *now, event) {
            out.push((c, *m.trace().unwrap()));
        }
    }
    out
}

/// What a stream's reading at `ms` made of it.
fn at(links: &[Plan], ms: i64) -> Trace {
    let rs = readings(links, ms + 100);
    rs[ms as usize / 100].1
}

/// log₂ of 28771 B in a unit's span times `times`.
fn bound(span_us: i64, times: f64) -> f64 {
    (28_771.0 / (span_us as f64 * 1e-6) * times).log2()
}

/// A link's `E` in log₂, of a share of the bytes of three that push alike.
fn e(span_us: i64, share: f64) -> f64 {
    let taken = 8.0 * UNIT as f64;
    bound(span_us, (1.0 + taken / share) / (1.0 + taken))
}

#[test]
fn links_that_push_alike_read_the_uplink_of_their_shares() {
    let t = at(&[link(), link(), link()], 5_000);
    assert!(
        (t.level.unwrap() - e(SPAN_US, 1.0 / 3.0)).abs() < 1e-9,
        "{t:?}"
    );
    assert!((t.reading - t.level.unwrap()).abs() < 1e-12, "{t:?}");
    assert!((20.2..20.3).contains(&t.reading), "{t:?}");
}

#[test]
fn a_reading_between_runs_is_the_last_runs() {
    let rs = readings(&[link(), link(), link()], 6_000);
    for [a, b] in rs.as_chunks::<2>().0 {
        assert_eq!(a.0, b.0);
    }
    assert!(rs.iter().step_by(2).any(|r| r.0 != rs[0].0));
}

#[test]
fn the_same_stream_reads_the_same_bits() {
    let links = [
        link(),
        Plan {
            changes: vec![3_100, 4_200, 5_000],
            rtt: |ms| if ms < 2_000 { 30 } else { 70 },
            unsent: 9_000,
            ..link()
        },
        Plan {
            span_us: 86_000,
            reports: |ms| ms % 1_000 < 700,
            ..link()
        },
        Plan {
            pushes: false,
            probes: |ms| ms < 4_000,
            ..link()
        },
    ];
    let run = || -> Vec<_> {
        readings(&links, 8_000)
            .into_iter()
            .map(|(c, t)| (c.map(f64::to_bits), t.reading.to_bits(), t))
            .collect()
    };
    let first = run();
    assert_eq!(first, run());
    assert_eq!(first.len(), 80);
}

#[test]
fn a_links_units_go_with_its_departure() {
    // The third link's units read slower than the others': its E is under
    // theirs, and the level stands at it while it counts.
    let slow = Plan {
        span_us: SPAN_US * 5 / 4,
        changes: vec![5_000, 5_500],
        // A neighbour that rejoins reports nothing until 8 s.
        reports: |ms| !(5_000..8_000).contains(&ms),
        ..link()
    };
    let links = [link(), link(), slow];
    let low = e(SPAN_US * 5 / 4, 1.0 / 3.0);
    // Counted, a third of the bytes: the balance comes to -YIELD three
    // RAMP·YIELD over its `hi`, so U is two over it (0.02 octaves) ...
    let before = at(&links, 4_800).level.unwrap();
    assert!((before - low - 0.02).abs() < 1e-9, "{before} against {low}");
    // ... and while it was away and since it rejoined it has no units, the
    // others' E at three times a unit's rate.
    let after = at(&links, 7_000).level.unwrap();
    assert!((after - e(SPAN_US, 1.0 / 3.0)).abs() < 1e-9, "{after}");
    let reported = at(&links, 9_000).level.unwrap();
    assert!((reported - before).abs() < 1e-9, "{reported}");
}

/// Three links that push, whose probes wait 40 ms for a queue from 2 s.
fn queued() -> Vec<Plan> {
    let high: fn(i64) -> i64 = |ms| if ms < 2_000 { 30 } else { 70 };
    vec![
        Plan {
            rtt: high,
            ..link()
        };
        3
    ]
}

#[test]
fn a_departed_links_unsent_bytes_stand_for_no_queue() {
    let mut links = queued();
    links[2].unsent = 20_000;
    assert!(at(&links, 4_800).queue);
    links[2].changes = vec![5_000];
    assert!(at(&links, 4_800).queue);
    // Its transport sampled no 0 as it left; no later bin ends with its bytes.
    for ms in (5_200..6_400).step_by(200) {
        assert!(!at(&links, ms).queue, "{ms}");
    }
}

#[test]
fn a_quiet_links_echo_ages_out_of_the_sensors() {
    // A quiet link whose last probe goes at 4.8 s (its echo at 4.83 s) reads
    // a round trip at its base, so it tells the others' queue from one ...
    let mut links = queued();
    links[0].unsent = 20_000;
    links.push(Plan {
        pushes: false,
        probes: |ms| ms < 5_000,
        ..link()
    });
    for ms in [4_800, 5_600, 6_200] {
        assert!(!at(&links, ms).queue, "{ms}");
    }
    // ... until its echo's age and base pass QUIET_AGE.
    for ms in [6_400, 7_000] {
        assert!(at(&links, ms).queue, "{ms}");
    }
}

// ---- Allocation ----

#[global_allocator]
static ALLOC: Allocator<std::alloc::System> = Allocator::system();

/// The allocation group [`Counter`] counts, and its count.
static COUNTED: AtomicUsize = AtomicUsize::new(0);
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

/// Counts the allocations (a reallocation among them) made in the group
/// [`COUNTED`] names: those of the thread that entered it, while it is
/// entered, so other tests' threads don't count.
struct Counter;

impl AllocationTracker for Counter {
    fn allocated(&self, _addr: usize, _size: usize, _wrapped: usize, group: AllocationGroupId) {
        if group.as_usize().get() == COUNTED.load(Ordering::Relaxed) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn deallocated(
        &self,
        _addr: usize,
        _size: usize,
        _wrapped: usize,
        _source: AllocationGroupId,
        _current: AllocationGroupId,
    ) {
    }
}

/// The allocations `f` makes on this thread.
fn allocations(f: impl FnOnce()) -> u64 {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        AllocationRegistry::set_global_tracker(Counter).unwrap();
        AllocationRegistry::enable_tracking();
    });
    let mut token = AllocationGroupToken::register().unwrap();
    COUNTED.store(token.id().as_usize().get(), Ordering::Relaxed);
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    let guard = token.enter();
    f();
    drop(guard);
    ALLOCATIONS.load(Ordering::Relaxed) - before
}

#[test]
fn a_reading_allocates_nothing() {
    let mut links = vec![
        Plan {
            rtt: |ms| if ms < 2_000 { 30 } else { 70 },
            unsent: 5_000,
            ..link()
        };
        30
    ];
    links[4].changes = vec![1_000, 2_500];
    let mut events = stream(&links, 6_000);
    for (_, event) in &mut events {
        if let Event::Report(7, report) = event {
            report.units = report.units.iter().cycle().take(1_000).cloned().collect();
        }
    }
    let mut m = UplinkMeter::new(&[true; 30]);
    // The counter counts.
    assert_eq!(allocations(|| drop(std::hint::black_box(vec![0u8; 8]))), 1);
    let made = allocations(|| {
        for (now, event) in &events {
            std::hint::black_box(feed(&mut m, *now, event));
        }
    });
    assert_eq!(made, 0);
}
